//! Fixed-mode receive scheduling coalesces waiters onto one active opportunity.
//! It never continues a full batch automatically or creates a phone timer.
use super::*;
use std::future::pending;
use tokio::time::{Instant, Interval, MissedTickBehavior};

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
    let mut active = Some(start(Arc::clone(&work)));
    let mut waiters: Vec<Reply> = Vec::new();
    snapshots.send_replace(Some(MailboxPollRuntimeSnapshot {
        trigger,
        outcome: MailboxPollRuntimeOutcome::Running,
    }));
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => match command {
                Some(Command::Stop(reply)) => {
                    if let Some(mut task) = active.take() { task.0.abort(); let _ = (&mut task.0).await; }
                    for waiter in waiters.drain(..) { let _ = waiter.send(Err(MailboxPollRuntimeError::RuntimeClosed)); }
                    let _ = reply.send(());
                    break;
                }
                Some(Command::Fetch { trigger: requested, reply }) => {
                    if reply.as_ref().is_some_and(oneshot::Sender::is_closed) { continue; }
                    if let Some(reply) = reply {
                        if waiters.len() == COMMAND_CAPACITY { let _ = reply.send(Err(MailboxPollRuntimeError::RuntimeBusy)); continue; }
                        waiters.push(reply);
                    }
                    if active.is_none() {
                        trigger = requested;
                        active = Some(start(Arc::clone(&work)));
                        snapshots.send_replace(Some(MailboxPollRuntimeSnapshot { trigger, outcome: MailboxPollRuntimeOutcome::Running }));
                    }
                }
                None => { drop(active.take()); break; }
            },
            result = completed(&mut active), if active.is_some() => {
                active = None;
                let outcome = match result {
                    Ok(Ok(report)) => Ok(report),
                    Ok(Err(error)) => Err(MailboxPollRuntimeError::Inbox(Arc::new(error))),
                    Err(_) => Err(MailboxPollRuntimeError::RuntimeJoin),
                };
                let snapshot = MailboxPollRuntimeSnapshot { trigger, outcome: match &outcome {
                    Ok(report) if report.stores_connected > 0 => MailboxPollRuntimeOutcome::Completed(*report),
                    Ok(report) => MailboxPollRuntimeOutcome::Failed(*report),
                    Err(_) => MailboxPollRuntimeOutcome::Failed(MailboxPollReport::default()),
                }};
                snapshots.send_replace(Some(snapshot));
                let _ = completions.send(snapshot);
                for waiter in waiters.drain(..) {
                    let _ = waiter.send(outcome.clone());
                }
            },
            _ = backstop(&mut timer) => if active.is_none() {
                trigger = MailboxPollTrigger::Interval;
                active = Some(start(Arc::clone(&work)));
                snapshots.send_replace(Some(MailboxPollRuntimeSnapshot { trigger, outcome: MailboxPollRuntimeOutcome::Running }));
            },
        }
    }
}
struct Active(JoinHandle<Result<MailboxPollReport, MailboxInboxError>>);
impl Drop for Active {
    fn drop(&mut self) {
        self.0.abort();
    }
}
fn start<W: ReceiveWork>(work: Arc<W>) -> Active {
    Active(tokio::spawn(async move { work.receive().await }))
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
