//! Shared signed accounts and exact live-to-semantic handoff use the actual repository verifier.
use super::*;
#[derive(Clone, Copy)]
pub(super) enum Case {
    Normal,
    MissingAnchor,
    WrongAuthorization,
}
pub(super) struct Scene {
    pub(super) alice: Account,
    pub(super) bob: Account,
    pub(super) endpoint: hub_net::IrohEndpoint,
}
impl Scene {
    pub(super) async fn new(case: Case) -> Self {
        let alice = Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            11,
        );
        let bob = Account::new(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
            22,
        );
        alice.knows(&bob);
        bob.knows(&alice);
        let now = hub_core::time::unix_now_ms_saturating();
        crate::friend_test_support::publish_own_discovery(
            alice.app.store(),
            &alice.device,
            &alice.card,
            now,
        );
        let authored = alice
            .app
            .friend_authoring()
            .request(
                alice.device.as_ref(),
                alice.app.current_manifest_authority(alice.id).unwrap(),
                &alice.card,
                &bob.card,
                FriendDisplayName::new("Alice".into()).unwrap(),
                now,
                &mut Entropy(130),
            )
            .unwrap();
        let mut request = authored.request.request.decode().unwrap();
        let mut operations = alice.operations.clone();
        match case {
            Case::Normal => {}
            Case::MissingAnchor => request.ext.author_manifest_id = Some([251; 32]),
            Case::WrongAuthorization => {
                let root = alice.mnemonic.derive_root_signing_key().unwrap();
                let other = DeviceKeyBundle::generate(1, &mut Entropy(181)).unwrap();
                let op = root
                    .authorize_device(
                        &other,
                        IrohEndpointSecret::from_bytes([183; 32]).endpoint_id(),
                        GovernanceRefs::new(vec![operations[0].unsigned.governance_op_id]).unwrap(),
                        1,
                    )
                    .unwrap();
                let mut certificate = request.mailbox().unwrap().certificate.decode().unwrap();
                certificate.authorization_id = op.unsigned.governance_op_id.into_bytes();
                request.ext.mailbox.as_mut().unwrap().certificate = CanonicalBytes::from_value(
                    &root.sign_mailbox_device_certificate(certificate).unwrap(),
                )
                .unwrap();
                operations.push(op);
            }
        }
        request = alice.device.sign_mailbox_request(request).unwrap();
        let repo = bob.app.store().mailbox();
        let stage = repo
            .prepare_live_request(bob.id, &bob.device, &request, now)
            .unwrap();
        repo.stage_live_request(stage, true).unwrap();
        let event = repo
            .live_request_events(bob.id, None, 64)
            .unwrap()
            .events
            .remove(0);
        let latest =
            hub_viewbase::ValidatedMailboxAuthority::validate(alice.id, operations).unwrap();
        let verified = repo
            .prepare_live_control(&event, latest, now, |_| Some(owner_service().public_key()))
            .unwrap();
        repo.commit_live_control(verified).unwrap();
        let endpoint = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[62; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        Self {
            alice,
            bob,
            endpoint,
        }
    }
    pub(super) fn event(&self) -> ClientControlSemanticRow {
        self.bob
            .app
            .store()
            .mailbox()
            .control_events(self.bob.id, None, 64)
            .unwrap()
            .events
            .remove(0)
    }
    pub(super) async fn enter(&self, now: u64) -> RequestAdmission {
        let resources = self.bob.app.mailbox_resources.get(self.bob.id).unwrap();
        let opportunity = resources.fetch.begin_wait().await.unwrap();
        admit_verified_request(
            Arc::clone(&self.bob.app),
            self.event(),
            now,
            opportunity.lease(),
            Arc::clone(&self.bob.device),
        )
        .await
        .unwrap()
    }
    pub(super) async fn foreground(&self) {
        self.bob
            .app
            .complete_incoming_controls(&self.endpoint, self.bob.id, Arc::clone(&self.bob.device))
            .await
            .unwrap();
    }
}
