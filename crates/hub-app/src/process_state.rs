//! The process-wide state an account switch must not carry into the next
//! account. Everything here is keyed by an account, an endpoint, a mailbox or
//! a file path, so it belongs to the runtime that just ended.
//!
//! Caches are cleared; registries that hold live work are only counted. A
//! non-zero count means a task or a guard of the old account is still alive:
//! the switch reports it rather than pretending the process is clean.

use std::sync::Arc;

use crate::HubApp;

/// The process-wide users a swap found still alive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessStateUsers {
    /// Refresh guards of peers still answering.
    pub manifest_peers: usize,
    /// Refresh guards of accounts still refreshing.
    pub manifest_accounts: usize,
    /// Profile-photo owner locks still held.
    pub profile_locks: usize,
    /// Process DHT nodes still installed; one socket and node id must not
    /// carry account A's address and identity into account B.
    pub dht_nodes: usize,
    /// Protocol bind test hooks not yet run (tests only).
    pub protocol_hooks: usize,
}

impl ProcessStateUsers {
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.manifest_peers == 0
            && self.manifest_accounts == 0
            && self.profile_locks == 0
            && self.dht_nodes == 0
            && self.protocol_hooks == 0
    }
}

/// A swap found process-wide work of the old account still alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("process state still holds {users:?}: the old account did not finish every task")]
pub struct ProcessStateBusy {
    pub users: ProcessStateUsers,
}

