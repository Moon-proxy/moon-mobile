//! MoonMobile bridge: MoonTerminal's `moon-core` behind a handful of JSON functions.
//!
//! One engine per process. [`open`] loads a configuration and starts it, [`snapshot`] reads the
//! state it publishes, [`call`] sends it a command, [`close`] stops it. Every function takes and
//! returns JSON text (shapes in [`api`]), so the same surface serves the Android app through JNI,
//! the iOS app through C (`ffi`) and the station's gateway through a socket ([`gateway`]).
//!
//! Opened «через станцию» (`source: station`), there is no engine here: [`snapshot`] and [`call`]
//! go to the gateway on the station's server, [`chart`] draws here from the chart's data the
//! gateway keeps sending ([`gateway::charts`]), and only the station's own upkeep (SSH from the
//! phone) runs here.

mod targets;
mod accounts;
mod alerts;
mod station;
pub mod api;
mod cards;
mod chart;
mod engine;
pub mod gateway;
mod exits;
mod export;
mod frame;
mod i18n;
mod reboot;
mod balance_log;
mod bn_changes;
mod coin_prices;
mod hl_mode;
mod hl_prices;
mod hl_staking;
mod watch;
#[cfg(feature = "ffi")]
mod ffi;
#[cfg(feature = "android")]
mod jni;
mod open;
mod logs;
mod rank;
mod reports;
mod settings_file;
mod snapshot;
mod strategy;

#[cfg(all(target_os = "android", not(feature = "android")))]
compile_error!("build the Android library with `--features android`: without it the app finds no JNI entry points");
#[cfg(all(target_os = "ios", not(feature = "ffi")))]
compile_error!("build the iOS library with `--features ffi`: without it the app finds no C entry points");

use std::sync::{Arc, RwLock};

use serde_json::json;

use api::{ok, render, ApiError, Call, ChartRequest, OpenRequest};
use engine::Engine;

/// The process's one engine. Readers (`snapshot`, `call`) share it; `open` and `close` replace it.
static ENGINE: RwLock<Option<Engine>> = RwLock::new(None);

/// The link to the station's gateway when the app was opened through the station.
static REMOTE: RwLock<Option<Arc<gateway::client::Client>>> = RwLock::new(None);

fn remote() -> Option<Arc<gateway::client::Client>> {
    REMOTE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The app's version this bridge was built for (`MM_VERSION_NAME` in CI), `dev` otherwise.
pub fn build_version() -> &'static str {
    option_env!("MM_VERSION_NAME").unwrap_or("dev")
}

/// The bridge's own version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Whether an engine is running.
pub fn is_open() -> bool {
    ENGINE.read().unwrap_or_else(|e| e.into_inner()).is_some() || remote().is_some()
}

/// Load the configuration `request` names (an [`OpenRequest`]) and start the engine on it.
///
/// Blocks while the key of `servers.enc` is derived from the password — a visible fraction of a
/// second — so it must not run on a UI thread.
///
/// Returns:
///     `{"ok":true,"cores":N,"market_data":"none"|"scoped"|"full"}`, or an error reply: `bad_request`,
///     `already_open`, and the codes of `open::load`.
pub fn open(request: &str) -> String {
    render((|| {
        let value: serde_json::Value = serde_json::from_str(request)
            .map_err(|e| ApiError::new("bad_request", e.to_string()))?;
        let request: OpenRequest = serde_json::from_value(value.clone())
            .map_err(|e| ApiError::new("bad_request", e.to_string()))?;
        if let api::Source::Station { host, port, app_key } = &request.source {
            return open_station(&request, &value, host, *port, app_key);
        }
        open_with(request)
    })())
}

/// Start the engine on `request`.
pub(crate) fn open_with(request: OpenRequest) -> api::ApiResult<serde_json::Value> {
    let mut slot = ENGINE.write().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() || remote().is_some() {
        return Err(ApiError::new("already_open", "an engine is already running"));
    }
    let config = open::load(&request)?;
    let cores = config.servers.len();
    let mine = request
        .mine
        .iter()
        .filter_map(|text| {
            let (core, uid) = text.split_once(':')?;
            Some((core.trim().parse().ok()?, uid.trim().parse().ok()?))
        })
        .collect();
    *slot = Some(Engine::start(config, request.market_data, mine)?);
    Ok(ok(json!({
        "cores": cores,
        "market_data": request.market_data.as_str(),
    })))
}

