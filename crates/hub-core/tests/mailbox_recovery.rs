#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::decode_canonical_body,
    ids::{AccountId, IrohEndpointId, MailboxRequestId},
    mailbox_recovery::RecoveryReadUnsigned,
    wire::WireVersion,
};

#[test]
fn recovery_unsigned_binding_has_exact_wire_bytes_and_rejects_unsafe_cursor() {
    let value = RecoveryReadUnsigned {
        version: WireVersion::new(),
        request_id: MailboxRequestId::from_bytes([1; 16]),
        account_id: AccountId::from_bytes([2; 32]),
        service_endpoint_id: IrohEndpointId::from_bytes([3; 32]),
        claimant_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        nonce: [5; 32],
        expected: None,
        after: None,
        limit: 1,
        ext: Default::default(),
    };
    let text = include_str!("../../../testdata/wire-protocol/mailbox-recovery-vectors.txt")
        .lines()
        .find_map(|line| line.strip_prefix("read-unsigned="))
        .unwrap();
    let bytes = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(encode_canonical_body(&value).unwrap(), bytes);
    assert_eq!(
        decode_canonical_body::<RecoveryReadUnsigned>(&bytes).unwrap(),
        value
    );
    // These additive goldens cover the selected signed body and both existing
    // carrier layers; existing protocol vectors remain unchanged.
    let signed = hub_core::mailbox_recovery::RecoveryReadRequest {
        version: WireVersion::new(),
        unsigned: value.clone(),
        root_signature: hub_core::wire::Ed25519Signature::from_bytes([7; 64]),
    };
    let record = hub_core::mailbox::MailboxRecord::from_selected(
        hub_core::wire::MailboxRecordRole::REQUEST,
        hub_core::wire::MailboxOperation::RECOVERY_READ,
        value.request_id,
        &signed,
    )
    .unwrap();
    let carrier = hub_core::control::MailboxCommand::from_record(&record).unwrap();
    for (name, actual) in [
        ("read-signed", encode_canonical_body(&signed).unwrap()),
        ("read-record", encode_canonical_body(&record).unwrap()),
        ("read-carrier", encode_canonical_body(&carrier).unwrap()),
    ] {
        let prefix = format!("{name}=");
        let hex = include_str!("../../../testdata/wire-protocol/mailbox-recovery-vectors.txt")
            .lines()
            .find_map(|line| line.strip_prefix(prefix.as_str()))
            .unwrap();
        let golden = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(actual, golden, "{name}");
    }
    let mut invalid = value.clone();
    invalid.after = Some(hub_core::ids::GovernanceOpId::from_bytes([1; 32]));
    assert!(encode_canonical_body(&invalid).is_err());
    invalid = value.clone();
    invalid.nonce = [0; 32];
    assert!(encode_canonical_body(&invalid).is_err());
    invalid = value;
    invalid.limit = 513;
    assert!(encode_canonical_body(&invalid).is_err());

    // Absence is an operation15 response, not a generic command acknowledgement.
    // These bytes are independently specified as version01 + outcome code.
    use hub_core::{
        mailbox::{DecodedMailboxRecord, MailboxOutcomeResponse, MailboxRecord},
        mailbox_recovery::RecoveryReadOutcomeResponse,
        wire::{MailboxOperation, MailboxOutcome, MailboxRecordRole},
    };
    for (outcome, code) in [
        (MailboxOutcome::NOT_FOUND, 3),
        (MailboxOutcome::RETRY_LATER, 4),
        (MailboxOutcome::REJECTED, 5),
    ] {
        let response = RecoveryReadOutcomeResponse {
            ext: Default::default(),
            version: WireVersion::new(),
            outcome,
        };
        let bytes = encode_canonical_body(&response).unwrap();
        assert_eq!(bytes, [1, code]);
        assert_eq!(
            decode_canonical_body::<RecoveryReadOutcomeResponse>(&bytes).unwrap(),
            response
        );
        let record = MailboxRecord::from_selected(
            MailboxRecordRole::RESPONSE,
            MailboxOperation::RECOVERY_READ,
            invalid.request_id,
            &response,
        )
        .unwrap();
        let carrier = hub_core::control::MailboxCommand::from_record(&record).unwrap();
        assert!(
            matches!(carrier.decode_record().unwrap().decode_payload().unwrap(),
            DecodedMailboxRecord::RecoveryReadOutcomeResponse(value) if value == response)
        );
    }
    let absent = RecoveryReadOutcomeResponse {
        ext: Default::default(),
        version: WireVersion::new(),
        outcome: MailboxOutcome::NOT_FOUND,
    };
    assert!(
        MailboxRecord::from_selected(
            MailboxRecordRole::RESPONSE,
            MailboxOperation::BLOCK,
            invalid.request_id,
            &absent
        )
        .is_err()
    );
    assert!(
        encode_canonical_body(&MailboxOutcomeResponse {
            version: WireVersion::new(),
            outcome: MailboxOutcome::NOT_FOUND,
            ext: Default::default(),
        })
        .is_err()
    );
    for outcome in [MailboxOutcome::ACCEPTED, MailboxOutcome::FOUND] {
        assert!(
            encode_canonical_body(&RecoveryReadOutcomeResponse {
                ext: Default::default(),
                version: WireVersion::new(),
                outcome
            })
            .is_err()
        );
    }
}

