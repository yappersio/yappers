//! A test `ssh`: parses the one POSIX-quoted remote command the orchestrator
//! builds and runs it on this machine, so the protocol, restarts and log
//! collection cross a process boundary without a network.

use std::{
    io::{BufRead as _, Write as _},
    process::Command,
};

fn log(command: &str) {
    let Some(directory) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
    else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("fake-ssh.log"))
    {
        let _ = writeln!(file, "{command}");
    }
}

fn split(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut started = false;
    for character in command.chars() {
        if escaped {
            word.push(character);
            escaped = false;
            started = true;
            continue;
        }
        match character {
            '\\' if !quoted => {
                escaped = true;
                started = true;
            }
            '\'' => {
                quoted = !quoted;
                started = true;
            }
            character if character.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            character => {
                word.push(character);
                started = true;
            }
        }
    }
    if escaped {
        word.push('\\');
    }
    if started {
        words.push(word);
    }
    words
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut command = String::new();
    for arg in args.by_ref() {
        command = arg;
    }
    log(&command);
    let mut words = split(&command);
    if words.is_empty() {
        eprintln!("fake-ssh: no remote command");
        std::process::exit(2);
    }
    let mut env = Vec::new();
    if words.first().map(String::as_str) == Some("env") {
        words.remove(0);
        while let Some(word) = words.first() {
            let Some((key, value)) = word.split_once('=') else {
                break;
            };
            env.push((key.to_owned(), value.to_owned()));
            words.remove(0);
        }
    }
    if words.is_empty() {
        eprintln!("fake-ssh: env names no command");
        std::process::exit(2);
    }
    let program = words.remove(0);
    if program == "kill" || program == "pkill" || program == "sh" {
        std::process::exit(0);
    }
    if program.ends_with("fake-bot") {
        let ready = format!(
            "{{\"event\":\"ready\",\"pid\":{},\"info\":{{\"apiVersion\":1,\"buildCommit\":\"test\"}}}}\n",
            std::process::id()
        );
        print!("{ready}");
        let _ = std::io::stdout().flush();
        // A bot clock 90 s ahead of this machine, for the offset test.
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as u64)
        };
        let stdin = std::io::stdin();
        for line in stdin.lock().lines().map_while(Result::ok) {
            if line.contains("\"cmd\":\"quit\"") {
                break;
            }
            if line.contains("\"cmd\":\"ping\"") {
                let id = line
                    .split("\"id\":")
                    .nth(1)
                    .and_then(|rest| rest.split([',', '}']).next())
                    .unwrap_or("0");
                let started = now() + 90_000;
                let response = format!(
                    "{{\"id\":{id},\"ok\":true,\"result\":{{}},\"started_ms\":{started},\"finished_ms\":{}}}\n",
                    started + 5
                );
                print!("{response}");
                let _ = std::io::stdout().flush();
            }
        }
        std::process::exit(0);
    }
    let mut child = Command::new(&program);
    child.args(&words);
    for (key, value) in env {
        child.env(key, value);
    }
    match child.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => {
            eprintln!("fake-ssh: {program}: {error}");
            std::process::exit(127);
        }
    }
}
