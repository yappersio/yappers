//! A code's independently replicated records form one authenticated sealed ticket.
//!
//! Anyone holding a code can write its records (`hub_crypto::short_code`, "Replay,
//! retirement and who may write a code's records"), so the records a relay hands back are
//! ranked by what they prove, not by their packet time, which any holder and any wrong clock
//! sets: a retirement ([`ShortTicketKind::Retired`]) that opens beats any other ticket and
//! reads as no record; else a ticket that opens beats any that does not, and among those
//! that open the one signed last (the latest signed expiry) wins. The packet time only
//! breaks a tie, so a packet dated in the future wins nothing unless it opens.
use super::*;
use hub_crypto::{
    OpenedShortTicket, PermanentCode, SHORT_CODE_MAX_CHUNKS, ShortCodeError, ShortCodeRecords,
    ShortTicketKind, open_permanent_ticket, open_short_ticket, short_ticket_chunk_count,
};
use zeroize::Zeroizing;

/// The two existing lookup families keep their own keys and publisher binding.
pub enum ShortCodeLookup<'a> {
    /// A short code's record keys for one record day (a resolver's: today's).
    Short(&'a ShortCodeRecords),
    /// A pairing code has an independent publisher-side session deadline.
    Pairing(&'a ShortCodeRecords),
    Permanent(&'a PermanentCode),
}
impl ShortCodeLookup<'_> {
    fn seed(&self, index: u8) -> Zeroizing<[u8; 32]> {
        match self {
            Self::Short(code) | Self::Pairing(code) => code.record_seed(index),
            Self::Permanent(code) => code.record_seed(index),
        }
    }
    fn open(
        &self,
        chunks: &[Vec<u8>],
        now: u64,
    ) -> Result<OpenedShortTicket, ShortCodeLookupError> {
        Ok(match self {
            Self::Short(code) => open_short_ticket(code, chunks, now)?,
            Self::Pairing(code) => {
                // Only the signed ticket's expiry gets grace. Keep the real clock for
                // packet timestamps and record days. Apply it to retirements too so a
                // replica still holding the old code cannot outrank a retirement.
                let ticket = open_short_ticket(
                    code,
                    chunks,
                    now.saturating_sub(hub_core::limits::ALLOWED_CLOCK_SKEW_MS),
                )?;
                if !matches!(
                    ticket.kind,
                    ShortTicketKind::Pairing | ShortTicketKind::Retired
                ) {
                    return Err(ShortCodeLookupError::NotFound);
                }
                ticket
            }
            Self::Permanent(code) => open_permanent_ticket(code, chunks, now)?,
        })
    }
}

/// Transport absence and the existing cryptographic failures remain distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeLookupError {
    #[error("no record stands under this code")]
    NotFound,
    /// A signed retirement is final across record days. The caller reports
    /// it as not found without trying an earlier day's live ticket.
    #[error("the publisher retired this short code")]
    RetiredShortCode,
    #[error(transparent)]
    Registry(#[from] ShortCodeRegistryError),
    #[error(transparent)]
    Ticket(#[from] ShortCodeError),
}

pub(super) async fn single<R: ShortCodeRegistry + ?Sized>(
    registry: &R,
    code: ShortCodeLookup<'_>,
    now: u64,
) -> Result<OpenedShortTicket, ShortCodeLookupError> {
    let first = registry
        .resolve(&code.seed(0))
        .await?
        .ok_or(ShortCodeLookupError::NotFound)?;
    let count = short_ticket_chunk_count(&first)?;
    let mut chunks = vec![first];
    for index in 1..count {
        chunks.push(
            registry
                .resolve(&code.seed(index as u8))
                .await?
                .ok_or(ShortCodeLookupError::NotFound)?,
        );
    }
    settle(&code, code.open(&chunks, now))
}

/// Only short codes have other record days a resolver could try.
fn settle(
    code: &ShortCodeLookup<'_>,
    ticket: Result<OpenedShortTicket, ShortCodeLookupError>,
) -> Result<OpenedShortTicket, ShortCodeLookupError> {
    match ticket {
        Ok(opened) if opened.kind == ShortTicketKind::Retired => Err(match code {
            ShortCodeLookup::Short(_) | ShortCodeLookup::Pairing(_) => {
                ShortCodeLookupError::RetiredShortCode
            }
            ShortCodeLookup::Permanent(_) => ShortCodeLookupError::NotFound,
        }),
        other => other,
    }
}

struct Candidate {
    head: SignedPacket,
    ticket: Result<OpenedShortTicket, ShortCodeLookupError>,
}

fn candidate<'a>(
    packets: impl Iterator<Item = Option<&'a SignedPacket>>,
    code: &ShortCodeLookup<'_>,
    now: u64,
) -> Option<Candidate> {
    let mut packets = packets;
    let head = packets.next()??;
    let first = short_code_payload(head).ok()?;
    let count = short_ticket_chunk_count(&first).ok()?;
    let mut chunks = vec![first];
    for packet in packets.take(count - 1) {
        chunks.push(short_code_payload(packet?).ok()?);
    }
    if chunks.len() != count {
        return None;
    }
    Some(Candidate {
        head: head.clone(),
        ticket: code.open(&chunks, now),
    })
}

fn consider(
    best: &mut Option<Candidate>,
    failure: &mut ShortCodeLookupError,
    next: Option<Candidate>,
) {
    let Some(next) = next else { return };
    if matches!(
        next.ticket,
        Err(ShortCodeLookupError::Ticket(ShortCodeError::Unreadable))
    ) {
        *failure = ShortCodeError::Unreadable.into();
    } else if best.as_ref().is_none_or(|old| beats(&next, old)) {
        *best = Some(next);
    }
}

/// Whether `next` outranks `old` (see the module doc): an opened retirement
/// beats any other opened ticket; an opened ticket beats one that did not
/// open; between two opened ones of the same rank the later signed expiry
/// wins, the newer packet on a tie; between two that did not open, the newer
/// packet.
fn beats(next: &Candidate, old: &Candidate) -> bool {
    let retired = |ticket: &OpenedShortTicket| ticket.kind == ShortTicketKind::Retired;
    match (&next.ticket, &old.ticket) {
        (Ok(_), Err(_)) => true,
        (Err(_), Ok(_)) => false,
        (Ok(new), Ok(kept)) if retired(new) != retired(kept) => retired(new),
        (Ok(new), Ok(kept)) => match new.expires_at_ms.cmp(&kept.expires_at_ms) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => next.head.more_recent_than(&old.head),
        },
        (Err(_), Err(_)) => next.head.more_recent_than(&old.head),
    }
}

