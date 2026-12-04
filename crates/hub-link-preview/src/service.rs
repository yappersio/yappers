//! The mailbox host's link preview service: one url in, one [`LinkPreviewResponse`] out.
//!
//! Each requester (its account, [`Requester`]) spends from a token bucket of its own, and
//! every request that will fetch from one bucket all requesters share; at most
//! [`PreviewLimits::concurrency`] previews run at once, at most [`REQUESTER_RUNNING`] of them for
//! one requester, and a request past any of them is answered [`LinkPreviewOutcome::BUSY`] at
//! once, never queued. A url that cannot be fetched is refused before any token is spent.
//! Requesters whose account is not established share only half of the store-wide bucket and of
//! the running places, so a fleet of fresh accounts never takes the last of them from an
//! established user (MBX-03). The caller answers busy itself to a requester it does not serve
//! ([`PreviewService::answer_busy`]). Thumbnails are encoded on the blocking pool, at most
//! [`PreviewLimits::thumbnail_concurrency`] at once. A preview that takes longer than
//! [`PreviewLimits::deadline`] is [`LinkPreviewOutcome::UNAVAILABLE`].
//!
//! Nothing about a request is logged or kept: no url, host, title or endpoint id. The buckets
//! are the only per-requester state, in memory, and the service counts outcomes only
//! ([`PreviewCounters`]).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    codec::OpaqueExtensions,
    link_preview::{
        LINK_PREVIEW_DESCRIPTION_BYTES, LINK_PREVIEW_SITE_NAME_BYTES, LINK_PREVIEW_TITLE_BYTES,
        LinkPreviewOutcome, LinkPreviewRequest, LinkPreviewResponse, clean_preview_text,
        preview_url_is_valid,
    },
    wire::WireVersion,
};
use serde::Serialize;
use tokio::sync::Semaphore;
use url::Url;

use crate::{
    fetch::{FetchConfig, FetchError, Page, PageBody, SafeFetcher},
    parse::{self, PageMetadata},
    thumbnail::encode_thumbnail,
};

/// The previews one requester runs at once.
pub const REQUESTER_RUNNING: usize = 2;

/// Who asks: the key its bucket and running places are kept under (the caller's account), and
/// whether that account is established, which gives it the reserved half of the shared limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Requester {
    pub key: [u8; 32],
    pub established: bool,
}

/// How much the service does, and for whom.
#[derive(Clone, Copy, Debug)]
pub struct PreviewLimits {
    /// The previews one requester may ask for in a burst.
    pub burst: u32,
    /// How often one more comes back. Not zero.
    pub refill_every: Duration,
    /// The previews all requesters together may ask for in a burst.
    pub global_burst: u32,
    /// How often one more comes back for all of them. Not zero.
    pub global_refill_every: Duration,
    /// The requesters whose buckets are kept; past it, full ones are forgotten, and a new
    /// requester is answered busy while none is.
    pub max_nodes: usize,
    /// The previews built at once.
    pub concurrency: usize,
    /// The thumbnails encoded at once.
    pub thumbnail_concurrency: usize,
    /// How long one preview may take, its fetches and its thumbnail included.
    pub deadline: Duration,
}

impl PreviewLimits {
    /// Twelve in a burst and one more every five seconds for one requester, ten in a burst and
    /// five a second for all of them, 16,384 requesters, sixteen previews and two thumbnails at
    /// once, twelve seconds each.
    #[must_use]
    pub const fn production() -> Self {
        Self {
            burst: 12,
            refill_every: Duration::from_secs(5),
            global_burst: 10,
            global_refill_every: Duration::from_millis(200),
            max_nodes: 16_384,
            concurrency: 16,
            thumbnail_concurrency: 2,
            deadline: Duration::from_secs(12),
        }
    }
}

/// A service's fetcher and limits.
#[derive(Clone, Copy, Debug)]
pub struct PreviewConfig {
    pub fetch: FetchConfig,
    pub limits: PreviewLimits,
}

