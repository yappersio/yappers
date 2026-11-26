//! Supervisor-owned metadata work. Events and startup resume durable pages;
//! no endpoint, signing key, polling timer, or plaintext is owned here.
use crate::{HubApp, StateInvalidation, StateInvalidationScope};
use hub_core::ids::AccountId;
use hub_store::Store;
use std::sync::{Arc, Weak};
use tokio::{
    sync::{broadcast, watch},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub(crate) struct AccountPendingCleanupRuntime {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    #[cfg(test)]
    progress: watch::Receiver<(bool, usize, usize)>,
}
impl AccountPendingCleanupRuntime {
    pub(crate) fn spawn(app: &Arc<HubApp>, account: AccountId) -> Self {
        // Subscribe before the startup pass so a commit during that pass is
        // coalesced into another discovery pass, including keys behind its cursor.
        let notices = app.subscribe_state_invalidations();
        let store = Arc::downgrade(&app.store);
        let cancel = CancellationToken::new();
        let stopped = cancel.clone();
        let (progress_tx, progress) = watch::channel((true, 0, 0));
        let task = tokio::spawn(run(
            store,
            Arc::downgrade(app),
            account,
            notices,
            stopped,
            progress_tx,
        ));
        #[cfg(not(test))]
        let _ = progress;
        Self {
            cancel,
            task: Some(task),
            #[cfg(test)]
            progress,
        }
    }
    pub(crate) async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for AccountPendingCleanupRuntime {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
async fn run(
    store: Weak<Store>,
    owner: Weak<HubApp>,
    account: AccountId,
    mut notices: broadcast::Receiver<StateInvalidation>,
    cancel: CancellationToken,
    progress_tx: watch::Sender<(bool, usize, usize)>,
) {
    let mut working = true;
    // The startup safety-net scan: every pending row gets a cleanup job if it has none.
    let mut rescan = true;
    let mut removed = 0;
    let mut scanned = 0;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        if working {
            let Some(store) = store.upgrade() else {
                break;
            };
            let request = rescan;
            rescan = false;
            // Exactly one owned blocking job is in flight. Cancellation never
            // drops this await: shutdown joins the atomic page before returning.
            let job = tokio::task::spawn_blocking(move || {
                if request {
                    store.message_archive().request_pending_cleanup(account)?;
                }
                let mut progress = store.message_archive().progress_pending_cleanup(account)?;
                let (removed, more) = store.message_archive().reclaim_cleared_batch(account)?;
                progress.removed_sources += removed;
                progress.scanned_sources += removed;
                progress.more |= more;
                Ok::<_, hub_store::MessageArchiveStoreError>((progress, removed > 0 && !more))
            });
            match job.await {
                Ok(Ok((progress, finished_clear))) => {
                    if finished_clear && let Some(app) = owner.upgrade() {
                        app.request_dm_pin_cleanup();
                    }
                    working = progress.more;
                    removed += progress.removed_sources;
                    scanned += progress.scanned_sources;
                    progress_tx.send_replace((working, removed, scanned));
                    if progress.degraded {
                        tracing::warn!(
                            "pending metadata cleanup: malformed original pair preserved"
                        );
                    }
                }
                Ok(Err(error)) => {
                    tracing::warn!(?error, "pending metadata cleanup: originals preserved");
                    working = false;
                }
                Err(error) => {
                    tracing::warn!(?error, "pending metadata cleanup: owned job stopped");
                    working = false;
                }
            }
            tokio::task::yield_now().await;
            continue;
        }
        let notice = tokio::select! {
            biased;
            _=cancel.cancelled()=>break,
            notice=notices.recv()=>notice,
        };
        match notice {
            Ok(notice)
                if notice.account_id == account
                    && notice.scopes.as_slice().iter().any(|scope| {
                        matches!(
                            scope,
                            StateInvalidationScope::DmHistory
                                | StateInvalidationScope::Conversation { .. }
                        )
                    }) =>
            {
                working = true;
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                working = true;
            }
            Err(broadcast::error::RecvError::Closed) => break,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        dm_history::DmHistoryDelete,
        ids::{DeliveryId, DeviceId, PacketId},
    };
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, LocalMessageDirection};
    use hub_store::CopiedArchiveMessage;
    use tokio::time::{Duration, timeout};
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
    #[tokio::test]
    async fn event_wakes_bounded_metadata_work_and_shutdown_joins_without_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let foreign = AccountId::from_bytes([3; 32]);
        let target = hub_store::dm_id_fixtures::bound_id(account, 77);
        let device = DeviceKeyBundle::generate(1, &mut Entropy(51)).unwrap();
        app.store()
            .message_archive()
            .admit_copied_edit(
                &device,
                account,
                foreign,
                &hub_core::dm_history::DmHistoryEdit {
                    target: DeliveryId::from_bytes([66; 16]),
                    edit_delivery_id: DeliveryId::from_bytes([8; 16]),
                    edit_packet_id: PacketId::from_bytes([8; 32]),
                    edited_at_ms: 100,
                    text: hub_core::direct_message::DirectMessageText::new("unrelated".to_owned())
                        .unwrap(),
                    ext: hub_core::dm_history::DmHistoryEditExt {
                        direction: Some(hub_core::wire::ActivityDirection::SENT),
                        ..Default::default()
                    },
                },
                1000,
                &mut Entropy(61),
            )
            .unwrap();
        let worker = AccountPendingCleanupRuntime::spawn(&app, account);
        let mut progress = worker.progress.clone();
        // Let the initial empty pass finish. Only the later commit's event can
        // account for cleanup below, and no mailbox or network endpoint is bound.
        timeout(Duration::from_secs(10), async {
            loop {
                if !progress.borrow_and_update().0 {
                    break;
                }
                progress.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        let startup_scanned = progress.borrow().2;
        assert_eq!(startup_scanned, 1);
        app.store()
            .message_archive()
            .admit_copied_edit(
                &device,
                account,
                foreign,
                &hub_core::dm_history::DmHistoryEdit {
                    target,
                    edit_delivery_id: DeliveryId::from_bytes([9; 16]),
                    edit_packet_id: PacketId::from_bytes([9; 32]),
                    edited_at_ms: 100,
                    text: hub_core::direct_message::DirectMessageText::new("foreign".to_owned())
                        .unwrap(),
                    ext: hub_core::dm_history::DmHistoryEditExt {
                        direction: Some(hub_core::wire::ActivityDirection::SENT),
                        ..Default::default()
                    },
                },
                1000,
                &mut Entropy(62),
            )
            .unwrap();
        app.store()
            .message_archive()
            .admit_copied(
                &device,
                account,
                CopiedArchiveMessage {
                    sibling_device_id: DeviceId::from_bytes([92; 32]),
                    sibling_device_generation: 1,
                    peer_account_id: peer,
                    direction: LocalMessageDirection::Outgoing,
                    delivery_id: target,
                    packet_id: PacketId::from_bytes([77; 32]),
                    created_at_ms: 1000,
                    content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &hub_store::dm_id_fixtures::salted(
                        target,
                        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                        &hub_core::direct_message::DirectMessage::encode_text(
                            "valid",
                            None,
                            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                        )
                        .unwrap(),
                    ),
                },
                2000,
                &mut Entropy(72),
            )
            .unwrap();
        app.notify_dm_history_changed(account);
        timeout(Duration::from_secs(10), async {
            loop {
                if progress.borrow_and_update().1 == 1 {
                    break;
                }
                progress.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(progress.borrow().2, startup_scanned);
        progress.borrow_and_update();
        app.notify_dm_history_changed(account);
        timeout(Duration::from_secs(10), progress.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            progress.borrow().2,
            startup_scanned,
            "ordinary wake must not restart the completed startup scan"
        );
        worker.shutdown().await;
        assert!(
            app.store()
                .message_archive()
                .message(account, target)
                .unwrap()
                .is_some()
        );
        let late = DmHistoryDelete {
            target,
            direction: hub_core::wire::ActivityDirection::SENT,
            deleted_at_ms: 3000,
            ext: Default::default(),
        };
        assert!(
            app.store()
                .message_archive()
                .admit_copied_delete(account, peer, &late, 3000)
                .unwrap()
        );
    }
}

#[cfg(test)]
#[path = "account_pending_cleanup_runtime_clear_tests.rs"]
mod clear_tests;
