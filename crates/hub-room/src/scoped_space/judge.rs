//! The content judge (ADR 0055 plan slice S46b): how a writer-lane position
//! stands against final governance, read through a [`GovernanceView`] so the
//! same judgment runs over today's fold and, later, over the subject model.
//!
//! A position is a lane chain -- channel, account, membership incarnation,
//! device and generation -- and an `author_seq` ([`LanePosition`]). Its
//! standing depends on the sequence only through `author_seq <= cutoff` in
//! the statements of the losses that reach the lane, so it is constant
//! between two statement cutoffs, which is what a lane profile rests on (see
//! the `profile` module).
//!
//! [`lane_standing_at`] judges a position in one of two readings. `Kept` is
//! the fold's own judgment: a loss whose channel holds no statement for the
//! lane's account leaves what it may take waiting (`Pending`). `Reach` reads
//! every missing statement as keeping, which is what a content row stores;
//! where the two differ the position is held until the statement arrives. A
//! cut wins over a missing statement, since a statement can only lower what
//! another keeps, so a position `Reach` admits is admitted or waiting in
//! `Kept`, never without effect.
//!
//! **Anchors (P-SPACE-AUTHZ sections 1, 2 and 6).** A lane's `ANCHORED`
//! operations, and an `OPENED` naming an anchor, name the governance its
//! positions from there on are written under ([`ChainAnchors`]). Every
//! position needs one: a position no anchor covers -- below its chain's
//! first anchor -- has no effect, whatever it holds (`Unanchored`). An honest
//! author opens every chain with an anchored `OPENED`, so only a client that
//! skips anchoring writes such a position, and skipping gains it nothing.
//! Where the channel holds no statement of a loss for the lane's account, a
//! position whose anchor holds the loss is cut by it at once, whatever the
//! loss. A statement-free loss -- a role or Admin loss, an access
//! revocation, an ownership transfer or a leave that states nothing in
//! channels -- takes from no other position: one whose anchor does not hold
//! it was written concurrently with it, and it never waits. A statement, an
//! on-demand cut included, still decides where it exists.

use std::collections::BTreeMap;