impl PreviewConfig {
    #[must_use]
    pub const fn production() -> Self {
        Self {
            fetch: FetchConfig::production(),
            limits: PreviewLimits::production(),
        }
    }
}

/// How many requests the service answered, by outcome; nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PreviewCounters {
    pub requests: u64,
    pub previews: u64,
    pub refused: u64,
    pub unavailable: u64,
    pub busy: u64,
}

#[derive(Debug, Default)]
struct Counters {
    requests: AtomicU64,
    previews: AtomicU64,
    refused: AtomicU64,
    unavailable: AtomicU64,
    busy: AtomicU64,
}

/// A token bucket: the tokens left and when they were counted.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    counted: Instant,
}

impl Bucket {
    fn full(burst: u32, now: Instant) -> Self {
        Self {
            tokens: f64::from(burst),
            counted: now,
        }
    }

    /// The tokens at `now`, one more every `refill_every`, at most `burst`.
    fn refilled(self, now: Instant, burst: u32, refill_every: Duration) -> f64 {
        let refill_seconds = refill_every.as_secs_f64().max(f64::MIN_POSITIVE);
        (self.tokens + now.saturating_duration_since(self.counted).as_secs_f64() / refill_seconds)
            .min(f64::from(burst))
    }

    /// Takes one token at `now`, or refuses.
    fn take(&mut self, now: Instant, burst: u32, refill_every: Duration) -> bool {
        let tokens = self.refilled(now, burst, refill_every);
        let allowed = tokens >= 1.0;
        *self = Self {
            tokens: if allowed { tokens - 1.0 } else { tokens },
            counted: now,
        };
        allowed
    }
}

/// Running previews per requester, and how many belong to requesters not established.
#[derive(Debug, Default)]
struct Places {
    running: HashMap<[u8; 32], usize>,
    unestablished: usize,
}

/// One running preview's place, given back when it ends.
struct Place<'a> {
    service: &'a PreviewService,
    requester: Requester,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut places = self
            .service
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = places.running.get_mut(&self.requester.key) {
            *held = held.saturating_sub(1);
            if *held == 0 {
                places.running.remove(&self.requester.key);
            }
        }
        if !self.requester.established {
            places.unestablished = places.unestablished.saturating_sub(1);
        }
    }
}

/// A built preview, before it is bounded into a response.
struct Built {
    title: Option<String>,
    description: Option<String>,
    site_name: Option<String>,
    thumbnail: Option<Vec<u8>>,
}

/// Builds link previews under the module doc's rules.
#[derive(Debug)]
pub struct PreviewService {
    fetcher: SafeFetcher,
    limits: PreviewLimits,
    buckets: Mutex<HashMap<[u8; 32], Bucket>>,
    global: Mutex<Bucket>,
    running: Semaphore,
    /// Running previews per requester, and those of requesters not established.
    places: Mutex<Places>,
    thumbnails: Arc<Semaphore>,
    counters: Counters,
}

impl PreviewService {
    pub fn new(config: PreviewConfig) -> Result<Self, FetchError> {
        Ok(Self {
            fetcher: SafeFetcher::new(config.fetch)?,
            limits: config.limits,
            buckets: Mutex::new(HashMap::new()),
            global: Mutex::new(Bucket::full(config.limits.global_burst, Instant::now())),
            running: Semaphore::new(config.limits.concurrency),
            places: Mutex::new(Places::default()),
            thumbnails: Arc::new(Semaphore::new(config.limits.thumbnail_concurrency)),
            counters: Counters::default(),
        })
    }

    /// The answer to `request` from a requester not established, kept under `key`.
    pub async fn preview(
        &self,
        key: [u8; 32],
        request: &LinkPreviewRequest,
    ) -> LinkPreviewResponse {
        self.preview_for(
            Requester {
                key,
                established: false,
            },
            request,
        )
        .await
    }

