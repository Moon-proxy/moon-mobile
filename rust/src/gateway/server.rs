//! `moonmobile-gateway`: the station-side half of «через станцию».
//!
//!   moonmobile-gateway serve [--demo] [--data DIR] [--socket PATH]
//!       The service: opens the engine on the station's cores and answers the phone's frames on
//!       a Unix socket. Under systemd the keys come as credentials (`core-<uid>`, the station's
//!       own encrypted files) and the list of cores as the credential `station.toml`.
//!   moonmobile-gateway attach
//!       What the phone's SSH channel runs (through sudo): relays stdin and stdout to the socket.
//!   moonmobile-gateway install | sync | remove
//!       Root's upkeep: the units, the credentials drop-in, a restart when the station's cores
//!       change (a path unit runs `sync`), and taking it all away again.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use serde::Deserialize;
use serde_json::{json, Value};

use super::charts::{self, Books};
use super::{CHART_DATA, FILE, JSON};
use crate::api::{KeyCore, MarketData, OpenRequest, Source};

/// The station's files the gateway reads.
const STATION_TOML: &str = "/etc/moon-station/station.toml";
const STATION_CREDS: &str = "/etc/moon-station/creds";

const UNIT_FILE: &str = "/etc/systemd/system/moonmobile-gateway.service";
const DROPIN_DIR: &str = "/etc/systemd/system/moonmobile-gateway.service.d";
const DROPIN: &str = "/etc/systemd/system/moonmobile-gateway.service.d/credentials.conf";
const SYNC_FILE: &str = "/etc/systemd/system/moonmobile-gateway-sync.service";
const PATH_UNIT: &str = "moonmobile-gateway-sync.path";
const PATH_FILE: &str = "/etc/systemd/system/moonmobile-gateway-sync.path";
/// What `sync` last restarted the gateway for.
const SIGNATURE: &str = "/var/lib/moonmobile-gateway-sync/signature";

const DEFAULT_DATA: &str = "/var/lib/moonmobile-gateway";
const DEFAULT_SOCKET: &str = "/run/moonmobile-gateway/gateway.sock";

/// Requests served at once per phone; past it the next waits for one to finish.
const IN_FLIGHT: usize = 12;

pub fn main(args: &[String]) -> i32 {
    let (command, rest) = match args.split_first() {
        Some((command, rest)) => (command.as_str(), rest),
        None => ("", &[][..]),
    };
    let result = match command {
        "serve" => serve(rest),
        "attach" => return attach(),
        "install" => install(),
        "sync" => sync(rest.iter().any(|a| a == "--force")),
        "remove" => remove(),
        "version" => {
            println!("{}", super::super::build_version());
            Ok(())
        }
        _ => {
            eprintln!("usage: moonmobile-gateway serve|attach|install|sync|remove|version");
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    }
}

fn arg(rest: &[String], name: &str) -> Option<String> {
    rest.iter().position(|a| a == name).and_then(|i| rest.get(i + 1)).cloned()
}

fn socket_path(rest: &[String]) -> PathBuf {
    arg(rest, "--socket")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("RUNTIME_DIRECTORY").map(|d| PathBuf::from(d).join("gateway.sock")))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET))
}

/// What the engine came up with, for `HELLO`.
struct State {
    /// `ready`, `no_cores` or `failed`.
    state: &'static str,
    cores: usize,
    note: String,
    runtime: PathBuf,
    exports: AtomicU64,
}

// ---------------------------------------------------------------------------------------------
// serve

fn serve(rest: &[String]) -> anyhow::Result<()> {
    let data = arg(rest, "--data")
        .or_else(|| std::env::var("STATE_DIRECTORY").ok().and_then(|d| d.split(':').next().map(str::to_owned)))
        .unwrap_or_else(|| DEFAULT_DATA.to_owned());
    let socket = socket_path(rest);
    let runtime = socket.parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&runtime).with_context(|| format!("create {}", runtime.display()))?;
    // SQLite and the exports want a temporary directory the service may write.
    if std::env::var_os("TMPDIR").is_none() {
        std::env::set_var("TMPDIR", &runtime);
    }

    let demo = rest.iter().any(|a| a == "--demo");
    let state = Arc::new(start(&data, demo, runtime));
    eprintln!("moonmobile-gateway {}: {} ({} cores) {}", super::super::build_version(), state.state, state.cores, state.note);

    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).with_context(|| format!("listen on {}", socket.display()))?;
    set_mode(&socket, 0o600);
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let state = state.clone();
                let _ = std::thread::Builder::new()
                    .name("mmgw-conn".into())
                    .spawn(move || serve_phone(stream, state));
            }
            Err(e) => eprintln!("accept: {e}"),
        }
    }
    Ok(())
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

