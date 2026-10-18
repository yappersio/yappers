//! The server link (self-hosting, 2026-10-14): one line naming an
//! operator's relays and mailbox at once, which `deploy/selfhost/install.sh`
//! prints and a user pastes under Settings > Relays > Add your server.
//!
//! ```text
//! yappers-server:<the JSON below, base64url without padding>
//! ```
//!
//! ```json
//! {
//!   "v": 1,
//!   "relays": ["https://relay.example.org/"],
//!   "mailbox": { "endpoint_id": "<64 lowercase hex>", "direct_addresses": [...],
//!                "relay_urls": ["https://relay.example.org/"] },
//!   "pkarr": "https://relay.example.org:8443/pkarr"
//! }
//! ```
//!
//! `relays` are one to three relays as `hub_net::CustomRelays::parse` takes
//! them; `mailbox` is the mailbox's route file as `hub-mailbox
//! --write-client-config` writes it (`hub_mailbox::MailboxRouteFile`);
//! `pkarr`, the operator's pkarr relay, is optional: the device publishes its
//! address record there and looks peers up there too, beside the bundled
//! pkarr relays, for as long as these relays are its choice (short codes stay
//! on the bundled ones, which everyone redeeming a code knows). Every URL must use
//! `https`. A link over [`MAX_SERVER_LINK_BYTES`] is never decoded, an unknown
//! key anywhere is refused, and a version other than 1 is refused as such
//! before the rest is read.
//!
//! Applying a link sets the custom relays and the custom mailbox together,
//! with one network restart, after the mailbox answered a probe
//! ([`DesktopState::apply_server_link`]). Going back to the build's default
//! relays and the operator's mailbox is one step too
//! ([`DesktopState::use_default_server`]).

use data_encoding::BASE64URL_NOPAD;
use hub_core::limits::RELAY_URL_BYTES;
use hub_mailbox::MailboxRouteFile;
use hub_net::{CustomRelays, CustomRelaysError, EndpointMode, RelayChoice};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::{
    DesktopState, DesktopStateError, MailboxSetting, MailboxSettingsResponse, RelaySettingsResponse,
};

/// What every server link starts with.
pub const SERVER_LINK_PREFIX: &str = "yappers-server:";

/// The longest link decoded at all, surrounding whitespace included.
pub const MAX_SERVER_LINK_BYTES: usize = 8 * 1024;

/// The one link version this build reads.
const SERVER_LINK_VERSION: u64 = 1;

/// A decoded server link (see the module doc), every part checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerLink {
    relays: CustomRelays,
    mailbox: MailboxRouteFile,
    pkarr: Option<String>,
}

