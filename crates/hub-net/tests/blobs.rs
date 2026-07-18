use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::ids::ContentId;
use hub_net::{
    BlobStoreError, ContentPin, EndpointConfig, EndpointMode, FilesystemBlobStore, HubRouterBuilder,
};
use iroh::SecretKey;
use tokio::io::AsyncReadExt;

#[tokio::test]
async fn encrypted_blob_import_download_export_round_trip() {
    let root = test_root();
    let result = run_round_trip(&root).await;
    let _ = std::fs::remove_dir_all(&root);
    result.unwrap();
}

async fn run_round_trip(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(root)?;
    let source_path = root.join("ciphertext.source");
    let ciphertext = b"opaque encrypted content bytes";
    std::fs::write(&source_path, ciphertext)?;

    let sender_store = FilesystemBlobStore::load(root.join("sender")).await?;
    let content_id = ContentId::from_bytes([0x41; 32]);
    let stored = sender_store
        .import_pinned_ciphertext(&source_path, content_id)
        .await?;
    assert_eq!(stored.ciphertext_size, ciphertext.len() as u64);
    let conflicting_path = root.join("ciphertext.conflict");
    std::fs::write(&conflicting_path, b"different ciphertext")?;
    assert!(matches!(
        sender_store
            .import_pinned_ciphertext(&conflicting_path, content_id)
            .await,
        Err(BlobStoreError::ContentPinConflict(id)) if id == content_id
    ));

    let sender_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x51; 32]), EndpointMode::LocalOnly)
            .bind()
            .await?;
    let router = HubRouterBuilder::new(sender_endpoint)
        .accept_blob_protocol(sender_store.protocol())?
        .spawn()?;

    let receiver_store = FilesystemBlobStore::load(root.join("receiver")).await?;
    let receiver_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x52; 32]), EndpointMode::LocalOnly)
            .bind()
            .await?;
    let downloaded = receiver_store
        .download_ciphertext(
            &receiver_endpoint,
            router.endpoint().addr(),
            content_id,
            stored.hash,
        )
        .await?;
    assert_eq!(downloaded, stored);

    let (opened, mut reader) = receiver_store.open_verified_ciphertext(stored.hash).await?;
    let mut opened_ciphertext = Vec::new();
    reader.read_to_end(&mut opened_ciphertext).await?;
    assert_eq!(opened, stored);
    assert_eq!(opened_ciphertext, ciphertext);

    let orphan_id = ContentId::from_bytes([0x42; 32]);
    let orphan = receiver_store
        .import_pinned_ciphertext(&source_path, orphan_id)
        .await?;
    let pins = receiver_store.list_content_pins().await?;
    assert_eq!(pins.len(), 2);
    assert!(pins.contains(&ContentPin {
        content_id,
        hash: stored.hash,
    }));
    assert!(matches!(
        receiver_store
            .remove_content_pin_if_hash(ContentPin {
                content_id: orphan_id,
                hash: hub_core::ids::CiphertextBlobHash::from_bytes([0xff; 32]),
            })
            .await,
        Err(BlobStoreError::ContentPinChanged(id)) if id == orphan_id
    ));
    assert!(
        receiver_store
            .remove_content_pin_if_hash(ContentPin {
                content_id: orphan_id,
                hash: orphan.hash,
            })
            .await?
    );
    assert_eq!(receiver_store.list_content_pins().await?.len(), 1);

    let exported_path = root.join("ciphertext.exported");
    let exported_size = receiver_store
        .export_ciphertext(stored.hash, &exported_path)
        .await?;
    assert_eq!(exported_size, ciphertext.len() as u64);
    assert_eq!(std::fs::read(exported_path)?, ciphertext);
    assert!(receiver_store.unpin(content_id).await?);

    receiver_store.shutdown().await?;
    receiver_endpoint.close().await;
    router.shutdown().await?;
    Ok(())
}

fn test_root() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("hub-blobs-{}-{nonce}", std::process::id()))
}
