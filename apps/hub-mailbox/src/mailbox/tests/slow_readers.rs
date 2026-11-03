//! Unread tiny replies cannot hold operation counters globally or on a victim allocation.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::fixture::*;
use hub_core::{
    ids::IrohEndpointId,
    mailbox::{
        grants::AuthorityReadGrant,
        inbox::{Ack, AckDisposition, AckEntry, Pending},
        records::{RecordHead, RecordKind},
        work::WorkPurpose,
    },
};
use hub_net::{
    MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener, ScopedRecvStream,
    protocols::mailbox::{MailboxHandler, SessionBinding, framing},
};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct SlowReaders {
    network: MemoryNetwork,
    endpoint: [u8; 32],
    server: tokio::task::JoinHandle<()>,
}
impl SlowReaders {
    fn new(f: &Fixture) -> Self {
        let network = MemoryNetwork::with_stream_window(1);
        let endpoint = f
            .service
            .shared
            .store()
            .unwrap()
            .config()
            .endpoint_key
            .into_bytes();
        let listener = network.listen(IrohEndpointId::from_bytes(endpoint), hub_core::ALPN_MAILBOX);
        let handler = MailboxHandler::new(Arc::clone(&f.service));
        let server = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    incoming = listener.accept() => match incoming {
                        Ok(link) => { let handler = handler.clone(); connections.spawn(async move {
                            let _ = handler.accept_link(endpoint, link).await;
                        }); },
                        Err(_) => break,
                    },
                    _ = connections.join_next(), if !connections.is_empty() => {},
                }
            }
        });
        Self {
            network,
            endpoint,
            server,
        }
    }
    async fn hold<T: CanonicalBody>(
        &self,
        seed: u8,
        id: u8,
        kind: FrameKind,
        body: impl FnOnce(&SessionBinding) -> T,
    ) -> (Arc<dyn ScopedLink>, ScopedRecvStream) {
        let local = *iroh::SecretKey::from_bytes(&[seed; 32]).public().as_bytes();
        let link = self
            .network
            .dialer(IrohEndpointId::from_bytes(local))
            .dial(
                hub_net::IrohEndpointAddr::new(
                    iroh::EndpointId::from_bytes(&self.endpoint).unwrap(),
                ),
                hub_core::ALPN_MAILBOX,
            )
            .await
            .unwrap();
        let binding = SessionBinding::for_client(local, link.as_ref()).unwrap();
        let (mut send, mut recv) = link.open_bi().await.unwrap();
        framing::write_frame(
            &mut send,
            &MailboxFrame {
                kind,
                request_id: [id; 16],
                payload: BoundedBytes::new(encode_canonical_body(&body(&binding)).unwrap())
                    .unwrap(),
                ext: Default::default(),
            },
        )
        .await
        .unwrap();
        send.shutdown().await.unwrap();
        // Receiving one byte proves execution has ended and response writing has begun.
        // The remaining reply exceeds the one-byte transport window and stays blocked.
        recv.read_exact(&mut [0; 1]).await.unwrap();
        (link, recv)
    }
    async fn close(self) {
        self.server.abort();
        let _ = self.server.await;
    }
}
fn pending() -> Pending {
    Pending {
        after_seq: 0,
        limit: 64,
        ext: Default::default(),
    }
}

