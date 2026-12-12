//! Restarting a core's process from the phone, with its trading put away first and brought back
//! after.
//!
//! One press does what a trader would do by hand around a restart:
//!  1. stop the strategies, so nothing new is opened;
//!  2. cancel the entries the core has not filled yet — positions and their exits stay;
//!  3. once those entries are gone (or a short wait is over), ask the core to restart its process
//!     (MoonBot 7.73 N10 and later: the same build, the same saved configuration);
//!  4. when the core is back, start the strategies again, if they were running before.
//!
//! The steps are spread over the engine's passes ([`Reboots::tick`]), each decided from what the
//! core shows at that moment ([`next`]). The core's own tracking says when it is back: the link
//! dropped after the request left and the core is ready again (`CoreData::restart`).
//!
//! What goes wrong is said and undone as far as it can be: if the restart cannot be sent or the
//! core refuses it, the strategies this stopped are started again, since the core never left.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use moon_core::feed::{ConnStatus, CoreStartupState};
use moon_core::session::{CoreId, RunSwitch, SessionManager};
use serde_json::{json, Value};

use crate::api::{ok, ApiError, ApiResult};

/// How long the unfilled entries are given to leave before the restart is asked for anyway.
const CANCEL_WAIT: Duration = Duration::from_secs(20);
/// How long the core's tracking of the request is waited for after it is sent: it is set when
/// the request leaves, a moment later.
const SENT_WAIT: Duration = Duration::from_secs(20);
/// How long the core is waited for: a little past the ten minutes the core's own tracking waits.
const BACK_WAIT: Duration = Duration::from_secs(11 * 60);
/// How long the core is given to say whether its strategies run, once it is back.
const START_WAIT: Duration = Duration::from_secs(90);
/// How long the outcome stays on the core's row.
const NOTE_FOR: Duration = Duration::from_secs(180);

/// Where a restart stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// Strategies stopped, entries asked to be cancelled: waiting for them to leave.
    Cancelling,
    /// The restart is sent: waiting for the core to leave and come back.
    Restarting {
        /// The core's own tracking of the request was seen: it left this side.
        seen: bool,
    },
    /// The core is back: its strategies are to be started again.
    Starting,
}

/// One core's restart under way.
#[derive(Clone, Copy, Debug)]
struct Reboot {
    phase: Phase,
    /// When the phase began.
    since: Instant,
    /// The strategies ran before: start them again after.
    resume: bool,
    /// The core's connection count when the restart was sent: a later one proves the link dropped.
    epoch: u64,
}

/// What a core shows at one moment, as far as a restart cares.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Seen {
    /// Connected and answering.
    ready: bool,
    /// Its startup is finished.
    started_up: bool,
    /// An entry it has not filled is still listed.
    entries_left: bool,
    /// The core's own tracking holds a restart request not seen through yet.
    restart_pending: bool,
    epoch: u64,
    /// Whether its strategies run, when it has said.
    trading: Option<bool>,
}

