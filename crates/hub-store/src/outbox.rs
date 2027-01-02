use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeliveryId, DeviceId, GovernanceOpId, PacketId, RelationshipEventId},
    packet::PacketEnvelope,
    receipt::Receipt,
    relationship_publication::RelationshipDocumentRecord,
    wire::{PacketKind, PacketNonce, ReceiptStatus},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, LocalMessageDirection,
    VerifiedReceipt, verify_receipt_for_manifest,
};
use hub_viewbase::RelationshipLaneReduction;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const ALLOCATOR_BYTES: usize = 2 + 8;
const USAGE_BYTES: usize = 2 + 8 + 8;
const ATTEMPT_BYTES: usize = 2 + 8 + 8;
/// bound: live -- pending deliveries; given up as not delivered after 30 days, or cancelled on
/// unfriend (R4/ST-04).
const MAX_PENDING_DELIVERIES: u64 = 10_000;
/// bound: live -- pending deliveries; given up as not delivered after 30 days, or cancelled on
/// unfriend (R4/ST-04).
const MAX_PENDING_BYTES: u64 = 512 * 1024 * 1024;
/// bound: live -- finished deliveries; the oldest are dropped.
const MAX_TERMINAL_DELIVERIES: usize = 10_000;
/// bound: live -- the newest attempt rows of one delivery; older rows are deleted and retries go on.
const MAX_ATTEMPTS_PER_DELIVERY: u32 = 64;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_ATTEMPT_QUERY: usize = 50;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_DELIVERY_ID_ATTEMPTS: usize = 4;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_ENQUEUE_PREFLIGHT_ATTEMPTS: usize = 8;
/// One deliberate carrier renewal per mailbox copy lifetime must fit a message pending for
/// years; the pending-byte quota, not this count, is the storage bound.
///
/// bound: object -- revisions of one delivery; one out of revisions is given up as not delivered,
/// with Send again (R5/ST-03).
const MAX_REVISIONS_PER_DELIVERY: u32 = 64;
const PAYLOAD_SOURCE_REVISION: u32 = u32::MAX;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_PAYLOAD_SOURCE_BYTES: usize = hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES + 256;
const USAGE_KEY: &str = "pending";

