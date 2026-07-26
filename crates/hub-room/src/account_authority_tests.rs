use hub_core::{
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{
        AccountId, IrohEndpointId, MailboxInboxId, ManifestAuthorityEvidenceSetHash, ManifestId,
        RoomId,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
        RelayUrls, TransportBinding, TransportBindingUnsigned,
    },
    manifest_authority::ManifestAuthorityCommitment,
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion, X25519PublicKey},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{MAX_TRUSTED_MANIFESTS, reduce_governance, validate_complete_governance};

use crate::{AcceptedRoomAccountAuthority, RoomAccountAuthorityError};

const ROOM: RoomId = RoomId::from_bytes([90; 32]);
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct Fixture {
    root: RootSigningKey,
    envelopes: Vec<RootGovernanceEnvelope>,
    current: DeviceManifest,
    historical: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let first_device = device(1);
        let second_device = device(2);
        let first = authorize(
            &root,
            &first_device,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
            1,
        );
        let historical = reduce_governance(root.account_id(), std::slice::from_ref(&first))
            .unwrap()
            .manifest
            .unwrap();
        let second = authorize(
            &root,
            &second_device,
            GovernanceRefs::new(vec![first.unsigned.governance_op_id]).unwrap(),
            1,
            2,
        );
        let mut envelopes = vec![first, second];
        envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
        let current = validate_complete_governance(root.account_id(), &envelopes)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        Self {
            root,
            envelopes,
            current,
            historical,
        }
    }

    fn commitment(&self) -> ManifestAuthorityCommitment {
        ManifestAuthorityCommitment::from_manifest_and_envelopes(&self.current, &self.envelopes)
            .unwrap()
    }

    fn authority(&self) -> AcceptedRoomAccountAuthority {
        AcceptedRoomAccountAuthority::new(
            ROOM,
            self.root.account_id(),
            self.commitment(),
            self.envelopes.clone(),
            vec![self.historical.clone()],
        )
        .unwrap()
    }
}

#[test]
fn accepts_complete_room_scoped_authority() {
    let fixture = Fixture::new();
    let authority = fixture.authority();

    assert_eq!(authority.room_id(), ROOM);
    assert_eq!(authority.account_id(), fixture.root.account_id());
    assert_eq!(authority.current_manifest(), &fixture.current);
    assert_eq!(
        authority.historical_manifests(),
        std::slice::from_ref(&fixture.historical)
    );
    assert_eq!(authority.governance_envelopes(), fixture.envelopes);
}

#[test]
fn rejects_zero_room_or_account_scope() {
    for (room_id, account_id) in [
        (RoomId::from_bytes([0; 32]), AccountId::from_bytes([1; 32])),
        (ROOM, AccountId::from_bytes([0; 32])),
    ] {
        assert!(matches!(
            AcceptedRoomAccountAuthority::new(
                room_id,
                account_id,
                invalid_commitment(account_id),
                Vec::new(),
                Vec::new(),
            ),
            Err(RoomAccountAuthorityError::InvalidScope)
        ));
    }
}

#[test]
fn rejects_historical_manifests_over_catalog_capacity_before_crypto() {
    let account_id = AccountId::from_bytes([1; 32]);
    let max_historical_manifests = MAX_TRUSTED_MANIFESTS - 1;
    let historical_manifests = vec![unvalidated_manifest(account_id); MAX_TRUSTED_MANIFESTS];

    assert!(matches!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            account_id,
            invalid_commitment(account_id),
            Vec::new(),
            historical_manifests,
        ),
        Err(RoomAccountAuthorityError::HistoricalManifestLimitExceeded {
            actual,
            limit,
        }) if actual == MAX_TRUSTED_MANIFESTS && limit == max_historical_manifests
    ));
}

