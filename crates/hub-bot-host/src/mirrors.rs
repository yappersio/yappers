//! One copy of a Space per host: which bot of this process mirrors each Space.
//!
//! A bot in mirror mode for a Space *is* that Space's mirror on this host: full history, the
//! files its file mode asks for, mirror standing. Every bot of one process (a `yappers-server`,
//! or the desktop app's local bots) shares one [`HostMirrors`]; when a second bot turns a
//! Space's mirror on, the bot that held it hands over and stops mirroring that Space, so the
//! host never runs two mirror accounts for one Space. What the old holder fetched stays as
//! evictable copies, collected by normal eviction (never deleted outright: a file only it held
//! must not be lost before the new mirror has it).
use crate::bot::Bot;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError, Weak},
};

/// The Spaces mirrored on this host, each by one bot.
#[derive(Default)]
pub struct HostMirrors {
    holders: Mutex<BTreeMap<String, (String, Weak<Bot>)>>,
    /// One async lock per Space: a takeover, a release and a retry never interleave for it.
    gates: Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl HostMirrors {
    fn holders(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, (String, Weak<Bot>)>> {
        self.holders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The one lock guarding changes to `space`'s mirror.
    pub(crate) fn gate(&self, space: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            gates
                .entry(space.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    /// The bot that mirrors `space` on this host, if one does.
    #[must_use]
    pub fn holder(&self, space: &str) -> Option<String> {
        self.holders()
            .get(space)
            .filter(|(_, bot)| bot.strong_count() > 0)
            .map(|(name, _)| name.clone())
    }

    /// Makes `bot` the mirror of `space`; answers the other bot that held it, which must hand
    /// over.
    pub(crate) fn claim(&self, space: &str, name: &str, bot: Weak<Bot>) -> Option<Arc<Bot>> {
        let previous = self
            .holders()
            .insert(space.to_owned(), (name.to_owned(), bot));
        previous
            .filter(|(held_by, _)| held_by != name)
            .and_then(|(_, bot)| bot.upgrade())
    }

    /// Whether `space` is free for `name` (unheld, or held by `name` or by a closed bot).
    pub(crate) fn free_for(&self, space: &str, name: &str) -> bool {
        self.holders()
            .get(space)
            .is_none_or(|(held_by, bot)| held_by == name || bot.strong_count() == 0)
    }

    /// `name` no longer mirrors `space`.
    pub(crate) fn release(&self, space: &str, name: &str) {
        let mut holders = self.holders();
        if holders
            .get(space)
            .is_some_and(|(held_by, _)| held_by == name)
        {
            holders.remove(space);
        }
    }
}
