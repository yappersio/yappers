//! Exact local keys and portable author evidence select atomic category-specific effects.

use crate::supported_friend_content::SupportedFriendPacketContent as Content;
use hub_core::{
    codec::{CanonicalBytes, CanonicalWireError, decode_canonical_body},
    ids::AccountId,
    mailbox::{
        copy::{Copy, InnerKind},
        ids::StoreId,
        storage_types::client_receive::QuarantineState,
    },
    packet::PacketEnvelope,
    wire::PacketKind,
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy,
    mailbox::{SealedOuter, open_outer},
};
use hub_store::mailbox::{
    MailboxError, MailboxResult,
    inbox_state::{ReceiveContent, ReceiveInput},
    own_history::PreparedOwnHistory,
};
use std::sync::Arc;

pub(super) enum Action {
    Done,
    Committed {
        peer: AccountId,
        result: hub_store::mailbox::inbox_state::ReceiveCommit,
        history: bool,
        known: bool,
        delete: bool,
        placeholder: bool,
        profile: Option<Box<hub_core::profile_card::ProfileCard>>,
        /// The friend asked for this account's profile card (#58).
        profile_request: bool,
        /// The mini app instance a friend's update changed (note 33).
        app_update: Option<hub_core::webxdc::WebxdcInstanceId>,
    },
    Receipt {
        peer: AccountId,
        changed: bool,
    },
    Own(Box<PreparedOwnHistory>),
}

/// Historical opening time and current effect time remain separate across key retries.
pub(super) struct ReceiveTimes {
    /// Original corrected local ciphertext observation, in milliseconds.
    pub(super) observed_at: u64,
    /// Current corrected receive opportunity time, in milliseconds.
    pub(super) now: u64,
}

