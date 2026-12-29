//! A chart through the station: the gateway sends what the chart draws, the phone keeps it and
//! draws the frames itself.
//!
//! A frame is drawn many times a second and must not wait on the network, so the phone draws
//! from its own copy of the chart's data ([`Charts::frame`]) and a poller keeps the copy fresh
//! ([`Charts::poll`]): several times a second it tells the gateway what it holds, and the gateway
//! answers with what is new.
//!
//! What is new is small. A history (trades, candles, the mark line, liquidations) grows at its
//! end and is otherwise still: the phone names the stretch it holds with a count and a sum of
//! its entries ([`Have`]), and when the gateway's own entries of that stretch count and sum the
//! same, it sends only what lies outside the stretch. When they do not — a late trade arrived, a
//! candle was corrected — it sends the whole history again, so the phone's copy cannot stay
//! wrong. The order book changes anywhere at any time: the gateway remembers the book it last
//! sent on the link and sends the levels that differ. Lines, texts and figures are sent whole.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{ok, ApiError, ChartRequest};
use crate::chart::{BookLevel, Candle, Captions, ChartData, LineRole, OrderLine, TickPoint};
use crate::engine::{ChartAsk, Gathered};
use crate::frame::{Beside, ChartKey, Frames};
use crate::reports::TradeMark;

// ---------------------------------------------------------------------------------------------
// Bytes

/// A reply being written: numbers little-endian, a text as its length and bytes.
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn bool(&mut self, v: bool) {
        self.0.push(u8::from(v));
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn f64(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn rgb(&mut self, v: [u8; 3]) {
        self.0.extend_from_slice(&v);
    }

    fn text(&mut self, v: &str) {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v.as_bytes());
    }

    fn opt<T>(&mut self, v: Option<T>, put: impl FnOnce(&mut Self, T)) {
        match v {
            Some(v) => {
                self.u8(1);
                put(self, v);
            }
            None => self.u8(0),
        }
    }

    /// One part of a reply: its tag, its length, and what `write` puts in it.
    fn section(&mut self, tag: u8, write: impl FnOnce(&mut Out)) {
        self.u8(tag);
        let at = self.0.len();
        self.u32(0);
        write(self);
        let len = (self.0.len() - at - 4) as u32;
        self.0[at..at + 4].copy_from_slice(&len.to_le_bytes());
    }
}

/// A reply being read.
struct In<'a>(&'a [u8]);

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(bad("the chart data ends early"));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> io::Result<bool> {
        Ok(self.u8()? != 0)
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn i64(&mut self) -> io::Result<i64> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    fn f64(&mut self) -> io::Result<f64> {
        Ok(f64::from_le_bytes(self.array()?))
    }

    fn rgb(&mut self) -> io::Result<[u8; 3]> {
        self.array()
    }

    fn text(&mut self) -> io::Result<String> {
        let len = self.u32()? as usize;
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| bad("a text is not UTF-8"))
    }

    fn opt<T>(&mut self, get: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<Option<T>> {
        Ok(if self.u8()? != 0 { Some(get(self)?) } else { None })
    }
}

/// FNV-1a over `bytes`, stirred: the same on both ends and across builds.
fn hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        h ^= u64::from(*byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // Entries that differ in one bit must not sum alike.
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

// ---------------------------------------------------------------------------------------------
// Histories: trades, candles, the mark line, liquidations

/// One entry of a history.
trait Rec: Copy {
    /// Bytes on the wire.
    const SIZE: usize;
    /// Its time, Unix ms: what the history is ordered by.
    fn t(&self) -> i64;
    fn put(&self, out: &mut Vec<u8>);
    fn get(bytes: &[u8]) -> Self;
}

fn le_i64(bytes: &[u8]) -> i64 {
    i64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8]))
}

fn le_f32(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]))
}

impl Rec for TickPoint {
    const SIZE: usize = 17;

    fn t(&self) -> i64 {
        self.t_ms
    }

    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.t_ms.to_le_bytes());
        out.extend_from_slice(&self.price.to_le_bytes());
        out.extend_from_slice(&self.qty.to_le_bytes());
        out.push(u8::from(self.buy));
    }

    fn get(b: &[u8]) -> Self {
        TickPoint { t_ms: le_i64(b), price: le_f32(&b[8..]), qty: le_f32(&b[12..]), buy: b[16] != 0 }
    }
}

impl Rec for Candle {
    const SIZE: usize = 36;

    fn t(&self) -> i64 {
        self.t_ms
    }

    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.t_ms.to_le_bytes());
        out.extend_from_slice(&self.tf_ms.to_le_bytes());
        for v in [self.open, self.high, self.low, self.close, self.volume] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn get(b: &[u8]) -> Self {
        Candle {
            t_ms: le_i64(b),
            tf_ms: le_i64(&b[8..]),
            open: le_f32(&b[16..]),
            high: le_f32(&b[20..]),
            low: le_f32(&b[24..]),
            close: le_f32(&b[28..]),
            volume: le_f32(&b[32..]),
        }
    }
}

/// A point of the mark line.
impl Rec for (i64, f32) {
    const SIZE: usize = 12;

    fn t(&self) -> i64 {
        self.0
    }

    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0.to_le_bytes());
        out.extend_from_slice(&self.1.to_le_bytes());
    }

    fn get(b: &[u8]) -> Self {
        (le_i64(b), le_f32(&b[8..]))
    }
}

/// How many entries, and the sum of their hashes: equal for equal sets, whatever their order.
fn tally<'a, R: Rec + 'a>(entries: impl Iterator<Item = &'a R>) -> (u32, u64) {
    let mut bytes = Vec::with_capacity(R::SIZE);
    let (mut n, mut sum) = (0u32, 0u64);
    for entry in entries {
        bytes.clear();
        entry.put(&mut bytes);
        n = n.wrapping_add(1);
        sum = sum.wrapping_add(hash(&bytes));
    }
    (n, sum)
}

/// What the phone holds of a history: over the times `[lo, cut)`, `n` entries that sum to `sum`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Have {
    pub lo: i64,
    pub cut: i64,
    pub n: u32,
    pub sum: u64,
}

/// The phone's claim on a history it holds from `lo` on.
///
/// The newest `guard_ms` of it are left out of the claim and so sent again every time: that is
/// where a history still changes (a trade that arrives late, the candle being built).
///
/// Args:
///     end: Entries from this time on are not claimed either: past what is being asked for.
fn claim<R: Rec>(held: &[R], lo: i64, end: i64, guard_ms: i64) -> Option<Have> {
    let newest = held.iter().map(Rec::t).max()?;
    let cut = newest.saturating_sub(guard_ms).min(end);
    if cut <= lo {
        return None;
    }
    let (n, sum) = tally(held.iter().filter(|entry| entry.t() >= lo && entry.t() < cut));
    Some(Have { lo, cut, n, sum })
}

/// A history sent whole.
const WHOLE: u8 = 0;
/// What lies outside the stretch the phone holds.
const OUTSIDE: u8 = 1;