use hub_core::{
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    ids::{AccountId, DeviceId, RoomChannelId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permission_controls::RoomPermissionOverrideTarget,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeKind,
    room_scoped_control::RoomChannelType,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_writer::{RoomScopedWriterActionKind, room_scoped_writer_action_kind},
};

use super::{CutoffChain, ScopedAuthorization, ScopedChainCutoffs, ScopedRejectReason};

/// The governance a content judgment reads (ADR 0055 plan slice S46b): the
/// owner, the default mask, channel types, membership incarnations and their
/// effect, the losses that reach an incarnation with the sources they take
/// from, device losses, and each channel's statements of those losses. Every
/// read is a point read of final governance; nothing here walks history.
pub trait GovernanceView {
    /// The Space's owner now and the membership incarnation it owns the
    /// Space under (ADR 0055 plan slice S38), `None` before its genesis.
    fn owner(&self) -> Option<(AccountId, RoomOperationId)>;

    /// The record the owner now holds the Space by -- the genesis or the
    /// transfer that made it owner -- `None` where the view does not say.
    fn owner_record(&self) -> Option<RoomOperationId> {
        None
    }

    /// The Space's default member mask, no bit before its genesis.
    fn default_mask(&self) -> RoomPermissions;
    fn everyone_permissions(&self) -> PermissionLayer<'_> {
        let mask = self.default_mask();
        PermissionLayer {
            standing: mask,
            had: mask,
            losses: &[],
        }
    }

    /// A channel's type, `None` for a channel this governance does not hold.
    fn channel_kind(&self, channel_id: RoomChannelId) -> Option<RoomChannelType>;
    /// Whether the channel is the hidden expressions channel that holds the
    /// Space sticker pack. There `manage_expressions` alone authorizes a
    /// message, an edit or an attachment.
    fn channel_expressions(&self, _channel_id: RoomChannelId) -> bool {
        false
    }
    fn channel_permission_override(
        &self,
        _channel: RoomChannelId,
        _target: RoomPermissionOverrideTarget,
    ) -> Option<&PermissionOverrideLayer> {
        None
    }

    /// The founding operations of `account_id`'s membership incarnations
    /// with effect, ended or not.
    fn account_incarnations(&self, account_id: AccountId) -> impl Iterator<Item = RoomOperationId>;

    /// Whether `membership` founds an incarnation of `account_id` with
    /// effect.
    fn incarnation_effective(&self, account_id: AccountId, membership: RoomOperationId) -> bool;

    /// Every denial that takes `account_id`'s incarnation `membership`: each
    /// one that ended it and, while none did, each ban of the account in
    /// force.
    fn incarnation_denials(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = RoomOperationId>;

    /// Every role assignment and Admin appointment with effect naming
    /// `account_id`'s incarnation `membership`, with the losses that take
    /// from it.
    fn incarnation_grants(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = &GrantLosses>;

    /// Every source of access to `channel_id` that `account_id`'s
    /// incarnation `membership` holds, with the losses that take it. The
    /// owner's access is none of these: it holds every channel.
    fn access_sources(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> Vec<AccessSource>;

    /// Whether a member grant without effect names `account_id`'s
    /// incarnation `membership` in `channel_id`: the only access a lane of
    /// it there could have had, when nothing else gives it any.
    fn ineffective_access_grant(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> bool;

    /// `channel_id`'s statement of the loss `loss_id` for `account_id`, its
    /// concurrent records intersected; `None` while the channel holds none.
    fn statement(
        &self,
        loss_id: RoomOperationId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> Option<&ScopedChainCutoffs>;

    /// Whether the loss `loss_id` states nothing in channels (P-SPACE-AUTHZ
    /// section 6): it takes from a lane position only by its anchor.
    fn statement_free(&self, loss_id: RoomOperationId) -> bool;

    /// ADR 0066: the frontier root the loss signs, when it carries one.
    fn automatic_cut(&self, _loss_id: RoomOperationId) -> Option<hub_core::wire::SparseMerkleRoot> {
        None
    }

    /// Whether `descendant` lies on `ancestor`'s predecessor path, when this
    /// view can tell. `None` means unknown; a caller judging a concrete
    /// operation then cuts it conservatively.
    fn operation_precedes(
        &self,
        _ancestor: RoomOperationId,
        _descendant: RoomOperationId,
    ) -> Option<bool> {
        None
    }

    /// Whether this view holds the operation itself. A tip this view cannot
    /// resolve is unknown evidence, never a cut.
    fn operation_known(&self, _operation: RoomOperationId) -> bool {
        true
    }
}

/// What a writer lane chain's anchors hold (P-SPACE-AUTHZ sections 1 and 2):
/// the first position an anchor of it covers -- an `OPENED` or `ANCHORED`
/// naming one, at its own position -- and for each
/// loss reaching the lane an anchor of it holds, the first position whose
/// anchor does. Anchors only move forward along a chain, so every later
/// position's anchor holds the loss too. Empty for a chain never anchored,
/// none of whose positions has effect.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChainAnchors {
    pub anchored_from: Option<u64>,
    pub holds_from: BTreeMap<RoomOperationId, u64>,
    /// ADR 0066: verified openings for this one chain. Missing openings keep
    /// its lost uses pending.
    pub automatic_cuts: BTreeMap<RoomOperationId, Option<hub_core::room_cut::CutTip>>,
}

impl ChainAnchors {
    /// Whether an anchor is in force at `author_seq`: the chain's first lies
    /// at or below it.
    #[must_use]
    pub fn covers(&self, author_seq: u64) -> bool {
        self.anchored_from.is_some_and(|from| from <= author_seq)
    }

    /// Whether the anchor in force at `author_seq` holds the loss `loss_id`.
    /// Whether the anchor in force at `author_seq` holds the loss `loss_id`.
    #[must_use]
    pub fn holds(&self, author_seq: u64, loss_id: RoomOperationId) -> bool {
        self.holds_from
            .get(&loss_id)
            .is_some_and(|from| author_seq >= *from)
    }

    /// Every position from which what the anchors hold changes.
    pub(super) fn breakpoints(&self) -> impl Iterator<Item = u64> + '_ {
        self.anchored_from
            .into_iter()
            .chain(self.holds_from.values().copied())
    }
}

/// Which way a judgment reads a loss whose channel holds no statement for
/// the lane's account yet (ADR 0055 plan slice S46b).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatementReading {
    /// As keeping: what the statement may still keep, which a content row
    /// stores.
    Reach,
    /// As the fold reads it: what the loss may take waits.
    Kept,
}

/// One writer lane chain (ADR 0055 plan slices S34b and S46b): the lane of
/// `account_id`'s membership incarnation `membership` in `channel_id`, as one
/// device at one generation writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LaneChainId {
    pub channel_id: RoomChannelId,
    pub account_id: AccountId,
    pub membership: RoomOperationId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

impl LaneChainId {
    /// The chain of a writer-lane operation, `None` for any other scope.
    #[must_use]
    pub fn of(operation: &SignedRoomScopedOperation) -> Option<Self> {
        let body = &operation.unsigned.id_body;
        if body.scope.kind != RoomScopeKind::WRITER_LANE {
            return None;
        }
        Some(Self::in_lane(
            operation,
            body.scope.channel_id?,
            body.scope.authority_grant_id?,
        ))
    }

    /// The chain `operation`'s author device writes in the lane of its
    /// incarnation `membership` in `channel_id`.
    pub(super) fn in_lane(
        operation: &SignedRoomScopedOperation,
        channel_id: RoomChannelId,
        membership: RoomOperationId,
    ) -> Self {
        let body = &operation.unsigned.id_body;
        Self {
            channel_id,
            account_id: body.author_account_id,
            membership,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        }
    }

    /// This chain's position `author_seq`.
    #[must_use]
    pub const fn at(self, author_seq: u64) -> LanePosition {
        LanePosition {
            chain: self,
            author_seq,
            operation: None,
        }
    }

    /// Where a statement of a loss of the chain's account lists this chain.
    pub(super) fn cutoff_chain(&self) -> CutoffChain {
        (
            Some(self.membership),
            self.device_id,
            self.device_generation,
        )
    }
}

/// One position of a writer lane chain: what a statement's lane cutoff
/// judges (ADR 0055 owner decisions 28 and 33, plan slice S46b).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LanePosition {
    pub chain: LaneChainId,
    pub author_seq: u64,
    /// The exact operation at this position, when the caller judges a
    /// concrete signed record (ADR 0066 fork discrimination).
    pub operation: Option<RoomOperationId>,
}

impl LanePosition {
    /// A writer-lane operation's position, `None` for any other scope.
    #[must_use]
    pub fn of(operation: &SignedRoomScopedOperation) -> Option<Self> {
        let chain = LaneChainId::of(operation)?;
        Some(Self {
            chain,
            author_seq: operation.unsigned.id_body.author_seq,
            operation: Some(operation.unsigned.operation_id),
        })
    }
}

/// What a content operation needs of its author at its lane position (ADR
/// 0055 plan slices S46b and S46d).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentNeed {
    /// Lane standing alone: a lane `OPENED`.
    Lane,
    /// Read access: a `KEYS_SEALED_V2` (P-KEY-BUNDLE D4), which hands a
    /// channel key on to other readers' devices.
    Read,
    /// `add_reactions` and read access. No content needs it since #51 took
    /// reactions out of the lanes; it keeps its place because stored lane
    /// profiles hold one verdict per need, in this order.
    ReadReact,
    /// `send_message` and read-write access: a message create or edit, and
    /// an attachment.
    WriteSend,
    WriteAttach,
    /// `delete_others_messages`: a tombstone of another member's message,
    /// beside [`ContentNeed::Tombstone`].
    ModDelete,
    /// Lane standing in a channel that carries messages: a tombstone, which
    /// deletes its author's own message with it alone and another member's
    /// with [`ContentNeed::ModDelete`] too. A voice channel refuses it, as
    /// the fold's moderation does (plan milestone M12).
    Tombstone,
}

