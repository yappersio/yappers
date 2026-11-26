use super::*;
use crate::giphy::GiphyRating;

/// Fresh random per-avatar content-encryption key (ADR 0055 plan slice S24a,
/// owner decision 22). It travels in the clear inside the signed
/// `SPACE_AVATAR_SET` governance action -- every current member, and an
/// invitee during its join exchange, sees the operation and therefore this
/// key -- so the ciphertext blob alone reveals nothing to anyone else. The
/// blob itself is still served only on a session permit, like an
/// attachment's. `Debug` is redacted defensively even though the key is not
/// secret beyond scope visibility, matching every other key type in this
/// codebase.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomScopedSpaceAvatarKey([u8; 32]);

impl RoomScopedSpaceAvatarKey {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for RoomScopedSpaceAvatarKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoomScopedSpaceAvatarKey([REDACTED])")
    }
}

/// Members-only Space avatar image (ADR 0055 plan slice S24a, owner decision
/// 22). Only its ciphertext is ever stored or transferred as a blob; the
/// plaintext legacy image reference and the key that opens it travel solely
/// inside the signed `SPACE_AVATAR_SET` governance action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSpaceAvatar {
    pub version: WireVersion,
    pub image: RoomAvatarContentRef,
    /// Travels in the clear inside the signed `SPACE_AVATAR_SET` action, so it
    /// is plaintext in every member's governance log and in what an invitee
    /// receives before joining. Deliberate for an avatar invitees must see;
    /// never reuse the pattern for content only members may see (banners with
    /// private art, emoji packs).
    pub content_key: RoomScopedSpaceAvatarKey,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
}

impl RoomScopedSpaceAvatar {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.image.validate_shape().map_err(|error| match error {
            RoomMetadataShapeError::UnknownAvatarMediaType(code) => {
                RoomScopedControlShapeError::UnknownKind(code)
            }
            _ => RoomScopedControlShapeError::InvalidSpaceAvatarImage,
        })?;
        if self.content_key.as_bytes() == &[0; 32]
            || self.ciphertext_blob_hash.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        // Exact ciphertext size the content container produces for this many
        // plaintext bytes: fixed header/manifest prefix, the plaintext
        // itself, and one AEAD tag per chunk. Re-derived from the same
        // constants/functions the container itself uses, rather than
        // restated as a bare number, so it can never drift from them.
        let chunk_count = content_chunk_count(u64::from(self.image.encoded_bytes))
            .map_err(|_| RoomScopedControlShapeError::InvalidCiphertextSize)?;
        let expected_ciphertext_bytes = chunk_count
            .checked_mul(CONTENT_AEAD_TAG_BYTES as u64)
            .and_then(|tags| tags.checked_add(u64::from(self.image.encoded_bytes)))
            .and_then(|value| value.checked_add(CONTENT_CONTAINER_PREFIX_BYTES as u64))
            .ok_or(RoomScopedControlShapeError::InvalidCiphertextSize)?;
        if self.ciphertext_bytes != expected_ciphertext_bytes {
            return Err(RoomScopedControlShapeError::InvalidCiphertextSize);
        }
        Ok(())
    }
}

/// Sets or clears the members-only Space avatar (ADR 0055 plan slice S24a,
/// owner decision 22). A `None` avatar is an ordinary overwrite to "no
/// avatar", folded by the same plain-overwrite rule [`RoomCategoryUpdatedAction`]
/// already uses for concurrent Space-governance writes -- see
/// `hub_room::scoped_space`'s reducer for the exact fold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceAvatarSetAction {
    pub version: WireVersion,
    pub avatar: Option<RoomScopedSpaceAvatar>,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceAvatarSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if let Some(avatar) = &self.avatar {
            avatar.validate_shape()?;
        }
        Ok(())
    }
}

/// Sets the Space's join policy: how a non-member becomes a member (ADR 0055
/// plan slice S25a, owner decision 23). A Space reads as `INVITE_ONLY` until
/// its first `SPACE_JOIN_POLICY_SET` is admitted -- see
/// `hub_room::scoped_space::ScopedSpaceState::join_policy` -- so this action
/// has no "unset" representation of its own to carry or validate: every
/// [`RoomScopedJoinPolicy`] value is already a complete, valid policy.
/// Concurrent sets fold last-write-wins in the reducer's canonical operation
/// order, the same plain-overwrite rule [`RoomSpaceAvatarSetAction`] already
/// uses for concurrent Space-governance writes -- see
/// `hub_room::scoped_space`'s reducer for the exact fold. This slice (S25a)
/// defines and reduces the policy value only; the join link, request intake
/// and approval that give `APPROVAL`/`OPEN` their actual effect are S25b.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceJoinPolicySetAction {
    pub version: WireVersion,
    pub policy: RoomScopedJoinPolicy,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceJoinPolicySetAction {
    /// Every [`RoomScopedJoinPolicy`] value this build knows is already a
    /// complete, valid policy; one it does not know is unknown.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.policy.known()?;
        Ok(())
    }
}