fn record(
    packets: &mut [Vec<Option<SignedPacket>>],
    required: &mut usize,
    source: usize,
    index: usize,
    key: iroh::PublicKey,
    answer: Result<Option<SignedPacket>, ShortCodeRegistryError>,
    now: u64,
) -> Result<bool, ShortCodeLookupError> {
    let Some(packet) = answer? else {
        return Ok(false);
    };
    if packet.public_key() != key {
        return Err(ShortCodeRegistryError::Corrupt.into());
    }
    // A packet dated past the allowed skew is ignored, by whichever relay
    // holds it: a code holder can write one under any record key, and it must
    // not pin the record or outrank a valid ticket elsewhere.
    if !packet_timestamp_acceptable(&packet, now) {
        return Ok(false);
    }
    let payload = short_code_payload(&packet)?;
    if index == 0 {
        *required = (*required).max(short_ticket_chunk_count(&payload)?);
    }
    packets[source][index] = Some(packet);
    Ok(true)
}

pub(super) async fn replicas(
    registry: &PkarrShortCodeRegistry,
    code: ShortCodeLookup<'_>,
    now: u64,
) -> Result<OpenedShortTicket, ShortCodeLookupError> {
    let deadline = Instant::now() + SHORT_CODE_REGISTRY_TIMEOUT;
    let mut grace = None;
    let mut pending = FuturesUnordered::new();
    let mut packets: Vec<Vec<Option<SignedPacket>>> =
        vec![vec![None; SHORT_CODE_MAX_CHUNKS]; registry.relays.len()];
    let mut requested = 0;
    let mut required = 1;
    let mut best = None;
    let mut failure = ShortCodeLookupError::NotFound;
    loop {
        for index in requested..required {
            for (source, relay) in registry.relays.iter().enumerate() {
                let key = record_key(&code.seed(index as u8));
                pending.push(async move { (source, index, key, relay.resolve(key).await) });
            }
        }
        requested = required;
        let newer = best.as_ref().is_some_and(|best: &Candidate| {
            packets
                .iter()
                .filter_map(|row| row[0].as_ref())
                .any(|head| head.more_recent_than(&best.head))
        });
        let until = if newer {
            deadline
        } else {
            grace.map_or(deadline, |grace: Instant| grace.min(deadline))
        };
        let answer = match tokio::time::timeout_at(until, pending.next()).await {
            Ok(Some(answer)) => answer,
            Ok(None) => break,
            Err(_) => {
                if best.is_none() {
                    failure = ShortCodeRegistryError::Unreachable.into();
                }
                break;
            }
        };
        let (source, index, key, answer) = answer;
        match record(&mut packets, &mut required, source, index, key, answer, now) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) => {
                if matches!(failure, ShortCodeLookupError::NotFound)
                    || !matches!(
                        error,
                        ShortCodeLookupError::Registry(ShortCodeRegistryError::Unreachable)
                    )
                {
                    failure = error;
                }
                continue;
            }
        }
        consider(
            &mut best,
            &mut failure,
            candidate(packets[source].iter().map(Option::as_ref), &code, now),
        );
        let merged = (0..required).map(|index| {
            packets
                .iter()
                .filter_map(|row| row[index].as_ref())
                .reduce(|old, new| if new.more_recent_than(old) { new } else { old })
        });
        consider(&mut best, &mut failure, candidate(merged, &code, now));
        if best.is_some() {
            grace.get_or_insert_with(|| Instant::now() + RESOLVE_GRACE);
        }
    }
    settle(&code, best.map_or(Err(failure), |best| best.ticket))
}
