//! Where a trade closed in parts: every part's time and price, for the chart's exit marks.
//!
//! moon-core notes each part of an exit as it happens while a core is connected (its
//! `db::exit_fills`) and ties them to the report's row by the row's UID once the trade is closed.
//! The report itself knows only the average exit. What was noted is squared with it here, the way
//! MoonTerminal does for its own chart: the parts add up to the report's quantity and average, and
//! a part at a price the market did not trade at then drops the whole set, leaving the one average
//! exit. A trade closed before the app or the gateway watched it has no parts, and stays as it was.

use std::collections::{HashMap, HashSet};

use moon_core::market::kline_cache::KlineCache;

const MINUTE_MS: i64 = 60_000;
/// Parts of one price this close together are one mark.
const SAME_MOMENT_MS: i64 = 1_000;
/// The most marks one trade gets; more parts than that are joined with their neighbours.
const MOST: usize = 40;

/// One part of an exit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Part {
    pub t_ms: i64,
    pub price: f64,
    pub qty: f64,
}

/// A closed trade as the report has it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Closed {
    pub uid: i64,
    pub qty: f64,
    pub average: f64,
    pub close_ms: i64,
}

/// The candles a part's price is checked against: the cache kept on disk, the exchange and the
/// market its rows are filed under, and the market's price step.
pub(crate) struct Candles {
    pub cache: KlineCache,
    pub exchange: String,
    pub market: String,
    pub tick: f64,
}

/// The exit parts of `trades` on one core, by the report's UID; only trades closed in two or more.
pub(crate) fn parts(core: u64, trades: &[Closed], candles: Option<&Candles>, now_ms: i64) -> HashMap<i64, Vec<(i64, f64)>> {
    let uids: Vec<i64> = trades.iter().map(|t| t.uid).collect();
    let mut noted = match moon_core::db::exit_fills::read_many(core, &uids) {
        Ok(noted) => noted,
        Err(e) => {
            log::debug!("части выходов: {e}");
            return HashMap::new();
        }
    };
    let mut found: Vec<(i64, Vec<Part>)> = trades
        .iter()
        .filter_map(|trade| {
            let noted: Vec<Part> = noted
                .remove(&trade.uid)?
                .iter()
                .map(|f| Part { t_ms: f.t_ms, price: f.price, qty: f.qty })
                .collect();
            let whole = squared(noted, trade);
            (whole.len() > 1).then_some((trade.uid, whole))
        })
        .collect();
    if let Some(candles) = candles.filter(|_| !found.is_empty()) {
        let minutes = minutes_of(candles, &found, now_ms);
        found.retain(|(_, parts)| parts.iter().all(|part| possible(part, &minutes, candles.tick)));
    }
    found
        .into_iter()
        .map(|(uid, parts)| (uid, marks(&parts)))
        .filter(|(_, marks)| marks.len() > 1)
        .collect()
}

/// The noted parts in time order, made to add up to the report: what was not noted, or was noted
/// over the report's quantity, goes into the last part, whose price is what the average leaves.
/// Empty when that is no price at all.
fn squared(mut noted: Vec<Part>, trade: &Closed) -> Vec<Part> {
    if noted.is_empty() || !(trade.qty > 0.0 && trade.average > 0.0) {
        return Vec::new();
    }
    noted.sort_by_key(|part| part.t_ms);
    let mut left = trade.qty;
    let mut value = trade.qty * trade.average;
    let mut last_ms = trade.close_ms;
    let mut whole = Vec::with_capacity(noted.len() + 1);
    for part in noted {
        // The part that closes the trade, but for rounding: its own time, the remainder's price.
        if left - part.qty < trade.qty * 1e-4 {
            last_ms = part.t_ms;
            break;
        }
        left -= part.qty;
        value -= part.price * part.qty;
        whole.push(part);
    }
    whole.push(Part { t_ms: last_ms, price: value / left, qty: left });
    let sound = whole.iter().all(|p| p.price.is_finite() && p.price > 0.0 && p.qty.is_finite() && p.qty > 0.0);
    if sound { whole } else { Vec::new() }
}

/// The low and high of every finished minute the parts fall in, where the cache has it.
fn minutes_of(candles: &Candles, found: &[(i64, Vec<Part>)], now_ms: i64) -> HashMap<i64, (f64, f64)> {
    let asked: HashSet<i64> = found
        .iter()
        .flat_map(|(_, parts)| parts)
        .map(|part| minute(part.t_ms))
        .filter(|at| at + MINUTE_MS <= now_ms)
        .collect();
    let (Some(from), Some(to)) = (asked.iter().min().copied(), asked.iter().max().copied()) else {
        return HashMap::new();
    };
    candles
        .cache
        .read_minute_range(&candles.exchange, &candles.market, from, to, asked)
        .unwrap_or_default()
        .iter()
        .filter(|c| c.low > 0.0 && c.low <= c.high && c.high.is_finite())
        .map(|c| (c.t_open_ms as i64, (f64::from(c.low), f64::from(c.high))))
        .collect()
}

