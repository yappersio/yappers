use super::*;
use crate::{
    bounded::BoundedString,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::RoomScopeId,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
};
fn statement() -> ReportStatement {
    ReportStatement {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        reporter: AccountId::from_bytes([2; 32]),
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: u32::MAX,
        author_manifest_id: crate::ids::ManifestId::from_bytes([8; 32]),
        nonce: [4; 16],
        created_at_ms: u64::MAX,
        target_kind: 1,
        target_account: Some(AccountId::from_bytes([5; 32])),
        channel_id: Some(RoomChannelId::from_bytes([6; 32])),
        message_id: Some(RoomOperationId::from_bytes([7; 32])),
        reason: 7,
        note: BoundedString::new("😀".repeat(500)).unwrap(),
        evidence: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    }
}
fn region(size: usize, field: u8) -> crate::codec::OpaqueExtensions {
    // 2 bytes region length, 1 byte field, 2 bytes value length.
    let mut bytes = vec![0xfe, 0x01, field, 0xfb, 0x01];
    bytes.extend(vec![0; size - 5]);
    // Parse via an otherwise canonical body to exercise the real region framing.
    let mut s = statement();
    s.note = BoundedString::new(String::new()).unwrap();
    let mut encoded = encode_canonical_body(&s).unwrap();
    encoded.extend(bytes);
    decode_canonical_body::<ReportStatement>(&encoded)
        .unwrap()
        .ext
}
#[test]
fn reporting_caps_pin_full_bodies_and_frame_budgets() {
    let mut s = statement();
    let mut evidence = Vec::new();
    for i in 0..6 {
        evidence.push(ReportEvidence {
            channel_id: s.channel_id.unwrap(),
            message_id: RoomOperationId::from_bytes([10 + i; 32]),
            author_id: s.target_account.unwrap(),
            created_at_ms: u64::MAX,
            text: BoundedString::new("😀".repeat(4000)).unwrap(),
            truncated: false,
        });
    }
    evidence.last_mut().unwrap().message_id = s.message_id.unwrap();
    s.evidence = BoundedVec::new(evidence).unwrap();
    s.ext = region(256, 2);
    assert_eq!(
        postcard::to_allocvec(&s.evidence.as_slice()[0])
            .unwrap()
            .len(),
        REPORT_EVIDENCE_BYTES
    );
    assert_eq!(
        encode_canonical_body(&s).unwrap().len(),
        REPORT_STATEMENT_BYTES
    );
    let statement = CanonicalBytes::from_value(&s).unwrap();
    let report = SignedReport {
        report_id: report_id(statement.as_bytes()),
        statement,
        signature: Ed25519Signature::from_bytes([1; 64]),
        ext: region(256, 2),
    };
    assert_eq!(
        encode_canonical_body(&report).unwrap().len(),
        SIGNED_REPORT_BYTES
    );
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportRelay {
            topic: RoomScopeId::from_bytes([1; 32]),
            entries: BoundedVec::new(vec![ReportBytes::from_value(&report).unwrap()]).unwrap(),
            ext: Default::default(),
        },
    };
    let bytes = encode_canonical_body(&frame).unwrap();
    assert_eq!(bytes.len() + 1024, REPORT_RELAY_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
        frame
    );
    let status = ReportStatusStatement {
        version: WireVersion::new(),
        room_id: s.room_id,
        report_id: report.report_id,
        moderator: s.reporter,
        device_id: s.device_id,
        device_generation: u32::MAX,
        author_manifest_id: crate::ids::ManifestId::from_bytes([8; 32]),
        state: 2,
        created_at_ms: u64::MAX,
        ext: region(256, 2),
    };
    assert_eq!(
        encode_canonical_body(&status).unwrap().len(),
        REPORT_STATUS_STATEMENT_BYTES
    );
    let status = SignedReportStatus {
        statement: CanonicalBytes::from_value(&status).unwrap(),
        signature: Ed25519Signature::from_bytes([1; 64]),
        ext: region(256, 2),
    };
    assert_eq!(
        encode_canonical_body(&status).unwrap().len(),
        SIGNED_REPORT_STATUS_BYTES
    );
    let mut statuses = Vec::new();
    let mut ids = Vec::new();
    for i in 1..=16 {
        let mut st = status.statement.decode().unwrap();
        st.report_id = ReportId::from_bytes([i; 32]);
        ids.push(st.report_id);
        let mut signed = status.clone();
        signed.statement = CanonicalBytes::from_value(&st).unwrap();
        statuses.push(ReportStatusBytes::from_value(&signed).unwrap());
    }
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportStatusRelay {
            topic: RoomScopeId::from_bytes([1; 32]),
            entries: BoundedVec::new(statuses).unwrap(),
            ext: Default::default(),
        },
    };
    assert_eq!(
        encode_canonical_body(&frame).unwrap().len() + 1024,
        REPORT_STATUS_RELAY_BYTES
    );
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportReceipt {
            topic: RoomScopeId::from_bytes([1; 32]),
            reports: BoundedVec::new(ids).unwrap(),
            ext: Default::default(),
        },
    };
    assert_eq!(
        encode_canonical_body(&frame).unwrap().len() + 1024,
        REPORT_RECEIPT_BYTES
    );
    let row = ReportRow {
        version: 1,
        report: ReportBytes::from_value(&report).unwrap(),
        expires_at_ms: u64::MAX,
        ext: region(256, 2),
    };
    assert_eq!(encode_canonical_body(&row).unwrap().len(), REPORT_ROW_BYTES);
    let row = ReportStatusRow {
        version: 1,
        status: ReportStatusBytes::from_value(&status).unwrap(),
        expires_at_ms: u64::MAX,
        ext: region(256, 2),
    };
    assert_eq!(
        encode_canonical_body(&row).unwrap().len(),
        REPORT_STATUS_ROW_BYTES
    );
    let row = ReportRateRow {
        version: 1,
        times: BoundedVec::new(vec![u64::MAX; 10]).unwrap(),
        ext: region(256, 2),
    };
    assert_eq!(
        encode_canonical_body(&row).unwrap().len(),
        REPORT_RATE_ROW_BYTES
    );
}
#[test]
fn reporting_unknown_extensions_codes_truncation_and_scalar_bounds() {
    let mut s = statement();
    s.ext = region(256, 2);
    let bytes = encode_canonical_body(&s).unwrap();
    assert_eq!(
        encode_canonical_body(&decode_canonical_body::<ReportStatement>(&bytes).unwrap()).unwrap(),
        bytes
    );
    let mut critical = bytes.clone();
    let offset = critical.len() - 256 + 2;
    critical[offset] = 3;
    assert!(matches!(
        decode_canonical_body::<ReportStatement>(&critical),
        Err(CanonicalWireError::Unknown(_))
    ));
    assert!(decode_canonical_body::<ReportStatement>(&bytes[..bytes.len() - 1]).is_err());
    s.reason = 200;
    assert!(matches!(
        encode_canonical_body(&s),
        Err(CanonicalWireError::Unknown(_))
    ));
    s.reason = 1;
    s.note = BoundedString::new("a".repeat(501)).unwrap();
    assert!(encode_canonical_body(&s).is_err());
    assert!(BoundedString::<REPORT_TEXT_BYTES>::new("a".repeat(16001)).is_err());
    assert!(!report_fresh(0, 1));
    assert!(!report_fresh(
        1,
        REPORT_TTL_MS + crate::limits::ALLOWED_CLOCK_SKEW_MS + 2
    ));
}

