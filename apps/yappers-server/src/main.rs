//! `yappers-server`: one headless process that hosts many bots.
//!
//! Each bot is its own Yappers account (its own identity, name and avatar, flagged as a bot)
//! with its own runtime in this one process; its script runs as a child process. A bot joins
//! Spaces with invite links, can mirror Spaces it holds the `mirror_space` role in, and can be
//! paired to an owner who manages it from the app. See `deploy/server/README.md` and
//! `docs/bots.md`.
mod control;

mod paths;
mod secret;
mod update;

use clap::{Args, Parser, Subcommand};
use control::Request;
use hub_bot_host::bot::{self, Origin};
use hub_bot_host::control::ControlCommand;
use hub_bot_host::files::private_directory;
use hub_bot_host::package;
use hub_desktop_lib::headless_account::{LoadedBot, Protector};
use paths::Paths;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Parser, Debug)]
#[command(name = "yappers-server", version, about = "Host Yappers bots")]
struct Cli {
    /// The config folder (key file, control address); default per platform, or
    /// YAPPERS_SERVER_CONFIG_DIR.
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    /// The data folder (the bots' accounts and packages); or YAPPERS_SERVER_DATA_DIR.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum Command {
    /// Create the server key and folders.
    Init,
    /// Run in the foreground: every bot, until stopped.
    Run,
    /// Show every bot's status.
    Status,
    /// Create, manage and remove bots.
    Bot {
        #[command(subcommand)]
        command: BotCommand,
    },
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

#[derive(Args, Debug, PartialEq, Eq)]
struct ProfileArgs {
    /// The name members see.
    #[arg(long)]
    name: Option<String>,
    /// A PNG avatar (at most 512 px a side).
    #[arg(long)]
    avatar: Option<PathBuf>,
    #[arg(long)]
    about: Option<String>,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum BotCommand {
    /// Create a bot: a new account flagged as a bot.
    Create {
        name: String,
        #[arg(long)]
        avatar: Option<PathBuf>,
        #[arg(long)]
        about: Option<String>,
    },
    List,
    /// The bot's settings, script and owners.
    Show {
        bot: String,
    },
    /// The bot's live status: Spaces, mirrors, network, script, storage.
    Status {
        bot: String,
    },
    /// The bot's log (its script's stderr and the supervisor's notes).
    Logs {
        bot: String,
        #[arg(long, default_value_t = 50)]
        lines: u16,
        /// Keep printing new lines.
        #[arg(long)]
        follow: bool,
    },
    /// Change the bot's profile.
    Set {
        bot: String,
        #[command(flatten)]
        profile: ProfileArgs,
    },
    Start {
        bot: String,
    },
    Stop {
        bot: String,
    },
    Restart {
        bot: String,
    },
    /// Delete the bot and wipe its data.
    Delete {
        bot: String,
        #[arg(long)]
        yes: bool,
    },
    /// Join a Space with an invite or join link.
    Join {
        bot: String,
        invite: String,
    },
    Leave {
        bot: String,
        space: String,
    },
    Friend {
        #[command(subcommand)]
        command: FriendCommand,
    },
    Owner {
        #[command(subcommand)]
        command: OwnerCommand,
    },
    Script {
        #[command(subcommand)]
        command: ScriptCommand,
    },
    /// Turn a Space's mirror on or off (the bot needs the Mirror Space role there).
    Mirror {
        #[arg(value_parser = ["on", "off"])]
        state: String,
        bot: String,
        space: String,
        /// all, none, recent (30 days) or recent:<days>; history is kept in every mode.
        #[arg(long)]
        files: Option<String>,
        /// The Space's storage limit: 25G, 2T, ... or unlimited.
        #[arg(long)]
        limit: Option<String>,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum FriendCommand {
    /// Send a friend request with a friend invite link.
    Add {
        bot: String,
        code: String,
    },
    List {
        bot: String,
    },
    Remove {
        bot: String,
        account: String,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum OwnerCommand {
    /// Print a one-time pairing code (10 minutes) for the owner to enter in the app.
    Pair {
        bot: String,
    },
    /// Pair with the code the owner's app shows.
    Add {
        bot: String,
        code: String,
    },
    List {
        bot: String,
    },
    Remove {
        bot: String,
        account: String,
    },
    /// Make a pending pairing an owner: compare the words the log shows with the owner's app.
    Approve {
        bot: String,
        account: String,
    },
    /// Let owners install code on this bot (`on`), or stop them (`off`, the default).
    /// An owner allowed to install code can run code on this machine.
    AllowInstall {
        bot: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum ScriptCommand {
    /// Set the bot's script: a file you manage, or a package (GitHub, zip URL, local zip or
    /// folder) shown first and installed after a y/N.
    #[command(group = clap::ArgGroup::new("what").required(true).args(["path", "from"]))]
    Set {
        bot: String,
        path: Option<PathBuf>,
        /// github:<owner>/<repo>[/<path>][@<ref>], https://github.com/.../tree/<ref>/<path>,
        /// https://.../bot.zip, or a local .zip or folder.
        #[arg(long)]
        from: Option<String>,
        /// Install a package without asking.
        #[arg(long)]
        yes: bool,
    },
    Remove {
        bot: String,
    },
}

fn main() -> ExitCode {
    #[cfg(unix)]
    // SAFETY: called first, before any thread exists; every file the store and vaults create
    // is then private to the server user.
    unsafe {
        libc::umask(0o077);
    }
    // SAFETY: before any thread exists (the runtime and the log writer start below).
    unsafe {
        secret::take_passphrase();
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
    match cli.command {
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
    private_directory(&paths.config)?;
    private_directory(&paths.data)?;
    // Passable, not listable: a script running as its own user reaches its package inside;
    // the config folder (key, control socket) stays the server user's only.
    hub_bot_host::files::traversable_directory(&paths.data)?;
    match cli.command {
        Command::Init => init(&paths),
        Command::Run => daemon(&paths).await,
        Command::Status => forward(&paths, Request::Status).await,
        Command::Bot { command } => bot_command(&paths, command).await,
        Command::Version | Command::Update { .. } => unreachable!("answered above"),
    }
}

fn init(paths: &Paths) -> Result<String, String> {
    let source = secret::source(paths)?;
    secret::create(&source)?;
    private_directory(&paths.bots_dir())?;
    Ok(format!(
        "Server ready.\nKey: {}\nData: {}\nKeep the key apart from the data; without it the data cannot be opened.\nNext: yappers-server bot create <name>",
        match source {
            secret::Source::KeyFile(path) => path.display().to_string(),
            secret::Source::Passphrase => format!("({} passphrase)", secret::PASSPHRASE_ENV),
        },
        paths.data.display()
    ))
}

fn password(paths: &Paths) -> Result<zeroize::Zeroizing<String>, String> {
    secret::read(&secret::source(paths)?)
        .map_err(|e| format!("{e} (run `yappers-server init` first)"))
}

fn bot_root(paths: &Paths, name: &str) -> Result<PathBuf, String> {
    let root = paths.bots_dir().join(name);
    if !hub_bot_host::protocol::valid_name(name) || !root.join(bot::SETTINGS_FILE).is_file() {
        return Err(format!("no bot {name}"));
    }
    Ok(root)
}

/// The low-privilege user scripts run as, from `YAPPERS_SERVER_SCRIPT_USER` (a user name;
/// Unix). Unset runs scripts as the server user.
fn script_user() -> Result<Option<hub_bot_host::supervisor::RunAs>, String> {
    let Some(name) = std::env::var_os(SCRIPT_USER_ENV).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    #[cfg(unix)]
    {
        let name = name
            .to_str()
            .ok_or_else(|| format!("{SCRIPT_USER_ENV} is not valid UTF-8"))?;
        let user = lookup_user(name).ok_or_else(|| format!("{SCRIPT_USER_ENV}: no user {name}"))?;
        if user.uid == 0 {
            return Err(format!("{SCRIPT_USER_ENV} must not be root"));
        }
        Ok(Some(user))
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        Err(format!("{SCRIPT_USER_ENV} is supported on Unix only"))
    }
}

const SCRIPT_USER_ENV: &str = "YAPPERS_SERVER_SCRIPT_USER";

/// The ids of the user `name` (`getpwnam_r`).
#[cfg(unix)]
fn lookup_user(name: &str) -> Option<hub_bot_host::supervisor::RunAs> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut buffer = vec![0_u8; 16 * 1024];
    // SAFETY: `passwd` is plain data getpwnam_r fills; `buffer` outlives the call and its
    // length is passed; the result pointer is read only when the call reports success.
    unsafe {
        let mut passwd: libc::passwd = std::mem::zeroed();
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let status = libc::getpwnam_r(
            name.as_ptr(),
            &mut passwd,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        );
        if status != 0 || found.is_null() {
            return None;
        }
        Some(hub_bot_host::supervisor::RunAs {
            uid: passwd.pw_uid,
            gid: passwd.pw_gid,
        })
    }
}

/// Opens one bot's account and host.
async fn open_bot(paths: &Paths, name: &str, create: bool) -> Result<LoadedBot, String> {
    if !create {
        bot_root(paths, name)?;
    }
    let password = password(paths)?;
    LoadedBot::open(
        &paths.bots_dir(),
        name,
        Protector::Password(&password),
        create,
        script_user()?,
    )
    .await
    .map_err(|error| match error.code.as_str() {
        "server_password_refused" => {
            "the server key does not open this bot (wrong key file or passphrase)".into()
        }
        code if code.contains(' ') => code.to_owned(),
        code => format!("cannot open bot {name}: {code}"),
    })
}

/// The bots a running server holds.
#[derive(Default)]
struct Bots(Mutex<BTreeMap<String, Arc<LoadedBot>>>);

impl Bots {
    fn get(&self, name: &str) -> Option<Arc<LoadedBot>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    fn insert(&self, name: &str, loaded: LoadedBot) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_owned(), Arc::new(loaded));
    }

    fn remove(&self, name: &str) -> Option<Arc<LoadedBot>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name)
    }

    fn all(&self) -> Vec<Arc<LoadedBot>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }
}

/// Hands `request` to a running server, or opens the bot it names for it alone.
async fn forward(paths: &Paths, request: Request) -> Result<String, String> {
    if let Some(reply) = control::request(paths, &request).await? {
        return Ok(reply);
    }
    let bots = Bots::default();
    let name = match &request {
        Request::Status | Request::Load { .. } | Request::Unload { .. } => None,
        Request::Control { bot, .. }
        | Request::ScriptFile { bot, .. }
        | Request::OwnerPair { bot }
        | Request::OwnerAdd { bot, .. }
        | Request::OwnerApprove { bot, .. }
        | Request::OwnerAllowInstall { bot, .. } => Some(bot.clone()),
    };
    match &name {
        Some(name) => bots.insert(name, open_bot(paths, name, false).await?),
        None if matches!(request, Request::Status) => {
            for (name, _) in bot::list_roots(&paths.bots_dir()) {
                bots.insert(&name, open_bot(paths, &name, false).await?);
            }
        }
        None => return Ok(String::new()),
    }
    let result = execute(paths, &bots, request).await;
    for loaded in bots.all() {
        loaded.close().await;
    }
    result
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// Executes one request on the opened bots.
async fn execute(paths: &Paths, bots: &Bots, request: Request) -> Result<String, String> {
    let loaded = |name: &str| {
        bots.get(name)
            .ok_or_else(|| format!("no bot {name} is running"))
    };
    match request {
        Request::Status => {
            let mut all = Vec::new();
            for loaded in bots.all() {
                all.push(
                    loaded
                        .bot
                        .execute(ControlCommand::Status, &Origin::Local)
                        .await
                        .unwrap_or_else(|e| json!({"name": loaded.bot.name(), "error": e.code})),
                );
            }
            Ok(pretty(&json!({"version": update::VERSION, "bots": all})))
        }
        Request::Load { bot } => {
            if bots.get(&bot).is_none() {
                bots.insert(&bot, open_bot(paths, &bot, false).await?);
            }
            Ok(format!("Loaded {bot}."))
        }
        Request::Unload { bot } => {
            if let Some(loaded) = bots.remove(&bot) {
                loaded.close().await;
            }
            Ok(String::new())
        }
        Request::Control { bot, command } => {
            let answer = loaded(&bot)?
                .bot
                .execute(command, &Origin::Local)
                .await
                .map_err(|e| e.to_string())?;
            Ok(pretty(&answer))
        }
        Request::ScriptFile { bot, path } => {
            loaded(&bot)?
                .bot
                .set_script_file(Path::new(&path))
                .map_err(|e| e.to_string())?;
            Ok(format!("Script set for {bot}."))
        }
        Request::OwnerPair { bot } => loaded(&bot)?
            .owner
            .pair_code()
            .await
            .map_err(|e| e.to_string()),
        Request::OwnerAdd { bot, code } => loaded(&bot)?
            .owner
            .pair_with_owner_code(&code)
            .await
            .map_err(|e| e.to_string()),
        Request::OwnerApprove { bot, account } => loaded(&bot)?
            .owner
            .approve(&account)
            .await
            .map_err(|e| e.to_string()),
        Request::OwnerAllowInstall { bot, on } => {
            loaded(&bot)?
                .bot
                .set_allow_owner_install(on)
                .map_err(|e| e.to_string())?;
            Ok(if on {
                format!(
                    "Owners of {bot} may now install code. WARNING: an owner will be able to run \
                     code on this machine, as the scripts' user."
                )
            } else {
                format!("Owners of {bot} may no longer install code.")
            })
        }
    }
}

async fn daemon(paths: &Paths) -> Result<String, String> {
    if control::running(paths).await {
        return Err("the server is already running".into());
    }
    password(paths)?;
    let bots = Arc::new(Bots::default());
    for (name, _) in bot::list_roots(&paths.bots_dir()) {
        match open_bot(paths, &name, false).await {
            Ok(loaded) => bots.insert(&name, loaded),
            Err(error) => tracing::error!(bot = %name, %error, "a bot did not open"),
        }
    }
    tracing::info!(bots = bots.all().len(), "yappers-server running");
    let served = {
        let bots = Arc::clone(&bots);
        let server_paths = paths.clone();
        control::serve(
            paths,
            move |request| {
                let bots = Arc::clone(&bots);
                let paths = server_paths.clone();
                async move { execute(&paths, &bots, request).await }
            },
            shutdown_signal(),
        )
        .await
    };
    for loaded in bots.all() {
        loaded.close().await;
    }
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

fn read_avatar(path: Option<&Path>) -> Result<Option<String>, String> {
    path.map(|path| {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if bytes.len() > 512 * 1024 {
            return Err(format!("{} is over 512 KiB", path.display()));
        }
        Ok(data_encoding::BASE64.encode(&bytes))
    })
    .transpose()
}

fn ask(text: &str, yes: bool) -> bool {
    package::confirm(
        text,
        yes,
        &mut std::io::stdin().lock(),
        &mut std::io::stderr(),
    )
}

fn control(bot: String, command: ControlCommand) -> Request {
    Request::Control { bot, command }
}

async fn bot_command(paths: &Paths, command: BotCommand) -> Result<String, String> {
    match command {
        BotCommand::Create {
            name,
            avatar,
            about,
        } => {
            let avatar = read_avatar(avatar.as_deref())?;
            if control::running(paths).await {
                // The running server holds the store; the new bot opens there.
                let loaded = open_bot(paths, &name, true).await?;
                set_initial_profile(&loaded, &name, about, avatar).await?;
                let account = loaded.account.account_id().unwrap_or_default();
                loaded.close().await;
                control::request(paths, &Request::Load { bot: name.clone() }).await?;
                return Ok(format!("Created bot {name} ({account})."));
            }
            let loaded = open_bot(paths, &name, true).await?;
            let result = set_initial_profile(&loaded, &name, about, avatar).await;
            let account = loaded.account.account_id().unwrap_or_default();
            loaded.close().await;
            result?;
            Ok(format!(
                "Created bot {name} ({account}).\nNext: yappers-server bot join {name} <invite>, then bot script set {name} ..."
            ))
        }
        BotCommand::List => {
            let roots = bot::list_roots(&paths.bots_dir());
            if roots.is_empty() {
                return Ok("No bots.".into());
            }
            Ok(roots
                .into_iter()
                .map(|(name, root)| {
                    let settings = bot::Settings::load(&root).unwrap_or_default();
                    let script = match settings.script.map(|s| s.source) {
                        Some(hub_bot_host::script::ScriptSource::Script { path }) => {
                            format!("script {path}")
                        }
                        Some(hub_bot_host::script::ScriptSource::Package { from, pin }) => {
                            format!("{from} @ {pin}")
                        }
                        None => "no script".into(),
                    };
                    format!(
                        "{name}  {}  {script}  owners {}",
                        if settings.running { "on" } else { "off" },
                        settings.owners.len()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        BotCommand::Show { bot } => {
            let root = bot_root(paths, &bot)?;
            Ok(pretty(
                &serde_json::to_value(bot::Settings::load(&root)?).unwrap_or_default(),
            ))
        }
        BotCommand::Status { bot } => forward(paths, control(bot, ControlCommand::Status)).await,
        BotCommand::Logs { bot, lines, follow } => {
            let tail = forward(
                paths,
                control(bot.clone(), ControlCommand::LogsTail { lines }),
            )
            .await?;
            let mut shown: Vec<String> = serde_json::from_str::<Value>(&tail)
                .ok()
                .and_then(|v| v["lines"].as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|l| l.as_str().map(str::to_owned))
                .collect();
            for line in &shown {
                println!("{line}");
            }
            if !follow {
                return Ok(String::new());
            }
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let tail = forward(
                    paths,
                    control(bot.clone(), ControlCommand::LogsTail { lines: 200 }),
                )
                .await?;
                let now: Vec<String> = serde_json::from_str::<Value>(&tail)
                    .ok()
                    .and_then(|v| v["lines"].as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|l| l.as_str().map(str::to_owned))
                    .collect();
                let start = shown
                    .last()
                    .and_then(|last| now.iter().rposition(|line| line == last))
                    .map_or(0, |at| at + 1);
                for line in &now[start..] {
                    println!("{line}");
                }
                shown = now;
            }
        }
        BotCommand::Set { bot, profile } => {
            let avatar_png = read_avatar(profile.avatar.as_deref())?;
            forward(
                paths,
                control(
                    bot,
                    ControlCommand::SetProfile {
                        name: profile.name,
                        about: profile.about,
                        avatar_png,
                    },
                ),
            )
            .await
            .map(|_| "Profile set.".into())
        }
        BotCommand::Start { bot } => forward(paths, control(bot, ControlCommand::Start))
            .await
            .map(|_| "Started.".into()),
        BotCommand::Stop { bot } => forward(paths, control(bot, ControlCommand::Stop))
            .await
            .map(|_| "Stopped.".into()),
        BotCommand::Restart { bot } => forward(paths, control(bot, ControlCommand::Restart))
            .await
            .map(|_| "Restarted.".into()),
        BotCommand::Delete { bot, yes } => {
            let root = bot_root(paths, &bot)?;
            let text = format!(
                "Delete bot {bot}? Its account, keys, kv store, log and package are wiped; this cannot be undone.\n"
            );
            if !ask(&text, yes) {
                return Ok("Not deleted.".into());
            }
            let _ = control::request(paths, &Request::Unload { bot: bot.clone() }).await?;
            std::fs::remove_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
            Ok(format!("Deleted {bot}."))
        }
        BotCommand::Join { bot, invite } => {
            forward(paths, control(bot, ControlCommand::JoinSpace { invite })).await
        }
        BotCommand::Leave { bot, space } => {
            forward(paths, control(bot, ControlCommand::LeaveSpace { space }))
                .await
                .map(|_| "Left.".into())
        }
        BotCommand::Friend { command } => match command {
            FriendCommand::Add { bot, code } => {
                forward(paths, control(bot, ControlCommand::FriendAdd { code })).await
            }
            FriendCommand::List { bot } => {
                forward(paths, control(bot, ControlCommand::FriendList)).await
            }
            FriendCommand::Remove { bot, account } => forward(
                paths,
                control(bot, ControlCommand::FriendRemove { account }),
            )
            .await
            .map(|_| "Removed.".into()),
        },
        BotCommand::Owner { command } => match command {
            OwnerCommand::Pair { bot } => forward(paths, Request::OwnerPair { bot }).await,
            OwnerCommand::Add { bot, code } => {
                forward(paths, Request::OwnerAdd { bot, code }).await
            }
            OwnerCommand::List { bot } => {
                forward(paths, control(bot, ControlCommand::OwnerList)).await
            }
            OwnerCommand::Remove { bot, account } => {
                forward(paths, control(bot, ControlCommand::OwnerRemove { account }))
                    .await
                    .map(|_| "Removed.".into())
            }
            OwnerCommand::Approve { bot, account } => {
                forward(paths, Request::OwnerApprove { bot, account }).await
            }
            OwnerCommand::AllowInstall { bot, state } => {
                forward(
                    paths,
                    Request::OwnerAllowInstall {
                        bot,
                        on: state == "on",
                    },
                )
                .await
            }
        },
        BotCommand::Script { command } => match command {
            ScriptCommand::Set {
                bot,
                path: Some(path),
                ..
            } => {
                let path = path
                    .canonicalize()
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                forward(
                    paths,
                    Request::ScriptFile {
                        bot,
                        path: path.display().to_string(),
                    },
                )
                .await
            }
            ScriptCommand::Set {
                bot,
                from: Some(from),
                yes,
                ..
            } => {
                let fetched = forward(
                    paths,
                    control(bot.clone(), ControlCommand::ScriptSetFrom { source: from }),
                )
                .await?;
                let fetched: Value = serde_json::from_str(&fetched).map_err(|e| e.to_string())?;
                let mut text = fetched["summary"].as_str().unwrap_or_default().to_owned();
                if let Some(changes) = fetched["changes"].as_str() {
                    text.push_str("Changes since the installed version:\n");
                    text.push_str(changes);
                }
                if !ask(&text, yes) {
                    return Ok("Not installed.".into());
                }
                let hash = fetched["hash"].as_str().unwrap_or_default().to_owned();
                forward(paths, control(bot, ControlCommand::ScriptConfirm { hash }))
                    .await
                    .map(|_| "Installed.".into())
            }
            ScriptCommand::Set { .. } => Err("give a script path or --from".into()),
            ScriptCommand::Remove { bot } => {
                forward(paths, control(bot, ControlCommand::ScriptRemove))
                    .await
                    .map(|_| "Removed.".into())
            }
        },
        BotCommand::Mirror {
            state,
            bot,
            space,
            files,
            limit,
        } => forward(
            paths,
            control(
                bot,
                ControlCommand::MirrorSet {
                    space,
                    on: state == "on",
                    files,
                    limit,
                },
            ),
        )
        .await
        .map(|_| "Done.".into()),
    }
}

async fn set_initial_profile(
    loaded: &LoadedBot,
    name: &str,
    about: Option<String>,
    avatar_png: Option<String>,
) -> Result<(), String> {
    loaded
        .bot
        .execute(
            ControlCommand::SetProfile {
                name: Some(name.to_owned()),
                about,
                avatar_png,
            },
            &Origin::Local,
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("yappers-server").chain(args.iter().copied()))
    }

    fn bot(args: &[&str]) -> BotCommand {
        let mut all = vec!["bot"];
        all.extend_from_slice(args);
        match parse(&all).unwrap().command {
            Command::Bot { command } => command,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_cli_parses_every_command() {
        assert_eq!(parse(&["init"]).unwrap().command, Command::Init);
        assert_eq!(parse(&["run"]).unwrap().command, Command::Run);
        assert_eq!(parse(&["status"]).unwrap().command, Command::Status);
        assert_eq!(parse(&["version"]).unwrap().command, Command::Version);
        assert_eq!(
            parse(&["update", "rollback"]).unwrap().command,
            Command::Update {
                check: false,
                action: Some(UpdateAction::Rollback)
            }
        );
        assert!(parse(&["update", "--check", "rollback"]).is_err());
        assert_eq!(
            bot(&["create", "dice", "--about", "Rolls"]),
            BotCommand::Create {
                name: "dice".into(),
                avatar: None,
                about: Some("Rolls".into())
            }
        );
        assert_eq!(bot(&["list"]), BotCommand::List);
        assert!(matches!(bot(&["show", "dice"]), BotCommand::Show { .. }));
        assert!(matches!(
            bot(&["status", "dice"]),
            BotCommand::Status { .. }
        ));
        assert_eq!(
            bot(&["logs", "dice", "--follow"]),
            BotCommand::Logs {
                bot: "dice".into(),
                lines: 50,
                follow: true
            }
        );
        assert!(matches!(
            bot(&["set", "dice", "--name", "Dice"]),
            BotCommand::Set { .. }
        ));
        assert!(matches!(bot(&["start", "dice"]), BotCommand::Start { .. }));
        assert!(matches!(bot(&["stop", "dice"]), BotCommand::Stop { .. }));
        assert!(matches!(
            bot(&["restart", "dice"]),
            BotCommand::Restart { .. }
        ));
        assert!(matches!(
            bot(&["delete", "dice", "--yes"]),
            BotCommand::Delete { yes: true, .. }
        ));
        assert!(matches!(
            bot(&["join", "dice", "link"]),
            BotCommand::Join { .. }
        ));
        assert!(matches!(
            bot(&["leave", "dice", "aa"]),
            BotCommand::Leave { .. }
        ));
        assert!(matches!(
            bot(&["friend", "add", "dice", "code"]),
            BotCommand::Friend {
                command: FriendCommand::Add { .. }
            }
        ));
        assert!(matches!(
            bot(&["owner", "pair", "dice"]),
            BotCommand::Owner {
                command: OwnerCommand::Pair { .. }
            }
        ));
        assert!(matches!(
            bot(&["owner", "remove", "dice", "aa"]),
            BotCommand::Owner {
                command: OwnerCommand::Remove { .. }
            }
        ));
        assert!(matches!(
            bot(&["script", "set", "dice", "--from", "github:o/r", "--yes"]),
            BotCommand::Script {
                command: ScriptCommand::Set { yes: true, .. }
            }
        ));
        assert!(matches!(
            bot(&["script", "set", "dice", "./bot.mjs"]),
            BotCommand::Script {
                command: ScriptCommand::Set { path: Some(_), .. }
            }
        ));
        assert!(parse(&["bot", "script", "set", "dice"]).is_err());
        assert!(parse(&["bot", "script", "set", "dice", "./x", "--from", "y"]).is_err());
        assert!(matches!(
            bot(&[
                "mirror", "on", "dice", "aa", "--files", "recent:7", "--limit", "25G"
            ]),
            BotCommand::Mirror { .. }
        ));
        // The old one-step command is gone.
        assert!(parse(&["bot", "add", "echo", "--from", "github:o/r"]).is_err());
        let dirs = parse(&["--config-dir", "/c", "status", "--data-dir", "/d"]).unwrap();
        assert_eq!(dirs.config_dir, Some("/c".into()));
        assert_eq!(dirs.data_dir, Some("/d".into()));
    }
}
