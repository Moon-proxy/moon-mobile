//! BTC's and ETH's change over an hour and a day, from Binance USDT-M futures' public data.
//!
//! The row under the total shows them. A core's market list carries Moonbot's own 1 h / 24 h
//! deltas, but those stand on a baseline the core's client builds from full candles — which the
//! station's compact client profile does not download — so through a station they stayed at
//! zero; and they measure the price against an average, not against the price an hour ago.
//! Binance states both changes in two light public requests per coin: the 24-hour rolling
//! change (`ticker/24hr`) and the last 61 one-minute candles for the hour.
//!
//! Asked only while the row is built, at most every [`REFRESH`], on a thread of its own: the
//! snapshot never waits for the network, it takes the changes from the last answer.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

const BASE: &str = "https://fapi.binance.com/fapi/v1";
/// How often the changes are asked for again while the row is built.
const REFRESH: Duration = Duration::from_secs(30);
/// How long an answer may stand in when Binance cannot be reached.
const KEEP: Duration = Duration::from_secs(10 * 60);

/// A coin's change, in percent: over the last hour and the last 24 hours.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Changes {
    pub hour: Option<f64>,
    pub day: Option<f64>,
}

#[derive(Default)]
struct State {
    /// Symbol (`BTCUSDT`) → its changes.
    by_symbol: HashMap<String, Changes>,
    answered: Option<Instant>,
    asked: Option<Instant>,
    asking: bool,
    /// The symbols the last builds asked for.
    wanted: Vec<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The changes of `symbol` from Binance's last answer; asks again in the background when the
/// answer is old. `None` until the first answer, or when it is older than [`KEEP`].
pub fn changes(symbol: &str) -> Option<Changes> {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(State::default);
    if !state.wanted.iter().any(|s| s == symbol) {
        state.wanted.push(symbol.to_owned());
        // A symbol not asked for yet: ask now rather than at the next refresh.
        state.asked = None;
    }
    if !state.asking && state.asked.is_none_or(|at| at.elapsed() >= REFRESH) {
        state.asking = true;
        state.asked = Some(Instant::now());
        let symbols = state.wanted.clone();
        if std::thread::Builder::new().name("bn-changes".into()).spawn(move || refresh(symbols)).is_err() {
            state.asking = false;
        }
    }
    if state.answered.is_none_or(|at| at.elapsed() > KEEP) {
        return None;
    }
    state.by_symbol.get(symbol).copied()
}

fn refresh(symbols: Vec<String>) {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).https_only(true).build(),
    );
    let get = |url: String| -> Result<Value, String> {
        let mut response = agent.get(&url).call().map_err(|e| e.to_string())?;
        response.body_mut().read_json().map_err(|e| e.to_string())
    };
    let mut answer = HashMap::new();
    for symbol in &symbols {
        let day = get(format!("{BASE}/ticker/24hr?symbol={symbol}")).map(|v| day_change(&v));
        let hour = get(format!("{BASE}/klines?symbol={symbol}&interval=1m&limit=61")).map(|v| hour_change(&v));
        match (&day, &hour) {
            (Err(e), _) | (_, Err(e)) => log::warn!("binance: {symbol} changes not read: {e}"),
            _ => {}
        }
        let changes = Changes { hour: hour.ok().flatten(), day: day.ok().flatten() };
        if changes.hour.is_some() || changes.day.is_some() {
            answer.insert(symbol.clone(), changes);
        }
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(State::default);
    state.asking = false;
    if !answer.is_empty() {
        if state.answered.is_none() {
            log::info!("binance: changes read for {} symbols", answer.len());
        }
        state.by_symbol = answer;
        state.answered = Some(Instant::now());
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value.as_f64().or_else(|| value.as_str()?.parse().ok()).filter(|v: &f64| v.is_finite())
}

/// The 24-hour rolling change of a `ticker/24hr` answer, in percent.
fn day_change(answer: &Value) -> Option<f64> {
    number(answer.get("priceChangePercent"))
}

/// The change over the last hour from one-minute candles (`[open time, open, high, low, close,
/// …]`, oldest first): the newest close against the oldest candle's open, an hour before.
fn hour_change(answer: &Value) -> Option<f64> {
    let candles = answer.as_array()?;
    if candles.len() < 2 {
        return None;
    }
    let then = number(candles.first()?.get(1)).filter(|p| *p > 0.0)?;
    let now = number(candles.last()?.get(4))?;
    Some((now - then) / then * 100.0)
}

#[cfg(test)]
mod tests {
    use super::{day_change, hour_change};

    #[test]
    fn the_changes_are_read_off_binance_answers() {
        let day = serde_json::json!({"symbol": "BTCUSDT", "lastPrice": "46272.6", "priceChangePercent": "-7.512"});
        assert_eq!(day_change(&day), Some(-7.512));
        let hour = serde_json::json!([
            [1_700_000_000_000_i64, "46000.0", "46100", "45900", "46050.0", "12.3"],
            [1_700_000_060_000_i64, "46050.0", "46600", "46000", "46500.0", "8.1"]
        ]);
        let change = hour_change(&hour).unwrap();
        assert!((change - (46_500.0 - 46_000.0) / 46_000.0 * 100.0).abs() < 1e-9);
        assert_eq!(hour_change(&serde_json::json!([])), None);
        assert_eq!(day_change(&serde_json::json!({"code": -1121})), None);
    }
}