/// The link's version alone, read before the rest so a newer link is named
/// as one whatever its other keys.
#[derive(Deserialize)]
struct LinkVersion {
    v: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServerLink {
    /// Checked by [`LinkVersion`] first.
    #[serde(rename = "v")]
    _version: u64,
    relays: Vec<String>,
    mailbox: MailboxRouteFile,
    #[serde(default)]
    pkarr: Option<String>,
}

impl ServerLink {
    /// Decodes and checks a pasted link (see the module doc).
    pub fn decode(text: &str) -> Result<Self, ServerLinkError> {
        if text.len() > MAX_SERVER_LINK_BYTES {
            return Err(ServerLinkError::TooLong);
        }
        let encoded = text
            .trim()
            .strip_prefix(SERVER_LINK_PREFIX)
            .ok_or(ServerLinkError::Malformed)?;
        let json = BASE64URL_NOPAD
            .decode(encoded.as_bytes())
            .map_err(|_| ServerLinkError::Malformed)?;
        let version =
            serde_json::from_slice::<LinkVersion>(&json).map_err(|_| ServerLinkError::Malformed)?;
        if version.v != SERVER_LINK_VERSION {
            return Err(ServerLinkError::Version);
        }
        let raw = serde_json::from_slice::<RawServerLink>(&json)
            .map_err(|_| ServerLinkError::Malformed)?;
        let relays = CustomRelays::parse(&raw.relays).map_err(ServerLinkError::Relays)?;
        if relays.urls().iter().any(|url| url.scheme() != "https") {
            return Err(ServerLinkError::RelayScheme);
        }
        raw.mailbox
            .endpoint_addr_for(EndpointMode::Public)
            .map_err(|_| ServerLinkError::Mailbox)?;
        if !raw
            .mailbox
            .relay_urls
            .iter()
            .all(|url| https_url(url).is_some())
        {
            return Err(ServerLinkError::Mailbox);
        }
        let pkarr = raw
            .pkarr
            .map(|url| https_url(&url).ok_or(ServerLinkError::Pkarr))
            .transpose()?;
        Ok(Self {
            relays,
            mailbox: raw.mailbox,
            pkarr,
        })
    }
}

/// `text` as a canonical `https` URL with a host and no user info, query or
/// fragment, within [`RELAY_URL_BYTES`]; `None` otherwise.
pub(super) fn https_url(text: &str) -> Option<String> {
    if text.len() > RELAY_URL_BYTES {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let usable = url.scheme() == "https"
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.as_str().len() <= RELAY_URL_BYTES;
    usable.then(|| url.into())
}

/// Why [`ServerLink::decode`] refused a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ServerLinkError {
    #[error("a server link is at most {MAX_SERVER_LINK_BYTES} bytes")]
    TooLong,
    #[error("not a server link")]
    Malformed,
    #[error("the server link is of another version")]
    Version,
    #[error("the server link's relays: {0}")]
    Relays(CustomRelaysError),
    #[error("the server link's relays must use https")]
    RelayScheme,
    #[error("the server link's mailbox is no usable public mailbox route")]
    Mailbox,
    #[error("the server link's pkarr relay is no https URL")]
    Pkarr,
}

impl ServerLinkError {
    /// The stable code a command refuses the link with.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::TooLong => "server_link_too_long",
            Self::Malformed => "server_link_malformed",
            Self::Version => "server_link_version",
            Self::Relays(_) | Self::RelayScheme => "server_link_relays",
            Self::Mailbox => "server_link_mailbox",
            Self::Pkarr => "server_link_pkarr",
        }
    }
}

impl DesktopState {
    /// Applies `link` (see the module doc): its relays and its mailbox
    /// become this machine's custom choices, with one restart of a running
    /// network. Every relay is probed first, as the relay test does, then the
    /// mailbox, as a custom mailbox is in the mailbox settings, so a refusal
    /// changes nothing; so does a mailbox that cannot be saved.
    pub async fn apply_server_link(
        &self,
        link: &str,
    ) -> Result<ServerLinkAppliedResponse, DesktopStateError> {
        let ServerLink {
            relays,
            mailbox,
            pkarr,
        } = ServerLink::decode(link).map_err(DesktopStateError::ServerLinkInvalid)?;
        for (index, url) in relays.urls().iter().enumerate() {
            if !self.test_relay(url.to_string()).await.connected_ok() {
                return Err(DesktopStateError::ServerLinkRelayUnreachable { index });
            }
        }
        let pkarr = pkarr.map(|url| Url::parse(&url).expect("a decoded pkarr relay is a URL"));
        self.apply_mailbox_setting(
            MailboxSetting::Custom { route: mailbox },
            Some(RelayChoice::Custom(relays.with_pkarr(pkarr))),
        )
        .await?;
        Ok(ServerLinkAppliedResponse {
            relays: self.relay_settings().await?,
            mailbox: self.mailbox_settings().await?,
        })
    }
}

impl DesktopState {
    /// Makes the build's default relays and the operator's mailbox this
    /// device's choices together, with one network restart: what the relay
    /// settings offer when custom relays from a server link go while its
    /// mailbox is still the choice. Refused as `set_mailbox_settings` refuses
    /// the operator's mailbox (a rotation in its grace, settings that cannot
    /// be saved), with nothing changed.
    pub async fn use_default_server(&self) -> Result<ServerLinkAppliedResponse, DesktopStateError> {
        self.apply_mailbox_setting(MailboxSetting::Operator, Some(RelayChoice::Default))
            .await?;
        Ok(ServerLinkAppliedResponse {
            relays: self.relay_settings().await?,
            mailbox: self.mailbox_settings().await?,
        })
    }
}

// -- DTOs --

/// A decoded link as the settings show it before applying it: the relays,
/// canonical, the mailbox route in the route file's own shape, and the
/// pkarr relay.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerLinkResponse {
    relays: Vec<String>,
    mailbox: MailboxRouteFile,
    pkarr: Option<String>,
}

impl From<ServerLink> for ServerLinkResponse {
    fn from(link: ServerLink) -> Self {
        Self {
            relays: link.relays.urls().iter().map(ToString::to_string).collect(),
            mailbox: link.mailbox,
            pkarr: link.pkarr,
        }
    }
}

