use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    account_view::{
        AccountDocumentFrontiers, AccountEvidenceFrontier, AccountGovernanceHeads,
        AccountPeerGovernanceFrontiers,
    },
    bounded::BoundedVec,
    codec::encode_canonical_body,
    ids::{
        AccountId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, OperationId,
        RelationshipEventId,
    },
    view::{
        ContactView, RelationshipEventProvenance, TrustedRelationshipLaneHead, TrustedSourceHead,
        TrustedSourceHeads,
    },
    wire::{ContactState, WireVersion},
};

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/relationship-view-vectors.txt");

#[test]
fn checked_in_relationship_view_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(expected.len(), actual.len());
    for (name, bytes) in actual {
        assert_eq!(
            expected.get(name).unwrap(),
            &bytes,
            "vector changed: {name}"
        );
    }
}

#[test]
#[ignore = "manual relationship view fixture regeneration"]
fn print_relationship_view_vectors() {
    let mut output = String::from("# Hub relationship view vectors.\n");
    for (name, bytes) in vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let requested = provenance(6, account(2));
    let accepted = provenance(7, account(1));
    vec![
        (
            "evidence-frontier",
            encode_canonical_body(&AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id: account(1),
                governance_heads: AccountGovernanceHeads::new(vec![GovernanceOpId::from_bytes(
                    [11; 32],
                )])
                .unwrap(),
                source_heads: TrustedSourceHeads::new(vec![TrustedSourceHead {
                    device_id: DeviceId::from_bytes([3; 32]),
                    device_generation: 4,
                    source_seq: 5,
                    operation_id: OperationId::from_bytes([12; 32]),
                }])
                .unwrap(),
                documents: AccountDocumentFrontiers::new(Vec::new()).unwrap(),
                peer_governance: AccountPeerGovernanceFrontiers::new(Vec::new()).unwrap(),
            })
            .unwrap(),
        ),
        (
            "lane-head",
            encode_canonical_body(&TrustedRelationshipLaneHead {
                version: WireVersion::new(),
                event_account: account(1),
                peer_account: account(2),
                device_id: DeviceId::from_bytes([3; 32]),
                device_generation: 4,
                incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                lane_seq: 5,
                event_id: relationship_event(6),
            })
            .unwrap(),
        ),
        ("provenance", encode_canonical_body(&requested).unwrap()),
        (
            "contact-pending",
            encode_canonical_body(&contact(
                ContactState::PENDING,
                Some(requested.clone()),
                None,
                None,
            ))
            .unwrap(),
        ),
        (
            "contact-ignored",
            encode_canonical_body(&contact(
                ContactState::IGNORED,
                Some(requested.clone()),
                None,
                Some(OperationId::from_bytes([8; 32])),
            ))
            .unwrap(),
        ),
        (
            "contact-accepted",
            encode_canonical_body(&contact(
                ContactState::ACCEPTED,
                Some(requested),
                Some(accepted),
                None,
            ))
            .unwrap(),
        ),
        (
            "contact-blocked",
            encode_canonical_body(&ContactView {
                version: WireVersion::new(),
                peer_account: account(2),
                state: ContactState::BLOCKED,
                request_id: None,
                requested: None,
                accepted: None,
                private_policy_operation_id: Some(OperationId::from_bytes([8; 32])),
            })
            .unwrap(),
        ),
    ]
}

fn contact(
    state: ContactState,
    requested: Option<RelationshipEventProvenance>,
    accepted: Option<RelationshipEventProvenance>,
    private_policy_operation_id: Option<OperationId>,
) -> ContactView {
    ContactView {
        version: WireVersion::new(),
        peer_account: account(2),
        state,
        request_id: Some(FriendRequestId::from_bytes([5; 16])),
        requested,
        accepted,
        private_policy_operation_id,
    }
}

fn provenance(marker: u8, event_account: AccountId) -> RelationshipEventProvenance {
    RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: relationship_event(marker),
        event_account,
        author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(1); 32]),
        governance_heads: BoundedVec::new(vec![GovernanceOpId::from_bytes([9; 32])]).unwrap(),
        freeze_governance_ids: BoundedVec::new(vec![GovernanceOpId::from_bytes([10; 32])]).unwrap(),
    }
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn relationship_event(marker: u8) -> RelationshipEventId {
    RelationshipEventId::from_bytes([marker; 32])
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, hex) = line.split_once('=').unwrap();
            (name, decode_hex(hex))
        })
        .collect()
}

fn decode_hex(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let text = std::str::from_utf8(pair).unwrap();
            u8::from_str_radix(text, 16).unwrap()
        })
        .collect()
}
