use std::{
    ffi::OsStr,
    fs::File,
    future::Future,
    io::Write,
    net::SocketAddr,
    num::NonZeroU16,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use clap::Parser;
use hub_mailbox::{
    DEFAULT_MAILBOX_OBSERVABILITY_ADDR, MailboxObservabilityServer, MailboxPushSettings,
    MailboxRouteFile, MailboxService, MailboxServiceConfig, load_mailbox_policy,
};
use hub_net::{CustomRelays, EndpointMode, RelayChoice};

const PUBLIC_ENDPOINT_ONLINE_TIMEOUT: Duration = Duration::from_secs(30);
/// The environment variable that gives the UDP port to bind when
/// `--bind-port` is absent.
const BIND_PORT_ENV: &str = "HUB_MAILBOX_BIND_PORT";

#[derive(Debug, Parser)]
#[command(name = "hub-mailbox")]
#[command(about = "Default Hub resolver and durable mailbox service")]
struct Cli {
    /// Service data directory. Defaults to HUB_MAILBOX_DATA_DIR or platform data.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Bind a loopback-only endpoint without relay or discovery services.
    #[arg(long)]
    local_only: bool,
    /// Reject new resolver/submit/refresh writes while preserving queue drain operations.
    #[arg(long)]
    drain_only: bool,
    /// Loopback health and metrics bind address.
    #[arg(long, default_value = DEFAULT_MAILBOX_OBSERVABILITY_ADDR)]
    health_bind: SocketAddr,
    /// Bind the endpoint's UDP sockets, IPv4 and IPv6 (loopback only with --local-only),
    /// to this port, so the direct addresses in the client config survive a restart.
    /// Open the port in the firewall. Defaults to HUB_MAILBOX_BIND_PORT, else a random port.
    #[arg(long, value_name = "PORT", value_parser = parse_bind_port)]
    bind_port: Option<NonZeroU16>,
    /// Home the endpoint on this relay instead of the build's default relays, so the client
    /// config names it: a mailbox beside its operator's own relay. Up to three, each an https
    /// URL as the app's custom relay setting takes it.
    #[arg(long = "relay-url", value_name = "URL")]
    relay_urls: Vec<String>,
    /// Write Hub client endpoint JSON after the Iroh endpoint becomes dialable.
    #[arg(long)]
    write_client_config: Option<PathBuf>,
    /// The operator policy file (TOML, a `[policy]` table): quotas, the store's budget,
    /// stranger caps, inactivity, rates and work. Without it the defaults run;
    /// deploy/hub-mailbox/config.example.toml lists every key. An invalid file refuses the
    /// start.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Ask proof of work of strangers' submissions even when the policy file turns it off
    /// (backlog item 7h; the default policy asks it already). Clients solve it when asked.
    #[arg(long)]
    first_contact_work: bool,
    /// Wake offline devices through the push gateway at this URL (`https`, or
    /// `http` on loopback) instead of the build's default one (R5). Devices
    /// that registered get a content-free wake when mail for them arrives.
    #[arg(long, value_name = "URL")]
    push_gateway: Option<String>,
    /// Run without push: no wake is sent and no push registration kept, as a
    /// self-hosted mailbox's installer may choose.
    #[arg(long, conflicts_with = "push_gateway")]
    no_push: bool,
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hub-mailbox: {error}");
            ExitCode::FAILURE
        }
    }
}

type RunError = Box<dyn std::error::Error + Send + Sync>;

async fn run() -> Result<(), RunError> {
    let cli = Cli::parse();
    // The signal handlers go in first (net-room-mailbox #1): a stop at any
    // moment from here on, during the store open, the wait for a relay or
    // while serving, shuts down cleanly instead of killing the process with
    // the database open.
    let shutdown = shutdown_signal()?;
    serve(cli, shutdown).await
}

/// SIGTERM, which systemd, `docker stop` and `kill` send, or SIGINT.
#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// Ctrl+C, or the console closing.
#[cfg(windows)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    let mut close = tokio::signal::windows::ctrl_close()?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = close.recv() => {}
        }
    })
}

