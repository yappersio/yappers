//! One swarm across several machines: the hosts file, deterministic device
//! placement, the ssh command line, remote paths and signals, the build-commit
//! preflight, clock offsets and the end-of-run collection.
//!
//! A host is `local` (a process on this machine, the default) or `ssh` (the
//! bot runs on another machine; its stdin/stdout carry the same protocol
//! through the system `ssh`). Placement assigns every device to a host by
//! weight from the seed, with explicit `host_pins` in the scenario config.
//! Everything here is deliberately a thin command builder: the launch code
//! in `procs` runs it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::{Command, Stdio},
};

use serde::{Deserialize, Serialize};

use crate::{config::Config, prng::Rng};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HostKind {
    #[default]
    Local,
    Ssh,
}

/// One entry of `--hosts`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostConfig {
    pub name: String,
    #[serde(default)]
    pub kind: HostKind,
    /// `user@host` for an `ssh` host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
    /// The bot binary: a local path, or the remote path on an `ssh` host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    /// Where this host keeps a device's run files (`<data_root>/<device>/`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_root: Option<String>,
    /// Extra environment for the bot; overrides the run's own value.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_weight")]
    pub weight: u32,
    /// Shell words inserted before the bot command on the remote host (for
    /// example `caffeinate -s`). They must leave stdin/stdout attached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_prefix: Option<String>,
    /// The ssh program (default `ssh`); a test wrapper may point this at a
    /// fake executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_program: Option<String>,
    /// The ssh program runs a process on this machine (a test wrapper or a
    /// same-machine container): loopback services stay reachable, so the
    /// cross-machine network rules do not apply.
    #[serde(default)]
    pub loopback: bool,
}

fn default_weight() -> u32 {
    1
}

impl HostConfig {
    #[must_use]
    pub fn is_ssh(&self) -> bool {
        self.kind == HostKind::Ssh
    }

    /// A real other machine (not a loopback test wrapper).
    #[must_use]
    pub fn is_remote(&self) -> bool {
        self.is_ssh() && !self.loopback
    }

    fn ssh_target(&self) -> Result<&str, String> {
        self.ssh
            .as_deref()
            .filter(|target| !target.trim().is_empty())
            .ok_or_else(|| format!("host `{}` is ssh but names no `ssh` target", self.name))
    }

    fn data_root(&self) -> Result<&str, String> {
        self.data_root
            .as_deref()
            .filter(|root| !root.trim().is_empty())
            .ok_or_else(|| format!("host `{}` is ssh but names no `data_root`", self.name))
    }
}

/// Every host placement a run may use.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Hosts {
    hosts: Vec<HostConfig>,
    /// Device -> host name; empty for the implicit local host.
    assignments: BTreeMap<String, String>,
    /// `--hosts` was given (the report names the hosts).
    configured: bool,
    /// This run's id; a host with `data_root` keeps devices under
    /// `<data_root>/<run_id>/<device>` so two runs never share logs or stores.
    run_id: String,
}

impl Hosts {
    /// The one implicit host of a run without `--hosts`.
    #[must_use]
    pub fn local() -> Self {
        Self {
            hosts: vec![HostConfig {
                name: "local".to_owned(),
                kind: HostKind::Local,
                ssh: None,
                exe: None,
                data_root: None,
                env: BTreeMap::new(),
                weight: 1,
                launch_prefix: None,
                ssh_program: None,
                loopback: false,
            }],
            assignments: BTreeMap::new(),
            configured: false,
            run_id: String::new(),
        }
    }

