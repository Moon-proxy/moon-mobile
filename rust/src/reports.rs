//! The cores' trade report on the phone: the same replica MoonTerminal keeps (`reports.sqlite`
//! in the data root, every core's whole history), read the way the terminal's own automation
//! tools read it, with times on true UTC and profits in USDT.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use moon_core::automation::reports::{self as auto, Scope};
use moon_core::db;
use serde::Serialize;
use serde_json::{Value, json};

/// The writer of the replica and the worker that values non-USDT trades in USDT. Started once
/// per process: the replica's lease is the process's own, and a second start is refused.
struct Replica {
    handle: db::ReportsHandle,
    _valuation: Option<db::valuation::ValuationHandle>,
}

static REPLICA: OnceLock<Option<Replica>> = OnceLock::new();

/// The sink the core feeds write report rows into, starting the writer on first use. `None`
/// when the replica could not be opened (the reason is in the log); the app then runs without
/// a report rather than without its cores.
pub(crate) fn sink() -> Option<&'static db::ReportTx> {
    REPLICA
        .get_or_init(|| {
            let permit = db::report_recovery::prepare()?;
            let handle = db::spawn_writer(permit)?;
            let valuation = db::valuation::spawn_worker(handle.tx.clone());
            log::info!("отчёты: реплика открыта на телефоне");
            Some(Replica { handle, _valuation: valuation })
        })
        .as_ref()
        .map(|replica| &replica.handle.tx)
}

/// Bumped with every batch the writer commits: what a cached read compares against.
pub(crate) fn generation() -> u64 {
    REPLICA
        .get()
        .and_then(Option::as_ref)
        .map_or(0, |replica| replica.handle.generation.load(Ordering::Acquire))
}

/// The longest period one read covers, as the automation tools allow.
const MAX_WINDOW_MS: i64 = 366 * 86_400_000;

/// The close-reason class of MoonBot's funding rows: money paid or received for holding a
/// position, not a trade. The core files them without a strategy (id 0), as a hand-placed trade
/// would be; MoonTerminal counts them apart from the trades, and so does the app.
const FUNDING: &str = "funding";

/// How the report's strategy list and filter name one core's funding: `~funding@<core>`.
const FUNDING_CHOICE: &str = "~funding@";

/// How far after a funding payment the position it was paid on may have closed.
const FUNDING_POSITION_MS: i64 = 30 * 86_400_000;

/// Columns of a report row, in the order the reply lists them.
const ROW_FIELDS: &[&str] = &[
    "core",
    "coin",
    "strategy_name",
    "side",
    "lev",
    "open_utc_ms",
    "close_utc_ms",
    "buyprice",
    "sellprice",
    "profit_pct",
    "profit_usdt",
    "profit_native",
    "currency",
    "volume_usdt",
    "reason",
    "sellreason",
    // What the trade went in with, in its own currency; with the result it gives what it came
    // out with. Last, so a reader of columns by position keeps its layout.
    "spent_native",
];

/// Figures over the whole period, however many rows are listed.
const TOTAL_METRICS: &[&str] = &[
    "trades",
    "wins",
    "losses",
    "winrate_pct",
    "profit_usdt_sum",
    "profit_pct_avg",
    "gross_win_usdt",
    "gross_loss_usdt",
    "volume_usdt",
    "max_win_usdt",
    "max_loss_usdt",
    "funding_usdt",
    "unvalued",
];

fn scope(cores: &[u64], names: &HashMap<(u64, u64), String>) -> Scope {
    Scope {
        cores: cores.to_vec(),
        live_names: names.clone(),
        markets: Default::default(),
    }
}

fn window(from_ms: i64, to_ms: i64) -> (i64, i64) {
    let to = to_ms.max(1);
    let from = from_ms.clamp(to - MAX_WINDOW_MS, to - 1).max(1);
    (from, to)
}

/// The trades closed in [`from_ms`, `to_ms`] for the home-screen widget: how many, how many in
/// profit and at a loss, and the same for each kind of strategy (Drops, Spread, MoonShot…) by
/// `kinds` (core, strategy id → kind); a hand-placed trade (strategy 0) counts as Manual.
pub(crate) fn day_stats(
    cores: &[u64],
    names: &HashMap<(u64, u64), String>,
    kinds: &HashMap<(u64, u64), String>,
    from_ms: i64,
    to_ms: i64,
) -> Result<Value, String> {
    let empty = json!({ "trades": 0, "wins": 0, "losses": 0, "kinds": [] });
    if sink().is_none() || cores.is_empty() {
        return Ok(empty);
    }
    let (from, to) = window(from_ms, to_ms);
    let answer = auto::run(
        "reports_aggregate",
        &scope(cores, names),
        json!({
            "filter": {
                "cores": cores.iter().map(u64::to_string).collect::<Vec<_>>(),
                "from_ms": from,
                "to_ms": to,
            },
            "group_by": ["strategy"],
            "metrics": ["trades", "wins", "losses"],
            "limit": 1000,
        }),
    )
    .map_err(|e| e.to_string())?;
    let count = |v: Option<&Value>| v.and_then(Value::as_f64).unwrap_or(0.0).max(0.0) as u64;
    // kind → (trades, wins, losses), in the order first met.
    let mut by_kind: Vec<(String, [u64; 3])> = Vec::new();
    for row in answer.get("rows").and_then(Value::as_array).into_iter().flatten() {
        let Some(cells) = row.as_array() else { continue };
        let key = cells.first().and_then(Value::as_str).unwrap_or_default();
        let (core, sid) = key.split_once(':').unwrap_or(("", ""));
        let (core, sid) = (core.parse::<u64>().unwrap_or(0), sid.parse::<u64>().unwrap_or(0));
        let kind = match kinds.get(&(core, sid)) {
            Some(kind) => kind.clone(),
            None if sid == 0 => "Manual".to_owned(),
            None => "?".to_owned(),
        };
        let figures = [count(cells.get(1)), count(cells.get(2)), count(cells.get(3))];
        match by_kind.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, sum)) => (0..3).for_each(|i| sum[i] += figures[i]),
            None => by_kind.push((kind, figures)),
        }
    }
    by_kind.sort_by(|a, b| b.1[0].cmp(&a.1[0]).then_with(|| a.0.cmp(&b.0)));
    let total = by_kind.iter().fold([0u64; 3], |mut t, (_, f)| {
        (0..3).for_each(|i| t[i] += f[i]);
        t
    });
    Ok(json!({
        "trades": total[0],
        "wins": total[1],
        "losses": total[2],
        "kinds": by_kind
            .iter()
            .map(|(kind, f)| json!({ "kind": kind, "trades": f[0], "wins": f[1], "losses": f[2] }))
            .collect::<Vec<_>>(),
    }))
}

