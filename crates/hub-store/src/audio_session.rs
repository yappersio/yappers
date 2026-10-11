//! Durable control-plane index for live-audio sessions.
//!
//! # Retention
//!
//! A row is kept while any control for its session can still reach the store, and no longer:
//! until [`AudioSessionRecord::retention_horizon_ms`]. Every control the store admits for a
//! session -- the offer, an accept, a reject or a stop -- is created no later than the latest
//! of the offer's expiry, the accepted deadline and the row's last update, and expires at most
//! [`AUDIO_CONTROL_TTL_MS`] after it; the inbox refuses a control whose `expires_at_ms` is not
//! after its own clock. So past that bound no packet ever signed for the session can reach the
//! store again, and the row guards nothing: a replay is refused as expired before it gets
//! here. [`ALLOWED_CLOCK_SKEW_MS`] more keeps the row while this device's clock may still be
//! set back by up to the allowance.
//!
//! A control for a session whose row is past its horizon finds no row, as if it was dropped.
//! A new session drops every row past its horizon before it counts the table, so the quotas
//! count only sessions inside their horizon: those still active and the recently ended ones
//! that still fence their controls.
//!
//! The live-audio responder takes a session id without a row for a DM call ring
//! (`hub-app`'s `audio_runtime`). A dropped id gains nothing there: a ring is admitted on its
//! own terms, the same as under any fresh id the caller could pick.

use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE, AudioAccept, AudioOffer, AudioParticipant, AudioReject,
        AudioSessionContext, AudioStop,
    },
    ids::{AccountId, AudioSessionId, CapabilityId, PacketId},
    limits::{ALLOWED_CLOCK_SKEW_MS, AUDIO_CONTROL_TTL_MS},
    packet::PacketEnvelope,
    wire::{AudioRejectReason, AudioStopReason, PacketKind, PayloadClass},
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const KEY_BYTES: usize = AccountId::BYTE_LEN + AudioSessionId::BYTE_LEN;
const CHECKSUM_BYTES: usize = 32;
const MAX_RECORD_BYTES: usize = 4 * 1024;