#[test]
fn rejects_tampered_same_size_envelope() {
    let fixture = Fixture::new();
    let mut envelopes = fixture.envelopes.clone();
    envelopes[0].root_signature = Ed25519Signature::from_bytes([0; 64]);

    assert!(matches!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            fixture.root.account_id(),
            fixture.commitment(),
            envelopes,
            Vec::new(),
        ),
        Err(RoomAccountAuthorityError::InvalidCommitment)
    ));
}

#[test]
fn rejects_wrong_account_and_commitment_target() {
    let fixture = Fixture::new();
    assert!(matches!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            AccountId::from_bytes([91; 32]),
            fixture.commitment(),
            fixture.envelopes.clone(),
            Vec::new(),
        ),
        Err(RoomAccountAuthorityError::AccountMismatch)
    ));

    let mut commitment = fixture.commitment();
    commitment.target_manifest_generation += 1;
    assert!(matches!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            fixture.root.account_id(),
            commitment,
            fixture.envelopes.clone(),
            Vec::new(),
        ),
        Err(RoomAccountAuthorityError::CommitmentTargetMismatch)
    ));
}

#[test]
fn rejects_invalid_historical_manifest() {
    let fixture = Fixture::new();
    let mut invalid = fixture.historical.clone();
    invalid.manifest_id = ManifestId::from_bytes([0; 32]);

    assert!(matches!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            fixture.root.account_id(),
            fixture.commitment(),
            fixture.envelopes.clone(),
            vec![invalid],
        ),
        Err(RoomAccountAuthorityError::InvalidHistoricalManifest)
    ));
}

#[test]
fn rejects_duplicate_historical_manifest() {
    let fixture = Fixture::new();
    assert!(matches!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            fixture.root.account_id(),
            fixture.commitment(),
            fixture.envelopes.clone(),
            vec![fixture.historical.clone(), fixture.historical.clone()],
        ),
        Err(RoomAccountAuthorityError::DuplicateHistoricalManifest)
    ));
}

#[test]
fn borrowed_room_authority_uses_validated_catalog() {
    let fixture = Fixture::new();
    let authority = fixture.authority();
    let borrowed = authority.as_room_authority(&[]);

    assert_eq!(borrowed.account_id(), fixture.root.account_id());
    assert_eq!(
        borrowed.manifests.manifest(fixture.current.manifest_id),
        Some(&fixture.current)
    );
    assert_eq!(
        borrowed.manifests.manifest(fixture.historical.manifest_id),
        Some(&fixture.historical)
    );
}

struct MarkerEntropy(u8);

impl EntropySource for MarkerEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.checked_add(1).ok_or(EntropyError::Unavailable)?;
        Ok(())
    }
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut MarkerEntropy(marker)).unwrap()
}

fn authorize(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    parents: GovernanceRefs,
    logical_height: u64,
    marker: u8,
) -> RootGovernanceEnvelope {
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    root.authorize_device(
        device,
        binding,
        MailboxInboxId::from_bytes([42; 32]),
        parents,
        logical_height,
    )
    .unwrap()
}

fn invalid_commitment(account_id: AccountId) -> ManifestAuthorityCommitment {
    ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id,
        target_manifest_id: ManifestId::from_bytes([2; 32]),
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([3; 32]),
        operation_count: 1,
        aggregate_closure_byte_count: 1,
    }
}

fn unvalidated_manifest(account_id: AccountId) -> DeviceManifest {
    let device_id = hub_core::ids::DeviceId::from_bytes([4; 32]);
    let binding = TransportBinding {
        version: WireVersion::new(),
        unsigned: TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id,
            device_generation: 1,
            iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        },
        device_signature: Ed25519Signature::from_bytes([6; 64]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: ManifestId::from_bytes([7; 32]),
        id_body: ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id,
                device_generation: 1,
                signing_public_key: Ed25519PublicKey::from_bytes([8; 32]),
                encryption_public_key: X25519PublicKey::from_bytes([9; 32]),
                transport_binding: binding,
            }])
            .unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([10; 32]),
        },
    }
}
