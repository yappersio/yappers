//! Hold/Block uses signed causal context, never a device's admission order.
use super::*;

impl<'a> FilterRule<'a> {
    pub(super) fn at_revision(
        app: &crate::HubApp,
        state: &'a GovernanceState,
        revision: &SignedRoomScopedOperation,
    ) -> Result<Self, ScopedRoomError> {
        let body = &revision.unsigned.id_body;
        let Some((anchor, anchored_at)) =
            index::revision_anchor(app, body.scope.room_id, revision.unsigned.operation_id)?
        else {
            let (settings, pages) =
                state.word_filter_at(body.created_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS));
            return Ok(Self { settings, pages });
        };
        if !super::super::moderation::anchor_is_fresh(body.created_at_ms, anchored_at) {
            return Ok(Self::current(state));
        }
        let heads = index::anchor_heads(&anchor);
        use hub_core::room_scoped_governance::{SpaceField, SubjectKey};
        let subjects: Vec<_> = std::iter::once(SubjectKey::SpaceField(SpaceField::WordFilter))
            .chain(
                (0..hub_core::limits::ROOM_WORD_FILTER_PAGES)
                    .filter_map(|page| u8::try_from(page).ok())
                    .map(SubjectKey::WordFilterPage),
            )
            .collect();
        let records = governance::records_at(app, body.scope.room_id, &heads, &subjects)?;
        let mut settings = None;
        let mut pages = BTreeMap::new();
        for version in state.word_filter_versions() {
            if !governance::anchor_holds(app, body.scope.room_id, &heads, version.operation_id)? {
                // Re-anchoring to old heads must not extend a rule's grace indefinitely.
                if super::super::moderation::omitted_rule_is_stale(
                    body.created_at_ms,
                    version.created_at_ms,
                ) {
                    return Ok(Self::current(state));
                }
                continue;
            }
            if records.contains(&version.operation_id) {
                match &version.part {
                    GovernanceWordFilterPart::Settings(_) => settings = Some(version),
                    GovernanceWordFilterPart::Page { page, .. } => {
                        pages.insert(*page, version);
                    }
                }
            }
        }
        Ok(Self {
            settings,
            pages: pages.into_values().collect(),
        })
    }
}
