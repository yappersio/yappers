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
//! # Mailboxes with their own rate. Every other mailbox is refused unless
//! # [limits] unknown_mailboxes = true, and then gets [limits]' rate.
//! [mailboxes]
//! "<64 hex: the mailbox's endpoint id>" = { per_second = 200, burst = 400 }
//! ```

use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf};

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    pub listen: SocketAddr,
    pub hpke_keys: Vec<PathBuf>,
    pub apns: Option<ApnsSection>,
    pub fcm: Option<FcmSection>,
    #[serde(default)]
    pub limits: LimitsSection,
    #[serde(default)]
    pub mailboxes: BTreeMap<String, MailboxRate>,
}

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

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailboxRate {
    pub per_second: u32,
    pub burst: u32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimitsSection {
    /// Whether mailboxes outside `[mailboxes]` are served at all. Off by
    /// default: their wakes are refused before any provider request. On, they
    /// share a small budget and never the allowlisted mailboxes' capacity.
    pub unknown_mailboxes: bool,
    pub unknown_mailbox_per_second: u32,
    pub unknown_mailbox_burst: u32,
    pub unknown_mailbox_per_day: u32,
    pub message_spacing_ms: u64,
    pub messages_per_hour: u32,
    pub call_spacing_ms: u64,
    pub calls_per_hour: u32,
}

impl Default for LimitsSection {
    fn default() -> Self {
        Self {
            unknown_mailboxes: false,
            unknown_mailbox_per_second: 5,
            unknown_mailbox_burst: 64,
            unknown_mailbox_per_day: 5_000,
            message_spacing_ms: 3_000,
            messages_per_hour: 120,
            call_spacing_ms: 2_000,
            calls_per_hour: 30,
        }
    }
}

impl GatewayConfig {
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self =
            toml::from_str(text).map_err(|_| "invalid gateway configuration".to_owned())?;
        if config.hpke_keys.is_empty() || config.hpke_keys.len() > 2 {
            return Err("hpke_keys names the current key, and at most one before it".to_owned());
        }
        let limits = config.limits;
        if [
            limits.unknown_mailbox_per_second,
            limits.unknown_mailbox_burst,
            limits.unknown_mailbox_per_day,
            limits.messages_per_hour,
            limits.calls_per_hour,
        ]
        .contains(&0)
            || limits.message_spacing_ms == 0
            || limits.call_spacing_ms == 0
        {
            return Err("a [limits] value is zero".to_owned());
        }
        for (id, rate) in &config.mailboxes {
            if id.len() != 64 || data_encoding::HEXLOWER.decode(id.as_bytes()).is_err() {
                return Err(format!("[mailboxes] {id:?} is not a 64-hex endpoint id"));
            }
            if rate.per_second == 0 || rate.burst == 0 {
                return Err(format!("[mailboxes] {id}: a zero rate"));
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
        assert_eq!(config.limits.messages_per_hour, 120);
        assert!(
            !config.limits.unknown_mailboxes,
            "unlisted mailboxes are off by default"
        );
        let opened =
            GatewayConfig::parse(&format!("{text}[limits]\nunknown_mailboxes = true\n")).unwrap();
        assert!(opened.limits.unknown_mailboxes);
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