/// Sets the history a member who joins the Space reads (ADR 0055 plan slice
/// S35): every channel's retained history (`ALL_RETAINED`, what a Space
/// reads as until its first `SPACE_HISTORY_POLICY_SET` is admitted -- see
/// `hub_room::scoped_space::ScopedSpaceState::history_policy`) or only what
/// follows its join (`FROM_GRANT`). A join reads the policy in its own
/// acceptance's causal past, never whichever is current when it is judged,
/// and a private channel's grant carries its own
/// [`RoomChannelAccessGrantedAction::history`] instead. Concurrent sets fold
/// like [`RoomSpaceJoinPolicySetAction`]'s: a plain overwrite in the
/// reducer's canonical operation order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceHistoryPolicySetAction {
    pub version: WireVersion,
    pub history: RoomHistoryEntitlement,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceHistoryPolicySetAction {
    /// Every [`RoomHistoryEntitlement`] value this build knows is already a
    /// complete, valid policy, as [`RoomSpaceJoinPolicySetAction::validate_shape`]
    /// explains for its own code.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if !self.history.is_known() {
            return Err(RoomScopedControlShapeError::UnknownKind(
                self.history.code(),
            ));
        }
        Ok(())
    }
}

extensions! {
    /// A channel update's extension region.
    pub struct ChannelUpdatedExt {
        /// #214: sets (`Some`) or clears (`None`) the text channel that is
        /// this voice channel's own chat. Absent: unchanged. Field 1 is odd
        /// and critical: the pairing is part of the state a governance
        /// checkpoint commits, so a reader that ignored it would compute
        /// another state root.
        1 => chat: Option<RoomChannelId>,
    }
}

/// Renames a channel and/or sets its topic and/or its icon (ADR 0055 plan
/// slice S41a), in the channel's own
/// `CHANNEL_AUTHORITY` scope, so only its readers ever learn any of them. At
/// least one field is present. A present name is a display name bounded like
/// the channel's own; a present empty topic clears the topic, and a nonempty
/// one is free of surrounding whitespace and of every control character but
/// the line feed; a present icon is the new one, `Some(None)` clearing it;
/// #214's `ext.chat` sets or clears a voice channel's own text chat.
/// Each field folds by plain overwrite in the reducer's canonical operation
/// order, the rule [`RoomCategoryUpdatedAction`] already follows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelUpdatedAction {
    pub version: WireVersion,
    pub name: Option<RoomChannelName>,
    pub topic: Option<RoomChannelTopic>,
    pub icon: Option<Option<RoomIconId>>,
    pub ext: ChannelUpdatedExt,
}

impl RoomChannelUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.name.is_none()
            && self.topic.is_none()
            && self.icon.is_none()
            && self.ext.chat.is_none()
        {
            return Err(RoomScopedControlShapeError::EmptyChannelUpdate);
        }
        if let Some(Some(icon)) = &self.icon {
            icon.validate_shape()?;
        }
        if let Some(Some(chat)) = &self.ext.chat
            && chat.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if let Some(name) = &self.name {
            let name = name.as_str();
            if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        if let Some(topic) = &self.topic {
            let topic = topic.as_str();
            let forbidden = |character: char| character.is_control() && character != '\n';
            if topic.trim() != topic || topic.chars().any(forbidden) {
                return Err(RoomScopedControlShapeError::InvalidChannelTopic);
            }
        }
        Ok(())
    }
}

/// Deletes a channel for everyone (ADR 0055 plan slice S41a): terminal, with
/// no restore, like [`RoomCategoryArchivedAction`]. It carries nothing but
/// its version: the enclosing `CHANNEL_AUTHORITY` scope names the channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelArchivedAction {
    pub version: WireVersion,
    pub ext: OpaqueExtensions,
}

impl RoomChannelArchivedAction {
    /// A version alone has nothing further to reject.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        Ok(())
    }
}

