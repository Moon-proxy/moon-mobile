//! The markets a station keeps trades of around the clock, so that their charts open on ticks.
//!
//! A core hands out the past as candles alone: a market's trades are had only from the moment its
//! trade stream is on, and the engine streams a market while its chart is drawn. So a chart opened
//! for the first time shows candles, and ticks from that minute on. A watched market is streamed
//! whether or not anybody looks, and the last hour of its trades is held: its chart opens on an
//! hour of ticks. The trades are had from the moment a market joins the list — never from before.
//!
//! The list is the owner's, at most [`MOST`] markets, and it is kept in the data folder: it is
//! the station's, where the engine runs day and night, and not one phone's.
//!
//! Memory is what it costs, and a station may have little of it. A market's held trades are
//! bounded twice — the last [`BACK_MS`], and no more than [`TICKS_MAX`] of them, 24 bytes each —
//! and when the host runs low on free memory ([`LOW_FREE_MB`]) they are cut in half at every
//! pass until it has room again.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::frame::ChartKey;

/// The most markets watched at once.
pub const MOST: usize = 30;
/// How far back a watched market's trades are held while its chart is not drawn.
pub const BACK_MS: i64 = 3_600_000;
/// The most trades held for one watched market while its chart is not drawn.
pub const TICKS_MAX: usize = 200_000;
/// How often the trades the rings gathered are taken into the held ones. A ring holds a few
/// thousand trades on a host with little memory, and a busy market fills that in well under a
/// minute.
pub const DRAIN_EVERY: Duration = Duration::from_secs(5);
/// With less free memory than this on the host, the held trades are cut.
pub const LOW_FREE_MB: u64 = 64;
/// Beside the held trades, the market's own trade ring in the core's library: a few ten thousand
/// trades of 16 bytes on a host with little memory.
const RING_BYTES: usize = 512 * 1024;

/// The most memory one watched market takes while its chart is not drawn: its held trades at
/// their cap, `tick` bytes each, and the ring they are drained from.
pub fn coin_most_bytes(tick: usize) -> usize {
    TICKS_MAX * tick + RING_BYTES
}
/// The status says memory was low for this long after it last was.
const LOW_SHOWN_FOR: Duration = Duration::from_secs(600);

const FILE: &str = "watch.json";

#[derive(Serialize, Deserialize)]
struct Item {
    core: u64,
    market: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    charts: Vec<Item>,
}

/// The watched markets, in the order they were chosen, and when memory last ran low.
pub struct Watch {
    file: Option<PathBuf>,
    list: Mutex<Vec<ChartKey>>,
    low: Mutex<Option<Instant>>,
}

impl Watch {
    /// The list kept in `dir`; empty when there is none yet or it cannot be read.
    pub fn open(dir: Option<&Path>) -> Self {
        let file = dir.map(|dir| dir.join(FILE));
        let list = file
            .as_ref()
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str::<Saved>(&text).ok())
            .map(|saved| tidy(saved.charts.into_iter().map(|item| (item.core, item.market))))
            .unwrap_or_default();
        Self { file, list: Mutex::new(list), low: Mutex::new(None) }
    }

    pub fn list(&self) -> Vec<ChartKey> {
        self.list.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Replace the list and keep it. The list in force is the tidied one, returned.
    ///
    /// Errors:
    ///     The file could not be written: the list is then left as it was.
    pub fn set(&self, charts: Vec<ChartKey>) -> Result<Vec<ChartKey>, String> {
        let charts = tidy(charts);
        if let Some(file) = &self.file {
            let saved = Saved {
                charts: charts.iter().map(|(core, market)| Item { core: *core, market: market.clone() }).collect(),
            };
            let text = serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())?;
            std::fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        *self.list.lock().unwrap_or_else(|e| e.into_inner()) = charts.clone();
        Ok(charts)
    }

    /// Memory ran low just now and the held trades were cut.
    pub fn note_low(&self) {
        *self.low.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    /// Whether memory ran low a short while ago: the histories are shorter than the list promises.
    pub fn was_low(&self) -> bool {
        self.low.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|at| at.elapsed() < LOW_SHOWN_FOR)
    }
}