/// The most sessions inside their retention horizon the table holds, for all accounts and peers.
pub const MAX_AUDIO_SESSION_RECORDS: usize = 4_096;
/// The most sessions inside their retention horizon one local account holds with one peer, so
/// one contact's recent sessions cannot take the whole table.
pub const MAX_AUDIO_SESSION_RECORDS_PER_PEER: usize = MAX_AUDIO_SESSION_RECORDS / 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioSessionRole {
    Offerer,
    Answerer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioSessionState {
    Offered,
    Accepted,
    Rejected,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionAcceptance {
    pub packet_id: PacketId,
    pub selected_bitrate_bps: u32,
    pub admission_capability_id: CapabilityId,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionRejection {
    pub packet_id: PacketId,
    pub actor: AudioParticipant,
    pub reason: AudioRejectReason,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionStop {
    pub packet_id: PacketId,
    pub actor: AudioParticipant,
    pub reason: AudioStopReason,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Minimal durable state. Raw controls, admission secrets, media, and reports are never stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionRecord {
    pub local_account_id: AccountId,
    pub session_id: AudioSessionId,
    pub role: AudioSessionRole,
    pub state: AudioSessionState,
    pub context: AudioSessionContext,
    pub offer_packet_id: PacketId,
    pub acceptance: Option<AudioSessionAcceptance>,
    pub rejection: Option<AudioSessionRejection>,
    pub stop: Option<AudioSessionStop>,
    pub created_at_ms: u64,
    pub offer_expires_at_ms: u64,
    pub updated_at_ms: u64,
    pub deadline_ms: Option<u64>,
}

impl AudioSessionRecord {
    /// The local time from which this row guards nothing and is dropped (see the module doc's
    /// "Retention"): no control for the session can still be admitted, so no replay of one
    /// needs the row.
    #[must_use]
    pub fn retention_horizon_ms(&self) -> u64 {
        self.offer_expires_at_ms
            .max(self.deadline_ms.unwrap_or(0))
            .max(self.updated_at_ms)
            .saturating_add(AUDIO_CONTROL_TTL_MS)
            .saturating_add(ALLOWED_CLOCK_SKEW_MS)
    }

    /// The other participant's account.
    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        match self.role {
            AudioSessionRole::Offerer => self.context.answerer.account_id,
            AudioSessionRole::Answerer => self.context.offerer.account_id,
        }
    }
}

pub struct AudioSessionRepository<'store> {
    store: &'store Store,
}

impl<'store> AudioSessionRepository<'store> {
    #[must_use]
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn get(
        &self,
        local_account_id: AccountId,
        session_id: AudioSessionId,
    ) -> Result<Option<AudioSessionRecord>, AudioSessionStoreError> {
        validate_key_parts(local_account_id, session_id)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::AUDIO_SESSIONS)
            .map_err(StoreError::from)?;
        let key = key(local_account_id, session_id);
        table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_and_validate(key.as_slice(), value.value()))
            .transpose()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AudioSessionWriteOutcome {
    Inserted,
    Updated,
    Unchanged,
}

#[derive(Clone, Copy, Debug)]
pub enum AudioControl<'control> {
    Offer(&'control AudioOffer),
    Accept(&'control AudioAccept),
    Reject(&'control AudioReject),
    Stop(&'control AudioStop),
}

impl AudioControl<'_> {
    pub(crate) const fn expires_at_ms(self) -> u64 {
        match self {
            Self::Offer(value) => value.expires_at_ms,
            Self::Accept(value) => value.expires_at_ms,
            Self::Reject(value) => value.expires_at_ms,
            Self::Stop(value) => value.expires_at_ms,
        }
    }

    const fn session_id(self) -> AudioSessionId {
        match self {
            Self::Offer(value) => value.context.session_id,
            Self::Accept(value) => value.context.session_id,
            Self::Reject(value) => value.context.session_id,
            Self::Stop(value) => value.context.session_id,
        }
    }
}

/// Records one control. `now_ms` is this device's clock: the receiving device's for an inbound
/// control, the authoring device's own stamp for one it sends. It only decides which rows are
/// past their retention horizon (see the module doc).
pub(crate) fn record_control_in_write(
    write: &WriteTransaction,
    local_account_id: AccountId,
    envelope: &PacketEnvelope,
    control: AudioControl<'_>,
    now_ms: u64,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    drop_if_past_horizon(write, local_account_id, control.session_id(), now_ms)?;
    match control {
        AudioControl::Offer(value) => {
            record_offer(write, local_account_id, envelope, value, now_ms)
        }
        AudioControl::Accept(value) => accept(write, local_account_id, envelope, value),
        AudioControl::Reject(value) => reject(write, local_account_id, envelope, value),
        AudioControl::Stop(value) => stop(write, local_account_id, envelope, value),
    }
}

/// Drops this session's row when it is past its retention horizon, so a control finds the same
/// state whether or not a new session already swept the row away.
fn drop_if_past_horizon(
    write: &WriteTransaction,
    local_account_id: AccountId,
    session_id: AudioSessionId,
    now_ms: u64,
) -> Result<(), AudioSessionStoreError> {
    let key = key(local_account_id, session_id);
    let mut table = write
        .open_table(schema::AUDIO_SESSIONS)
        .map_err(StoreError::from)?;
    let past_horizon = match table.get(key.as_slice()).map_err(StoreError::from)? {
        Some(value) => {
            decode_and_validate(key.as_slice(), value.value())?.retention_horizon_ms() <= now_ms
        }
        None => false,
    };
    if past_horizon {
        table.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    Ok(())
}

/// Makes room for `record`, a new session: drops every row past its retention horizon, then
/// refuses while the table, or the sessions of `record`'s account with its peer, are at their
/// cap. Below the per-peer cap no peer can reach it and the table is far from full, so the
/// sweep, which reads every row, runs only from there.
fn make_room(
    table: &mut redb::Table<&[u8], &[u8]>,
    record: &AudioSessionRecord,
    now_ms: u64,
) -> Result<(), AudioSessionStoreError> {
    let count = usize::try_from(table.len().map_err(StoreError::from)?)
        .map_err(|_| AudioSessionStoreError::RecordQuotaExceeded)?;
    if count < MAX_AUDIO_SESSION_RECORDS_PER_PEER {
        return Ok(());
    }
    let peer_account_id = record.peer_account_id();
    let mut past_horizon = Vec::new();
    let mut peer_sessions = 0_usize;
    for row in table.iter().map_err(StoreError::from)? {
        let (stored_key, value) = row.map_err(StoreError::from)?;
        let existing = decode_and_validate(stored_key.value(), value.value())?;
        if existing.retention_horizon_ms() <= now_ms {
            past_horizon.push(record_key(&existing));
        } else if existing.local_account_id == record.local_account_id
            && existing.peer_account_id() == peer_account_id
        {
            peer_sessions += 1;
        }
    }
    for stored_key in &past_horizon {
        table
            .remove(stored_key.as_slice())
            .map_err(StoreError::from)?;
    }
    if peer_sessions >= MAX_AUDIO_SESSION_RECORDS_PER_PEER
        || count - past_horizon.len() >= MAX_AUDIO_SESSION_RECORDS
    {
        return Err(AudioSessionStoreError::RecordQuotaExceeded);
    }
    Ok(())
}

fn record_offer(
    write: &WriteTransaction,
    local_account_id: AccountId,
    envelope: &PacketEnvelope,
    offer: &AudioOffer,
    now_ms: u64,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    offer
        .validate_shape()
        .map_err(|_| AudioSessionStoreError::InvalidControl)?;
    validate_offer_envelope(envelope, offer)?;
    let record = AudioSessionRecord {
        local_account_id,
        session_id: offer.context.session_id,
        role: role_for(local_account_id, offer.context)?,
        state: AudioSessionState::Offered,
        context: offer.context,
        offer_packet_id: envelope.packet_id,
        acceptance: None,
        rejection: None,
        stop: None,
        created_at_ms: offer.created_at_ms,
        offer_expires_at_ms: offer.expires_at_ms,
        updated_at_ms: offer.created_at_ms,
        deadline_ms: None,
    };
    validate_record(&record)?;
    let key = record_key(&record);
    let mut table = write
        .open_table(schema::AUDIO_SESSIONS)
        .map_err(StoreError::from)?;
    if let Some(value) = table.get(key.as_slice()).map_err(StoreError::from)? {
        let existing = decode_and_validate(key.as_slice(), value.value())?;
        drop(value);
        if existing == record {
            return Ok(AudioSessionWriteOutcome::Unchanged);
        }
        return Err(AudioSessionStoreError::Conflict);
    }
    let encoded = encode(&record)?;
    make_room(&mut table, &record, now_ms)?;
    table
        .insert(key.as_slice(), encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(AudioSessionWriteOutcome::Inserted)
}

fn accept(
    write: &WriteTransaction,
    local_account_id: AccountId,
    envelope: &PacketEnvelope,
    accept: &AudioAccept,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    accept
        .validate_shape()
        .map_err(|_| AudioSessionStoreError::InvalidControl)?;
    validate_control_envelope(envelope, AUDIO_ACCEPT_CONTENT_TYPE, *accept)?;
    let key = key(local_account_id, accept.context.session_id);
    let mut table = write
        .open_table(schema::AUDIO_SESSIONS)
        .map_err(StoreError::from)?;
    let Some(value) = table.get(key.as_slice()).map_err(StoreError::from)? else {
        return Err(AudioSessionStoreError::MissingSession);
    };
    let mut record = decode_and_validate(key.as_slice(), value.value())?;
    drop(value);
    validate_follow_up(&record, envelope, accept.context, accept.offer_packet_id)?;
    if envelope.from_account != accept.context.answerer.account_id
        || envelope.to_account != accept.context.offerer.account_id
        || !participant_matches_envelope(accept.context.answerer, envelope)
    {
        return Err(AudioSessionStoreError::EnvelopeMismatch);
    }
    let candidate = AudioSessionAcceptance {
        packet_id: envelope.packet_id,
        selected_bitrate_bps: accept.selected_bitrate_bps,
        admission_capability_id: accept.admission_capability_id(),
        created_at_ms: accept.created_at_ms,
        expires_at_ms: accept.expires_at_ms,
    };
    if record.acceptance == Some(candidate) {
        return Ok(AudioSessionWriteOutcome::Unchanged);
    }
    if record.acceptance.is_some() {
        return Err(AudioSessionStoreError::Conflict);
    }
    require_offered_transition(&record, accept.created_at_ms)?;
    let deadline_ms = accept
        .created_at_ms
        .checked_add(record.context.max_duration_ms)
        .ok_or(AudioSessionStoreError::ClockOverflow)?;
    record.state = AudioSessionState::Accepted;
    record.acceptance = Some(candidate);
    record.updated_at_ms = accept.created_at_ms;
    record.deadline_ms = Some(deadline_ms);
    persist(&mut table, key.as_slice(), &record)?;
    Ok(AudioSessionWriteOutcome::Updated)
}

fn reject(
    write: &WriteTransaction,
    local_account_id: AccountId,
    envelope: &PacketEnvelope,
    reject: &AudioReject,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    reject
        .validate_shape()
        .map_err(|_| AudioSessionStoreError::InvalidControl)?;
    validate_control_envelope(envelope, AUDIO_REJECT_CONTENT_TYPE, *reject)?;
    let key = key(local_account_id, reject.context.session_id);
    let mut table = write
        .open_table(schema::AUDIO_SESSIONS)
        .map_err(StoreError::from)?;
    let Some(value) = table.get(key.as_slice()).map_err(StoreError::from)? else {
        return Err(AudioSessionStoreError::MissingSession);
    };
    let mut record = decode_and_validate(key.as_slice(), value.value())?;
    drop(value);
    validate_follow_up(&record, envelope, reject.context, reject.offer_packet_id)?;
    if envelope.from_account != reject.context.answerer.account_id
        || envelope.to_account != reject.context.offerer.account_id
        || !participant_matches_envelope(reject.actor, envelope)
    {
        return Err(AudioSessionStoreError::EnvelopeMismatch);
    }
    let candidate = AudioSessionRejection {
        packet_id: envelope.packet_id,
        actor: reject.actor,
        reason: reject.reason,
        created_at_ms: reject.created_at_ms,
        expires_at_ms: reject.expires_at_ms,
    };
    if record.rejection == Some(candidate) {
        return Ok(AudioSessionWriteOutcome::Unchanged);
    }
    if record.rejection.is_some() {
        return Err(AudioSessionStoreError::Conflict);
    }
    require_offered_transition(&record, reject.created_at_ms)?;
    record.state = AudioSessionState::Rejected;
    record.rejection = Some(candidate);
    record.updated_at_ms = reject.created_at_ms;
    persist(&mut table, key.as_slice(), &record)?;
    Ok(AudioSessionWriteOutcome::Updated)
}

fn stop(
    write: &WriteTransaction,
    local_account_id: AccountId,
    envelope: &PacketEnvelope,
    stop: &AudioStop,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    stop.validate_shape()
        .map_err(|_| AudioSessionStoreError::InvalidControl)?;
    validate_control_envelope(envelope, AUDIO_STOP_CONTENT_TYPE, *stop)?;
    let key = key(local_account_id, stop.context.session_id);
    let mut table = write
        .open_table(schema::AUDIO_SESSIONS)
        .map_err(StoreError::from)?;
    let Some(value) = table.get(key.as_slice()).map_err(StoreError::from)? else {
        return Err(AudioSessionStoreError::MissingSession);
    };
    let mut record = decode_and_validate(key.as_slice(), value.value())?;
    drop(value);
    validate_follow_up(&record, envelope, stop.context, stop.offer_packet_id)?;
    if !participant_matches_envelope(stop.actor, envelope)
        || envelope.to_account
            != if stop.actor == stop.context.offerer {
                stop.context.answerer.account_id
            } else {
                stop.context.offerer.account_id
            }
    {
        return Err(AudioSessionStoreError::EnvelopeMismatch);
    }
    let candidate = AudioSessionStop {
        packet_id: envelope.packet_id,
        actor: stop.actor,
        reason: stop.reason,
        created_at_ms: stop.created_at_ms,
        expires_at_ms: stop.expires_at_ms,
    };
    if record.stop == Some(candidate) {
        return Ok(AudioSessionWriteOutcome::Unchanged);
    }
    if record.stop.is_some() {
        return Err(AudioSessionStoreError::Conflict);
    }
    if !matches!(
        record.state,
        AudioSessionState::Offered | AudioSessionState::Accepted
    ) || stop.created_at_ms < record.updated_at_ms
        || stop.created_at_ms > active_until(&record)
    {
        return Err(AudioSessionStoreError::InvalidTransition);
    }
    record.state = AudioSessionState::Stopped;
    record.stop = Some(candidate);
    record.updated_at_ms = stop.created_at_ms;
    persist(&mut table, key.as_slice(), &record)?;
    Ok(AudioSessionWriteOutcome::Updated)
}

trait TimedAudioControl {
    fn created_at_ms(self) -> u64;
    fn expires_at_ms(self) -> u64;
}

impl TimedAudioControl for AudioAccept {
    fn created_at_ms(self) -> u64 {
        self.created_at_ms
    }
    fn expires_at_ms(self) -> u64 {
        self.expires_at_ms
    }
}
impl TimedAudioControl for AudioReject {
    fn created_at_ms(self) -> u64 {
        self.created_at_ms
    }
    fn expires_at_ms(self) -> u64 {
        self.expires_at_ms
    }
}
impl TimedAudioControl for AudioStop {
    fn created_at_ms(self) -> u64 {
        self.created_at_ms
    }
    fn expires_at_ms(self) -> u64 {
        self.expires_at_ms
    }
}

fn validate_offer_envelope(
    envelope: &PacketEnvelope,
    offer: &AudioOffer,
) -> Result<(), AudioSessionStoreError> {
    validate_envelope_shape(
        envelope,
        AUDIO_OFFER_CONTENT_TYPE,
        offer.created_at_ms,
        offer.expires_at_ms,
    )?;
    if envelope.from_account != offer.context.offerer.account_id
        || envelope.to_account != offer.context.answerer.account_id
        || !participant_matches_envelope(offer.context.offerer, envelope)
    {
        return Err(AudioSessionStoreError::EnvelopeMismatch);
    }
    Ok(())
}

fn validate_control_envelope<T: TimedAudioControl + Copy>(
    envelope: &PacketEnvelope,
    content_type: &str,
    control: T,
) -> Result<(), AudioSessionStoreError> {
    validate_envelope_shape(
        envelope,
        content_type,
        control.created_at_ms(),
        control.expires_at_ms(),
    )
}

fn validate_envelope_shape(
    envelope: &PacketEnvelope,
    content_type: &str,
    created_at_ms: u64,
    expires_at_ms: u64,
) -> Result<(), AudioSessionStoreError> {
    if envelope.kind != PacketKind::GENERIC
        || envelope.content_type.as_str() != content_type
        || envelope.schema_version != 1
        || envelope.payload_class != PayloadClass::SESSION_CONTROL
        || envelope.created_at_ms != created_at_ms
        || envelope.expires_at_ms != Some(expires_at_ms)
        || envelope.from_account == envelope.to_account
        || is_zero(envelope.packet_id.as_bytes())
    {
        return Err(AudioSessionStoreError::EnvelopeMismatch);
    }
    Ok(())
}

fn validate_follow_up(
    record: &AudioSessionRecord,
    envelope: &PacketEnvelope,
    context: AudioSessionContext,
    offer_packet_id: PacketId,
) -> Result<(), AudioSessionStoreError> {
    if context != record.context || offer_packet_id != record.offer_packet_id {
        return Err(AudioSessionStoreError::OfferMismatch);
    }
    if envelope.from_account != context.offerer.account_id
        && envelope.from_account != context.answerer.account_id
    {
        return Err(AudioSessionStoreError::EnvelopeMismatch);
    }
    Ok(())
}

fn participant_matches_envelope(actor: AudioParticipant, envelope: &PacketEnvelope) -> bool {
    actor.account_id == envelope.from_account
        && actor.device_id == envelope.from_device
        && actor.device_generation == envelope.from_device_generation
        && actor.manifest_id == envelope.sender_manifest_id
}

fn require_offered_transition(
    record: &AudioSessionRecord,
    created_at_ms: u64,
) -> Result<(), AudioSessionStoreError> {
    if record.state != AudioSessionState::Offered
        || created_at_ms < record.updated_at_ms
        || created_at_ms > record.offer_expires_at_ms
    {
        return Err(AudioSessionStoreError::InvalidTransition);
    }
    Ok(())
}

fn active_until(record: &AudioSessionRecord) -> u64 {
    record.deadline_ms.unwrap_or(record.offer_expires_at_ms)
}

fn role_for(
    local_account_id: AccountId,
    context: AudioSessionContext,
) -> Result<AudioSessionRole, AudioSessionStoreError> {
    if local_account_id == context.offerer.account_id {
        Ok(AudioSessionRole::Offerer)
    } else if local_account_id == context.answerer.account_id {
        Ok(AudioSessionRole::Answerer)
    } else {
        Err(AudioSessionStoreError::LocalAccountMismatch)
    }
}

fn persist(
    table: &mut redb::Table<&[u8], &[u8]>,
    key: &[u8],
    record: &AudioSessionRecord,
) -> Result<(), AudioSessionStoreError> {
    validate_record(record)?;
    let encoded = encode(record)?;
    table
        .insert(key, encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct StoredAudioSession {
    version: u16,
    record: AudioSessionRecord,
}

fn encode(record: &AudioSessionRecord) -> Result<Vec<u8>, AudioSessionStoreError> {
    let body = postcard::to_allocvec(&StoredAudioSession {
        version: VALUE_VERSION,
        record: *record,
    })
    .map_err(|_| AudioSessionStoreError::InvalidRecord)?;
    let mut encoded = Vec::with_capacity(CHECKSUM_BYTES + body.len());
    encoded.extend_from_slice(blake3::hash(&body).as_bytes());
    encoded.extend_from_slice(&body);
    if encoded.len() > MAX_RECORD_BYTES {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    Ok(encoded)
}

fn decode(bytes: &[u8]) -> Result<AudioSessionRecord, AudioSessionStoreError> {
    if !(CHECKSUM_BYTES..=MAX_RECORD_BYTES).contains(&bytes.len()) {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    let (checksum, body) = bytes.split_at(CHECKSUM_BYTES);
    if checksum != blake3::hash(body).as_bytes() {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    let stored: StoredAudioSession =
        postcard::from_bytes(body).map_err(|_| AudioSessionStoreError::InvalidRecord)?;
    if stored.version != VALUE_VERSION
        || postcard::to_allocvec(&stored).map_err(|_| AudioSessionStoreError::InvalidRecord)?
            != body
    {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    validate_record(&stored.record)?;
    Ok(stored.record)
}

fn decode_and_validate(
    stored_key: &[u8],
    bytes: &[u8],
) -> Result<AudioSessionRecord, AudioSessionStoreError> {
    let record = decode(bytes)?;
    if stored_key != record_key(&record) {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    Ok(record)
}

fn validate_record(record: &AudioSessionRecord) -> Result<(), AudioSessionStoreError> {
    validate_key_parts(record.local_account_id, record.session_id)?;
    record
        .context
        .validate_shape()
        .map_err(|_| AudioSessionStoreError::InvalidRecord)?;
    if record.session_id != record.context.session_id
        || role_for(record.local_account_id, record.context)? != record.role
        || is_zero(record.offer_packet_id.as_bytes())
        || record.created_at_ms == 0
        || record.offer_expires_at_ms <= record.created_at_ms
        || record.offer_expires_at_ms - record.created_at_ms
            > hub_core::limits::AUDIO_CONTROL_TTL_MS
        || record.updated_at_ms < record.created_at_ms
    {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    match record.state {
        AudioSessionState::Offered => {
            if record.acceptance.is_some()
                || record.rejection.is_some()
                || record.stop.is_some()
                || record.deadline_ms.is_some()
                || record.updated_at_ms != record.created_at_ms
            {
                return Err(AudioSessionStoreError::InvalidRecord);
            }
        }
        AudioSessionState::Accepted => {
            if record.rejection.is_some() || record.stop.is_some() {
                return Err(AudioSessionStoreError::InvalidRecord);
            }
            validate_acceptance(record)?;
        }
        AudioSessionState::Rejected => {
            if record.acceptance.is_some() || record.stop.is_some() || record.deadline_ms.is_some()
            {
                return Err(AudioSessionStoreError::InvalidRecord);
            }
            validate_rejection(record)?;
        }
        AudioSessionState::Stopped => {
            if record.rejection.is_some() {
                return Err(AudioSessionStoreError::InvalidRecord);
            }
            if record.acceptance.is_some() {
                validate_acceptance(record)?;
            } else if record.deadline_ms.is_some() {
                return Err(AudioSessionStoreError::InvalidRecord);
            }
            validate_stop(record)?;
        }
    }
    Ok(())
}

fn validate_acceptance(record: &AudioSessionRecord) -> Result<(), AudioSessionStoreError> {
    let value = record
        .acceptance
        .ok_or(AudioSessionStoreError::InvalidRecord)?;
    let deadline = value
        .created_at_ms
        .checked_add(record.context.max_duration_ms)
        .ok_or(AudioSessionStoreError::InvalidRecord)?;
    if is_zero(value.packet_id.as_bytes())
        || is_zero(value.admission_capability_id.as_bytes())
        || value.selected_bitrate_bps < record.context.min_bitrate_bps
        || value.selected_bitrate_bps > record.context.max_bitrate_bps
        || value.created_at_ms < record.created_at_ms
        || value.created_at_ms > record.offer_expires_at_ms
        || value.expires_at_ms <= value.created_at_ms
        || value.expires_at_ms - value.created_at_ms > hub_core::limits::AUDIO_CONTROL_TTL_MS
        || record.deadline_ms != Some(deadline)
        || (record.state == AudioSessionState::Accepted
            && record.updated_at_ms != value.created_at_ms)
    {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    Ok(())
}

fn validate_rejection(record: &AudioSessionRecord) -> Result<(), AudioSessionStoreError> {
    let value = record
        .rejection
        .ok_or(AudioSessionStoreError::InvalidRecord)?;
    if value.actor != record.context.answerer
        || is_zero(value.packet_id.as_bytes())
        || AudioRejectReason::from_code(value.reason.code()).is_err()
        || value.created_at_ms < record.created_at_ms
        || value.created_at_ms > record.offer_expires_at_ms
        || value.expires_at_ms <= value.created_at_ms
        || value.expires_at_ms - value.created_at_ms > hub_core::limits::AUDIO_CONTROL_TTL_MS
        || record.updated_at_ms != value.created_at_ms
    {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    Ok(())
}

fn validate_stop(record: &AudioSessionRecord) -> Result<(), AudioSessionStoreError> {
    let value = record.stop.ok_or(AudioSessionStoreError::InvalidRecord)?;
    if (value.actor != record.context.offerer && value.actor != record.context.answerer)
        || is_zero(value.packet_id.as_bytes())
        || AudioStopReason::from_code(value.reason.code()).is_err()
        || value.created_at_ms < record.created_at_ms
        || value.created_at_ms > active_until(record)
        || value.expires_at_ms <= value.created_at_ms
        || value.expires_at_ms - value.created_at_ms > hub_core::limits::AUDIO_CONTROL_TTL_MS
        || record.updated_at_ms != value.created_at_ms
    {
        return Err(AudioSessionStoreError::InvalidRecord);
    }
    Ok(())
}

fn validate_key_parts(
    local_account_id: AccountId,
    session_id: AudioSessionId,
) -> Result<(), AudioSessionStoreError> {
    if is_zero(local_account_id.as_bytes()) || is_zero(session_id.as_bytes()) {
        return Err(AudioSessionStoreError::InvalidKey);
    }
    Ok(())
}

fn record_key(record: &AudioSessionRecord) -> [u8; KEY_BYTES] {
    key(record.local_account_id, record.session_id)
}

fn key(local_account_id: AccountId, session_id: AudioSessionId) -> [u8; KEY_BYTES] {
    let mut value = [0_u8; KEY_BYTES];
    value[..AccountId::BYTE_LEN].copy_from_slice(local_account_id.as_bytes());
    value[AccountId::BYTE_LEN..].copy_from_slice(session_id.as_bytes());
    value
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), AudioSessionStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::AUDIO_SESSIONS)
        .map_err(StoreError::from)?;
    let count = usize::try_from(table.len().map_err(StoreError::from)?)
        .map_err(|_| AudioSessionStoreError::RecordQuotaExceeded)?;
    if count > MAX_AUDIO_SESSION_RECORDS {
        return Err(AudioSessionStoreError::RecordQuotaExceeded);
    }
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        decode_and_validate(key.value(), value.value())?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum AudioSessionStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("audio session key is invalid")]
    InvalidKey,
    #[error("audio session control is invalid")]
    InvalidControl,
    #[error("audio session carrier does not match its decoded control")]
    EnvelopeMismatch,
    #[error("local account is not an audio session participant")]
    LocalAccountMismatch,
    #[error("audio follow-up does not match its exact offer")]
    OfferMismatch,
    #[error("audio session does not exist")]
    MissingSession,
    #[error("audio session control conflicts with durable state")]
    Conflict,
    #[error("audio session transition is not monotonic or is expired")]
    InvalidTransition,
    #[error("audio session deadline arithmetic overflowed")]
    ClockOverflow,
    #[error("audio session record is invalid")]
    InvalidRecord,
    #[error("audio session record quota exceeded")]
    RecordQuotaExceeded,
}

#[cfg(test)]
mod tests;
