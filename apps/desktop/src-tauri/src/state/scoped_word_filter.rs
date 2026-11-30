//! Scoped-room desktop commands' state methods for the Space's word filter
//! and its review queue (test round 1, T34): reading and setting the rule,
//! the queue of held messages, approving one, and the check a composer runs
//! before sending. Beside `scoped_moderation.rs` rather than folded into it;
//! reuses `scoped_spaces.rs`' id parsers, message DTO and error mapping.
//!
//! An entry crosses as `{ text, matchMode, action }` -- `matchMode` `word`
//! or `prefix` (shown `salak*`), `action` `mask`, `hold` or `block` -- and a
//! built-in list as `{ list, action }`, `list` `english` or `turkish`. Every
//! name, entry and bound is checked before the device is unlocked: an
//! unknown name, an entry over 64 bytes, padded, holding a control
//! character or `*` or no letter or digit, more than 1,000 entries, a list
//! named twice and hold days outside 1 to 90 are `scoped_invalid_input`.
//! Setting the filter or approving needs `moderate_messages`
//! (`scoped_rejected` without it); an approval of a revision that waits for
//! review no more -- edited, deleted, approved or gone meanwhile -- is
//! `scoped_not_found`. A send the filter blocks is
//! `scoped_word_filter_blocked`, whichever send command it comes through.
//!
//! Every write keeps `scoped_spaces.rs`' own order -- inputs parsed first,
//! the device unlocked with no lock held, the binding checked under
//! `self.operations` -- and reads the clock only after that.

use hub_app::{
    ScopedHeldMessage, ScopedOutgoingTextCheck, ScopedRoomError, ScopedWordFilter,
    ScopedWordFilterRule,
};
use hub_core::{
    bounded::{BoundedString, BoundedVec},
    limits::{ROOM_WORD_FILTER_PAGE_ENTRIES, ROOM_WORD_FILTER_PAGES},
    room_scoped_control::{
        RoomWordFilterAction, RoomWordFilterEntry, RoomWordFilterMatch, RoomWordFilterPreset,
        RoomWordFilterPresetList, RoomWordFilterSetAction,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use serde::{Deserialize, Serialize};

use super::scoped_roles::{ScopedOperationsResponse, scoped_operations_response};
use super::scoped_space_settings::ScopedOperationResponse;
use super::scoped_spaces::{
    ScopedMessageDto, map_scoped_projection_error, map_scoped_room_error, parse_scoped_channel_id,
    parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input, scoped_message_dto,
    scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

// -- Input types --

/// One word-filter entry as the frontend names it (see this module's own
/// doc).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopedWordFilterEntryInput {
    text: String,
    match_mode: String,
    action: String,
}

/// One built-in list as the frontend switches it on (see this module's own
/// doc).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopedWordFilterPresetInput {
    list: String,
    action: String,
}

// -- Response DTOs --

/// Mirrors [`ScopedWordFilter`]: every entry in page order, the lists
/// switched on, the days a held message waits, and whether the local
/// account may change the filter and review.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedWordFilterResponse {
    entries: Vec<ScopedWordFilterEntryDto>,
    presets: Vec<ScopedWordFilterPresetDto>,
    hold_days: u8,
    can_moderate: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedWordFilterEntryDto {
    text: String,
    match_mode: &'static str,
    action: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedWordFilterPresetDto {
    list: &'static str,
    action: &'static str,
}

/// The Space's messages that wait for review, newest first, each with its
/// channel and the message as a page shows it, `review` set.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedHeldMessagesResponse {
    messages: Vec<ScopedHeldMessageDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedHeldMessageDto {
    channel_id: String,
    message: ScopedMessageDto,
}

/// Mirrors [`ScopedOutgoingTextCheck`]: the entries, by label, that refuse
/// the text and those that would hold it for review.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOutgoingTextCheckResponse {
    blocked: Vec<String>,
    held: Vec<String>,
    blocked_reasons: Vec<&'static str>,
    held_reasons: Vec<&'static str>,
}

// -- Wire names --

fn match_name(match_mode: RoomWordFilterMatch) -> &'static str {
    if match_mode == RoomWordFilterMatch::PREFIX {
        "prefix"
    } else {
        "word"
    }
}

fn parse_match(value: &str) -> Result<RoomWordFilterMatch, DesktopStateError> {
    match value {
        "word" => Ok(RoomWordFilterMatch::WORD),
        "prefix" => Ok(RoomWordFilterMatch::PREFIX),
        _ => Err(scoped_invalid_input()),
    }
}

