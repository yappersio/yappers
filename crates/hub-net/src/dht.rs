//! The Mainline DHT, discovery's fallback (Wave R1, ADR to follow): address
//! records and short codes go to our pkarr servers first and to the DHT as
//! well, so a peer still finds them while those servers are gone.
//!
//! A pkarr record already is a BEP44 mutable item: its signature covers
//! `3:seqi<timestamp>e1:v<len>:<dns packet>`, exactly BEP44's signed form
//! (`iroh_dns::pkarr::signable`), and its DNS packet is at most 1000 bytes,
//! BEP44's limit. So the same signed bytes go to the DHT unchanged, with no
//! salt: key = the record's public key, `seq` = its timestamp, `v` = its DNS
//! packet ([`to_mutable_item`], [`from_mutable_item`]).
//!
//! One node serves the whole process: the app installs it ([`install`]) as
//! its public network starts, and the address lookup and the short-code
//! registry use it while it is installed ([`installed`]). Privacy mode
//! ([`crate::EndpointMode::RelayOnly`]) sends nothing to the DHT (R7-1): a
//! put or get is UDP from the device's own address to strangers' nodes, under
//! a key every friend and Space member holds. An endpoint bound in it attaches
//! no node ([`allowed`]), and the app stops the process's node
//! ([`uninstall`]) when it switches to it.
//! Nothing installs it in tests, so no test reaches the real DHT; a test that
//! wants one starts a [`mainline::Testnet`] and installs a node bootstrapped
//! on it. The node keeps the routing table's nodes in a file after a
//! successful put or get and bootstraps from them next time as well, so the
//! public bootstrap hosts are needed on a first start only. mainline speaks
//! IPv4 only; IPv6-only networks have
//! our pkarr servers alone.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use iroh_dns::pkarr::SignedPacket;
use mainline::{Dht, MutableItem, async_dht::AsyncDht};

/// How long one put to the DHT may take: a lookup of the closest nodes, then
/// the writes to about twenty of them.
pub const DHT_PUT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long one get from the DHT may take.
pub const DHT_GET_TIMEOUT: Duration = Duration::from_secs(15);
/// The most cached nodes kept to bootstrap from.
const MAX_CACHED_NODES: usize = 64;
/// Successful puts and gets can be frequent, and every one once wrote the
/// same small file on an async worker. The routing table changes slowly, so
/// a few minutes of staleness costs nothing.
const NODE_CACHE_WRITE_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// How the process's node starts.
#[derive(Clone, Debug, Default)]
pub struct DhtSettings {
    /// The nodes to bootstrap from in place of mainline's default hosts (a
    /// test network); `None` for the default hosts and the cached nodes.
    pub bootstrap: Option<Vec<String>>,
    /// The file the routing table's nodes are kept in, if any.
    pub node_cache: Option<PathBuf>,
    /// The IPv4 address the node's socket binds to; `None` for every
    /// interface. A test network on loopback needs loopback.
    pub bind_address: Option<std::net::Ipv4Addr>,
}

impl DhtSettings {
    /// The settings for this process's node: a build with the test-only
    /// `swarm-hooks` feature bootstraps from the run's own local DHT when
    /// `swarm_hooks::DHT_BOOTSTRAP_ENV` names one, on loopback and without a
    /// node cache; otherwise unchanged.
    #[must_use]
    pub fn for_process(self) -> Self {
        #[cfg(feature = "swarm-hooks")]
        if let Some(bootstrap) = crate::swarm_hooks::dht_bootstrap() {
            return Self {
                bootstrap: Some(bootstrap),
                node_cache: None,
                bind_address: Some(std::net::Ipv4Addr::LOCALHOST),
            };
        }
        self
    }
}

/// Why the DHT could not do what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DhtError {
    /// The node found no other node, or the call did not end in time.
    #[error("the DHT is unreachable")]
    Unreachable,
    /// The item does not fit BEP44 or was not taken by any node.
    #[error("the DHT refused the record")]
    Refused,
}

/// The process's DHT node (see the module doc).
#[derive(Debug)]
pub struct DhtNode {
    /// The running node; `None` once [`DhtNode::stop`]ped.
    dht: Mutex<Option<AsyncDht>>,
    node_cache: Option<PathBuf>,
    /// When the cache was last written; a failure clears it so the next
    /// successful call retries instead of waiting out the whole interval.
    last_save: Mutex<Option<std::time::Instant>>,
}

static INSTALLED: Mutex<Option<Arc<DhtNode>>> = Mutex::new(None);

