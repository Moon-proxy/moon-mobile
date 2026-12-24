//! HYPE staked by a Hyperliquid account, from the exchange's public data.
//!
//! A core reports the account's trading wallets; what the user staked stands outside them, and no
//! core knows it. The exchange states it in public for any address (`delegatorSummary`), so the
//! account's address, which its cores state, is enough: no key is used and nothing is signed.
//!
//! Only a master account stakes. A core may state its API wallet or a sub-account, so the address
//! is first resolved to the account it acts for (`userRole`), once.
//!
//! Asked at most every [`REFRESH`] on a thread of its own: the balance never waits for the
//! network, it takes the last answer. Staked amounts change slowly, so when the exchange cannot be
//! reached the last answer stands for [`KEEP`] rather than let the total jump.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const URL: &str = "https://api.hyperliquid.xyz/info";
const REFRESH: Duration = Duration::from_secs(5 * 60);
/// After a failed request.
const RETRY: Duration = Duration::from_secs(60);
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

/// What one account has in staking, in HYPE.
#[derive(Clone, Debug, PartialEq)]
pub struct Stake {
    /// The account that staked, the one the asked address acts for.
    pub master: String,
    /// Everything in staking: delegated, not delegated yet, and on its way out.
    pub total: f64,
    /// Of it, on its way out to the spot wallet.
    pub withdrawing: f64,
}

#[derive(Default)]
struct Entry {
    master: Option<String>,
    stake: Option<(Instant, Stake)>,
    next: Option<Instant>,
    asking: bool,
}

static STAKES: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

/// Whether `text` is an address the exchange would know.
pub fn is_address(text: &str) -> bool {
    text.strip_prefix("0x").is_some_and(|hex| hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The stake of the account `address` acts for, from the last answer; asks again in the
/// background when that is old. `None` until the first answer.
pub fn stake(address: &str) -> Option<Stake> {
    let mut guard = STAKES.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get_or_insert_with(HashMap::new).entry(address.to_owned()).or_default();
    if !entry.asking && entry.next.is_none_or(|at| Instant::now() >= at) {
        entry.asking = true;
        let (address, master) = (address.to_owned(), entry.master.clone());
        let spawned = std::thread::Builder::new().name("hl-staking".into()).spawn(move || refresh(&address, master));
        if spawned.is_err() {
            entry.asking = false;
            entry.next = Some(Instant::now() + RETRY);
        }
    }
    entry.stake.as_ref().filter(|(at, _)| at.elapsed() <= KEEP).map(|(_, stake)| stake.clone())
}

fn refresh(address: &str, master: Option<String>) {
    let master = match master {
        Some(master) => Ok(master),
        None => master_of(address, |user| ask("userRole", user)),
    };
    let answer = master.and_then(|master| {
        let value = ask("delegatorSummary", &master)?;
        summary(&master, &value).ok_or_else(|| format!("an unexpected answer: {value}"))
    });
    let mut guard = STAKES.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get_or_insert_with(HashMap::new).entry(address.to_owned()).or_default();
    entry.asking = false;
    match answer {
        Ok(stake) => {
            if entry.stake.is_none() {
                let through = if stake.master == address { "" } else { ", through its master account" };
                log::info!("hyperliquid: staking of {} read: {} HYPE{through}", short(address), stake.total);
            }
            entry.master = Some(stake.master.clone());
            entry.stake = Some((Instant::now(), stake));
            entry.next = Some(Instant::now() + REFRESH);
        }
        Err(e) => {
            log::warn!("hyperliquid: staking of {} not read: {e}", short(address));
            entry.next = Some(Instant::now() + RETRY);
        }
    }
}

/// The start of an address: enough to tell accounts apart in the log.
pub(crate) fn short(address: &str) -> &str {
    address.get(..6).unwrap_or(address)
}

pub(crate) fn ask(kind: &str, user: &str) -> Result<Value, String> {
    let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).https_only(true).build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent.post(URL).send_json(json!({ "type": kind, "user": user })).map_err(|e| e.to_string())?;
    response.body_mut().read_json().map_err(|e| e.to_string())
}

/// The account `address` acts for: an API wallet's user, a sub-account's master, else itself.
fn master_of(address: &str, role: impl Fn(&str) -> Result<Value, String>) -> Result<String, String> {
    let mut at = address.to_owned();
    // An API wallet may be a sub-account's, whose master is one step further.
    for _ in 0..2 {
        let answer = role(&at)?;
        let kind = answer.get("role").and_then(Value::as_str).ok_or("no role in the answer")?;
        let field = match kind {
            "agent" => "user",
            "subAccount" => "master",
            _ => break,
        };
        match answer.get("data").and_then(|data| data.get(field)).and_then(Value::as_str).map(str::to_ascii_lowercase) {
            Some(next) if is_address(&next) && next != at => at = next,
            _ => break,
        }
    }
    Ok(at)
}

/// A `delegatorSummary` answer: amounts as decimal strings.
fn summary(master: &str, value: &Value) -> Option<Stake> {
    let amount = |name: &str| -> Option<f64> {
        let amount: f64 = value.get(name)?.as_str()?.parse().ok()?;
        (amount.is_finite() && amount >= 0.0).then_some(amount)
    };
    let withdrawing = amount("totalPendingWithdrawal")?;
    Some(Stake {
        master: master.to_owned(),
        total: amount("delegated")? + amount("undelegated")? + withdrawing,
        withdrawing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT: &str = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SUB: &str = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const MASTER: &str = "0xcccccccccccccccccccccccccccccccccccccccc";

    #[test]
    fn an_address_is_resolved_to_the_account_that_stakes() {
        let role = |user: &str| {
            Ok(match user {
                AGENT => json!({ "role": "agent", "data": { "user": SUB } }),
                SUB => json!({ "role": "subAccount", "data": { "master": MASTER } }),
                MASTER => json!({ "role": "user" }),
                _ => json!({ "role": "missing" }),
            })
        };
        assert_eq!(master_of(AGENT, role).as_deref(), Ok(MASTER));
        assert_eq!(master_of(SUB, role).as_deref(), Ok(MASTER));
        assert_eq!(master_of(MASTER, role).as_deref(), Ok(MASTER));
        assert_eq!(master_of("0x0", role).as_deref(), Ok("0x0"));
        // Not known yet is an error, never «itself»: it is asked again.
        assert!(master_of(AGENT, |_| Err("no network".into())).is_err());
        assert!(master_of(AGENT, |_| Ok(json!({ "error": "x" }))).is_err());
    }

    #[test]
    fn a_stake_is_all_of_it_with_what_is_leaving() {
        let answer = json!({ "delegated": "1500.5", "undelegated": "250.0", "totalPendingWithdrawal": "100.0", "nPendingWithdrawals": 2 });
        let stake = summary(MASTER, &answer).unwrap();
        assert_eq!((stake.total, stake.withdrawing), (1850.5, 100.0));
        // A changed or broken answer is no stake at all, not a zero one.
        assert_eq!(summary(MASTER, &json!({ "delegated": "1500.5" })), None);
        assert_eq!(summary(MASTER, &json!({ "delegated": "x", "undelegated": "0", "totalPendingWithdrawal": "0" })), None);
        assert_eq!(summary(MASTER, &json!(null)), None);
    }

    #[test]
    fn only_a_whole_address_is_one() {
        assert!(is_address(MASTER));
        assert!(!is_address("0xabc") && !is_address("12345") && !is_address(&MASTER.replace('c', "z")));
    }
}