    /// The answer to `request` from `requester`.
    pub async fn preview_for(
        &self,
        requester: Requester,
        request: &LinkPreviewRequest,
    ) -> LinkPreviewResponse {
        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        let request_id = request.request_id;
        match self.answer(requester, request.url.as_str()).await {
            Ok(built) => {
                self.counters.previews.fetch_add(1, Ordering::Relaxed);
                LinkPreviewResponse {
                    version: WireVersion::new(),
                    request_id,
                    outcome: LinkPreviewOutcome::PREVIEW,
                    title: built.title.and_then(|text| BoundedString::new(text).ok()),
                    description: built
                        .description
                        .and_then(|text| BoundedString::new(text).ok()),
                    site_name: built
                        .site_name
                        .and_then(|text| BoundedString::new(text).ok()),
                    image: built
                        .thumbnail
                        .and_then(|bytes| BoundedBytes::new(bytes).ok()),
                    ext: OpaqueExtensions::default(),
                }
            }
            Err(outcome) => {
                let counter = match outcome {
                    LinkPreviewOutcome::REFUSED => &self.counters.refused,
                    LinkPreviewOutcome::BUSY => &self.counters.busy,
                    _ => &self.counters.unavailable,
                };
                counter.fetch_add(1, Ordering::Relaxed);
                LinkPreviewResponse::without_preview(request_id, outcome)
            }
        }
    }

    /// [`LinkPreviewOutcome::BUSY`] for `request`, counted, from a requester the caller does
    /// not serve; nothing is fetched and no bucket is spent.
    pub fn answer_busy(&self, request: &LinkPreviewRequest) -> LinkPreviewResponse {
        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        self.counters.busy.fetch_add(1, Ordering::Relaxed);
        LinkPreviewResponse::without_preview(request.request_id, LinkPreviewOutcome::BUSY)
    }

    /// The counts so far.
    #[must_use]
    pub fn counters(&self) -> PreviewCounters {
        PreviewCounters {
            requests: self.counters.requests.load(Ordering::Relaxed),
            previews: self.counters.previews.load(Ordering::Relaxed),
            refused: self.counters.refused.load(Ordering::Relaxed),
            unavailable: self.counters.unavailable.load(Ordering::Relaxed),
            busy: self.counters.busy.load(Ordering::Relaxed),
        }
    }

    async fn answer(&self, requester: Requester, url: &str) -> Result<Built, LinkPreviewOutcome> {
        // MBX-03: a url that cannot be fetched spends nothing shared.
        if !preview_url_is_valid(url) || Url::parse(url).is_err() {
            return Err(LinkPreviewOutcome::REFUSED);
        }
        let now = Instant::now();
        if !self.take_token(requester.key, now) || !self.take_global_token(now, requester) {
            return Err(LinkPreviewOutcome::BUSY);
        }
        let Some(_place) = self.take_place(requester) else {
            return Err(LinkPreviewOutcome::BUSY);
        };
        let Ok(_running) = self.running.try_acquire() else {
            return Err(LinkPreviewOutcome::BUSY);
        };
        tokio::time::timeout(self.limits.deadline, self.build(url))
            .await
            .unwrap_or(Err(LinkPreviewOutcome::UNAVAILABLE))
    }

    /// Takes one token from `node`'s bucket, or refuses.
    fn take_token(&self, node: [u8; 32], now: Instant) -> bool {
        let PreviewLimits {
            burst,
            refill_every,
            max_nodes,
            ..
        } = self.limits;
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        if !buckets.contains_key(&node) && buckets.len() >= max_nodes {
            // A full bucket is what a forgotten requester starts with again.
            let full = f64::from(burst);
            buckets.retain(|_, bucket| bucket.refilled(now, burst, refill_every) < full);
            if buckets.len() >= max_nodes {
                return false;
            }
        }
        buckets
            .entry(node)
            .or_insert(Bucket::full(burst, now))
            .take(now, burst, refill_every)
    }

    /// Takes one token from the bucket all requesters share, or refuses. A requester not
    /// established leaves half the burst for established ones.
    fn take_global_token(&self, now: Instant, requester: Requester) -> bool {
        let PreviewLimits {
            global_burst,
            global_refill_every,
            ..
        } = self.limits;
        let mut global = self.global.lock().unwrap_or_else(PoisonError::into_inner);
        let reserved = if requester.established {
            0.0
        } else {
            f64::from(global_burst / 2)
        };
        if global.refilled(now, global_burst, global_refill_every) - 1.0 < reserved {
            return false;
        }
        global.take(now, global_burst, global_refill_every)
    }

