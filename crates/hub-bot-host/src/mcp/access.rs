//! Whether a bot's MCP server is on, the hash of its bearer token, and the access settings the
//! operator chose (docs/design/bot-mcp.md 2.2, 5.7). One sealed document, [`DOCUMENT`], beside
//! the consent record in the account folder (local format v1; an unreadable one starts off,
//! which is the safe side).
//!
//! - **The token** is 256 random bits, `ymcp_<base64url>`, shown once by
//!   `yappers-server bot mcp enable` or `bot mcp token rotate`. Only its SHA-256 is kept, and a
//!   presented token is compared in constant time. Only hosted rotations have a grace period.
//! - **The defaults** are the owner's decisions of 2026-11-29: a 7-day history window, public
//!   channels only, owner approval before any destructive tool. The bot's DMs, files from this
//!   machine and the owner's own DMs stay off until switched on one by one (2026-12-13); a
//!   desktop local bot starts with Space access off too ([`Settings::local`]).
use super::scope::{Perm, Private, Scope, Target};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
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
    /// What each permission is granted for ([`super::scope`]): one resolver decides every call.
    #[serde(default = "Grants::server")]
    pub grants: Grants,
    /// In a Space, a whitelisted person's message wakes the agent only when it @mentions the
    /// bot (the owner's always do; a DM always does).
    #[serde(default = "on")]
    pub wake_mentions_only: bool,
    /// The folders `send_file` may take a file from by path (absolute, as the owner picked
    /// them); none: only bytes the agent sends.
    #[serde(default)]
    pub file_folders: Vec<String>,
    /// The account (lowercase hex) that granted `owner_read` and `owner_reply`; empty: none.
    /// With another account open in the app, both grant nothing.
    #[serde(default)]
    pub owner_account: String,
    /// Each reply for the owner waits for their approval in the app ("ask me first").
    #[serde(default = "on")]
    pub owner_reply_ask_first: bool,
    /// Each Yapp the agent creates waits for the owner's approval.
    #[serde(default = "on")]
    pub create_yapp_ask_first: bool,
}

fn on() -> bool {
    true
}

/// Personal grants are stored under an account-specific document name, apart from the bot's
/// settings. Bot-wide history and destination permissions never authorize personal data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnerPolicy {
    pub read: Scope,
    pub reply: Scope,
    #[serde(deserialize_with = "required_history_days")]
    pub history_days: Option<u32>,
    pub reply_ask_first: bool,
    pub my_yapps: bool,
}

fn required_history_days<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u32>, D::Error> {
    Option::deserialize(deserializer)
}

