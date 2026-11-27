//! P2.3 (ADR 0057 D1) and ADR 0056's per-event budget: a Space message
//! leaves through its author's sessions alone. Its commit writes the same
//! rows whatever the Space's size -- no mailbox row, no outbox row and no
//! sealed copy per member -- so the cost of one message never grows with
//! the member count.
//!
//! The rows are counted in the closed store file, so each account here is
//! closed and reopened around the message, as `epoch_rotation_tests.rs`'
//! `restart` does. `TestAccount` and the fixtures are trimmed copies of
//! `channel_access_tests.rs`' own.

use std::{collections::BTreeMap, path::Path, sync::Arc};

use hub_core::ids::{AccountId, RoomChannelId, RoomId};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use redb::{ReadableDatabase, ReadableTableMetadata, TableHandle};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::authoring;

const PASSWORD: &str = "p2-3-budget";

/// One locally created account and its data directory.
struct TestAccount {
    dir: tempfile::TempDir,
    app: Arc<HubApp>,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create() -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let password = VaultPassword::new(PASSWORD);
        app.create_account(InitialVaultProtector::Password(&password))
            .expect("create account");
        let unlocked = app
            .unlock_local_device_password(&password, 1)
            .expect("unlock device");
        Self { dir, app, unlocked }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.app
            .store()
            .local_identity()
            .expect("read local identity")
            .expect("a local identity")
            .account_id()
    }

    /// Closes this account's store, counts its rows, and opens it again.
    fn rows_at_restart(self, now_ms: u64) -> (Self, BTreeMap<String, u64>) {
        let Self { dir, app, unlocked } = self;
        let path = app.store().database_path();
        drop(unlocked);
        drop(app);
        let rows = table_rows(&path);
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("reopen app"));
        let unlocked = app
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), now_ms)
            .expect("unlock device after the restart");
        (Self { dir, app, unlocked }, rows)
    }
}

/// Every table's row count in the closed store at `path`, by name.
fn table_rows(path: &Path) -> BTreeMap<String, u64> {
    let database = hub_store::open_database_file(path, false).expect("open the closed store");
    let read = database.begin_read().expect("read the store");
    read.list_tables()
        .expect("list the tables")
        .map(|handle| {
            let name = handle.name().to_owned();
            let rows = read
                .open_untyped_table(handle)
                .expect("open a table")
                .len()
                .expect("count a table");
            (name, rows)
        })
        .collect()
}

/// Imports `from`'s whole Space scope into `to`.
fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    let operations =
        authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope");
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, Vec::new())
        .expect("import the Space scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// A Space of `owner` and every one of `members`, each registered with the
/// others and admitted in order, and a channel every member may write.
fn space_with_members(owner: &TestAccount, members: &[TestAccount]) -> (RoomId, RoomChannelId) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create the Space")
        .room_id;
    let everyone: Vec<&TestAccount> = std::iter::once(owner).chain(members).collect();
    for a in &everyone {
        for b in &everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("a peer's local authority"),
                );
            }
        }
    }
    let mut at_ms = 1_100;
    for member in members {
        let ticket = rooms
            .invite(owner.device(), room_id, member.account_id(), at_ms)
            .expect("invite the member");
        import_space(owner, member, room_id);
        let member_rooms = member.app.scoped_rooms();
        let request = member_rooms
            .request_join(member.device(), &ticket, at_ms + 10)
            .expect("build the join request");
        let acceptance = member_rooms
            .accept_join(member.device(), &ticket, request, at_ms + 20)
            .expect("accept the invite");
        let acceptance_id = acceptance.unsigned.operation_id;
        let report = rooms
            .import_operations(room_id, vec![acceptance], Vec::new())
            .expect("admit the acceptance");
        assert!(report.admitted.contains(&acceptance_id), "{report:?}");
        at_ms += 40;
    }
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 2_000)
        .expect("create the channel");
    (room_id, channel_id)
}

/// The rows one Space message adds to its author's store, by table, in a
/// Space of the owner and `members` others.
fn rows_one_message_adds(members: usize) -> BTreeMap<String, i128> {
    let owner = TestAccount::create();
    let others: Vec<TestAccount> = (0..members).map(|_| TestAccount::create()).collect();
    let (room_id, channel_id) = space_with_members(&owner, &others);
    {
        // Scoped: the use cases hold the app, which a restart must close.
        let rooms = owner.app.scoped_rooms();
        rooms
            .ensure_writer_lane(owner.device(), room_id, channel_id, 2_100)
            .expect("open the writer lane");
        rooms
            .send_text(owner.device(), room_id, channel_id, "warm-up", 2_110)
            .expect("send the warm-up message");
    }
    let (owner, _) = owner.rows_at_restart(2_200);
    let (owner, before) = owner.rows_at_restart(2_300);
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "measured", 2_400)
        .expect("send the measured message");
    let (_owner, after) = owner.rows_at_restart(2_500);
    after
        .iter()
        .map(|(name, rows)| {
            let was = before.get(name).copied().unwrap_or(0);
            (name.clone(), i128::from(*rows) - i128::from(was))
        })
        .filter(|(_, added)| *added != 0)
        .collect()
}

#[test]
fn space_message_writes_no_mailbox_row_and_seals_nothing_per_member() {
    let small = rows_one_message_adds(1);
    let large = rows_one_message_adds(5);
    assert!(!small.is_empty(), "the message is stored");
    assert_eq!(small, large, "one message costs the same in a larger Space");
    for name in large.keys() {
        assert!(
            !name.contains("mailbox") && !name.starts_with("outbox"),
            "a Space message wrote to {name}"
        );
    }
}
