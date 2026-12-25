//! A direct message's file that no device could serve waits and is fetched again by the shared
//! retry runtime, over real endpoints: a friend S sent R files, and R's first try of each failed.

use std::sync::atomic::{AtomicU8, Ordering};

use hub_core::{
    direct_message::DirectMessageAttachment, dm_history::DmHistoryDelete, wire::ActivityDirection,
};
use hub_net::BlobFetchInterruption;

use super::{
    new_device::{deliver, pair_new_device},
    *,
};
use crate::{
    AccountAttachmentFetcher, DmAutomaticDownload, ScopedAttachmentWait,
    dm_attachment_retries::{
        friend_connected, interrupted, own_device_connected, own_network_changed, waits_for_holder,
    },
    scoped_room::{AttachmentRetryRuntime, ScopedRoomSessionClient},
};

const THIRD_WORDS: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";

/// Longer than any step here takes; a hang guard only.
const GUARD: Duration = Duration::from_secs(30);
/// Under the first backoff of a file whose holder was out of reach (15 s): what is fetched or
/// ended within it was woken, not merely due.
const BEFORE_BACKOFF: Duration = Duration::from_secs(10);

struct Fixture {
    sending: Device,
    peer: Device,
    delivery: DeliveryId,
    files: Vec<(DirectMessageAttachment, Vec<u8>)>,
    fetcher: AccountAttachmentFetcher,
    runtime: AttachmentRetryRuntime,
}

/// Stages `contents` on `from` for `to`.
async fn stage(from: &Device, to: &Device, contents: &[Vec<u8>]) -> Vec<DirectMessageAttachment> {
    let files = contents
        .iter()
        .enumerate()
        .map(|(index, bytes)| {
            let source_path = from.dir.path().join(format!("photo-{index}.png"));
            std::fs::write(&source_path, bytes).unwrap();
            DirectMessageOutgoingAttachment {
                source_path,
                file_name: ContentFileName::new(format!("photo-{index}.png")).unwrap(),
                media_type: ContentType::new("image/png".to_owned()).unwrap(),
            }
        })
        .collect();
    stage_direct_message_attachments(
        &from.app,
        &from.blobs,
        &from.device,
        from.account,
        to.account,
        files,
        now_ms(),
        None,
    )
    .await
    .unwrap()
}

fn send(from: &Device, to: &Device, attachments: Vec<DirectMessageAttachment>) -> DeliveryId {
    let draft = from
        .app
        .message_history()
        .direct_message_with_attachments(from.account, to.account, "photos", None, attachments)
        .unwrap();
    deliver(from, to, draft.content_type, &draft.payload)
}

impl Fixture {
    async fn new(files: usize) -> Self {
        let sending = account(SENDER_WORDS, &[0x71]).await.pop().unwrap();
        let peer = account(PEER_WORDS, &[0x73]).await.pop().unwrap();
        befriend(&peer, &[&sending]);
        let contents: Vec<Vec<u8>> = (0..files)
            .map(|file| {
                (0..60_000_usize)
                    .map(|i| ((i + file) % 239) as u8)
                    .collect()
            })
            .collect();
        let attachments = stage(&sending, &peer, &contents).await;
        let delivery = send(&sending, &peer, attachments.clone());
        let guards = Arc::new(ScopedAttachmentFetchGuards::default());
        let fetcher = AccountAttachmentFetcher::new(
            Arc::clone(&peer.app),
            peer.endpoint.clone(),
            Some(peer.blobs.clone()),
            ScopedRoomSessionClient::disconnected(&peer.app),
            Arc::clone(&guards),
            Arc::clone(&peer.device),
            peer.account,
        );
        let runtime = AttachmentRetryRuntime::spawn(
            Arc::clone(peer.app.scoped_room_runtime.attachment_retries()),
            Arc::new(fetcher.clone()),
            Arc::clone(&guards.foreground),
            Arc::clone(peer.app.background_transfers()),
        );
        Self {
            sending,
            peer,
            delivery,
            files: attachments.into_iter().zip(contents).collect(),
            fetcher,
            runtime,
        }
    }

    /// `file` waits after a first try, `purpose`, that found its holder out of reach.
    async fn out_of_reach(&self, file: usize, purpose: AttachmentFetchPurpose) {
        let attachment = &self.files[file].0;
        assert!(
            self.fetcher
                .wait_for_direct_message_holder(
                    self.sending.account,
                    self.delivery,
                    attachment.content_id,
                    &AttachmentFetchIntent {
                        purpose,
                        ..intent(attachment)
                    },
                    &DirectMessageAttachmentFetchError::ProviderUnreachable,
                )
                .await
        );
    }

