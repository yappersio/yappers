//! Friendship ingress stages R separately from receipt-bearing lane decisions.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    codec::decode_canonical_body,
    document::RelationshipDocumentIdBody,
    friend::{FriendDecisionPayload, ReceiptBody},
    manifest::{DeviceManifest, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityCarrier, ManifestAuthorityPage, assemble_manifest_authority_pages,
    },
    receipt::{ReceiptUnsigned, ReceiptUnsignedExt},
    relationship::SignedRelationshipEvent,
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecords, RelationshipGovernanceEvidence,
        RelationshipStaging, RelationshipStagingHashBody, derive_relationship_staging_hash,
    },
    relationship_smt::RelationshipLaneFreezeOpening,
    request_work::RequestWork,
    sender_authority::FinalizedArtifactAuthorityEvidence,
    wire::{ReceiptStatus, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, WorkParams, decrypt_verified_packet, friend_request_work_challenge,
    verify_governance_operation_crypto, verify_manifest_authority_binding_signature,
    verify_manifest_governance_proof, verify_receipt_for_manifest, verify_work,
};
use hub_net::{
    AuthenticatedTransportPeer, FriendControlBody, FriendRequestService, FriendRequestServiceError,
    PreparedFriendReceipt,
};
use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, RelationshipStagingDisposition,
};
use hub_viewbase::{
    CompleteGovernance, ManifestCatalog, RelationshipLaneInput, RelationshipLaneQuarantine,
    RelationshipLaneReduction, RelationshipLaneSelector, ValidatedArtifactGovernance,
    ValidatedGovernanceClosure, reduce_relationship_lane, validate_complete_governance,
};

use crate::{
    CurrentManifestAuthority, HubApp, SettleWait, friend_request_policy::SourceVerdict,
    relationship_publication::publish_staged_relationship,
};

mod live_request;

type Clock = fn() -> u64;

/// The most inbound friend requests that may wait for a decision at once. A new request
/// beyond this window is refused until retirement can reclaim relationship reservations.
pub use hub_store::mailbox::requests::MAX_PENDING_INBOUND_REQUESTS;

/// The least time between two warnings that a friend request was refused at a limit.
const LIMIT_WARNING_INTERVAL_MS: u64 = 60_000;

/// Short-lived account gates shared by every ingress instance of one app. Only lookup and
/// last-holder removal touch the directory; admission never scans other accounts or history.
#[derive(Default)]
pub(crate) struct FriendRequestAdmissionLocks {
    locks: Arc<Mutex<BTreeMap<hub_core::ids::AccountId, Weak<Mutex<()>>>>>,
}

pub(crate) struct FriendRequestAdmissionLease {
    locks: Arc<Mutex<BTreeMap<hub_core::ids::AccountId, Weak<Mutex<()>>>>>,
    account: hub_core::ids::AccountId,
    gate: Arc<Mutex<()>>,
}

impl FriendRequestAdmissionLocks {
    fn acquire(&self, account: hub_core::ids::AccountId) -> FriendRequestAdmissionLease {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        let gate = locks
            .get(&account)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                let gate = Arc::new(Mutex::new(()));
                locks.insert(account, Arc::downgrade(&gate));
                gate
            });
        FriendRequestAdmissionLease {
            locks: Arc::clone(&self.locks),
            account,
            gate,
        }
    }
}

impl FriendRequestAdmissionLease {
    fn lock(&self) -> MutexGuard<'_, ()> {
        // The unit gate owns no data invariants; durable publication recovery owns them.
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for FriendRequestAdmissionLease {
    fn drop(&mut self) {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::strong_count(&self.gate) == 1 {
            locks.remove(&self.account);
        }
    }
}

pub struct FriendRequestIngress {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_manifest: DeviceManifest,
    clock: Clock,
    /// When the last refused-at-a-limit warning was logged, in clock milliseconds.
    last_limit_warning_ms: AtomicU64,
}

/// Whether a received request was let in, for its diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IngressAdmission {
    Admitted,
    /// Acknowledged but refused by block, the request setting, the work asked of strangers
    /// or store relationship admission (R-SYNC-2, backlog item 7h).
    RefusedAtLimit,
}

/// What a received control would open a relationship with.
#[derive(Clone, Copy, Debug)]
enum Opening<'a> {
    /// A friend request, with the work it carries (backlog item 7h).
    Request {
        work: Option<&'a RequestWork>,
    },
    Decision,
}

/// Transport proof remains typed; portable authority is never interpreted as a carriage signature.
#[derive(Clone, Copy)]
pub(crate) enum ReceivedControlSource<'a> {
    Direct(hub_core::ids::IrohEndpointId),
    Stored,
    Portable(&'a hub_crypto::mailbox::VerifiedPacketArtifact),
}

/// Whether a received packet may open a new relationship.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewRelationshipAdmission {
    Admit,
    /// Refused and answered as received, so a block is never revealed.
    Refuse,
    /// A request refused at the full pending window, answered `RETRY_LATER` (R-FRIEND-6). A
    /// blocked sender meets the full window the same way, so the answer reveals no block.
    RetryLater,
}

impl std::fmt::Debug for FriendRequestIngress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FriendRequestIngress")
            .field("data_dir", &self.app.data_dir())
            .field("recipient", &self.recipient)
            .field(
                "recipient_manifest_id",
                &self.recipient_manifest.manifest_id,
            )
            .finish_non_exhaustive()
    }
}

