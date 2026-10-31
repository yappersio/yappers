//! Both root activation and control restoration require a current recovery publisher
//! after every source contributes to the gathered governance union.
use super::*;
use hub_core::ids::IrohEndpointId;

/// Local restore-journal binding, independent of any remote transport snapshot.
pub struct RecoveryHistoryBinding {
    /// Restoring device endpoint already recorded in the local pending journal.
    pub claimant: IrohEndpointId,
    /// Exact nonzero nonce of the same root-owned local restore attempt.
    pub nonce: [u8; 32],
}

/// Prepares neutral complete history for the existing root activation owner.
/// It installs no routes, mailbox secrets, device membership or account state.
/// Revoked publishers and declared-lost devices require fresh root reconciliation.
pub fn prepare_recovery_history(
    store: &hub_store::Store,
    account: AccountId,
    candidates: &[RecoveryCandidate],
    gathered: &[ValidatedMailboxAuthority],
    devices_declared_lost: bool,
    binding: RecoveryHistoryBinding,
) -> Result<hub_store::VerifiedAccountRestoreHistory, RestoreError> {
    let authority = gather_authority(store, account, candidates, gathered, devices_declared_lost)?;
    store
        .prepare_mailbox_account_restore_history(&authority, binding.claimant, binding.nonce)
        .map_err(hub_store::mailbox::MailboxError::from)
        .map_err(AuthorityError::from)
        .map_err(RestoreError::from)
}

pub(super) fn gather_authority(
    store: &hub_store::Store,
    account: AccountId,
    candidates: &[RecoveryCandidate],
    gathered: &[ValidatedMailboxAuthority],
    devices_declared_lost: bool,
) -> Result<ValidatedMailboxAuthority, RestoreError> {
    if candidates.is_empty() || candidates.len() > 3 || gathered.len() > 8 {
        return Err(RestoreError::Sources);
    }
    if devices_declared_lost {
        return Err(RestoreError::ResetRequired);
    }
    let mut authority = store
        .mailbox()
        .load_control_authority(account, account)
        .map_err(AuthorityError::from)?;
    for incoming in candidates
        .iter()
        .map(|value| &value.authority)
        .chain(gathered)
    {
        if incoming.account() != account {
            return Err(RestoreError::Sources);
        }
        authority = Some(match authority {
            Some(previous) => previous.union(incoming).map_err(AuthorityError::from)?,
            None => incoming.clone(),
        });
    }
    let authority = authority.ok_or(RestoreError::Sources)?;
    authority
        .manifest()
        .map_err(|_| RestoreError::ResetRequired)?;
    let mut jobs = std::collections::BTreeSet::new();
    let mut current = false;
    for candidate in candidates {
        if candidate.account != account || !jobs.insert(candidate.job) {
            return Err(RestoreError::Sources);
        }
        current |= current_publisher(candidate, &authority)?;
    }
    if !current {
        return Err(RestoreError::ResetRequired);
    }
    Ok(authority)
}

/// A rejected publisher contributes governance evidence, but no secret or recovered settings.
pub(super) fn current_publisher(
    candidate: &RecoveryCandidate,
    authority: &ValidatedMailboxAuthority,
) -> Result<bool, RestoreError> {
    let publisher = candidate
        .start
        .publisher
        .decode()
        .map_err(AuthorityError::from)?;
    let manifest = authority
        .manifest()
        .map_err(|_| RestoreError::ResetRequired)?;
    Ok(
        !authority.known_revoked(publisher.device_id, publisher.device_generation)
            && manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|device| {
                    device.device_id == publisher.device_id
                        && device.device_generation == publisher.device_generation
                        && device.signing_public_key.as_bytes() == &publisher.signing_key
                        && device.encryption_public_key.as_bytes() == &publisher.encryption_key
                }),
    )
}
