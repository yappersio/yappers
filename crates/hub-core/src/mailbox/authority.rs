//! Portable author evidence and bounded authority snapshots (I04, I21, I34).

use super::ids::*;
use super::mailbox_body;
use super::service::StoreIntroduction;
use super::ticket::DeviceCertificate;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalShapeError,
    governance::GovernanceEnvelope,
    ids::AccountId,
    wire::Ed25519Signature,
};

mailbox_body! {
    /// Read capability and carried signed service introduction for one snapshot.
    AuthorityRoute, max=622, ext=64, {
        /// Service introduction, which must match an existing catalog trust pin.
        store: CanonicalBytes<StoreIntroduction, 476>,
        /// Exact snapshot identity, or zero in latest mode.
        record_id: [u8; 32],
        /// Read-only authority grant, never inbox or recovery authorization.
        read_grant: GrantId,
        /// Private signing seed for the read grant.
        read_seed: [u8; 32],
    }
}
mailbox_body! {
    /// Latest or pinned account snapshot locator; never a per-message retention hint.
    AuthorityLocator, max=1419, ext=64, {
        /// Sender manifest ID for pinned mode, zero in latest mode.
        manifest_id: [u8; 32],
        /// Pinned snapshot revision, zero in latest mode.
        revision: u64,
        /// Pinned complete plaintext digest, zero in latest mode.
        plaintext_hash: [u8; 32],
        /// XChaCha authority page sealing key, retained in both modes.
        seal_key: [u8; 32],
        /// Distinct introduced sources, maximum two.
        routes: BoundedVec<CanonicalBytes<AuthorityRoute, 622>, 2>,
    }; validate = validate_locator
}
impl AuthorityLocator {
    /// Whether all snapshot identity fields select the latest record.
    pub fn is_latest(&self) -> bool {
        self.manifest_id == [0; 32] && self.revision == 0 && self.plaintext_hash == [0; 32]
    }
}
fn validate_locator(value: &AuthorityLocator) -> Result<(), CanonicalShapeError> {
    if value.routes.is_empty() || value.seal_key == [0; 32] {
        return Err(CanonicalShapeError::new(
            "locator requires sources and a sealing key",
        ));
    }
    let latest = value.is_latest();
    if !latest
        && (value.manifest_id == [0; 32] || value.revision == 0 || value.plaintext_hash == [0; 32])
    {
        return Err(CanonicalShapeError::new(
            "locator mixes latest and pinned fields",
        ));
    }
    let mut stores = std::collections::BTreeSet::new();
    for bytes in value.routes.as_slice() {
        let route = bytes.decode().map_err(super::validation::child_error)?;
        let store = route
            .store
            .decode()
            .map_err(super::validation::child_error)?;
        if (route.record_id == [0; 32]) != latest
            || route.read_grant.is_zero()
            || route.read_seed == [0; 32]
            || !stores.insert(store.store_id)
        {
            return Err(CanonicalShapeError::new(
                "invalid or duplicate authority source",
            ));
        }
    }
    Ok(())
}
mailbox_body! {
    /// Root-certified evidence binding one exact artifact to its author account.
    OfflineAuthority, max=3896, ext=64, {
        /// Author device certificate checked before any network authority fetch.
        certificate: CanonicalBytes<DeviceCertificate, 262>,
        /// Pinned author snapshot, matching the packet's sender manifest.
        account: CanonicalBytes<AuthorityLocator, 1419>,
        /// Mandatory DEVICE_ACTIVATED for a pending certificate; absent otherwise.
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
        /// BLAKE3 of the complete immutable artifact bytes.
        artifact_hash: [u8; 32],
        /// Certified author signature under hub.mailbox.artifact-authority.v1.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_offline
}
fn validate_offline(value: &OfflineAuthority) -> Result<(), CanonicalShapeError> {
    let certificate = value
        .certificate
        .decode()
        .map_err(super::validation::child_error)?;
    let account = value
        .account
        .decode()
        .map_err(super::validation::child_error)?;
    if certificate.pending != value.activation.is_some() || account.is_latest() {
        return Err(CanonicalShapeError::new(
            "offline authority requires pinned state and exact activation presence",
        ));
    }
    Ok(())
}
mailbox_body! {
    /// Signed account snapshot prefix; governance follows as bounded pages.
    AccountAuthorityStart, max=328162, ext=64, {
        /// Account whose manifest and governance are supplied.
        account: AccountId,
        /// Complete canonical manifest, checked by the account authority validator.
        manifest: BoundedBytes<262144>,
        /// Canonical compact account card; inline manifest proofs are forbidden here.
        card: BoundedBytes<65536>,
        /// Root-certified publishing device.
        publisher: CanonicalBytes<DeviceCertificate, 262>,
        /// Snapshot revision, changed only with manifest/governance state.
        revision: u64,
        /// Number of following governance pages.
        governance_pages: u32,
        /// Total governance plaintext bytes, at most 64 MiB.
        governance_bytes: u32,
        /// Digest of the full canonical governance stream.
        governance_digest: [u8; 32],
        /// Account device signature under hub.mailbox.account-authority.v1.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_authority_start
}
mailbox_body! {
    /// Ordered governance page; existing closure validation remains authoritative.
    GovernancePage, max=262000, ext=64, {
        /// Zero-based page index.
        index: u32,
        /// Canonical operations with individual extension boundaries.
        operations: BoundedVec<CanonicalBytes<crate::governance::GovernanceEnvelope, 262000>, 512>,
        /// Whether this is the last declared governance page.
        last: bool,
    }
}

fn validate_authority_start(value: &AccountAuthorityStart) -> Result<(), CanonicalShapeError> {
    use crate::{codec::decode_canonical_body, hub_card::HubCard, manifest::DeviceManifest};
    let card = decode_canonical_body::<HubCard>(value.card.as_slice())
        .map_err(super::validation::child_error)?;
    if card.unsigned.inline_manifest_proof.is_some() {
        return Err(CanonicalShapeError::new(
            "authority snapshot requires a compact card without inline proof",
        ));
    }
    let manifest = decode_canonical_body::<DeviceManifest>(value.manifest.as_slice())
        .map_err(super::validation::child_error)?;
    if value.account != manifest.id_body.account_id || value.governance_bytes > 64 * 1024 * 1024 {
        return Err(CanonicalShapeError::new(
            "authority snapshot account or governance bound mismatch",
        ));
    }
    card.validate_manifest_binding(&manifest)
}
