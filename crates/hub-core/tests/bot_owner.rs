//! Bot owner pairing and control bodies: golden vectors and their shape rules.

use std::collections::BTreeMap;

use hub_core::{
    bot_owner::*,
    bounded::{BoundedBytes, BoundedString},
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    wire::WireVersion,
};

const VECTORS: &str = include_str!("../../../testdata/wire/bot-owner-vectors.txt");

fn bot() -> AccountId {
    AccountId::from_bytes([0x11; 32])
}

fn owner() -> AccountId {
    AccountId::from_bytes([0x22; 32])
}

fn code() -> BotPairCode {
    BotPairCode {
        version: WireVersion::new(),
        role: BotPairRole::BOT,
        issuer: bot(),
        code_id: [0x33; 16],
        secret: [0x44; 32],
        expires_at_ms: 1_700_000_600_000,
        friend_invite: BoundedString::new("hubfriend1:example".to_owned()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

fn proof() -> BotPairProof {
    let code = code();
    BotPairProof {
        version: WireVersion::new(),
        code_id: code.code_id,
        issued_at_ms: 1_700_000_000_000,
        proof: bot_pair_proof(
            &code.secret,
            &code.code_id,
            owner(),
            bot(),
            1_700_000_000_000,
        ),
        ext: OpaqueExtensions::default(),
    }
}

fn grant() -> BotOwnerGrant {
    BotOwnerGrant {
        version: WireVersion::new(),
        bot: bot(),
        owner: owner(),
        granted_at_ms: 1_700_000_000_000,
        revoked: false,
        ext: OpaqueExtensions::default(),
    }
}

fn request() -> BotControlRequest {
    BotControlRequest {
        version: WireVersion::new(),
        request_id: [0x55; 16],
        seq: 7,
        issued_at_ms: 1_700_000_000_000,
        kind: 7,
        body: BoundedBytes::new(br#"{"invite":"x"}"#.to_vec()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

fn reply() -> BotControlReply {
    BotControlReply {
        version: WireVersion::new(),
        request_id: [0x55; 16],
        ok: false,
        code: BoundedString::new("forbidden".to_owned()).unwrap(),
        body: BoundedBytes::new(br#""not an owner""#.to_vec()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

fn vectors() -> BTreeMap<&'static str, Vec<u8>> {
    BTreeMap::from([
        ("BOT_PAIR_CODE", encode_canonical_body(&code()).unwrap()),
        ("BOT_PAIR_PROOF", encode_canonical_body(&proof()).unwrap()),
        ("BOT_PAIR_PROOF_MAC", proof().proof.to_vec()),
        ("BOT_PAIR_WORDS_SEED", code().words().to_vec()),
        ("BOT_OWNER_GRANT", encode_canonical_body(&grant()).unwrap()),
        (
            "BOT_CONTROL_REQUEST",
            encode_canonical_body(&request()).unwrap(),
        ),
        (
            "BOT_CONTROL_REPLY",
            encode_canonical_body(&reply()).unwrap(),
        ),
    ])
}

fn render(vectors: &BTreeMap<&'static str, Vec<u8>>) -> String {
    let mut text = String::from(
        "# Bot owner pairing and control golden vectors. Names and bytes are protocol contracts.\n",
    );
    for (name, bytes) in vectors {
        text.push_str(name);
        text.push('=');
        text.push_str(&data_encoding::HEXLOWER.encode(bytes));
        text.push('\n');
    }
    text
}

#[test]
fn bodies_match_their_golden_vectors() {
    let rendered = render(&vectors());
    if std::env::var_os("HUB_WRITE_BOT_OWNER_VECTORS").is_some() {
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../testdata/wire/bot-owner-vectors.txt"
            ),
            &rendered,
        )
        .unwrap();
    }
    assert_eq!(VECTORS.replace("\r\n", "\n"), rendered);
}

#[test]
fn bodies_round_trip() {
    assert_eq!(
        decode_canonical_body::<BotPairCode>(&encode_canonical_body(&code()).unwrap()).unwrap(),
        code()
    );
    assert_eq!(
        decode_canonical_body::<BotPairProof>(&encode_canonical_body(&proof()).unwrap()).unwrap(),
        proof()
    );
    assert_eq!(
        decode_canonical_body::<BotOwnerGrant>(&encode_canonical_body(&grant()).unwrap()).unwrap(),
        grant()
    );
    assert_eq!(
        decode_canonical_body::<BotControlRequest>(&encode_canonical_body(&request()).unwrap())
            .unwrap(),
        request()
    );
    assert_eq!(
        decode_canonical_body::<BotControlReply>(&encode_canonical_body(&reply()).unwrap())
            .unwrap(),
        reply()
    );
}

#[test]
fn the_code_reads_back_from_its_text() {
    let text = code().encode().unwrap();
    assert!(text.starts_with(BOT_PAIR_CODE_PREFIX));
    assert_eq!(BotPairCode::decode(&format!("  {text}\n")).unwrap(), code());
    assert_eq!(
        BotPairCode::decode("hubfriend1:abc").unwrap_err(),
        BotPairCodeError::NotACode
    );
    assert_eq!(
        BotPairCode::decode(&format!("{BOT_PAIR_CODE_PREFIX}AAAA")).unwrap_err(),
        BotPairCodeError::Malformed
    );
}

#[test]
fn the_proof_binds_the_secret_the_code_and_both_accounts() {
    let code = code();
    let at = 1_700_000_000_000;
    let good = bot_pair_proof(&code.secret, &code.code_id, owner(), bot(), at);
    assert!(proofs_match(&good, &proof().proof));
    assert!(!proofs_match(
        &good,
        &bot_pair_proof(&[0x45; 32], &code.code_id, owner(), bot(), at)
    ));
    assert!(!proofs_match(
        &good,
        &bot_pair_proof(&code.secret, &[0x34; 16], owner(), bot(), at)
    ));
    assert!(!proofs_match(
        &good,
        &bot_pair_proof(
            &code.secret,
            &code.code_id,
            AccountId::from_bytes([0x23; 32]),
            bot(),
            at
        )
    ));
    assert!(!proofs_match(
        &good,
        &bot_pair_proof(&code.secret, &code.code_id, bot(), owner(), at)
    ));
    assert!(!proofs_match(
        &good,
        &bot_pair_proof(&code.secret, &code.code_id, owner(), bot(), at + 1)
    ));
}

#[test]
fn shapes_refuse_empty_and_inconsistent_bodies() {
    let mut bad = code();
    bad.role = BotPairRole(9);
    assert!(bad.validate_shape().is_err());
    let mut bad = code();
    bad.secret = [0; 32];
    assert!(bad.validate_shape().is_err());
    let mut bad = grant();
    bad.owner = bot();
    assert!(bad.validate_shape().is_err());
    let mut bad = request();
    bad.seq = 0;
    assert!(bad.validate_shape().is_err());
    let mut bad = reply();
    bad.ok = true;
    assert!(bad.validate_shape().is_err(), "an ok reply carries no code");
}

#[test]
fn freshness_needs_a_growing_sequence_and_a_recent_time() {
    let request = request();
    let at = request.issued_at_ms;
    assert!(request.is_fresh(6, at));
    assert!(!request.is_fresh(7, at), "a replayed sequence");
    assert!(!request.is_fresh(8, at), "an older sequence");
    assert!(request.is_fresh(0, at + BOT_CONTROL_FRESH_MS));
    assert!(!request.is_fresh(0, at + BOT_CONTROL_FRESH_MS + 1), "stale");
    assert!(
        !request.is_fresh(0, at - BOT_CONTROL_FRESH_MS - 1),
        "from the future"
    );
}
