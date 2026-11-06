//! A code's independently replicated records form one authenticated sealed ticket.
use super::*;
use hub_crypto::{
    OpenedShortTicket, PermanentCode, SHORT_CODE_MAX_CHUNKS, ShortCode, ShortCodeError,
    is_retired_code_record, open_permanent_ticket, open_short_ticket, short_ticket_chunk_count,
};
use zeroize::Zeroizing;

/// The two existing lookup families keep their own keys and publisher binding.
pub enum ShortCodeLookup<'a> {
    Short(&'a ShortCode),
    Permanent(&'a PermanentCode),
}
impl ShortCodeLookup<'_> {
    fn seed(&self, index: u8) -> Zeroizing<[u8; 32]> {
        match self {
            Self::Short(code) => code.record_seed(index),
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
            Self::Permanent(code) => open_permanent_ticket(code, chunks, now)?,
        })
    }
}

/// Transport absence and the existing cryptographic failures remain distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeLookupError {
    #[error("no record stands under this code")]
    NotFound,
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
    if is_retired_code_record(&first) {
        return Err(ShortCodeLookupError::NotFound);
    }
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
    code.open(&chunks, now)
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
    // A retired code's record stands as no record, and still wins over an
    // older ticket another relay holds.
    if is_retired_code_record(&first) {
        return Some(Candidate {
            head: head.clone(),
            ticket: Err(ShortCodeLookupError::NotFound),
        });
    }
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
    } else if best
        .as_ref()
        .is_none_or(|old| next.head.more_recent_than(&old.head))
    {
        *best = Some(next);
    }
}

fn record(
    packets: &mut [Vec<Option<SignedPacket>>],
    required: &mut usize,
    source: usize,
    index: usize,
    key: iroh::PublicKey,
    answer: Result<Option<SignedPacket>, ShortCodeRegistryError>,
) -> Result<bool, ShortCodeLookupError> {
    let Some(packet) = answer? else {
        return Ok(false);
    };
    if packet.public_key() != key {
        return Err(ShortCodeRegistryError::Corrupt.into());
    }
    let payload = short_code_payload(&packet)?;
    if index == 0 && !is_retired_code_record(&payload) {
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
        match record(&mut packets, &mut required, source, index, key, answer) {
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
    best.map_or(Err(failure), |best| best.ticket)
}