/// Attach to the gateway on the station: no engine here, the cores' keys stay on the server.
fn open_station(
    request: &OpenRequest,
    value: &serde_json::Value,
    host: &str,
    port: u16,
    app_key: &str,
) -> api::ApiResult<serde_json::Value> {
    if ENGINE.read().unwrap_or_else(|e| e.into_inner()).is_some() || remote().is_some() {
        return Err(ApiError::new("already_open", "an engine is already running"));
    }
    open::init_process(&request.data_dir)?;
    if !app_key.trim().is_empty() {
        moon_remote::app_key::inject(Some(app_key))
            .map_err(|e| ApiError::new("station_key", format!("{e:#}")))?;
    }
    let host = host.trim();
    if host.is_empty() {
        return Err(ApiError::new("bad_request", "no station address"));
    }
    let station = gateway::client::Station { host: host.to_owned(), port };
    let open = json!({ "overrides": value.get("overrides").cloned().unwrap_or(json!([])) });
    let client = Arc::new(gateway::client::Client::connect(station, open)?);
    let hello = client.hello();
    // Keeps the charts on screen fresh; ends with the link.
    gateway::client::Client::keep_charts(&client);
    *REMOTE.write().unwrap_or_else(|e| e.into_inner()) = Some(client);
    Ok(ok(json!({
        "cores": hello["cores"],
        "market_data": "scoped",
        "via": "station",
        "gateway": hello["gateway"],
    })))
}

/// The latest state. A negative `since` always returns it; with `since` equal to the current
/// revision the reply only says `"changed":false`.
pub fn snapshot(since: i64) -> String {
    if let Some(remote) = remote() {
        return remote.snapshot(since);
    }
    let slot = ENGINE.read().unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some(engine) => engine.snapshot(u64::try_from(since).ok()),
        None => closed(),
    }
}

/// Run one [`Call`] on the engine and wait for its answer.
/// A request that needs no engine: the app's section of `settings.toml`.
pub fn tool(request: &str) -> String {
    let parsed: Result<settings_file::Tool, _> = serde_json::from_str(request);
    match parsed {
        Ok(tool) => render(settings_file::run(tool)),
        Err(e) => ApiError::new("bad_request", format!("{e}")).to_json().to_string(),
    }
}

pub fn call(request: &str) -> String {
    let call: Call = match serde_json::from_str(request) {
        Ok(call) => call,
        Err(e) => return render(Err(ApiError::new("bad_request", e.to_string()))),
    };
    // The phone's language: the chart's captions follow it. Never the station's.
    if let Call::Lang { lang } = &call {
        crate::i18n::set(lang);
        return render(Ok(json!({ "lang": crate::i18n::current() })));
    }
    // The user's ties of cores to accounts: here for a direct connection, and on the station,
    // whose gateway lists the accounts, when the cores are reached through it.
    if let Call::AccountLinks { links } = &call {
        crate::accounts::set_links(links.clone());
        if let Some(remote) = remote() {
            return remote.call(request, None);
        }
        return render(Ok(json!({ "links": links.len() })));
    }
    let slot = ENGINE.read().unwrap_or_else(|e| e.into_inner());
    // The station's upkeep is SSH from this phone, whatever the cores are reached by.
    if let Some(reply) = station_call(&call, slot.as_ref()) {
        return reply;
    }
    if let Some(remote) = remote() {
        let path = match &call {
            Call::ReportFile { path, .. } => Some(path.as_str()),
            _ => None,
        };
        return remote.call(request, path);
    }
    let Some(engine) = slot.as_ref() else {
        return closed();
    };
    match call {
        Call::Snapshot { since } => engine.snapshot(since),
        Call::Rank { cores, by, interval, limit } => {
            render(Ok(engine.rank(&cores, by, interval, limit)))
        }
        Call::Keep { charts } => render(Ok(engine.keep(&charts))),
        Call::Watch => render(Ok(engine.watch())),
        Call::WatchSet { charts } => render(engine.watch_set(&charts)),
        Call::Figures { items, interval } => render(Ok(engine.figures(&items, interval))),
        Call::Report { from_ms, to_ms, cores, offset, limit, coin, strategy, emulator } => {
            let narrow = crate::reports::Narrow { coin, strategy, emulator };
            render(engine.report(from_ms, to_ms, &cores, offset, limit, &narrow))
        }
        Call::MarkHistory { core, market, points } => render(Ok(engine.mark_history(core, &market, &points))),
        Call::AlertsConfig { settings, server_names } => render(Ok(engine.alerts_config(settings, server_names))),
        Call::Alerts => render(Ok(engine.alerts())),
        Call::DayStats { from_ms, to_ms } => render(engine.day_stats(from_ms, to_ms)),
        Call::BalanceChange { day_ms, month_ms } => render(engine.balance_change(day_ms, month_ms)),
        Call::ReportFile { from_ms, to_ms, cores, coin, strategy, emulator, format, path, tz, lang } => {
            let narrow = crate::reports::Narrow { coin, strategy, emulator };
            render(engine.report_file(from_ms, to_ms, &cores, &narrow, format, &path, &tz, &lang))
        }
        other => render(engine.call(other)),
    }
}

