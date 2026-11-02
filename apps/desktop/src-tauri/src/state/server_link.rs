//! Bounded server links install explicit service pins and exact signed catalog entries.
//! Relays and optional pkarr retain their existing HTTPS rules and single restart owner.
use super::mailbox_settings::{MailboxCatalogSource, catalog};
use data_encoding::BASE64URL_NOPAD;
use hub_core::limits::RELAY_URL_BYTES;
use hub_net::{CustomRelays, CustomRelaysError, RelayChoice};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::{
    DesktopState, DesktopStateError, MailboxSetting, MailboxSettingsResponse, RelaySettingsResponse,
};

/// What every server link starts with.
pub const SERVER_LINK_PREFIX: &str = "yappers-server:";

/// The longest link decoded at all, surrounding whitespace included.
pub const MAX_SERVER_LINK_BYTES: usize = 16 * 1024;

/// The one link version this build reads.
const SERVER_LINK_VERSION: u64 = 1;

/// A decoded server link (see the module doc), every part checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerLink {
    relays: CustomRelays,
    mailbox: MailboxCatalogSource,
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
    mailbox: MailboxCatalogSource,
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
        let load = catalog::compile(std::slice::from_ref(&raw.mailbox))
            .map_err(|_| ServerLinkError::Mailbox)?;
        if load.catalog.get(raw.mailbox.store_id).is_none() {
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
    #[error("the server link's mailbox is not authenticated configured service evidence")]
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
    /// Installs verified configuration with one restart after the relay probes succeed.
    pub async fn apply_server_link(
        &self,
        link: &str,
    ) -> Result<ServerLinkAppliedResponse, DesktopStateError> {
        self.require_app_unlocked()?;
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
            MailboxSetting::Custom {
                sources: hub_core::bounded::BoundedVec::new(vec![mailbox])
                    .expect("one source fits the catalog bound"),
            },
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
    /// Restores installed mailbox configuration and default relays with one restart.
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
    mailbox: MailboxCatalogSource,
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
mod tests;