impl FriendRequestIngress {
    pub fn new(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytes,
    ) -> Result<Self, FriendIngressError> {
        Self::with_clock(app, recipient, recipient_proof_bytes, unix_time_ms)
    }

    pub fn with_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytes,
        clock: Clock,
    ) -> Result<Self, FriendIngressError> {
        let recipient_authority = authority_from_proof(&recipient_proof_bytes)?;
        Self::with_authority_clock(app, recipient, recipient_authority, clock)
    }

    pub fn new_with_authority(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_authority: CurrentManifestAuthority,
    ) -> Result<Self, FriendIngressError> {
        Self::with_authority_clock(app, recipient, recipient_authority, unix_time_ms)
    }

    fn with_authority_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_authority: CurrentManifestAuthority,
        clock: Clock,
    ) -> Result<Self, FriendIngressError> {
        let manifest = recipient_authority.manifest();
        check_local_device(manifest, &recipient).map_err(|check| match check {
            LocalDeviceCheck::Inactive => FriendIngressError::RecipientDeviceInactive,
            LocalDeviceCheck::KeyMismatch => FriendIngressError::RecipientKeyMismatch,
        })?;
        let recipient_manifest = manifest.clone();
        Ok(Self {
            app,
            recipient,
            recipient_manifest,
            clock,
            last_limit_warning_ms: AtomicU64::new(0),
        })
    }

    pub fn receive_with_finalized_authority(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendIngressError> {
        self.receive_recorded(
            ReceivedControlSource::Direct(peer.endpoint_id()),
            body,
            authority,
            (self.clock)(),
        )
    }

    pub fn receive_from_mailbox_with_finalized_authority(
        &self,
        body: FriendControlBody,
        authority: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendIngressError> {
        self.receive_recorded(
            ReceivedControlSource::Stored,
            body,
            authority,
            (self.clock)(),
        )
    }

    /// Independent relationship fixture clocks use the identical production validation/diagnostic path.
    #[cfg(test)]
    pub(crate) fn receive_at_with_finalized_authority_for_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<PreparedFriendReceipt, FriendIngressError> {
        self.receive_recorded(
            ReceivedControlSource::Direct(peer.endpoint_id()),
            body,
            authority,
            now_ms,
        )
    }

    /// [`Self::receive_inner`] with its local diagnostic: a request refused at a limit is
    /// recorded as rate-limited and warned of at most once a minute (R-SYNC-2).
    pub(crate) fn receive_recorded(
        &self,
        authenticated_sender: ReceivedControlSource<'_>,
        body: FriendControlBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<PreparedFriendReceipt, FriendIngressError> {
        self.receive_recorded_receipt(authenticated_sender, body, authority, now_ms)
            .and_then(|(receipt, _)| self.prepare_durable_receipt(receipt))
    }

    /// Persists the decision and local receipt; mailbox custody needs no live receipt carrier.
    pub(crate) fn receive_recorded_receipt(
        &self,
        authenticated_sender: ReceivedControlSource<'_>,
        body: FriendControlBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<(hub_core::receipt::Receipt, IngressAdmission), FriendIngressError> {
        let byte_count = control_ciphertext_bytes(&body);
        let mut result = self.receive_inner(authenticated_sender, body.clone(), authority, now_ms);
        // The shared growth proof can become stale while another device catches up.
        // Each retry repeats all authority, consent, quota and exact-receipt checks.
        for _ in 0..2 {
            if !result
                .as_ref()
                .is_err_and(|error| error.admission_changed())
            {
                break;
            }
            result = self.receive_inner(authenticated_sender, body.clone(), authority, now_ms);
        }
        let outcome = match &result {
            Ok((_, IngressAdmission::Admitted)) => LocalDiagnosticOutcome::Accepted,
            Ok((_, IngressAdmission::RefusedAtLimit)) => {
                self.warn_refused_at_limit(now_ms);
                LocalDiagnosticOutcome::RateLimited
            }
            Err(_) => LocalDiagnosticOutcome::Rejected,
        };
        self.record_diagnostic(now_ms, byte_count, outcome);
        result
    }

    fn warn_refused_at_limit(&self, now_ms: u64) {
        let last = self.last_limit_warning_ms.load(Ordering::Relaxed);
        if last != 0 && now_ms.saturating_sub(last) < LIMIT_WARNING_INTERVAL_MS {
            return;
        }
        if self
            .last_limit_warning_ms
            .compare_exchange(last, now_ms.max(1), Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            tracing::warn!(
                "friend request refused by block, request setting, work or admission limits"
            );
        }
    }

    /// A blocked account cannot open a new relationship. Existing reservations retain
    /// their store admission rules. A new request must pass the request setting and carry the
    /// work asked of strangers (backlog item 7h, [`Self::admits_request_source`]); one that
    /// fails is refused as received, so the setting is never revealed. Until CF2 retirement
    /// reclaims reservations, a full pending window refuses new reservations instead of
    /// burning the lifetime peer budget. A request refused there is told to retry later
    /// (R-FRIEND-6); a decision is refused.
    fn admits_new_relationship(
        &self,
        local_account: hub_core::ids::AccountId,
        peer_account: hub_core::ids::AccountId,
        now_ms: u64,
        opening: Opening<'_>,
    ) -> Result<NewRelationshipAdmission, FriendIngressError> {
        let blocked = self
            .app
            .account_block(local_account, peer_account)
            .map_err(|error| FriendIngressError::AccountView(Box::new(error)))?
            .is_some();
        let (view, _) = self
            .app
            .friend_view(local_account, SettleWait::Skip)
            .map_err(|error| FriendIngressError::AccountView(Box::new(error)))?;
        let contacts = view.checkpoint().snapshot.id_body.contacts.as_slice();
        if !blocked
            && contacts
                .binary_search_by_key(&peer_account, |contact| contact.peer_account)
                .ok()
                .is_some_and(|index| {
                    matches!(
                        contacts[index].state,
                        hub_core::wire::ContactState::PENDING
                            | hub_core::wire::ContactState::ACCEPTED
                    )
                })
        {
            return Ok(NewRelationshipAdmission::Admit);
        }
        // The request setting and the stranger work refuse as received: a sender can never
        // tell them from a block, so neither the setting nor the difficulty is revealed.
        if !blocked
            && let Opening::Request { work } = opening
            && !self.admits_request_source(local_account, peer_account, work, now_ms)
        {
            return Ok(NewRelationshipAdmission::Refuse);
        }
        let is_request = matches!(opening, Opening::Request { .. });
        let window_full = view.pending_inbound_slots() >= MAX_PENDING_INBOUND_REQUESTS;
        if !is_request || !window_full {
            return Ok(if blocked || window_full {
                NewRelationshipAdmission::Refuse
            } else {
                NewRelationshipAdmission::Admit
            });
        }
        if blocked {
            return Ok(NewRelationshipAdmission::RetryLater);
        }
        let evicted = match self.app.friend_private_decisions().evict_oldest_pending(
            &self.recipient,
            peer_account,
            now_ms,
            SettleWait::Skip,
        ) {
            Ok(evicted) => evicted,
            Err(error) => {
                tracing::debug!(?error, "pending inbound replacement deferred");
                false
            }
        };
        let admitted = evicted && !self.pending_inbound_window_full(local_account)?;
        Ok(if admitted {
            NewRelationshipAdmission::Admit
        } else {
            NewRelationshipAdmission::RetryLater
        })
    }

    /// Backlog item 7h: whether the request setting lets `peer_account`'s new request in, and
    /// when it is a stranger's while work is asked, whether `work` makes it. Only then, and
    /// only within the sender's verification budget, is the work verified.
    fn admits_request_source(
        &self,
        local_account: hub_core::ids::AccountId,
        peer_account: hub_core::ids::AccountId,
        work: Option<&RequestWork>,
        now_ms: u64,
    ) -> bool {
        let sources = self.app.friend_request_sources();
        let required = self.app.required_friend_request_work_bits(now_ms);
        let shares_space = sources.needs_space(required)
            && self
                .app
                .scoped_rooms()
                .shares_space_with(local_account, peer_account, now_ms);
        match sources.verdict(shares_space, required) {
            SourceVerdict::Admit => true,
            SourceVerdict::Refuse => false,
            SourceVerdict::NeedsWork(bits) => work.is_some_and(|work| {
                self.app
                    .take_friend_request_verification(peer_account, now_ms)
                    && verify_work(
                        WorkParams::STANDARD,
                        &friend_request_work_challenge(peer_account, local_account),
                        work,
                        bits,
                    )
                    .unwrap_or(false)
            }),
        }
    }

    fn pending_inbound_window_full(
        &self,
        local_account: hub_core::ids::AccountId,
    ) -> Result<bool, FriendIngressError> {
        let (view, _) = self
            .app
            .friend_view(local_account, SettleWait::Skip)
            .map_err(|error| FriendIngressError::AccountView(Box::new(error)))?;
        Ok(view.pending_inbound_slots() >= MAX_PENDING_INBOUND_REQUESTS)
    }

    fn receive_inner(
        &self,
        authenticated_sender: ReceivedControlSource<'_>,
        body: FriendControlBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<(hub_core::receipt::Receipt, IngressAdmission), FriendIngressError> {
        let body = match body {
            FriendControlBody::Decision(body) => body,
            FriendControlBody::Request(_) => return Err(FriendIngressError::WrongCarrier),
        };
        if matches!(authenticated_sender, ReceivedControlSource::Direct(_)) {
            body.validate_shape()?;
        } else {
            body.validate_immutable_shape()?;
        }
        let envelope = &body.packet;
        let payload_kind = PayloadKind::Decision;
        // The reads under the admission lock never wait for a relationship publication in
        // flight (`SettleWait::Skip`), so the wait happens here, before the lock: a request
        // arriving while one's live attempt failed waits for the runtime to finish it.
        if envelope.to_account == self.recipient_manifest.id_body.account_id {
            let _ = self.app.friend_view(envelope.to_account, SettleWait::Wait);
        }
        // This synchronous path holds no lock across await. Include recovery/publication so
        // a second instance observes the first admission before deciding whether to reserve.
        let admission = self
            .app
            .friend_request_admission_locks
            .acquire(envelope.to_account);
        let _admission = admission.lock();
        if !matches!(authenticated_sender, ReceivedControlSource::Direct(_)) {
            let historical = hub_viewbase::ValidatedHistoricalArtifactGovernance::validate(
                &body.authority,
                authority,
            )?;
            hub_viewbase::evaluate_historical_packet_artifact_authority(envelope, &historical)
                .map_err(FriendIngressError::HistoricalArtifactAuthority)?;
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
                    return Err(FriendIngressError::PersistedPacketConflict);
                }
                Err(error) => {
                    return Err(FriendIngressError::PersistedReceiptLookup(Box::new(error)));
                }
            };
            if let Some(receipt) = persisted
                && !matches!(authenticated_sender, ReceivedControlSource::Portable(_))
            {
                hub_crypto::verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
                    .map_err(FriendIngressError::PersistedReceiptCrypto)?;
                if payload_kind == PayloadKind::Request {
                    // A pending publication may prevent rebuilding the view. Recover the exact
                    // durable packet before inspecting its resulting inbound window.
                    crate::relationship_publication::RelationshipPublicationRecovery::new(
                        &self.app,
                    )
                    .reconcile_one(envelope.to_account, envelope.packet_id)
                    .map_err(|error| FriendIngressError::Publication(Box::new(error)))?;
                }
                return Ok((receipt, IngressAdmission::Admitted));
            }
            body.validate_shape()?;
        }
        let artifact_governance =
            ValidatedArtifactGovernance::validate(&body.authority, authority)?;
        let prepared_authority = match authenticated_sender {
            ReceivedControlSource::Direct(endpoint) => self
                .app
                .store()
                .peer_governance()
                .prepare_direct_packet_artifact_authority_ingress(
                    envelope.to_account,
                    envelope,
                    &artifact_governance,
                    endpoint,
                )?,
            ReceivedControlSource::Stored => self
                .app
                .store()
                .peer_governance()
                .prepare_mailbox_packet_artifact_authority_ingress(
                    envelope.to_account,
                    envelope,
                    &artifact_governance,
                )?,
            ReceivedControlSource::Portable(artifact) => {
                if artifact.packet() != envelope {
                    return Err(FriendIngressError::WrongCarrier);
                }
                self.app
                    .store()
                    .peer_governance()
                    .prepare_portable_packet_artifact_authority_ingress(
                        envelope.to_account,
                        artifact,
                        artifact_governance.historical(),
                    )?
            }
        };

        let verified_packet = match authenticated_sender {
            ReceivedControlSource::Portable(artifact) => {
                if artifact.packet() != envelope {
                    return Err(hub_crypto::CryptoError::SelectorMismatch.into());
                }
                hub_crypto::decrypt_verified_mailbox_packet(
                    &self.recipient,
                    self.recipient_manifest.id_body.account_id,
                    artifact,
                    now_ms,
                )?
            }
            _ => decrypt_verified_packet(
                &self.recipient,
                &self.recipient_manifest,
                prepared_authority.evaluation().historical().manifest(),
                envelope,
                now_ms,
            )?,
        };
        let plaintext = verified_packet.plaintext();
        let payload = decode_payload(
            payload_kind,
            plaintext,
            envelope.from_account,
            envelope.to_account,
        )?;
        let (verified_return_hub_card, prepared_return_hub_card) = if payload
            .return_hub_card
            .unsigned
            .inline_manifest_proof
            .is_some()
        {
            self.app
                .prepare_inline_contact_hub_card(envelope.to_account, &payload.return_hub_card)?
        } else {
            self.app
                .prepare_hub_card_with_validated_governance(
                    envelope.to_account,
                    &payload.return_hub_card,
                    prepared_authority.evaluation().historical(),
                )
                .map_err(FriendIngressError::bootstrap_import)?
        };
        let historical_governance = prepared_authority.evaluation().historical();
        let lane = reduce_proof(
            &payload.proof,
            historical_governance.complete_governance(),
            historical_governance.manifest_catalog(),
        )?;
        let staging = build_staging(
            envelope,
            envelope.to_account,
            payload.target_event,
            payload.proof,
            historical_governance,
        )?;

        let opening = match payload_kind {
            PayloadKind::Request => Opening::Request {
                work: payload.work.as_ref(),
            },
            PayloadKind::Decision => Opening::Decision,
        };
        let admission = self.admits_new_relationship(
            envelope.to_account,
            envelope.from_account,
            now_ms,
            opening,
        )?;
        let (growth_view, growth_receipt) = self
            .app
            .friend_view(envelope.to_account, SettleWait::Skip)
            .map_err(|error| FriendIngressError::AccountView(Box::new(error)))?;
        let growth = self
            .app
            .store()
            .relationships()
            .prepare_growth_admission_for_current(
                &growth_receipt,
                &growth_view,
                envelope.from_account,
            )?;
        #[cfg(test)]
        crate::friend_test_hooks::reached(
            crate::friend_test_hooks::Keyed::BeforeFriendControlCommit,
            crate::friend_test_hooks::app(&self.app),
            &self.app,
        );
        let received = self
            .app
            .store()
            .relationships()
            .receive_staged_relationship_with_prepared_authority_and_hub_card_growth(
                &verified_packet,
                &prepared_authority,
                &prepared_return_hub_card,
                &staging,
                &lane,
                admission == NewRelationshipAdmission::Admit,
                |context| {
                    if matches!(authenticated_sender, ReceivedControlSource::Portable(_)) {
                        return hub_crypto::local_mailbox_receipt(
                            &self.recipient,
                            &verified_packet,
                            context.receipt_seq,
                            now_ms,
                        )
                        .map_err(Into::into);
                    }
                    let receipt = self.recipient.sign_receipt(ReceiptUnsigned {
                        version: WireVersion::new(),
                        delivery_id: context.envelope.delivery_id,
                        delivery_revision: context.envelope.delivery_revision,
                        packet_id: context.envelope.packet_id,
                        sender_account: context.envelope.from_account,
                        receiver_account: context.envelope.to_account,
                        receiving_device: self.recipient.device_id(),
                        receiving_device_generation: self.recipient.generation(),
                        recipient_manifest_id: context.envelope.recipient_manifest_id,
                        receipt_seq: context.receipt_seq,
                        status: ReceiptStatus::RECEIVED,
                        received_at_ms: now_ms,
                        ext: ReceiptUnsignedExt::owed_to(
                            context.envelope.from_device,
                            context.envelope.from_device_generation,
                        ),
                    })?;
                    verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
                        .map_err(Into::into)
                },
                Some(&growth),
            )?;
        if received.staging == Some(RelationshipStagingDisposition::Muted) {
            // R-SYNC-2: acknowledged so the sender stops, and nothing of it kept. A request
            // refused at the full pending window is told to come again (R-FRIEND-6); the
            // stored receipt went with the rest, so the answer is signed afresh.
            let receipt = if admission == NewRelationshipAdmission::RetryLater {
                self.retry_later_receipt(received.inbox.receipt)?
            } else {
                received.inbox.receipt
            };
            return Ok((receipt, IngressAdmission::RefusedAtLimit));
        }
        let _imported_return_hub_card =
            crate::ImportedHubCard::new(verified_return_hub_card, received.hub_card);
        if payload_kind == PayloadKind::Request {
            // The pending window may have grown past a level of work (backlog item 7h).
            self.app.signal_friend_request_window();
        }

        // Receipt is durable now. Publication failure leaves its recovery marker intact.
        let publication = publish_staged_relationship_live(
            &self.app,
            envelope.to_account,
            envelope.packet_id,
            &lane,
        );
        let published = publication.is_ok();
        if let Err(error) = publication {
            self.app
                .signal_relationship_publication_failure(envelope.to_account, error.to_string());
            // The durable ingest changed People/DM projections even while
            // publication recovery is pending. This nudge grants no authority.
            let _ = self.app.publish_state_invalidation(
                envelope.to_account,
                [crate::StateInvalidationScope::AccountProjection],
            );
        }
        if payload_kind == PayloadKind::Request {
            // Test round #32: an accepted friend asking again is answered off this path, once
            // the request is published.
            self.app
                .schedule_friend_resync(envelope.to_account, envelope.from_account);
        }
        if published
            && let Some(history) = &payload.history
            && let Err(error) = crate::friend_resync::adopt_history(
                &self.app,
                envelope.to_account,
                envelope.from_account,
                history,
            )
        {
            tracing::warn!(%error, "friend re-sync: the friend's history copy was ignored");
        }
        // The receipt's commit wrote the packet's activity row (P-ACCOUNT-LOG AL2).
        let _ = self.app.publish_state_invalidation(
            envelope.to_account,
            [crate::StateInvalidationScope::Activity],
        );
        if matches!(authenticated_sender, ReceivedControlSource::Direct(_)) {
            // Test round 1, T33: the peer's device just reached this one, so
            // whatever this account still owes the peer -- a crossing
            // request, an acceptance -- goes now, its backoff reset.
            self.app
                .signal_delivery_retry(envelope.to_account, envelope.from_account);
        }
        Ok((received.inbox.receipt, IngressAdmission::Admitted))
    }

    /// `receipt` restated as `RETRY_LATER` under this device's signature.
    fn retry_later_receipt(
        &self,
        receipt: hub_core::receipt::Receipt,
    ) -> Result<hub_core::receipt::Receipt, FriendIngressError> {
        let receipt = self
            .recipient
            .sign_receipt(ReceiptUnsigned {
                status: ReceiptStatus::RETRY_LATER,
                ..receipt.unsigned
            })
            .map_err(|_| FriendIngressError::InvalidReceiptCarrier)?;
        verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
            .map_err(|_| FriendIngressError::InvalidReceiptCarrier)?;
        Ok(receipt)
    }

    fn prepare_durable_receipt(
        &self,
        receipt: hub_core::receipt::Receipt,
    ) -> Result<PreparedFriendReceipt, FriendIngressError> {
        let receipt_authority = self
            .app
            .prepare_receipt_authority(&receipt, &self.recipient)?;
        let receipt = ReceiptBody {
            version: hub_core::wire::WireVersion::new(),
            authority: receipt_authority.carrier,
            receipt,
        };
        receipt
            .validate_shape()
            .map_err(|_| FriendIngressError::InvalidReceiptCarrier)?;
        Ok(PreparedFriendReceipt {
            body: receipt,
            authority_plan: receipt_authority.page_plan,
        })
    }

    fn record_diagnostic(
        &self,
        occurred_at_ms: u64,
        byte_count: u64,
        outcome: LocalDiagnosticOutcome,
    ) {
        let _ = self.app.activity().record_local_diagnostic(
            self.recipient_manifest.id_body.account_id,
            occurred_at_ms,
            LocalDiagnosticObservation {
                direction: LocalDiagnosticDirection::Inbound,
                protocol: LocalDiagnosticProtocol::FriendRequest,
                outcome,
                byte_count,
                provider_detail: None,
                stream_detail: None,
            },
        );
    }
}

fn publish_staged_relationship_live(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    packet_id: hub_core::ids::PacketId,
    lane: &RelationshipLaneReduction,
) -> Result<
    Option<hub_store::PublishedRelationshipPublication>,
    crate::relationship_publication::RelationshipPublicationError,
> {
    #[cfg(test)]
    if crate::friend_test_hooks::reached(
        crate::friend_test_hooks::Keyed::LivePublicationFails,
        crate::friend_test_hooks::packet(packet_id),
        app,
    ) {
        return Err(
            crate::relationship_publication::RelationshipPublicationError::PublicationChanged,
        );
    }
    publish_staged_relationship(app, local_account, packet_id, lane)
}

fn control_ciphertext_bytes(body: &FriendControlBody) -> u64 {
    let bytes = match body {
        FriendControlBody::Request(body) => body.request.as_bytes().len(),
        FriendControlBody::Decision(body) => body.packet.ciphertext.len(),
    };
    u64::try_from(bytes).unwrap_or(u64::MAX)
}

impl FriendRequestService for FriendRequestIngress {
    async fn stage_request(
        &self,
        _peer: AuthenticatedTransportPeer,
        body: hub_core::friend::FriendRequestBody,
    ) -> Result<(), FriendRequestServiceError> {
        self.stage_live_request(body).await
    }

    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendRequestServiceError> {
        // LOW-5 (TH-32): the request's work runs within the protocol's work permits.
        let _work = self
            .app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::FriendRequest)
            .await
            .ok_or(FriendRequestServiceError::Rejected("responder is closing"))?;
        // Store, crypto and fsync work leaves the async worker's other tasks to the pool.
        crate::run_store_work(|| self.receive_with_finalized_authority(peer, body, &authority))
            .map_err(|error| {
                // A peer can cause it at will, so it stays at debug.
                tracing::debug!(?error, "friend control packet refused");
                FriendRequestServiceError::Rejected("invalid friend control packet")
            })
    }
}

pub(crate) struct ValidatedManifestProof {
    pub(crate) proof: ManifestGovernanceProof,
    pub(crate) manifest: DeviceManifest,
    pub(crate) governance: CompleteGovernance,
    pub(crate) catalog: ManifestCatalog,
}

pub(crate) struct ValidatedManifestAuthority {
    pub(crate) manifest: DeviceManifest,
    pub(crate) governance: CompleteGovernance,
    pub(crate) catalog: ManifestCatalog,
}

/// M-07: complete governance validation produced this manifest (`validate_manifest_proof`,
/// `validate_manifest_authority`) or the current local authority holds it.
impl hub_crypto::GovernanceValidatedManifest for ValidatedManifestAuthority {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
}

pub(crate) fn validate_manifest_proof(
    bytes: &ManifestProofBytes,
) -> Result<ValidatedManifestProof, FriendIngressError> {
    let proof = decode_canonical_body::<ManifestGovernanceProof>(bytes.as_slice())?;
    verify_manifest_governance_proof(&proof)?;
    let manifest = proof.manifest.decode()?;
    let account_id = manifest.id_body.account_id;
    let governance =
        validate_complete_governance(account_id, proof.governance_operations.as_slice())?;
    let current = governance.authority_snapshot()?.manifest().clone();
    if current != manifest {
        return Err(FriendIngressError::ManifestNotCurrent);
    }
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, proof.governance_operations.as_slice())?;
    Ok(ValidatedManifestProof {
        manifest,
        proof,
        governance,
        catalog,
    })
}

