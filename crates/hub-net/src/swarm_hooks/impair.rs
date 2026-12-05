//! Test-only network impairment for the bot swarm's intensive run
//! (`apps/yappers-swarm --intensive`): latency, jitter, loss bursts and a
//! bandwidth cap, applied in process at the hub's own send points. Off until
//! the swarm sets a profile ([`set_impairment`]); a build with the
//! `swarm-hooks` feature behaves as one without until then.
//!
//! This is not a packet shaper: iroh owns its sockets, so the hooks sit where
//! the hub hands data to QUIC.
//!
//! - **Voice datagrams** ([`datagram_fate`], `voice_link::transport`): each
//!   one is dropped by a two-state (Gilbert-Elliott) loss model, dropped by a
//!   token-bucket policer over the bandwidth cap, or sent after the profile's
//!   delay plus a uniform jitter (which reorders them, as a jittery path
//!   does).
//! - **Reliable exchanges** ([`impair_reliable`]: every stream a
//!   `HubConnection` opens, every friend packet, every Space gossip and ops
//!   frame): waited the delay plus jitter; with the loss probability, a
//!   retransmission penalty on top (QUIC retransmits a lost packet after
//!   about one probe timeout, so loss on a reliable stream reads as delay).
//!
//! Attachment bandwidth uses the separate download throttle
//! (`super::set_attachment_throttle`).

use std::{
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// One impairment profile; every field zero is no impairment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Impairment {
    /// Added one-way delay, in ms.
    pub delay_ms: u64,
    /// Uniform extra delay in `0..=jitter_ms`.
    pub jitter_ms: u64,
    /// Long-run loss share, in percent (0-100).
    pub loss_pct: f64,
    /// Mean length of a loss burst, in datagrams (1: independent losses).
    pub loss_burst: u32,
    /// Datagram bandwidth cap in kbit/s (0: none).
    pub rate_kbps: u64,
}

impl Impairment {
    fn is_off(&self) -> bool {
        self.delay_ms == 0 && self.jitter_ms == 0 && self.loss_pct <= 0.0 && self.rate_kbps == 0
    }
}

/// What the impairment did so far in this process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImpairCounters {
    pub datagrams_seen: u64,
    pub datagrams_dropped: u64,
    pub datagrams_policed: u64,
    pub datagrams_delayed: u64,
    pub reliable_delayed: u64,
    pub reliable_penalties: u64,
    pub reliable_delay_ms: u64,
}

/// What to do with one datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatagramFate {
    Send,
    Drop,
    Delay(Duration),
}

struct State {
    profile: Impairment,
    rng: u64,
    in_burst: bool,
    tokens: f64,
    refilled: Instant,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static SEEN: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static POLICED: AtomicU64 = AtomicU64::new(0);
static DELAYED: AtomicU64 = AtomicU64::new(0);
static RELIABLE: AtomicU64 = AtomicU64::new(0);
static PENALTIES: AtomicU64 = AtomicU64::new(0);
static RELIABLE_MS: AtomicU64 = AtomicU64::new(0);

/// Sets this process's impairment; `None` (or an all-zero profile) turns it
/// off.
pub fn set_impairment(profile: Option<Impairment>) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9e37_79b9, |time| time.as_nanos() as u64)
        | 1;
    *STATE.lock().unwrap_or_else(PoisonError::into_inner) = profile
        .filter(|profile| !profile.is_off())
        .map(|profile| State {
            profile,
            rng: seed,
            in_burst: false,
            tokens: bucket_capacity(profile.rate_kbps),
            refilled: Instant::now(),
        });
}

/// The profile in force, if any.
#[must_use]
pub fn impairment() -> Option<Impairment> {
    STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|state| state.profile)
}

#[must_use]
pub fn impair_counters() -> ImpairCounters {
    ImpairCounters {
        datagrams_seen: SEEN.load(Ordering::Acquire),
        datagrams_dropped: DROPPED.load(Ordering::Acquire),
        datagrams_policed: POLICED.load(Ordering::Acquire),
        datagrams_delayed: DELAYED.load(Ordering::Acquire),
        reliable_delayed: RELIABLE.load(Ordering::Acquire),
        reliable_penalties: PENALTIES.load(Ordering::Acquire),
        reliable_delay_ms: RELIABLE_MS.load(Ordering::Acquire),
    }
}

/// A quarter second of the cap, at least two full datagrams.
#[allow(clippy::cast_precision_loss)]
fn bucket_capacity(rate_kbps: u64) -> f64 {
    (rate_kbps as f64 * 1000.0 / 8.0 / 4.0).max(2_400.0)
}

