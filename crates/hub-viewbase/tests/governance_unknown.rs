//! Governance operations this build does not read: the even/odd rule on action codes.
//!
//! An unknown even action is a verified no-op link; an unknown odd action, or one under an unknown
//! signer, leaves the account's authority where this build can read it and says it needs a newer
//! app.

use hub_core::{
    bounded::BoundedBytes,
    governance::{
        GovernanceEnvelope, GovernanceOpIdBody, GovernanceRefs, GovernanceSigner,
        GovernanceUnsigned, derive_governance_op_id,
    },
    ids::{AccountId, GovernanceOpId, IrohEndpointId},
    wire::{Ed25519Signature, GovernanceActionKind, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    GovernanceReduction, GovernanceRejectionReason, MailboxAuthorityError,
    ValidatedMailboxAuthority, reduce_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct Fixture {
    root: RootSigningKey,
}

impl Fixture {
    fn new() -> Self {
        Self {
            root: AccountMnemonic::import(MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap(),
        }
    }

    fn account(&self) -> AccountId {
        self.root.account_id()
    }

    fn authorize(
        &self,
        device: &DeviceKeyBundle,
        parents: GovernanceRefs,
        height: u64,
    ) -> GovernanceEnvelope {
        self.root
            .authorize_device(
                device,
                IrohEndpointId::from_bytes([device.device_id().into_bytes()[0]; 32]),
                parents,
                height,
            )
            .unwrap()
    }

    fn unsigned(
        &self,
        kind: u16,
        schema: u16,
        parents: GovernanceRefs,
        height: u64,
    ) -> GovernanceUnsigned {
        let id_body = GovernanceOpIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account(),
            parents,
            logical_height: height,
            action_kind: GovernanceActionKind::from_code(kind).unwrap(),
            action_schema_version: schema,
            action_payload: BoundedBytes::new(vec![0x5a; 9]).unwrap(),
        };
        GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        }
    }

    /// A root-signed action this build does not read.
    fn root_unknown(
        &self,
        kind: u16,
        schema: u16,
        parents: GovernanceRefs,
        height: u64,
    ) -> GovernanceEnvelope {
        self.root
            .sign_governance(self.unsigned(kind, schema, parents, height))
            .unwrap()
    }

    /// An action under a signature this build never checks: it needs a newer app either way.
    fn unsigned_unknown(
        &self,
        kind: u16,
        signer: GovernanceSigner,
        parents: GovernanceRefs,
        height: u64,
    ) -> GovernanceEnvelope {
        GovernanceEnvelope {
            signer,
            unsigned: self.unsigned(kind, 1, parents, height),
            signature: Ed25519Signature::from_bytes([7; 64]),
        }
    }
}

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

fn device(byte: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[byte; 32], [byte + 50; 32], [byte + 100; 32]],
            index: 0,
        },
    )
    .unwrap()
}

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
    GovernanceRefs::new(ids.into()).unwrap()
}

fn id(operation: &GovernanceEnvelope) -> GovernanceOpId {
    operation.unsigned.governance_op_id
}

fn reason(
    reduction: &GovernanceReduction,
    operation: &GovernanceEnvelope,
) -> GovernanceRejectionReason {
    reduction
        .rejected
        .iter()
        .find(|node| node.governance_op_id == id(operation))
        .unwrap()
        .reason
        .clone()
}

#[test]
fn an_even_unknown_action_mid_chain_is_a_link_that_changes_no_device() {
    let fixture = Fixture::new();
    let (a, b) = (device(1), device(2));
    let first = fixture.authorize(&a, refs([]), 0);
    // Even kinds no build reads: 4 is DEVICE_ACTIVATED now, so 8 stands in for it.
    for (kind, schema) in [(6, 1), (0x0400, 7), (8, 2)] {
        let unknown = fixture.root_unknown(kind, schema, refs([id(&first)]), 1);
        let second = fixture.authorize(&b, refs([id(&unknown)]), 2);
        let with = reduce_governance(
            fixture.account(),
            &[first.clone(), unknown.clone(), second.clone()],
        )
        .unwrap();
        assert!(with.rejected.is_empty() && with.buffered.is_empty());
        assert_eq!(with.accepted.len(), 3);
        assert_eq!(with.governance_heads, vec![id(&second)]);
        assert!(!with.needs_newer_app());

        let direct = fixture.authorize(&b, refs([id(&first)]), 1);
        let without = reduce_governance(fixture.account(), &[first.clone(), direct]).unwrap();
        let (with, without) = (with.manifest.unwrap(), without.manifest.unwrap());
        assert_eq!(with.id_body.active_devices, without.id_body.active_devices);
        assert_eq!(with.id_body.generation, without.id_body.generation + 1);
    }
}

#[test]
fn an_odd_unknown_action_leaves_authority_at_the_prior_state_and_needs_a_newer_app() {
    let fixture = Fixture::new();
    let (a, b) = (device(1), device(2));
    let first = fixture.authorize(&a, refs([]), 0);
    let prior = reduce_governance(fixture.account(), std::slice::from_ref(&first)).unwrap();
    // An odd unknown kind, and AUTHORIZE (odd) at an unknown schema.
    for (kind, schema) in [(7, 1), (GovernanceActionKind::AUTHORIZE.code(), 3)] {
        let unknown = GovernanceEnvelope {
            signer: GovernanceSigner::Root,
            unsigned: fixture.unsigned(kind, schema, refs([id(&first)]), 1),
            signature: Ed25519Signature::from_bytes([7; 64]),
        };
        let second = fixture.authorize(&b, refs([id(&unknown)]), 2);
        let reduction = reduce_governance(
            fixture.account(),
            &[first.clone(), unknown.clone(), second.clone()],
        )
        .unwrap();
        assert!(reduction.needs_newer_app());
        assert_eq!(
            reason(&reduction, &unknown),
            GovernanceRejectionReason::NeedsNewerApp
        );
        assert_eq!(
            reason(&reduction, &second),
            GovernanceRejectionReason::InvalidParent {
                parent: id(&unknown)
            }
        );
        assert_eq!(reduction.governance_heads, prior.governance_heads);
        assert_eq!(reduction.manifest, prior.manifest);
        assert!(matches!(
            ValidatedMailboxAuthority::validate(
                fixture.account(),
                vec![first.clone(), unknown, second]
            ),
            Err(MailboxAuthorityError::NeedsNewerApp)
        ));
    }
}

