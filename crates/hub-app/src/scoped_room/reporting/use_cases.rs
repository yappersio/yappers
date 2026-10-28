use super::*;

impl ScopedRoomUseCases {
    pub(super) fn with_report_room<T>(
        &self,
        room: RoomId,
        run: impl FnOnce(AccountId, Arc<GovernanceState>) -> Result<T, ReportError>,
    ) -> Result<T, ReportError> {
        let owner = self.room_owner(room)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let (local, state) = room_context(self, room)?;
        run(local, state)
    }

    pub fn submit_report(
        &self,
        device: &DeviceKeyBundle,
        mut statement: ReportStatement,
        now: u64,
    ) -> Result<ReportId, ReportError> {
        let room = statement.room_id;
        if let (Some(channel), Some(message), Some(target)) = (
            statement.channel_id,
            statement.message_id,
            statement.target_account,
        ) {
            let canonical = self
                .scoped_message_view(device, room, channel, message)
                .map_err(|_| ReportError::Denied)?
                .ok_or(ReportError::Denied)?;
            if canonical.author_account_id != target {
                return Err(ReportError::Denied);
            }
        }
        self.with_report_room(room, |local, state| {
            let store = self.app.store();
            if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
                || !state.is_member(local)
                || statement.reporter != local
            {
                return Err(ReportError::Denied);
            }
            statement.device_id = device.device_id();
            statement.device_generation = device.generation();
            let authority = self.resolve_authority(room, local)?;
            statement.author_manifest_id = authority.current_manifest().manifest_id;
            let report = device.sign_space_report(statement)?;
            verified(&authority, &state, room, &report, now)?;
            let admitted = store.admit_private_report_from(&report, now, true)?;
            let id = report.report_id;
            invalidate_reports(&self.app, room, admitted.then_some(id));
            Ok(id)
        })
    }
    pub fn resolve_report(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        report_id: ReportId,
        terminal: u8,
        now: u64,
    ) -> Result<(), ReportError> {
        self.with_report_room(room, |local, state| {
            let store = self.app.store();
            let m = store
                .private_report_meta(room, report_id)?
                .ok_or(ReportError::Denied)?;
            if !recipient(&state, local, m.target_account) {
                return Err(ReportError::Denied);
            }
            let authority = self.resolve_authority(room, local)?;
            let key = key_at(
                &authority,
                &state,
                local,
                authority.current_manifest().manifest_id,
                device.device_id(),
                device.generation(),
                now,
            )?;
            if key != device.signing_key().public_key() {
                return Err(ReportError::Denied);
            }
            let status = device.sign_space_report_status(ReportStatusStatement {
                version: WireVersion::new(),
                room_id: room,
                report_id,
                moderator: local,
                device_id: device.device_id(),
                device_generation: device.generation(),
                author_manifest_id: authority.current_manifest().manifest_id,
                state: terminal,
                created_at_ms: now,
                ext: Default::default(),
            })?;
            let changed = store.merge_private_report_status(&status, now)?;
            invalidate_reports(&self.app, room, changed.then_some(report_id));
            Ok(())
        })
    }
}
