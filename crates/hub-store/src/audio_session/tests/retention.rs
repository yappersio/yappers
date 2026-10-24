use hub_core::limits::{ALLOWED_CLOCK_SKEW_MS, AUDIO_CONTROL_TTL_MS};

use super::*;

/// One offered-then-stopped session per index, each recorded after the previous one's horizon.
const SPACING_MS: u64 = 1_000_000;

/// A session whose every stamp is `base_ms` later than the plain fixture's.
fn numbered(index: usize, base_ms: u64) -> Fixture {
    let mut fixture = Fixture::new(1);
    let mut session = [0xA0_u8; 16];
    session[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
    fixture.context.session_id = AudioSessionId::from_bytes(session);
    fixture.offer.context = fixture.context;
    fixture.offer.created_at_ms = base_ms + 1_000;
    fixture.offer.expires_at_ms = base_ms + 20_000;
    fixture.offer_envelope.created_at_ms = fixture.offer.created_at_ms;
    fixture.offer_envelope.expires_at_ms = Some(fixture.offer.expires_at_ms);
    fixture
}

/// A session with another offerer, so another peer for the answering local account.
fn from_peer(index: usize, base_ms: u64, peer_marker: u8) -> Fixture {
    let mut fixture = numbered(index, base_ms);
    fixture.context.offerer.account_id = AccountId::from_bytes([peer_marker; 32]);
    fixture.offer.context = fixture.context;
    fixture.offer_envelope.from_account = fixture.context.offerer.account_id;
    fixture
}

fn local() -> AccountId {
    Fixture::new(1).context.answerer.account_id
}

fn record_at(
    store: &Store,
    envelope: &PacketEnvelope,
    control: AudioControl<'_>,
    now_ms: u64,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    let write = store.database().begin_write().unwrap();
    let outcome = record_control_in_write(&write, local(), envelope, control, now_ms)?;
    write.commit().unwrap();
    Ok(outcome)
}

fn offer_at(
    store: &Store,
    session: &Fixture,
    now_ms: u64,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    record_at(
        store,
        &session.offer_envelope,
        AudioControl::Offer(&session.offer),
        now_ms,
    )
}

fn restamp(envelope: &mut PacketEnvelope, created_at_ms: u64, expires_at_ms: u64) {
    envelope.created_at_ms = created_at_ms;
    envelope.expires_at_ms = Some(expires_at_ms);
}

fn row_count(store: &Store) -> usize {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::AUDIO_SESSIONS).unwrap();
    usize::try_from(table.len().unwrap()).unwrap()
}

fn session_row(store: &Store, session: &Fixture) -> Option<AudioSessionRecord> {
    store
        .audio_sessions()
        .get(local(), session.context.session_id)
        .unwrap()
}

#[test]
fn quota_keeps_admitting_after_more_terminal_sessions_than_the_cap() {
    let directory = tempfile::tempdir().unwrap();
    let total = MAX_AUDIO_SESSION_RECORDS + 8;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        let indexes = (0..total).collect::<Vec<_>>();
        for chunk in indexes.chunks(512) {
            let write = store.database().begin_write().unwrap();
            for &index in chunk {
                let base_ms = index as u64 * SPACING_MS;
                let session = numbered(index, base_ms);
                record_control_in_write(
                    &write,
                    local(),
                    &session.offer_envelope,
                    AudioControl::Offer(&session.offer),
                    session.offer.created_at_ms,
                )
                .unwrap_or_else(|error| panic!("session {index} refused: {error}"));
                let (stop_envelope, stop) = session.stop(15, base_ms + 2_000);
                record_control_in_write(
                    &write,
                    local(),
                    &stop_envelope,
                    AudioControl::Stop(&stop),
                    stop.created_at_ms,
                )
                .unwrap();
            }
            write.commit().unwrap();
            // Ended sessions past their horizon never pile up past the sweep threshold.
            assert!(row_count(&store) <= MAX_AUDIO_SESSION_RECORDS_PER_PEER);
        }
    }

    let reopened = Store::open(Some(directory.path())).unwrap();
    reopened.run_deferred_audits();
    assert_eq!(reopened.table_state("audio_sessions"), None);
    assert!(row_count(&reopened) <= MAX_AUDIO_SESSION_RECORDS_PER_PEER);
    assert!(session_row(&reopened, &numbered(0, 0)).is_none());
    let last = numbered(total - 1, (total as u64 - 1) * SPACING_MS);
    assert_eq!(
        session_row(&reopened, &last).unwrap().state,
        AudioSessionState::Stopped
    );
}