/// Runs the service until `shutdown` completes, then stops it within its
/// bounds; a `shutdown` before the service is up stops the start.
async fn serve(cli: Cli, shutdown: impl Future<Output = ()>) -> Result<(), RunError> {
    tokio::pin!(shutdown);
    let endpoint_mode = if cli.local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let bind_port = resolve_bind_port(cli.bind_port, std::env::var_os(BIND_PORT_ENV).as_deref())?;
    let relays = relay_choice(&cli.relay_urls)?;
    // The policy is read before anything else is touched: an invalid file starts nothing.
    let policy = load_mailbox_policy(cli.config.as_deref(), cli.first_contact_work)?;
    let config = MailboxServiceConfig::load_or_create(cli.data_dir.as_deref(), endpoint_mode)?
        .with_policy(policy)
        .with_relays(relays)
        .with_push(MailboxPushSettings::from_flags(
            cli.push_gateway.clone(),
            cli.no_push,
        ));
    let config = match bind_port {
        Some(port) => config.with_bind_port(port),
        None => config,
    };
    let config = if cli.drain_only {
        config.enter_drain_only()?
    } else {
        config
    };
    // Dropping the start future on a stop drops what it opened, the store
    // among it, with their destructors: the database closes cleanly.
    let service = tokio::select! {
        biased;
        () = &mut shutdown => {
            println!("mailbox_stopped=before_start");
            return Ok(());
        }
        service = MailboxService::start(config) => service?,
    };
    let observability = tokio::select! {
        biased;
        () = &mut shutdown => None,
        started = announce(&cli, &service) => Some(started),
    };
    let observability = match observability {
        Some(Ok(observability)) => observability,
        Some(Err(error)) => {
            if let Err(shutdown_error) = service.shutdown().await {
                eprintln!("hub-mailbox: {shutdown_error}");
            }
            return Err(error);
        }
        None => {
            println!("mailbox_stopped=during_start");
            return Ok(service.shutdown().await?);
        }
    };
    shutdown.await;
    // The observability server reads the store only through a weak handle,
    // so its own bounded shutdown runs beside the service's.
    let (service_result, observability_result) =
        tokio::join!(service.shutdown(), observability.shutdown());
    service_result?;
    observability_result?;
    Ok(())
}

/// Waits for a relay when the client config needs one, writes the config,
/// prints the service's facts and starts the observability server.
async fn announce(
    cli: &Cli,
    service: &MailboxService,
) -> Result<MailboxObservabilityServer, RunError> {
    if let Some(path) = &cli.write_client_config {
        if !cli.local_only {
            tokio::time::timeout(PUBLIC_ENDPOINT_ONLINE_TIMEOUT, service.wait_until_online())
                .await
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "public mailbox endpoint did not connect to a relay within 30 seconds",
                    )
                })?;
        }
        write_client_config(path, &service.endpoint_addr(), !cli.local_only)?;
        println!("mailbox_client_config={}", path.display());
    }
    println!("mailbox_endpoint_id={}", service.endpoint_id());
    println!("mailbox_data_dir={}", service.data_dir().display());
    println!("mailbox_mode={}", service.mode().as_str());
    match &cli.config {
        Some(path) => println!("mailbox_policy={}", path.display()),
        None => println!("mailbox_policy=defaults"),
    }
    let observability =
        MailboxObservabilityServer::start(service.health(), cli.health_bind).await?;
    println!("mailbox_observability_addr={}", observability.local_addr());
    Ok(observability)
}

/// The UDP port to bind: `--bind-port`, else `HUB_MAILBOX_BIND_PORT` (given
/// as `environment`; an empty one counts as unset), else none.
fn resolve_bind_port(
    flag: Option<NonZeroU16>,
    environment: Option<&OsStr>,
) -> Result<Option<NonZeroU16>, String> {
    if flag.is_some() {
        return Ok(flag);
    }
    let Some(value) = environment.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .ok_or_else(|| format!("{BIND_PORT_ENV} is not valid text"))?;
    parse_bind_port(value)
        .map(Some)
        .map_err(|message| format!("{BIND_PORT_ENV}: {message}"))
}