impl Default for OwnerPolicy {
    fn default() -> Self {
        Self {
            read: Scope::default(),
            reply: Scope::default(),
            history_days: Some(DEFAULT_HISTORY_DAYS),
            reply_ask_first: true,
            my_yapps: false,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct OwnerGrant {
    v: u32,
    credential: Credential,
    policy: OwnerPolicy,
}

/// The identity of a bearer token after authentication. Never returned to an IPC caller.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Credential(String);

impl std::fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Credential(..)")
    }
}

fn owner_document(account: &str) -> Option<String> {
    (account.len() == 64
        && account
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then(|| format!("mcp-owner-grant-{}.json", hash(account)))
}

/// Remove only the live grant for this account. No bot vault has to be opened.
pub fn remove_owner_grant(dir: &Path, account: &str) -> std::io::Result<()> {
    let name =
        owner_document(account).ok_or_else(|| std::io::Error::other("invalid owner account"))?;
    match std::fs::remove_file(dir.join(name)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// One scope per permission.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    #[serde(default)]
    pub read: Scope,
    #[serde(default)]
    pub wake: Scope,
    #[serde(default)]
    pub send: Scope,
    #[serde(default)]
    pub send_file: Scope,
    #[serde(default)]
    pub yapps: Scope,
    #[serde(default)]
    pub create_yapp: Scope,
    #[serde(default)]
    pub owner_read: Scope,
    #[serde(default)]
    pub owner_reply: Scope,
}

impl Grants {
    #[must_use]
    pub fn get(&self, perm: Perm) -> &Scope {
        match perm {
            Perm::Read => &self.read,
            Perm::Wake => &self.wake,
            Perm::Send => &self.send,
            Perm::SendFile => &self.send_file,
            Perm::Yapps => &self.yapps,
            Perm::CreateYapp => &self.create_yapp,
            Perm::OwnerRead => &self.owner_read,
            Perm::OwnerReply => &self.owner_reply,
        }
    }

    pub fn get_mut(&mut self, perm: Perm) -> &mut Scope {
        match perm {
            Perm::Read => &mut self.read,
            Perm::Wake => &mut self.wake,
            Perm::Send => &mut self.send,
            Perm::SendFile => &mut self.send_file,
            Perm::Yapps => &mut self.yapps,
            Perm::CreateYapp => &mut self.create_yapp,
            Perm::OwnerRead => &mut self.owner_read,
            Perm::OwnerReply => &mut self.owner_reply,
        }
    }

    /// A server bot's: its consented Spaces to read and act in (the consent card is the
    /// switch there), woken by its owners only; no DMs, files, Yapps or owner DMs.
    #[must_use]
    pub fn server() -> Self {
        let spaces = || Scope::of(vec![Target::AllSpaces]);
        Self {
            read: spaces(),
            send: spaces(),
            wake: Scope::of(vec![Target::Owner]),
            ..Self::default()
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            history_days: Some(DEFAULT_HISTORY_DAYS),
            all_channels: false,
            extra_channels: Vec::new(),
            approval_destructive: true,
            grants: Grants::server(),
            wake_mentions_only: true,
            file_folders: Vec::new(),
            owner_account: String::new(),
            owner_reply_ask_first: true,
            create_yapp_ask_first: true,
        }
    }
}

impl Settings {
    /// A desktop local bot's first settings: every permission off except being woken by its
    /// owner ("owner only").
    #[must_use]
    pub fn local() -> Self {
        Self {
            grants: Grants {
                wake: Scope::of(vec![Target::Owner]),
                ..Grants::default()
            },
            ..Self::default()
        }
    }

    /// The private-channel grants the scopes' Space targets honour.
    #[must_use]
    pub fn private(&self) -> Private<'_> {
        Private {
            all_channels: self.all_channels,
            extra_channels: &self.extra_channels,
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
    readable: AtomicBool,
    /// Stop closes admission without waiting on a settings write or a disk read.
    blocked: AtomicBool,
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
    fn read<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> std::io::Result<Option<T>> {
        let path = dir.join(name);
        match path.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
            Ok(meta) if !meta.is_file() => return Err(std::io::Error::other("invalid MCP record")),
            Ok(_) => {}
        }
        let bytes = hub_store::data_key::read_document(dir, name)
            .ok_or_else(|| std::io::Error::other("MCP record could not be read"))?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(std::io::Error::other)
    }

    fn read_access(dir: &Path) -> std::io::Result<Document> {
        let doc = Self::read::<Document>(dir, DOCUMENT)?.unwrap_or(Document {
            v: VERSION,
            ..Document::default()
        });
        if doc.v != VERSION || (doc.enabled && doc.token_sha256.is_empty()) {
            return Err(std::io::Error::other("invalid MCP access record"));
        }
        Ok(doc)
    }

    #[must_use]
    pub fn open(dir: &Path) -> Self {
        let saved = Self::read_access(dir);
        let readable = saved.is_ok();
        Self {
            dir: dir.to_path_buf(),
            state: Mutex::new(saved.unwrap_or(Document {
                v: VERSION,
                ..Document::default()
            })),
            readable: AtomicBool::new(readable),
            blocked: AtomicBool::new(false),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Document> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies `change` and seals the document; a failed seal keeps it as it was.
    fn change<T>(&self, change: impl FnOnce(&mut Document) -> T) -> std::io::Result<T> {
        self.check_readable()?;
        let mut state = self.state();
        let mut next = state.clone();
        let out = change(&mut next);
        self.write(&next)?;
        *state = next;
        Ok(out)
    }

    fn check_readable(&self) -> std::io::Result<()> {
        if self.readable.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(std::io::Error::other(
                "the existing MCP access record could not be read",
            ))
        }
    }

    /// A failed startup read never authorizes an edit based on defaults. A
    /// subsequent explicit read or Stop can retry the original document.
    fn retry_read(&self) -> std::io::Result<()> {
        if self.check_readable().is_err() {
            let mut state = self.state();
            if self.check_readable().is_err() {
                *state = Self::read_access(&self.dir)?;
                self.readable.store(true, Ordering::Release);
            }
        }
        Ok(())
    }

    fn write(&self, next: &Document) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(next).map_err(std::io::Error::other)?;
        hub_store::data_key::write_document(&self.dir, DOCUMENT, &bytes)
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        !self.blocked.load(Ordering::Acquire) && self.state().enabled
    }

    /// Startup only retires a marker for a successfully read, durably off bot.
    pub fn recorded_enabled(&self) -> std::io::Result<bool> {
        self.retry_read()?;
        Ok(self.state().enabled)
    }

    #[must_use]
    pub fn settings(&self) -> Settings {
        self.state().settings.clone()
    }

    #[must_use]
    pub fn status(&self) -> Status {
        let state = self.state();
        Status {
            enabled: state.enabled && !self.blocked.load(Ordering::Acquire),
            token_created_at_ms: state.token_created_at_ms,
            settings: state.settings.clone(),
        }
    }

    /// Turns MCP on with a new token, answered once. Refused while it is on (rotate instead).
    pub fn enable(&self, now_ms: u64) -> Result<String, String> {
        let token = new_token().map_err(|e| e.to_string())?;
        let hashed = hash(&token);
        self.change(|document| {
            if document.enabled && !self.blocked.load(Ordering::Acquire) {
                return Err(
                    "MCP is already on for this bot; use `bot mcp token rotate` for a new token"
                        .to_owned(),
                );
            }
            document.enabled = true;
            document.token_sha256 = hashed;
            document.token_created_at_ms =
                now_ms.max(document.token_created_at_ms.saturating_add(1));
            document.previous = None;
            Ok(())
        })
        .map_err(|e| e.to_string())??;
        self.blocked.store(false, Ordering::Release);
        Ok(token)
    }

    /// Turns MCP off: both tokens stop working at once. Answers whether it was on.
    pub fn disable(&self) -> std::io::Result<bool> {
        let was = self.enabled();
        self.block();
        self.persist_off()?;
        Ok(was)
    }

    /// Revokes runtime access even when storage is unavailable.
    pub(crate) fn block(&self) {
        self.blocked.store(true, Ordering::Release);
    }

    pub(crate) fn persist_off(&self) -> std::io::Result<()> {
        self.retry_read()?;
        let mut state = self.state();
        if !self.blocked.load(Ordering::Acquire) {
            return Err(std::io::Error::other("MCP was enabled again"));
        }
        // Keep the original enabled state until the seal succeeds. A retry
        // still has work to do even if the marker was already removed.
        if state.enabled || !state.token_sha256.is_empty() || state.previous.is_some() {
            let mut next = state.clone();
            next.enabled = false;
            next.token_sha256.clear();
            next.previous = None;
            self.write(&next)?;
            *state = next;
        }
        Ok(())
    }

    /// A new token; the old one keeps working for [`ROTATE_GRACE_MS`].
    pub fn rotate(&self, now_ms: u64) -> Result<String, String> {
        self.rotate_with_grace(now_ms, true)
    }

    pub(crate) fn rotate_with_grace(&self, now_ms: u64, grace: bool) -> Result<String, String> {
        let token = new_token().map_err(|e| e.to_string())?;
        let hashed = hash(&token);
        self.change(|document| {
            if !document.enabled || self.blocked.load(Ordering::Acquire) {
                return Err("MCP is off for this bot; `bot mcp enable` it first".to_owned());
            }
            let old = std::mem::replace(&mut document.token_sha256, hashed);
            document.previous = grace.then_some((old, now_ms.saturating_add(ROTATE_GRACE_MS)));
            document.token_created_at_ms =
                now_ms.max(document.token_created_at_ms.saturating_add(1));
            Ok(())
        })
        .map_err(|e| e.to_string())??;
        Ok(token)
    }

    /// Whether `token` opens this bot's MCP server now.
    #[must_use]
    pub fn verify(&self, token: &str, now_ms: u64) -> bool {
        self.authenticate(token, now_ms).is_some()
    }

    #[must_use]
    pub fn authenticate(&self, token: &str, now_ms: u64) -> Option<Credential> {
        if self.blocked.load(Ordering::Acquire) {
            return None;
        }
        let state = self.state();
        if !state.enabled || state.token_sha256.is_empty() || !token.starts_with(TOKEN_PREFIX) {
            return None;
        }
        let presented = hash(token);
        let current = same(&presented, &state.token_sha256);
        let previous = state
            .previous
            .as_ref()
            .is_some_and(|(old, until)| now_ms < *until && same(&presented, old));
        ((current | previous) && !self.blocked.load(Ordering::Acquire))
            .then_some(Credential(presented))
    }

    pub(crate) fn is_current(&self, credential: &Credential) -> bool {
        let state = self.state();
        state.enabled
            && !self.blocked.load(Ordering::Acquire)
            && same(&state.token_sha256, &credential.0)
    }

    #[must_use]
    pub fn owner_policy(&self, account: &str, credential: &Credential) -> Option<OwnerPolicy> {
        let state = self.state();
        if !state.enabled
            || self.blocked.load(Ordering::Acquire)
            || !same(&state.token_sha256, &credential.0)
        {
            return None;
        }
        self.bound_policy(account, &state.token_sha256)
            .ok()
            .flatten()
    }

    fn read_grant(&self, name: &str) -> std::io::Result<Option<OwnerGrant>> {
        let grant = Self::read::<OwnerGrant>(&self.dir, name)?;
        if grant
            .as_ref()
            .is_some_and(|grant| grant.v != VERSION || grant.credential.0.len() != 64)
        {
            return Err(std::io::Error::other("invalid owner grant"));
        }
        Ok(grant)
    }

    fn bound_policy(&self, account: &str, hash: &str) -> std::io::Result<Option<OwnerPolicy>> {
        let name = owner_document(account)
            .ok_or_else(|| std::io::Error::other("invalid owner account"))?;
        // Account removal can revoke this file without opening the bot. Never
        // authorize from a cached policy after deletion or a failed read.
        Ok(self
            .read_grant(&name)?
            .filter(|grant| same(&grant.credential.0, hash))
            .map(|grant| grant.policy))
    }

    /// Only a damaged personal record yields None. Missing or superseded consent
    /// starts with no permissions. A bot-wide access error still fails the read.
    pub fn local_status(
        &self,
        owner: Option<&str>,
    ) -> std::io::Result<(Status, Option<OwnerPolicy>)> {
        self.retry_read()?;
        let state = self.state();
        let enabled = state.enabled && !self.blocked.load(Ordering::Acquire);
        let policy = match owner.filter(|_| enabled) {
            Some(account) => self
                .bound_policy(account, &state.token_sha256)
                .map(Option::unwrap_or_default)
                .ok(),
            None => Some(OwnerPolicy::default()),
        };
        let mut settings = state.settings.clone();
        settings.owner_account.clear();
        settings.owner_reply_ask_first = true;
        settings.grants.owner_read = Scope::default();
        settings.grants.owner_reply = Scope::default();
        Ok((
            Status {
                enabled,
                token_created_at_ms: state.token_created_at_ms,
                settings,
            },
            policy,
        ))
    }

    /// Explicit consent for the key shown by the settings page.
    pub fn set_owner_policy(
        &self,
        account: &str,
        token_created_at_ms: u64,
        policy: OwnerPolicy,
    ) -> std::io::Result<()> {
        self.save_policy(account, token_created_at_ms, policy, false)
    }

    /// Only a fresh consent flow can set aside a still-unreadable document.
    pub fn replace_unreadable_owner_policy(
        &self,
        account: &str,
        token_created_at_ms: u64,
        policy: OwnerPolicy,
    ) -> std::io::Result<()> {
        self.save_policy(account, token_created_at_ms, policy, true)
    }

    fn save_policy(
        &self,
        account: &str,
        token_created_at_ms: u64,
        policy: OwnerPolicy,
        replace_unreadable: bool,
    ) -> std::io::Result<()> {
        let name = owner_document(account)
            .ok_or_else(|| std::io::Error::other("invalid owner account"))?;
        let state = self.state();
        if !state.enabled
            || self.blocked.load(Ordering::Acquire)
            || state.token_created_at_ms != token_created_at_ms
        {
            return Err(std::io::Error::other("the agent key changed"));
        }
        let grant = OwnerGrant {
            v: VERSION,
            credential: Credential(state.token_sha256.clone()),
            policy,
        };
        let bytes = serde_json::to_vec(&grant).map_err(std::io::Error::other)?;
        match (self.read_grant(&name), replace_unreadable) {
            (Ok(_), false) => {}
            (Err(error), false) => return Err(error),
            (Ok(_), true) => return Err(std::io::Error::other("reload the personal permissions")),
            (Err(_), true) => {
                let path = self.dir.join(&name);
                if !path.symlink_metadata()?.is_file() {
                    return Err(std::io::Error::other("invalid personal grant file"));
                }
                // The sealed writer replaces via atomic rename. Preserve the old
                // file under a unique, non-live name before attempting the write.
                let suffix = data_encoding::HEXLOWER.encode(&random(16)?);
                std::fs::hard_link(&path, self.dir.join(format!("{name}.unreadable-{suffix}")))?;
            }
        }
        hub_store::data_key::write_document(&self.dir, &name, &bytes)
    }

    /// Replaces the settings.
    pub fn set_settings(&self, settings: Settings) -> std::io::Result<()> {
        self.change(|document| document.settings = settings)
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> std::io::Result<()> {
        self.change(|document| change(&mut document.settings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fxc_existing_access_reopens_and_personal_consent_is_sealed_separately() {
        let dir = tempfile::tempdir().unwrap();
        let access = Access::open(dir.path());
        let token = access.enable(1).unwrap();
        let owner = "ab".repeat(32);
        let mut legacy = Settings::local();
        legacy.history_days = None;
        legacy.owner_account = owner.clone();
        legacy.grants.owner_read = Scope::of(vec![Target::AllDms]);
        legacy.owner_reply_ask_first = false;
        access.set_settings(legacy.clone()).unwrap();
        let old = std::fs::read(dir.path().join(DOCUMENT)).unwrap();
        let reopened = Access::open(dir.path());
        let key = reopened.authenticate(&token, 2).unwrap();
        assert_eq!(reopened.settings(), legacy);
        assert!(reopened.owner_policy(&owner, &key).is_none());

        let policy = OwnerPolicy {
            my_yapps: true,
            read: Scope::of(vec![Target::AllDms]),
            ..OwnerPolicy::default()
        };
        reopened
            .set_owner_policy(&owner, 1, policy.clone())
            .unwrap();
        assert_eq!(std::fs::read(dir.path().join(DOCUMENT)).unwrap(), old);
        for _ in 0..2 {
            let reopened = Access::open(dir.path());
            assert_eq!(reopened.owner_policy(&owner, &key), Some(policy.clone()));
        }

        let name = owner_document(&owner).unwrap();
        hub_store::data_key::write_document(dir.path(), &name, b"malformed TEST record").unwrap();
        let damaged = std::fs::read(dir.path().join(&name)).unwrap();
        let reopened = Access::open(dir.path());
        assert!(reopened.verify(&token, 2));
        assert!(reopened.owner_policy(&owner, &key).is_none());
        assert!(reopened.set_owner_policy(&owner, 1, policy).is_err());
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), damaged);
    }

    #[test]
    fn fxc2_grant_filename_does_not_disclose_the_account_id() {
        let account = "ab".repeat(32);
        let name = owner_document(&account).unwrap();
        assert!(!name.contains(&account));
        assert_ne!(Some(name), owner_document(&"cd".repeat(32)));
    }

    #[test]
    fn fxc_unreadable_grant_never_yields_an_editable_default() {
        let dir = tempfile::tempdir().unwrap();
        let access = Access::open(dir.path());
        let token = access.enable(1).unwrap();
        let owner = "ab".repeat(32);
        let key = access.authenticate(&token, 2).unwrap();
        let mut policy = OwnerPolicy {
            read: Scope::of(vec![Target::AllDms]),
            history_days: Some(30),
            reply_ask_first: false,
            ..OwnerPolicy::default()
        };
        policy.read.exclude.push(Target::Dm {
            account: "cd".repeat(32),
        });
        access.set_owner_policy(&owner, 1, policy.clone()).unwrap();
        let path = dir.path().join(owner_document(&owner).unwrap());
        let saved = dir.path().join("saved");
        std::fs::rename(&path, &saved).unwrap();
        std::fs::create_dir(&path).unwrap();
        let access = Access::open(dir.path());
        assert_eq!(access.owner_policy(&owner, &key), None);
        let failed_read = access.local_status(Some(&owner));
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(saved, &path).unwrap();
        assert_eq!(
            access.owner_policy(&owner, &key),
            Some(policy.clone()),
            "read again after failure"
        );
        assert_eq!(failed_read.unwrap().1, None);
        // A delayed recovery click must not overwrite a now-readable policy.
        assert!(
            access
                .replace_unreadable_owner_policy(&owner, 1, OwnerPolicy::default())
                .is_err()
        );
        let mut draft = access.local_status(Some(&owner)).unwrap().1.unwrap();
        draft.my_yapps = true;
        access.set_owner_policy(&owner, 1, draft).unwrap();
        policy.my_yapps = true;
        for _ in 0..2 {
            assert_eq!(
                Access::open(dir.path()).owner_policy(&owner, &key),
                Some(policy.clone())
            );
        }
    }

    #[test]
    fn fxc_disabling_an_unreadable_access_record_keeps_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        hub_store::data_key::write_document(dir.path(), DOCUMENT, b"unreadable TEST record")
            .unwrap();
        let record = dir.path().join(DOCUMENT);
        let saved = std::fs::read(&record).unwrap();
        let access = Access::open(dir.path());
        assert!(!access.enabled());
        assert!(access.disable().is_err());
        assert_eq!(std::fs::read(record).unwrap(), saved);
    }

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
