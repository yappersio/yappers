//! The gateway's TOML config. Every path names a file only the gateway's user
//! reads; nothing secret is in the config itself.
//!
//! ```toml
//! listen = "127.0.0.1:8450"
//! # The current key first, then the one before it while devices move over.
//! hpke_keys = ["/etc/hub-push-gateway/hpke-current.key"]
//!
//! [apns]
//! key_path = "/etc/hub-push-gateway/apns-key.p8"
//! key_id = "ABCDE12345"
//! team_id = "TEAM123456"
//! bundle_id = "io.yappers.app"
//!
//! [fcm]
//! service_account_path = "/etc/hub-push-gateway/fcm-service-account.json"
//! project_id = "yappers-12345"
//!
//! # Optional overrides by endpoint id. Every other mailbox store is served
//! # once it introduces itself with its signed service description, on a
//! # budget that grows with its accepted wakes. A pinned mailbox needs no
//! # introduction and has its own rate; a blocked one is refused.
//! [mailboxes]
//! "<64 hex: the mailbox's endpoint id>" = { per_second = 200, burst = 400 }
//! "<64 hex>" = { block = true }
//! ```

use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf};

use serde::Deserialize;

#[derive(Debug)]
pub struct GatewayConfig {
    pub listen: SocketAddr,
    pub hpke_keys: Vec<PathBuf>,
    pub apns: Option<ApnsSection>,
    pub fcm: Option<FcmSection>,
    pub limits: LimitsSection,
    pub mailboxes: BTreeMap<String, MailboxRate>,
    /// Loopback stats listener; absent keeps the endpoint off.
    pub stats_listen: Option<SocketAddr>,
    /// What the gateway ignored in `[limits]`, to log at startup.
    pub warnings: Vec<String>,
}

/// The file as written. `[limits]` is read key by key, so an old or
/// mistyped key there is a warning, never a gateway that does not start.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    listen: SocketAddr,
    hpke_keys: Vec<PathBuf>,
    apns: Option<ApnsSection>,
    fcm: Option<FcmSection>,
    #[serde(default)]
    limits: toml::Table,
    #[serde(default)]
    mailboxes: BTreeMap<String, MailboxRate>,
    #[serde(default)]
    stats_listen: Option<SocketAddr>,
}

/// `[limits]` keys of the old static allowlist, now ignored.
const RETIRED_LIMITS: [&str; 4] = [
    "unknown_mailboxes",
    "unknown_mailbox_per_second",
    "unknown_mailbox_burst",
    "unknown_mailbox_per_day",
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApnsSection {
    pub key_path: PathBuf,
    pub key_id: String,
    pub team_id: String,
    pub bundle_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FcmSection {
    pub service_account_path: PathBuf,
    pub project_id: String,
}

/// One `[mailboxes]` override: a pin at its own rate, or a block.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MailboxRate {
    pub per_second: u32,
    pub burst: u32,
    pub block: bool,
}

#[derive(Clone, Copy, Debug)]
/// One device token's budget. Past it a wake is handed back for a retry,
/// never dropped: the mailbox coalesces and sends it again.
pub struct LimitsSection {
    pub message_spacing_ms: u64,
    pub messages_per_hour: u32,
    pub call_spacing_ms: u64,
    pub calls_per_hour: u32,
}

impl Default for LimitsSection {
    fn default() -> Self {
        Self {
            message_spacing_ms: 3_000,
            messages_per_hour: 1_200,
            call_spacing_ms: 2_000,
            calls_per_hour: 120,
        }
    }
}

impl LimitsSection {
    /// Reads `[limits]` key by key: a retired, unknown, mistyped or zero
    /// value keeps its default and adds a warning naming the key (never the
    /// value).
    fn read(table: &toml::Table, warnings: &mut Vec<String>) -> Self {
        let mut limits = Self::default();
        for (key, value) in table {
            let number = value
                .as_integer()
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| *value > 0);
            let set = match key.as_str() {
                "message_spacing_ms" => number.map(|value| limits.message_spacing_ms = value),
                "call_spacing_ms" => number.map(|value| limits.call_spacing_ms = value),
                "messages_per_hour" => number
                    .and_then(|value| u32::try_from(value).ok())
                    .map(|value| limits.messages_per_hour = value),
                "calls_per_hour" => number
                    .and_then(|value| u32::try_from(value).ok())
                    .map(|value| limits.calls_per_hour = value),
                retired if RETIRED_LIMITS.contains(&retired) => {
                    warnings.push(format!(
                        "[limits] {retired} is retired and ignored: mailbox stores now introduce themselves; remove it"
                    ));
                    continue;
                }
                other => {
                    warnings.push(format!("[limits] unknown key {other:?} ignored"));
                    continue;
                }
            };
            if set.is_none() {
                warnings.push(format!(
                    "[limits] {key} is not a positive whole number; its default is used"
                ));
            }
        }
        limits
    }
}

