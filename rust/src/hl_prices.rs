//! Hyperliquid spot coins' prices, from the exchange's public market data.
//!
//! A Hyperliquid spot coin (USOL, UETH) is priced by the core only through a market the core
//! itself watches; one the core holds but does not trade has no price there, and once its last
//! order is gone it would fall among the unpriced small coins and out of the balance. The
//! exchange states every spot pair's price in one public request (`spotMetaAndAssetCtxs`) — the
//! same public endpoint moon-core's report valuation asks — so a coin with no price from its core
//! takes it from there.
//!
//! Asked only while some coin needs it, at most every [`REFRESH`], on a thread of its own: the
//! wallet never waits for the network, it takes the price from the last answer.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

const URL: &str = "https://api.hyperliquid.xyz/info";
/// How often the prices are asked for again while a coin needs them.
const REFRESH: Duration = Duration::from_secs(60);
/// How long an answer may stand in when the exchange cannot be reached.
const KEEP: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct Prices {
    /// Coin name, uppercase → its price in USDC.
    by_coin: HashMap<String, f64>,
    /// When the prices were last answered.
    answered: Option<Instant>,
    /// When they were last asked for, answered or not.
    asked: Option<Instant>,
    asking: bool,
    /// Coins already logged as missing from the answer, so each is logged once.
    missing: std::collections::HashSet<String>,
}

static PRICES: Mutex<Option<Prices>> = Mutex::new(None);

/// The price in USD of the Hyperliquid spot coin `coin`, from the exchange's last answer, if it
/// has one; asks again in the background when the answer is old.
pub fn price(coin: &str) -> Option<f64> {
    let mut guard = PRICES.lock().unwrap_or_else(|e| e.into_inner());
    let prices = guard.get_or_insert_with(Prices::default);
    if !prices.asking && prices.asked.is_none_or(|at| at.elapsed() >= REFRESH) {
        if prices.asked.is_none() {
            log::info!("hyperliquid: {coin} has no price from its core; asking the exchange");
        }
        prices.asking = true;
        prices.asked = Some(Instant::now());
        if std::thread::Builder::new().name("hl-prices".into()).spawn(refresh).is_err() {
            prices.asking = false;
        }
    }
    if prices.answered.is_none_or(|at| at.elapsed() > KEEP) {
        return None;
    }
    let coin = coin.to_ascii_uppercase();
    let found = prices.by_coin.get(&coin).copied();
    if found.is_none() && prices.missing.insert(coin.clone()) {
        log::warn!("hyperliquid: {coin} is not among the {} spot coins the exchange prices", prices.by_coin.len());
    }
    found
}

fn refresh() {
    let answer = fetch();
    let mut guard = PRICES.lock().unwrap_or_else(|e| e.into_inner());
    let prices = guard.get_or_insert_with(Prices::default);
    prices.asking = false;
    match answer {
        Ok(by_coin) if !by_coin.is_empty() => {
            if prices.answered.is_none() {
                log::info!("hyperliquid: spot prices read for {} coins", by_coin.len());
            }
            prices.by_coin = by_coin;
            prices.answered = Some(Instant::now());
        }
        Ok(_) => log::warn!("hyperliquid: spot prices came back empty"),
        Err(e) => log::warn!("hyperliquid: spot prices not read: {e}"),
    }
}

fn fetch() -> Result<HashMap<String, f64>, String> {
    let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).https_only(true).build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent
        .post(URL)
        .send_json(serde_json::json!({ "type": "spotMetaAndAssetCtxs" }))
        .map_err(|e| e.to_string())?;
    let value: Value = response.body_mut().read_json().map_err(|e| e.to_string())?;
    Ok(spot_prices(&value))
}

