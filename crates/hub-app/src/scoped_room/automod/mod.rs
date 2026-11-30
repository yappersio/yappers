//! The Space's AutoMod rules (2026-11-27): its link filter, mention limit and
//! spam counters, beside the word filter and enforced by every member's
//! device the same way. The rules are signed Space governance (AUTOMOD_SET)
//! and the link-domain list is pages of AUTOMOD_LINK_DOMAINS_SET, each a
//! subject of its own, so two moderators editing different parts each win
//! theirs. The owner, Admins and the configured exempt roles are exempt from
//! every rule.
//!
//! A link is judged after its host is normalised (punycode, case, `www.`,
//! trailing dot) against the mode and the at most 200 listed domains. A
//! mention is a distinct `@name` token, counted once per name, or a person or
//! role a reference names, counted once each (`mentions::count_with_refs`). The spam
//! rules read the author's own previous messages from the content index
//! (`spam`), so the same stored messages give the same verdict on every
//! device, whatever order they arrived in and across restarts; nothing is
//! kept in memory. A violation holds the message for review; a link or
//! mention rule may instead block, which also makes an honest sender refuse
//! the text.

mod links;
mod mentions;
mod spam;
#[cfg(test)]
mod tests;

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    bounded::BoundedString,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, ROOM_AUTOMOD_DOMAIN_BYTES, ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES,
        ROOM_AUTOMOD_DOMAIN_PAGES, ROOM_AUTOMOD_EXEMPT_ROLES, ROOM_AUTOMOD_MAX_MENTIONS,
        ROOM_AUTOMOD_MAX_RATE_COUNT, ROOM_AUTOMOD_MAX_REPEAT_COUNT,
        ROOM_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS,
    },
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomAutoModAction, RoomAutoModLinkDomainsSetAction, RoomAutoModLinkMode,
        RoomAutoModSetAction, RoomScopedControlAction,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{
    GovernanceAutoModPart, GovernanceAutoModVersion, GovernanceState, ScopedRejectReason,
};

pub(super) use self::spam::text_fingerprint;
use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, channel_settings, governance, index,
    text_refs::{ScopedTextReferenceTarget, ShownRef},
};
use crate::StateInvalidationScope;
use hub_core::channel_message_payload::{TextRef, TextRefTarget, valid_text_refs};

/// Why AutoMod holds or blocks a message; the review queue names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScopedAutoModReason {
    Link,
    Mentions,
    Repeat,
    Rate,
}

impl ScopedAutoModReason {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::Mentions => "mentions",
            Self::Repeat => "repeat",
            Self::Rate => "rate",
        }
    }
}

/// The Space's AutoMod rules as its members read them: the settings, every
/// current page's domains in page order, and whether the local account holds
/// `moderate_messages`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAutoMod {
    pub link_mode: RoomAutoModLinkMode,
    pub link_action: RoomAutoModAction,
    pub link_exempt_role: Option<RoomOperationId>,
    pub link_domains: Vec<String>,
    pub mention_limit: u8,
    pub mention_action: RoomAutoModAction,
    pub repeat_count: u8,
    pub repeat_window_seconds: u16,
    pub rate_count: u8,
    pub exempt_roles: Vec<RoomOperationId>,
    pub can_moderate: bool,
}

/// The whole AutoMod rule [`ScopedRoomUseCases::set_automod`] makes current.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAutoModRule {
    pub link_mode: RoomAutoModLinkMode,
    pub link_action: RoomAutoModAction,
    pub link_exempt_role: Option<RoomOperationId>,
    pub link_domains: Vec<String>,
    pub mention_limit: u8,
    pub mention_action: RoomAutoModAction,
    pub repeat_count: u8,
    pub repeat_window_seconds: u16,
    pub rate_count: u8,
    pub exempt_roles: Vec<RoomOperationId>,
}

/// One version of the whole AutoMod rule: the settings record and the page
/// records it is made of.
struct AutoModRule<'a> {
    settings: Option<&'a GovernanceAutoModVersion>,
    pages: Vec<&'a GovernanceAutoModVersion>,
}

impl<'a> AutoModRule<'a> {
    fn current(state: &'a GovernanceState) -> Self {
        Self {
            settings: state.automod_settings(),
            pages: state.automod_domain_pages().collect(),
        }
    }

