use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    HubApp, StateInvalidationScope, supported_friend_content::SupportedFriendPacketContent,
};
use hub_core::{
    codec::CanonicalWireError,
    friend::{FriendPacketBody, ReceiptBody},
    manifest::{DeviceManifest, ManifestProofBytes},
    profile_card::ProfileCard,
    receipt::{ReceiptUnsigned, ReceiptUnsignedExt},
    sender_authority::FinalizedArtifactAuthorityEvidence,
    wire::{ReceiptStatus, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy, decrypt_verified_packet, verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, FriendPacketService, FriendPacketServiceError, LiveNoticeKind,
    PreparedFriendReceipt,
};
use hub_store::{
    InboxReceiveKind, InboxReceiveOutcome, LocalDiagnosticDirection,
    LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, ProfileCachePutOutcome,
};
use hub_viewbase::{ValidatedArtifactGovernance, ValidatedGovernanceClosure};

type Clock = fn() -> u64;

const MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS: usize = 8;

/// A cheap per-peer cap on every typing or poke notice, before any authority
/// work or decode of its body: a poke flood costs at most this many decodes per
/// minute. Realtime frames keep their own byte bucket.
const LIVE_NOTICE_MAX_PER_MINUTE: u32 = 60;
const LIVE_NOTICE_PEERS: usize = 1_024;
pub(crate) const POKE_AUTH_FAILURES: u32 = 5;
const POKE_FAILURE_WINDOW: std::time::Duration = std::time::Duration::from_secs(10 * 60);
const POKE_FAILURE_BLOCK: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// A cheap per-account and per-endpoint cap on typing or poke notices, before
/// any authority work or decode of the body. The book evicts its oldest peer,
/// never refuses a new one, so one busy endpoint cannot shut the door.
#[derive(Clone, Copy)]
struct PokeFailures {
    window_start: std::time::Instant,
    count: u32,
    blocked_until: Option<std::time::Instant>,
}

impl Default for PokeFailures {
    fn default() -> Self {
        Self {
            window_start: std::time::Instant::now(),
            count: 0,
            blocked_until: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct LiveNoticeIngress {
    peers: std::sync::Mutex<
        std::collections::BTreeMap<hub_core::ids::IrohEndpointId, (std::time::Instant, u32)>,
    >,
    accounts: std::sync::Mutex<
        std::collections::BTreeMap<hub_core::ids::AccountId, (std::time::Instant, u32)>,
    >,
    poke_failures:
        std::sync::Mutex<std::collections::BTreeMap<hub_core::ids::IrohEndpointId, PokeFailures>>,
}

impl LiveNoticeIngress {
    fn admit_in<K: std::cmp::Ord + Copy>(
        book: &std::sync::Mutex<std::collections::BTreeMap<K, (std::time::Instant, u32)>>,
        key: K,
        now: std::time::Instant,
        limit: usize,
    ) -> bool {
        let mut entries = book
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !entries.contains_key(&key)
            && entries.len() >= limit
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, (start, _))| *start)
                .map(|(key, _)| *key)
        {
            entries.remove(&oldest);
        }
        let entry = entries.entry(key).or_insert((now, 0));
        if now.saturating_duration_since(entry.0) >= std::time::Duration::from_secs(60) {
            *entry = (now, 0);
        }
        if entry.1 >= LIVE_NOTICE_MAX_PER_MINUTE {
            return false;
        }
        entry.1 += 1;
        true
    }

    pub(crate) fn admit_endpoint(
        &self,
        peer: hub_core::ids::IrohEndpointId,
        now: std::time::Instant,
    ) -> bool {
        Self::admit_in(&self.peers, peer, now, LIVE_NOTICE_PEERS)
    }

    /// One authenticated friend account across every device and endpoint it uses.
    pub(crate) fn admit_account(
        &self,
        account: hub_core::ids::AccountId,
        now: std::time::Instant,
    ) -> bool {
        Self::admit_in(&self.accounts, account, now, LIVE_NOTICE_PEERS)
    }

    /// Whether this authenticated endpoint may send poke notices at all.
    pub(crate) fn poke_endpoint_admitted(
        &self,
        peer: hub_core::ids::IrohEndpointId,
        now: std::time::Instant,
    ) -> bool {
        self.poke_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&peer)
            .and_then(|entry| entry.blocked_until)
            .is_none_or(|until| until <= now)
    }

    /// One failed authority check on a claimed poke, counted per transport endpoint.
    /// Five inside ten minutes block that endpoint's pokes for an hour.
    pub(crate) fn record_poke_authority_failure(
        &self,
        peer: hub_core::ids::IrohEndpointId,
        now: std::time::Instant,
    ) {
        let mut failures = self
            .poke_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !failures.contains_key(&peer)
            && failures.len() >= LIVE_NOTICE_PEERS
            && let Some(oldest) = failures
                .iter()
                .min_by_key(|(_, entry)| entry.window_start)
                .map(|(peer, _)| *peer)
        {
            failures.remove(&oldest);
        }
        let entry = failures.entry(peer).or_insert(PokeFailures {
            window_start: now,
            ..PokeFailures::default()
        });
        if now.saturating_duration_since(entry.window_start) >= POKE_FAILURE_WINDOW {
            *entry = PokeFailures {
                window_start: now,
                ..PokeFailures::default()
            };
        }
        entry.count = entry.count.saturating_add(1);
        if entry.count >= POKE_AUTH_FAILURES {
            entry.blocked_until = Some(now + POKE_FAILURE_BLOCK);
            entry.count = 0;
        }
    }
}

pub struct FriendPacketIngress {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_manifest: DeviceManifest,
    clock: Clock,
    typing_epoch: u64,
    poke_epoch: u64,
}

impl std::fmt::Debug for FriendPacketIngress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FriendPacketIngress")
            .field("data_dir", &self.app.data_dir())
            .field("recipient", &self.recipient)
            .field(
                "recipient_manifest_id",
                &self.recipient_manifest.manifest_id,
            )
            .finish_non_exhaustive()
    }
}

impl FriendPacketIngress {
    pub fn new(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytes,
    ) -> Result<Self, FriendPacketIngressError> {
        Self::with_clock(app, recipient, recipient_proof_bytes, unix_time_ms)
    }