/// Open the engine on the station's cores.
fn start(data: &str, demo: bool, runtime: PathBuf) -> State {
    // The station's own client profile for every core (`feed::compact_clients`): the gateway runs
    // beside the station day and night, often with dozens of cores, and the terminal's profile
    // kept two of four CPUs busy where the station, with the same cores, took a few per cent.
    moon_core::feed::set_compact_clients(true);
    let (cores, note) = if demo {
        (None, String::new())
    } else {
        match station_cores() {
            Ok((cores, skipped)) => {
                let note = if skipped.is_empty() {
                    String::new()
                } else {
                    format!("без ключа на станции: {}", skipped.join(", "))
                };
                (Some(cores), note)
            }
            Err(e) => {
                return State { state: "failed", cores: 0, note: format!("{e:#}"), runtime, exports: AtomicU64::new(0) };
            }
        }
    };
    if cores.as_ref().is_some_and(Vec::is_empty) {
        return State { state: "no_cores", cores: 0, note, runtime, exports: AtomicU64::new(0) };
    }
    let count = cores.as_ref().map_or(1, Vec::len);
    let request = OpenRequest {
        data_dir: data.to_owned(),
        source: match cores {
            Some(cores) => Source::Keys { cores },
            None => Source::Demo,
        },
        market_data: MarketData::Scoped,
        chart_memory_percent: None,
        overrides: Vec::new(),
        core_log: false,
        mine: Vec::new(),
    };
    match crate::open_with(request) {
        Ok(_) => State { state: "ready", cores: count, note, runtime, exports: AtomicU64::new(0) },
        Err(e) => State { state: "failed", cores: 0, note: e.message, runtime, exports: AtomicU64::new(0) },
    }
}

#[derive(Deserialize)]
struct StationFile {
    #[serde(default, rename = "core")]
    cores: Vec<StationEntry>,
}

#[derive(Deserialize)]
struct StationEntry {
    uid: u64,
    name: String,
    #[serde(default = "yes")]
    active: bool,
    #[serde(default)]
    transport: Option<moon_core::config::TransportVersion>,
    #[serde(default)]
    endpoint_override: String,
}

fn yes() -> bool {
    true
}

/// The station's cores with their keys, from the credentials systemd handed this service; and
/// the names of those whose key it could not read (they stay off).
fn station_cores() -> anyhow::Result<(Vec<KeyCore>, Vec<String>)> {
    let creds = std::env::var_os("CREDENTIALS_DIRECTORY")
        .map(PathBuf::from)
        .context("no $CREDENTIALS_DIRECTORY: run as the moonmobile-gateway service")?;
    let text = std::fs::read_to_string(creds.join("station.toml")).context("the station's station.toml")?;
    let file: StationFile = toml::from_str(&text).context("parse station.toml")?;
    let mut cores = Vec::new();
    let mut skipped = Vec::new();
    for entry in file.cores {
        if entry.uid == 0 {
            continue;
        }
        let key = std::fs::read_to_string(creds.join(format!("core-{}", entry.uid)))
            .map(|k| zeroize::Zeroizing::new(k.trim().to_owned()));
        match key {
            Ok(key) if !key.is_empty() => cores.push(KeyCore {
                uid: entry.uid,
                name: entry.name,
                key: key.to_string(),
                endpoint_override: entry.endpoint_override,
                transport: entry.transport,
                active: entry.active,
            }),
            _ => skipped.push(entry.name),
        }
    }
    Ok((cores, skipped))
}

