//! Dedicated-host command inputs; no protocol policy or stored-body decoder lives here.

use clap::Parser;
use hub_core::mailbox::ids::StoreId;
use hub_mailbox::hosting::ServeOptions;
use hub_net::{CustomRelays, CustomRelaysError, EndpointMode, RelayChoice};
use std::{ffi::OsStr, net::SocketAddr, num::NonZeroU16, path::PathBuf};

/// The official push gateway on eu-1, the default for every mailbox, self-hosted ones included.
const OFFICIAL_PUSH_GATEWAY: Option<&str> = Some("https://eu-1.relay.yappers.io:8443/");

#[derive(Parser)]
#[command(
    name = "hub-mailbox",
    about = "Durable mailbox service",
    after_help = "Record and control writes require the fixed 8 GiB protected disk reserve."
)]
pub(crate) struct Cli {
    /// public: open signup with the public defences (signup work,
    /// prioritised admission near full, idle reclaim). private: only
    /// --allow-account owners. Unset: private with an allowlist, else public.
    #[arg(long, value_enum)]
    mode: Option<MailboxMode>,
    /// A private mailbox's allowed owner (64 lowercase hex; repeatable).
    #[arg(long = "allow-account")]
    allowed_accounts: Vec<String>,
    /// Dedicated data directory; otherwise HUB_MAILBOX_DATA_DIR is required.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Configured nonzero stable service identity as 32 lowercase hex characters.
    #[arg(long)]
    store_id: String,
    /// Bind only loopback, with no relay or discovery services.
    #[arg(long)]
    local_only: bool,
    /// UDP port; defaults to 7843 in public mode, random in local-only mode.
    #[arg(long)]
    bind_port: Option<NonZeroU16>,
    /// Shared trusted relay configuration, up to the house bound.
    #[arg(long = "relay-url")]
    relay_urls: Vec<String>,
    /// Signed UTF-8 region label, at most 32 bytes.
    #[arg(long, default_value = "")]
    region: String,
    /// Combined message/ledger cache, 1 through 512 MiB.
    #[arg(long, default_value_t = 512)]
    cache_mib: u16,
    /// Gateway URL (or HUB_MAILBOX_PUSH_GATEWAY); HTTPS, or HTTP on loopback only.
    #[arg(long, conflicts_with = "no_push")]
    push_gateway: Option<String>,
    /// Run without provider wakes; delivery custody remains available.
    #[arg(long)]
    no_push: bool,
    /// Loopback stats listener, for example 127.0.0.1:9465; off unless set.
    #[arg(long)]
    stats_listen: Option<String>,
    /// Local GeoIP CSV for coarse country counts; off unless set.
    #[arg(long)]
    stats_geoip: Option<PathBuf>,
    /// Do not serve link previews (/hub/link-preview/1) on this mailbox.
    #[arg(long)]
    no_link_previews: bool,
    /// With the service stopped: trust this host's clock again although it is
    /// behind the stored clock floor (left by a far-future boot), then exit.
    #[arg(long)]
    acknowledge_clock_correction: bool,
}

/// Who may enroll on this mailbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum MailboxMode {
    /// Anyone, with the public defences.
    Public,
    /// Only the allowlisted accounts.
    Private,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    #[error("--allow-account must be a nonzero account ID: 64 lowercase hex characters")]
    Account,
    #[error(
        "--mode private needs at least one --allow-account; --mode public takes no --allow-account"
    )]
    Mode,
    #[error("provide --data-dir or HUB_MAILBOX_DATA_DIR")]
    Directory,
    #[error("--store-id must be 32 lowercase hex characters and nonzero")]
    StoreId,
    #[error("HUB_MAILBOX_BIND_PORT must be an integer from 1 through 65535")]
    Port,
    #[error("--cache-mib must be from 1 through 512")]
    Cache,
    #[error("--stats-listen must be a loopback socket address")]
    StatsAddress,
    #[error(transparent)]
    Relays(#[from] CustomRelaysError),
}

impl Cli {
    /// Whether this run only acknowledges a clock correction and exits.
    pub(crate) const fn clock_correction(&self) -> bool {
        self.acknowledge_clock_correction
    }