    fn at_revision(
        app: &crate::HubApp,
        state: &'a GovernanceState,
        revision: &SignedRoomScopedOperation,
    ) -> Result<Self, ScopedRoomError> {
        let body = &revision.unsigned.id_body;
        let Some((anchor, anchored_at)) =
            index::revision_anchor(app, body.scope.room_id, revision.unsigned.operation_id)?
        else {
            let (settings, pages) =
                state.automod_at(body.created_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS));
            return Ok(Self { settings, pages });
        };
        if !super::moderation::anchor_is_fresh(body.created_at_ms, anchored_at) {
            return Ok(Self::current(state));
        }
        let heads = index::anchor_heads(&anchor);
        use hub_core::room_scoped_governance::{SpaceField, SubjectKey};
        let subjects: Vec<_> = std::iter::once(SubjectKey::SpaceField(SpaceField::AutoMod))
            .chain(
                (0..ROOM_AUTOMOD_DOMAIN_PAGES)
                    .filter_map(|page| u8::try_from(page).ok())
                    .map(SubjectKey::AutoModDomainPage),
            )
            .collect();
        let records = governance::records_at(app, body.scope.room_id, &heads, &subjects)?;
        let mut settings = None;
        let mut pages = BTreeMap::new();
        for version in state.automod_versions() {
            if !governance::anchor_holds(app, body.scope.room_id, &heads, version.operation_id)? {
                if super::moderation::omitted_rule_is_stale(
                    body.created_at_ms,
                    version.created_at_ms,
                ) {
                    return Ok(Self::current(state));
                }
                continue;
            }
            if records.contains(&version.operation_id) {
                match &version.part {
                    GovernanceAutoModPart::Settings(_) => settings = Some(version),
                    GovernanceAutoModPart::LinkDomains { page, .. } => {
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

    fn settings(&self) -> Option<&'a RoomAutoModSetAction> {
        match &self.settings?.part {
            GovernanceAutoModPart::Settings(settings) => Some(settings),
            GovernanceAutoModPart::LinkDomains { .. } => None,
        }
    }

    fn domains(&self) -> Vec<&'a str> {
        self.pages
            .iter()
            .flat_map(|version| match &version.part {
                GovernanceAutoModPart::LinkDomains { domains, .. } => domains.as_slice(),
                GovernanceAutoModPart::Settings(_) => &[],
            })
            .map(BoundedString::as_str)
            .collect()
    }

    /// The reasons `text`, signed at `revision`, breaks the rule.
    fn reasons(
        &self,
        app: &crate::HubApp,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        revision: &SignedRoomScopedOperation,
        text: &str,
        refs: &[ShownRef],
    ) -> Result<Vec<ScopedAutoModReason>, ScopedRoomError> {
        let Some(settings) = self.settings() else {
            return Ok(Vec::new());
        };
        let account_id = revision.unsigned.id_body.author_account_id;
        if exempt(state, account_id, settings) {
            return Ok(Vec::new());
        }
        let mut reasons = self.text_reasons(state, account_id, text, refs);
        if settings.repeat_count > 0 || settings.rate_count > 0 {
            reasons.extend(spam::reasons(
                app,
                revision.unsigned.id_body.scope.room_id,
                channel_id,
                account_id,
                revision.unsigned.operation_id,
                text,
                spam::SpamRules {
                    repeat_count: settings.repeat_count,
                    repeat_window_seconds: settings.repeat_window_seconds,
                    rate_count: settings.rate_count,
                },
            )?);
        }
        Ok(reasons)
    }

    /// The link and mention reasons for `text` by the non-exempt `account_id`: what the rule
    /// judges in text alone, without the author's previous messages.
    fn text_reasons(
        &self,
        state: &GovernanceState,
        account_id: AccountId,
        text: &str,
        refs: &[ShownRef],
    ) -> Vec<ScopedAutoModReason> {
        let Some(settings) = self.settings() else {
            return Vec::new();
        };
        let mut reasons = Vec::new();
        let link_exempt = settings
            .link_exempt_role
            .is_some_and(|role| state.member_roles(account_id).contains(&role));
        let domains = self.domains();
        if !link_exempt && links::violates(settings.link_mode, &domains, text) {
            reasons.push(ScopedAutoModReason::Link);
        }
        if settings.mention_limit > 0
            && mentions::count_with_refs(text, refs) > usize::from(settings.mention_limit)
            && !holds_moderate(state, account_id)
        {
            reasons.push(ScopedAutoModReason::Mentions);
        }
        reasons
    }

    /// The link and mention reasons for a text about to be sent now, with no
    /// signed position yet; spam needs one, so a composer does not see it.
    /// External findings 5, B10: the people and roles `refs` name count as a reader counts
    /// them.
    fn outgoing_reasons(
        &self,
        state: &GovernanceState,
        account_id: AccountId,
        text: &str,
        refs: &[ShownRef],
    ) -> Vec<ScopedAutoModReason> {
        let Some(settings) = self.settings() else {
            return Vec::new();
        };
        if exempt(state, account_id, settings) {
            return Vec::new();
        }
        self.text_reasons(state, account_id, text, refs)
    }

    fn action_for(&self, reason: ScopedAutoModReason) -> Option<RoomAutoModAction> {
        let settings = self.settings()?;
        match reason {
            ScopedAutoModReason::Link => Some(settings.link_action),
            ScopedAutoModReason::Mentions => Some(settings.mention_action),
            ScopedAutoModReason::Repeat | ScopedAutoModReason::Rate => {
                Some(RoomAutoModAction::HOLD)
            }
        }
    }
}

/// Whether `account_id` is exempt from every AutoMod rule: the owner, an
/// Admin, or a member of a configured exempt role.
fn exempt(state: &GovernanceState, account_id: AccountId, settings: &RoomAutoModSetAction) -> bool {
    if state.owner_account_id() == Some(account_id) || state.is_admin(account_id) {
        return true;
    }
    let roles = state.member_roles(account_id);
    settings
        .exempt_roles
        .as_slice()
        .iter()
        .any(|role| roles.contains(role))
}

fn holds_moderate(state: &GovernanceState, account_id: AccountId) -> bool {
    state
        .permission_of(account_id)
        .is_some_and(|held| held.contains(RoomPermissions::MODERATE_MESSAGES))
}

fn normalize_domains(
    input: &[String],
) -> Result<Vec<BoundedString<ROOM_AUTOMOD_DOMAIN_BYTES>>, ScopedRoomError> {
    let mut domains = Vec::with_capacity(input.len());
    for text in input {
        let Some(domain) = links::domain_input(text) else {
            return Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items {
                    actual: input.len(),
                    limit: ROOM_AUTOMOD_DOMAIN_PAGES * ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES,
                },
            ));
        };
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    domains.sort();
    domains
        .into_iter()
        .map(|domain| {
            BoundedString::new(domain).map_err(|_| {
                ScopedRoomError::Limit(hub_core::bounded::LimitError::Items {
                    actual: input.len(),
                    limit: ROOM_AUTOMOD_DOMAIN_PAGES * ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES,
                })
            })
        })
        .collect()
}

fn normalize_roles(input: &[RoomOperationId]) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    let mut roles = input.to_vec();
    roles.sort();
    roles.dedup();
    if roles.len() > ROOM_AUTOMOD_EXEMPT_ROLES
        || roles.iter().any(|role| role.as_bytes() == &[0; 32])
    {
        return Err(ScopedRoomError::Limit(
            hub_core::bounded::LimitError::Items {
                actual: roles.len(),
                limit: ROOM_AUTOMOD_EXEMPT_ROLES,
            },
        ));
    }
    Ok(roles)
}

