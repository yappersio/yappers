//! A running server's private control line: `bot join`, `status` and the others reach the
//! daemon that holds the stores, instead of opening them a second time.
//!
//! - **Unix:** a Unix socket, `control.sock` in the config folder (0600 under the server's
//!   umask). Each connection's peer is checked with `SO_PEERCRED`: only the server's own user
//!   is answered. A script running as its own user (`YAPPERS_SERVER_SCRIPT_USER`) cannot reach
//!   it.
//! - **Windows:** a local named pipe that refuses remote clients, with an explicit ACL that
//!   lets only the server's own user and SYSTEM open it, and at most [`PIPE_INSTANCES`]
//!   instances. A random token in `control.json` (config folder) also travels with each
//!   request and is compared in constant time. An instance that cannot be created is tried
//!   again with backoff; the control line does not end.
//!
//! One JSON request line, one JSON reply line; every connection is served in its own task.
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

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
    /// Stop, close and delete a bot (N5: the daemon holds the needed capabilities).
    Delete { bot: String },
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
    /// `bot owner approve`: a pending pairing becomes an owner.
    OwnerApprove { bot: String, account: String },
    /// `bot owner allow-install`: whether owners may install code on the bot.
    OwnerAllowInstall { bot: String, on: bool },
    /// `bot add-code`: the permanent and 24 hour short add codes.
    BotAddCode { bot: String },
    /// `bot add-policy`: who may add the bot by its add code.
    BotAddPolicy { bot: String, policy: String },
    /// `bot set --kv-limit`: the bot's kv store total (`4G`, `unlimited`, or `default`).
    BotKvLimit { bot: String, limit: String },
    /// `bot ai badge`: shows or hides the AI badge by the bot's name.
    AiBadge { bot: String, on: bool },
    /// `bot ai consent`: posts the AI consent card in a Space.
    AiConsentAsk {
        bot: String,
        space: String,
        channel: Option<String>,
    },
    /// `bot ai status`: every Space's AI consent.
    AiConsentStatus { bot: String },
    /// `bot ai off`: the operator withdraws a Space's AI consent.
    AiConsentOff { bot: String, space: String },
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    #[serde(default)]
    token: String,
    request: Request,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    result: Result<String, String>,
}

/// Whether two tokens are equal, in time independent of where they differ.
fn same_token(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

async fn read_line(reader: impl AsyncRead + Unpin, limit: u64) -> Result<String, String> {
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

/// Sends one request on a connected stream and reads its reply.
async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    token: String,
    request: &Request,
) -> Result<String, String> {
    let (read, mut write) = tokio::io::split(stream);
    let mut line = serde_json::to_vec(&Envelope {
        token,
        request: request.clone(),
    })
    .map_err(|e| e.to_string())?;
    line.push(b'\n');
    write.write_all(&line).await.map_err(|e| e.to_string())?;
    let reply = read_line(read, MAX_REPLY).await?;
    let reply: Reply = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
    reply.result
}

/// Serves one connection: one request line, one reply line.
async fn handle<S, F, Fut>(stream: S, token: Option<&str>, execute: &F) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Fn(Request) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    let (read, mut write) = tokio::io::split(stream);
    let line = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        read_line(read, MAX_REQUEST),
    )
    .await
    .map_err(|_| "control request timed out".to_owned())??;
    let envelope: Envelope = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if let Some(token) = token
        && !same_token(&envelope.token, token)
    {
        return Err("control authentication refused".into());
    }
    let reply = Reply {
        result: execute(envelope.request).await,
    };
    let mut bytes = serde_json::to_vec(&reply).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    write.write_all(&bytes).await.map_err(|e| e.to_string())
}

/// Whether a daemon answers on the control line.
pub async fn running(paths: &Paths) -> bool {
    matches!(request(paths, &Request::Status).await, Ok(Some(_)))
}

#[cfg(unix)]
mod line {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use tokio::net::{UnixListener, UnixStream};

    /// Sends `request` to a running daemon; `None` when none runs.
    pub async fn request(paths: &Paths, request: &Request) -> Result<Option<String>, String> {
        let Ok(stream) = UnixStream::connect(paths.control_socket()).await else {
            return Ok(None);
        };
        exchange(stream, String::new(), request).await.map(Some)
    }