/// Write a history for a phone that holds `have` of it.
///
/// Args:
///     view: This side's entries, in time order.
///     floor: Entries older than this are not handed out: older than this side keeps
///         (`engine::Floors`), or than the stretch asked for.
///     end: Nor those from this time on: past the stretch asked for.
fn history_out<R: Rec>(out: &mut Out, view: &[R], floor: i64, end: i64, have: Option<&Have>) {
    let ours = || view.iter().filter(move |entry| entry.t() >= floor && entry.t() < end);
    let put = |out: &mut Out, entry: &R| entry.put(&mut out.0);
    if let Some(have) = have.filter(|have| have.cut > floor && have.cut > have.lo) {
        // A phone that holds more than this side keeps (its `lo` is under the floor) cannot be
        // checked this time: it drops what is under the floor, and its next claim starts there.
        let same = have.lo < floor || {
            let (n, sum) = tally(ours().filter(|entry| entry.t() >= have.lo && entry.t() < have.cut));
            (n, sum) == (have.n, have.sum)
        };
        if same {
            let keep_lo = have.lo.max(floor);
            let before = ours().filter(|entry| entry.t() < keep_lo).count();
            let after = ours().filter(|entry| entry.t() >= have.cut).count();
            out.u8(OUTSIDE);
            out.i64(floor);
            out.i64(keep_lo);
            out.i64(have.cut);
            out.u32(before as u32);
            out.u32(after as u32);
            ours().filter(|entry| entry.t() < keep_lo).for_each(|entry| put(out, entry));
            ours().filter(|entry| entry.t() >= have.cut).for_each(|entry| put(out, entry));
            return;
        }
    }
    out.u8(WHOLE);
    out.i64(floor);
    out.u32(ours().count() as u32);
    ours().for_each(|entry| put(out, entry));
}

fn entries_in<R: Rec>(input: &mut In, n: u32) -> io::Result<Vec<R>> {
    let bytes = input.take((n as usize).checked_mul(R::SIZE).ok_or_else(|| bad("a history is too long"))?)?;
    Ok(bytes.chunks_exact(R::SIZE).map(R::get).collect())
}

/// Bring the phone's copy of a history up to date from what [`history_out`] wrote.
fn history_in<R: Rec>(input: &mut In, held: &mut Vec<R>, lo: &mut i64) -> io::Result<()> {
    let mode = input.u8()?;
    let floor = input.i64()?;
    match mode {
        WHOLE => {
            let n = input.u32()?;
            *held = entries_in(input, n)?;
        }
        OUTSIDE => {
            let (keep_lo, cut) = (input.i64()?, input.i64()?);
            let (before, after) = (input.u32()?, input.u32()?);
            let mut before: Vec<R> = entries_in(input, before)?;
            let after: Vec<R> = entries_in(input, after)?;
            held.retain(|entry| entry.t() >= keep_lo && entry.t() < cut);
            // Following the present nothing comes before: the new end is added in place.
            if !before.is_empty() {
                before.append(held);
                *held = before;
            }
            held.extend(after);
        }
        _ => return Err(bad("an unknown way to send a history")),
    }
    *lo = floor;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The order book

/// What a level is told from another by: its side and price.
fn level_key(level: &BookLevel) -> (bool, u32) {
    (level.ask, level.price.to_bits())
}

/// The book in the order both ends keep it: by side and price, one level per price.
fn ordered_book(mut levels: Vec<BookLevel>) -> Vec<BookLevel> {
    levels.sort_by_key(level_key);
    levels.dedup_by(|later, first| level_key(later) == level_key(first));
    levels
}

fn level_out(out: &mut Out, level: &BookLevel) {
    out.f32(level.price);
    out.f32(level.notional);
    out.bool(level.ask);
}

fn level_in(input: &mut In) -> io::Result<BookLevel> {
    Ok(BookLevel { price: input.f32()?, notional: input.f32()?, ask: input.bool()? })
}

fn book_hash(levels: &[BookLevel]) -> u64 {
    let mut out = Out(Vec::with_capacity(levels.len() * 9));
    levels.iter().for_each(|level| level_out(&mut out, level));
    hash(&out.0)
}

/// The levels that differ from the book the phone holds.
const DIFFERENT: u8 = 1;
/// The book the phone holds is the book.
const UNCHANGED: u8 = 2;

/// Write the book `new` (ordered) for a phone that holds `base` (ordered), if it holds one.
fn book_out(out: &mut Out, new: &[BookLevel], new_hash: u64, base: Option<&[BookLevel]>) {
    if let Some(base) = base {
        let mut gone: Vec<&BookLevel> = Vec::new();
        let mut set: Vec<&BookLevel> = Vec::new();
        let (mut a, mut b) = (0, 0);
        while a < base.len() || b < new.len() {
            match (base.get(a), new.get(b)) {
                (Some(old), Some(now)) => match level_key(old).cmp(&level_key(now)) {
                    std::cmp::Ordering::Less => {
                        gone.push(old);
                        a += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        set.push(now);
                        b += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        if old.notional.to_bits() != now.notional.to_bits() {
                            set.push(now);
                        }
                        a += 1;
                        b += 1;
                    }
                },
                (Some(old), None) => {
                    gone.push(old);
                    a += 1;
                }
                (None, Some(now)) => {
                    set.push(now);
                    b += 1;
                }
                (None, None) => break,
            }
        }
        if gone.is_empty() && set.is_empty() {
            out.u8(UNCHANGED);
            out.u64(new_hash);
            return;
        }
        if gone.len() * 5 + set.len() * 9 < new.len() * 9 {
            out.u8(DIFFERENT);
            out.u64(new_hash);
            out.u32(gone.len() as u32);
            out.u32(set.len() as u32);
            for level in gone {
                out.f32(level.price);
                out.bool(level.ask);
            }
            set.into_iter().for_each(|level| level_out(out, level));
            return;
        }
    }
    out.u8(WHOLE);
    out.u64(new_hash);
    out.u32(new.len() as u32);
    new.iter().for_each(|level| level_out(out, level));
}

/// Bring the phone's book up to date. Returns the hash the gateway gave the book.
fn book_in(input: &mut In, held: &mut Vec<BookLevel>) -> io::Result<u64> {
    let mode = input.u8()?;
    let hash = input.u64()?;
    match mode {
        WHOLE => {
            let n = input.u32()?;
            *held = (0..n).map(|_| level_in(input)).collect::<io::Result<_>>()?;
        }
        DIFFERENT => {
            let (gone, set) = (input.u32()?, input.u32()?);
            for _ in 0..gone {
                let price = input.f32()?.to_bits();
                let ask = input.bool()?;
                if let Ok(at) = held.binary_search_by_key(&(ask, price), level_key) {
                    held.remove(at);
                }
            }
            for _ in 0..set {
                let level = level_in(input)?;
                match held.binary_search_by_key(&level_key(&level), level_key) {
                    Ok(at) => held[at] = level,
                    Err(at) => held.insert(at, level),
                }
            }
        }
        UNCHANGED => {}
        _ => return Err(bad("an unknown way to send the book")),
    }
    Ok(hash)
}

// ---------------------------------------------------------------------------------------------
// Lines, own trades, texts

const ROLES: [LineRole; 7] = [
    LineRole::Entry,
    LineRole::Filled,
    LineRole::Exit,
    LineRole::Stop,
    LineRole::Trailing,
    LineRole::Take,
    LineRole::Liquidation,
];

fn lines_out(out: &mut Out, lines: &[OrderLine]) {
    out.u32(lines.len() as u32);
    for line in lines {
        out.f64(line.price);
        out.rgb(line.color);
        out.rgb(line.light);
        out.bool(line.dashed);
        out.text(&line.label);
        out.rgb(line.label_color);
        out.rgb(line.label_light);
        out.u64(line.uid);
        out.u64(line.ticket);
        out.u8(ROLES.iter().position(|role| *role == line.role).unwrap_or(0) as u8);
        out.bool(line.short);
        out.opt(line.entry_price, Out::f64);
        out.text(&line.tag);
        out.opt(line.usd_per_price, Out::f64);
        out.opt(line.start_ms, Out::i64);
        out.opt(line.fill_ms, Out::i64);
    }
}

fn lines_in(input: &mut In) -> io::Result<Vec<OrderLine>> {
    let n = input.u32()?;
    (0..n)
        .map(|_| {
            Ok(OrderLine {
                price: input.f64()?,
                color: input.rgb()?,
                light: input.rgb()?,
                dashed: input.bool()?,
                label: input.text()?,
                label_color: input.rgb()?,
                label_light: input.rgb()?,
                uid: input.u64()?,
                ticket: input.u64()?,
                role: ROLES.get(input.u8()? as usize).copied().unwrap_or_default(),
                short: input.bool()?,
                entry_price: input.opt(In::f64)?,
                tag: input.text()?,
                usd_per_price: input.opt(In::f64)?,
                start_ms: input.opt(In::i64)?,
                fill_ms: input.opt(In::i64)?,
            })
        })
        .collect()
}

fn trades_out(out: &mut Out, trades: &[TradeMark]) {
    out.u32(trades.len() as u32);
    for trade in trades {
        out.i64(trade.open_ms);
        out.f64(trade.open_price);
        out.opt(trade.close, |out, (at, price)| {
            out.i64(at);
            out.f64(price);
        });
        out.u32(trade.exits.len() as u32);
        for &(at, price) in &trade.exits {
            out.i64(at);
            out.f64(price);
        }
        out.bool(trade.short);
        out.opt(trade.profit_pct, Out::f64);
    }
}

fn trades_in(input: &mut In) -> io::Result<Vec<TradeMark>> {
    let n = input.u32()?;
    (0..n)
        .map(|_| {
            Ok(TradeMark {
                open_ms: input.i64()?,
                open_price: input.f64()?,
                close: input.opt(|input| Ok((input.i64()?, input.f64()?)))?,
                exits: {
                    let parts = input.u32()?;
                    (0..parts).map(|_| Ok((input.i64()?, input.f64()?))).collect::<io::Result<_>>()?
                },
                short: input.bool()?,
                profit_pct: input.opt(In::f64)?,
            })
        })
        .collect()
}

/// The last price, the note for an empty plot, and the corner texts.
fn texts_out(out: &mut Out, last_price: Option<f32>, note: Option<&str>, captions: &Captions) {
    out.opt(last_price, Out::f32);
    out.opt(note, Out::text);
    out.opt(captions.delta_1h, Out::f64);
    out.opt(captions.delta_24h, Out::f64);
    out.opt(captions.funding_pct, Out::f64);
    out.opt(captions.funding_at_ms, Out::i64);
    out.opt(captions.buy_1m, Out::f64);
    out.opt(captions.sell_1m, Out::f64);
    out.opt(captions.detect.as_deref(), Out::text);
    out.opt(captions.price_tick, Out::f64);
    out.opt(captions.ping_ms, Out::u32);
    out.opt(captions.exchange_ms, Out::u32);
    out.u32(captions.exchange_slow_ms);
    out.opt(captions.session_usdt, Out::f64);
    out.bool(captions.session_asked);
}

fn texts_in(input: &mut In) -> io::Result<(Option<f32>, Option<String>, Captions)> {
    let last_price = input.opt(In::f32)?;
    let note = input.opt(In::text)?;
    let captions = Captions {
        delta_1h: input.opt(In::f64)?,
        delta_24h: input.opt(In::f64)?,
        funding_pct: input.opt(In::f64)?,
        funding_at_ms: input.opt(In::i64)?,
        buy_1m: input.opt(In::f64)?,
        sell_1m: input.opt(In::f64)?,
        detect: input.opt(In::text)?,
        price_tick: input.opt(In::f64)?,
        ping_ms: input.opt(In::u32)?,
        exchange_ms: input.opt(In::u32)?,
        exchange_slow_ms: input.u32()?,
        session_usdt: input.opt(In::f64)?,
        session_asked: input.bool()?,
    };
    Ok((last_price, note, captions))
}

// ---------------------------------------------------------------------------------------------
// The request and the reply

/// What the phone holds of a chart, for the gateway to send only what is new.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Holds {
    #[serde(default)]
    pub ticks: Option<Have>,
    #[serde(default)]
    pub candles: Option<Have>,
    #[serde(default)]
    pub marks: Option<Have>,
    #[serde(default)]
    pub liquidations: Option<Have>,
    /// The hash the gateway gave the book the phone holds.
    #[serde(default)]
    pub book: Option<u64>,
    /// And its own trades of the market.
    #[serde(default)]
    pub trades: Option<u64>,
}