impl ScopedRoomUseCases {
    /// `room_id`'s AutoMod rules (see the module doc). Requires the local
    /// account to be a current member.
    pub fn automod(&self, room_id: RoomId) -> Result<ScopedAutoMod, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        let rule = AutoModRule::current(&state);
        Ok(scoped_automod(rule, local_account_id, &state))
    }

    /// Makes `rule` the Space's AutoMod rule, writing only the parts that
    /// change: one AUTOMOD_SET and one AUTOMOD_LINK_DOMAINS_SET per page of
    /// 25 whose domains differ, in one batch. Refused before anything is
    /// signed for more than 200 domains, a malformed domain, a role named
    /// twice, or a setting outside its bound.
    pub fn set_automod(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        rule: &ScopedAutoModRule,
        now_ms: u64,
    ) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
        if rule.link_domains.len() > ROOM_AUTOMOD_DOMAIN_PAGES * ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES {
            return Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items {
                    actual: rule.link_domains.len(),
                    limit: ROOM_AUTOMOD_DOMAIN_PAGES * ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES,
                },
            ));
        }
        let domains = normalize_domains(&rule.link_domains)?;
        let roles = normalize_roles(&rule.exempt_roles)?;
        let settings = RoomAutoModSetAction {
            version: WireVersion::new(),
            link_mode: rule.link_mode,
            link_action: rule.link_action,
            link_exempt_role: rule.link_exempt_role,
            mention_limit: rule.mention_limit,
            mention_action: rule.mention_action,
            repeat_count: rule.repeat_count,
            repeat_window_seconds: rule.repeat_window_seconds,
            rate_count: rule.rate_count,
            exempt_roles: hub_core::bounded::BoundedVec::new(roles)?,
            ext: Default::default(),
        };
        settings.validate_shape().map_err(|_| {
            ScopedRoomError::Limit(hub_core::bounded::LimitError::Items {
                actual: usize::from(rule.mention_limit),
                limit: usize::from(ROOM_AUTOMOD_MAX_MENTIONS),
            })
        })?;

        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_space(&state)?;
        if !holds_moderate(&state, account_id) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::WordFilterPermissionDenied,
            ));
        }

        let current = AutoModRule::current(&state);
        let unchanged_settings = match current.settings() {
            Some(held) => *held == settings,
            None => settings == RoomAutoModSetAction::off(),
        };
        let mut controls = Vec::new();
        if !unchanged_settings {
            controls.push(RoomScopedControlAction::automod_set(&settings)?);
        }
        let held_pages: BTreeMap<u8, &[BoundedString<ROOM_AUTOMOD_DOMAIN_BYTES>]> = current
            .pages
            .iter()
            .filter_map(|version| match &version.part {
                GovernanceAutoModPart::LinkDomains { page, domains } => {
                    Some((*page, domains.as_slice()))
                }
                GovernanceAutoModPart::Settings(_) => None,
            })
            .collect();
        let mut wanted_pages = domains.chunks(ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES);
        for page in 0..ROOM_AUTOMOD_DOMAIN_PAGES {
            let page = u8::try_from(page).unwrap_or(u8::MAX);
            let wanted = wanted_pages.next().unwrap_or(&[]);
            let held = held_pages.get(&page).copied().unwrap_or(&[]);
            if wanted == held {
                continue;
            }
            let action = RoomAutoModLinkDomainsSetAction {
                version: WireVersion::new(),
                page,
                domains: hub_core::bounded::BoundedVec::new(wanted.to_vec())?,
                ext: Default::default(),
            };
            controls.push(RoomScopedControlAction::automod_link_domains_set(&action)?);
        }
        if controls.is_empty() {
            return Ok(Vec::new());
        }

        let mut signed = Vec::with_capacity(controls.len());
        for control in &controls {
            let record = governance::sign(
                &self.app,
                device,
                space,
                &local_authority,
                control,
                &signed,
                now_ms,
            )?;
            signed.push(record);
        }
        let operation_ids = signed
            .iter()
            .map(|record| record.unsigned.operation_id)
            .collect();

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        let mut scopes = vec![StateInvalidationScope::Space { room_id }];
        scopes.extend(
            super::projection::known_channel_ids(&self.app, room_id)?
                .into_iter()
                .map(|channel_id| StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }),
        );
        self.commit_operations(room_id, signed, Vec::new(), &authorities, scopes)?;
        Ok(operation_ids)
    }

    /// `text`'s link and mention reasons under the current AutoMod rule, and
    /// what each does: for the composer and the honest sender.
    pub(super) fn automod_outgoing(
        &self,
        state: &GovernanceState,
        account_id: AccountId,
        text: &str,
        refs: &[TextRef],
    ) -> Vec<(ScopedAutoModReason, RoomAutoModAction)> {
        if state.automod_versions().is_empty() || text.is_empty() {
            return Vec::new();
        }
        // The people and role references the honest send signs -- usable in the text, as a
        // reader takes them (`valid_text_refs`), naming a current member or a standing role, as
        // `text_refs::author_text_refs` keeps them -- so the composer counts what every reader
        // of the sent message counts (external findings 5, B10).
        let mut ordered = refs.to_vec();
        ordered.sort_by_key(|reference| reference.start);
        let mut ext = hub_core::channel_message_payload::ChannelMessagePayloadExt::default();
        ext.set_text_refs(&ordered);
        let named: Vec<ShownRef> = valid_text_refs(text, &ext)
            .into_iter()
            .filter_map(|reference| {
                let target = match reference.target {
                    TextRefTarget::Member(account_id) if state.is_member(account_id) => {
                        ScopedTextReferenceTarget::Member {
                            account_id,
                            named: false,
                        }
                    }
                    TextRefTarget::Role(role_id) if state.role(role_id).is_some() => {
                        ScopedTextReferenceTarget::Role { role_id }
                    }
                    TextRefTarget::Member(_)
                    | TextRefTarget::Role(_)
                    | TextRefTarget::Channel(_) => {
                        return None;
                    }
                };
                Some(ShownRef {
                    start: reference.start,
                    end: reference.end,
                    replacement: None,
                    target,
                })
            })
            .collect();
        let rule = AutoModRule::current(state);
        rule.outgoing_reasons(state, account_id, text, &named)
            .into_iter()
            .filter_map(|reason| rule.action_for(reason).map(|action| (reason, action)))
            .collect()
    }
}

