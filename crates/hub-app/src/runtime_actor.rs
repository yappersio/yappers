//! The handle a background runtime actor of this crate is driven through: commands with a
//! reply, its one startup result, an ordered shutdown, and an abort when it is dropped. Each
//! runtime keeps its public error type; [`ActorError`] converts into it.

use std::collections::BTreeMap;

use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActorError {
    /// The actor stopped: a command or its reply could not pass.
    Closed,
    StartupAlreadyObserved,
    /// The actor's task failed while it was joined.
    Join,
}

pub(crate) struct ActorHandle<Command, Startup = ()> {
    commands: mpsc::Sender<Command>,
    startup: Option<oneshot::Receiver<Startup>>,
    join: Option<JoinHandle<()>>,
}

impl<Command, Startup> ActorHandle<Command, Startup> {
    pub(crate) fn new(
        commands: mpsc::Sender<Command>,
        startup: Option<oneshot::Receiver<Startup>>,
        join: JoinHandle<()>,
    ) -> Self {
        Self {
            commands,
            startup,
            join: Some(join),
        }
    }

    /// Sends the command `command` builds around a reply sender, and waits for the reply.
    pub(crate) async fn request<Reply>(
        &self,
        command: impl FnOnce(oneshot::Sender<Reply>) -> Command,
    ) -> Result<Reply, ActorError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(command(reply))
            .await
            .map_err(|_| ActorError::Closed)?;
        response.await.map_err(|_| ActorError::Closed)
    }

    pub(crate) async fn wait_startup(&mut self) -> Result<Startup, ActorError> {
        self.startup
            .take()
            .ok_or(ActorError::StartupAlreadyObserved)?
            .await
            .map_err(|_| ActorError::Closed)
    }

    /// Asks the actor to stop with `command`, then joins its task.
    pub(crate) async fn shutdown(
        &mut self,
        command: impl FnOnce(oneshot::Sender<()>) -> Command,
    ) -> Result<(), ActorError> {
        self.request(command).await?;
        if let Some(join) = self.join.take() {
            join.await.map_err(|_| ActorError::Join)?;
        }
        Ok(())
    }
}

impl<Command, Startup> Drop for ActorHandle<Command, Startup> {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

/// Local network/resume signals grant one recovery probe at the end of a two-second
/// window. Signals inside it coalesce, so an early Resumed never consumes the probe
/// before the later network-ready callback. The owning actor acknowledges immediately;
/// this timer sleeps only in its select loop and disappears on actor shutdown.
#[derive(Default)]
pub(crate) struct LocalRecoveryGate(Option<tokio::time::Instant>);

impl LocalRecoveryGate {
    pub(crate) fn signal(&mut self) {
        self.0
            .get_or_insert_with(|| tokio::time::Instant::now() + std::time::Duration::from_secs(2));
    }

    /// Cancellation-safe: other commands can win select without losing the pending window.
    pub(crate) async fn ready(&mut self) {
        match self.0 {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
        self.0 = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteIndexError {
    CapacityExceeded,
    Duplicate,
}

/// Indexes a runtime's initial routes by key: at most `capacity`, no key twice.
pub(crate) fn index_routes<Key: Ord, Route>(
    routes: Vec<Route>,
    capacity: usize,
    key: impl Fn(&Route) -> Key,
) -> Result<BTreeMap<Key, Route>, RouteIndexError> {
    if routes.len() > capacity {
        return Err(RouteIndexError::CapacityExceeded);
    }
    let mut indexed = BTreeMap::new();
    for route in routes {
        if indexed.insert(key(&route), route).is_some() {
            return Err(RouteIndexError::Duplicate);
        }
    }
    Ok(indexed)
}

#[cfg(test)]
mod tests {
    use super::*;

    enum Command {
        Echo(u8, oneshot::Sender<u8>),
        Stop(oneshot::Sender<()>),
    }

    #[tokio::test]
    async fn requests_reply_startup_is_observed_once_and_shutdown_joins() {
        let (commands, mut command_rx) = mpsc::channel(4);
        let (startup_tx, startup) = oneshot::channel();
        let join = tokio::spawn(async move {
            let _ = startup_tx.send(7_u8);
            while let Some(command) = command_rx.recv().await {
                match command {
                    Command::Echo(value, reply) => {
                        let _ = reply.send(value + 1);
                    }
                    Command::Stop(reply) => {
                        let _ = reply.send(());
                        return;
                    }
                }
            }
        });
        let mut actor = ActorHandle::new(commands, Some(startup), join);
        assert_eq!(actor.wait_startup().await, Ok(7));
        assert_eq!(
            actor.wait_startup().await,
            Err(ActorError::StartupAlreadyObserved)
        );
        assert_eq!(actor.request(|reply| Command::Echo(1, reply)).await, Ok(2));
        assert_eq!(actor.shutdown(Command::Stop).await, Ok(()));
        assert_eq!(
            actor.request(|reply| Command::Echo(1, reply)).await,
            Err(ActorError::Closed)
        );
    }

    async fn assert_recovery_pending(gate: &mut LocalRecoveryGate) {
        tokio::select! {
            biased;
            () = gate.ready() => panic!("recovery fired before the trailing edge"),
            () = async {} => {},
        }
    }

    #[tokio::test(start_paused = true)]
    async fn local_recovery_keeps_the_later_network_signal_until_the_trailing_edge() {
        use std::time::Duration;
        let start = tokio::time::Instant::now();
        let mut gate = LocalRecoveryGate::default();
        gate.signal(); // Resumed, while the network is still down.
        assert_recovery_pending(&mut gate).await;
        tokio::time::advance(Duration::from_millis(1_500)).await;
        assert_recovery_pending(&mut gate).await;
        gate.signal(); // The real network callback: the same burst must still get its probe.
        tokio::time::advance(Duration::from_millis(499)).await;
        assert_recovery_pending(&mut gate).await;
        tokio::time::advance(Duration::from_millis(1)).await;
        gate.ready().await;
        assert_eq!(start.elapsed(), Duration::from_secs(2));
        assert_recovery_pending(&mut gate).await; // Exactly one probe, no queued duplicate.
        tokio::time::advance(Duration::from_secs(60)).await;
        assert_recovery_pending(&mut gate).await; // No polling or new attempt without a signal.
        gate.signal();
        tokio::time::advance(Duration::from_secs(2)).await;
        gate.ready().await;
        assert_eq!(start.elapsed(), Duration::from_secs(64));
    }

    #[test]
    fn routes_are_indexed_once_and_bounded() {
        assert_eq!(
            index_routes(vec![1, 2], 2, |route| *route).map(|routes| routes.len()),
            Ok(2)
        );
        assert_eq!(
            index_routes(vec![1, 2, 3], 2, |route| *route),
            Err(RouteIndexError::CapacityExceeded)
        );
        assert_eq!(
            index_routes(vec![1, 1], 2, |route| *route),
            Err(RouteIndexError::Duplicate)
        );
    }
}