/// One phone's link: frames in, each answered on a thread of its own, replies out as they come.
fn serve_phone(stream: UnixStream, state: Arc<State>) {
    let writer = match stream.try_clone() {
        Ok(w) => Arc::new(Mutex::new(w)),
        Err(_) => return,
    };
    let busy = Arc::new(AtomicUsize::new(0));
    // The order books this phone was last sent: the next ones are told apart from them.
    let books = Arc::new(Mutex::new(Books::default()));
    let mut reader = std::io::BufReader::with_capacity(64 << 10, stream);
    let mut compatible = false;
    loop {
        let frame = match super::read_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(e) => {
                eprintln!("phone link: {e}");
                break;
            }
        };
        if frame.kind == super::HELLO {
            compatible = serde_json::from_slice::<Value>(&frame.body)
                .is_ok_and(|v| super::compatible(&v));
        }
        // HELLO must still return our version so an older phone can explain the mismatch.
        if !compatible && !matches!(frame.kind, super::HELLO | super::PING) {
            let (kind, body) = refuse("gateway_old", "Gateway protocol mismatch");
            let bytes = super::frame(frame.id, kind, &body);
            if writer.lock().unwrap_or_else(|e| e.into_inner()).write_all(&bytes).is_err() { break; }
            continue;
        }
        let work = {
            let writer = writer.clone();
            let state = state.clone();
            let busy = busy.clone();
            let books = books.clone();
            move || {
                let (kind, body) = answer(&state, &books, frame.kind, &frame.body);
                let bytes = super::frame(frame.id, kind, &body);
                let _ = writer.lock().unwrap_or_else(|e| e.into_inner()).write_all(&bytes);
                busy.fetch_sub(1, Ordering::AcqRel);
            }
        };
        if busy.fetch_add(1, Ordering::AcqRel) >= IN_FLIGHT {
            work();
        } else if std::thread::Builder::new().name("mmgw-req".into()).spawn(work).is_err() {
            busy.fetch_sub(1, Ordering::AcqRel);
        }
    }
    let _ = writer.lock().unwrap_or_else(|e| e.into_inner()).shutdown(std::net::Shutdown::Both);
}

fn reply(value: Value) -> (u8, Vec<u8>) {
    (JSON, super::json_body(&value.to_string()))
}

fn reply_text(text: &str) -> (u8, Vec<u8>) {
    (JSON, super::json_body(text))
}

fn refuse(code: &str, text: &str) -> (u8, Vec<u8>) {
    reply(json!({ "ok": false, "error": code, "message": text }))
}

fn answer(state: &State, books: &Mutex<Books>, kind: u8, body: &[u8]) -> (u8, Vec<u8>) {
    if kind == super::HELLO {
        return reply(json!({
            "ok": true,
            "proto": super::PROTOCOL,
            "gateway": super::super::build_version(),
            "state": state.state,
            "cores": state.cores,
            "note": state.note,
        }));
    }
    if state.state != "ready" {
        return match state.state {
            "no_cores" => refuse("no_cores", "На станции нет ядер."),
            _ => refuse("gateway_failed", &state.note),
        };
    }
    match kind {
        super::OPEN => {
            let Ok(value) = serde_json::from_slice::<Value>(body) else {
                return refuse("bad_request", "OPEN wants JSON");
            };
            for o in value["overrides"].as_array().into_iter().flatten() {
                let Some(core) = o["core"].as_u64() else { continue };
                if let Some(on) = o["active"].as_bool() {
                    crate::call(&json!({ "op": "set_core_active", "core": core, "on": on }).to_string());
                }
                if let Some(color) = o["color"].as_str() {
                    crate::call(&json!({ "op": "set_core_color", "core": core, "color": color }).to_string());
                }
            }
            reply(json!({ "ok": true }))
        }
        super::CALL => {
            let Ok(text) = std::str::from_utf8(body) else {
                return refuse("bad_request", "CALL wants JSON text");
            };
            let op = serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| v["op"].as_str().map(str::to_owned))
                .unwrap_or_default();
            if op.starts_with("station_") || op == "add_core" || op == "remove_core" {
                return refuse("not_on_station", "Это делается в приложении, не на станции.");
            }
            if op == "report_file" {
                return export(state, text);
            }
            reply_text(&crate::call(text))
        }
        super::SNAPSHOT => {
            let since = body.get(..8).map_or(-1, |b| i64::from_be_bytes(b.try_into().unwrap_or([0xff; 8])));
            reply_text(&crate::snapshot(since))
        }
        super::CHART => chart(body, books),
        super::PING => reply(json!({ "ok": true })),
        _ => refuse("bad_request", "unknown request"),
    }
}

/// A chart's data: gathered here, of which the phone is sent what it does not hold. It draws
/// the frames itself.
fn chart(body: &[u8], books: &Mutex<Books>) -> (u8, Vec<u8>) {
    let request: charts::Request = match serde_json::from_slice(body) {
        Ok(request) => request,
        Err(e) => return refuse("bad_request", &format!("CHART wants a chart request: {e}")),
    };
    match crate::chart_data(&request.ask) {
        Ok(gathered) => (CHART_DATA, charts::pack(gathered, &request, books)),
        Err(e) => reply(e.to_json()),
    }
}