#[cfg(test)]
thread_local! {
    /// Rows this thread decoded from the outbox tables that grow with history: delivery
    /// metadata, revisions, packet evidence, terminal index rows and archived receipts.
    static HISTORY_ROWS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one decoded history row for the per-operation cost tests; nothing outside tests.
fn note_history_row_read() {
    #[cfg(test)]
    HISTORY_ROWS_READ.set(HISTORY_ROWS_READ.get() + 1);
}

/// Never-brick R6 (2026-11-29): how long an owned friend removal stays pending for a peer none
/// of whose devices take it. Past it the delivery ends as expired, so a friend whose devices
/// are gone never keeps the pair from retiring. Acceptances never expire this way.
pub const OWNED_FRIEND_DECISION_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

/// When a new delivery or revision is first due: at once. Its `created_at_ms` is the author's
/// stamp, which the message clock (#37) or a conversation's newest stamp may put ahead of this
/// device's clock, while every retry time is on this device's clock. Gate 72: DMs stamped
/// 2.7 s ahead were not due for the new-work wake and waited for an idle sweep, 4 s to 5 min.
fn first_retry_at_ms(created_at_ms: u64) -> u64 {
    created_at_ms.min(hub_core::time::unix_now_ms_saturating())
}

/// The active revision of `delivery_id` while its house outbox row is still pending.
pub(crate) fn pending_revision_in_write(
    tx: &redb::WriteTransaction,
    delivery_id: DeliveryId,
) -> Result<Option<u32>, OutboxStoreError> {
    let outbox = tx.open_table(schema::OUTBOX)?;
    let Some(value) = outbox.get(delivery_id.as_bytes().as_slice())? else {
        return Ok(None);
    };
    let meta = decode_meta(value.value())?;
    Ok((meta.state == OutboxState::Pending).then_some(meta.active_revision))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SenderSelector {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxAllocation {
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub packet_seq: u64,
    pub nonce: PacketNonce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxState {
    Pending,
    Delivered,
    Cancelled,
    Expired,
    DeadLetter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxStatus {
    pub state: OutboxState,
    pub attempt_count: u32,
    pub next_retry_at_ms: u64,
    pub last_attempt_at_ms: Option<u64>,
    pub terminal_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppliedOutboxDelivery {
    pub local_account_id: AccountId,
    pub peer_account_id: AccountId,
    pub delivery_id: DeliveryId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxReceiptApplyOutcome {
    Applied {
        status: OutboxStatus,
        delivery: AppliedOutboxDelivery,
    },
    AlreadyDelivered {
        status: OutboxStatus,
    },
    /// A permitted exact old-revision signal was retained without settling newer work.
    HistoricalSignal {
        status: OutboxStatus,
    },
    /// The exact intent disabled application receipt effects; no new delivery claim is made.
    SignalDisabled {
        status: OutboxStatus,
    },
}

impl OutboxReceiptApplyOutcome {
    #[must_use]
    pub const fn status(&self) -> OutboxStatus {
        match self {
            Self::Applied { status, .. }
            | Self::AlreadyDelivered { status }
            | Self::HistoricalSignal { status }
            | Self::SignalDisabled { status } => *status,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxReceivedReceiptIdentity {
    pub delivery_revision: u32,
    pub packet_id: PacketId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxAttempt {
    pub attempt_number: u32,
    pub attempted_at_ms: u64,
    pub next_retry_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxDelivery {
    pub state: OutboxState,
    pub envelope: PacketEnvelope,
    pub attempt_count: u32,
    pub next_retry_at_ms: u64,
}

#[derive(Clone)]
struct DeliveryMeta {
    state: OutboxState,
    sender: SenderSelector,
    to_account: AccountId,
    active_revision: u32,
    created_at_ms: u64,
    /// When this device queued it, by the store's queue clock (never-brick R4).
    queued_at_ms: u64,
    /// The sender allocator's sequence at enqueue: the route's FIFO position.
    queue_seq: u64,
    attempt_count: u32,
    next_retry_at_ms: u64,
    envelope_bytes: u64,
    last_attempt_at_ms: Option<u64>,
    terminal_at_ms: Option<u64>,
    ext: hub_core::mailbox::storage_types::client_outbox::HouseOutboxMetadataExtensions,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Usage {
    count: u64,
    bytes: u64,
}

struct MessageArchiveHook<'message> {
    own_history: Option<&'message crate::mailbox::send_intent::OwnHistoryAuthor<'message>>,
    local_device: &'message DeviceKeyBundle,
    /// The DM's content type; a message-creating one fixes the delivery id (A1).
    content_type: &'message str,
    plaintext: &'message [u8],
    admitted_at_ms: u64,
    /// FE-02: the send request this DM completes, in the same write.
    completes: Option<crate::PendingSendRequest>,
    /// P-SIBLING-MAILBOX-CARRIER: the change's sibling carrier intent is noted in the same
    /// write; true while the current own manifest lists another active device.
    carry_to_siblings: bool,
    /// Polls: the definition this poll message owes, kept sealed in the same write until a
    /// definition of the message is held.
    owed_poll: Option<&'message hub_core::direct_message::DirectMessagePoll>,
}

/// Optional effects share allocation and the final outbox transaction.
/// Non-archive control packets can carry compact mailbox work without a fake history row.
struct EnqueueEffects<'message> {
    profile_publication: Option<crate::ProfileCardPublication>,
    archive: Option<MessageArchiveHook<'message>>,
    follow_up: Option<&'message crate::mailbox::send_intent::CompactSend>,
    mailbox: Option<crate::mailbox::send_intent::PacketSendOptions>,
    acceptance: Option<(
        &'message crate::mailbox::tickets::PreparedRequestAcceptance,
        &'message hub_core::relationship::SignedRelationshipEvent,
    )>,
    /// #182: the share row that commits with its packet (an approval or an ask).
    dm_history_share: Option<crate::DmHistoryShareCommit<'message>>,
    /// Hostile audit of land/c2 (B2.4): the packet is a friend re-sync answer, an automatic
    /// delivery that replaces the one pending to the same peer.
    resync_answer: bool,
    /// The owed mini app packet this enqueue queues: it is settled in the same write.
    owed_app_update: Option<&'message crate::WebxdcOwedPacket>,
}

pub struct OutboxRepository<'store> {
    store: &'store Store,
}

/// The `meta` row holding the newest queue-clock stamp any enqueue wrote.
const NEWEST_QUEUED_AT_KEY: &str = "outbox_newest_queued_at_ms";

/// Raises the newest queue stamp to `queued_at_ms`, in the enqueue's own write.
pub(crate) fn note_queued_at_in_write(
    write: &redb::WriteTransaction,
    queued_at_ms: u64,
) -> Result<(), OutboxStoreError> {
    let mut meta = write.open_table(schema::META)?;
    let newest = meta.get(NEWEST_QUEUED_AT_KEY)?.map(|value| value.value());
    if newest.is_none_or(|newest| newest < queued_at_ms) {
        meta.insert(NEWEST_QUEUED_AT_KEY, queued_at_ms)?;
    }
    Ok(())
}

/// The newest queue-clock stamp an enqueue wrote, one `meta` row read as the store opens (no
/// outbox scan): the queue clock never restarts below it
/// ([`hub_core::time::elapsed::ElapsedCounter::raise_total_to`]), so a lost clock file does not
/// reset every queued delivery's age.
pub(crate) fn newest_queued_at_ms(store: &Store) -> Result<Option<u64>, OutboxStoreError> {
    let read = store.database().begin_read()?;
    let meta = match read.open_table(schema::META) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(StoreError::from(error).into()),
    };
    Ok(meta.get(NEWEST_QUEUED_AT_KEY)?.map(|value| value.value()))
}

mod audit;
mod codec;
mod give_up;
mod mailbox;
mod metadata;
mod pending_index;
mod repository;
mod support;
mod terminal;

#[cfg(test)]
pub(crate) use audit::audit_delivery_history;
pub(crate) use audit::audit_packet_allocators;
use codec::*;
pub use give_up::{
    GiveUpCutoffs, GiveUpPage, MAX_GIVE_UP_PAGE, UNDELIVERED_AFTER_MS, UNDELIVERED_CONTROL_AFTER_MS,
};
use metadata::{decode_meta, encode_meta};
pub(crate) use pending_index::{
    APP_UPDATE_ROUTE_PENDING, app_update_has_room_in_write, audit_pending_index,
    rebuild_pending_index, retirement_blocked_in_write,
};
pub use pending_index::{PendingRouteCursor, PendingRoutePeerPage};
use pending_index::{decode_pending_index_key, pending_route_bounds, reindex_pending_in_write};
use support::*;
pub(crate) use terminal::{audit_terminal_index, rebuild_terminal_index};
use terminal::{decode_terminal_index_row, insert_terminal_index, terminal_index_key};

#[derive(Debug, thiserror::Error)]
pub enum OutboxStoreError {
    #[error(transparent)]
    ProfilePublication(#[from] crate::ProfileCardPublicationError),
    /// The compact mailbox intent could not join this authoring transaction.
    #[error(transparent)]
    Mailbox(Box<crate::mailbox::MailboxError>),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    OutboxPayload(#[from] hub_crypto::OutboxPayloadError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Relationship(#[from] crate::RelationshipStoreError),
    #[error(transparent)]
    PairingBootstrap(#[from] crate::PairingBootstrapStoreError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] crate::PeerGovernanceStoreError),

    #[error(transparent)]
    AudioSession(#[from] crate::AudioSessionStoreError),
    #[error(transparent)]
    MessageArchive(#[from] crate::MessageArchiveStoreError),
    #[error(transparent)]
    HubCard(#[from] crate::HubCardStoreError),
    /// The owed mini app packet is queued already; nothing was written.
    #[error("the mini app update's packet is queued already")]
    AppUpdateSettled,
    /// FE-02: the send request this enqueue completes committed already, or
    /// its rows could not be read; nothing was written.
    #[error(transparent)]
    PendingSend(#[from] crate::PendingSendError),
    #[error("outbox sender selector is invalid")]
    InvalidSender,
    #[error("outbox delivery does not exist")]
    DeliveryNotFound,
    #[error("outbox delivery is not pending")]
    NotPending,
    #[error("outbox delivery has not reached its signed expiry")]
    NotExpired,
    #[error("outbox retry schedule is invalid")]
    InvalidRetrySchedule,
    #[error("outbox attempt count is exhausted")]
    AttemptCountExhausted,
    #[error("outbox query limit is outside 1..=100")]
    InvalidQueryLimit,
    #[error("outbox attempt-history limit exceeds 50")]
    InvalidAttemptLimit,
    #[error("outbox sender generation exhausted its 64-bit packet sequence space")]
    SequenceQuotaExceeded,
    #[error("outbox delivery id collided repeatedly")]
    DeliveryIdCollision,
    #[error("outbox delivery revision quota exceeded")]
    RevisionQuotaExceeded,
    #[error("outbox delivery packet kind cannot change across revisions")]
    PacketKindChanged,
    #[error("generic outbox recipient is not an Accepted contact")]
    ContactNotAccepted,
    #[error("current account-view checkpoint is unavailable for generic outbox authorization")]
    AccountViewUnavailable,
    #[error("outbox envelope does not match its allocated identity")]
    EnvelopeMismatch,
    #[error("outbox payload source exceeds its bounded size")]
    PayloadSourceTooLarge,
    #[error("verified receipt does not match the pending delivery revision")]
    ReceiptMismatch,
    #[error("verified receipt signer is not active under current peer authority")]
    ReceiptAuthorityMismatch,
    #[error("receipt peer-governance guard does not match receipt accounts")]
    PeerGovernanceGuardMismatch,
    #[error("peer-governance frontier changed before receipt commit")]
    PeerGovernanceFrontierChanged,
    #[error("outbox enqueue preflight changed before commit")]
    EnqueuePreflightChanged,
    #[error("outbox pending delivery count quota exceeded")]
    CountQuotaExceeded,
    #[error("outbox pending byte quota exceeded")]
    ByteQuotaExceeded,
    #[error("outbox canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error("outbox storage is corrupt: {0}")]
    Corrupt(&'static str),
}

store_error_from_redb!(OutboxStoreError);

/// Bounded legacy-index repair; it never opens sealed packet plaintext. Unknown old file
/// packets conservatively protect outgoing pins until their terminal transition.
pub(crate) fn repair_dm_file_index_page(
    write: &redb::WriteTransaction,
    after: Option<&[u8]>,
    limit: usize,
) -> Result<Option<Vec<u8>>, StoreError> {
    let outbox = write.open_table(schema::OUTBOX)?;
    let mut start = after.unwrap_or(&[]).to_vec();
    if after.is_some() {
        start.push(0);
    }
    let page = outbox
        .range(start.as_slice()..)?
        .take(limit)
        .map(|row| row.map(|(key, value)| (key.value().to_vec(), value.value().to_vec())))
        .collect::<Result<Vec<_>, _>>()?;
    let revisions = write.open_table(schema::OUTBOX_REVISIONS)?;
    for (key, value) in &page {
        let Ok(id_bytes) = <[u8; 16]>::try_from(key.as_slice()) else {
            // D8: one unreadable outbox edge is skipped; the cursor still passes it.
            continue;
        };
        let id = DeliveryId::from_bytes(id_bytes);
        let Ok(meta) = decode_meta(value) else {
            continue;
        };
        if meta.state != OutboxState::Pending {
            continue;
        }
        let revision = match revisions.get(revision_key(id, meta.active_revision).as_slice()) {
            Ok(Some(revision)) => revision,
            Ok(None) => continue,
            Err(error) => return Err(error.into()),
        };
        let Ok(packet) = decode_revision(revision.value()) else {
            continue;
        };
        if packet.content_type.as_str()
            == hub_core::direct_message::DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
        {
            crate::pins::dm_cleanup::pending_files(write, meta.sender.account_id, id, None)?;
        }
    }
    Ok(page
        .last()
        .filter(|_| page.len() == limit)
        .map(|(key, _)| key.clone()))
}

#[cfg(test)]
mod tests {
    mod mailbox;
    use super::*;
    use hub_core::{
        account_view::{
            AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
            AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
            AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
            derive_account_view_id,
        },
        device_sync::SyncHeads,
        document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
        governance::GovernanceRefs,
        ids::{FriendRequestId, IrohEndpointId, ManifestId, RelationshipEventId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
        },
        peer_governance::{
            PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
            derive_peer_governance_evidence_set_hash,
        },
        receipt::ReceiptUnsigned,
        view::{
            ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
            RelationshipGovernanceHeads, SpaceDirectoryViews, TrustedSourceHeads,
        },
        wire::{ContactState, ContentType, PayloadClass, ReceiptStatus, WireVersion},
    };
    use hub_crypto::{AccountMnemonic, PacketMetadata, encrypt_packet_with_nonce};
    use redb::ReadableTableMetadata;

    const PEER_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    #[test]
    fn packet_sequence_space_has_no_lifetime_cap() {
        assert_eq!(next_packet_seq(0).unwrap(), 1);
        assert_eq!(next_packet_seq(1_000_000).unwrap(), 1_000_001);
        assert_eq!(next_packet_seq(u64::MAX - 1).unwrap(), u64::MAX);
        assert!(matches!(
            next_packet_seq(u64::MAX),
            Err(OutboxStoreError::SequenceQuotaExceeded)
        ));
        assert_eq!(
            decode_allocator(&encode_allocator(1_000_001)).unwrap(),
            1_000_001
        );
    }

    #[test]
    fn pending_peer_pages_follow_committed_enqueue_backoff_and_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_manifest = test_manifest(peer, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        let queued = store
            .outbox()
            .enqueue_new(
                sender,
                peer,
                &mut PatternEntropy(100),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 1000,
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"pending selection",
                        entropy,
                    )
                },
            )
            .unwrap();
        assert_eq!(
            store.outbox().earliest_pending_retry_at(local).unwrap(),
            Some(1000)
        );
        assert_eq!(
            store.outbox().earliest_pending_retry_at(peer).unwrap(),
            None
        );
        // The due index is derived: a lost one is found by the audit and rebuilt.
        {
            let write = store.database().begin_write().unwrap();
            write.delete_table(schema::OUTBOX_PENDING_DUE).unwrap();
            write.open_table(schema::OUTBOX_PENDING_DUE).unwrap();
            write.commit().unwrap();
        }
        assert!(audit_pending_index(&store.database()).is_err());
        rebuild_pending_index(&store).unwrap();
        audit_pending_index(&store.database()).unwrap();
        HISTORY_ROWS_READ.set(0);
        let due = store
            .outbox()
            .due_route_peers(local, 1000, 1, 128, None)
            .unwrap();
        assert_eq!(due.peers, [peer]);
        assert_eq!(due.examined_rows, 1);
        assert!(due.next_cursor.is_some());
        assert_eq!(HISTORY_ROWS_READ.get(), 0);
        assert!(
            store
                .outbox()
                .due_route_peers(peer, u64::MAX, 8, 128, None)
                .unwrap()
                .peers
                .is_empty()
        );
        let target = queued.envelope.delivery_id;
        // Exercise the same transactional index update every retry/deadline transition uses.
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::OUTBOX).unwrap();
            let value = table.get(target.as_bytes().as_slice()).unwrap().unwrap();
            let mut meta = decode_meta(value.value()).unwrap();
            drop(value);
            meta.next_retry_at_ms = 5000;
            table
                .insert(
                    target.as_bytes().as_slice(),
                    encode_meta(&meta).unwrap().as_slice(),
                )
                .unwrap();
            reindex_pending_in_write(&write, target, &meta).unwrap();
        }
        write.commit().unwrap();
        assert_eq!(
            store.outbox().earliest_pending_retry_at(local).unwrap(),
            Some(5000)
        );
        audit_pending_index(&store.database()).unwrap();
        assert!(
            store
                .outbox()
                .due_route_peers(local, 4999, 8, 128, None)
                .unwrap()
                .peers
                .is_empty()
        );
        assert_eq!(
            store
                .outbox()
                .pending_route_peers(local, 8, 128, None)
                .unwrap()
                .peers,
            [peer]
        );
        store
            .outbox()
            .cancel_pending_for_route(local, peer, target, 2000)
            .unwrap();
        let empty = store
            .outbox()
            .pending_route_peers(local, 8, 128, due.next_cursor)
            .unwrap();
        assert!(empty.peers.is_empty());
        assert_eq!(empty.next_cursor, None);
        assert!(
            store
                .outbox()
                .due_route_peers(local, u64::MAX, 8, 128, None)
                .unwrap()
                .peers
                .is_empty()
        );
        assert_eq!(
            store.outbox().earliest_pending_retry_at(local).unwrap(),
            None
        );
        audit_pending_index(&store.database()).unwrap();
        store.outbox().audit(sender).unwrap();
    }

    /// Gate 72: a DM stamped ahead of this device's clock (the message clock) was due only at
    /// its stamp, so its first attempt waited for an idle sweep. New work and a new revision
    /// are due at once; the packet keeps its stamp.
    #[test]
    fn work_stamped_ahead_of_this_clock_is_due_at_once() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_manifest = test_manifest(peer, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        let stamp = hub_core::time::unix_now_ms_saturating() + 60_000;
        let build = |allocation: OutboxAllocation, entropy: &mut PatternEntropy| {
            encrypt_packet_with_nonce(
                &local_device,
                &local_manifest,
                &peer_manifest,
                PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms: stamp,
                    expires_at_ms: None,
                    kind: PacketKind::GENERIC,
                    content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                    schema_version: 1,
                    payload_class: PayloadClass::INLINE,
                },
                allocation.nonce,
                b"stamped ahead",
                entropy,
            )
        };
        let queued = store
            .outbox()
            .enqueue_new(sender, peer, &mut PatternEntropy(100), build)
            .unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        assert_eq!(queued.envelope.created_at_ms, stamp);
        assert!(queued.next_retry_at_ms <= now);
        assert_eq!(
            store
                .outbox()
                .due_route_peers(local, now, 8, 128, None)
                .unwrap()
                .peers,
            [peer]
        );
        let refreshed = store
            .outbox()
            .refresh_revision(queued.envelope.delivery_id, &mut PatternEntropy(150), build)
            .unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        assert_eq!(refreshed.envelope.delivery_revision, 1);
        assert!(refreshed.next_retry_at_ms <= now);
        assert_eq!(
            store
                .outbox()
                .pending_due_for_route(now, local, peer, 1)
                .unwrap()
                .len(),
            1
        );
        audit_pending_index(&store.database()).unwrap();
    }

    fn terminal_meta(
        sender: SenderSelector,
        to_account: AccountId,
        state: OutboxState,
        terminal_at_ms: u64,
    ) -> DeliveryMeta {
        DeliveryMeta {
            state,
            sender,
            to_account,
            active_revision: 0,
            created_at_ms: terminal_at_ms,
            queued_at_ms: terminal_at_ms,
            queue_seq: 1,
            attempt_count: 0,
            next_retry_at_ms: 0,
            envelope_bytes: 0,
            last_attempt_at_ms: None,
            terminal_at_ms: Some(terminal_at_ms),
            ext: Default::default(),
        }
    }

    #[test]
    fn terminal_history_prunes_oldest_at_exact_bound() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let write = crate::durable_write(&store.database()).unwrap();
        let delivered_id = DeliveryId::from_bytes(1_u128.to_be_bytes());
        let sender = SenderSelector {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
        };
        {
            let mut outbox = write.open_table(schema::OUTBOX).unwrap();
            let mut terminal_index = write.open_table(schema::OUTBOX_TERMINAL_INDEX).unwrap();
            for sequence in 0..MAX_TERMINAL_DELIVERIES {
                let delivery_id = DeliveryId::from_bytes((sequence as u128 + 1).to_be_bytes());
                let state = if sequence == 0 {
                    OutboxState::Delivered
                } else {
                    OutboxState::Cancelled
                };
                let meta = terminal_meta(
                    sender,
                    AccountId::from_bytes([3; 32]),
                    state,
                    sequence as u64,
                );
                let encoded = encode_meta(&meta).unwrap();
                outbox
                    .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                    .unwrap();
                insert_terminal_index(&mut terminal_index, sequence as u64, delivery_id).unwrap();
                if sequence + 1 == MAX_TERMINAL_DELIVERIES - 1 {
                    prune_terminal_history(
                        &write,
                        &mut outbox,
                        &mut terminal_index,
                        &mut write.open_table(schema::OUTBOX_RECEIPTS).unwrap(),
                        &mut write.open_table(schema::OUTBOX_ATTEMPTS).unwrap(),
                        &write.open_table(schema::OUTBOX_REVISIONS).unwrap(),
                    )
                    .unwrap();
                    assert_eq!(outbox.len().unwrap(), (MAX_TERMINAL_DELIVERIES - 1) as u64);
                    assert_eq!(
                        terminal_index.len().unwrap(),
                        (MAX_TERMINAL_DELIVERIES - 1) as u64
                    );
                    assert!(
                        outbox
                            .get(delivered_id.as_bytes().as_slice())
                            .unwrap()
                            .is_some()
                    );
                }
            }
            let mut receipts = write.open_table(schema::OUTBOX_RECEIPTS).unwrap();
            let receipt = Receipt {
                version: hub_core::wire::WireVersion::new(),
                unsigned: hub_core::receipt::ReceiptUnsigned {
                    version: hub_core::wire::WireVersion::new(),
                    delivery_id: delivered_id,
                    delivery_revision: 0,
                    packet_id: PacketId::from_bytes([4; 32]),
                    sender_account: AccountId::from_bytes([1; 32]),
                    receiver_account: AccountId::from_bytes([3; 32]),
                    receiving_device: DeviceId::from_bytes([5; 32]),
                    receiving_device_generation: 1,
                    recipient_manifest_id: hub_core::ids::ManifestId::from_bytes([6; 32]),
                    receipt_seq: 1,
                    status: hub_core::wire::ReceiptStatus::RECEIVED,
                    received_at_ms: 0,
                    ext: Default::default(),
                },
                device_signature: hub_core::wire::Ed25519Signature::from_bytes([7; 64]),
            };
            let receipt_archive_key = receipt_key(delivered_id, 0, receipt.unsigned.packet_id);
            let canonical_receipt = encode_canonical_body(&receipt).unwrap();
            receipts
                .insert(receipt_archive_key.as_slice(), canonical_receipt.as_slice())
                .unwrap();
            let mut attempts = write.open_table(schema::OUTBOX_ATTEMPTS).unwrap();
            let revisions = write.open_table(schema::OUTBOX_REVISIONS).unwrap();
            prune_terminal_history(
                &write,
                &mut outbox,
                &mut terminal_index,
                &mut receipts,
                &mut attempts,
                &revisions,
            )
            .unwrap();
            assert_eq!(outbox.len().unwrap(), (MAX_TERMINAL_DELIVERIES - 1) as u64);
            assert!(
                outbox
                    .get(delivered_id.as_bytes().as_slice())
                    .unwrap()
                    .is_none()
            );
            assert!(
                receipts
                    .get(receipt_archive_key.as_slice())
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                terminal_index.len().unwrap(),
                (MAX_TERMINAL_DELIVERIES - 1) as u64
            );
            let (oldest, _) = terminal_index.first().unwrap().unwrap();
            assert_eq!(
                oldest.value(),
                terminal::terminal_index_key(1, DeliveryId::from_bytes(2_u128.to_be_bytes()))
                    .as_slice()
            );
        }
        write.commit().unwrap();
        audit_terminal_index(&store.database()).unwrap();
    }

    /// Adds `terminal_rows` cancelled deliveries older than any the test makes, and moves
    /// `sender`'s allocator `evidence_rows` sequences on, in one write.
    fn seed_history(
        store: &Store,
        sender: SenderSelector,
        to_account: AccountId,
        terminal_rows: u64,
        evidence_rows: u64,
    ) {
        let write = crate::durable_write(&store.database()).unwrap();
        {
            let mut outbox = write.open_table(schema::OUTBOX).unwrap();
            let mut terminal_index = write.open_table(schema::OUTBOX_TERMINAL_INDEX).unwrap();
            for row in 0..terminal_rows {
                let delivery_id = DeliveryId::from_bytes(u128::from(row + 1).to_be_bytes());
                let meta = terminal_meta(sender, to_account, OutboxState::Cancelled, row);
                outbox
                    .insert(
                        delivery_id.as_bytes().as_slice(),
                        encode_meta(&meta).unwrap().as_slice(),
                    )
                    .unwrap();
                insert_terminal_index(&mut terminal_index, row, delivery_id).unwrap();
            }
            let mut allocators = write.open_table(schema::PACKET_ALLOCATORS).unwrap();
            let last_seq = {
                let allocator = allocators.get(sender_key(sender).as_slice()).unwrap();
                decode_allocator(allocator.unwrap().value()).unwrap()
            };
            allocators
                .insert(
                    sender_key(sender).as_slice(),
                    encode_allocator(last_seq + evidence_rows).as_slice(),
                )
                .unwrap();
        }
        write.commit().unwrap();
    }

    /// R-DELIV-1: an enqueue and a terminal transition read the same number of history rows with
    /// two deliveries behind them as with ten thousand terminal deliveries and ten thousand
    /// packet allocations, pruning included.
    #[test]
    fn enqueue_and_terminal_transition_read_rows_independent_of_history() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local_account = AccountId::from_bytes([1; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let local_manifest = test_manifest(local_account, &local_device, Vec::new());
        let peer_account = AccountId::from_bytes([9; 32]);
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let peer_manifest = test_manifest(peer_account, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local_account, &local_manifest, peer_account);
        let sender = SenderSelector {
            account_id: local_account,
            device_id: local_device.device_id(),
            device_generation: local_device.generation(),
        };
        // One enqueue and cancel: the rows each read, and the delivery's terminal time.
        let cycle = |seed: u8, cancelled_at_ms: u64| {
            HISTORY_ROWS_READ.set(0);
            let queued = store
                .outbox()
                .enqueue_new(
                    sender,
                    peer_account,
                    &mut PatternEntropy(seed),
                    |allocation, entropy| {
                        encrypt_packet_with_nonce(
                            &local_device,
                            &local_manifest,
                            &peer_manifest,
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms: cancelled_at_ms,
                                expires_at_ms: None,
                                kind: PacketKind::GENERIC,
                                content_type: ContentType::new(
                                    "application/octet-stream".to_owned(),
                                )
                                .unwrap(),
                                schema_version: 1,
                                payload_class: PayloadClass::INLINE,
                            },
                            allocation.nonce,
                            b"history cost",
                            entropy,
                        )
                    },
                )
                .unwrap();
            let enqueue_rows = HISTORY_ROWS_READ.get();
            HISTORY_ROWS_READ.set(0);
            store
                .outbox()
                .cancel(queued.envelope.delivery_id, cancelled_at_ms)
                .unwrap();
            (enqueue_rows, HISTORY_ROWS_READ.get())
        };

        // The first enqueue of a sender generation has no allocator yet.
        cycle(100, 1_000_000);
        let (small_enqueue, small_cancel) = cycle(120, 1_000_001);
        seed_history(
            &store,
            sender,
            peer_account,
            MAX_TERMINAL_DELIVERIES as u64 - 2,
            10_000,
        );
        let terminal_count = |store: &Store| {
            let read = store.database().begin_read().unwrap();
            let terminal_index = read.open_table(schema::OUTBOX_TERMINAL_INDEX).unwrap();
            terminal_index.len().unwrap()
        };
        assert_eq!(terminal_count(&store), MAX_TERMINAL_DELIVERIES as u64);

        // At the bound a terminal transition also reads the oldest index row and its delivery.
        let (large_enqueue, large_cancel) = cycle(140, 1_000_002);
        assert_eq!(large_enqueue, small_enqueue);
        assert_eq!(large_cancel, small_cancel + 2);
        assert_eq!(cycle(160, 1_000_003), (large_enqueue, large_cancel));
        assert_eq!(terminal_count(&store), MAX_TERMINAL_DELIVERIES as u64);

        audit_terminal_index(&store.database()).unwrap();
        audit_delivery_history(&store.database()).unwrap();
        audit_packet_allocators(&store.database()).unwrap();
    }

    #[test]
    fn quota_refusals_are_atomic_and_cancel_releases_capacity() {
        for count_limit in [true, false] {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::open(Some(temp.path())).unwrap();
            let local_account = AccountId::from_bytes([1; 32]);
            let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
            let local_manifest = test_manifest(local_account, &local_device, Vec::new());
            let peer_account = AccountId::from_bytes([9; 32]);
            let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
            let peer_manifest = test_manifest(peer_account, &peer_device, Vec::new());
            install_accepted_contact_for_test(&store, local_account, &local_manifest, peer_account);
            let sender = SenderSelector {
                account_id: local_account,
                device_id: local_device.device_id(),
                device_generation: local_device.generation(),
            };
            let queued = store
                .outbox()
                .enqueue_new(
                    sender,
                    peer_account,
                    &mut PatternEntropy(100),
                    |allocation, entropy| {
                        encrypt_packet_with_nonce(
                            &local_device,
                            &local_manifest,
                            &peer_manifest,
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms: 1_000,
                                expires_at_ms: None,
                                kind: PacketKind::GENERIC,
                                content_type: ContentType::new(
                                    "application/octet-stream".to_owned(),
                                )
                                .unwrap(),
                                schema_version: 1,
                                payload_class: PayloadClass::INLINE,
                            },
                            allocation.nonce,
                            b"pending DM",
                            entropy,
                        )
                    },
                )
                .unwrap();
            let initial_usage = {
                let read = store.database().begin_read().unwrap();
                let table = read.open_table(schema::OUTBOX_USAGE).unwrap();
                decode_usage(table.get(USAGE_KEY).unwrap().unwrap().value()).unwrap()
            };
            let enqueue = |seed| {
                store.outbox().enqueue_new(
                    sender,
                    peer_account,
                    &mut PatternEntropy(seed),
                    |allocation, entropy| {
                        encrypt_packet_with_nonce(
                            &local_device,
                            &local_manifest,
                            &peer_manifest,
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms: 1_000,
                                expires_at_ms: None,
                                kind: PacketKind::GENERIC,
                                content_type: ContentType::new(
                                    "application/octet-stream".to_owned(),
                                )
                                .unwrap(),
                                schema_version: 1,
                                payload_class: PayloadClass::INLINE,
                            },
                            allocation.nonce,
                            b"pending DM",
                            entropy,
                        )
                    },
                )
            };
            // The usage index is the production admission boundary. Seed its exact bound,
            // keeping one real cancellable delivery, rather than allocating 512 MiB.
            // This proves admission/rollback/recovery against indexed usage, not index auditing.
            let (count, bytes) = if count_limit {
                (MAX_PENDING_DELIVERIES, initial_usage.bytes)
            } else {
                (1, MAX_PENDING_BYTES)
            };
            let write = crate::durable_write(&store.database()).unwrap();
            {
                let mut usage = write.open_table(schema::OUTBOX_USAGE).unwrap();
                usage
                    .insert(USAGE_KEY, encode_usage(Usage { count, bytes }).as_slice())
                    .unwrap();
            }
            write.commit().unwrap();
            let before = store.persisted_rows_fingerprint().unwrap();
            let refused = enqueue(120);
            assert!(if count_limit {
                matches!(refused, Err(OutboxStoreError::CountQuotaExceeded))
            } else {
                matches!(refused, Err(OutboxStoreError::ByteQuotaExceeded))
            });
            assert_eq!(store.persisted_rows_fingerprint().unwrap(), before);
            let read = store.database().begin_read().unwrap();
            let usage = read.open_table(schema::OUTBOX_USAGE).unwrap();
            let unchanged = decode_usage(usage.get(USAGE_KEY).unwrap().unwrap().value()).unwrap();
            assert_eq!((unchanged.count, unchanged.bytes), (count, bytes));
            drop(usage);
            drop(read);
            store
                .outbox()
                .cancel(queued.envelope.delivery_id, 2_000)
                .unwrap();
            let recovered = enqueue(if count_limit { 140 } else { 160 }).unwrap();
            assert_eq!(
                recovered.envelope.packet_seq,
                queued.envelope.packet_seq + 1
            );
        }
    }

    #[test]
    fn delete_cancels_pending_route_durably_and_refuses_stale_attempts() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local_account = AccountId::from_bytes([1; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let local_manifest = test_manifest(local_account, &local_device, Vec::new());
        let peer_account = AccountId::from_bytes([9; 32]);
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let peer_manifest = test_manifest(peer_account, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local_account, &local_manifest, peer_account);
        let sender = SenderSelector {
            account_id: local_account,
            device_id: local_device.device_id(),
            device_generation: local_device.generation(),
        };
        let queued = store
            .outbox()
            .enqueue_new(
                sender,
                peer_account,
                &mut PatternEntropy(100),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 1_000,
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"pending DM",
                        entropy,
                    )
                },
            )
            .unwrap();
        let target = queued.envelope.delivery_id;
        assert!(matches!(
            store
                .outbox()
                .cancel_pending_for_route(peer_account, local_account, target, 2_000,),
            Err(OutboxStoreError::EnvelopeMismatch)
        ));
        assert_eq!(
            store.outbox().status(target).unwrap().unwrap().state,
            OutboxState::Pending
        );
        assert!(
            store
                .outbox()
                .cancel_pending_for_route(local_account, peer_account, target, 2_000,)
                .unwrap()
        );
        assert!(
            !store
                .outbox()
                .cancel_pending_for_route(local_account, peer_account, target, 3_000,)
                .unwrap()
        );
        assert!(
            !store
                .outbox()
                .cancel_pending_for_route(
                    local_account,
                    peer_account,
                    DeliveryId::from_bytes([0xfe; 16]),
                    3_000,
                )
                .unwrap()
        );
        let receipt = peer_device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: target,
                delivery_revision: queued.envelope.delivery_revision,
                packet_id: queued.envelope.packet_id,
                sender_account: local_account,
                receiver_account: peer_account,
                receiving_device: peer_device.device_id(),
                receiving_device_generation: peer_device.generation(),
                recipient_manifest_id: peer_manifest.manifest_id,
                receipt_seq: 1,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 3_000,
                ext: Default::default(),
            })
            .unwrap();
        let verified = verify_receipt_for_manifest(&receipt, &peer_manifest).unwrap();
        assert!(matches!(
            store
                .outbox()
                .apply_receipt_with_historical_authority(verified, &peer_manifest, 3_000,),
            Err(OutboxStoreError::NotPending)
        ));
        assert!(matches!(
            store.outbox().record_attempt(target, 3_000, 4_000),
            Err(OutboxStoreError::NotPending)
        ));
        assert!(
            store
                .outbox()
                .pending_due_for_route(u64::MAX, local_account, peer_account, 10,)
                .unwrap()
                .is_empty()
        );
        store.outbox().audit(sender).unwrap();
        audit_terminal_index(&store.database()).unwrap();
        audit_pending_index(&store.database()).unwrap();
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        let status = store.outbox().status(target).unwrap().unwrap();
        assert_eq!(status.state, OutboxState::Cancelled);
        assert_eq!(status.terminal_at_ms, Some(2_000));
        store.outbox().audit(sender).unwrap();
    }

    /// A-9: a route's and a peer's retry sweeps read the same history rows with one delivery
    /// behind them as with ten thousand terminal deliveries and a thousand due deliveries on
    /// another route.
    #[test]
    fn retry_sweeps_read_rows_independent_of_other_routes_and_history() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local_account = AccountId::from_bytes([1; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let local_manifest = test_manifest(local_account, &local_device, Vec::new());
        let peer_account = AccountId::from_bytes([9; 32]);
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let peer_manifest = test_manifest(peer_account, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local_account, &local_manifest, peer_account);
        let sender = SenderSelector {
            account_id: local_account,
            device_id: local_device.device_id(),
            device_generation: local_device.generation(),
        };
        let queued = store
            .outbox()
            .enqueue_new(
                sender,
                peer_account,
                &mut PatternEntropy(100),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 1_000_000,
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"sweep cost",
                        entropy,
                    )
                },
            )
            .unwrap();
        let sweeps = |store: &Store| {
            HISTORY_ROWS_READ.set(0);
            let route = store
                .outbox()
                .pending_due_for_route(u64::MAX, local_account, peer_account, 10)
                .unwrap();
            assert_eq!(route.len(), 1);
            assert_eq!(route[0].envelope.delivery_id, queued.envelope.delivery_id);
            let route_rows = HISTORY_ROWS_READ.get();
            HISTORY_ROWS_READ.set(0);
            let peer = store
                .outbox()
                .pending_due_for_peer(u64::MAX, peer_account, 10)
                .unwrap();
            assert_eq!(peer.len(), 1);
            (route_rows, HISTORY_ROWS_READ.get())
        };

        let small = sweeps(&store);
        seed_history(
            &store,
            sender,
            peer_account,
            MAX_TERMINAL_DELIVERIES as u64 - 1,
            0,
        );
        let other_account = AccountId::from_bytes([7; 32]);
        let write = crate::durable_write(&store.database()).unwrap();
        {
            let mut outbox = write.open_table(schema::OUTBOX).unwrap();
            for row in 0..1_000_u128 {
                let delivery_id = DeliveryId::from_bytes((1_000_000 + row).to_be_bytes());
                // A pending delivery holds its envelope's bytes.
                let meta = DeliveryMeta {
                    terminal_at_ms: None,
                    envelope_bytes: 1,
                    ..terminal_meta(sender, other_account, OutboxState::Pending, 1)
                };
                outbox
                    .insert(
                        delivery_id.as_bytes().as_slice(),
                        encode_meta(&meta).unwrap().as_slice(),
                    )
                    .unwrap();
                reindex_pending_in_write(&write, delivery_id, &meta).unwrap();
            }
        }
        write.commit().unwrap();
        assert_eq!(sweeps(&store), small);
        audit_pending_index(&store.database()).unwrap();
        let read = store.database().begin_read().unwrap();
        let index = read.open_table(schema::OUTBOX_PENDING_ROUTES).unwrap();
        assert_eq!(index.len().unwrap(), 1_001);
    }

    fn insert_terminal_rows(store: &Store, rows: &[(u64, u64)], indexed: &[(u64, u64)]) {
        let sender = SenderSelector {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
        };
        let write = crate::durable_write(&store.database()).unwrap();
        {
            let mut outbox = write.open_table(schema::OUTBOX).unwrap();
            for &(id, terminal_at_ms) in rows {
                let meta = terminal_meta(
                    sender,
                    AccountId::from_bytes([3; 32]),
                    OutboxState::Cancelled,
                    terminal_at_ms,
                );
                outbox
                    .insert(
                        u128::from(id).to_be_bytes().as_slice(),
                        encode_meta(&meta).unwrap().as_slice(),
                    )
                    .unwrap();
            }
            let mut terminal_index = write.open_table(schema::OUTBOX_TERMINAL_INDEX).unwrap();
            for &(id, terminal_at_ms) in indexed {
                let delivery_id = DeliveryId::from_bytes(u128::from(id).to_be_bytes());
                insert_terminal_index(&mut terminal_index, terminal_at_ms, delivery_id).unwrap();
            }
        }
        write.commit().unwrap();
    }

    fn terminal_index_keys(store: &Store) -> Vec<Vec<u8>> {
        let read = store.database().begin_read().unwrap();
        let terminal_index = read.open_table(schema::OUTBOX_TERMINAL_INDEX).unwrap();
        terminal_index
            .iter()
            .unwrap()
            .map(|entry| entry.unwrap().0.value().to_vec())
            .collect()
    }

    fn expected_index_keys(rows: &[(u64, u64)]) -> Vec<Vec<u8>> {
        let mut keys = Vec::with_capacity(rows.len());
        for &(id, terminal_at_ms) in rows {
            let delivery_id = DeliveryId::from_bytes(u128::from(id).to_be_bytes());
            keys.push(terminal::terminal_index_key(terminal_at_ms, delivery_id).to_vec());
        }
        keys
    }

    /// A terminal index that misses a terminal delivery or holds a row of none is rebuilt from
    /// the outbox rows by the deferred audit and reported Repaired.
    #[test]
    fn damaged_terminal_index_is_rebuilt_by_the_deferred_audit() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let rows = [(1, 10), (2, 20)];
        insert_terminal_rows(&store, &rows, &[(1, 10), (7, 5)]);
        assert!(audit_terminal_index(&store.database()).is_err());

        store.run_deferred_audits();
        assert_eq!(
            store.table_state("outbox_terminal_index"),
            Some(crate::StoreTableState::Repaired)
        );
        assert_eq!(store.table_state("outbox_delivery_history"), None);
        assert_eq!(terminal_index_keys(&store), expected_index_keys(&rows));
        audit_terminal_index(&store.database()).unwrap();
    }

    #[test]
    fn proofless_large_authority_receipt_does_not_load_evidence_under_writer_lock() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local_account = AccountId::from_bytes([1; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let local_manifest = test_manifest(local_account, &local_device, Vec::new());

        let peer_root = AccountMnemonic::import(PEER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let peer_account = peer_root.account_id();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let authorize = peer_root
            .authorize_device(
                &peer_device,
                IrohEndpointId::from_bytes(*peer_device.device_id().as_bytes()),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let mut frontier = vec![authorize.unsigned.governance_op_id];
        let mut operations = vec![authorize];
        while operations.len() <= hub_core::limits::MANIFEST_PROOF_OPERATIONS {
            let revoke = peer_root
                .revoke_device(
                    DeviceId::from_bytes([0xd7; 32]),
                    1,
                    0,
                    None,
                    GovernanceRefs::new(frontier).unwrap(),
                    operations.len() as u64,
                )
                .unwrap();
            frontier = vec![revoke.unsigned.governance_op_id];
            operations.push(revoke);
        }
        let authority = hub_viewbase::validate_complete_governance(peer_account, &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap();
        let peer_manifest = authority.manifest().clone();
        store
            .peer_governance()
            .merge_verified_closure(local_account, peer_account, &operations)
            .unwrap();
        install_accepted_contact_for_test(&store, local_account, &local_manifest, peer_account);

        let sender = SenderSelector {
            account_id: local_account,
            device_id: local_device.device_id(),
            device_generation: local_device.generation(),
        };
        let queued = store
            .outbox()
            .enqueue_new(
                sender,
                peer_account,
                &mut PatternEntropy(50),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 1_000,
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"large authority receipt",
                        entropy,
                    )
                },
            )
            .unwrap();
        let receipt = peer_device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: queued.envelope.delivery_id,
                delivery_revision: queued.envelope.delivery_revision,
                packet_id: queued.envelope.packet_id,
                sender_account: local_account,
                receiver_account: peer_account,
                receiving_device: peer_device.device_id(),
                receiving_device_generation: peer_device.generation(),
                recipient_manifest_id: peer_manifest.manifest_id,
                receipt_seq: 1,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000,
                ext: Default::default(),
            })
            .unwrap();
        let verified = verify_receipt_for_manifest(&receipt, &peer_manifest).unwrap();
        let (snapshot, guard) = store
            .peer_governance()
            .snapshot_with_guard(local_account, peer_account)
            .unwrap();
        assert_eq!(
            snapshot.unwrap().operations.len(),
            hub_core::limits::MANIFEST_PROOF_OPERATIONS + 1
        );

        crate::peer_governance::reset_write_evidence_load_counters();
        let delivered = store
            .outbox()
            .apply_receipt(verified, &guard, 3_000)
            .unwrap();
        assert_eq!(delivered.state, OutboxState::Delivered);
        assert!(
            !store
                .outbox()
                .cancel_pending_for_route(
                    local_account,
                    peer_account,
                    queued.envelope.delivery_id,
                    4_000,
                )
                .unwrap()
        );
        assert_eq!(
            store.outbox().status(queued.envelope.delivery_id).unwrap(),
            Some(delivered),
        );
        assert_eq!(
            crate::peer_governance::write_evidence_load_counters(),
            (0, 0)
        );
    }

    /// P-ACCOUNT-LOG AL2: an enqueue writes its delivery's activity row in its own commit, with
    /// this device as the author; an enqueue that fails writes none.
    #[test]
    fn outbox_enqueue_writes_one_activity_row_in_the_same_commit() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local_account = AccountId::from_bytes([1; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let local_manifest = test_manifest(local_account, &local_device, Vec::new());
        let peer_account = AccountId::from_bytes([9; 32]);
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let peer_manifest = test_manifest(peer_account, &peer_device, Vec::new());
        let stranger = AccountId::from_bytes([10; 32]);
        let stranger_manifest = test_manifest(stranger, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local_account, &local_manifest, peer_account);
        let sender = SenderSelector {
            account_id: local_account,
            device_id: local_device.device_id(),
            device_generation: local_device.generation(),
        };
        let enqueue = |recipient: &DeviceManifest, seed: u8| {
            store.outbox().enqueue_new(
                sender,
                recipient.id_body.account_id,
                &mut PatternEntropy(seed),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        recipient,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 1_000 + u64::from(seed),
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("text/plain".to_owned()).unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"activity",
                        entropy,
                    )
                },
            )
        };

        let stranger = enqueue(&stranger_manifest, 60);
        assert!(
            matches!(stranger, Err(OutboxStoreError::ContactNotAccepted)),
            "{stranger:?}"
        );
        assert_eq!(store.packet_activity().count(local_account).unwrap(), 0);

        let first = enqueue(&peer_manifest, 61).unwrap();
        let second = enqueue(&peer_manifest, 62).unwrap();
        let page = store
            .packet_activity()
            .page(local_account, None, 10)
            .unwrap();
        assert_eq!(
            page.records
                .iter()
                .map(|row| row.delivery_id)
                .collect::<Vec<_>>(),
            vec![second.envelope.delivery_id, first.envelope.delivery_id]
        );
        let row = &page.records[1];
        assert_eq!(row.direction, hub_core::wire::ActivityDirection::SENT);
        assert_eq!(row.author_device_id, local_device.device_id());
        assert_eq!(row.peer_account, peer_account);
        assert_eq!(row.packet_id, first.envelope.packet_id);
        assert_eq!(row.created_at_ms, first.envelope.created_at_ms);
        assert_eq!(
            row.byte_count,
            encode_canonical_body(&first.envelope).unwrap().len() as u64
        );
        assert_eq!(store.packet_activity().count(local_account).unwrap(), 2);
    }

    fn test_manifest(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        governance_heads: Vec<GovernanceOpId>,
    ) -> DeviceManifest {
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(governance_heads).unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
            }])
            .unwrap(),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn install_accepted_contact_for_test(
        store: &Store,
        local_account: AccountId,
        local_manifest: &DeviceManifest,
        peer_account: AccountId,
    ) {
        let relationship = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: local_account,
            peer_account,
            generation: 1,
        };
        let descriptor = SyncDocumentDescriptor::relationship(relationship);
        let document_id = descriptor.derive_document_id().unwrap();
        let governance_hash_body =
            PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, Vec::new())
                .unwrap();
        let provenance = |event_account, marker| RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: RelationshipEventId::from_bytes([marker; 32]),
            event_account,
            author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(1); 32]),
            governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
            freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
        };
        let id_body = AccountViewIdBody {
            version: WireVersion::new(),
            account_id: local_account,
            manifest: local_manifest.clone(),
            source_heads: TrustedSourceHeads::new(Vec::new()).unwrap(),
            relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
            profile: None,
            contacts: ContactViews::new(vec![ContactView {
                version: WireVersion::new(),
                peer_account,
                state: ContactState::ACCEPTED,
                request_id: Some(FriendRequestId::from_bytes([41; 16])),
                requested: Some(provenance(peer_account, 42)),
                accepted: Some(provenance(local_account, 43)),
                private_policy_operation_id: None,
            }])
            .unwrap(),
            space_directory: SpaceDirectoryViews::new(Vec::new()).unwrap(),
        };
        let checkpoint = AccountViewCheckpoint {
            version: WireVersion::new(),
            account_id: local_account,
            frontier: AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id: local_account,
                governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
                source_heads: TrustedSourceHeads::new(Vec::new()).unwrap(),
                documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                    document_id,
                    descriptor,
                    revision: 1,
                    heads: SyncHeads::new(Vec::new()).unwrap(),
                }])
                .unwrap(),
                peer_governance: AccountPeerGovernanceFrontiers::new(vec![
                    PeerGovernanceFrontier {
                        version: WireVersion::new(),
                        local_account,
                        peer_account,
                        revision: 0,
                        evidence_set_hash: derive_peer_governance_evidence_set_hash(
                            &governance_hash_body,
                        )
                        .unwrap(),
                        record_count: 0,
                        canonical_bytes: 0,
                        refresh_required: false,
                    },
                ])
                .unwrap(),
            },
            snapshot: AccountViewSnapshot {
                version: WireVersion::new(),
                view_id: derive_account_view_id(&id_body).unwrap(),
                id_body,
            },
        };
        crate::account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
    }

    /// Sets the queue time `delivery_id`'s row holds.
    fn set_queued_at(store: &Store, delivery_id: DeliveryId, queued_at_ms: u64) {
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::OUTBOX).unwrap();
            let value = table
                .get(delivery_id.as_bytes().as_slice())
                .unwrap()
                .unwrap();
            let mut meta = decode_meta(value.value()).unwrap();
            drop(value);
            meta.queued_at_ms = queued_at_ms;
            table
                .insert(
                    delivery_id.as_bytes().as_slice(),
                    encode_meta(&meta).unwrap().as_slice(),
                )
                .unwrap();
        }
        write.commit().unwrap();
    }

    /// Never-brick R4: messages pending past 30 days, and friend controls past a year, leave the
    /// queue as `DeadLetter` and free the pending quota (a control younger than a year stays);
    /// an ended friendship cancels its pending messages. All page through the pending index.
    /// A late receipt is [`a_late_receipt_flips_a_given_up_message_only_from_a_current_device`]'s.
    #[test]
    fn undelivered_deliveries_are_given_up_and_an_ended_route_is_cancelled() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_manifest = test_manifest(peer, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        // Each delivery is queued at its own stamp on the queue clock.
        let enqueue = |created_at_ms: u64, seed: u8, kind: PacketKind| {
            let envelope = store
                .outbox()
                .enqueue_new(
                    sender,
                    peer,
                    &mut PatternEntropy(seed),
                    |allocation, entropy| {
                        encrypt_packet_with_nonce(
                            &local_device,
                            &local_manifest,
                            &peer_manifest,
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms,
                                expires_at_ms: None,
                                kind,
                                content_type: ContentType::new(
                                    "application/octet-stream".to_owned(),
                                )
                                .unwrap(),
                                schema_version: 1,
                                payload_class: PayloadClass::INLINE,
                            },
                            allocation.nonce,
                            b"never answered",
                            entropy,
                        )
                    },
                )
                .unwrap()
                .envelope;
            set_queued_at(&store, envelope.delivery_id, created_at_ms);
            envelope
        };
        let usage = || {
            let read = store.database().begin_read().unwrap();
            let table = read.open_table(schema::OUTBOX_USAGE).unwrap();
            decode_usage(table.get(USAGE_KEY).unwrap().unwrap().value())
                .unwrap()
                .count
        };
        let state = |id| store.outbox().status(id).unwrap().unwrap().state;
        let old = [
            enqueue(1_000, 100, PacketKind::GENERIC),
            enqueue(2_000, 120, PacketKind::GENERIC),
            enqueue(3_000, 140, PacketKind::GENERIC),
        ];
        let control = enqueue(1_000, 150, PacketKind::FRIEND_DECISION).delivery_id;
        let fresh = enqueue(1_000 + UNDELIVERED_AFTER_MS, 160, PacketKind::GENERIC).delivery_id;
        assert_eq!(usage(), 5);
        let now = 3_000 + UNDELIVERED_AFTER_MS;
        let month = GiveUpCutoffs {
            queue_now_ms: now,
            messages_before_ms: Some(now - UNDELIVERED_AFTER_MS),
            controls_before_ms: None,
        };
        let first = store
            .outbox()
            .give_up_undelivered(local, month, now, None, 2)
            .unwrap();
        assert_eq!(first.given_up.len(), 2);
        assert!(first.next_cursor.is_some());
        let second = store
            .outbox()
            .give_up_undelivered(local, month, now, first.next_cursor, 3)
            .unwrap();
        assert_eq!(second.given_up.len(), 1);
        for envelope in &old {
            assert_eq!(state(envelope.delivery_id), OutboxState::DeadLetter);
        }
        assert_eq!(
            state(control),
            OutboxState::Pending,
            "a control waits a year"
        );
        assert_eq!(state(fresh), OutboxState::Pending);
        assert_eq!(usage(), 2, "the quota is free again");
        audit_pending_index(&store.database()).unwrap();

        // A year on, the control is given up too.
        let year = 1_000 + UNDELIVERED_CONTROL_AFTER_MS + 60_000;
        let late = store
            .outbox()
            .give_up_undelivered(
                local,
                GiveUpCutoffs {
                    queue_now_ms: year,
                    messages_before_ms: None,
                    controls_before_ms: Some(year - UNDELIVERED_CONTROL_AFTER_MS),
                },
                year,
                None,
                MAX_GIVE_UP_PAGE,
            )
            .unwrap();
        assert_eq!(late.given_up, vec![(peer, control)]);
        assert_eq!(state(fresh), OutboxState::Pending);

        store.outbox().audit(sender).unwrap();
        audit_terminal_index(&store.database()).unwrap();

        let cancelled = store
            .outbox()
            .cancel_pending_route(local, peer, now, None, MAX_GIVE_UP_PAGE)
            .unwrap();
        assert_eq!(cancelled.given_up, vec![(peer, fresh)]);
        assert_eq!(cancelled.next_cursor, None);
        assert_eq!(state(fresh), OutboxState::Cancelled);
        assert_eq!(usage(), 0);
        audit_pending_index(&store.database()).unwrap();
    }

    /// Never-brick R4, hostile audit of land/c2: a receipt arriving for a message given up as
    /// not delivered turns it delivered only when it names the given-up revision's own packet
    /// and recipient manifest and its device is active in the peer's current manifest. A
    /// device the peer revoked since, signing under the manifest the message was sealed to,
    /// changes nothing; a device still active does, and the row keeps its give-up time.
    #[test]
    fn a_late_receipt_flips_a_given_up_message_only_from_a_current_device() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_root = AccountMnemonic::import(PEER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let peer = peer_root.account_id();
        let kept = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let revoked = DeviceKeyBundle::generate(1, &mut PatternEntropy(31)).unwrap();
        let authorize_kept = peer_root
            .authorize_device(
                &kept,
                IrohEndpointId::from_bytes(*kept.device_id().as_bytes()),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_revoked = peer_root
            .authorize_device(
                &revoked,
                IrohEndpointId::from_bytes(*revoked.device_id().as_bytes()),
                GovernanceRefs::new(vec![authorize_kept.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let mut operations = vec![authorize_kept, authorize_revoked];
        let sealed_to = hub_viewbase::validate_complete_governance(peer, &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        store
            .peer_governance()
            .merge_verified_closure(local, peer, &operations)
            .unwrap();
        install_accepted_contact_for_test(&store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        let seal = |allocation: OutboxAllocation, entropy: &mut PatternEntropy| {
            encrypt_packet_with_nonce(
                &local_device,
                &local_manifest,
                &sealed_to,
                PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms: 1_000,
                    expires_at_ms: None,
                    kind: PacketKind::GENERIC,
                    content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                    schema_version: 1,
                    payload_class: PayloadClass::INLINE,
                },
                allocation.nonce,
                b"never answered",
                entropy,
            )
        };
        let first = store
            .outbox()
            .enqueue_new(sender, peer, &mut PatternEntropy(100), seal)
            .unwrap()
            .envelope;
        // The message is resealed once (an edit or a manifest refresh) before it is given up.
        let envelope = store
            .outbox()
            .refresh_revision(first.delivery_id, &mut PatternEntropy(101), seal)
            .unwrap()
            .envelope;
        assert_eq!(envelope.delivery_revision, 1);
        set_queued_at(&store, envelope.delivery_id, 1_000);
        let now = 1_000 + UNDELIVERED_AFTER_MS;
        let given_up = store
            .outbox()
            .give_up_undelivered(
                local,
                GiveUpCutoffs {
                    queue_now_ms: now,
                    messages_before_ms: Some(now - UNDELIVERED_AFTER_MS),
                    controls_before_ms: None,
                },
                now,
                None,
                MAX_GIVE_UP_PAGE,
            )
            .unwrap();
        assert_eq!(given_up.given_up, vec![(peer, envelope.delivery_id)]);
        let state = || {
            store
                .outbox()
                .status(envelope.delivery_id)
                .unwrap()
                .unwrap()
                .state
        };
        assert_eq!(state(), OutboxState::DeadLetter);

        // The peer revokes a device; that device still answers under the old manifest.
        let revoke = peer_root
            .revoke_device(
                revoked.device_id(),
                revoked.generation(),
                0,
                None,
                GovernanceRefs::new(vec![operations[1].unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        operations.push(revoke);
        store
            .peer_governance()
            .merge_verified_closure(local, peer, &operations)
            .unwrap();
        let receipt_for = |revision: &PacketEnvelope, device: &DeviceKeyBundle, seq: u64| {
            let receipt = device
                .sign_receipt(ReceiptUnsigned {
                    version: WireVersion::new(),
                    delivery_id: revision.delivery_id,
                    delivery_revision: revision.delivery_revision,
                    packet_id: revision.packet_id,
                    sender_account: local,
                    receiver_account: peer,
                    receiving_device: device.device_id(),
                    receiving_device_generation: device.generation(),
                    recipient_manifest_id: sealed_to.manifest_id,
                    receipt_seq: seq,
                    status: ReceiptStatus::RECEIVED,
                    received_at_ms: now + 1,
                    ext: Default::default(),
                })
                .unwrap();
            verify_receipt_for_manifest(&receipt, &sealed_to).unwrap()
        };
        let receipt_from = |device: &DeviceKeyBundle, seq: u64| receipt_for(&envelope, device, seq);
        // A receipt for the older revision proves only that revision arrived: the given-up row
        // keeps its last revision alone, so it is refused by design and the message stays not
        // delivered (the person can send it again).
        assert!(
            store
                .outbox()
                .apply_receipt_with_historical_authority(
                    receipt_for(&first, &kept, 1),
                    &sealed_to,
                    now + 2
                )
                .is_err(),
            "a receipt for an older revision is refused"
        );
        assert_eq!(state(), OutboxState::DeadLetter);
        assert!(
            store
                .outbox()
                .apply_receipt_with_historical_authority(
                    receipt_from(&revoked, 2),
                    &sealed_to,
                    now + 2
                )
                .is_err(),
            "a revoked device's receipt is refused"
        );
        assert_eq!(state(), OutboxState::DeadLetter);

        let applied = store
            .outbox()
            .apply_receipt_with_historical_authority(receipt_from(&kept, 3), &sealed_to, now + 3)
            .unwrap();
        assert_eq!(applied.state, OutboxState::Delivered);
        assert_eq!(state(), OutboxState::Delivered);
        assert_eq!(
            store
                .outbox()
                .status(envelope.delivery_id)
                .unwrap()
                .unwrap()
                .terminal_at_ms,
            Some(now),
            "the terminal time and its index row stay the give-up's"
        );
        store.outbox().audit(sender).unwrap();
        audit_terminal_index(&store.database()).unwrap();
    }

    /// Hostile audit of land/c2 (B2.4): automatic deliveries are counted apart from the user's own
    /// and are latest-state per kind: seventy pending messages the user wrote to a friend never
    /// keep its re-sync answer out, twenty answers in a row leave one pending, and a profile-card
    /// ask replaces the one pending the same way.
    #[test]
    fn user_messages_never_block_a_resync_answer_and_answers_replace() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let friend = AccountId::from_bytes([9; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let friend_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let friend_manifest = test_manifest(friend, &friend_device, Vec::new());
        install_accepted_contact_for_test(&store, local, &local_manifest, friend);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        let enqueue = |seed: u8, content_type: &str, resync_answer: bool| {
            store.outbox().enqueue_new_inner(
                sender,
                friend,
                &mut PatternEntropy(seed),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &friend_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 1_000,
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new(content_type.to_owned()).unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"payload",
                        entropy,
                    )
                    .map(|envelope| (envelope, None))
                    .map_err(Into::into)
                },
                None,
                None,
                None,
                Some(EnqueueEffects {
                    profile_publication: None,
                    archive: None,
                    follow_up: None,
                    mailbox: None,
                    acceptance: None,
                    dm_history_share: None,
                    resync_answer,
                    owed_app_update: None,
                }),
            )
        };
        for seed in 0..70 {
            enqueue(seed, "application/octet-stream", false).unwrap();
        }
        let answers: Vec<DeliveryId> = (100..120)
            .map(|seed| {
                enqueue(seed, "application/octet-stream", true)
                    .expect("a re-sync answer always queues")
                    .envelope
                    .delivery_id
            })
            .collect();
        let state = |id| store.outbox().status(id).unwrap().unwrap().state;
        for replaced in &answers[..answers.len() - 1] {
            assert_eq!(state(*replaced), OutboxState::Cancelled);
        }
        assert_eq!(state(*answers.last().unwrap()), OutboxState::Pending);
        let ask = hub_core::profile_card::PROFILE_CARD_REQUEST_CONTENT_TYPE;
        let first_ask = enqueue(200, ask, false).unwrap().envelope.delivery_id;
        let second_ask = enqueue(201, ask, false).unwrap().envelope.delivery_id;
        assert_eq!(state(first_ask), OutboxState::Cancelled);
        assert_eq!(state(second_ask), OutboxState::Pending);
        store.outbox().audit(sender).unwrap();
    }

    /// Never-brick R4: the give-up measures a delivery's age from when this device queued it,
    /// never from the message's own stamp: a message a wrong clock stamped a year back is not
    /// given up at once, and one stamped a year ahead is not held a year too long.
    #[test]
    fn the_give_up_age_is_the_queue_time_not_the_message_stamp() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_manifest = test_manifest(peer, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        let enqueue = |created_at_ms: u64, seed: u8| {
            store
                .outbox()
                .enqueue_new(
                    sender,
                    peer,
                    &mut PatternEntropy(seed),
                    |allocation, entropy| {
                        encrypt_packet_with_nonce(
                            &local_device,
                            &local_manifest,
                            &peer_manifest,
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms,
                                expires_at_ms: None,
                                kind: PacketKind::GENERIC,
                                content_type: ContentType::new(
                                    "application/octet-stream".to_owned(),
                                )
                                .unwrap(),
                                schema_version: 1,
                                payload_class: PayloadClass::INLINE,
                            },
                            allocation.nonce,
                            b"stamped by a wrong clock",
                            entropy,
                        )
                    },
                )
                .unwrap()
                .envelope
                .delivery_id
        };
        const YEAR_MS: u64 = 365 * 24 * 60 * 60 * 1_000;
        let wall = hub_core::time::unix_now_ms_saturating();
        let back = enqueue(wall - YEAR_MS, 100);
        let ahead = enqueue(wall + YEAR_MS, 120);
        let state = |id| store.outbox().status(id).unwrap().unwrap().state;
        // The queue clock now: nothing queued now is thirty days old by it.
        let now = store.queue_clock().total_ms();
        let early = GiveUpCutoffs {
            queue_now_ms: now,
            messages_before_ms: now.checked_sub(UNDELIVERED_AFTER_MS),
            controls_before_ms: None,
        };
        let page = store
            .outbox()
            .give_up_undelivered(local, early, now, None, MAX_GIVE_UP_PAGE)
            .unwrap();
        assert!(
            page.given_up.is_empty(),
            "a backward stamp is not given up early"
        );
        assert_eq!(state(back), OutboxState::Pending);
        // Thirty days on, both are that old by their queue time.
        let later = GiveUpCutoffs {
            queue_now_ms: now + UNDELIVERED_AFTER_MS + 60_000,
            messages_before_ms: Some(now + 60_000),
            controls_before_ms: None,
        };
        let page = store
            .outbox()
            .give_up_undelivered(
                local,
                later,
                now + UNDELIVERED_AFTER_MS,
                None,
                MAX_GIVE_UP_PAGE,
            )
            .unwrap();
        assert_eq!(
            page.given_up.len(),
            2,
            "a forward stamp is not held too long"
        );
        assert_eq!(state(ahead), OutboxState::DeadLetter);
    }

    /// 5A-2: a lost queue-clock file does not reset ages: the clock restarts at the newest
    /// queue stamp the outbox carries, not at zero.
    #[test]
    fn a_lost_queue_clock_file_does_not_reset_ages() {
        const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_manifest = test_manifest(peer, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        // The queue clock stands ten days in as the delivery is queued.
        store.queue_clock().raise_total_to(10 * DAY_MS);
        store
            .outbox()
            .enqueue_new(
                sender,
                peer,
                &mut PatternEntropy(100),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: hub_core::time::unix_now_ms_saturating(),
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"queued long ago",
                        entropy,
                    )
                },
            )
            .unwrap();
        drop(store);
        std::fs::remove_file(temp.path().join("queue-clock")).unwrap();

        let reopened = Store::open(Some(temp.path())).unwrap();
        assert!(
            reopened.queue_clock().total_ms() >= 10 * DAY_MS,
            "the queue clock starts at the newest queue stamp, not at zero"
        );
    }

    /// Re-review 5: a device clock set forty days back is not taken as the queue time, so the
    /// next sweep gives up nothing it just queued; and a delivery queued ahead of a queue clock
    /// that started over is queued anew at the sweep's reading.
    #[test]
    fn a_clock_set_back_at_enqueue_does_not_dead_letter_fresh_messages() {
        const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
        let temp = tempfile::tempdir().unwrap();
        let wall = hub_core::time::unix_now_ms_saturating();
        // The queue clock was last kept on a wall forty days ahead of this one: this wall is
        // behind.
        let kept = 40 * DAY_MS;
        hub_core::time::persisted::write(
            &temp.path().join("queue-clock"),
            "hub.outbox-queue-clock.v1",
            // Total, highest wall time, no recovery ceiling.
            &[kept, wall + 40 * DAY_MS, 0],
        )
        .unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_manifest = test_manifest(peer, &peer_device, Vec::new());
        install_accepted_contact_for_test(&store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: 1,
        };
        let queued = store
            .outbox()
            .enqueue_new(
                sender,
                peer,
                &mut PatternEntropy(100),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: wall,
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"written on a clock set back",
                        entropy,
                    )
                },
            )
            .unwrap()
            .envelope
            .delivery_id;
        let now = store
            .queue_clock()
            .advance(hub_core::time::elapsed::Sample::now())
            .total_ms;
        assert!(now >= kept, "the queue clock never goes back");
        assert!(
            now < kept + DAY_MS,
            "the wall clock set back credits no restart"
        );
        let page = store
            .outbox()
            .give_up_undelivered(
                local,
                GiveUpCutoffs {
                    queue_now_ms: now,
                    messages_before_ms: now.checked_sub(UNDELIVERED_AFTER_MS),
                    controls_before_ms: now.checked_sub(UNDELIVERED_CONTROL_AFTER_MS),
                },
                wall,
                None,
                MAX_GIVE_UP_PAGE,
            )
            .unwrap();
        assert!(page.given_up.is_empty());
        assert_eq!(
            store.outbox().status(queued).unwrap().unwrap().state,
            OutboxState::Pending
        );

        // A delivery queued ahead of the clock (its file was lost and it started over) is
        // queued anew at the sweep's reading: it gives up a window from now, not years later.
        set_queued_at(&store, queued, now + 400 * DAY_MS);
        let cutoffs = GiveUpCutoffs {
            queue_now_ms: now,
            messages_before_ms: now.checked_sub(UNDELIVERED_AFTER_MS),
            controls_before_ms: now.checked_sub(UNDELIVERED_CONTROL_AFTER_MS),
        };
        let page = store
            .outbox()
            .give_up_undelivered(local, cutoffs, wall, None, MAX_GIVE_UP_PAGE)
            .unwrap();
        assert!(page.given_up.is_empty());
        let queued_at = |id: DeliveryId| {
            let read = store.database().begin_read().unwrap();
            let table = read.open_table(schema::OUTBOX).unwrap();
            decode_meta(
                table
                    .get(id.as_bytes().as_slice())
                    .unwrap()
                    .unwrap()
                    .value(),
            )
            .unwrap()
            .queued_at_ms
        };
        assert_eq!(queued_at(queued), now);
        let month_on = now + UNDELIVERED_AFTER_MS;
        let page = store
            .outbox()
            .give_up_undelivered(
                local,
                GiveUpCutoffs {
                    queue_now_ms: month_on,
                    messages_before_ms: Some(now),
                    controls_before_ms: None,
                },
                wall,
                None,
                MAX_GIVE_UP_PAGE,
            )
            .unwrap();
        assert_eq!(page.given_up, vec![(peer, queued)]);
    }

    /// `count` pending messages from `local` to `peer` in `store`'s outbox, each its own packet.
    fn queue_messages(store: &Store, local: AccountId, peer: AccountId, count: usize) {
        struct SeqEntropy(u64);
        impl EntropySource for SeqEntropy {
            fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
                self.0 += 1;
                blake3::Hasher::new()
                    .update(&self.0.to_le_bytes())
                    .finalize_xof()
                    .fill(destination);
                Ok(())
            }
        }
        let local_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let local_manifest = test_manifest(local, &local_device, Vec::new());
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let peer_manifest = test_manifest(peer, &peer_device, Vec::new());
        install_accepted_contact_for_test(store, local, &local_manifest, peer);
        let sender = SenderSelector {
            account_id: local,
            device_id: local_device.device_id(),
            device_generation: local_device.generation(),
        };
        // Each call draws its own stretch of the sequence, so two calls never repeat an id.
        static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut entropy = SeqEntropy((call + 1) << 32);
        for _ in 0..count {
            store
                .outbox()
                .enqueue_new(sender, peer, &mut entropy, |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &local_device,
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 1_000,
                            expires_at_ms: None,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"pending DM",
                        entropy,
                    )
                })
                .unwrap();
        }
    }

    /// REL-11: messages to an ended friendship are what its retirement cancels; however many
    /// wait, they never hold the retirement. Only a pending friend decision does.
    #[test]
    fn pending_messages_alone_never_block_a_pairs_retirement() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        queue_messages(&store, local, peer, 200);
        let write = crate::durable_write(&store.database()).unwrap();
        let blocked = retirement_blocked_in_write(&write, local, peer).unwrap();
        write.abort().unwrap();
        assert!(!blocked, "200 pending messages held the pair's retirement");
    }

    /// A friend offline for hours collects at most a route's share of a busy Yapp's updates,
    /// and app traffic stops short of the outbox caps, so the user's own messages always fit.
    #[test]
    fn mini_app_updates_keep_to_their_routes_share_and_the_outboxs_headroom() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let offline = AccountId::from_bytes([9; 32]);
        let other = AccountId::from_bytes([10; 32]);
        let room = |peer| {
            let write = crate::durable_write(&store.database()).unwrap();
            let room = app_update_has_room_in_write(&write, local, peer).unwrap();
            write.abort().unwrap();
            room
        };
        queue_messages(
            &store,
            local,
            offline,
            pending_index::APP_UPDATE_ROUTE_PENDING - 1,
        );
        assert!(room(offline), "a route below its share takes an update");
        queue_messages(&store, local, offline, 1);
        assert!(!room(offline), "a full route refuses the next update");
        assert!(room(other), "another friend's route still takes updates");

        // An outbox past the cap less the messages' headroom takes no update anywhere.
        let usage = {
            let read = store.database().begin_read().unwrap();
            decode_usage(
                read.open_table(schema::OUTBOX_USAGE)
                    .unwrap()
                    .get(USAGE_KEY)
                    .unwrap()
                    .unwrap()
                    .value(),
            )
            .unwrap()
        };
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::OUTBOX_USAGE)
            .unwrap()
            .insert(
                USAGE_KEY,
                encode_usage(Usage {
                    count: MAX_PENDING_DELIVERIES * 4 / 5,
                    bytes: usage.bytes,
                })
                .as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
        assert!(!room(other), "app traffic leaves the headroom to messages");
    }
}
