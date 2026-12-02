//! Whether a bot's MCP server is on, the hash of its bearer token, and the access settings the
//! operator chose (docs/design/bot-mcp.md 2.2, 5.7). One sealed document, [`DOCUMENT`], beside
//! the consent record in the account folder (local format v1; an unreadable one starts off,
//! which is the safe side).
//!
//! - **The token** is 256 random bits, `ymcp_<base64url>`, shown once by
//!   `yappers-server bot mcp enable` or `bot mcp token rotate`. Only its SHA-256 is kept, and a
//!   presented token is compared in constant time. A rotation keeps the old token valid for
//!   [`ROTATE_GRACE_MS`] so a client can be updated without downtime; `disable` ends both at once.
//! - **The defaults** are the owner's decisions of 2026-11-29: a 7-day history window, public
//!   channels only, owner approval before any destructive tool.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

pub const DOCUMENT: &str = "mcp-access.json";
const VERSION: u32 = 1;
/// How long a rotated-out token still works.
pub const ROTATE_GRACE_MS: u64 = 10 * 60 * 1000;
pub const TOKEN_PREFIX: &str = "ymcp_";
pub const DEFAULT_HISTORY_DAYS: u32 = 7;

/// What the AI may see and do beyond the bot's own Space permissions and each Space's consent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Read tools return nothing older than this many days; `None` is unbounded (the operator
    /// sets it explicitly).
    pub history_days: Option<u32>,
    /// Every channel the bot can read, not only those whose `@everyone` may view them.
    pub all_channels: bool,
    /// Private channels granted one by one (channel ids).
    pub extra_channels: Vec<String>,
    /// Every destructive tool waits for the owner's or the operator's approval.
    pub approval_destructive: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            history_days: Some(DEFAULT_HISTORY_DAYS),
            all_channels: false,
            extra_channels: Vec::new(),
            approval_destructive: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Document {
    v: u32,
    #[serde(default)]
    enabled: bool,
    /// SHA-256 of the current token, lowercase hex; empty while off.
    #[serde(default)]
    token_sha256: String,
    #[serde(default)]
    token_created_at_ms: u64,
    /// The rotated-out token's hash and when it stops working.
    #[serde(default)]
    previous: Option<(String, u64)>,
    #[serde(default)]
    settings: Settings,
}

/// The sealed access record of one bot.
pub struct Access {
    dir: PathBuf,
    state: Mutex<Document>,
}

/// What `bot mcp status` shows: never the token or its hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub token_created_at_ms: u64,
    pub settings: Settings,
}

fn hash(token: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(token.as_bytes()))
}

/// Whether two hashes are equal, in time independent of where they differ.
fn same(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// `bytes` random bytes from the system.
pub fn random(bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut out = vec![0_u8; bytes];
    hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut out)
        .map_err(|_| std::io::Error::other("no system randomness"))?;
    Ok(out)
}

fn new_token() -> std::io::Result<String> {
    Ok(format!(
        "{TOKEN_PREFIX}{}",
        data_encoding::BASE64URL_NOPAD.encode(&random(32)?)
    ))
}

