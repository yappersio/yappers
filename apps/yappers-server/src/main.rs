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
mod control;

mod paths;
mod secret;
mod update;

use clap::{Args, Parser, Subcommand};
use control::{Request, StorageAction};
use hub_bot_host::bot::{self, Origin};
use hub_bot_host::control::{ControlCommand, SpaceMode};
use hub_bot_host::files::private_directory;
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
    /// Join a Space with an invite or join link. A server bot mirrors it by default (it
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
    if !create {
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
    let loaded = match LoadedBot::open(
        &paths.bots_dir(),
        name,
        Protector::Password(&password),
        create,
        limits,
        Arc::clone(&MIRRORS),
    )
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
            loaded.close().await;
            return Err(format!(
                "the script user {user} was taken by another bot while this one opened"
            ));
        }
    }
    Ok(loaded)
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

/// Hands `request` to a running server, or opens the bot it names for it alone (every bot
/// when it may move a mirror).
async fn forward(paths: &Paths, request: Request) -> Result<String, String> {
    if let Some(reply) = control::request(paths, &request).await? {
        return Ok(reply);
    }
    let bots = Bots::default();
    if moves_a_mirror(&request) {
        for (name, _) in bot::list_roots(&paths.bots_dir()) {
            bots.insert(&name, open_bot(paths, &name, false).await?);
        }
        let result = execute(paths, &bots, request).await;
        for loaded in bots.all() {
            loaded.close().await;
        }
        return result;
    }
    let name = match &request {
        Request::Status | Request::Load { .. } | Request::Unload { .. } => None,
        Request::Control { bot, .. }
        | Request::ScriptFile { bot, .. }
        | Request::OwnerPair { bot }
        | Request::OwnerAdd { bot, .. }
        | Request::OwnerApprove { bot, .. }
        | Request::OwnerAllowInstall { bot, .. }
        | Request::BotAddCode { bot }
        | Request::BotAddPolicy { bot, .. }
        | Request::Storage { bot, .. }
        | Request::Delete { bot } => Some(bot.clone()),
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
                } => Ok(pretty(
                    &account
                        .storage_prune(older_than_ms, target_bytes, scope, kind)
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
        } => (
            bot,
            StorageAction::Prune {
                older_than_ms: parse_storage_age(&older_than)?,
                target_bytes,
                scope,
                kind,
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
                    ..
                }
            } if older_than == "90d"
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