/// The relay and mailbox settings after a link applied.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerLinkAppliedResponse {
    relays: RelaySettingsResponse,
    mailbox: MailboxSettingsResponse,
}

#[cfg(test)]
mod tests {
    use super::super::encode_id;
    use super::super::mailbox_settings::StubbedProbe;
    use super::*;
    use crate::commands::CommandError;

    const RELAY: &str = "https://relay.example.org/";

    fn endpoint_hex(seed: u8) -> String {
        encode_id(
            hub_net::IrohSecretKey::from_bytes(&[seed; 32])
                .public()
                .as_bytes(),
        )
    }

    fn mailbox(seed: u8) -> serde_json::Value {
        serde_json::json!({
            "endpoint_id": endpoint_hex(seed),
            "direct_addresses": ["203.0.113.7:7843", "[2001:db8::7]:7843"],
            "relay_urls": [RELAY],
        })
    }

    fn json(seed: u8) -> serde_json::Value {
        serde_json::json!({
            "v": 1,
            "relays": ["https://relay.example.org"],
            "mailbox": mailbox(seed),
            "pkarr": "https://relay.example.org:8443/pkarr",
        })
    }

    /// `value` as a link, the way the install script writes one.
    fn link(value: &serde_json::Value) -> String {
        let bytes = serde_json::to_vec(value).unwrap();
        format!("{SERVER_LINK_PREFIX}{}", BASE64URL_NOPAD.encode(&bytes))
    }

    fn refused(value: &serde_json::Value) -> ServerLinkError {
        ServerLink::decode(&link(value)).unwrap_err()
    }

    #[test]
    fn a_valid_link_names_the_relays_the_mailbox_and_the_pkarr_relay() {
        let decoded = ServerLink::decode(&format!(" \n{}\t ", link(&json(1)))).unwrap();
        assert_eq!(
            decoded
                .relays
                .urls()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec![RELAY.to_owned()]
        );
        assert_eq!(decoded.mailbox.endpoint_id, endpoint_hex(1));
        assert_eq!(
            decoded.pkarr.as_deref(),
            Some("https://relay.example.org:8443/pkarr")
        );
        assert_eq!(
            serde_json::to_value(ServerLinkResponse::from(decoded)).unwrap(),
            serde_json::json!({
                "relays": [RELAY],
                "mailbox": mailbox(1),
                "pkarr": "https://relay.example.org:8443/pkarr",
            })
        );

        let mut without_pkarr = json(1);
        without_pkarr.as_object_mut().unwrap().remove("pkarr");
        assert_eq!(
            ServerLink::decode(&link(&without_pkarr)).unwrap().pkarr,
            None
        );
    }

    /// Links `server_link` in `deploy/selfhost/install.sh` printed for one
    /// route file, with and without the pkarr relay.
    #[test]
    fn the_install_scripts_links_decode() {
        const ENDPOINT: &str = "abd141685abefc435267567209e68cda473515dc23c0445d4c25ceb7b81ce332";
        let with_pkarr = concat!(
            "yappers-server:eyJ2IjoxLCJyZWxheXMiOlsiaHR0cHM6Ly9yZWxheS5leGFtcGxlLm9yZyJdLCJtYWls",
            "Ym94Ijp7ImVuZHBvaW50X2lkIjoiYWJkMTQxNjg1YWJlZmM0MzUyNjc1NjcyMDllNjhjZGE0NzM1MTVkYz",
            "IzYzA0NDVkNGMyNWNlYjdiODFjZTMzMiIsImRpcmVjdF9hZGRyZXNzZXMiOlsiMjAzLjAuMTEzLjc6Nzg0",
            "MyIsIlsyMDAxOmRiODo6N106Nzg0MyJdLCJyZWxheV91cmxzIjpbImh0dHBzOi8vcmVsYXkuZXhhbXBsZS",
            "5vcmcvIl19LCJwa2FyciI6Imh0dHBzOi8vcmVsYXkuZXhhbXBsZS5vcmc6ODQ0My9wa2FyciJ9",
        );
        let decoded = ServerLink::decode(with_pkarr).unwrap();
        assert_eq!(decoded.relays.urls()[0].as_str(), RELAY);
        assert_eq!(decoded.mailbox.endpoint_id, ENDPOINT);
        assert_eq!(
            decoded.mailbox.direct_addresses,
            ["203.0.113.7:7843", "[2001:db8::7]:7843"]
        );
        assert_eq!(
            decoded.pkarr.as_deref(),
            Some("https://relay.example.org:8443/pkarr")
        );

        let sslip = concat!(
            "yappers-server:eyJ2IjoxLCJyZWxheXMiOlsiaHR0cHM6Ly8yMDMtMC0xMTMtNy5zc2xpcC5pbyJdLCJt",
            "YWlsYm94Ijp7ImVuZHBvaW50X2lkIjoiYWJkMTQxNjg1YWJlZmM0MzUyNjc1NjcyMDllNjhjZGE0NzM1MT",
            "VkYzIzYzA0NDVkNGMyNWNlYjdiODFjZTMzMiIsImRpcmVjdF9hZGRyZXNzZXMiOlsiMjAzLjAuMTEzLjc6",
            "Nzg0MyIsIlsyMDAxOmRiODo6N106Nzg0MyJdLCJyZWxheV91cmxzIjpbImh0dHBzOi8vcmVsYXkuZXhhbX",
            "BsZS5vcmcvIl19fQ",
        );
        let decoded = ServerLink::decode(sslip).unwrap();
        assert_eq!(
            decoded.relays.urls()[0].as_str(),
            "https://203-0-113-7.sslip.io/"
        );
        assert_eq!(decoded.pkarr, None);
    }

