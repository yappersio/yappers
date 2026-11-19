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
fn three_thousand_friends_and_blocks_merge_by_key() {
    let friend = |n| AccountContact {
        account_id: crate::limits_test_support::account(n),
        state: AccountContactState::Accepted,
        request_id: None,
        profile: None,
        can_accept: false,
        can_ignore: false,
        can_block: true,
    };
    let friends: Vec<_> = (1..=3_000).map(friend).collect();
    let blocks: Vec<_> = (3_001..=6_000)
        .map(crate::limits_test_support::account)
        .collect();
    let mut old = friends.clone();
    let mut comparisons = 0_u64;
    let start = std::time::Instant::now();
    for &blocked in &blocks {
        if old.iter().all(|contact| {
            comparisons += 1;
            contact.account_id != blocked
        }) {
            old.push(AccountContact {
                account_id: blocked,
                state: AccountContactState::Blocked,
                request_id: None,
                profile: None,
                can_accept: false,
                can_ignore: false,
                can_block: false,
            });
        }
    }
    let before = start.elapsed();
    assert_eq!(comparisons, 13_498_500);
    let start = std::time::Instant::now();
    let contacts = merge_blocks(
        friends.into_iter().map(|c| (c.account_id, c)).collect(),
        blocks,
    );
    let after = start.elapsed();
    assert_eq!(contacts.len(), 6_000);
    assert_eq!(contacts.into_values().collect::<Vec<_>>(), old);
    // Existing canonical contacts win over duplicate private-index rows.
    let contacts = merge_blocks(
        [(friend(1).account_id, friend(1))].into(),
        [friend(1).account_id],
    );
    assert_eq!(contacts[&friend(1).account_id], friend(1));
    eprintln!(
        "LIMIT-06 friends=3000 blocks=3000 old_comparisons={comparisons} new_keyed_insertions=3000 before={before:?} after={after:?}"
    );
}

/// MEDIUM: the projection's fallback source must not retain the fold's peer map, or every
/// later one-row publication copies all peer entries.
#[test]
fn projecting_an_account_does_not_pin_the_fold_peer_map() {
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    fixture.app.project_account(account, 0).unwrap();
    assert!(
        !hub_store::account_view_peers_shared_for_test(fixture.app.store(), account),
        "the projection fallback still holds the fold's peer map"
    );
}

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
