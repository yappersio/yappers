//! Scoped-room desktop commands' state methods for the Space's AutoMod rules
//! (2026-11-27): the link filter, mention limit and spam thresholds beside
//! the word filter. The settings cross as one input; domains as a list of
//! hosts the backend normalises. Every name and bound is checked before the
//! device is unlocked, as the word filter's own inputs are.
//!
//! Setting AutoMod needs `moderate_messages` (`scoped_rejected` without it),
//! and every invalid value is `scoped_invalid_input`. A send a link or
//! mention rule blocks is `scoped_word_filter_blocked`, whichever send command
//! it comes through.

use hub_app::{ScopedAutoMod, ScopedAutoModRule, normalize_domain_input};
use hub_core::room_scoped_control::{RoomAutoModAction, RoomAutoModLinkMode, RoomAutoModSetAction};
use hub_core::wire::WireVersion;
use serde::{Deserialize, Serialize};

use super::scoped_roles::ScopedOperationsResponse;
use super::scoped_roles::scoped_operations_response;
use super::scoped_spaces::{
    map_scoped_room_error, parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input,
};
use super::{DesktopState, DesktopStateError, encode_id};

// -- Input types --

/// The whole AutoMod rule as the frontend sends it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopedAutoModInput {
    link_mode: String,
    link_action: String,
    link_exempt_role: Option<String>,
    link_domains: Vec<String>,
    mention_limit: u8,
    mention_action: String,
    repeat_count: u8,
    repeat_window_seconds: u16,
    rate_count: u8,
    exempt_roles: Vec<String>,
}

// -- Response DTOs --

/// Mirrors [`ScopedAutoMod`], plus whether the local account may change it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedAutoModResponse {
    link_mode: &'static str,
    link_action: &'static str,
    link_exempt_role: Option<String>,
    link_domains: Vec<String>,
    mention_limit: u8,
    mention_action: &'static str,
    repeat_count: u8,
    repeat_window_seconds: u16,
    rate_count: u8,
    exempt_roles: Vec<String>,
    can_moderate: bool,
}

fn mode_name(mode: RoomAutoModLinkMode) -> &'static str {
    match mode {
        RoomAutoModLinkMode::BLOCK_ALL => "blockAll",
        RoomAutoModLinkMode::ALLOW => "allow",
        RoomAutoModLinkMode::BLOCK => "block",
        _ => "off",
    }
}

fn parse_mode(value: &str) -> Result<RoomAutoModLinkMode, DesktopStateError> {
    match value {
        "off" => Ok(RoomAutoModLinkMode::OFF),
        "blockAll" => Ok(RoomAutoModLinkMode::BLOCK_ALL),
        "allow" => Ok(RoomAutoModLinkMode::ALLOW),
        "block" => Ok(RoomAutoModLinkMode::BLOCK),
        _ => Err(scoped_invalid_input()),
    }
}

fn action_name(action: RoomAutoModAction) -> &'static str {
    if action == RoomAutoModAction::BLOCK {
        "block"
    } else {
        "hold"
    }
}

fn parse_action(value: &str) -> Result<RoomAutoModAction, DesktopStateError> {
    match value {
        "hold" => Ok(RoomAutoModAction::HOLD),
        "block" => Ok(RoomAutoModAction::BLOCK),
        _ => Err(scoped_invalid_input()),
    }
}

/// The rule the input names, every part checked as its wire form will be,
/// before anything is unlocked.
fn parse_rule(input: &ScopedAutoModInput) -> Result<ScopedAutoModRule, DesktopStateError> {
    let link_exempt_role = input
        .link_exempt_role
        .as_deref()
        .map(parse_scoped_operation_id)
        .transpose()?;
    let mut exempt_roles = input
        .exempt_roles
        .iter()
        .map(|role| parse_scoped_operation_id(role))
        .collect::<Result<Vec<_>, _>>()?;
    exempt_roles.sort();
    exempt_roles.dedup();
    if exempt_roles.len() > hub_app::AUTOMOD_EXEMPT_ROLES_MAX {
        return Err(scoped_invalid_input());
    }
    let mut link_domains = Vec::with_capacity(input.link_domains.len());
    for domain in &input.link_domains {
        let Some(domain) = normalize_domain_input(domain) else {
            return Err(scoped_invalid_input());
        };
        if !link_domains.contains(&domain) {
            link_domains.push(domain);
        }
    }
    link_domains.sort();
    if link_domains.len() > hub_app::AUTOMOD_DOMAIN_MAX {
        return Err(scoped_invalid_input());
    }
    let settings = RoomAutoModSetAction {
        version: WireVersion::new(),
        link_mode: parse_mode(&input.link_mode)?,
        link_action: parse_action(&input.link_action)?,
        link_exempt_role,
        mention_limit: input.mention_limit,
        mention_action: parse_action(&input.mention_action)?,
        repeat_count: input.repeat_count,
        repeat_window_seconds: input.repeat_window_seconds,
        rate_count: input.rate_count,
        exempt_roles: hub_core::bounded::BoundedVec::new(exempt_roles.clone())
            .map_err(|_| scoped_invalid_input())?,
        ext: Default::default(),
    };
    settings
        .validate_shape()
        .map_err(|_| scoped_invalid_input())?;
    Ok(ScopedAutoModRule {
        link_mode: settings.link_mode,
        link_action: settings.link_action,
        link_exempt_role,
        link_domains,
        mention_limit: input.mention_limit,
        mention_action: settings.mention_action,
        repeat_count: input.repeat_count,
        repeat_window_seconds: input.repeat_window_seconds,
        rate_count: input.rate_count,
        exempt_roles,
    })
}

