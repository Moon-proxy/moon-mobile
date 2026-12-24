//! How the balance changed since the day and the month began.
//!
//! The change is what the wallets hold now against what they held at the period's start, so it
//! has everything in it: closed trades, open positions, funding, coins changing price, and also
//! what was deposited or taken out. No exchange tells the balance of an hour long past, so it is
//! written down here as it goes: every wallet's worth, each quarter of an hour, on the machine
//! that holds the cores — the station's gateway, or the phone while connected directly.
//!
//! Wallets are compared one by one: a core added in the middle of the day, or one that is off
//! now, changes the sum but is no gain or loss. For the time before the first record — the
//! month this appeared in — the closed trades of the report stand in.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const FILE: &str = "balance_log.json";
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
/// How often the wallets are written down.
const EVERY_MS: i64 = 15 * MINUTE_MS;
/// Every record is kept this long, then one an hour.
const FINE_FOR_MS: i64 = 2 * DAY_MS;
/// A month and some days.
const KEEP_FOR_MS: i64 = 40 * DAY_MS;
/// Wallets fill up one after another when the program starts: nothing is written down, and
/// nothing shown, from sums still coming together.
const SETTLED_TO_WRITE: Duration = Duration::from_secs(60);
const SETTLED_TO_SHOW: Duration = Duration::from_secs(20);
/// A first record this close to the period's start is that start.
const CLOSE_ENOUGH_MS: i64 = 30 * MINUTE_MS;

/// The wallets at one time: each one's worth in USDT, by its number in [`Log::keys`].
type Row = (i64, Vec<(u32, f64)>);

#[derive(Serialize, Deserialize, Default)]
struct Log {
    keys: Vec<String>,
    rows: Vec<Row>,
}

/// A change over a period.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Change {
    pub usdt: f64,
    /// Of what the wallets held at the start; absent when that was nothing.
    pub pct: Option<f64>,
}

#[derive(Default)]
struct State {
    log: Log,
    path: Option<PathBuf>,
    since: Option<Instant>,
    /// The wallets as of the last count.
    now: BTreeMap<String, f64>,
    /// The cores those wallets are of.
    cores: Vec<u64>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(|| {
        let path = moon_core::config::paths::data_dir().join(FILE);
        let log = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        State { log, path: Some(path), ..State::default() }
    });
    f(state)
}

/// Take the wallets as they stand now, and write them down when it is time.
///
/// Args:
///     wallets: Each wallet's lasting name and its worth in USDT; only those with a figure.
///     cores: The cores the total counts.
pub fn note(wallets: BTreeMap<String, f64>, cores: Vec<u64>, now_ms: i64) {
    with(|state| {
        let since = *state.since.get_or_insert_with(Instant::now);
        state.now = wallets;
        state.cores = cores;
        if since.elapsed() < SETTLED_TO_WRITE || !state.log.write(&state.now, now_ms) {
            return;
        }
        let Some(path) = state.path.clone() else { return };
        let Ok(text) = serde_json::to_string(&state.log) else { return };
        let tmp = path.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &path)) {
            log::warn!("balance log not written: {e}");
        }
    });
}

/// The change since `from_ms`. `None` while there is nothing to compare.
///
/// `closed` gives the closed trades' result over a period on the given cores, for the time
/// before the first record.
pub fn change(from_ms: i64, closed: impl Fn(&[u64], i64, i64) -> Option<f64>) -> Option<Change> {
    let (counted, cores) = with(|state| {
        if state.since.is_none_or(|at| at.elapsed() < SETTLED_TO_SHOW) {
            return None;
        }
        Some((state.log.compare(&state.now, from_ms), state.cores.clone()))
    })?;
    let counted = counted.unwrap_or_else(|| Compared { now: with(|s| s.now.values().sum()), was: None, first_ms: None });
    let first = counted.first_ms.unwrap_or_else(moon_core::util::now_unix_ms_i64);
    let before = if first > from_ms + CLOSE_ENOUGH_MS { closed(&cores, from_ms, first)? } else { 0.0 };
    result(counted.now, counted.was.unwrap_or(counted.now), before)
}

fn result(now: f64, was: f64, before: f64) -> Option<Change> {
    let usdt = now - was + before;
    let start = was - before;
    if !(usdt.is_finite() && (now > 0.0 || was > 0.0)) {
        return None;
    }
    Some(Change { usdt, pct: (start > 0.0).then(|| usdt / start * 100.0).filter(|p| p.is_finite()) })
}

/// The wallets compared with a time past.
#[derive(Debug, PartialEq)]
struct Compared {
    /// What the compared wallets hold now, and held then.
    now: f64,
    was: Option<f64>,
    /// When the records begin.
    first_ms: Option<i64>,
}

