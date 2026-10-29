//! Root-before-fetch, exact pending activation, revocation and artifact-binding vectors.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use hub_core::bounded::BoundedBytes;
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::governance::DeviceActivatedPayload;
use hub_core::governance::GovernanceEnvelope;
use hub_core::governance::GovernanceRefs;
use hub_core::ids::GovernanceOpId;
use hub_core::mailbox::authority::AuthorityLocator;
use hub_core::mailbox::authority::AuthorityRoute;
use hub_core::mailbox::authority::OfflineAuthority;
use hub_core::mailbox::ids::GrantId;
use hub_core::mailbox::ids::StoreId;
use hub_core::mailbox::provisioning::ActivationRule;
use hub_core::mailbox::service::StoreIntroduction;
use hub_core::mailbox::ticket::DeviceCertificate;
use hub_core::pairing_bootstrap::PairingBootstrapHash;
use hub_core::wire::Ed25519Signature;
use hub_core::wire::WireVersion;
use zeroize::Zeroizing;

use super::*;
use crate::{DeviceKeyBundle, RootSigningKey};

struct Fixed;
impl crate::EntropySource for Fixed {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), crate::EntropyError> {
        bytes.fill(7);
        Ok(())
    }
}

pub(super) fn fixture() -> (
    RootSigningKey,
    DeviceKeyBundle,
    DeviceCertificate,
    GovernanceEnvelope,
) {
    let root = RootSigningKey::from_seed(Zeroizing::new([9; 32]));
    let device = DeviceKeyBundle::generate(1, &mut Fixed).unwrap();
    let certificate = root
        .sign_mailbox_device_certificate(DeviceCertificate {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_key: device.signing_key().public_key().into_bytes(),
            encryption_key: device.encryption_key().public_key().into_bytes(),
            pending: true,
            authorization_id: [4; 32],
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
    let activation = device
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: GovernanceOpId::from_bytes([4; 32]),
                bootstrap_hash: PairingBootstrapHash::from_bytes([5; 32]),
                ext: Default::default(),
            },
            GovernanceRefs::new(vec![GovernanceOpId::from_bytes([4; 32])]).unwrap(),
            1,
        )
        .unwrap();
    (root, device, certificate, activation)
}

fn locator() -> AuthorityLocator {
    let introduction = StoreIntroduction {
        store_id: StoreId::from_bytes([0x11; 16]),
        endpoint: [8; 32],
        service_key: [6; 32],
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: 9000,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&introduction).unwrap(),
        record_id: [7; 32],
        read_grant: GrantId::from_bytes([1; 16]),
        read_seed: [2; 32],
        ext: Default::default(),
    };
    AuthorityLocator {
        manifest_id: [3; 32],
        revision: 1,
        plaintext_hash: [6; 32],
        seal_key: [8; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    }
}

pub(super) fn evidence(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    certificate: &DeviceCertificate,
    activation: Option<&GovernanceEnvelope>,
    artifact: &[u8],
) -> OfflineAuthority {
    let mut evidence = OfflineAuthority {
        certificate: CanonicalBytes::from_value(certificate).unwrap(),
        account: CanonicalBytes::from_value(&locator()).unwrap(),
        activation: activation.map(|value| CanonicalBytes::from_value(value).unwrap()),
        artifact_hash: *blake3::hash(artifact).as_bytes(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let (seed, _) = device.secret_parts();
    evidence.signature = MailboxSigningKey::from_seed(seed)
        .sign_persistent(
            PersistentDomain::ArtifactAuthority,
            &[root.account_id().as_bytes()],
            &evidence.unsigned_bytes().unwrap(),
        )
        .unwrap();
    evidence
}

#[test]
fn pending_activation_requires_exact_authorization_device_key_and_commitment() {
    let (root, device, certificate, activation) = fixture();
    let mut rule = ActivationRule {
        account: root.account_id(),
        device: device.device_id(),
        generation: device.generation(),
        signing_key: certificate.signing_key,
        authorization_id: certificate.authorization_id,
        ext: Default::default(),
    };
    verify_activation(&rule, &activation).unwrap();
    rule.authorization_id = [8; 32];
    assert!(verify_activation(&rule, &activation).is_err());
    rule.authorization_id = certificate.authorization_id;
    rule.generation += 1;
    assert!(verify_activation(&rule, &activation).is_err());
    rule.generation = device.generation();
    rule.signing_key = [8; 32];
    assert!(verify_activation(&rule, &activation).is_err());
    let mut forged = activation.clone();
    forged.signature = Ed25519Signature::from_bytes([0; 64]);
    rule.signing_key = certificate.signing_key;
    assert!(verify_activation(&rule, &forged).is_err());
}

#[test]
fn offline_fast_path_needs_no_snapshot_fetch_but_obeys_known_revocation() {
    let (root, device, certificate, activation) = fixture();
    let evidence = evidence(&root, &device, &certificate, Some(&activation), b"artifact");
    let verified = verify_offline_authority(
        root.account_id(),
        device.device_id(),
        device.generation(),
        &evidence,
        b"artifact",
        |_, _| false,
    )
    .unwrap();
    assert_eq!(verified.manifest_id(), &[3; 32]);
    assert_eq!(verified.signing_key(), device.signing_key().public_key());
    assert!(
        verify_offline_authority(
            root.account_id(),
            device.device_id(),
            device.generation(),
            &evidence,
            b"changed artifact",
            |_, _| false
        )
        .is_err()
    );
    assert!(
        verify_offline_authority(
            root.account_id(),
            device.device_id(),
            device.generation(),
            &evidence,
            b"artifact",
            |_, _| true
        )
        .is_err()
    );
    assert!(
        verify_offline_authority(
            root.account_id(),
            device.device_id(),
            device.generation() + 1,
            &evidence,
            b"artifact",
            |_, _| false
        )
        .is_err()
    );
}

#[test]
fn active_reissue_omits_activation_and_old_frozen_pending_evidence_stays_valid() {
    let (root, device, pending, activation) = fixture();
    let original = evidence(&root, &device, &pending, Some(&activation), b"artifact");
    let mut active = pending.clone();
    active.pending = false;
    let active = root.sign_mailbox_device_certificate(active).unwrap();
    let updated = evidence(&root, &device, &active, None, b"new artifact");
    verify_offline_authority(
        root.account_id(),
        device.device_id(),
        device.generation(),
        &updated,
        b"new artifact",
        |_, _| false,
    )
    .unwrap();
    verify_offline_authority(
        root.account_id(),
        device.device_id(),
        device.generation(),
        &original,
        b"artifact",
        |_, _| false,
    )
    .unwrap();
    let mut corrupt = active;
    corrupt.pending = true;
    assert!(verify_certificate(root.account_id(), &corrupt).is_err());
}