    #[test]
    fn anything_but_the_prefix_and_unpadded_base64url_is_malformed() {
        let valid = link(&json(2));
        let encoded = valid.strip_prefix(SERVER_LINK_PREFIX).unwrap();
        for text in [
            String::new(),
            encoded.to_owned(),
            format!("Yappers-Server:{encoded}"),
            format!("yappers-server: {encoded}"),
            format!("{valid}="),
            format!("{SERVER_LINK_PREFIX}+{encoded}"),
            format!("{SERVER_LINK_PREFIX}{}", &encoded[..encoded.len() - 1]),
            format!(
                "{SERVER_LINK_PREFIX}{}",
                BASE64URL_NOPAD.encode(b"not json")
            ),
            format!("{SERVER_LINK_PREFIX}{}", BASE64URL_NOPAD.encode(b"[1]")),
        ] {
            assert_eq!(
                ServerLink::decode(&text),
                Err(ServerLinkError::Malformed),
                "{text}"
            );
        }
    }

    #[test]
    fn an_unknown_or_missing_key_is_refused() {
        let mut extra = json(3);
        extra["operator"] = "me".into();
        assert_eq!(refused(&extra), ServerLinkError::Malformed);
        let mut nested = json(3);
        nested["mailbox"]["inbox"] = "unexpected".into();
        assert_eq!(refused(&nested), ServerLinkError::Malformed);
        for key in ["v", "relays", "mailbox"] {
            let mut missing = json(3);
            missing.as_object_mut().unwrap().remove(key);
            assert_eq!(refused(&missing), ServerLinkError::Malformed, "{key}");
        }
        let mut typed = json(3);
        typed["relays"] = RELAY.into();
        assert_eq!(refused(&typed), ServerLinkError::Malformed);
    }

    #[test]
    fn another_version_is_named_before_its_keys_are_read() {
        for version in [0, 2, u64::MAX] {
            let mut other = json(4);
            other["v"] = version.into();
            other["future"] = true.into();
            assert_eq!(refused(&other), ServerLinkError::Version, "{version}");
        }
        let mut text = json(4);
        text["v"] = "1".into();
        assert_eq!(refused(&text), ServerLinkError::Malformed);
    }

    #[test]
    fn the_relays_follow_the_custom_relay_rules_and_use_https() {
        let cases = [
            (
                serde_json::json!([]),
                ServerLinkError::Relays(CustomRelaysError::Empty),
            ),
            (
                serde_json::json!([
                    "https://a.example.org",
                    "https://b.example.org",
                    "https://c.example.org",
                    "https://d.example.org"
                ]),
                ServerLinkError::Relays(CustomRelaysError::TooMany),
            ),
            (
                serde_json::json!(["http://relay.example.org"]),
                ServerLinkError::Relays(CustomRelaysError::Scheme { index: 0 }),
            ),
            (
                serde_json::json!(["https://relay.example.org/relay"]),
                ServerLinkError::Relays(CustomRelaysError::Invalid { index: 0 }),
            ),
            (
                serde_json::json!(["https://relay.example.org", "https://RELAY.example.org/"]),
                ServerLinkError::Relays(CustomRelaysError::Duplicate { index: 1 }),
            ),
            // A local relay passes the settings' rules, never a link's.
            (
                serde_json::json!(["http://localhost:3340"]),
                ServerLinkError::RelayScheme,
            ),
        ];
        for (relays, expected) in cases {
            let mut value = json(5);
            value["relays"] = relays.clone();
            assert_eq!(refused(&value), expected, "{relays}");
        }
    }

