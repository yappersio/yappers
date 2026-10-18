//! A pkarr relay on loopback over plain HTTP, for tests and for the bot
//! swarm (`apps/yappers-swarm`, `--pkarr local`): every bot of a run runs on
//! one machine, behind one IP address, where the operator's pkarr relay
//! would hold all of them to its limit on writes from one address. Compiled
//! only for tests and with the `swarm-hooks` feature, which no shipped build
//! enables.
//!
//! It answers as iroh-dns-server's pkarr API does, without the limit:
//! `PUT /pkarr/<z32 key>` takes a signed packet in pkarr's relay form once
//! its signature verifies under that key (else 400) and keeps the newest by
//! timestamp, an older one leaving it in place; `GET /pkarr/<z32 key>`
//! serves the packet it holds, or 404. Each connection carries one request,
//! read within [`REQUEST_TIMEOUT`], and the relay keeps its records in
//! memory until it is dropped.

use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use iroh::PublicKey;
use iroh_dns::pkarr::SignedPacket;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinHandle,
};
use url::Url;

/// How long one connection may take to send its request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest request head taken.
const MAX_HEAD_BYTES: usize = 8 * 1024;
/// The longest body taken: a signed packet's relay form is a 64-byte
/// signature, an 8-byte timestamp and at most 1,000 bytes of DNS.
const MAX_BODY_BYTES: usize = 64 + 8 + 1_000;

/// Each key's newest signed packet.
type Records = HashMap<PublicKey, SignedPacket>;

/// A running pkarr relay on loopback (see the module doc); it stops when
/// dropped.
#[derive(Debug)]
pub struct LocalPkarrRelay {
    url: Url,
    records: watch::Receiver<Records>,
    server: JoinHandle<()>,
    limit: Option<Arc<WriteLimit>>,
}

/// iroh-dns-server's limit on writes from one address -- two at once, then one every four
/// seconds -- with a count of the writes it refused ([`LocalPkarrRelay::start_limited`]).
#[derive(Debug)]
struct WriteLimit {
    next: Mutex<tokio::time::Instant>,
    refused: AtomicUsize,
}

impl WriteLimit {
    const REFILL: Duration = Duration::from_secs(4);

    fn take(&self) -> bool {
        let now = tokio::time::Instant::now();
        let mut next = self.next.lock().unwrap();
        let due = (*next).max(now);
        if due > now + Self::REFILL {
            self.refused.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        *next = due + Self::REFILL;
        true
    }
}

impl LocalPkarrRelay {
    /// Starts a relay on a free loopback port.
    pub async fn start() -> std::io::Result<Self> {
        Self::start_with(None).await
    }

    /// [`Self::start`] holding writes to iroh-dns-server's limit on one address, answering
    /// "429 Too Many Requests" past it.
    pub async fn start_limited() -> std::io::Result<Self> {
        Self::start_with(Some(Arc::new(WriteLimit {
            next: Mutex::new(tokio::time::Instant::now()),
            refused: AtomicUsize::new(0),
        })))
        .await
    }

    /// How many writes the limit refused.
    #[must_use]
    pub fn refusals(&self) -> usize {
        self.limit
            .as_ref()
            .map_or(0, |limit| limit.refused.load(Ordering::Relaxed))
    }

    /// Another writer behind the address spends the whole burst.
    pub fn spend_burst(&self) {
        if let Some(limit) = &self.limit {
            *limit.next.lock().unwrap() = tokio::time::Instant::now() + 2 * WriteLimit::REFILL;
        }
    }

    async fn start_with(limit: Option<Arc<WriteLimit>>) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address: SocketAddr = listener.local_addr()?;
        let url = format!("http://{address}/pkarr")
            .parse()
            .map_err(std::io::Error::other)?;
        let (sender, records) = watch::channel(Records::new());
        let writes = limit.clone();
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let sender = sender.clone();
                let writes = writes.clone();
                tokio::spawn(async move {
                    let answered = answer(stream, &sender, writes.as_deref());
                    let _ = tokio::time::timeout(REQUEST_TIMEOUT, answered).await;
                });
            }
        });
        Ok(Self {
            url,
            records,
            server,
            limit,
        })
    }

    /// The URL a pkarr client takes: `http://127.0.0.1:<port>/pkarr`, with
    /// no trailing slash.
    #[must_use]
    pub const fn url(&self) -> &Url {
        &self.url
    }

    /// The packet the relay holds under `key`, if any.
    #[must_use]
    pub fn record(&self, key: &PublicKey) -> Option<SignedPacket> {
        self.records.borrow().get(key).cloned()
    }

    /// How many keys the relay holds a packet for.
    #[must_use]
    pub fn record_count(&self) -> usize {
        self.records.borrow().len()
    }

    /// Waits until the relay holds a packet under `key` that `accept` takes,
    /// and returns it.
    pub async fn wait_for(
        &self,
        key: &PublicKey,
        mut accept: impl FnMut(&SignedPacket) -> bool,
    ) -> SignedPacket {
        let mut records = self.records.clone();
        let held = records
            .wait_for(|records| records.get(key).is_some_and(&mut accept))
            .await
            .expect("the relay holds its sender while it runs");
        held.get(key).cloned().expect("the packet just seen")
    }
}