#[test]
fn ended_session_refuses_replays_until_its_horizon() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let base_ms = 10_000_000;
    let ended = numbered(0, base_ms);
    offer_at(&store, &ended, ended.offer.created_at_ms).unwrap();
    let (mut accept_envelope, mut accept) = ended.accept(11, [0xD1; 32]);
    accept.created_at_ms = base_ms + 2_000;
    accept.expires_at_ms = base_ms + 21_000;
    restamp(
        &mut accept_envelope,
        accept.created_at_ms,
        accept.expires_at_ms,
    );
    record_at(
        &store,
        &accept_envelope,
        AudioControl::Accept(&accept),
        accept.created_at_ms,
    )
    .unwrap();
    let (stop_envelope, stop) = ended.stop(15, base_ms + 3_000);
    record_at(
        &store,
        &stop_envelope,
        AudioControl::Stop(&stop),
        stop.created_at_ms,
    )
    .unwrap();
    // The stop ends it, so its accepted deadline (accept + 20 s, up to a day for a real call)
    // keeps nothing: the offer's expiry is its latest stamp.
    let row = session_row(&store, &ended).unwrap();
    assert_eq!(row.deadline_ms, Some(base_ms + 22_000));
    let horizon = row.retention_horizon_ms();
    assert_eq!(
        horizon,
        base_ms + 20_000 + AUDIO_CONTROL_TTL_MS + ALLOWED_CLOCK_SKEW_MS
    );

    // Older sessions, past their horizon long before the ended one's; with them the table
    // reaches the sweep threshold.
    for index in 1..MAX_AUDIO_SESSION_RECORDS_PER_PEER {
        let filler = numbered(1_000 + index, index as u64 * 1_000);
        offer_at(&store, &filler, filler.offer.created_at_ms).unwrap();
    }
    assert_eq!(row_count(&store), MAX_AUDIO_SESSION_RECORDS_PER_PEER);

    // A new session inside the horizon sweeps the fillers away and keeps the ended one.
    let inside = horizon - 1;
    let next = numbered(1, inside - 1_000);
    assert_eq!(
        offer_at(&store, &next, inside).unwrap(),
        AudioSessionWriteOutcome::Inserted
    );
    assert_eq!(row_count(&store), 2);
    assert_eq!(
        session_row(&store, &ended).unwrap().state,
        AudioSessionState::Stopped
    );

    // Inside the horizon its id stays fenced: no second session under it, no other answer,
    // and an exact replay of a recorded answer or stop changes nothing.
    let mut reused = ended.offer.clone();
    reused.context.max_duration_ms = 19_000;
    for offer in [ended.offer.clone(), reused] {
        assert!(matches!(
            record_at(
                &store,
                &ended.offer_envelope,
                AudioControl::Offer(&offer),
                inside
            ),
            Err(AudioSessionStoreError::Conflict)
        ));
    }
    let (mut reject_envelope, mut reject) = ended.reject(12);
    reject.created_at_ms = base_ms + 2_500;
    reject.expires_at_ms = base_ms + 21_000;
    restamp(
        &mut reject_envelope,
        reject.created_at_ms,
        reject.expires_at_ms,
    );
    assert!(matches!(
        record_at(
            &store,
            &reject_envelope,
            AudioControl::Reject(&reject),
            inside
        ),
        Err(AudioSessionStoreError::InvalidTransition)
    ));
    assert_eq!(
        record_at(
            &store,
            &accept_envelope,
            AudioControl::Accept(&accept),
            inside
        )
        .unwrap(),
        AudioSessionWriteOutcome::Unchanged
    );
    assert_eq!(
        record_at(&store, &stop_envelope, AudioControl::Stop(&stop), inside).unwrap(),
        AudioSessionWriteOutcome::Unchanged
    );

    // Every control the store could admit for it expires, by the inbox's own rule, at least the
    // clock allowance before the row goes: the inbox refuses a replay of any as expired, even
    // with this device's clock set back by the allowance.
    for expires_at_ms in [
        ended.offer.expires_at_ms,
        accept.expires_at_ms,
        reject.expires_at_ms,
        stop.expires_at_ms,
    ] {
        assert!(expires_at_ms <= horizon - ALLOWED_CLOCK_SKEW_MS);
    }
    // From the horizon on, a control for it finds no row, swept or not.
    assert!(matches!(
        record_at(&store, &stop_envelope, AudioControl::Stop(&stop), horizon),
        Err(AudioSessionStoreError::MissingSession)
    ));
}

#[test]
fn one_peer_cannot_take_the_whole_table() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let now_ms = 1_000;
    for index in 0..MAX_AUDIO_SESSION_RECORDS_PER_PEER {
        let session = from_peer(index, 0, 0x31);
        assert_eq!(
            offer_at(&store, &session, now_ms).unwrap(),
            AudioSessionWriteOutcome::Inserted
        );
    }
    let over = from_peer(MAX_AUDIO_SESSION_RECORDS_PER_PEER, 0, 0x31);
    assert!(matches!(
        offer_at(&store, &over, now_ms),
        Err(AudioSessionStoreError::RecordQuotaExceeded)
    ));
    let other = from_peer(MAX_AUDIO_SESSION_RECORDS_PER_PEER + 1, 1_000, 0x32);
    assert_eq!(
        offer_at(&store, &other, now_ms).unwrap(),
        AudioSessionWriteOutcome::Inserted
    );

    // Once the first peer's sessions pass their horizon, it may offer again.
    let horizon = session_row(&store, &from_peer(0, 0, 0x31))
        .unwrap()
        .retention_horizon_ms();
    let again = from_peer(MAX_AUDIO_SESSION_RECORDS_PER_PEER + 2, horizon, 0x31);
    assert_eq!(
        offer_at(&store, &again, horizon).unwrap(),
        AudioSessionWriteOutcome::Inserted
    );
    assert_eq!(row_count(&store), 2);
    assert!(session_row(&store, &other).is_some());
}