pub(super) fn receive(
    app: &Arc<crate::HubApp>,
    account: AccountId,
    device: &Arc<DeviceKeyBundle>,
    retained: &[Arc<DeviceKeyBundle>],
    source: StoreId,
    copy: CanonicalBytes<Copy, 278762>,
    times: ReceiveTimes,
) -> MailboxResult<Action> {
    let ReceiveTimes { observed_at, now } = times;
    let store = app.store();
    let body = copy.decode()?;
    let header = body.header.decode()?;
    let repo = store.mailbox();
    match repo.try_stage_control(account, source, &copy, now) {
        Ok(true) => {
            app.signal_mailbox_work(account);
            return Ok(Action::Done);
        }
        Ok(false) => {}
        Err(error) => return quarantine(store, account, source, &copy, now, error),
    }
    let keys = match repo.receive_key_candidates(account, source, header.grant_id, header.epoch) {
        Ok(keys) => keys,
        Err(error) => return quarantine(store, account, source, &copy, now, error),
    };
    if keys.is_empty() {
        return quarantine(
            store,
            account,
            source,
            &copy,
            now,
            MailboxError::PendingAuthority,
        );
    }
    let retained = retained.iter().map(Arc::as_ref).collect::<Vec<_>>();
    let mut entropy = OsEntropy;
    let jitter = crate::mailbox::receipts::receipt_delay()?;
    for key in keys {
        let opened = match open_outer(
            key.outer_key(),
            source,
            body.header.as_bytes(),
            &SealedOuter {
                enc: body.enc,
                ciphertext: body.ciphertext.as_slice().to_vec(),
            },
        ) {
            Ok(inner) => inner,
            Err(_) => continue,
        };
        let input = |content| ReceiveInput {
            account,
            peer: key.peer(),
            store: source,
            header: &header,
            inner: &opened,
            copy_keys: key.copy_keys(),
            now_ms: observed_at,
            receipt_delay_ms: jitter,
            content,
        };
        let mut held_need = None;
        let mut held_peer = None;
        let mut audio_control = false;
        let result = match opened.kind() {
            InnerKind::PACKET if !key.own_history() => {
                held_peer = Some(key.peer());
                let packet = match decode_canonical_body::<PacketEnvelope>(opened.artifact()) {
                    Ok(packet) => packet,
                    Err(error @ CanonicalWireError::Unknown(_)) => {
                        return quarantine(store, account, source, &copy, now, error.into());
                    }
                    // An authenticated packet no build can read is kept as integrity
                    // evidence and rejected at the store, so it is never fetched again.
                    Err(error) => {
                        tracing::debug!(?error, "mailbox packet is malformed");
                        repo.block_received_copy(account, source, &copy, now)?;
                        return Ok(Action::Done);
                    }
                };
                audio_control =
                    hub_core::audio::is_audio_control_content_type(packet.content_type.as_str());
                let content = if packet.kind == PacketKind::FRIEND_DECISION {
                    match super::decision::receive(
                        app, device, source, &header, &opened, &key, &packet, now,
                    ) {
                        Ok(crate::friend_ingress::IngressAdmission::Admitted) => {}
                        Ok(crate::friend_ingress::IngressAdmission::RefusedAtLimit) => {
                            repo.reject_received_copy(account, source, &copy)?;
                            return Ok(Action::Done);
                        }
                        Err(error) => return quarantine(store, account, source, &copy, now, error),
                    }
                    ReceiveContent::RelationshipDecision
                } else {
                    match classify_packet(&packet) {
                        Ok(value) => value,
                        Err(error) => return quarantine(store, account, source, &copy, now, error),
                    }
                };
                let mut result = Err(MailboxError::StateChanged);
                for _ in 0..3 {
                    result = repo
                        .prepare_receive_retry(input(content), device, &retained, &mut entropy, now)
                        .and_then(|prepared| {
                            held_need = Some(prepared.held_charge_bytes()?);
                            let profile = prepared.profile_card().cloned();
                            let history = prepared.has_history_effect();
                            let known = prepared.has_known_effect();
                            let app_update = prepared.app_update_instance();
                            let result = repo.commit_receive(prepared)?;
                            Ok(Action::Committed {
                                peer: key.peer(),
                                result,
                                history,
                                known,
                                delete: packet.content_type.as_str()
                                    == hub_core::direct_message::DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
                                placeholder: !known
                                    && crate::supported_friend_content::shows_placeholder(
                                        packet.content_type.as_str(),
                                    ),
                                profile: profile.map(Box::new),
                                profile_request: packet.content_type.as_str()
                                    == hub_core::profile_card::PROFILE_CARD_REQUEST_CONTENT_TYPE,
                                app_update,
                            })
                        });
                    if !retryable(&result) {
                        break;
                    }
                }
                result
            }
            InnerKind::RECEIPT if !key.own_history() => repo
                .prepare_receipt_receive(input(ReceiveContent::UnknownContent), device)
                .and_then(|prepared| repo.commit_receipt_receive(prepared))
                .map(|result| Action::Receipt {
                    peer: key.peer(),
                    changed: result.applied > 0,
                }),
            InnerKind::OWN_HISTORY if key.own_history() => repo
                .prepare_own_history(
                    input(ReceiveContent::UnknownContent),
                    device,
                    &retained,
                    &mut entropy,
                )
                .map(|prepared| Action::Own(Box::new(prepared))),
            _ => Err(MailboxError::Unsupported(
                hub_core::codec::UnknownPart::Kind(opened.kind().code()),
            )),
        };
        return match result {
            Ok(action) => Ok(action),
            Err(MailboxError::Capacity(hub_store::mailbox::MailboxPool::PeerShare)) => {
                let peer = held_peer.ok_or(MailboxError::Integrity("peer share sender missing"))?;
                peer_share_full(store, account, source, &copy, peer, held_need)
            }
            // A call offer lives for one ring, and a mailbox serves it a few minutes longer: a
            // phone that comes back in between meets a call that is over. It is no damaged
            // evidence to keep but simply refused, so the mailbox drops it; the friend's other
            // packets are judged on their own.
            Err(
                MailboxError::Inbox(hub_store::InboxStoreError::AudioControlExpired)
                | MailboxError::Crypto(hub_crypto::CryptoError::PacketExpired),
            ) if audio_control => {
                tracing::debug!("mailbox: a call control past its life was dropped");
                repo.reject_received_copy(account, source, &copy)?;
                Ok(Action::Done)
            }
            Err(error) => quarantine(store, account, source, &copy, now, error),
        };
    }
    quarantine(
        store,
        account,
        source,
        &copy,
        now,
        MailboxError::Integrity("outer copy could not be opened"),
    )
}

