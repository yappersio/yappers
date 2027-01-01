//! Fixed-mode receive scheduling coalesces waiters onto one active opportunity.
//! A full page continues while it made progress; turns that made none stop after `MAX_TURNS`.
//! One account deadline retries retained local ciphertext without network; the desktop's
//! rechecks have their own deadline and ask the mailboxes.
use super::*;
use std::future::pending;
use tokio::time::{Instant, Interval, MissedTickBehavior};
const MAX_TURNS: usize = 8;
/// Extra mailbox checks after a start, reconnect or foreground: a sender whose direct dial just
/// missed this device left its message in the mailbox.
const START_RECHECKS: [Duration; 2] = [Duration::from_secs(30), Duration::from_secs(90)];
/// How soon a local replay is tried alone after the run that should have covered it failed.
pub(super) const LOCAL_REPLAY_RETRY: Duration = Duration::from_secs(1);

pub(super) async fn run<W: ReceiveWork>(
    work: Arc<W>,
    config: MailboxPollRuntimeConfig,
    mut commands: mpsc::Receiver<Command>,
    snapshots: watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
    completions: broadcast::Sender<MailboxPollRuntimeSnapshot>,
    ready: oneshot::Sender<()>,
) {
    let mut timer = if config.schedule == MailboxFetchSchedule::Desktop {
        let jittered = crate::backoff::spread_down(MAILBOX_DESKTOP_BACKSTOP, 20);
        let mut timer = tokio::time::interval_at(Instant::now() + jittered, jittered);
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        Some(timer)
    } else {
        None
    };
    let _ = ready.send(());
    let mut trigger = MailboxPollTrigger::Startup;
    let mut active = Some(start(Arc::clone(&work), trigger));
    let mut waiters: Vec<Reply> = Vec::new();
    let mut next_waiters: Vec<Reply> = Vec::new();
    let mut turns = 1;
    let mut rerun = None;
    let mut continuation: Option<(Instant, MailboxPollTrigger)> = None;
    let mut local_due: Option<Instant> = None;
    let mut recheck_due: Option<Instant> = None;
    let mut rechecks = START_RECHECKS.iter();
    let mut last_checked_at_ms = 0_u64;
    snapshots.send_replace(Some(MailboxPollRuntimeSnapshot {
        trigger,
        outcome: MailboxPollRuntimeOutcome::Running,
        last_checked_at_ms,
    }));
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => match command {
                Some(Command::Stop(reply)) => {
                    if let Some(mut task) = active.take() { task.0.abort(); let _ = (&mut task.0).await; }
                    for waiter in waiters.drain(..) { let _ = waiter.send(Err(MailboxPollRuntimeError::RuntimeClosed)); }
                    for waiter in next_waiters.drain(..) { let _ = waiter.send(Err(MailboxPollRuntimeError::RuntimeClosed)); }
                    let settled = work.settle_blocking().await;
                    let _ = reply.send(settled);
                    break;
                }
                Some(Command::Fetch { trigger: requested, reply }) => {
                    if reply.as_ref().is_some_and(oneshot::Sender::is_closed) { continue; }
                    if let Some(reply) = reply {
                        if waiters.len() + next_waiters.len() == COMMAND_CAPACITY { let _ = reply.send(Err(MailboxPollRuntimeError::RuntimeBusy)); continue; }
                        next_waiters.push(reply);
                    }
                    if matches!(
                        requested,
                        MailboxPollTrigger::Startup
                            | MailboxPollTrigger::Reconnect
                            | MailboxPollTrigger::Foreground
                    ) {
                        rechecks = START_RECHECKS.iter();
                        recheck_due = None;
                    }
                    if active.is_none() {
                        turns = 1;
                        rerun = None;
                        continuation = None;
                        trigger = requested;
                        waiters.append(&mut next_waiters);
                        active = Some(start(Arc::clone(&work), trigger));
                        snapshots.send_replace(Some(MailboxPollRuntimeSnapshot { trigger, outcome: MailboxPollRuntimeOutcome::Running, last_checked_at_ms }));
                    } else { rerun = Some(requested); }
                }
                None => { drop(active.take()); break; }
            },
            result = completed(&mut active), if active.is_some() => {
                let began = active.take().map(|active| active.1);
                let outcome = match result {
                    Ok(Ok(report)) => Ok(report),
                    Ok(Err(error)) => Err(MailboxPollRuntimeError::Inbox(Arc::new(error))),
                    Err(_) => Err(MailboxPollRuntimeError::RuntimeJoin),
                };
                let busy = matches!(&outcome, Err(MailboxPollRuntimeError::Inbox(error))
                    if matches!(error.as_ref(), MailboxInboxError::Busy)
                        || matches!(error.as_ref(), MailboxInboxError::Fetch(fetch)
                            if matches!(fetch.as_ref(), crate::mailbox::fetch::FetchError::Busy)));
                // Every run replays the local ciphertext due when it began. A network run that
                // ended before its replay hands that deadline to a run of its own.
                if local_due.is_some_and(|due| began.is_some_and(|began| due <= began)) {
                    let replayed = outcome.as_ref().is_ok_and(|report| {
                        !report.bounded_stop || report.retry_after_ms.is_some()
                    });
                    local_due = (trigger.uses_network() && !replayed)
                        .then(|| Instant::now() + LOCAL_REPLAY_RETRY);
                }
                if let Ok(report) = &outcome
                    && let Some(delay) = report.retry_after_ms {
                        let due = Instant::now() + Duration::from_millis(delay.max(1000));
                        local_due = Some(local_due.map_or(due, |old| old.min(due)));
                }
                let foreground = config.schedule == MailboxFetchSchedule::Desktop || work.foreground();
                let full = foreground && outcome.as_ref().is_ok_and(|report| report.bounded_stop);
                let progressed = outcome
                    .as_ref()
                    .is_ok_and(|report| report.acknowledged > 0);
                let retry = if foreground {
                    match &outcome {
                        Ok(report) => report.network_retry_after_ms,
                        Err(MailboxPollRuntimeError::Inbox(error)) => match error.as_ref() {
                            MailboxInboxError::Fetch(error) => error.network_retry_after_ms(),
                            _ => None,
                        },
                        _ => None,
                    }
                } else { None };
                if rerun.is_none() && !trigger.uses_network() && continuation.is_some() {
                    // The network run still waiting replays local ciphertext too.
                } else if rerun.is_some()
                    || (full && progressed)
                    || (turns < MAX_TURNS && (busy || full || retry.is_some()))
                {
                    let delay = if full && progressed && turns >= MAX_TURNS {
                        50
                    } else if busy {
                        1000
                    } else if full || rerun.is_some() {
                        0
                    } else {
                        retry.unwrap_or(0)
                    };
                    continuation = Some((Instant::now() + Duration::from_millis(delay), trigger));
                } else { rerun = None; }
                if continuation.is_none() && recheck_due.is_none()
                    && config.schedule == MailboxFetchSchedule::Desktop
                    && let Some(delay) = rechecks.next()
                {
                    recheck_due = Some(Instant::now() + *delay);
                }
                last_checked_at_ms = hub_core::time::unix_now_ms_saturating();
                let snapshot = MailboxPollRuntimeSnapshot { trigger, outcome: match &outcome {
                    Ok(report) if report.stores_connected > 0 => MailboxPollRuntimeOutcome::Completed(*report),
                    Ok(report) => MailboxPollRuntimeOutcome::Failed(*report),
                    Err(_) => MailboxPollRuntimeOutcome::Failed(MailboxPollReport::default()),
                }, last_checked_at_ms };
                tracing::debug!(?snapshot, "mailbox receive opportunity finished");
                snapshots.send_replace(Some(snapshot));
                let _ = completions.send(snapshot);
                for waiter in waiters.drain(..) {
                    let _ = waiter.send(outcome.clone());
                }
            },
            _ = deadline(continuation.map(|(at, _)| at)), if active.is_none() && continuation.is_some() => {
                if let Some(requested) = rerun.take() {
                    trigger = requested;
                    turns = 1;
                } else {
                    if let Some((_, waiting)) = continuation { trigger = waiting; }
                    turns += 1;
                }
                continuation = None;
                waiters.append(&mut next_waiters);
                active = Some(start(Arc::clone(&work), trigger));
                snapshots.send_replace(Some(MailboxPollRuntimeSnapshot { trigger, outcome: MailboxPollRuntimeOutcome::Running, last_checked_at_ms }));
            },
            _ = deadline(earliest(local_due, recheck_due)), if active.is_none() && (local_due.is_some() || recheck_due.is_some()) => {
                if recheck_due.is_some_and(|due| due <= Instant::now()) {
                    recheck_due = None;
                    continuation = None;
                    turns = 1;
                    trigger = MailboxPollTrigger::Recheck;
                } else {
                    // A network retry still waiting keeps its count of turns.
                    if continuation.is_none() { turns = 1; }
                    trigger = MailboxPollTrigger::Due;
                }
                active = Some(start(Arc::clone(&work), trigger));
                snapshots.send_replace(Some(MailboxPollRuntimeSnapshot { trigger, outcome: MailboxPollRuntimeOutcome::Running, last_checked_at_ms }));
            },
            _ = backstop(&mut timer) => if active.is_none() {
                turns = 1;
                continuation = None;
                trigger = MailboxPollTrigger::Interval;
                active = Some(start(Arc::clone(&work), trigger));
                snapshots.send_replace(Some(MailboxPollRuntimeSnapshot { trigger, outcome: MailboxPollRuntimeOutcome::Running, last_checked_at_ms }));
            },
        }
    }
}
fn earliest(one: Option<Instant>, other: Option<Instant>) -> Option<Instant> {
    one.into_iter().chain(other).min()
}
async fn deadline(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => pending().await,
    }
}
/// One running opportunity and when it began.
struct Active(
    JoinHandle<Result<MailboxPollReport, MailboxInboxError>>,
    Instant,
);
impl Drop for Active {
    fn drop(&mut self) {
        self.0.abort();
    }
}
fn start<W: ReceiveWork>(work: Arc<W>, trigger: MailboxPollTrigger) -> Active {
    Active(
        tokio::spawn(async move { work.receive(trigger).await }),
        Instant::now(),
    )
}
async fn completed(
    active: &mut Option<Active>,
) -> Result<Result<MailboxPollReport, MailboxInboxError>, tokio::task::JoinError> {
    match active {
        Some(active) => (&mut active.0).await,
        None => pending().await,
    }
}
async fn backstop(timer: &mut Option<Interval>) {
    match timer {
        Some(timer) => {
            timer.tick().await;
        }
        None => pending().await,
    }
}