/// What to do with a restart now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Wait,
    /// The entries are gone, or were given long enough: ask for the restart.
    SendRestart,
    /// The request left this side.
    MarkSeen,
    /// The core is back.
    Back,
    /// Start the strategies and finish.
    StartStrategies,
    /// Finished, with what to tell.
    Done(&'static str),
    /// Given up, with why; `undo` starts the strategies this stopped, the core having never left.
    Fail { why: &'static str, undo: bool },
}

/// The next step of `reboot` given what the core shows, `waited` into its phase.
fn next(reboot: &Reboot, seen: &Seen, waited: Duration) -> Step {
    match reboot.phase {
        Phase::Cancelling => {
            if !seen.ready {
                // Gone before the restart was asked for: nothing more can be sent to it.
                Step::Fail { why: "ядро отключилось до перезапуска; стратегии остановлены", undo: false }
            } else if !seen.entries_left || waited >= CANCEL_WAIT {
                Step::SendRestart
            } else {
                Step::Wait
            }
        }
        Phase::Restarting { seen: sent } => {
            let dropped = seen.epoch != reboot.epoch;
            if dropped && seen.ready && seen.started_up {
                Step::Back
            } else if !sent && seen.restart_pending {
                Step::MarkSeen
            } else if !sent && !dropped && waited >= SENT_WAIT {
                Step::Fail { why: "перезапуск не отправлен ядру", undo: true }
            } else if sent && !seen.restart_pending && !dropped {
                // The core's tracking let the request go with the link never dropped: refused.
                Step::Fail { why: "ядро отказалось перезапускаться", undo: true }
            } else if waited >= BACK_WAIT {
                Step::Fail { why: "ядро не вернулось за 11 минут; стратегии остановлены", undo: false }
            } else {
                Step::Wait
            }
        }
        Phase::Starting => {
            if !reboot.resume {
                Step::Done("ядро перезагружено; стратегии остановлены, как и были")
            } else if seen.ready && seen.trading == Some(true) {
                Step::Done("ядро перезагружено, стратегии работают")
            } else if seen.ready && seen.trading == Some(false) {
                Step::StartStrategies
            } else if waited >= START_WAIT {
                Step::Fail { why: "ядро перезагружено, но не сказало, работают ли стратегии: запустите их сами", undo: false }
            } else {
                Step::Wait
            }
        }
    }
}

/// The restarts under way and what the last ones came to.
#[derive(Default)]
pub(crate) struct Reboots {
    running: HashMap<CoreId, Reboot>,
    notes: HashMap<CoreId, (String, Instant)>,
}

/// Whether the core can be asked to restart now: connected, on a build that takes the request,
/// and not already restarting.
pub(crate) fn offered(session: &SessionManager, core: CoreId) -> bool {
    session.store().core(core).is_some_and(|data| {
        matches!(data.status, ConnStatus::Ready)
            && data.restart.is_none()
            && moon_core::feed::core_restart_supported(data.server_version, data.server_version_suffix.as_deref())
    })
}

/// The markets where the core holds an entry it has not filled: not on the exchange yet (`None`)
/// or placed and waiting (`BuySet`), of a long as of a short.
fn entry_markets(session: &SessionManager, core: CoreId) -> Vec<String> {
    let mut markets: Vec<String> = session
        .store()
        .core(core)
        .map(|data| {
            data.orders
                .iter()
                .filter(|order| !order.job_is_done && matches!(order.status.as_str(), "None" | "BuySet"))
                .map(|order| order.market.clone())
                .collect()
        })
        .unwrap_or_default();
    markets.sort_unstable();
    markets.dedup();
    markets
}

fn seen(session: &SessionManager, core: CoreId) -> Seen {
    let Some(data) = session.store().core(core) else {
        return Seen::default();
    };
    let run = session.core_run_state(core);
    Seen {
        ready: matches!(data.status, ConnStatus::Ready) && run.online,
        started_up: data.startup.state == CoreStartupState::Ready,
        entries_left: !entry_markets(session, core).is_empty(),
        restart_pending: data.restart.is_some(),
        epoch: data.conn_epoch,
        trading: run.trading,
    }
}

impl Reboots {
    /// Whether any restart is under way: the engine then looks in on it every pass.
    pub fn any(&self) -> bool {
        !self.running.is_empty()
    }

    /// Where the core's restart stands, as the app shows it: empty when none is under way.
    pub fn phase(&self, core: CoreId) -> &'static str {
        match self.running.get(&core).map(|reboot| reboot.phase) {
            Some(Phase::Cancelling) => "cancelling",
            Some(Phase::Restarting { .. }) => "restarting",
            Some(Phase::Starting) => "starting",
            None => "",
        }
    }

    /// What the core's last restart came to, for a few minutes after.
    pub fn note(&self, core: CoreId) -> Option<&str> {
        self.notes
            .get(&core)
            .filter(|(_, at)| at.elapsed() < NOTE_FOR)
            .map(|(note, _)| note.as_str())
    }

    /// Begin restarting `core`: stop its strategies and ask it to cancel its unfilled entries.
    /// The rest follows in [`Self::tick`].
    pub fn start(&mut self, session: &SessionManager, core: CoreId) -> ApiResult<Value> {
        if self.running.contains_key(&core) {
            return Err(ApiError::new("reboot_busy", "the core is already being restarted"));
        }
        let Some(data) = session.store().core(core) else {
            return Err(ApiError::new("not_found", "no data from this core yet"));
        };
        if !matches!(data.status, ConnStatus::Ready) || !session.core_run_state(core).online {
            return Err(ApiError::new("offline", "the core is not connected"));
        }
        if !moon_core::feed::core_restart_supported(data.server_version, data.server_version_suffix.as_deref()) {
            return Err(ApiError::new(
                "reboot_old_build",
                "this core's build does not restart on request (MoonBot 7.73 N10 or later is needed)",
            ));
        }
        if data.restart.is_some() {
            return Err(ApiError::new("reboot_busy", "the core is already restarting"));
        }
        let resume = session.core_run_state(core).trading == Some(true);
        if resume {
            let outcome = session.dispatch_run(&[core], RunSwitch::Trading, false);
            if outcome.offline > 0 || outcome.refused() > 0 {
                return Err(ApiError::new("unavailable", "the core did not take the stop of its strategies"));
            }
        }
        let markets = entry_markets(session, core);
        for market in &markets {
            if let Err(e) = session.cancel_market_buys(core, market.clone()) {
                log::warn!("core {core}: restart: entries on {market} not cancelled: {e}");
            }
        }
        log::info!(
            "core {core}: restart asked from the phone: strategies {}, entries cancelled on {} market(s)",
            if resume { "stopped, to be started again" } else { "were not running" },
            markets.len()
        );
        self.notes.remove(&core);
        self.running.insert(
            core,
            Reboot { phase: Phase::Cancelling, since: Instant::now(), resume, epoch: data.conn_epoch },
        );
        Ok(ok(json!({ "result": "started", "entries": markets.len(), "resume": resume })))
    }

    /// Move every restart under way as far as the cores' state lets it. Returns whether anything
    /// the app shows changed.
    pub fn tick(&mut self, session: &SessionManager) -> bool {
        let mut changed = false;
        let cores: Vec<CoreId> = self.running.keys().copied().collect();
        for core in cores {
            let Some(reboot) = self.running.get(&core).copied() else { continue };
            let now = seen(session, core);
            let step = next(&reboot, &now, reboot.since.elapsed());
            let finish = |this: &mut Self, note: &str| {
                log::info!("core {core}: restart: {note}");
                this.running.remove(&core);
                this.notes.insert(core, (note.to_string(), Instant::now()));
            };
            match step {
                Step::Wait => continue,
                Step::SendRestart => match session.restart_core_process(core) {
                    Ok(()) => {
                        self.running.insert(
                            core,
                            Reboot { phase: Phase::Restarting { seen: false }, since: Instant::now(), epoch: now.epoch, ..reboot },
                        );
                    }
                    Err(e) => {
                        log::warn!("core {core}: restart not sent: {e}");
                        start_again(session, core, reboot.resume);
                        finish(self, "перезапуск не отправлен ядру");
                    }
                },
                Step::MarkSeen => {
                    self.running.insert(core, Reboot { phase: Phase::Restarting { seen: true }, ..reboot });
                }
                Step::Back => {
                    self.running.insert(core, Reboot { phase: Phase::Starting, since: Instant::now(), ..reboot });
                }
                Step::StartStrategies => {
                    let outcome = session.dispatch_run(&[core], RunSwitch::Trading, true);
                    if outcome.offline > 0 || outcome.refused() > 0 {
                        finish(self, "ядро перезагружено, но стратегии запустить не удалось: запустите их сами");
                    } else {
                        finish(self, "ядро перезагружено, стратегии запущены");
                    }
                }
                Step::Done(note) => finish(self, note),
                Step::Fail { why, undo } => {
                    if undo {
                        start_again(session, core, reboot.resume);
                    }
                    finish(self, why);
                }
            }
            changed = true;
        }
        let before = self.notes.len();
        self.notes.retain(|_, (_, at)| at.elapsed() < NOTE_FOR);
        changed || self.notes.len() != before
    }
}

