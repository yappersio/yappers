//! A running server's private control line: `join`, `mirror`, `status` and the others reach the
//! daemon that holds the store, instead of opening it a second time.
//!
//! Loopback TCP on a random port; its port and a random token sit in `control.json` in the
//! config folder (0600), so only the server user can use it. One JSON request line, one JSON
//! reply line.
use crate::paths::Paths;
use hub_bot_host::files::private_write;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, SocketAddr};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

const MAX_REQUEST: u64 = 64 * 1024;
const MAX_REPLY: u64 = 8 * 1024 * 1024;

/// What the daemon is asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    /// Every bot's status.
    Status,
    /// A bot was created (`bot create`): open and start it.
    Load { bot: String },
    /// Stop and close a bot before its folder is deleted.
    Unload { bot: String },
    /// One control command for a bot.
    Control {
        bot: String,
        command: hub_bot_host::control::ControlCommand,
    },
    /// A script file the operator manages (never a remote owner's).
    ScriptFile { bot: String, path: String },
    /// `bot owner pair`: a one-time pairing code.
    OwnerPair { bot: String },
    /// `bot owner add`: the code an owner's app shows.
    OwnerAdd { bot: String, code: String },
}

#[derive(Serialize, Deserialize)]
struct Address {
    port: u16,
    token: String,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    token: String,
    request: Request,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    result: Result<String, String>,
}

fn random_token() -> Result<String, String> {
    let mut bytes = zeroize::Zeroizing::new([0_u8; 32]);
    hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut bytes[..])
        .map_err(|_| "no system randomness".to_owned())?;
    Ok(data_encoding::HEXLOWER.encode(&bytes[..]))
}

/// Sends `request` to a running daemon; `None` when none runs.
pub async fn request(paths: &Paths, request: &Request) -> Result<Option<String>, String> {
    let text = match std::fs::read(paths.control_file()) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let Ok(address) = serde_json::from_slice::<Address>(&text) else {
        return Ok(None);
    };
    let mut stream = match TcpStream::connect((Ipv4Addr::LOCALHOST, address.port)).await {
        Ok(stream) => stream,
        Err(_) => return Ok(None),
    };
    let mut line = serde_json::to_vec(&Envelope {
        token: address.token,
        request: request.clone(),
    })
    .map_err(|e| e.to_string())?;
    line.push(b'\n');
    stream.write_all(&line).await.map_err(|e| e.to_string())?;
    let reply = read_line(stream, MAX_REPLY).await?;
    let reply: Reply = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
    reply.result.map(Some)
}

/// Whether a daemon answers on the control line.
pub async fn running(paths: &Paths) -> bool {
    matches!(request(paths, &Request::Status).await, Ok(Some(_)))
}

/// Serves requests with `execute` until `stop` resolves; removes the address after.
pub async fn serve<F, Fut>(
    paths: &Paths,
    execute: F,
    stop: impl std::future::Future<Output = ()>,
) -> Result<(), String>
where
    F: Fn(Request) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .await
        .map_err(|e| e.to_string())?;
    let address = Address {
        port: listener.local_addr().map_err(|e| e.to_string())?.port(),
        token: random_token()?,
    };
    let path = paths.control_file();
    private_write(
        &path,
        &serde_json::to_vec(&address).map_err(|e| e.to_string())?,
    )?;
    tokio::pin!(stop);
    let outcome = loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = &mut stop => break Ok(()),
        };
        let Ok((stream, _)) = accepted else { continue };
        tokio::select! {
            _ = handle(stream, &address.token, &execute) => {}
            () = &mut stop => break Ok(()),
        }
    };
    let _ = std::fs::remove_file(path);
    outcome
}

async fn handle<F, Fut>(stream: TcpStream, token: &str, execute: &F) -> Result<(), String>
where
    F: Fn(Request) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    let (read, mut write) = stream.into_split();
    let line = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        read_line(read, MAX_REQUEST),
    )
    .await
    .map_err(|_| "control request timed out".to_owned())??;
    let envelope: Envelope = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if envelope.token != token {
        return Err("control authentication refused".into());
    }
    let reply = Reply {
        result: execute(envelope.request).await,
    };
    let mut bytes = serde_json::to_vec(&reply).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    write.write_all(&bytes).await.map_err(|e| e.to_string())
}

async fn read_line(
    reader: impl tokio::io::AsyncRead + Unpin,
    limit: u64,
) -> Result<String, String> {
    let mut line = String::new();
    BufReader::new(reader.take(limit))
        .read_line(&mut line)
        .await
        .map_err(|e| e.to_string())?;
    if !line.ends_with('\n') {
        return Err("control message is incomplete or too large".into());
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_running_daemon_answers_and_a_stopped_one_is_absent() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: root.path().join("c"),
            data: root.path().join("d"),
        };
        hub_bot_host::files::private_directory(&paths.config).unwrap();
        assert_eq!(request(&paths, &Request::Status).await.unwrap(), None);
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server_paths = paths.clone();
        let server = tokio::spawn(async move {
            serve(
                &server_paths,
                |request| async move {
                    match request {
                        Request::Load { bot } => Ok(format!("loaded {bot}")),
                        _ => Err("no".into()),
                    }
                },
                async {
                    let _ = stopped.await;
                },
            )
            .await
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !paths.control_file().exists() {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            request(&paths, &Request::Load { bot: "x".into() })
                .await
                .unwrap(),
            Some("loaded x".into())
        );
        assert!(request(&paths, &Request::Status).await.is_err());
        // A wrong token is refused without an answer.
        let address: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths.control_file()).unwrap()).unwrap();
        let mut stream = TcpStream::connect((
            Ipv4Addr::LOCALHOST,
            address["port"].as_u64().unwrap() as u16,
        ))
        .await
        .unwrap();
        stream
            .write_all(b"{\"token\":\"bad\",\"request\":{\"action\":\"status\"}}\n")
            .await
            .unwrap();
        assert!(read_line(stream, MAX_REPLY).await.is_err());
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        assert!(!paths.control_file().exists());
        assert_eq!(request(&paths, &Request::Status).await.unwrap(), None);
    }
}
