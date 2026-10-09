//! Manual diagnostic example. Does not replace the authenticated matrix.
//! Pass full81 matrix-8856 directory as argument, or set IROH_R03_SAVED_INPUT_DIR.
use automerge::{
    AutoCommit, ROOT, ReadDoc,
    sync::{Capability, Message, MessageVersion, State, SyncDoc},
};
use hub_core::{codec::decode_canonical_body, governance::SignedOp};
use hub_viewbase::{
    AccountDocumentDescriptor, DocumentLimits, ensure_no_account_document_schema_rejections,
    extract_account_document_history, parse_account_document_operation_key,
};
use std::{
    path::Path,
    sync::{Arc, Barrier},
};

#[derive(Clone, Copy, Debug)]
enum PathKind {
    Merge,
    SyncV1,
    SyncGenerated,
    SyncGeneratedV1,
    SyncGeneratedV1Cold,
}

// The transport delivers every generated message immediately, in order. States
// belong to opposite endpoints and live for this entire sibling exchange.
fn generated_sync(
    sender: &mut AutoCommit,
    candidate: &mut AutoCommit,
    order: [usize; 4],
    sibling: usize,
    force_v1: bool,
) {
    let path = if force_v1 {
        "SyncGeneratedV1"
    } else {
        "SyncGenerated"
    };
    const MAX_ROUNDS: usize = 64;
    let mut sender_state = State::new();
    let mut candidate_state = State::new();
    for round in 0..MAX_ROUNDS {
        eprintln!(
            "R03_REPLAY thread={:?} path={path} order={order:?} sibling={sibling} round={round} phase=sender-generate",
            std::thread::current().id()
        );
        // Receive may advertise V2 again; apply the V1 policy before every generate.
        if force_v1 {
            sender_state.their_capabilities = Some(vec![Capability::MessageV1]);
        }
        let sender_message = sender.sync().generate_sync_message(&mut sender_state);
        let sender_quiet = sender_message.is_none();
        if let Some(message) = sender_message {
            if force_v1 {
                assert_eq!(message.version, MessageVersion::V1);
            }
            eprintln!(
                "R03_REPLAY path={path} order={order:?} sibling={sibling} round={round} direction=sender-to-candidate version={:?} phase=encode-decode-receive",
                message.version
            );
            let decoded = Message::decode(&message.encode()).unwrap();
            candidate
                .sync()
                .receive_sync_message(&mut candidate_state, decoded)
                .unwrap();
        }
        // Sender None may mean waiting for an acknowledgement. Always give the
        // other endpoint its turn; its message can enable the next sender turn.
        eprintln!(
            "R03_REPLAY path={path} order={order:?} sibling={sibling} round={round} phase=candidate-generate"
        );
        if force_v1 {
            candidate_state.their_capabilities = Some(vec![Capability::MessageV1]);
        }
        let candidate_message = candidate.sync().generate_sync_message(&mut candidate_state);
        let candidate_quiet = candidate_message.is_none();
        if let Some(message) = candidate_message {
            if force_v1 {
                assert_eq!(message.version, MessageVersion::V1);
            }
            eprintln!(
                "R03_REPLAY path={path} order={order:?} sibling={sibling} round={round} direction=candidate-to-sender version={:?} phase=encode-decode-receive",
                message.version
            );
            let decoded = Message::decode(&message.encode()).unwrap();
            sender
                .sync()
                .receive_sync_message(&mut sender_state, decoded)
                .unwrap();
        }
        // Both None is valid only with convergence: None can also mean waiting.
        // There are no queued messages because both directions deliver inline.
        if sender_quiet && candidate_quiet {
            let mut sender_heads = sender.get_heads();
            let mut candidate_heads = candidate.get_heads();
            sender_heads.sort();
            candidate_heads.sort();
            assert_eq!(
                sender_heads, candidate_heads,
                "quiet without convergence: order={order:?} sibling={sibling} round={round}"
            );
            eprintln!(
                "R03_REPLAY path={path} order={order:?} sibling={sibling} round={round} phase=both-quiet-converged"
            );
            return;
        }
    }
    panic!("generated sync exceeded {MAX_ROUNDS} rounds: order={order:?} sibling={sibling}");
}