#[test]
fn reporting_status_receipts_use_a_critical_region_and_separate_ids() {
    let mut ext = ReportReceiptExt::default();
    ext.status_receipt = Some(true);
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportReceipt {
            topic: RoomScopeId::from_bytes([1; 32]),
            reports: BoundedVec::new(vec![ReportId::from_bytes([2; 32])]).unwrap(),
            ext,
        },
    };
    let bytes = encode_canonical_body(&frame).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
        frame
    );
    assert_ne!(report_id(b"same bytes"), report_status_id(b"same bytes"));
    assert!(bytes.len() <= REPORT_RECEIPT_BYTES);
}

#[test]
fn false_receipt_flag_is_not_an_alternative_empty_encoding() {
    let mut ext = ReportReceiptExt::default();
    ext.status_receipt = Some(false);
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportReceipt {
            topic: RoomScopeId::from_bytes([1; 32]),
            reports: BoundedVec::new(vec![ReportId::from_bytes([2; 32])]).unwrap(),
            ext,
        },
    };
    assert!(encode_canonical_body(&frame).is_err());
}
#[test]
fn debug_never_prints_report_content() {
    let mut s = statement();
    s.note = BoundedString::new("private evidence".into()).unwrap();
    assert!(!format!("{s:?}").contains("private evidence"));
    let offer = ReportOffer {
        id: report_id(b"private"),
        reporter: s.reporter,
        target: s.target_account,
        status: None,
    };
    assert!(!format!("{offer:?}").contains("reporter"));
}