    /// Serves requests with `execute` until `stop` resolves; removes the socket after.
    pub async fn serve<F, Fut>(
        paths: &Paths,
        execute: F,
        stop: impl std::future::Future<Output = ()>,
    ) -> Result<(), String>
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<String, String>> + Send,
    {
        let path = paths.control_socket();
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        let own_uid = std::fs::metadata(&path).map_err(|e| e.to_string())?.uid();
        let execute = Arc::new(execute);
        tokio::pin!(stop);
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                () = &mut stop => break,
            };
            let Ok((stream, _)) = accepted else { continue };
            let peer = stream.peer_cred().map(|cred| cred.uid());
            if peer.ok() != Some(own_uid) {
                tracing::warn!("a control connection from another user was refused");
                continue;
            }
            let execute = Arc::clone(&execute);
            tokio::spawn(async move {
                if let Err(error) = handle(stream, None, &*execute).await {
                    tracing::debug!(%error, "a control connection failed");
                }
            });
        }
        let _ = std::fs::remove_file(path);
        Ok(())
    }
}

/// Pipe instances served at once (Windows).
#[cfg(windows)]
pub const PIPE_INSTANCES: usize = 16;

#[cfg(windows)]
mod line {
    use super::*;
    use hub_bot_host::files::private_write;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    /// An owner-only security descriptor (the current user's SID and SYSTEM, full access;
    /// nothing inherited), freed on drop.
    struct OwnerOnly {
        descriptor: windows_sys::Win32::Security::PSECURITY_DESCRIPTOR,
    }

    // SAFETY: the descriptor is created once, never written after, and only read by the system
    // while pipe instances are created; it is freed once, on drop.
    unsafe impl Send for OwnerOnly {}
    // SAFETY: as above: shared use only reads it.
    unsafe impl Sync for OwnerOnly {}

    impl Drop for OwnerOnly {
        fn drop(&mut self) {
            // SAFETY: the descriptor came from ConvertStringSecurityDescriptorToSecurityDescriptorW,
            // which allocates with LocalAlloc; it is freed once.
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.descriptor);
            }
        }
    }

    /// The SDDL of an owner-only DACL for the user `sid`.
    pub(super) fn owner_only_sddl(sid: &str) -> String {
        format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)")
    }

    /// The current user's SID as a string.
    fn current_user_sid() -> Result<String, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        // SAFETY: each call gets valid pointers to locals or to `buffer`, which outlives the
        // calls and is sized as GetTokenInformation reports; handles and strings the system
        // allocates are released once.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut needed = 0_u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
            let mut buffer = vec![0_u64; (needed as usize).div_ceil(8)];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            );
            CloseHandle(token);
            if ok == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let user = &*(buffer.as_ptr().cast::<TOKEN_USER>());
            let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut length = 0;
            while *text.add(length) != 0 {
                length += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    fn owner_only() -> Result<OwnerOnly, String> {
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        let sddl: Vec<u16> = owner_only_sddl(&current_user_sid()?)
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut descriptor: windows_sys::Win32::Security::PSECURITY_DESCRIPTOR =
            std::ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated and outlives the call; the descriptor is written
        // only on success and freed by `OwnerOnly`.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(OwnerOnly { descriptor })
    }

    /// One pipe instance with the owner-only ACL.
    fn create_instance(
        pipe: &str,
        first: bool,
        acl: &OwnerOnly,
    ) -> std::io::Result<NamedPipeServer> {
        let mut attributes = windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>()
                as u32,
            lpSecurityDescriptor: acl.descriptor,
            bInheritHandle: 0,
        };
        // SAFETY: `attributes` points to a valid descriptor that outlives the call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .max_instances(PIPE_INSTANCES)
                .create_with_security_attributes_raw(
                    pipe,
                    std::ptr::from_mut(&mut attributes).cast(),
                )
        }
    }

    #[derive(Serialize, Deserialize)]
    struct Address {
        pipe: String,
        token: String,
    }

    fn random_hex() -> Result<String, String> {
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
        let Ok(client) = ClientOptions::new().open(&address.pipe) else {
            return Ok(None);
        };
        exchange(client, address.token, request).await.map(Some)
    }

    /// Serves requests with `execute` until `stop` resolves; removes the address after.
    pub async fn serve<F, Fut>(
        paths: &Paths,
        execute: F,
        stop: impl std::future::Future<Output = ()>,
    ) -> Result<(), String>
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<String, String>> + Send,
    {
        let address = Address {
            pipe: format!(r"\\.\pipe\yappers-server-{}", random_hex()?),
            token: random_hex()?,
        };
        let acl = owner_only()?;
        let mut server = create_instance(&address.pipe, true, &acl).map_err(|e| e.to_string())?;
        let path = paths.control_file();
        private_write(
            &path,
            &serde_json::to_vec(&address).map_err(|e| e.to_string())?,
        )?;
        let execute = Arc::new(execute);
        let token: Arc<str> = Arc::from(address.token.as_str());
        tokio::pin!(stop);
        loop {
            tokio::select! {
                connected = server.connect() => {
                    if connected.is_err() {
                        continue;
                    }
                }
                () = &mut stop => break,
            }
            // The next instance; while none can be made (all instances busy, say), wait with
            // backoff rather than ending the control line. R7-8: a stop ends the wait too.
            let mut wait = std::time::Duration::from_millis(50);
            let next = 'instance: loop {
                match create_instance(&address.pipe, false, &acl) {
                    Ok(next) => break Some(next),
                    Err(error) => {
                        tracing::warn!(%error, "a control pipe instance could not be created");
                        tokio::select! {
                            () = tokio::time::sleep(wait) => {}
                            () = &mut stop => break 'instance None,
                        }
                        wait = (wait * 2).min(std::time::Duration::from_secs(5));
                    }
                }
            };
            let Some(next) = next else { break };
            let stream = std::mem::replace(&mut server, next);
            let execute = Arc::clone(&execute);
            let token = Arc::clone(&token);
            tokio::spawn(async move {
                if let Err(error) = handle(stream, Some(&token), &*execute).await {
                    tracing::debug!(%error, "a control connection failed");
                }
            });
        }
        let _ = std::fs::remove_file(path);
        Ok(())
    }
}