/// The phone's request for a chart's data: the stretch, and what it holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    #[serde(flatten)]
    pub ask: ChartAsk,
    #[serde(default)]
    pub have: Holds,
}

/// What the reply says in JSON, before its parts.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Head {
    newest_trade_ms: Option<i64>,
    exchange: bool,
    kind: String,
    leverage: Value,
    vola: Value,
    trades_hash: u64,
}

const TICKS: u8 = 1;
const CANDLES: u8 = 2;
const MARKS: u8 = 3;
const LIQUIDATIONS: u8 = 4;
const BOOK: u8 = 5;
const LINES: u8 = 6;
const TRADES: u8 = 7;
const TEXTS: u8 = 8;

/// The stretch of time `ask` wants its histories over: from the trades before the window's left
/// edge up to, not including, the moment past what lies ahead of its right one.
fn stretch(ask: &ChartAsk) -> (i64, i64) {
    let from = ask.from_ms.saturating_sub(ask.lead_ms.max(0));
    let end = ask.to_ms.saturating_add(ask.ahead_ms.max(0)).saturating_add(1);
    (from, end)
}

/// One asking per chart out of what its areas wanted: a market shown in two areas is asked for
/// once, over a stretch that holds both, with every part either of them draws. In the order of
/// the charts.
fn together(wanted: impl Iterator<Item = (ChartKey, ChartAsk)>) -> Vec<(ChartKey, ChartAsk)> {
    let mut asks: Vec<(ChartKey, ChartAsk)> = Vec::new();
    for (key, ask) in wanted {
        let Some((_, whole)) = asks.iter_mut().find(|(seen, _)| *seen == key) else {
            asks.push((key, ask));
            continue;
        };
        let (from, end) = stretch(whole);
        let (other_from, other_end) = stretch(&ask);
        whole.from_ms = whole.from_ms.min(ask.from_ms);
        whole.to_ms = whole.to_ms.max(ask.to_ms);
        whole.lead_ms = whole.from_ms.saturating_sub(from.min(other_from));
        whole.ahead_ms = end.max(other_end).saturating_sub(1).saturating_sub(whole.to_ms).max(0);
        whole.session_from_ms = whole.session_from_ms.or(ask.session_from_ms);
        whole.mark_line |= ask.mark_line;
        whole.liquidations |= ask.liquidations;
    }
    asks.sort_by(|a, b| a.0.cmp(&b.0));
    asks
}

/// The books last sent on one phone's link, by chart: what the next book is told apart from.
#[derive(Default)]
pub struct Books(HashMap<ChartKey, (u64, Vec<BookLevel>)>);

/// The most charts whose book is remembered on a link.
const BOOKS_KEPT: usize = 8;