    #[test]
    fn the_mailbox_must_be_a_public_route_over_https() {
        let mut cases = Vec::new();
        let mut no_relay = json(6);
        no_relay["mailbox"]["relay_urls"] = serde_json::json!([]);
        cases.push(no_relay);
        let mut http_relay = json(6);
        http_relay["mailbox"]["relay_urls"] = serde_json::json!(["http://relay.example.org/"]);
        cases.push(http_relay);
        let mut upper = json(6);
        upper["mailbox"]["endpoint_id"] = endpoint_hex(6).to_uppercase().into();
        cases.push(upper);
        let mut short = json(6);
        short["mailbox"]["endpoint_id"] = endpoint_hex(6)[..62].into();
        cases.push(short);
        let mut address = json(6);
        address["mailbox"]["direct_addresses"] = serde_json::json!(["not an address"]);
        cases.push(address);
        for value in cases {
            assert_eq!(refused(&value), ServerLinkError::Mailbox, "{value}");
        }
    }

    #[test]
    fn the_pkarr_relay_must_be_a_plain_https_url() {
        for pkarr in [
            "http://relay.example.org:8443/pkarr",
            "https://user@relay.example.org:8443/pkarr",
            "https://relay.example.org:8443/pkarr?x=1",
            "https://relay.example.org:8443/pkarr#top",
            "relay.example.org:8443/pkarr",
            "",
        ] {
            let mut value = json(7);
            value["pkarr"] = pkarr.into();
            assert_eq!(refused(&value), ServerLinkError::Pkarr, "{pkarr}");
        }
        let mut long = json(7);
        long["pkarr"] = format!("https://relay.example.org/{}", "p".repeat(RELAY_URL_BYTES)).into();
        assert_eq!(refused(&long), ServerLinkError::Pkarr);
        let mut null = json(7);
        null["pkarr"] = serde_json::Value::Null;
        assert_eq!(ServerLink::decode(&link(&null)).unwrap().pkarr, None);
    }

    #[test]
    fn an_oversized_link_is_refused_undecoded() {
        let valid = link(&json(8));
        let padded = format!("{valid}{}", " ".repeat(MAX_SERVER_LINK_BYTES - valid.len()));
        assert!(ServerLink::decode(&padded).is_ok());
        let over = format!("{padded} ");
        assert_eq!(ServerLink::decode(&over), Err(ServerLinkError::TooLong));
        let mut huge = json(8);
        huge["mailbox"]["direct_addresses"] =
            serde_json::json!(vec!["203.0.113.7:7843"; MAX_SERVER_LINK_BYTES / 8]);
        assert_eq!(refused(&huge), ServerLinkError::TooLong);
    }

    #[test]
    fn every_refusal_has_its_code() {
        let codes = [
            (ServerLinkError::TooLong, "server_link_too_long"),
            (ServerLinkError::Malformed, "server_link_malformed"),
            (ServerLinkError::Version, "server_link_version"),
            (
                ServerLinkError::Relays(CustomRelaysError::Empty),
                "server_link_relays",
            ),
            (ServerLinkError::RelayScheme, "server_link_relays"),
            (ServerLinkError::Mailbox, "server_link_mailbox"),
            (ServerLinkError::Pkarr, "server_link_pkarr"),
        ];
        for (error, code) in codes {
            assert_eq!(error.code(), code);
        }
    }

    /// A link applies its relays and its mailbox together; a mailbox that
    /// does not answer, or a malformed link, changes neither.
    #[tokio::test]
    async fn a_link_sets_both_choices_or_neither() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let data_dir = state.app.store().data_dir().to_path_buf();
        let relay_file = data_dir.join("relay-settings.json");
        let mailbox_file = data_dir.join("mailbox-settings.json");
        state.relay_settings.stub_probes(&[]);

