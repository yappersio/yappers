use std::collections::HashMap;

use reqwest::Url;

use super::{
    PACK_IMAGE_MAX_BYTES, PACK_MANIFEST_MAX_BYTES, PACK_MAX_STICKERS, PackLinkError, PackSource,
    fetch_manifest, fetch_sticker, parse_manifest, resolve_file_url, resolve_manifest_url,
};

/// A fake server: a fixed map of URLs to bodies, holding each fetch to its
/// limit as the network source does.
struct FakeServer(HashMap<String, Vec<u8>>);

impl PackSource for FakeServer {
    async fn get(&self, url: &Url, limit: usize) -> Result<Vec<u8>, PackLinkError> {
        let body = self.0.get(url.as_str()).ok_or(PackLinkError::NotFound)?;
        if body.len() > limit {
            return Err(PackLinkError::TooLarge);
        }
        Ok(body.clone())
    }
}

#[test]
fn github_links_resolve_to_their_raw_pack_json() {
    for (link, raw) in [
        (
            "https://github.com/someone/dots",
            "https://raw.githubusercontent.com/someone/dots/HEAD/pack.json",
        ),
        (
            "https://github.com/someone/dots.git",
            "https://raw.githubusercontent.com/someone/dots/HEAD/pack.json",
        ),
        (
            "https://github.com/someone/dots/tree/main/packs/cats",
            "https://raw.githubusercontent.com/someone/dots/main/packs/cats/pack.json",
        ),
        (
            "https://github.com/someone/dots/tree/v1.0",
            "https://raw.githubusercontent.com/someone/dots/v1.0/pack.json",
        ),
        (
            "https://example.org/stickers/pack.json",
            "https://example.org/stickers/pack.json",
        ),
    ] {
        assert_eq!(resolve_manifest_url(link).unwrap().as_str(), raw, "{link}");
    }
}

#[test]
fn other_links_are_refused() {
    for link in [
        "http://example.org/pack.json",
        "https://example.org/pack.txt",
        "https://user:pw@example.org/pack.json",
        "https://example.org:8443/pack.json",
        "https://example.org/pack.json?x=1",
        "https://github.com/someone",
        "https://github.com/someone/dots/blob/main/pack.json",
        "file:///C:/pack.json",
        "javascript:alert(1)",
    ] {
        assert!(resolve_manifest_url(link).is_err(), "{link}");
    }
    assert_eq!(
        resolve_manifest_url("https://github.com/a/b/tree/main/we%20ird"),
        Err(PackLinkError::Unsafe)
    );
}

#[test]
fn image_paths_stay_inside_the_manifest_folder() {
    let manifest =
        Url::parse("https://raw.githubusercontent.com/a/b/HEAD/packs/cats/pack.json").unwrap();
    assert_eq!(
        resolve_file_url(&manifest, "art/wave.webp")
            .unwrap()
            .as_str(),
        "https://raw.githubusercontent.com/a/b/HEAD/packs/cats/art/wave.webp"
    );
    for file in [
        "../secret.webp",
        "art/../../x.webp",
        "/etc/passwd",
        "https://evil.example/x.webp",
        "//evil.example/x.webp",
        "art\\x.webp",
        "C:x.webp",
        "%2e%2e/x.webp",
        "",
    ] {
        assert_eq!(
            resolve_file_url(&manifest, file),
            Err(PackLinkError::Unsafe),
            "{file}"
        );
    }
}

fn pack_json(stickers: usize, version: Option<u64>) -> Vec<u8> {
    let list: Vec<_> = (0..stickers)
        .map(|index| serde_json::json!({ "file": format!("s{index}.webp"), "title": "Dot", "emoji": ["🙂"] }))
        .collect();
    let mut body = serde_json::json!({
        "id": "dots",
        "title": { "en": "Dots", "tr": "Noktalar" },
        "author": "Someone",
        "license": "CC0-1.0",
        "futureField": { "kept": "or ignored" },
        "stickers": list,
    });
    if let Some(version) = version {
        body["version"] = version.into();
    }
    serde_json::to_vec(&body).unwrap()
}

#[test]
fn the_manifest_is_bounded_and_a_newer_version_says_so() {
    let manifest = parse_manifest(&pack_json(2, Some(1))).unwrap();
    assert_eq!(manifest.stickers.len(), 2);
    assert_eq!(manifest.title[0], ("en".to_owned(), "Dots".to_owned()));
    parse_manifest(&pack_json(2, None)).unwrap();
    assert_eq!(
        parse_manifest(&pack_json(2, Some(2))),
        Err(PackLinkError::NewerVersion)
    );
    assert_eq!(
        parse_manifest(&pack_json(PACK_MAX_STICKERS + 1, None)),
        Err(PackLinkError::TooLarge)
    );
    assert_eq!(
        parse_manifest(&vec![b' '; PACK_MANIFEST_MAX_BYTES + 1]),
        Err(PackLinkError::TooLarge)
    );
    assert_eq!(parse_manifest(b"<html>"), Err(PackLinkError::NotAPack));
    assert_eq!(
        parse_manifest(br#"{"id":"x","author":"a","license":"l","stickers":[]}"#),
        Err(PackLinkError::NotAPack)
    );
}

#[tokio::test]
async fn a_pack_imports_from_a_fake_server_and_unsafe_or_large_images_are_refused() {
    let base = "https://raw.githubusercontent.com/someone/dots/HEAD";
    let bounce = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../src/assets/stickers/yappers-mascot/hi.webp"),
    )
    .unwrap();
    let server = FakeServer(HashMap::from([
        (format!("{base}/pack.json"), pack_json(3, Some(1))),
        (format!("{base}/s0.webp"), bounce.clone()),
        (format!("{base}/s1.webp"), b"<svg onload=alert(1)>".to_vec()),
        (format!("{base}/s2.webp"), vec![0; PACK_IMAGE_MAX_BYTES + 1]),
    ]));
    let link = "https://github.com/someone/dots";
    let (url, manifest) = fetch_manifest(&server, link).await.unwrap();
    assert_eq!(url.as_str(), format!("{base}/pack.json"));
    assert_eq!(manifest.stickers.len(), 3);

    let sticker = fetch_sticker(&server, link, "s0.webp").await.unwrap();
    assert_eq!(sticker.bytes, bounce);
    assert_eq!(
        fetch_sticker(&server, link, "s1.webp").await.unwrap_err(),
        PackLinkError::Unsafe
    );
    assert_eq!(
        fetch_sticker(&server, link, "s2.webp").await.unwrap_err(),
        PackLinkError::TooLarge
    );
    assert_eq!(
        fetch_sticker(&server, link, "../pack.json")
            .await
            .unwrap_err(),
        PackLinkError::Unsafe
    );
    assert_eq!(
        fetch_manifest(&server, "https://github.com/someone/missing")
            .await
            .unwrap_err(),
        PackLinkError::NotFound
    );
}

/// A pack's cover names one of its own stickers; anything else reads as no cover.
#[test]
fn a_cover_outside_the_pack_reads_as_none() {
    let with_cover = |cover: &str| {
        let mut body: serde_json::Value = serde_json::from_slice(&pack_json(2, Some(1))).unwrap();
        body["cover"] = cover.into();
        parse_manifest(&serde_json::to_vec(&body).unwrap())
            .unwrap()
            .cover
    };
    assert_eq!(with_cover("s1.webp"), Some("s1.webp".to_owned()));
    assert_eq!(with_cover("../../etc/passwd"), None);
    assert_eq!(with_cover("other.webp"), None);
}
