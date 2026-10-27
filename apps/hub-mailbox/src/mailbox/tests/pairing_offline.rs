//! Approved pending rosters need only joiner keys for activation and grant-zero storage.
//! This exercises custody/transport; application bootstrap/journal gates are separate.
use super::fixture::*;
use hub_core::{
    governance::{DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceRefs},
    ids::{AccountId, GovernanceOpId, IrohEndpointId},
    mailbox_next::{
        authority::ActivationEnvelope,
        bootstrap::SlotProposal,
        ids::AllocationId,
        inbox::{Get, Pending},
        provisioning::ActivationRule,
        ticket::DeviceCertificate,
    },
    pairing_bootstrap::PairingBootstrapHash,
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::protocols::mailbox::{ClientError, MailboxSession};

struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}
struct Approval {
    account: AccountId,
    authorization: GovernanceOpId,
    certificate: DeviceCertificate,
    rosters: Vec<RootSlotRoster>,
}

/// Root-only work ends here. The subsequent client function receives no root key or seed.
fn approve(
    root: &hub_crypto::RootSigningKey,
    public_device: DeviceAuthorizedPayload,
    proposed_slots: &[SlotProposal],
    stores: &[&Fixture],
) -> Approval {
    let operation = root
        .authorize_pending_device_payload(
            public_device.clone(),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let authorization = operation.unsigned.governance_op_id;
    let certificate = root
        .sign_mailbox_device_certificate(DeviceCertificate {
            device_id: public_device.device_id,
            device_generation: public_device.device_generation,
            signing_key: public_device.signing_public_key.into_bytes(),
            encryption_key: public_device.encryption_public_key.into_bytes(),
            pending: true,
            authorization_id: authorization.into_bytes(),
            root_signature: zero(),
            ext: Default::default(),
        })
        .unwrap();
    let rule = CanonicalBytes::from_value(&ActivationRule {
        account: root.account_id(),
        device: public_device.device_id,
        generation: public_device.device_generation,
        signing_key: certificate.signing_key,
        authorization_id: authorization.into_bytes(),
        ext: Default::default(),
    })
    .unwrap();
    let rosters = stores
        .iter()
        .map(|store| {
            let mut roster = store.roster.clone();
            // Possession/membership verification has separate crypto/app coverage.
            // This root-only fixture receives public proposal fields, never joiner keys.
            let proposed = proposed_slots
                .iter()
                .find(|slot| slot.store_id == roster.store_id)
                .unwrap();
            assert_eq!(proposed.allocation, roster.allocation);
            let mut slots = roster.slots.as_slice().to_vec();
            slots.push(
                CanonicalBytes::from_value(&RosterSlot {
                    slot: proposed.slot,
                    slot_key: proposed.slot_key,
                    pending: true,
                    activation_rule: Some(rule.clone()),
                    ext: Default::default(),
                })
                .unwrap(),
            );
            slots.sort_by_key(|slot| slot.decode().unwrap().slot);
            roster.slots = BoundedVec::new(slots).unwrap();
            roster.revision += 1;
            store
                .recovery
                .recovery_signing()
                .sign_root_slot_roster(store.service.service_key(), roster)
                .unwrap()
        })
        .collect();
    Approval {
        account: root.account_id(),
        authorization,
        certificate,
        rosters,
    }
}

#[tokio::test]
async fn both_pending_stores_activate_and_serve_own_history_without_another_root_signature() {
    let words = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
    let p = Fixture::with_recovery(
        80,
        false,
        words
            .derive_mailbox_root(StoreId::from_bytes([80; 16]))
            .unwrap(),
    )
    .await;
    let s = Fixture::with_recovery(
        82,
        false,
        words
            .derive_mailbox_root(StoreId::from_bytes([82; 16]))
            .unwrap(),
    )
    .await;
    let device = DeviceKeyBundle::generate(1, &mut Entropy(170)).unwrap();
    let proposals = [&p, &s]
        .iter()
        .map(|store| {
            let key = device
                .derive_mailbox_slot(store.roster.store_id, store.roster.allocation)
                .unwrap();
            key.sign_slot_proposal(
                words.derive_root_signing_key().unwrap().account_id(),
                device.device_id(),
                device.generation(),
                &hub_crypto::mailbox_next::SlotProposalContext::pairing([8; 32]),
                SlotProposal {
                    store_id: store.roster.store_id,
                    allocation: store.roster.allocation,
                    slot: hub_crypto::mailbox_next::slot_id(
                        key.public_key(),
                        store.roster.store_id,
                    )
                    .unwrap(),
                    slot_key: key.public_key().into_bytes(),
                    slot_signature: zero(),
                    ext: Default::default(),
                },
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let approval = approve(
        &words.derive_root_signing_key().unwrap(),
        DeviceAuthorizedPayload {
            version: WireVersion::new(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([190; 32]),
            ext: Default::default(),
        },
        &proposals,
        &[&p, &s],
    );
    drop(words);
    let p_session = connect(&p.network, *p.session.binding().remote_endpoint(), 191).await;
    let s_session = connect(&s.network, *s.session.binding().remote_endpoint(), 192).await;
    // Neither the helper nor its arguments retain root signing/recovery authority.
    let p_contact = contact_copy(&p, 193).await;
    let s_contact = contact_copy(&s, 194).await;
    joiner_only(
        &device,
        &approval,
        &[p_session, s_session],
        &[p_contact, s_contact],
        p.clock.wall_ms,
    )
    .await;
    p.close().await;
    s.close().await;
}

#[path = "pairing_offline/client.rs"]
mod client;
use client::joiner_only;

async fn contact_copy(store: &Fixture, sender: u8) -> (MailboxSession, Put) {
    let session = connect(
        &store.network,
        *store.session.binding().remote_endpoint(),
        sender,
    )
    .await;
    let mut request = Put {
        copy: CanonicalBytes::from_value(&store.copy(45, SizeClass::KIB_1)).unwrap(),
        signature: zero(),
        ext: Default::default(),
    };
    request.signature = store
        .writer
        .sign_command(
            session.binding().exporter(),
            &[37; 16],
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    (session, request)
}