/// What all the trades closed in [`from_ms`, `to_ms`) on `cores` made, in USDT, funding one
/// wallet was paid counted once. `None` when the report could not be read.
pub(crate) fn closed_profit(cores: &[u64], wallets: &HashMap<u64, u64>, from_ms: i64, to_ms: i64) -> Option<f64> {
    if sink().is_none() || cores.is_empty() {
        return Some(0.0);
    }
    let cores: Vec<u64> = cores.iter().copied().take(64).collect();
    let (from, to) = window(from_ms, to_ms);
    let scope = scope(&cores, &HashMap::new());
    let copies = funding_doubles(&scope, &cores, wallets, from, to).sum(|_| true).usdt;
    let answer = auto::run(
        "reports_aggregate",
        &scope,
        json!({
            "filter": {
                "cores": cores.iter().map(u64::to_string).collect::<Vec<_>>(),
                "from_ms": from,
                "to_ms": to,
            },
            "metrics": ["profit_usdt_sum"],
        }),
    );
    match answer {
        Ok(answer) => Some(answer["totals"]["profit_usdt_sum"].as_f64().unwrap_or(0.0) - copies),
        Err(e) => {
            log::debug!("closed trades for the balance change: {e}");
            None
        }
    }
}

/// What one market's trades on one core closed in [`from_ms`, `to_ms`] made, in USDT: a chart's
/// session result. `None` when the report could not be read.
///
/// Args:
///     core: The chart's core.
///     coins: The spellings the report may file the market under: the market and its coin.
pub(crate) fn session_profit(
    core: u64,
    coins: &[String],
    wallets: &HashMap<u64, u64>,
    from_ms: i64,
    to_ms: i64,
) -> Option<f64> {
    if sink().is_none() || coins.is_empty() {
        return None;
    }
    // The whole of it, however far back: the report keeps every trade.
    let (from, to) = (from_ms.max(1), to_ms.max(2));
    // Funding another core of the same wallet files too is that core's to show.
    let sharing: Vec<u64> = match wallets.get(&core) {
        Some(wallet) => {
            let mut cores: Vec<u64> = wallets.iter().filter(|(_, w)| *w == wallet).map(|(c, _)| *c).collect();
            cores.sort_unstable();
            cores
        }
        None => Vec::new(),
    };
    let copies = funding_doubles(&scope(&sharing, &HashMap::new()), &sharing, wallets, from.max(to - MAX_WINDOW_MS), to)
        .sum(|copy| copy.core == core && coins.iter().any(|coin| coin.eq_ignore_ascii_case(&copy.coin)))
        .usdt;
    let answer = auto::run(
        "reports_aggregate",
        &scope(&[core], &HashMap::new()),
        json!({
            "filter": {
                "cores": [core.to_string()],
                "from_ms": from,
                "to_ms": to,
                "coins": coins,
            },
            "metrics": ["profit_usdt_sum"],
        }),
    );
    match answer {
        Ok(answer) => Some(answer["totals"]["profit_usdt_sum"].as_f64().unwrap_or(0.0) - copies),
        Err(e) => {
            log::debug!("сессия графика: {e}");
            None
        }
    }
}

/// One page of the report and the totals of its whole period.
///
/// Args:
///     cores: The cores to read; at most 64, as the automation tools take.
///     names: Current strategy names by core and strategy id.
///     from_ms, to_ms: The period on closing time, true UTC.
///     offset, limit: The page.
///
/// Returns:
///     `{columns, rows, total_rows, has_more, next_offset, totals, coverage}`.
/// What the report is narrowed to beyond the period and the cores, as MoonTerminal's report
/// filters it: a coin (part of its name) and a strategy (its name).
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Narrow {
    #[serde(default)]
    pub coin: String,
    #[serde(default)]
    pub strategy: String,
    /// Count the emulator's trades too, which a report leaves out by default.
    #[serde(default)]
    pub emulator: bool,
}

impl Narrow {
    /// Adds the narrowing to an automation filter.
    fn apply(&self, filter: &mut Value) {
        if self.emulator {
            filter["include_emulator"] = json!(true);
        }
        let coin = self.coin.trim().replace(['%', '_'], "");
        if !coin.is_empty() {
            filter["coin_like"] = json!(format!("%{coin}%"));
        }
        let strategy = self.strategy.trim();
        if let Some(core) = strategy.strip_prefix(FUNDING_CHOICE) {
            // One core's funding.
            filter["reason"] = json!([FUNDING]);
            filter["cores"] = json!([core]);
        } else if !strategy.is_empty() {
            filter["strategy_name"] = json!(strategy);
            // Hand-placed trades are trades: the funding the core files beside them is not.
            if is_manual(strategy) {
                filter["exclude_reason"] = json!([FUNDING]);
            }
        }
    }
}