/// MB-2: a full peer share defers an accepted contact's copy until that share has room and never
/// rejects it; only a non-contact is rejected at the store.
pub(super) fn peer_share_full(
    store: &hub_store::Store,
    account: AccountId,
    source: StoreId,
    copy: &CanonicalBytes<Copy, 278762>,
    peer: AccountId,
    need: Option<(usize, usize)>,
) -> MailboxResult<Action> {
    let header = copy.decode()?.header.decode()?;
    if accepted_contact(store, account, peer)? {
        let (key_bytes, value_bytes) = need.ok_or(MailboxError::Integrity("peer share charge"))?;
        let bytes = key_bytes
            .checked_add(value_bytes)
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or(MailboxError::Integrity("peer share charge"))?;
        store.mailbox().defer_received_copy(
            account,
            source,
            header.copy_id,
            hub_store::mailbox::inbox_state::DeferredScope::ReceivePeer(peer),
            1,
            bytes,
        )?;
        return Ok(Action::Done);
    }
    store
        .mailbox()
        .reject_received_copy(account, source, copy)?;
    Ok(Action::Done)
}

/// Whether the account's current view (or its last published one while unchanged) accepts `peer`.
/// A read failure or a view that is not materialized yet is not proof that the sender is a
/// stranger, so it defers the copy instead of rejecting it.
fn accepted_contact(
    store: &hub_store::Store,
    account: AccountId,
    peer: AccountId,
) -> MailboxResult<bool> {
    let views = store.account_views();
    match views
        .accepted_contact_status(account, peer)
        .map_err(MailboxError::Store)?
    {
        Some(value) => Ok(value),
        // Not decidable from the published rows: read the current view. A view that is not
        // current yet (missing header or a dirty peer) defers instead of rejecting.
        None => {
            let view = views
                .current_view(account)
                .map_err(|_| MailboxError::PendingAuthority)?
                .ok_or(MailboxError::PendingAuthority)?;
            Ok(view
                .contact(peer)
                .is_some_and(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED))
        }
    }
}

fn retryable(result: &MailboxResult<Action>) -> bool {
    result.as_ref().err().is_some_and(lost_race)
}

/// A compare-and-swap the receive lost to a concurrent write: the copy itself is sound.
fn lost_race(error: &MailboxError) -> bool {
    matches!(
        error,
        MailboxError::StateChanged
            | MailboxError::Inbox(hub_store::InboxStoreError::PreparedReceiptStateChanged)
            | MailboxError::Inbox(hub_store::InboxStoreError::MessageArchive(
                hub_store::MessageArchiveStoreError::PreparedStateChanged
            ))
            | MailboxError::Archive(hub_store::MessageArchiveStoreError::PreparedStateChanged)
    )
}

pub(crate) fn classify_packet(packet: &PacketEnvelope) -> MailboxResult<ReceiveContent> {
    if packet.kind != PacketKind::GENERIC {
        return Err(MailboxError::InvalidInput(
            "mailbox packet requires category receiver",
        ));
    }
    let content = Content::validate(
        packet.content_type.as_str(),
        packet.schema_version,
        packet.payload_class,
    )
    .map_err(|_| MailboxError::InvalidInput("retired or invalid packet content"))?;
    // A mini app update is the DM side's, yet kept in the app's instance store, never the DM
    // archive (note 33, S3).
    Ok(match content {
        Content::Unknown => ReceiveContent::UnknownContent,
        Content::DirectMessageAppUpdate => ReceiveContent::OtherKnown,
        content if content.is_peer_authored_dm_item() => ReceiveContent::DirectMessage,
        _ => ReceiveContent::OtherKnown,
    })
}

