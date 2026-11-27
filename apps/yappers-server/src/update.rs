//! `yappers-server update [--check]` and `yappers-server update rollback`: signed self-update
//! from the GitHub releases (`hub_self_update`).
//!
//! - `--check` only reports the newest release for this target.
//! - `update` downloads `yappers-server-<target>` and its `.sig`, verifies the signature with
//!   the public key compiled into this binary, and swaps the binary atomically; the previous
//!   one stays as `<binary>.previous`. A running server keeps running the old code until it is
//!   restarted (`systemctl restart yappers-server`).
//! - `rollback` puts `<binary>.previous` back.
//!
//! Nothing updates on its own: the optional systemd timer in `deploy/server/` runs `update`.
//! `YAPPERS_SERVER_RELEASES_URL` points the check at another release API (a mirror); the
//! signature is still checked against the compiled-in key.
use hub_self_update::UpdateConfig;

/// The running version, as `version` prints it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_URL_ENV: &str = "YAPPERS_SERVER_RELEASES_URL";

/// The update configuration for this binary, with the release API override from the environment.
pub fn config() -> UpdateConfig {
    let mut config = UpdateConfig::default();
    if let Some(url) = std::env::var(RELEASES_URL_ENV)
        .ok()
        .filter(|url| !url.is_empty())
    {
        config.releases_url = url;
    }
    config
}

pub async fn run(check_only: bool, config: &UpdateConfig) -> Result<String, String> {
    let release = hub_self_update::check(VERSION, config)
        .await
        .map_err(|e| format!("update check failed: {e}"))?;
    let Some(release) = release else {
        return Ok(format!(
            "yappers-server {VERSION} is the newest release for {}.",
            config.target
        ));
    };
    if check_only {
        return Ok(format!(
            "yappers-server {} is available (running {VERSION}); run `yappers-server update` to install it.",
            release.version
        ));
    }
    let verified = hub_self_update::download_and_verify(&release, config)
        .await
        .map_err(|e| format!("update refused: {e}"))?;
    let version = verified.version().to_owned();
    hub_self_update::install(verified).map_err(|e| format!("update install failed: {e}"))?;
    Ok(format!(
        "Installed yappers-server {version} at {}; the previous binary is kept for `yappers-server update rollback`. Restart the server to run it.",
        config.binary_path.display()
    ))
}

