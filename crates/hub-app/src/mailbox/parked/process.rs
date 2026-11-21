//! Current authority is rechecked before exact parked evidence becomes a semantic effect.
use super::ReplayIssue;
use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    ids::{AccountId, DeliveryId},
    mailbox::copy::InnerKind,
    packet::PacketEnvelope,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_store::mailbox::{
    MailboxError, MailboxResult, own_history::PreparedOwnHistory, parked::ParkedMailbox,
};
use std::sync::Arc;

pub(super) enum Action {
    Done,
    Retained,
    Own(Box<PreparedOwnHistory>),
}

pub(super) fn prepare(
    app: &crate::HubApp,
    row: ParkedMailbox,
    device: &DeviceKeyBundle,
    retained: &[Arc<DeviceKeyBundle>],
    now_ms: u64,
) -> MailboxResult<Action> {
    let result = prepare_known(app, &row, device, retained, now_ms);
    match result {
        Err(error) if issue(&error) == ReplayIssue::Unsupported => {
            app.store().mailbox().retain_parked_mailbox(&row)?;
            Ok(Action::Retained)
        }
        result => result,
    }
}
fn prepare_known(
    app: &crate::HubApp,
    row: &ParkedMailbox,
    device: &DeviceKeyBundle,
    retained: &[Arc<DeviceKeyBundle>],
    now_ms: u64,
) -> MailboxResult<Action> {
    let inner = row.inner()?;
    let keys = retained.iter().map(Arc::as_ref).collect::<Vec<_>>();
    let repo = app.store().mailbox();
    match inner.kind() {
        InnerKind::OWN_HISTORY => repo
            .prepare_own_history_replay(row, device, &keys, &mut OsEntropy)
            .map(|prepared| Action::Own(Box::new(prepared))),
        InnerKind::PACKET => {
            let packet: PacketEnvelope = decode_canonical_body(inner.artifact())?;
            let content = super::super::receive::classify_packet(&packet)?;
            let prepared =
                repo.prepare_receive_replay(row, device, &keys, &mut OsEntropy, content)?;
            let profile = prepared.profile_card().cloned();
            let result = repo.commit_receive(prepared)?;
            if result.rejected {
                notify(app, row.account(), Some(row.peer()), None);
                return Ok(Action::Done);
            }
            if !result.new_delivery {
                return Ok(Action::Retained);
            }
            if let Some(card) = profile
                && matches!(
                    app.profile_search()
                        .cache_peer_profile_card(row.account(), &card, now_ms),
                    Ok(hub_store::ProfileCachePutOutcome::Inserted
                        | hub_store::ProfileCachePutOutcome::Updated)
                )
            {
                app.notify_contact_profiles_changed(row.account());
            }
            notify(app, row.account(), Some(row.peer()), None);
            Ok(Action::Done)
        }
        kind => Err(MailboxError::Unsupported(
            hub_core::codec::UnknownPart::Kind(kind.code()),
        )),
    }
}
pub(super) fn issue(error: &MailboxError) -> ReplayIssue {
    match error {
        MailboxError::Unsupported(_) | MailboxError::Canonical(CanonicalWireError::Unknown(_)) => {
            ReplayIssue::Unsupported
        }
        MailboxError::Crypto(hub_crypto::CryptoError::UnsupportedMailboxBody) => {
            ReplayIssue::Unsupported
        }
        MailboxError::PendingAuthority
        | MailboxError::StateChanged
        | MailboxError::NotFound
        | MailboxError::Crypto(hub_crypto::CryptoError::RecipientSlotNotFound)
        | MailboxError::Archive(hub_store::MessageArchiveStoreError::PreparedStateChanged) => {
            ReplayIssue::Deferred
        }
        _ => ReplayIssue::Invalid,
    }
}
/// What a committed own-history copy asks of this device beyond its archive (owner decision
/// 2026-11-21): a sibling's DM read dismisses that conversation's notices here, and a sibling's
/// Space read positions are adopted as account sync's are. An adoption fault leaves them to
/// account sync, which carries them too.
pub(crate) fn own_reads(
    app: &crate::HubApp,
    account: AccountId,
    result: &hub_store::mailbox::own_history::OwnHistoryCommit,
) {
    if result.read
        && let Some(peer) = result.peer
    {
        app.read_elsewhere(
            account,
            crate::ReadElsewhere::Direct {
                peer_account_id: peer,
            },
        );
    }
    if let Some(reads) = &result.space_reads
        && let Err(error) = crate::scoped_room::adopt_sibling_reads(
            app,
            &crate::sibling_wake::read_positions(reads),
        )
    {
        tracing::debug!(?error, "own carrier: Space reads adoption deferred");
    }
}

pub(crate) fn notify(
    app: &crate::HubApp,
    account: AccountId,
    peer: Option<AccountId>,
    cancelled: Option<DeliveryId>,
) {
    app.notify_dm_history_changed(account);
    if let Some(target) = cancelled {
        app.dm_delivery_settled(target);
        app.request_dm_pin_cleanup();
    }
    if let Some(peer) = peer {
        let _ = app.publish_state_invalidation(
            account,
            [
                crate::StateInvalidationScope::Conversation {
                    peer_account_id: peer,
                },
                crate::StateInvalidationScope::Activity,
            ],
        );
    }
}