/// The gateway's reply to `request`: what `gathered` has that the phone does not hold.
pub fn pack(gathered: Gathered, request: &Request, books: &Mutex<Books>) -> Vec<u8> {
    let Gathered { data, beside, newest_trade_ms, exchange, floors } = gathered;
    let ask = &request.ask;
    let have = &request.have;
    let key: ChartKey = (ask.core, ask.market.trim().to_string());

    let mut trades_bytes = Out::default();
    trades_out(&mut trades_bytes, &data.trades);
    let trades_hash = hash(&trades_bytes.0);

    let head = Head {
        newest_trade_ms,
        exchange,
        kind: beside.kind,
        leverage: beside.leverage,
        vola: beside.vola,
        trades_hash,
    };
    let head = serde_json::to_string(&head).unwrap_or_else(|_| "{}".to_owned());
    let mut out = Out(Vec::with_capacity(4096));
    out.0.extend_from_slice(&(head.len() as u32).to_be_bytes());
    out.0.extend_from_slice(head.as_bytes());

    // The trades, the mark line and the liquidations over the stretch asked for and no more:
    // a chart opens on minutes of them, not on the hours this side keeps. The candles whole:
    // they are few, and a coarse one may begin long before the stretch it covers.
    let (from, end) = stretch(ask);
    out.section(TICKS, |out| history_out(out, &data.ticks, floors.ticks.max(from), end, have.ticks.as_ref()));
    out.section(CANDLES, |out| history_out(out, &data.candles, floors.candles, i64::MAX, have.candles.as_ref()));
    out.section(MARKS, |out| history_out(out, &data.marks, floors.extras.max(from), end, have.marks.as_ref()));
    out.section(LIQUIDATIONS, |out| {
        history_out(out, &data.liquidations, floors.extras.max(from), end, have.liquidations.as_ref())
    });

    let book = ordered_book(data.book);
    let book_hash = book_hash(&book);
    {
        let mut books = books.lock().unwrap_or_else(|e| e.into_inner());
        let base = books.0.get(&key).filter(|(hash, _)| Some(*hash) == have.book).map(|(_, levels)| levels.as_slice());
        out.section(BOOK, |out| book_out(out, &book, book_hash, base));
        if books.0.len() >= BOOKS_KEPT && !books.0.contains_key(&key) {
            books.0.clear();
        }
        books.0.insert(key, (book_hash, book));
    }

    out.section(LINES, |out| lines_out(out, &data.lines));
    if have.trades != Some(trades_hash) {
        out.section(TRADES, |out| out.0.extend_from_slice(&trades_bytes.0));
    }
    out.section(TEXTS, |out| texts_out(out, data.last_price, data.note.as_deref(), &data.captions));

    let mut body = vec![1u8];
    let mut packer = flate2::write::DeflateEncoder::new(&mut body, flate2::Compression::new(3));
    let _ = packer.write_all(&out.0);
    let _ = packer.finish();
    body
}

// ---------------------------------------------------------------------------------------------
// The phone's copy of one chart

/// How much of each history's end is sent again every time, ms: where it still changes.
const TICKS_GUARD_MS: i64 = 3_000;
const CANDLES_GUARD_MS: i64 = 120_000;
const MARKS_GUARD_MS: i64 = 30_000;
const LIQUIDATIONS_GUARD_MS: i64 = 5_000;

/// What the phone holds of one chart.
struct Held {
    ticks: Vec<TickPoint>,
    candles: Vec<Candle>,
    marks: Vec<(i64, f32)>,
    liquidations: Vec<TickPoint>,
    /// From when on each history is held: the floor the gateway last named.
    ticks_lo: i64,
    candles_lo: i64,
    marks_lo: i64,
    liquidations_lo: i64,
    book: Vec<BookLevel>,
    book_hash: Option<u64>,
    lines: Vec<OrderLine>,
    trades: Vec<TradeMark>,
    trades_hash: Option<u64>,
    last_price: Option<f32>,
    note: Option<String>,
    captions: Captions,
    beside: Beside,
    exchange: bool,
    newest_trade_ms: Option<i64>,
    /// When the gateway last answered.
    answered: Option<Instant>,
    /// Why it did not, the last time it was asked: the error reply as the app reads it.
    failed: Option<Value>,
    /// When a frame was last drawn from it.
    drawn: Instant,
}

impl Default for Held {
    fn default() -> Self {
        Self {
            ticks: Vec::new(),
            candles: Vec::new(),
            marks: Vec::new(),
            liquidations: Vec::new(),
            ticks_lo: i64::MIN,
            candles_lo: i64::MIN,
            marks_lo: i64::MIN,
            liquidations_lo: i64::MIN,
            book: Vec::new(),
            book_hash: None,
            lines: Vec::new(),
            trades: Vec::new(),
            trades_hash: None,
            last_price: None,
            note: None,
            captions: Captions::default(),
            beside: Beside::default(),
            exchange: false,
            newest_trade_ms: None,
            answered: None,
            failed: None,
            drawn: Instant::now(),
        }
    }
}

impl Held {
    /// What to tell the gateway is held, asking for `ask`.
    fn holds(&self, ask: &ChartAsk) -> Holds {
        // What lies outside the stretch asked for is not the gateway's to check: it sends none
        // of it.
        let (from, end) = stretch(ask);
        Holds {
            ticks: claim(&self.ticks, self.ticks_lo.max(from), end, TICKS_GUARD_MS),
            candles: claim(&self.candles, self.candles_lo, i64::MAX, CANDLES_GUARD_MS),
            marks: claim(&self.marks, self.marks_lo.max(from), end, MARKS_GUARD_MS),
            liquidations: claim(&self.liquidations, self.liquidations_lo.max(from), end, LIQUIDATIONS_GUARD_MS),
            book: self.book_hash,
            trades: self.trades_hash,
        }
    }