    /// Reads a hosts file: a JSON array of [`HostConfig`].
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let hosts: Vec<HostConfig> = serde_json::from_str(&text)
            .map_err(|error| format!("{}: invalid hosts file: {error}", path.display()))?;
        Self::new(hosts, true)
    }

    /// [`Self::load`] from JSON text (tests).
    #[cfg(test)]
    pub fn from_json(text: &str) -> Result<Self, String> {
        let hosts: Vec<HostConfig> =
            serde_json::from_str(text).map_err(|error| format!("invalid hosts file: {error}"))?;
        Self::new(hosts, true)
    }

    fn new(hosts: Vec<HostConfig>, configured: bool) -> Result<Self, String> {
        if hosts.is_empty() {
            return Err("the hosts file lists no hosts".to_owned());
        }
        let mut names = BTreeSet::new();
        for host in &hosts {
            if host.name.trim().is_empty() {
                return Err("a host has an empty name".to_owned());
            }
            if !host
                .name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "_-".contains(character))
            {
                return Err(format!(
                    "host `{}` is not a safe name (use ASCII letters, digits, `_` and `-`)",
                    host.name
                ));
            }
            let key = host.name.to_ascii_lowercase();
            if !names.insert(key) {
                return Err(format!(
                    "host `{}` collides with another host (names are case-insensitive on disk)",
                    host.name
                ));
            }
            if host.weight == 0 {
                return Err(format!("host `{}` has weight 0", host.name));
            }
            if host.is_ssh() {
                host.ssh_target()?;
                host.data_root()?;
                if host.exe.as_deref().is_none_or(str::is_empty) {
                    return Err(format!("host `{}` is ssh but names no `exe`", host.name));
                }
            }
        }
        Ok(Self {
            hosts,
            assignments: BTreeMap::new(),
            configured,
            run_id: String::new(),
        })
    }

    /// Scopes host paths to this run (`<data_root>/<run_id>/<device>`).
    pub fn set_run_id(&mut self, run_id: &str) {
        self.run_id = run_id.to_owned();
    }

    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Whether `device` received a host in [`Self::place`].
    #[must_use]
    pub fn assigned(&self, device: &str) -> bool {
        self.assignments.contains_key(device)
    }

    #[must_use]
    pub fn configured(&self) -> bool {
        self.configured
    }

    #[cfg(test)]
    #[must_use]
    pub fn hosts(&self) -> &[HostConfig] {
        &self.hosts
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&HostConfig> {
        self.hosts.iter().find(|host| host.name == name)
    }

    /// The implicit local host when the device was not placed.
    #[must_use]
    pub fn host_for(&self, device: &str) -> &HostConfig {
        self.assignments
            .get(device)
            .and_then(|name| self.get(name))
            .unwrap_or_else(|| {
                self.get("local")
                    .unwrap_or_else(|| self.hosts.first().expect("Hosts::new refuses no hosts"))
            })
    }

    #[cfg(test)]
    #[must_use]
    pub fn assignments(&self) -> &BTreeMap<String, String> {
        &self.assignments
    }

    #[must_use]
    pub fn has_ssh(&self) -> bool {
        self.hosts.iter().any(HostConfig::is_ssh)
    }

    /// At least one host is a real other machine.
    #[must_use]
    pub fn remote(&self) -> bool {
        self.hosts.iter().any(HostConfig::is_remote)
    }

    /// The first host that runs bots on this machine.
    #[must_use]
    pub fn first_local(&self) -> Option<String> {
        self.hosts
            .iter()
            .find(|host| !host.is_ssh())
            .map(|host| host.name.clone())
    }

    /// The hosts' names in the hosts file's order.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.hosts.iter().map(|host| host.name.clone()).collect()
    }

    /// Places every device, pinned ones first, the rest by weight from
    /// `seed`. The per-host counts follow the weights by largest remainder;
    /// the seeded shuffle decides which device goes where.
    pub fn place(
        &mut self,
        devices: &[String],
        pins: &BTreeMap<String, String>,
        seed: u64,
    ) -> Result<(), String> {
        let known: BTreeSet<&str> = devices.iter().map(String::as_str).collect();
        for (device, host) in pins {
            if !known.contains(device.as_str()) {
                return Err(format!("host pin names unknown device `{device}`"));
            }
            if self.get(host).is_none() {
                return Err(format!(
                    "host pin for `{device}` names unknown host `{host}`"
                ));
            }
        }
        let pinned: BTreeSet<&str> = pins.keys().map(String::as_str).collect();
        let remaining = devices.len().saturating_sub(pinned.len());
        let total_weight: u64 = self.hosts.iter().map(|host| u64::from(host.weight)).sum();
        // Deterministic largest-remainder quotas over the unpinned devices.
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut remainders: Vec<(u64, &str)> = Vec::new();
        let mut used = 0;
        for host in &self.hosts {
            let numerator = (remaining as u64) * u64::from(host.weight);
            let base = usize::try_from(numerator / total_weight).unwrap_or(0);
            counts.insert(host.name.clone(), base);
            used += base;
            remainders.push((numerator % total_weight, host.name.as_str()));
        }
        remainders.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1)));
        for (_, name) in remainders.into_iter().take(remaining.saturating_sub(used)) {
            *counts.entry(name.to_owned()).or_default() += 1;
        }
        let mut bag: Vec<String> = counts
            .into_iter()
            .flat_map(|(name, count)| std::iter::repeat_n(name, count))
            .collect();
        let mut rng = Rng::stream(seed, "hosts");
        rng.shuffle(&mut bag);
        let mut bag = bag.into_iter();
        let mut assignments = BTreeMap::new();
        for device in devices {
            let host = match pins.get(device) {
                Some(host) => host.clone(),
                None => bag
                    .next()
                    .ok_or_else(|| "host placement ran out of slots".to_owned())?,
            };
            assignments.insert(device.clone(), host);
        }
        self.assignments = assignments;
        Ok(())
    }

    /// Refuses network mixes that cannot span machines.
    pub fn check_network(&self, config: &Config) -> Result<(), String> {
        if !self.remote() {
            return Ok(());
        }
        if config.network.mode != "public" {
            return Err(format!(
                "multi-host runs need `--network public`; `{}` cannot span machines",
                config.network.mode
            ));
        }
        if config.network.pkarr != "public" {
            return Err(
                "multi-host runs need `--pkarr public`: the run's own pkarr relay is on loopback"
                    .to_owned(),
            );
        }
        match config.network.mailbox.as_str() {
            "local" => Err(
                "multi-host runs cannot use `--mailbox local` (the in-process mailbox binds loopback); \
                 start a mailbox reachable on the LAN and pass `--mailbox file:<catalog>`"
                    .to_owned(),
            ),
            mailbox if mailbox.starts_with("file:") => {
                if mailbox.trim_start_matches("file:").is_empty() {
                    return Err("`--mailbox file:` names no catalog path".to_owned());
                }
                Ok(())
            }
            "production" => Ok(()),
            other => Err(format!(
                "unknown network.mailbox `{other}` (`production`, `local` or `file:<path>`)"
            )),
        }
    }

    /// The report skeleton, before clock offsets and collection results.
    #[must_use]
    pub fn report(&self) -> HostsReport {
        let mut by_host: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (device, host) in &self.assignments {
            by_host
                .entry(host.as_str())
                .or_default()
                .push(device.clone());
        }
        let hosts = self
            .hosts
            .iter()
            .map(|host| {
                let mut devices = by_host.remove(host.name.as_str()).unwrap_or_default();
                devices.sort();
                HostReport {
                    name: host.name.clone(),
                    kind: if host.is_ssh() { "ssh" } else { "local" }.to_owned(),
                    weight: host.weight,
                    remote: host.is_remote(),
                    devices,
                    ..HostReport::default()
                }
            })
            .collect();
        HostsReport {
            multi_host: self.configured && self.has_ssh(),
            expected_commit: None,
            hosts,
        }
    }

    /// Gathers each remote device's log and work directory into
    /// `<run_dir>/hosts/<host>/<device>/` with one `ssh ... tar` per host.
    pub fn collect(&self, run_dir: &Path, report: &mut HostsReport) {
        for entry in &mut report.hosts {
            let Some(host) = self.get(&entry.name) else {
                continue;
            };
            if !host.is_ssh() || entry.devices.is_empty() {
                continue;
            }
            let Ok(root) = host.data_root() else {
                entry.collection_error = Some("host names no data_root".to_owned());
                continue;
            };
            let root = expand_home(root);
            let scope = if self.run_id.is_empty() {
                root
            } else {
                format!("{}/{}", root.trim_end_matches('/'), self.run_id)
            };
            let hosts_root = run_dir.join("hosts");
            let destination = hosts_root.join(&host.name);
            if !destination.starts_with(&hosts_root) {
                entry.collection_error = Some(format!(
                    "host `{}` would extract outside {}",
                    host.name,
                    hosts_root.display()
                ));
                continue;
            }
            if let Err(error) = std::fs::create_dir_all(&destination) {
                entry.collection_error = Some(format!("{}: {error}", destination.display()));
                continue;
            }
            let mut tokens = vec![
                "tar".to_owned(),
                "-C".to_owned(),
                scope,
                "-cf".to_owned(),
                "-".to_owned(),
            ];
            for device in &entry.devices {
                tokens.push(format!("{device}/bot.log"));
                tokens.push(format!("{device}/work"));
            }
            let line = match ssh_command(host, &tokens) {
                Ok(line) => line,
                Err(error) => {
                    entry.collection_error = Some(error);
                    continue;
                }
            };
            let mut ssh = match Command::new(&line.program)
                .args(&line.args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(child) => child,
                Err(error) => {
                    entry.collection_error = Some(format!("{}: {error}", line.program));
                    continue;
                }
            };
            let ssh_stderr = drain_stderr(ssh.stderr.take());
            let stdout = ssh.stdout.take();
            let mut tar = match Command::new("tar")
                .arg("-xf")
                .arg("-")
                .arg("-C")
                .arg(&destination)
                .stdin(stdout.map_or(Stdio::null(), Stdio::from))
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(child) => child,
                Err(error) => {
                    let _ = ssh.kill();
                    entry.collection_error = Some(format!("tar: {error}"));
                    continue;
                }
            };
            let tar_stderr = drain_stderr(tar.stderr.take());
            let extracted = wait_child_limited(&mut tar, "tar");
            let ssh_status = wait_child_limited(&mut ssh, "ssh");
            let tar_stderr = tar_stderr.join().unwrap_or_default();
            let ssh_stderr = ssh_stderr.join().unwrap_or_default();
            let mut problems = Vec::new();
            match extracted {
                Ok(status) if status.success() => {}
                Ok(status) => problems.push(format!(
                    "tar exited {status}: {}",
                    tar_stderr.trim().chars().take(200).collect::<String>()
                )),
                Err(error) => problems.push(error),
            }
            match ssh_status {
                Ok(status) if status.success() => {}
                Ok(status) => problems.push(format!(
                    "ssh exited {status}: {}",
                    ssh_stderr.trim().chars().take(200).collect::<String>()
                )),
                Err(error) => problems.push(error),
            }
            if !problems.is_empty() {
                entry.collection_error = Some(problems.join("; "));
            }
        }
    }
}