impl ContentNeed {
    /// How many needs there are: the length of a verdict array.
    pub const COUNT: usize = 7;

    /// Every need, in the order a verdict array holds them.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Lane,
        Self::Read,
        Self::ReadReact,
        Self::WriteSend,
        Self::WriteAttach,
        Self::ModDelete,
        Self::Tombstone,
    ];

    /// Where a verdict array holds this need.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// What a content operation needs by its kind: `Lane` for a lane
    /// `OPENED`, `Read` for a `KEYS_SEALED_V2`, `Tombstone` for a tombstone
    /// (which needs `ModDelete` as well when it deletes another member's
    /// message), `WriteAttach` for an attachment and `WriteSend` for any other
    /// publication; `None` for an operation that is no content, or a
    /// publication or writer action that does not decode.
    #[must_use]
    pub fn of(operation: &SignedRoomScopedOperation) -> Option<Self> {
        match operation.unsigned.id_body.operation_kind {
            RoomOperationKind::WRITER_LANE_CONTROL => {
                match room_scoped_writer_action_kind(operation).ok()? {
                    RoomScopedWriterActionKind::KEYS_SEALED_V2 => Some(Self::Read),
                    _ => Some(Self::Lane),
                }
            }
            RoomOperationKind::MODERATION => Some(Self::Tombstone),
            RoomOperationKind::MESSAGE => {
                let publication = decode_scoped_channel_publication(operation).ok()?;
                Some(if publication.kind == ChannelPublicationKind::ATTACHMENT {
                    Self::WriteAttach
                } else {
                    Self::WriteSend
                })
            }
            _ => None,
        }
    }

    /// This need's verdict for an author standing at `standing` in its lane.
    /// `expressions` is whether the channel is the hidden Space sticker
    /// pack's: there `manage_expressions` is the whole write permission.
    fn verdict(self, standing: &Standing, expressions: bool) -> ScopedAuthorization {
        let reads = || {
            standing
                .access
                .verdict(AccessLevel::Read, ScopedRejectReason::ChannelAccessDenied)
        };
        if expressions && matches!(self, Self::WriteSend | Self::WriteAttach) {
            return expression_write_verdict(standing);
        }
        // Review M3: a pack item is removed by a `manage_expressions` holder
        // or, as any message, by one who deletes others' messages.
        if expressions && self == Self::ModDelete {
            return match standing.verdict(
                RoomPermissions::DELETE_OTHERS_MESSAGES,
                ScopedRejectReason::MessageDeletePermissionDenied,
            ) {
                ScopedAuthorization::Admit => ScopedAuthorization::Admit,
                _ => expression_write_verdict(standing),
            };
        }
        match self {
            Self::Lane | Self::Tombstone => ScopedAuthorization::Admit,
            Self::Read => reads(),
            Self::ReadReact => both(
                standing.verdict(
                    RoomPermissions::ADD_REACTIONS,
                    ScopedRejectReason::ReactionPermissionDenied,
                ),
                reads(),
            ),
            Self::WriteSend => both(
                standing.verdict(
                    RoomPermissions::SEND_MESSAGE,
                    ScopedRejectReason::SendMessagePermissionDenied,
                ),
                standing
                    .access
                    .verdict(AccessLevel::Write, ScopedRejectReason::ChannelReadOnly),
            ),
            Self::WriteAttach => both(
                both(
                    standing.verdict(
                        RoomPermissions::SEND_MESSAGE,
                        ScopedRejectReason::SendMessagePermissionDenied,
                    ),
                    standing.verdict(
                        RoomPermissions::ATTACH_FILES,
                        ScopedRejectReason::AttachPermissionDenied,
                    ),
                ),
                standing
                    .access
                    .verdict(AccessLevel::Write, ScopedRejectReason::ChannelReadOnly),
            ),
            Self::ModDelete => standing.verdict(
                RoomPermissions::DELETE_OTHERS_MESSAGES,
                ScopedRejectReason::MessageDeletePermissionDenied,
            ),
        }
    }
}

/// How one lane position stands for each [`ContentNeed`], device losses
/// included (see [`lane_standing_at`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneStanding([ScopedAuthorization; ContentNeed::COUNT]);

impl LaneStanding {
    /// The verdict for `need`.
    #[must_use]
    pub fn verdict(&self, need: ContentNeed) -> &ScopedAuthorization {
        &self.0[need.index()]
    }
}

/// How `position` stands for each [`ContentNeed`] against `view`, in
/// `reading` (ADR 0055 plan slice S46b): today's lane standing at that
/// position ([`lane_permission_at`]), mapped to each need; content a voice
/// channel carries none of is refused whatever the lane's standing
/// (`VoiceChannelContent`, plan milestone M12). A removed device's past is
/// never judged again (ADR 0062): its records signed after the removal are
/// refused before they reach governance.
pub fn lane_standing_at<G: GovernanceView>(
    view: &G,
    anchors: &ChainAnchors,
    position: &LanePosition,
    reading: StatementReading,
) -> LaneStanding {
    LaneStanding(need_verdicts(view, anchors, position, reading))
}