    pub fn with_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytes,
        clock: Clock,
    ) -> Result<Self, FriendPacketIngressError> {
        let recipient_authority =
            crate::friend_ingress::authority_from_proof(&recipient_proof_bytes)?;
        Self::with_authority_clock(app, recipient, recipient_authority, clock)
    }

    pub fn new_with_authority(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_authority: crate::CurrentManifestAuthority,
    ) -> Result<Self, FriendPacketIngressError> {
        Self::with_authority_clock(app, recipient, recipient_authority, unix_time_ms)
    }

    fn with_authority_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_authority: crate::CurrentManifestAuthority,
        clock: Clock,
    ) -> Result<Self, FriendPacketIngressError> {
        let manifest = recipient_authority.manifest();
        crate::friend_ingress::check_local_device(manifest, &recipient).map_err(
            |check| match check {
                crate::friend_ingress::LocalDeviceCheck::Inactive => {
                    FriendPacketIngressError::RecipientDeviceInactive
                }
                crate::friend_ingress::LocalDeviceCheck::KeyMismatch => {
                    FriendPacketIngressError::RecipientKeyMismatch
                }
            },
        )?;
        let recipient_manifest = manifest.clone();
        Ok(Self {
            typing_epoch: app.dm_typing.epoch(),
            poke_epoch: app.dm_poke.epoch(),
            app,
            recipient,
            recipient_manifest,
            clock,
        })
    }

    pub fn receive_with_finalized_authority(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let now_ms = (self.clock)();
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let (local, sender) = (body.packet.to_account, body.packet.from_account);
        let sender_device = (body.packet.from_device, body.packet.from_device_generation);
        let result = self.receive_inner(Some(peer.endpoint_id()), body, authority, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        log_sender_authority_refusal(sender, &result);
        match &result {
            // An accepted friend's packet over a live link: its app runs now (#3).
            Ok(_) => {
                if let Ok(remote) = iroh::EndpointId::from_bytes(peer.endpoint_id().as_bytes()) {
                    hub_net::tag_endpoint_purpose(
                        remote,
                        hub_net::ConnectionPurpose::friend(sender),
                    );
                }
                self.app.note_direct_contact(local, sender, now_ms);
                self.app.note_device_reached(peer.endpoint_id());
            }
            // #181: refused on the sender's authority -- a device this one does not hold, or
            // one it holds an older manifest of -- so that device's account manifest is pulled
            // from it now; the sender's retry then lands. The refusal itself stands.
            Err(error) if error.sender_authority_may_be_stale() => {
                self.app
                    .hint_contact_device(crate::manifest_refresh_runtime::ContactDeviceHint {
                        local,
                        peer: sender,
                        device_id: sender_device.0,
                        device_generation: sender_device.1,
                        endpoint: peer.endpoint_id(),
                    });
            }
            Err(_) => {}
        }
        result
    }

    pub fn receive_from_mailbox_with_finalized_authority(
        &self,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let now_ms = (self.clock)();
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let sender = body.packet.from_account;
        let result = self.receive_inner(None, body, authority, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        log_sender_authority_refusal(sender, &result);
        result
    }

    /// Independent fixture clocks, without changing the production fn-clock API or packet validation.
    #[cfg(test)]
    pub(crate) fn receive_at_with_finalized_authority_for_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let result = self.receive_inner(Some(peer.endpoint_id()), body, authority, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        result
    }

    fn receive_inner(
        &self,
        authenticated_sender: Option<hub_core::ids::IrohEndpointId>,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        if authenticated_sender.is_some() {
            body.validate_shape()?;
        } else {
            body.validate_immutable_shape()?;
        }
        let envelope = &body.packet;
        // A retained receipt/record is startup data, not permission to revive a
        // retired application protocol through the cached-receipt shortcut.
        if hub_core::friend::RETIRED_FRIEND_CONTENT_TYPES.contains(&envelope.content_type.as_str())
        {
            return Err(FriendPacketIngressError::UnsupportedFriendPacketContent);
        }
        if authenticated_sender.is_none() {
            let historical = hub_viewbase::ValidatedHistoricalArtifactGovernance::validate(
                &body.authority,
                authority,
            )?;
            hub_viewbase::evaluate_historical_packet_artifact_authority(envelope, &historical)
                .map_err(FriendPacketIngressError::HistoricalArtifactAuthority)?;
            let persisted = self
                .app
                .store()
                .inbox()
                .lookup_authoritative_receipt_for_exact_envelope(
                    envelope,
                    envelope.to_account,
                    self.recipient.device_id(),
                    self.recipient.generation(),
                );
            let persisted = match persisted {
                Ok(persisted) => persisted,
                Err(hub_store::InboxStoreError::PacketConflict) => {
                    return Err(FriendPacketIngressError::PersistedPacketConflict);
                }
                Err(error) => {
                    return Err(FriendPacketIngressError::PersistedReceiptLookup(Box::new(
                        error,
                    )));
                }
            };
            if let Some(receipt) = persisted {
                verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
                    .map_err(FriendPacketIngressError::PersistedReceiptCrypto)?;
                return self.prepare_durable_receipt(receipt);
            }
            body.validate_shape()?;
        }
        let artifact_governance =
            ValidatedArtifactGovernance::validate(&body.authority, authority)?;
        // A packet-level kind or payload class this build does not know is opaque content
        // whatever its content type says: it is parked and receipted so the sender's outbox
        // resolves (FC-16, P-FORWARD-COMPAT D9).
        let content = if envelope.kind.is_known() && envelope.payload_class.is_known() {
            SupportedFriendPacketContent::validate(
                envelope.content_type.as_str(),
                envelope.schema_version,
                envelope.payload_class,
            )?
        } else {
            SupportedFriendPacketContent::Unknown
        };
        let prepared_authority = match authenticated_sender {
            Some(endpoint) => self
                .app
                .store()
                .peer_governance()
                .prepare_direct_packet_artifact_authority_ingress(
                    envelope.to_account,
                    envelope,
                    &artifact_governance,
                    endpoint,
                )?,
            None => self
                .app
                .store()
                .peer_governance()
                .prepare_mailbox_packet_artifact_authority_ingress(
                    envelope.to_account,
                    envelope,
                    &artifact_governance,
                )?,
        };
        // A friend's device-removal cutoffs come from an account this device may no longer hold
        // as an accepted contact because of that very removal: the proof alone admits them.
        let freeze_sender = (content == SupportedFriendPacketContent::RelationshipFreezeEvidence)
            .then(|| {
                let evaluation = prepared_authority.evaluation();
                (
                    evaluation
                        .current()
                        .unwrap_or_else(|| evaluation.historical())
                        .clone(),
                    evaluation.historical().manifest().clone(),
                )
            });
        let prepared_accepted = match self.app.prepare_accepted_artifact_ingress(
            prepared_authority,
            envelope.to_account,
            envelope.from_account,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                let error = FriendPacketIngressError::from(error);
                if let Some((sender, sender_manifest)) = &freeze_sender
                    && error.contact_not_accepted()
                {
                    // Refused all the same: the sender's retry finds the contact accepted again
                    // and gets a durable receipt.
                    self.adopt_freeze_evidence_on_proof(envelope, sender, sender_manifest, now_ms);
                }
                return Err(error);
            }
        };
        // US-03 (`live_dm_rate.rs`): an accepted contact's live DM items are paced; the excess is
        // refused without a receipt and waits in its sender's outbox for a retry.
        if authenticated_sender.is_some()
            && peer_authored_dm_item(content)
            && !self.app.live_dm_rate.admit(
                envelope.to_account,
                envelope.from_account,
                u64::try_from(envelope.ciphertext.len()).unwrap_or(u64::MAX),
                tokio::time::Instant::now(),
            )
        {
            return Err(FriendPacketIngressError::LiveDmRateLimited);
        }
        let verified_packet = decrypt_verified_packet(
            &self.recipient,
            &self.recipient_manifest,
            prepared_accepted
                .authority()
                .evaluation()
                .historical()
                .manifest(),
            envelope,
            now_ms,
        )?;
        if content == SupportedFriendPacketContent::ProfileCard {
            let card = self
                .app
                .store()
                .inbox()
                .decode_profile_card_carrier(&verified_packet)?;
            self.cache_profile_card(envelope.to_account, &card, now_ms)?;
        }
        #[cfg(test)]
        crate::friend_test_hooks::reached(
            crate::friend_test_hooks::Keyed::BeforeStoreReceive,
            crate::friend_test_hooks::app(&self.app),
            &self.app,
        );
        // A message its sender wrote while the receiving account blocked it is never shown, not
        // even after the unblock (swarm finding, 2026-10-11): receipted and dropped, so neither
        // the sender's outbox nor a mailbox offers it again. The time is the sender's signed one.
        let dropped = peer_authored_dm_item(content)
            && self
                .app
                .store()
                .sent_while_blocked(
                    envelope.to_account,
                    envelope.from_account,
                    envelope.created_at_ms,
                )
                .map_err(hub_store::InboxStoreError::Store)?;
        if dropped {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                local = %crate::latency_trace::Short(envelope.to_account.as_bytes()),
                peer = %crate::latency_trace::Short(envelope.from_account.as_bytes()),
                "friend packet: written while its sender was blocked; receipted and dropped"
            );
        }
        let mut receipt_prepare_attempts = 0;
        let outcome = loop {
            receipt_prepare_attempts += 1;
            if let Some(receipt) = self
                .app
                .store()
                .inbox()
                .lookup_authoritative_receipt(&verified_packet)?
            {
                let verified_persisted_receipt =
                    verify_receipt_for_manifest(&receipt, &self.recipient_manifest)?;
                let duplicate_dispatch: Result<InboxReceiveOutcome, FriendPacketIngressError> =
                    self.app
                        .store()
                        .inbox()
                        .receive_authoritative_duplicate_with_prepared_accepted_artifact_ingress(
                            &verified_packet,
                            &prepared_accepted,
                            &verified_persisted_receipt,
                        )
                        .map_err(FriendPacketIngressError::from);
                match duplicate_dispatch {
                    Ok(outcome) => break outcome,
                    Err(FriendPacketIngressError::Inbox(
                        hub_store::InboxStoreError::PreparedReceiptStateChanged
                        | hub_store::InboxStoreError::MessageArchive(
                            hub_store::MessageArchiveStoreError::PreparedStateChanged,
                        ),
                    )) if receipt_prepare_attempts < MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS => {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            let receipt_seq = self
                .app
                .store()
                .inbox()
                .next_receipt_sequence(&verified_packet)?;
            let receipt = self
                .recipient
                .sign_receipt(ReceiptUnsigned {
                    version: WireVersion::new(),
                    delivery_id: envelope.delivery_id,
                    delivery_revision: envelope.delivery_revision,
                    packet_id: envelope.packet_id,
                    sender_account: envelope.from_account,
                    receiver_account: envelope.to_account,
                    receiving_device: self.recipient.device_id(),
                    receiving_device_generation: self.recipient.generation(),
                    recipient_manifest_id: envelope.recipient_manifest_id,
                    receipt_seq,
                    status: ReceiptStatus::RECEIVED,
                    received_at_ms: now_ms,
                    ext: ReceiptUnsignedExt::owed_to(
                        envelope.from_device,
                        envelope.from_device_generation,
                    ),
                })
                .map_err(FriendPacketIngressError::LocalReceiptCrypto)?;
            let receipt = verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
                .map_err(FriendPacketIngressError::LocalReceiptCrypto)?;
            let expected_envelope = envelope.clone();
            let build_receipt = move |context: hub_store::InboxReceiveContext<'_>| {
                if context.envelope != &expected_envelope || context.receipt_seq != receipt_seq {
                    return Err(hub_store::InboxStoreError::PreparedReceiptStateChanged);
                }
                Ok(receipt)
            };
            let dispatch: Result<InboxReceiveOutcome, FriendPacketIngressError> = (|| {
                let inbox = self.app.store().inbox();
                // One store entry point per content kind, each with the packet, its authority and
                // the receipt; `$arg`s are what that kind needs besides.
                macro_rules! receive {
                    ($method:ident $(, $arg:expr)*) => {
                        inbox.$method(
                            &verified_packet,
                            &prepared_accepted,
                            $($arg,)*
                            build_receipt,
                        )?
                    };
                }
                // A Yapp update written during the block is not dropped here: the store judges it
                // out in its author's sequence, so the author's later updates do not wait for it.
                if dropped && content != SupportedFriendPacketContent::DirectMessageAppUpdate {
                    return Ok(receive!(receive_dropped_with_prepared_authority));
                }
                Ok(match content {
                    // Review H3: a DM of a known kind whose body carries a critical part this
                    // build does not know is receipted and parked, as on the mailbox path.
                    SupportedFriendPacketContent::DirectMessage
                    | SupportedFriendPacketContent::DirectMessageAttachments
                    | SupportedFriendPacketContent::DirectMessageGif
                    | SupportedFriendPacketContent::DirectMessageEdit
                    | SupportedFriendPacketContent::DirectMessageDelete
                    | SupportedFriendPacketContent::DirectMessageReaction
                    | SupportedFriendPacketContent::DirectMessagePin
                        if hub_store::direct_message_body_has_unknown(
                            envelope.content_type.as_str(),
                            verified_packet.plaintext(),
                        )
                        .unwrap_or(false) =>
                    {
                        receive!(receive_unknown_content_with_prepared_authority, now_ms)
                    }
                    // Y7 (review 5.10): an app update with a critical field this build does not
                    // know is receipted and parked like an unknown content type, so a build
                    // that knows it applies it later; it is never rejected as malformed.
                    SupportedFriendPacketContent::DirectMessageAppUpdate
                        if matches!(
                            hub_core::codec::decode_canonical_body::<
                                hub_core::webxdc::DirectMessageAppUpdate,
                            >(verified_packet.plaintext()),
                            Err(hub_core::codec::CanonicalWireError::Unknown(_))
                        ) =>
                    {
                        receive!(receive_unknown_content_with_prepared_authority, now_ms)
                    }
                    // P-MULTI-DEVICE-DM, D4: an edit or delete changes the archived DM it names,
                    // or waits for it.
                    SupportedFriendPacketContent::DirectMessage
                    | SupportedFriendPacketContent::DirectMessageAttachments
                    | SupportedFriendPacketContent::DirectMessageGif
                    | SupportedFriendPacketContent::DirectMessageEdit
                    | SupportedFriendPacketContent::DirectMessageDelete
                    | SupportedFriendPacketContent::DirectMessageReaction
                    | SupportedFriendPacketContent::DirectMessagePin
                    | SupportedFriendPacketContent::DirectMessagePoll
                    | SupportedFriendPacketContent::DirectMessagePollVote
                    | SupportedFriendPacketContent::DirectMessagePollEnd => receive!(
                        receive_direct_message_with_prepared_authority,
                        &self.recipient,
                        now_ms,
                        &mut OsEntropy
                    ),
                    // Note 33, S3: kept in the mini app instance store, never as a DM row.
                    SupportedFriendPacketContent::DirectMessageAppUpdate => {
                        receive!(
                            receive_app_update_with_prepared_authority,
                            &self.recipient,
                            now_ms
                        )
                    }
                    SupportedFriendPacketContent::ProfileCard => {
                        receive!(receive_profile_card_with_prepared_authority)
                    }
                    // #58: a friend's ask for this account's card keeps nothing; it is
                    // answered below once its receipt is committed.
                    SupportedFriendPacketContent::ProfileCardRequest => {
                        receive!(receive_dropped_with_prepared_authority)
                    }
                    // A friend's removal cutoffs keep nothing of the packet: they are adopted
                    // into the pair document below, once the receipt is committed.
                    SupportedFriendPacketContent::RelationshipFreezeEvidence => {
                        receive!(receive_dropped_with_prepared_authority)
                    }
                    // #182: the prompt row commits with the receipt. The flood guard runs after
                    // the accepted-contact and signature gates, before the row is planned.
                    SupportedFriendPacketContent::DmHistoryShareRequest => {
                        let row = if self.app.dm_history_share_rate.admit(
                            envelope.to_account,
                            envelope.from_account,
                            tokio::time::Instant::now(),
                        ) {
                            match crate::dm_history_share::plan_request(
                                &self.app,
                                envelope.to_account,
                                envelope.from_account,
                                envelope.from_device,
                                envelope.from_device_generation,
                                verified_packet.plaintext(),
                                now_ms,
                            ) {
                                Ok(row) => row,
                                Err(error) => {
                                    tracing::info!(
                                        %error,
                                        "DM history share: a request was refused"
                                    );
                                    None
                                }
                            }
                        } else {
                            tracing::info!(
                                peer = %crate::latency_trace::Short(
                                    envelope.from_account.as_bytes()
                                ),
                                "DM history share: a request was dropped at the flood guard"
                            );
                            None
                        };
                        receive!(
                            receive_dm_history_share_request_with_prepared_authority,
                            row,
                            now_ms
                        )
                    }
                    // A grant is judged against the friend's current manifest only: a signer
                    // the friend has removed cannot still approve with its old entry. Its row
                    // commits with the receipt.
                    SupportedFriendPacketContent::DmHistoryShareGrant => {
                        let evaluation = prepared_accepted.authority().evaluation();
                        let row = if let Some(current) = evaluation.current() {
                            match crate::dm_history_share::plan_grant(
                                &self.app,
                                envelope.to_account,
                                self.recipient.device_id(),
                                self.recipient.generation(),
                                envelope.from_account,
                                current.manifest(),
                                verified_packet.plaintext(),
                                now_ms,
                            ) {
                                Ok(crate::dm_history_share::GrantOutcome::Ready(row)) => Some(*row),
                                Ok(_) => None,
                                Err(error) => {
                                    tracing::info!(
                                        %error,
                                        "DM history share: a grant was refused"
                                    );
                                    None
                                }
                            }
                        } else {
                            tracing::info!(
                                peer = %crate::latency_trace::Short(
                                    envelope.from_account.as_bytes()
                                ),
                                "DM history share: a grant without a current signer manifest was dropped"
                            );
                            None
                        };
                        receive!(receive_dm_history_share_grant_with_prepared_authority, row)
                    }
                    // P-ACCOUNT-BACKUP restore locators: the friend's grant is kept in the
                    // receipt's own commit.
                    SupportedFriendPacketContent::RestoreRendezvousGrant => receive!(
                        receive_restore_rendezvous_grant_with_prepared_authority,
                        &self.recipient,
                        &mut OsEntropy
                    ),
                    // Bot owners: kept nowhere here; handed on once the receipt commits.
                    SupportedFriendPacketContent::BotPair
                    | SupportedFriendPacketContent::BotOwnerGrant
                    | SupportedFriendPacketContent::BotControl
                    | SupportedFriendPacketContent::BotControlReply => {
                        receive!(receive_dropped_with_prepared_authority)
                    }
                    SupportedFriendPacketContent::AudioOffer => {
                        receive!(receive_audio_offer_with_prepared_authority, now_ms)
                    }
                    SupportedFriendPacketContent::AudioAccept => {
                        receive!(receive_audio_accept_with_prepared_authority, now_ms)
                    }
                    SupportedFriendPacketContent::AudioReject => {
                        receive!(receive_audio_reject_with_prepared_authority, now_ms)
                    }
                    SupportedFriendPacketContent::AudioStop => {
                        receive!(receive_audio_stop_with_prepared_authority, now_ms)
                    }
                    // P-FORWARD-COMPAT D9: receipted, so the sender's outbox completes, and
                    // parked for a build that knows it.
                    SupportedFriendPacketContent::Unknown => {
                        receive!(receive_unknown_content_with_prepared_authority, now_ms)
                    }
                    SupportedFriendPacketContent::Opaque => {
                        receive!(
                            receive_from_accepted_contact_with_prepared_accepted_artifact_ingress
                        )
                    }
                })
            })();
            match dispatch {
                Ok(outcome) => break outcome,
                Err(FriendPacketIngressError::Inbox(
                    hub_store::InboxStoreError::PreparedReceiptStateChanged
                    | hub_store::InboxStoreError::MessageArchive(
                        hub_store::MessageArchiveStoreError::PreparedStateChanged,
                    ),
                )) if receipt_prepare_attempts < MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS => continue,
                Err(error) => return Err(error),
            }
        };
        // Test round #13/#14: the packet moved the sender's governance (a device this one did
        // not know yet, say). Route reconcile refreshes the sender's stored card and routes now,
        // not at the next start.
        if prepared_accepted.authority().peer_delta().is_some() {
            self.app
                .notify_network_route_peer_changed(envelope.to_account, envelope.from_account);
        }
        // #182: the row committed with the receipt; let every surface re-read it.
        if outcome.kind == InboxReceiveKind::NewDelivery
            && !dropped
            && matches!(
                content,
                SupportedFriendPacketContent::DmHistoryShareRequest
                    | SupportedFriendPacketContent::DmHistoryShareGrant
            )
        {
            let _ = self.app.publish_state_invalidation(
                envelope.to_account,
                [crate::StateInvalidationScope::DmHistoryShare {
                    peer_account_id: envelope.from_account,
                }],
            );
        }
        // The receipt's commit merged the friend's governance carrying the removal.
        if content == SupportedFriendPacketContent::RelationshipFreezeEvidence
            && let Err(error) = crate::relationship_freeze_evidence::adopt_payload(
                &self.app,
                envelope.to_account,
                envelope.from_account,
                None,
                verified_packet.plaintext(),
            )
        {
            tracing::info!(%error, "removal cutoffs: a friend's lane cutoffs were refused");
        }
        if crate::message_history::is_direct_message_packet(envelope) && !dropped {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                local = %crate::latency_trace::Short(envelope.to_account.as_bytes()),
                peer = %crate::latency_trace::Short(envelope.from_account.as_bytes()),
                admission = ?outcome.kind,
                "dm receive: admitted and receipt persisted"
            );
        }
        // The receipt's commit wrote the packet's activity row (P-ACCOUNT-LOG AL2), and a DM's
        // message, its edit or delete, or the placeholder row of one this build does not know.
        if outcome.kind == InboxReceiveKind::NewDelivery && !dropped {
            if content == SupportedFriendPacketContent::DirectMessageDelete {
                // A deleted DM's files lose their pins unless another DM names them.
                self.app.request_dm_pin_cleanup();
            }
            if content == SupportedFriendPacketContent::DirectMessageAppUpdate
                && let Ok(update) = hub_core::codec::decode_canonical_body::<
                    hub_core::webxdc::DirectMessageAppUpdate,
                >(verified_packet.plaintext())
            {
                self.app
                    .publish_webxdc_update(envelope.to_account, &update.instance);
            }
            if content == SupportedFriendPacketContent::ProfileCardRequest {
                self.app.answer_profile_card_request(envelope.from_account);
            }
            if let Some(kind) = crate::bot_owner::BotOwnerPacketKind::of(content) {
                self.app
                    .publish_bot_owner_packet(crate::bot_owner::BotOwnerPacket {
                        local_account: envelope.to_account,
                        peer_account: envelope.from_account,
                        peer_device: envelope.from_device,
                        kind,
                        plaintext: verified_packet.plaintext().to_vec(),
                        received_at_ms: now_ms,
                    });
            }
            let shows_row = match content {
                SupportedFriendPacketContent::DirectMessage
                | SupportedFriendPacketContent::DirectMessageAttachments
                | SupportedFriendPacketContent::DirectMessageEdit
                | SupportedFriendPacketContent::DirectMessageDelete
                | SupportedFriendPacketContent::DirectMessageReaction => true,
                SupportedFriendPacketContent::DirectMessagePin
                | SupportedFriendPacketContent::DirectMessageAppUpdate => false,
                SupportedFriendPacketContent::Unknown => {
                    crate::supported_friend_content::shows_placeholder(
                        envelope.content_type.as_str(),
                    )
                }
                _ => false,
            };
            let conversation = (shows_row
                || matches!(
                    content,
                    SupportedFriendPacketContent::DirectMessagePin
                        | SupportedFriendPacketContent::DirectMessagePoll
                        | SupportedFriendPacketContent::DirectMessagePollVote
                        | SupportedFriendPacketContent::DirectMessagePollEnd
                ))
            .then_some(StateInvalidationScope::Conversation {
                peer_account_id: envelope.from_account,
            });
            let pins = (content == SupportedFriendPacketContent::DirectMessagePin)
                .then_some(StateInvalidationScope::DmHistory);
            let _ = self.app.publish_state_invalidation(
                envelope.to_account,
                conversation
                    .into_iter()
                    .chain(pins)
                    .chain([StateInvalidationScope::Activity]),
            );
        }
        self.prepare_durable_receipt(outcome.receipt)
    }

    /// Admits the removal cutoffs `envelope` carries from a friend this device no longer holds
    /// as an accepted contact, on the proof alone, when the pair still stands
    /// ([`HubApp::freeze_evidence_bypass_allowed`]): decrypted under the sender manifest its
    /// verified authority names; the sender's root-verified `sender` governance is merged only
    /// once a lane has proved its head against it.
    fn adopt_freeze_evidence_on_proof(
        &self,
        envelope: &hub_core::packet::PacketEnvelope,
        sender: &ValidatedGovernanceClosure,
        sender_manifest: &DeviceManifest,
        now_ms: u64,
    ) {
        // Decided before any decryption, merge or reduction: a removed, blocked or never
        // accepted account, or one retried within the window, gets nothing done.
        if !self
            .app
            .freeze_evidence_bypass_allowed(envelope.to_account, envelope.from_account)
        {
            tracing::debug!(
                peer = %crate::latency_trace::Short(envelope.from_account.as_bytes()),
                "removal cutoffs: not admitted on proof from an account with no standing friendship"
            );
            return;
        }
        let adopted = decrypt_verified_packet(
            &self.recipient,
            &self.recipient_manifest,
            sender_manifest,
            envelope,
            now_ms,
        )
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })
        .and_then(|verified| {
            crate::relationship_freeze_evidence::adopt_payload(
                &self.app,
                envelope.to_account,
                envelope.from_account,
                Some(sender),
                verified.plaintext(),
            )
        });
        if let Err(error) = adopted {
            tracing::info!(%error, "removal cutoffs: a friend's lane cutoffs were refused");
        }
    }

    /// Plan slice S47a: caches the profile card a stored packet carried --
    /// a capacity failure is retryable before the packet's receipt is committed.
    /// A card that is stale, of a contact no longer accepted, or
    /// that does not verify against the contact's current route is dropped;
    /// a new one refreshes the account projection, whose contacts show it.
    fn cache_profile_card(
        &self,
        local_account: hub_core::ids::AccountId,
        card: &ProfileCard,
        now_ms: u64,
    ) -> Result<(), FriendPacketIngressError> {
        match self
            .app
            .profile_search()
            .cache_peer_profile_card(local_account, card, now_ms)
        {
            Ok(ProfileCachePutOutcome::Inserted | ProfileCachePutOutcome::Updated) => {
                self.app.notify_contact_profiles_changed(local_account);
            }
            Ok(ProfileCachePutOutcome::AlreadyPresent) => {}
            Err(crate::ProfileSearchError::ProfileCache(
                hub_store::ProfileCacheStoreError::QuotaExceeded,
            )) => {
                // Keep the durable packet, but withhold completion so a recoverable capacity
                // failure is retried rather than silently losing the only profile publication.
                return Err(FriendPacketIngressError::ProfileCacheCapacity);
            }
            Err(error) => {
                tracing::debug!(?error, "friend profile card: the card was not cached");
            }
        }
        Ok(())
    }

    fn prepare_durable_receipt(
        &self,
        receipt: hub_core::receipt::Receipt,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let receipt_authority = self
            .app
            .prepare_receipt_authority(&receipt, &self.recipient)?;
        let receipt = ReceiptBody {
            version: WireVersion::new(),
            authority: receipt_authority.carrier,
            receipt,
        };
        receipt
            .validate_shape()
            .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)?;
        Ok(PreparedFriendReceipt {
            body: receipt,
            authority_plan: receipt_authority.page_plan,
        })
    }

    fn record_diagnostic(
        &self,
        occurred_at_ms: u64,
        byte_count: u64,
        result: &Result<PreparedFriendReceipt, FriendPacketIngressError>,
    ) {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Inbound,
            protocol: LocalDiagnosticProtocol::FriendPacket,
            outcome: if result.is_ok() {
                LocalDiagnosticOutcome::Accepted
            } else {
                LocalDiagnosticOutcome::Rejected
            },
            byte_count,
            provider_detail: None,
        };
        let activity = self.app.activity();
        let account_id = self.recipient_manifest.id_body.account_id;
        let _ = match result {
            Ok(_) => activity.record_local_diagnostic(account_id, occurred_at_ms, observation),
            Err(error) => activity.record_friend_packet_rejection(
                account_id,
                occurred_at_ms,
                observation,
                error.diagnostic_failure(),
            ),
        };
    }
}

