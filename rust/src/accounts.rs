//! The total balance taken apart: one entry per exchange account, its wallets and what they hold.
//!
//! Several cores often trade on one exchange account, and each of them reports the whole
//! account's wallets. A plain list per core would show that money once per core. The cores are
//! grouped here the way the total folds them (`moon_core::session::balances`): by the account's
//! identity the exchange gave each core in `AuthCheck`, and the wallet where spot and futures keep
//! apart. Each wallet is shown once, with the coins it holds — the exchange's own wallet list,
//! which one core of the wallet asks for — so nothing appears twice. A coin in an open order is
//! counted where the order holds it: a buy holds the quote coin, a sell the coin sold; the order
//! itself is not listed. A wallet is worth what its coins are, USDT and USDC at one dollar.
//!
//! The wallets are then gathered into the exchange account they belong to — Binance by the
//! account's uid, other exchanges by their account id or address, as each core stated it — so one
//! account shows once with its spot, futures and coin-margined wallets inside. The account's
//! number is never shown: the app gets a stable hash of it to keep the name the user gives it.
//!
//! A core that never stated its account (a Binance core whose `AuthCheck` carried no uid) cannot
//! be placed, and its wallet would stand alone — counted again when it is in fact the wallet of an
//! account listed above. The user can say whose it is ([`set_links`]): the wallet then joins that
//! account, and where the account already has a wallet of that market, it is that wallet and is
//! not counted again.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moon_core::config::{AppConfig, TotalMode};
use moon_core::feed::OrderRow;
use moon_core::session::balances::{aggregate_account_figures, core_total_mode, AccountReading, BalanceFigures, ReportedWallet};
use moon_core::session::{BalanceState, CoreId, SessionManager};
use moon_core::venue::{AccountMergeKey, Brand, MarketKind, WalletScope};
use serde::Serialize;

/// A holding worth less than this, in USDT, is counted among the small ones, not listed.
const DUST_USDT: f64 = 1.0;

/// A core's wallet list is asked for again no sooner than this.
const REFRESH_EVERY: Duration = Duration::from_secs(30);

