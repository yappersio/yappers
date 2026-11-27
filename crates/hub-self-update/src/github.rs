//! GitHub's latest-release payload: parse it and pick this target's assets.

use semver::Version;
use serde::Deserialize;

use crate::{MAX_BINARY_BYTES, UpdateError};

/// A release ready to download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// The release tag with one leading `v` removed; the version bound by the
    /// signature.
    pub version: String,
    /// The tag exactly as GitHub reports it.
    pub tag: String,
    /// The binary asset name, for example `yappers-server-x86_64-unknown-linux-gnu`.
    pub asset_name: String,
    /// Direct download URL for the binary asset.
    pub asset_url: String,
    /// The detached signature asset name, the binary name plus `.sig`.
    pub signature_name: String,
    /// Direct download URL for the signature asset.
    pub signature_url: String,
}

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
}

/// Parse GitHub's latest-release JSON. `Ok(None)` means the release is not
/// newer than `current_version`, or has no binary for `target`.
pub(crate) fn parse_latest(
    json: &[u8],
    current_version: &str,
    target: &str,
) -> Result<Option<Release>, UpdateError> {
    let latest: LatestRelease = serde_json::from_slice(json)?;
    let version = latest
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&latest.tag_name);
    if !is_newer(current_version, version) {
        return Ok(None);
    }
    let Some((binary, signature)) = select_assets(&latest.assets, target)? else {
        return Ok(None);
    };
    if let Some(size) = binary.size
        && size > MAX_BINARY_BYTES
    {
        return Err(UpdateError::AssetTooLarge {
            name: binary.name.clone(),
            limit: MAX_BINARY_BYTES,
        });
    }
    Ok(Some(Release {
        version: version.to_owned(),
        tag: latest.tag_name,
        asset_name: binary.name.clone(),
        asset_url: binary.browser_download_url.clone(),
        signature_name: signature.name.clone(),
        signature_url: signature.browser_download_url.clone(),
    }))
}

/// The exact binary name for one target triple, with `.exe` on Windows.
fn asset_name(target: &str) -> String {
    let suffix = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    format!("yappers-server-{target}{suffix}")
}

fn select_assets<'a>(
    assets: &'a [Asset],
    target: &str,
) -> Result<Option<(&'a Asset, &'a Asset)>, UpdateError> {
    let name = asset_name(target);
    let Some(binary) = assets.iter().find(|asset| asset.name == name) else {
        return Ok(None);
    };
    let signature_name = format!("{name}.sig");
    let signature = assets
        .iter()
        .find(|asset| asset.name == signature_name)
        .ok_or_else(|| UpdateError::MissingSignature(signature_name))?;
    Ok(Some((binary, signature)))
}

fn is_newer(current: &str, latest: &str) -> bool {
    let current = current.trim().trim_start_matches('v');
    let latest = latest.trim().trim_start_matches('v');
    match (Version::parse(current), Version::parse(latest)) {
        (Ok(current), Ok(latest)) => latest > current,
        // A development build may not be semver; never suppress a real tag.
        _ => latest != current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/github-release.json");

    #[test]
    fn parses_the_github_fixture_and_selects_each_target() {
        for target in [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-apple-darwin",
            "aarch64-apple-darwin",
            "x86_64-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
        ] {
            let release = parse_latest(FIXTURE.as_bytes(), "1.2.2", target)
                .unwrap()
                .unwrap_or_else(|| panic!("fixture has no release for {target}"));
            assert_eq!(release.version, "1.2.3");
            assert_eq!(release.asset_name, asset_name(target));
            assert_eq!(
                release.signature_name,
                format!("{}.sig", asset_name(target))
            );
            assert!(release.asset_url.ends_with(&release.asset_name));
            assert!(release.signature_url.ends_with(&release.signature_name));
        }
    }

    #[test]
    fn same_version_and_unknown_target_are_not_updates() {
        assert!(
            parse_latest(FIXTURE.as_bytes(), "1.2.3", "x86_64-unknown-linux-gnu")
                .unwrap()
                .is_none()
        );
        assert!(
            parse_latest(FIXTURE.as_bytes(), "1.2.2", "riscv64gc-unknown-linux-gnu")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_an_asset_above_the_size_bound() {
        let json = format!(
            r#"{{"tag_name":"v2.0.0","assets":[
                {{"name":"yappers-server-x86_64-unknown-linux-gnu","browser_download_url":"https://example.invalid/bin","size":{}}},
                {{"name":"yappers-server-x86_64-unknown-linux-gnu.sig","browser_download_url":"https://example.invalid/sig","size":88}}
            ]}}"#,
            MAX_BINARY_BYTES + 1
        );
        let error = parse_latest(json.as_bytes(), "1.9.0", "x86_64-unknown-linux-gnu").unwrap_err();
        assert!(matches!(error, UpdateError::AssetTooLarge { .. }));
    }

    #[test]
    fn missing_signature_is_an_error_not_a_release() {
        let json = r#"{"tag_name":"v2.0.0","assets":[
            {"name":"yappers-server-x86_64-unknown-linux-gnu","browser_download_url":"https://example.invalid/bin"}
        ]}"#;
        let error = parse_latest(json.as_bytes(), "1.9.0", "x86_64-unknown-linux-gnu").unwrap_err();
        assert!(matches!(error, UpdateError::MissingSignature(_)));
    }
}