impl Access {
    #[must_use]
    pub fn open(dir: &Path) -> Self {
        let state = hub_store::data_key::read_document(dir, DOCUMENT)
            .and_then(|bytes| serde_json::from_slice::<Document>(&bytes).ok())
            .filter(|document| document.v == VERSION)
            .unwrap_or(Document {
                v: VERSION,
                ..Document::default()
            });
        Self {
            dir: dir.to_path_buf(),
            state: Mutex::new(state),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Document> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies `change` and seals the document; a failed seal keeps it as it was.
    fn change<T>(&self, change: impl FnOnce(&mut Document) -> T) -> std::io::Result<T> {
        let mut state = self.state();
        let mut next = state.clone();
        let out = change(&mut next);
        let bytes = serde_json::to_vec(&next).map_err(std::io::Error::other)?;
        hub_store::data_key::write_document(&self.dir, DOCUMENT, &bytes)?;
        *state = next;
        Ok(out)
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.state().enabled
    }

    #[must_use]
    pub fn settings(&self) -> Settings {
        self.state().settings.clone()
    }

    #[must_use]
    pub fn status(&self) -> Status {
        let state = self.state();
        Status {
            enabled: state.enabled,
            token_created_at_ms: state.token_created_at_ms,
            settings: state.settings.clone(),
        }
    }

    /// Turns MCP on with a new token, answered once. Refused while it is on (rotate instead).
    pub fn enable(&self, now_ms: u64) -> Result<String, String> {
        let token = new_token().map_err(|e| e.to_string())?;
        let hashed = hash(&token);
        self.change(|document| {
            if document.enabled {
                return Err(
                    "MCP is already on for this bot; use `bot mcp token rotate` for a new token"
                        .to_owned(),
                );
            }
            document.enabled = true;
            document.token_sha256 = hashed;
            document.token_created_at_ms = now_ms;
            document.previous = None;
            Ok(())
        })
        .map_err(|e| e.to_string())??;
        Ok(token)
    }

    /// Turns MCP off: both tokens stop working at once. Answers whether it was on.
    pub fn disable(&self) -> std::io::Result<bool> {
        self.change(|document| {
            let was = document.enabled;
            document.enabled = false;
            document.token_sha256.clear();
            document.previous = None;
            was
        })
    }

    /// A new token; the old one keeps working for [`ROTATE_GRACE_MS`].
    pub fn rotate(&self, now_ms: u64) -> Result<String, String> {
        let token = new_token().map_err(|e| e.to_string())?;
        let hashed = hash(&token);
        self.change(|document| {
            if !document.enabled {
                return Err("MCP is off for this bot; `bot mcp enable` it first".to_owned());
            }
            let old = std::mem::replace(&mut document.token_sha256, hashed);
            document.previous = Some((old, now_ms + ROTATE_GRACE_MS));
            document.token_created_at_ms = now_ms;
            Ok(())
        })
        .map_err(|e| e.to_string())??;
        Ok(token)
    }

    /// Whether `token` opens this bot's MCP server now.
    #[must_use]
    pub fn verify(&self, token: &str, now_ms: u64) -> bool {
        let state = self.state();
        if !state.enabled || state.token_sha256.is_empty() || !token.starts_with(TOKEN_PREFIX) {
            return false;
        }
        let presented = hash(token);
        let current = same(&presented, &state.token_sha256);
        let previous = state
            .previous
            .as_ref()
            .is_some_and(|(old, until)| now_ms < *until && same(&presented, old));
        current | previous
    }

    /// Replaces the settings.
    pub fn set_settings(&self, settings: Settings) -> std::io::Result<()> {
        self.change(|document| document.settings = settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_shown_once_kept_hashed_and_rotates_with_grace() {
        let dir = tempfile::tempdir().unwrap();
        let access = Access::open(dir.path());
        assert!(!access.enabled());
        assert!(!access.verify("ymcp_x", 0));
        let token = access.enable(1).unwrap();
        assert!(token.starts_with(TOKEN_PREFIX));
        assert!(access.enable(2).is_err(), "enable twice is refused");
        assert!(access.verify(&token, 2));
        assert!(!access.verify("ymcp_wrong", 2));
        assert!(!access.verify(&token[..token.len() - 1], 2));
        // Sealed: neither the token nor its hash is readable on disk.
        let raw = std::fs::read(dir.path().join(DOCUMENT)).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"ymcp_"));
        assert!(!raw.windows(7).any(|w| w == b"enabled"));
        let reopened = Access::open(dir.path());
        assert!(reopened.verify(&token, 3));
        assert_eq!(reopened.settings(), Settings::default());
        assert_eq!(reopened.settings().history_days, Some(7));
        assert!(reopened.settings().approval_destructive);
        assert!(!reopened.settings().all_channels);
        let next = reopened.rotate(10).unwrap();
        assert!(reopened.verify(&next, 11));
        assert!(
            reopened.verify(&token, 11),
            "the old token works for a grace period"
        );
        assert!(!reopened.verify(&token, 10 + ROTATE_GRACE_MS));
        assert!(reopened.disable().unwrap());
        assert!(!reopened.verify(&next, 12));
        assert!(!reopened.verify(&token, 12));
        assert!(reopened.rotate(13).is_err());
    }
}