fn drain_stderr(stderr: Option<std::process::ChildStderr>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        use std::io::Read as _;
        let Some(mut stderr) = stderr else {
            return String::new();
        };
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    })
}

fn wait_child_limited(
    child: &mut std::process::Child,
    what: &str,
) -> Result<std::process::ExitStatus, String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{what} timed out after 60 s"));
            }
            Err(error) => return Err(format!("{what}: {error}")),
        }
    }
}

/// A host's paths for one device. Remote paths are POSIX strings because the
/// bot sees a POSIX shell; local ones are native.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevicePaths {
    pub data_dir: String,
    pub work_dir: String,
    pub log: String,
}

impl DevicePaths {
    #[must_use]
    pub fn for_host(host: &HostConfig, device: &str, local_root: &Path, run_id: &str) -> Self {
        if let Some(root) = host.data_root.as_deref().filter(|root| !root.is_empty()) {
            let root = expand_home(root);
            let root = if run_id.is_empty() {
                root
            } else {
                format!("{}/{run_id}", root.trim_end_matches('/'))
            };
            return Self {
                data_dir: join_remote(&root, device, "data"),
                work_dir: join_remote(&root, device, "work"),
                log: join_remote(&root, device, "bot.log"),
            };
        }
        Self {
            data_dir: local_root.join("data").display().to_string(),
            work_dir: local_root.join("work").display().to_string(),
            log: local_root.join("bot.log").display().to_string(),
        }
    }
}