#[cfg(test)]
mod live_notice_budget_tests {
    use super::*;

    #[test]
    fn one_peer_is_capped_at_the_per_minute_budget_and_another_keeps_its_own() {
        let budget = LiveNoticeIngress::default();
        let peer = hub_core::ids::IrohEndpointId::from_bytes([1; 32]);
        let other = hub_core::ids::IrohEndpointId::from_bytes([2; 32]);
        let now = std::time::Instant::now();
        for _ in 0..LIVE_NOTICE_MAX_PER_MINUTE {
            assert!(budget.admit_endpoint(peer, now));
        }
        assert!(!budget.admit_endpoint(peer, now));
        assert!(
            budget.admit_endpoint(other, now),
            "each peer has its own budget"
        );
        assert!(budget.admit_endpoint(peer, now + std::time::Duration::from_secs(60)));
    }

    #[test]
    fn the_peer_book_evicts_its_oldest_entry_for_a_new_peer() {
        let budget = LiveNoticeIngress::default();
        let start = std::time::Instant::now();
        for index in 0..LIVE_NOTICE_PEERS {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
            assert!(budget.admit_endpoint(
                hub_core::ids::IrohEndpointId::from_bytes(bytes),
                start + std::time::Duration::from_millis(index as u64)
            ));
        }
        let mut bytes = [0; 32];
        bytes[31] = 1;
        let fresh = hub_core::ids::IrohEndpointId::from_bytes(bytes);
        assert!(budget.admit_endpoint(fresh, start + std::time::Duration::from_secs(1)));
        let peers = budget.peers.lock().unwrap();
        assert!(peers.len() <= LIVE_NOTICE_PEERS);
        assert!(peers.contains_key(&fresh));
        let oldest = hub_core::ids::IrohEndpointId::from_bytes([0; 32]);
        assert!(!peers.contains_key(&oldest), "the oldest entry made room");
    }

