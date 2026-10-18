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