fn join_remote(root: &str, device: &str, leaf: &str) -> String {
    format!("{}/{}/{leaf}", root.trim_end_matches('/'), device)
}

/// Expands a leading `~/` to `$HOME/`, which [`ssh_command`] leaves
/// unquoted so the remote shell expands it.
#[must_use]
pub fn expand_home(path: &str) -> String {
    if path == "~" {
        "$HOME".to_owned()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("$HOME/{rest}")
    } else {
        path.to_owned()
    }
}

/// A command line to run: program and arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    pub program: String,
    pub args: Vec<String>,
}

/// The `ssh` options every remote launch and signal uses.
const SSH_OPTIONS: [&str; 9] = [
    "-T",
    "-o",
    "BatchMode=yes",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
    "-o",
    "ConnectTimeout=10",
];

/// Quotes one word for a POSIX remote shell.
#[must_use]
pub fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_./:=@%+-".contains(character))
    {
        return word.to_owned();
    }
    let mut quoted = String::with_capacity(word.len() + 2);
    quoted.push('\'');
    for character in word.chars() {
        if character == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(character);
        }
    }
    quoted.push('\'');
    quoted
}

/// Quotes one remote word, keeping a leading `$HOME` expandable.
fn remote_word(word: &str) -> String {
    let word = expand_home(word);
    if word == "$HOME" {
        return "\"$HOME\"".to_owned();
    }
    if let Some(rest) = word.strip_prefix("$HOME/") {
        return format!("\"$HOME\"/{}", shell_quote(rest));
    }
    shell_quote(&word)
}

/// The system `ssh` invocation for `remote` (one shell command string).
pub fn ssh_command(host: &HostConfig, remote: &[String]) -> Result<CommandLine, String> {
    let target = host.ssh_target()?;
    let program = host.ssh_program.clone().unwrap_or_else(|| "ssh".to_owned());
    let mut args: Vec<String> = SSH_OPTIONS
        .iter()
        .map(|option| (*option).to_owned())
        .collect();
    args.push(target.to_owned());
    let remote = remote
        .iter()
        .map(|token| remote_word(token))
        .collect::<Vec<_>>()
        .join(" ");
    args.push(remote);
    Ok(CommandLine { program, args })
}

/// The ssh invocation that runs a bot (the launch prefix words are inserted
/// verbatim into the remote command).
pub fn ssh_bot_command(
    host: &HostConfig,
    exe: &str,
    args: &[String],
    env: &[(String, String)],
) -> Result<CommandLine, String> {
    let target = host.ssh_target()?;
    let program = host.ssh_program.clone().unwrap_or_else(|| "ssh".to_owned());
    let mut ssh_args: Vec<String> = SSH_OPTIONS
        .iter()
        .map(|option| (*option).to_owned())
        .collect();
    ssh_args.push(target.to_owned());
    let prefix = host
        .launch_prefix
        .as_deref()
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty());
    let mut remote = String::new();
    if let Some(prefix) = prefix {
        remote.push_str(prefix);
        remote.push(' ');
    }
    remote.push_str("env");
    for (key, value) in env {
        remote.push(' ');
        remote.push_str(key);
        remote.push('=');
        remote.push_str(&shell_quote(value));
    }
    remote.push(' ');
    remote.push_str(&remote_word(exe));
    for arg in args {
        remote.push(' ');
        remote.push_str(&remote_word(arg));
    }
    ssh_args.push(remote);
    Ok(CommandLine {
        program,
        args: ssh_args,
    })
}