fn minute(t_ms: i64) -> i64 {
    t_ms.div_euclid(MINUTE_MS) * MINUTE_MS
}

/// Whether the market traded at the part's price in its minute, give or take a price step. A
/// minute that is not known says nothing against it.
fn possible(part: &Part, minutes: &HashMap<i64, (f64, f64)>, tick: f64) -> bool {
    minutes.get(&minute(part.t_ms)).is_none_or(|&(low, high)| {
        // Candles are kept in single precision: compare no finer than that.
        let slack = tick.max(0.0) + part.price * 1e-6;
        part.price + slack >= low && part.price - slack <= high
    })
}

/// Times and prices to mark: parts of one price at one moment joined, and no more than [`MOST`].
fn marks(parts: &[Part]) -> Vec<(i64, f64)> {
    let mut joined: Vec<Part> = Vec::with_capacity(parts.len());
    for part in parts {
        match joined.last_mut() {
            Some(last) if part.t_ms - last.t_ms <= SAME_MOMENT_MS && (part.price - last.price).abs() <= last.price * 1e-7 => {
                last.t_ms = part.t_ms;
                last.qty += part.qty;
            }
            _ => joined.push(*part),
        }
    }
    joined
        .chunks(joined.len().div_ceil(MOST).max(1))
        .filter_map(|some| {
            let qty: f64 = some.iter().map(|p| p.qty).sum();
            let price = some.iter().map(|p| p.price * p.qty).sum::<f64>() / qty;
            Some((some.last()?.t_ms, price))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(t_ms: i64, price: f64, qty: f64) -> Part {
        Part { t_ms, price, qty }
    }

    fn closed(qty: f64, average: f64) -> Closed {
        Closed { uid: 7, qty, average, close_ms: 9_000 }
    }

    #[test]
    fn parts_add_up_to_the_report() {
        // 30 % at 110, 50 % at 120, the rest at 100: all of it noted.
        let noted = vec![part(1_000, 110.0, 3.0), part(5_000, 100.0, 2.0), part(3_000, 120.0, 5.0)];
        let whole = squared(noted, &closed(10.0, 113.0));
        assert_eq!(whole.iter().map(|p| p.t_ms).collect::<Vec<_>>(), [1_000, 3_000, 5_000]);
        assert!((whole[2].price - 100.0).abs() < 1e-9 && (whole[2].qty - 2.0).abs() < 1e-9);

        // The last part was missed: it closed when the report says, at what the average leaves.
        let whole = squared(vec![part(1_000, 110.0, 3.0), part(3_000, 120.0, 5.0)], &closed(10.0, 113.0));
        assert_eq!(whole[2].t_ms, 9_000);
        assert!((whole[2].price - 100.0).abs() < 1e-9);
    }

    #[test]
    fn what_does_not_fit_the_report_is_left_out() {
        assert!(squared(Vec::new(), &closed(10.0, 113.0)).is_empty());
        assert!(squared(vec![part(1_000, 110.0, 3.0)], &closed(0.0, 113.0)).is_empty());
        // The average leaves the last part a price below zero.
        assert!(squared(vec![part(1_000, 500.0, 9.0)], &closed(10.0, 113.0)).is_empty());
        // One part is the whole trade: one exit, the report's.
        assert_eq!(squared(vec![part(1_000, 113.0, 10.0)], &closed(10.0, 113.0)).len(), 1);
    }

    #[test]
    fn a_price_the_minute_did_not_see_is_impossible() {
        let minutes = HashMap::from([(60_000, (100.0, 101.0))]);
        assert!(possible(&part(61_000, 100.5, 1.0), &minutes, 0.1));
        assert!(possible(&part(61_000, 101.1, 1.0), &minutes, 0.1), "a step of rounding");
        assert!(!possible(&part(61_000, 103.0, 1.0), &minutes, 0.1));
        assert!(possible(&part(200_000, 103.0, 1.0), &minutes, 0.1), "an unknown minute");
    }

    #[test]
    fn parts_of_one_moment_are_one_mark_and_marks_are_few() {
        let burst = [part(1_000, 110.0, 1.0), part(1_200, 110.0, 1.0), part(9_000, 110.0, 1.0)];
        assert_eq!(marks(&burst), [(1_200, 110.0), (9_000, 110.0)]);
        let many: Vec<Part> = (0..500).map(|i| part(i * 10_000, 100.0 + i as f64, 1.0)).collect();
        let few = marks(&many);
        assert!(few.len() <= MOST);
        assert_eq!(few.last().map(|(t, _)| *t), Some(4_990_000));
    }
}
