//! Atomic accepted-contact manifest refresh adoption.

use hub_core::{
    account_view::AccountViewCheckpoint,
    codec::decode_canonical_body,
    governance::RootGovernanceEnvelope,
    ids::{AccountId, ManifestId},
    peer_governance::PeerGovernanceFrontier,
    wire::ContactState,
};
use hub_crypto::CryptographicallyVerifiedHubCard;
use hub_viewbase::{ValidatedManifest, validate_complete_governance};
use redb::{ReadableTable, WriteTransaction};

use crate::{
    HubCardPutOutcome, HubCardStoreError, ManifestStoreError, PeerGovernanceStoreError, Store,
    StoreError, account_view, hub_card, manifest, peer_governance, schema,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedContactManifestAdoption {
    local_account: AccountId,
    peer_account: AccountId,
    manifest_id: ManifestId,
    peer_governance_frontier: PeerGovernanceFrontier,
    hub_card_outcome: HubCardPutOutcome,
}

impl AcceptedContactManifestAdoption {
    #[must_use]
    pub const fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub const fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    #[must_use]
    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub const fn peer_governance_frontier(&self) -> &PeerGovernanceFrontier {
        &self.peer_governance_frontier
    }

    #[must_use]
    pub const fn hub_card_outcome(&self) -> HubCardPutOutcome {
        self.hub_card_outcome
    }
}

impl Store {
    pub fn adopt_accepted_contact_manifest(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        governance: &[RootGovernanceEnvelope],
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
    ) -> Result<AcceptedContactManifestAdoption, AcceptedContactManifestAdoptionError> {
        if local_account == peer_account
            || validated_manifest.manifest().id_body.account_id != peer_account
            || verified_card.card().unsigned.account_id != peer_account
            || verified_card.resolved_manifest() != validated_manifest.manifest()
            || verified_card
                .card()
                .unsigned
                .inline_manifest_proof
                .is_some()
        {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }

        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);

        require_accepted_contact(&write, local_account, peer_account)?;
        if crate::peer_governance_refresh::refresh_exists_in_write(
            &write,
            local_account,
            peer_account,
        )? {
            return Err(PeerGovernanceStoreError::RefreshInProgress.into());
        }
        peer_governance::validate_closure(local_account, peer_account, governance)?;
        let complete = validate_complete_governance(peer_account, governance)
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
        let authority = complete
            .authority_snapshot()
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
        if authority.manifest() != validated_manifest.manifest() {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }

        let frontier =
            peer_governance::merge_in_write(&write, local_account, peer_account, governance)?;
        manifest::put_trusted_in_write(&write, validated_manifest)?;
        let hub_card_outcome = hub_card::put_accepted_contact_in_write(
            &write,
            local_account,
            validated_manifest,
            verified_card,
            governance,
        )?;
        account_view::invalidate_in_write(&write, local_account)?;
        write.commit().map_err(StoreError::from)?;

        Ok(AcceptedContactManifestAdoption {
            local_account,
            peer_account,
            manifest_id: validated_manifest.manifest_id(),
            peer_governance_frontier: frontier,
            hub_card_outcome,
        })
    }
}

