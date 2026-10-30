//! Shared genuine governance signatures for reducer and request-anchor tests.
use crate::governance::*;
use hub_core::{
    governance::{DeviceActivatedPayload, GovernanceActionPayload, GovernanceRefs},
    governance::{
        DeviceAuthorizedPayload, GovernanceActionKind, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceUnsigned, derive_governance_op_id,
    },
    ids::IrohEndpointId,
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), EntropyError> {
        out.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}
pub(crate) fn root() -> RootSigningKey {
    AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap()
}
pub(crate) fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}
pub(crate) fn unsigned(
    account: AccountId,
    kind: GovernanceActionKind,
    payload: Vec<u8>,
    parents: Vec<GovernanceOpId>,
    height: u64,
    schema: u16,
) -> GovernanceUnsigned {
    let body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: account,
        parents: GovernanceRefs::new(parents).unwrap(),
        logical_height: height,
        action_kind: kind,
        action_schema_version: schema,
        action_payload: GovernanceActionPayload::new(payload).unwrap(),
        ext: Default::default(),
    };
    GovernanceUnsigned {
        version: WireVersion::new(),
        governance_op_id: derive_governance_op_id(&body).unwrap(),
        id_body: body,
    }
}
pub(crate) fn authorize(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    parents: Vec<GovernanceOpId>,
    height: u64,
    schema: u16,
) -> GovernanceEnvelope {
    root.sign_mailbox_governance(unsigned(
        root.account_id(),
        GovernanceActionKind::AUTHORIZE,
        encode_canonical_body(&DeviceAuthorizedPayload {
            version: WireVersion::new(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
            ext: Default::default(),
        })
        .unwrap(),
        parents,
        height,
        schema,
    ))
    .unwrap()
}
pub(crate) fn activate(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    authorization: &GovernanceEnvelope,
) -> GovernanceEnvelope {
    device
        .sign_mailbox_activation(unsigned(
            root.account_id(),
            GovernanceActionKind::DEVICE_ACTIVATED,
            encode_canonical_body(&DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: authorization.unsigned.governance_op_id,
                bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                    [9; 32],
                ),
                ext: Default::default(),
            })
            .unwrap(),
            vec![authorization.unsigned.governance_op_id],
            authorization.unsigned.id_body.logical_height + 1,
            1,
        ))
        .unwrap()
}