        assert!(matches!(
            state.apply_server_link("yappers-server:").await,
            Err(DesktopStateError::ServerLinkInvalid(
                ServerLinkError::Malformed
            ))
        ));
        state.mailbox_settings.stub_probe(StubbedProbe::Silent);
        assert!(matches!(
            state.apply_server_link(&link(&json(9))).await,
            Err(DesktopStateError::MailboxUnreachable)
        ));
        assert!(!relay_file.exists());
        assert!(!mailbox_file.exists());

        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
        let applied = state.apply_server_link(&link(&json(9))).await.unwrap();
        let applied = serde_json::to_value(applied).unwrap();
        assert_eq!(applied["relays"]["choice"], "custom");
        assert_eq!(applied["relays"]["urls"], serde_json::json!([RELAY]));
        assert_eq!(applied["mailbox"]["choice"], "custom");
        assert_eq!(applied["mailbox"]["customRoute"], mailbox(9));
        // The link's pkarr relay goes with its relays.
        assert_eq!(
            applied["relays"]["pkarr"],
            "https://relay.example.org:8443/pkarr"
        );
        assert_eq!(
            std::fs::read_to_string(&relay_file).unwrap(),
            r#"{"choice":"custom","urls":["https://relay.example.org/"],"pkarr":"https://relay.example.org:8443/pkarr"}"#
        );
        assert!(mailbox_file.exists());
    }

    /// A relay of the link that does not answer refuses the link, naming
    /// it, before the mailbox is probed or anything saved.
    #[tokio::test]
    async fn a_relay_that_does_not_answer_refuses_the_link() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let data_dir = state.app.store().data_dir().to_path_buf();
        let mut value = json(10);
        value["relays"] = serde_json::json!(["https://a.example.org", "https://b.example.org"]);

        state
            .relay_settings
            .stub_probes(&["https://b.example.org/"]);
        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
        let refused = state.apply_server_link(&link(&value)).await;
        assert!(matches!(
            refused,
            Err(DesktopStateError::ServerLinkRelayUnreachable { index: 1 })
        ));
        assert_eq!(
            serde_json::to_value(CommandError::from(refused.unwrap_err())).unwrap(),
            serde_json::json!({ "code": "server_link_relay_unreachable", "entry": 1 })
        );
        assert!(!data_dir.join("relay-settings.json").exists());
        assert!(!data_dir.join("mailbox-settings.json").exists());

        state.relay_settings.stub_probes(&[]);
        assert!(state.apply_server_link(&link(&value)).await.is_ok());
    }

    /// The way back from a server: the default relays and the operator's
    /// mailbox together.
    #[tokio::test]
    async fn the_default_server_takes_back_both_choices() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let data_dir = state.app.store().data_dir().to_path_buf();
        state.relay_settings.stub_probes(&[]);
        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
        state.apply_server_link(&link(&json(12))).await.unwrap();

        let back = serde_json::to_value(state.use_default_server().await.unwrap()).unwrap();
        assert_eq!(back["relays"]["choice"], "default");
        assert_eq!(back["relays"]["pkarr"], serde_json::Value::Null);
        assert_eq!(back["mailbox"]["choice"], "operator");
        assert_eq!(state.relay_settings.choice(), RelayChoice::Default);
        assert_eq!(
            std::fs::read_to_string(data_dir.join("relay-settings.json")).unwrap(),
            r#"{"choice":"default"}"#
        );
    }

    /// A mailbox that cannot be saved takes the link's relays back with it.
    #[tokio::test]
    async fn a_mailbox_that_cannot_be_saved_leaves_the_relays_as_they_were() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let data_dir = state.app.store().data_dir().to_path_buf();
        // A folder where the mailbox choice goes makes its save fail.
        std::fs::create_dir_all(data_dir.join("mailbox-settings.json").join("blocked")).unwrap();

        state.relay_settings.stub_probes(&[]);
        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
        assert!(matches!(
            state.apply_server_link(&link(&json(11))).await,
            Err(DesktopStateError::MailboxSettingsUnavailable)
        ));
        assert_eq!(state.relay_settings.choice(), RelayChoice::Default);
        let relays = serde_json::to_value(state.relay_settings().await.unwrap()).unwrap();
        assert_eq!(relays["choice"], "default");
        assert_eq!(
            std::fs::read_to_string(data_dir.join("relay-settings.json")).unwrap(),
            r#"{"choice":"default"}"#
        );
    }
}