fn require_accepted_contact(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), AcceptedContactManifestAdoptionError> {
    let checkpoints = write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
    let checkpoint = checkpoints
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(AcceptedContactManifestAdoptionError::AccountViewUnavailable)?;
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| AcceptedContactManifestAdoptionError::InvalidAccountView)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| AcceptedContactManifestAdoptionError::InvalidAccountView)?;
    if checkpoint.account_id != local_account {
        return Err(AcceptedContactManifestAdoptionError::InvalidAccountView);
    }
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[index].state == ContactState::ACCEPTED
        });
    if !accepted {
        return Err(AcceptedContactManifestAdoptionError::ContactNotAccepted);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum AcceptedContactManifestAdoptionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceStoreError),
    #[error(transparent)]
    HubCard(#[from] HubCardStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error("current account-view checkpoint is unavailable")]
    AccountViewUnavailable,
    #[error("current account-view checkpoint is invalid")]
    InvalidAccountView,
    #[error("peer is not an accepted contact in the current account view")]
    ContactNotAccepted,
    #[error("peer governance closure is invalid")]
    InvalidGovernance,
    #[error("manifest refresh authority does not match the accepted contact")]
    AuthorityMismatch,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use hub_core::{
        account_view::{
            AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
            AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewIdBody,
            AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
            derive_account_view_id,
        },
        bounded::BoundedVec,
        codec::encode_canonical_body,
        device_sync::SyncHeads,
        document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
        governance::{GovernanceRefs, RootGovernanceEnvelope},
        hub_card::HubCardUnsigned,
        ids::{
            AccountId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId,
            RelationshipEventId,
        },
        manifest::{
            ActiveDevices, DeviceManifest, DirectAddresses, GovernanceProofOperations,
            ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, RelayUrls,
            TransportBindingUnsigned, derive_manifest_id,
        },
        relationship_store::RelationshipQuarantineFrontier,
        view::{
            ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
            RelationshipGovernanceHeads,
        },
        wire::{ContactState, FriendSubmissionSecret, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, verify_hub_card,
    };
    use hub_viewbase::{ManifestCatalog, validate_complete_governance};

    const PEER_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct ScriptEntropy {
        values: [[u8; 32]; 3],
        index: usize,
    }

    impl EntropySource for ScriptEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.copy_from_slice(&self.values[self.index]);
            self.index += 1;
            Ok(())
        }
    }

    struct PeerFixture {
        account: AccountId,
        governance: Vec<RootGovernanceEnvelope>,
        old_manifest: ValidatedManifest,
        old_card: CryptographicallyVerifiedHubCard,
        manifest: ValidatedManifest,
        card: CryptographicallyVerifiedHubCard,
        inline_card: CryptographicallyVerifiedHubCard,
    }

    impl PeerFixture {
        fn new() -> Self {
            let root = AccountMnemonic::import(PEER_MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let old_device = DeviceKeyBundle::generate(
                1,
                &mut ScriptEntropy {
                    values: [[10; 32], [11; 32], [12; 32]],
                    index: 0,
                },
            )
            .unwrap();
            let current_device = DeviceKeyBundle::generate(
                1,
                &mut ScriptEntropy {
                    values: [[13; 32], [14; 32], [15; 32]],
                    index: 0,
                },
            )
            .unwrap();
            let mailbox = MailboxInboxId::from_bytes([20; 32]);
            let old_binding = old_device
                .sign_transport_binding(TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    device_id: old_device.device_id(),
                    device_generation: old_device.generation(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([21; 32]),
                    addressing_generation: 1,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                })
                .unwrap();
            let current_binding = current_device
                .sign_transport_binding(TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    device_id: current_device.device_id(),
                    device_generation: current_device.generation(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([24; 32]),
                    addressing_generation: 1,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                })
                .unwrap();
            let authorize_old = root
                .authorize_device(
                    &old_device,
                    old_binding.clone(),
                    mailbox,
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let old_governance = vec![authorize_old.clone()];
            let authorize_current = root
                .authorize_device(
                    &current_device,
                    current_binding.clone(),
                    mailbox,
                    GovernanceRefs::new(vec![authorize_old.unsigned.governance_op_id]).unwrap(),
                    1,
                )
                .unwrap();
            let revoke_old = root
                .revoke_device(
                    old_device.device_id(),
                    old_device.generation(),
                    0,
                    None,
                    GovernanceRefs::new(vec![authorize_current.unsigned.governance_op_id]).unwrap(),
                    2,
                )
                .unwrap();
            let governance = vec![authorize_old, authorize_current, revoke_old];
            let old_complete =
                validate_complete_governance(root.account_id(), &old_governance).unwrap();
            let old_manifest = old_complete
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
            let complete = validate_complete_governance(root.account_id(), &governance).unwrap();
            let manifest = complete.authority_snapshot().unwrap().manifest().clone();
            let old_validated = validated_manifest(&old_manifest, &old_governance);
            let validated = validated_manifest(&manifest, &governance);
            let mut proof_operations = old_governance.clone();
            proof_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
            let old_proof = ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: old_manifest.clone(),
                governance_operations: GovernanceProofOperations::new(proof_operations).unwrap(),
                checkpoint: None,
            };
            let old_card = old_device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch: 1,
                    signer_device_id: old_device.device_id(),
                    signer_device_generation: old_device.generation(),
                    signer_public_key: old_device.signing_key().public_key(),
                    transport_binding: old_binding,
                    manifest_id: old_manifest.manifest_id,
                    manifest_generation: old_manifest.id_body.generation,
                    inline_manifest_proof: Some(
                        ManifestProofBytes::new(encode_canonical_body(&old_proof).unwrap())
                            .unwrap(),
                    ),
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([22; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: mailbox,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([23; 16]),
                })
                .unwrap();
            let card = current_device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch: 2,
                    signer_device_id: current_device.device_id(),
                    signer_device_generation: current_device.generation(),
                    signer_public_key: current_device.signing_key().public_key(),
                    transport_binding: current_binding.clone(),
                    manifest_id: manifest.manifest_id,
                    manifest_generation: manifest.id_body.generation,
                    inline_manifest_proof: None,
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([22; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: mailbox,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([23; 16]),
                })
                .unwrap();
            let mut current_proof_operations = governance.clone();
            current_proof_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
            let current_proof = ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: manifest.clone(),
                governance_operations: GovernanceProofOperations::new(current_proof_operations)
                    .unwrap(),
                checkpoint: None,
            };
            let inline_card = current_device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch: 2,
                    signer_device_id: current_device.device_id(),
                    signer_device_generation: current_device.generation(),
                    signer_public_key: current_device.signing_key().public_key(),
                    transport_binding: current_binding,
                    manifest_id: manifest.manifest_id,
                    manifest_generation: manifest.id_body.generation,
                    inline_manifest_proof: Some(
                        ManifestProofBytes::new(encode_canonical_body(&current_proof).unwrap())
                            .unwrap(),
                    ),
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([22; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: mailbox,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([23; 16]),
                })
                .unwrap();
            Self {
                account: root.account_id(),
                governance,
                old_manifest: old_validated,
                old_card: verify_hub_card(&old_card, &old_manifest).unwrap(),
                manifest: validated,
                card: verify_hub_card(&card, &manifest).unwrap(),
                inline_card: verify_hub_card(&inline_card, &manifest).unwrap(),
            }
        }
    }

    #[test]
    fn pairing_contact_install_accepts_synced_inline_authority() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([2; 32]);
        let peer = PeerFixture::new();
        {
            let store = Store::open(Some(temp.path())).unwrap();
            let write = store.database().begin_write().unwrap();
            crate::hub_card::put_pairing_contact_in_write(
                &write,
                local,
                &peer.manifest,
                &peer.inline_card,
                &peer.governance,
            )
            .unwrap();
            write.commit().unwrap();
        }
        let reopened = Store::open(Some(temp.path())).unwrap();
        let current = reopened.hub_cards().current(peer.account).unwrap().unwrap();
        assert_eq!(current.manifest(), peer.manifest.manifest());
        assert!(current.cards()[0].unsigned.inline_manifest_proof.is_some());
    }

    fn validated_manifest(
        manifest: &DeviceManifest,
        governance: &[RootGovernanceEnvelope],
    ) -> ValidatedManifest {
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(manifest, governance).unwrap();
        catalog.validated_manifest(manifest.manifest_id).unwrap()
    }

    #[test]
    fn accepted_contact_adoption_is_atomic_and_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = PeerFixture::new();
        {
            let store = Store::open(Some(temp.path())).unwrap();
            store
                .hub_cards()
                .put(&peer.old_manifest, &peer.old_card)
                .unwrap();
            install_checkpoint(
                &store,
                local,
                peer.account,
                peer.old_manifest.manifest_id(),
                ContactState::ACCEPTED,
            );
            let adopted = store
                .adopt_accepted_contact_manifest(
                    local,
                    peer.account,
                    &peer.governance,
                    &peer.manifest,
                    &peer.card,
                )
                .unwrap();
            assert_eq!(adopted.local_account(), local);
            assert_eq!(adopted.peer_account(), peer.account);
            assert_eq!(adopted.manifest_id(), peer.manifest.manifest_id());
            assert_eq!(adopted.hub_card_outcome(), HubCardPutOutcome::Updated);
            assert!(
                store
                    .account_views()
                    .load_current_checkpoint(local)
                    .unwrap()
                    .is_none()
            );
        }
        let reopened = Store::open(Some(temp.path())).unwrap();
        let current = reopened.hub_cards().current(peer.account).unwrap().unwrap();
        assert_eq!(current.manifest(), peer.manifest.manifest());
        assert!(current.cards()[0].unsigned.inline_manifest_proof.is_none());
        assert_eq!(
            reopened
                .manifests()
                .get_trusted(peer.account, peer.old_manifest.manifest_id())
                .unwrap(),
            Some(peer.old_manifest.manifest().clone())
        );
        assert_eq!(
            reopened
                .manifests()
                .get_trusted(peer.account, peer.manifest.manifest_id())
                .unwrap(),
            Some(peer.manifest.manifest().clone())
        );
        assert_eq!(
            reopened
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .unwrap()
                .operations,
            peer.governance
        );
    }

    #[test]
    fn non_accepted_contact_leaves_peer_state_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([2; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::PENDING,
        );
        assert!(matches!(
            store.adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
            ),
            Err(AcceptedContactManifestAdoptionError::ContactNotAccepted)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
    }

    #[test]
    fn identical_card_is_idempotent_across_local_accounts() {
        let temp = tempfile::tempdir().unwrap();
        let first = AccountId::from_bytes([3; 32]);
        let second = AccountId::from_bytes([4; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            first,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        store
            .adopt_accepted_contact_manifest(
                first,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
            )
            .unwrap();
        install_checkpoint(
            &store,
            second,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let adopted = store
            .adopt_accepted_contact_manifest(
                second,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
            )
            .unwrap();
        assert_eq!(
            adopted.hub_card_outcome(),
            HubCardPutOutcome::AlreadyPresent
        );
        assert!(
            store
                .peer_governance()
                .snapshot(second, peer.account)
                .unwrap()
                .is_some()
        );
    }

    fn install_checkpoint(
        store: &Store,
        local: AccountId,
        peer: AccountId,
        peer_manifest: ManifestId,
        state: ContactState,
    ) {
        let local_manifest = empty_manifest(local);
        let descriptor = SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: local,
            peer_account: peer,
            generation: 1,
        });
        let requested = provenance(30, peer, peer_manifest);
        let accepted = (state == ContactState::ACCEPTED)
            .then(|| provenance(31, local, local_manifest.manifest_id));
        let id_body = AccountViewIdBody {
            version: WireVersion::new(),
            account_id: local,
            manifest: local_manifest.clone(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
            profile: None,
            contacts: ContactViews::new(vec![ContactView {
                version: WireVersion::new(),
                peer_account: peer,
                state,
                request_id: Some(FriendRequestId::from_bytes([32; 16])),
                requested: Some(requested),
                accepted,
                private_policy_operation_id: None,
            }])
            .unwrap(),
            room_memberships: BoundedVec::new(Vec::new()).unwrap(),
            activity_retention: None,
            activity: BoundedVec::new(Vec::new()).unwrap(),
        };
        let peer_frontier =
            peer_governance::build_frontier(local, peer, 0, false, &BTreeMap::new()).unwrap();
        let checkpoint = AccountViewCheckpoint {
            version: WireVersion::new(),
            account_id: local,
            frontier: AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id: local,
                governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
                source_heads: BoundedVec::new(Vec::new()).unwrap(),
                quarantine: RelationshipQuarantineFrontier::empty(local).unwrap(),
                documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                    document_id: descriptor.derive_document_id().unwrap(),
                    descriptor,
                    revision: 1,
                    heads: SyncHeads::new(Vec::new()).unwrap(),
                }])
                .unwrap(),
                peer_governance: AccountPeerGovernanceFrontiers::new(vec![peer_frontier]).unwrap(),
            },
            snapshot: AccountViewSnapshot {
                version: WireVersion::new(),
                view_id: derive_account_view_id(&id_body).unwrap(),
                id_body,
            },
        };
        checkpoint.validate_integrity().unwrap();
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
            .unwrap()
            .insert(
                local.as_bytes().as_slice(),
                encode_canonical_body(&checkpoint).unwrap().as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
    }

    fn empty_manifest(account: AccountId) -> DeviceManifest {
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: account,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([40; 32]),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn provenance(
        marker: u8,
        event_account: AccountId,
        author_manifest_id: ManifestId,
    ) -> RelationshipEventProvenance {
        RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: RelationshipEventId::from_bytes([marker; 32]),
            event_account,
            author_manifest_id,
            governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
            freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
        }
    }
}