/// The build-commit verdict for one host.
pub fn commit_verdict(host: &str, expected: &str, reported: Option<&str>) -> Result<(), String> {
    match reported.map(str::trim).filter(|commit| !commit.is_empty()) {
        Some(commit) if commit.eq_ignore_ascii_case(expected.trim()) => Ok(()),
        Some(commit) => Err(format!(
            "host `{host}` runs a bot built from {commit}, but this run expects {expected}; \
             rebuild every host's bot from the same commit"
        )),
        None => Err(format!(
            "host `{host}`'s bot reports no build commit; rebuild it with \
             HUB_SWARM_BUILD_COMMIT={expected}"
        )),
    }
}

/// Clock offset of a bot's clock against this machine's, and the round trip,
/// from one request's bot-side timestamps and this side's before/after.
#[must_use]
pub fn clock_offset(
    sent_local: u64,
    started_bot: u64,
    finished_bot: u64,
    received_local: u64,
) -> (i64, u64) {
    let start = i128::from(started_bot) - i128::from(sent_local);
    let end = i128::from(finished_bot) - i128::from(received_local);
    let offset = i64::try_from((start + end) / 2).unwrap_or(0);
    let round_trip = received_local
        .saturating_sub(sent_local)
        .saturating_sub(finished_bot.saturating_sub(started_bot));
    (offset, round_trip)
}

/// Converts a bot timestamp to this machine's clock (`bot - offset`).
#[must_use]
pub fn to_local_ms(ms: u64, offset: i64) -> u64 {
    let local = i128::from(ms) - i128::from(offset);
    u64::try_from(local.max(0)).unwrap_or(u64::MAX)
}

/// Best-effort synchronous remote signal for `Drop`: bounded wait, then the
/// local ssh client is killed.
pub fn blocking_remote_signal(host: &HostConfig, signal: &str, pid: u32) {
    blocking_remote_tokens(
        host,
        &["kill".to_owned(), signal.to_owned(), pid.to_string()],
    );
}

/// [`blocking_remote_signal`] for a remote process with no known pid: kill
/// whatever command line names this device.
pub fn blocking_remote_pkill(host: &HostConfig, device: &str) {
    blocking_remote_tokens(
        host,
        &[
            "pkill".to_owned(),
            "-9".to_owned(),
            "-f".to_owned(),
            format!("name {device}"),
        ],
    );
}

