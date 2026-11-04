//! Validates the durable bootstrap seed against the actual joiner and configured pins.
//! Full contact state follows later; no carried service key becomes local trust.
use super::*;
use hub_core::{
    ids::GovernanceOpId,
    mailbox::{bootstrap::PairingBootstrapAccountRoute, sync_types::MailboxSyncState},
};
use hub_store::mailbox::{MailboxError, control::PreparedControlImage};

/// Prepares only the small bootstrap image, after its enclosing bundle is durable.
/// Missing configured authority is PendingAuthority and leaves the raw seed retained.
pub(crate) fn prepare(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    authorization: GovernanceOpId,
    route: &CanonicalBytes<PairingBootstrapAccountRoute, 36624>,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> MailboxResult<PreparedControlImage> {
    let seed = route.decode()?.mailbox.decode()?;
    let certificate = seed.certificate.decode()?;
    hub_crypto::mailbox::verify_certificate(account, &certificate)?;
    if certificate.device_id != device.device_id()
        || certificate.device_generation != device.generation()
        || certificate.signing_key != device.signing_key().public_key().into_bytes()
        || certificate.encryption_key != device.encryption_key().public_key().into_bytes()
        || certificate.authorization_id != authorization.into_bytes()
    {
        return Err(MailboxError::InvalidInput("pairing seed device binding"));
    }
    for exact in seed.rosters.as_slice() {
        let roster = exact.decode()?;
        let signer = device.derive_mailbox_slot(roster.store_id, roster.allocation)?;
        let slot = slot_id(signer.public_key(), roster.store_id)?;
        for entry in roster.slots.as_slice() {
            let entry = entry.decode()?;
            if entry.slot != slot {
                continue;
            }
            if entry.slot_key != signer.public_key().into_bytes() {
                return Err(MailboxError::InvalidInput("pairing seed slot binding"));
            }
            if entry.pending {
                let rule = entry
                    .activation_rule
                    .ok_or(MailboxError::PendingAuthority)?
                    .decode()?;
                if rule.account != account
                    || rule.device != device.device_id()
                    || rule.generation != device.generation()
                    || rule.signing_key != certificate.signing_key
                    || rule.authorization_id != certificate.authorization_id
                {
                    return Err(MailboxError::InvalidInput(
                        "pairing seed activation binding",
                    ));
                }
            }
        }
    }
    store.mailbox().prepare_control_image(
        account,
        MailboxSyncState {
            account,
            publisher_revision: 0,
            mrs: seed.mrs,
            epoch: seed.epoch,
            authority_epoch: seed.authority_epoch,
            request_epoch: seed.request_epoch,
            retained: BoundedVec::new(Vec::new())
                .map_err(|_| MailboxError::InvalidInput("empty retained set"))?,
            rosters: BoundedVec::new(seed.rosters.into_inner())
                .map_err(|_| MailboxError::StoreLimit)?,
            certificates: BoundedVec::new(vec![seed.certificate])
                .map_err(|_| MailboxError::InvalidInput("pairing certificate count"))?,
            grants: BoundedVec::new(Vec::new())
                .map_err(|_| MailboxError::InvalidInput("empty grant set"))?,
            received: BoundedVec::new(Vec::new())
                .map_err(|_| MailboxError::InvalidInput("empty received set"))?,
            own_authority: seed.own_authority,
            root_bootstrap: seed.root_bootstrap,
            ext: hub_core::mailbox::sync_types::AuthorityKeyGeneration {
                key_epoch: seed.ext.key_epoch,
                ..Default::default()
            },
        },
        pins,
    )
}