fn scoped_automod(
    rule: AutoModRule<'_>,
    account_id: AccountId,
    state: &GovernanceState,
) -> ScopedAutoMod {
    let settings = rule
        .settings()
        .cloned()
        .unwrap_or_else(RoomAutoModSetAction::off);
    ScopedAutoMod {
        link_mode: settings.link_mode,
        link_action: settings.link_action,
        link_exempt_role: settings.link_exempt_role,
        link_domains: rule.domains().into_iter().map(str::to_owned).collect(),
        mention_limit: settings.mention_limit,
        mention_action: settings.mention_action,
        repeat_count: settings.repeat_count,
        repeat_window_seconds: settings.repeat_window_seconds,
        rate_count: settings.rate_count,
        exempt_roles: settings.exempt_roles.as_slice().to_vec(),
        can_moderate: holds_moderate(state, account_id),
    }
}

/// A domain a moderator typed, normalised the way the reader compares it, or
/// `None` when it is not a host.
#[must_use]
pub fn normalize_domain_input(text: &str) -> Option<String> {
    links::domain_input(text)
}

/// The current AutoMod reasons for `text` at `revision`, empty when the
/// Space has no AutoMod record.
pub(super) fn revision_reasons(
    app: &crate::HubApp,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    revision: &SignedRoomScopedOperation,
    text: &str,
    refs: &[ShownRef],
) -> Result<Vec<ScopedAutoModReason>, ScopedRoomError> {
    if state.automod_versions().is_empty() {
        return Ok(Vec::new());
    }
    let rule = AutoModRule::at_revision(app, state, revision)?;
    rule.reasons(app, state, channel_id, revision, text, refs)
}

