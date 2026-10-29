//! Relationship governance updates its mailbox point index in the same prepared writer.
//! Room-only peers allocate no mailbox cache; closed governance supplies no latest-record permission.
use super::{
    PeerGovernanceDeltaApplyError as ApplyError, PeerGovernanceDeltaPrepareError as PrepareError,
    PeerGovernanceRepository,
};
use crate::mailbox::{MailboxError, control::PreparedAuthority};
use hub_core::{codec::CanonicalWireError, ids::AccountId};
use hub_viewbase::{ValidatedGovernanceClosure, ValidatedMailboxAuthority};
#[cfg(test)]
mod tests;

pub(super) fn prepare(
    repo: &PeerGovernanceRepository<'_>,
    read: &redb::ReadTransaction,
    local: AccountId,
    closure: &ValidatedGovernanceClosure,
    relationship: bool,
) -> Result<Option<PreparedAuthority>, PrepareError> {
    let peer = closure.account_id();
    let reserved = crate::relationship::reservation::peer_reserved_in_read(read, local, peer)
        .map_err(|_| PrepareError::Corrupt)?;
    let cached = read
        .open_table(crate::mailbox::schema::MAILBOX_AUTHORITIES)?
        .get(crate::mailbox::control::meta_key(local, peer).as_slice())?
        .is_some();
    if !relationship && !reserved && !cached {
        return Ok(None);
    }
    let authority = ValidatedMailboxAuthority::from_verified_closure(closure)
        .map_err(|_| PrepareError::InvalidEvidence)?;
    repo.store
        .mailbox()
        .prepare_control_authority(local, authority)
        .map(Some)
        .map_err(prepare_error)
}
pub(super) fn unchanged(authority: Option<&PreparedAuthority>) -> bool {
    authority
        .is_none_or(|value| value.expected_fingerprint() == Some(value.authority().fingerprint()))
}
pub(super) fn digest(hasher: &mut blake3::Hasher, authority: Option<&PreparedAuthority>) {
    if let Some(value) = authority {
        hasher.update(&[1]);
        hasher.update(value.local_account().as_bytes());
        if let Ok(manifest) = value.authority().manifest() {
            hasher.update(manifest.manifest_id.as_bytes());
        }
        hasher.update(&value.database_generation().to_be_bytes());
        if let Some(expected) = value.expected_fingerprint() {
            hasher.update(&[1]);
            hasher.update(&expected);
        } else {
            hasher.update(&[0]);
        }
        hasher.update(&value.authority().fingerprint());
    } else {
        hasher.update(&[0]);
    }
}
pub(super) fn apply(
    tx: &redb::WriteTransaction,
    authority: Option<&PreparedAuthority>,
) -> Result<(), ApplyError> {
    if let Some(authority) = authority {
        let result = crate::mailbox::control::authority_is_current_in_write(tx, authority)
            .and_then(|current| {
                if current {
                    Ok(())
                } else {
                    crate::mailbox::control::apply_authority_in_write(tx, authority)
                }
            });
        result.map_err(|error| match error {
            MailboxError::Store(error) => ApplyError::Store(error),
            MailboxError::Capacity(_) => ApplyError::QuotaExceeded,
            MailboxError::StateChanged => ApplyError::CasChanged,
            MailboxError::Unsupported(part)
            | MailboxError::Canonical(CanonicalWireError::Unknown(part)) => {
                ApplyError::Store(crate::StoreError::UnknownBody(part))
            }
            _ => ApplyError::Corrupt,
        })?;
    }
    Ok(())
}
fn prepare_error(error: MailboxError) -> PrepareError {
    match error {
        MailboxError::Store(error) => PrepareError::Store(error),
        MailboxError::Capacity(_) => PrepareError::QuotaExceeded,
        MailboxError::StateChanged => PrepareError::CurrentConflict,
        MailboxError::Unsupported(part)
        | MailboxError::Canonical(CanonicalWireError::Unknown(part)) => {
            PrepareError::Store(crate::StoreError::UnknownBody(part))
        }
        _ => PrepareError::Corrupt,
    }
}
