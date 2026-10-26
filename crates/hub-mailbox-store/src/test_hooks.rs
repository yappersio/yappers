//! Test-only synchronization points around actual durable commits and compaction.

use std::{io, sync::Arc};

use crate::{Result, Store};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitPoint {
    BeforeGroupMember,
    BeforeMessage,
    AfterMessage,
    BeforeLedger,
    AfterLedger,
    BeforeCompaction,
    AfterCompaction,
}

pub(crate) type CommitHook = Arc<dyn Fn(CommitPoint) -> io::Result<()> + Send + Sync>;

impl Store {
    pub(crate) fn checkpoint(&self, point: CommitPoint) -> Result<()> {
        if let Some(hook) = &self.test_hook {
            hook(point)?;
        }
        Ok(())
    }
}