/// The report export, written here and sent back as the file.
fn export(state: &State, text: &str) -> (u8, Vec<u8>) {
    let Ok(mut value) = serde_json::from_str::<Value>(text) else {
        return refuse("bad_request", "report_file wants JSON");
    };
    let asked = value["path"].as_str().unwrap_or_default().to_owned();
    let ext = Path::new(&asked).extension().and_then(|e| e.to_str()).unwrap_or("xlsx").to_owned();
    let n = state.exports.fetch_add(1, Ordering::Relaxed);
    let path = state.runtime.join(format!("export-{}-{n}.{ext}", std::process::id()));
    value["path"] = json!(path.to_string_lossy());
    let done = crate::call(&value.to_string());
    let file = std::fs::read(&path);
    let _ = std::fs::remove_file(&path);
    match file {
        Ok(bytes) => (FILE, super::with_json(&done, &bytes)),
        Err(_) => reply_text(&done),
    }
}

// ---------------------------------------------------------------------------------------------
// attach

fn attach() -> i32 {
    let socket = socket_path(&[]);
    let stream = match UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(e) => {
            eprintln!("moonmobile-gateway is not running ({}: {e})", socket.display());
            return 3;
        }
    };
    let Ok(mut up) = stream.try_clone() else { return 1 };
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let _ = std::io::copy(&mut input, &mut up);
        let _ = up.shutdown(std::net::Shutdown::Write);
    });
    // Straight to the descriptor: the standard handle's buffer would hold a reply back.
    use std::os::fd::FromRawFd;
    let mut out = unsafe { std::fs::File::from_raw_fd(1) };
    let mut down = stream;
    let mut buf = vec![0u8; 256 << 10];
    loop {
        match down.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    }
    0
}

// ---------------------------------------------------------------------------------------------
// install, sync, remove

const UNIT_TEXT: &str = r#"# moonmobile-gateway: MoonMobile's engine on the station, for the phone's «через станцию».
# Installed by the phone over the station's SSH; the cores' keys are the station's own encrypted
# credentials, listed in the drop-in moonmobile-gateway.service.d/credentials.conf that
# `moonmobile-gateway sync` keeps in step with /etc/moon-station.
[Unit]
Description=MoonMobile gateway (the phone's engine on the station)
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
DynamicUser=yes
ExecStart=/opt/moonmobile/bin/moonmobile-gateway serve
Restart=always
RestartSec=5
# The station's own work comes first: short of CPU, the server gives the gateway what is left.
CPUWeight=20
Nice=10
StateDirectory=moonmobile-gateway
StateDirectoryMode=0700
RuntimeDirectory=moonmobile-gateway
RuntimeDirectoryMode=0700
UMask=0077
NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictSUIDSGID=yes
RestrictNamespaces=yes
RestrictRealtime=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RemoveIPC=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
SystemCallArchitectures=native
SystemCallFilter=@system-service

[Install]
WantedBy=multi-user.target
"#;

const SYNC_TEXT: &str = r#"[Unit]
Description=Restart the MoonMobile gateway when the station's cores change

[Service]
Type=oneshot
ExecStart=/opt/moonmobile/bin/moonmobile-gateway sync
"#;

const PATH_TEXT: &str = r#"[Unit]
Description=Watch the station's cores for the MoonMobile gateway

[Path]
PathChanged=/etc/moon-station/station.toml
PathChanged=/etc/moon-station/creds
Unit=moonmobile-gateway-sync.service

[Install]
WantedBy=paths.target
"#;

fn systemctl(args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new("systemctl").args(args).status().context("run systemctl")?;
    anyhow::ensure!(status.success(), "systemctl {} failed", args.join(" "));
    Ok(())
}

/// Write `text` to `path` unless it is there already; whether it changed.
fn put(path: &str, text: &str) -> anyhow::Result<bool> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(text) {
        return Ok(false);
    }
    if let Some(dir) = Path::new(path).parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    let tmp = format!("{path}.new");
    std::fs::write(&tmp, text).with_context(|| format!("write {tmp}"))?;
    set_mode(Path::new(&tmp), 0o644);
    std::fs::rename(&tmp, path).with_context(|| format!("replace {path}"))?;
    Ok(true)
}

/// The station's core credentials, by name: `core-<uid>` → its file.
fn station_creds() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(STATION_CREDS)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let uid = name.strip_prefix("core-")?.strip_suffix(".cred")?;
            uid.parse::<u64>().ok()?;
            Some((format!("core-{uid}"), entry.path()))
        })
        .collect();
    out.sort();
    out
}