/// The relays `--relay-url` names, checked as the app's custom relays are;
/// the build's default relays without any.
fn relay_choice(urls: &[String]) -> Result<RelayChoice, String> {
    if urls.is_empty() {
        return Ok(RelayChoice::Default);
    }
    CustomRelays::parse(urls)
        .map(RelayChoice::Custom)
        .map_err(|error| format!("--relay-url: {error}"))
}

/// A UDP port number from 1 to 65535.
fn parse_bind_port(value: &str) -> Result<NonZeroU16, String> {
    value
        .parse::<NonZeroU16>()
        .map_err(|_| format!("`{value}` is not a UDP port from 1 to 65535"))
}

fn write_client_config(
    path: &Path,
    address: &iroh::EndpointAddr,
    require_relay: bool,
) -> Result<(), std::io::Error> {
    // A public route goes out with every link: only the mailbox's public
    // addresses, as many as a client takes.
    let route = if require_relay {
        MailboxRouteFile::public_from_endpoint_addr(address)
    } else {
        MailboxRouteFile::from_endpoint_addr(address)
    };
    if require_relay && route.relay_urls.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "public mailbox client config requires a relay URL",
        ));
    }
    let mut file = File::create(path)?;
    serde_json::to_writer_pretty(&mut file, &route).map_err(std::io::Error::other)?;
    writeln!(file)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploy_flags_default_public_transport_and_loopback_health() {
        let defaults = Cli::try_parse_from(["hub-mailbox"]).unwrap();
        assert!(!defaults.local_only);
        assert!(!defaults.drain_only);
        assert!(defaults.data_dir.is_none());
        assert!(defaults.bind_port.is_none());
        assert!(defaults.write_client_config.is_none());
        assert!(defaults.config.is_none());
        assert!(!defaults.first_contact_work);
        assert!(defaults.relay_urls.is_empty());
        assert!(defaults.push_gateway.is_none() && !defaults.no_push);
        assert_eq!(
            defaults.health_bind,
            DEFAULT_MAILBOX_OBSERVABILITY_ADDR
                .parse::<SocketAddr>()
                .unwrap()
        );

        let configured = Cli::try_parse_from([
            "hub-mailbox",
            "--local-only",
            "--drain-only",
            "--data-dir",
            "test-data",
            "--health-bind",
            "127.0.0.1:0",
            "--bind-port",
            "4433",
            "--write-client-config",
            "mailbox-client.json",
            "--config",
            "hub-mailbox.toml",
            "--first-contact-work",
            "--relay-url",
            "https://relay.example.org",
            "--push-gateway",
            "http://127.0.0.1:8450",
        ])
        .unwrap();
        assert!(configured.local_only);
        assert!(configured.drain_only);
        assert_eq!(configured.data_dir, Some(PathBuf::from("test-data")));
        assert_eq!(configured.health_bind, "127.0.0.1:0".parse().unwrap());
        assert_eq!(configured.bind_port, NonZeroU16::new(4433));
        assert_eq!(
            configured.write_client_config,
            Some(PathBuf::from("mailbox-client.json"))
        );
        assert_eq!(configured.config, Some(PathBuf::from("hub-mailbox.toml")));
        assert!(configured.first_contact_work);
        assert_eq!(configured.relay_urls, vec!["https://relay.example.org"]);
        assert_eq!(
            configured.push_gateway.as_deref(),
            Some("http://127.0.0.1:8450")
        );
        assert!(
            Cli::try_parse_from(["hub-mailbox", "--no-push", "--push-gateway", "http://x"])
                .is_err()
        );
    }

    #[test]
    fn relay_urls_follow_the_custom_relay_rules() {
        assert_eq!(relay_choice(&[]), Ok(RelayChoice::Default));
        let urls = ["https://relay.example.org".to_owned()];
        assert_eq!(
            relay_choice(&urls),
            Ok(RelayChoice::Custom(CustomRelays::parse(&urls).unwrap()))
        );
        for bad in [
            vec!["ftp://relay.example.org".to_owned()],
            vec!["https://relay.example.org/relay".to_owned()],
            vec!["https://a.example.org".to_owned(); 4],
        ] {
            let error = relay_choice(&bad).unwrap_err();
            assert!(error.starts_with("--relay-url: "), "{error}");
        }
    }

    #[test]
    fn the_bind_port_flag_takes_only_udp_port_numbers() {
        for value in ["0", "65536", "abc", "4433x", ""] {
            let error = Cli::try_parse_from(["hub-mailbox", "--bind-port", value]).unwrap_err();
            assert_eq!(
                error.kind(),
                clap::error::ErrorKind::ValueValidation,
                "{value:?}"
            );
            assert!(
                error
                    .to_string()
                    .contains("is not a UDP port from 1 to 65535"),
                "{value:?}"
            );
        }
        let highest = Cli::try_parse_from(["hub-mailbox", "--bind-port", "65535"]).unwrap();
        assert_eq!(highest.bind_port, NonZeroU16::new(u16::MAX));
    }

    #[test]
    fn the_bind_port_comes_from_the_flag_then_the_environment() {
        let flag = NonZeroU16::new(4433);
        let environment = OsStr::new("5544");
        assert_eq!(resolve_bind_port(flag, Some(environment)), Ok(flag));
        assert_eq!(
            resolve_bind_port(flag, Some(OsStr::new("not a port"))),
            Ok(flag)
        );
        assert_eq!(
            resolve_bind_port(None, Some(environment)),
            Ok(NonZeroU16::new(5544))
        );
        assert_eq!(resolve_bind_port(None, None), Ok(None));
        // An empty variable counts as unset.
        assert_eq!(resolve_bind_port(None, Some(OsStr::new(""))), Ok(None));

        for bad in ["0", "70000", "port"] {
            let error = resolve_bind_port(None, Some(OsStr::new(bad))).unwrap_err();
            assert!(error.starts_with("HUB_MAILBOX_BIND_PORT: "), "{error}");
            assert!(error.contains(bad), "{error}");
        }
    }

    #[test]
    fn client_config_uses_stable_hub_owned_json_fields() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("client.json");
        let address = iroh::EndpointAddr::new(iroh::SecretKey::from_bytes(&[41; 32]).public())
            .with_ip_addr("127.0.0.1:4433".parse().unwrap());
        write_client_config(&path, &address, false).unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(value["endpoint_id"].as_str().unwrap().len(), 64);
        assert_eq!(value["direct_addresses"][0], "127.0.0.1:4433");
        assert_eq!(value["relay_urls"], serde_json::json!([]));
    }

    fn local_cli(data_dir: &Path) -> Cli {
        Cli::try_parse_from([
            OsStr::new("hub-mailbox"),
            OsStr::new("--local-only"),
            OsStr::new("--health-bind"),
            OsStr::new("127.0.0.1:0"),
            OsStr::new("--data-dir"),
            data_dir.as_os_str(),
        ])
        .unwrap()
    }

    /// Whether the store in `data_dir` opens without the repair an unclean
    /// shutdown leaves.
    fn closed_cleanly(data_dir: &Path) -> bool {
        let store = hub_mailbox::MailboxStore::open(data_dir).unwrap();
        !store
            .run_deferred_audit(2_000_000_000_000, &|| false)
            .unwrap()
            .file_repaired
    }

    /// net-room-mailbox #1: a stop before the start finishes, or while the
    /// service serves, ends the run cleanly and leaves a store that opens
    /// without repair.
    #[tokio::test]
    async fn a_stop_at_any_moment_closes_the_store_cleanly() {
        let directory = tempfile::tempdir().unwrap();
        serve(local_cli(directory.path()), std::future::ready(()))
            .await
            .unwrap();

        // Serving: the stop comes once the service answers.
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let run = tokio::spawn(serve(local_cli(directory.path()), async move {
            let _ = stopped.await;
        }));
        tokio::time::sleep(Duration::from_millis(500)).await;
        stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(15), run)
            .await
            .expect("shutdown stays within its bounds")
            .unwrap()
            .unwrap();
        assert!(closed_cleanly(directory.path()));
    }

    #[test]
    fn public_client_config_rejects_missing_relay_url() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("client.json");
        let address = iroh::EndpointAddr::new(iroh::SecretKey::from_bytes(&[42; 32]).public())
            .with_ip_addr("127.0.0.1:4433".parse().unwrap());

        let error = write_client_config(&path, &address, true).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::NotConnected);
        assert!(!path.exists());
    }
}