    #[test]
    fn one_account_is_capped_across_all_its_endpoints() {
        let budget = LiveNoticeIngress::default();
        let account = hub_core::ids::AccountId::from_bytes([7; 32]);
        let now = std::time::Instant::now();
        for _ in 0..LIVE_NOTICE_MAX_PER_MINUTE {
            assert!(budget.admit_account(account, now));
        }
        assert!(!budget.admit_account(account, now));
        let other = hub_core::ids::AccountId::from_bytes([8; 32]);
        assert!(budget.admit_account(other, now));
    }
}

impl FriendPacketService for FriendPacketIngress {
    fn allow_positive_receipt(&self) -> bool {
        crate::run_store_work(|| {
            matches!(
                crate::mailbox::receipts::receipt_emission_enabled(
                    self.app.store(),
                    self.recipient_manifest.id_body.account_id,
                ),
                Ok(true)
            )
        })
    }
    fn admit_live_notice(&self, peer: AuthenticatedTransportPeer, kind: LiveNoticeKind) -> bool {
        if kind == LiveNoticeKind::AppRealtime {
            return true;
        }
        if kind == LiveNoticeKind::Poke
            && !self
                .app
                .live_notices
                .poke_endpoint_admitted(peer.endpoint_id(), std::time::Instant::now())
        {
            return false;
        }
        if !self
            .app
            .live_notices
            .admit_endpoint(peer.endpoint_id(), std::time::Instant::now())
        {
            return false;
        }
        kind != LiveNoticeKind::Poke || self.app.dm_poke.accepts_pokes(self.poke_epoch)
    }