#[tokio::test]
async fn thirty_two_unread_one_byte_connections_leave_fresh_pending_put_and_ack_progressing() {
    let f = Fixture::new(42).await;
    let slow = SlowReaders::new(&f);
    let mut held = Vec::new();
    for seed in 110..142 {
        held.push(
            slow.hold(seed, seed, FrameKind::PENDING, |_| pending())
                .await,
        );
    }
    let fresh = connect(&f.network, slow.endpoint, 160).await;
    f.authenticate(&fresh, 0, 160).await;
    let _: PendingReply = call(&fresh, FrameKind::PENDING, 161, &pending()).await;
    let mut put = f.put(162);
    put.signature = f
        .writer
        .sign_command(
            fresh.binding().exporter(),
            &[162; 16],
            FrameKind::PUT.code(),
            &put.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let reply: PutReply = call(&fresh, FrameKind::PUT, 162, &put).await;
    assert_eq!(reply.state, PutState::COMMITTED);
    let _: AckReply = call(
        &fresh,
        FrameKind::ACK,
        163,
        &Ack {
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&AckEntry {
                    copy_id: CopyId::from_bytes([162; 32]),
                    disposition: AckDisposition::STORED,
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap(),
            ext: Default::default(),
        },
    )
    .await;
    let pending: PendingReply = call(&fresh, FrameKind::PENDING, 164, &pending()).await;
    assert!(pending.items.is_empty());
    drop(held);
    slow.close().await;
    f.close().await;
}

#[tokio::test]
async fn unread_signup_challenge_and_valid_contact_record_get_do_not_pin_victim_allocation() {
    let f = Fixture::new(43).await;
    let read = MailboxSigningKey::from_seed([173; 32].into());
    let grant_id =
        hub_crypto::mailbox::authority_read_id(f.roster.allocation, read.public_key()).unwrap();
    let grant = AuthorityReadGrant {
        id: grant_id,
        read_key: read.public_key().into_bytes(),
        revision: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    let _: GrantBatchReply = call(
        &f.session,
        FrameKind::GRANT_BATCH,
        170,
        &GrantBatch {
            grants: BoundedVec::new(vec![
                CanonicalBytes::from_value(&GrantUpdate {
                    kind: GrantKind::AUTHORITY_READ,
                    id: grant_id,
                    payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
                    ext: AllocationBindingExtensions::new(read.public_key().into_bytes()),
                })
                .unwrap(),
            ])
            .unwrap(),
            ext: Default::default(),
        },
    )
    .await;
    let page = vec![7; 49];
    let head = f.keys[0]
        .sign_record_head(
            f.roster.store_id,
            f.roster.allocation,
            RecordHead {
                kind: RecordKind::ACCOUNT_AUTHORITY,
                revision: 1,
                record_id: [8; 32],
                page_count: 1,
                total_bytes: 49,
                digest: hub_crypto::mailbox::record_digest([page.as_slice()]).unwrap(),
                plaintext_hash: [9; 32],
                publisher_slot: f.slots[0],
                expected_current: None,
                signature: zero(),
                ext: Default::default(),
            },
        )
        .unwrap();
    let _: RecordPutReply = call(
        &f.session,
        FrameKind::RECORD_PUT,
        171,
        &RecordPut {
            head: CanonicalBytes::from_value(&head).unwrap(),
            page_index: 0,
            page: BoundedBytes::new(page.clone()).unwrap(),
            retire_previous_day: 0,
            ext: Default::default(),
        },
    )
    .await;
    let request = |binding: &SessionBinding, id| {
        read.sign_record_get(
            grant_id,
            RecordGet {
                kind: RecordKind::ACCOUNT_AUTHORITY,
                record_id: None,
                page_index: 0,
                read_proof: Some(
                    CanonicalBytes::from_value(&RecordReadProof {
                        grant_id,
                        signature: zero(),
                        ext: Default::default(),
                    })
                    .unwrap(),
                ),
                ext: Default::default(),
            },
            binding.exporter(),
            &[id; 16],
        )
        .unwrap()
    };
    // Establish that this contact proof really retrieves the victim's current record.
    let contact = connect(
        &f.network,
        f.service
            .shared
            .store()
            .unwrap()
            .config()
            .endpoint_key
            .into_bytes(),
        174,
    )
    .await;
    let reply: RecordGetReply = call(
        &contact,
        FrameKind::RECORD_GET,
        172,
        &request(contact.binding(), 172),
    )
    .await;
    assert_eq!(reply.page.as_slice(), page);
    let slow = SlowReaders::new(&f);
    let signup = slow
        .hold(175, 175, FrameKind::WORK_CHALLENGE, |_| WorkChallenge {
            purpose: WorkPurpose::SIGNUP,
            entry_id: [0; 16],
            subject: f.roster.allocation.into_bytes(),
            body_hash: [17; 32],
            ext: Default::default(),
        })
        .await;
    let record = slow
        .hold(176, 176, FrameKind::RECORD_GET, |binding| {
            request(binding, 176)
        })
        .await;
    let _: PendingReply = call(&f.session, FrameKind::PENDING, 177, &pending()).await;
    drop((signup, record));
    slow.close().await;
    f.close().await;
}