pub(crate) fn validate_manifest_authority(
    carrier: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
) -> Result<ValidatedManifestAuthority, FriendIngressError> {
    let assembled = assemble_manifest_authority_pages(carrier, pages)?;
    let commitment = &carrier.binding.unsigned.commitment;
    for operation in &assembled.envelopes {
        verify_governance_operation_crypto(commitment.account_id, operation)?;
    }
    let governance = validate_complete_governance(commitment.account_id, &assembled.envelopes)?;
    let manifest = governance.authority_snapshot()?.manifest().clone();
    if manifest.id_body.account_id != commitment.account_id
        || manifest.manifest_id != commitment.target_manifest_id
        || manifest.id_body.generation != commitment.target_manifest_generation
        || manifest.id_body.governance_heads != commitment.target_governance_heads
    {
        return Err(FriendIngressError::ManifestNotCurrent);
    }
    let binding = &carrier.binding.unsigned;
    let signer = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == binding.signer_device_id
                && entry.device_generation == binding.signer_device_generation
        })
        .ok_or(FriendIngressError::SenderDeviceInactive)?;
    verify_manifest_authority_binding_signature(signer.signing_public_key, &carrier.binding)?;
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &assembled.envelopes)?;
    Ok(ValidatedManifestAuthority {
        manifest,
        governance,
        catalog,
    })
}