pub fn rollback(config: &UpdateConfig) -> Result<String, String> {
    hub_self_update::rollback(config).map_err(|e| format!("rollback failed: {e}"))?;
    Ok(format!(
        "Restored the previous yappers-server at {}. Restart the server to run it.",
        config.binary_path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A fake release API on loopback: the latest-release JSON and the assets it names.
    async fn fake_release(tag: &str, target: &str) -> String {
        serve_release(tag, target, b"BIN!".to_vec(), "c2ln".to_owned()).await
    }

    async fn serve_release(tag: &str, target: &str, binary: Vec<u8>, signature: String) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let name = format!(
            "yappers-server-{target}{}",
            if target.contains("windows") {
                ".exe"
            } else {
                ""
            }
        );
        let release = serde_json::json!({"tag_name": tag, "assets": [
            {"name": name, "browser_download_url": format!("{base}/bin"), "size": binary.len()},
            {"name": format!("{name}.sig"), "browser_download_url": format!("{base}/sig"), "size": 88},
        ]})
        .to_string();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let release = release.clone();
                let binary = binary.clone();
                let signature = signature.clone();
                tokio::spawn(async move {
                    let mut request = vec![0_u8; 4096];
                    let read = stream.read(&mut request).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..read]).into_owned();
                    let body = if request.starts_with("GET /latest") {
                        release.into_bytes()
                    } else if request.starts_with("GET /bin") {
                        binary
                    } else {
                        signature.into_bytes()
                    };
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        format!("{base}/latest")
    }

    fn config_for(url: String, binary: std::path::PathBuf) -> UpdateConfig {
        UpdateConfig {
            releases_url: url,
            target: hub_self_update::TARGET_TRIPLE.to_owned(),
            binary_path: binary,
            public_key: hub_self_update::UPDATE_PUBLIC_KEY.to_owned(),
        }
    }

    /// A release signed with a key this test makes (never the release key), and its config.
    async fn signed_release(version: &str, binary: &[u8], dir: &std::path::Path) -> UpdateConfig {
        use ed25519_dalek::Signer;
        use sha2::Digest;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let target = hub_self_update::TARGET_TRIPLE;
        let digest: [u8; 32] = sha2::Sha256::digest(binary).into();
        let message = hub_self_update::signed_message(version, target, &digest);
        let signature = data_encoding::BASE64.encode(&key.sign(&message).to_bytes());
        let url = serve_release(&format!("v{version}"), target, binary.to_vec(), signature).await;
        let mut config = config_for(url, dir.join("yappers-server"));
        config.public_key = data_encoding::BASE64.encode(key.verifying_key().as_bytes());
        config
    }

    #[tokio::test]
    async fn a_signed_release_installs_atomically_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("yappers-server");
        std::fs::write(&binary, b"old binary").unwrap();
        let config = signed_release("99.1.0", b"new binary", dir.path()).await;
        let text = run(false, &config).await.unwrap();
        assert!(text.contains("Installed yappers-server 99.1.0"), "{text}");
        assert_eq!(std::fs::read(&binary).unwrap(), b"new binary");
        assert_eq!(
            std::fs::read(dir.path().join("yappers-server.previous")).unwrap(),
            b"old binary"
        );
        rollback(&config).unwrap();
        assert_eq!(std::fs::read(&binary).unwrap(), b"old binary");
    }

    #[tokio::test]
    async fn a_release_signed_by_another_key_or_for_other_bytes_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("yappers-server");
        std::fs::write(&binary, b"old binary").unwrap();
        let mut config = signed_release("99.1.0", b"new binary", dir.path()).await;
        let other = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
        config.public_key = data_encoding::BASE64.encode(other.verifying_key().as_bytes());
        assert!(
            run(false, &config)
                .await
                .unwrap_err()
                .starts_with("update refused")
        );
        assert_eq!(std::fs::read(&binary).unwrap(), b"old binary");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn check_reports_a_newer_release_and_nothing_for_the_same_version() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("yappers-server");
        std::fs::write(&binary, b"old").unwrap();
        let newer = fake_release("v99.0.0", hub_self_update::TARGET_TRIPLE).await;
        let text = run(true, &config_for(newer, binary.clone())).await.unwrap();
        assert!(text.contains("99.0.0 is available"), "{text}");
        let same = fake_release(&format!("v{VERSION}"), hub_self_update::TARGET_TRIPLE).await;
        let text = run(true, &config_for(same, binary.clone())).await.unwrap();
        assert!(text.contains("is the newest release"), "{text}");
        // A release with no binary for this target is nothing to install.
        let other = fake_release("v99.0.0", "riscv64gc-unknown-none-elf").await;
        let text = run(true, &config_for(other, binary.clone())).await.unwrap();
        assert!(text.contains("is the newest release"), "{text}");
        assert_eq!(std::fs::read(&binary).unwrap(), b"old");
    }

    #[tokio::test]
    async fn an_update_with_an_unverifiable_signature_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("yappers-server");
        std::fs::write(&binary, b"old").unwrap();
        let url = fake_release("v99.0.0", hub_self_update::TARGET_TRIPLE).await;
        let error = run(false, &config_for(url, binary.clone()))
            .await
            .unwrap_err();
        // This build carries the key placeholder (or a real key the fake signature fails).
        assert!(error.starts_with("update refused"), "{error}");
        assert_eq!(std::fs::read(&binary).unwrap(), b"old");
        let staged = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(staged, 1, "no staged download is left behind");
    }

    #[test]
    fn rollback_restores_the_previous_binary_and_needs_one() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("yappers-server");
        std::fs::write(&binary, b"new").unwrap();
        let config = config_for("http://127.0.0.1:9/latest".into(), binary.clone());
        assert!(rollback(&config).is_err());
        std::fs::write(dir.path().join("yappers-server.previous"), b"old").unwrap();
        rollback(&config).unwrap();
        assert_eq!(std::fs::read(&binary).unwrap(), b"old");
    }

    #[test]
    fn the_default_config_carries_the_release_key_and_url() {
        let config = UpdateConfig::default();
        assert_eq!(config.public_key, hub_self_update::UPDATE_PUBLIC_KEY);
        assert!(!config.public_key.contains('{'));
        assert!(!config.releases_url.contains('{'));
        assert!(config.releases_url.starts_with("https://"));
    }
}