/// [`lane_standing_at`]'s verdicts: each need's verdict from the lane's
/// standing and the channel's type alone.
pub(super) fn need_verdicts<G: GovernanceView>(
    view: &G,
    anchors: &ChainAnchors,
    position: &LanePosition,
    reading: StatementReading,
) -> [ScopedAuthorization; ContentNeed::COUNT] {
    let voice = view.channel_kind(position.chain.channel_id) == Some(RoomChannelType::VOICE);
    let expressions = view.channel_expressions(position.chain.channel_id);
    let standing = lane_permission_at(view, anchors, position, reading);
    ContentNeed::ALL.map(|need| {
        let voiceless = matches!(
            need,
            ContentNeed::ReadReact
                | ContentNeed::WriteSend
                | ContentNeed::WriteAttach
                | ContentNeed::ModDelete
                | ContentNeed::Tombstone
        );
        if voice && voiceless {
            return ScopedAuthorization::Reject(ScopedRejectReason::VoiceChannelContent);
        }
        match &standing {
            Ok(standing) => need.verdict(standing, expressions),
            Err(verdict) => verdict.clone(),
        }
    })
}

/// The write verdict inside the hidden expressions channel: a
/// `manage_expressions` holder may write, one whose grant took the bit away
/// is admitted without effect, and one who never held it is admitted without
/// effect too rather than refused, so its writer lane never wedges on a
/// channel it has no business writing. Authoring refuses all three before it
/// signs.
fn expression_write_verdict(standing: &Standing) -> ScopedAuthorization {
    match standing.verdict(
        RoomPermissions::MANAGE_EXPRESSIONS,
        ScopedRejectReason::ExpressionsPermissionDenied,
    ) {
        ScopedAuthorization::Admit => ScopedAuthorization::Admit,
        ScopedAuthorization::Pending { .. } => ScopedAuthorization::Pending {
            missing: Vec::new(),
        },
        ScopedAuthorization::NoEffect(_) | ScopedAuthorization::Reject(_) => {
            ScopedAuthorization::NoEffect(ScopedRejectReason::ExpressionsPermissionDenied)
        }
    }
}

/// How a statement of the loss `loss_id` judges `position`: at or below its
/// lane cutoff it keeps it, above it it cuts it. Without a statement, an
/// anchor holding the loss cuts it, a statement-free loss it does not hold
/// keeps it, and otherwise `reading` decides (see "Anchors" in the module
/// documentation).
fn record_verdict<G: GovernanceView>(
    view: &G,
    anchors: &ChainAnchors,
    position: &LanePosition,
    loss_id: RoomOperationId,
    reading: StatementReading,
) -> RecordVerdict {
    let chain = &position.chain;
    if view.automatic_cut(loss_id).is_some() {
        // ADR 0066: the signed frontier replaces the anchor rule. A position
        // at or below the committed tip keeps the permission it had; a later
        // position (a descendant of the tip) loses only what the loss takes,
        // which `Cuts` subtracts for a grant or Everyone layer. A position off
        // the tip's path is an unobserved concurrent use and loses that too.
        match anchors.automatic_cuts.get(&loss_id) {
            Some(Some(tip)) if !view.operation_known(tip.operation) => {
                // A tip this device cannot resolve is unknown evidence: hold
                // it, never read it as a cut.
                return RecordVerdict::Missing;
            }
            Some(Some(tip)) => match position.operation {
                Some(operation) => {
                    let prefix = operation == tip.operation
                        || view
                            .operation_precedes(operation, tip.operation)
                            .unwrap_or(false);
                    if !prefix {
                        return RecordVerdict::Cuts;
                    }
                }
                None if position.author_seq > tip.seq => return RecordVerdict::Cuts,
                None => {}
            },
            // An empty chain captured no position of this chain. A later use
            // that saw the loss keeps the bits its anchor then held; one that
            // did not is unknown, never a deletion of the past.
            Some(None) => {
                if !anchors.holds(position.author_seq, loss_id) {
                    return RecordVerdict::Missing;
                }
            }
            // No opening at all is unknown: hold, never cut.
            None => return RecordVerdict::Missing,
        }
    }
    let Some(statement) = view.statement(loss_id, chain.channel_id, chain.account_id) else {
        if anchors.automatic_cuts.contains_key(&loss_id) {
            return RecordVerdict::Keeps;
        }
        if anchors.holds(position.author_seq, loss_id) {
            return RecordVerdict::Cuts;
        }
        if view.statement_free(loss_id) {
            return RecordVerdict::Keeps;
        }
        return match reading {
            StatementReading::Reach => RecordVerdict::Keeps,
            StatementReading::Kept => RecordVerdict::Missing,
        };
    };
    let (membership, device_id, device_generation) = chain.cutoff_chain();
    if position.author_seq <= statement.cutoff(membership, device_id, device_generation) {
        RecordVerdict::Keeps
    } else {
        RecordVerdict::Cuts
    }
}

