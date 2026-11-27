//! `yappers-server`: one headless process that mirrors Spaces and runs bots.
//!
//! The server is one ordinary Yappers account (flagged as a bot account) on this machine. It
//! joins Spaces with an invite link, keeps the history and files of the Spaces the operator
//! turns the mirror on for (it needs the `mirror_space` role there), and runs the operator's
//! bot scripts as that account. See `deploy/server/README.md` and `docs/bots.md`.
mod bots;
mod config;
mod control;
mod paths;
mod secret;
mod update;

use clap::{Parser, Subcommand};
use config::{BotSource, Config, Files};
use control::Request;
use hub_desktop_lib::server::ServerAccount;
use paths::Paths;
use std::{collections::BTreeSet, path::PathBuf, process::ExitCode, sync::Arc};

#[derive(Parser, Debug)]
#[command(
    name = "yappers-server",
    version,
    about = "Mirror Yappers Spaces and run bots"
)]
struct Cli {
    /// The config folder (key file, server.json); default per platform, or YAPPERS_SERVER_CONFIG_DIR.
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    /// The data folder (the account's store, bot packages); or YAPPERS_SERVER_DATA_DIR.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum Command {
    /// Create the server's account (a bot account) and its key file.
    Init {
        /// The name members see.
        #[arg(long, default_value = "Yappers server")]
        name: String,
    },
    /// Join a Space with an invite or join link.
    Join { link: String },
    /// Leave a Space (its mirror stops first).
    Leave { space: String },
    /// Turn a Space's mirror on or off.
    Mirror {
        #[arg(value_parser = ["on", "off"])]
        state: String,
        space: String,
        /// all, none, recent (30 days) or recent:<days>; history is kept in every mode.
        #[arg(long)]
        files: Option<String>,
        /// The Space's storage limit: 25G, 2T, ... or unlimited.
        #[arg(long)]
        limit: Option<String>,
    },
    /// Add, update, remove or list bots.
    Bot {
        #[command(subcommand)]
        command: BotCommand,
    },
    /// Run in the foreground: mirrors and bots, until stopped.
    Run,
    /// Show the account, Spaces, mirrors, bots and network.
    Status,
    /// Install the newest signed release, report it with --check, or `update rollback`.
    #[command(args_conflicts_with_subcommands = true)]
    Update {
        #[arg(long)]
        check: bool,
        #[command(subcommand)]
        action: Option<UpdateAction>,
    },
    /// Print the version.
    Version,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum UpdateAction {
    /// Put the binary the last update replaced back.
    Rollback,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum BotCommand {
    /// Add a bot from a script you manage, or a package (GitHub, zip URL, local zip or folder).
    Add {
        name: String,
        #[arg(long, conflicts_with = "from", required_unless_present = "from")]
        script: Option<PathBuf>,
        /// github:<owner>/<repo>[/<path>][@<ref>], https://github.com/.../tree/<ref>/<path>,
        /// https://.../bot.zip, or a local .zip or folder.
        #[arg(long)]
        from: Option<String>,
        /// Only these Spaces' events reach it (repeatable); default every Space.
        #[arg(long = "space")]
        spaces: Vec<String>,
        /// Enable a package without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Fetch a package bot's source again, show what changed and ask again.
    Update {
        name: String,
        #[arg(long)]
        yes: bool,
    },
    Remove {
        name: String,
    },
    List,
}

fn main() -> ExitCode {
    #[cfg(unix)]
    // SAFETY: called first, before any thread exists; every file the store and vaults create
    // is then private to the server user.
    unsafe {
        libc::umask(0o077);
    }
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("YAPPERS_SERVER_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,yappers_server=info")),
        )
        .init();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("yappers-server: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime
        .block_on(runtime.spawn(run(cli)))
        .unwrap_or_else(|error| Err(error.to_string()));
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    match result {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("yappers-server: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<String, String> {
    let command = cli.command;
    match command {
        Command::Version => return Ok(format!("yappers-server {}", update::VERSION)),
        Command::Update { check, action } => {
            let config = update::config();
            return match action {
                Some(UpdateAction::Rollback) => update::rollback(&config),
                None => update::run(check, &config).await,
            };
        }
        _ => {}
    }
    let paths = Paths::resolve(cli.config_dir, cli.data_dir)?;
    paths::private_directory(&paths.config)?;
    paths::private_directory(&paths.data)?;
    match command {
        Command::Init { name } => init(&paths, name).await,
        Command::Run => daemon(&paths).await,
        Command::Bot { command } => bot(&paths, command).await,
        Command::Join { link } => forward(&paths, Request::Join { link }).await,
        Command::Leave { space } => forward(&paths, Request::Leave { space }).await,
        Command::Mirror {
            state,
            space,
            files,
            limit,
        } => {
            // Checked here, so a typo never reaches the daemon.
            if let Some(files) = &files {
                Files::parse(files)?;
            }
            if let Some(limit) = &limit {
                config::parse_limit(limit)?;
            }
            forward(
                &paths,
                Request::Mirror {
                    space,
                    on: state == "on",
                    files,
                    limit,
                },
            )
            .await
        }
        Command::Status => forward(&paths, Request::Status).await,
        Command::Version | Command::Update { .. } => unreachable!("answered above"),
    }
}

async fn open(paths: &Paths, create: bool) -> Result<ServerAccount, String> {
    let source = secret::source(paths)?;
    let password = if create {
        secret::create(&source)?
    } else {
        secret::read(&source)?
    };
    ServerAccount::open(paths.account_dir(), &password, create)
        .await
        .map_err(|error| match error.code() {
            "server_not_initialized" => "no server account here; run `yappers-server init`".into(),
            "server_password_refused" => {
                "the server key does not open this data folder (wrong key file or passphrase)"
                    .into()
            }
            code => format!("cannot open the server account: {code}"),
        })
}

async fn init(paths: &Paths, name: String) -> Result<String, String> {
    if control::running(paths).await {
        return Err("the server is running; stop it first".into());
    }
    if hub_desktop_lib::server::is_initialized(&paths.account_dir()) {
        return Err(format!(
            "{} already holds a server account",
            paths.account_dir().display()
        ));
    }
    let account = open(paths, true).await?;
    let named = account.set_profile(Some(name), None).await;
    let id = account.account_id().unwrap_or_default();
    account.shutdown().await;
    named.map_err(|e| e.to_string())?;
    Config::load(paths)?.save(paths)?;
    Ok(format!(
        "Server account {id} created.\nKey file: {}\nData: {}\nKeep the key file safe and apart from the data; without it the data cannot be opened.",
        match secret::source(paths)? {
            secret::Source::KeyFile(path) => path.display().to_string(),
            secret::Source::Passphrase => format!("({} passphrase)", secret::PASSPHRASE_ENV),
        },
        paths.data.display()
    ))
}

/// Hands `request` to a running server, or opens the account for it alone.
async fn forward(paths: &Paths, request: Request) -> Result<String, String> {
    if let Some(reply) = control::request(paths, &request).await? {
        return Ok(reply);
    }
    let account = Arc::new(open(paths, false).await?);
    if !matches!(request, Request::Status) {
        account.start().await;
    }
    let result = execute(paths, &account, None, request).await;
    account.shutdown().await;
    result
}

/// Executes one request on an open account. With `bots`, a running server also restarts what
/// changed.
async fn execute(
    paths: &Paths,
    account: &Arc<ServerAccount>,
    bots: Option<&Arc<bots::host::Runtime>>,
    request: Request,
) -> Result<String, String> {
    match request {
        Request::Join { link } => {
            let space = account.join(link, None).await.map_err(|e| {
                match e.code().strip_prefix("server_join_pending:") {
                    Some(space) => format!("asked to join {space}; a moderator must approve it"),
                    None => format!("join refused: {e}"),
                }
            })?;
            Ok(format!("Joined {space}."))
        }
        Request::Leave { space } => {
            account
                .leave(space.clone())
                .await
                .map_err(|e| e.to_string())?;
            let mut config = Config::load(paths)?;
            if config.mirrors.remove(&space).is_some() {
                config.save(paths)?;
                account.set_mirror_file_modes(&config.file_modes());
            }
            Ok(format!("Left {space}."))
        }
        Request::Mirror {
            space,
            on,
            files,
            limit,
        } => {
            let mut config = Config::load(paths)?;
            let limit = limit.as_deref().map(config::parse_limit).transpose()?;
            account
                .set_mirror(space.clone(), on, limit)
                .await
                .map_err(|e| match e.code() {
                    "scoped_mirror_not_permitted" => format!(
                        "the server may not mirror {space}: give its account the Mirror Space role there"
                    ),
                    code => format!("mirror refused: {code}"),
                })?;
            if on {
                let files = files.as_deref().map(Files::parse).transpose()?;
                let entry = config
                    .mirrors
                    .entry(space.clone())
                    .or_insert(config::Mirror { files: Files::All });
                if let Some(files) = files {
                    entry.files = files;
                }
            } else {
                config.mirrors.remove(&space);
            }
            config.save(paths)?;
            account.set_mirror_file_modes(&config.file_modes());
            Ok(format!(
                "Mirror {} for {space}.",
                if on { "on" } else { "off" }
            ))
        }
        Request::Status => {
            let mut status = account.status().await.map_err(|e| e.to_string())?;
            let config = Config::load(paths)?;
            status["fileModes"] = serde_json::to_value(&config.mirrors).unwrap_or_default();
            let counters = bots.map(|b| b.counters()).unwrap_or_default();
            status["bots"] = config
                .bots
                .iter()
                .map(|(name, bot)| {
                    let running = counters.get(name);
                    serde_json::json!({"name": name, "enabled": bot.enabled,
                        "running": running.is_some(),
                        "starts": running.map(|c| c.0),
                        "droppedEvents": running.map(|c| c.1)})
                })
                .collect();
            serde_json::to_string_pretty(&status).map_err(|e| e.to_string())
        }
        Request::ReloadBots => {
            let Some(runtime) = bots else {
                return Ok(String::new());
            };
            start_bots(runtime, &Config::load(paths)?);
            Ok("Bots reloaded.".into())
        }
    }
}

/// Starts every enabled bot of `config` and stops the others.
fn start_bots(runtime: &Arc<bots::host::Runtime>, config: &Config) {
    for name in runtime.names() {
        if !config.bots.get(&name).is_some_and(|bot| bot.enabled) {
            runtime.stop(&name);
        }
    }
    for (name, bot) in config.bots.iter().filter(|(_, bot)| bot.enabled) {
        runtime.start(
            bots::spec(name, bot),
            bot.spaces.iter().cloned().collect::<BTreeSet<_>>(),
        );
    }
}

async fn daemon(paths: &Paths) -> Result<String, String> {
    if control::running(paths).await {
        return Err("the server is already running".into());
    }
    let account = Arc::new(open(paths, false).await?);
    let config = Config::load(paths)?;
    // Packages find the SDKs of this server's own release.
    bots::write_sdks(&paths.sdk_root())?;
    account.set_mirror_file_modes(&config.file_modes());
    account.start().await;
    let runtime =
        bots::host::Runtime::new(Arc::clone(&account), bots::supervisor::Limits::default());
    start_bots(&runtime, &config);
    tokio::spawn(Arc::clone(&runtime).run_events());
    tracing::info!(account = ?account.account_id(), "yappers-server running");
    let served = control::serve(
        paths,
        |request| {
            let account = Arc::clone(&account);
            let runtime = Arc::clone(&runtime);
            async move { execute(paths, &account, Some(&runtime), request).await }
        },
        shutdown_signal(),
    )
    .await;
    for name in runtime.names() {
        runtime.stop(&name);
    }
    account.shutdown().await;
    served.map(|()| "Stopped.".into())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn bot(paths: &Paths, command: BotCommand) -> Result<String, String> {
    let mut config = Config::load(paths)?;
    let reply = match command {
        BotCommand::List => {
            if config.bots.is_empty() {
                return Ok("No bots.".into());
            }
            return Ok(config
                .bots
                .iter()
                .map(|(name, bot)| {
                    let source = match &bot.source {
                        BotSource::Script { path } => format!("script {path}"),
                        BotSource::Package { from, pin } => format!("{from} @ {pin}"),
                    };
                    let spaces = if bot.spaces.is_empty() {
                        "every Space".into()
                    } else {
                        bot.spaces.join(", ")
                    };
                    format!(
                        "{name}  {}  {source}  ({spaces})",
                        if bot.enabled { "on" } else { "off" }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"));
        }
        BotCommand::Remove { name } => {
            if config.bots.remove(&name).is_none() {
                return Err(format!("no bot {name}"));
            }
            config.save(paths)?;
            let _ = std::fs::remove_dir_all(paths.packages_dir().join(&name));
            format!("Removed {name}.")
        }
        BotCommand::Add {
            name,
            script,
            from,
            spaces,
            yes,
        } => {
            if !bots::protocol::valid_name(&name) {
                return Err("a bot name is 1-32 of [a-z0-9_-]".into());
            }
            if config.bots.contains_key(&name) {
                return Err(format!(
                    "a bot {name} exists; `bot update {name}` or remove it first"
                ));
            }
            let added = match (script, from) {
                (Some(script), _) => {
                    let (program, args, dir) = bots::command_for_script(&script)?;
                    config::Bot {
                        source: BotSource::Script {
                            path: script.display().to_string(),
                        },
                        program,
                        args,
                        dir: dir.display().to_string(),
                        spaces,
                        enabled: true,
                    }
                }
                (None, Some(from)) => {
                    let Some(bot) = add_package(paths, &name, &from, spaces, yes, None).await?
                    else {
                        return Ok("Not added.".into());
                    };
                    bot
                }
                (None, None) => return Err("--script or --from is required".into()),
            };
            config.bots.insert(name.clone(), added);
            config.save(paths)?;
            format!("Added {name}.")
        }
        BotCommand::Update { name, yes } => {
            let Some(current) = config.bots.get(&name).cloned() else {
                return Err(format!("no bot {name}"));
            };
            let BotSource::Package { from, .. } = &current.source else {
                return Err(format!(
                    "{name} runs a script you manage; there is nothing to fetch"
                ));
            };
            let old = bots::package::read_manifest(&paths.packages_dir().join(&name)).ok();
            let Some(updated) = add_package(
                paths,
                &name,
                from,
                current.spaces.clone(),
                yes,
                old.as_ref(),
            )
            .await?
            else {
                return Ok("Not updated.".into());
            };
            config.bots.insert(name.clone(), updated);
            config.save(paths)?;
            format!("Updated {name}.")
        }
    };
    let _ = control::request(paths, &Request::ReloadBots).await;
    Ok(reply)
}

/// Fetches, shows and (once accepted) installs a package; `None` when the operator said no.
async fn add_package(
    paths: &Paths,
    name: &str,
    from: &str,
    spaces: Vec<String>,
    yes: bool,
    previous: Option<&bots::package::Manifest>,
) -> Result<Option<config::Bot>, String> {
    use bots::package;
    let source = package::Source::parse(from)?;
    let bots_dir = paths.packages_dir();
    paths::private_directory(&bots_dir)?;
    bots::write_sdks(&paths.sdk_root())?;
    let staging = bots_dir.join(format!(".staging-{name}"));
    let _ = std::fs::remove_dir_all(&staging);
    let fetched = match package::fetch(&source, &staging).await {
        Ok(fetched) => fetched,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    let mut text = package::summary(&fetched.manifest, from, &fetched.pin);
    if let Some(previous) = previous {
        text.push_str("Changes since the installed version:\n");
        text.push_str(&package::diff(previous, &fetched.manifest));
    }
    let accepted = package::confirm(
        &text,
        yes,
        &mut std::io::stdin().lock(),
        &mut std::io::stderr(),
    );
    if !accepted {
        let _ = std::fs::remove_dir_all(&staging);
        return Ok(None);
    }
    let target = bots_dir.join(name);
    package::install(&staging, &target)?;
    let entry = target.join(&fetched.manifest.entry);
    Ok(Some(config::Bot {
        source: BotSource::Package {
            from: from.to_owned(),
            pin: fetched.pin,
        },
        program: fetched.manifest.runtime.program().to_owned(),
        args: vec![entry.display().to_string()],
        dir: target.display().to_string(),
        spaces,
        enabled: true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("yappers-server").chain(args.iter().copied()))
    }

    #[test]
    fn the_cli_parses_every_command() {
        assert_eq!(
            parse(&["init"]).unwrap().command,
            Command::Init {
                name: "Yappers server".into()
            }
        );
        assert_eq!(
            parse(&["join", "https://yappers.io/j/x"]).unwrap().command,
            Command::Join {
                link: "https://yappers.io/j/x".into()
            }
        );
        assert_eq!(
            parse(&["leave", "ab"]).unwrap().command,
            Command::Leave { space: "ab".into() }
        );
        assert_eq!(
            parse(&[
                "mirror", "on", "ab", "--files", "recent:7", "--limit", "25G"
            ])
            .unwrap()
            .command,
            Command::Mirror {
                state: "on".into(),
                space: "ab".into(),
                files: Some("recent:7".into()),
                limit: Some("25G".into())
            }
        );
        assert!(parse(&["mirror", "maybe", "ab"]).is_err());
        assert_eq!(
            parse(&[
                "bot", "add", "echo", "--script", "bot.mjs", "--space", "a", "--space", "b"
            ])
            .unwrap()
            .command,
            Command::Bot {
                command: BotCommand::Add {
                    name: "echo".into(),
                    script: Some("bot.mjs".into()),
                    from: None,
                    spaces: vec!["a".into(), "b".into()],
                    yes: false
                }
            }
        );
        assert!(matches!(
            parse(&["bot", "add", "echo", "--from", "github:o/r", "--yes"])
                .unwrap()
                .command,
            Command::Bot {
                command: BotCommand::Add { yes: true, .. }
            }
        ));
        assert!(parse(&["bot", "add", "echo"]).is_err());
        assert!(parse(&["bot", "add", "echo", "--script", "a", "--from", "b"]).is_err());
        assert!(matches!(
            parse(&["bot", "update", "echo"]).unwrap().command,
            Command::Bot {
                command: BotCommand::Update { .. }
            }
        ));
        assert!(matches!(
            parse(&["bot", "remove", "echo"]).unwrap().command,
            Command::Bot {
                command: BotCommand::Remove { .. }
            }
        ));
        assert!(matches!(
            parse(&["bot", "list"]).unwrap().command,
            Command::Bot {
                command: BotCommand::List
            }
        ));
        assert_eq!(parse(&["run"]).unwrap().command, Command::Run);
        assert_eq!(parse(&["status"]).unwrap().command, Command::Status);
        assert_eq!(
            parse(&["update", "--check"]).unwrap().command,
            Command::Update {
                check: true,
                action: None
            }
        );
        assert_eq!(
            parse(&["update", "rollback"]).unwrap().command,
            Command::Update {
                check: false,
                action: Some(UpdateAction::Rollback)
            }
        );
        assert!(parse(&["update", "--check", "rollback"]).is_err());
        assert_eq!(parse(&["version"]).unwrap().command, Command::Version);
        let dirs = parse(&["--config-dir", "/c", "status", "--data-dir", "/d"]).unwrap();
        assert_eq!(dirs.config_dir, Some("/c".into()));
        assert_eq!(dirs.data_dir, Some("/d".into()));
    }

    #[tokio::test]
    async fn adding_a_package_asks_records_its_pin_and_yes_installs() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("config"),
            data: root.path().join("data"),
        };
        let package = root.path().join("echo-src");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("yappers-bot.json"),
            r#"{"v":1,"name":"echo","runtime":"node","entry":"bot.mjs","permissions":["send_message"]}"#,
        )
        .unwrap();
        std::fs::write(package.join("bot.mjs"), "console.log(1)").unwrap();
        let from = package.display().to_string();
        let added = add_package(&paths, "echo", &from, vec![], true, None)
            .await
            .unwrap()
            .unwrap();
        let BotSource::Package { pin, .. } = &added.source else {
            panic!()
        };
        assert_eq!(pin.len(), 64);
        assert_eq!(added.program, "node");
        assert!(PathBuf::from(&added.args[0]).ends_with("bot.mjs"));
        assert!(paths.packages_dir().join("echo/bot.mjs").is_file());
        assert!(paths.sdk_root().join("sdk-js/yappers-bot.mjs").is_file());
        assert!(!paths.packages_dir().join(".staging-echo").exists());
    }
}