/// Space metadata updates in SPACE_GOVERNANCE. Name and description are independently
/// optional core values; at least one must be present. Empty description clears it.
/// EDIT_INFO or MANAGE_SPACE authorizes metadata, never other management actions.
pub const GROUP_DESCRIPTION_BYTES: usize = 1024;
pub type RoomDescription = BoundedString<GROUP_DESCRIPTION_BYTES>;

extensions! {
    /// A Space update's extension region. Its one field is the Space-wide
    /// GIPHY content rating; even, so an older client keeps it and uses
    /// GIPHY's `pg-13` default.
    pub struct RoomSpaceUpdatedExt {
        2 => giphy_rating: GiphyRating,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceUpdatedAction {
    pub version: WireVersion,
    pub name: Option<RoomName>,
    pub description: Option<RoomDescription>,
    pub ext: RoomSpaceUpdatedExt,
}

impl RoomSpaceUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.name.is_none() && self.description.is_none() && self.ext.giphy_rating.is_none() {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        // An empty name unnames a group; a Space rename refuses one before it signs.
        if let Some(name) = &self.name {
            let name = name.as_str();
            if name.trim() != name || name.chars().any(char::is_control) {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        if let Some(description) = &self.description {
            let text = description.as_str();
            if text.trim() != text || text.chars().any(|c| c.is_control() && c != '\n') {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        Ok(())
    }
}

/// Deletes the Space for everyone (ADR 0055 plan slice S41a): owner-only and
/// terminal. It carries nothing but its version: the enclosing
/// `SPACE_GOVERNANCE` scope names the Space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceArchivedAction {
    pub version: WireVersion,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceArchivedAction {
    /// A version alone has nothing further to reject.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        Ok(())
    }
}

/// Pins a message of its own channel (ADR 0055 plan slice S41a), in that
/// channel's `CHANNEL_AUTHORITY` scope: the enclosing operation's id names
/// the pin, which a [`RoomMessageUnpinnedAction`] names to end it.
/// `message_create_operation_id` names the message's `MESSAGE_CREATED`,
/// which governance cannot read and so never resolves; the read side does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMessagePinnedAction {
    pub version: WireVersion,
    pub message_create_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomMessagePinnedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.message_create_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Ends one pin of its own channel (ADR 0055 plan slice S41a), naming the
/// `MESSAGE_PINNED` it saw; a pin concurrent with it stays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMessageUnpinnedAction {
    pub version: WireVersion,
    pub pin_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomMessageUnpinnedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.pin_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// ADR 0066 section 7 (review G2): the Space owner voids one loss -- a kick,
/// a ban, a role or Admin removal, a role or mask reduction, an access
/// revocation -- which then takes nothing, on every member, as if it had
/// never been signed. It undoes a loss a manager dated back to hide honest
/// history. A member's own leave and an ownership acceptance cannot be
/// voided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomLossVoidedAction {
    pub version: WireVersion,
    pub loss_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomLossVoidedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.loss_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// One entry of the Space's word filter (test round 1, T34): its text, how
/// it matches -- a whole word, or a word's start (`PREFIX`, shown as
/// `salak*`, for suffixed forms) -- and what a match does. The text is
/// nonempty, free of surrounding whitespace, control characters and `*`, and
/// holds a letter or a digit. How a reader normalizes and matches it is the
/// reader's: every honest one does it the same way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterEntry {
    pub text: BoundedString<ROOM_WORD_FILTER_ENTRY_BYTES>,
    pub match_mode: RoomWordFilterMatch,
    pub action: RoomWordFilterAction,
}

impl RoomWordFilterEntry {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.match_mode.known()?;
        self.action.known()?;
        let text = self.text.as_str();
        let forbidden = |character: char| character.is_control() || character == '*';
        if text.trim() != text
            || text.chars().any(forbidden)
            || !text.chars().any(char::is_alphanumeric)
        {
            return Err(RoomScopedControlShapeError::InvalidWordFilterEntry);
        }
        Ok(())
    }
}

/// One built-in word list a Space's word filter switches on (test round 1,
/// T34 and T37), and what a match of its words does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterPreset {
    pub list: RoomWordFilterPresetList,
    pub action: RoomWordFilterAction,
}

/// Sets the Space's word filter settings (test round 1, T34), in
/// `SPACE_GOVERNANCE`: the built-in lists it switches on, strictly ascending
/// by list code so each at most once, and for how many days, 1 to
/// [`ROOM_WORD_FILTER_MAX_HOLD_DAYS`], a message it holds waits for review
/// before it is gone. The entries travel apart, a page at a time
/// ([`RoomWordFilterEntriesSetAction`]). The current record wins as every
/// Space setting's does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterSetAction {
    pub version: WireVersion,
    pub presets: BoundedVec<RoomWordFilterPreset, ROOM_WORD_FILTER_PRESETS>,
    pub hold_days: u8,
    pub ext: OpaqueExtensions,
}

