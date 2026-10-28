use super::*;

impl ScopedRoomUseCases {
    pub(in crate::scoped_room) fn receive_report(
        &self,
        room: RoomId,
        peer: AccountId,
        frame_topic: RoomScopeId,
        report: ReportBytes,
        now: u64,
    ) -> Result<ReportId, ReportError> {
        self.with_report_room(room, |local, state| {
            let store = self.app.store();
            if frame_topic != topic(room)? {
                return Err(ReportError::Denied);
            }
            let id = report.peek_id()?;
            if let Some(m) = store.private_report_meta(room, id)? {
                if !state.is_member(peer)
                    || !is_report_moderator(&state, local)
                    || m.target_account
                        .is_some_and(|target| target == local || target == peer)
                    || (!is_report_moderator(&state, peer) && m.reporter != peer)
                {
                    return Err(ReportError::Denied);
                }
                return Ok(id);
            }
            let report = report.decode()?;
            let unverified = report.statement.decode()?;
            if !recipient(&state, local, unverified.target_account)
                || !state.is_member(peer)
                || (peer != unverified.reporter
                    && !recipient(&state, peer, unverified.target_account))
                || unverified.target_account == Some(peer)
                || state.is_banned(unverified.reporter)
            {
                return Err(ReportError::Denied);
            }
            if peer == unverified.reporter
                && !store.private_report_rate_available(room, unverified.reporter, now)?
            {
                return Err(hub_store::reporting::ReportStoreError::RateLimited.into());
            }
            let s = verified(
                self.resolve_authority(room, unverified.reporter)?.as_ref(),
                &state,
                room,
                &report,
                now,
            )?;
            store.admit_private_report_from(&report, now, peer == s.reporter)?;
            invalidate_reports(&self.app, room, Some(report.report_id));
            Ok(report.report_id)
        })
    }
    pub(in crate::scoped_room) fn receive_report_status(
        &self,
        room: RoomId,
        peer: AccountId,
        frame_topic: RoomScopeId,
        status: ReportStatusBytes,
        now: u64,
    ) -> Result<(), ReportError> {
        self.with_report_room(room, |local, state| {
            let store = self.app.store();
            if frame_topic != topic(room)?
                || !is_report_moderator(&state, local)
                || !is_report_moderator(&state, peer)
            {
                return Err(ReportError::Denied);
            }
            let signed = status.decode()?;
            let st = signed.statement.decode()?;
            if st.room_id != room
                || st.created_at_ms > now.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
            {
                return Err(ReportError::Denied);
            }
            let m = store
                .private_report_meta(room, st.report_id)?
                .ok_or(ReportError::Denied)?;
            if !recipient(&state, local, m.target_account)
                || !recipient(&state, peer, m.target_account)
                || m.target_account == Some(st.moderator)
                || !moderator_at(&state, st.moderator, st.created_at_ms)
            {
                return Err(ReportError::Denied);
            }
            if let Some(held) = store.private_report_status(room, st.report_id)?
                && held.status == status
            {
                return Ok(());
            }
            hub_crypto::reporting::verify_space_report_status(
                key_at(
                    self.resolve_authority(room, st.moderator)?.as_ref(),
                    &state,
                    st.moderator,
                    st.author_manifest_id,
                    st.device_id,
                    st.device_generation,
                    st.created_at_ms,
                )?,
                &signed,
            )?;
            let changed = store.merge_private_report_status(&signed, now)?;
            invalidate_reports(&self.app, room, changed.then_some(st.report_id));
            Ok(())
        })
    }
    pub(in crate::scoped_room) fn receive_report_receipt(
        &self,
        room: RoomId,
        peer: AccountId,
        frame_topic: RoomScopeId,
        id: ReportId,
    ) -> Result<(), ReportError> {
        self.with_report_room(room, |local, state| {
            let store = self.app.store();
            let m = store
                .private_report_meta(room, id)?
                .ok_or(ReportError::Denied)?;
            if frame_topic != topic(room)?
                || !state.is_member(local)
                || !recipient(&state, peer, m.target_account)
                || (m.reporter != local && !recipient(&state, local, m.target_account))
            {
                return Err(ReportError::Denied);
            }
            if m.reporter == local
                && peer != local
                && store.receipt_private_report_by(room, id, local, peer)?
            {
                invalidate_reports(&self.app, room, None);
            }
            Ok(())
        })
    }
}