/// How a content operation stands in its own lane at its own position (ADR
/// 0055 owner decisions 28, 31, 32 and 33), returning its author's standing
/// there.
///
/// A lane of a membership incarnation without effect has none either. The
/// owner's lanes of the incarnation it owns the Space under read, write and
/// hold every bit everywhere; an old owner's hold what the ownership a
/// transfer took gives them, as an Admin appointment would (plan slice S38).
/// A lane belongs to its author's membership incarnation, which every denial
/// that took it cuts -- each one that ended it or, while none did, each ban
/// of its author in force: above any of their statements' cutoffs for its
/// lane the operation has no effect. Below them it needs access to the
/// channel ([`lane_access`]) and an anchor in force at its position: one no
/// anchor covers has no effect (`Unanchored`, see "Anchors" in the module
/// documentation), the owner's included, though without any source of
/// access it waits for one first. It then waits (`Pending`, never shown or
/// relayed) until each such denial's
/// statement in this channel is admitted -- in the `Kept` reading; `Reach`
/// reads a missing statement as keeping. Otherwise its author holds there
/// the Space's default member mask and what its incarnation's role and Admin
/// grants give it at that position (see "Losses in channels" in the module
/// documentation of `scoped_space`), and the access its incarnation's
/// sources give it. This reads only final governance and the position, so a
/// full fold and an extension judge it alike.
pub(super) fn lane_permission_at<G: GovernanceView>(
    view: &G,
    anchors: &ChainAnchors,
    position: &LanePosition,
    reading: StatementReading,
) -> Result<Standing, ScopedAuthorization> {
    let chain = &position.chain;
    if !view.incarnation_effective(chain.account_id, chain.membership) {
        return Err(ScopedAuthorization::NoEffect(
            ScopedRejectReason::IneffectiveReference,
        ));
    }
    let unanchored = Err(ScopedAuthorization::NoEffect(
        ScopedRejectReason::Unanchored,
    ));
    let anchored = anchors.covers(position.author_seq);
    if view.owner() == Some((chain.account_id, chain.membership)) {
        return if anchored {
            Ok(Standing::OWNER)
        } else {
            unanchored
        };
    }
    let verdict =
        |loss_id: RoomOperationId| record_verdict(view, anchors, position, loss_id, reading);
    let mut missing = false;
    for denial_id in view.incarnation_denials(chain.account_id, chain.membership) {
        match verdict(denial_id) {
            RecordVerdict::Keeps => {}
            RecordVerdict::Missing => missing = true,
            RecordVerdict::Cuts => {
                return Err(ScopedAuthorization::NoEffect(
                    ScopedRejectReason::AfterDenialCutoff,
                ));
            }
        }
    }
    let sources = view.access_sources(chain.channel_id, chain.account_id, chain.membership);
    let access = channel_access(&sources, &verdict);
    lane_access(view, chain, &access)?;
    if !anchored {
        return unanchored;
    }
    if missing {
        return Err(ScopedAuthorization::Pending {
            missing: Vec::new(),
        });
    }
    let everyone = view.everyone_permissions();
    let bits = everyone.bits(&verdict);
    let (mut kept, mut reach, mut had) = (bits.kept, bits.reach, everyone.had);
    let mut kept_admin = false;
    let mut reach_admin = false;
    for grant in view.incarnation_grants(chain.account_id, chain.membership) {
        let bits = grant.bits(&verdict);
        kept = kept.union(bits.kept);
        reach = reach.union(bits.reach);
        had = had.union(grant.had);
        if grant.role_id.is_none() {
            kept_admin |= bits.kept.contains(RoomPermissions::ALL_ASSIGNABLE);
            reach_admin |= bits.reach.contains(RoomPermissions::ALL_ASSIGNABLE);
        }
    }
    apply_channel_overrides(
        view,
        chain,
        &verdict,
        &mut kept,
        &mut reach,
        &mut had,
        kept_admin,
        reach_admin,
    );
    Ok(Standing {
        kept: Some(kept),
        reach: Some(reach),
        had: Some(had),
        lost: ScopedRejectReason::PermissionRevoked,
        access,
    })
}

/// Whether the author of `position` held any bit of `bits` there
/// (P-MODERATION-SCALE: who is exempt from pacing), judged where the
/// position rests rather than by the author's standing now, so neither a
/// later demotion nor a later promotion changes the verdict:
///
/// - a loss takes the bits at the position as it takes any other: by its
///   statement's cutoff in the channel, or by the anchor in force there
///   (`StatementReading::Reach`, what content rows store);
/// - a source counts only when `source_held` says the position rests on it
///   -- the lane's anchor holds it -- so a grant made after the position
///   gives it nothing: the ownership the owner holds the Space by (as
///   [`GovernanceView::owner_record`] names it), each role assignment and
///   Admin appointment of the lane's incarnation, and the Space's Everyone
///   mask.
///
/// A position no anchor covers holds nothing: it has no effect at all. A
/// role's mask and the Everyone mask are read as they stand now: an update
/// that adds one of `bits` reaches positions that rest on the assignment,
/// or on the genesis, already.
pub fn lane_holds_at<G: GovernanceView>(
    view: &G,
    anchors: &ChainAnchors,
    position: &LanePosition,
    bits: RoomPermissions,
    source_held: impl Fn(RoomOperationId) -> bool,
) -> bool {
    lane_holds(view, anchors, position, bits, source_held, true)
}

/// #56: whether the author of `position` held any bit of `bits` there
/// through an explicitly assigned role alone -- never the Everyone mask, the
/// ownership or an Admin appointment -- judged as [`lane_holds_at`] judges.
pub fn lane_role_holds_at<G: GovernanceView>(
    view: &G,
    anchors: &ChainAnchors,
    position: &LanePosition,
    bits: RoomPermissions,
    source_held: impl Fn(RoomOperationId) -> bool,
) -> bool {
    lane_holds(view, anchors, position, bits, source_held, false)
}

fn lane_holds<G: GovernanceView>(
    view: &G,
    anchors: &ChainAnchors,
    position: &LanePosition,
    bits: RoomPermissions,
    source_held: impl Fn(RoomOperationId) -> bool,
    every_source: bool,
) -> bool {
    let chain = &position.chain;
    let reading = StatementReading::Reach;
    if !view.incarnation_effective(chain.account_id, chain.membership)
        || !anchors.covers(position.author_seq)
    {
        return false;
    }
    let any = |held: RoomPermissions| held.intersection(bits) != RoomPermissions::NONE;
    if every_source && view.owner() == Some((chain.account_id, chain.membership)) {
        return view.owner_record().is_none_or(&source_held);
    }
    let verdict =
        |loss_id: RoomOperationId| record_verdict(view, anchors, position, loss_id, reading);
    for denial_id in view.incarnation_denials(chain.account_id, chain.membership) {
        if verdict(denial_id) == RecordVerdict::Cuts {
            return false;
        }
    }
    if every_source && any(view.everyone_permissions().bits(&verdict).reach) {
        return true;
    }
    view.incarnation_grants(chain.account_id, chain.membership)
        .filter(|grant| every_source || grant.role_id.is_some())
        .any(|grant| source_held(grant.grant_operation_id) && any(grant.bits(&verdict).reach))
}

