//! Threads (docs/design/threads.md): this device's own state of each thread
//! it has touched -- how far it read, whether it follows the thread and
//! whether it hid the thread for itself. One row per (account, room, thread).
//! Nothing here is account-core data: the rows are never synced, backed up or
//! exported. An unreadable or damaged row reads as the defaults, so startup
//! always works.

use hub_core::ids::{AccountId, RoomId, RoomOperationId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = 32 + 32 + 32;
const VERSION: u8 = 1;
const VALUE_BYTES: usize = 1 + 1 + 8 + 32;
const FOLLOWED: u8 = 1;
const UNFOLLOWED: u8 = 2;
const HIDDEN: u8 = 4;

/// Whether this device follows a thread: by default it follows one it posted
/// in or was mentioned in, until it leaves; a Join or Leave decides for good.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadFollow {
    /// Neither joined nor left: the reader's own activity decides.
    #[default]
    Unset,
    Joined,
    Left,
}

/// One thread's local state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadLocalState {
    pub follow: ThreadFollow,
    /// Hidden for this account only.
    pub hidden: bool,
    /// The timeline position of the newest thread message read, if any.
    pub read: Option<(u64, RoomOperationId)>,
}

fn key(account: AccountId, room: RoomId, thread: RoomOperationId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..32].copy_from_slice(account.as_bytes());
    key[32..64].copy_from_slice(room.as_bytes());
    key[64..].copy_from_slice(thread.as_bytes());
    key
}

fn encode(state: ThreadLocalState) -> [u8; VALUE_BYTES] {
    let mut value = [0_u8; VALUE_BYTES];
    value[0] = VERSION;
    value[1] = match state.follow {
        ThreadFollow::Unset => 0,
        ThreadFollow::Joined => FOLLOWED,
        ThreadFollow::Left => UNFOLLOWED,
    } | if state.hidden { HIDDEN } else { 0 };
    if let Some((at, operation)) = state.read {
        value[2..10].copy_from_slice(&at.to_be_bytes());
        value[10..].copy_from_slice(operation.as_bytes());
    }
    value
}

fn decode(value: &[u8]) -> ThreadLocalState {
    if value.len() != VALUE_BYTES || value[0] != VERSION {
        return ThreadLocalState::default();
    }
    let flags = value[1];
    let follow = if flags & FOLLOWED != 0 {
        ThreadFollow::Joined
    } else if flags & UNFOLLOWED != 0 {
        ThreadFollow::Left
    } else {
        ThreadFollow::Unset
    };
    let mut at = [0_u8; 8];
    at.copy_from_slice(&value[2..10]);
    let mut operation = [0_u8; 32];
    operation.copy_from_slice(&value[10..]);
    let read = (operation != [0; 32]).then(|| {
        (
            u64::from_be_bytes(at),
            RoomOperationId::from_bytes(operation),
        )
    });
    ThreadLocalState {
        follow,
        hidden: flags & HIDDEN != 0,
        read,
    }
}

/// The local thread rows of one store.
pub struct ThreadLocalStateRepository<'store> {
    store: &'store Store,
}

impl Store {
    #[must_use]
    pub fn thread_local_state(&self) -> ThreadLocalStateRepository<'_> {
        ThreadLocalStateRepository { store: self }
    }
}

impl ThreadLocalStateRepository<'_> {
    /// The local state of `thread`; the defaults when absent or unreadable.
    #[must_use]
    pub fn get(
        &self,
        account: AccountId,
        room: RoomId,
        thread: RoomOperationId,
    ) -> ThreadLocalState {
        self.try_get(account, room, thread).unwrap_or_default()
    }

    fn try_get(
        &self,
        account: AccountId,
        room: RoomId,
        thread: RoomOperationId,
    ) -> Result<ThreadLocalState, StoreError> {
        let read = self.store.database().begin_read()?;
        let table = match read.open_table(schema::THREAD_LOCAL_STATE) {
            Ok(table) => table,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(ThreadLocalState::default()),
            Err(error) => return Err(error.into()),
        };
        Ok(table
            .get(key(account, room, thread).as_slice())?
            .map(|value| decode(value.value()))
            .unwrap_or_default())
    }

    /// Changes `thread`'s local state with `change`, in one transaction.
    pub fn update(
        &self,
        account: AccountId,
        room: RoomId,
        thread: RoomOperationId,
        change: impl FnOnce(&mut ThreadLocalState),
    ) -> Result<ThreadLocalState, StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let state = {
            let mut table = write.open_table(schema::THREAD_LOCAL_STATE)?;
            let key = key(account, room, thread);
            let mut state = table
                .get(key.as_slice())?
                .map(|value| decode(value.value()))
                .unwrap_or_default();
            change(&mut state);
            if state == ThreadLocalState::default() {
                table.remove(key.as_slice())?;
            } else {
                table.insert(key.as_slice(), encode(state).as_slice())?;
            }
            state
        };
        write.commit()?;
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_state_round_trips_and_defaults_drop_the_row() {
        let state = ThreadLocalState {
            follow: ThreadFollow::Left,
            hidden: true,
            read: Some((42, RoomOperationId::from_bytes([7; 32]))),
        };
        assert_eq!(decode(&encode(state)), state);
        assert_eq!(decode(&[9; VALUE_BYTES]), ThreadLocalState::default());
        assert_eq!(
            decode(&encode(ThreadLocalState::default())),
            ThreadLocalState::default()
        );
    }
}