impl RoomWordFilterSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let presets = self.presets.as_slice();
        for preset in presets {
            preset.list.known()?;
            preset.action.known()?;
        }
        if presets
            .windows(2)
            .any(|pair| pair[0].list.code() >= pair[1].list.code())
        {
            return Err(RoomScopedControlShapeError::InvalidWordFilterPresets);
        }
        if self.hold_days == 0 {
            return Err(RoomScopedControlShapeError::InvalidWordFilterHoldDays);
        }
        Ok(())
    }
}

/// Replaces one page of the Space's word-filter entries (test round 1, T34),
/// in `SPACE_GOVERNANCE`: page `page`, below [`ROOM_WORD_FILTER_PAGES`], and
/// its at most [`ROOM_WORD_FILTER_PAGE_ENTRIES`] entries, an empty page
/// clearing it. The filter's entries are every page's current record's, in
/// page order; each page is its own subject, so one control body never has
/// to hold all 1,000.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterEntriesSetAction {
    pub version: WireVersion,
    pub page: u8,
    pub entries: BoundedVec<RoomWordFilterEntry, ROOM_WORD_FILTER_PAGE_ENTRIES>,
    pub ext: OpaqueExtensions,
}

impl RoomWordFilterEntriesSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if usize::from(self.page) >= ROOM_WORD_FILTER_PAGES {
            return Err(RoomScopedControlShapeError::InvalidWordFilterPage);
        }
        for entry in self.entries.as_slice() {
            entry.validate_shape()?;
        }
        Ok(())
    }
}

/// The version of the governance rules and checkpoint row encoding this build
/// computes a checkpoint's roots with. A checkpoint of another version has no
/// effect here: its roots were computed by other rules.
pub const GOVERNANCE_RULES_VERSION: u16 = 1;

/// Reserved: field 1 of a checkpoint action's extension region. Odd, so
/// critical: a build that does not know it stores the checkpoint without
/// effect and stops writing governance in that Space until it is updated.
/// A later build uses it to declare finality (P-SPACE-CHECKPOINTS, "Freeze
/// decisions"). This build never writes it.
pub const GOVERNANCE_CHECKPOINT_EXT_FINALITY: u16 = 1;

/// A semantic checkpoint of the governance scope it is written in
/// (P-SPACE-CHECKPOINTS section 2): its record's causal past there is the
/// covered set, and it commits to the covered frontier -- every chain with
/// its highest covered sequence --, the current-state rows as the fold
/// computes them at that frontier, and the stubs of the covered records a
/// device may prune, each by its count and its
/// [`crate::governance_checkpoint`] root. `previous` names the checkpoint it
/// follows. Its size is fixed whatever the scope's size: the lists travel
/// as pages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomGovernanceCheckpointAction {
    pub version: WireVersion,
    pub rules: u16,
    pub previous: Option<RoomOperationId>,
    pub covered_chains: u32,
    pub covered_root: [u8; 32],
    pub state_rows: u32,
    pub state_root: [u8; 32],
    pub stub_count: u32,
    pub stub_root: [u8; 32],
    pub ext: OpaqueExtensions,
}

impl RoomGovernanceCheckpointAction {
    /// The previous checkpoint is nonzero, and a checkpoint covers a chain
    /// and holds a row: the scope's genesis at least.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self
            .previous
            .is_some_and(|previous| previous.as_bytes() == &[0; 32])
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.rules == 0 {
            return Err(RoomScopedControlShapeError::ZeroCheckpointRules);
        }
        if self.covered_chains == 0 || self.state_rows == 0 {
            return Err(RoomScopedControlShapeError::EmptyCheckpoint);
        }
        Ok(())
    }
}

/// Approves one revision of a message of its own channel that the word
/// filter holds for review (test round 1, T34), in that channel's
/// `CHANNEL_AUTHORITY` scope: `revision_operation_id` names the message's
/// `MESSAGE_CREATED`, or the `MESSAGE_EDITED` whose text is current, so an
/// edit after the approval is judged again. Governance cannot read the
/// message and never resolves it; the read side does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMessageApprovedAction {
    pub version: WireVersion,
    pub revision_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomMessageApprovedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.revision_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}