fn blocking_remote_tokens(host: &HostConfig, tokens: &[String]) {
    let Ok(line) = ssh_command(host, tokens) else {
        return;
    };
    let Ok(mut child) = Command::new(&line.program)
        .args(&line.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// One host's place in the report.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostReport {
    pub name: String,
    pub kind: String,
    pub weight: u32,
    pub remote: bool,
    pub devices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_offset_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_trip_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_error: Option<String>,
}

impl HostReport {
    pub fn set_clock(&mut self, offset_ms: i64, round_trip_ms: u64) {
        self.clock_offset_ms = Some(offset_ms);
        self.round_trip_ms = Some(round_trip_ms);
    }

    pub fn set_commit(&mut self, commit: Option<String>) {
        self.build_commit = commit;
    }

    pub fn device_list(&self) -> String {
        if self.devices.is_empty() {
            "-".to_owned()
        } else {
            self.devices.join(", ")
        }
    }

    pub fn offset_text(&self) -> String {
        self.clock_offset_ms.map_or_else(
            || "-".to_owned(),
            |offset| {
                if offset == 0 {
                    "0 ms".to_owned()
                } else {
                    format!("{offset:+} ms")
                }
            },
        )
    }
}

/// The report's host section.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsReport {
    pub multi_host: bool,
    pub expected_commit: Option<String>,
    pub hosts: Vec<HostReport>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(json: &str) -> Hosts {
        Hosts::from_json(json).unwrap()
    }

    #[test]
    fn a_hosts_file_parses_local_and_ssh_entries_with_env_and_weight() {
        let hosts = hosts(
            r#"[
              {"name":"windows","kind":"local","weight":2},
              {"name":"linux","kind":"ssh","ssh":"user@192.168.1.10",
               "exe":"/srv/yappers-bot","data_root":"/srv/runs/",
               "env":{"DBUS_SESSION_BUS_ADDRESS":"unix:path=/run/user/1000/bus",
                      "XDG_RUNTIME_DIR":"/run/user/1000"},"weight":1}
            ]"#,
        );
        assert_eq!(hosts.hosts().len(), 2);
        let linux = hosts.get("linux").unwrap();
        assert!(linux.is_ssh());
        assert_eq!(linux.ssh.as_deref(), Some("user@192.168.1.10"));
        assert_eq!(linux.weight, 1);
        assert_eq!(
            linux.env.get("XDG_RUNTIME_DIR").map(String::as_str),
            Some("/run/user/1000")
        );
        assert_eq!(hosts.get("windows").unwrap().weight, 2);
        assert!(hosts.remote());
        assert!(hosts.has_ssh());
    }

    #[test]
    fn a_bad_hosts_file_is_refused_with_the_reason() {
        let duplicate =
            Hosts::from_json(r#"[{"name":"a"},{"name":"a"}]"#).expect_err("duplicate names");
        assert!(duplicate.contains("collides"), "{duplicate}");
        let no_ssh = Hosts::from_json(r#"[{"name":"a","kind":"ssh","data_root":"/x","exe":"/b"}]"#)
            .expect_err("missing target");
        assert!(no_ssh.contains("no `ssh` target"), "{no_ssh}");
        let no_root = Hosts::from_json(r#"[{"name":"a","kind":"ssh","ssh":"u@h","exe":"/b"}]"#)
            .expect_err("missing root");
        assert!(no_root.contains("data_root"), "{no_root}");
        let zero = Hosts::from_json(r#"[{"name":"a","weight":0}]"#).expect_err("weight 0");
        assert!(zero.contains("weight 0"), "{zero}");
        assert!(Hosts::from_json(r#"[{"name":"a","nope":1}]"#).is_err());
        assert!(Hosts::from_json("[]").is_err());
    }

    #[test]
    fn placement_is_deterministic_and_follows_the_weights() {
        let mut hosts =
            hosts(r#"[{"name":"a","weight":3},{"name":"b","weight":1},{"name":"c","weight":1}]"#);
        let devices: Vec<String> = (0..10).map(|index| format!("d{index}")).collect();
        hosts.place(&devices, &BTreeMap::new(), 7).unwrap();
        let count = |name: &str| {
            hosts
                .assignments()
                .values()
                .filter(|host| host.as_str() == name)
                .count()
        };
        assert_eq!(count("a"), 6);
        assert_eq!(count("b"), 2);
        assert_eq!(count("c"), 2);
        let first = hosts.assignments().clone();
        hosts.place(&devices, &BTreeMap::new(), 7).unwrap();
        assert_eq!(hosts.assignments(), &first);
        hosts.place(&devices, &BTreeMap::new(), 8).unwrap();
        assert_ne!(hosts.assignments(), &first);
    }

    #[test]
    fn pins_are_kept_and_the_rest_follow_the_weights() {
        let mut hosts = hosts(r#"[{"name":"a","weight":1},{"name":"b","weight":1}]"#);
        let devices: Vec<String> = (0..4).map(|index| format!("d{index}")).collect();
        let pins = BTreeMap::from([("d0".to_owned(), "b".to_owned())]);
        hosts.place(&devices, &pins, 3).unwrap();
        assert_eq!(hosts.assignments()["d0"], "b");
        let count = |name: &str| {
            hosts
                .assignments()
                .values()
                .filter(|host| host.as_str() == name)
                .count()
        };
        // Three unpinned devices split 2/1 by remainder; d0 adds one to b.
        assert_eq!(count("a") + count("b"), 4);
        assert!(count("a") >= 2);
    }

    #[test]
    fn a_pin_to_an_unknown_device_or_host_is_refused() {
        let mut hosts = hosts(r#"[{"name":"a"}]"#);
        let devices = vec!["d0".to_owned()];
        let bad_device = BTreeMap::from([("nope".to_owned(), "a".to_owned())]);
        assert!(hosts.place(&devices, &bad_device, 1).is_err());
        let bad_host = BTreeMap::from([("d0".to_owned(), "nope".to_owned())]);
        assert!(hosts.place(&devices, &bad_host, 1).is_err());
    }

    #[test]
    fn collection_refuses_unsafe_or_colliding_host_names() {
        for name in ["../bots", "C:\\bots", "/tmp/bots", "my host", "mac."] {
            let text = format!(r#"[{{"name":"{name}"}}]"#);
            assert!(Hosts::from_json(&text).is_err(), "{name} must be refused");
        }
        let collision = Hosts::from_json(r#"[{"name":"Mac"},{"name":"mac"}]"#)
            .expect_err("case-insensitive collision");
        assert!(collision.contains("collides"), "{collision}");
    }

    #[test]
    fn remote_root_is_run_scoped() {
        let host = HostConfig {
            name: "linux".to_owned(),
            kind: HostKind::Ssh,
            ssh: Some("user@192.168.1.10".to_owned()),
            exe: Some("/srv/yappers-bot".to_owned()),
            data_root: Some("/srv/runs".to_owned()),
            env: BTreeMap::new(),
            weight: 1,
            launch_prefix: None,
            ssh_program: None,
            loopback: false,
        };
        let first = DevicePaths::for_host(&host, "a00-d1", Path::new("C:/run"), "run-1");
        let second = DevicePaths::for_host(&host, "a00-d1", Path::new("C:/run"), "run-2");
        assert_eq!(first.data_dir, "/srv/runs/run-1/a00-d1/data");
        assert_eq!(second.data_dir, "/srv/runs/run-2/a00-d1/data");
        assert_ne!(first.log, second.log);
    }

    #[test]
    fn a_home_relative_remote_path_stays_expandable() {
        let host = HostConfig {
            name: "linux".to_owned(),
            kind: HostKind::Ssh,
            ssh: Some("user@192.168.1.10".to_owned()),
            exe: Some("~/yappers/yappers-bot".to_owned()),
            data_root: Some("~/runs".to_owned()),
            env: BTreeMap::new(),
            weight: 1,
            launch_prefix: None,
            ssh_program: None,
            loopback: false,
        };
        let paths = DevicePaths::for_host(&host, "a00-d1", Path::new("C:/run"), "run-1");
        assert_eq!(paths.data_dir, "$HOME/runs/run-1/a00-d1/data");
        let line = ssh_bot_command(
            &host,
            "~/yappers/yappers-bot",
            &["--data-dir".to_owned(), paths.data_dir],
            &[],
        )
        .unwrap();
        let remote = line.args.last().unwrap();
        assert!(remote.contains("\"$HOME\"/yappers/yappers-bot"), "{remote}");
        assert!(
            remote.contains("\"$HOME\"/runs/run-1/a00-d1/data"),
            "{remote}"
        );
    }

    #[test]
    fn a_data_dir_is_rewritten_under_the_hosts_root() {
        let host = HostConfig {
            name: "linux".to_owned(),
            kind: HostKind::Ssh,
            ssh: Some("user@192.168.1.10".to_owned()),
            exe: Some("/srv/yappers-bot".to_owned()),
            data_root: Some("/srv/runs/".to_owned()),
            env: BTreeMap::new(),
            weight: 1,
            launch_prefix: None,
            ssh_program: None,
            loopback: false,
        };
        let paths = DevicePaths::for_host(&host, "a00-d1", Path::new("C:/run"), "run-1");
        assert_eq!(paths.data_dir, "/srv/runs/run-1/a00-d1/data");
        assert_eq!(paths.work_dir, "/srv/runs/run-1/a00-d1/work");
        assert_eq!(paths.log, "/srv/runs/run-1/a00-d1/bot.log");
        let local = HostConfig {
            kind: HostKind::Local,
            data_root: None,
            ..host
        };
        let paths = DevicePaths::for_host(&local, "a00-d1", Path::new("C:/run"), "run-1");
        assert!(paths.data_dir.ends_with("run\\data") || paths.data_dir.ends_with("run/data"));
        assert!(paths.log.ends_with("run\\bot.log") || paths.log.ends_with("run/bot.log"));
    }

    #[test]
    fn the_ssh_line_quotes_the_remote_command_for_a_posix_shell() {
        let host = HostConfig {
            name: "linux".to_owned(),
            kind: HostKind::Ssh,
            ssh: Some("user@192.168.1.10".to_owned()),
            exe: Some("/srv/my bots/yappers-bot".to_owned()),
            data_root: Some("/srv/runs".to_owned()),
            env: BTreeMap::new(),
            weight: 1,
            launch_prefix: Some("caffeinate -s".to_owned()),
            ssh_program: None,
            loopback: false,
        };
        let args = vec![
            "--name".to_owned(),
            "a00-d1".to_owned(),
            "--data-dir".to_owned(),
            "/srv/runs/a00-d1/data".to_owned(),
            "--log-filter".to_owned(),
            "warn,hub_app=info".to_owned(),
        ];
        let env = vec![(
            "HUB_MAILBOX_CATALOG".to_owned(),
            "/srv/it's here.json".to_owned(),
        )];
        let line = ssh_bot_command(&host, "/srv/my bots/yappers-bot", &args, &env).unwrap();
        assert_eq!(line.program, "ssh");
        assert_eq!(
            &line.args[0..5],
            ["-T", "-o", "BatchMode=yes", "-o", "ServerAliveInterval=15"]
        );
        assert!(line.args.contains(&"user@192.168.1.10".to_owned()));
        let remote = line.args.last().unwrap();
        assert!(remote.starts_with("caffeinate -s env "), "{remote}");
        assert!(
            remote.contains("HUB_MAILBOX_CATALOG='/srv/it'\\''s here.json'"),
            "{remote}"
        );
        assert!(remote.contains("'/srv/my bots/yappers-bot'"), "{remote}");
        assert!(remote.contains("'warn,hub_app=info'"), "{remote}");
        assert!(line.args.contains(&"ConnectTimeout=10".to_owned()));
    }

    #[test]
    fn a_build_commit_mismatch_is_refused_with_the_host_and_expected_commit() {
        assert_eq!(commit_verdict("linux", "abc123", Some("abc123")), Ok(()));
        assert_eq!(commit_verdict("linux", "ABC123", Some("abc123")), Ok(()));
        let mismatch = commit_verdict("linux", "abc123", Some("def456")).unwrap_err();
        assert!(mismatch.contains("linux"), "{mismatch}");
        assert!(mismatch.contains("def456"), "{mismatch}");
        assert!(mismatch.contains("abc123"), "{mismatch}");
        let missing = commit_verdict("mac", "abc123", None).unwrap_err();
        assert!(missing.contains("no build commit"), "{missing}");
        assert!(
            missing.contains("HUB_SWARM_BUILD_COMMIT=abc123"),
            "{missing}"
        );
    }

    #[test]
    fn a_clock_offset_removes_the_round_trip() {
        // Bot clock is 2 s ahead; the request took 100 ms both ways.
        let (offset, rtt) = clock_offset(10_000, 12_050, 12_150, 10_200);
        assert_eq!(offset, 2_000);
        assert_eq!(rtt, 100);
        let (offset, _) = clock_offset(1_000, 1_000, 1_000, 1_000);
        assert_eq!(offset, 0);
        assert_eq!(to_local_ms(2_000, 2_000), 0);
        assert_eq!(to_local_ms(1_000, -90_000), 91_000);
        assert_eq!(to_local_ms(100, 90_000), 0);
    }

    #[test]
    fn only_a_public_mailbox_catalog_network_can_span_machines() {
        let hosts =
            hosts(r#"[{"name":"linux","kind":"ssh","ssh":"u@h","exe":"/b","data_root":"/r"}]"#);
        let public = Config {
            network: crate::config::NetworkConfig {
                mode: "public".to_owned(),
                mailbox: "file:/tmp/catalog.json".to_owned(),
                pkarr: "public".to_owned(),
                ..Config::default().network
            },
            ..Config::default()
        };
        assert_eq!(hosts.check_network(&public), Ok(()));
        let loopback = Config {
            network: crate::config::NetworkConfig {
                mode: "local_only".to_owned(),
                ..public.network.clone()
            },
            ..public.clone()
        };
        assert!(hosts.check_network(&loopback).is_err());
        let local_mailbox = Config {
            network: crate::config::NetworkConfig {
                mailbox: "local".to_owned(),
                ..public.network.clone()
            },
            ..public.clone()
        };
        let message = hosts.check_network(&local_mailbox).unwrap_err();
        assert!(message.contains("loopback"), "{message}");
        let local_pkarr = Config {
            network: crate::config::NetworkConfig {
                pkarr: "local".to_owned(),
                ..public.network.clone()
            },
            ..public
        };
        assert!(hosts.check_network(&local_pkarr).is_err());
        // A loopback ssh wrapper stays one machine.
        let fake = Hosts::from_json(
            r#"[{"name":"h","kind":"ssh","ssh":"u@h","exe":"/b","data_root":"/r","loopback":true}]"#,
        )
        .unwrap();
        assert!(!fake.remote());
        assert_eq!(fake.check_network(&loopback), Ok(()));
    }
}

/// The devices across machines suite's host for a coverage device `covRR-aA-dN` (or a spare
/// `-rN`): its account number plus its device position (`dN` is N-1, `rN` is N), around the
/// `hosts` in order. So an account's devices sit on different machines, consecutive accounts
/// start on different ones, and a spare restorer is never on its original's machine. Rank 47's
/// second account shares its host account's machine (its store is opened there). `None` for
/// any other id.
#[must_use]
pub fn spread_pin(device: &str, hosts: &[String]) -> Option<String> {
    if hosts.is_empty() {
        return None;
    }
    let rest = device.strip_prefix("cov")?;
    let (rank, rest) = rest.split_once("-a")?;
    let rank: u8 = rank.parse().ok()?;
    let (account, slot) = rest.split_once('-')?;
    let mut account: usize = account.parse().ok()?;
    let position = if let Some(number) = slot.strip_prefix('d') {
        number.parse::<usize>().ok()?.checked_sub(1)?
    } else {
        slot.strip_prefix('r')?.parse::<usize>().ok()?
    };
    if rank == 47 && account == 2 {
        account = 1;
    }
    Some(hosts[(account + position) % hosts.len()].clone())
}

#[cfg(test)]
mod spread_tests {
    use super::spread_pin;

    #[test]
    fn an_accounts_devices_and_its_restorers_spread_over_the_hosts() {
        let hosts = ["pc", "linux", "mac"].map(str::to_owned).to_vec();
        let pin = |device: &str| spread_pin(device, &hosts).unwrap();
        assert_eq!(pin("cov45-a0-d1"), "pc");
        assert_eq!(pin("cov45-a0-d2"), "linux");
        assert_eq!(pin("cov45-a1-d1"), "linux");
        assert_eq!(pin("cov93-a0-r1"), "linux");
        assert_eq!(pin("cov93-a0-r2"), "mac");
        assert_eq!(pin("cov47-a2-d1"), pin("cov47-a1-d1"));
        assert!(spread_pin("a00-d1", &hosts).is_none());
    }
}
