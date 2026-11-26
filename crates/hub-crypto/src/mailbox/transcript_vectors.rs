//! Golden vectors for mailbox transcripts, codes and push framing (freeze W6).
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;

use hub_core::{
    domains::{SignatureDomain, signature_preimage},
    mailbox::ops::FrameKind,
    wire::Ed25519PublicKey,
};

use crate::{CodeSubject, PermanentCode, push::push_wake_batch_signing_message};

use super::{
    scalar,
    signatures::{
        PersistentDomain, SIGNUP_DOMAIN, command_transcript, persistent_transcript, session_context,
    },
    tx,
};

const TX_DOMAINS: [(&str, PersistentDomain, usize); 18] = [
    ("TX_DESCRIPTOR", PersistentDomain::Descriptor, 0),
    ("TX_CATALOG", PersistentDomain::Catalog, 0),
    ("TX_TICKET", PersistentDomain::Ticket, 2),
    (
        "TX_DEVICE_CERTIFICATE",
        PersistentDomain::DeviceCertificate,
        1,
    ),
    (
        "TX_STORE_INTRODUCTION",
        PersistentDomain::StoreIntroduction,
        0,
    ),
    (
        "TX_REQUEST_BOOTSTRAP",
        PersistentDomain::RequestBootstrap,
        1,
    ),
    ("TX_REQUEST", PersistentDomain::Request, 1),
    ("TX_TICKET_EXCHANGE", PersistentDomain::TicketExchange, 2),
    (
        "TX_ARTIFACT_AUTHORITY",
        PersistentDomain::ArtifactAuthority,
        1,
    ),
    ("TX_ALLOCATION", PersistentDomain::Allocation, 0),
    ("TX_SLOT_ROSTER", PersistentDomain::SlotRoster, 0),
    ("TX_SLOT_PROPOSAL", PersistentDomain::SlotProposal, 5),
    ("TX_SLOT_PROPOSALS", PersistentDomain::SlotProposals, 0),
    ("TX_RECORD", PersistentDomain::Record, 2),
    ("TX_RECOVERY_RECORD", PersistentDomain::RecoveryRecord, 8),
    (
        "TX_ACCOUNT_AUTHORITY",
        PersistentDomain::AccountAuthority,
        0,
    ),
    ("TX_DEVICE_RECEIPT", PersistentDomain::DeviceReceipt, 0),
    ("TX_REQUEST_WORK", PersistentDomain::RequestWork, 1),
];

fn context_fields(count: usize) -> Vec<Vec<u8>> {
    (1..=count)
        .map(|index| vec![u8::try_from(index).expect("small context field"); 32])
        .collect()
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let mut vectors = Vec::new();
    for (name, domain, count) in TX_DOMAINS {
        let context = context_fields(count);
        let fields = context.iter().map(Vec::as_slice).collect::<Vec<_>>();
        vectors.push((
            name,
            persistent_transcript(domain, &fields, b"body").expect("persistent transcript"),
        ));
    }
    vectors.push((
        "TX_COMMAND",
        command_transcript(&[1; 32], &[2; 16], 8, b"body").expect("command transcript"),
    ));
    let describe = scalar(FrameKind::DESCRIBE.code()).expect("describe frame kind");
    vectors.push((
        "TX_SIGNUP",
        tx(SIGNUP_DOMAIN, &[&[1; 32], &[2; 16], &describe, b"body"]).expect("signup transcript"),
    ));
    vectors.push((
        "TX_SESSION_CONTEXT",
        session_context(&[1; 32], &[2; 32]).expect("session context"),
    ));
    vectors.push((
        "HOUSE_PREIMAGE_ROOT_GOVERNANCE",
        signature_preimage(SignatureDomain::RootGovernance, b"body").expect("house preimage"),
    ));
    let code = PermanentCode::bind(
        &Ed25519PublicKey::from_bytes([3; 32]),
        &[4; 16],
        CodeSubject::None,
    );
    vectors.push(("PERMANENT_CODE_TEXT", code.encode().into_bytes()));
    vectors.push((
        "PUSH_WAKE_BATCH_SIGNING_MESSAGE",
        push_wake_batch_signing_message(b"body"),
    ));
    vectors
}

const GOLDEN: &str = include_str!("../../../../testdata/wire-protocol/transcript-vectors.txt");

#[test]
fn transcript_vectors_match_the_checked_in_file() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(actual.len(), 24, "vector count changed");
    assert_eq!(expected.len(), actual.len(), "vector count changed");
    for (name, bytes) in actual {
        assert_eq!(expected.get(name).expect(name), &bytes, "{name}");
    }
}

#[test]
fn the_two_transcript_framings_never_share_a_first_byte() {
    let vectors = vectors();
    let mut tx_count = 0;
    for (name, bytes) in &vectors {
        if name.starts_with("TX_") {
            assert_eq!(bytes.first(), Some(&0), "{name}");
            tx_count += 1;
        }
    }
    assert_eq!(tx_count, 21);
    let house = vectors
        .iter()
        .find(|(name, _)| *name == "HOUSE_PREIMAGE_ROOT_GOVERNANCE")
        .expect("house preimage vector");
    assert_eq!(house.1.first(), Some(&b'H'));
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_transcript_vectors() {
    let mut rendered = String::from(
        "# Golden vectors for mailbox transcripts, codes and push framing (freeze W6).\n",
    );
    for (name, bytes) in vectors() {
        rendered.push_str(name);
        rendered.push('=');
        rendered.push_str(&data_encoding::HEXLOWER.encode(&bytes));
        rendered.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, rendered).expect("write requested golden output");
    } else {
        print!("{rendered}");
    }
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    let mut vectors = BTreeMap::new();
    for line in input.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, hex) = line.split_once('=').expect("golden NAME=HEX line");
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        assert!(vectors.insert(name, bytes).is_none(), "duplicate {name}");
    }
    vectors
}