/// Price the wallet's coins that have no price from their core: by the exchange's public price
/// where `public` has one, else by the last price the coin was seen at, marked as such. A coin
/// priced either way by its core or by the exchange leaves its price for later: a coin whose only
/// price stood on an order it no longer has would otherwise drop out of the balance
/// ([`crate::coin_prices`]).
fn fill_prices(exchange: &str, assets: &mut [AssetDto], now: i64, public: impl Fn(&str) -> Option<f64>) {
    for asset in assets {
        if asset.kind != "coin" || stable(&asset.coin) || !(asset.amount > 0.0) {
            continue;
        }
        if !asset.value.is_some_and(|value| value > 0.0) {
            if let Some(price) = public(&asset.coin) {
                asset.value = Some(asset.amount * price);
            }
        }
        match asset.value {
            Some(value) if value > 0.0 => crate::coin_prices::note(exchange, &asset.coin, value / asset.amount, now),
            _ => {
                if let Some(seen) = crate::coin_prices::last(exchange, &asset.coin, now) {
                    asset.value = Some(asset.amount * seen.usd);
                    asset.price_at_ms = Some(seen.at_ms);
                }
            }
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// When each core's wallet list was last asked for.
static ASKED: Mutex<Option<HashMap<CoreId, Instant>>> = Mutex::new(None);

/// The accounts the user tied cores of unknown account to: core name → account key.
static LINKS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Replace the user's ties of cores to accounts (core name → the account's `key`). The phone
/// keeps them and sends them at each connection and on each change.
pub fn set_links(links: HashMap<String, String>) {
    *LINKS.lock().unwrap_or_else(|e| e.into_inner()) = Some(links);
}

fn links() -> HashMap<String, String> {
    LINKS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

#[derive(Serialize)]
pub struct AccountsDto {
    /// What all the accounts below hold together, USDT and USDC at one dollar.
    pub total: Option<f64>,
    /// Exchange accounts: by exchange name, then by the account's number on that exchange.
    pub accounts: Vec<ExchangeAccountDto>,
    /// Cores set to stay out of the total.
    pub excluded: Vec<String>,
}

/// One exchange account with its wallets.
#[derive(Serialize)]
pub struct ExchangeAccountDto {
    /// Stable across launches, for the name the user gives the account: a hash of the exchange
    /// and the account's number, never the number itself; `core:<id>` for an unknown account.
    pub key: String,
    pub exchange: String,
    pub brand: String,
    /// The account's place among this exchange's accounts, from 1; 0 when it is the only one, or
    /// unknown.
    pub number: u32,
    /// The cores stated which account they trade; false for a core that did not.
    pub known: bool,
    /// The sum of its wallets' balances; `None` while none has one.
    pub total: Option<f64>,
    pub wallets: Vec<WalletDto>,
    /// Cores of unknown account the user tied to this one: their wallet joined it, or was this
    /// account's own wallet and was not counted again.
    pub linked: Vec<String>,
}

/// One wallet of an account: spot, futures, coin-margined, or the one wallet of an exchange that
/// keeps everything together.
#[derive(Serialize)]
pub struct WalletDto {
    /// `spot`, `futures`, `quarterly`; `unified` where cores of several kinds share the account
    /// (an exchange keeping spot and futures in one wallet); `staking` for what a Hyperliquid
    /// account staked; empty while unknown.
    pub kind: &'static str,
    /// The account currency, `USDT`.
    pub currency: String,
    /// The Hyperliquid HIP-3 book the wallet is the margin of (`xyz`); absent for any other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book: Option<String>,
    /// Every core trading this account, the counted one first.
    pub cores: Vec<String>,
    /// `live`, `stale` (from before a lost connection), `awaiting` or `unpriced`.
    pub state: &'static str,
    pub total: Option<f64>,
    /// The coins it holds, largest first.
    pub assets: Vec<AssetDto>,
    /// Holdings under [`DUST_USDT`] or with no price: how many, and what the priced ones are worth.
    pub small_count: u32,
    pub small_usdt: f64,
    /// Of a `staking` wallet: the amount on its way out, absent when none is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withdrawing: Option<f64>,
    /// What the counted core itself says the wallet is worth, where that figure can be used.
    pub figure: Option<f64>,
    pub decisions: Vec<String>,
}

#[derive(Serialize)]
pub struct AssetDto {
    /// `coin` (a held coin) or `cash` (the account's own currency).
    pub kind: &'static str,
    pub coin: String,
    /// The whole amount, what stands in orders included.
    pub amount: f64,
    /// Worth in USDT; `None` with no price.
    pub value: Option<f64>,
    /// Whether an open order of the wallet's cores holds the coin: such a coin shows as a line of
    /// its own even with no price, where another coin without one is counted among the small.
    #[serde(skip)]
    pub in_order: bool,
    /// When `value` is the coin's last known price and not a current one: when that price was
    /// seen, Unix ms ([`crate::coin_prices`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_at_ms: Option<i64>,
}

struct Member {
    id: CoreId,
    name: String,
    figures: BalanceFigures,
    merge: Option<AccountMergeKey>,
    /// Where the total does not fold the exchange (Gate, HTX: their cores state only a deposit
    /// address): the address and the market, so cores of one address and market show as one
    /// wallet here.
    by_address: Option<(Brand, String, MarketKind)>,
    /// A Hyperliquid futures core on a HIP-3 deployer's book (`xyz`): that book has its own
    /// margin, a wallet of its own beside the main book's in the same account. `None` for the
    /// main book, a spot core and any other exchange.
    book: Option<String>,
    mode: TotalMode,
}

/// The main screen's «Общий баланс»: what all the accounts hold together, the same figure the
/// balances window shows. A core's own figure is its account currency only — a spot core leaves
/// out the coins it bought — so the sum goes by the exchange's wallet lists instead. A futures
/// wallet's list does not come by itself, so each wallet's list is asked for again, at most every
/// 30 s per core, while the app runs.
pub fn total(session: &SessionManager, config: &AppConfig) -> Option<f64> {
    let accounts = accounts(session, config, true);
    // Written down as it goes, for the change since the day and the month began.
    let mut wallets: std::collections::BTreeMap<String, f64> = Default::default();
    for account in &accounts.accounts {
        for wallet in account.wallets.iter().filter(|w| matches!(w.state, "live" | "stale")) {
            let Some(total) = wallet.total else { continue };
            let book = wallet.book.as_deref().unwrap_or_default();
            *wallets.entry(format!("{}|{}|{book}", account.key, wallet.kind)).or_default() += total;
        }
    }
    let cores = config
        .servers
        .iter()
        .filter(|s| s.active && config.group(&s.group).active)
        .filter(|s| core_total_mode(&config.servers, s.id) != TotalMode::Exclude)
        .map(|s| s.id)
        .collect();
    crate::balance_log::note(wallets, cores, now_ms());
    accounts.total
}

/// The accounts behind the total, each once. With `refresh`, a live core of each wallet is asked
/// for the wallet list again (coins some exchanges list only there), at most every 30 s per core.
pub fn accounts(session: &SessionManager, config: &AppConfig, refresh: bool) -> AccountsDto {
    let store = session.store();
    let mut members: Vec<Member> = Vec::new();
    let mut figures: Vec<(CoreId, String, AccountReading)> = Vec::new();
    for server in &config.servers {
        if !(server.active && config.group(&server.group).active) {
            continue;
        }
        let Some(data) = store.core(server.id) else { continue };
        let reading = BalanceFigures {
            state: data.balance_state(),
            free: data.assets.global.free_usdt,
            total: data.assets.global.total_usdt,
        };
        figures.push((server.id, server.name.clone(), data.account_reading()));
        let merge = session.account_merge_key(server.id);
        let by_address = merge
            .is_none()
            .then(|| session.core_venues().get(&server.id).and_then(|v| v.resolved()))
            .flatten()
            .filter(|venue| venue.brand.wallet_scope() == WalletScope::NeverFold)
            .and_then(|venue| account_of(session, server.id).map(|(brand, id)| (brand, id, venue.kind)));
        let book = match session.core_market(server.id) {
            Some(moon_core::venue::market::CoreMarket::Deployer(name)) if !name.trim().is_empty() => {
                Some(name.trim().to_ascii_lowercase())
            }
            _ => None,
        };
        members.push(Member {
            id: server.id,
            name: server.name.clone(),
            figures: reading,
            merge,
            by_address,
            book,
            mode: core_total_mode(&config.servers, server.id),
        });
    }
    // The cores' own figures summed, for when no wallet has a figure yet.
    let sum = aggregate_account_figures(session, &config.servers, &figures).sum;

    // Groups in first-seen order, as the total folds them: `Exclude` stays out, `Separate` and an
    // unknown account stand alone, `Auto` cores of one account form one group. Cores of Gate and
    // HTX, which the total never folds, group here by their deposit address and market: one
    // address is one account, and its cores on one market read the same wallet.
    let mut excluded = Vec::new();
    let mut groups: Vec<Vec<&Member>> = Vec::new();
    for member in &members {
        match (member.mode, &member.merge) {
            (TotalMode::Exclude, _) => excluded.push(member.name.clone()),
            (TotalMode::Auto, None) if member.by_address.is_some() => {
                let existing = groups.iter_mut().find(|g| {
                    g[0].mode == TotalMode::Auto && g[0].merge.is_none() && g[0].by_address == member.by_address
                });
                match existing {
                    Some(group) => group.push(member),
                    None => groups.push(vec![member]),
                }
            }
            (TotalMode::Separate, _) | (TotalMode::Auto, None) => groups.push(vec![member]),
            (TotalMode::Auto, Some(key)) => {
                // One account, but each HIP-3 book its own wallet: the main book's cores and the
                // `xyz` book's do not read the same margin, and folding them kept only one.
                let existing = groups.iter_mut().find(|g| {
                    g[0].mode == TotalMode::Auto && g[0].merge.as_ref() == Some(key) && g[0].book == member.book
                });
                match existing {
                    Some(group) => group.push(member),
                    None => groups.push(vec![member]),
                }
            }
        }
    }

    let mut wallets: Vec<(Option<(Brand, String)>, CoreId, WalletDto)> = Vec::with_capacity(groups.len());
    for group in groups {
        // The reading the total counts: the usable one with the largest total, the earliest on a
        // tie; with none usable, the first.
        let kept = group
            .iter()
            .rev()
            .filter(|m| m.figures.usable())
            .max_by(|a, b| a.figures.total.total_cmp(&b.figures.total))
            .copied()
            .unwrap_or(group[0]);
        let mut ordered: Vec<&Member> = vec![kept];
        ordered.extend(group.iter().copied().filter(|m| m.id != kept.id));
        // A wallet belongs to a known account when the total folds it by account, or, on Gate and
        // HTX, by the deposit address its cores state.
        let owner = if kept.merge.is_some() || kept.by_address.is_some() { account_of(session, kept.id) } else { None };
        let mut dto = wallet(session, &ordered, refresh);
        // Keep one asset list per account group. Summing that list per currency
        // would duplicate coins when multiple cores return the same list.
        if dto.kind == "futures" && kept.merge.as_ref().map(|k| k.brand()) == Some(Brand::Binance) {
            let rows: Vec<_> = figures.iter()
                .filter(|(id, _, _)| group.iter().any(|m| m.id == *id))
                .cloned().collect();
            if rows.iter().any(|(_, _, r)| r.wallet != ReportedWallet::Unknown) {
                let sum = aggregate_account_figures(session, &config.servers, &rows).sum;
                dto.decisions.extend(rows.iter().map(|(_, name, r)| format!("{} · {:?} {}", name, r.wallet, r.currency)));
                dto.total = sum.total;
                dto.figure = sum.total;
                dto.state = if sum.awaiting > 0 { "awaiting" }
                    else if sum.unpriced > 0 { "unpriced" }
                    else if sum.stale > 0 { "stale" }
                    else { "live" };
            }
        }
        wallets.push((owner, kept.id, dto));
    }

    settle_books(&mut wallets, |core| {
        addresses_of(session, core).iter().find_map(|address| crate::hl_mode::mode(address))
    });
    let staked = staking_wallets(session, &wallets);
    wallets.extend(staked);
    let names: HashMap<CoreId, String> = members.iter().map(|m| (m.id, m.name.clone())).collect();
    let accounts = gather(session, wallets, &names, &links());
    // What the accounts here hold together; the main screen's total is this same figure.
    let totals: Vec<f64> = accounts.iter().filter_map(|a| a.total).collect();
    let total = if totals.is_empty() { sum.total } else { Some(totals.iter().sum()) };
    AccountsDto { total, accounts, excluded }
}

/// Settle the HIP-3 books' wallets of accounts that also show a main one.
///
/// Under a unified account the books draw on one pool, and an `xyz` core reports that pool again:
/// its wallet folds back into the main one (its cores join it) so the pool is counted once. In
/// the standard mode the book has a balance of its own and its wallet stays. The exchange states
/// the mode (`mode_of`). Until it does, the figures decide: a wallet is the main one seen again
/// only when it lists the main one's very coins and its core counts no other sum than those.
///
/// A book with a balance of its own may still list the main wallet's coins, as the core's answer
/// about the exchange's wallets is not always the book's. The core's own figure is then the
/// book's balance and stands in for that list.
fn settle_books(
    wallets: &mut Vec<(Option<(Brand, String)>, CoreId, WalletDto)>,
    mode_of: impl Fn(CoreId) -> Option<crate::hl_mode::Mode>,
) {
    let mut i = 0;
    while i < wallets.len() {
        let (owner, core, wallet) = &wallets[i];
        let main = if wallet.book.is_some() && owner.is_some() {
            wallets.iter().position(|(o, _, main)| o == owner && main.book.is_none())
        } else {
            None
        };
        let Some(main) = main else {
            i += 1;
            continue;
        };
        let repeats = same_pool(wallet, &wallets[main].2);
        let own_sum = repeats && counts_another_sum(wallet);
        let mode = mode_of(*core);
        let fold = match mode {
            Some(crate::hl_mode::Mode::OnePool) => true,
            Some(crate::hl_mode::Mode::Separate) | None => repeats && !own_sum,
        };
        let reason = match mode {
            Some(crate::hl_mode::Mode::OnePool) => "Unified",
            Some(crate::hl_mode::Mode::Separate) => "Standard",
            None => "mode unknown",
        };
        let decision = format!("{} · {} · {}", wallet.book.as_deref().unwrap_or("HIP-3"), reason,
            if fold { "shared pool" } else if own_sum { "core balance" } else { "separate" });
        if fold {
            wallets[main].2.decisions.push(decision);
            let (_, _, book) = wallets.remove(i);
            let main = if main > i { main - 1 } else { main };
            wallets[main].2.cores.extend(book.cores);
            continue;
        }
        wallets[i].2.decisions.push(decision);
        if own_sum {
            let wallet = &mut wallets[i].2;
            let sum = wallet.figure.unwrap_or(0.0);
            wallet.assets = vec![AssetDto {
                kind: "cash",
                coin: wallet.currency.trim().to_ascii_uppercase(),
                amount: sum,
                value: Some(sum),
                in_order: false,
                price_at_ms: None,
            }];
            (wallet.small_count, wallet.small_usdt) = (0, 0.0);
            wallet.total = Some(sum);
        }
        i += 1;
    }
}

/// Whether the wallet's core counts a sum its listed coins do not make up. Up to one percent, or
/// a dollar, is the open positions' result and rounding.
fn counts_another_sum(wallet: &WalletDto) -> bool {
    let Some(figure) = wallet.figure else { return false };
    let coins: f64 = wallet.assets.iter().filter_map(|a| a.value).sum::<f64>() + wallet.small_usdt;
    (figure - coins).abs() > (coins.abs() * 0.01).max(1.0)
}

/// Whether every coin `book` holds stands in `main` with the same amount.
fn same_pool(book: &WalletDto, main: &WalletDto) -> bool {
    let held: Vec<&AssetDto> = book.assets.iter().filter(|a| a.amount > 0.0).collect();
    !held.is_empty()
        && held.iter().all(|a| {
            main.assets.iter().any(|m| {
                m.coin.eq_ignore_ascii_case(&a.coin) && (m.amount - a.amount).abs() <= 1e-9_f64.max(a.amount.abs() * 1e-9)
            })
        })
}

/// The exchange account a core trades, by the same field the total folds it by: the uid on
/// Binance, else the account id, else the address. `None` when the core stated none.
fn account_of(session: &SessionManager, core: CoreId) -> Option<(Brand, String)> {
    let brand = session.core_venues().get(&core).and_then(|v| v.resolved())?.brand;
    let identity = session.account_identity(core)?;
    let id = match brand {
        Brand::Binance => identity.binance_uid?.to_string(),
        _ => identity.account_id.or(identity.address)?,
    };
    Some((brand, id))
}

/// The futures wallet a core's funding is paid into, as a number equal for the cores that share
/// it: the exchange, the account, the market and its book, and the account's currency. `None`
/// for a spot core, which is paid no funding, and for a core that stated no account.
pub fn funding_wallet(session: &SessionManager, core: CoreId) -> Option<u64> {
    let venue = session.core_venues().get(&core).and_then(|v| v.resolved())?;
    if venue.kind == MarketKind::Spot {
        return None;
    }
    let (brand, id) = account_of(session, core)?;
    Some(stable_hash(&format!(
        "{brand:?}|{id}|{:?}|{:?}|{}",
        venue.kind,
        session.core_market(core),
        session.core_base(core).unwrap_or_default().trim().to_uppercase(),
    )))
}

/// FNV-1a, 64 bits: a hash that stays the same across builds, for keys kept on the phone.
fn stable_hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// An exchange account while its wallets are gathered.
struct Gathered {
    exchange: String,
    brand: String,
    /// The account's number on the exchange; `None` for a core that stated none.
    id: Option<String>,
    key: String,
    wallets: Vec<WalletDto>,
    linked: Vec<String>,
}

/// Put the wallet of core `name`, which the user tied to the account `key`, into that account.
/// A wallet of a market the account already has is that same wallet, read by another core: it is
/// not added, so not counted again. Of a market the account lacks, it is the account's wallet of
/// that market. Gives the wallet back when no known account has that key now.
fn tie(gathered: &mut [Gathered], key: &str, name: String, wallet: WalletDto) -> Option<WalletDto> {
    let Some(account) = gathered.iter_mut().find(|g| g.key == key && g.id.is_some()) else {
        return Some(wallet);
    };
    if !account.wallets.iter().any(|w| w.kind == wallet.kind && w.book == wallet.book) {
        account.wallets.push(wallet);
    }
    account.linked.push(name);
    None
}

/// The wallets gathered into their exchange accounts. Accounts go by exchange name; one
/// exchange's known accounts are numbered by their account number (shorter first, so numeric
/// uids count up), and a wallet whose account is unknown stands alone after them.
fn gather(
    session: &SessionManager,
    wallets: Vec<(Option<(Brand, String)>, CoreId, WalletDto)>,
    names: &HashMap<CoreId, String>,
    links: &HashMap<String, String>,
) -> Vec<ExchangeAccountDto> {
    let mut gathered: Vec<Gathered> = Vec::new();
    // Wallets of unknown account the user tied to an account: placed once the accounts stand.
    let mut tied: Vec<(String, String, CoreId, WalletDto)> = Vec::new();
    for (owner, core, wallet) in wallets {
        if owner.is_none() {
            if let Some(name) = names.get(&core) {
                if let Some(key) = links.get(name) {
                    tied.push((key.clone(), name.clone(), core, wallet));
                    continue;
                }
            }
        }
        let venue = session.core_venues().get(&core);
        let resolved = venue.and_then(|v| v.resolved());
        let exchange = match resolved {
            Some(r) => r.brand.display().to_string(),
            None => venue.map(|v| v.reported.clone()).unwrap_or_default(),
        };
        let brand = resolved.map(|r| r.brand.slug().to_string()).unwrap_or_default();
        match owner {
            Some((owner_brand, id)) => {
                let key = format!("{}:{:016x}", owner_brand.slug(), stable_hash(&format!("{}:{id}", owner_brand.slug())));
                match gathered.iter_mut().find(|g| g.key == key) {
                    Some(account) => account.wallets.push(wallet),
                    None => gathered.push(Gathered {
                        exchange,
                        brand,
                        id: Some(id),
                        key,
                        wallets: vec![wallet],
                        linked: Vec::new(),
                    }),
                }
            }
            None => gathered.push(unknown(session, core, wallet)),
        }
    }
    // An account not listed now (its cores off) leaves a tied wallet standing alone, as before
    // the tie.
    for (key, name, core, wallet) in tied {
        if let Some(wallet) = tie(&mut gathered, &key, name, wallet) {
            gathered.push(unknown(session, core, wallet));
        }
    }
    fn unknown(session: &SessionManager, core: CoreId, wallet: WalletDto) -> Gathered {
        let venue = session.core_venues().get(&core);
        let resolved = venue.and_then(|v| v.resolved());
        Gathered {
            exchange: match resolved {
                Some(r) => r.brand.display().to_string(),
                None => venue.map(|v| v.reported.clone()).unwrap_or_default(),
            },
            brand: resolved.map(|r| r.brand.slug().to_string()).unwrap_or_default(),
            id: None,
            key: format!("core:{core}"),
            wallets: vec![wallet],
            linked: Vec::new(),
        }
    }
    // Known accounts in account-number order, unknown ones after, exchanges by name.
    gathered.sort_by(|a, b| {
        a.exchange.to_lowercase().cmp(&b.exchange.to_lowercase()).then_with(|| match (&a.id, &b.id) {
            (Some(x), Some(y)) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        })
    });
    let kind_rank = |kind: &str| match kind {
        "spot" => 0,
        "futures" => 1,
        "quarterly" => 2,
        "staking" => 4,
        _ => 3,
    };
    let mut out: Vec<ExchangeAccountDto> = Vec::with_capacity(gathered.len());
    for account in gathered {
        let known_here = |e: &str| out.iter().filter(|a| a.exchange == e && a.known).count();
        let number = if account.id.is_some() { known_here(&account.exchange) as u32 + 1 } else { 0 };
        let mut wallets = account.wallets;
        wallets.sort_by_key(|w| kind_rank(w.kind));
        let totals: Vec<f64> = wallets.iter().filter_map(|w| w.total).collect();
        out.push(ExchangeAccountDto {
            key: account.key,
            exchange: account.exchange,
            brand: account.brand,
            number,
            known: account.id.is_some(),
            total: (!totals.is_empty()).then(|| totals.iter().sum()),
            wallets,
            linked: account.linked,
        });
    }
    // An exchange with a single known account gets no number.
    let mut counts: HashMap<String, u32> = HashMap::new();
    for account in out.iter().filter(|a| a.known) {
        *counts.entry(account.exchange.clone()).or_default() += 1;
    }
    for account in &mut out {
        if account.known && counts.get(&account.exchange) == Some(&1) {
            account.number = 0;
        }
    }
    out
}

fn wallet(session: &SessionManager, members: &[&Member], refresh: bool) -> WalletDto {
    let store = session.store();
    let kept = members[0];
    let resolved = session.core_venues().get(&kept.id).and_then(|v| v.resolved());
    let kind_name = |kind: Option<MarketKind>| match kind {
        Some(MarketKind::Spot) => "spot",
        Some(MarketKind::Futures) => "futures",
        Some(MarketKind::Quarterly) => "quarterly",
        None => "",
    };
    let kind = kind_name(resolved.map(|r| r.kind));
    let mixed = members
        .iter()
        .map(|m| kind_name(resolved_kind(session, m.id)))
        .filter(|k| !k.is_empty())
        .any(|k| k != kind);
    let kind = if mixed { "unified" } else { kind };
    let data = store.core(kept.id);
    let currency = data.map(|d| d.assets.base_currency.clone()).unwrap_or_default();
    let state = match kept.figures.state {
        BalanceState::Live => "live",
        BalanceState::Stale => "stale",
        BalanceState::Awaiting => "awaiting",
        BalanceState::Unpriced => "unpriced",
    };
    let usable = kept.figures.usable();

    if refresh {
        // The wallet lists: what the exchange holds in each wallet, coins in orders included.
        // One live core of each market the wallet's cores trade: a spot core and a futures core
        // of one account do not answer the same ([`one_per_kind`]).
        let standing = standing_of(session, members);
        for at in one_per_kind(&standing, |core| core.live) {
            ask_wallets(session, members[at].id);
        }
    }

    let mut assets = wallet_assets(session, members, kind);
    if let Some(exchange) = resolved.map(|r| r.brand.slug()) {
        // Hyperliquid states every spot pair's price in public: a coin its core does not price
        // takes the exchange's own ([`crate::hl_prices`]).
        let public = |coin: &str| if exchange == "hyperliquid" { crate::hl_prices::price(coin) } else { None };
        fill_prices(exchange, &mut assets, now_ms(), public);
        crate::coin_prices::save_if_due();
    }
    let priced: Vec<f64> = assets.iter().filter_map(|a| a.value).collect();
    let total = wallet_total(&priced, usable.then_some(kept.figures.total));
    // The account's own currency always shows; a coin worth under a dollar, or with no price, is
    // counted among the small ones.
    let mut small_count = 0u32;
    let mut small_usdt = 0.0;
    assets.retain(|a| {
        let small = small(a);
        if small {
            small_count += 1;
            small_usdt += a.value.unwrap_or(0.0);
        }
        !small
    });
    assets.sort_by(|a, b| b.value.unwrap_or(-1.0).total_cmp(&a.value.unwrap_or(-1.0)));

    WalletDto {
        kind,
        currency,
        book: kept.book.clone(),
        cores: members.iter().map(|m| m.name.clone()).collect(),
        state,
        total,
        assets,
        small_count,
        small_usdt,
        withdrawing: None,
        decisions: Vec::new(),
        figure: usable.then_some(kept.figures.total).filter(|t| t.is_finite() && *t > 0.0),
    }
}

/// The addresses a Hyperliquid core stated for its account, as the exchange writes them.
fn addresses_of(session: &SessionManager, core: CoreId) -> Vec<String> {
    let Some(identity) = session.account_identity(core) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for text in [identity.account_id, identity.address].into_iter().flatten() {
        let text = text.trim().to_ascii_lowercase();
        if crate::hl_staking::is_address(&text) && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

/// The staked HYPE of the Hyperliquid accounts among `wallets`, a wallet of its own for each: the
/// exchange states it by the account's address ([`crate::hl_staking`]), no core does.
fn staking_wallets(
    session: &SessionManager,
    wallets: &[(Option<(Brand, String)>, CoreId, WalletDto)],
) -> Vec<(Option<(Brand, String)>, CoreId, WalletDto)> {
    let mut known: Vec<(&(Brand, String), CoreId, Vec<crate::hl_staking::Stake>, Vec<String>)> = Vec::new();
    for (owner, core, _) in wallets {
        let Some(owner) = owner.as_ref().filter(|(brand, _)| *brand == Brand::Hyperliquid) else { continue };
        let addresses = addresses_of(session, *core);
        let stakes = addresses.iter().filter_map(|address| crate::hl_staking::stake(address)).collect();
        known.push((owner, *core, stakes, addresses));
    }
    let price = |coin: &str| crate::hl_prices::price(coin);
    once_per_master(known)
        .into_iter()
        .map(|(owner, core, stake)| (Some(owner), core, staking_wallet(&stake, price)))
        .collect()
}

/// Each stake once, with the account it shows in: a sub-account's cores and its master's lead to
/// one stake, which is the master's to show; with no core on the master, the first account that
/// leads to it. Accounts with nothing staked have none.
fn once_per_master(
    known: Vec<(&(Brand, String), CoreId, Vec<crate::hl_staking::Stake>, Vec<String>)>,
) -> Vec<((Brand, String), CoreId, crate::hl_staking::Stake)> {
    // (account, core, stake, whether the account is the master itself)
    let mut out: Vec<((Brand, String), CoreId, crate::hl_staking::Stake, bool)> = Vec::new();
    for (owner, core, stakes, addresses) in known {
        for stake in stakes.into_iter().filter(|stake| stake.total > 0.0) {
            let own = addresses.contains(&stake.master);
            match out.iter_mut().find(|(_, _, had, _)| had.master == stake.master) {
                Some(had) if own && !had.3 => *had = (owner.clone(), core, stake, own),
                Some(_) => {}
                None => out.push((owner.clone(), core, stake, own)),
            }
        }
    }
    out.into_iter().map(|(owner, core, stake, _)| (owner, core, stake)).collect()
}

fn staking_wallet(stake: &crate::hl_staking::Stake, public: impl Fn(&str) -> Option<f64>) -> WalletDto {
    let mut assets = vec![AssetDto {
        kind: "coin",
        coin: "HYPE".into(),
        amount: stake.total,
        value: None,
        in_order: false,
        price_at_ms: None,
    }];
    fill_prices("hyperliquid", &mut assets, now_ms(), public);
    WalletDto {
        kind: "staking",
        currency: "HYPE".into(),
        book: None,
        cores: Vec::new(),
        state: "live",
        total: assets[0].value,
        assets,
        small_count: 0,
        small_usdt: 0.0,
        withdrawing: (stake.withdrawing > 0.0).then_some(stake.withdrawing),
        decisions: vec!["HYPE staking".into()],
        figure: None,
    }
}

/// What a wallet is worth: what its coins are, and never less than its counted core reports
/// (`core`, when usable). A spot core leaves out the coins it bought, so the coins usually say
/// more; but a list can say less — a wallet the exchange's list does not cover, such as an OKX
/// trading account listed as empty — and then the core's own figure stands, as MoonTerminal
/// shows it. The larger of two readings of one wallet, never their sum. With neither, `None`.
fn wallet_total(priced: &[f64], core: Option<f64>) -> Option<f64> {
    let coins = (!priced.is_empty()).then(|| priced.iter().sum::<f64>());
    let core = core.filter(|t| t.is_finite() && *t > 0.0);
    match (coins, core) {
        (Some(coins), Some(core)) => Some(coins.max(core)),
        (coins, core) => coins.or(core),
    }
}

fn resolved_kind(session: &SessionManager, core: CoreId) -> Option<MarketKind> {
    session.core_venues().get(&core).and_then(|v| v.resolved()).map(|r| r.kind)
}

/// Coins valued at one dollar whatever the market says.
fn stable(coin: &str) -> bool {
    coin.eq_ignore_ascii_case("USDT") || coin.eq_ignore_ascii_case("USDC")
}

/// What a wallet holds, one line per coin with its full amount — what stands in orders included,
/// in the coin the order holds (a buy holds the quote coin, a sell the coin sold) — and its worth
/// in USDT, USDT and USDC at one dollar.
///
/// The exchange's own wallet list comes first: the core asks the exchange, and the list has every
/// coin of the wallet with its total. Until a core of the wallet has one, the core's figures stand
/// in: on spot its coins and its own currency (free and in orders), on futures the margin currency
/// without the open positions' result, on coin-margined futures the coins.
fn wallet_assets(session: &SessionManager, members: &[&Member], kind: &str) -> Vec<AssetDto> {
    let store = session.store();
    let line = |coin: &str, base: &str, amount: f64, value_usdt: f64| AssetDto {
        kind: if coin.eq_ignore_ascii_case(base) { "cash" } else { "coin" },
        coin: coin.to_string(),
        amount,
        value: if stable(coin) {
            Some(amount)
        } else {
            (value_usdt.is_finite() && value_usdt > 0.0).then_some(value_usdt)
        },
        in_order: false,
        price_at_ms: None,
    };

    // The currencies the wallet's cores trade against: cash here, whichever core states them.
    let mut own: Vec<String> = Vec::new();
    for member in members {
        let Some(data) = store.core(member.id) else { continue };
        let base = data.assets.base_currency.trim().to_ascii_uppercase();
        if !base.is_empty() && !own.contains(&base) {
            own.push(base);
        }
    }

    // The exchange's lists, from one core of each market the wallet's cores trade.
    let standing = standing_of(session, members);
    let mut listed: Vec<Listed> = Vec::new();
    for at in one_per_kind(&standing, |core| core.listed) {
        let Some(data) = store.core(members[at].id) else { continue };
        let lists = &data.transfer_assets;
        let rows: Vec<&moon_core::feed::TransferAssetRow> = match kind {
            "spot" => lists.spot.iter().collect(),
            "futures" => lists.futures.iter().collect(),
            "quarterly" => lists.quarterly.iter().collect(),
            _ => lists.spot.iter().chain(&lists.futures).chain(&lists.quarterly).collect(),
        };
        listed.extend(rows.into_iter().map(|row| Listed {
            coin: row.currency.trim().to_ascii_uppercase(),
            total: row.total.abs(),
            value_usdt: row.value_usdt,
        }));
    }
    if listed.iter().any(|row| row.total > 0.0) {
        let mut by_coin = lines_of_lists(&own, listed);
        // What the wallet's spot cores hold by their own count. The exchange's list is asked for
        // at most every 30 s and may leave out what stands in an order, so a coin bought and put
        // up for sale would drop out of the wallet until it is sold. A spot core knows each
        // coin's full balance, free and in orders, as it changes: for every coin the larger of
        // the two figures stands — one coin of one wallet, counted once, never added up. Only
        // spot cores: a futures core's row carries a position, not a holding.
        for member in members {
            if resolved_kind(session, member.id) != Some(MarketKind::Spot) {
                continue;
            }
            let Some(data) = store.core(member.id) else { continue };
            // The account's own currency is cash, and it is the list's to state.
            for coin in spot_coins(&data.assets, &data.orders) {
                if !own.contains(&coin.coin) {
                    keep_larger(&mut by_coin, coin);
                }
            }
        }
        return by_coin;
    }

    // No list yet: the counted core's own figures.
    let Some(data) = store.core(members[0].id) else { return Vec::new() };
    let base = data.assets.base_currency.trim().to_ascii_uppercase();
    let global = &data.assets.global;
    let mut assets: Vec<AssetDto> = Vec::new();
    if kind == "quarterly" {
        for row in &data.assets.rows {
            let amount = row.qty_full.abs().max(row.qty.abs());
            let coin = row.coin.trim().to_ascii_uppercase();
            if coin.is_empty() || !(amount > 0.0) || assets.iter().any(|a| a.coin == coin) {
                continue;
            }
            assets.push(line(&coin, &base, amount, row.value_usdt));
        }
        return assets;
    }
    if kind != "futures" {
        // The coins are the spot cores' to state: in a wallet spot and futures share, the core
        // counted may be the futures one, whose rows and orders are positions, not holdings.
        // A core that has not said what it trades is taken at the wallet's word.
        let spot: Vec<CoreId> = members
            .iter()
            .map(|member| member.id)
            .filter(|id| resolved_kind(session, *id) == Some(MarketKind::Spot))
            .collect();
        let of = if spot.is_empty() && resolved_kind(session, members[0].id).is_none() { vec![members[0].id] } else { spot };
        for id in of {
            let Some(data) = store.core(id) else { continue };
            for coin in spot_coins(&data.assets, &data.orders) {
                if coin.coin != base {
                    keep_larger(&mut assets, coin);
                }
            }
        }
    }
    // The account's own currency: free and held in orders, without the open positions' result.
    let cash = global.btc_total.max(0.0) + global.btc_locked.max(0.0);
    if !base.is_empty() && cash > 0.0 && cash.is_finite() {
        let rate = if global.btc_full > 0.0 && global.total_usdt > 0.0 { global.total_usdt / global.btc_full } else { 0.0 };
        assets.push(line(&base, &base, cash, cash * rate));
    }
    assets
}

/// One row of an exchange's wallet list as a core passes it on: the coin, the wallet's total of
/// it, and its worth in USDT by that core's own markets (0 where it has no price for the coin).
struct Listed {
    coin: String,
    total: f64,
    value_usdt: f64,
}

/// The lines of a wallet from its cores' lists, one per coin.
///
/// Cores of one wallet state the same coins, and each prices them by the markets it trades: a
/// futures core has no price for a coin that trades on spot alone. A coin keeps its larger total
/// and a worth from whichever list has one ([`keep_larger`]).
///
/// Args:
///     own: The currencies the wallet's cores trade against, uppercase: cash, not coins bought.
fn lines_of_lists(own: &[String], listed: impl IntoIterator<Item = Listed>) -> Vec<AssetDto> {
    let mut by_coin: Vec<AssetDto> = Vec::new();
    for row in listed {
        if row.coin.is_empty() || !(row.total > 0.0) {
            continue;
        }
        let value = if stable(&row.coin) {
            Some(row.total)
        } else {
            (row.value_usdt.is_finite() && row.value_usdt > 0.0).then_some(row.value_usdt)
        };
        let kind = if own.contains(&row.coin) { "cash" } else { "coin" };
        keep_larger(&mut by_coin, AssetDto { kind, coin: row.coin, amount: row.total, value, in_order: false, price_at_ms: None });
    }
    by_coin
}

/// How one core of a wallet stands for the wallet's lists.
#[derive(Clone, Copy)]
struct Standing {
    /// The market it trades; `None` until it has said.
    kind: Option<MarketKind>,
    /// On the line now, so it can be asked and its list is fresh.
    live: bool,
    /// Has a wallet list with something in it.
    listed: bool,
}

fn standing_of(session: &SessionManager, members: &[&Member]) -> Vec<Standing> {
    let store = session.store();
    members
        .iter()
        .map(|member| Standing {
            kind: resolved_kind(session, member.id),
            live: member.figures.state == BalanceState::Live,
            listed: store.core(member.id).is_some_and(|data| {
                let lists = &data.transfer_assets;
                lists.spot.iter().chain(&lists.futures).chain(&lists.quarterly).any(|row| row.total.abs() > 0.0)
            }),
        })
        .collect()
}

/// One core of a wallet for each market its cores trade, by position: the first that `fits`
/// and is live, else the first that fits.
///
/// A wallet spot and futures cores share (Hyperliquid's one account) is described by each of
/// them from its own side: the spot core's list has the coins held on spot, with their prices,
/// which a futures core of the same account does not state or cannot price. One core per market
/// is enough — cores of one market do answer the same — and keeps the askings few.
fn one_per_kind(cores: &[Standing], fits: impl Fn(&Standing) -> bool) -> Vec<usize> {
    let mut kinds: Vec<Option<MarketKind>> = Vec::new();
    for core in cores {
        if !kinds.contains(&core.kind) {
            kinds.push(core.kind);
        }
    }
    let fits = &fits;
    kinds
        .into_iter()
        .filter_map(|kind| {
            let of_kind = || cores.iter().enumerate().filter(move |(_, core)| core.kind == kind && fits(core));
            let live = of_kind().find(|(_, core)| core.live);
            live.or_else(|| of_kind().next()).map(|(at, _)| at)
        })
        .collect()
}

/// The coins a spot core holds beside its own currency, by its own count: each coin's balance
/// as the core states it (free and in orders, where it states both), and no less than what its
/// open orders hold. One line per coin.
fn spot_coins(assets: &moon_core::feed::AssetsSnapshot, orders: &[OrderRow]) -> Vec<AssetDto> {
    let own = assets.base_currency.trim().to_ascii_uppercase();
    let rows: Vec<Row> = assets
        .rows
        .iter()
        .map(|row| Row {
            market: row.market.trim().to_owned(),
            coin: row.coin.trim().to_ascii_uppercase(),
            amount: row.qty_full.abs().max(row.qty.abs()),
            value_usdt: row.value_usdt,
            cash: row.is_quote_asset,
        })
        .collect();
    coins_of(&own, &rows, orders.iter().filter_map(|order| order_holding(order, &own)))
}

/// One market's balance as a spot core states it: the coin, how much of it, its worth.
struct Row {
    market: String,
    coin: String,
    amount: f64,
    value_usdt: f64,
    /// The account's own currency, not a coin bought.
    cash: bool,
}

/// [`spot_coins`] over plain figures: the core's rows, and under them what its orders hold.
fn coins_of(own: &str, rows: &[Row], holdings: impl Iterator<Item = Holding>) -> Vec<AssetDto> {
    let line = |coin: &str, amount: f64, value: Option<f64>, in_order: bool| AssetDto {
        kind: "coin",
        coin: coin.to_string(),
        amount,
        value: if stable(coin) { Some(amount) } else { value.filter(|v| v.is_finite() && *v > 0.0) },
        in_order,
        price_at_ms: None,
    };
    let mut coins: Vec<AssetDto> = Vec::new();
    for row in rows {
        if row.coin.is_empty() || row.coin == own || row.cash || !(row.amount > 0.0) {
            continue;
        }
        keep_larger(&mut coins, line(&row.coin, row.amount, Some(row.value_usdt), false));
    }
    // An order's coin goes by the name the core's own row for the same market has: the two may
    // spell one coin differently, and an indexed market's order may have no coin name at all.
    let named = holdings.map(|mut holding| {
        if let Some(row) = rows.iter().find(|row| !row.coin.is_empty() && row.market == holding.market) {
            holding.coin = row.coin.clone();
        }
        holding
    });
    for held in held_in_orders(named) {
        if held.coin == own {
            continue;
        }
        let by_row = rows.iter().find_map(|row| {
            (row.coin == held.coin && row.amount > 0.0 && row.value_usdt > 0.0)
                .then(|| held.amount * row.value_usdt / row.amount)
        });
        // The order's own market prices what it holds; the core's row only where it cannot.
        keep_larger(&mut coins, line(&held.coin, held.amount, held.value.or(by_row), true));
    }
    coins
}

/// What a spot core's coins are worth together, for its card: the core's own balance figure
/// counts its account currency alone, so a coin bought and waiting to be sold is not in it.
#[derive(Serialize, Debug, PartialEq)]
pub struct CoinsWorth {
    /// In USDT, the coins that have a price.
    pub usdt: f64,
    /// How many coins, and how many of them have no price.
    pub coins: usize,
    pub unpriced: usize,
}

/// The worth of the coins a spot core holds, as the accounts count them ([`spot_coins`]).
/// `None` when it holds none.
pub fn coins_worth(assets: &moon_core::feed::AssetsSnapshot, orders: &[OrderRow]) -> Option<CoinsWorth> {
    worth_of(&spot_coins(assets, orders))
}

fn worth_of(coins: &[AssetDto]) -> Option<CoinsWorth> {
    if coins.is_empty() {
        return None;
    }
    let usdt: f64 = coins.iter().filter_map(|coin| coin.value).fold(0.0, |sum, value| sum + value);
    let unpriced = coins.iter().filter(|coin| coin.value.is_none()).count();
    Some(CoinsWorth { usdt, coins: coins.len(), unpriced })
}

/// Put `asset` among `assets`, one line per coin: a coin already there keeps the larger amount.
///
/// Two sources may state one coin of one wallet — two wallet lists, or the list and a core's own
/// count. They describe the same holding, so the figures are never added; the smaller one is the
/// one that left something out (what stands in orders, or a list not asked for again yet). The
/// larger amount stands at its own worth, or — where its source had no price — at the other's
/// price per coin; and a coin an order holds stays marked so whichever figure stands.
fn keep_larger(assets: &mut Vec<AssetDto>, asset: AssetDto) {
    let Some(seen) = assets.iter_mut().find(|seen| seen.coin == asset.coin) else {
        assets.push(asset);
        return;
    };
    let per_coin = |a: &AssetDto| a.value.filter(|_| a.amount > 0.0).map(|value| value / a.amount);
    let (amount, value) = if seen.amount >= asset.amount {
        (seen.amount, seen.value.or_else(|| per_coin(&asset).map(|price| price * seen.amount)))
    } else {
        (asset.amount, asset.value.or_else(|| per_coin(seen).map(|price| price * asset.amount)))
    };
    seen.amount = amount;
    seen.value = value;
    seen.in_order |= asset.in_order;
}

/// Whether a wallet's line is counted among the small coins and not shown on its own: a coin
/// worth under a dollar, or one with no price that no order holds.
fn small(asset: &AssetDto) -> bool {
    asset.kind == "coin" && asset.value.map_or(!asset.in_order, |value| value < DUST_USDT)
}

/// What one open order holds for its wallet: a coin, how much of it, and the coin's price in the
/// order's quote currency.
struct Holding {
    /// The order's market as the core names it, to find the core's own row for the same market.
    market: String,
    coin: String,
    quote: String,
    amount: f64,
    price: f64,
}

/// The coins of one core's open orders, by coin, with their worth in USDT where the order's own
/// market prices them in a dollar coin.
struct Held {
    coin: String,
    amount: f64,
    value: Option<f64>,
}

/// What an open order of a spot core holds in coins.
///
/// A long order whose entry is filled holds its remaining size until it sells it — free in the
/// wallet, or standing in its sell order. A short on spot sells first and buys back after
/// (MoonShot's sale with a take to buy back): until that sale fills, the coins it is to sell
/// stand in its order, and once it has filled there are none — the order then holds the money
/// to buy them back with. An emulated order holds nothing.
///
/// Args:
///     own: The core's own currency, uppercase: what a spot core's markets are priced in.
fn order_holding(order: &OrderRow, own: &str) -> Option<Holding> {
    if order.emulator || order.job_is_done {
        return None;
    }
    let amount = held_amount(
        order.is_short,
        order.filled,
        &order.status,
        order.fill_pct,
        order.size,
        order.remaining_size,
    );
    (amount > 0.0).then(|| {
        let (coin, quote, price) = holding_terms(
            &order.market,
            &order.coin,
            &order.quote,
            own,
            f64::from(order.price),
            order.buy_price,
        );
        Holding { market: order.market.trim().to_owned(), coin, quote, amount, price }
    })
}

/// The coin an order holds, the currency it is priced in and the price, where the core's catalog
/// does not say all three.
///
/// Hyperliquid spot names a market by an index (`@151`), and the coin and the quote come from the
/// core's catalog. A market the catalog does not name leaves the order with the index for a coin
/// and no quote, and one it has no price for leaves the price at 0 — while the order still holds
/// its coins. So: with no coin name the market's own name stands for it; with no quote the core's
/// own currency does, a spot core trading against nothing else; with no market price the order's
/// entry price does — what a sale waiting to fill is to sell at, and what a filled buy paid.
fn holding_terms(market: &str, coin: &str, quote: &str, own: &str, last: f64, entry: f64) -> (String, String, f64) {
    let known = |text: &str| Some(text.trim().to_ascii_uppercase()).filter(|t| !t.is_empty());
    let coin = known(coin).unwrap_or_else(|| market.trim().to_ascii_uppercase());
    let quote = known(quote).unwrap_or_else(|| own.to_owned());
    let good = |price: f64| price.is_finite() && price > 0.0;
    let price = if good(last) { last } else if good(entry) { entry } else { 0.0 };
    (coin, quote, price)
}

/// How many coins an open spot order holds ([`order_holding`]); 0 for none.
///
/// Args:
///     status: The core's word for the order's phase: `None` (not on the exchange yet) and
///         `BuySet` (placed) are the entry, of a short as of a long.
///     fill_pct: How much of the entry has filled.
///     size: The entry's size in coins.
///     remaining_size: What is left to exit with, in coins.
fn held_amount(short: bool, filled: bool, status: &str, fill_pct: f32, size: f64, remaining_size: f64) -> f64 {
    let amount = if short {
        let entry_stands = matches!(status, "None" | "BuySet");
        let left = 1.0 - f64::from(fill_pct.clamp(0.0, 100.0)) / 100.0;
        if entry_stands { size * left } else { 0.0 }
    } else if filled {
        remaining_size
    } else {
        0.0
    };
    if amount.is_finite() && amount > 0.0 { amount } else { 0.0 }
}

/// One core's holdings through its orders, summed by coin.
///
/// This is a floor under a coin's amount, never an addition to it: the wallet holds at least
/// what the core's orders hold. Some cores report a coin only as far as it is free — neither the
/// full balance nor the exchange's list carries what stands in a sell order (Hyperliquid spot) —
/// and then the order is the one record of it. `keep_larger` lets the floor stand only where the
/// other figures are smaller. Per core, not across cores: a watcher core lists the orders of the
/// core it watches, and adding the two up would count them twice.
fn held_in_orders(holdings: impl Iterator<Item = Holding>) -> Vec<Held> {
    let mut held: Vec<Held> = Vec::new();
    for holding in holdings {
        if holding.coin.is_empty() {
            continue;
        }
        let value = (stable(&holding.quote) && holding.price.is_finite() && holding.price > 0.0)
            .then_some(holding.amount * holding.price);
        match held.iter_mut().find(|seen| seen.coin == holding.coin) {
            Some(seen) => {
                seen.amount += holding.amount;
                // Worth only while every order of the coin has a price.
                seen.value = seen.value.zip(value).map(|(a, b)| a + b);
            }
            None => held.push(Held { coin: holding.coin, amount: holding.amount, value }),
        }
    }
    held
}

/// Ask a core for its wallet list, at most every [`REFRESH_EVERY`].
fn ask_wallets(session: &SessionManager, core: CoreId) {
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let asked = asked.get_or_insert_with(HashMap::new);
    if asked.get(&core).is_some_and(|at| at.elapsed() < REFRESH_EVERY) {
        return;
    }
    asked.insert(core, Instant::now());
    if let Err(e) = session.refresh_transfer_assets(core) {
        log::debug!("wallet list of core {core} not asked: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::{fill_prices, once_per_master, settle_books, staking_wallet, wallet_total,
        coins_of, held_amount, held_in_orders, holding_terms, keep_larger, lines_of_lists, one_per_kind, small,
        stable_hash, tie, worth_of, AssetDto, CoinsWorth, Gathered, Holding, Listed, Row, Standing, WalletDto,
    };
    use moon_core::venue::MarketKind;

    #[test]
    fn a_spot_short_holds_its_coins_until_its_sale_fills() {
        // A long: nothing until the entry fills, then what is left to sell.
        assert_eq!(held_amount(false, false, "BuySet", 0.0, 100.0, 100.0), 0.0);
        assert_eq!(held_amount(false, true, "SellSet", 100.0, 100.0, 60.0), 60.0);
        // A short (a sale with a take to buy back): the coins stand in the sale while it
        // waits, on the exchange or not yet.
        assert_eq!(held_amount(true, false, "BuySet", 0.0, 250.0, 250.0), 250.0);
        assert_eq!(held_amount(true, false, "None", 0.0, 250.0, 250.0), 250.0);
        // Partly sold: what is still to sell.
        assert_eq!(held_amount(true, true, "BuySet", 40.0, 250.0, 100.0), 150.0);
        // Sold: the order now waits to buy back, with money, not coins.
        assert_eq!(held_amount(true, true, "BuyDone", 100.0, 250.0, 250.0), 0.0);
        assert_eq!(held_amount(true, true, "SellSet", 100.0, 250.0, 250.0), 0.0);
        // Figures that are not numbers hold nothing.
        assert_eq!(held_amount(true, false, "BuySet", 0.0, f64::NAN, 1.0), 0.0);
        assert_eq!(held_amount(false, true, "SellSet", 100.0, 1.0, f64::INFINITY), 0.0);
    }

    #[test]
    fn a_cores_coins_are_worth_what_has_a_price() {
        assert_eq!(worth_of(&[]), None, "a core with no coins shows no line");
        let coins = [
            coin("HYPE", 100.0, 3_000.0),
            coin("SOL", 2.0, 300.0),
            AssetDto { kind: "coin", coin: "PURR".into(), amount: 5.0, value: None, in_order: false, price_at_ms: None },
        ];
        assert_eq!(worth_of(&coins), Some(CoinsWorth { usdt: 3_300.0, coins: 3, unpriced: 1 }));
    }

    fn holding(coin: &str, quote: &str, amount: f64, price: f64) -> Holding {
        Holding { market: format!("{coin}{quote}"), coin: coin.to_owned(), quote: quote.to_owned(), amount, price }
    }

    #[test]
    fn an_order_on_a_market_the_core_cannot_name_still_holds_its_coins() {
        // Hyperliquid spot, a sale waiting to fill on `@151`. The catalog has neither the coin
        // nor the quote nor a price for the market: the index stands for the coin, the core's
        // own currency for the quote, the order's own price for the price.
        let (coin, quote, price) = holding_terms("@151", "@151", "", "USDC", 0.0, 131.5);
        assert_eq!((coin.as_str(), quote.as_str(), price), ("@151", "USDC", 131.5));
        let (coin, ..) = holding_terms("@151", " ", "", "USDC", 0.0, 131.5);
        assert_eq!(coin, "@151", "no coin name at all");
        // What the catalog does say stands.
        let (coin, quote, price) = holding_terms("@156", "usol", "usdc", "USDC", 130.0, 131.5);
        assert_eq!((coin.as_str(), quote.as_str(), price), ("USOL", "USDC", 130.0));

        let order = || Holding { market: "@151".into(), coin: "@151".into(), quote: "USDC".into(), amount: 12.0, price: 131.5 };
        // The core states no row for the coin: the order is the one record of it.
        let coins = coins_of("USDC", &[], [order()].into_iter());
        assert_eq!(coins.len(), 1);
        assert_eq!((coins[0].coin.as_str(), coins[0].amount, coins[0].value), ("@151", 12.0, Some(1_578.0)));
        assert!(!small(&coins[0]));
        // The core's row for the same market names the coin, and the order's coins join its line.
        let row = Row { market: "@151".into(), coin: "USOL".into(), amount: 0.004, value_usdt: 0.52, cash: false };
        let coins = coins_of("USDC", &[row], [order()].into_iter());
        assert_eq!(coins.len(), 1, "one line for the coin, not one for its index beside it");
        assert_eq!((coins[0].coin.as_str(), coins[0].amount, coins[0].value), ("USOL", 12.0, Some(1_578.0)));
    }

    #[test]
    fn a_wallet_spot_and_futures_cores_share_is_read_from_both() {
        // Hyperliquid, one account: the futures core is the one counted and comes first.
        let core = |kind, live, listed| Standing { kind: Some(kind), live, listed };
        let cores = [
            core(MarketKind::Futures, true, true),
            core(MarketKind::Spot, true, true),
            core(MarketKind::Futures, true, true),
        ];
        assert_eq!(one_per_kind(&cores, |c| c.listed), [0, 1], "one core of each market");
        // A live core is asked before one that is not; a list is read where there is one.
        let cores = [
            core(MarketKind::Futures, false, true),
            core(MarketKind::Futures, true, false),
            core(MarketKind::Spot, true, true),
        ];
        assert_eq!(one_per_kind(&cores, |c| c.live), [1, 2]);
        assert_eq!(one_per_kind(&cores, |c| c.listed), [0, 2]);
        assert_eq!(one_per_kind(&[core(MarketKind::Spot, false, false)], |c| c.listed), [0usize; 0]);

        // The futures core lists the account's dollars, and the spot coins without a price or
        // not at all; the spot core lists them with one. (Figures of a real spot wallet.)
        let row = |coin: &str, total: f64, value_usdt: f64| Listed { coin: coin.into(), total, value_usdt };
        let own = ["USDC".to_string()];
        let lines = lines_of_lists(
            &own,
            [
                row("USDC", 8_755.0, 8_755.0),
                row("USOL", 86.71, 0.0),
                row("USDC", 8_755.0, 8_755.0),
                row("KNTQ", 0.007, 0.0),
                row("UETH", 0.026, 38.10),
                row("USOL", 86.71, 4_988.0),
                row("XAUT0", 0.0099, 36.54),
            ],
        );
        let line = |name: &str| lines.iter().find(|a| a.coin == name).unwrap();
        assert_eq!(lines.len(), 5, "one line per coin");
        assert_eq!((line("USDC").kind, line("USDC").amount), ("cash", 8_755.0), "the same dollars, counted once");
        assert_eq!((line("USOL").amount, line("USOL").value), (86.71, Some(4_988.0)), "priced by the core that can");
        assert!(!small(line("USOL")) && !small(line("UETH")) && small(line("KNTQ")));
        let worth: f64 = lines.iter().filter_map(|a| a.value).sum();
        assert!((worth - 13_817.64).abs() < 1e-6, "{worth}");
    }

    #[test]
    fn a_coin_an_order_holds_shows_even_with_no_price() {
        // Priced in a coin that is not dollars, and no row to price it by: no worth, but the
        // order holds it, so it is a line of the wallet and not one of the small coins.
        let held = Holding { market: "PURRBTC".into(), coin: "PURR".into(), quote: "BTC".into(), amount: 5.0, price: 0.00001 };
        let coins = coins_of("BTC", &[], [held].into_iter());
        assert_eq!(coins[0].value, None);
        assert!(!small(&coins[0]));
        // A coin without a price that no order holds is one of the small; so is a priced one
        // under a dollar, in an order or not.
        assert!(small(&AssetDto { kind: "coin", coin: "JUNK".into(), amount: 9.0, value: None, in_order: false, price_at_ms: None }));
        assert!(small(&AssetDto { kind: "coin", coin: "DUST".into(), amount: 9.0, value: Some(0.4), in_order: true, price_at_ms: None }));
        // The wallet's list states the coin larger and without a price: the amount is the
        // list's, the price the order's, and the mark stays.
        let mut wallet = vec![AssetDto { kind: "coin", coin: "USOL".into(), amount: 20.0, value: None, in_order: false, price_at_ms: None }];
        keep_larger(&mut wallet, AssetDto { kind: "coin", coin: "USOL".into(), amount: 12.0, value: Some(1_200.0), in_order: true, price_at_ms: None });
        assert_eq!((wallet[0].amount, wallet[0].value, wallet[0].in_order), (20.0, Some(2_000.0), true));
    }

    #[test]
    fn a_coin_wholly_in_a_sell_order_is_counted_from_the_order() {
        // Hyperliquid spot: the list and the core state HYPE only as far as it is free.
        let mut wallet = vec![coin("USDC", 8_629.13, 8_629.13), coin("HYPE", 0.01, 0.3)];
        let held = held_in_orders(
            [holding("HYPE", "USDC", 60.0, 30.0), holding("HYPE", "USDC", 40.0, 30.0), holding("PURR", "BTC", 5.0, 0.00001)]
                .into_iter(),
        );
        assert_eq!(held.len(), 2, "one entry per coin");
        assert_eq!(held[0].amount, 100.0, "the orders of one coin add up");
        assert_eq!(held[0].value, Some(3_000.0), "priced by the order's market in a dollar coin");
        assert_eq!(held[1].value, None, "a price in BTC is not dollars");
        for h in held {
            keep_larger(&mut wallet, AssetDto { kind: "coin", coin: h.coin, amount: h.amount, value: h.value, in_order: true, price_at_ms: None });
        }
        let hype = wallet.iter().find(|a| a.coin == "HYPE").unwrap();
        assert_eq!((hype.amount, hype.value), (100.0, Some(3_000.0)), "the floor replaces the free dust");
        // A wallet that already states more than the orders hold is left as it is.
        let mut full = vec![coin("HYPE", 120.0, 3_600.0)];
        keep_larger(&mut full, coin("HYPE", 100.0, 3_000.0));
        assert_eq!(full[0].amount, 120.0);
    }

    #[test]
    fn a_coin_that_lost_its_order_keeps_the_price_it_was_last_seen_at() {
        // USOL priced only by the order it stood in: 86.71 coins worth 4 988.67 $.
        let exchange = "test-remembered";
        let mut with_order = vec![coin("USOL", 86.71, 4_988.67), coin("USDC", 8_755.29, 8_755.29)];
        fill_prices(exchange, &mut with_order, 1_000, |_| None);
        // The order is cancelled: the coin is back in the wallet with no price.
        let mut after = vec![
            AssetDto { kind: "coin", coin: "USOL".into(), amount: 86.71, value: None, in_order: false, price_at_ms: None },
            coin("USDC", 8_755.29, 8_755.29),
        ];
        fill_prices(exchange, &mut after, 61_000, |_| None);
        let usol = &after[0];
        assert!((usol.value.unwrap() - 4_988.67).abs() < 0.01);
        assert_eq!(usol.price_at_ms, Some(1_000));
        assert!(!small(usol));
        assert_eq!(after[1].price_at_ms, None, "a stable coin is never priced from memory");
        // A month and more later the old price is let go.
        let mut much_later = vec![AssetDto { kind: "coin", coin: "USOL".into(), amount: 86.71, value: None, in_order: false, price_at_ms: None }];
        fill_prices(exchange, &mut much_later, 1_000 + 31 * 24 * 3_600_000, |_| None);
        assert_eq!(much_later[0].value, None);
    }

    #[test]
    fn a_coin_its_core_does_not_price_takes_the_exchange_price_and_counts() {
        let exchange = "test-public";
        let unpriced = |name: &str, amount: f64| AssetDto { kind: "coin", coin: name.into(), amount, value: None, in_order: false, price_at_ms: None };
        let mut wallet = vec![unpriced("USOL", 86.71), unpriced("UETH", 0.5), coin("USDC", 8_755.29, 8_755.29), unpriced("JUNK", 3.0)];
        let public = |coin: &str| match coin {
            "USOL" => Some(57.53),
            "UETH" => Some(2_950.0),
            _ => None,
        };
        fill_prices(exchange, &mut wallet, 1_000, public);
        assert!((wallet[0].value.unwrap() - 86.71 * 57.53).abs() < 1e-6);
        assert_eq!(wallet[0].price_at_ms, None, "a current price, not a remembered one");
        assert_eq!(wallet[1].value, Some(1_475.0));
        assert!(!small(&wallet[0]) && !small(&wallet[1]));
        assert_eq!(wallet[3].value, None, "a coin no one prices stays unpriced");
        // The exchange's price is remembered too, for when the exchange cannot be reached.
        let mut later = vec![unpriced("USOL", 86.71)];
        fill_prices(exchange, &mut later, 2_000, |_| None);
        assert_eq!(later[0].price_at_ms, Some(1_000));
    }

    fn coin(name: &str, amount: f64, value: f64) -> AssetDto {
        AssetDto { kind: "coin", coin: name.to_owned(), amount, value: Some(value), in_order: false, price_at_ms: None }
    }

    #[test]
    fn a_coin_in_a_sell_order_stays_in_the_wallet() {
        // The exchange's list: USDT, and SOL only as far as it is free (1 of the 3 held).
        let mut wallet = vec![coin("USDT", 500.0, 500.0), coin("SOL", 1.0, 150.0)];
        // The spot core's own count: all 3 SOL, two of them in a sell order; ETH wholly in one.
        keep_larger(&mut wallet, coin("SOL", 3.0, 450.0));
        keep_larger(&mut wallet, coin("ETH", 0.5, 1_500.0));
        // A core that counts less than the list changes nothing.
        keep_larger(&mut wallet, coin("USDT", 100.0, 100.0));
        let amount = |name: &str| wallet.iter().find(|a| a.coin == name).map(|a| a.amount);
        assert_eq!(amount("SOL"), Some(3.0), "the larger figure, not the sum");
        assert_eq!(amount("ETH"), Some(0.5), "a coin the list left out is added");
        assert_eq!(amount("USDT"), Some(500.0));
        assert_eq!(wallet.len(), 3, "one line per coin");
        let worth: f64 = wallet.iter().filter_map(|a| a.value).sum();
        assert_eq!(worth, 500.0 + 450.0 + 1_500.0);
    }

    #[test]
    fn a_wallet_is_never_worth_less_than_its_core_says() {
        // Coins listed for more than the core's own figure (a spot core leaves its coins out).
        assert_eq!(wallet_total(&[1_000.0, 250.0], Some(1_000.0)), Some(1_250.0));
        // A list that covers less than the core holds: the core's figure stands.
        assert_eq!(wallet_total(&[0.0], Some(5_939.35)), Some(5_939.35));
        assert_eq!(wallet_total(&[], Some(120.0)), Some(120.0));
        // No usable core figure: the coins alone; nothing at all: unknown.
        assert_eq!(wallet_total(&[42.0], None), Some(42.0));
        assert_eq!(wallet_total(&[], None), None);
        assert_eq!(wallet_total(&[10.0], Some(f64::NAN)), Some(10.0));
    }

    #[test]
    fn a_tied_wallet_of_another_hyperliquid_book_is_not_taken_for_the_main_one() {
        let mut main = futures(8_755.0);
        main.book = None;
        let mut xyz = futures(2_000.0);
        xyz.book = Some("xyz".into());
        let mut gathered = vec![account("hl", vec![main])];
        assert!(tie(&mut gathered, "hl", "HL-xyz".into(), xyz).is_none());
        assert_eq!(gathered[0].wallets.len(), 2, "the xyz book's wallet joins the account");
    }

    #[test]
    fn a_book_is_folded_only_when_it_is_the_main_pool_seen_again() {
        use crate::hl_mode::Mode;
        let usdc = |amount: f64| AssetDto { kind: "cash", coin: "USDC".into(), amount, value: Some(amount), in_order: false, price_at_ms: None };
        let owner = Some((moon_core::venue::Brand::Hyperliquid, "0xabc".to_owned()));
        // The main wallet has 8 791.37 USDC and coins; the xyz core lists `listed` USDC and
        // itself counts `figure`.
        let settled = |listed: f64, figure: f64, mode: Option<Mode>| {
            let mut main = futures(13_908.37);
            main.assets = vec![usdc(8_791.37)];
            main.cores = vec!["HL-FUT".into()];
            let mut book = futures(listed.max(figure));
            book.currency = "USDC".into();
            book.book = Some("xyz".into());
            book.assets = vec![usdc(listed)];
            book.cores = vec!["HL-xyz".into()];
            book.figure = Some(figure);
            let mut wallets = vec![(owner.clone(), 1, main), (owner.clone(), 2, book)];
            settle_books(&mut wallets, |_| mode);
            wallets.into_iter().map(|(_, _, wallet)| wallet).collect::<Vec<_>>()
        };

        // Unified account: one pool, whatever the xyz core counts of it at the moment.
        for (listed, figure) in [(8_791.37, 8_791.37), (8_791.37, 300.0), (8_700.0, 8_700.0)] {
            let wallets = settled(listed, figure, Some(Mode::OnePool));
            assert_eq!(wallets.len(), 1, "{listed} {figure}");
            assert_eq!(wallets[0].cores, vec!["HL-FUT".to_owned(), "HL-xyz".to_owned()]);
        }
        // A balance of its own, whether the exchange has said so yet or not.
        for mode in [Some(Mode::Separate), None] {
            assert_eq!(settled(2_000.0, 2_000.0, mode)[1].total, Some(2_000.0), "a list of its own");
            // Its core answers with the main wallet's list: the core's own figure is the balance,
            // larger or smaller than that list.
            for own in [20_000.0, 2_000.0] {
                let wallets = settled(8_791.37, own, mode);
                assert_eq!(wallets.len(), 2, "{mode:?} {own}");
                assert_eq!((wallets[1].total, wallets[1].assets[0].amount), (Some(own), own));
            }
        }
        // Not said yet, and nothing sets it apart from the main pool.
        assert_eq!(settled(8_791.37, 8_795.0, None).len(), 1);
    }

    fn futures(total: f64) -> WalletDto {
        WalletDto {
            kind: "futures",
            currency: "USDT".into(),
            book: None,
            cores: vec!["Binance-F".into()],
            state: "live",
            total: Some(total),
            assets: Vec::new(),
            small_count: 0,
            small_usdt: 0.0,
            withdrawing: None,
            figure: Some(total),
            decisions: Vec::new(),
        }
    }

    fn account(key: &str, wallets: Vec<WalletDto>) -> Gathered {
        Gathered {
            exchange: "Binance".into(),
            brand: "binance".into(),
            id: Some("1001".into()),
            key: key.into(),
            wallets,
            linked: Vec::new(),
        }
    }

    #[test]
    fn a_tied_core_of_unknown_account_is_counted_once_in_the_account_it_belongs_to() {
        // The account already has the futures wallet: the tied core reads the same money.
        let mut gathered = vec![account("binance:a", vec![futures(6_964.71)])];
        assert!(tie(&mut gathered, "binance:a", "Binance-F3".into(), futures(6_964.71)).is_none());
        assert_eq!(gathered[0].wallets.len(), 1);
        assert_eq!(gathered[0].linked, vec!["Binance-F3".to_string()]);

        // An account with only spot gains the futures wallet the tied core reads.
        let mut spot = futures(100.0);
        spot.kind = "spot";
        let mut gathered = vec![account("binance:b", vec![spot])];
        assert!(tie(&mut gathered, "binance:b", "Binance-F3".into(), futures(6_964.71)).is_none());
        assert_eq!(gathered[0].wallets.len(), 2);

        // An account not listed now, or one not known: the wallet comes back to stand alone.
        let mut gathered = vec![account("binance:a", vec![futures(1.0)])];
        assert!(tie(&mut gathered, "binance:c", "Binance-F3".into(), futures(2.0)).is_some());
        gathered[0].id = None;
        assert!(tie(&mut gathered, "binance:a", "Binance-F3".into(), futures(2.0)).is_some());
    }

    #[test]
    fn a_stake_shows_once_in_its_masters_account() {
        let stake = |master: &str, total: f64| crate::hl_staking::Stake { master: master.into(), total, withdrawing: 0.0 };
        let (sub, main, other) = (
            (moon_core::venue::Brand::Hyperliquid, "0xsub".to_string()),
            (moon_core::venue::Brand::Hyperliquid, "0xmain".to_string()),
            (moon_core::venue::Brand::Hyperliquid, "0xother".to_string()),
        );
        // A sub-account's core and two of its master's all lead to the master's stake.
        let known = vec![
            (&sub, 1, vec![stake("0xmain", 1_500.0)], vec!["0xsub".to_string()]),
            (&main, 2, vec![stake("0xmain", 1_500.0)], vec!["0xmain".to_string()]),
            (&main, 3, vec![stake("0xmain", 1_500.0)], vec!["0xmain".to_string()]),
            (&other, 4, vec![stake("0xother", 0.0)], vec!["0xother".to_string()]),
        ];
        let shown = once_per_master(known);
        assert_eq!(shown.len(), 1, "one stake, and none for the account with nothing staked");
        assert_eq!((&shown[0].0, shown[0].1), (&main, 2));
        // With no core on the master it still counts, once.
        let shown = once_per_master(vec![
            (&sub, 1, vec![stake("0xmain", 1_500.0)], vec!["0xsub".to_string()]),
            (&other, 4, vec![stake("0xmain", 1_500.0)], vec!["0xother".to_string()]),
        ]);
        assert_eq!(shown.iter().map(|(owner, core, _)| (owner, *core)).collect::<Vec<_>>(), [(&sub, 1)]);
    }

    #[test]
    fn a_staking_wallet_is_worth_its_hype() {
        let stake = crate::hl_staking::Stake { master: "0xmain".into(), total: 100.0, withdrawing: 25.0 };
        let wallet = staking_wallet(&stake, |coin| (coin == "HYPE").then_some(40.0));
        assert_eq!((wallet.kind, wallet.total, wallet.withdrawing), ("staking", Some(4_000.0), Some(25.0)));
        assert_eq!((wallet.assets[0].coin.as_str(), wallet.assets[0].amount), ("HYPE", 100.0));
    }

    #[test]
    fn stable_hash_is_fnv1a() {
        // Published FNV-1a 64 values: a name kept on the phone must find its account again.
        assert_eq!(stable_hash(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(stable_hash("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(stable_hash("foobar"), 0x8594_4171_f739_67e8);
    }
}

#[cfg(test)]
#[test]
fn binance_currency_and_shared_wallets_do_not_double_count() {
    use moon_core::account::AccountIdentity;
    use moon_core::session::balances::{aggregate_accounts, TotalMember};
    use moon_core::venue::{merge_key, Venue};
    let member = |currency: &str, total: f64, wallet: ReportedWallet| TotalMember {
        name: currency.to_owned(),
        reading: AccountReading {
            currency: currency.to_owned(), wallet,
            figures: BalanceFigures {state: BalanceState::Live, free: total, total},
        },
        mode: TotalMode::Auto,
        merge: merge_key(Some(Venue { brand: Brand::Binance, kind: MarketKind::Futures }),
                         AccountIdentity::from_auth("", "", 42)),
    };
    use ReportedWallet::{Currency, SharedUsd, Unknown};
    for (mode, usdt, usdc, expected) in [
        (Currency,100.,40.,140.), (SharedUsd,140.,140.,140.), (Unknown,100.,40.,100.),
    ] {
        let members = [member("USDT",usdt,mode), member("USDT",usdt,mode), member("USDC",usdc,mode)];
        assert_eq!(aggregate_accounts(&members).sum.total, Some(expected));
    }
}
