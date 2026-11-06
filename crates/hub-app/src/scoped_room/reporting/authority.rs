use super::*;

pub fn is_report_moderator(state: &GovernanceState, account: AccountId) -> bool {
    state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::GROUP)
        && state
            .permission_of(account)
            .is_some_and(RoomPermissions::grants_report_moderation)
}
pub(super) fn required(
    state: &GovernanceState,
    moderators: usize,
    reporter: AccountId,
    target: Option<AccountId>,
) -> usize {
    let excluded = [Some(reporter), target]
        .into_iter()
        .flatten()
        .filter(|id| is_report_moderator(state, *id))
        .count();
    moderators.saturating_sub(excluded).min(2)
}
pub(super) fn recipient(
    state: &GovernanceState,
    account: AccountId,
    target: Option<AccountId>,
) -> bool {
    is_report_moderator(state, account) && target != Some(account)
}
/// Whether `account` held report moderation at `at`, now or through a since-lost grant.
pub(super) fn moderator_at(state: &GovernanceState, account: AccountId, at: u64) -> bool {
    is_report_moderator(state, account) || granted_moderation_at(state, account, at)
}
/// #49: whether `account` was staff at `at` -- the owner then, or a holder of
/// report moderation then -- judged at that time only, never by its status
/// now, so neither a later promotion nor a later demotion moves the answer.
pub(super) fn staff_at(state: &GovernanceState, account: AccountId, at: u64) -> bool {
    use hub_room::GovernanceView;
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    let owner_then = state.owner().is_some_and(|(owner, _)| owner == account)
        && state
            .owner_record()
            .and_then(|record| state.created_at(record))
            .is_none_or(|start| start <= at.saturating_add(skew));
    owner_then || granted_moderation_at(state, account, at)
}
/// Whether a grant `account` held at `at` gave report moderation then.
fn granted_moderation_at(state: &GovernanceState, account: AccountId, at: u64) -> bool {
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    state.account_incarnations(account).any(|membership| {
        state.incarnation_grants(account, membership).any(|grant| {
            let lost = grant
                .losses
                .iter()
                .filter(|loss| {
                    state
                        .created_at(loss.revocation_id)
                        .is_none_or(|end| at > end.saturating_add(skew))
                })
                .fold(RoomPermissions::NONE, |lost, loss| lost.union(loss.bits));
            state
                .created_at(grant.grant_operation_id)
                .is_some_and(|start| start <= at.saturating_add(skew))
                && grant.had.difference(lost).grants_report_moderation()
        })
    })
}
/// Verify retained member/device authority at creation, including membership and device losses.
pub(super) fn key_at(
    authority: &AcceptedRoomAccountAuthority,
    state: &GovernanceState,
    account: AccountId,
    manifest: ManifestId,
    device: DeviceId,
    generation: u32,
    at: u64,
) -> Result<Ed25519PublicKey, ReportError> {
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    // Retained incarnations preserve complaints made before a member left.
    let before_end = |op| {
        state
            .created_at(op)
            .is_some_and(|end| at <= end.saturating_add(skew))
    };
    let member_at_creation = state
        .account_incarnations(account)
        .chain(state.membership(account))
        .any(|membership| {
            state
                .joined_at(membership)
                .or_else(|| state.created_at(membership))
                .is_some_and(|joined| joined <= at.saturating_add(skew))
                && state
                    .incarnation_denials(account, membership)
                    .all(before_end)
        });
    if !member_at_creation {
        return Err(ReportError::Denied);
    }
    let losses: Vec<_> = state
        .device_losses()
        .filter(|(_, loss)| {
            loss.subject_account_id == account
                && loss.device_id == device
                && loss.device_generation == generation
        })
        .collect();
    let active = authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|d| d.device_id == device && d.device_generation == generation);
    if (!active && losses.is_empty()) || losses.iter().any(|(id, _)| !before_end(*id)) {
        return Err(ReportError::Denied);
    }
    authority
        .manifests()
        .active_device(account, manifest, device, generation)
        .map(|entry| entry.signing_public_key)
        .ok_or(ReportError::Denied)
}
/// `s` is `report`'s own statement, decoded once by the caller.
pub(super) fn verified(
    authority: &AcceptedRoomAccountAuthority,
    state: &GovernanceState,
    room: RoomId,
    report: &SignedReport,
    s: &ReportStatement,
    now: u64,
) -> Result<(), ReportError> {
    if s.room_id != room || !report_fresh(s.created_at_ms, now) {
        return Err(ReportError::Denied);
    }
    if s.target_account
        .is_some_and(|target| staff_at(state, target, s.created_at_ms))
    {
        return Err(ReportError::TargetIsStaff);
    }
    hub_crypto::reporting::verify_space_report(
        key_at(
            authority,
            state,
            s.reporter,
            s.author_manifest_id,
            s.device_id,
            s.device_generation,
            s.created_at_ms,
        )?,
        report,
    )?;
    Ok(())
}