impl GatewayConfig {
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawConfig =
            toml::from_str(text).map_err(|_| "invalid gateway configuration".to_owned())?;
        if raw.hpke_keys.is_empty() || raw.hpke_keys.len() > 2 {
            return Err("hpke_keys names the current key, and at most one before it".to_owned());
        }
        if raw
            .stats_listen
            .is_some_and(|address| !address.ip().is_loopback())
        {
            return Err("stats_listen must be a loopback socket address".to_owned());
        }
        let mut warnings = Vec::new();
        let config = Self {
            limits: LimitsSection::read(&raw.limits, &mut warnings),
            listen: raw.listen,
            hpke_keys: raw.hpke_keys,
            apns: raw.apns,
            fcm: raw.fcm,
            mailboxes: raw.mailboxes,
            stats_listen: raw.stats_listen,
            warnings,
        };
        for (id, rate) in &config.mailboxes {
            if id.len() != 64 || data_encoding::HEXLOWER.decode(id.as_bytes()).is_err() {
                return Err(format!("[mailboxes] {id:?} is not a 64-hex endpoint id"));
            }
            let pin = rate.per_second > 0 && rate.burst > 0;
            let block = rate.block && rate.per_second == 0 && rate.burst == 0;
            if !pin && !block || pin && rate.block {
                return Err(format!(
                    "[mailboxes] {id}: a pin needs a nonzero rate; a block has none"
                ));
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_config_parses_and_bad_ones_are_refused() {
        let id = "ab".repeat(32);
        let text = format!(
            "listen = \"127.0.0.1:8450\"\nhpke_keys = [\"/k\"]\n[apns]\nkey_path = \"/a\"\nkey_id = \"K\"\nteam_id = \"T\"\nbundle_id = \"io.yappers.app\"\n[mailboxes]\n\"{id}\" = {{ per_second = 200, burst = 400 }}\n"
        );
        let config = GatewayConfig::parse(&text).unwrap();
        assert!(config.fcm.is_none());
        assert_eq!(config.limits.messages_per_hour, 1_200);
        assert!(!config.mailboxes[&id].block);
        let blocked = "cd".repeat(32);
        let with_block =
            GatewayConfig::parse(&format!("{text}\"{blocked}\" = {{ block = true }}\n")).unwrap();
        assert!(with_block.mailboxes[&blocked].block);
        for bad in [
            "{ block = true, per_second = 1, burst = 1 }",
            "{ per_second = 1 }",
            "{}",
        ] {
            assert!(
                GatewayConfig::parse(&format!("{text}\"{blocked}\" = {bad}\n")).is_err(),
                "{bad}"
            );
        }
        let old = GatewayConfig::parse(&format!(
            "{text}[limits]\nunknown_mailboxes = true\nunknown_mailbox_per_day = 5000\nmesages_per_hour = 9\ncalls_per_hour = 0\nmessages_per_hour = 600\n"
        ))
        .expect("old or mistyped [limits] keys never stop the gateway");
        assert_eq!(old.limits.messages_per_hour, 600);
        assert_eq!(old.limits.calls_per_hour, 120, "a zero keeps its default");
        assert_eq!(old.warnings.len(), 4, "{:?}", old.warnings);
        assert!(
            old.warnings
                .iter()
                .any(|warning| warning.contains("calls_per_hour"))
        );
        assert!(
            old.warnings
                .iter()
                .any(|warning| warning.contains("mesages_per_hour"))
        );
        assert!(config.warnings.is_empty());
        assert!(config.stats_listen.is_none());
        let stats = GatewayConfig::parse(
            "listen = \"127.0.0.1:8450\"\nhpke_keys = [\"/k\"]\nstats_listen = \"127.0.0.1:9466\"\n",
        )
        .unwrap();
        assert_eq!(stats.stats_listen.unwrap().port(), 9466);
        assert!(
            GatewayConfig::parse(
                "listen = \"127.0.0.1:8450\"\nhpke_keys = [\"/k\"]\nstats_listen = \"10.0.0.1:9466\"\n"
            )
            .is_err()
        );
        assert!(GatewayConfig::parse("listen = \"127.0.0.1:1\"\nhpke_keys = []\n").is_err());
        assert!(
            GatewayConfig::parse("listen = \"127.0.0.1:1\"\nhpke_keys = [\"/k\"]\nother = 1\n")
                .is_err()
        );
        assert!(
            GatewayConfig::parse(
                "listen = \"127.0.0.1:1\"\nhpke_keys = [\"/k\"]\n[mailboxes]\nshort = { per_second = 1, burst = 1 }\n"
            )
            .is_err()
        );
    }

    #[test]
    fn the_shipped_example_parses() {
        let config = GatewayConfig::parse(include_str!(
            "../../../deploy/hub-push-gateway/config.example.toml"
        ))
        .unwrap();
        assert!(config.apns.is_some() && config.fcm.is_some());
        assert_eq!(
            config.limits.messages_per_hour,
            LimitsSection::default().messages_per_hour
        );
    }

    #[test]
    fn malformed_config_does_not_echo_credential_contents() {
        let error = GatewayConfig::parse("listen = '127.0.0.1:8450'\nhpke_keys = ['/key']\nprivate_key = 'DO_NOT_ECHO_THIS_SECRET'\n").unwrap_err();
        assert_eq!(error, "invalid gateway configuration");
    }
}
