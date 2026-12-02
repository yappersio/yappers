//! Polls in a Space or group channel: creating one, voting, ending it early,
//! listing voters, and the card a read shows.
//!
//! A poll is two records: an ordinary message whose text is exactly
//! `Poll: <question> (update to vote)` and whose extension region carries the
//! even poll marker, plus one signed definition naming that message. An
//! older client shows the fallback text and parks the definition, so nothing
//! breaks; a newer client resolves the definition and draws the card.
//!
//! The author's device seals the definition under the target message's epoch
//! key and signs it; a voter's device seals each vote the same way. The
//! definition is immutable and the smallest state id wins of several held.
//! Votes are one latest-state record per (target, voter), ordered by
//! `(revision, device_id)` like a reaction, and an empty choice set
//! withdraws while staying. The tally moves by the difference between the
//! voter's old and new counted choices, so a 5,000-voter poll is one point
//! read per render and O(1) work per vote.

use std::sync::PoisonError;

use hub_core::{
    codec::encode_canonical_body,
    direct_message::{
        DirectMessagePollError, PollExt, PollOption, PollOptions, PollQuestion,
        validate_poll_options, validate_poll_question,
    },
    ids::{AccountId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_permissions::RoomPermissions,
    room_scoped_poll::{
        PollDefinitionPayload, PollDefinitionSealHeader, PollVotePayload,
        RoomScopedPollDefinitionStateUnsigned, RoomScopedPollEndStateUnsigned,
        RoomScopedPollVoteStateUnsigned, definition_seal_aad, vote_seal_aad,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_room::{GovernanceState, ScopedRejectReason};

pub use super::poll_states::{ScopedPollOption, ScopedPollView};
use super::{
    ScopedMessageSent, ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, authoring,
    channel_settings, governance, index, poll_states, poll_sync, require_text_channel,
};

use crate::StateInvalidationScope;

/// The most voters one [`ScopedRoomUseCases::poll_voters`] answer returns.
pub const MAX_SCOPED_POLL_VOTERS: usize = 50;
/// The most vote rows one voters page scans before it stops: a deliberate
/// click over a 5,000-voter poll stays bounded.
const POLL_VOTERS_SCAN: usize = 4_096;

/// A new poll's definition before its message exists: what
/// [`ScopedRoomUseCases::create_poll`] checked, sealed and signed once the
/// message's id is known.
pub(super) struct PollDraft {
    question: PollQuestion,
    options: PollOptions,
    multiple: bool,
    show_voters: bool,
    ends_at_ms: Option<u64>,
}

impl PollDraft {
    /// External findings 5, B9: `text`, the poll message's fallback line, with each option on
    /// a line of its own after it: what an honest sender's word filter and newcomer probation
    /// judge, so an option is held to them as the question is.
    pub(super) fn judged_text(&self, text: &str) -> String {
        let mut judged = text.to_owned();
        for option in self.options.as_slice() {
            judged.push('\n');
            judged.push_str(option.as_str());
        }
        judged
    }
}

/// One page of a poll's voters, with the cursor for the next page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPollVotersPage {
    pub voters: Vec<AccountId>,
    pub next: Option<AccountId>,
}

impl ScopedRoomUseCases {
    /// Creates a poll in `channel_id`: authors its fallback message with the
    /// even marker and stores the signed definition sealed under that
    /// message's epoch key. See the module doc.
    ///
    /// Every bound is checked before anything is signed, so a modified
    /// client cannot bypass 300/80/2-10. Creation uses the message
    /// permission exactly: a member who reads the channel and holds
    /// `send_message` with write access.
    #[allow(clippy::too_many_arguments)]
    pub fn create_poll(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        question: &str,
        options: &[String],
        multiple: bool,
        show_voters: bool,
        ends_at_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let question = PollQuestion::new(question.to_owned())?;
        validate_poll_question(&question)?;
        let options = PollOptions::new(
            options
                .iter()
                .map(|option| PollOption::new(option.clone()))
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        validate_poll_options(&options)?;
        if ends_at_ms.is_some_and(|end| end == 0 || end <= now_ms) {
            return Err(DirectMessagePollError::InvalidEnd.into());
        }
        let fallback = hub_core::direct_message::poll_fallback_text(question.as_str());
        let draft = PollDraft {
            question,
            options,
            multiple,
            show_voters,
            ends_at_ms,
        };
        // The definition is sealed, signed and stored in the message's own
        // commit, so a failure leaves neither and a retry sends one message.
        let sent = self.author_text(
            device,
            room_id,
            channel_id,
            &fallback,
            &[],
            None,
            None,
            now_ms,
            Some(&draft),
            None,
        )?;
        let topic = index::channel_topic(room_id, channel_id)?;
        poll_sync::authored(&self.app, room_id, topic, sent.operation_id, true);
        Ok(sent)
    }

    /// The signed definition of `draft` on the message `target` the local
    /// account is authoring under `epoch_key`, for that message's commit.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn own_definition(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
        target: RoomOperationId,
        epoch_key: &hub_crypto::ChannelEpochKey,
        draft: &PollDraft,
    ) -> Result<poll_states::OwnDefinition, ScopedRoomError> {
        #[cfg(test)]
        if poll_states::definitions_fail() {
            return Err(hub_store::StoreError::Corrupt("test: the definition fails").into());
        }
        let payload = PollDefinitionPayload {
            version: WireVersion::new(),
            question: draft.question.clone(),
            options: draft.options.clone(),
            multiple: draft.multiple,
            show_voters: draft.show_voters,
            ends_at_ms: draft.ends_at_ms,
            ext: PollExt::default(),
        };
        let header = PollDefinitionSealHeader {
            room_id,
            channel_id,
            target_create_operation_id: target,
            author_account_id: account_id,
        };
        let aad = definition_seal_aad(&header, device.device_id(), device.generation());
        let sealed = hub_crypto::seal_poll_definition(
            epoch_key,
            &header,
            &aad,
            &encode_canonical_body(&payload)?,
            &mut OsEntropy,
        )?;
        let record = device.sign_room_scoped_poll_definition_state(
            RoomScopedPollDefinitionStateUnsigned {
                version: WireVersion::new(),
                room_id,
                channel_id,
                target_create_operation_id: target,
                author_account_id: account_id,
                membership_operation_id: membership,
                device_id: device.device_id(),
                device_generation: device.generation(),
                sealed,
                ext: Default::default(),
            },
        )?;
        Ok(poll_states::OwnDefinition {
            topic: index::channel_topic(room_id, channel_id)?,
            target,
            stored: poll_states::StoredDefinition { payload, record },
        })
    }

    /// Sets the local account's whole current choice set on the poll message
    /// `message_id` names, or withdraws it with empty `choices` (see the
    /// module doc). A change that would store the same choice set writes
    /// nothing. Refused with [`ScopedRoomError::PollNotFound`] when the
    /// message carries no definition this device holds, with
    /// [`ScopedRoomError::PollClosed`] once the poll ended, and with the
    /// reaction permission's own refusal when the account may not vote.
    #[allow(clippy::too_many_arguments)]
    pub fn set_poll_vote(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        choices: u16,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.settle_permissions(room_id, index::PermissionTarget::Channel(channel_id))?;
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        let target_id = self.poll_target(&state, room_id, channel_id, message_id)?;
        let topic = index::channel_topic(room_id, channel_id)?;
        let definition = poll_states::definition_store(self.app.store(), topic, target_id)?.ok_or(
            ScopedRoomError::PollNotFound {
                room_id,
                channel_id,
                message_id,
            },
        )?;
        let tally = poll_states::tally_store(self.app.store(), topic, target_id)?.ok_or(
            ScopedRoomError::PollNotFound {
                room_id,
                channel_id,
                message_id,
            },
        )?;
        let end = poll_states::effective_end(&definition.payload, &tally);
        if poll_states::poll_is_closed(
            definition.payload.ends_at_ms,
            (tally.ended_at_ms != 0).then_some(tally.ended_at_ms),
            now_ms,
        ) {
            return Err(ScopedRoomError::PollClosed {
                room_id,
                channel_id,
                message_id,
            });
        }
        if !poll_states::choices_fit(choices, tally.option_count, definition.payload.multiple) {
            return Err(ScopedRoomError::PollChoices {
                room_id,
                channel_id,
                message_id,
            });
        }
        let owner = self.room_owner(room_id)?;
        let guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut batch = index::IndexBatch::new(&self.app, room_id);
        let held = poll_states::vote(batch.rows(), topic, target_id, account_id)?;
        let membership = state
            .membership(account_id)
            .ok_or(ScopedRoomError::Rejected(
                ScopedRejectReason::ReactionPermissionDenied,
            ))?;
        if let Some(held) = held.as_ref()
            && held.record.unsigned.membership_operation_id == membership
            && held.choices == choices
        {
            return poll_state_id(&held.record);
        }
        let Some(found) = batch.reaction_target(target_id)? else {
            return Err(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            });
        };
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, found.epoch)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id: found.epoch,
            })?;
        let revision = held
            .as_ref()
            .map_or(0, |held| held.record.unsigned.revision)
            .saturating_add(1);
        let payload = PollVotePayload {
            version: WireVersion::new(),
            choices,
            ext: Default::default(),
        };
        let header = hub_core::room_scoped_poll::PollVoteSealHeader {
            room_id,
            channel_id,
            target_create_operation_id: target_id,
            voter_account_id: account_id,
        };
        let aad = vote_seal_aad(
            &header,
            device.device_id(),
            device.generation(),
            revision,
            now_ms.max(1),
        );
        let sealed = hub_crypto::seal_poll_vote(
            &epoch_key,
            &header,
            &aad,
            &encode_canonical_body(&payload)?,
            &mut OsEntropy,
        )?;
        let record = device.sign_room_scoped_poll_vote_state(RoomScopedPollVoteStateUnsigned {
            version: WireVersion::new(),
            room_id,
            channel_id,
            target_create_operation_id: target_id,
            voter_account_id: account_id,
            membership_operation_id: membership,
            device_id: device.device_id(),
            device_generation: device.generation(),
            revision,
            voted_at_ms: now_ms.max(1),
            sealed,
            ext: Default::default(),
        })?;
        let eligible = poll_states::counts(&state, channel_id, account_id, membership);
        let counted = if eligible && poll_states::before_end(end, record.unsigned.voted_at_ms) {
            choices
        } else {
            0
        };
        poll_states::put_vote(
            batch.rows(),
            topic,
            target_id,
            &poll_states::StoredVote {
                counted,
                choices,
                eligible,
                record: record.clone(),
            },
        )?;
        batch.note_channel_changed(channel_id)?;
        let delta = batch.into_delta()?;
        self.app.store().commit_room_scoped_index(&delta)?;
        drop(guard);
        let _ = self.app.publish_state_invalidation(
            account_id,
            [StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
        );
        poll_sync::authored(&self.app, room_id, topic, target_id, false);
        poll_state_id(&record)
    }

    /// Ends the poll message `message_id` names early, as its author. Only a
    /// current member who still reads the channel may end it; `send_message`
    /// is not needed, so a read-only channel does not trap the author. An
    /// earlier end this device already holds makes this
    /// [`ScopedRoomError::PollAlreadyEnded`].
    pub fn end_poll(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let account_id = self.local_account_id()?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        let target_id = self.poll_end_target(&state, room_id, channel_id, message_id)?;
        let Some(author) = index::message_author(&self.app, room_id, target_id)? else {
            return Err(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            });
        };
        if author != account_id {
            return Err(ScopedRoomError::PollNotAuthor {
                room_id,
                channel_id,
                message_id,
            });
        }
        let topic = index::channel_topic(room_id, channel_id)?;
        let definition = poll_states::definition_store(self.app.store(), topic, target_id)?.ok_or(
            ScopedRoomError::PollNotFound {
                room_id,
                channel_id,
                message_id,
            },
        )?;
        let tally = poll_states::tally_store(self.app.store(), topic, target_id)?.ok_or(
            ScopedRoomError::PollNotFound {
                room_id,
                channel_id,
                message_id,
            },
        )?;
        if tally.ended_at_ms != 0
            || poll_states::poll_is_closed(definition.payload.ends_at_ms, None, now_ms)
        {
            return Err(ScopedRoomError::PollAlreadyEnded {
                room_id,
                channel_id,
                message_id,
            });
        }
        let membership = state
            .membership(account_id)
            .ok_or(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id,
            })?;
        let owner = self.room_owner(room_id)?;
        let guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let record = device.sign_room_scoped_poll_end_state(RoomScopedPollEndStateUnsigned {
            version: WireVersion::new(),
            room_id,
            channel_id,
            target_create_operation_id: target_id,
            author_account_id: account_id,
            membership_operation_id: membership,
            device_id: device.device_id(),
            device_generation: device.generation(),
            ended_at_ms: now_ms.max(1),
            ext: Default::default(),
        })?;
        let mut batch = index::IndexBatch::new(&self.app, room_id);
        if !poll_states::put_end(batch.rows(), topic, target_id, &record)? {
            return Err(ScopedRoomError::PollAlreadyEnded {
                room_id,
                channel_id,
                message_id,
            });
        }
        poll_states::queue_recount(batch.rows(), room_id, topic, target_id);
        batch.note_channel_changed(channel_id)?;
        let delta = batch.into_delta()?;
        self.app.store().commit_room_scoped_index(&delta)?;
        drop(guard);
        let _ = self.app.publish_state_invalidation(
            account_id,
            [StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
        );
        poll_sync::authored(&self.app, room_id, topic, target_id, false);
        poll_state_id(&record)
    }

    /// One page of the accounts whose latest choices on the poll message
    /// `message_id` names include `option`, at most
    /// [`MAX_SCOPED_POLL_VOTERS`], from `cursor`. Empty when the poll hides
    /// its voters (`show_voters` off). Refused like
    /// [`Self::message_reactors`].
    #[allow(clippy::too_many_arguments)]
    pub fn poll_voters(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        option: usize,
        cursor: Option<AccountId>,
        limit: usize,
    ) -> Result<ScopedPollVotersPage, ScopedProjectionError> {
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if state.channel_lane_basis(channel_id, local).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local,
            }
            .into());
        }
        channel_settings::require_live_channel(&state, channel_id)?;
        let target = self
            .poll_visible_message(room_id, channel_id, &state, local, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        if !target.shown || target.deleted {
            return Ok(ScopedPollVotersPage {
                voters: Vec::new(),
                next: None,
            });
        }
        let topic = index::channel_topic(room_id, channel_id)?;
        let definition =
            poll_states::definition_store(self.app.store(), topic, target.create_operation_id)?
                .ok_or(ScopedRoomError::PollNotFound {
                    room_id,
                    channel_id,
                    message_id,
                })?;
        if !definition.payload.show_voters {
            return Ok(ScopedPollVotersPage {
                voters: Vec::new(),
                next: None,
            });
        }
        let tally = poll_states::tally_store(self.app.store(), topic, target.create_operation_id)?
            .ok_or(ScopedRoomError::PollNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        if option >= usize::from(tally.option_count) {
            return Err(ScopedRoomError::PollOptionOutOfRange {
                room_id,
                channel_id,
                message_id,
                option,
            }
            .into());
        }
        let (voters, next) = poll_states::voters_page(
            self.app.store(),
            topic,
            target.create_operation_id,
            option,
            cursor,
            limit.clamp(1, MAX_SCOPED_POLL_VOTERS),
            POLL_VOTERS_SCAN,
        )?;
        Ok(ScopedPollVotersPage { voters, next })
    }

    /// The message a vote names, judged exactly as a reaction's target is: a
    /// member who reads the channel, holds `add_reactions`, and a message
    /// this device lists, shows undeleted and does not hold back.
    fn poll_target(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.poll_target_for(state, room_id, channel_id, message_id, true)
    }

    /// The message an end names, judged as [`Self::poll_target`] but without
    /// the reaction permission: ending is the author's alone.
    fn poll_end_target(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.poll_target_for(state, room_id, channel_id, message_id, false)
    }

    fn poll_target_for(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        reactions: bool,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        authoring::require_space_member(state, room_id, account_id)?;
        // Moderation pack: a member in timeout votes in nothing.
        if reactions
            && let Some(until_ms) = super::member_moderation::timed_out_until(
                state,
                account_id,
                hub_core::time::unix_now_ms().unwrap_or_default(),
            )
        {
            return Err(ScopedRoomError::TimedOut { room_id, until_ms });
        }
        require_text_channel(state, channel_id)?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        if reactions
            && !state
                .channel_permissions(account_id, channel_id)
                .is_some_and(|held| held.contains(RoomPermissions::ADD_REACTIONS))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ReactionPermissionDenied,
            ));
        }
        let target = self
            .poll_visible_message(room_id, channel_id, state, account_id, message_id)?
            .ok_or(ScopedRoomError::MessageIdNotFound {
                room_id,
                channel_id,
                message_id,
            })?;
        if target.deleted {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: target.create_operation_id,
            });
        }
        if !target.shown {
            return Err(ScopedRoomError::MessageHeldBack {
                room_id,
                channel_id,
                message_id,
            });
        }
        Ok(target.create_operation_id)
    }

    /// The scale lab's seam: stores `voters.len()` counted votes at one
    /// revision each, sealed with a throwaway device. This measures the
    /// tally, storage and read cost of a 5,000-voter poll; the records are
    /// deliberately not admitted through the signature path.
    #[cfg(feature = "scale-lab")]
    pub fn lab_seed_poll_votes(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        target: RoomOperationId,
        voters: &[AccountId],
        choices: u16,
        now_ms: u64,
    ) -> Result<usize, ScopedRoomError> {
        use hub_core::room_scoped_poll::SealedPollVote;
        let topic = index::channel_topic(room_id, channel_id)?;
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy)?;
        let owner = self.room_owner(room_id)?;
        let guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut batch = index::IndexBatch::new(&self.app, room_id);
        for (index, voter) in voters.iter().enumerate() {
            let sealed = SealedPollVote {
                nonce: [0; 24],
                ciphertext: hub_core::bounded::BoundedBytes::new(vec![0; 34])?,
            };
            let record =
                device.sign_room_scoped_poll_vote_state(RoomScopedPollVoteStateUnsigned {
                    version: WireVersion::new(),
                    room_id,
                    channel_id,
                    target_create_operation_id: target,
                    voter_account_id: *voter,
                    membership_operation_id: RoomOperationId::from_bytes([1; 32]),
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    revision: u64::try_from(index + 1)
                        .map_err(|_| DirectMessagePollError::InvalidOption)?,
                    voted_at_ms: now_ms.max(1),
                    sealed,
                    ext: Default::default(),
                })?;
            poll_states::put_vote(
                batch.rows(),
                topic,
                target,
                &poll_states::StoredVote {
                    counted: choices,
                    choices,
                    eligible: true,
                    record,
                },
            )?;
        }
        let delta = batch.into_delta()?;
        self.app.store().commit_room_scoped_index(&delta)?;
        drop(guard);
        Ok(voters.len())
    }

    /// The scale lab's seam: one page of `target`'s stored votes, as a
    /// `PollStates` frame would carry them.
    #[cfg(feature = "scale-lab")]
    pub fn lab_poll_vote_page(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        target: RoomOperationId,
        limit: usize,
    ) -> Result<Vec<hub_core::room_scoped_poll::RoomScopedPollVoteState>, ScopedRoomError> {
        let topic = index::channel_topic(room_id, channel_id)?;
        let (start, end) = poll_states::pair_range(topic, target);
        self.app
            .store()
            .room_scoped_index_range(
                hub_store::RoomScopedIndexTable::PollVotes,
                &start,
                &end,
                limit,
            )?
            .into_iter()
            .map(|(_, value)| poll_states::StoredVote::decode(&value).map(|stored| stored.record))
            .collect()
    }

    /// The scale lab's seam: the stored poll row counts of `target`.
    #[cfg(feature = "scale-lab")]
    pub fn lab_poll_rows(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        target: RoomOperationId,
    ) -> Result<(usize, usize, usize, usize), ScopedRoomError> {
        let topic = index::channel_topic(room_id, channel_id)?;
        let store = self.app.store();
        let (start, end) = poll_states::pair_range(topic, target);
        let votes = store
            .room_scoped_index_range(
                hub_store::RoomScopedIndexTable::PollVotes,
                &start,
                &end,
                usize::MAX,
            )?
            .len();
        let definitions = usize::from(
            store
                .room_scoped_index_get(
                    hub_store::RoomScopedIndexTable::PollDefinitions,
                    &hub_store::poll_definitions_key(topic, target),
                )?
                .is_some(),
        );
        let tallies = usize::from(
            store
                .room_scoped_index_get(
                    hub_store::RoomScopedIndexTable::PollTallies,
                    &hub_store::poll_tallies_key(topic, target),
                )?
                .is_some(),
        );
        let ends = usize::from(
            store
                .room_scoped_index_get(
                    hub_store::RoomScopedIndexTable::PollEnds,
                    &hub_store::poll_tallies_key(topic, target),
                )?
                .is_some(),
        );
        Ok((votes, definitions, tallies, ends))
    }

    /// The scale lab's seam: removes every poll row of `target` in bounded
    /// pages, as the cleanup job does.
    #[cfg(feature = "scale-lab")]
    pub fn lab_drop_poll(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        target: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let topic = index::channel_topic(room_id, channel_id)?;
        let owner = self.room_owner(room_id)?;
        let guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let mut batch = index::IndexBatch::new(&self.app, room_id);
            let (start, end) = poll_states::pair_range(topic, target);
            let page = batch.rows().range(
                hub_store::RoomScopedIndexTable::PollVotes,
                &start,
                &end,
                256,
            )?;
            if page.is_empty() {
                batch.rows().delete(
                    hub_store::RoomScopedIndexTable::PollDefinitions,
                    &hub_store::poll_definitions_key(topic, target),
                );
                batch.rows().delete(
                    hub_store::RoomScopedIndexTable::PollTallies,
                    &hub_store::poll_tallies_key(topic, target),
                );
                batch.rows().delete(
                    hub_store::RoomScopedIndexTable::PollEnds,
                    &hub_store::poll_tallies_key(topic, target),
                );
                self.app
                    .store()
                    .commit_room_scoped_index(&batch.into_delta()?)?;
                break;
            }
            for (key, _) in &page {
                let voter = AccountId::from_bytes(
                    key.get(64..96)
                        .and_then(|id| id.try_into().ok())
                        .ok_or_else(|| hub_store::StoreError::Corrupt("poll vote key"))?,
                );
                poll_states::delete_vote(batch.rows(), topic, target, voter)?;
            }
            self.app
                .store()
                .commit_room_scoped_index(&batch.into_delta()?)?;
        }
        drop(guard);
        Ok(())
    }

    /// The message `message_id` names in `channel_id` as `account_id`'s
    /// history of the channel shows it.
    fn poll_visible_message(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        account_id: AccountId,
        message_id: RoomMessageId,
    ) -> Result<Option<index::ListedMessage>, ScopedRoomError> {
        let Some(history) = state.channel_history(account_id, channel_id) else {
            return Ok(None);
        };
        Ok(
            index::listed_message(&self.app, room_id, channel_id, message_id)?
                .filter(|listed| history.shows(listed.created_at_ms)),
        )
    }
}

/// A poll state's own id: what a vote or end command answers.
fn poll_state_id<T>(record: &T) -> Result<RoomOperationId, ScopedRoomError>
where
    T: hub_core::codec::CanonicalBody,
{
    Ok(RoomOperationId::from_bytes(blake3::derive_key(
        "hub.room-scoped-poll-state-id.v1",
        &encode_canonical_body(record)?,
    )))
}
