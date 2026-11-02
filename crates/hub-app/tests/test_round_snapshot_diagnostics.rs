//! Opt-in, local diagnostics for an owner's copied store. Never accepts a source path,
//! opens a vault, unlocks an identity, or starts networking. Keep its output under target.
use hub_app::{ActivityQueryCursor, ActivityQueryError, HubApp, NetworkActivityError};
use hub_store::PacketActivityCursor;

fn assert_plain_path(path: &std::path::Path) {
    let metadata = std::fs::symlink_metadata(path).expect("inspect snapshot path metadata");
    assert!(
        !metadata.file_type().is_symlink(),
        "snapshot path contains a symlink"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        assert_eq!(
            metadata.file_attributes() & 0x400,
            0,
            "snapshot path contains a reparse point"
        );
    }
}

fn assert_plain_tree(path: &std::path::Path) {
    assert_plain_path(path);
    if path.is_dir() {
        for entry in std::fs::read_dir(path).expect("inspect snapshot copy directory") {
            assert_plain_tree(&entry.expect("inspect snapshot copy entry").path());
        }
    }
}

fn activity_cause(error: &ActivityQueryError) -> &'static str {
    match error {
        ActivityQueryError::InvalidMessageLimit => "InvalidMessageLimit",
        ActivityQueryError::Archive(_) => "MessageArchiveStoreError",
        ActivityQueryError::InvalidRecentLimit => "InvalidRecentLimit",
        ActivityQueryError::InvalidHistoryLimit => "InvalidHistoryLimit",
        ActivityQueryError::CursorAccountMismatch => "CursorAccountMismatch",
        ActivityQueryError::Store(_) => "PacketActivityStoreError",
        ActivityQueryError::Projection(error) => match error.as_ref() {
            NetworkActivityError::InvalidActivityRecord => "InvalidActivityRecord",
            NetworkActivityError::ConflictingDelivery { .. } => "ConflictingDelivery",
            NetworkActivityError::InconsistentOutbox => "InconsistentOutbox",
            NetworkActivityError::InvalidReceiptEvidence => "InvalidReceiptEvidence",
            NetworkActivityError::ReceiptManifestUnavailable => "ReceiptManifestUnavailable",
            NetworkActivityError::Outbox(_) => "OutboxStoreError",
            NetworkActivityError::Inbox(_) => "InboxStoreError",
            NetworkActivityError::Manifest(_) => "ManifestStoreError",
            NetworkActivityError::Mailbox(_) => "MailboxStoreError",
        },
    }
}

fn trace_receipt_checks(app: &HubApp, record: &hub_store::PacketActivityRecord) {
    let Ok(Some(receipt)) = app
        .store()
        .inbox()
        .lookup_activity_display_receipt(record.packet_id)
    else {
        eprintln!("activity receipt_check=receipt_unavailable");
        return;
    };
    let unsigned = &receipt.unsigned;
    for (check, matches) in [
        ("delivery", unsigned.delivery_id == record.delivery_id),
        (
            "revision",
            unsigned.delivery_revision == record.delivery_revision,
        ),
        ("packet", unsigned.packet_id == record.packet_id),
        ("sender", unsigned.sender_account == record.peer_account),
        ("receiver", unsigned.receiver_account == record.account_id),
        (
            "receiving_device",
            unsigned.receiving_device == record.author_device_id,
        ),
        (
            "receiving_generation",
            unsigned.receiving_device_generation == record.author_device_generation,
        ),
        (
            "received_status",
            unsigned.status == hub_core::wire::ReceiptStatus::RECEIVED,
        ),
    ] {
        eprintln!("activity receipt_check={check} matches={matches}");
    }
    let Ok(Some(manifest)) = app
        .store()
        .manifests()
        .get_trusted(record.account_id, unsigned.recipient_manifest_id)
    else {
        eprintln!("activity receipt_check=referenced_manifest_unavailable");
        return;
    };
    let cause = match hub_crypto::verify_receipt_for_manifest(&receipt, &manifest) {
        Ok(_) => "verified",
        Err(hub_crypto::CryptoError::SelectorMismatch) => "SelectorMismatch",
        Err(hub_crypto::CryptoError::InvalidSignature) => "InvalidSignature",
        Err(hub_crypto::CryptoError::InvalidProtocolBody) => "InvalidProtocolBody",
        Err(hub_crypto::CryptoError::CanonicalTranscriptFailed) => "CanonicalTranscriptFailed",
        Err(_) => "other_crypto_error",
    };
    eprintln!("activity receipt_check=historical_manifest_verification cause={cause}");
}

#[test]
fn diagnostic_activity_class_omits_delivery_identity() {
    let error = ActivityQueryError::from(NetworkActivityError::ConflictingDelivery {
        delivery_id: hub_core::ids::DeliveryId::from_bytes([13; 16]),
    });
    assert_eq!(activity_cause(&error), "ConflictingDelivery");
}

#[test]
#[ignore = "requires a private snapshot copy under target/evidence/test-round-fixes/S1-A/snapshot/store"]
fn diagnose_test_round_snapshot_copy() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let allowed_copy = workspace.join("target/evidence/test-round-fixes/S1-A/snapshot/store");
    let snapshot = std::path::PathBuf::from(
        std::env::var_os("HUB_TEST_ROUND_SNAPSHOT_COPY")
            .expect("set HUB_TEST_ROUND_SNAPSHOT_COPY to the evidence snapshot copy"),
    );
    for ancestor in allowed_copy.ancestors() {
        assert_plain_path(ancestor);
    }
    assert_plain_tree(&allowed_copy);
    assert_eq!(
        snapshot.canonicalize().unwrap(),
        allowed_copy.canonicalize().unwrap(),
        "only the worktree evidence snapshot copy may be opened"
    );
    assert!(snapshot.join("hub.redb").is_file(), "snapshot copy missing");
    let app = HubApp::open(Some(&snapshot)).expect("open snapshot copy without unlocking");
    for finding in app.store().run_deferred_audits() {
        // The reason is an invariant description; never print a persisted row or identity.
        if finding.table == "relationships" {
            eprintln!("audit table=relationships cause={}", finding.reason);
        } else {
            eprintln!("audit table={} cause=other_table_finding", finding.table);
        }
    }
    let account = app
        .store()
        .local_identity()
        .unwrap()
        .expect("local identity")
        .account_id();
    let mut cursor = None;
    let mut rows = 0_usize;
    let mut failures = 0_usize;
    loop {
        let page = app
            .store()
            .packet_activity()
            .page(account, cursor, 1)
            .expect("raw activity page");
        let Some(record) = page.records.first() else {
            break;
        };
        rows += 1;
        let after = cursor.map(|cursor: PacketActivityCursor| {
            ActivityQueryCursor::new(account, cursor.created_at_ms, cursor.delivery_id)
        });
        if let Err(error) = app.activity().history_page(account, after, 1) {
            failures += 1;
            // Ordinals allow reproducible investigation without printing packet or account IDs.
            eprintln!("activity row={rows} cause={}", activity_cause(&error));
            if matches!(&error, ActivityQueryError::Projection(cause) if matches!(cause.as_ref(), NetworkActivityError::InvalidReceiptEvidence))
            {
                trace_receipt_checks(&app, record);
            }
        }
        cursor = Some(PacketActivityCursor {
            created_at_ms: record.created_at_ms,
            delivery_id: record.delivery_id,
        });
        if !page.has_more {
            break;
        }
    }
    eprintln!("activity scanned={rows} failures={failures}");
}
