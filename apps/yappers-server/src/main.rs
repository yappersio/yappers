//! `yappers-server`: one headless process that hosts many bots.
//!
//! Each bot is its own Yappers account (its own identity, name and avatar, flagged as a bot)
//! with its own runtime in this one process; its script runs as a child process. A bot joins
//! Spaces with invite links, can mirror Spaces it holds the `mirror_space` role in, and can be
//! paired to an owner who manages it from the app. See `deploy/server/README.md` and
//! `docs/bots.md`.
// Linux: the netlink types under the network stack nest deep enough that the
// bot futures' Send checks pass rustc's default recursion limit of 128 (E0275).
#![recursion_limit = "256"]
mod browse;
mod control;

mod paths;
mod secret;
mod update;

use clap::{Args, Parser, Subcommand};
use control::{McpAction, Request, StorageAction};
use hub_bot_host::bot::{self, Origin};
use hub_bot_host::control::{ControlCommand, SpaceMode};
use hub_bot_host::files::private_directory;
use hub_bot_host::mcp::engine::McpEngine;
use hub_bot_host::mirrors::HostMirrors;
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
    /// Local storage of a bot or mirror account.
    Storage {
        #[command(subcommand)]
        command: StorageCommand,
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

#[derive(Args, Debug, Default, PartialEq, Eq)]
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
    /// The bot's scheduled jobs: when each runs next and how its last run went.
    Crons {
        bot: String,
    },
    /// Print the bot's add codes: a permanent lookup code and a 24 hour short code.
    AddCode {
        bot: String,
    },
    /// Who may add the bot by its add code: `owners` (the default) or `public`.
    AddPolicy {
        bot: String,
        #[arg(value_parser = ["public", "owners"])]
        policy: String,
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
        /// The bot's key-value store total: 256M, 4G, ..., unlimited, or default (the
        /// server's, YAPPERS_SERVER_BOT_KV_LIMIT, 256M unless set).
        #[arg(long)]
        kv_limit: Option<String>,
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
    /// Join a Space with a short code, YAPPERS: code, invite or join link. A server bot mirrors it by default (it
    /// becomes the Space's mirror on this host once the Space gives it the Mirror Space role);
    /// `--standard` keeps a member's storage from the join on, without files.
    #[command(group = clap::ArgGroup::new("mode").args(["mirror", "standard"]))]
    Join {
        bot: String,
        invite: String,
        #[arg(long)]
        mirror: bool,
        #[arg(long)]
        standard: bool,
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
    /// AI operation of the bot (docs/design/bot-mcp.md 5.8): its AI badge and each Space's
    /// consent, which a Space owner or Admin gives on the bot's consent card.
    Ai {
        #[command(subcommand)]
        command: AiCommand,
    },
    /// Let an AI agent operate the bot through MCP (docs/bots.md, "Connect your bot to an AI
    /// agent"): stdio for a local agent, or HTTP on 127.0.0.1:8765 with the bot's token.
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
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
enum StorageCommand {
    /// Usage by chat and kind, with the Yapp state totals.
    Du { bot: String },
    /// Every local file the account can remove or stop sharing.
    Ls {
        bot: String,
        /// attachments, stickers, avatars_covers, yapp_state or caches.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Remove old local copies, oldest first. Last copies stay.
    Prune {
        bot: String,
        /// 12h, 30d, 90d or 365d.
        #[arg(long, default_value = "30d")]
        older_than: String,
        /// Keep the matching files at or under this many bytes, oldest first.
        #[arg(long)]
        target_bytes: Option<u64>,
        /// A chat key from `ls`, such as dm:<account> or space:<room>.
        #[arg(long)]
        scope: Option<String>,
        #[arg(long)]
        kind: Option<String>,
        /// Only count what would go; remove nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Stop (or resume) resharing one file or a whole chat.
    Unshare {
        bot: String,
        /// A file key from `ls`.
        #[arg(long, conflicts_with = "chat")]
        file: Option<String>,
        /// A chat key from `ls`.
        #[arg(long, conflicts_with = "file")]
        chat: Option<String>,
        /// Put the file/chat back into resharing.
        #[arg(long)]
        resume: bool,
    },
    /// Remove every evictable cache copy (never an own upload or a last copy).
    Gc { bot: String },
    /// Browse the account's storage in the terminal: chats, files, unshare and prune.
    Browse { bot: String },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum AiCommand {
    /// Post the AI consent card in a Space: no AI model reads the Space through this bot until a
    /// Space owner or Admin presses Allow AI on it.
    Consent {
        bot: String,
        space: String,
        /// The channel to post in (default: the first channel that takes it).
        #[arg(long)]
        channel: Option<String>,
    },
    /// Every Space's AI consent: who allowed or stopped it, and when.
    Status { bot: String },
    /// Withdraw a Space's AI consent now (the card says the operator stopped it).
    Off { bot: String, space: String },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "parsed once per CLI run; `Set` carries every access switch"
)]
enum McpCommand {
    /// Turn the bot's MCP server on: prints its access token once and shows the AI badge by
    /// the bot's name. The AI still reads no Space until a Space owner or Admin allows it
    /// (`bot ai consent`).
    Enable { bot: String },
    /// Turn it off at once: every call refused, the token void, pending approvals refused, the
    /// AI badge hidden.
    Disable { bot: String },
    /// Whether it is on, since when, and its access settings.
    Status { bot: String },
    Token {
        #[command(subcommand)]
        command: McpTokenCommand,
    },
    /// Change what the AI may access (beyond the bot's permissions and each Space's consent).
    Set {
        bot: String,
        /// Days of history the AI may read (default 7), or `unbounded`.
        #[arg(long)]
        history_days: Option<String>,
        /// `on`: every channel the bot can read; `off` (default): public channels only.
        #[arg(long, value_parser = ["on", "off"])]
        all_channels: Option<String>,
        /// Grant one private channel (repeatable).
        #[arg(long = "channel")]
        add_channels: Vec<String>,
        /// Take a granted private channel back (repeatable).
        #[arg(long = "remove-channel")]
        remove_channels: Vec<String>,
        /// `on` (default): destructive tools wait for an owner's or the operator's approval.
        #[arg(long, value_parser = ["on", "off"])]
        approval: Option<String>,
        /// `on`: the AI may list, read and send the bot's DMs with its friends; `off` (default).
        #[arg(long, value_parser = ["on", "off"])]
        dms: Option<String>,
        /// A folder `send_file` may take files from by path (repeatable).
        #[arg(long = "file-folder")]
        add_folders: Vec<PathBuf>,
        /// Take a file folder back (repeatable).
        #[arg(long = "remove-file-folder")]
        remove_folders: Vec<PathBuf>,
        /// Who may wake the agent's `wait_events`: `owner` (default) or `everyone`.
        #[arg(long, value_parser = ["owner", "everyone"])]
        wake: Option<String>,
        /// `on` (default): in a Space, only messages that @mention the bot wake the agent.
        #[arg(long, value_parser = ["on", "off"])]
        wake_mentions: Option<String>,
    },
    /// The MCP session over stdio, for an agent that launches it (needs `yappers-server run`).
    Stdio { bot: String },
    /// Actions of the AI waiting for approval.
    Approvals { bot: String },
    /// Approve one waiting action: it runs now, checked again.
    Approve { bot: String, id: String },
    /// Refuse one waiting action.
    Refuse { bot: String, id: String },
    /// The MCP audit log: one line per call, no message content.
    Audit {
        bot: String,
        #[arg(long, default_value_t = 50)]
        lines: u16,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
enum McpTokenCommand {
    /// A new token (printed once); the old one works 10 more minutes.
    Rotate { bot: String },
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
        /// Approve without asking (the words are still printed).
        #[arg(long)]
        yes: bool,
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
        Command::Storage { command } => storage_command(&paths, command).await,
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

/// The pool of users bot scripts run as, one per bot: `<prefix>-1`, `<prefix>-2`, ... for the
/// `YAPPERS_SERVER_SCRIPT_USER` prefix (Unix), up to the first that does not exist. Empty when
/// the variable is unset.
fn script_user_pool() -> Result<Vec<(String, hub_bot_host::supervisor::RunAs)>, String> {
    let Some(prefix) = std::env::var_os(SCRIPT_USER_ENV).filter(|v| !v.is_empty()) else {
        return Ok(Vec::new());
    };
    #[cfg(unix)]
    {
        let prefix = prefix
            .to_str()
            .ok_or_else(|| format!("{SCRIPT_USER_ENV} is not valid UTF-8"))?;
        let mut pool = Vec::new();
        for n in 1..=MAX_SCRIPT_USERS {
            let name = format!("{prefix}-{n}");
            let Some(user) = lookup_user(&name) else {
                break;
            };
            if user.uid == 0 {
                return Err(format!("{name} must not be root"));
            }
            pool.push((name, user));
        }
        if pool.is_empty() {
            return Err(format!(
                "{SCRIPT_USER_ENV}={prefix}: no user {prefix}-1 (the installer creates {prefix}-1 to -{DEFAULT_SCRIPT_USERS})"
            ));
        }
        Ok(pool)
    }
    #[cfg(not(unix))]
    {
        let _ = prefix;
        Err(format!("{SCRIPT_USER_ENV} is supported on Unix only"))
    }
}

const SCRIPT_USER_ENV: &str = "YAPPERS_SERVER_SCRIPT_USER";
/// The server's default kv limit for its bots (`256M`, `4G`, `unlimited`); a bot's own
/// `bot set --kv-limit` wins.
const KV_LIMIT_ENV: &str = "YAPPERS_SERVER_BOT_KV_LIMIT";

/// The kv limit a bot without its own gets: [`KV_LIMIT_ENV`], or 256 MiB.
fn server_kv_limit() -> Result<Option<u64>, String> {
    match std::env::var(KV_LIMIT_ENV) {
        Ok(text) if !text.trim().is_empty() => bot::parse_kv_limit(&text)
            .map(bot::KvLimit::bytes)
            .map_err(|e| format!("{KV_LIMIT_ENV}: {e}")),
        _ => Ok(Some(hub_bot_host::kv::DEFAULT_LIMIT)),
    }
}
/// Accepts that bots share the server's user (they can then reach each other's scripts).
const SHARED_SCRIPT_USER_ENV: &str = "YAPPERS_SERVER_SHARED_SCRIPT_USER";
#[cfg(unix)]
const MAX_SCRIPT_USERS: usize = 256;
#[cfg(unix)]
const DEFAULT_SCRIPT_USERS: usize = 32;

/// N4: whether `bwrap` is on the PATH and can actually start the jail once. The probe runs the
/// exact `command_line` flags against `/bin/true`; a failure warns and leaves the script in the
/// per-user mode without a sandbox.
fn bwrap_available(paths: &Paths) -> bool {
    static PROBED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROBED.get_or_init(|| {
        if !std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("bwrap").is_file()))
        {
            return false;
        }
        let spec = hub_bot_host::supervisor::Spec {
            name: "bwrap-probe".into(),
            program: "/bin/true".into(),
            args: Vec::new(),
            dir: paths.data.clone(),
            env: Vec::new(),
            tmp: None,
            bots_dir: Some(paths.bots_dir()),
            config_dir: Some(paths.config.clone()),
        };
        let (program, args) = hub_bot_host::supervisor::command_line(&spec, true);
        let works = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !works {
            tracing::warn!(
                "bwrap cannot start a jail here; scripts run as their user without a sandbox"
            );
        }
        works
    })
}

/// The users whose bots were deleted, with the time each was freed: the next bot picks the
/// least recently freed one.
const SCRIPT_USERS_FILE: &str = ".script-users.json";

fn read_freed_script_users(paths: &Paths) -> BTreeMap<String, u64> {
    std::fs::read(paths.bots_dir().join(SCRIPT_USERS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_freed_script_users(paths: &Paths, freed: &BTreeMap<String, u64>) -> Result<(), String> {
    let bytes = serde_json::to_vec(freed).map_err(|e| e.to_string())?;
    hub_bot_host::files::traversable_directory(&paths.bots_dir())?;
    hub_bot_host::files::private_write(&paths.bots_dir().join(SCRIPT_USERS_FILE), &bytes)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

/// B2: a user chosen just before an open is reserved in the config folder, so the lock is not
/// held across `LoadedBot::open` and another create never picks the same one.
const SCRIPT_USERS_RESERVED_FILE: &str = ".script-users-reserved.json";
const RESERVATION_MS: u64 = 15 * 60 * 1000;

/// Bot name to the user chosen for it and when: a reservation belongs to the bot, so a
/// concurrent open of that same bot keeps its own user while a create picks another.
type ScriptUserReservations = BTreeMap<String, (String, u64)>;

fn read_reserved_script_users(paths: &Paths) -> ScriptUserReservations {
    let mut reserved: ScriptUserReservations =
        std::fs::read(paths.config.join(SCRIPT_USERS_RESERVED_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
    let now = now_ms();
    reserved.retain(|_, (_, at)| at.saturating_add(RESERVATION_MS) > now);
    reserved
}

fn write_reserved_script_users(
    paths: &Paths,
    reserved: &ScriptUserReservations,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(reserved).map_err(|e| e.to_string())?;
    hub_bot_host::files::private_write(&paths.config.join(SCRIPT_USERS_RESERVED_FILE), &bytes)
}

fn reserve_script_user(paths: &Paths, bot: &str, user: &str) -> Result<(), String> {
    let mut reserved = read_reserved_script_users(paths);
    reserved.insert(bot.to_owned(), (user.to_owned(), now_ms()));
    write_reserved_script_users(paths, &reserved)
}

fn release_reserved_script_user(paths: &Paths, bot: &str, user: &str) -> Result<(), String> {
    let mut reserved = read_reserved_script_users(paths);
    if reserved
        .get(bot)
        .is_some_and(|(reserved, _)| reserved == user)
    {
        reserved.remove(bot);
    }
    write_reserved_script_users(paths, &reserved)
}

/// C2: whether another bot's settings already name `user`; checked again under the lock just
/// before recording, so an expired reservation cannot give two bots one uid.
fn script_user_taken_by_another_bot(paths: &Paths, name: &str, user: &str) -> bool {
    bot::list_roots(&paths.bots_dir())
        .into_iter()
        .filter(|(other, _)| other != name)
        .filter_map(|(_, root)| bot::Settings::load(&root).ok()?.script_user)
        .any(|recorded| recorded == user)
}

/// How bot `name`'s script is kept apart from the other bots' (N1), and the pool user to record
/// for it:
/// - its own user from the pool (kept in its settings);
/// - otherwise, on Linux with `bwrap`, its own hardened namespace;
/// - otherwise the server's user, which a second bot gets only with
///   `YAPPERS_SERVER_SHARED_SCRIPT_USER=1`.
fn isolation(
    paths: &Paths,
    name: &str,
    create: bool,
    freed: &BTreeMap<String, u64>,
    reserved: &std::collections::BTreeSet<String>,
) -> Result<(hub_bot_host::supervisor::Limits, Option<String>), String> {
    use hub_bot_host::supervisor::Limits;
    let pool = script_user_pool()?;
    let others: Vec<(String, PathBuf)> = bot::list_roots(&paths.bots_dir())
        .into_iter()
        .filter(|(other, _)| other != name)
        .collect();
    if !pool.is_empty() {
        let own = if create {
            None
        } else {
            bot::Settings::load(&paths.bots_dir().join(name))?.script_user
        };
        let mut taken: std::collections::BTreeSet<String> = others
            .iter()
            .filter_map(|(_, root)| bot::Settings::load(root).ok()?.script_user)
            .collect();
        taken.extend(reserved.iter().cloned());
        let names: Vec<String> = pool.iter().map(|(user, _)| user.clone()).collect();
        let user = own
            .filter(|user| names.contains(user) && !taken.contains(user))
            .or_else(|| bot::assign_script_user(&taken, &names, freed))
            .ok_or_else(|| {
                format!(
                    "every script user is taken ({} bots); add {SCRIPT_USER_ENV}-style users to host more",
                    names.len()
                )
            })?;
        let run_as = pool
            .iter()
            .find(|(candidate, _)| *candidate == user)
            .map(|(_, ids)| *ids);
        // R7-2: a reused user starts with no process of its own from the deleted bot.
        #[cfg(unix)]
        if let Some(run_as) = run_as {
            hub_bot_host::supervisor::kill_uid_processes(run_as)?;
        }
        return Ok((
            Limits {
                run_as,
                // R7-2: a bwrap PID namespace around the per-bot user makes a stop take the
                // whole tree with it (the uid helper is the backstop when bwrap is absent).
                sandbox: cfg!(target_os = "linux") && bwrap_available(paths),
                config_dir: Some(paths.config.clone()),
                ..Limits::default()
            },
            Some(user),
        ));
    }
    let shared_ok = std::env::var(SHARED_SCRIPT_USER_ENV).is_ok_and(|v| v == "1");
    if cfg!(target_os = "linux") && bwrap_available(paths) {
        // The jail hides the config and data folders, but the script still has the server
        // user's rights outside it; creating a bot there needs the operator's acceptance.
        if create && !shared_ok {
            return Err(format!(
                "bwrap alone leaves a script with the server user's rights outside its jail. Set \
                 {SCRIPT_USER_ENV} (the installer's yappers-bot users) or {SHARED_SCRIPT_USER_ENV}=1 \
                 to accept that."
            ));
        }
        return Ok((
            Limits {
                sandbox: true,
                config_dir: Some(paths.config.clone()),
                ..Limits::default()
            },
            None,
        ));
    }
    if create && !others.is_empty() && !shared_ok {
        return Err(format!(
            "this host has no per-bot script users, so a second bot's script could reach the \
             first one's. Set {SCRIPT_USER_ENV} (the installer's yappers-bot users), install \
             bwrap, or set {SHARED_SCRIPT_USER_ENV}=1 to accept that."
        ));
    }
    Ok((
        Limits {
            config_dir: Some(paths.config.clone()),
            ..Limits::default()
        },
        None,
    ))
}

/// The ids of a bot's script user, where per-bot users exist.
fn script_user_ids(name: &str) -> Option<hub_bot_host::supervisor::RunAs> {
    #[cfg(unix)]
    {
        lookup_user(name)
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        None
    }
}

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

/// R7-6: one process-wide lock covers choosing a script user and recording it, so concurrent
/// creates can never share one.
static SCRIPT_USER_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// R7-6 residue: a config-folder file lock so the CLI and the daemon never assign together.
const SCRIPT_USERS_LOCK_FILE: &str = "script-users.lock";

async fn lock_script_users(paths: &Paths) -> Result<std::fs::File, String> {
    let config = paths.config.clone();
    tokio::task::spawn_blocking(move || {
        private_directory(&config)?;
        let path = config.join(SCRIPT_USERS_LOCK_FILE);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        file.lock()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(file)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// B2's test seam: holds an open just before its slow account step, after the lock is released.
#[cfg(test)]
#[derive(Clone)]
struct OpenSeam {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
static OPEN_SEAM: Mutex<Option<OpenSeam>> = Mutex::new(None);

/// Opens one bot's account and host.
async fn open_bot(paths: &Paths, name: &str, create: bool) -> Result<LoadedBot, String> {
    if create {
        if !hub_bot_host::protocol::valid_name(name) {
            return Err("a bot name is 1-32 of [a-z0-9_-]".into());
        }
        if paths.bots_dir().join(name).exists() {
            return Err(format!("a bot {name} exists"));
        }
    } else {
        bot_root(paths, name)?;
    }
    let password = password(paths)?;
    // B2: choose (and reserve) under the cross-process lock, then let the potentially slow
    // account open run without holding it.
    let (limits, script_user) = {
        let _gate = SCRIPT_USER_GATE.lock().await;
        let _file_lock = lock_script_users(paths).await?;
        let freed = read_freed_script_users(paths);
        let reserved: std::collections::BTreeSet<String> = read_reserved_script_users(paths)
            .into_iter()
            .filter(|(bot, _)| bot != name)
            .map(|(_, (user, _))| user)
            .collect();
        let (limits, script_user) = isolation(paths, name, create, &freed, &reserved)?;
        if let Some(user) = &script_user {
            reserve_script_user(paths, name, user)?;
        }
        (limits, script_user)
    };
    #[cfg(test)]
    {
        let seam = OPEN_SEAM
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(seam) = seam {
            seam.entered.notify_one();
            seam.release.notified().await;
        }
    }
    let limits = hub_bot_host::supervisor::Limits {
        kv_limit: server_kv_limit()?,
        ..limits
    };
    // Account startup includes the platform vault and network futures. Keep
    // that state out of every caller, including the daemon's load handler.
    let loaded = match Box::pin(LoadedBot::open(
        &paths.bots_dir(),
        name,
        Protector::Password(&password),
        create,
        limits,
        Arc::clone(&MIRRORS),
    ))
    .await
    {
        Ok(loaded) => loaded,
        Err(error) => {
            if let Some(user) = &script_user
                && let Ok(_file_lock) = lock_script_users(paths).await
            {
                let _ = release_reserved_script_user(paths, name, user);
            }
            return Err(match error.code.as_str() {
                "server_password_refused" => {
                    "the server key does not open this bot (wrong key file or passphrase)".into()
                }
                code if code.contains(' ') => code.to_owned(),
                code => format!("cannot open bot {name}: {code}"),
            });
        }
    };
    if let Some(user) = script_user {
        let taken = {
            let _gate = SCRIPT_USER_GATE.lock().await;
            let _file_lock = lock_script_users(paths).await?;
            if script_user_taken_by_another_bot(paths, name, &user) {
                let _ = release_reserved_script_user(paths, name, &user);
                true
            } else {
                let recorded = loaded
                    .bot
                    .record_script_user(&user)
                    .map_err(|e| e.to_string());
                if let Err(error) = recorded {
                    let _ = release_reserved_script_user(paths, name, &user);
                    return Err(error);
                }
                if create {
                    let mut freed = read_freed_script_users(paths);
                    freed.remove(&user);
                    write_freed_script_users(paths, &freed)?;
                }
                release_reserved_script_user(paths, name, &user)?;
                false
            }
        };
        if taken {
            Box::pin(loaded.close()).await;
            return Err(format!(
                "the script user {user} was taken by another bot while this one opened"
            ));
        }
    }
    Ok(loaded)
}

/// The bots a running server holds, and the MCP engine of each, made on first use.
#[derive(Default)]
struct Bots(
    Mutex<BTreeMap<String, Arc<LoadedBot>>>,
    Mutex<BTreeMap<String, Arc<McpEngine>>>,
);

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
        self.1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name)
    }

    /// The MCP engine of the open bot `name`.
    fn engine(&self, name: &str) -> Option<Arc<McpEngine>> {
        let loaded = self.get(name)?;
        let mut engines = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        Some(Arc::clone(
            engines
                .entry(name.to_owned())
                .or_insert_with(|| McpEngine::for_bot(&loaded.bot)),
        ))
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

/// The Spaces this process's bots mirror: one copy per host.
static MIRRORS: std::sync::LazyLock<Arc<HostMirrors>> = std::sync::LazyLock::new(Arc::default);

/// Whether `request` may move a Space's mirror between bots, so every bot must be open to
/// keep one copy per host.
fn moves_a_mirror(request: &Request) -> bool {
    matches!(
        request,
        Request::Control {
            command: ControlCommand::MirrorSet { on: true, .. } | ControlCommand::JoinSpace { .. },
            ..
        }
    )
}

/// The daemon owns this directory lock even while opening accounts, before
/// control.sock exists. An offline CLI holds a shared lock until it closes.
#[cfg(target_os = "linux")]
fn offline_guard(paths: &Paths) -> Result<std::fs::File, String> {
    let config = std::fs::File::open(&paths.config).map_err(|e| e.to_string())?;
    config.try_lock_shared().map_err(|e| {
        format!("the server is busy and its control socket is unavailable ({e}). Retry or restart yappers-server")
    })?;
    Ok(config)
}

/// Hands `request` to a running server, or opens the bot it names for it alone (every bot
/// when it may move a mirror).
async fn forward(paths: &Paths, request: Request) -> Result<String, String> {
    if let Some(reply) = control::request(paths, &request).await? {
        return Ok(reply);
    }
    // Most bot subcommands await forward. A daemon reply should never
    // require storage for the offline account and request state machines.
    Box::pin(forward_offline(paths, request)).await
}

async fn forward_offline(paths: &Paths, request: Request) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    let _offline = offline_guard(paths)?;
    let bots = Bots::default();
    if moves_a_mirror(&request) {
        for (name, _) in bot::list_roots(&paths.bots_dir()) {
            bots.insert(&name, open_bot(paths, &name, false).await?);
        }
        let result = Box::pin(execute(paths, &bots, request)).await;
        for loaded in bots.all() {
            loaded.close().await;
        }
        return result;
    }
    let name = match &request {
        Request::Status
        | Request::Create { .. }
        | Request::Load { .. }
        | Request::Unload { .. } => None,
        Request::Control { bot, .. }
        | Request::ScriptFile { bot, .. }
        | Request::OwnerPair { bot }
        | Request::OwnerAdd { bot, .. }
        | Request::OwnerApprove { bot, .. }
        | Request::OwnerAllowInstall { bot, .. }
        | Request::BotAddCode { bot }
        | Request::BotAddPolicy { bot, .. }
        | Request::Storage { bot, .. }
        | Request::BotKvLimit { bot, .. }
        | Request::AiConsentAsk { bot, .. }
        | Request::AiConsentStatus { bot }
        | Request::AiConsentOff { bot, .. }
        | Request::Mcp { bot, .. }
        | Request::McpStdio { bot }
        | Request::Delete { bot } => Some(bot.clone()),
    };
    match &name {
        Some(name) => bots.insert(name, open_bot(paths, name, false).await?),
        None if matches!(request, Request::Status) => {
            for (name, _) in bot::list_roots(&paths.bots_dir()) {
                bots.insert(&name, open_bot(paths, &name, false).await?);
            }
        }
        None if matches!(request, Request::Create { .. }) => {}
        None => return Ok(String::new()),
    }
    let reports = matches!(
        request,
        Request::Mcp {
            mcp: McpAction::Enable | McpAction::Status,
            ..
        }
    );
    let created = match &request {
        Request::Create { bot, .. } => Some(bot.clone()),
        _ => None,
    };
    let result = Box::pin(execute(paths, &bots, request)).await;
    for loaded in bots.all() {
        loaded.close().await;
    }
    if let Some(name) = created {
        return result.map(|reply| format!(
            "{reply}\nNext: yappers-server bot join {name} <invite>, then bot script set {name} ..."
        ));
    }
    if reports {
        return result.map(|text| {
            format!(
                "{text}\n\nHTTP listener not running: the server is not running (start it with \
                 `yappers-server run`)"
            )
        });
    }
    result
}

/// `bot crons`: one line per job, with its schedule, next run and last result (UTC).
fn format_crons(crons: &Value) -> String {
    let jobs = crons["jobs"].as_array().cloned().unwrap_or_default();
    if jobs.is_empty() {
        return "no scheduled jobs".into();
    }
    let time = |value: &Value| {
        value
            .as_u64()
            .map_or_else(|| "-".to_owned(), hub_bot_host::schedule::format_utc)
    };
    let mut lines = vec![format!(
        "{} of {} jobs (times in UTC)",
        jobs.len(),
        crons["max_jobs"].as_u64().unwrap_or(0)
    )];
    for job in &jobs {
        let schedule = match (job["every"].as_str(), job["cron"].as_str()) {
            (Some(every), _) => format!("every {every}"),
            (_, Some(cron)) => format!("cron \"{cron}\""),
            _ => "?".into(),
        };
        let tz = job["tz"].as_str().unwrap_or("UTC");
        let schedule = if tz == "UTC" {
            schedule
        } else {
            format!("{schedule} {tz}")
        };
        let last = if job["running"] == true {
            "running".to_owned()
        } else {
            job["last_result"]
                .as_str()
                .unwrap_or("never ran")
                .to_owned()
        };
        lines.push(format!(
            "{}  {schedule}  missed:{}  next {}  last {} ({last})",
            job["name"].as_str().unwrap_or("?"),
            job["missed"].as_str().unwrap_or("skip"),
            time(&job["next_ms"]),
            time(&job["last_run_ms"]),
        ));
    }
    lines.join("\n")
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// Executes one request on the opened bots.
async fn execute(paths: &Paths, bots: &Bots, request: Request) -> Result<String, String> {
    // A concurrent load must not open a new root before its creator publishes it.
    static OPEN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let loaded = |name: &str| {
        bots.get(name).ok_or_else(|| {
            format!("bot {name} is not loaded. Check the server log and restart yappers-server")
        })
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
            let _open = OPEN.lock().await;
            if bots.get(&bot).is_none() {
                bots.insert(&bot, open_bot(paths, &bot, false).await?);
            }
            Ok(format!("Loaded {bot}."))
        }
        Request::Create {
            bot,
            about,
            avatar_png,
        } => {
            let _open = OPEN.lock().await;
            if bots.get(&bot).is_some() {
                return Err(format!("a bot {bot} exists"));
            }
            // open_bot also rejects an existing root, even when it is unloaded.
            // Apply the profile to this exact handle before publishing it.
            let loaded = open_bot(paths, &bot, true).await?;
            let account = loaded.account.account_id().unwrap_or_default();
            let reply = format!("Created bot {bot} ({account}).");
            let profile = if about.is_some() || avatar_png.is_some() {
                loaded
                    .bot
                    .execute(
                        ControlCommand::SetProfile {
                            name: Some(bot.clone()),
                            about,
                            avatar_png,
                        },
                        &Origin::Local,
                    )
                    .await
                    .map(|_| ())
            } else {
                Ok(())
            };
            bots.insert(&bot, loaded);
            profile.map_err(|e| format!("{reply} Profile update failed: {e}"))?;
            Ok(reply)
        }
        Request::Unload { bot } => {
            if let Some(loaded) = bots.remove(&bot) {
                loaded.close().await;
            }
            Ok(String::new())
        }
        Request::Delete { bot } => {
            if let Some(loaded) = bots.remove(&bot) {
                loaded.close().await;
            }
            remove_bot_files(paths, &bot).await
        }
        Request::Control { bot, command } => {
            let answer = loaded(&bot)?
                .bot
                .execute(command, &Origin::Operator)
                .await
                .map_err(|e| e.to_string())?;
            Ok(pretty(&answer))
        }
        Request::Storage {
            bot,
            storage: action,
        } => {
            let account = &loaded(&bot)?.account;
            match action {
                StorageAction::Du => {
                    let mut snapshot = account
                        .storage_snapshot()
                        .await
                        .map_err(|error| error.code)?;
                    if let Some(object) = snapshot.as_object_mut() {
                        object.remove("files");
                        object.remove("unsharedScopes");
                    }
                    Ok(pretty(&snapshot))
                }
                StorageAction::Ls { kind } => {
                    let mut snapshot = account
                        .storage_snapshot()
                        .await
                        .map_err(|error| error.code)?;
                    if let Some(kind) = kind
                        && let Some(files) = snapshot["files"].as_array_mut()
                    {
                        files.retain(|file| file["kind"] == kind.as_str());
                    }
                    Ok(pretty(&snapshot))
                }
                StorageAction::Prune {
                    older_than_ms,
                    target_bytes,
                    scope,
                    kind,
                    dry_run,
                } => Ok(pretty(
                    &account
                        .storage_prune(older_than_ms, target_bytes, scope, kind, None, dry_run)
                        .await
                        .map_err(|error| error.code)?,
                )),
                StorageAction::Unshare {
                    file,
                    chat,
                    unshared,
                } => Ok(pretty(
                    &account
                        .storage_unshare(file, chat, unshared)
                        .await
                        .map_err(|error| error.code)?,
                )),
                StorageAction::Gc => Ok(pretty(
                    &account.storage_gc().await.map_err(|error| error.code)?,
                )),
            }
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
        Request::BotAddCode { bot } => {
            let loaded = loaded(&bot)?;
            let code = loaded
                .account
                .bot_add_code(loaded.bot.settings().add_policy)
                .await
                .map_err(|e| e.code)?;
            let left_ms = code["shortExpiresAtMs"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(hub_core::time::unix_now_ms_saturating());
            Ok(format!(
                "Add code for {bot} (policy: {}):\n\nPermanent: {}\nShort (about {} h left): {}\n\nWho may add the bot by either code: `bot add-policy`.",
                code["policy"].as_str().unwrap_or("owners"),
                code["permanent"].as_str().unwrap_or_default(),
                left_ms.div_ceil(3_600_000),
                code["short"].as_str().unwrap_or_default(),
            ))
        }
        Request::BotKvLimit { bot, limit } => {
            let loaded = loaded(&bot)?;
            let limit = match limit.as_str() {
                "default" => None,
                text => Some(bot::parse_kv_limit(text)?),
            };
            loaded.bot.set_kv_limit(limit).map_err(|e| e.to_string())?;
            Ok(match loaded.bot.host().kv().limit() {
                Some(bytes) => format!("The kv limit is {bytes} bytes."),
                None => "The kv store has no limit but the disk.".into(),
            })
        }
        Request::BotAddPolicy { bot, policy } => {
            let loaded = loaded(&bot)?;
            let policy = hub_core::bot_add::BotAddPolicy::parse(&policy)
                .ok_or_else(|| format!("unknown add policy {policy}"))?;
            loaded
                .bot
                .set_add_policy(policy)
                .map_err(|e| e.to_string())?;
            // Reseal the kept ticket with the new policy now, so a code already
            // shown stands for the choice that is in force.
            let _ = loaded
                .account
                .bot_add_code(policy)
                .await
                .map_err(|e| e.code)?;
            Ok(format!("Add policy for {bot}: {}.", policy.as_str()))
        }
        Request::AiConsentAsk {
            bot,
            space,
            channel,
        } => {
            let record = loaded(&bot)?
                .bot
                .host()
                .ask_ai_consent(&space, channel)
                .await
                .map_err(|refusal| refusal.message)?;
            Ok(format!(
                "Consent card posted in channel {}. No AI model reads this Space through {bot} \
                 until a Space owner or Admin presses Allow AI.",
                record.channel
            ))
        }
        Request::AiConsentStatus { bot } => {
            let consents = loaded(&bot)?.bot.host().ai_consents();
            let mut lines = Vec::new();
            for (space, record) in consents {
                let consent = loaded(&bot)?.bot.host().ai_consent(&space).await;
                let by = record
                    .decided
                    .as_ref()
                    .map(|decider| {
                        format!(
                            " by {} at {}",
                            if decider.account.is_empty() {
                                "the operator"
                            } else {
                                decider.account.as_str()
                            },
                            hub_bot_host::ai_consent::utc(decider.at_ms)
                        )
                    })
                    .unwrap_or_default();
                lines.push(format!(
                    "{space}  {:?}{by}  ({})",
                    record.state,
                    if consent == hub_bot_host::ai_consent::AiConsent::Allowed {
                        "AI may read"
                    } else {
                        "AI may not read"
                    }
                ));
            }
            Ok(if lines.is_empty() {
                format!("{bot} has posted no consent card.")
            } else {
                lines.join("\n")
            })
        }
        Request::AiConsentOff { bot, space } => {
            loaded(&bot)?
                .bot
                .host()
                .stop_ai_consent(&space)
                .await
                .map_err(|refusal| refusal.message)?;
            Ok(format!("AI consent in {space} withdrawn."))
        }
        Request::Mcp { bot, mcp } => {
            let engine = bots
                .engine(&bot)
                .ok_or_else(|| format!("no bot {bot} is running"))?;
            mcp_action(&bot, &engine, mcp).await
        }
        Request::McpStdio { bot } => {
            let engine = bots
                .engine(&bot)
                .ok_or_else(|| format!("no bot {bot} is running"))?;
            if engine.access().enabled() {
                Ok(String::new())
            } else {
                Err(format!(
                    "MCP is off for {bot}; turn it on with `yappers-server bot mcp enable {bot}`"
                ))
            }
        }
    }
}

/// What every MCP setup prints (docs/design/bot-mcp.md 5.8).
const MCP_PRIVACY: &str = "An AI model will read the messages this bot can read in the Spaces \
and channels you grant, and can act as the bot within the rights you give it. What it reads is \
sent to the company that runs the model, under that company's terms. Yappers cannot see or \
limit what that company does with it. Every Space needs an owner's or Admin's Allow first \
(`yappers-server bot ai consent <bot> <space>`).";

/// One `bot mcp` action on `bot`'s engine.
async fn mcp_action(bot: &str, engine: &McpEngine, action: McpAction) -> Result<String, String> {
    let token_text = |token: &str, what: &str| {
        format!(
            "{what}\n\n  {token}\n\nThis token is shown once. Give it to your MCP client as \
`Authorization: Bearer <token>` for http://{}/bots/{bot}/mcp (yappers-server run serves it), \
or launch `yappers-server bot mcp stdio {bot}` instead (no token needed).\n\n{MCP_PRIVACY}",
            mcp_listen_text()
        )
    };
    match action {
        McpAction::Enable => {
            let token = engine.enable().await?;
            Ok(token_text(
                &token,
                &format!("MCP is on for {bot}; the AI badge shows by its name."),
            ))
        }
        McpAction::Disable => {
            engine.disable().await?;
            Ok(format!(
                "MCP is off for {bot}: its token no longer works and the AI badge is hidden."
            ))
        }
        McpAction::Rotate => {
            let token = engine.rotate()?;
            Ok(token_text(
                &token,
                "A new token; the old one works 10 more minutes.",
            ))
        }
        McpAction::Status => Ok(pretty(&json!({
            "access": engine.access().status(),
            "badge": engine.host().ai_badge(),
            "pending_approvals": engine.approvals().len(),
        }))),
        McpAction::Set {
            history_days,
            all_channels,
            add_channels,
            remove_channels,
            approval,
            dms,
            add_folders,
            remove_folders,
            wake,
            wake_mentions_only,
        } => {
            let mut settings = engine.access().settings();
            use hub_bot_host::mcp::scope::{Scope, Target};
            if let Some(dms) = dms {
                // The bot's DMs with every friend, to read and to send in (scope `AllDms`).
                for scope in [&mut settings.grants.read, &mut settings.grants.send] {
                    scope.include.retain(|target| *target != Target::AllDms);
                    if dms {
                        scope.include.push(Target::AllDms);
                    }
                }
            }
            if let Some(wake) = wake {
                settings.grants.wake = Scope::of(if wake == "everyone" {
                    vec![Target::AllSpaces, Target::AllDms]
                } else {
                    vec![Target::Owner]
                });
            }
            if let Some(mentions) = wake_mentions_only {
                settings.wake_mentions_only = mentions;
            }
            for folder in add_folders {
                if !settings.file_folders.contains(&folder) {
                    settings.file_folders.push(folder);
                }
            }
            settings
                .file_folders
                .retain(|folder| !remove_folders.contains(folder));
            if let Some(days) = history_days {
                settings.history_days = (days > 0).then_some(days);
            }
            if let Some(all) = all_channels {
                settings.all_channels = all;
            }
            for channel in add_channels {
                if !settings.extra_channels.contains(&channel) {
                    settings.extra_channels.push(channel);
                }
            }
            settings
                .extra_channels
                .retain(|channel| !remove_channels.contains(channel));
            if let Some(approval) = approval {
                settings.approval_destructive = approval;
            }
            engine
                .access()
                .set_settings(settings.clone())
                .map_err(|e| e.to_string())?;
            Ok(pretty(&json!(settings)))
        }
        McpAction::Approvals => {
            let pending = engine.approvals();
            Ok(if pending.is_empty() {
                format!("No AI action of {bot} waits for approval.")
            } else {
                pretty(&json!(pending))
            })
        }
        McpAction::Decide { id, approve } => Ok(pretty(&engine.decide(&id, approve).await?)),
        McpAction::Audit { lines } => Ok(engine.audit().tail(usize::from(lines)).join("\n")),
    }
}

/// Where the MCP HTTP listener binds: `YAPPERS_SERVER_MCP_LISTEN` (default 127.0.0.1:8765, or
/// `off`). A non-loopback address needs `YAPPERS_SERVER_MCP_ALLOW_REMOTE=1` (and TLS in front:
/// the token travels in every request).
fn mcp_listen() -> Result<Option<std::net::SocketAddr>, String> {
    let text = std::env::var("YAPPERS_SERVER_MCP_LISTEN")
        .unwrap_or_else(|_| hub_bot_host::mcp::server::DEFAULT_LISTEN.to_owned());
    if text == "off" {
        return Ok(None);
    }
    let address: std::net::SocketAddr = text
        .parse()
        .map_err(|_| format!("YAPPERS_SERVER_MCP_LISTEN is not an address: {text}"))?;
    if !address.ip().is_loopback()
        && std::env::var("YAPPERS_SERVER_MCP_ALLOW_REMOTE").as_deref() != Ok("1")
    {
        return Err(format!(
            "the MCP listener {address} is not a loopback address; set YAPPERS_SERVER_MCP_ALLOW_REMOTE=1 behind a TLS proxy, or use stdio over SSH"
        ));
    }
    Ok(Some(address))
}

fn mcp_listen_text() -> String {
    match mcp_listen() {
        Ok(Some(address)) => address.to_string(),
        Ok(None) => "off".to_owned(),
        Err(error) => error,
    }
}

/// The MCP HTTP listener: hub-bot-host's [`hub_bot_host::mcp::server::Listener`], bound only
/// while at least one bot has MCP on (review 2026-11-30), so a server without AI bots opens no
/// port. A bind that fails is retried every [`MCP_HTTP_RETRY`] and after every bot start or
/// reload, and `bot mcp enable|status` say why it is down.
#[derive(Default)]
struct McpHttp(hub_bot_host::mcp::server::Listener);

/// How often a wanted but unbound listener is tried again.
const MCP_HTTP_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

use hub_bot_host::mcp::server::ListenerStatus as McpHttpStatus;

/// What `bot mcp enable|status` print about the listener.
trait StatusText {
    fn text(&self) -> String;
}

impl StatusText for McpHttpStatus {
    fn text(&self) -> String {
        match self {
            Self::Off => {
                "HTTP listener off (no bot has MCP on, or YAPPERS_SERVER_MCP_LISTEN=off)".into()
            }
            Self::Listening(address) => format!("HTTP listener running on {address}"),
            Self::Down(error) => format!(
                "HTTP listener not running: {error} (tried again every {} s; stdio still works)",
                MCP_HTTP_RETRY.as_secs()
            ),
        }
    }
}

impl McpHttp {
    /// Binds the listener when `wanted` and none runs; stops it when not `wanted`.
    async fn reconcile(
        &self,
        wanted: bool,
        address: Option<std::net::SocketAddr>,
        lookup: impl FnOnce() -> hub_bot_host::mcp::server::Lookup,
    ) -> Result<(), String> {
        self.0.reconcile(wanted, address, lookup).await.map(|_| ())
    }

    fn status(&self) -> McpHttpStatus {
        self.0.status()
    }

    /// Follows the bots: bound while any of them has MCP on.
    async fn follow(&self, bots: &Arc<Bots>) {
        let wanted = bots.all().iter().any(|loaded| {
            bots.engine(loaded.bot.name())
                .is_some_and(|engine| engine.access().enabled())
        });
        let address = match mcp_listen() {
            Ok(address) => address,
            Err(error) => {
                if wanted {
                    tracing::error!(%error, "MCP over HTTP stays off");
                    self.0.set_down(error);
                }
                None
            }
        };
        let lookup = || -> hub_bot_host::mcp::server::Lookup {
            let bots = Arc::clone(bots);
            Arc::new(move |name: &str| bots.engine(name))
        };
        if let Err(error) = self.reconcile(wanted, address, lookup).await {
            tracing::error!(%error, "MCP over HTTP did not start");
        }
    }
}

/// `bot mcp stdio`: pipes this process's stdio to the running server's MCP session of `bot`.
async fn mcp_stdio(paths: &Paths, bot: String) -> Result<String, String> {
    let Some((mut read, mut write)) = control::stream(paths, &Request::McpStdio { bot }).await?
    else {
        return Err("the server is not running; start it with `yappers-server run`".into());
    };
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let up = async {
        let copied = tokio::io::copy(&mut stdin, &mut write).await;
        let _ = tokio::io::AsyncWriteExt::shutdown(&mut write).await;
        copied
    };
    let down = tokio::io::copy(&mut read, &mut stdout);
    tokio::select! {
        result = up => result.map(|_| ()),
        result = down => result.map(|_| ()),
    }
    .map_err(|e| e.to_string())?;
    Ok(String::new())
}

async fn daemon(paths: &Paths) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    let _exclusive = {
        let config = std::fs::File::open(&paths.config).map_err(|e| e.to_string())?;
        config
            .try_lock()
            .map_err(|e| format!("server directory is in use: {e}"))?;
        config
    };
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
    // The AI badge follows each bot's MCP switch, also after an interrupted enable or disable.
    for loaded in bots.all() {
        if let Some(engine) = bots.engine(loaded.bot.name()) {
            engine.sync_badge().await;
        }
    }
    let http = Arc::new(McpHttp::default());
    http.follow(&bots).await;
    let retry = {
        let (bots, http) = (Arc::clone(&bots), Arc::clone(&http));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(MCP_HTTP_RETRY).await;
                if matches!(http.status(), McpHttpStatus::Down(_)) {
                    http.follow(&bots).await;
                }
            }
        })
    };
    let streams: control::StreamFn = {
        let bots = Arc::clone(&bots);
        Arc::new(move |request, (read, write)| {
            let engine = match &request {
                Request::McpStdio { bot } => bots.engine(bot),
                _ => None,
            };
            Box::pin(async move {
                if let Some(engine) = engine {
                    hub_bot_host::mcp::server::serve_io(engine, read, write, "stdio").await;
                }
            })
        })
    };
    let served = {
        let bots = Arc::clone(&bots);
        let server_paths = paths.clone();
        let http = Arc::clone(&http);
        control::serve_with_streams(
            paths,
            move |request| {
                let bots = Arc::clone(&bots);
                let paths = server_paths.clone();
                let http = Arc::clone(&http);
                async move {
                    // The listener is bound only while some bot has MCP on; a bot that starts,
                    // reloads or is deleted may change that.
                    let follows = matches!(
                        request,
                        Request::Mcp { .. }
                            | Request::Delete { .. }
                            | Request::Load { .. }
                            | Request::Create { .. }
                            | Request::Control { .. }
                    );
                    let reports = matches!(
                        request,
                        Request::Mcp {
                            mcp: McpAction::Enable | McpAction::Status,
                            ..
                        }
                    );
                    let result = Box::pin(execute(&paths, &bots, request)).await;
                    if follows {
                        http.follow(&bots).await;
                    }
                    if reports {
                        return result.map(|text| format!("{text}\n\n{}", http.status().text()));
                    }
                    result
                }
            },
            Some(streams),
            shutdown_signal(),
        )
        .await
    };
    retry.abort();
    http.reconcile(false, None, || unreachable!("never binds"))
        .await
        .ok();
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

/// The words of `account`'s pending pairing in an `owner_list` answer.
fn pending_words(listed: &Value, account: &str) -> Option<String> {
    listed["pending"]
        .as_array()?
        .iter()
        .find(|p| p["account"] == account)
        .and_then(|p| p["words"].as_str())
        .map(str::to_owned)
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

/// Removes a closed bot's folder and frees its script user. Called by the daemon (which has the
/// service's capabilities) and by the CLI only for a bot with no per-user script.
async fn remove_bot_files(paths: &Paths, bot: &str) -> Result<String, String> {
    let root = bot_root(paths, bot)?;
    let settings = bot::Settings::load(&root).unwrap_or_default();
    let _gate = SCRIPT_USER_GATE.lock().await;
    let _file_lock = lock_script_users(paths).await?;
    let run_as = settings.script_user.as_deref().and_then(script_user_ids);
    if let Some(user) = &settings.script_user {
        // R7-2/R7-5: nothing of the deleted bot survives under the user it may be handed to
        // next. Kill first, then clear what it wrote.
        #[cfg(unix)]
        if let Some(run_as) = run_as {
            hub_bot_host::supervisor::kill_uid_processes(run_as)?;
        }
        hub_bot_host::files::clear_bot_tmp(&root.join(bot::TMP_DIR), run_as)?;
        #[cfg(unix)]
        if let Some(run_as) = run_as {
            hub_bot_host::supervisor::remove_uid_temp_files(
                run_as,
                &[
                    Path::new("/dev/shm"),
                    Path::new("/tmp"),
                    Path::new("/var/tmp"),
                ],
            )?;
        }
        let mut freed = read_freed_script_users(paths);
        freed.insert(user.clone(), now_ms());
        write_freed_script_users(paths, &freed)?;
    } else {
        hub_bot_host::files::clear_bot_tmp(&root.join(bot::TMP_DIR), None)?;
    }
    std::fs::remove_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    Ok(format!("Deleted {bot}."))
}

async fn storage_command(paths: &Paths, command: StorageCommand) -> Result<String, String> {
    let (bot, action) = match command {
        StorageCommand::Du { bot } => (bot, StorageAction::Du),
        StorageCommand::Ls { bot, kind } => (bot, StorageAction::Ls { kind }),
        StorageCommand::Prune {
            bot,
            older_than,
            target_bytes,
            scope,
            kind,
            dry_run,
        } => (
            bot,
            StorageAction::Prune {
                older_than_ms: parse_storage_age(&older_than)?,
                target_bytes,
                scope,
                kind,
                dry_run,
            },
        ),
        StorageCommand::Unshare {
            bot,
            file,
            chat,
            resume,
        } => {
            if file.is_none() && chat.is_none() {
                return Err("give --file or --chat".into());
            }
            (
                bot,
                StorageAction::Unshare {
                    file,
                    chat,
                    unshared: !resume,
                },
            )
        }
        StorageCommand::Gc { bot } => (bot, StorageAction::Gc),
        StorageCommand::Browse { bot } => return browse::run(paths, bot).await,
    };
    forward(
        paths,
        Request::Storage {
            bot,
            storage: action,
        },
    )
    .await
}

/// `12h`, `30d` or `365d` as milliseconds.
fn parse_storage_age(text: &str) -> Result<u64, String> {
    let (number, unit) = text.split_at(text.len().saturating_sub(1));
    let value = number
        .parse::<u64>()
        .map_err(|_| format!("age must be 12h, 30d or 365d, not {text}"))?;
    let unit_ms = match unit {
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => return Err(format!("age must be 12h, 30d or 365d, not {text}")),
    };
    value
        .checked_mul(unit_ms)
        .filter(|milliseconds| *milliseconds > 0)
        .ok_or_else(|| format!("age is out of range: {text}"))
}

async fn bot_command(paths: &Paths, command: BotCommand) -> Result<String, String> {
    match command {
        BotCommand::Create {
            name,
            avatar,
            about,
        } => {
            forward(
                paths,
                Request::Create {
                    bot: name,
                    about,
                    avatar_png: read_avatar(avatar.as_deref())?,
                },
            )
            .await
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
        BotCommand::Crons { bot } => {
            let status = forward(paths, control(bot, ControlCommand::Status)).await?;
            let status: Value = serde_json::from_str(&status)
                .map_err(|_| "the bot's status could not be read".to_owned())?;
            Ok(format_crons(&status["crons"]))
        }
        BotCommand::AddCode { bot } => forward(paths, Request::BotAddCode { bot }).await,
        BotCommand::AddPolicy { bot, policy } => {
            forward(paths, Request::BotAddPolicy { bot, policy }).await
        }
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
        BotCommand::Set {
            bot,
            profile,
            kv_limit,
        } => {
            let mut said = Vec::new();
            if let Some(limit) = kv_limit {
                if limit != "default" {
                    bot::parse_kv_limit(&limit)?;
                }
                said.push(
                    forward(
                        paths,
                        Request::BotKvLimit {
                            bot: bot.clone(),
                            limit,
                        },
                    )
                    .await?,
                );
                if profile == ProfileArgs::default() {
                    return Ok(said.join("\n"));
                }
            }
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
            .await?;
            said.push("Profile set.".into());
            Ok(said.join("\n"))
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
            // N5: the running server has the capabilities a per-user script needs; it deletes.
            if let Some(reply) =
                control::request(paths, &Request::Delete { bot: bot.clone() }).await?
            {
                return Ok(reply);
            }
            let settings = bot::Settings::load(&root).unwrap_or_default();
            if settings.script_user.is_some() {
                return Err(format!(
                    "bot {bot} runs as its own user; deleting it needs the running server's \
                     capabilities. Start `yappers-server run` and retry."
                ));
            }
            remove_bot_files(paths, &bot).await
        }
        BotCommand::Join {
            bot,
            invite,
            mirror,
            standard,
        } => {
            let mode = if mirror {
                Some(SpaceMode::Mirror)
            } else if standard {
                Some(SpaceMode::Standard)
            } else {
                None
            };
            forward(
                paths,
                control(bot, ControlCommand::JoinSpace { invite, mode }),
            )
            .await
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
            OwnerCommand::Approve { bot, account, yes } => {
                let listed =
                    forward(paths, control(bot.clone(), ControlCommand::OwnerList)).await?;
                let listed: Value = serde_json::from_str(&listed).map_err(|e| e.to_string())?;
                let words = pending_words(&listed, &account).ok_or_else(|| {
                    format!("no pairing from {account} waits for approval on {bot}")
                })?;
                let text = format!(
                    "Approve {account} as an owner of {bot}?\nWords of this pairing: {words}\n\
                     They must match the words the owner's app shows."
                );
                if !ask(&text, yes) {
                    return Ok("Not approved.".into());
                }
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
        BotCommand::Ai { command } => match command {
            AiCommand::Consent {
                bot,
                space,
                channel,
            } => {
                forward(
                    paths,
                    Request::AiConsentAsk {
                        bot,
                        space,
                        channel,
                    },
                )
                .await
            }
            AiCommand::Status { bot } => forward(paths, Request::AiConsentStatus { bot }).await,
            AiCommand::Off { bot, space } => {
                forward(paths, Request::AiConsentOff { bot, space }).await
            }
        },
        BotCommand::Mcp { command } => {
            let (bot, action) = match command {
                McpCommand::Stdio { bot } => return mcp_stdio(paths, bot).await,
                McpCommand::Enable { bot } => (bot, McpAction::Enable),
                McpCommand::Disable { bot } => (bot, McpAction::Disable),
                McpCommand::Status { bot } => (bot, McpAction::Status),
                McpCommand::Token {
                    command: McpTokenCommand::Rotate { bot },
                } => (bot, McpAction::Rotate),
                McpCommand::Set {
                    bot,
                    history_days,
                    all_channels,
                    add_channels,
                    remove_channels,
                    approval,
                    dms,
                    add_folders,
                    remove_folders,
                    wake,
                    wake_mentions,
                } => {
                    // A folder is kept as the server will find it: absolute, links followed.
                    let add_folders = add_folders
                        .into_iter()
                        .map(|folder| {
                            folder
                                .canonicalize()
                                .ok()
                                .filter(|folder| folder.is_dir())
                                .map(|folder| folder.to_string_lossy().into_owned())
                                .ok_or_else(|| format!("{} is not a folder", folder.display()))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let remove_folders = remove_folders
                        .into_iter()
                        .map(|folder| {
                            folder
                                .canonicalize()
                                .unwrap_or(folder)
                                .to_string_lossy()
                                .into_owned()
                        })
                        .collect();
                    let history_days = history_days
                        .map(|text| match text.as_str() {
                            "unbounded" => Ok(0),
                            days => days
                                .parse::<u32>()
                                .ok()
                                .filter(|days| (1..=36_500).contains(days))
                                .ok_or_else(|| {
                                    format!("--history-days is 1-36500 or unbounded, not {days}")
                                }),
                        })
                        .transpose()?;
                    (
                        bot,
                        McpAction::Set {
                            history_days,
                            all_channels: all_channels.map(|state| state == "on"),
                            add_channels,
                            remove_channels,
                            approval: approval.map(|state| state == "on"),
                            dms: dms.map(|state| state == "on"),
                            add_folders,
                            remove_folders,
                            wake,
                            wake_mentions_only: wake_mentions.map(|state| state == "on"),
                        },
                    )
                }
                McpCommand::Approvals { bot } => (bot, McpAction::Approvals),
                McpCommand::Approve { bot, id } => (bot, McpAction::Decide { id, approve: true }),
                McpCommand::Refuse { bot, id } => (bot, McpAction::Decide { id, approve: false }),
                McpCommand::Audit { bot, lines } => (bot, McpAction::Audit { lines }),
            };
            forward(paths, Request::Mcp { bot, mcp: action }).await
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crons_print_one_line_per_job() {
        assert_eq!(
            format_crons(&serde_json::json!({"jobs": []})),
            "no scheduled jobs"
        );
        let crons = serde_json::json!({"max_jobs": 64, "jobs": [
            {"name": "count", "every": "5m", "tz": "UTC", "missed": "skip",
             "next_ms": 1_795_910_700_000_u64, "last_run_ms": null, "last_result": null, "running": false},
            {"name": "digest", "cron": "0 9 * * *", "tz": "+03:00", "missed": "once",
             "next_ms": 1_795_932_000_000_u64, "last_run_ms": 1_795_845_600_000_u64,
             "last_result": "error: boom", "running": false},
        ]});
        assert_eq!(
            format_crons(&crons),
            [
                "2 of 64 jobs (times in UTC)",
                "count  every 5m  missed:skip  next 2026-11-29 00:05  last - (never ran)",
                concat!(
                    "digest  cron \"0 9 * * *\" +03:00  missed:once  next 2026-11-29 06:00  ",
                    "last 2026-11-28 06:00 (error: boom)"
                ),
            ]
            .join("\n")
        );
    }

    /// The tests that touch the process-wide script-user gate run one at a time; otherwise a
    /// `try_lock` here would see another test's legitimate short hold.
    static GATE_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

    // Check the production futures without polling them or opening an
    // account. Leave ample stack for the runtime, callers and debug moves.
    #[test]
    fn bot_dispatch_keeps_offline_state_out_of_the_cli_future() {
        let paths = Paths {
            config: PathBuf::new(),
            data: PathBuf::new(),
        };
        let sizes = [
            (
                "forward",
                std::mem::size_of_val(&forward(&paths, Request::Status)),
            ),
            (
                "bot command",
                std::mem::size_of_val(&bot_command(&paths, bot(&["create", "echo"]))),
            ),
            (
                "open bot",
                std::mem::size_of_val(&open_bot(&paths, "echo", true)),
            ),
        ];
        for (name, bytes) in sizes {
            assert!(bytes < 64 * 1024, "{name} future occupies {bytes} bytes");
        }
    }

    #[tokio::test]
    async fn fxb_create_cannot_turn_load_success_into_a_profile_overwrite() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("c"),
            data: root.path().join("d"),
        };
        private_directory(&paths.config).unwrap();
        let server_paths = paths.clone();
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            control::serve(
                &server_paths,
                move |request| {
                    if !matches!(request, Request::Status) {
                        sent.send(serde_json::to_value(&request).unwrap()).unwrap();
                    }
                    async move {
                        match request {
                            Request::Status => Ok("running".into()),
                            // A daemon which already holds echo treats Load as idempotent.
                            Request::Load { bot } if bot == "echo" => Ok("Loaded echo.".into()),
                            Request::Control {
                                command: ControlCommand::SetProfile { .. },
                                ..
                            } => Ok("changed existing profile".into()),
                            _ => Err("unknown action".into()),
                        }
                    }
                },
                async {
                    let _ = stopped.await;
                },
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !control::running(&paths).await {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let avatar = root.path().join("avatar.png");
        std::fs::write(&avatar, b"image").unwrap();
        let result = bot_command(
            &paths,
            bot(&[
                "create",
                "echo",
                "--about",
                "replacement",
                "--avatar",
                avatar.to_str().unwrap(),
            ]),
        )
        .await;
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        let first = received.try_recv().unwrap();
        assert!(
            received.try_recv().is_err(),
            "sent a second command after {first}"
        );
        assert!(result.is_err(), "{result:?}");
        assert_eq!(
            first,
            json!({"action":"create", "bot":"echo",
            "about":"replacement", "avatar_png":data_encoding::BASE64.encode(b"image")})
        );
        assert!(!paths.bots_dir().exists());
    }

    #[tokio::test]
    async fn fxb_create_refuses_an_existing_unloaded_bot_before_opening_it() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("c"),
            data: root.path().join("d"),
        };
        let bot_root = bot::create_root(&paths.bots_dir(), "echo").unwrap();
        let settings = bot_root.join(bot::SETTINGS_FILE);
        let original = std::fs::read(&settings).unwrap();
        let bots = Bots::default();
        let request = Request::Create {
            bot: "echo".into(),
            about: Some("overwrite".into()),
            avatar_png: Some("aW1hZ2U=".into()),
        };
        assert_eq!(
            execute(&paths, &bots, request).await.unwrap_err(),
            "a bot echo exists"
        );
        assert!(bots.get("echo").is_none());
        assert_eq!(std::fs::read(settings).unwrap(), original);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn create_and_script_set_use_the_daemon_without_a_cli_key() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("c"),
            data: root.path().join("d"),
        };
        private_directory(&paths.config).unwrap();
        let lock = std::fs::File::open(&paths.config).unwrap();
        lock.try_lock().unwrap();
        let err = bot_command(&paths, bot(&["create", "echo"]))
            .await
            .unwrap_err();
        assert!(err.contains("restart"), "{err}");
        let server_paths = paths.clone();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            control::serve(
                &server_paths,
                |request| async move {
                    match request {
                        Request::Create {
                            bot,
                            about: None,
                            avatar_png: None,
                        } if bot == "echo" => Ok("created here".into()),
                        Request::ScriptFile { bot, path }
                            if bot == "echo" && path.ends_with("echo.py") =>
                        {
                            Ok("set here".into())
                        }
                        _ => Err("unexpected request".into()),
                    }
                },
                async {
                    let _ = stopped.await;
                },
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !paths.control_socket().exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            bot_command(&paths, bot(&["create", "echo"])).await.unwrap(),
            "created here"
        );
        let file = root.path().join("echo.py");
        std::fs::write(&file, "").unwrap();
        let set = bot(&["script", "set", "echo", file.to_str().unwrap(), "--yes"]);
        assert_eq!(bot_command(&paths, set).await.unwrap(), "set here");
        assert!(!paths.bots_dir().exists());
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    /// N5: without the daemon, a per-user bot cannot be deleted by the CLI; it says what to do.
    #[tokio::test]
    async fn deleting_a_per_user_bot_without_the_server_says_so() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("config"),
            data: root.path().join("data"),
        };
        private_directory(&paths.config).unwrap();
        let bot_root = bot::create_root(&paths.bots_dir(), "x").unwrap();
        let mut settings = bot::Settings::load(&bot_root).unwrap();
        settings.script_user = Some("yappers-bot-1".into());
        settings.save(&bot_root).unwrap();
        let error = bot_command(
            &paths,
            BotCommand::Delete {
                bot: "x".into(),
                yes: true,
            },
        )
        .await
        .unwrap_err();
        assert!(error.contains("running server's capabilities"), "{error}");
        assert!(bot_root.exists(), "nothing was deleted without the daemon");
    }

    /// R7-6 residue: the cross-process lock lives beside the key, in the config folder.
    #[tokio::test]
    async fn the_script_user_lock_file_is_in_the_config_folder() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("config"),
            data: root.path().join("data"),
        };
        let _lock = lock_script_users(&paths).await.unwrap();
        assert!(paths.config.join(SCRIPT_USERS_LOCK_FILE).is_file());
    }

    /// C2: a user another bot already recorded is taken, while the same bot's own is not.
    #[test]
    fn a_script_user_recorded_by_another_bot_is_taken() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("config"),
            data: root.path().join("data"),
        };
        let one = bot::create_root(&paths.bots_dir(), "one").unwrap();
        bot::create_root(&paths.bots_dir(), "two").unwrap();
        let mut settings = bot::Settings::load(&one).unwrap();
        settings.script_user = Some("yappers-bot-1".into());
        settings.save(&one).unwrap();
        assert!(script_user_taken_by_another_bot(
            &paths,
            "two",
            "yappers-bot-1"
        ));
        assert!(!script_user_taken_by_another_bot(
            &paths,
            "one",
            "yappers-bot-1"
        ));
        assert!(!script_user_taken_by_another_bot(
            &paths,
            "two",
            "yappers-bot-2"
        ));
    }

    /// B2: a reservation names its bot, so a concurrent open of that bot keeps its user and a
    /// release for another user leaves it alone.
    #[test]
    fn a_script_user_reservation_belongs_to_its_bot() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("config"),
            data: root.path().join("data"),
        };
        private_directory(&paths.config).unwrap();
        reserve_script_user(&paths, "one", "yappers-bot-1").unwrap();
        reserve_script_user(&paths, "two", "yappers-bot-2").unwrap();
        let reserved = read_reserved_script_users(&paths);
        assert_eq!(reserved["one"].0, "yappers-bot-1");
        assert_eq!(reserved["two"].0, "yappers-bot-2");
        release_reserved_script_user(&paths, "one", "yappers-bot-2").unwrap();
        assert!(
            read_reserved_script_users(&paths).contains_key("one"),
            "another user's release does not drop this bot's reservation"
        );
        release_reserved_script_user(&paths, "one", "yappers-bot-1").unwrap();
        assert_eq!(read_reserved_script_users(&paths).len(), 1);
    }

    /// B2: while one open waits in its slow account step, another create still gets the lock.
    #[tokio::test]
    async fn a_slow_open_does_not_block_another_create() {
        let _serial = GATE_TESTS.lock().await;
        // A configured user pool changes the host path this seam watches; the lock scope is the
        // same either way, and the installer's users need not exist in a test.
        if std::env::var_os(SCRIPT_USER_ENV).is_some() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("config"),
            data: root.path().join("data"),
        };
        private_directory(&paths.config).unwrap();
        bot::create_root(&paths.bots_dir(), "slow").unwrap();
        secret::create(&secret::source(&paths).unwrap()).unwrap();
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        *OPEN_SEAM.lock().unwrap_or_else(PoisonError::into_inner) = Some(OpenSeam {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        });
        let open_paths = Paths {
            config: paths.config.clone(),
            data: paths.data.clone(),
        };
        let open = tokio::spawn(async move { open_bot(&open_paths, "slow", false).await });
        entered.notified().await;
        let gate_free = SCRIPT_USER_GATE.try_lock().is_ok();
        let file_free =
            tokio::time::timeout(std::time::Duration::from_secs(2), lock_script_users(&paths))
                .await
                .is_ok();
        release.notify_one();
        let _ = open.await.unwrap();
        assert!(
            gate_free,
            "the process gate is not held across the slow open"
        );
        assert!(
            file_free,
            "the config lock is not held across the slow open"
        );
    }

    /// R7-6: a create holds the one process-wide gate while it chooses and records its user.
    #[tokio::test]
    async fn script_user_assignment_is_process_wide_serial() {
        let _serial = GATE_TESTS.lock().await;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let active = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let task = |active: Arc<AtomicUsize>, most: Arc<AtomicUsize>| async move {
            let _gate = SCRIPT_USER_GATE.lock().await;
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            active.fetch_sub(1, Ordering::SeqCst);
        };
        tokio::join!(
            task(active.clone(), most.clone()),
            task(active.clone(), most.clone()),
            task(active.clone(), most.clone()),
        );
        assert_eq!(most.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_cli_parses_every_command() {
        assert_eq!(parse(&["init"]).unwrap().command, Command::Init);
        assert_eq!(parse(&["run"]).unwrap().command, Command::Run);
        assert_eq!(parse(&["status"]).unwrap().command, Command::Status);
        assert_eq!(parse(&["version"]).unwrap().command, Command::Version);
        assert!(matches!(
            parse(&["storage", "du", "dice"]).unwrap().command,
            Command::Storage {
                command: StorageCommand::Du { .. }
            }
        ));
        assert!(matches!(
            parse(&["storage", "ls", "dice", "--kind", "attachments"])
                .unwrap()
                .command,
            Command::Storage {
                command: StorageCommand::Ls {
                    kind: Some(ref kind), ..
                }
            } if kind == "attachments"
        ));
        assert!(matches!(
            parse(&["storage", "prune", "dice", "--older-than", "90d", "--scope", "dm:a"])
                .unwrap()
                .command,
            Command::Storage {
                command: StorageCommand::Prune {
                    ref older_than,
                    dry_run: false,
                    ..
                }
            } if older_than == "90d"
        ));
        assert!(matches!(
            parse(&[
                "storage",
                "prune",
                "dice",
                "--target-bytes",
                "0",
                "--dry-run"
            ])
            .unwrap()
            .command,
            Command::Storage {
                command: StorageCommand::Prune {
                    target_bytes: Some(0),
                    dry_run: true,
                    ..
                }
            }
        ));
        assert_eq!(parse_storage_age("12h").unwrap(), 43_200_000);
        assert_eq!(parse_storage_age("30d").unwrap(), 2_592_000_000);
        assert!(parse_storage_age("0d").is_err());
        assert!(parse_storage_age("30m").is_err());
        assert!(matches!(
            parse(&["storage", "gc", "dice"]).unwrap().command,
            Command::Storage {
                command: StorageCommand::Gc { .. }
            }
        ));
        assert!(matches!(
            parse(&["storage", "browse", "dice"]).unwrap().command,
            Command::Storage {
                command: StorageCommand::Browse { ref bot }
            } if bot == "dice"
        ));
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
        assert_eq!(
            bot(&["add-code", "dice"]),
            BotCommand::AddCode { bot: "dice".into() }
        );
        assert_eq!(
            bot(&["add-policy", "dice", "public"]),
            BotCommand::AddPolicy {
                bot: "dice".into(),
                policy: "public".into()
            }
        );
        assert!(matches!(bot(&["show", "dice"]), BotCommand::Show { .. }));
        assert!(matches!(
            bot(&["status", "dice"]),
            BotCommand::Status { .. }
        ));
        assert_eq!(
            bot(&["crons", "dice"]),
            BotCommand::Crons { bot: "dice".into() }
        );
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
        assert!(matches!(
            bot(&["set", "dice", "--kv-limit", "4G"]),
            BotCommand::Set { kv_limit: Some(limit), .. } if limit == "4G"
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
        // The AI badge follows MCP (`bot mcp enable|disable`); no command hides it.
        assert!(parse(&["bot", "ai", "badge", "dice", "off"]).is_err());
        assert_eq!(
            bot(&["ai", "consent", "dice", "aa", "--channel", "bb"]),
            BotCommand::Ai {
                command: AiCommand::Consent {
                    bot: "dice".into(),
                    space: "aa".into(),
                    channel: Some("bb".into())
                }
            }
        );
        assert!(matches!(
            bot(&["ai", "status", "dice"]),
            BotCommand::Ai {
                command: AiCommand::Status { .. }
            }
        ));
        assert!(matches!(
            bot(&["ai", "off", "dice", "aa"]),
            BotCommand::Ai {
                command: AiCommand::Off { .. }
            }
        ));
        assert_eq!(
            bot(&["mcp", "enable", "echo"]),
            BotCommand::Mcp {
                command: McpCommand::Enable { bot: "echo".into() }
            }
        );
        assert_eq!(
            bot(&["mcp", "token", "rotate", "echo"]),
            BotCommand::Mcp {
                command: McpCommand::Token {
                    command: McpTokenCommand::Rotate { bot: "echo".into() }
                }
            }
        );
        assert_eq!(
            bot(&[
                "mcp",
                "set",
                "echo",
                "--history-days",
                "30",
                "--channel",
                "c1",
                "--channel",
                "c2"
            ]),
            BotCommand::Mcp {
                command: McpCommand::Set {
                    bot: "echo".into(),
                    history_days: Some("30".into()),
                    all_channels: None,
                    add_channels: vec!["c1".into(), "c2".into()],
                    remove_channels: vec![],
                    approval: None,
                    dms: None,
                    add_folders: vec![],
                    remove_folders: vec![],
                    wake: None,
                    wake_mentions: None,
                }
            }
        );
        for words in [
            &["mcp", "disable", "echo"][..],
            &["mcp", "status", "echo"],
            &["mcp", "stdio", "echo"],
            &["mcp", "approvals", "echo"],
            &["mcp", "approve", "echo", "ab"],
            &["mcp", "refuse", "echo", "ab"],
            &["mcp", "audit", "echo", "--lines", "10"],
        ] {
            assert!(matches!(bot(words), BotCommand::Mcp { .. }), "{words:?}");
        }
        assert!(parse(&["bot", "mcp", "set", "echo", "--approval", "maybe"]).is_err());
        // The old one-step command is gone.
        assert!(parse(&["bot", "add", "echo", "--from", "github:o/r"]).is_err());
        let dirs = parse(&["--config-dir", "/c", "status", "--data-dir", "/d"]).unwrap();
        assert_eq!(dirs.config_dir, Some("/c".into()));
        assert_eq!(dirs.data_dir, Some("/d".into()));
    }

    /// Review 2026-11-30: no MCP port while no bot has MCP on.
    #[tokio::test]
    async fn the_mcp_listener_runs_only_while_a_bot_has_mcp_on() {
        let http = McpHttp::default();
        let lookup = || -> hub_bot_host::mcp::server::Lookup { Arc::new(|_: &str| None) };
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = free.local_addr().unwrap();
        drop(free);
        http.reconcile(false, Some(address), lookup).await.unwrap();
        assert!(
            tokio::net::TcpStream::connect(address).await.is_err(),
            "no bot: no port"
        );
        http.reconcile(true, Some(address), lookup).await.unwrap();
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        // Already bound: nothing changes.
        http.reconcile(true, Some(address), lookup).await.unwrap();
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        http.reconcile(false, Some(address), lookup).await.unwrap();
        assert!(
            tokio::net::TcpStream::connect(address).await.is_err(),
            "the last bot turned MCP off: the port closes"
        );
    }

    /// A port taken at enable: the status says why, and the listener binds once it is free.
    #[tokio::test]
    async fn a_taken_port_is_reported_and_bound_once_free() {
        let http = McpHttp::default();
        let lookup = || -> hub_bot_host::mcp::server::Lookup { Arc::new(|_: &str| None) };
        let blocker = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = blocker.local_addr().unwrap();
        assert!(http.reconcile(true, Some(address), lookup).await.is_err());
        let text = http.status().text();
        assert!(
            text.starts_with("HTTP listener not running: cannot bind"),
            "{text}"
        );
        assert!(text.contains(&address.to_string()));
        // Retrying while the port is still taken keeps saying so.
        assert!(http.reconcile(true, Some(address), lookup).await.is_err());
        assert!(matches!(http.status(), McpHttpStatus::Down(_)));
        drop(blocker);
        http.reconcile(true, Some(address), lookup).await.unwrap();
        assert_eq!(http.status(), McpHttpStatus::Listening(address));
        assert!(http.status().text().contains("running on"));
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        http.reconcile(false, Some(address), lookup).await.unwrap();
        assert_eq!(http.status(), McpHttpStatus::Off);
    }

    /// The approve prompt shows the words of exactly the account being approved.
    #[test]
    fn approve_reads_the_words_of_the_pending_account() {
        let listed = serde_json::json!({"pending": [
            {"account": "aa", "words": "one two three four"},
            {"account": "bb", "words": "five six seven eight"},
        ]});
        assert_eq!(
            pending_words(&listed, "bb").as_deref(),
            Some("five six seven eight")
        );
        assert_eq!(pending_words(&listed, "cc"), None);
    }
}