    async fn handle_typing(
        &self,
        peer: AuthenticatedTransportPeer,
        body: hub_core::dm_typing::DmTypingNotice,
    ) -> Result<(), FriendPacketServiceError> {
        let at = tokio::time::Instant::now();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        // The typing CPU lane (one running, one queued, apart from account sync)
        // admits BEFORE captures. Its permit moves INSIDE run_until's actual
        // non-abortable closure and survives every caller timeout/cancellation.
        let admission = self
            .app
            .typing_cpu_lane
            .admit(deadline)
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("typing authority capacity unavailable")
            })?;
        let app = Arc::clone(&self.app);
        let device = crate::dm_typing::LocalTypingBinding::from_device(&self.recipient);
        let epoch = self.typing_epoch;
        admission
            .run_until(deadline, move || {
                if std::time::Instant::now() >= deadline {
                    return Err(crate::DmTypingError::Closed);
                }
                app.receive_dm_typing(epoch, device, peer.endpoint_id(), &body, at)
            })
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("typing authority work did not complete")
            })?
            .map_err(|_| {
                FriendPacketServiceError::Rejected("typing contact or owner is no longer current")
            })
    }
    async fn handle_poke(
        &self,
        peer: AuthenticatedTransportPeer,
        body: hub_core::dm_poke::DmPokeNotice,
    ) -> Result<(), FriendPacketServiceError> {
        let at = tokio::time::Instant::now();
        if !self.app.precheck_dm_poke(
            self.recipient_manifest.id_body.account_id,
            body.unsigned.from_account,
            at,
        ) {
            tracing::debug!("dm poke: a muted, cooling or over-budget friend's poke was dropped");
            return Ok(());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let admission = self
            .app
            .typing_cpu_lane
            .admit(deadline)
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("poke authority capacity unavailable")
            })?;
        let app = Arc::clone(&self.app);
        let device = crate::dm_typing::LocalTypingBinding::from_device(&self.recipient);
        let epoch = self.poke_epoch;
        let now_ms = (self.clock)();
        let result = admission
            .run_until(deadline, move || {
                if std::time::Instant::now() >= deadline {
                    return Err(crate::DmPokeError::Closed);
                }
                app.receive_dm_poke(epoch, device, peer.endpoint_id(), &body, at, now_ms)
            })
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("poke authority work did not complete")
            })?;
        match result {
            Ok(()) => Ok(()),
            Err(error) => {
                if matches!(
                    error,
                    crate::DmPokeError::Typing(_) | crate::DmPokeError::Authority
                ) {
                    self.app.live_notices.record_poke_authority_failure(
                        peer.endpoint_id(),
                        std::time::Instant::now(),
                    );
                }
                Err(FriendPacketServiceError::Rejected(
                    "poke contact or owner is no longer current",
                ))
            }
        }
    }

    async fn handle_app_realtime(
        &self,
        peer: AuthenticatedTransportPeer,
        frame: hub_core::webxdc_realtime::DmAppRealtimeFrame,
    ) -> Result<(), FriendPacketServiceError> {
        // Note 33, S7: a realtime frame takes the typing CPU lane's authority
        // checks; when the lane is busy the frame is dropped, never queued.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let admission = self
            .app
            .typing_cpu_lane
            .admit(deadline)
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("realtime authority capacity unavailable")
            })?;
        let app = Arc::clone(&self.app);
        let device = crate::dm_typing::LocalTypingBinding::from_device(&self.recipient);
        let epoch = self.typing_epoch;
        admission
            .run_until(deadline, move || {
                if std::time::Instant::now() >= deadline {
                    return Err(crate::DmTypingError::Closed);
                }
                app.receive_dm_app_realtime(epoch, device, peer.endpoint_id(), frame)
            })
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("realtime authority work did not complete")
            })?
            .map(|_| ())
            .map_err(|_| {
                FriendPacketServiceError::Rejected("realtime contact or owner is no longer current")
            })
    }
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketServiceError> {
        // LOW-5 (TH-32): the packet's work runs within the protocol's work permits.
        let _work = self
            .app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::FriendPacket)
            .await
            .ok_or(FriendPacketServiceError::Rejected("responder is closing"))?;
        // Store, crypto and fsync work leaves the async worker's other tasks to the pool.
        crate::run_store_work(|| {
            let receipt = self
                .receive_with_finalized_authority(peer, body, &authority)
                .map_err(|error| FriendPacketServiceError::Rejected(error.service_rejection()))?;
            if receipt.body.receipt.unsigned.status == ReceiptStatus::RECEIVED
                && !matches!(
                    crate::mailbox::receipts::receipt_emission_enabled(
                        self.app.store(),
                        self.recipient_manifest.id_body.account_id,
                    ),
                    Ok(true)
                )
            {
                return Err(FriendPacketServiceError::ReceiptSuppressed);
            }
            Ok(receipt)
        })
    }
}

