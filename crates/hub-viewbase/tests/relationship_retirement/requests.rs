//! Real signed request-node fixtures share the existing direction reducer.
use super::*;

impl Actor {
    pub(super) fn request(&self, peer: AccountId, seq: u16) -> Event {
        use hub_core::{
            codec::CanonicalBytes, mailbox::ticket::DeviceCertificate, wire::Ed25519Signature,
        };
        let manifest = self.governance.reduction().manifest.as_ref().unwrap();
        let mut r = canonical_fixture::request(self.account, peer, manifest.manifest_id);
        r.request_id = [seq as u8; 16];
        r.created_at = 3 + u64::from(seq);
        r.ext.mailbox.as_mut().unwrap().certificate = CanonicalBytes::from_value(
            &self
                .root
                .sign_mailbox_device_certificate(DeviceCertificate {
                    device_id: self.device.device_id(),
                    device_generation: 1,
                    signing_key: self.device.signing_key().public_key().into_bytes(),
                    encryption_key: self.device.encryption_key().public_key().into_bytes(),
                    pending: false,
                    authorization_id: self.governance.reduction().governance_heads[0].into_bytes(),
                    root_signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                })
                .unwrap(),
        )
        .unwrap();
        let mut ticket = r.mailbox().unwrap().reply_ticket.decode().unwrap();
        ticket.issuer_device = self.device.device_id();
        ticket.issuer_generation = 1;
        r.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
            &self
                .device
                .sign_mailbox_ticket(r.sender, r.recipient, ticket)
                .unwrap(),
        )
        .unwrap();
        Event::Request(self.device.sign_mailbox_request(r).unwrap())
    }

    pub(super) fn direction(
        &self,
        peer: AccountId,
        events: &[Event],
    ) -> RelationshipDirectionReduction {
        let requests = events
            .iter()
            .filter_map(|e| match e {
                Event::Request(request) => Some(hub_viewbase::reduce_relationship_request(
                    hub_viewbase::RelationshipRequestInput {
                        freeze_openings: std::sync::Arc::from([]),
                        owner: self.account,
                        peer,
                        request,
                        governance: Some(&self.governance),
                        manifests: &self.manifests,
                        quarantine: Default::default(),
                    },
                )),
                Event::Lane(_) => None,
            })
            .collect::<Vec<_>>();
        assert!(requests.iter().all(|r| r.accepted().is_some()));
        let events = events
            .iter()
            .filter_map(|e| match e {
                Event::Lane(e) => Some(e.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let lane = reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: self.account,
                peer_account: peer,
                device_id: self.device.device_id(),
                device_generation: 1,
            },
            governance: &self.governance,
            events: &events,
            freeze_openings: &[],
            manifests: &self.manifests,
            quarantine: Default::default(),
        })
        .unwrap();
        assert!(lane.rejected().is_empty());
        assert!(lane.buffered().is_empty());
        reduce_relationship_direction(RelationshipDirectionInput {
            requests: &requests,
            event_account: self.account,
            peer_account: peer,
            lanes: &[lane],
            quarantine: Default::default(),
        })
        .unwrap()
    }
}