// The recorded matrix uses ACCOUNT_CORE, partition 0, generation 1 (see its
// account_core_descriptor). Derive the account from actual canonical bytes,
// and require the resulting document/scope hashes to match those bytes.
fn descriptor_from_saved_operation(document: &AutoCommit) -> AccountDocumentDescriptor {
    let key = document
        .keys(ROOT)
        .find(|key| key.starts_with("v1/op/"))
        .unwrap();
    let (value, _) = document.get(ROOT, &key).unwrap().unwrap();
    let signed: SignedOp = decode_canonical_body(value.to_bytes().unwrap()).unwrap();
    signed.validate_integrity().unwrap();
    assert_eq!(
        parse_account_document_operation_key(&key).unwrap(),
        signed.unsigned.operation_id
    );
    let body = &signed.unsigned.id_body;
    let descriptor = AccountDocumentDescriptor::account_core(body.account_id).unwrap();
    descriptor.validate().unwrap();
    assert_eq!(descriptor.document_id, body.document_id);
    assert_eq!(descriptor.body.scope_id, body.scope_id);
    descriptor
}

fn cold_schema_extract(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    changes: usize,
    signed_operations: usize,
    order: [usize; 4],
    phase: &str,
) {
    eprintln!(
        "R03_REPLAY thread={:?} path=SyncGeneratedV1Cold order={order:?} phase={phase}-full-schema-extract",
        std::thread::current().id()
    );
    let extracted =
        extract_account_document_history(document, descriptor, DocumentLimits::production())
            .unwrap();
    ensure_no_account_document_schema_rejections(&extracted).unwrap();
    assert_eq!(extracted.change_count, changes);
    assert_eq!(extracted.operation_count, signed_operations);
    assert_eq!(extracted.operations.len(), signed_operations);
    assert!(extracted.canonical_bytes > 0);
    for signed in &extracted.operations {
        signed.validate_integrity().unwrap();
        assert_eq!(signed.unsigned.id_body.account_id, descriptor.account_id);
        assert_eq!(signed.unsigned.id_body.document_id, descriptor.document_id);
        assert_eq!(signed.unsigned.id_body.scope_id, descriptor.body.scope_id);
    }
}

fn replay(directory: &Path, order: [usize; 4], path: PathKind) -> Vec<automerge::ChangeHash> {
    eprintln!(
        "R03_REPLAY thread={:?} path={path:?} order={order:?} phase=initial-load",
        std::thread::current().id()
    );
    let bytes = std::fs::read(directory.join("100000-4-false-initial.automerge")).unwrap();
    let mut receiver = AutoCommit::load(&bytes).unwrap();
    assert_eq!(receiver.get_changes_meta(&[]).len(), 100_000);
    assert_eq!(receiver.keys(ROOT).count(), 1);
    let cold_descriptor = if matches!(path, PathKind::SyncGeneratedV1Cold) {
        let descriptor = descriptor_from_saved_operation(&receiver);
        cold_schema_extract(&mut receiver, &descriptor, 100_000, 1, order, "initial");
        Some(descriptor)
    } else {
        None
    };
    let baseline_heads = receiver.get_heads();
    for (position, sibling) in order.into_iter().enumerate() {
        eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=delta-load");
        let bytes =
            std::fs::read(directory.join(format!("100000-4-false-delta-{sibling}.automerge")))
                .unwrap();
        let mut sender = AutoCommit::load(&bytes).unwrap();
        assert_eq!(sender.get_changes_meta(&[]).len(), 100_001);
        if let Some(descriptor) = &cold_descriptor {
            cold_schema_extract(&mut sender, descriptor, 100_001, 2, order, "delta");
        }
        let before = receiver.get_heads();
        eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=fork");
        let mut prepared = receiver.fork();
        let mut candidate = prepared.fork();
        match path {
            PathKind::Merge => {
                eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=merge");
                candidate.merge(&mut sender).unwrap();
            }
            PathKind::SyncV1 => {
                eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=sender-changes");
                let changes = sender.get_changes(&baseline_heads);
                assert_eq!(changes.len(), 1);
                let message = Message {
                    heads: sender.get_heads(),
                    need: Vec::new(),
                    have: Vec::new(),
                    changes: changes
                        .into_iter()
                        .map(|change| change.raw_bytes().to_vec())
                        .collect::<Vec<_>>()
                        .into(),
                    flags: None,
                    version: MessageVersion::V1,
                };
                let message = Message::decode(&message.encode()).unwrap();
                eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=sync-receive");
                candidate
                    .sync()
                    .receive_sync_message(&mut State::new(), message)
                    .unwrap();
            }
            PathKind::SyncGenerated | PathKind::SyncGeneratedV1 | PathKind::SyncGeneratedV1Cold => {
                eprintln!(
                    "R03_REPLAY path={path:?} order={order:?} sibling={sibling} phase=sender-delta-check"
                );
                assert_eq!(sender.get_changes(&baseline_heads).len(), 1);
                generated_sync(
                    &mut sender,
                    &mut candidate,
                    order,
                    sibling,
                    matches!(
                        path,
                        PathKind::SyncGeneratedV1 | PathKind::SyncGeneratedV1Cold
                    ),
                );
                assert_eq!(sender.get_changes_meta(&[]).len(), 100_001 + position);
                assert_eq!(sender.keys(ROOT).count(), 2 + position);
            }
        }
        eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=changes");
        assert_eq!(candidate.get_changes(&before).len(), 1);
        assert_eq!(candidate.get_changes_meta(&[]).len(), 100_001 + position);
        assert_eq!(candidate.keys(ROOT).count(), 2 + position);
        if let Some(descriptor) = &cold_descriptor {
            cold_schema_extract(
                &mut candidate,
                descriptor,
                100_001 + position,
                2 + position,
                order,
                "post-receive",
            );
        }
        eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=save-reload");
        let bytes = candidate.save_nocompress();
        receiver = AutoCommit::load(&bytes).unwrap();
        assert_eq!(receiver.get_changes_meta(&[]).len(), 100_001 + position);
        assert_eq!(receiver.keys(ROOT).count(), 2 + position);
        if let Some(descriptor) = &cold_descriptor {
            cold_schema_extract(
                &mut receiver,
                descriptor,
                100_001 + position,
                2 + position,
                order,
                "reload",
            );
        }
    }
    let mut heads = receiver.get_heads();
    heads.sort();
    heads
}

