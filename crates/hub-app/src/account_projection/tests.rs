//! Account projection and action eligibility regression coverage.
use super::*;
use hub_core::{
    ids::RelationshipEventId,
    view::{
        RelationshipEventProvenance, RelationshipFreezeGovernanceIds, RelationshipGovernanceHeads,
    },
    wire::WireVersion,
};

#[test]
fn maps_every_closed_contact_state() {
    assert_eq!(
        contact_state(ContactState::PENDING).unwrap(),
        AccountContactState::Pending
    );
    assert_eq!(
        contact_state(ContactState::IGNORED).unwrap(),
        AccountContactState::Ignored
    );
    assert_eq!(
        contact_state(ContactState::ACCEPTED).unwrap(),
        AccountContactState::Accepted
    );
    assert_eq!(
        contact_state(ContactState::BLOCKED).unwrap(),
        AccountContactState::Blocked
    );
}

#[test]
fn exposes_actions_only_for_canonical_incoming_pending_requests() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let mut contact = contact_view(peer, Some(peer), ContactState::PENDING);
    assert_eq!(
        contact_action_eligibility(local, &contact, AccountContactState::Pending),
        ContactActionEligibility {
            can_accept: true,
            can_ignore: true,
            can_block: true,
        }
    );

    contact.requested.as_mut().unwrap().event_account = local;
    assert_eq!(
        contact_action_eligibility(local, &contact, AccountContactState::Pending),
        ContactActionEligibility {
            can_accept: false,
            can_ignore: false,
            can_block: true,
        }
    );
    assert_eq!(
        contact_action_eligibility(local, &contact, AccountContactState::Blocked),
        ContactActionEligibility {
            can_accept: false,
            can_ignore: false,
            can_block: false,
        }
    );
}

#[test]
fn missing_request_identity_fails_pending_actions_closed() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let contact = contact_view(peer, Some(peer), ContactState::PENDING);
    let contact = ContactView {
        request_id: None,
        ..contact
    };
    assert_eq!(
        contact_action_eligibility(local, &contact, AccountContactState::Pending),
        ContactActionEligibility {
            can_accept: false,
            can_ignore: false,
            can_block: true,
        }
    );
}

fn contact_view(
    peer_account: AccountId,
    request_author: Option<AccountId>,
    state: ContactState,
) -> ContactView {
    ContactView {
        version: WireVersion::new(),
        peer_account,
        state,
        request_id: Some(FriendRequestId::from_bytes([3; 16])),
        requested: request_author.map(|event_account| RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: RelationshipEventId::from_bytes([4; 32]),
            event_account,
            author_manifest_id: ManifestId::from_bytes([5; 32]),
            governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
            freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
        }),
        accepted: None,
        private_policy_operation_id: None,
    }
}