    /// Take in the gateway's reply.
    fn apply(&mut self, body: &[u8]) -> io::Result<()> {
        let Some((&flags, rest)) = body.split_first() else {
            return Err(bad("an empty reply"));
        };
        let bytes = if flags & 1 != 0 {
            let mut out = Vec::with_capacity((rest.len() * 4).min(super::MAX_FRAME));
            flate2::read::DeflateDecoder::new(rest).take(super::MAX_FRAME as u64 + 1).read_to_end(&mut out)?;
            if out.len() > super::MAX_FRAME {
                return Err(bad("the reply unpacks too large"));
            }
            out
        } else {
            rest.to_vec()
        };
        let (head, parts) = super::split_json(&bytes)?;
        let head: Head = serde_json::from_str(head).map_err(|e| bad(&format!("the reply's head: {e}")))?;
        let mut input = In(parts);
        let mut trades_sent = false;
        while !input.0.is_empty() {
            let tag = input.u8()?;
            let len = input.u32()? as usize;
            let mut part = In(input.take(len)?);
            match tag {
                TICKS => history_in(&mut part, &mut self.ticks, &mut self.ticks_lo)?,
                CANDLES => history_in(&mut part, &mut self.candles, &mut self.candles_lo)?,
                MARKS => history_in(&mut part, &mut self.marks, &mut self.marks_lo)?,
                LIQUIDATIONS => history_in(&mut part, &mut self.liquidations, &mut self.liquidations_lo)?,
                BOOK => {
                    let hash = book_in(&mut part, &mut self.book)?;
                    // A book that did not come out as the gateway's is asked for whole.
                    self.book_hash = (book_hash(&self.book) == hash).then_some(hash);
                    if self.book_hash.is_none() {
                        self.book.clear();
                    }
                }
                LINES => self.lines = lines_in(&mut part)?,
                TRADES => {
                    self.trades = trades_in(&mut part)?;
                    trades_sent = true;
                }
                TEXTS => (self.last_price, self.note, self.captions) = texts_in(&mut part)?,
                // A part a newer gateway adds.
                _ => {}
            }
        }
        if trades_sent || self.trades_hash == Some(head.trades_hash) {
            self.trades_hash = Some(head.trades_hash);
        } else {
            // The gateway took the trades for held and they are not: asked for next time.
            self.trades_hash = None;
        }
        self.beside = Beside { kind: head.kind, leverage: head.leverage, vola: head.vola };
        self.exchange = head.exchange;
        self.newest_trade_ms = head.newest_trade_ms;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// The phone's charts

/// A chart is kept fresh while a frame of it was asked for within this time.
const WANTED_FOR: Duration = Duration::from_secs(3);
/// A chart's copy is kept this long after its last frame, and this many charts at most.
const HELD_FOR: Duration = Duration::from_secs(600);
const HELD_CHARTS: usize = 4;
/// With the gateway silent this long, a frame says so instead of drawing what it holds.
const SILENT_FOR: Duration = Duration::from_secs(4);
/// The least time from one asking to the next.
const POLL_EVERY: Duration = Duration::from_millis(100);
/// How long the poller sleeps with no chart on screen, unless woken.
const IDLE_WAIT: Duration = Duration::from_millis(500);

/// The phone's charts through the station.
#[derive(Default)]
pub struct Charts {
    frames: Frames,
    held: Mutex<HashMap<ChartKey, Held>>,
    /// The stretch the last frame of each chart area wanted, and when it was asked.
    wanted: Mutex<HashMap<(ChartKey, u8), (Instant, ChartAsk)>>,
    /// Set when a frame is asked for: wakes the poller.
    woken: Mutex<bool>,
    wake: Condvar,
    /// The phone's ping to the station, ms: a core's ping on the chart is the whole road.
    pub link_ms: AtomicU32,
}

impl Charts {
    /// Draw one frame of `request` into `pixels` from what is held, and note the stretch it
    /// shows as wanted, with some room beside it for the picture to slide into.
    ///
    /// Returns:
    ///     The frame's reply, or the error reply: the request's own fault, or why the gateway
    ///     has not answered.
    pub fn frame(&self, request: &ChartRequest, pixels: &mut [u8]) -> Result<Value, Value> {
        crate::frame::check(request, pixels).map_err(|e| e.to_json())?;
        let key: ChartKey = (request.core, request.market.trim().to_string());
        let now = moon_core::util::now_unix_ms_i64();
        let (exchange, newest) = {
            let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
            held.get(&key).map_or((false, None), |held| (held.exchange, held.newest_trade_ms))
        };
        let timing = self.frames.timing(request, now, exchange, newest);
        let lead = timing.lead_ms();
        let room = timing.span / 2;
        let ask = ChartAsk {
            core: request.core,
            market: key.1.clone(),
            from_ms: timing.from_ms - room,
            lead_ms: lead,
            to_ms: timing.to_ms,
            // Following the present there is nothing ahead; a window held in the past slides
            // both ways.
            ahead_ms: if timing.live { 0 } else { room },
            session_from_ms: request.session_from_ms,
            mark_line: request.mark_line,
            liquidations: request.liquidations,
        };
        let area = (key.clone(), request.pane);
        self.wanted.lock().unwrap_or_else(|e| e.into_inner()).insert(area, (Instant::now(), ask));
        self.wake();

        let (mut data, beside) = {
            let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
            let held = all.entry(key).or_default();
            held.drawn = Instant::now();
            match (held.answered, &held.failed) {
                // Never answered: the reason, or a moment's patience.
                (None, Some(failed)) => return Err(failed.clone()),
                (None, None) => {
                    let data = ChartData { note: Some("Загружаю график со станции…".to_string()), ..ChartData::default() };
                    (data, Beside::default())
                }
                (Some(at), Some(failed)) if at.elapsed() > SILENT_FOR => return Err(failed.clone()),
                (Some(_), _) => {
                    let first = held.ticks.partition_point(|t| t.t_ms < timing.from_ms - lead);
                    let last = held.ticks.partition_point(|t| t.t_ms <= timing.to_ms);
                    let mut captions = held.captions.clone();
                    let link = self.link_ms.load(Ordering::Relaxed);
                    captions.ping_ms = captions.ping_ms.map(|ping| ping.saturating_add(link));
                    let data = ChartData {
                        ticks: held.ticks[first..last.max(first)].to_vec(),
                        book: held.book.clone(),
                        last_price: held.last_price,
                        lines: held.lines.clone(),
                        candles: held.candles.clone(),
                        marks: if request.mark_line { held.marks.clone() } else { Vec::new() },
                        liquidations: if request.liquidations { held.liquidations.clone() } else { Vec::new() },
                        trades: held.trades.clone(),
                        note: held.note.clone(),
                        captions,
                    };
                    (data, held.beside.clone())
                }
            }
        };
        self.frames.draw(request, &timing, &mut data, &beside, pixels).map(ok).map_err(|e| e.to_json())
    }

    /// Wake the poller: a frame was asked for, or the link is closing.
    pub fn wake(&self) {
        *self.woken.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }

    /// Sleep until a frame is asked for, `most` at the longest.
    fn rest(&self, most: Duration) {
        let mut woken = self.woken.lock().unwrap_or_else(|e| e.into_inner());
        if !*woken {
            woken = self.wake.wait_timeout(woken, most).unwrap_or_else(|e| e.into_inner()).0;
        }
        *woken = false;
    }

    /// Ask the gateway for every chart on screen once, through `send` (a request's bytes to the
    /// reply's), then wait out what is left of the beat. Returns whether any chart was asked for.
    pub fn poll(&self, send: &dyn Fn(&[u8]) -> Result<Vec<u8>, Value>) -> bool {
        let started = Instant::now();
        let asks: Vec<(ChartKey, ChartAsk)> = {
            let mut wanted = self.wanted.lock().unwrap_or_else(|e| e.into_inner());
            wanted.retain(|_, (asked, _)| asked.elapsed() < WANTED_FOR);
            together(wanted.iter().map(|((key, _), (_, ask))| (key.clone(), ask.clone())))
        };
        if asks.is_empty() {
            self.forget_old();
            self.rest(IDLE_WAIT);
            return false;
        }
        for (key, ask) in asks {
            self.ask_once(key, ask, send);
        }
        if let Some(left) = POLL_EVERY.checked_sub(started.elapsed()) {
            std::thread::sleep(left);
        }
        true
    }

    /// One chart's asking: what is held goes with the request, the reply into what is held.
    fn ask_once(&self, key: ChartKey, ask: ChartAsk, send: &dyn Fn(&[u8]) -> Result<Vec<u8>, Value>) {
        let have = {
            let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
            all.entry(key.clone()).or_default().holds(&ask)
        };
        let request = match serde_json::to_vec(&Request { ask, have }) {
            Ok(request) => request,
            Err(e) => {
                log::warn!("chart request: {e}");
                return;
            }
        };
        let reply = send(&request);
        let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let Some(held) = all.get_mut(&key) else { return };
        match reply {
            Ok(body) => match held.apply(&body) {
                Ok(()) => {
                    held.answered = Some(Instant::now());
                    held.failed = None;
                }
                Err(e) => {
                    // A reply that does not read leaves the copy half changed: begin again.
                    log::warn!("chart data {}:{}: {e}", key.0, key.1);
                    let drawn = held.drawn;
                    let failed = Some(ApiError::new("internal", format!("chart data: {e}")).to_json());
                    *held = Held { drawn, failed, ..Held::default() };
                }
            },
            Err(e) => held.failed = Some(e),
        }
    }

    /// Let go of the charts no frame was drawn of for long, and of the oldest beyond the most kept.
    fn forget_old(&self) {
        let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, held| held.drawn.elapsed() < HELD_FOR);
        while all.len() > HELD_CHARTS {
            let Some(oldest) = all.iter().min_by_key(|(_, held)| held.drawn).map(|(key, _)| key.clone()) else {
                break;
            };
            all.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart;
    use crate::engine::Floors;

    #[test]
    fn a_market_in_two_areas_is_asked_for_once_over_both_stretches() {
        let ask = |market: &str, from_ms: i64, lead_ms: i64, to_ms: i64, ahead_ms: i64| ChartAsk {
            core: 1,
            market: market.to_string(),
            from_ms,
            lead_ms,
            to_ms,
            ahead_ms,
            session_from_ms: None,
            mark_line: false,
            liquidations: false,
        };
        let key = |market: &str| (1u64, market.to_string());
        // The upper area follows the present over ten minutes; the lower one holds an hour in
        // the past, with room to slide, and draws the mark line.
        let live = ask("BTCUSDT", 9_400, 60, 10_000, 0);
        let mut held = ask("BTCUSDT", 2_000, 30, 5_600, 1_800);
        held.mark_line = true;
        held.session_from_ms = Some(77);
        let other = ask("ETHUSDT", 9_000, 10, 10_000, 0);
        let asks = together(
            [(key("ETHUSDT"), other.clone()), (key("BTCUSDT"), live.clone()), (key("BTCUSDT"), held.clone())]
                .into_iter(),
        );
        assert_eq!(asks.len(), 2, "one asking per chart");
        assert_eq!(asks[1], (key("ETHUSDT"), other), "a chart in one area is asked for as it was");
        let whole = &asks[0].1;
        let (from, end) = stretch(whole);
        assert_eq!(from, stretch(&held).0, "from the earliest trade either area wants");
        assert_eq!(end, stretch(&live).1, "to the latest");
        assert!(stretch(&held).1 <= end && stretch(&live).0 >= from);
        assert_eq!((whole.from_ms, whole.to_ms), (2_000, 10_000));
        assert!(whole.mark_line && !whole.liquidations);
        assert_eq!(whole.session_from_ms, Some(77));
    }

    fn tick(t_ms: i64, price: f32) -> TickPoint {
        TickPoint { t_ms, price, qty: 1.0, buy: t_ms % 2 == 0 }
    }

    fn same_ticks(a: &[TickPoint], b: &[TickPoint]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| {
                (a.t_ms, a.price.to_bits(), a.qty.to_bits(), a.buy) == (b.t_ms, b.price.to_bits(), b.qty.to_bits(), b.buy)
            })
    }

    /// One asking for a history of trades: the phone claims, the gateway writes, the phone takes
    /// it in. Returns how the gateway sent it and how many bytes.
    fn round(server: &[TickPoint], floor: i64, held: &mut Vec<TickPoint>, lo: &mut i64, guard: i64) -> (u8, usize) {
        let have = claim(held, *lo, i64::MAX, guard);
        let mut out = Out::default();
        history_out(&mut out, server, floor, i64::MAX, have.as_ref());
        let mode = out.0[0];
        history_in(&mut In(&out.0), held, lo).unwrap();
        (mode, out.0.len())
    }

    #[test]
    fn a_history_is_sent_whole_once_and_then_only_its_new_end() {
        let mut server: Vec<TickPoint> = (0..1000).map(|i| tick(i * 100, 10.0 + i as f32)).collect();
        let (mut held, mut lo) = (Vec::new(), i64::MIN);
        // Nothing held: the whole of it.
        let (mode, whole) = round(&server, 0, &mut held, &mut lo, 3_000);
        assert_eq!(mode, WHOLE);
        assert!(same_ticks(&held, &server));
        // Five new trades: they and the guarded end, not the thousand.
        server.extend((1000..1005).map(|i| tick(i * 100, 7.0)));
        let (mode, bytes) = round(&server, 0, &mut held, &mut lo, 3_000);
        assert_eq!(mode, OUTSIDE);
        assert!(same_ticks(&held, &server));
        assert!(bytes < whole / 10, "{bytes} of {whole}");
        // Nothing new: the guarded end alone.
        let (mode, _) = round(&server, 0, &mut held, &mut lo, 3_000);
        assert_eq!(mode, OUTSIDE);
        assert!(same_ticks(&held, &server));
    }

    #[test]
    fn a_trade_that_arrives_late_is_not_missed() {
        let mut server: Vec<TickPoint> = (0..600).map(|i| tick(i * 100, 10.0)).collect();
        let (mut held, mut lo) = (Vec::new(), i64::MIN);
        round(&server, 0, &mut held, &mut lo, 3_000);
        // Within the guarded end a late trade simply comes with the end.
        server.insert(590, tick(58_950, 11.0));
        assert_eq!(round(&server, 0, &mut held, &mut lo, 3_000).0, OUTSIDE);
        assert!(same_ticks(&held, &server));
        // Deep in the past the claim no longer adds up: the whole history comes again.
        server.insert(100, tick(9_950, 12.0));
        assert_eq!(round(&server, 0, &mut held, &mut lo, 3_000).0, WHOLE);
        assert!(same_ticks(&held, &server));
        // And one changed in place, with the count the same.
        server[200].price = 99.0;
        assert_eq!(round(&server, 0, &mut held, &mut lo, 3_000).0, WHOLE);
        assert!(same_ticks(&held, &server));
    }

    #[test]
    fn a_history_follows_its_floor_and_reaches_back_when_asked() {
        let server: Vec<TickPoint> = (0..1000).map(|i| tick(i * 100, 10.0 + (i % 7) as f32)).collect();
        let in_view = |floor: i64| server.iter().copied().filter(|t| t.t_ms >= floor).collect::<Vec<_>>();
        let (mut held, mut lo) = (Vec::new(), i64::MIN);
        round(&server, 20_000, &mut held, &mut lo, 3_000);
        assert!(same_ticks(&held, &in_view(20_000)));
        assert_eq!(lo, 20_000);
        // The floor rose (the window slid on, or the gateway let its oldest go): the phone drops
        // what is under it without the history being sent again.
        let (mode, bytes) = round(&server, 50_000, &mut held, &mut lo, 3_000);
        assert_eq!(mode, OUTSIDE);
        assert!(same_ticks(&held, &in_view(50_000)));
        assert!(bytes < 1_000, "{bytes}");
        // The next claim starts at the floor and is checked: still only the end.
        assert_eq!(round(&server, 50_000, &mut held, &mut lo, 3_000).0, OUTSIDE);
        // The window slid back into the past: the older trades come, the held ones stay.
        let (mode, bytes) = round(&server, 10_000, &mut held, &mut lo, 3_000);
        assert_eq!(mode, OUTSIDE);
        assert!(same_ticks(&held, &in_view(10_000)));
        assert!(bytes < 400 * 17 + 1_000, "{bytes}");
        // A phone whose copy went wrong under the floor's rise is put right the round after.
        held[5].price = 1.0;
        lo = 0;
        round(&server, 10_000, &mut held, &mut lo, 3_000);
        assert_eq!(round(&server, 10_000, &mut held, &mut lo, 3_000).0, WHOLE);
        assert!(same_ticks(&held, &in_view(10_000)));
    }

    #[test]
    fn candles_and_the_mark_line_survive_the_wire() {
        let candles: Vec<Candle> = (0..50)
            .map(|i| Candle { t_ms: i * 60_000, tf_ms: 60_000, open: 1.0, high: 2.5, low: 0.5, close: 1.5 + i as f32, volume: 9e6 })
            .collect();
        let (mut held, mut lo) = (Vec::<Candle>::new(), i64::MIN);
        let mut out = Out::default();
        history_out(&mut out, &candles, 0, i64::MAX, None);
        history_in(&mut In(&out.0), &mut held, &mut lo).unwrap();
        assert_eq!(held, candles);
        // The candle being built changed: it lies within the guarded end.
        let mut newer = candles.clone();
        newer[49].close = 77.0;
        let have = claim(&held, lo, i64::MAX, CANDLES_GUARD_MS);
        let mut out = Out::default();
        history_out(&mut out, &newer, 0, i64::MAX, have.as_ref());
        assert_eq!(out.0[0], OUTSIDE);
        history_in(&mut In(&out.0), &mut held, &mut lo).unwrap();
        assert_eq!(held, newer);

        let marks: Vec<(i64, f32)> = (0..20).map(|i| (i * 2_000, 3.0 + i as f32)).collect();
        let mut held: Vec<(i64, f32)> = Vec::new();
        let mut out = Out::default();
        history_out(&mut out, &marks, 0, i64::MAX, None);
        history_in(&mut In(&out.0), &mut held, &mut lo).unwrap();
        assert_eq!(held, marks);
    }

    fn level(price: f32, notional: f32, ask: bool) -> BookLevel {
        BookLevel { price, notional, ask }
    }

    fn same_book(a: &[BookLevel], b: &[BookLevel]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| {
                (a.price.to_bits(), a.notional.to_bits(), a.ask) == (b.price.to_bits(), b.notional.to_bits(), b.ask)
            })
    }

    #[test]
    fn the_book_is_sent_as_the_levels_that_differ() {
        let first = ordered_book((0..300).map(|i| level(100.0 + i as f32 * 0.5, 1000.0 + i as f32, i % 2 == 0)).collect());
        let mut held = Vec::new();
        let mut out = Out::default();
        book_out(&mut out, &first, book_hash(&first), None);
        let whole = out.0.len();
        assert_eq!(book_in(&mut In(&out.0), &mut held).unwrap(), book_hash(&first));
        assert!(same_book(&held, &first));

        // A level gone, one resized, one new.
        let mut second = first.clone();
        second.remove(10);
        second[40].notional = 5.0;
        second.push(level(999.0, 1.0, true));
        let second = ordered_book(second);
        let mut out = Out::default();
        book_out(&mut out, &second, book_hash(&second), Some(&first));
        assert_eq!(out.0[0], DIFFERENT);
        assert!(out.0.len() < whole / 20, "{} of {whole}", out.0.len());
        assert_eq!(book_in(&mut In(&out.0), &mut held).unwrap(), book_hash(&second));
        assert!(same_book(&held, &second));
        assert_eq!(book_hash(&held), book_hash(&second));

        // The same book again is a few bytes.
        let mut out = Out::default();
        book_out(&mut out, &second, book_hash(&second), Some(&second));
        assert_eq!((out.0[0], out.0.len()), (UNCHANGED, 9));
        // A book wholly different is sent whole, not as more bytes of differences.
        let other = ordered_book((0..300).map(|i| level(5.0 + i as f32, 1.0, true)).collect());
        let mut out = Out::default();
        book_out(&mut out, &other, book_hash(&other), Some(&second));
        assert_eq!(out.0[0], WHOLE);
    }

    /// What the station's engine gathers for `ask` at `now`, made from the invented market the
    /// way the engine makes it, with every part a chart draws.
    fn gather(ask: &ChartAsk, now: i64) -> Gathered {
        let market = ask.market.as_str();
        let trades_from = ask.from_ms - ask.lead_ms;
        let (ticks, _) = chart::demo_market(market, trades_from, ask.to_ms + ask.ahead_ms, now);
        // A book as an exchange keeps it: levels on a price grid that stays, of which a few
        // change size from one moment to the next. (The invented market's own book moves every
        // price with the last trade.)
        let grid = f64::from(chart::demo_price(market, 0)) * 0.0004;
        let book: Vec<BookLevel> = (0..400i64)
            .map(|i| {
                let turn = (now / 400 + i) % 80 == 0;
                BookLevel {
                    price: (grid * (2_300 + i) as f64) as f32,
                    notional: 1_500.0 + (i * 37 % 900) as f32 + if turn { (now / 400 % 50) as f32 } else { 0.0 },
                    ask: i >= 200,
                }
            })
            .collect();
        // The histories reach back to floors that move in steps of ten minutes, as the engine's.
        let step = |at: i64| (at.div_euclid(600_000) + 1) * 600_000;
        let candles_from = step(now - 3 * 3_600_000);
        let extras_from = step(now - 20 * 60_000);
        let price = chart::demo_price(market, now);
        let data = ChartData {
            ticks,
            book,
            last_price: Some(price),
            lines: vec![OrderLine {
                price: f64::from(price) * 0.99,
                color: [228, 158, 36],
                label: format!("$5.92K [{}]", now % 7),
                uid: 0xffff_ffff_ffff_fff0,
                ticket: 987654321,
                role: LineRole::Stop,
                entry_price: Some(f64::from(price)),
                tag: " [3]".into(),
                usd_per_price: Some(12.5),
                start_ms: Some(now - 40_000),
                ..OrderLine::default()
            }],
            candles: chart::demo_candles(market, candles_from, now, 60_000),
            // A point every two seconds and a liquidation every seven, from before the floor.
            marks: (0..)
                .map(|i| (now - 30 * 60_000) / 2_000 * 2_000 + i * 2_000)
                .take_while(|t| *t <= now)
                .map(|t| (t, chart::demo_price(market, t)))
                .collect(),
            liquidations: (0..)
                .map(|i| (now - 30 * 60_000) / 7_000 * 7_000 + i * 7_000)
                .take_while(|t| *t <= now)
                .map(|t| tick(t, chart::demo_price(market, t)))
                .collect(),
            trades: vec![TradeMark {
                open_ms: now - 500_000,
                open_price: f64::from(price),
                close: Some((now - 400_000 - now % 3, 1.5)),
                exits: vec![(now - 450_000, 1.4), (now - 400_000 - now % 3, 1.6)],
                short: true,
                profit_pct: Some(-0.25),
            }],
            note: None,
            captions: Captions {
                delta_1h: Some(1.5),
                funding_pct: Some(0.01),
                funding_at_ms: Some(now + 60_000),
                detect: Some("AI - 1".into()),
                price_tick: Some(0.01),
                ping_ms: Some(3),
                exchange_ms: Some(40),
                session_usdt: Some(-12.5),
                session_asked: true,
                ..Captions::default()
            },
        };
        Gathered {
            data,
            beside: Beside { kind: "futures".into(), leverage: json!({ "max": 50, "current": 10 }), vola: json!([1.5, null, 0.2]) },
            newest_trade_ms: Some(now - 120),
            exchange: true,
            floors: Floors { ticks: i64::MIN, candles: candles_from, extras: extras_from },
        }
    }

    use serde_json::json;

    fn request(now: i64, span_ms: i64, end_ms: Option<i64>) -> ChartRequest {
        serde_json::from_value(json!({
            "core": 1, "market": "BTCUSDT", "width": 480, "height": 300, "scale": 2.0,
            "span_ms": span_ms, "end_ms": end_ms, "mark_line": true, "liquidations": true,
            "session_from_ms": now - 3_600_000, "book_marks": true,
        }))
        .unwrap()
    }

    /// A frame of `data` over `request`, drawn by a chart that drew none before.
    fn picture(request: &ChartRequest, timing: &crate::frame::Timing, mut data: ChartData, beside: &Beside) -> (Vec<u8>, Value) {
        let mut pixels = vec![0u8; (request.width * request.height * 4) as usize];
        let meta = Frames::default().draw(request, timing, &mut data, beside, &mut pixels).unwrap();
        (pixels, meta)
    }

    /// The whole road without the wire's ends: the phone's charts ask, the gateway's `pack`
    /// answers from the invented market at a clock the test moves, and after every asking the
    /// phone's copy is the station's and draws the same picture.
    #[test]
    fn the_phone_draws_what_the_station_would() {
        let charts = Charts::default();
        let books = Mutex::new(Books::default());
        let key: ChartKey = (1, "BTCUSDT".to_string());
        // Five seconds short of a ten-minute mark: the histories' floors step up on the way.
        let start: i64 = 1_765_000_200_000 - 5_000;
        // The session: following the present, then a window held in the past and slid both
        // ways, a wider one, and back to the present.
        let steps: Vec<(i64, i64, Option<i64>)> = (0..12)
            .map(|i| (start + i * 700, 120_000, None))
            .chain((0..6).map(|i| (start + 9_000 + i * 300, 120_000, Some(start - 60_000 - i * 45_000))))
            .chain((0..4).map(|i| (start + 11_000 + i * 300, 120_000, Some(start - 300_000 + i * 80_000))))
            .chain((0..3).map(|i| (start + 13_000 + i * 300, 600_000, Some(start - 100_000))))
            .chain((0..4).map(|i| (start + 15_000 + i * 900, 120_000, None)))
            .collect();
        let sent = Mutex::new(Vec::new());
        for (now, span_ms, end_ms) in steps {
            let request = request(now, span_ms, end_ms);
            let frames = Frames::default();
            let timing = frames.timing(&request, now, true, Some(now - 120));
            let lead = timing.lead_ms();
            let ask = ChartAsk {
                core: 1,
                market: key.1.clone(),
                from_ms: timing.from_ms - span_ms / 2,
                lead_ms: lead,
                to_ms: timing.to_ms,
                ahead_ms: if timing.live { 0 } else { span_ms / 2 },
                session_from_ms: request.session_from_ms,
                mark_line: true,
                liquidations: true,
            };
            let ours = gather(&ask, now);
            charts.ask_once(key.clone(), ask.clone(), &|bytes| {
                let asked: Request = serde_json::from_slice(bytes).unwrap();
                assert_eq!(asked.ask, ask);
                let body = pack(gather(&asked.ask, now), &asked, &books);
                sent.lock().unwrap().push(body.len());
                Ok(body)
            });

            let all = charts.held.lock().unwrap();
            let held = all.get(&key).unwrap();
            assert!(held.failed.is_none(), "{:?}", held.failed);
            // The phone's copy is the station's, part by part: the histories over the stretch
            // asked for, from the floor this side keeps them from.
            let (from, end) = stretch(&ask);
            let theirs: Vec<TickPoint> = ours.data.ticks.iter().copied().filter(|t| t.t_ms >= from && t.t_ms < end).collect();
            assert!(same_ticks(&held.ticks, &theirs), "trades at {now}: {} and {}", held.ticks.len(), theirs.len());
            let candles: Vec<Candle> = ours.data.candles.iter().copied().filter(|c| c.t_ms >= ours.floors.candles).collect();
            assert_eq!(held.candles, candles, "candles at {now}");
            let extras_from = ours.floors.extras.max(from);
            let marks: Vec<(i64, f32)> =
                ours.data.marks.iter().copied().filter(|m| m.0 >= extras_from && m.0 < end).collect();
            assert_eq!(held.marks, marks, "the mark line at {now}");
            assert!(!marks.is_empty() || !timing.live);
            let liquidations: Vec<TickPoint> =
                ours.data.liquidations.iter().copied().filter(|t| t.t_ms >= extras_from && t.t_ms < end).collect();
            assert!(same_ticks(&held.liquidations, &liquidations), "liquidations at {now}");
            assert!(same_book(&held.book, &ordered_book(ours.data.book.clone())), "the book at {now}");
            assert_eq!(held.trades, ours.data.trades);
            assert_eq!(held.lines.len(), 1);
            assert_eq!(
                (held.lines[0].label.as_str(), held.lines[0].ticket, held.lines[0].uid, held.lines[0].role, held.lines[0].start_ms),
                (ours.data.lines[0].label.as_str(), ours.data.lines[0].ticket, ours.data.lines[0].uid, LineRole::Stop, ours.data.lines[0].start_ms)
            );
            assert_eq!(held.last_price.map(f32::to_bits), ours.data.last_price.map(f32::to_bits));
            assert_eq!(held.captions.detect.as_deref(), Some("AI - 1"));
            assert_eq!((held.captions.session_usdt, held.captions.session_asked), (Some(-12.5), true));
            assert_eq!((held.exchange, held.newest_trade_ms), (true, Some(now - 120)));

            // And it draws the picture the station's own data draws.
            let window = |ticks: &[TickPoint]| -> Vec<TickPoint> {
                ticks.iter().copied().filter(|t| t.t_ms >= timing.from_ms - lead && t.t_ms <= timing.to_ms).collect()
            };
            let from_held = ChartData {
                ticks: window(&held.ticks),
                book: held.book.clone(),
                last_price: held.last_price,
                lines: held.lines.clone(),
                candles: held.candles.clone(),
                marks: held.marks.clone(),
                liquidations: held.liquidations.clone(),
                trades: held.trades.clone(),
                note: held.note.clone(),
                captions: held.captions.clone(),
            };
            // The station draws from all it keeps, from its floors on; what the phone was not
            // sent of that lies outside the picture.
            let from_station = ChartData {
                ticks: window(&ours.data.ticks),
                candles,
                marks: ours.data.marks.iter().copied().filter(|m| m.0 >= ours.floors.extras).collect(),
                liquidations: ours.data.liquidations.iter().copied().filter(|t| t.t_ms >= ours.floors.extras).collect(),
                ..ours.data
            };
            let (theirs, their_meta) = picture(&request, &timing, from_station, &ours.beside);
            let (mine, my_meta) = picture(&request, &timing, from_held, &held.beside);
            assert!(mine == theirs, "the picture at {now} differs");
            assert_eq!(my_meta, their_meta);
            assert_eq!(my_meta["kind"], "futures");
        }
        // Following the present, an asking after the first carries little: the first sends the
        // histories, the ones after only what is new. (The floors' step is among them: the
        // phone drops what is under the new floor, nothing is sent again.)
        let sent = sent.into_inner().unwrap();
        let first = sent[0];
        let following = &sent[1..12];
        assert!(first > 8_000 && following.iter().all(|bytes| *bytes < 1_200), "{first} then {following:?}");
    }

    #[test]
    fn a_frame_says_why_the_station_is_silent() {
        let charts = Charts::default();
        let request = request(1_765_000_000_000, 60_000, None);
        let mut pixels = vec![0u8; (request.width * request.height * 4) as usize];
        // Nothing held yet: a picture that says it is loading, and the chart is now wanted.
        let reply = charts.frame(&request, &mut pixels).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(charts.wanted.lock().unwrap().len(), 1);
        // The gateway refuses: the frame gives its words.
        assert!(charts.poll(&|_| Err(json!({ "ok": false, "error": "not_found", "message": "no core 1" }))));
        let refused = charts.frame(&request, &mut pixels).unwrap_err();
        assert_eq!(refused["error"], "not_found");
        // A buffer of the wrong size is the request's own fault.
        assert_eq!(charts.frame(&request, &mut pixels[..16]).unwrap_err()["error"], "bad_request");
    }
}
