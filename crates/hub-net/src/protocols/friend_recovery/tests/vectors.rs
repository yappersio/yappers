//! Real immutable history fixtures freeze the assigned snapshot/page envelope bytes.
use super::*;

#[test]
fn snapshot_and_page_match_the_independently_assembled_envelopes() {
    let f = Fixture::new();
    let FriendRecoveryResponse::History {
        snapshot,
        mut pages,
    } = FriendRecoveryResponse::from_history(f.snapshot, &f.operations, 1).unwrap()
    else {
        unreachable!()
    };
    let first = pages.next_page().unwrap().unwrap();
    for (name, actual) in [
        (
            "snapshot-frame",
            encode_canonical_body(
                &frame(FriendRecoveryKind::SNAPSHOT, [1; 16], snapshot.as_ref()).unwrap(),
            )
            .unwrap(),
        ),
        (
            "page-frame",
            encode_canonical_body(&frame(FriendRecoveryKind::PAGE, [1; 16], &first).unwrap())
                .unwrap(),
        ),
    ] {
        let prefix = format!("{name}=");
        let hex =
            include_str!("../../../../../../testdata/wire-protocol/friend-recovery-vectors.txt")
                .lines()
                .find_map(|line| line.strip_prefix(&prefix))
                .unwrap();
        let expected = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
#[ignore = "prints deterministic fixture bytes for independent outer-frame assembly"]
fn print_friend_history_fixture_payloads() {
    let f = Fixture::new();
    let FriendRecoveryResponse::History {
        snapshot,
        mut pages,
    } = FriendRecoveryResponse::from_history(f.snapshot, &f.operations, 1).unwrap()
    else {
        unreachable!()
    };
    let hex = |bytes: Vec<u8>| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    println!(
        "snapshot-payload={}",
        hex(encode_canonical_body(snapshot.as_ref()).unwrap())
    );
    let snapshot_frame = frame(FriendRecoveryKind::SNAPSHOT, [1; 16], snapshot.as_ref()).unwrap();
    println!(
        "snapshot-frame={}",
        hex(encode_canonical_body(&snapshot_frame).unwrap())
    );
    println!(
        "snapshot-wire={}",
        hex(hub_core::codec::encode_wire_frame(&snapshot_frame).unwrap())
    );
    let first = pages.next_page().unwrap().unwrap();
    println!(
        "page-payload={}",
        hex(encode_canonical_body(&first).unwrap())
    );
    let page_frame = frame(FriendRecoveryKind::PAGE, [1; 16], &first).unwrap();
    println!(
        "page-frame={}",
        hex(encode_canonical_body(&page_frame).unwrap())
    );
    println!(
        "page-wire={}",
        hex(hub_core::codec::encode_wire_frame(&page_frame).unwrap())
    );
}