    /// How the conversation shows `file`'s wait, and whether the file is here.
    fn shown(&self, file: usize) -> (Option<ScopedAttachmentWait>, bool) {
        let page = self
            .peer
            .app
            .message_history()
            .page(
                &self.peer.device,
                self.peer.account,
                self.sending.account,
                None,
                50,
            )
            .unwrap();
        let content_id = self.files[file].0.content_id;
        page.messages
            .iter()
            .flat_map(|message| &message.attachments)
            .find(|attachment| attachment.content_id == content_id)
            .map(|attachment| (attachment.wait, attachment.available))
            .expect("the message stands")
    }

    fn waits(&self, file: usize) -> bool {
        self.peer
            .app
            .dm_attachment_wait(self.files[file].0.content_id)
            .is_some()
    }

    fn is_here(&self, file: usize) -> bool {
        direct_message_attachment_is_local(&self.peer.app, &self.files[file].0)
    }

    /// The sender's device answers R directly, after a silence.
    fn sender_connects(&self) {
        self.peer.app.note_direct_contact(
            self.peer.account,
            self.sending.account,
            (
                self.sending.device.device_id(),
                self.sending.device.generation(),
            ),
            now_ms(),
        );
    }

    async fn shutdown(self, server: Option<Server>) {
        self.runtime.shutdown().await.unwrap();
        if let Some(server) = server {
            server.shutdown().await;
        }
        for device in [&self.sending, &self.peer] {
            device.endpoint.close().await;
            device.blobs.shutdown().await.unwrap();
        }
    }
}

async fn until(within: Duration, what: &str, condition: impl Fn() -> bool) {
    tokio::time::timeout(within, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} within {within:?}"));
}

/// The owner's case: the sender's device was reached but would not serve, because its own view
/// was being rebuilt -- another friend of the sender had just added a device. The file came only
/// when the chat was opened again and clicked; now it waits and comes by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_first_try_is_fetched_again_without_a_click() {
    let fixture = Fixture::new(1).await;
    let third = account(THIRD_WORDS, &[0x75]).await.pop().unwrap();
    befriend(&third, &[&fixture.sending]);
    let server = serve(&fixture.sending);
    pair_new_device(&third, THIRD_WORDS, 0x76);
    fixture
        .sending
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            fixture.sending.account,
            third.account,
            third.authority().operations(),
        )
        .unwrap();
    let (attachment, bytes) = fixture.files[0].clone();
    let manual = intent(&attachment);
    let error = fixture
        .fetcher
        .fetch_direct_message_attachment(
            fixture.sending.account,
            fixture.delivery,
            attachment.content_id,
            &manual,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            DirectMessageAttachmentFetchError::Transfer(BlobStoreError::SpaceBlobFetchInterrupted(
                BlobFetchInterruption::Busy
            ))
        ),
        "a momentary refusal asks to try again: {error:?}"
    );
    assert!(waits_for_holder(&error) && interrupted(&error));
    assert_eq!(fixture.shown(0), (None, false));
    assert!(
        fixture
            .fetcher
            .wait_for_direct_message_holder(
                fixture.sending.account,
                fixture.delivery,
                attachment.content_id,
                &manual,
                &error,
            )
            .await
    );
    assert_eq!(
        fixture.shown(0),
        (
            Some(ScopedAttachmentWait {
                received_bytes: 0,
                retrying: false
            }),
            false
        )
    );

    fixture
        .sending
        .app
        .rebuild_account_view(fixture.sending.account)
        .unwrap();
    until(GUARD, "the file comes by itself", || fixture.is_here(0)).await;
    until(GUARD, "its wait ends", || !fixture.waits(0)).await;
    assert_eq!(fixture.shown(0), (None, true));
    assert_eq!(
        exported(
            &fixture.peer,
            fixture.sending.account,
            fixture.delivery,
            &attachment
        )
        .await,
        bytes
    );
    third.endpoint.close().await;
    third.blobs.shutdown().await.unwrap();
    fixture.shutdown(Some(server)).await;
}