/// The station's own calls: run here, with the engine only for the keys it sends.
fn station_call(call: &Call, engine: Option<&Engine>) -> Option<String> {
    let keys = |cores: &[u64]| engine.map(|engine| engine.station_cores(cores)).unwrap_or_default();
    Some(match call.clone() {
        Call::StationKey { key, data_dir } => render(station::key(key.as_deref(), data_dir.as_deref())),
        Call::StationDropCore { server, core } => {
            render(station::drop_core(&server, keys(&[core]).into_iter().find(|c| c.id == core)))
        }
        Call::StationTerminalHosts { text } => render(station::terminal_hosts(&text)),
        Call::StationAdopt { server, fingerprint, admin } => render(station::adopt(&server, fingerprint, admin)),
        Call::StationProbe { server } => render(station::probe(&server)),
        Call::StationCheck { server, login, fingerprint } => render(station::check(&server, login, fingerprint)),
        Call::StationInstall { server, login, fingerprint, cores } => {
            render(station::install(&server, login, fingerprint, keys(&cores)))
        }
        Call::StationStatus { server } => render(station::status(&server)),
        Call::StationCores { server, cores } => {
            if engine.is_none() {
                return Some(render(Err(ApiError::new(
                    "no_keys",
                    "Ключи ядер есть только при подключении напрямую.",
                ))));
            }
            render(station::push_cores(&server, keys(&cores)))
        }
        Call::StationRemoveCores { server, uids } => render(station::remove_cores(&server, uids)),
        Call::StationUpdate { server } => render(station::update(&server)),
        Call::StationBot { server, token, off } => render(station::bot(&server, token, off)),
        Call::StationTape { server, margin_s, long_position_min } => {
            render(station::tape(&server, margin_s, long_position_min))
        }
        Call::StationAutoUpdate { server, on } => render(station::auto_update(&server, on)),
        Call::StationRemove { server } => render(station::remove(&server)),
        Call::StationForget { server } => render(station::forget(&server)),
        Call::StationJob => render(Ok(station::job())),
        Call::StationGateway { server, binary, remove } => render(station::gateway(&server, &binary, remove)),
        _ => return None,
    })
}

/// Draw one chart frame (a [`ChartRequest`]) into `pixels`: premultiplied RGBA, `width * height
/// * 4` bytes. Runs on the caller's thread and never waits on the engine's owner, so a slow
/// frame holds up nothing but itself. Through the station it never waits on the network either:
/// the frame is drawn here from the chart's data the gateway keeps sending.
///
/// Returns:
///     `{"ok":true,"plot":{x,y,w,h},"band_top":..,"book_x":..,"price_lo":..,"price_hi":..,
///     "from_ms":..,"to_ms":..,"last":..,"ticks":N,"live":bool}`, or an error reply:
///     `bad_request`, `closed`, `not_found`, `no_market_data`.
pub fn chart(request: &str, pixels: &mut [u8]) -> String {
    let request: ChartRequest = match serde_json::from_str(request) {
        Ok(request) => request,
        Err(e) => return render(Err(ApiError::new("bad_request", e.to_string()))),
    };
    if let Some(remote) = remote() {
        return remote.chart(&request, pixels);
    }
    let slot = ENGINE.read().unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some(engine) => render(engine.chart(&request, pixels)),
        None => closed(),
    }
}

/// What a chart draws over the stretch `ask` names: the gateway's half of a chart through the
/// station.
#[cfg_attr(not(feature = "gateway"), allow(dead_code))]
pub(crate) fn chart_data(ask: &engine::ChartAsk) -> api::ApiResult<engine::Gathered> {
    let slot = ENGINE.read().unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some(engine) => engine.chart_data(ask),
        None => Err(ApiError::new("closed", "no engine is running")),
    }
}

/// Stop the engine and every core connection. A no-op when none is running.
pub fn close() {
    let link = REMOTE.write().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(link) = &link {
        link.stop_charts();
    }
    drop(link);
    let engine = ENGINE.write().unwrap_or_else(|e| e.into_inner()).take();
    // Dropped outside the lock: stopping joins the owner thread, and a reader must not wait on it.
    drop(engine);
}

fn closed() -> String {
    render(Err(ApiError::new("closed", "no engine is running")))
}