pub(super) fn quarantine(
    store: &hub_store::Store,
    account: AccountId,
    source: StoreId,
    copy: &CanonicalBytes<Copy, 278762>,
    now: u64,
    error: MailboxError,
) -> MailboxResult<Action> {
    let state = match &error {
        MailboxError::Inbox(hub_store::InboxStoreError::ContactNotAccepted) => {
            if super::consent::must_wait(store, account, source, copy)? {
                store.mailbox().quarantine_copy(
                    account,
                    source,
                    copy,
                    QuarantineState::PENDING_KEYS,
                    now,
                )?;
                return Ok(Action::Done);
            }
            match store.mailbox().reject_received_copy(account, source, copy) {
                Ok(()) => {}
                Err(error @ MailboxError::Store(_)) => return Err(error),
                Err(_) => store.mailbox().quarantine_copy(
                    account,
                    source,
                    copy,
                    QuarantineState::INTEGRITY_BLOCKED,
                    now,
                )?,
            }
            return Ok(Action::Done);
        }
        // B1: the peer filled its own share of the receive metadata, so its copy is refused
        // with a REJECTED ACK (as a peer filling its quarantine share is) and never fetched
        // again.
        MailboxError::Capacity(hub_store::mailbox::MailboxPool::PeerShare) => {
            store
                .mailbox()
                .reject_received_copy(account, source, copy)?;
            return Ok(Action::Done);
        }
        MailboxError::Inbox(
            hub_store::InboxStoreError::CountQuotaExceeded
            | hub_store::InboxStoreError::ByteQuotaExceeded,
        ) => {
            return Err(MailboxError::Capacity(
                hub_store::mailbox::MailboxPool::Metadata,
            ));
        }
        // An edit dated ahead waits for its time, as a message does.
        MailboxError::Archive(hub_store::MessageArchiveStoreError::EditNotDue { due_at_ms }) => {
            store
                .mailbox()
                .hold_copy_until_due(account, source, copy, *due_at_ms, now)?;
            return Ok(Action::Done);
        }
        // L7: a lost compare-and-swap race is no fault of the copy. It stays held and is tried
        // again on the retry backoff, like a copy still waiting for its keys.
        error if lost_race(error) || matches!(error, MailboxError::Conflict) => {
            QuarantineState::PENDING_KEYS
        }
        // HUNT-apps-1: a mini app update whose instance is not here while its sender's waiting
        // room is full is refused before its receipt; the copy is tried again on the retry
        // backoff, once the instance has landed.
        MailboxError::Inbox(hub_store::InboxStoreError::MessageArchive(
            hub_store::MessageArchiveStoreError::Webxdc(hub_store::WebxdcStateError::WaitingFull),
        )) => QuarantineState::PENDING_KEYS,
        MailboxError::PendingAuthority
        | MailboxError::Crypto(hub_crypto::CryptoError::RecipientSlotNotFound) => {
            QuarantineState::PENDING_KEYS
        }
        MailboxError::Unsupported(_) | MailboxError::Canonical(CanonicalWireError::Unknown(_)) => {
            QuarantineState::UNSUPPORTED_AUTHORITY
        }
        MailboxError::Crypto(_)
        | MailboxError::Canonical(_)
        | MailboxError::Inbox(hub_store::InboxStoreError::AudioControlExpired)
        | MailboxError::ImmutableConflict
        | MailboxError::Archive(_)
        | MailboxError::Authority(_)
        | MailboxError::Outbox(_)
        | MailboxError::Relationship(_)
        | MailboxError::Inbox(_)
        | MailboxError::NotFound
        | MailboxError::Stale
        | MailboxError::Integrity(_)
        | MailboxError::InvalidInput(_) => QuarantineState::INTEGRITY_BLOCKED,
        _ => return Err(error),
    };
    tracing::debug!(?state, ?error, "mailbox copy retained without an effect");
    store
        .mailbox()
        .quarantine_copy(account, source, copy, state, now)?;
    Ok(Action::Done)
}