impl Log {
    /// Adds a row when a new quarter of an hour began, and lets old rows go. Whether it did.
    fn write(&mut self, wallets: &BTreeMap<String, f64>, now_ms: i64) -> bool {
        let quarter = |t: i64| t.div_euclid(EVERY_MS);
        // A clock set back must not stop the records for as long as it was ahead.
        self.rows.retain(|(t, _)| *t <= now_ms + EVERY_MS);
        if wallets.is_empty() || self.rows.last().is_some_and(|(t, _)| quarter(*t) >= quarter(now_ms)) {
            return false;
        }
        let row = wallets
            .iter()
            .filter(|(_, worth)| worth.is_finite())
            .map(|(key, worth)| {
                let at = self.keys.iter().position(|k| k == key).unwrap_or_else(|| {
                    self.keys.push(key.clone());
                    self.keys.len() - 1
                });
                // Hundredths are enough.
                (at as u32, (worth * 100.0).round() / 100.0)
            })
            .collect();
        self.rows.push((now_ms, row));
        let mut hour = i64::MIN;
        self.rows.retain(|(t, _)| {
            let first_of_hour = t.div_euclid(HOUR_MS) != hour;
            hour = t.div_euclid(HOUR_MS);
            now_ms - t <= FINE_FOR_MS || (first_of_hour && now_ms - t <= KEEP_FOR_MS)
        });
        true
    }

    /// `wallets` against their records nearest to `from_ms`. A wallet with no record is left out:
    /// it has nothing to be compared with yet. `None` when none has.
    fn compare(&self, wallets: &BTreeMap<String, f64>, from_ms: i64) -> Option<Compared> {
        let first_ms = self.rows.first().map(|(t, _)| *t);
        // Wallet number -> (how far from the time asked for, its worth).
        let mut nearest: HashMap<u32, (i64, f64)> = HashMap::new();
        for (t, row) in &self.rows {
            let off = (t - from_ms).abs();
            for &(at, worth) in row {
                let entry = nearest.entry(at).or_insert((off, worth));
                if off < entry.0 {
                    *entry = (off, worth);
                }
            }
        }
        let (mut now, mut was, mut any) = (0.0, 0.0, false);
        for (key, worth) in wallets {
            let record = self.keys.iter().position(|k| k == key).and_then(|at| nearest.get(&(at as u32)));
            if let Some((_, then)) = record {
                now += worth;
                was += then;
                any = true;
            }
        }
        any.then_some(Compared { now, was: Some(was), first_ms })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wallets(of: &[(&str, f64)]) -> BTreeMap<String, f64> {
        of.iter().map(|(key, worth)| ((*key).to_owned(), *worth)).collect()
    }

    const T0: i64 = 1_798_000_200_000 / EVERY_MS * EVERY_MS;

    #[test]
    fn a_change_is_counted_wallet_by_wallet() {
        let mut log = Log::default();
        assert!(log.write(&wallets(&[("binance", 1_000.0), ("bybit", 500.0)]), T0));
        assert!(!log.write(&wallets(&[("binance", 1_001.0)]), T0 + 5 * MINUTE_MS), "one row a quarter");
        assert!(log.write(&wallets(&[("binance", 1_100.0), ("bybit", 500.0)]), T0 + EVERY_MS));
        // Bybit's core is off and an OKX one was added: neither is a gain or a loss.
        let now = wallets(&[("binance", 1_050.0), ("okx", 9_000.0)]);
        let compared = log.compare(&now, T0).unwrap();
        assert_eq!((compared.now, compared.was), (1_050.0, Some(1_000.0)));
        assert_eq!(result(1_050.0, 1_000.0, 0.0), Some(Change { usdt: 50.0, pct: Some(5.0) }));
        assert_eq!(log.compare(&wallets(&[("okx", 9_000.0)]), T0), None);
    }

    #[test]
    fn the_record_nearest_to_the_start_is_taken() {
        let mut log = Log::default();
        for (hours, worth) in [(0, 100.0), (10, 200.0), (30, 300.0)] {
            assert!(log.write(&wallets(&[("w", worth)]), T0 + hours * HOUR_MS));
        }
        let was = |hours: i64| log.compare(&wallets(&[("w", 0.0)]), T0 + hours * HOUR_MS).unwrap().was;
        assert_eq!((was(1), was(9), was(19), was(21), was(99)), (Some(100.0), Some(200.0), Some(200.0), Some(300.0), Some(300.0)));
    }

    #[test]
    fn before_the_first_record_the_closed_trades_stand_in() {
        // 1 000 at the first record after 120 made since the month began; 1 030 now.
        let change = result(1_030.0, 1_000.0, 120.0).unwrap();
        assert_eq!(change.usdt, 150.0);
        assert!((change.pct.unwrap() - 150.0 / 880.0 * 100.0).abs() < 1e-9);
        assert_eq!(result(0.0, 0.0, 0.0), None);
    }

    #[test]
    fn old_records_thin_out_and_go() {
        let mut log = Log::default();
        for quarter in 0..45 * 24 * 4 {
            log.write(&wallets(&[("w", quarter as f64)]), T0 + quarter * EVERY_MS);
        }
        let last = log.rows.last().unwrap().0;
        assert!(last - log.rows[0].0 <= KEEP_FOR_MS && last - log.rows[0].0 > KEEP_FOR_MS - DAY_MS);
        assert!(log.rows.len() < 38 * 24 + 2 * 24 * 4 + 10, "{}", log.rows.len());
        // The first of the month can still be found to the hour.
        let month = last - 30 * DAY_MS;
        assert!(log.rows.iter().any(|(t, _)| (t - month).abs() <= HOUR_MS / 2));
        // A clock that was ahead and is set back does not stop the records.
        assert!(log.write(&wallets(&[("w", 1.0)]), last - 3 * DAY_MS));
    }
}