#[test]
fn an_unknown_signer_on_an_even_action_needs_a_newer_app() {
    let fixture = Fixture::new();
    let first = fixture.authorize(&device(1), refs([]), 0);
    for key in [None, Some(device(1).signing_key().public_key())] {
        let unknown = fixture.unsigned_unknown(
            6,
            GovernanceSigner::Unknown { code: 2, key },
            refs([id(&first)]),
            1,
        );
        let child = fixture.authorize(&device(2), refs([id(&unknown)]), 2);
        let reduction =
            reduce_governance(fixture.account(), &[first.clone(), unknown.clone(), child]).unwrap();
        assert!(reduction.needs_newer_app());
        assert_eq!(
            reason(&reduction, &unknown),
            GovernanceRejectionReason::NeedsNewerApp
        );
        assert_eq!(reduction.accepted.len(), 1);
    }
}

#[test]
fn a_forged_even_unknown_action_is_rejected_with_its_descendants() {
    let fixture = Fixture::new();
    let first = fixture.authorize(&device(1), refs([]), 0);
    let mut forged = fixture.root_unknown(6, 1, refs([id(&first)]), 1);
    let mut signature = forged.signature.into_bytes();
    signature[0] ^= 1;
    forged.signature = Ed25519Signature::from_bytes(signature);
    let child = fixture.authorize(&device(2), refs([id(&forged)]), 2);
    let reduction =
        reduce_governance(fixture.account(), &[first, forged.clone(), child.clone()]).unwrap();
    assert!(!reduction.needs_newer_app());
    assert_eq!(
        reason(&reduction, &forged),
        GovernanceRejectionReason::InvalidCryptography
    );
    assert_eq!(
        reason(&reduction, &child),
        GovernanceRejectionReason::InvalidParent {
            parent: id(&forged)
        }
    );
    assert_eq!(reduction.accepted.len(), 1);
}

#[test]
fn a_device_signed_even_unknown_action_needs_an_active_device_key() {
    let fixture = Fixture::new();
    let a = device(1);
    let first = fixture.authorize(&a, refs([]), 0);
    let by_active = a
        .signing_key()
        .sign_governance_for_test(fixture.unsigned(6, 1, refs([id(&first)]), 1))
        .unwrap();
    let child = fixture.authorize(&device(2), refs([id(&by_active)]), 2);
    let reduction = reduce_governance(
        fixture.account(),
        &[first.clone(), by_active.clone(), child.clone()],
    )
    .unwrap();
    assert!(reduction.rejected.is_empty());
    assert_eq!(reduction.accepted.len(), 3);
    assert!(
        ValidatedMailboxAuthority::validate(
            fixture.account(),
            vec![first.clone(), by_active, child]
        )
        .is_ok()
    );

    // A key no active device holds, with a valid signature: never a link.
    let stranger = device(9);
    let by_stranger = stranger
        .signing_key()
        .sign_governance_for_test(fixture.unsigned(6, 1, refs([id(&first)]), 1))
        .unwrap();
    let child = fixture.authorize(&device(2), refs([id(&by_stranger)]), 2);
    let reduction = reduce_governance(
        fixture.account(),
        &[first.clone(), by_stranger.clone(), child.clone()],
    )
    .unwrap();
    assert_eq!(
        reason(&reduction, &by_stranger),
        GovernanceRejectionReason::UnboundDeviceSigner
    );
    assert_eq!(
        reason(&reduction, &child),
        GovernanceRejectionReason::InvalidParent {
            parent: id(&by_stranger)
        }
    );
    assert_eq!(reduction.accepted.len(), 1);

    // A device-signed genesis has no active device behind it.
    let genesis = a
        .signing_key()
        .sign_governance_for_test(fixture.unsigned(6, 1, refs([]), 0))
        .unwrap();
    let reduction = reduce_governance(fixture.account(), std::slice::from_ref(&genesis)).unwrap();
    assert_eq!(
        reason(&reduction, &genesis),
        GovernanceRejectionReason::UnboundDeviceSigner
    );
}

#[test]
fn a_removed_device_key_cannot_sign_an_even_unknown_action() {
    let fixture = Fixture::new();
    let (a, b) = (device(1), device(2));
    let first = fixture.authorize(&a, refs([]), 0);
    let second = fixture.authorize(&b, refs([id(&first)]), 1);
    let removal = fixture
        .root
        .revoke_device(b.device_id(), 1, 0, None, refs([id(&second)]), 2)
        .unwrap();
    let after = b
        .signing_key()
        .sign_governance_for_test(fixture.unsigned(6, 1, refs([id(&removal)]), 3))
        .unwrap();
    let reduction =
        reduce_governance(fixture.account(), &[first, second, removal, after.clone()]).unwrap();
    assert_eq!(
        reason(&reduction, &after),
        GovernanceRejectionReason::UnboundDeviceSigner
    );
}