/// Whether a content operation in `chain` holds access to the channel at its
/// own position (ADR 0055 plan slices S34b and S34c, owner decisions 31 and
/// 32), where its incarnation's sources give it `access` (see
/// [`channel_access`]). Access is not part of the lane's identity: a source
/// gives it from its admission on, as every grant gives what it gives, and a
/// loss of that source ends it only above the loss's statement cutoff for
/// the lane. With access only within reach the operation waits for the
/// statements that decide it, and with access a loss took it has no effect.
/// Without any source, a member grant without effect naming the incarnation
/// leaves the operation without effect as well, and with none at all it
/// waits, since one may still arrive.
fn lane_access<G: GovernanceView>(
    view: &G,
    chain: &LaneChainId,
    access: &ChannelAccess,
) -> Result<(), ScopedAuthorization> {
    if access.had != AccessLevel::None {
        return match access.verdict(AccessLevel::Read, ScopedRejectReason::ChannelAccessDenied) {
            ScopedAuthorization::Admit => Ok(()),
            verdict => Err(verdict),
        };
    }
    if view.ineffective_access_grant(chain.channel_id, chain.account_id, chain.membership) {
        return Err(ScopedAuthorization::NoEffect(
            ScopedRejectReason::IneffectiveReference,
        ));
    }
    Err(ScopedAuthorization::Pending {
        missing: Vec::new(),
    })
}

/// The access `sources` give one position, whose losses' statements
/// `verdict` reads (ADR 0055 plan slice S34c, owner decision 32): the
/// strongest source no loss cut, for sure where no statement it waits for is
/// missing.
pub(super) fn channel_access(
    sources: &[AccessSource],
    verdict: &impl Fn(RoomOperationId) -> RecordVerdict,
) -> ChannelAccess {
    let mut access = ChannelAccess::NONE;
    for source in sources {
        access.source(
            source.level,
            source.losses.iter().map(|loss_id| verdict(*loss_id)),
        );
    }
    access
}

/// One source of access to a channel (ADR 0055 plan slice S34c, owner
/// decision 32): how far it goes, and every loss that takes it -- the
/// revocations of its grant and, for a role grant, the unassignment or
/// deletion of the assignment it reaches the incarnation through, or for an
/// Admin appointment its removals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessSource {
    pub level: AccessLevel,
    pub losses: Vec<RoomOperationId>,
}

/// Two requirements' verdicts at once (ADR 0055 plan slice S34c): rejected
/// when either is, without effect when either has none, waiting when either
/// waits, admitted when both are; `first` wins a tie.
pub(super) fn both(first: ScopedAuthorization, second: ScopedAuthorization) -> ScopedAuthorization {
    let rank = |verdict: &ScopedAuthorization| match verdict {
        ScopedAuthorization::Reject(_) => 0,
        ScopedAuthorization::NoEffect(_) => 1,
        ScopedAuthorization::Pending { .. } => 2,
        ScopedAuthorization::Admit => 3,
    };
    if rank(&second) < rank(&first) {
        second
    } else {
        first
    }
}

/// How far access to a channel goes (ADR 0055 plan slice S34c): ordered, so
/// the stronger of two sources is their maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccessLevel {
    None,
    Read,
    Write,
}

/// The access to a channel an operation's author holds at the operation's
/// own position (ADR 0055 plan slice S34c), as [`Standing`] holds its
/// permission: `kept` for sure, `reach` should every record it waits for keep
/// it, and `had` before any loss took it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ChannelAccess {
    pub(super) kept: AccessLevel,
    pub(super) reach: AccessLevel,
    pub(super) had: AccessLevel,
}

impl ChannelAccess {
    /// No access there, and never any.
    pub(super) const NONE: Self = Self {
        kept: AccessLevel::None,
        reach: AccessLevel::None,
        had: AccessLevel::None,
    };

    /// The owner's: reading and writing every channel, for as long as it
    /// owns the Space.
    const OWNER: Self = Self {
        kept: AccessLevel::Write,
        reach: AccessLevel::Write,
        had: AccessLevel::Write,
    };

    /// Counts one source of access at `level`, whose losses' records judge
    /// the position as `verdicts` say: a loss whose record cuts it takes the
    /// source, one without a record in the channel leaves it only within
    /// reach.
    fn source(&mut self, level: AccessLevel, verdicts: impl IntoIterator<Item = RecordVerdict>) {
        self.had = self.had.max(level);
        let mut missing = false;
        for verdict in verdicts {
            match verdict {
                RecordVerdict::Keeps => {}
                RecordVerdict::Missing => missing = true,
                RecordVerdict::Cuts => return,
            }
        }
        self.reach = self.reach.max(level);
        if !missing {
            self.kept = self.kept.max(level);
        }
    }

    /// `Admit` when it reaches `needed` for sure, `Pending` when only should
    /// every record it waits for keep it, `NoEffect` when a loss took it,
    /// else `Reject(denied)`.
    pub(super) fn verdict(
        &self,
        needed: AccessLevel,
        denied: ScopedRejectReason,
    ) -> ScopedAuthorization {
        if self.kept >= needed {
            ScopedAuthorization::Admit
        } else if self.reach >= needed {
            ScopedAuthorization::Pending {
                missing: Vec::new(),
            }
        } else if self.had >= needed {
            ScopedAuthorization::NoEffect(ScopedRejectReason::ChannelAccessRevoked)
        } else {
            ScopedAuthorization::Reject(denied)
        }
    }
}

/// Where an operation's author stands at the operation's own position (ADR
/// 0055 owner decisions 28, 30 and 33): `kept` is the permission it holds
/// there for sure, `None` for no membership held for sure; `reach` the
/// permission it holds there should every channel record it waits for keep
/// it, `None` for no membership even then; and `had` the one it would hold
/// had `lost` -- a denial of it, or a role or Admin revocation -- not taken
/// bits away, `None` for an author that never held any. In a channel's scope
/// or lane `access` is the access to the channel it holds there (plan slice
/// S34c), none in the Space scope.
pub(super) struct Standing {
    pub(super) kept: Option<RoomPermissions>,
    pub(super) reach: Option<RoomPermissions>,
    pub(super) had: Option<RoomPermissions>,
    pub(super) lost: ScopedRejectReason,
    pub(super) access: ChannelAccess,
}

