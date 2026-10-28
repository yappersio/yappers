//! Data-only complete recovery authority and retained friend route evidence share
//! the same local activation binding. This capability is not a wire/stored body.
#![deny(missing_docs)]
#![deny(warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use hub_core::{manifest::DeviceManifest, manifest_authority::ManifestAuthorityCommitment};

/// Complete locally selected history, bound to the restoring endpoint and attempt.
/// A friend may additionally supply verified routes; encrypted recovery need not.
#[derive(Clone)]
pub struct AccountRestoreSnapshot {
    /// Root account established by the complete verified governance closure.
    pub account_id: AccountId,
    /// Exact local restoring endpoint, checked against the pending journal/vault.
    pub claimant_endpoint_id: IrohEndpointId,
    /// Local nonzero attempt binding; this is not remote freshness evidence.
    pub nonce: [u8; 32],
    /// Exact manifest projected by the complete accepted governance.
    pub manifest: DeviceManifest,
    /// Existing exact closure commitment used by the restored device's activation.
    pub commitment: ManifestAuthorityCommitment,
}
impl Store {
    /// Prepares complete data-only mailbox authority for the existing root
    /// authorization/activation transaction. The caller separately verifies the
    /// encrypted recovery publisher against every gathered source before this.
    /// No card is fabricated; this operation neither installs account state nor grants a slot.
    pub fn prepare_mailbox_account_restore_history(
        &self,
        authority: &hub_viewbase::ValidatedMailboxAuthority,
        claimant_endpoint_id: IrohEndpointId,
        nonce: [u8; 32],
    ) -> StoreResult<VerifiedAccountRestoreHistory> {
        if claimant_endpoint_id.as_bytes() == &[0; 32] || nonce == [0; 32] {
            return Err(StoreError::IdentityInitCorrupt("restore local binding"));
        }
        let manifest = authority
            .manifest()
            .map_err(|_| StoreError::IdentityInitCorrupt("restore complete manifest"))?;
        let operations = authority.operations();
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(manifest, operations)
                .map_err(|_| StoreError::IdentityInitCorrupt("restore closure commitment"))?;
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog
            .validate_and_insert(manifest, operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("restore manifest proof"))?;
        let validated = catalog.validated_manifest(manifest.manifest_id).ok_or(
            StoreError::IdentityInitCorrupt("restore validated manifest"),
        )?;
        Ok(VerifiedAccountRestoreHistory {
            snapshot: AccountRestoreSnapshot {
                account_id: authority.account(),
                claimant_endpoint_id,
                nonce,
                manifest: manifest.clone(),
                commitment,
            },
            governance: operations.to_vec(),
            manifest: validated,
            card: None,
            friend_snapshot: None,
        })
    }
}

impl VerifiedAccountRestoreHistory {
    /// Exact validated friend transport snapshot, including routes and retained
    /// extensions. Data-only encrypted mailbox recovery returns None; callers
    /// must never fabricate a friend snapshot from the neutral local selection.
    pub fn friend_snapshot(&self) -> Option<&hub_core::friend_recovery::RecoveryReadSnapshot> {
        self.friend_snapshot.as_ref()
    }
}

pub(super) fn require_friend_snapshot(
    snapshot: &hub_core::friend_recovery::RecoveryReadSnapshot,
) -> StoreResult<()> {
    use hub_core::codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body};
    let check = || -> Result<(), CanonicalWireError> {
        let bytes = encode_canonical_body(snapshot)?;
        decode_canonical_body::<hub_core::friend_recovery::RecoveryReadSnapshot>(&bytes)?;
        Ok(())
    };
    check().map_err(|error| match error {
        CanonicalWireError::Unknown(part) => StoreError::UnknownBody(part),
        _ => StoreError::IdentityInitCorrupt("invalid restore snapshot"),
    })
}
#[cfg(test)]
mod tests;