impl Drop for LocalPkarrRelay {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// Answers the one request `stream` carries and closes it.
async fn answer(
    mut stream: TcpStream,
    records: &watch::Sender<Records>,
    limit: Option<&WriteLimit>,
) -> std::io::Result<()> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    let head_end = loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        request.extend_from_slice(&buffer[..read]);
        if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        if request.len() > MAX_HEAD_BYTES {
            return reply(&mut stream, "431 Request Header Fields Too Large", &[]).await;
        }
    };
    let head = String::from_utf8_lossy(&request[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let method = request_line.next().unwrap_or_default().to_owned();
    let key = request_line
        .next()
        .and_then(|path| path.strip_prefix("/pkarr/"))
        .and_then(|key| PublicKey::from_z32(key).ok());
    let length = lines
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if !name.eq_ignore_ascii_case("content-length") {
                return None;
            }
            value.trim().parse::<usize>().ok()
        })
        .unwrap_or(0);
    if length > MAX_BODY_BYTES {
        return reply(&mut stream, "413 Content Too Large", &[]).await;
    }
    let mut body = request[head_end..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&buffer[..read]);
    }
    body.truncate(length);
    let Some(key) = key else {
        return reply(&mut stream, "400 Bad Request", &[]).await;
    };
    match method.as_str() {
        "PUT" if limit.is_some_and(|limit| !limit.take()) => {
            reply(&mut stream, "429 Too Many Requests", &[]).await
        }
        "PUT" => match SignedPacket::from_relay_payload(&key, &body) {
            Ok(packet) => {
                records.send_if_modified(|records| {
                    let newer = records
                        .get(&key)
                        .is_none_or(|held| packet.more_recent_than(held));
                    if newer {
                        records.insert(key, packet);
                    }
                    newer
                });
                reply(&mut stream, "204 No Content", &[]).await
            }
            Err(_) => reply(&mut stream, "400 Bad Request", &[]).await,
        },
        "GET" => {
            let held = records
                .borrow()
                .get(&key)
                .map(SignedPacket::to_relay_payload);
            match held {
                Some(payload) => reply(&mut stream, "200 OK", &payload).await,
                None => reply(&mut stream, "404 Not Found", &[]).await,
            }
        }
        _ => reply(&mut stream, "405 Method Not Allowed", &[]).await,
    }
}

/// Writes a response of `status` carrying `body` and closes the stream.
async fn reply(stream: &mut TcpStream, status: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use iroh::{SecretKey, address_lookup::PkarrRelayClient};

    use super::*;
    use crate::{EndpointConfig, EndpointMode};

    /// A signed packet of `seed`'s key carrying `text`.
    fn packet(seed: u8, text: &str) -> SignedPacket {
        SignedPacket::from_txt_strings(&SecretKey::from_bytes(&[seed; 32]), "_test", [text], 30)
            .unwrap()
    }

    /// Sends `body` to `path` on `relay` with `method` and returns the
    /// response's status line.
    async fn raw(relay: &LocalPkarrRelay, method: &str, path: &str, body: &[u8]) -> String {
        let address = format!(
            "{}:{}",
            relay.url().host_str().unwrap(),
            relay.url().port().unwrap()
        );
        let mut stream = TcpStream::connect(address).await.unwrap();
        let head = format!(
            "{method} {path} HTTP/1.1\r\nhost: test\r\ncontent-length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        String::from_utf8_lossy(&response)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// iroh's own pkarr client publishes a packet and reads it back; a newer
    /// one replaces it, an older one leaves it in place.
    #[tokio::test]
    async fn a_signed_packet_round_trips_and_the_newest_wins() {
        let relay = LocalPkarrRelay::start().await.unwrap();
        let endpoint =
            EndpointConfig::new(SecretKey::from_bytes(&[0xb1; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let client = PkarrRelayClient::new(
            relay.url().clone(),
            endpoint.tls_config().clone(),
            endpoint.dns_resolver().unwrap().clone(),
        );
        let older = packet(7, "older");
        // A later timestamp, whatever the clock's resolution.
        tokio::time::sleep(Duration::from_millis(2)).await;
        let newer = packet(7, "newer");
        assert!(newer.more_recent_than(&older));
        let key = older.public_key();

        client.publish(&older).await.unwrap();
        assert_eq!(
            client.resolve(key).await.unwrap().as_bytes(),
            older.as_bytes()
        );
        client.publish(&newer).await.unwrap();
        client.publish(&older).await.unwrap();
        assert_eq!(
            client.resolve(key).await.unwrap().as_bytes(),
            newer.as_bytes()
        );
        assert_eq!(relay.record(&key).unwrap().as_bytes(), newer.as_bytes());
        assert_eq!(relay.record_count(), 1);
        assert!(
            client
                .resolve(packet(8, "none").public_key())
                .await
                .is_err()
        );
        endpoint.close().await;
    }

    /// A packet whose signature does not verify under the key in its path is
    /// refused and not kept, and so is one under another key.
    #[tokio::test]
    async fn a_bad_signature_is_refused() {
        let relay = LocalPkarrRelay::start().await.unwrap();
        let good = packet(9, "good");
        let path = format!("/pkarr/{}", good.public_key().to_z32());
        let mut payload = good.to_relay_payload();
        payload[0] ^= 1;
        assert_eq!(
            raw(&relay, "PUT", &path, &payload).await,
            "HTTP/1.1 400 Bad Request"
        );
        let other = format!("/pkarr/{}", packet(10, "other").public_key().to_z32());
        assert_eq!(
            raw(&relay, "PUT", &other, &good.to_relay_payload()).await,
            "HTTP/1.1 400 Bad Request"
        );
        assert_eq!(relay.record_count(), 0);
        assert_eq!(
            raw(&relay, "GET", &path, &[]).await,
            "HTTP/1.1 404 Not Found"
        );
        assert_eq!(
            raw(&relay, "PUT", &path, &good.to_relay_payload()).await,
            "HTTP/1.1 204 No Content"
        );
        assert_eq!(raw(&relay, "GET", &path, &[]).await, "HTTP/1.1 200 OK");
        assert_eq!(
            raw(&relay, "GET", "/pkarr/not-a-key", &[]).await,
            "HTTP/1.1 400 Bad Request"
        );
    }
}