/// External findings 5, B9: the link and mention reasons for `text` that belongs to
/// `revision` without being its body -- a poll's question and options -- judged by the rule at
/// the revision's position like its text; the spam counters judge the body alone.
pub(super) fn revision_text_reasons(
    app: &crate::HubApp,
    state: &GovernanceState,
    revision: &SignedRoomScopedOperation,
    text: &str,
) -> Result<Vec<ScopedAutoModReason>, ScopedRoomError> {
    if state.automod_versions().is_empty() {
        return Ok(Vec::new());
    }
    let rule = AutoModRule::at_revision(app, state, revision)?;
    let account_id = revision.unsigned.id_body.author_account_id;
    if rule
        .settings()
        .is_none_or(|settings| exempt(state, account_id, settings))
    {
        return Ok(Vec::new());
    }
    Ok(rule.text_reasons(state, account_id, text, &[]))
}

/// The bounds the UI and the writer share.
pub const AUTOMOD_DOMAIN_MAX: usize = ROOM_AUTOMOD_DOMAIN_PAGES * ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES;
pub const AUTOMOD_EXEMPT_ROLES_MAX: usize = ROOM_AUTOMOD_EXEMPT_ROLES;
pub const AUTOMOD_MENTION_MAX: u8 = ROOM_AUTOMOD_MAX_MENTIONS;
pub const AUTOMOD_REPEAT_MAX: u8 = ROOM_AUTOMOD_MAX_REPEAT_COUNT;
pub const AUTOMOD_REPEAT_WINDOW_MAX_SECONDS: u16 = ROOM_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS;
pub const AUTOMOD_RATE_MAX: u8 = ROOM_AUTOMOD_MAX_RATE_COUNT;