/// Clears every process-wide cache and drops every cached secret this crate
/// owns, then reports any account-keyed registry of `old` that still has a
/// live user. `None` means no old runtime is left to count (a retry whose
/// earlier drain finished): only the caches are cleared.
///
/// The caller runs this at step 6 of a swap, after the old runtime's tasks
/// have been aborted and joined. Another account's live guard -- a light
/// runtime of an inactive slot -- is not the old account's work and must not
/// fail the swap. The clean-image cache is cleared; the mailbox
/// request-anchor cache and the macOS/iOS DEK cache are dropped and
/// zeroized. Warning rate limits and removal-bypass windows are forgotten, and
/// so are the loaded relationship documents and their decoded records (M19).
pub async fn forget_process_state(old: Option<&Arc<HubApp>>) -> Result<(), ProcessStateBusy> {
    crate::clean_image_cache().clear();
    hub_store::mailbox::requests::forget_anchor_cache();
    hub_crypto::purge_system_dek_cache().await;
    hub_net::forget_room_gossip_state();
    crate::account_sync::forget_process_state();
    crate::account_sync_runtime::forget_warn_state();
    crate::relationship_freeze_evidence::forget_process_state();
    hub_viewbase::forget_loaded_relationship_documents();
    hub_viewbase::forget_verified_relationship_signatures();
    crate::account_view_publication::forget_decoded_relationship_records();

    let manifest = crate::manifest_refresh::manifest_refresh_process_state(old);
    let users = ProcessStateUsers {
        manifest_peers: manifest.peers,
        manifest_accounts: manifest.accounts,
        profile_locks: crate::profile_photo::process_state_locks(old.map(Arc::as_ref)),
        dht_nodes: usize::from(hub_net::dht::installed().is_some()),
        #[cfg(test)]
        protocol_hooks: crate::account_protocol_server::process_state_hooks(),
        #[cfg(not(test))]
        protocol_hooks: 0,
    };
    if users.is_empty() {
        Ok(())
    } else {
        Err(ProcessStateBusy { users })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_core::ids::AccountId;

    use super::*;
    use crate::{CleanImage, clean_image_cache};

    /// The cache is process-wide, so the test checks its own key: another
    /// test may hold or clear other entries at any moment.
    #[tokio::test]
    async fn forgetting_the_process_state_clears_the_clean_image_cache() {
        let cache = clean_image_cache();
        let key = [7; 32];
        cache.insert(
            key,
            Ok(Arc::new(CleanImage {
                bytes: vec![1, 2, 3],
                mime_type: "image/png",
                width: 1,
                height: 1,
                first_frame_only: false,
            })),
        );

        let _ = forget_process_state(None).await;

        assert!(cache.get(&key).is_none());
    }

    #[tokio::test]
    async fn forgetting_the_process_state_forgets_contact_skip_warnings() {
        let account = AccountId::from_bytes([11; 32]);
        let _ = forget_process_state(None).await;
        assert!(crate::account_sync::contact_skip_warning_admitted(
            account,
            "process-state-test"
        ));
        assert!(!crate::account_sync::contact_skip_warning_admitted(
            account,
            "process-state-test"
        ));

        let _ = forget_process_state(None).await;

        assert!(crate::account_sync::contact_skip_warning_admitted(
            account,
            "process-state-test"
        ));
    }

    #[tokio::test]
    async fn forgetting_the_process_state_forgets_pass_failure_warnings() {
        let _ = forget_process_state(None).await;
        assert!(crate::account_sync_runtime::pass_failure_warning_admitted(
            "process-state-test"
        ));
        assert!(!crate::account_sync_runtime::pass_failure_warning_admitted(
            "process-state-test"
        ));

        let _ = forget_process_state(None).await;

        assert!(crate::account_sync_runtime::pass_failure_warning_admitted(
            "process-state-test"
        ));
    }

    #[tokio::test]
    async fn forgetting_the_process_state_forgets_removal_bypass_windows() {
        let local = AccountId::from_bytes([12; 32]);
        let peer = AccountId::from_bytes([13; 32]);
        let _ = forget_process_state(None).await;
        crate::relationship_freeze_evidence::remember_bypass(local, peer);
        assert!(crate::relationship_freeze_evidence::bypass_remembered(
            local, peer
        ));

        let _ = forget_process_state(None).await;

        assert!(!crate::relationship_freeze_evidence::bypass_remembered(
            local, peer
        ));
    }

    /// Other tests hold process-wide guards at the same time, so the counts
    /// are relative to this process's own before/after reads and no result is
    /// unwrapped.
    #[tokio::test]
    async fn a_held_profile_photo_lock_makes_the_process_state_busy() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        let owner = AccountId::from_bytes([14; 32]);

        let before_locks = match forget_process_state(Some(&app)).await {
            Ok(()) => 0,
            Err(busy) => busy.users.profile_locks,
        };

        let lock = crate::profile_photo::owner_lock(&app, owner);
        let busy = forget_process_state(Some(&app))
            .await
            .expect_err("a held profile-photo lock must make the process state busy");
        assert_eq!(busy.users.profile_locks, before_locks + 1);
        drop(lock);

        let after_locks = match forget_process_state(Some(&app)).await {
            Ok(()) => 0,
            Err(busy) => busy.users.profile_locks,
        };
        assert_eq!(after_locks, before_locks);
    }

    /// H1: a light runtime of another account holds process-wide guards while a
    /// swap runs. They belong to its app, not to the account being swapped
    /// away, so they must not make the old account's process state busy.
    #[tokio::test]
    async fn another_apps_guard_does_not_make_this_accounts_process_state_busy() {
        let directory_a = tempfile::tempdir().unwrap();
        let app_a = Arc::new(crate::HubApp::open(Some(directory_a.path())).unwrap());
        let directory_b = tempfile::tempdir().unwrap();
        let app_b = Arc::new(crate::HubApp::open(Some(directory_b.path())).unwrap());

        let light_lock = crate::profile_photo::owner_lock(&app_b, AccountId::from_bytes([15; 32]));
        let manifest_guard = crate::manifest_refresh::hold_peer_guard_for_test(
            &app_b,
            hub_core::ids::IrohEndpointId::from_bytes([16; 32]),
        );
        let result = forget_process_state(Some(&app_a)).await;
        assert!(
            result.is_ok(),
            "another app's light guard made the old account busy: {result:?}"
        );

        let busy = forget_process_state(Some(&app_b))
            .await
            .expect_err("the guard's own app must still report it");
        assert_eq!(busy.users.profile_locks, 1);
        assert_eq!(busy.users.manifest_peers, 1);
        drop(manifest_guard);
        drop(light_lock);
    }
}