impl Standing {
    /// The owner's: every assignable bit and every channel, for as long as
    /// it owns the Space.
    pub(super) const OWNER: Self = Self {
        kept: Some(RoomPermissions::ALL_ASSIGNABLE),
        reach: Some(RoomPermissions::ALL_ASSIGNABLE),
        had: Some(RoomPermissions::ALL_ASSIGNABLE),
        lost: ScopedRejectReason::AfterDenialCutoff,
        access: ChannelAccess::OWNER,
    };

    /// Whether the author holds every bit of `needed` there for sure.
    pub(super) fn holds(&self, needed: RoomPermissions) -> bool {
        self.kept.is_some_and(|kept| kept.contains(needed))
    }

    /// `Admit` when the author holds `needed` there, `Pending` when it holds
    /// it only if every channel record it waits for keeps it, `NoEffect` when
    /// it had it until something took it away, else `Reject(denied)`.
    pub(super) fn verdict(
        &self,
        needed: RoomPermissions,
        denied: ScopedRejectReason,
    ) -> ScopedAuthorization {
        if self.holds(needed) {
            ScopedAuthorization::Admit
        } else if self.reach.is_some_and(|reach| reach.contains(needed)) {
            ScopedAuthorization::Pending {
                missing: Vec::new(),
            }
        } else if self.had.is_some_and(|had| had.contains(needed)) {
            ScopedAuthorization::NoEffect(self.lost)
        } else {
            ScopedAuthorization::Reject(denied)
        }
    }

    /// Plan slice S1: `install_app`, which `manage_space` implies. A mask
    /// holding either grants the pin. Only the fold oracle judges a pin
    /// (the subject model has its own `Ctx::verdict_install_app`).
    #[cfg(feature = "fold-oracle")]
    pub(super) fn verdict_install_app(&self, denied: ScopedRejectReason) -> ScopedAuthorization {
        let grants = |mask: RoomPermissions| {
            mask.contains(RoomPermissions::INSTALL_APP)
                || mask.contains(RoomPermissions::MANAGE_SPACE)
        };
        if self.kept.is_some_and(grants) {
            ScopedAuthorization::Admit
        } else if self.reach.is_some_and(grants) {
            ScopedAuthorization::Pending {
                missing: Vec::new(),
            }
        } else if self.had.is_some_and(grants) {
            ScopedAuthorization::NoEffect(self.lost)
        } else {
            ScopedAuthorization::Reject(denied)
        }
    }
}

/// One role assignment or Admin appointment and the losses that take from
/// it (ADR 0055 plan slice S34a; see `ScopedLossIndex` in `scoped_space`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantLosses {
    /// The record that gives it: the role assignment, the Admin appointment,
    /// or the ownership a transfer took.
    pub grant_operation_id: RoomOperationId,
    /// The role it assigns, `None` for an Admin appointment: whose channel
    /// access it gives (ADR 0055 plan slice S34c).
    pub role_id: Option<RoomOperationId>,
    /// The membership incarnation the grant names, with which it ends.
    pub membership_operation_id: RoomOperationId,
    /// Every bit it gives that no loss took: its role's mask as the role's
    /// writes resolve it, every assignable bit for an Admin appointment.
    pub standing: RoomPermissions,
    /// Every bit it ever gave: every write of its role's, every assignable
    /// bit for an Admin appointment.
    pub had: RoomPermissions,
    pub losses: Vec<GrantLoss>,
}

