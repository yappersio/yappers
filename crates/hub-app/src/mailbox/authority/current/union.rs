//! Own mailbox point indexes follow the canonical account frontier before publication captures them.
use super::*;
pub(super) fn synchronize(
    store: &Store,
    current: &crate::CurrentManifestAuthority,
) -> Result<(), AuthorityPublishError> {
    let account = current.manifest().id_body.account_id;
    let own = store
        .mailbox()
        .load_control_authority(account, account)?
        .ok_or(AuthorityPublishError::Pending)?;
    let heads = current.manifest().id_body.governance_heads.as_slice();
    if own.governance_heads() == heads {
        return Ok(());
    }
    let incoming =
        hub_viewbase::ValidatedMailboxAuthority::validate(account, current.operations().to_vec())
            .map_err(|_| AuthorityPublishError::Pending)?;
    let prepared = store
        .mailbox()
        .prepare_control_authority(account, incoming)?;
    if prepared.authority().governance_heads() != heads {
        return Err(AuthorityPublishError::Pending);
    }
    store.install_pairing_mailbox(prepared, None)?;
    Ok(())
}

pub(super) fn merge_remote(
    store: &Store,
    local: &super::super::frozen::FrozenAuthoritySnapshot,
    remote: &super::super::frozen::FrozenAuthoritySnapshot,
) -> Result<bool, AuthorityPublishError> {
    if reconcile::contains(local, remote)? {
        return Ok(false);
    }
    let account = remote.authority().account();
    let prepared = store
        .mailbox()
        .prepare_control_authority(account, remote.authority().clone())?;
    let closure = hub_viewbase::ValidatedGovernanceClosure::validate(
        account,
        prepared.authority().operations().iter().cloned(),
    )
    .map_err(|_| AuthorityPublishError::Pending)?;
    // Both own-account CAS checks precede either union's commit.
    store
        .merge_pairing_governance(closure.validated_manifest(), prepared)
        .map_err(|_| AuthorityPublishError::Pending)?;
    Ok(true)
}