/// Start the strategies a restart stopped, the core having never left.
fn start_again(session: &SessionManager, core: CoreId, resume: bool) {
    if resume {
        let outcome = session.dispatch_run(&[core], RunSwitch::Trading, true);
        if outcome.offline > 0 || outcome.refused() > 0 {
            log::warn!("core {core}: restart undone, but the strategies were not started again");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reboot(phase: Phase, resume: bool) -> Reboot {
        Reboot { phase, since: Instant::now(), resume, epoch: 7 }
    }

    const SOON: Duration = Duration::from_secs(1);

    #[test]
    fn the_restart_waits_for_the_entries_to_leave() {
        let cancelling = reboot(Phase::Cancelling, true);
        let ready = Seen { ready: true, started_up: true, epoch: 7, ..Seen::default() };
        // Entries still listed: wait, but not for ever.
        let listed = Seen { entries_left: true, ..ready };
        assert_eq!(next(&cancelling, &listed, SOON), Step::Wait);
        assert_eq!(next(&cancelling, &listed, CANCEL_WAIT), Step::SendRestart);
        // Gone: at once.
        assert_eq!(next(&cancelling, &ready, SOON), Step::SendRestart);
        // The core dropped off before the restart was asked for: nothing is sent into the dark,
        // and nothing can be started again on a core that is away.
        assert_eq!(
            next(&cancelling, &Seen::default(), SOON),
            Step::Fail { why: "ядро отключилось до перезапуска; стратегии остановлены", undo: false }
        );
    }

    #[test]
    fn the_core_is_back_when_its_link_dropped_and_it_is_ready_again() {
        let sent = reboot(Phase::Restarting { seen: false }, true);
        let ready = Seen { ready: true, started_up: true, epoch: 7, ..Seen::default() };
        // The request has not shown in the core's tracking yet.
        assert_eq!(next(&sent, &ready, SOON), Step::Wait);
        assert_eq!(next(&sent, &Seen { restart_pending: true, ..ready }, SOON), Step::MarkSeen);
        // It never showed and the link never dropped: it did not leave this side.
        assert_eq!(next(&sent, &ready, SENT_WAIT), Step::Fail { why: "перезапуск не отправлен ядру", undo: true });

        let seen = reboot(Phase::Restarting { seen: true }, true);
        // Leaving: still connected for a while, then gone, then connecting.
        assert_eq!(next(&seen, &Seen { restart_pending: true, ..ready }, SOON), Step::Wait);
        assert_eq!(next(&seen, &Seen { restart_pending: true, epoch: 8, ..Seen::default() }, SOON), Step::Wait);
        assert_eq!(next(&seen, &Seen { ready: true, restart_pending: true, epoch: 8, ..Seen::default() }, SOON), Step::Wait);
        // Ready on a new connection, its startup finished: back.
        assert_eq!(next(&seen, &Seen { epoch: 8, ..ready }, SOON), Step::Back);
        // The core let the request go with the link never dropped: it refused.
        assert_eq!(next(&seen, &ready, SOON), Step::Fail { why: "ядро отказалось перезапускаться", undo: true });
        // It left and did not come back.
        assert_eq!(
            next(&seen, &Seen { epoch: 8, ..Seen::default() }, BACK_WAIT),
            Step::Fail { why: "ядро не вернулось за 11 минут; стратегии остановлены", undo: false }
        );
        // A restart whose request this side never saw tracked is back all the same, once the
        // link dropped and the core is ready.
        assert_eq!(next(&sent, &Seen { epoch: 9, ..ready }, SOON), Step::Back);
    }

    #[test]
    fn strategies_that_ran_are_started_again_and_others_are_left() {
        let ready = Seen { ready: true, started_up: true, epoch: 8, ..Seen::default() };
        let resuming = reboot(Phase::Starting, true);
        // Until the core says whether its strategies run, nothing is sent.
        assert_eq!(next(&resuming, &ready, SOON), Step::Wait);
        assert_eq!(next(&resuming, &Seen { trading: Some(false), ..ready }, SOON), Step::StartStrategies);
        assert_eq!(
            next(&resuming, &Seen { trading: Some(true), ..ready }, SOON),
            Step::Done("ядро перезагружено, стратегии работают")
        );
        assert!(matches!(next(&resuming, &ready, START_WAIT), Step::Fail { undo: false, .. }));
        // Strategies that were stopped before the restart stay stopped.
        let stopped = reboot(Phase::Starting, false);
        assert_eq!(
            next(&stopped, &Seen { trading: Some(false), ..ready }, SOON),
            Step::Done("ядро перезагружено; стратегии остановлены, как и были")
        );
    }
}