/// Whether an endpoint bound in `mode` may use the DHT: the public mode only.
/// Privacy mode sends nothing to it (see the module doc), and the local mode
/// reaches no network. A `swarm-hooks` build on the run's own loopback DHT
/// keeps it in privacy mode as well: its relay-only bots stand in for devices
/// on separate networks, and loopback reveals no address.
#[must_use]
pub fn allowed(mode: crate::EndpointMode) -> bool {
    #[cfg(feature = "swarm-hooks")]
    if mode == crate::EndpointMode::RelayOnly && crate::swarm_hooks::dht_bootstrap().is_some() {
        return true;
    }
    mode == crate::EndpointMode::Public
}

/// Starts the process's node with `settings` unless one is installed
/// already; the installed one stays until [`uninstall`]. Binds one UDP
/// socket.
pub fn install(settings: &DhtSettings) -> std::io::Result<Arc<DhtNode>> {
    let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(node) = installed.as_ref() {
        return Ok(Arc::clone(node));
    }
    let node = Arc::new(DhtNode::start(settings)?);
    *installed = Some(Arc::clone(&node));
    Ok(node)
}

/// The process's node, when one is installed.
#[must_use]
pub fn installed() -> Option<Arc<DhtNode>> {
    INSTALLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Stops the process's node, if one is installed, and uninstalls it: from
/// now on it sends nothing, even through an address lookup or a short-code
/// registry that still holds it, and the next [`install`] starts a new one.
pub fn uninstall() {
    let node = INSTALLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(node) = node {
        node.stop();
    }
}

impl DhtNode {
    /// A node of its own, not the process's: for a caller that hands it to
    /// an endpoint itself (`EndpointConfig::dht`).
    pub fn start(settings: &DhtSettings) -> std::io::Result<Self> {
        let mut builder = Dht::builder();
        match &settings.bootstrap {
            Some(bootstrap) => {
                builder.bootstrap(bootstrap);
            }
            None => {
                let cached = settings
                    .node_cache
                    .as_ref()
                    .map(read_node_cache)
                    .unwrap_or_default();
                if !cached.is_empty() {
                    builder.extra_bootstrap(&cached);
                }
            }
        }
        if let Some(address) = settings.bind_address {
            builder.bind_address(address);
        }
        // mainline 7 has no client-only switch: in its adaptive mode a long-running
        // desktop that is not behind a firewall may also serve the DHT.
        let dht = builder.build()?.as_async();
        Ok(Self {
            dht: Mutex::new(Some(dht)),
            node_cache: settings.node_cache.clone(),
            last_save: Mutex::new(None),
        })
    }

    /// Stops the node: every later put and get is unreachable, and mainline's
    /// thread and socket end once a call still running (at most
    /// [`DHT_PUT_TIMEOUT`]) lets go of its handle.
    pub fn stop(&self) {
        let dht = self
            .dht
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(dht);
    }

    /// A handle on the running node; `None` once stopped.
    fn handle(&self) -> Option<AsyncDht> {
        self.dht
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Puts `packet` on the DHT as its BEP44 item, once the node found other nodes: a put
    /// from a node still bootstrapping reaches nobody, and the caller would wait out its
    /// retry for nothing.
    pub async fn put(&self, packet: &SignedPacket) -> Result<(), DhtError> {
        let item = to_mutable_item(packet);
        let dht = self.handle().ok_or(DhtError::Unreachable)?;
        let put = async {
            if !dht.bootstrapped().await {
                return Err(DhtError::Unreachable);
            }
            dht.put_mutable(item, None).await.map_err(|error| {
                tracing::debug!(%error, "dht: a put was refused");
                DhtError::Refused
            })
        };
        tokio::time::timeout(DHT_PUT_TIMEOUT, put)
            .await
            .map_err(|_| DhtError::Unreachable)??;
        self.save_nodes(&dht).await;
        Ok(())
    }

    /// The newest record the DHT holds under `key`; `None` when the nodes
    /// asked hold none. Unreachable when the node found no other node.
    pub async fn get(&self, key: &iroh::PublicKey) -> Result<Option<SignedPacket>, DhtError> {
        let dht = self.handle().ok_or(DhtError::Unreachable)?;
        let lookup = async {
            if !dht.bootstrapped().await {
                return Err(DhtError::Unreachable);
            }
            Ok(dht.get_mutable_most_recent(key.as_bytes(), None).await)
        };
        match tokio::time::timeout(DHT_GET_TIMEOUT, lookup).await {
            Ok(Ok(Some(item))) => {
                // A get that found the record also proves these nodes answer; keep them for
                // the next start, where a blocked bootstrap host may not.
                self.save_nodes(&dht).await;
                Ok(from_mutable_item(&item))
            }
            Ok(Ok(None)) => Ok(None),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(DhtError::Unreachable),
        }
    }

    /// Keeps the routing table's nodes of `dht`, this node's handle, for the
    /// next start at most once per [`NODE_CACHE_WRITE_INTERVAL`], in a
    /// blocking task and through one atomic rename. A failure is logged,
    /// changes the old cache not at all and lets the next success retry.
    async fn save_nodes(&self, dht: &AsyncDht) {
        let Some(path) = &self.node_cache else {
            return;
        };
        if !self.begin_save() {
            return;
        }
        let mut nodes = dht.to_bootstrap().await;
        nodes.truncate(MAX_CACHED_NODES);
        if nodes.is_empty() {
            self.save_failed();
            return;
        }
        let text = nodes.join("\n");
        let path = path.clone();
        let result = tokio::task::spawn_blocking(move || write_node_cache(&path, &text)).await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                self.save_failed();
                tracing::debug!(%error, "dht: the node cache was not written");
            }
            Err(error) => {
                self.save_failed();
                tracing::debug!(%error, "dht: the node cache task did not finish");
            }
        }
    }

    fn begin_save(&self) -> bool {
        let mut last = self
            .last_save
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let now = std::time::Instant::now();
        if last.is_some_and(|at| now.saturating_duration_since(at) < NODE_CACHE_WRITE_INTERVAL) {
            return false;
        }
        *last = Some(now);
        true
    }

    fn save_failed(&self) {
        *self
            .last_save
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Replaces `path` with `text` through a temporary file in the same
/// directory and one rename, so a concurrent reader sees either the old list
/// or the new one, never a partial write.
fn write_node_cache(path: &Path, text: &str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the node cache path has no file name",
        )
    })?;
    // One fixed name: `begin_save` lets one write run at a time, and a file
    // left by a crash is simply overwritten by the next write.
    let temp = parent.join(format!(".{}.tmp", name.to_string_lossy()));
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The nodes kept in `path`, one `ip:port` per line; none when it does not
/// read.
fn read_node_cache(path: &PathBuf) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && line.len() <= 64)
                .take(MAX_CACHED_NODES)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// `packet` as its BEP44 mutable item: the same key, signature and DNS
