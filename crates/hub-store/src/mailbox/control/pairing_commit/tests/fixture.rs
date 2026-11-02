//! Current signed pending-device and roster fixture for same-writer tests.
use super::*;
use crate::mailbox::test_support::{Entropy, Fixture, owner_image, owner_service};
use hub_core::{
    bounded::BoundedVec,
    governance::GovernanceRefs,
    mailbox::{
        provisioning::{ActivationRule, RosterSlot},
        sync_types::MailboxSyncState,
    },
    wire::Ed25519Signature,
};
use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret, mailbox::slot_id};
use hub_viewbase::{ManifestCatalog, ValidatedMailboxAuthority};

pub(super) struct Plan {
    pub(super) device: DeviceKeyBundle,
    pub(super) operation: GovernanceEnvelope,
    pub(super) frontier: Vec<GovernanceOpId>,
    pub(super) manifest: ValidatedManifest,
    pub(super) authority: ValidatedMailboxAuthority,
    pub(super) state: MailboxSyncState,
    pub(super) certificate: CanonicalBytes<DeviceCertificate, 262>,
}

pub(super) fn plan(f: &Fixture) -> Plan {
    let delta = f
        .store
        .governance()
        .prepare_full_closure(
            f.local.authority.operations(),
            f.local.authority.governance_heads(),
        )
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    let state = owner_image(f, 1, 1, 1);
    let current = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state.clone(), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(current).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut Entropy(155)).unwrap();
    let frontier = f.local.authority.governance_heads().to_vec();
    let operation = f
        .local
        .root
        .authorize_pending_device(
            &device,
            IrohEndpointSecret::from_bytes([156; 32]).endpoint_id(),
            GovernanceRefs::new(frontier.clone()).unwrap(),
            2,
        )
        .unwrap();
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(operation.clone());
    let authority =
        ValidatedMailboxAuthority::validate(f.local.account(), operations.clone()).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest().unwrap(), &operations)
        .unwrap();
    let manifest = catalog
        .validated_manifest(authority.manifest().unwrap().manifest_id)
        .unwrap();
    let certificate = f
        .local
        .root
        .sign_mailbox_device_certificate(DeviceCertificate {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_key: device.signing_key().public_key().into_bytes(),
            encryption_key: device.encryption_key().public_key().into_bytes(),
            pending: true,
            authorization_id: operation.unsigned.governance_op_id.into_bytes(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
    let rule = CanonicalBytes::from_value(&ActivationRule {
        account: f.local.account(),
        device: device.device_id(),
        generation: device.generation(),
        signing_key: certificate.signing_key,
        authorization_id: certificate.authorization_id,
        ext: Default::default(),
    })
    .unwrap();
    let mut state = state;
    state.rosters = BoundedVec::new(
        state
            .rosters
            .as_slice()
            .iter()
            .map(|exact| {
                let mut roster = exact.decode().unwrap();
                let key = device
                    .derive_mailbox_slot(roster.store_id, roster.allocation)
                    .unwrap();
                let mut slots = roster.slots.as_slice().to_vec();
                slots.push(
                    CanonicalBytes::from_value(&RosterSlot {
                        slot: slot_id(key.public_key(), roster.store_id).unwrap(),
                        slot_key: key.public_key().into_bytes(),
                        pending: true,
                        activation_rule: Some(rule.clone()),
                        ext: Default::default(),
                    })
                    .unwrap(),
                );
                slots.sort_by_key(|slot| slot.decode().unwrap().slot);
                roster.slots = BoundedVec::new(slots).unwrap();
                roster.revision += 1;
                let root = f
                    .local
                    .mnemonic
                    .derive_mailbox_root(roster.store_id)
                    .unwrap();
                CanonicalBytes::from_value(
                    &root
                        .recovery_signing()
                        .sign_root_slot_roster(owner_service().public_key(), roster)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    let certificate = CanonicalBytes::from_value(&certificate).unwrap();
    let mut certificates = state.certificates.as_slice().to_vec();
    certificates.push(certificate.clone());
    state.certificates = BoundedVec::new(certificates).unwrap();
    Plan {
        device,
        operation,
        frontier,
        manifest,
        authority,
        state,
        certificate,
    }
}

pub(super) fn prepared<'a>(
    f: &Fixture,
    plan: &'a Plan,
    kind: PairingCommitKind,
) -> PairingAuthorityCommitInput<'a> {
    PairingAuthorityCommitInput {
        operation: &plan.operation,
        expected_frontier: if kind == PairingCommitKind::Append {
            &plan.frontier
        } else {
            plan.authority.governance_heads()
        },
        manifest: &plan.manifest,
        kind,
        authority: f
            .store
            .mailbox()
            .prepare_control_authority(f.local.account(), plan.authority.clone())
            .unwrap(),
        mailbox: Some(
            f.store
                .mailbox()
                .prepare_control_image(f.local.account(), plan.state.clone(), |_| {
                    Some(owner_service().public_key())
                })
                .unwrap(),
        ),
        certificate: plan.certificate.clone(),
    }
}