/// A holder that ended the friendship on its side serves nothing: the asker is told "no", not "try
/// again", and asks again on the slow schedule only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_holder_that_is_no_friend_any_more_gives_nothing() {
    let fixture = Fixture::new(1).await;
    let server = serve(&fixture.sending);
    fixture
        .sending
        .app
        .friend_authoring()
        .end_friendship(
            Arc::clone(&fixture.sending.device),
            fixture.sending.authority(),
            &fixture.sending.card(),
            fixture.peer.account,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let attachment = &fixture.files[0].0;
    let error = fixture
        .fetcher
        .fetch_direct_message_attachment(
            fixture.sending.account,
            fixture.delivery,
            attachment.content_id,
            &intent(attachment),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            DirectMessageAttachmentFetchError::Transfer(BlobStoreError::SpaceBlobFetchInterrupted(
                BlobFetchInterruption::Refused
            ))
        ),
        "{error:?}"
    );
    assert!(waits_for_holder(&error) && !interrupted(&error));
    assert_eq!(
        fixture
            .peer
            .blobs
            .space_blob_local_bytes(attachment.ciphertext_blob_hash)
            .await
            .unwrap(),
        0
    );
    fixture.shutdown(Some(server)).await;
}

/// A device of the sender answering this one wakes the file long before its backoff ends, and
/// somebody else's does not; so do an own device coming back and this device's network changing.
/// A fetch the person asks for ends the wait as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sender_coming_back_wakes_its_file_and_a_click_ends_a_wait() {
    let fixture = Fixture::new(2).await;
    fixture
        .out_of_reach(0, AttachmentFetchPurpose::Manual)
        .await;
    let server = serve(&fixture.sending);
    let woken = || {
        fixture
            .peer
            .app
            .scoped_rooms()
            .attachment_retry_stats()
            .woken_early
    };
    friend_connected(&fixture.peer.app, AccountId::from_bytes([9; 32]));
    assert_eq!(woken(), 0);
    fixture.sender_connects();
    assert_eq!(woken(), 1);
    until(BEFORE_BACKOFF, "the file comes", || fixture.is_here(0)).await;

    fixture
        .out_of_reach(1, AttachmentFetchPurpose::Automatic)
        .await;
    // Automatic, and the host has not allowed any: each wake tries it, and it goes on waiting.
    let attempts = || {
        fixture
            .peer
            .app
            .scoped_rooms()
            .attachment_retry_stats()
            .attempts
    };
    let idle = || fixture.shown(1).0.is_some_and(|wait| !wait.retrying);
    for (wakes, wake) in [own_device_connected, own_network_changed]
        .into_iter()
        .enumerate()
    {
        let tried = attempts();
        wake(&fixture.peer.app);
        assert_eq!(woken(), 2 + wakes as u64);
        until(BEFORE_BACKOFF, "it is tried", || {
            attempts() > tried && idle()
        })
        .await;
    }
    let (attachment, _) = &fixture.files[1];
    fixture
        .fetcher
        .fetch_direct_message_attachment(
            fixture.sending.account,
            fixture.delivery,
            attachment.content_id,
            &intent(attachment),
        )
        .await
        .expect("a click tries at once, although the file waits");
    assert!(fixture.is_here(1) && !fixture.waits(1));
    fixture.shutdown(Some(server)).await;
}

/// Cancel ends the wait of the file it names and no other's, and nothing brings it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_wait_stays_ended() {
    let fixture = Fixture::new(1).await;
    fixture
        .out_of_reach(0, AttachmentFetchPurpose::Automatic)
        .await;
    let content_id = fixture.files[0].0.content_id;
    let app = &fixture.peer.app;
    let sender = fixture.sending.account;
    assert!(!app.cancel_direct_message_attachment_wait(
        sender,
        DeliveryId::from_bytes([7; DeliveryId::BYTE_LEN]),
        content_id
    ));
    assert!(!app.cancel_direct_message_attachment_wait(
        AccountId::from_bytes([9; 32]),
        fixture.delivery,
        content_id
    ));
    assert!(fixture.waits(0));
    assert!(app.cancel_direct_message_attachment_wait(sender, fixture.delivery, content_id));
    assert_eq!(fixture.shown(0), (None, false));
    let server = serve(&fixture.sending);
    app.set_dm_automatic_download_rule(|_| DmAutomaticDownload::Allowed);
    fixture.sender_connects();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!fixture.is_here(0));
    fixture.shutdown(Some(server)).await;
}