/// Each spot coin's price in USD from a `spotMetaAndAssetCtxs` answer: `[meta, contexts]`, where
/// `meta.tokens` names the tokens by index, `meta.universe` makes pairs of them (`@151` is
/// USOL/USDC) and each context gives a pair's prices by the pair's name. A coin is priced by its
/// pair against a dollar coin — USDC first — at the book's middle, or the mark where the book is
/// one-sided.
fn spot_prices(value: &Value) -> HashMap<String, f64> {
    let (Some(meta), Some(contexts)) = (value.get(0), value.get(1).and_then(Value::as_array)) else {
        return HashMap::new();
    };
    let mut names: HashMap<u64, String> = HashMap::new();
    for token in meta.get("tokens").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(index), Some(name)) = (token.get("index").and_then(Value::as_u64), token.get("name").and_then(Value::as_str)) {
            names.insert(index, name.trim().to_ascii_uppercase());
        }
    }
    let number = |v: Option<&Value>| v.and_then(Value::as_str).and_then(|s| s.parse::<f64>().ok()).filter(|p| p.is_finite() && *p > 0.0);
    let mut by_pair: HashMap<&str, f64> = HashMap::new();
    for context in contexts {
        let Some(coin) = context.get("coin").and_then(Value::as_str) else { continue };
        if let Some(price) = number(context.get("midPx")).or_else(|| number(context.get("markPx"))) {
            by_pair.insert(coin, price);
        }
    }
    // Rank of a quote: the lower, the better its word for a dollar.
    let rank = |quote: &str| match quote {
        "USDC" => Some(0),
        "USDT0" | "USDT" => Some(1),
        "USDH" | "USDE" => Some(2),
        _ => None,
    };
    let mut best: HashMap<String, (u8, f64)> = HashMap::new();
    for market in meta.get("universe").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = market.get("name").and_then(Value::as_str) else { continue };
        let Some(pair) = market.get("tokens").and_then(Value::as_array).filter(|p| p.len() == 2) else { continue };
        let base = pair[0].as_u64().and_then(|i| names.get(&i));
        let quote = pair[1].as_u64().and_then(|i| names.get(&i));
        let (Some(base), Some(quote), Some(&price)) = (base, quote, by_pair.get(name)) else { continue };
        let Some(rank) = rank(quote) else { continue };
        if best.get(base).is_none_or(|(had, _)| rank < *had) {
            best.insert(base.clone(), (rank, price));
        }
    }
    best.into_iter().map(|(coin, (_, price))| (coin, price)).collect()
}

#[cfg(test)]
mod tests {
    use super::spot_prices;

    #[test]
    fn a_spot_coin_is_priced_by_its_dollar_pair_by_index_name() {
        let answer = serde_json::json!([
            {
                "tokens": [
                    {"name": "USDC", "index": 0},
                    {"name": "PURR", "index": 1},
                    {"name": "USOL", "index": 254},
                    {"name": "UETH", "index": 221},
                    {"name": "USDT0", "index": 268}
                ],
                "universe": [
                    {"name": "PURR/USDC", "tokens": [1, 0], "index": 0},
                    {"name": "@151", "tokens": [221, 0], "index": 151},
                    {"name": "@156", "tokens": [254, 0], "index": 156},
                    {"name": "@200", "tokens": [254, 268], "index": 200}
                ]
            },
            [
                {"coin": "PURR/USDC", "midPx": "0.14966", "markPx": "0.14967"},
                {"coin": "@151", "midPx": null, "markPx": "2950.5"},
                {"coin": "@156", "midPx": "57.53", "markPx": "57.5"},
                {"coin": "@200", "midPx": "60.0", "markPx": "60.0"}
            ]
        ]);
        let prices = spot_prices(&answer);
        assert_eq!(prices.get("PURR"), Some(&0.14966));
        assert_eq!(prices.get("UETH"), Some(&2950.5), "a one-sided book is priced at the mark");
        assert_eq!(prices.get("USOL"), Some(&57.53), "the USDC pair wins over the USDT0 one");
        assert_eq!(prices.get("USDC"), None);
    }

    #[test]
    fn an_answer_of_another_shape_prices_nothing() {
        assert!(spot_prices(&serde_json::json!({"error": "x"})).is_empty());
    }
}