    pub(crate) fn resolve(self) -> Result<(PathBuf, StoreId, ServeOptions), CliError> {
        if self.store_id.len() != 32 {
            return Err(CliError::StoreId);
        }
        // MB-4: an allowlist alone means private (the shipped installers pass
        // only --allow-account); an explicit mode must agree with it.
        let mode = self.mode.unwrap_or(if self.allowed_accounts.is_empty() {
            MailboxMode::Public
        } else {
            MailboxMode::Private
        });
        if (mode == MailboxMode::Private) == self.allowed_accounts.is_empty() {
            return Err(CliError::Mode);
        }
        let directory = self
            .data_dir
            .or_else(|| {
                std::env::var_os("HUB_MAILBOX_DATA_DIR")
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
            })
            .ok_or(CliError::Directory)?;
        let decoded = data_encoding::HEXLOWER
            .decode(self.store_id.as_bytes())
            .map_err(|_| CliError::StoreId)?;
        let id: [u8; 16] = decoded.try_into().map_err(|_| CliError::StoreId)?;
        let store = StoreId::from_bytes(id);
        if store.is_zero() {
            return Err(CliError::StoreId);
        }
        if !(1..=512).contains(&self.cache_mib) {
            return Err(CliError::Cache);
        }
        let port = resolve_port(
            self.bind_port,
            std::env::var_os("HUB_MAILBOX_BIND_PORT").as_deref(),
            self.local_only,
        )?;
        let relays = if self.relay_urls.is_empty() {
            RelayChoice::Default
        } else {
            RelayChoice::Custom(CustomRelays::parse(&self.relay_urls)?)
        };
        let stats_listen = resolve_stats_listen(
            self.stats_listen,
            std::env::var("HUB_MAILBOX_STATS_LISTEN").ok(),
        )?;
        let stats_geoip = self.stats_geoip.or_else(|| {
            std::env::var_os("HUB_MAILBOX_STATS_GEOIP")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
        let options = ServeOptions {
            allowed_accounts: self
                .allowed_accounts
                .iter()
                .map(|id| parse_account(id))
                .collect::<Result<_, _>>()?,
            mode: if self.local_only {
                EndpointMode::LocalOnly
            } else {
                EndpointMode::Public
            },
            bind_port: port,
            relays,
            region: self.region,
            push_gateway: resolve_push_gateway(
                self.push_gateway,
                std::env::var("HUB_MAILBOX_PUSH_GATEWAY").ok(),
                self.no_push,
            ),
            cache_bytes: usize::from(self.cache_mib) * 1024 * 1024,
            stats_listen,
            stats_geoip,
            link_previews: !self.no_link_previews,
        };
        Ok((directory, store, options))
    }
}

fn resolve_stats_listen(
    flag: Option<String>,
    environment: Option<String>,
) -> Result<Option<SocketAddr>, CliError> {
    let value = flag
        .or(environment)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<SocketAddr>()
                .map_err(|_| CliError::StatsAddress)
        })
        .transpose()?;
    if value.is_some_and(|address| !address.ip().is_loopback()) {
        return Err(CliError::StatsAddress);
    }
    Ok(value)
}

fn parse_account(value: &str) -> Result<hub_core::ids::AccountId, CliError> {
    let bytes: [u8; 32] = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| CliError::Account)?
        .try_into()
        .map_err(|_| CliError::Account)?;
    if bytes == [0; 32] {
        return Err(CliError::Account);
    }
    Ok(hub_core::ids::AccountId::from_bytes(bytes))
}

fn resolve_push_gateway(
    flag: Option<String>,
    environment: Option<String>,
    disabled: bool,
) -> Option<String> {
    if disabled {
        return None;
    }
    flag.or(environment)
        .or_else(|| OFFICIAL_PUSH_GATEWAY.map(str::to_owned))
        .filter(|url| !url.is_empty())
}

