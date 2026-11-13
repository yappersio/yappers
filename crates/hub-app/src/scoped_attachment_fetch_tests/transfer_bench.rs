//! Test 0.0.1 #213: where a Space file download's time goes, on one machine
//! over loopback. Ignored by default; run it alone with
//! `cargo test -p hub-app --lib transfer_bench -- --ignored --nocapture --test-threads 1`.
//!
//! The same ~50 MiB ciphertext moves five ways, each into a fresh store:
//! - **ours**: the real Space file download (`fetch_scoped_attachment_ciphertext`): permit per
//!   range, the swarm's ranges, the content serve's admission, custody;
//! - **plain**: one iroh-blobs GET of the whole blob from a plain provider, no permits;
//! - **ranges 256 KiB / 1 MiB / 4 MiB**: the download's own range GETs, one after the other,
//!   from the same plain provider, without permits: what the range size and each range's
//!   download lease cost apart from the permit round trip.
//!
//! It also times the upload's encryption and the export's decryption of the same file.

use std::time::Instant;

use hub_core::ids::ContentId;
use hub_net::SpaceBlobRangesPreparation;

use super::*;

const FILE_BYTES: usize = 50 * 1024 * 1024;

fn rate(bytes: u64, elapsed: Duration) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    format!(
        "{:>8.0} ms  {:>7.1} MiB/s",
        elapsed.as_secs_f64() * 1_000.0,
        mib / elapsed.as_secs_f64()
    )
}

/// A plain provider: its own endpoint and store, serving every blob it holds on
/// [`iroh_blobs::ALPN`] with no admission at all.
struct PlainProvider {
    _dir: tempfile::TempDir,
    store: FilesystemBlobStore,
    router: iroh::protocol::Router,
}