/// packet, its timestamp as `seq`.
#[must_use]
pub fn to_mutable_item(packet: &SignedPacket) -> MutableItem {
    let bytes = packet.as_bytes();
    let key: [u8; 32] = bytes[..32].try_into().expect("32 bytes of key");
    let signature: [u8; 64] = bytes[32..96].try_into().expect("64 bytes of signature");
    let timestamp = u64::from_be_bytes(bytes[96..104].try_into().expect("8 bytes of timestamp"));
    MutableItem::new_signed_unchecked(
        key,
        signature,
        packet.encoded_packet(),
        i64::try_from(timestamp).unwrap_or(i64::MAX),
        None,
    )
}

/// The pkarr record `item` carries, its signature checked again; `None` for
/// an item that is no valid record (a salted one, a negative `seq`, a value
/// that is no DNS packet).
#[must_use]
pub fn from_mutable_item(item: &MutableItem) -> Option<SignedPacket> {
    if item.salt().is_some() {
        return None;
    }
    let timestamp = u64::try_from(item.seq()).ok()?;
    let mut bytes = Vec::with_capacity(104 + item.value().len());
    bytes.extend_from_slice(item.key());
    bytes.extend_from_slice(item.signature());
    bytes.extend_from_slice(&timestamp.to_be_bytes());
    bytes.extend_from_slice(item.value());
    SignedPacket::from_bytes(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use iroh::SecretKey;

    use super::*;

    fn record(seed: u8, text: &str) -> SignedPacket {
        SignedPacket::from_txt_strings(&SecretKey::from_bytes(&[seed; 32]), "_hub", [text], 300)
            .unwrap()
    }

    /// A record becomes a BEP44 item whose signature BEP44 accepts, and comes
    /// back unchanged.
    #[test]
    fn a_pkarr_record_is_a_bep44_item_both_ways() {
        let packet = record(1, "hello");
        let item = to_mutable_item(&packet);
        assert_eq!(item.key(), packet.public_key().as_bytes());
        assert_eq!(item.value(), packet.encoded_packet());
        assert!(item.salt().is_none());
        let mut signable = format!("3:seqi{}e1:v{}:", item.seq(), item.value().len()).into_bytes();
        signable.extend_from_slice(item.value());
        assert!(
            packet
                .public_key()
                .verify(&signable, &packet.signature())
                .is_ok()
        );
        assert_eq!(from_mutable_item(&item), Some(packet));
    }

    /// An item whose signature does not cover its value is no record.
    #[test]
    fn a_forged_item_is_no_record() {
        let packet = record(2, "real");
        let other = record(2, "other");
        let item = to_mutable_item(&packet);
        let forged = MutableItem::new_signed_unchecked(
            *item.key(),
            *item.signature(),
            other.encoded_packet(),
            item.seq(),
            None,
        );
        assert_eq!(from_mutable_item(&forged), None);
    }

    /// On a local test network: a record put by one node is read by another,
    /// the newer of two wins, and a key nobody wrote reads as none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_record_goes_through_a_local_dht() {
        let testnet = mainline::Testnet::builder(8)
            .bind_address(Ipv4Addr::LOCALHOST)
            .build()
            .unwrap();
        let node = |_: u8| {
            let mut builder = Dht::builder();
            builder
                .bootstrap(&testnet.bootstrap)
                .bind_address(Ipv4Addr::LOCALHOST);
            DhtNode {
                dht: Mutex::new(Some(builder.build().unwrap().as_async())),
                node_cache: None,
                last_save: Mutex::new(None),
            }
        };
        let writer = node(0);
        let reader = node(1);
        let first = record(3, "first");
        writer.put(&first).await.unwrap();
        let second = record(3, "second");
        writer.put(&second).await.unwrap();
        assert_eq!(reader.get(&first.public_key()).await.unwrap(), Some(second));
        let nobody = SecretKey::from_bytes(&[4; 32]).public();
        assert_eq!(reader.get(&nobody).await.unwrap(), None);

        // R7-1: a stopped node puts and gets nothing, while the others still answer.
        writer.stop();
        assert_eq!(
            writer.put(&record(5, "after")).await,
            Err(DhtError::Unreachable)
        );
        assert_eq!(
            writer.get(&first.public_key()).await,
            Err(DhtError::Unreachable)
        );
        assert_eq!(
            reader.get(&SecretKey::from_bytes(&[5; 32]).public()).await,
            Ok(None),
            "the stopped node's put reached nobody"
        );
    }

    /// 0.0.1 test #158: a get that found its record also learned answering
    /// nodes, and keeps them for the next start even when that start's public
    /// bootstrap hosts are blocked.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_successful_get_keeps_the_nodes_for_the_next_start() {
        let testnet = mainline::Testnet::builder(8)
            .bind_address(Ipv4Addr::LOCALHOST)
            .build()
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path().join("dht-nodes.txt");
        let writer = {
            let mut builder = Dht::builder();
            builder
                .bootstrap(&testnet.bootstrap)
                .bind_address(Ipv4Addr::LOCALHOST);
            DhtNode {
                dht: Mutex::new(Some(builder.build().unwrap().as_async())),
                node_cache: None,
                last_save: Mutex::new(None),
            }
        };
        let reader = DhtNode::start(&DhtSettings {
            bootstrap: Some(testnet.bootstrap.clone()),
            node_cache: Some(cache.clone()),
            bind_address: Some(Ipv4Addr::LOCALHOST),
        })
        .unwrap();
        let packet = record(6, "cached");
        writer.put(&packet).await.unwrap();
        assert_eq!(
            reader.get(&packet.public_key()).await.unwrap(),
            Some(packet),
            "the reader found the record"
        );
        let cached = read_node_cache(&cache);
        assert!(!cached.is_empty(), "the happy nodes were kept");
        assert!(cached.len() <= MAX_CACHED_NODES);
        assert!(
            cached
                .iter()
                .all(|node| node.parse::<std::net::SocketAddr>().is_ok()),
            "every kept node is an address"
        );
        assert!(
            !directory.path().read_dir().unwrap().any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")),
            "the atomic replace leaves no temporary file"
        );
    }

    #[test]
    fn the_node_cache_write_interval_is_at_least_five_minutes() {
        assert!(NODE_CACHE_WRITE_INTERVAL >= Duration::from_secs(5 * 60));
    }

    #[test]
    fn the_node_cache_skips_successes_inside_the_write_interval() {
        let node = DhtNode {
            dht: Mutex::new(None),
            node_cache: Some(PathBuf::from("unused")),
            last_save: Mutex::new(None),
        };
        assert!(node.begin_save(), "the first success writes");
        assert!(
            !node.begin_save(),
            "a success inside the interval is skipped"
        );
        node.save_failed();
        assert!(node.begin_save(), "a failed write retries next time");
    }

    #[test]
    fn the_node_cache_is_replaced_through_a_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dht-nodes.txt");
        std::fs::write(&path, "old").unwrap();
        write_node_cache(&path, "127.0.0.1:1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "127.0.0.1:1\n");
        assert_eq!(
            directory.path().read_dir().unwrap().count(),
            1,
            "only the cache file remains"
        );
    }

    /// R7-1: only the public mode uses the DHT; privacy mode and the local mode never do.
    #[test]
    fn only_the_public_mode_uses_the_dht() {
        assert!(allowed(crate::EndpointMode::Public));
        assert!(!allowed(crate::EndpointMode::LocalOnly));
        #[cfg(not(feature = "swarm-hooks"))]
        assert!(!allowed(crate::EndpointMode::RelayOnly));
    }
}