    /// Takes one of `requester`'s running places: at most [`REQUESTER_RUNNING`] for it, and
    /// half of [`PreviewLimits::concurrency`] for all requesters not established together.
    fn take_place(&self, requester: Requester) -> Option<Place<'_>> {
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        let held = places.running.get(&requester.key).copied().unwrap_or(0);
        let unestablished_cap = (self.limits.concurrency / 2).max(1);
        if held >= REQUESTER_RUNNING
            || (!requester.established && places.unestablished >= unestablished_cap)
        {
            return None;
        }
        *places.running.entry(requester.key).or_default() += 1;
        if !requester.established {
            places.unestablished += 1;
        }
        Some(Place {
            service: self,
            requester,
        })
    }

    async fn build(&self, url: &str) -> Result<Built, LinkPreviewOutcome> {
        let parsed = Url::parse(url).map_err(|_| LinkPreviewOutcome::REFUSED)?;
        let host = parsed
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host).to_owned());
        let mut oembed = None;
        if let Some(endpoint) = parse::oembed_endpoint(&parsed)
            && let Ok(bytes) = self.fetcher.fetch_json(endpoint.as_str()).await
        {
            oembed = parse::parse_oembed(&bytes, &endpoint);
        }
        let (metadata, image) = match oembed {
            Some(metadata) => (metadata, None),
            None => match self.fetcher.fetch_page(url).await.map_err(outcome)? {
                Page {
                    url: final_url,
                    body: PageBody::Html(bytes),
                } => (parse::parse_page(&bytes, &final_url), None),
                Page {
                    body: PageBody::Image(bytes),
                    ..
                } => (PageMetadata::default(), Some(bytes)),
            },
        };
        let image = match (image, metadata.image_url.as_deref()) {
            (Some(bytes), _) => Some(bytes),
            // An image that fails leaves the preview its text.
            (None, Some(image_url)) => self.fetcher.fetch_image(image_url).await.ok(),
            (None, None) => None,
        };
        let thumbnail = match image {
            Some(bytes) => self.thumbnail(bytes).await,
            None => None,
        };
        let clean =
            |text: Option<&str>, max: usize| text.and_then(|text| clean_preview_text(text, max));
        let title = clean(metadata.title.as_deref(), LINK_PREVIEW_TITLE_BYTES);
        let description = clean(
            metadata.description.as_deref(),
            LINK_PREVIEW_DESCRIPTION_BYTES,
        );
        if title.is_none() && description.is_none() && thumbnail.is_none() {
            return Err(LinkPreviewOutcome::UNAVAILABLE);
        }
        let site_name = clean(metadata.site_name.as_deref(), LINK_PREVIEW_SITE_NAME_BYTES)
            .or_else(|| clean(host.as_deref(), LINK_PREVIEW_SITE_NAME_BYTES));
        Ok(Built {
            title,
            description,
            site_name,
            thumbnail,
        })
    }

    /// `bytes` as a thumbnail, encoded on the blocking pool once a thumbnail place is free.
    async fn thumbnail(&self, bytes: Vec<u8>) -> Option<Vec<u8>> {
        let place = Arc::clone(&self.thumbnails).acquire_owned().await.ok()?;
        tokio::task::spawn_blocking(move || {
            // Held until the encode ends, even when the preview's deadline passed meanwhile.
            let _place = place;
            encode_thumbnail(&bytes)
        })
        .await
        .ok()?
        .ok()
    }
}

/// The answer a failed page fetch gives: a refused url is refused, anything else unavailable.
fn outcome(error: FetchError) -> LinkPreviewOutcome {
    if error.is_refusal() {
        LinkPreviewOutcome::REFUSED
    } else {
        LinkPreviewOutcome::UNAVAILABLE
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