/// `#0@<core>`: a core's hand-placed trades, as the report spells their strategy.
fn is_manual(name: &str) -> bool {
    name.strip_prefix("#0@").is_some_and(|core| !core.is_empty() && core.bytes().all(|b| b.is_ascii_digit()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn report(
    cores: &[u64],
    names: &HashMap<(u64, u64), String>,
    wallets: &HashMap<u64, u64>,
    from_ms: i64,
    to_ms: i64,
    offset: usize,
    limit: usize,
    narrow: &Narrow,
) -> Result<Value, String> {
    if sink().is_none() {
        return Err("отчёт недоступен: база отчётов не открылась (подробности в журнале)".into());
    }
    let cores: Vec<u64> = cores.iter().copied().take(64).collect();
    if cores.is_empty() {
        return Ok(json!({ "columns": ROW_FIELDS, "rows": [], "total_rows": 0, "has_more": false }));
    }
    let scope = scope(&cores, names);
    let (from, to) = window(from_ms, to_ms);
    let mut filter = json!({
        "cores": cores.iter().map(u64::to_string).collect::<Vec<_>>(),
        "from_ms": from,
        "to_ms": to,
    });
    // The strategies of the period, for the filter's list: before the narrowing, so the list
    // keeps every choice while one is picked. Funding is listed apart, one entry per core.
    // Funding one wallet was paid, filed by several of its cores: listed and counted once.
    let doubles = funding_doubles(&scope, &cores, wallets, from, to);
    let strategies = if offset > 0 { Value::Null } else { strategy_choices(&scope, &filter, &doubles) };
    narrow.apply(&mut filter);
    // The copies the narrowed report would have listed.
    let left_out = doubles.sum(|copy| narrow.lists_funding_of(copy));
    let mut fields: Vec<&str> = ROW_FIELDS.to_vec();
    fields.push(RECORD_ID);
    let mut offset = offset;
    let mut page = loop {
        let mut page = auto::run(
            "reports_query",
            &scope,
            json!({
                "filter": filter,
                "fields": fields,
                "limit": limit.clamp(1, 500),
                "offset": offset,
            }),
        )
        .map_err(|e| e.to_string())?;
        let dropped = doubles.drop_from(&mut page);
        let rows = page.get("rows").and_then(Value::as_array).map_or(0, Vec::len);
        let more = page.get("has_more").and_then(Value::as_bool).unwrap_or(false);
        let next = page.get("next_offset").and_then(Value::as_u64).map(|n| n as usize);
        // A page of copies alone says nothing: the caller gets the next one that has a row.
        match next {
            Some(next) if dropped > 0 && rows == 0 && more && next > offset => offset = next,
            _ => break page,
        }
    };
    if let Some(total) = page.get("total_rows").and_then(Value::as_u64) {
        page["total_rows"] = json!(total.saturating_sub(left_out.rows as u64));
    }
    let totals = auto::run(
        "reports_aggregate",
        &scope,
        json!({ "filter": filter, "metrics": TOTAL_METRICS }),
    )
    .map_err(|e| e.to_string())?;
    let mut totals = totals.get("totals").cloned().unwrap_or(Value::Null);
    left_out.take_from(&mut totals);
    page["totals"] = totals;
    page["strategies"] = strategies;
    tag_funding(&scope, &mut page);
    let empty = page.get("total_rows").and_then(Value::as_u64) == Some(0)
        || page.get("rows").and_then(Value::as_array).is_some_and(Vec::is_empty);
    if offset == 0 && empty {
        page["empty_hint"] = empty_hint(&scope, &cores, from, to, narrow);
    }
    if let Some(map) = page.as_object_mut() {
        map.remove("text_is_data");
        // The note that comes with the record id, which the page no longer carries.
        map.remove("identity");
        // The note that comes with a column read from the core's own row (what was spent).
        map.remove("source_fields");
    }
    Ok(page)
}

/// The filter's list: `[name, trades, profit]` per strategy without the funding rows, then one
/// `[~funding@<core>, 0, money]` per core that was paid or charged funding.
fn strategy_choices(scope: &Scope, filter: &Value, doubles: &Doubles) -> Value {
    let rows = |answer: Result<Value, _>| -> Vec<Value> {
        answer
            .ok()
            .and_then(|answer: Value| answer.get("rows").and_then(Value::as_array).cloned())
            .unwrap_or_default()
    };
    let mut trades = filter.clone();
    trades["exclude_reason"] = json!([FUNDING]);
    let mut list = rows(auto::run(
        "reports_aggregate",
        scope,
        json!({
            "filter": trades,
            "group_by": ["strategy_name"],
            "metrics": ["trades", "profit_usdt_sum", "gross_win_usdt", "gross_loss_usdt", "winrate_pct"],
            "limit": 200,
        }),
    ));
    let mut funding = filter.clone();
    funding["reason"] = json!([FUNDING]);
    for row in rows(auto::run(
        "reports_aggregate",
        scope,
        json!({
            "filter": funding,
            "group_by": ["core"],
            "metrics": ["profit_usdt_sum"],
            "limit": 64,
        }),
    )) {
        let Some(cells) = row.as_array() else { continue };
        let core = match cells.first() {
            Some(Value::String(core)) => core.clone(),
            Some(other) => other.to_string(),
            None => continue,
        };
        let mut money = cells.get(1).cloned().unwrap_or(Value::Null);
        if let Ok(id) = core.parse::<u64>() {
            // A core whose every funding row repeats another core's has no funding of its own.
            if doubles.kept.get(&id) == Some(&0) {
                continue;
            }
            let copies = doubles.sum(|copy| copy.core == id);
            if let (true, Some(sum)) = (copies.rows > 0, money.as_f64()) {
                money = json!(cents(sum - copies.usdt));
            }
        }
        list.push(json!([format!("{FUNDING_CHOICE}{core}"), 0, money]));
    }
    Value::Array(list)
}

// ---------------------------------------------------------------------------------------------
// One wallet's funding, filed by several of its cores

/// The row's legacy display id: with the core, the coin and the time it tells one row from
/// another on a page.
const RECORD_ID: &str = "record_id";

/// How far apart two cores may date one funding payment: each files it when it learns of it.
const FUNDING_SAME_MS: i64 = 5 * 60_000;

/// The most funding rows and trades the search for copies reads.
const DOUBLES_MOST: usize = 200_000;

/// One funding row as the report holds it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FundingRow {
    pub core: u64,
    pub coin: String,
    pub paid_ms: i64,
    pub usdt: Option<f64>,
    /// The amount in the account's own currency: what the exchange paid, the same on every core.
    pub native: Option<f64>,
    pub currency: String,
    pub record: String,
}

impl FundingRow {
    /// What tells the row from every other on a report page.
    fn key(&self) -> String {
        row_key(self.core, &self.coin, self.paid_ms, &self.record, self.native)
    }
}

fn row_key(core: u64, coin: &str, paid_ms: i64, record: &str, native: Option<f64>) -> String {
    let amount = native.map(|amount| format!("{amount:.8e}")).unwrap_or_default();
    format!("{core}|{coin}|{paid_ms}|{record}|{amount}")
}

/// An exchange pays funding once, into the wallet; every core that trades the wallet files the
/// payment in its own report. Of such copies one stays, the rest are these.
#[derive(Debug, Default)]
pub(crate) struct Doubles {
    copies: Vec<FundingRow>,
    keys: HashSet<String>,
    /// How many funding rows each core of a shared wallet keeps.
    kept: HashMap<u64, usize>,
}

/// What some of the copies add up to.
#[derive(Debug, Default, PartialEq)]
struct LeftOut {
    rows: usize,
    usdt: f64,
    /// Copies the report could not value in USDT.
    unvalued: usize,
}

impl LeftOut {
    /// Take the copies out of a report's totals: funding counts in the money, not in the trades.
    fn take_from(&self, totals: &mut Value) {
        if self.rows == 0 {
            return;
        }
        for metric in ["profit_usdt_sum", "funding_usdt"] {
            if let Some(sum) = totals.get(metric).and_then(Value::as_f64) {
                totals[metric] = json!(cents(sum - self.usdt));
            }
        }
        if let Some(unvalued) = totals.get("unvalued").and_then(Value::as_u64) {
            totals["unvalued"] = json!(unvalued.saturating_sub(self.unvalued as u64));
        }
    }
}

/// To the cent, as the report rounds its money.
fn cents(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

impl Doubles {
    fn sum(&self, pick: impl Fn(&FundingRow) -> bool) -> LeftOut {
        let mut out = LeftOut::default();
        for copy in self.copies.iter().filter(|copy| pick(copy)) {
            out.rows += 1;
            match copy.usdt {
                Some(usdt) => out.usdt += usdt,
                None => out.unvalued += 1,
            }
        }
        out
    }

    /// Drop the copies from a page's rows, and the column that told them apart. Returns how
    /// many rows went.
    fn drop_from(&self, page: &mut Value) -> usize {
        let Some(columns) = page.get("columns").and_then(Value::as_array).cloned() else {
            return 0;
        };
        let at = |name: &str| columns.iter().position(|c| c.as_str() == Some(name));
        let record_ix = at(RECORD_ID);
        let place = (at("core"), at("coin"), at("close_utc_ms"), at("reason"));
        let native_ix = at("profit_native");
        let mut dropped = 0;
        if let Some(rows) = page.get_mut("rows").and_then(Value::as_array_mut) {
            let text = |cell: Option<&Value>| match cell {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            };
            let before = rows.len();
            rows.retain_mut(|row| {
                let Some(cells) = row.as_array_mut() else { return true };
                let copy = match place {
                    (Some(core_ix), Some(coin_ix), Some(close_ix), Some(reason_ix)) if !self.keys.is_empty() => {
                        cells.get(reason_ix).and_then(Value::as_str) == Some(FUNDING)
                            && self.keys.contains(&row_key(
                                text(cells.get(core_ix)).parse().unwrap_or(0),
                                &text(cells.get(coin_ix)),
                                cells.get(close_ix).and_then(Value::as_i64).unwrap_or_default(),
                                &text(record_ix.and_then(|ix| cells.get(ix))),
                                native_ix.and_then(|ix| cells.get(ix)).and_then(Value::as_f64),
                            ))
                    }
                    _ => false,
                };
                if let Some(ix) = record_ix.filter(|ix| *ix < cells.len()) {
                    cells.remove(ix);
                }
                !copy
            });
            dropped = before - rows.len();
        }
        if let (Some(ix), Some(columns)) = (record_ix, page.get_mut("columns").and_then(Value::as_array_mut)) {
            columns.remove(ix);
        }
        dropped
    }
}

impl Narrow {
    /// Whether the narrowed report lists this funding row.
    fn lists_funding_of(&self, row: &FundingRow) -> bool {
        let coin = self.coin.trim().replace(['%', '_'], "").to_lowercase();
        if !coin.is_empty() && !row.coin.to_lowercase().contains(&coin) {
            return false;
        }
        let strategy = self.strategy.trim();
        match strategy.strip_prefix(FUNDING_CHOICE) {
            Some(core) => core.parse() == Ok(row.core),
            // A strategy's trades carry no funding rows.
            None => strategy.is_empty(),
        }
    }
}

/// Which of `rows` repeat a payment another core of the same wallet filed too.
///
/// Two rows are one payment when their cores trade one wallet and they name the same coin and
/// the same amount within a few minutes of each other. Cores of different wallets are never
/// matched: equal amounts on two accounts are two payments.
///
/// Args:
///     rows: The funding rows of the cores in question.
///     wallets: Core → the wallet its funding is paid into; equal for cores that share it.
///     held: Whether a core's own trade on a coin was open at a moment: the payment stays with
///         the core whose position it was paid on.
///
/// Returns:
///     Indices into `rows` of the copies to leave out, ascending.
fn copies_among(
    rows: &[FundingRow],
    wallets: &HashMap<u64, u64>,
    held: &dyn Fn(u64, &str, i64) -> bool,
) -> Vec<usize> {
    // Wallet, coin, currency and amount (to nine digits) → the rows, in time order.
    let mut groups: HashMap<(u64, String, String, String), Vec<usize>> = HashMap::new();
    for (ix, row) in rows.iter().enumerate() {
        let Some(wallet) = wallets.get(&row.core) else { continue };
        let Some(amount) = row.native.or(row.usdt).filter(|a| a.is_finite()) else { continue };
        // Valued in USDT alone, the amount is the report's own reckoning: its currency is USDT.
        let currency = if row.native.is_some() { row.currency.to_uppercase() } else { "~USDT".to_owned() };
        groups
            .entry((*wallet, row.coin.to_uppercase(), currency, format!("{amount:.8e}")))
            .or_default()
            .push(ix);
    }
    let mut copies = Vec::new();
    for group in groups.values_mut() {
        group.sort_by_key(|ix| (rows[*ix].paid_ms, rows[*ix].core));
        let mut start = 0;
        while start < group.len() {
            let first = rows[group[start]].paid_ms;
            let end = start + group[start..].iter().take_while(|ix| rows[**ix].paid_ms - first <= FUNDING_SAME_MS).count();
            let payment = &group[start..end];
            start = end;
            let mut cores: Vec<u64> = payment.iter().map(|ix| rows[*ix].core).collect();
            cores.sort_unstable();
            cores.dedup();
            if cores.len() < 2 {
                continue;
            }
            // The keeper: the core whose own position was open; of several or none, the one
            // that filed the payment most often, then the lowest id.
            let count = |core: u64| payment.iter().filter(|ix| rows[**ix].core == core).count();
            let holding: Vec<u64> = cores
                .iter()
                .copied()
                .filter(|core| {
                    payment.iter().any(|ix| rows[*ix].core == *core && held(*core, &rows[*ix].coin, rows[*ix].paid_ms))
                })
                .collect();
            let among = if holding.is_empty() { &cores } else { &holding };
            let keeper = among.iter().copied().max_by(|a, b| count(*a).cmp(&count(*b)).then(b.cmp(a))).unwrap_or(cores[0]);
            copies.extend(payment.iter().copied().filter(|ix| rows[*ix].core != keeper));
        }
    }
    copies.sort_unstable();
    copies
}

/// Every row of a query, read page by page; at most `most`.
fn all_rows(scope: &Scope, filter: &Value, fields: &[&str], most: usize) -> Vec<Vec<Value>> {
    let mut out: Vec<Vec<Value>> = Vec::new();
    let mut offset = 0usize;
    while out.len() < most {
        let answer = match auto::run(
            "reports_query",
            scope,
            json!({ "filter": filter, "fields": fields, "limit": 1000, "offset": offset }),
        ) {
            Ok(answer) => answer,
            Err(e) => {
                log::debug!("отчёт, все строки: {e}");
                break;
            }
        };
        let rows = answer.get("rows").and_then(Value::as_array).cloned().unwrap_or_default();
        let got = rows.len();
        out.extend(rows.into_iter().filter_map(|row| row.as_array().cloned()));
        let more = answer.get("has_more").and_then(Value::as_bool).unwrap_or(false);
        let next = answer.get("next_offset").and_then(Value::as_u64).map_or(offset + got, |n| n as usize);
        if !more || got == 0 || next <= offset {
            break;
        }
        offset = next;
    }
    out
}

/// What the last search for copies was asked and what it found: the export reads the same
/// period page after page.
type DoublesHeld = (u64, Vec<u64>, Vec<(u64, u64)>, i64, i64, Arc<Doubles>);
static DOUBLES: Mutex<Option<DoublesHeld>> = Mutex::new(None);

/// The funding copies among `cores` over [`from`, `to`]: nothing is read unless two of the
/// cores share a wallet.
fn funding_doubles(scope: &Scope, cores: &[u64], wallets: &HashMap<u64, u64>, from: i64, to: i64) -> Arc<Doubles> {
    let mut sharing: Vec<u64> = cores
        .iter()
        .copied()
        .filter(|core| {
            wallets.get(core).is_some_and(|wallet| {
                cores.iter().any(|other| other != core && wallets.get(other) == Some(wallet))
            })
        })
        .collect();
    sharing.sort_unstable();
    sharing.dedup();
    if sharing.is_empty() || sink().is_none() {
        return Arc::new(Doubles::default());
    }
    let generation = generation();
    let of: Vec<(u64, u64)> = sharing.iter().map(|core| (*core, wallets[core])).collect();
    {
        let held = DOUBLES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((g, c, w, f, t, found)) = held.as_ref() {
            if (*g, c.as_slice(), w.as_slice(), *f, *t) == (generation, &sharing[..], &of[..], from, to) {
                return Arc::clone(found);
            }
        }
    }
    let ids: Vec<String> = sharing.iter().map(u64::to_string).collect();
    let cell_text = |cell: Option<&Value>| match cell {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    let rows: Vec<FundingRow> = all_rows(
        scope,
        &json!({ "cores": ids, "from_ms": from, "to_ms": to, "reason": [FUNDING] }),
        &["core", "coin", "close_utc_ms", "profit_usdt", "profit_native", "currency", RECORD_ID],
        DOUBLES_MOST,
    )
    .into_iter()
    .map(|row| FundingRow {
        core: cell_text(row.first()).parse().unwrap_or(0),
        coin: cell_text(row.get(1)),
        paid_ms: row.get(2).and_then(Value::as_i64).unwrap_or_default(),
        usdt: row.get(3).and_then(Value::as_f64),
        native: row.get(4).and_then(Value::as_f64),
        currency: cell_text(row.get(5)),
        record: cell_text(row.get(6)),
    })
    .collect();
    // Which core's own trades held each coin, read only for the coins paid on more than one core.
    let no_trades = |_: u64, _: &str, _: i64| false;
    let candidates = copies_among(&rows, wallets, &no_trades);
    let mut coins: Vec<String> = candidates.iter().map(|ix| rows[*ix].coin.clone()).collect();
    coins.sort_unstable();
    coins.dedup();
    let mut open: HashMap<(u64, String), Vec<(i64, i64)>> = HashMap::new();
    if !coins.is_empty() {
        let until = to.saturating_add(FUNDING_POSITION_MS);
        for row in all_rows(
            scope,
            &json!({
                "cores": ids,
                "coins": coins,
                "from_ms": from.max(until - MAX_WINDOW_MS + 1),
                "to_ms": until,
                "exclude_reason": [FUNDING],
            }),
            &["core", "coin", "open_utc_ms", "close_utc_ms"],
            DOUBLES_MOST,
        ) {
            let core = cell_text(row.first()).parse().unwrap_or(0);
            let (Some(opened), Some(closed)) = (row.get(2).and_then(Value::as_i64), row.get(3).and_then(Value::as_i64))
            else {
                continue;
            };
            open.entry((core, cell_text(row.get(1)).to_uppercase())).or_default().push((opened, closed));
        }
    }
    let held = |core: u64, coin: &str, at: i64| {
        open.get(&(core, coin.to_uppercase())).is_some_and(|spans| {
            spans.iter().any(|(opened, closed)| *opened - FUNDING_SAME_MS <= at && at <= *closed + FUNDING_SAME_MS)
        })
    };
    let copies: Vec<FundingRow> = copies_among(&rows, wallets, &held).into_iter().map(|ix| rows[ix].clone()).collect();
    let mut kept: HashMap<u64, usize> = HashMap::new();
    for row in &rows {
        *kept.entry(row.core).or_default() += 1;
    }
    for copy in &copies {
        if let Some(n) = kept.get_mut(&copy.core) {
            *n = n.saturating_sub(1);
        }
    }
    let found = Arc::new(Doubles { keys: copies.iter().map(FundingRow::key).collect(), copies, kept });
    *DOUBLES.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, sharing, of, from, to, Arc::clone(&found)));
    found
}

/// Funding rows get the strategy of the position they were paid on (column
/// `position_strategy`): the trade of the same core and coin that was open at that moment, as far
/// as the report holds it. The core files funding without a strategy, which read as a hand-placed
/// trade.
fn tag_funding(scope: &Scope, page: &mut Value) {
    let Some(columns) = page.get("columns").and_then(Value::as_array).cloned() else {
        return;
    };
    let at = |name: &str| columns.iter().position(|c| c.as_str() == Some(name));
    let (Some(core_ix), Some(coin_ix), Some(close_ix), Some(reason_ix)) =
        (at("core"), at("coin"), at("close_utc_ms"), at("reason"))
    else {
        return;
    };
    let Some(rows) = page.get_mut("rows").and_then(Value::as_array_mut) else {
        return;
    };
    let mut known: HashMap<(String, String, i64), Option<String>> = HashMap::new();
    for row in rows.iter_mut() {
        let Some(cells) = row.as_array_mut() else { continue };
        let funding = cells.get(reason_ix).and_then(Value::as_str) == Some(FUNDING);
        let position = if funding {
            let core = match cells.get(core_ix) {
                Some(Value::String(core)) => core.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            let coin = cells.get(coin_ix).and_then(Value::as_str).unwrap_or_default().to_owned();
            let paid = cells.get(close_ix).and_then(Value::as_i64).unwrap_or_default();
            known
                .entry((core.clone(), coin.clone(), paid))
                .or_insert_with(|| position_strategy(scope, &core, &coin, paid))
                .clone()
        } else {
            None
        };
        cells.push(json!(position));
    }
    if let Some(columns) = page.get_mut("columns").and_then(Value::as_array_mut) {
        columns.push(json!("position_strategy"));
    }
}

/// The strategy of the trade on `core` and `coin` that was open at `paid`; several at once are
/// named together. `None` when the report holds no such trade (the position is still open, say).
fn position_strategy(scope: &Scope, core: &str, coin: &str, paid: i64) -> Option<String> {
    if core.is_empty() || coin.is_empty() || paid <= 0 {
        return None;
    }
    let answer = auto::run(
        "reports_query",
        scope,
        json!({
            "filter": {
                "cores": [core],
                "coins": [coin],
                "from_ms": paid,
                "to_ms": paid + FUNDING_POSITION_MS,
                "exclude_reason": [FUNDING],
            },
            "fields": ["open_utc_ms", "strategy_name"],
            "limit": 200,
        }),
    )
    .map_err(|e| log::debug!("позиция фандинга: {e}"))
    .ok()?;
    let mut names: Vec<String> = Vec::new();
    for row in answer.get("rows").and_then(Value::as_array).into_iter().flatten() {
        let Some(cells) = row.as_array() else { continue };
        let opened = cells.first().and_then(Value::as_i64).unwrap_or(i64::MAX);
        let Some(name) = cells.get(1).and_then(Value::as_str) else { continue };
        if opened <= paid && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    (!names.is_empty()).then(|| names.join(", "))
}

/// Why a period came out empty, as far as the replica can tell: the newest trade it holds for
/// these cores (whatever the period), how many it holds over the last 30 days, and how many
/// emulator trades the period has, which a report leaves out unless asked.
fn empty_hint(scope: &Scope, cores: &[u64], from: i64, to: i64, narrow: &Narrow) -> Value {
    let core_ids: Vec<String> = cores.iter().map(u64::to_string).collect();
    let newest = auto::run(
        "reports_query",
        scope,
        json!({
            "filter": {
                "cores": core_ids,
                "from_ms": (to - MAX_WINDOW_MS + 1).max(1),
                "to_ms": to,
                "include_emulator": narrow.emulator,
            },
            "fields": ["core", "coin", "close_utc_ms"],
            "limit": 1,
        }),
    )
    .ok()
    .and_then(|answer| answer.get("rows")?.as_array()?.first()?.as_array().cloned());
    let count = |filter: Value| -> Option<u64> {
        auto::run("reports_aggregate", scope, json!({ "filter": filter, "metrics": ["trades"] }))
            .ok()?
            .get("totals")?
            .get("trades")?
            .as_u64()
    };
    let month = count(json!({
        "cores": core_ids,
        "from_ms": (to - 30 * 86_400_000).max(1),
        "to_ms": to,
        "include_emulator": narrow.emulator,
    }));
    let emulator = if narrow.emulator {
        None
    } else {
        let mut with = json!({ "cores": core_ids, "from_ms": from, "to_ms": to, "include_emulator": true });
        Narrow { emulator: false, ..narrow.clone() }.apply(&mut with);
        count(with).filter(|n| *n > 0)
    };
    json!({
        "newest_core": newest.as_ref().and_then(|row| row.first()?.as_str()?.parse::<u64>().ok()),
        "newest_coin": newest.as_ref().and_then(|row| row.get(1)?.as_str().map(str::to_string)),
        "newest_close_ms": newest.as_ref().and_then(|row| row.get(2)?.as_i64()),
        "month_trades": month,
        "emulator_trades": emulator,
    })
}

/// The newest closed trade of the cores, for the chart's corner.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LastDeal {
    pub core: u64,
    pub coin: String,
    /// The chart market the trade belongs to, when the core's catalog names it.
    pub market: String,
    pub short: bool,
    pub close_ms: i64,
    pub profit_usdt: Option<f64>,
    pub profit_native: Option<f64>,
    pub currency: String,
    pub profit_pct: Option<f64>,
}

/// How far back the newest trade is looked for.
const LAST_DEAL_BACK_MS: i64 = 3 * 86_400_000;

/// The newest closed trade over the last few days, or `None` when there was none.
pub(crate) fn last_deal(
    cores: &[u64],
    names: &HashMap<(u64, u64), String>,
    now_ms: i64,
) -> Option<LastDeal> {
    sink()?;
    let cores: Vec<u64> = cores.iter().copied().take(64).collect();
    if cores.is_empty() {
        return None;
    }
    let fields = [
        "core",
        "coin",
        "side",
        "close_utc_ms",
        "profit_usdt",
        "profit_native",
        "currency",
        "profit_pct",
    ];
    let answer = auto::run(
        "reports_query",
        &scope(&cores, names),
        json!({
            "filter": {
                "cores": cores.iter().map(u64::to_string).collect::<Vec<_>>(),
                "from_ms": now_ms - LAST_DEAL_BACK_MS,
                "to_ms": now_ms + 60_000,
                "exclude_reason": [FUNDING],
            },
            "fields": fields,
            "limit": 1,
        }),
    )
    .map_err(|e| log::debug!("последняя сделка: {e}"))
    .ok()?;
    let row = answer.get("rows")?.as_array()?.first()?.as_array()?;
    let at = |i: usize| row.get(i).cloned().unwrap_or(Value::Null);
    Some(LastDeal {
        core: at(0).as_str()?.parse().ok()?,
        coin: at(1).as_str().unwrap_or_default().to_string(),
        market: String::new(),
        short: at(2).as_str() == Some("short"),
        close_ms: at(3).as_i64().unwrap_or_default(),
        profit_usdt: at(4).as_f64(),
        profit_native: at(5).as_f64(),
        currency: at(6).as_str().unwrap_or_default().to_string(),
        profit_pct: at(7).as_f64(),
    })
}

/// A trade of the chart's market drawn on the chart: where it entered and, once closed, where
/// it left.
#[derive(Clone, Debug, PartialEq)]
pub struct TradeMark {
    pub open_ms: i64,
    pub open_price: f64,
    /// Closing time and price; `None` while the position is open.
    pub close: Option<(i64, f64)>,
    /// Closed in parts: when and at what price each went ([`crate::exits`]). Empty for a trade
    /// closed at once or not watched while it closed; `close` is then its only exit.
    pub exits: Vec<(i64, f64)>,
    pub short: bool,
    pub profit_pct: Option<f64>,
}

/// How far back a chart looks for its market's closed trades.
pub(crate) const CHART_TRADES_BACK_MS: i64 = 2 * 86_400_000;

/// The closed trades of one market on one core over the last two days, newest first.
///
/// Args:
///     core: The chart's core.
///     coins: The spellings the report may file the market under: the market and its coin.
///     candles: What the parts of an exit are checked against, where it is known.
pub(crate) fn chart_trades(
    core: u64,
    coins: &[String],
    candles: Option<&crate::exits::Candles>,
    now_ms: i64,
) -> Vec<TradeMark> {
    if sink().is_none() || coins.is_empty() {
        return Vec::new();
    }
    let fields =
        ["open_utc_ms", "close_utc_ms", "buyprice", "sellprice", "side", "profit_pct", "report_uid", "quantity"];
    let answer = auto::run(
        "reports_query",
        &scope(&[core], &HashMap::new()),
        json!({
            "filter": {
                "cores": [core.to_string()],
                "from_ms": now_ms - CHART_TRADES_BACK_MS,
                "to_ms": now_ms + 60_000,
                "coins": coins,
                "exclude_reason": [FUNDING],
            },
            "fields": fields,
            "limit": 300,
        }),
    );
    let answer = match answer {
        Ok(answer) => answer,
        Err(e) => {
            log::debug!("сделки графика: {e}");
            return Vec::new();
        }
    };
    let Some(rows) = answer.get("rows").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut closed: Vec<crate::exits::Closed> = Vec::new();
    let mut trades: Vec<(Option<i64>, TradeMark)> = rows
        .iter()
        .filter_map(|row| {
            let row = row.as_array()?;
            let open_ms = row.first()?.as_i64()?;
            let close_ms = row.get(1)?.as_i64()?;
            let buy = row.get(2)?.as_f64()?;
            let sell = row.get(3)?.as_f64()?;
            if !(buy > 0.0 && sell > 0.0) {
                return None;
            }
            let uid = row.get(6).and_then(Value::as_str).and_then(|uid| uid.parse::<i64>().ok());
            if let (Some(uid), Some(qty)) = (uid, row.get(7).and_then(Value::as_f64)) {
                closed.push(crate::exits::Closed { uid, qty, average: sell, close_ms });
            }
            let mark = TradeMark {
                open_ms,
                open_price: buy,
                close: Some((close_ms, sell)),
                exits: Vec::new(),
                short: row.get(4).and_then(Value::as_str) == Some("short"),
                profit_pct: row.get(5).and_then(Value::as_f64),
            };
            Some((uid, mark))
        })
        .collect();
    let mut parts = crate::exits::parts(core, &closed, candles, now_ms);
    for (uid, trade) in &mut trades {
        if let Some(exits) = uid.and_then(|uid| parts.remove(&uid)) {
            trade.exits = exits;
        }
    }
    trades.into_iter().map(|(_, trade)| trade).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn funding_is_its_own_choice_and_not_manual() {
        let mut filter = json!({ "cores": ["5", "13"] });
        Narrow { strategy: "~funding@13".into(), ..Default::default() }.apply(&mut filter);
        assert_eq!(filter["reason"], json!(["funding"]));
        assert_eq!(filter["cores"], json!(["13"]));

        let mut filter = json!({});
        Narrow { strategy: "#0@5".into(), ..Default::default() }.apply(&mut filter);
        assert_eq!(filter["strategy_name"], "#0@5");
        assert_eq!(filter["exclude_reason"], json!(["funding"]));

        let mut filter = json!({});
        Narrow { strategy: "AI - 1".into(), ..Default::default() }.apply(&mut filter);
        assert_eq!(filter["strategy_name"], "AI - 1");
        assert!(filter.get("exclude_reason").is_none());
        assert!(is_manual("#0@12") && !is_manual("#0@") && !is_manual("#5@2"));
    }

    fn paid(core: u64, coin: &str, at_ms: i64, amount: f64, record: &str) -> FundingRow {
        FundingRow {
            core,
            coin: coin.into(),
            paid_ms: at_ms,
            usdt: Some(amount),
            native: Some(amount),
            currency: "USDT".into(),
            record: record.into(),
        }
    }

    const HOUR: i64 = 3_600_000;

    #[test]
    fn one_wallets_funding_filed_by_two_cores_is_one_payment() {
        // Cores 1 and 2 trade one wallet, core 3 another.
        let wallets = HashMap::from([(1, 77), (2, 77), (3, 99)]);
        let rows = vec![
            paid(1, "IOTX", 10 * HOUR, 22.03, "a"),
            // The same payment as core 2 filed it, two seconds later.
            paid(2, "IOTX", 10 * HOUR + 2_000, 22.03, "b"),
            // Another account paid the same amount: its own payment.
            paid(3, "IOTX", 10 * HOUR, 22.03, "c"),
            // The next payment, eight hours on, on core 2 alone.
            paid(2, "IOTX", 18 * HOUR, 22.03, "d"),
            // Another coin and another amount at the same moment.
            paid(2, "SOL", 10 * HOUR, -1.5, "e"),
            paid(1, "SOL", 10 * HOUR, -1.4, "f"),
        ];
        // Core 2's own trade held IOTX: the payment stays with it, core 1's row is the copy.
        let held = |core: u64, coin: &str, _: i64| core == 2 && coin == "IOTX";
        assert_eq!(copies_among(&rows, &wallets, &held), vec![0]);
        // Nobody's trade is known: the lowest core keeps it.
        let nobody = |_: u64, _: &str, _: i64| false;
        assert_eq!(copies_among(&rows, &wallets, &nobody), vec![1]);
        // No shared wallet, nothing is a copy.
        let apart = HashMap::from([(1, 1), (2, 2), (3, 3)]);
        assert!(copies_among(&rows, &apart, &nobody).is_empty());
        assert!(copies_among(&rows, &HashMap::new(), &nobody).is_empty());
    }

    #[test]
    fn copies_leave_the_page_and_the_totals() {
        let copy = paid(1, "IOTX", 10 * HOUR, 22.03, "a");
        let doubles = Doubles {
            keys: HashSet::from([copy.key()]),
            copies: vec![copy],
            kept: HashMap::from([(1, 0), (2, 3)]),
        };
        let mut page = json!({
            "columns": ["core", "coin", "close_utc_ms", "profit_native", "reason", "record_id"],
            "rows": [
                ["1", "IOTX", 10 * HOUR, 22.03, "funding", "a"],
                ["2", "IOTX", 10 * HOUR + 2_000, 22.03, "funding", "b"],
                // A trade with the copy's place and time is a trade.
                ["1", "IOTX", 10 * HOUR, 22.03, "sell", "a"],
                // Another payment the core filed at that very moment is its own.
                ["1", "IOTX", 10 * HOUR, 3.5, "funding", "a"],
            ],
        });
        assert_eq!(doubles.drop_from(&mut page), 1);
        assert_eq!(page["columns"], json!(["core", "coin", "close_utc_ms", "profit_native", "reason"]));
        assert_eq!(
            page["rows"],
            json!([
                ["2", "IOTX", 10 * HOUR + 2_000, 22.03, "funding"],
                ["1", "IOTX", 10 * HOUR, 22.03, "sell"],
                ["1", "IOTX", 10 * HOUR, 3.5, "funding"]
            ])
        );

        let mut totals = json!({ "trades": 4, "profit_usdt_sum": 60.5, "funding_usdt": 44.06, "unvalued": 0 });
        doubles.sum(|_| true).take_from(&mut totals);
        assert_eq!(totals, json!({ "trades": 4, "profit_usdt_sum": 38.47, "funding_usdt": 22.03, "unvalued": 0 }));

        // What a narrowed report would have listed of the copies.
        let all = Narrow::default();
        let other_coin = Narrow { coin: "sol".into(), ..Default::default() };
        let this_coin = Narrow { coin: "iot".into(), ..Default::default() };
        let its_funding = Narrow { strategy: "~funding@1".into(), ..Default::default() };
        let others_funding = Narrow { strategy: "~funding@2".into(), ..Default::default() };
        let a_strategy = Narrow { strategy: "AI - 1".into(), ..Default::default() };
        let rows = |narrow: &Narrow| doubles.sum(|copy| narrow.lists_funding_of(copy)).rows;
        assert_eq!(
            [rows(&all), rows(&other_coin), rows(&this_coin), rows(&its_funding), rows(&others_funding), rows(&a_strategy)],
            [1, 0, 1, 1, 0, 0]
        );
    }

    #[test]
    fn a_page_without_copies_only_loses_the_record_column() {
        let mut page = json!({ "columns": ["core", "reason", "record_id"], "rows": [["1", "funding", "a"], ["2", "sell", null]] });
        assert_eq!(Doubles::default().drop_from(&mut page), 0);
        assert_eq!(page, json!({ "columns": ["core", "reason"], "rows": [["1", "funding"], ["2", "sell"]] }));
    }
}