fn action_name(action: RoomWordFilterAction) -> &'static str {
    if action == RoomWordFilterAction::MASK {
        "mask"
    } else if action == RoomWordFilterAction::HOLD {
        "hold"
    } else {
        "block"
    }
}

fn parse_action(value: &str) -> Result<RoomWordFilterAction, DesktopStateError> {
    match value {
        "mask" => Ok(RoomWordFilterAction::MASK),
        "hold" => Ok(RoomWordFilterAction::HOLD),
        "block" => Ok(RoomWordFilterAction::BLOCK),
        _ => Err(scoped_invalid_input()),
    }
}

fn list_name(list: RoomWordFilterPresetList) -> &'static str {
    if list == RoomWordFilterPresetList::TURKISH {
        "turkish"
    } else {
        "english"
    }
}

fn parse_list(value: &str) -> Result<RoomWordFilterPresetList, DesktopStateError> {
    match value {
        "english" => Ok(RoomWordFilterPresetList::ENGLISH),
        "turkish" => Ok(RoomWordFilterPresetList::TURKISH),
        _ => Err(scoped_invalid_input()),
    }
}

/// The rule `entries`, `presets` and `hold_days` name, every part checked
/// as its wire form will be (see this module's own doc).
fn parse_word_filter_rule(
    entries: &[ScopedWordFilterEntryInput],
    presets: &[ScopedWordFilterPresetInput],
    hold_days: u8,
) -> Result<ScopedWordFilterRule, DesktopStateError> {
    if entries.len() > ROOM_WORD_FILTER_PAGES * ROOM_WORD_FILTER_PAGE_ENTRIES {
        return Err(scoped_invalid_input());
    }
    let entries = entries
        .iter()
        .map(|entry| {
            let parsed = RoomWordFilterEntry {
                text: BoundedString::new(entry.text.clone()).map_err(|_| scoped_invalid_input())?,
                match_mode: parse_match(&entry.match_mode)?,
                action: parse_action(&entry.action)?,
            };
            parsed
                .validate_shape()
                .map_err(|_| scoped_invalid_input())?;
            Ok(parsed)
        })
        .collect::<Result<Vec<_>, DesktopStateError>>()?;
    let mut presets = presets
        .iter()
        .map(|preset| {
            Ok(RoomWordFilterPreset {
                list: parse_list(&preset.list)?,
                action: parse_action(&preset.action)?,
            })
        })
        .collect::<Result<Vec<_>, DesktopStateError>>()?;
    presets.sort_by_key(|preset| preset.list.code());
    // The writer's bound, checked here too so nothing is unlocked for a rule it refuses.
    if !(1..=hub_core::limits::ROOM_WORD_FILTER_MAX_HOLD_DAYS).contains(&hold_days) {
        return Err(scoped_invalid_input());
    }
    // The settings' own shape: each list once.
    let settings = RoomWordFilterSetAction {
        version: WireVersion::new(),
        presets: BoundedVec::new(presets.clone()).map_err(|_| scoped_invalid_input())?,
        hold_days,
        ext: Default::default(),
    };
    settings
        .validate_shape()
        .map_err(|_| scoped_invalid_input())?;
    Ok(ScopedWordFilterRule {
        entries,
        presets,
        hold_days,
    })
}

fn scoped_word_filter_response(filter: ScopedWordFilter) -> ScopedWordFilterResponse {
    ScopedWordFilterResponse {
        entries: filter
            .entries
            .into_iter()
            .map(|entry| ScopedWordFilterEntryDto {
                text: entry.text.into_inner(),
                match_mode: match_name(entry.match_mode),
                action: action_name(entry.action),
            })
            .collect(),
        presets: filter
            .presets
            .into_iter()
            .map(|preset| ScopedWordFilterPresetDto {
                list: list_name(preset.list),
                action: action_name(preset.action),
            })
            .collect(),
        hold_days: filter.hold_days,
        can_moderate: filter.can_moderate,
    }
}

fn scoped_held_message_dto(held: ScopedHeldMessage) -> ScopedHeldMessageDto {
    ScopedHeldMessageDto {
        channel_id: encode_id(held.channel_id.as_bytes()),
        message: scoped_message_dto(held.message),
    }
}

