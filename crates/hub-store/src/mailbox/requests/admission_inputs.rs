//! Point-read change detection never loads a governance closure or establishes permission.
use super::*;
use hub_core::mailbox::{
    request::RequestPlain, storage_types::client_ticket::ClientControlSemanticRow,
};

impl MailboxRepository<'_> {
    /// Commits the authority, peer frontier, local window/policy and configured pins used by admission.
    /// Expiry is checked separately on every turn, including an otherwise unchanged event.
    pub fn request_admission_inputs(
        &self,
        event: &ClientControlSemanticRow,
        catalog: [u8; 32],
    ) -> MailboxResult<[u8; 32]> {
        let request: RequestPlain = decode_canonical_body(event.body.as_slice())?;
        let certificate =
            hub_crypto::mailbox::verify_live_request_signature(&request, event.account)?;
        let mut hash = blake3::Hasher::new();
        hash.update(&hub_core::FORMAT_LEVEL.to_be_bytes());
        hash.update(&catalog);
        hash.update(&self.store.database_generation().to_be_bytes());
        hash.update(&self.own_control_revision(event.account)?.to_be_bytes());
        hash.update(
            &self
                .store
                .account_views()
                .evidence_revision(event.account)?
                .to_be_bytes(),
        );
        if let Some(authority) = self.control_authority_snapshot(
            event.account,
            event.peer,
            certificate.device_id,
            certificate.device_generation,
        )? {
            hash.update(&authority.fingerprint());
            hash.update(&[
                u8::from(authority.active()),
                u8::from(authority.known_revoked()),
            ]);
        }
        let frontier = self
            .store
            .peer_governance()
            .persisted_frontier_token(event.account, event.peer)
            .map_err(|error| match error {
                crate::PeerGovernanceStoreError::Store(error) => MailboxError::from(error),
                _ => MailboxError::PendingAuthority,
            })?;
        if let Some(frontier) = frontier {
            hash.update(&encode_canonical_body(&frontier)?);
        }
        if let Some(anchor) = request.ext.author_manifest_id {
            let known = self
                .store
                .manifests()
                .get_trusted(event.peer, hub_core::ids::ManifestId::from_bytes(anchor))
                .map_err(|error| match error {
                    crate::ManifestStoreError::Store(error) => MailboxError::from(error),
                    _ => MailboxError::PendingAuthority,
                })?
                .is_some();
            hash.update(&[u8::from(known)]);
        }
        Ok(*hash.finalize().as_bytes())
    }
}