/// The list as it is kept: names trimmed, nameless ones dropped, no market twice, the first
/// [`MOST`] in the order given.
pub fn tidy(charts: impl IntoIterator<Item = ChartKey>) -> Vec<ChartKey> {
    let mut kept: Vec<ChartKey> = Vec::new();
    for (core, market) in charts {
        let key = (core, market.trim().to_string());
        if key.1.is_empty() || kept.contains(&key) {
            continue;
        }
        if kept.len() == MOST {
            break;
        }
        kept.push(key);
    }
    kept
}

/// How many of a market's `held` trades stay when the host is low on memory: the newer half.
pub fn cut_when_low(held: usize) -> usize {
    held / 2
}

/// The host's memory and this process's share of it, in megabytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Memory {
    /// What this process holds (its resident set).
    pub used_mb: u64,
    /// What the host could still give without swapping.
    pub free_mb: u64,
    pub total_mb: u64,
}

/// The memory figures, where the system tells them (Linux: `/proc`); `None` elsewhere.
pub fn memory() -> Option<Memory> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    memory_of(&info, &status)
}

fn memory_of(meminfo: &str, status: &str) -> Option<Memory> {
    Some(Memory {
        used_mb: kb_of(status, "VmRSS:")? / 1024,
        free_mb: kb_of(meminfo, "MemAvailable:")? / 1024,
        total_mb: kb_of(meminfo, "MemTotal:")? / 1024,
    })
}

/// The kilobytes on the line of a `/proc` listing that starts with `key`.
fn kb_of(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| line.strip_prefix(key)?.split_whitespace().next()?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::{cut_when_low, kb_of, memory_of, tidy, Memory, Watch, MOST};

    #[test]
    fn the_list_is_trimmed_deduped_and_capped() {
        let key = |core: u64, market: &str| (core, market.to_string());
        let list = tidy([key(1, " BTCUSDT "), key(1, "BTCUSDT"), key(2, "BTCUSDT"), key(1, "  "), key(1, "@151")]);
        assert_eq!(list, [key(1, "BTCUSDT"), key(2, "BTCUSDT"), key(1, "@151")]);
        // One market of one core once; the same market of another core is another chart.
        let many = tidy((0..100).map(|n| (1, format!("COIN{n}USDT"))));
        assert_eq!(many.len(), MOST);
        assert_eq!(many[0].1, "COIN0USDT", "the first chosen are the ones kept");
    }

    #[test]
    fn the_list_outlives_the_engine() {
        let dir = std::env::temp_dir().join(format!("mm-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let watch = Watch::open(Some(&dir));
        assert!(watch.list().is_empty(), "no file yet");
        let set = watch.set(vec![(7, "ETHUSDT".into()), (7, "ETHUSDT".into()), (9, "@151".into())]).unwrap();
        assert_eq!(set.len(), 2);
        // A station that restarts reads the same list.
        assert_eq!(Watch::open(Some(&dir)).list(), set);
        watch.set(Vec::new()).unwrap();
        assert!(Watch::open(Some(&dir)).list().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn memory_is_read_from_the_systems_own_listing() {
        let meminfo = "MemTotal:         989432 kB\nMemFree:           61234 kB\nMemAvailable:     412672 kB\n";
        let status = "Name:\tmoonmobile-gate\nVmPeak:\t  300000 kB\nVmRSS:\t  143360 kB\nThreads:\t12\n";
        assert_eq!(memory_of(meminfo, status), Some(Memory { used_mb: 140, free_mb: 403, total_mb: 966 }));
        assert_eq!(kb_of(meminfo, "MemFree:"), Some(61_234));
        assert_eq!(memory_of("MemTotal: 1 kB\n", status), None, "no figure rather than a wrong one");
        // Low on memory, a market keeps the newer half of its trades at each pass.
        assert_eq!((cut_when_low(200_000), cut_when_low(1), cut_when_low(0)), (100_000, 0, 0));
    }
}
