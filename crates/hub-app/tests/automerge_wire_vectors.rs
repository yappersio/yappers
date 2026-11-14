//! Automerge's saved document and sync message are sibling wire, not only
//! stored state: a bump that changes either is a wire change (A17).

use automerge::{
    ActorId, AutoCommit, ROOT,
    sync::{SyncDoc, State},
    transaction::Transactable,
};

const DOCUMENT: &str = include_str!("../../../testdata/wire-v1/automerge-document.hex");
const SYNC_MESSAGE: &str = include_str!("../../../testdata/wire-v1/automerge-sync-message.hex");

fn fixture() -> AutoCommit {
    let mut document = AutoCommit::new();
    document.set_actor(ActorId::from(vec![7_u8; 16]));
    document.put(ROOT, "name", "Book club").unwrap();
    document.put(ROOT, "member_count", 3_i64).unwrap();
    document.commit();
    document
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(value: &str) -> Vec<u8> {
    let value = value.trim();
    (0..value.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&value[at..at + 2], 16).unwrap())
        .collect()
}

#[test]
fn checked_in_automerge_vectors_are_exact() {
    let mut document = fixture();
    assert_eq!(hex(&document.save_nocompress()), DOCUMENT.trim());
    let mut state = State::new();
    let message = document
        .sync()
        .generate_sync_message(&mut state)
        .expect("a first sync message");
    assert_eq!(hex(&message.encode()), SYNC_MESSAGE.trim());
    assert_eq!(unhex(DOCUMENT).len(), document.save_nocompress().len());
}

#[test]
#[ignore = "manual Automerge fixture regeneration"]
fn print_automerge_vectors() {
    let mut document = fixture();
    println!("document={}", hex(&document.save_nocompress()));
    let mut state = State::new();
    let message = document.sync().generate_sync_message(&mut state).unwrap();
    println!("sync_message={}", hex(&message.encode()));
}
