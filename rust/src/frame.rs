//! One chart frame from its data: the stretch of time a request shows, the price window it
//! spans, and the picture.
//!
//! The data comes from two places and is drawn alike. Opened on the cores, the engine gathers it
//! from the market source on the phone. Opened «через станцию», the gateway on the station
//! gathers it and the phone keeps what it sent ([`crate::gateway::charts`]); the picture is drawn
//! on the phone either way, so sliding and stretching it never waits on the network.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult, ChartRequest};
use crate::chart::{self, ChartData, PriceWindow, Scale, View};

/// A chart: its core and market.
pub type ChartKey = (u64, String);

/// The narrowest and the widest time window a chart shows.
pub const MIN_SPAN_MS: i64 = 5_000;
pub const MAX_SPAN_MS: i64 = 12 * 3_600_000;

/// How fast the learnt clock lead eases back, ms per second: slow enough that the chart's right
/// edge never visibly slows, fast enough to follow a clock that was corrected.
const LEAD_EASE_PER_S: f64 = 15.0;

/// The stretch of time one frame shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// This device's clock.
    pub now: i64,
    /// The clock moved by how far the exchange's runs ahead of it.
    pub present: i64,
    pub span: i64,
    /// The window follows the present.
    pub live: bool,
    pub from_ms: i64,
    pub to_ms: i64,
}

impl Timing {
    /// How far before the window the trades are wanted from: the rolling volume at its left
    /// edge sums the trades that came just before it.
    pub fn lead_ms(&self) -> i64 {
        chart::volume_interval_ms(self.span)
    }
}

/// What a frame's reply says beside the picture's own figures: the engine's, or the station's.
#[derive(Clone, Debug, Default)]
pub struct Beside {
    /// `spot`, `futures`, `quarterly`, or empty while the core has not said.
    pub kind: String,
    pub leverage: Value,
    /// How far the price ranged over 3 h, 1 h and 15 min.
    pub vola: Value,
}

/// What the charts keep between frames: each chart's price window, eased from frame to frame,
/// and each core's clock lead.
#[derive(Default)]
pub struct Frames {
    windows: Mutex<HashMap<(ChartKey, u8), (PriceWindow, Instant)>>,
    leads: Mutex<HashMap<u64, (f64, Instant)>>,
}

/// Refuse a request no frame can be drawn for.
pub fn check(request: &ChartRequest, pixels: &[u8]) -> ApiResult<()> {
    let (width, height) = (request.width, request.height);
    let bytes = u64::from(width) * u64::from(height) * 4;
    if !(64..=8192).contains(&width) || !(64..=8192).contains(&height) {
        return Err(ApiError::new("bad_request", "width and height must be 64..=8192"));
    }
    if pixels.len() as u64 != bytes {
        return Err(ApiError::new(
            "bad_request",
            format!("the buffer holds {} bytes, the frame needs {bytes}", pixels.len()),
        ));
    }
    if request.market.trim().is_empty() {
        return Err(ApiError::new("bad_request", "no market"));
    }
    Ok(())
}

impl Frames {
    /// How far the core's exchange clock runs ahead of this device's, in milliseconds: raised at
    /// once to what a trade shows, then eased back by [`LEAD_EASE_PER_S`] a second, so the
    /// chart's present moves at the device clock's own even pace.
    pub fn clock_lead(&self, core: u64, observed: Option<i64>) -> i64 {
        let mut leads = self.leads.lock().unwrap_or_else(|e| e.into_inner());
        let (lead, at) = leads.entry(core).or_insert((0.0, Instant::now()));
        let eased = (*lead - at.elapsed().as_secs_f64() * LEAD_EASE_PER_S).max(0.0);
        *lead = match observed {
            Some(o) if (o as f64) > eased => o as f64,
            _ => eased,
        };
        *at = Instant::now();
        *lead as i64
    }

    /// The stretch of time `request` shows at `now`.
    ///
    /// "The present" is this device's clock moved by how far the exchange's clock runs ahead of
    /// it, so the newest trades do not fall off the right edge. The lead is learnt from the
    /// trades and kept, easing back slowly: taking the newest trade's time itself made the chart
    /// stand still between trades and leap when one came.
    ///
    /// Args:
    ///     exchange: Whether the market runs on an exchange's clock (a real market with its
    ///         data at hand); the demo's runs on this device's.
    ///     newest_trade_ms: The time of the market's newest trade, which the lead is learnt from.
    pub fn timing(&self, request: &ChartRequest, now: i64, exchange: bool, newest_trade_ms: Option<i64>) -> Timing {
        let span = request.span_ms.clamp(MIN_SPAN_MS, MAX_SPAN_MS);
        let live = request.end_ms.is_none();
        let mut present = now;
        if live && exchange {
            let observed = newest_trade_ms.map(|newest| newest - now).filter(|lead| *lead > 0 && *lead < 600_000);
            present = now + self.clock_lead(request.core, observed);
        }
        // Following the present leaves a tenth of the window empty on the right, as the
        // terminal does, so the last trade is not drawn against the order book's edge.
        let to_ms = request.end_ms.unwrap_or(present + span / 10);
        Timing { now, present, span, live, from_ms: to_ms - span, to_ms }
    }