pub use line::{request, serve};

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(root: &std::path::Path) -> Paths {
        Paths {
            config: root.join("c"),
            data: root.join("d"),
        }
    }

    /// N4: the pipe's ACL names only the user and SYSTEM, and inherits nothing.
    #[cfg(windows)]
    #[test]
    fn the_control_pipe_acl_is_owner_only() {
        let sddl = line::owner_only_sddl("S-1-5-21-1-2-3-1001");
        assert_eq!(sddl, "D:P(A;;GA;;;S-1-5-21-1-2-3-1001)(A;;GA;;;SY)");
        assert!(!sddl.contains("WD") && !sddl.contains("BA") && !sddl.contains("AN"));
    }

    /// R7-8: a stop ends the pipe-instance backoff instead of waiting through its sleep.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_stop_ends_the_pipe_instance_backoff() {
        use tokio::net::windows::named_pipe::ClientOptions;
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
        hub_bot_host::files::private_directory(&paths.config).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server_paths = paths.clone();
        let server = tokio::spawn(async move {
            serve(&server_paths, |_| async { Ok(String::new()) }, async {
                let _ = stopped.await;
            })
            .await
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let pipe = loop {
            if let Ok(text) = std::fs::read(paths.control_file())
                && let Ok(address) = serde_json::from_slice::<serde_json::Value>(&text)
                && let Some(pipe) = address["pipe"].as_str()
            {
                break pipe.to_owned();
            }
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        // Hold every instance open with silent clients: the next create keeps failing.
        let mut clients = Vec::new();
        for _ in 0..PIPE_INSTANCES {
            let client = loop {
                match ClientOptions::new().open(&pipe) {
                    Ok(client) => break client,
                    Err(_) => {
                        assert!(std::time::Instant::now() < deadline);
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                }
            };
            clients.push(client);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        stop.send(()).unwrap();
        let served = tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .expect("the control line stopped while its pipe backoff slept")
            .unwrap();
        assert!(served.is_ok());
        drop(clients);
    }

    #[test]
    fn tokens_compare_whole() {
        assert!(same_token("abcd", "abcd"));
        assert!(!same_token("abcd", "abce"));
        assert!(!same_token("abcd", "abc"));
    }

    /// L7: each connection runs in its own task, so a client that never sends its line does
    /// not hold the next one up.
    #[tokio::test]
    async fn a_running_daemon_answers_each_connection_on_its_own() {
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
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
        while request(&paths, &Request::Load { bot: "x".into() })
            .await
            .unwrap()
            .is_none()
        {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // A silent client stays connected while another one is answered.
        #[cfg(unix)]
        let _silent = tokio::net::UnixStream::connect(paths.control_socket())
            .await
            .unwrap();
        assert_eq!(
            request(&paths, &Request::Load { bot: "y".into() })
                .await
                .unwrap(),
            Some("loaded y".into())
        );
        assert!(request(&paths, &Request::Status).await.is_err());
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        assert_eq!(request(&paths, &Request::Status).await.unwrap(), None);
    }
}