async fn plain_provider(
    ciphertext: &std::path::Path,
) -> (PlainProvider, hub_core::ids::CiphertextBlobHash) {
    let dir = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .unwrap();
    let stored = store
        .import_pinned_ciphertext(ciphertext, ContentId::from_bytes([0xb1; 32]))
        .await
        .unwrap();
    let endpoint = EndpointConfig::new(SecretKey::from_bytes(&[0xb2; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = iroh::protocol::Router::builder(endpoint)
        .accept(iroh_blobs::ALPN, store.protocol())
        .spawn();
    (
        PlainProvider {
            _dir: dir,
            store,
            router,
        },
        stored.hash,
    )
}

async fn fresh_store() -> (tempfile::TempDir, FilesystemBlobStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .unwrap();
    (dir, store)
}

/// The download's own range GETs from `provider`, one after the other, `window` bytes each,
/// into a fresh store; how long until the blob is whole.
async fn ranged(
    fetcher: &IrohEndpoint,
    provider: &PlainProvider,
    hash: hub_core::ids::CiphertextBlobHash,
    bytes: u64,
    window: u64,
) -> Duration {
    let (_dir, store) = fresh_store().await;
    let connection =
        hub_net::connect_alpn(fetcher, provider.router.endpoint().addr(), iroh_blobs::ALPN)
            .await
            .unwrap();
    let started = Instant::now();
    loop {
        match store
            .prepare_space_blob_ranges(hash, bytes, window)
            .await
            .unwrap()
        {
            SpaceBlobRangesPreparation::Local(_) => break,
            SpaceBlobRangesPreparation::Remote(ranges) => {
                for range in ranges {
                    store
                        .execute_space_blob_range(connection.clone(), range)
                        .await
                        .unwrap();
                }
            }
        }
    }
    let elapsed = started.elapsed();
    connection.close(0_u8.into(), b"done");
    elapsed
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "benchmark: run alone with --ignored --nocapture"]
async fn transfer_bench_space_file_download_against_plain_iroh_blobs() {
    let base_ms = test_now_ms();
    let owner = with_timeout(spawn_real_iroh_owner(0xD5)).await;
    let member = with_timeout(spawn_real_iroh_member("transfer-bench-member")).await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Transfer bench", base_ms)
        .unwrap()
        .room_id;
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .unwrap();
    rooms
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .unwrap();

    let source_dir = tempfile::tempdir().unwrap();
    let mut source_bytes = vec![0_u8; FILE_BYTES];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    for byte in &mut source_bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    let attachment = outgoing_attachment(source_dir.path(), "clip.mp4", "video/mp4", &source_bytes);
    let started = Instant::now();
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            &owner.device,
            &owner.blobs,
            room_id,
            channel_id,
            "",
            vec![attachment],
            owner.staging_dir.path(),
            base_ms + 30,
        )
        .await
        .unwrap();
    let encrypt = started.elapsed();
    let reference = message_attachment(
        &owner.app,
        &owner.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .unwrap();
    let ciphertext_bytes = reference.ciphertext_bytes;

    let accept_op = bootstrap_mutual_membership(&owner, &member, room_id, base_ms);
    rooms
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 60,
        )
        .unwrap();
    let owner_handle =
        establish_real_scoped_session(&owner, &member, room_id, base_ms + 1_000).await;
    with_timeout(wait_for(|| {
        message_attachment(
            &member.app,
            &member.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|seen| seen.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;

    // Ours.
    let guards = ScopedAttachmentFetchGuards::default();
    let started = Instant::now();
    tokio::time::timeout(
        Duration::from_secs(600),
        fetch_scoped_attachment_ciphertext(
            Arc::clone(&member.app),
            &member.endpoint,
            &member.blobs,
            &member.sessions,
            &guards,
            &member.device,
            room_id,
            channel_id,
            sent.operation_id,
            reference.origin_operation_id,
            &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&reference)),
        ),
    )
    .await
    .expect("the download ends within ten minutes")
    .expect("the member downloads the file");
    let ours = started.elapsed();

    let export_dir = tempfile::tempdir().unwrap();
    let started = Instant::now();
    member
        .app
        .scoped_rooms()
        .export_scoped_attachment(
            &member.device,
            &member.blobs,
            room_id,
            channel_id,
            reference.origin_operation_id,
            &export_dir.path().join("clip.mp4"),
        )
        .await
        .unwrap();
    let decrypt = started.elapsed();

    // The same ciphertext from a plain provider.
    let ciphertext_path = export_dir.path().join("ciphertext.bin");
    owner
        .blobs
        .export_ciphertext(reference.ciphertext_blob_hash, &ciphertext_path)
        .await
        .unwrap();
    let (provider, hash) = plain_provider(&ciphertext_path).await;
    assert_eq!(hash, reference.ciphertext_blob_hash);
    let fetcher = EndpointConfig::new(SecretKey::from_bytes(&[0xb3; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let (_plain_dir, plain_store) = fresh_store().await;
    let started = Instant::now();
    plain_store
        .download_ciphertext(
            &fetcher,
            provider.router.endpoint().addr(),
            ContentId::from_bytes([0xb4; 32]),
            hash,
        )
        .await
        .unwrap();
    let plain = started.elapsed();
    let mut windows = Vec::new();
    for window in [256 * 1024, 1024 * 1024, 4 * 1024 * 1024] {
        windows.push((
            window,
            ranged(&fetcher, &provider, hash, ciphertext_bytes, window).await,
        ));
    }

    println!("transfer bench, {ciphertext_bytes} ciphertext bytes over loopback:");
    println!(
        "  upload encrypt+import     {}",
        rate(ciphertext_bytes, encrypt)
    );
    println!(
        "  ours (Space download)     {}",
        rate(ciphertext_bytes, ours)
    );
    println!(
        "  export decrypt+write      {}",
        rate(ciphertext_bytes, decrypt)
    );
    println!(
        "  plain iroh-blobs GET      {}",
        rate(ciphertext_bytes, plain)
    );
    for (window, elapsed) in windows {
        println!(
            "  ranges of {:>4} KiB, serial {}",
            window / 1024,
            rate(ciphertext_bytes, elapsed)
        );
    }

    let _ = owner_handle.stop().await;
    let _ = member.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    owner.server.shutdown().await.unwrap();
    provider.router.shutdown().await.unwrap();
    let _ = provider.store.shutdown().await;
    fetcher.close().await;
    member.endpoint.close().await;
    owner.mailbox_endpoint.close().await;
}
