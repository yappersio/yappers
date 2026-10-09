//! Manual diagnostic example. Does not replace the authenticated matrix.
//! Pass full81 matrix-8856 directory as argument, or set IROH_R03_SAVED_INPUT_DIR.
use automerge::{
    AutoCommit, ROOT, ReadDoc,
    sync::{Message, MessageVersion, State, SyncDoc},
};
use std::{
    path::Path,
    sync::{Arc, Barrier},
};

#[derive(Clone, Copy, Debug)]
enum PathKind {
    Merge,
    SyncV1,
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
    let baseline_heads = receiver.get_heads();
    for (position, sibling) in order.into_iter().enumerate() {
        eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=delta-load");
        let bytes =
            std::fs::read(directory.join(format!("100000-4-false-delta-{sibling}.automerge")))
                .unwrap();
        let mut sender = AutoCommit::load(&bytes).unwrap();
        assert_eq!(sender.get_changes_meta(&[]).len(), 100_001);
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
        }
        eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=changes");
        assert_eq!(candidate.get_changes(&before).len(), 1);
        assert_eq!(candidate.get_changes_meta(&[]).len(), 100_001 + position);
        assert_eq!(candidate.keys(ROOT).count(), 2 + position);
        eprintln!("R03_REPLAY order={order:?} sibling={sibling} phase=save-reload");
        let bytes = candidate.save_nocompress();
        receiver = AutoCommit::load(&bytes).unwrap();
        assert_eq!(receiver.get_changes_meta(&[]).len(), 100_001 + position);
        assert_eq!(receiver.keys(ROOT).count(), 2 + position);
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
    for path in [PathKind::Merge, PathKind::SyncV1] {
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
        "R03_REPLAY all 24 orders in both Merge and SyncV1 paths passed with four independent workers and equal final heads"
    );
}