    /// Draw the frame of `data` into `pixels`.
    ///
    /// A line the finger holds is put where the finger is first, captioned for that price. The
    /// prices the plot spans are fitted, or the chosen share of the price, eased from the window
    /// this chart's last frame used over the time since that frame; following the present it is
    /// centred on the middle of the spread.
    pub fn draw(
        &self,
        request: &ChartRequest,
        timing: &Timing,
        data: &mut ChartData,
        beside: &Beside,
        pixels: &mut [u8],
    ) -> ApiResult<Value> {
        let (width, height) = (request.width, request.height);
        // One market shown in two areas has a price window in each.
        let key: (ChartKey, u8) = ((request.core, request.market.trim().to_string()), request.pane);
        if let Some(drag) = &request.drag {
            let tick = data.captions.price_tick;
            if let Some(line) = data.lines.iter_mut().find(|line| line.uid == drag.uid.0 && line.role == drag.role) {
                if drag.price.is_finite() && drag.price > 0.0 {
                    line.moved_to(drag.price, tick);
                }
            }
        }
        let scale = match request.scale_pct {
            Some(percent) if percent > 0.0 => Scale::Percent(percent.clamp(0.01, 10_000.0)),
            _ => Scale::Auto,
        };
        let visible = chart::visible_span(&data.ticks, &data.candles, &data.lines, timing.from_ms, timing.to_ms);
        let centre = chart::spread_middle(&data.book, data.last_price).or(data.last_price);
        let window = {
            let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
            if windows.len() > 64 {
                windows.clear();
            }
            let before = windows.get(&key).copied();
            let elapsed = before.map_or(1.0, |(_, at)| at.elapsed().as_secs_f64());
            let fitted = chart::fit_price(
                before.map(|(window, _)| window),
                visible,
                centre.map(f64::from),
                scale,
                timing.live,
                elapsed,
                request.center,
            );
            match fitted {
                Some(window) => windows.insert(key.clone(), (window, Instant::now())),
                None => windows.remove(&key),
            };
            fitted
        };
        let (lo, hi) = window.map_or((0.0, 0.0), |window| (window.lo(), window.hi()));

        let view = View {
            width,
            height,
            scale: request.scale,
            from_ms: timing.from_ms,
            to_ms: timing.to_ms,
            now_ms: timing.now,
            tz_offset_min: request.tz_offset_min.clamp(-900, 900),
            price_lo: lo,
            price_hi: hi,
            scale_badge: window
                .filter(|w| w.center > 0.0)
                .map(|w| percent_text(w.range / w.center * 100.0)),
            cursor: request.cursor.map(|[x, y]| (x, y)),
            book_marks: request.book_marks,
            take_flash_pct: request.take_flash_pct.filter(|p| p.is_finite() && *p > 0.0),
            light: request.light,
            left_inset: request.left_inset.clamp(0.0, width as f32 / 2.0),
            grid: request.grid,
        };
        let mut meta = chart::render(data, &view, pixels)
            .ok_or_else(|| ApiError::new("internal", "the frame was not drawn"))?;
        meta["live"] = json!(timing.live);
        meta["span_ms"] = json!(timing.span);
        meta["now_ms"] = json!(timing.now);
        meta["book"] = json!(data.book.len());
        meta["scale_pct"] = json!(window.filter(|w| w.center > 0.0).map(|w| w.range / w.center * 100.0));
        meta["price_tick"] = json!(data.captions.price_tick);
        meta["kind"] = json!(beside.kind);
        meta["leverage"] = beside.leverage.clone();
        meta["vola"] = beside.vola.clone();
        Ok(meta)
    }
}

/// A scale the way the terminal's badge prints it: whole percents, finer under ten.
fn percent_text(percent: f64) -> String {
    if percent >= 10.0 {
        format!("{percent:.0}%")
    } else if percent >= 1.0 {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.2}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(end_ms: Option<i64>) -> ChartRequest {
        serde_json::from_value(json!({
            "core": 1, "market": "BTCUSDT", "width": 320, "height": 200, "span_ms": 60_000, "end_ms": end_ms,
        }))
        .unwrap()
    }

    #[test]
    fn a_live_window_leads_the_present_and_a_held_one_stands() {
        let frames = Frames::default();
        // Followed live with no trade to learn from: the device's clock, a tenth of room ahead.
        let live = frames.timing(&request(None), 1_000_000, true, None);
        assert_eq!((live.present, live.to_ms, live.from_ms, live.live), (1_000_000, 1_006_000, 946_000, true));
        // A trade two seconds ahead of the clock moves the present there.
        let ahead = frames.timing(&request(None), 1_000_000, true, Some(1_002_000));
        assert_eq!(ahead.present, 1_002_000);
        // The lead learnt stays, a moment later, though the newest trade now reads behind.
        let kept = frames.timing(&request(None), 1_000_000, true, Some(999_000)).present;
        assert!((1_001_900..=1_002_000).contains(&kept), "{kept}");
        // The demo's market runs on this device's clock.
        assert_eq!(frames.timing(&request(None), 1_000_000, false, Some(1_002_000)).present, 1_000_000);
        // A trade behind the clock, or absurdly far ahead, teaches nothing.
        let frames = Frames::default();
        assert_eq!(frames.timing(&request(None), 1_000_000, true, Some(999_000)).present, 1_000_000);
        assert_eq!(frames.timing(&request(None), 1_000_000, true, Some(1_000_000 + 700_000)).present, 1_000_000);
        // A window the user holds in the past is where they put it, whatever the trades say.
        let held = frames.timing(&request(Some(500_000)), 1_000_000, true, Some(1_002_000));
        assert_eq!((held.to_ms, held.from_ms, held.live), (500_000, 440_000, false));
    }
}
