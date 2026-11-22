//! Cached-worker CAS only; no readable-reference or network permission.
use super::*;
use crate::MirrorCustodySourceSnapshot;
impl Store {
    pub fn mirror_interest_observation(
        &self,
        room: RoomId,
        content: ContentId,
    ) -> Result<Option<MirrorInterestObservation>, MirrorBookkeepingError> {
        let read = self.database().begin_read()?;
        let rooms = read.open_table(schema::MIRROR_ROOM_INTERESTS)?;
        let key = pair(room.as_bytes(), content.as_bytes());
        let Some(row) = get::<InterestRow>(&rooms, &key)? else {
            return Ok(None);
        };
        validate_interest(&row)?;
        let contents = read.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
        if get::<InterestRow>(&contents, &pair(content.as_bytes(), room.as_bytes()))?
            != Some(row.clone())
        {
            return Err(MirrorBookkeepingError::Corrupt);
        }
        Ok(Some(row.observation()))
    }
    pub fn advance_cached_mirror_progress_guarded(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        next: ScopedAttachmentReferenceCursor,
        source: &MirrorCustodySourceSnapshot,
    ) -> Result<(), MirrorBookkeepingError> {
        self.advance_cached_progress(room, epoch, expected, next, source, false)
    }
    /// [`Self::advance_cached_mirror_progress_guarded`] for pages that left no readable file
    /// unheld: the source's custody stamp is kept with the cursor, so a later epoch begun
    /// under the same stamp resumes there ([`Self::resume_mirror_epoch`]).
    pub fn advance_cached_mirror_progress_proven(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        next: ScopedAttachmentReferenceCursor,
        source: &MirrorCustodySourceSnapshot,
    ) -> Result<(), MirrorBookkeepingError> {
        self.advance_cached_progress(room, epoch, expected, next, source, true)
    }
    fn advance_cached_progress(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        next: ScopedAttachmentReferenceCursor,
        source: &MirrorCustodySourceSnapshot,
        proven: bool,
    ) -> Result<(), MirrorBookkeepingError> {
        if source.target().room_id != room {
            return Err(MirrorBookkeepingError::Conflict);
        }
        let mut write = crate::durable_write(&self.database())?;
        // M10: a page's progress needs no disk sync of its own. The next durable commit takes
        // it along; lost in a crash, the pass only walks those pages again.
        write.set_durability(redb::Durability::None)?;
        source.check_in_write(&write)?;
        let proof = proven.then(|| source.custody_stamp());
        self.change_mirror_progress_in_write(
            &write,
            room,
            epoch,
            expected,
            Some(next),
            false,
            proof,
        )?;
        write.commit()?;
        Ok(())
    }
    pub fn mirror_interest_reproof_input(
        &self,
        room: RoomId,
        content: ContentId,
    ) -> Result<Option<MirrorInterestReproofInput>, MirrorBookkeepingError> {
        let read = self.database().begin_read()?;
        let rooms = read.open_table(schema::MIRROR_ROOM_INTERESTS)?;
        let key = pair(room.as_bytes(), content.as_bytes());
        let Some(row) = get::<InterestRow>(&rooms, &key)? else {
            return Ok(None);
        };
        validate_interest(&row)?;
        let reverse = read.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
        if get::<InterestRow>(&reverse, &pair(content.as_bytes(), room.as_bytes()))?
            != Some(row.clone())
        {
            return Err(MirrorBookkeepingError::Corrupt);
        }
        Ok(Some(MirrorInterestReproofInput { room, row }))
    }
    /// Only stale observations from a completed/disabled CURRENT epoch can retire.
    /// Exact source and observed row are checked in the same writer as deletion.
    /// Keep the last old interest when another room remains incomplete, so a later
    /// completion wake can retry without losing the durable downgrade candidate.
    pub fn retire_old_cached_mirror_interest_guarded(
        &self,
        room: RoomId,
        epoch: u64,
        expected: MirrorInterestObservation,
        source: &MirrorCustodySourceSnapshot,
        physical_revision: u64,
        now_ms: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        self.retire_cached_interest_in_write_checked(
            room,
            epoch,
            expected,
            source,
            physical_revision,
            now_ms,
            None,
            &[],
            false,
        )
    }
    /// [`Self::retire_old_cached_mirror_interest_guarded`] for a Space whose mirror the user
    /// freed: a last interest's mirror owner is removed rather than handed to a copy, so a blob
    /// no other owner holds (a download, an own upload) is collected.
    pub fn release_old_cached_mirror_interest_guarded(
        &self,
        room: RoomId,
        epoch: u64,
        expected: MirrorInterestObservation,
        source: &MirrorCustodySourceSnapshot,
        physical_revision: u64,
        now_ms: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        self.retire_cached_interest_in_write_checked(
            room,
            epoch,
            expected,
            source,
            physical_revision,
            now_ms,
            None,
            &[],
            true,
        )
    }
    /// The App's exact negative sources are compared in the SAME deletion writer.
    /// Reproof input is a sealed observed full row; provenance itself is data only.
    pub fn retire_reproved_cached_mirror_interest(
        &self,
        room: RoomId,
        epoch: u64,
        input: &MirrorInterestReproofInput,
        sources: &[MirrorCustodySourceSnapshot],
        physical_revision: u64,
        now_ms: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        let Some(target) = input.target() else {
            return Err(MirrorBookkeepingError::Retained);
        };
        let Some(primary) = sources.first() else {
            return Err(MirrorBookkeepingError::Retained);
        };
        if primary.target() != target {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        self.retire_cached_interest_in_write_checked(
            room,
            epoch,
            input.observation(),
            primary,
            physical_revision,
            now_ms,
            Some(input),
            sources,
            false,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Retirement rechecks the interest, custody source and physical revision with the same optional reproof."
    )]
    fn retire_cached_interest_in_write_checked(
        &self,
        room: RoomId,
        epoch: u64,
        expected: MirrorInterestObservation,
        source: &MirrorCustodySourceSnapshot,
        physical_revision: u64,
        now_ms: u64,
        reproof: Option<&MirrorInterestReproofInput>,
        sources: &[MirrorCustodySourceSnapshot],
        release: bool,
    ) -> Result<(), MirrorBookkeepingError> {
        if source.target().room_id != room
            || source.binding() != expected.binding
            || expected.epoch >= epoch
        {
            return Err(MirrorBookkeepingError::Conflict);
        }
        let write = crate::durable_write(&self.database())?;
        source.check_in_write(&write)?;
        let total = sources
            .iter()
            .try_fold(0usize, |sum, source| {
                sum.checked_add(source.evidence_bytes())
            })
            .filter(|bytes| {
                *bytes
                    <= hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
            })
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        let _ = total;
        for exact in sources {
            let target = exact.target();
            let main = source.target();
            if target.room_id != room
                || target.local_account_id != main.local_account_id
                || target.channel_id != main.channel_id
                || target.origin_operation_id != main.origin_operation_id
                || exact.binding() != expected.binding
            {
                return Err(MirrorBookkeepingError::SourceChanged);
            }
            exact.check_in_write(&write)?;
        }
        let states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        let current = require_epoch(&states, room, epoch)?;
        if current.enabled && !current.complete {
            return Err(MirrorBookkeepingError::Retained);
        }
        let pending_rooms = pending(&states)?;
        drop(states);
        let mut rooms = write.open_table(schema::MIRROR_ROOM_INTERESTS)?;
        let mut contents = write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
        let key = pair(room.as_bytes(), expected.binding.content_id.as_bytes());
        let reverse = pair(expected.binding.content_id.as_bytes(), room.as_bytes());
        let row: InterestRow = get(&rooms, &key)?.ok_or(MirrorBookkeepingError::Conflict)?;
        validate_interest(&row)?;
        if row.observation() != expected
            || reproof.is_some_and(|input| input.room != room || input.row != row)
        {
            return Err(MirrorBookkeepingError::Conflict);
        }
        if current.enabled && reproof.is_none() {
            // Epoch/binding observations omit the row's reference identity.
            // They cannot retire a repaired/renewed enabled provenance row.
            return Err(MirrorBookkeepingError::Retained);
        }
        if get::<InterestRow>(&contents, &reverse)? != Some(row) {
            return Err(MirrorBookkeepingError::Corrupt);
        }
        let prefix = expected.binding.content_id.as_bytes();
        let mut upper = *prefix;
        let mut advanced = false;
        for i in (0..32).rev() {
            if upper[i] != u8::MAX {
                upper[i] += 1;
                upper[i + 1..].fill(0);
                advanced = true;
                break;
            }
        }
        let upper_bound = if advanced {
            std::ops::Bound::Excluded(upper.as_slice())
        } else {
            std::ops::Bound::Unbounded
        };
        let mut other = false;
        // At most two rows are needed: the observed room and another interest.
        for item in contents
            .range::<&[u8]>((std::ops::Bound::Included(prefix.as_slice()), upper_bound))?
            .take(2)
        {
            let (key, value) = item?;
            if key.value() != reverse.as_slice() {
                if key.value().len() != 64 {
                    return Err(MirrorBookkeepingError::Corrupt);
                }
                let other_row: InterestRow = decode(key.value(), value.value())?;
                validate_interest(&other_row)?;
                if other_row.binding != expected.binding {
                    return Err(MirrorBookkeepingError::Corrupt);
                }
                other = true;
                break;
            }
        }
        if !other && pending_rooms != 0 {
            return Err(MirrorBookkeepingError::Retained);
        }
        rooms.remove(key.as_slice())?;
        contents.remove(reverse.as_slice())?;
        drop(contents);
        drop(rooms);
        change_held_bytes(
            &mut write.open_table(schema::MIRROR_ROOM_PROGRESS)?,
            room,
            0,
            expected.binding.exact_bytes,
        )?;
        if !other && release {
            crate::physical_blobs::transaction::release_scoped_attachment_mirror_in_write(
                &write,
                expected.binding.blob,
                expected.binding.exact_bytes,
                expected.binding.content_id,
                physical_revision,
                now_ms,
                self.content_lease_now_ms(),
            )?;
        } else if !other {
            crate::physical_blobs::transaction::swap_scoped_attachment_mirror_in_write(
                &write,
                expected.binding.blob,
                expected.binding.exact_bytes,
                expected.binding.content_id,
                physical_revision,
                false,
                now_ms,
                self.content_lease_now_ms(),
            )?;
        }
        write.commit()?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct MirrorInterestReproofInput {
    pub(super) room: RoomId,
    pub(super) row: InterestRow,
}
impl MirrorInterestReproofInput {
    pub fn observation(&self) -> MirrorInterestObservation {
        self.row.observation()
    }
    pub fn target(&self) -> Option<crate::MirrorSourceTarget> {
        let p = &self.row.provenance;
        Some(crate::MirrorSourceTarget {
            room_id: self.room,
            channel_id: p.channel_id,
            local_account_id: p.account_id,
            create_operation_id: p.create_operation_id,
            origin_operation_id: p.origin_operation_id,
        })
    }
}

#[derive(Clone)]
pub struct MirrorProgressCursor {
    key: Vec<u8>,
}
pub struct MirrorProgressPage {
    pub rooms: Vec<(RoomId, MirrorRoomProgress)>,
    pub after: Option<MirrorProgressCursor>,
    pub has_more: bool,
}
impl Store {
    /// Background restart/overflow audit. At most 65 raw metadata rows visited,
    /// including fence controls; never an O(rooms) Store-open scan.
    pub fn cached_mirror_progress_page(
        &self,
        after: Option<&MirrorProgressCursor>,
    ) -> Result<MirrorProgressPage, MirrorBookkeepingError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        let start = after.map_or(std::ops::Bound::Unbounded, |after| {
            std::ops::Bound::Excluded(after.key.as_slice())
        });
        let mut rooms = Vec::new();
        let mut cursor = after.cloned();
        let mut has_more = false;
        for (index, item) in table
            .range::<&[u8]>((start, std::ops::Bound::Unbounded))?
            .take(PAGE + 1)
            .enumerate()
        {
            let (key, value) = item?;
            if key.value().len() > 96 || value.value().len() > MAX_ROW_BYTES {
                return Err(MirrorBookkeepingError::Corrupt);
            }
            if index == PAGE {
                has_more = true;
                break;
            }
            cursor = Some(MirrorProgressCursor {
                key: key.value().to_vec(),
            });
            if key.value().len() == 32 {
                let room = RoomId::from_bytes(key.value().try_into().expect("fixed width"));
                rooms.push((room, state(&table, room)?));
            }
        }
        Ok(MirrorProgressPage {
            rooms,
            after: cursor,
            has_more,
        })
    }
}

impl Store {
    /// Repairs a room's custody and governance fences when a row of either is
    /// missing (`begin_mirror_epoch` creates both on a room's first epoch, so only
    /// a lost row needs this), in one bounded writer; existing malformed counters
    /// remain poisoned. The boolean reports whether a fence was created.
    pub fn bootstrap_cached_mirror_fences(
        &self,
        room: RoomId,
        expected: &MirrorRoomProgress,
        expected_revision: u64,
    ) -> Result<bool, MirrorBookkeepingError> {
        let write = crate::durable_write(&self.database())?;
        let actual = crate::room_scoped_admission::room_revision(
            &write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
            room,
        )?;
        if actual != expected_revision {
            return Err(MirrorBookkeepingError::Conflict);
        }
        let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        if expected.epoch == 0 || !state(&states, room)?.stored_as(expected) {
            return Err(MirrorBookkeepingError::Conflict);
        }
        let initialized = custody_guard::bootstrap_room_fence(&mut states, room)?
            | governance_fence::bootstrap_in_table(&mut states, room)?;
        drop(states);
        write.commit()?;
        Ok(initialized)
    }
}