fn dropin_text() -> String {
    let mut text = String::from("[Service]\n");
    text.push_str(&format!("LoadCredential=station.toml:{STATION_TOML}\n"));
    for (name, path) in station_creds() {
        text.push_str(&format!("LoadCredentialEncrypted={name}:{}\n", path.display()));
    }
    text
}

/// What the gateway's engine depends on: the cores the station lists and their keys' files.
fn signature() -> String {
    let cores = std::fs::read_to_string(STATION_TOML)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get("core").cloned())
        .map(|cores| cores.to_string())
        .unwrap_or_default();
    let mut sig = format!("{:x}", super::fingerprint(cores.as_bytes()));
    for (name, path) in station_creds() {
        let content = std::fs::read(&path).unwrap_or_default();
        sig.push_str(&format!(" {name}:{:x}", super::fingerprint(&content)));
    }
    sig
}

fn install() -> anyhow::Result<()> {
    anyhow::ensure!(Path::new(STATION_TOML).is_file(), "no station on this server ({STATION_TOML})");
    put(UNIT_FILE, UNIT_TEXT)?;
    put(SYNC_FILE, SYNC_TEXT)?;
    put(PATH_FILE, PATH_TEXT)?;
    put(DROPIN, &dropin_text())?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", super::UNIT, PATH_UNIT])?;
    systemctl(&["restart", super::UNIT])?;
    systemctl(&["restart", PATH_UNIT])?;
    if let Some(dir) = Path::new(SIGNATURE).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(SIGNATURE, signature());
    // The service is up once its socket answers.
    for _ in 0..40 {
        if UnixStream::connect(DEFAULT_SOCKET).is_ok() {
            println!("installed");
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    anyhow::bail!("the gateway did not start; see: journalctl -u {}", super::UNIT)
}

fn sync(force: bool) -> anyhow::Result<()> {
    if !Path::new(STATION_TOML).is_file() {
        // The station is gone: nothing to serve.
        let _ = systemctl(&["stop", super::UNIT]);
        println!("stopped: no station");
        return Ok(());
    }
    let changed = put(DROPIN, &dropin_text())?;
    if changed {
        systemctl(&["daemon-reload"])?;
    }
    let sig = signature();
    let before = std::fs::read_to_string(SIGNATURE).unwrap_or_default();
    if force || changed || sig != before {
        systemctl(&["restart", super::UNIT])?;
        if let Some(dir) = Path::new(SIGNATURE).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(SIGNATURE, sig);
        println!("restarted");
    } else {
        println!("unchanged");
    }
    Ok(())
}

fn remove() -> anyhow::Result<()> {
    let _ = systemctl(&["disable", "--now", PATH_UNIT]);
    let _ = systemctl(&["disable", "--now", super::UNIT]);
    for file in [UNIT_FILE, SYNC_FILE, PATH_FILE] {
        let _ = std::fs::remove_file(file);
    }
    let _ = std::fs::remove_dir_all(DROPIN_DIR);
    let _ = systemctl(&["daemon-reload"]);
    let _ = std::fs::remove_dir_all("/var/lib/moonmobile-gateway-sync");
    let _ = std::fs::remove_dir_all("/var/lib/private/moonmobile-gateway");
    let _ = std::fs::remove_dir_all("/opt/moonmobile");
    println!("removed");
    Ok(())
}

#[cfg(test)]
#[test]
fn phone_handshake_before_gateway_requests() {
    use super::{frame, read_frame, json_text, HELLO, OPEN};
    let (mut phone, socket) = UnixStream::pair().unwrap();
    phone.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    let server = std::thread::spawn(move || serve_phone(socket, Arc::new(State {
        state: "no_cores", cores: 0, note: String::new(), runtime: PathBuf::new(),
        exports: AtomicU64::new(0),
    })));
    let mut ask = |kind, body: &[u8]| -> Value {
        phone.write_all(&frame(1,kind,body)).unwrap();
        let reply = read_frame(&mut phone).unwrap().unwrap();
        serde_json::from_str(&json_text(&reply.body).unwrap()).unwrap()
    };
    assert_eq!(ask(OPEN,b"{}")["error"], "gateway_old");
    assert_eq!(ask(HELLO,br#"{"proto":15}"#)["proto"], 16);
    assert_eq!(ask(OPEN,b"{}")["error"], "gateway_old");
    assert_eq!(ask(HELLO,br#"{"proto":16}"#)["proto"], 16);
    assert_eq!(ask(OPEN,b"{}")["error"], "no_cores");
    drop(phone);
    server.join().unwrap();
}