/// One role or Admin loss of a grant: its revocation and the bits it takes
/// -- every bit for an unassignment, an Admin removal or a role deletion --
/// and whether it is a mask reduction, whose record keeping an operation
/// gives what it dropped back to that operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantLoss {
    pub revocation_id: RoomOperationId,
    pub bits: RoomPermissions,
    pub reduction: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionOverrideLayer {
    /// Deleted role targets retain historical had/loss evidence but match no current holder.
    pub active: bool,
    pub allow: RoomPermissions,
    pub deny: RoomPermissions,
    pub had_allow: RoomPermissions,
    pub losses: Vec<PermissionOverrideLoss>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionOverrideLoss {
    pub revocation_id: RoomOperationId,
    pub dropped_allow: RoomPermissions,
    pub added_deny: RoomPermissions,
}
impl PermissionOverrideLayer {
    pub(crate) fn at(
        &self,
        verdict: &impl Fn(RoomOperationId) -> RecordVerdict,
    ) -> (
        RoomPermissions,
        RoomPermissions,
        RoomPermissions,
        RoomPermissions,
    ) {
        let (mut restore_allow, mut possible_allow, mut cut_allow, mut missing_allow) = (
            RoomPermissions::NONE,
            RoomPermissions::NONE,
            RoomPermissions::NONE,
            RoomPermissions::NONE,
        );
        let (mut suspended_deny, mut possible_deny, mut cut_deny, mut missing_deny) = (
            RoomPermissions::NONE,
            RoomPermissions::NONE,
            RoomPermissions::NONE,
            RoomPermissions::NONE,
        );
        for loss in &self.losses {
            match verdict(loss.revocation_id) {
                RecordVerdict::Keeps => {
                    restore_allow = restore_allow.union(loss.dropped_allow);
                    suspended_deny = suspended_deny.union(loss.added_deny);
                }
                RecordVerdict::Missing => {
                    possible_allow = possible_allow.union(loss.dropped_allow);
                    missing_allow = missing_allow.union(loss.dropped_allow);
                    possible_deny = possible_deny.union(loss.added_deny);
                    missing_deny = missing_deny.union(loss.added_deny);
                }
                RecordVerdict::Cuts => {
                    cut_allow = cut_allow.union(loss.dropped_allow);
                    cut_deny = cut_deny.union(loss.added_deny);
                }
            }
        }
        (
            self.allow
                .union(restore_allow)
                .difference(cut_allow)
                .difference(missing_allow),
            self.allow
                .union(restore_allow)
                .union(possible_allow)
                .difference(cut_allow),
            self.deny
                .difference(suspended_deny)
                .union(cut_deny)
                .union(missing_deny),
            self.deny
                .difference(suspended_deny)
                .difference(possible_deny)
                .union(cut_deny),
        )
    }
}
#[expect(
    clippy::too_many_arguments,
    reason = "The same channel verdict updates kept, reachable and historical permissions with independent admin status."
)]
fn apply_channel_overrides<G: GovernanceView>(
    view: &G,
    chain: &LaneChainId,
    verdict: &impl Fn(RoomOperationId) -> RecordVerdict,
    kept: &mut RoomPermissions,
    reach: &mut RoomPermissions,
    had: &mut RoomPermissions,
    kept_admin: bool,
    reach_admin: bool,
) {
    if let Some(layer) =
        view.channel_permission_override(chain.channel_id, RoomPermissionOverrideTarget::Everyone)
    {
        let (allow_kept, allow_reach, deny_kept, deny_reach) = layer.at(verdict);
        if !kept_admin {
            *kept = kept.difference(deny_kept).union(allow_kept);
        }
        if !reach_admin {
            *reach = reach.difference(deny_reach).union(allow_reach);
        }
        *had = had.union(layer.had_allow);
    }
    let (mut allow_kept, mut allow_reach, mut deny_kept, mut deny_reach) = (
        RoomPermissions::NONE,
        RoomPermissions::NONE,
        RoomPermissions::NONE,
        RoomPermissions::NONE,
    );
    for grant in view.incarnation_grants(chain.account_id, chain.membership) {
        let Some(role_id) = grant.role_id else {
            continue;
        };
        let mut role_kept = true;
        let mut role_reach = true;
        for loss in grant.losses.iter().filter(|loss| !loss.reduction) {
            match verdict(loss.revocation_id) {
                RecordVerdict::Keeps => {}
                RecordVerdict::Missing => role_kept = false,
                RecordVerdict::Cuts => {
                    role_kept = false;
                    role_reach = false;
                }
            }
        }
        if let Some(layer) = view.channel_permission_override(
            chain.channel_id,
            RoomPermissionOverrideTarget::Role { role_id },
        ) {
            let (ak, ar, dk, dr) = layer.at(verdict);
            if role_kept {
                allow_kept = allow_kept.union(ak);
                deny_reach = deny_reach.union(dr);
            }
            if role_reach {
                allow_reach = allow_reach.union(ar);
                deny_kept = deny_kept.union(dk);
            }
            *had = had.union(layer.had_allow);
        }
    }
    if !kept_admin {
        *kept = kept.difference(deny_kept).union(allow_kept);
    }
    if !reach_admin {
        *reach = reach.difference(deny_reach).union(allow_reach);
    }
}

/// What one grant gives an operation: the bits it holds for sure, and the
/// ones it holds should every record it waits for keep it.
pub(super) struct GrantBits {
    pub(super) kept: RoomPermissions,
    pub(super) reach: RoomPermissions,
}

/// Borrowed mask/loss data shared by ordinary grants and future Everyone
/// state. It carries no role, Admin classification or membership identity.
/// Construction alone is descriptive and confers no authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionLayer<'a> {
    pub standing: RoomPermissions,
    pub had: RoomPermissions,
    pub losses: &'a [GrantLoss],
}

impl GrantLosses {
    pub fn permission_layer(&self) -> PermissionLayer<'_> {
        PermissionLayer {
            standing: self.standing,
            had: self.had,
            losses: &self.losses,
        }
    }

    pub(super) fn bits(&self, verdict: &impl Fn(RoomOperationId) -> RecordVerdict) -> GrantBits {
        self.permission_layer().bits(verdict)
    }
}

impl PermissionLayer<'_> {
    /// What this grant gives an operation whose losses' records `verdict`
    /// reads (ADR 0055 owner decision 33): a loss whose record cuts the
    /// operation takes its bits, one without a record in its channel leaves
    /// them only within reach, and a mask reduction whose record keeps the
    /// operation gives back what it dropped, where no other loss takes it.
    pub(super) fn bits(&self, verdict: &impl Fn(RoomOperationId) -> RecordVerdict) -> GrantBits {
        let mut cut = RoomPermissions::NONE;
        let mut missing = RoomPermissions::NONE;
        let mut restored = RoomPermissions::NONE;
        let mut restorable = RoomPermissions::NONE;
        for loss in self.losses {
            match verdict(loss.revocation_id) {
                RecordVerdict::Keeps if loss.reduction => restored = restored.union(loss.bits),
                RecordVerdict::Keeps => {}
                RecordVerdict::Missing => {
                    missing = missing.union(loss.bits);
                    if loss.reduction {
                        restorable = restorable.union(loss.bits);
                    }
                }
                RecordVerdict::Cuts => cut = cut.union(loss.bits),
            }
        }
        let given = self.standing.union(restored);
        GrantBits {
            kept: given.difference(cut).difference(missing),
            reach: given.union(restorable).difference(cut),
        }
    }
}

/// How a loss's records in one channel judge one operation of its subject
/// there (ADR 0055 owner decision 33).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecordVerdict {
    /// A record keeps the operation: it is at or below its chain's cutoff.
    Keeps,
    /// The channel holds no record of the loss for the subject yet, which
    /// cuts nothing until it does.
    Missing,
    /// A record cuts the operation: it is above its chain's cutoff.
    Cuts,
}