/// Whether `content` is something its sender wrote on the DM side -- a DM, a reply, files, an
/// edit, a reaction, a delete for everyone or a mini app update -- which a block keeps from ever
/// taking effect (PM-16: a delete too, so a DM written before the block is not taken away by one
/// written during it; review H1: an update too, so a blocked friend cannot keep writing into an
/// app shared before the block). The live DM pace applies to all of them. A call, a stream or a
/// profile card written during a block has expired or been replaced since.
fn peer_authored_dm_item(content: SupportedFriendPacketContent) -> bool {
    matches!(
        content,
        SupportedFriendPacketContent::DirectMessage
            | SupportedFriendPacketContent::DirectMessageAttachments
            | SupportedFriendPacketContent::DirectMessageEdit
            | SupportedFriendPacketContent::DirectMessageReaction
            | SupportedFriendPacketContent::DirectMessagePin
            | SupportedFriendPacketContent::DirectMessageDelete
            | SupportedFriendPacketContent::DirectMessageAppUpdate
            | SupportedFriendPacketContent::DirectMessagePoll
            | SupportedFriendPacketContent::DirectMessagePollVote
            | SupportedFriendPacketContent::DirectMessagePollEnd
    )
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| {
            u64::try_from(value.as_millis()).unwrap_or(u64::MAX)
        })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketIngressError {
    #[error("profile cache capacity is exhausted; retry after contact metadata is reclaimed")]
    ProfileCacheCapacity,
    /// US-03: the contact's live DM bucket is empty; its sender retries later.
    #[error("the contact's live DM rate is exhausted; retry later")]
    LiveDmRateLimited,
    #[error("friend packet content is unsupported")]
    UnsupportedFriendPacketContent,
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Outer(#[from] hub_core::friend::FriendCarrierError),
    #[error(transparent)]
    RemoteCrypto(#[from] hub_crypto::CryptoError),
    #[error("local receipt preparation failed: {0}")]
    LocalReceiptCrypto(hub_crypto::CryptoError),
    #[error("durable persisted receipt verification failed: {0}")]
    PersistedReceiptCrypto(hub_crypto::CryptoError),
    #[error("mailbox redelivery reuses a packet id with different immutable envelope bytes")]
    PersistedPacketConflict,
    #[error("durable persisted receipt lookup failed: {0}")]
    PersistedReceiptLookup(Box<hub_store::InboxStoreError>),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Inbox(#[from] hub_store::InboxStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    ArtifactAuthority(#[from] hub_store::ArtifactAuthorityIngressPrepareError),
    #[error(transparent)]
    ArtifactGovernance(#[from] hub_viewbase::ValidatedArtifactGovernanceError),
    #[error(transparent)]
    HistoricalArtifactGovernance(#[from] hub_viewbase::ValidatedHistoricalArtifactGovernanceError),
    #[error("historical packet authorship validation failed: {0}")]
    HistoricalArtifactAuthority(hub_viewbase::ArtifactAuthorityEvaluationError),
    #[error(transparent)]
    AcceptedArtifactIngress(#[from] crate::PrepareAcceptedArtifactIngressError),
    #[error(transparent)]
    PreparedReceiptAuthority(#[from] crate::PreparedReceiptAuthorityError),
    #[error("local recipient device is not active in proved manifest")]
    RecipientDeviceInactive,
    #[error("local recipient keys do not match proved manifest")]
    RecipientKeyMismatch,
    #[error("sender device is not active in proved manifest")]
    SenderDeviceInactive,
    #[error("locally trusted sender authority is unavailable")]
    SenderAuthorityUnavailable,
    #[error("locally trusted sender authority requires refresh")]
    SenderAuthorityRefreshRequired,
    #[error("locally trusted sender authority does not reduce to a valid current manifest")]
    SenderAuthorityInvalid,
    #[error("friend packet sender manifest is not the locally trusted current manifest")]
    SenderManifestNotCurrent,
    #[error("sender device is not active in the locally trusted current manifest")]
    CurrentSenderDeviceInactive,
    #[error("proved sender device entry does not match locally trusted current authority")]
    SenderDeviceAuthorityMismatch,
    #[error("authenticated Iroh peer does not match sender device route")]
    DeviceRouteMismatch,
    #[error("current peer governance is unavailable for provider claim admission")]
    PeerGovernanceUnavailable,
    #[error("generated receipt carrier is invalid")]
    InvalidReceiptCarrier,
    #[error(transparent)]
    LocalAuthority(#[from] crate::ManifestAuthorityError),
}

impl From<crate::supported_friend_content::UnsupportedFriendPacketContent>
    for FriendPacketIngressError
{
    fn from(_: crate::supported_friend_content::UnsupportedFriendPacketContent) -> Self {
        Self::UnsupportedFriendPacketContent
    }
}

impl FriendPacketIngressError {
    /// What the sending device is told. A packet from a peer this device does not hold as an
    /// accepted contact is mostly early, not forged: between new friends it can arrive before
    /// the acceptance does, or reach a sibling before that sibling learns the contact from the
    /// device that accepted. So can one that lands while this device publishes a contact
    /// change. The sender's retry or another device of this account takes it.
    /// Whether the packet was refused only because its sender is not an accepted contact here.
    fn contact_not_accepted(&self) -> bool {
        matches!(
            self,
            Self::AcceptedArtifactIngress(crate::PrepareAcceptedArtifactIngressError::Store(error))
                if matches!(
                    error.as_ref(),
                    hub_store::PreparedAcceptedArtifactIngressError::ContactNotAccepted
                )
        )
    }

    /// Whether the packet may have been refused only because this device holds an older
    /// manifest of its sender's account: a sender-authority, manifest-proof or device-route
    /// refusal of an accepted contact.
    fn sender_authority_may_be_stale(&self) -> bool {
        matches!(
            self.diagnostic_failure(),
            LocalDiagnosticFriendPacketFailure::SenderAuthority
                | LocalDiagnosticFriendPacketFailure::ManifestProof
                | LocalDiagnosticFriendPacketFailure::DeviceRoute
        ) && !self.contact_not_accepted()
    }

    fn service_rejection(&self) -> &'static str {
        const INVALID: &str = "invalid or unauthorized friend packet";
        const CHANGING: &str = "this device's contacts were changing while it took the packet";
        if matches!(self, Self::LiveDmRateLimited) {
            return "the sender's DMs arrive faster than this device takes them; retry later";
        }
        let Self::AcceptedArtifactIngress(error) = self else {
            return INVALID;
        };
        let evidence = match error {
            crate::PrepareAcceptedArtifactIngressError::Store(error) => match error.as_ref() {
                hub_store::PreparedAcceptedArtifactIngressError::ContactNotAccepted => {
                    return "the sender is not an accepted contact on this device yet";
                }
                hub_store::PreparedAcceptedArtifactIngressError::AccountEvidenceCasChanged => {
                    return CHANGING;
                }
                hub_store::PreparedAcceptedArtifactIngressError::Evidence(evidence) => evidence,
                _ => return INVALID,
            },
            crate::PrepareAcceptedArtifactIngressError::Evidence(evidence) => evidence,
            crate::PrepareAcceptedArtifactIngressError::Publication(_) => return INVALID,
        };
        match evidence {
            hub_store::AccountViewEvidenceStoreError::PublicationInFlight => CHANGING,
            _ => INVALID,
        }
    }

    const fn diagnostic_failure(&self) -> LocalDiagnosticFriendPacketFailure {
        match self {
            Self::Outer(_) => LocalDiagnosticFriendPacketFailure::Carrier,
            Self::LocalAuthority(_) => LocalDiagnosticFriendPacketFailure::LocalAuthority,
            Self::SenderDeviceInactive => LocalDiagnosticFriendPacketFailure::ManifestProof,
            Self::PeerGovernance(_)
            | Self::ArtifactAuthority(_)
            | Self::ArtifactGovernance(_)
            | Self::HistoricalArtifactGovernance(_)
            | Self::HistoricalArtifactAuthority(_)
            | Self::AcceptedArtifactIngress(_)
            | Self::SenderAuthorityUnavailable
            | Self::SenderAuthorityRefreshRequired
            | Self::SenderAuthorityInvalid
            | Self::SenderManifestNotCurrent
            | Self::CurrentSenderDeviceInactive
            | Self::SenderDeviceAuthorityMismatch
            | Self::PeerGovernanceUnavailable => {
                LocalDiagnosticFriendPacketFailure::SenderAuthority
            }
            Self::DeviceRouteMismatch => LocalDiagnosticFriendPacketFailure::DeviceRoute,
            Self::RemoteCrypto(_) => LocalDiagnosticFriendPacketFailure::PacketCrypto,
            Self::LocalReceiptCrypto(_)
            | Self::PersistedReceiptCrypto(_)
            | Self::PersistedReceiptLookup(_) => LocalDiagnosticFriendPacketFailure::Receipt,
            Self::PersistedPacketConflict => LocalDiagnosticFriendPacketFailure::Carrier,
            Self::FriendIngress(error) => friend_ingress_diagnostic_failure(error),
            Self::UnsupportedFriendPacketContent | Self::Canonical(_) => {
                LocalDiagnosticFriendPacketFailure::Payload
            }
            Self::Inbox(_) | Self::ProfileCacheCapacity | Self::LiveDmRateLimited => {
                LocalDiagnosticFriendPacketFailure::DurableIngress
            }
            Self::RecipientDeviceInactive
            | Self::RecipientKeyMismatch
            | Self::PreparedReceiptAuthority(_) => {
                LocalDiagnosticFriendPacketFailure::LocalAuthority
            }
            Self::InvalidReceiptCarrier => LocalDiagnosticFriendPacketFailure::Receipt,
        }
    }
}

/// #210: a packet refused for its sender's authority names its exact reason in the log, so a
/// real-device report shows which check refused it, not only the diagnostics family count.
fn log_sender_authority_refusal(
    sender: hub_core::ids::AccountId,
    result: &Result<PreparedFriendReceipt, FriendPacketIngressError>,
) {
    if let Err(error) = result
        && matches!(
            error.diagnostic_failure(),
            LocalDiagnosticFriendPacketFailure::SenderAuthority
        )
    {
        tracing::info!(
            peer = %crate::latency_trace::Short(sender.as_bytes()),
            %error,
            "friend packet: refused for its sender's authority"
        );
    }
}

const fn friend_ingress_diagnostic_failure(
    error: &crate::FriendIngressError,
) -> LocalDiagnosticFriendPacketFailure {
    match error {
        crate::FriendIngressError::Outer(_) | crate::FriendIngressError::WrongCarrier => {
            LocalDiagnosticFriendPacketFailure::Carrier
        }
        crate::FriendIngressError::Governance(_)
        | crate::FriendIngressError::Manifest(_)
        | crate::FriendIngressError::Catalog(_)
        | crate::FriendIngressError::AuthorityShape(_)
        | crate::FriendIngressError::ManifestNotCurrent
        | crate::FriendIngressError::SenderDeviceInactive => {
            LocalDiagnosticFriendPacketFailure::ManifestProof
        }
        crate::FriendIngressError::LocalAuthority(_)
        | crate::FriendIngressError::PreparedReceiptAuthority(_)
        | crate::FriendIngressError::AccountView(_) => {
            LocalDiagnosticFriendPacketFailure::LocalAuthority
        }
        crate::FriendIngressError::PeerGovernance(_)
        | crate::FriendIngressError::ArtifactAuthority(_)
        | crate::FriendIngressError::ArtifactGovernance(_)
        | crate::FriendIngressError::HistoricalArtifactGovernance(_)
        | crate::FriendIngressError::PeerAuthorityUnavailable => {
            LocalDiagnosticFriendPacketFailure::SenderAuthority
        }
        crate::FriendIngressError::DeviceRouteMismatch => {
            LocalDiagnosticFriendPacketFailure::DeviceRoute
        }
        crate::FriendIngressError::RemoteCrypto(_)
        | crate::FriendIngressError::HistoricalArtifactAuthority(_) => {
            LocalDiagnosticFriendPacketFailure::PacketCrypto
        }
        crate::FriendIngressError::PersistedReceiptCrypto(_) => {
            LocalDiagnosticFriendPacketFailure::Receipt
        }
        crate::FriendIngressError::PersistedReceiptLookup(_) => {
            LocalDiagnosticFriendPacketFailure::DurableIngress
        }
        crate::FriendIngressError::PersistedPacketConflict => {
            LocalDiagnosticFriendPacketFailure::Carrier
        }
        crate::FriendIngressError::Canonical(_)
        | crate::FriendIngressError::Payload(_)
        | crate::FriendIngressError::HubCard(_)
        | crate::FriendIngressError::BootstrapHubCard(_)
        | crate::FriendIngressError::Lane(_)
        | crate::FriendIngressError::PublicationBuild(_)
        | crate::FriendIngressError::Limit(_)
        | crate::FriendIngressError::InvalidRelationshipProof
        | crate::FriendIngressError::RelationshipTargetRejected => {
            LocalDiagnosticFriendPacketFailure::Payload
        }
        crate::FriendIngressError::Inbox(_)
        | crate::FriendIngressError::Relationship(_)
        | crate::FriendIngressError::Publication(_)
        | crate::FriendIngressError::RelationshipHubCardReceive(_) => {
            LocalDiagnosticFriendPacketFailure::DurableIngress
        }
        crate::FriendIngressError::RecipientDeviceInactive
        | crate::FriendIngressError::RecipientKeyMismatch => {
            LocalDiagnosticFriendPacketFailure::LocalAuthority
        }
        crate::FriendIngressError::InvalidReceiptCarrier => {
            LocalDiagnosticFriendPacketFailure::Receipt
        }
    }
}

#[cfg(test)]
#[path = "friend_packet_ingress/revoke_race_tests.rs"]
mod revoke_race_tests;

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    #[test]
    fn every_friend_packet_ingress_error_variant_has_a_redacted_family() {
        use LocalDiagnosticFriendPacketFailure as Failure;

        let cases = [
            (
                FriendPacketIngressError::FriendIngress(
                    crate::FriendIngressError::PeerAuthorityUnavailable,
                ),
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::Outer(
                    hub_core::friend::FriendCarrierError::InvalidPacket,
                ),
                Failure::Carrier,
            ),
            (
                FriendPacketIngressError::RemoteCrypto(hub_crypto::CryptoError::InvalidSignature),
                Failure::PacketCrypto,
            ),
            (
                FriendPacketIngressError::Canonical(CanonicalWireError::NonCanonical),
                Failure::Payload,
            ),
            (
                FriendPacketIngressError::Inbox(hub_store::InboxStoreError::PacketConflict),
                Failure::DurableIngress,
            ),
            (
                FriendPacketIngressError::LiveDmRateLimited,
                Failure::DurableIngress,
            ),
            (
                FriendPacketIngressError::PeerGovernance(
                    hub_store::PeerGovernanceStoreError::InvalidEvidence,
                ),
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::RecipientDeviceInactive,
                Failure::LocalAuthority,
            ),
            (
                FriendPacketIngressError::RecipientKeyMismatch,
                Failure::LocalAuthority,
            ),
            (
                FriendPacketIngressError::SenderDeviceInactive,
                Failure::ManifestProof,
            ),
            (
                FriendPacketIngressError::SenderAuthorityUnavailable,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderAuthorityRefreshRequired,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderAuthorityInvalid,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderManifestNotCurrent,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::CurrentSenderDeviceInactive,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderDeviceAuthorityMismatch,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::DeviceRouteMismatch,
                Failure::DeviceRoute,
            ),
            (
                FriendPacketIngressError::PeerGovernanceUnavailable,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::InvalidReceiptCarrier,
                Failure::Receipt,
            ),
            (
                FriendPacketIngressError::LocalAuthority(
                    crate::ManifestAuthorityError::GovernanceFrontierMismatch,
                ),
                Failure::LocalAuthority,
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(error.diagnostic_failure(), expected);
        }
    }

    #[test]
    fn nested_friend_ingress_families_remain_typed() {
        use LocalDiagnosticFriendPacketFailure as Failure;

        let cases = [
            (
                crate::FriendIngressError::Outer(
                    hub_core::friend::FriendCarrierError::InvalidPacket,
                ),
                Failure::Carrier,
            ),
            (
                crate::FriendIngressError::RemoteCrypto(hub_crypto::CryptoError::InvalidSignature),
                Failure::PacketCrypto,
            ),
            (
                crate::FriendIngressError::PeerAuthorityUnavailable,
                Failure::SenderAuthority,
            ),
            (
                crate::FriendIngressError::DeviceRouteMismatch,
                Failure::DeviceRoute,
            ),
            (
                crate::FriendIngressError::RecipientDeviceInactive,
                Failure::LocalAuthority,
            ),
            (
                crate::FriendIngressError::LocalAuthority(
                    crate::ManifestAuthorityError::GovernanceFrontierMismatch,
                ),
                Failure::LocalAuthority,
            ),
            (
                crate::FriendIngressError::InvalidReceiptCarrier,
                Failure::Receipt,
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(friend_ingress_diagnostic_failure(&error), expected);
        }
    }

    #[test]
    fn live_notice_ingress_caps_one_peer_at_sixty_a_minute_and_never_persists_another() {
        use std::time::{Duration, Instant};

        let ingress = LiveNoticeIngress::default();
        let peer = hub_core::ids::IrohEndpointId::from_bytes([1; 32]);
        let other = hub_core::ids::IrohEndpointId::from_bytes([2; 32]);
        let start = Instant::now();
        for index in 0..LIVE_NOTICE_MAX_PER_MINUTE {
            assert!(ingress.admit_endpoint(peer, start + Duration::from_millis(u64::from(index))));
        }
        assert!(!ingress.admit_endpoint(peer, start + Duration::from_secs(1)));
        assert!(ingress.admit_endpoint(other, start + Duration::from_secs(1)));
        assert!(ingress.admit_endpoint(peer, start + Duration::from_secs(61)));
        assert_eq!(ingress.peers.lock().unwrap().len(), 2);
    }
}