#[test]
fn signed_read_preserves_nested_even_extensions_and_propagates_unknown_and_bounds() {
    use hub_core::{
        codec::{CanonicalWireError, UnknownPart},
        mailbox_recovery::RecoveryReadRequest,
        wire::Ed25519Signature,
    };
    let value = RecoveryReadUnsigned {
        version: WireVersion::new(),
        request_id: MailboxRequestId::from_bytes([1; 16]),
        account_id: AccountId::from_bytes([2; 32]),
        service_endpoint_id: IrohEndpointId::from_bytes([3; 32]),
        claimant_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        nonce: [5; 32],
        expected: None,
        after: None,
        limit: 1,
        ext: Default::default(),
    };
    let core = encode_canonical_body(&value).unwrap();
    fn raw_unsigned(core: &[u8], tail: &[u8]) -> RecoveryReadUnsigned {
        let mut bytes = core.to_vec();
        bytes.extend(tail);
        postcard::from_bytes(&bytes).unwrap()
    }
    let request = RecoveryReadRequest {
        version: WireVersion::new(),
        unsigned: raw_unsigned(&core, &[3, 2, 1, 0xaa]),
        root_signature: Ed25519Signature::from_bytes([9; 64]),
    };
    let bytes = encode_canonical_body(&request).unwrap();
    let restored = decode_canonical_body::<RecoveryReadRequest>(&bytes).unwrap();
    assert_eq!(
        restored.unsigned.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(2, [0xaa].as_slice())]
    );
    assert_eq!(encode_canonical_body(&restored).unwrap(), bytes);
    let critical = RecoveryReadRequest {
        unsigned: raw_unsigned(&core, &[3, 3, 1, 0xaa]),
        ..request.clone()
    };
    assert!(matches!(
        decode_canonical_body::<RecoveryReadRequest>(&postcard::to_allocvec(&critical).unwrap()),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    for (size, valid) in [(251, true), (252, false)] {
        let mut tail = vec![if size == 251 { 254 } else { 255 }, 1, 2, size as u8, 1];
        tail.extend(vec![0xaa; size]);
        let bounded = RecoveryReadRequest {
            unsigned: raw_unsigned(&core, &tail),
            ..request.clone()
        };
        let result =
            decode_canonical_body::<RecoveryReadRequest>(&postcard::to_allocvec(&bounded).unwrap());
        assert_eq!(
            result.is_ok(),
            valid,
            "nested extension limit at {size} value bytes"
        );
    }
}