impl DesktopState {
    /// The Space's word filter; needs membership. Signs nothing, so this
    /// never unlocks the device.
    pub async fn scoped_word_filter(
        &self,
        space_id: String,
    ) -> Result<ScopedWordFilterResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let filter = self
            .app
            .scoped_rooms()
            .word_filter(room_id)
            .map_err(map_scoped_room_error)?;
        Ok(scoped_word_filter_response(filter))
    }

    /// Makes the given rule the Space's word filter, writing only what
    /// changes: `operationIds` is empty when nothing does. Needs
    /// `moderate_messages`.
    pub async fn scoped_set_word_filter(
        &self,
        space_id: String,
        entries: Vec<ScopedWordFilterEntryInput>,
        presets: Vec<ScopedWordFilterPresetInput>,
        hold_days: u8,
    ) -> Result<ScopedOperationsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let rule = parse_word_filter_rule(&entries, &presets, hold_days)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_word_filter_write(|device, now| {
            scoped.set_word_filter(device, room_id, &rule, now)
        })
        .await
        .map(scoped_operations_response)
    }

    /// Approves one revision of a message the word filter holds; needs
    /// `moderate_messages` and access to the channel.
    pub async fn scoped_approve_message(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        revision_operation_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        let revision_operation_id = parse_scoped_operation_id(&revision_operation_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_word_filter_write(|device, now| {
            scoped.approve_message(
                device,
                room_id,
                channel_id,
                create_operation_id,
                revision_operation_id,
                now,
            )
        })
        .await
        .map(ScopedOperationResponse::new)
    }

    /// The Space's messages that wait for review; needs
    /// `moderate_messages`. Reading them decrypts, so the device is
    /// unlocked for the call.
    pub async fn scoped_held_messages(
        &self,
        space_id: String,
    ) -> Result<ScopedHeldMessagesResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self
            .app
            .scoped_rooms()
            .held_messages(device.signing_device(), room_id);
        let held = result.map_err(map_scoped_projection_error)?;
        Ok(ScopedHeldMessagesResponse {
            messages: held.into_iter().map(scoped_held_message_dto).collect(),
        })
    }

    /// What the Space's word filter makes of `text` if it were sent now: the
    /// composer's check before sending. Needs membership; signs nothing.
    /// `references` are the text's references as a send passes them; the
    /// people and roles they name count toward AutoMod's mention limit.
    pub async fn scoped_check_outgoing_text(
        &self,
        space_id: String,
        text: String,
        references: Option<Vec<super::ScopedTextReferenceInput>>,
    ) -> Result<ScopedOutgoingTextCheckResponse, DesktopStateError> {
        let refs = super::scoped_spaces::text_refs_for_caption(&text, references.as_deref());
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let ScopedOutgoingTextCheck {
            blocked,
            held,
            blocked_reasons,
            held_reasons,
        } = self
            .app
            .scoped_rooms()
            .check_outgoing_text(room_id, &text, &refs)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedOutgoingTextCheckResponse {
            blocked,
            held,
            blocked_reasons: blocked_reasons
                .into_iter()
                .map(|reason| reason.name())
                .collect(),
            held_reasons: held_reasons
                .into_iter()
                .map(|reason| reason.name())
                .collect(),
        })
    }

    /// The writes' shared order (see this module's own doc): `author` runs
    /// under `self.operations` with the unlocked device and the time read
    /// there.
    pub(super) async fn scoped_word_filter_write<T>(
        &self,
        author: impl FnOnce(&DeviceKeyBundle, u64) -> Result<T, ScopedRoomError>,
    ) -> Result<T, DesktopStateError> {
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let clock = now_ms();
        let result = clock.map(|now| author(device.signing_device(), now));
        result?.map_err(map_scoped_room_error)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::state::ScopedErrorKind;

    /// A fresh account, no network; the directory owns the vault and store
    /// files and must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    fn entry(text: &str, match_mode: &str, action: &str) -> ScopedWordFilterEntryInput {
        ScopedWordFilterEntryInput {
            text: text.to_owned(),
            match_mode: match_mode.to_owned(),
            action: action.to_owned(),
        }
    }

    fn preset(list: &str, action: &str) -> ScopedWordFilterPresetInput {
        ScopedWordFilterPresetInput {
            list: list.to_owned(),
            action: action.to_owned(),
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
    fn word_filter_names_parse_only_their_own_values() {
        for (name, parsed) in [
            ("word", RoomWordFilterMatch::WORD),
            ("prefix", RoomWordFilterMatch::PREFIX),
        ] {
            assert_eq!(parse_match(name).unwrap(), parsed);
            assert_eq!(match_name(parsed), name);
        }
        for (name, parsed) in [
            ("mask", RoomWordFilterAction::MASK),
            ("hold", RoomWordFilterAction::HOLD),
            ("block", RoomWordFilterAction::BLOCK),
        ] {
            assert_eq!(parse_action(name).unwrap(), parsed);
            assert_eq!(action_name(parsed), name);
        }
        for (name, parsed) in [
            ("english", RoomWordFilterPresetList::ENGLISH),
            ("turkish", RoomWordFilterPresetList::TURKISH),
        ] {
            assert_eq!(parse_list(name).unwrap(), parsed);
            assert_eq!(list_name(parsed), name);
        }
        for refused in ["", "Word", "whole"] {
            assert!(parse_match(refused).is_err());
        }
        for refused in ["", "Mask", "delete"] {
            assert!(parse_action(refused).is_err());
        }
        for refused in ["", "English", "german"] {
            assert!(parse_list(refused).is_err());
        }
    }

    #[test]
    fn a_word_filter_rule_is_checked_before_anything_is_unlocked() {
        let rule = parse_word_filter_rule(
            &[entry("salak", "prefix", "hold")],
            &[preset("turkish", "hold"), preset("english", "mask")],
            7,
        )
        .unwrap();
        assert_eq!(rule.entries.len(), 1);
        // The lists cross in any order and are kept ascending.
        assert_eq!(rule.presets[0].list, RoomWordFilterPresetList::ENGLISH);

        let long = "a".repeat(65);
        for entries in [
            vec![entry(&long, "word", "mask")],
            vec![entry(" spam", "word", "mask")],
            vec![entry("sp*m", "word", "mask")],
            vec![entry("!!!", "word", "mask")],
            vec![entry("spam", "whole", "mask")],
            vec![entry("spam", "word", "delete")],
            (0..1_001)
                .map(|index| entry(&format!("word{index}"), "word", "mask"))
                .collect(),
        ] {
            assert!(parse_word_filter_rule(&entries, &[], 7).is_err());
        }
        for (presets, hold_days) in [
            (
                vec![preset("english", "mask"), preset("english", "hold")],
                7,
            ),
            (vec![preset("dutch", "mask")], 7),
            (Vec::new(), 0),
            (Vec::new(), 91),
        ] {
            assert!(parse_word_filter_rule(&[], &presets, hold_days).is_err());
        }
    }

    #[tokio::test]
    async fn the_owner_sets_reads_and_checks_the_word_filter() {
        let (_directory, owner) = ready_state().await;
        let created = owner
            .scoped_create_space("Filter Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();

        let written = owner
            .scoped_set_word_filter(
                space_id.clone(),
                vec![
                    entry("spam", "word", "block"),
                    entry("salak", "prefix", "hold"),
                ],
                vec![preset("english", "mask")],
                3,
            )
            .await
            .unwrap();
        let written = serde_json::to_value(written).unwrap();
        // The settings and page 0.
        assert_eq!(written["operationIds"].as_array().unwrap().len(), 2);

        let filter = owner.scoped_word_filter(space_id.clone()).await.unwrap();
        assert_eq!(
            serde_json::to_value(filter).unwrap(),
            json!({
                "entries": [
                    { "text": "spam", "matchMode": "word", "action": "block" },
                    { "text": "salak", "matchMode": "prefix", "action": "hold" },
                ],
                "presets": [{ "list": "english", "action": "mask" }],
                "holdDays": 3,
                "canModerate": true,
            })
        );

        let check = owner
            .scoped_check_outgoing_text(space_id.clone(), "buy SPAM, salaklar".to_owned(), None)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(check).unwrap(),
            json!({
                "blocked": ["spam"],
                "held": ["salak*"],
                "blockedReasons": [],
                "heldReasons": [],
            })
        );
        let held = owner.scoped_held_messages(space_id.clone()).await.unwrap();
        assert_eq!(
            serde_json::to_value(held).unwrap(),
            json!({ "messages": Value::Array(Vec::new()) })
        );

        assert_refused(
            owner
                .scoped_set_word_filter(space_id.clone(), Vec::new(), Vec::new(), 0)
                .await,
            ScopedErrorKind::InvalidInput,
        );
        // A channel this account does not read, deleted meanwhile or never
        // there, holds nothing to approve.
        let unknown = "0".repeat(64);
        assert_refused(
            owner
                .scoped_approve_message(space_id, unknown.clone(), unknown.clone(), unknown)
                .await,
            ScopedErrorKind::NoChannelAccess,
        );
    }
}