impl State {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    #[allow(clippy::cast_precision_loss)]
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn jittered(&mut self) -> u64 {
        let jitter = self.profile.jitter_ms;
        self.profile.delay_ms
            + if jitter == 0 {
                0
            } else {
                self.next() % (jitter + 1)
            }
    }

    /// The Gilbert-Elliott step: in a burst every datagram is lost; a burst
    /// ends with 1/burst and starts so the long-run loss is `loss_pct`.
    fn lost(&mut self) -> bool {
        let loss = (self.profile.loss_pct / 100.0).clamp(0.0, 0.95);
        if loss <= 0.0 {
            return false;
        }
        let burst = f64::from(self.profile.loss_burst.max(1));
        let leave = 1.0 / burst;
        let enter = (loss * leave / (1.0 - loss)).min(1.0);
        let draw = self.unit();
        self.in_burst = if self.in_burst {
            draw >= leave
        } else {
            draw < enter
        };
        self.in_burst
    }

    #[allow(clippy::cast_precision_loss)]
    fn policed(&mut self, len: usize) -> bool {
        let rate = self.profile.rate_kbps;
        if rate == 0 {
            return false;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.refilled).as_secs_f64();
        self.refilled = now;
        self.tokens =
            (self.tokens + elapsed * rate as f64 * 1000.0 / 8.0).min(bucket_capacity(rate));
        if self.tokens < len as f64 {
            return true;
        }
        self.tokens -= len as f64;
        false
    }
}

/// The fate of one outgoing datagram of `len` bytes.
#[must_use]
pub fn datagram_fate(len: usize) -> DatagramFate {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = guard.as_mut() else {
        return DatagramFate::Send;
    };
    SEEN.fetch_add(1, Ordering::AcqRel);
    if state.lost() {
        DROPPED.fetch_add(1, Ordering::AcqRel);
        return DatagramFate::Drop;
    }
    if state.policed(len) {
        POLICED.fetch_add(1, Ordering::AcqRel);
        return DatagramFate::Drop;
    }
    let delay = state.jittered();
    if delay == 0 {
        DatagramFate::Send
    } else {
        DELAYED.fetch_add(1, Ordering::AcqRel);
        DatagramFate::Delay(Duration::from_millis(delay))
    }
}

/// The wait before one reliable exchange or frame; zero when unimpaired.
#[must_use]
pub fn reliable_wait() -> Duration {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = guard.as_mut() else {
        return Duration::ZERO;
    };
    let mut wait = state.jittered();
    let loss = (state.profile.loss_pct / 100.0).clamp(0.0, 0.95);
    if loss > 0.0 && state.unit() < loss {
        // About one probe timeout: twice the path's delay, 200 ms at least.
        wait += (state.profile.delay_ms * 2).max(200);
        PENALTIES.fetch_add(1, Ordering::AcqRel);
    }
    if wait > 0 {
        RELIABLE.fetch_add(1, Ordering::AcqRel);
        RELIABLE_MS.fetch_add(wait, Ordering::AcqRel);
    }
    Duration::from_millis(wait)
}

/// Waits [`reliable_wait`].
pub async fn impair_reliable() {
    let wait = reliable_wait();
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test touches the process-wide profile, so the cases run in order.
    #[test]
    fn profiles_drop_police_and_delay_as_configured() {
        set_impairment(None);
        assert_eq!(datagram_fate(100), DatagramFate::Send);
        assert_eq!(reliable_wait(), Duration::ZERO);

        set_impairment(Some(Impairment {
            loss_pct: 20.0,
            loss_burst: 4,
            ..Impairment::default()
        }));
        let dropped = (0..20_000)
            .filter(|_| datagram_fate(100) == DatagramFate::Drop)
            .count();
        assert!(
            (3_000..5_000).contains(&dropped),
            "about 20% of 20000 lost, got {dropped}"
        );

        set_impairment(Some(Impairment {
            delay_ms: 50,
            jitter_ms: 30,
            ..Impairment::default()
        }));
        for _ in 0..200 {
            match datagram_fate(100) {
                DatagramFate::Delay(wait) => {
                    assert!((50..=80).contains(&u64::try_from(wait.as_millis()).unwrap()));
                }
                other => panic!("expected a delay, got {other:?}"),
            }
        }

        set_impairment(Some(Impairment {
            rate_kbps: 64,
            ..Impairment::default()
        }));
        // 64 kbit/s is 8000 B/s: a burst of 100 datagrams of 1000 B at once
        // passes the bucket (2400 B) and polices the rest.
        let sent = (0..100)
            .filter(|_| datagram_fate(1_000) == DatagramFate::Send)
            .count();
        assert!(sent <= 3, "the cap let {sent} through");

        set_impairment(Some(Impairment::default()));
        assert_eq!(impairment(), None, "an all-zero profile is off");
        set_impairment(None);
    }
}