fn automod_response(automod: ScopedAutoMod) -> ScopedAutoModResponse {
    ScopedAutoModResponse {
        link_mode: mode_name(automod.link_mode),
        link_action: action_name(automod.link_action),
        link_exempt_role: automod
            .link_exempt_role
            .map(|role| encode_id(role.as_bytes())),
        link_domains: automod.link_domains,
        mention_limit: automod.mention_limit,
        mention_action: action_name(automod.mention_action),
        repeat_count: automod.repeat_count,
        repeat_window_seconds: automod.repeat_window_seconds,
        rate_count: automod.rate_count,
        exempt_roles: automod
            .exempt_roles
            .into_iter()
            .map(|role| encode_id(role.as_bytes()))
            .collect(),
        can_moderate: automod.can_moderate,
    }
}

impl DesktopState {
    /// The Space's AutoMod rules; needs membership and signs nothing.
    pub async fn scoped_automod(
        &self,
        space_id: String,
    ) -> Result<ScopedAutoModResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.read().await;
        self.ready_account()?;
        let automod = self
            .app
            .scoped_rooms()
            .automod(room_id)
            .map_err(map_scoped_room_error)?;
        Ok(automod_response(automod))
    }

    /// Makes the given rule the Space's AutoMod rule, writing only what
    /// changes; needs `moderate_messages`.
    pub async fn scoped_set_automod(
        &self,
        space_id: String,
        rule: ScopedAutoModInput,
    ) -> Result<ScopedOperationsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let rule = parse_rule(&rule)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_word_filter_write(|device, now| scoped.set_automod(device, room_id, &rule, now))
            .await
            .map(scoped_operations_response)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::state::ScopedErrorKind;

    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    fn input() -> ScopedAutoModInput {
        ScopedAutoModInput {
            link_mode: "allow".to_owned(),
            link_action: "block".to_owned(),
            link_exempt_role: None,
            link_domains: vec!["WWW.Example.com".to_owned(), "example.org".to_owned()],
            mention_limit: 5,
            mention_action: "hold".to_owned(),
            repeat_count: 3,
            repeat_window_seconds: 30,
            rate_count: 7,
            exempt_roles: Vec::new(),
        }
    }

    fn assert_refused<T: std::fmt::Debug>(
        result: Result<T, DesktopStateError>,
        kind: ScopedErrorKind,
    ) {
        match result {
            Err(DesktopStateError::Scoped(refused)) => assert_eq!(refused, kind),
            other => panic!("expected {kind:?}, got {other:?}"),
        }
    }

    #[test]
    fn automod_names_parse_only_their_own_values() {
        for (name, parsed) in [
            ("off", RoomAutoModLinkMode::OFF),
            ("blockAll", RoomAutoModLinkMode::BLOCK_ALL),
            ("allow", RoomAutoModLinkMode::ALLOW),
            ("block", RoomAutoModLinkMode::BLOCK),
        ] {
            assert_eq!(parse_mode(name).unwrap(), parsed);
            assert_eq!(mode_name(parsed), name);
        }
        for (name, parsed) in [
            ("hold", RoomAutoModAction::HOLD),
            ("block", RoomAutoModAction::BLOCK),
        ] {
            assert_eq!(parse_action(name).unwrap(), parsed);
            assert_eq!(action_name(parsed), name);
        }
        for refused in ["", "Allow", "mask"] {
            assert!(parse_mode(refused).is_err());
        }
        for refused in ["", "Block", "mask"] {
            assert!(parse_action(refused).is_err());
        }
    }

    #[test]
    fn an_automod_rule_is_checked_before_anything_is_unlocked() {
        let rule = parse_rule(&input()).unwrap();
        assert_eq!(rule.link_domains, ["example.com", "example.org"]);
        for (field, value) in [
            ("mention_limit", 51),
            ("repeat_count", 21),
            ("rate_count", 101),
        ] {
            let mut invalid = input();
            match field {
                "mention_limit" => invalid.mention_limit = value,
                "repeat_count" => invalid.repeat_count = value,
                _ => invalid.rate_count = value,
            }
            assert!(parse_rule(&invalid).is_err(), "{field}");
        }
        let mut invalid = input();
        invalid.link_action = "mask".to_owned();
        assert!(parse_rule(&invalid).is_err());
        let mut invalid = input();
        invalid.link_domains = vec!["not a host".to_owned()];
        assert!(parse_rule(&invalid).is_err());
        let mut invalid = input();
        invalid.exempt_roles = vec!["0".repeat(64)];
        assert!(parse_rule(&invalid).is_err());
    }

    #[tokio::test]
    async fn the_owner_sets_and_reads_automod() {
        let (_directory, owner) = ready_state().await;
        let created = owner
            .scoped_create_space("AutoMod Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();

        let written = owner
            .scoped_set_automod(space_id.clone(), input())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(written).unwrap()["operationIds"]
                .as_array()
                .unwrap()
                .len(),
            // The settings and the one page its two domains fill.
            2
        );
        let read = owner.scoped_automod(space_id.clone()).await.unwrap();
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            json!({
                "linkMode": "allow",
                "linkAction": "block",
                "linkExemptRole": null,
                "linkDomains": ["example.com", "example.org"],
                "mentionLimit": 5,
                "mentionAction": "hold",
                "repeatCount": 3,
                "repeatWindowSeconds": 30,
                "rateCount": 7,
                "exemptRoles": [],
                "canModerate": true,
            })
        );

        let mut invalid = input();
        invalid.link_domains = vec!["https://".to_owned()];
        assert_refused(
            owner.scoped_set_automod(space_id.clone(), invalid).await,
            ScopedErrorKind::InvalidInput,
        );
    }
}