/// The current authority a recipient's manifest proof carries, for an ingress constructor.
pub(crate) fn authority_from_proof(
    bytes: &ManifestProofBytes,
) -> Result<CurrentManifestAuthority, FriendIngressError> {
    let validated = validate_manifest_proof(bytes)?;
    Ok(CurrentManifestAuthority::from_manifest_and_operations(
        validated.manifest,
        validated.proof.governance_operations.into_inner(),
    )?)
}

/// Why a local device does not match the manifest that should name it.
pub(crate) enum LocalDeviceCheck {
    Inactive,
    KeyMismatch,
}

/// Whether `manifest` names `device` active at its generation, with both of its keys.
pub(crate) fn check_local_device(
    manifest: &DeviceManifest,
    device: &DeviceKeyBundle,
) -> Result<(), LocalDeviceCheck> {
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .ok_or(LocalDeviceCheck::Inactive)?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(LocalDeviceCheck::KeyMismatch);
    }
    Ok(())
}

pub(crate) fn validate_local_manifest_authority(
    authority: crate::LocalManifestAuthority,
) -> Result<ValidatedManifestAuthority, FriendIngressError> {
    match authority {
        crate::LocalManifestAuthority::Inline(bytes) => {
            let validated = validate_manifest_proof(&bytes)?;
            Ok(ValidatedManifestAuthority {
                manifest: validated.manifest,
                governance: validated.governance,
                catalog: validated.catalog,
            })
        }
        crate::LocalManifestAuthority::Current(authority) => Ok(ValidatedManifestAuthority {
            manifest: authority.manifest().clone(),
            governance: authority.governance().clone(),
            catalog: authority.catalog().clone(),
        }),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PayloadKind {
    Request,
    Decision,
}

struct DecodedPayload {
    proof: RelationshipLaneProofCarrier,
    target_event: hub_core::ids::RelationshipEventId,
    return_hub_card: hub_core::hub_card::HubCard,
    /// A request's proof of work (backlog item 7h).
    work: Option<RequestWork>,
    /// A re-sync acceptance's copy of this account's own older events (test round #32).
    history: Option<hub_core::relationship::RelationshipLaneEvents>,
}

fn decode_payload(
    kind: PayloadKind,
    plaintext: &[u8],
    sender: hub_core::ids::AccountId,
    receiver: hub_core::ids::AccountId,
) -> Result<DecodedPayload, FriendIngressError> {
    let (proof, target_event, return_hub_card, work, history) = match kind {
        PayloadKind::Request => return Err(FriendIngressError::WrongCarrier),
        PayloadKind::Decision => {
            let payload = decode_canonical_body::<FriendDecisionPayload>(plaintext)?;
            payload.validate_for_accounts(sender, receiver)?;
            let target_event = payload.target_event()?.unsigned.event_id;
            (
                payload.proof,
                target_event,
                payload.return_hub_card,
                None,
                payload.ext.history,
            )
        }
    };
    Ok(DecodedPayload {
        proof,
        target_event,
        return_hub_card,
        work,
        history,
    })
}

fn proof_parts(
    proof: &RelationshipLaneProofCarrier,
) -> Result<(&[SignedRelationshipEvent], &[RelationshipLaneFreezeOpening]), FriendIngressError> {
    if let Some(active) = proof.active.as_ref() {
        Ok((active.events.as_slice(), &[]))
    } else if let Some(frozen) = proof.frozen.as_ref() {
        Ok((frozen.events.as_slice(), frozen.freeze_openings.as_slice()))
    } else {
        Err(FriendIngressError::InvalidRelationshipProof)
    }
}

fn reduce_proof(
    proof: &RelationshipLaneProofCarrier,
    governance: &CompleteGovernance,
    catalog: &ManifestCatalog,
) -> Result<RelationshipLaneReduction, FriendIngressError> {
    let target_id = proof
        .target_event_id()
        .map_err(|_| FriendIngressError::InvalidRelationshipProof)?;
    let (events, openings) = proof_parts(proof)?;
    let target = events
        .iter()
        .find(|event| event.unsigned.event_id == target_id)
        .ok_or(FriendIngressError::InvalidRelationshipProof)?;
    let body = &target.unsigned.id_body;
    let reduction = reduce_relationship_lane(RelationshipLaneInput {
        selector: RelationshipLaneSelector {
            event_account: body.account_id,
            peer_account: body.peer_account,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        },
        governance,
        events,
        freeze_openings: openings,
        manifests: catalog,
        quarantine: RelationshipLaneQuarantine::default(),
    })?;
    if !reduction
        .accepted()
        .iter()
        .any(|event| event.unsigned.event_id == target_id)
    {
        return Err(FriendIngressError::RelationshipTargetRejected);
    }
    Ok(reduction)
}

fn build_staging(
    envelope: &hub_core::packet::PacketEnvelope,
    local_account: hub_core::ids::AccountId,
    target_event_id: hub_core::ids::RelationshipEventId,
    proof: RelationshipLaneProofCarrier,
    governance: &ValidatedGovernanceClosure,
) -> Result<RelationshipStaging, FriendIngressError> {
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account: envelope.from_account,
        generation: 1,
    };
    let (events, openings) = proof_parts(&proof)?;
    let mut records = events
        .iter()
        .map(RelationshipDocumentRecord::relationship_event)
        .collect::<Result<Vec<_>, _>>()?;
    for opening in openings {
        records.push(RelationshipDocumentRecord::freeze_opening(
            &descriptor,
            opening,
        )?);
    }
    records.sort_by_key(
        |record| match (record.event_id, record.freeze_evidence_id) {
            (Some(id), None) => (1, id.into_bytes()),
            (None, Some(id)) => (2, id.into_bytes()),
            _ => (3, [0; 32]),
        },
    );
    let governance =
        if governance.operation_ids().len() <= hub_core::limits::RELATIONSHIP_STAGING_GOVERNANCE {
            governance.operations().to_vec()
        } else {
            Vec::new()
        };
    let body = RelationshipStagingHashBody {
        version: WireVersion::new(),
        local_account,
        packet_id: envelope.packet_id,
        delivery_id: envelope.delivery_id,
        delivery_revision: envelope.delivery_revision,
        target_event_id,
        relationship_descriptor: descriptor,
        proof,
        governance: RelationshipGovernanceEvidence::new(governance)?,
        records: RelationshipDocumentRecords::new(records)?,
    };
    let staging_hash = derive_relationship_staging_hash(&body)?;
    Ok(RelationshipStaging {
        version: body.version,
        local_account: body.local_account,
        packet_id: body.packet_id,
        delivery_id: body.delivery_id,
        delivery_revision: body.delivery_revision,
        target_event_id: body.target_event_id,
        relationship_descriptor: body.relationship_descriptor,
        proof: body.proof,
        governance: body.governance,
        records: body.records,
        staging_hash,
    })
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| {
            u64::try_from(value.as_millis()).unwrap_or(u64::MAX)
        })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendIngressError {
    /// Signed R uses the stage/empty-EOF path, never a packet receipt path.
    #[error("friend control carrier does not match its ingress path")]
    WrongCarrier,
    #[error("friend ingress canonical body is invalid")]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    RemoteCrypto(#[from] hub_crypto::CryptoError),
    #[error("durable local receipt verification failed: {0}")]
    PersistedReceiptCrypto(hub_crypto::CryptoError),
    #[error("mailbox redelivery reuses a packet id with different immutable envelope bytes")]
    PersistedPacketConflict,
    #[error("durable persisted receipt lookup failed: {0}")]
    PersistedReceiptLookup(Box<hub_store::InboxStoreError>),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Payload(#[from] hub_core::friend::FriendPayloadError),
    #[error(transparent)]
    Outer(#[from] hub_core::friend::FriendCarrierError),
    #[error(transparent)]
    HubCard(#[from] crate::ImportHubCardError),
    #[error("proofless return HubCard governance import failed: {0}")]
    BootstrapHubCard(Box<crate::HubCardBootstrapImportError>),
    #[error(transparent)]
    Lane(#[from] hub_viewbase::RelationshipLaneReduceError),
    #[error(transparent)]
    PublicationBuild(#[from] hub_core::relationship_publication::RelationshipPublicationBuildError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    AuthorityShape(#[from] hub_core::manifest_authority::ManifestAuthorityShapeError),
    #[error(transparent)]
    LocalAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    Inbox(#[from] hub_store::InboxStoreError),
    #[error(transparent)]
    RelationshipHubCardReceive(Box<hub_store::RelationshipHubCardReceiveError>),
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
    PreparedReceiptAuthority(#[from] crate::PreparedReceiptAuthorityError),
    #[error("proved manifest is not current under its complete governance")]
    ManifestNotCurrent,
    #[error("local recipient device is not active in proved manifest")]
    RecipientDeviceInactive,
    #[error("local recipient keys do not match proved manifest")]
    RecipientKeyMismatch,
    #[error("sender device is not active in proved manifest")]
    SenderDeviceInactive,
    #[error("locally trusted peer authority is unavailable")]
    PeerAuthorityUnavailable,
    #[error("authenticated Iroh peer does not match sender device route")]
    DeviceRouteMismatch,
    #[error("relationship proof has no valid selected lane")]
    InvalidRelationshipProof,
    #[error("relationship proof target was not accepted")]
    RelationshipTargetRejected,
    #[error("generated receipt carrier is invalid")]
    InvalidReceiptCarrier,
    #[error("account view is unavailable: {0}")]
    AccountView(Box<crate::RebuildAccountViewError>),
    #[error(transparent)]
    Relationship(#[from] hub_store::RelationshipStoreError),
    #[error("friend request publication failed: {0}")]
    Publication(Box<dyn std::error::Error + Send + Sync>),
}

impl FriendIngressError {
    /// A rejected prepared relationship admission needs a fresh current view.
    pub(crate) fn admission_changed(&self) -> bool {
        use hub_store::{InboxStoreError, RelationshipHubCardReceiveError, RelationshipStoreError};
        match self {
            Self::Relationship(
                RelationshipStoreError::RetirementCasConflict
                | RelationshipStoreError::PublicationCasConflict,
            ) => true,
            Self::Inbox(InboxStoreError::Relationship(error)) => {
                matches!(
                    error,
                    RelationshipStoreError::RetirementCasConflict
                        | RelationshipStoreError::PublicationCasConflict
                )
            }
            Self::RelationshipHubCardReceive(error) => match error.as_ref() {
                RelationshipHubCardReceiveError::Relationship(
                    RelationshipStoreError::RetirementCasConflict
                    | RelationshipStoreError::PublicationCasConflict,
                ) => true,
                RelationshipHubCardReceiveError::Inbox(InboxStoreError::Relationship(error)) => {
                    matches!(
                        error,
                        RelationshipStoreError::RetirementCasConflict
                            | RelationshipStoreError::PublicationCasConflict
                    )
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn bootstrap_import(error: crate::HubCardBootstrapImportError) -> Self {
        Self::BootstrapHubCard(Box::new(error))
    }
}

impl From<hub_store::RelationshipHubCardReceiveError> for FriendIngressError {
    fn from(error: hub_store::RelationshipHubCardReceiveError) -> Self {
        Self::RelationshipHubCardReceive(Box::new(error))
    }
}