#[test]
fn reporting_exchange_and_metadata_caps_are_exact() {
    let mut ext = vec![0xfe, 7, 2, 0xfb, 7];
    ext.extend(vec![0; 1019]);
    let ext = postcard::from_bytes::<crate::codec::OpaqueExtensions>(&ext).unwrap();
    let offer = ReportOffer {
        id: ReportId::from_bytes([1; 32]),
        reporter: AccountId::from_bytes([2; 32]),
        target: Some(AccountId::from_bytes([3; 32])),
        status: Some(ReportId::from_bytes([4; 32])),
    };
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportExchange {
            topic: RoomScopeId::from_bytes([1; 32]),
            offers: BoundedVec::new(
                (1..=4)
                    .map(|n| ReportOffer {
                        id: ReportId::from_bytes([n; 32]),
                        ..offer.clone()
                    })
                    .collect(),
            )
            .unwrap(),
            want: BoundedVec::new((5..21).map(|n| ReportId::from_bytes([n; 32])).collect())
                .unwrap(),
            ext,
        },
    };
    let bytes = encode_canonical_body(&frame).unwrap();
    assert_eq!(bytes.len(), REPORT_EXCHANGE_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
        frame
    );
    let s = statement();
    let m = ReportMeta {
        version: 1,
        reporter: s.reporter,
        target_kind: s.target_kind,
        target_account: s.target_account,
        channel_id: s.channel_id,
        message_id: s.message_id,
        reason: 7,
        created_at_ms: u64::MAX,
        expires_at_ms: u64::MAX,
        state: 2,
        receipts: BoundedVec::new(vec![s.reporter; 8]).unwrap(),
        ext: region(256, 2),
    };
    assert_eq!(encode_canonical_body(&m).unwrap().len(), REPORT_META_BYTES);
}
#[test]
fn unknown_inner_report_reason_preserves_known_session_frame() {
    let mut s = statement();
    s.note = BoundedString::new(String::new()).unwrap();
    s.reason = 1;
    let statement_bytes = encode_canonical_body(&s).unwrap();
    s.reason = 2;
    let changed = encode_canonical_body(&s).unwrap();
    let reason = statement_bytes
        .iter()
        .zip(changed)
        .position(|(a, b)| *a != b)
        .unwrap();
    let report = SignedReport {
        report_id: report_id(&statement_bytes),
        statement: CanonicalBytes::from_value(&{
            s.reason = 1;
            s
        })
        .unwrap(),
        signature: Ed25519Signature::from_bytes([1; 64]),
        ext: Default::default(),
    };
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReportRelay {
            topic: RoomScopeId::from_bytes([1; 32]),
            entries: BoundedVec::new(vec![ReportBytes::from_value(&report).unwrap()]).unwrap(),
            ext: Default::default(),
        },
    };
    let mut bytes = encode_canonical_body(&frame).unwrap();
    let start = bytes
        .windows(statement_bytes.len())
        .position(|w| w == statement_bytes)
        .unwrap();
    bytes[start + reason] = 200;
    let decoded = decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap();
    assert!(matches!(
        decoded.kind,
        RoomScopedFrameKind::ReportRelay { .. }
    ));
}

crate::codec::extensions! {
    pub struct OlderReportReceiptExt {
        1 => status_receipt: bool,
    }
}
#[test]
fn negative_receipts_cannot_be_mistaken_for_admission_by_older_readers() {
    use crate::codec::ExtensionRegion;
    let mut ext = ReportReceiptExt::default();
    ext.retry_after_ms = Some(60_000);
    let encoded = postcard::to_allocvec(&ext).unwrap();
    let old: OlderReportReceiptExt = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.unknown_critical(), Some(3));
}

#[test]
fn reporting_peek_id_pins_the_layout_and_rejects_short_bodies() {
    let s = statement();
    let cb = CanonicalBytes::from_value(&s).unwrap();
    let signed = SignedReport {
        report_id: report_id(cb.as_bytes()),
        statement: cb,
        signature: Ed25519Signature::from_bytes([1; 64]),
        ext: Default::default(),
    };
    let bytes = ReportBytes::from_value(&signed).unwrap();
    assert_eq!(bytes.peek_id().unwrap(), signed.report_id);
    assert_eq!(&bytes.as_bytes()[..32], signed.report_id.as_bytes());
    let short: ReportBytes = postcard::from_bytes(&[1, 1]).unwrap();
    assert!(short.peek_id().is_err());
}
#[test]
fn reporting_exchange_rejects_duplicate_and_zero_ids() {
    let id = ReportId::from_bytes([1; 32]);
    for ids in [vec![id, id], vec![ReportId::from_bytes([0; 32])]] {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::ReportExchange {
                topic: RoomScopeId::from_bytes([2; 32]),
                offers: BoundedVec::new(vec![]).unwrap(),
                want: BoundedVec::new(ids).unwrap(),
                ext: Default::default(),
            },
        };
        assert!(encode_canonical_body(&frame).is_err());
    }
}
