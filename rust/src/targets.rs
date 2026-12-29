//! The SDK's OrderTarget is deliberately opaque and equality compares only UID.
//! Keep the observed value on the engine thread. Only a short-lived handle leaves it.
use moon_core::feed::OrderTarget;
use std::{cell::RefCell, collections::BTreeMap, time::{Instant, Duration}, sync::atomic::{AtomicU64,Ordering}};
struct Seen { core:u64, market:String, filled:bool, at:Instant, target:OrderTarget }
thread_local! { static CACHE: RefCell<BTreeMap<u64,Seen>> = RefCell::new(BTreeMap::new()); }
// Do not reuse a previous station process's handles after a reconnect.
static NEXT: std::sync::LazyLock<AtomicU64> = std::sync::LazyLock::new(|| {
    let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    AtomicU64::new(epoch.as_nanos() as u64)
});
const TTL: Duration = Duration::from_secs(120);
pub fn capture(core:u64, market:&str, filled:bool, target:OrderTarget)->u64 {
    let id=NEXT.fetch_add(1,Ordering::Relaxed);
    CACHE.with(|cell| {
        let mut map=cell.borrow_mut();
        while map.len() >= 65536 || map.first_key_value().is_some_and(|(_,v)| v.at.elapsed()>TTL) {
            map.pop_first();
        }
        map.insert(id,Seen{core,market:market.into(),filled,at:Instant::now(),target});
    });
    id
}
pub fn resolve(id:u64,core:u64,market:&str,uid:u64,filled:bool)->Option<OrderTarget>{
    CACHE.with(|cell| {
        let map=cell.borrow();
        let s=map.get(&id)?;
        (s.core==core && s.target.uid()==uid && s.market==market && s.filled==filled &&
            s.at.elapsed()<=TTL).then_some(s.target)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_drag_or_cancel_cannot_switch_legs_or_markets() {
        let id=capture(2,"BTC",false,OrderTarget::from(u64::MAX));
        assert!(resolve(id,2,"BTC",u64::MAX,false).is_some());
        assert!(resolve(id,2,"BTC",u64::MAX,true).is_none());
        assert!(resolve(id,2,"ETH",u64::MAX,false).is_none());
        assert!(resolve(id,3,"BTC",u64::MAX,false).is_none());
        assert!(resolve(id,2,"BTC",1,false).is_none());
    }
}
