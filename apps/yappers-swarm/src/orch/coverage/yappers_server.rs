//! `--coverage yappers-server` (rank 66): the real `yappers-server` binary, as an operator runs
//! it, joins a Space, answers a slash command through a bot script, and mirrors the Space for a
//! member who was offline while the owner wrote.
//!
//! The server is its own account in its own process, beside the swarm executable
//! (`yappers-server[.exe]`), on the product network (`--network public`): its build has no
//! swarm hooks. The bot is a small Node.js script, so `node` must be on the PATH.
use super::{call, online, pair, poll, spaces::space_pair};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

/// Registers `/ping` and answers `/ping <x>` with the marker of nonce `x`.
const BOT: &str = r#"const lines = require('readline').createInterface({ input: process.stdin });
const say = (value) => process.stdout.write(JSON.stringify(value) + '\n');
let next = 0;
lines.on('line', (line) => {
  let m;
  try { m = JSON.parse(line); } catch { return; }
  if (m.type === 'hello') {
    say({ v: 1, type: 'register_commands', id: 'register', commands: [{ name: 'ping', description: 'Answers pong' }] });
  } else if (m.type === 'ping') {
    say({ v: 1, type: 'pong', t: m.t });
  } else if (m.type === 'event' && m.event === 'command' && m.name === 'ping') {
    next += 1;
    say({ v: 1, type: 'send_message', id: String(next), space: m.space, channel: m.channel,
      text: 'pong [n:' + m.args.trim() + ']', reply_to: m.message.id });
  }
});
"#;

struct Server {
    exe: PathBuf,
    config: PathBuf,
    data: PathBuf,
}

impl Server {
    async fn cli(&self, exec: &Exec, args: &[&str]) -> Result<String, String> {
        let mut command = self.command(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = exec.fleet.spawn_external(&mut command)?;
        let output = tokio::time::timeout(Duration::from_secs(180), child.wait_with_output())
            .await
            .map_err(|_| format!("yappers-server {args:?} timed out"))?
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "yappers-server {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        String::from_utf8(output.stdout).map_err(|e| e.to_string())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.exe);
        command
            .arg("--config-dir")
            .arg(&self.config)
            .arg("--data-dir")
            .arg(&self.data)
            .args(args)
            .env(
                "YAPPERS_SERVER_PASSPHRASE",
                "swarm coverage server passphrase",
            );
        command
    }

    async fn status(&self, exec: &Exec) -> Result<Value, String> {
        serde_json::from_str(&self.cli(exec, &["status"]).await?).map_err(|e| e.to_string())
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (owner, member, _, member_id) = pair(exec)?;
    let (space, channel) = space_pair(exec, &owner, &member, &member_id).await?;
    let root = exec
        .fleet
        .slot(&owner.devices[0])
        .ok_or("owner missing")?
        .data_dir
        .parent()
        .and_then(Path::parent)
        .ok_or("bots root missing")?
        .join("cov66-server");
    let server = Server {
        exe: std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name(format!("yappers-server{}", std::env::consts::EXE_SUFFIX)),
        config: root.join("config"),
        data: root.join("data"),
    };
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let script = root.join("ping-bot.cjs");
    std::fs::write(&script, BOT).map_err(|e| e.to_string())?;

    server
        .cli(exec, &["init", "--name", "Swarm server"])
        .await?;
    let link = call(
        exec,
        &owner.devices[0],
        "join_link",
        json!({"spaceId": space, "maxUses": 1}),
    )
    .await?;
    let link = link["linkText"]
        .as_str()
        .ok_or("join link missing")?
        .to_owned();
    server.cli(exec, &["join", &link]).await?;
    let account = server.status(exec).await?["account"]
        .as_str()
        .ok_or("server account missing")?
        .to_owned();
    // The server mirrors only with the role the Space gives it, as a person's device would.
    let role = call(
        exec,
        &owner.devices[0],
        "define_role",
        json!({"spaceId": space, "name": "Server", "permissions": ["mirror_space", "send_message", "view_channel"]}),
    )
    .await?;
    poll(
        exec,
        &owner.devices[0],
        "members",
        json!({"spaceId": space}),
        |v| {
            v["members"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|m| m["accountId"] == account.as_str()))
        },
    )
    .await?;
    call(
        exec,
        &owner.devices[0],
        "assign_role",
        json!({"spaceId": space, "roleId": role["roleId"], "accountId": account}),
    )
    .await?;
    let script_arg = script.display().to_string();
    server
        .cli(exec, &["bot", "add", "pinger", "--script", &script_arg])
        .await?;
    let space_id = space.as_str().ok_or("space id")?.to_owned();
    // The role reaches the server's store a little after it is granted.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while let Err(error) = server
        .cli(
            exec,
            &["mirror", "on", &space_id, "--files", "all", "--limit", "1G"],
        )
        .await
    {
        if tokio::time::Instant::now() >= deadline {
            return Err(error);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    let log = std::fs::File::create(root.join("daemon.log")).map_err(|e| e.to_string())?;
    let mut command = server.command(&["run"]);
    command.stdout(Stdio::null()).stderr(log);
    let mut daemon = exec.fleet.spawn_external(&mut command)?;
    let result = exercise(exec, &server, &space, &channel).await;
    let _ = daemon.kill().await;
    let _ = daemon.wait().await;
    result
}

async fn exercise(
    exec: &Exec,
    server: &Server,
    space: &Value,
    channel: &Value,
) -> Result<(), String> {
    let (owner, member, _, _) = pair(exec)?;
    // The slash command: a member asks, the server's bot answers in the channel.
    let answer = crate::nonce::item_nonce(exec.config.seed, "yappers-server-pong");
    call(
        exec,
        &member.devices[0],
        "send_space",
        json!({"spaceId": space, "channelId": channel, "text": format!("/ping {answer}")}),
    )
    .await?;
    poll(
        exec,
        &owner.devices[0],
        "space_find",
        json!({"spaceId": space, "channelId": channel, "nonce": answer}),
        |v| !v.is_null(),
    )
    .await?;

    // The mirror: the member is offline while the owner writes, then the owner goes offline.
    online(exec, &member, false).await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "yappers-server-history");
    let sent = call(
        exec,
        &owner.devices[0],
        "send_space_files",
        json!({"spaceId": space, "channelId": channel,
            "text": crate::nonce::item_marker(&nonce),
            "files": [{"name": "server.bin", "kind": "bin", "size": 4096, "seed": exec.config.seed}]}),
    )
    .await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let held = server.status(exec).await.ok().is_some_and(|status| {
            status["mirrors"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["spaceId"] == *space && row["heldBytes"].as_u64().is_some_and(|n| n >= 4096)
                })
            })
        });
        if held {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("the server mirror never held the owner's file".into());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    online(exec, &owner, false).await?;
    online(exec, &member, true).await?;
    poll(
        exec,
        &member.devices[0],
        "space_find",
        json!({"spaceId": space, "channelId": channel, "nonce": nonce}),
        |v| !v.is_null(),
    )
    .await?;
    let files = call(
        exec,
        &member.devices[0],
        "fetch_verify",
        json!({"items": [{"key": "yappers-server-file", "kind": "space", "spaceId": space,
            "channelId": channel, "nonce": nonce, "fileName": "server.bin",
            "sha256": sent["files"][0]["sha256"]}]}),
    )
    .await?;
    if files["results"][0]["ok"] != true {
        return Err(format!("the mirrored file did not arrive: {files}"));
    }
    online(exec, &owner, true).await?;
    exec.log
        .write(&json!({"event": "coverage_yappers_server", "spaceId": space, "nonce": nonce}));
    Ok(())
}
