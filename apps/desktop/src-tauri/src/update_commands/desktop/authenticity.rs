//! Authenticate the signer's freshness metadata before making a package installable.
use minisign_verify::{PublicKey, Signature};

pub(super) fn verify(
    bytes: &[u8],
    signature: &str,
    public_key: &str,
    offered: &str,
    build_time: u64,
) -> Result<(), &'static str> {
    let decode = |value: &str| {
        data_encoding::BASE64
            .decode(value.as_bytes())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or("update_signature")
    };
    let key = PublicKey::decode(&decode(public_key)?).map_err(|_| "update_signature")?;
    let signature = Signature::decode(&decode(signature)?).map_err(|_| "update_signature")?;
    // 0.2.5 verifies both the package and the global signature over the trusted comment.
    key.verify(bytes, &signature, true)
        .map_err(|_| "update_signature")?;
    check_comment(signature.trusted_comment(), offered, build_time)
}

fn check_comment(comment: &str, offered: &str, build_time: u64) -> Result<(), &'static str> {
    let mut timestamp = None;
    for field in comment.split('\t').map(str::trim) {
        if let Some(value) = field.strip_prefix("timestamp:") {
            if timestamp.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit())
            {
                return Err("update_signature");
            }
            timestamp = Some(value.parse::<u64>().map_err(|_| "update_signature")?);
        }
        if let Some(file) = field.strip_prefix("file:") {
            for version in filename_versions(file) {
                if version != offered {
                    return Err("update_signature");
                }
            }
        }
    }
    if timestamp.is_none_or(|timestamp| timestamp <= build_time) {
        return Err("update_signature");
    }
    Ok(())
}

fn filename_versions(file: &str) -> Vec<&str> {
    // Tauri names artifacts Product_1.2.3_arch-setup.exe or Product_1.2.3_arch.app.tar.gz.
    // Also recognize dotted versions in hyphenated names and prerelease/build suffixes.
    let file = file.strip_suffix(".tar.gz").unwrap_or(file);
    let file = [
        ".AppImage",
        ".app",
        ".exe",
        ".msi",
        ".zip",
        ".dmg",
        ".deb",
        ".rpm",
    ]
    .iter()
    .fold(file, |file, suffix| {
        file.strip_suffix(suffix).unwrap_or(file)
    });
    let mut versions = Vec::new();
    let bytes = file.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let mut components = 1;
        while components < 3
            && i + 1 < bytes.len()
            && bytes[i] == b'.'
            && bytes[i + 1].is_ascii_digit()
        {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            components += 1;
        }
        if components != 3 {
            continue;
        }
        if i < bytes.len() && matches!(bytes[i], b'-' | b'+') && !file[i..].starts_with("-setup") {
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'-' | b'+'))
            {
                i += 1;
            }
        }
        versions.push(&file[start..i]);
    }
    versions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_package_must_be_newer_than_running_build_and_comment_cannot_be_rewritten() {
        // Public upstream minisign-verify test vector; no product key material.
        let key = data_encoding::BASE64.encode(b"untrusted comment: test key\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3");
        let signature = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1556193335\tfile:test\ny/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==";
        let encoded = data_encoding::BASE64.encode(signature.as_bytes());
        assert!(verify(b"test", &encoded, &key, "99.0.0", 1556193336).is_err());
        assert!(verify(b"test", &encoded, &key, "99.0.0", 1556193335).is_err());
        assert!(verify(b"test", &encoded, &key, "99.0.0", 1556193334).is_ok());
        let forged =
            data_encoding::BASE64.encode(signature.replace("1556193335", "9999999999").as_bytes());
        assert!(verify(b"test", &forged, &key, "99.0.0", 1556193336).is_err());
        for file in [
            "Yappers_1.2.3_x64-setup.exe",
            "Yappers-1.2.3.app.tar.gz",
            "Yappers-v1.2.3.dmg",
            "Yappers Installer 1.2.3.exe",
            "Yappers1.2.3.pkg",
            "Yappers_1.2.3-beta.1_aarch64.app.tar.gz",
        ] {
            assert!(check_comment(&format!("timestamp:20\tfile:{file}"), "9.0.0", 10).is_err());
        }
        assert!(
            check_comment(
                "timestamp:20\tfile:Yappers_1.2.3_x64-setup.exe",
                "1.2.3",
                10
            )
            .is_ok()
        );
        for comment in ["file:test", "timestamp:bad", "timestamp:20 timestamp:21"] {
            assert!(check_comment(comment, "1.2.3", 10).is_err());
        }
    }

    /// Every app since 0.0.2 reads the signed file name this way, so a release package under a
    /// name this refuses can never reach them. `scripts/release-artifact-check.mjs` has the names.
    #[test]
    fn every_release_package_name_is_accepted_for_its_version() {
        let check = |file: &str| check_comment(&format!("timestamp:20\tfile:{file}"), "0.0.3", 10);
        for file in [
            "Yappers_0.0.3_x64-setup.exe",
            "Yappers.app.tar.gz",
            "Yappers_0.0.3_amd64.AppImage",
            "Yappers_0.0.3_amd64.deb",
            "Yappers_0.0.3_x86_64.rpm",
        ] {
            assert_eq!(check(file), Ok(()), "{file}");
        }
        // The bundler's own rpm name: the release and architecture read as a version suffix.
        assert!(check("Yappers-0.0.3-1.x86_64.rpm").is_err());
    }
}
