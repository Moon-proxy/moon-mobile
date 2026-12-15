//! The last price each wallet coin was seen at, by exchange and coin.
//!
//! A coin is priced by the markets its core streams, by the exchange's wallet list, or by the
//! orders that hold it. Some of those lapse on their own: a Hyperliquid spot coin (USOL) sold
//! through an order has its price on the order row, and once the order is cancelled no market
//! the terminal sees prices it — the coin, a third of the account, would drop out of the balance
//! as an unpriced trifle. Its last known price stands for it until a fresh one comes, and the app
//! marks the figure as approximate.
//!
//! Kept in the bridge's data folder, so a restart keeps it; a price older than [`KEEP_FOR_MS`]
//! is let go rather than shown.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const FILE: &str = "coin_prices.json";
/// How often the file is written while prices change.
const SAVE_EVERY: Duration = Duration::from_secs(300);
/// How long a price may stand in for a fresh one.
const KEEP_FOR_MS: i64 = 30 * 24 * 3_600_000;

/// A coin's price in USD and when it was seen, Unix ms.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub usd: f64,
    pub at_ms: i64,
}

#[derive(Default)]
struct Prices {
    by_key: HashMap<String, Seen>,
    path: Option<PathBuf>,
    loaded: bool,
    changed: bool,
    saved: Option<Instant>,
}

static PRICES: Mutex<Option<Prices>> = Mutex::new(None);

fn key(exchange: &str, coin: &str) -> String {
    format!("{}:{}", exchange.to_ascii_lowercase(), coin.to_ascii_uppercase())
}

fn with<T>(f: impl FnOnce(&mut Prices) -> T) -> T {
    let mut guard = PRICES.lock().unwrap_or_else(|e| e.into_inner());
    let prices = guard.get_or_insert_with(Prices::default);
    if !prices.loaded {
        prices.loaded = true;
        let path = moon_core::config::paths::data_dir().join(FILE);
        if let Ok(text) = std::fs::read_to_string(&path) {
            prices.by_key = serde_json::from_str(&text).unwrap_or_default();
        }
        prices.path = Some(path);
    }
    f(prices)
}

/// Note `coin` of `exchange` priced at `usd` per coin now.
pub fn note(exchange: &str, coin: &str, usd: f64, now_ms: i64) {
    if !(usd.is_finite() && usd > 0.0) {
        return;
    }
    with(|prices| {
        prices.by_key.insert(key(exchange, coin), Seen { usd, at_ms: now_ms });
        prices.changed = true;
    });
}

/// The last price of `coin` of `exchange`, if one was seen within [`KEEP_FOR_MS`].
pub fn last(exchange: &str, coin: &str, now_ms: i64) -> Option<Seen> {
    with(|prices| prices.by_key.get(&key(exchange, coin)).copied()).filter(|seen| now_ms - seen.at_ms <= KEEP_FOR_MS)
}

/// Write the prices to the data folder, at most every [`SAVE_EVERY`] while they change.
pub fn save_if_due() {
    with(|prices| {
        if !prices.changed || prices.saved.is_some_and(|at| at.elapsed() < SAVE_EVERY) {
            return;
        }
        let Some(path) = prices.path.clone() else { return };
        let Ok(text) = serde_json::to_string(&prices.by_key) else { return };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &path)).is_ok() {
            prices.changed = false;
            prices.saved = Some(Instant::now());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::key;

    #[test]
    fn a_coin_is_kept_per_exchange_whatever_the_case() {
        assert_eq!(key("Hyperliquid", "usol"), "hyperliquid:USOL");
        assert_ne!(key("hyperliquid", "USOL"), key("binance", "USOL"));
    }
}