fn resolve_port(
    flag: Option<NonZeroU16>,
    environment: Option<&OsStr>,
    local_only: bool,
) -> Result<Option<NonZeroU16>, CliError> {
    if flag.is_some() {
        return Ok(flag);
    }
    let Some(value) = environment.filter(|value| !value.is_empty()) else {
        return Ok(if local_only {
            None
        } else {
            NonZeroU16::new(7843)
        });
    };
    value
        .to_str()
        .ok_or(CliError::Port)?
        .parse::<NonZeroU16>()
        .map(Some)
        .map_err(|_| CliError::Port)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[allow(clippy::unwrap_used)]
    fn private_accounts_are_repeatable_and_malformed_values_never_open_signup() {
        let first = "ab".repeat(32);
        let second = "cd".repeat(32);
        let cli = Cli::try_parse_from([
            "hub-mailbox",
            "--data-dir",
            "data",
            "--store-id",
            "11111111111111111111111111111111",
            "--mode",
            "private",
            "--allow-account",
            &first,
            "--allow-account",
            &second,
        ])
        .unwrap();
        let (_, _, options) = cli.resolve().unwrap();
        assert_eq!(options.allowed_accounts.len(), 2);
        // MB-4: an allowlist alone means private, as the installers pass it;
        // an explicit mode that disagrees is refused.
        let base = [
            "hub-mailbox",
            "--data-dir",
            "data",
            "--store-id",
            "11111111111111111111111111111111",
        ];
        let implied = Cli::try_parse_from(
            base.iter()
                .copied()
                .chain(["--allow-account", first.as_str()]),
        )
        .unwrap();
        assert_eq!(implied.resolve().unwrap().2.allowed_accounts.len(), 1);
        let public_with_list = Cli::try_parse_from(base.iter().copied().chain([
            "--mode",
            "public",
            "--allow-account",
            first.as_str(),
        ]))
        .unwrap();
        assert!(matches!(public_with_list.resolve(), Err(CliError::Mode)));
        let private_without =
            Cli::try_parse_from(base.iter().copied().chain(["--mode", "private"])).unwrap();
        assert!(matches!(private_without.resolve(), Err(CliError::Mode)));
        let public = Cli::try_parse_from(base).unwrap();
        assert!(public.resolve().unwrap().2.allowed_accounts.is_empty());
        for invalid in [
            "".to_owned(),
            "00".repeat(32),
            "AB".repeat(32),
            "ab".repeat(31),
        ] {
            assert!(parse_account(&invalid).is_err());
        }
    }
    #[test]
    fn gateway_override_disable_and_empty_configuration_are_explicit() {
        assert_eq!(
            resolve_push_gateway(
                Some("http://127.0.0.1:8450".into()),
                Some("other".into()),
                false
            )
            .as_deref(),
            Some("http://127.0.0.1:8450")
        );
        assert_eq!(
            resolve_push_gateway(None, Some("https://gateway.example".into()), false).as_deref(),
            Some("https://gateway.example")
        );
        assert_eq!(resolve_push_gateway(None, Some(String::new()), false), None);
        assert_eq!(
            resolve_push_gateway(Some("https://gateway.example".into()), None, true),
            None
        );
    }
    #[test]
    fn explicit_port_wins_and_empty_environment_is_unset() {
        let flag = NonZeroU16::new(7843);
        assert_eq!(resolve_port(None, None, false).ok(), Some(flag));
        assert_eq!(resolve_port(None, None, true).ok(), Some(None));
        assert_eq!(
            resolve_port(flag, Some(OsStr::new("invalid")), false).ok(),
            Some(flag)
        );
        assert_eq!(
            resolve_port(None, Some(OsStr::new("")), true).ok(),
            Some(None)
        );
        assert_eq!(
            resolve_port(None, Some(OsStr::new("7843")), false).ok(),
            Some(flag)
        );
    }
    #[test]
    fn port_refuses_zero_overflow_and_noninteger_values() {
        for value in ["0", "65536", "-1", "invalid", " 7843"] {
            assert!(matches!(
                resolve_port(None, Some(OsStr::new(value)), false),
                Err(CliError::Port)
            ));
        }
    }
    #[test]
    #[allow(clippy::unwrap_used)]
    fn the_stats_listener_is_off_by_default_and_loopback_only() {
        assert_eq!(resolve_stats_listen(None, None).unwrap(), None);
        assert_eq!(
            resolve_stats_listen(Some("127.0.0.1:9465".into()), None)
                .unwrap()
                .map(|address| address.port()),
            Some(9465)
        );
        assert!(matches!(
            resolve_stats_listen(Some("10.0.0.1:9465".into()), None),
            Err(CliError::StatsAddress)
        ));
        assert!(matches!(
            resolve_stats_listen(Some("not-an-address".into()), None),
            Err(CliError::StatsAddress)
        ));
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn link_previews_are_served_unless_turned_off() {
        let args = [
            "hub-mailbox",
            "--data-dir",
            "data",
            "--store-id",
            "11111111111111111111111111111111",
        ];
        let served = Cli::try_parse_from(args).unwrap().resolve().unwrap().2;
        assert!(served.link_previews);
        let off = Cli::try_parse_from(args.into_iter().chain(["--no-link-previews"]))
            .unwrap()
            .resolve()
            .unwrap()
            .2;
        assert!(!off.link_previews);
    }

    #[test]
    fn current_arguments_have_no_retired_drain_or_resolver_controls() {
        let args = [
            "hub-mailbox",
            "--data-dir",
            "data",
            "--store-id",
            "11111111111111111111111111111111",
            "--local-only",
        ];
        assert!(Cli::try_parse_from(args).is_ok());
        assert!(Cli::try_parse_from(args.into_iter().chain(["--drain-only"])).is_err());
        assert!(Cli::try_parse_from(args.into_iter().chain(["--first-contact-work"])).is_err());
    }

    #[test]
    fn store_identity_and_cache_are_bounded_before_native_startup() {
        for id in [
            "",
            "00",
            "00000000000000000000000000000000",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "1111111111111111111111111111111111",
        ] {
            let parsed =
                Cli::try_parse_from(["hub-mailbox", "--data-dir", "data", "--store-id", id]);
            assert!(matches!(
                parsed.map_err(|_| CliError::StoreId).and_then(Cli::resolve),
                Err(CliError::StoreId)
            ));
        }
        for cache in ["0", "513"] {
            let parsed = Cli::try_parse_from([
                "hub-mailbox",
                "--data-dir",
                "data",
                "--store-id",
                "11111111111111111111111111111111",
                "--cache-mib",
                cache,
            ]);
            assert!(matches!(
                parsed.map_err(|_| CliError::Cache).and_then(Cli::resolve),
                Err(CliError::Cache)
            ));
        }
    }
}
