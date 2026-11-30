use std::io::Write;

use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

use super::{PACK_ARCHIVE_MAX_BYTES, ZipPackSource, close_pack, open_pack, pack_sticker};
use crate::sticker_pack_link::{
    PACK_IMAGE_MAX_BYTES, PackLinkError, fetch_manifest, fetch_sticker,
};

fn sticker_webp() -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../src/assets/stickers/yappers-mascot/hi.webp"),
    )
    .unwrap()
}

fn manifest(files: &[&str]) -> Vec<u8> {
    let stickers: Vec<_> = files
        .iter()
        .map(|file| serde_json::json!({ "file": file, "title": "Hi", "emoji": ["👋"] }))
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "version": 1, "id": "party", "title": "Party", "author": "Ann", "license": "CC0-1.0",
        "cover": files.first(), "stickers": stickers,
    }))
    .unwrap()
}

/// A zip of `entries`, stored or deflated, written by the zip crate.
fn zip_of(entries: &[(&str, &[u8])], method: CompressionMethod) -> Vec<u8> {
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(
                *name,
                SimpleFileOptions::default().compression_method(method),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A stored zip written by hand (the layout the sticker pack maker writes), which, unlike the
/// zip crate's writer, can repeat a name.
fn raw_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, bytes) in entries {
        let crc = crc32(bytes);
        let offset = u32::try_from(out.len()).unwrap();
        let size = u32::try_from(bytes.len()).unwrap();
        let name_length = u16::try_from(name.len()).unwrap();
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_length.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(bytes);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_length.to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let central_at = u32::try_from(out.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&u32::try_from(central.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&central_at.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

#[tokio::test]
async fn a_pack_zip_imports_through_the_link_path_stored_or_deflated() {
    let image = sticker_webp();
    let json = manifest(&["hi.webp", "art/wave.webp"]);
    for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
        let bytes = zip_of(
            &[
                ("party/pack.json", &json),
                ("party/hi.webp", &image),
                ("party/art/wave.webp", &image),
            ],
            method,
        );
        let (source, link) = ZipPackSource::open(bytes).unwrap();
        assert_eq!(link, "https://pack-file.invalid/party/pack.json");
        let (_, read) = fetch_manifest(&source, &link).await.unwrap();
        assert_eq!(read.stickers.len(), 2);
        assert_eq!(read.cover.as_deref(), Some("hi.webp"));
        assert_eq!(
            fetch_sticker(&source, &link, "hi.webp")
                .await
                .unwrap()
                .bytes,
            image
        );
        assert_eq!(
            fetch_sticker(&source, &link, "art/wave.webp")
                .await
                .unwrap()
                .bytes,
            image
        );
    }
    // The hand-written stored layout (what the sticker pack maker writes) and pack.json at the root.
    let maker = raw_stored_zip(&[("pack.json", &manifest(&["hi.webp"])), ("hi.webp", &image)]);
    let (source, link) = ZipPackSource::open(maker).unwrap();
    assert_eq!(link, "https://pack-file.invalid/pack.json");
    assert_eq!(
        fetch_sticker(&source, &link, "hi.webp")
            .await
            .unwrap()
            .bytes,
        image
    );
}

#[tokio::test]
async fn the_open_pack_is_read_by_its_token_until_closed() {
    let image = sticker_webp();
    let bytes = zip_of(
        &[
            ("p/pack.json", &manifest(&["hi.webp"])),
            ("p/hi.webp", &image),
        ],
        CompressionMethod::Deflated,
    );
    let (token, read) = open_pack(bytes).await.unwrap();
    assert_eq!(read.id, "party");
    assert_eq!(pack_sticker(&token, "hi.webp").await.unwrap().bytes, image);
    assert_eq!(
        pack_sticker("other", "hi.webp").await.unwrap_err(),
        PackLinkError::NotFound
    );
    close_pack(&token);
    assert_eq!(
        pack_sticker(&token, "hi.webp").await.unwrap_err(),
        PackLinkError::NotFound
    );
}

#[tokio::test]
async fn bad_manifests_and_layouts_are_not_packs() {
    let image = sticker_webp();
    let open = |entries: &[(&str, &[u8])]| {
        ZipPackSource::open(zip_of(entries, CompressionMethod::Stored)).map(|_| ())
    };
    assert_eq!(
        ZipPackSource::open(b"not a zip".to_vec()).err(),
        Some(PackLinkError::NotAPack)
    );
    assert_eq!(
        ZipPackSource::open(Vec::new()).err(),
        Some(PackLinkError::NotAPack)
    );
    assert_eq!(open(&[("hi.webp", &image)]), Err(PackLinkError::NotAPack));
    assert_eq!(
        open(&[("a/pack.json", b"{}"), ("b/pack.json", b"{}")]),
        Err(PackLinkError::NotAPack)
    );
    assert_eq!(
        open(&[("a/b/pack.json", b"{}")]),
        Err(PackLinkError::NotAPack)
    );
    let (source, link) = ZipPackSource::open(zip_of(
        &[("p/pack.json", b"{\"id\":1}")],
        CompressionMethod::Stored,
    ))
    .unwrap();
    assert_eq!(
        fetch_manifest(&source, &link).await.unwrap_err(),
        PackLinkError::NotAPack
    );
    // Two stickers naming the same file: the shared reader refuses the manifest.
    let (source, link) = ZipPackSource::open(zip_of(
        &[
            ("p/pack.json", &manifest(&["hi.webp", "hi.webp"])),
            ("p/hi.webp", &image),
        ],
        CompressionMethod::Stored,
    ))
    .unwrap();
    assert_eq!(
        fetch_manifest(&source, &link).await.unwrap_err(),
        PackLinkError::NotAPack
    );
}

#[tokio::test]
async fn paths_stay_inside_the_pack_folder_and_duplicate_entries_are_refused() {
    let image = sticker_webp();
    let bytes = zip_of(
        &[
            ("p/pack.json", &manifest(&["../evil.webp"])),
            ("evil.webp", &image),
            ("p/x.webp", &image),
        ],
        CompressionMethod::Stored,
    );
    let (source, link) = ZipPackSource::open(bytes).unwrap();
    assert_eq!(
        fetch_sticker(&source, &link, "../evil.webp")
            .await
            .unwrap_err(),
        PackLinkError::Unsafe
    );
    assert_eq!(
        fetch_sticker(&source, &link, "/evil.webp")
            .await
            .unwrap_err(),
        PackLinkError::Unsafe
    );
    assert_eq!(
        fetch_sticker(&source, &link, "missing.webp")
            .await
            .unwrap_err(),
        PackLinkError::NotFound
    );
    // A zip that names one file twice could hide a second copy: refused before reading.
    let json = manifest(&["x.webp"]);
    let duplicate = raw_stored_zip(&[
        ("p/pack.json", &json),
        ("p/x.webp", &image),
        ("p/x.webp", b"other"),
    ]);
    assert_eq!(
        ZipPackSource::open(duplicate).err(),
        Some(PackLinkError::Unsafe)
    );
}

#[tokio::test]
async fn sizes_are_bounded_before_and_while_inflating() {
    // The zip itself.
    assert_eq!(
        ZipPackSource::open(vec![0; PACK_ARCHIVE_MAX_BYTES + 1]).err(),
        Some(PackLinkError::TooLarge)
    );
    // A bomb: 3 MiB of zeros deflate to a few KiB, but an image may be at most 2 MiB.
    let zeros = vec![0u8; PACK_IMAGE_MAX_BYTES + 1024 * 1024];
    let bytes = zip_of(
        &[
            ("p/pack.json", &manifest(&["bomb.webp"])),
            ("p/bomb.webp", &zeros),
        ],
        CompressionMethod::Deflated,
    );
    assert!(bytes.len() < 64 * 1024);
    let (source, link) = ZipPackSource::open(bytes).unwrap();
    assert_eq!(
        fetch_sticker(&source, &link, "bomb.webp")
            .await
            .unwrap_err(),
        PackLinkError::TooLarge
    );
    // All entries together may declare at most a pack's worth (4 x 8 MiB > 30 MiB).
    let big = vec![0u8; 8 * 1024 * 1024];
    let names: Vec<String> = (0..4).map(|i| format!("p/b{i}.webp")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![("p/pack.json", b"{}")];
    entries.extend(names.iter().map(|name| (name.as_str(), &big[..])));
    assert_eq!(
        ZipPackSource::open(zip_of(&entries, CompressionMethod::Deflated)).err(),
        Some(PackLinkError::TooLarge)
    );
}