/// Deleting the message, blocking the sender and ending the friendship each end the wait before
/// any byte is fetched, although the sender's device would serve the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_message_a_block_and_an_unfriending_end_the_wait() {
    #[derive(Debug)]
    enum End {
        Delete,
        Block,
        Unfriend,
    }
    for end in [End::Delete, End::Block, End::Unfriend] {
        let fixture = Fixture::new(1).await;
        let server = serve(&fixture.sending);
        fixture
            .out_of_reach(0, AttachmentFetchPurpose::Manual)
            .await;
        let (app, peer, sender) = (&fixture.peer.app, &fixture.peer, fixture.sending.account);
        match end {
            End::Delete => {
                assert!(
                    app.store()
                        .message_archive()
                        .admit_copied_delete(
                            peer.account,
                            sender,
                            &DmHistoryDelete {
                                target: fixture.delivery,
                                direction: ActivityDirection::RECEIVED,
                                deleted_at_ms: now_ms(),
                                ext: Default::default(),
                            },
                            now_ms(),
                        )
                        .unwrap()
                );
                fixture.sender_connects();
            }
            End::Block => {
                app.friend_private_decisions()
                    .block(&peer.device, sender, now_ms())
                    .unwrap();
            }
            End::Unfriend => {
                app.friend_authoring()
                    .end_friendship(
                        Arc::clone(&peer.device),
                        peer.authority(),
                        &peer.card(),
                        sender,
                        now_ms(),
                        &mut OsEntropy,
                    )
                    .unwrap();
            }
        }
        if !matches!(end, End::Delete) {
            // As the host's block and unfriend commands announce it.
            app.notify_account_state_changed(peer.account);
        }
        until(BEFORE_BACKOFF, &format!("{end:?} ends the wait"), || {
            !fixture.waits(0)
        })
        .await;
        assert!(!fixture.is_here(0));
        assert_eq!(app.scoped_rooms().attachment_retry_stats().failed, 1);
        fixture.shutdown(Some(server)).await;
    }
}

/// An automatic retry fetches only what a first automatic try would: nothing before the host
/// said what the reader allows, nothing while it says "not now", nothing once the photo choice
/// says no or the sender's daily budget is used up. The sender's device would serve every file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_automatic_retry_keeps_to_the_photo_choice_and_the_budget() {
    let fixture = Fixture::new(3).await;
    let server = serve(&fixture.sending);
    let app = Arc::clone(&fixture.peer.app);
    let retried = |attempts: u64| {
        let app = Arc::clone(&app);
        move || app.scoped_rooms().attachment_retry_stats().attempts >= attempts
    };
    let idle = |file: usize| fixture.shown(file).0.is_some_and(|wait| !wait.retrying);

    // The host has not said anything yet, then says "not now".
    fixture
        .out_of_reach(0, AttachmentFetchPurpose::Automatic)
        .await;
    fixture.sender_connects();
    until(GUARD, "it is tried", retried(1)).await;
    until(GUARD, "it goes on waiting", || idle(0)).await;
    let choice = Arc::new(AtomicU8::new(0));
    app.set_dm_automatic_download_rule({
        let choice = Arc::clone(&choice);
        move |_| match choice.load(Ordering::Acquire) {
            0 => DmAutomaticDownload::NotNow,
            1 => DmAutomaticDownload::Allowed,
            _ => DmAutomaticDownload::Never,
        }
    });
    until(GUARD, "it is tried again", retried(2)).await;
    until(GUARD, "it goes on waiting", || idle(0)).await;
    assert!(!fixture.is_here(0));

    choice.store(1, Ordering::Release);
    app.dm_automatic_download_rule_changed();
    until(BEFORE_BACKOFF, "it comes once allowed", || {
        fixture.is_here(0)
    })
    .await;

    // Photos are turned off while the second one waits.
    fixture
        .out_of_reach(1, AttachmentFetchPurpose::Automatic)
        .await;
    choice.store(2, Ordering::Release);
    app.dm_automatic_download_rule_changed();
    until(BEFORE_BACKOFF, "the wait ends", || !fixture.waits(1)).await;
    assert!(!fixture.is_here(1));

    // The sender declares more than a day's automatic downloads while the third one waits.
    choice.store(1, Ordering::Release);
    fixture
        .out_of_reach(2, AttachmentFetchPurpose::Automatic)
        .await;
    let mut large = fixture.files[0].0.clone();
    large.content_id = ContentId::from_bytes([0x5c; 32]);
    large.plaintext_bytes = hub_store::MAX_AUTOMATIC_DM_DOWNLOAD_BYTES;
    large.ciphertext_bytes = hub_core::content::ContentContainerHeader::new(
        large.content_id,
        [0; 16],
        large.plaintext_bytes,
    )
    .unwrap()
    .ciphertext_bytes()
    .unwrap();
    send(&fixture.sending, &fixture.peer, vec![large]);
    app.dm_automatic_download_rule_changed();
    until(BEFORE_BACKOFF, "the wait ends", || !fixture.waits(2)).await;
    assert!(!fixture.is_here(2));
    fixture.shutdown(Some(server)).await;
}
