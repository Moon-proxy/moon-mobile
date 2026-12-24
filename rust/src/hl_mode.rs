//! Whether a Hyperliquid account keeps one pool of money or a balance on every book.
//!
//! In the standard mode each HIP-3 book (`xyz`) has a balance of its own, beside the main one.
//! Under a unified account or portfolio margin there is one pool, and what a book's core reports
//! is that pool seen again. The cores' figures alone do not tell the two apart, so the exchange
//! is asked: it states an address's mode in public (`userAbstraction`), no key needed.
//!
//! Asked in the background and remembered while the program runs: the balance never waits.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::hl_staking::{ask, is_address, short};

/// The mode is the user's to change, so it is asked again now and then.
const REFRESH: Duration = Duration::from_secs(10 * 60);
const RETRY: Duration = Duration::from_secs(60);

/// How an account keeps its money.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// One pool behind every book.
    OnePool,
    /// A balance on every book.
    Separate,
}

#[derive(Default)]
struct Entry {
    mode: Option<Mode>,
    next: Option<Instant>,
    asking: bool,
}

static MODES: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

/// The mode of the account `address` trades, from the last answer. `None` until the exchange
/// answered, or when its word for the mode does not settle it.
pub fn mode(address: &str) -> Option<Mode> {
    let mut guard = MODES.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get_or_insert_with(HashMap::new).entry(address.to_owned()).or_default();
    if !entry.asking && entry.next.is_none_or(|at| Instant::now() >= at) {
        entry.asking = true;
        let address = address.to_owned();
        let spawned = std::thread::Builder::new().name("hl-mode".into()).spawn(move || refresh(&address));
        if spawned.is_err() {
            entry.asking = false;
            entry.next = Some(Instant::now() + RETRY);
        }
    }
    entry.mode
}

fn refresh(address: &str) {
    let answer = trader_of(address, |user| ask("userRole", user)).and_then(|user| ask("userAbstraction", &user));
    let mut guard = MODES.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get_or_insert_with(HashMap::new).entry(address.to_owned()).or_default();
    entry.asking = false;
    match answer {
        Ok(value) => {
            let mode = read(&value);
            if entry.mode != mode || entry.next.is_none() {
                log::info!("hyperliquid: account {} mode {value} -> {mode:?}", short(address));
            }
            entry.mode = mode;
            entry.next = Some(Instant::now() + REFRESH);
        }
        Err(e) => {
            log::warn!("hyperliquid: mode of {} not read: {e}", short(address));
            entry.next = Some(Instant::now() + RETRY);
        }
    }
}

/// The account an address trades: an API wallet's user, else itself. A sub-account keeps its own
/// money, so its master is not looked for.
fn trader_of(address: &str, role: impl Fn(&str) -> Result<Value, String>) -> Result<String, String> {
    let answer = role(address)?;
    let kind = answer.get("role").and_then(Value::as_str).ok_or("no role in the answer")?;
    let user = answer.get("data").and_then(|data| data.get("user")).and_then(Value::as_str).map(str::to_ascii_lowercase);
    Ok(match user {
        Some(user) if kind == "agent" && is_address(&user) => user,
        _ => address.to_owned(),
    })
}

/// `default` is left open: the exchange does not say which of the two it stands for.
fn read(value: &Value) -> Option<Mode> {
    match value.as_str()? {
        "unifiedAccount" | "portfolioMargin" => Some(Mode::OnePool),
        "disabled" | "dexAbstraction" => Some(Mode::Separate),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_exchanges_word_is_read_and_an_open_one_is_left_open() {
        assert_eq!(read(&json!("unifiedAccount")), Some(Mode::OnePool));
        assert_eq!(read(&json!("portfolioMargin")), Some(Mode::OnePool));
        assert_eq!(read(&json!("disabled")), Some(Mode::Separate));
        assert_eq!(read(&json!("dexAbstraction")), Some(Mode::Separate));
        assert_eq!(read(&json!("default")), None);
        assert_eq!(read(&json!({ "error": "x" })), None);
    }

    #[test]
    fn an_api_wallet_stands_for_its_user_and_a_sub_account_for_itself() {
        let (agent, user) = (format!("0x{}", "a".repeat(40)), format!("0x{}", "b".repeat(40)));
        let to_user = |_: &str| Ok(json!({ "role": "agent", "data": { "user": user } }));
        assert_eq!(trader_of(&agent, to_user), Ok(user.clone()));
        let sub = |_: &str| Ok(json!({ "role": "subAccount", "data": { "master": user } }));
        assert_eq!(trader_of(&agent, sub), Ok(agent.clone()));
        assert!(trader_of(&agent, |_| Err("no network".into())).is_err());
    }
}