fn main() {
    let directory = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .or_else(|| std::env::var_os("IROH_R03_SAVED_INPUT_DIR"))
            .expect("pass full81 saved-input directory or set IROH_R03_SAVED_INPUT_DIR"),
    );
    // Optional second argument isolates generated sync if an earlier manual
    // comparator panics. The default keeps both original paths and adds this one.
    let selection = std::env::args().nth(2).unwrap_or_else(|| "all".to_owned());
    let paths = match selection.as_str() {
        "all" => vec![
            PathKind::Merge,
            PathKind::SyncV1,
            PathKind::SyncGenerated,
            PathKind::SyncGeneratedV1,
        ],
        "merge" => vec![PathKind::Merge],
        "manual-v1" => vec![PathKind::SyncV1],
        "generated" => vec![PathKind::SyncGenerated],
        "generated-v1" => vec![PathKind::SyncGeneratedV1],
        "generated-v1-cold" => vec![PathKind::SyncGeneratedV1Cold],
        other => panic!(
            "unknown replay path {other:?}; use all, merge, manual-v1, generated, generated-v1, generated-v1-cold"
        ),
    };
    let mut orders = Vec::new();
    for a in 1..=4 {
        for b in 1..=4 {
            for c in 1..=4 {
                for d in 1..=4 {
                    let order = [a, b, c, d];
                    if a != b && a != c && a != d && b != c && b != d && c != d {
                        orders.push(order);
                    }
                }
            }
        }
    }
    assert_eq!(orders.len(), 24);
    let mut expected = None;
    for path in paths {
        for group in orders.chunks_exact(4) {
            let barrier = Arc::new(Barrier::new(4));
            let results = std::thread::scope(|scope| {
                let workers = group
                    .iter()
                    .map(|order| {
                        let barrier = Arc::clone(&barrier);
                        let directory = &directory;
                        scope.spawn(move || {
                            barrier.wait();
                            replay(directory, *order, path)
                        })
                    })
                    .collect::<Vec<_>>();
                workers
                    .into_iter()
                    .map(|worker| worker.join().unwrap())
                    .collect::<Vec<_>>()
            });
            for heads in results {
                match &expected {
                    Some(expected) => assert_eq!(expected, &heads),
                    None => expected = Some(heads),
                }
            }
        }
    }
    eprintln!(
        "R03_REPLAY all 24 orders in selected paths ({selection}) passed with four independent workers and equal final heads"
    );
}
