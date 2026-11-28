use super::*;

/// ADR 0062 R6: one account's current manifest, as a peer holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedAuthorityHead {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
}

/// ADR 0062 R6: the most account heads one `AuthorityHeads` frame carries.
pub const ROOM_SCOPED_AUTHORITY_HEADS: usize = 64;

/// Session-frame tags. Serde enum ordinals are never relied on -- the manual
/// tagged-tuple encoding below matches the one `room_scoped_support_fetch`'s
/// request/response kinds already use. The tag is open (P-FORWARD-COMPAT D3,
/// D6): a frame naming a tag this build does not know decodes as
/// `CanonicalWireError::Unknown`, which a responder answers with
/// [`Self::Unsupported`] when it was a request and drops when it was a notice.
#[derive(Clone, Debug, PartialEq, Eq)]
// Session carriers stay inline; boxing would allocate for bounded protocol responses.
#[allow(clippy::large_enum_variant)]
pub enum RoomScopedFrameKind {
    ReportExchange {
        topic: RoomScopeId,
        offers: BoundedVec<crate::reporting::ReportOffer, { crate::reporting::REPORT_OFFERS }>,
        want: BoundedVec<RoomOperationId, { crate::reporting::REPORT_WANTS }>,
        ext: crate::codec::OpaqueExtensions,
    },
    ReportRelay {
        topic: RoomScopeId,
        entries: BoundedVec<crate::reporting::ReportBytes, 1>,
        ext: crate::codec::OpaqueExtensions,
    },
    ReportStatusRelay {
        topic: RoomScopeId,
        entries: BoundedVec<crate::reporting::ReportStatusBytes, 16>,
        ext: crate::codec::OpaqueExtensions,
    },
    ReportReceipt {
        topic: RoomScopeId,
        reports: BoundedVec<RoomOperationId, 16>,
        ext: crate::reporting::ReportReceiptExt,
    },
    Heads {
        scope: RoomScopeIdBody,
        heads: RoomScopedHeadsList,
        page: u16,
    },
    OpsPush {
        ops: RoomScopedOpsList,
        objects: RoomScopedObjectBatch,
        ext: OpsPushExt,
    },
    WantOps {
        operation_ids: RoomScopedWantOpsList,
    },
    JoinRequest(SignedRoomTargetJoinRequest, RoomOperationId),
    JoinAccepted(SignedRoomScopedOperation),
    Close {
        code: RoomScopedCloseCode,
        retry_after_ms: Option<u32>,
    },
    /// One page of the S11a peer account-authority exchange (owner
    /// decision/gap G11): a page of the exchanged account's root-governance
    /// closure, bound to `commitment` (whose own `account_id` names the
    /// exchanged account, so it is not repeated as a separate field). A
    /// receiver accumulates every page up to and including the one with
    /// `last == true`, then validates the concatenated envelopes against
    /// `commitment` (`ManifestAuthorityCommitment::validate_envelopes`) and
    /// the peer's current manifest before constructing
    /// `hub_room::AcceptedRoomAccountAuthority`. This frame proves shape
    /// only: per-envelope integrity and account binding, and that
    /// `commitment` is itself well-formed -- never that the accumulated
    /// closure matches `commitment`, that `commitment` is authentic, or that
    /// any authority is granted.
    AuthorityPage {
        commitment: ManifestAuthorityCommitment,
        envelopes: RoomScopedAuthorityEnvelopes,
        page_index: u32,
        last: bool,
    },
    /// ADR 0055 plan slice S23c1, owner decision 21: requests a one-use
    /// permit to GET one scoped `ATTACHMENT` origin's ciphertext blob over
    /// the Blob protocol, granted (or refused) entirely inside this
    /// authenticated session rather than through a separate preflight
    /// protocol the way the legacy Space attachment path needs one. `nonce`
    /// correlates this request with its `AttachmentPermitResponse`: the
    /// origin id alone cannot, since several requests for the same origin
    /// can be outstanding on one session at once (see
    /// `RoomScopedAttachmentPermitNonce`'s own doc). `chunk_ranges` are
    /// exactly the ranges of the Blob GET the requester is about to send:
    /// the permit is reserved for that one intent and redeemed only by a GET
    /// naming the same ranges, so a download resumed after a partial one asks
    /// for the missing remainder alone.
    AttachmentPermitRequest {
        origin_operation_id: RoomOperationId,
        nonce: RoomScopedAttachmentPermitNonce,
        chunk_ranges: SpaceBlobChunkRanges,
    },
    /// The answer to one `AttachmentPermitRequest`, echoing back its own
    /// `origin_operation_id`/`nonce` alongside the grant or refusal. A
    /// required, must-deliver frame on the granting side -- never a
    /// droppable live push -- exactly like a `WantOps` response.
    AttachmentPermitResponse {
        origin_operation_id: RoomOperationId,
        nonce: RoomScopedAttachmentPermitNonce,
        result: RoomScopedAttachmentPermitResult,
    },
    /// ADR 0055 plan slice S25b2, owner decision 23: a non-member link
    /// holder's first frame on the join stream, alongside (or instead of)
    /// [`Self::JoinRequest`] -- see `hub_app::scoped_room::join`'s own module
    /// doc for exactly which peers may send this and how the issuer answers.
    /// `display_name` and the note in `ext` are entirely self-asserted and
    /// unverified. `ext` ends the frame.
    JoinLinkRequest {
        display_name: Option<RoomScopedJoinLinkDisplayName>,
        ext: JoinLinkRequestExt,
    },
    /// The answer to one `JoinLinkRequest`.
    JoinLinkResponse {
        result: RoomScopedJoinLinkResult,
    },
    /// ADR 0055 plan slice S27a (owner decisions 17, 19, 24): requests that
    /// this session's own peer relay `account_id`'s accepted account
    /// authority -- its own account-governance closure plus current
    /// manifest -- the same shape the S11a handshake's own `AuthorityPage`
    /// exchanges for the session's two peers, extended here to any third
    /// account the peer may have accepted. `nonce` correlates this request
    /// with its own `AuthorityResponsePage`/`AuthorityUnavailable` answer,
    /// the same role `RoomScopedAuthorityRequestNonce`'s own doc describes.
    /// See `hub_app::scoped_room::sync`'s own module doc ("Account
    /// authority relay") for exactly who may ask, who may answer, and why:
    /// an authority is self-certifying (rebuildable from nothing but its
    /// own governance envelopes), so any member holding it may safely
    /// relay it to any other member with standing to ask.
    AuthorityRequest {
        account_id: AccountId,
        nonce: RoomScopedAuthorityRequestNonce,
    },
    /// One page of the account authority `account_id`/`nonce` requested,
    /// echoing both back alongside the page itself
    /// ([`RoomScopedAuthorityResponsePage`]). A receiver accumulates pages
    /// by strictly increasing `page_index` until `last`, exactly as
    /// `AuthorityPage` is accumulated, then validates the concatenated
    /// envelopes against the accumulated `commitment` and builds
    /// `hub_room::AcceptedRoomAccountAuthority` -- the identical
    /// construction the S11a handshake itself uses, minus that handshake's
    /// own extra device-key binding check, which only makes sense for the
    /// session's own authenticated peer, never a third account being
    /// relayed. Must-deliver on the answering side, never dropped as a
    /// live push, exactly like a `WantOps` response.
    AuthorityResponsePage {
        account_id: AccountId,
        nonce: RoomScopedAuthorityRequestNonce,
        page: RoomScopedAuthorityResponsePage,
    },
    /// The answering peer either is not itself a member of this room, the
    /// requested `account_id` is not (or was never) a member of this room,
    /// or the peer simply does not hold that account's authority. The
    /// requester does not learn which: either way it falls back to a
    /// bounded retry, another connected session, or gives up (see the
    /// module doc above and `hub_app::scoped_room::sync`'s own "Account
    /// authority relay" section).
    AuthorityUnavailable {
        account_id: AccountId,
        nonce: RoomScopedAuthorityRequestNonce,
    },
    /// ADR 0055 plan slice M11b (owner decision 36): an eager push along
    /// `topic`'s PlumTree. Each entry is one operation with the delivery
    /// round it travels at, and `objects` are their companion channel
    /// objects, under `OpsPush`'s own bounds and object rules. Every
    /// operation must belong to `topic` ([`derive_room_scoped_gossip_topic`]);
    /// nothing here shows that either peer may read it. Operations pulled
    /// with `WantOps` keep travelling in `OpsPush`, never here.
    GossipPush {
        topic: RoomScopeId,
        entries: RoomScopedGossipPushEntries,
        objects: RoomScopedObjectBatch,
    },
    /// A lazy push: announces operations without their bodies, 1 to 256
    /// strictly ascending nonzero operation ids, each with the round its
    /// announcer would push it at.
    GossipIHave {
        topic: RoomScopeId,
        announcements: RoomScopedGossipAnnouncements,
    },
    /// Asks the receiver to push `topic` eagerly to the sender from now on
    /// and, naming an operation, to push that one.
    GossipGraft {
        topic: RoomScopeId,
        operation_id: Option<RoomOperationId>,
        round: u16,
    },
    /// Asks the receiver to only announce `topic` to the sender from now on.
    GossipPrune {
        topic: RoomScopeId,
    },
    /// Digest anti-entropy for one Space or channel, named by its topic id:
    /// the sender's [`derive_room_scoped_heads_digest`] over the heads of the
    /// unit's scopes. A receiver whose own digest differs answers with its
    /// digest and `request` set, and the sender then sends per-scope `Heads`
    /// for the unit.
    HeadsDigest {
        topic: RoomScopeId,
        digest: RoomScopedHeadsDigest,
        request: bool,
    },
    /// Plan milestone M12 (ADR 0055 owner decision 43): voice presence on a
    /// voice channel's topic, 1 to 16 device-signed states of participants in
    /// that channel, strictly ascending by account then device. A device
    /// sends it only to peers that may read the channel and forwards a state
    /// only after verifying and admitting it; nothing here shows either.
    VoiceState {
        topic: RoomScopeId,
        states: RoomScopedVoiceStates,
    },
    /// Asks the receiver for the voice states it currently holds for the
    /// channel `topic` names, as a device does on joining the channel.
    VoiceStateRequest {
        topic: RoomScopeId,
    },
    /// Plan slice M07e1 (ADR 0055 owner decision 57): delivery evidence. The
    /// sender admitted, from a push, the operations `operation_ids` names --
    /// 1 to 64 strictly ascending nonzero ids -- in the writer lane `scope`,
    /// and the receiver authored them. Unsigned: only the session's own
    /// authenticated peer is believed, and nobody forwards it. Nothing here
    /// shows that the sender holds any of them.
    OpsAdmitted {
        scope: RoomScopeIdBody,
        operation_ids: RoomScopedAdmittedOpsList,
    },
    /// Plan slice S44a (ADR 0055 owner decisions 77 and 78): online presence
    /// on a Space's governance topic, 1 to 32 device-signed states of its
    /// members' devices, strictly ascending by account then device. A device
    /// sends it only to peers that read the Space topic and forwards a state
    /// only after verifying and admitting it; nothing here shows either.
    PresenceState {
        topic: RoomScopeId,
        states: RoomScopedPresenceStates,
    },
    /// Asks the receiver for the presence states it currently holds for the
    /// Space `topic` names, and with `with_last_seen` also for its last-seen
    /// evidence, as a device whose presence book is cold does: one page of
    /// them, of the accounts after `after` (P-PRESENCE-SCALE). The answer's
    /// states come in `PresenceState` frames, then a `PresenceRequestEnd`.
    PresenceRequest {
        topic: RoomScopeId,
        with_last_seen: bool,
        after: Option<AccountId>,
    },
    /// Plan slice S44a (ADR 0055 owner decision 82): one device-signed typing
    /// signal on its text channel's topic. A device sends it only to peers
    /// that read the channel and forwards it only after verifying and
    /// admitting it; nothing here shows either.
    Typing {
        topic: RoomScopeId,
        signal: SignedTypingSignal,
    },
    /// Plan slice S37f (ADR 0055 owner decision 68): the answer of a
    /// responder that holds the session's peer for a current member to that
    /// peer's `JoinRequest` or `JoinLinkRequest` -- a device of the account,
    /// recovered from its seed or holding no state of the Space, redeeming a
    /// link. It carries nothing: the session goes on as an ordinary member
    /// session, and the responder's heads follow it.
    JoinAlreadyMember,
    /// Plan slice S47b (ADR 0039): 1 to 8 device-signed redacted member
    /// profile cards on a Space's governance topic, strictly ascending by
    /// account. A device sends it only to peers that read the Space topic and
    /// forwards a card only after verifying and admitting it; nothing here
    /// shows either.
    MemberProfiles {
        topic: RoomScopeId,
        cards: RoomScopedMemberProfileCards,
    },
    // 32 named the whole-Space card request, gone with P-PRESENCE-SCALE;
    // never reuse it.
    /// ADR 0055 plan slice S46g (the S46 design's section 6.1): asks for one
    /// window of the topic the pull names -- see [`RoomScopedTopicPull`].
    /// The operations answering it travel in `OpsPush` frames, then one
    /// `TopicPullEnd`. Nothing here shows that the requester may read the
    /// topic or holds the chains it names.
    TopicPull(RoomScopedTopicPull),
    /// Ends one window of a `TopicPull` of `topic`: `sent` operations came
    /// before it, and `complete` says that nothing of the pull remains.
    TopicPullEnd {
        topic: RoomScopeId,
        sent: u16,
        complete: bool,
    },
    /// P-FORWARD-COMPAT D6: the answer to a request whose tag `kind` this
    /// responder does not know, as HTTP answers 501. The session goes on.
    Unsupported {
        kind: u16,
    },
    /// P-PRESENCE-SCALE D1: an eager push along the Space's presence gossip
    /// tree, apart from its operation tree: 1 to 32 device-signed presence
    /// states of the Space `topic` names, each with its delivery round. A
    /// device forwards a state only after verifying and admitting it;
    /// nothing here shows either.
    PresencePush {
        topic: RoomScopeId,
        entries: RoomScopedPresencePushEntries,
    },
    /// A lazy push along the presence tree: 1 to 256 strictly ascending
    /// presence gossip ids (`presence_state::derive_presence_gossip_id`),
    /// each with the round its announcer would push it at.
    PresenceIHave {
        topic: RoomScopeId,
        announcements: RoomScopedGossipAnnouncements,
    },
    /// Asks the receiver to push the presence tree eagerly to the sender
    /// from now on and, naming a state, to push that one.
    PresenceGraft {
        topic: RoomScopeId,
        state_id: Option<RoomOperationId>,
        round: u16,
    },
    /// Asks the receiver to only announce the presence tree to the sender
    /// from now on.
    PresencePrune {
        topic: RoomScopeId,
    },
    /// Ends the answer to one `PresenceRequest`: `next` names the account
    /// the next page starts after, `None` when nothing remains.
    PresenceRequestEnd {
        topic: RoomScopeId,
        next: Option<AccountId>,
    },
    /// P-PRESENCE-SCALE D1: asks the receiver, a device that holds the
    /// Space's presence book, which of 1 to 64 strictly ascending accounts
    /// are online, and how many members are.
    PresenceQuery {
        topic: RoomScopeId,
        accounts: RoomScopedPresenceQueryAccounts,
    },
    /// The answer to one `PresenceQuery`: the asked accounts that are
    /// online, strictly ascending, and how many members are online in all,
    /// at least as many. Unsigned: only the session's own peer is believed.
    PresenceQueryAnswer {
        topic: RoomScopeId,
        online_count: u32,
        online: RoomScopedPresenceQueryAccounts,
    },
    /// P-PRESENCE-SCALE D2: the channel of the Space `topic` names that the
    /// sender's device views now, `None` for none. Unsigned and never
    /// forwarded: it speaks for the session's own peer alone.
    Viewing {
        topic: RoomScopeId,
        channel: Option<RoomChannelId>,
    },
    /// Asks the receiver which accounts it knows to view the channel `topic`
    /// names.
    ViewersQuery {
        topic: RoomScopeId,
    },
    /// The answer to one `ViewersQuery`: 0 to 16 strictly ascending
    /// accounts the receiver knows to view the channel.
    Viewers {
        topic: RoomScopeId,
        viewers: RoomScopedViewers,
    },
    /// P-PRESENCE-SCALE section 3: asks the receiver for the cards of 1 to
    /// 64 strictly ascending accounts of the Space `topic` names, each newer
    /// than the profile revision the asker holds. The answer comes in
    /// `MemberProfiles` frames, and leaves out what it holds no newer card
    /// of.
    MemberCardsRequest {
        topic: RoomScopeId,
        wanted: RoomScopedWantedCards,
    },
    /// P-PRESENCE-SCALE D4: the operation `operation_id`, in the channel
    /// `topic` names, mentions the receiver's account. A notice: the
    /// receiver notifies only once it holds the operation and the mention
    /// holds there.
    MentionNotice {
        topic: RoomScopeId,
        operation_id: RoomOperationId,
    },
    /// P-ATTACHMENT-SWARM: the sender's device holds the ciphertext of the
    /// attachments `objects` names -- 1 to 16 strictly ascending nonzero
    /// content ids -- in the channel `topic` names, and may serve them. A
    /// notice, sent only to peers that read the channel and never forwarded:
    /// it speaks for the session's own peer alone, and a permit request still
    /// decides whether that peer serves.
    ObjectHave {
        topic: RoomScopeId,
        objects: RoomScopedObjectHaves,
    },
    /// Soundboard: the sender's device holds the clips of the sounds
    /// `sounds` names -- 1 to 16 strictly ascending nonzero
    /// `(sound id, content id)` pairs -- in the Space `topic` names, and may
    /// serve them. A notice, sent only to peers in the Space and never
    /// forwarded; a permit request still decides whether that peer serves.
    SoundHave {
        topic: RoomScopeId,
        sounds: RoomScopedSoundHaves,
    },
    /// P-KEY-BUNDLE: asks for parts of the key bundle `hash` names -- 0 its
    /// header, `i + 1` its chunk `i` -- from a peer that holds it as its
    /// sealer or a custodian. Any member may be served: every part is
    /// ciphertext to its devices, checked against the epoch's announcement.
    KeyBundleFetch {
        hash: [u8; 32],
        parts: RoomScopedKeyBundleParts,
    },
    /// P-KEY-BUNDLE: one part of the key bundle `hash` names, as held, in
    /// answer to a [`Self::KeyBundleFetch`]; a part not held is not sent.
    KeyBundlePart {
        hash: [u8; 32],
        index: u16,
        bytes: RoomScopedKeyBundlePartBytes,
    },
    /// P-SPACE-CHECKPOINTS section 6: 1 to 8 device-signed attestations of
    /// governance checkpoints of the Space `topic` names, strictly ascending
    /// by (checkpoint, account, device). A notice, sent by the devices first
    /// in rank to their session peers; a receiver keeps one only after
    /// checking its signature, its author's standing and the checkpoint's
    /// verdict.
    CheckpointAttestations {
        topic: RoomScopeId,
        attestations: RoomScopedCheckpointAttestations,
    },
    HistoryPull(RoomScopedHistoryPull),
    HistoryPage(RoomScopedHistoryPage),
    /// 6e E1 (R-SPACE-3): join requests the sender, a device holding
    /// `invite`, stored or denied, 1 to 16 strictly ascending by account, on
    /// the Space's governance topic. A notice, sent only to session peers whose
    /// account holds `invite` too and never forwarded: it speaks for the
    /// session's own peer alone, and a relayed request grants nothing -- an
    /// approval is an ordinary invite only its target may accept. `ext` ends
    /// the frame.
    JoinRequestRelay {
        topic: RoomScopeId,
        entries: RoomScopedRelayedJoinRequests,
        ext: OpaqueExtensions,
    },
    /// R-FRIEND-1 (owner decision, 2026-10-06): asks the session's peer for
    /// its account's friend invite, for a friend request from a Space the two
    /// share, since member cards carry no friend code. `nonce`, sixteen
    /// bytes the requester picks, not all zero, correlates the answer.
    /// Nothing here shows that the requester may have the invite: the peer's
    /// device decides.
    MemberInviteRequest {
        nonce: [u8; 16],
    },
    /// ADR 0062 R6: the current manifest of each account the sender holds a
    /// removal of a device for (at most [`ROOM_SCOPED_AUTHORITY_HEADS`]). A
    /// peer that holds an older authority of one fetches the newer one, so a
    /// removal reaches members that never meet the account's devices.
    AuthorityHeads {
        heads: BoundedVec<RoomScopedAuthorityHead, ROOM_SCOPED_AUTHORITY_HEADS>,
        ext: OpaqueExtensions,
    },
    /// The answer to one `MemberInviteRequest`, echoing its `nonce`: the
    /// canonical bytes of the peer account's HubCard as its friend invite
    /// carries it, or `None`, one answer for every refusal. The requester
    /// checks that the bytes make a friend invite naming the session's peer.
    MemberInviteResponse {
        nonce: [u8; 16],
        invite: Option<RoomScopedMemberInviteCard>,
    },
    /// Review finding 2: the sender's `device` at `device_generation`
    /// cannot open any key of the epoch `epoch_id` of the channel `topic`
    /// names that counts as sealed to it. A notice to session peers, once
    /// per epoch; a `manage_channels` holder stops counting those keys for
    /// the device and seals it the epoch again.
    KeyWanted {
        topic: RoomScopeId,
        epoch_id: ChannelKeyEpochId,
        device_id: DeviceId,
        device_generation: u32,
    },
    /// #51: reaction states of the channel `topic` names, each the latest
    /// its sender holds of its (target, reactor), strictly ascending by
    /// them: a live update, a push beside a history page, or the answer to a
    /// `ReactionStatesWant`. Nothing here shows a state is signed or counts.
    ReactionStates {
        topic: RoomScopeId,
        states: RoomScopedReactionStates,
        next: Option<RoomScopedReactionContinuation>,
    },
    /// #51: asks for the reaction states the peer holds of `targets`,
    /// strictly ascending message creates of the channel `topic` names,
    /// whose summary differs from the one each carries. `ext` ends the
    /// frame.
    ReactionStatesWant {
        topic: RoomScopeId,
        targets: RoomScopedReactionTargets,
        cursor: Option<RoomScopedReactionCursor>,
        ext: OpaqueExtensions,
    },
    /// Polls: one poll of the channel `topic` names -- its definition and
    /// early end when the peer's summary says they differ, and a page of vote
    /// states strictly ascending by voter. A live update, a push beside a
    /// history page, or the answer to a `PollStatesWant`. Nothing here shows a
    /// state is signed, counts or belongs to a live target.
    PollStates {
        topic: RoomScopeId,
        poll: RoomScopedPollStatePage,
    },
    /// Polls: asks for the poll states the peer holds of `targets`, strictly
    /// ascending message creates of the channel `topic` names, whose summary
    /// differs from the one each carries. `ext` ends the frame.
    PollStatesWant {
        topic: RoomScopeId,
        targets: RoomScopedPollTargets,
        cursor: Option<RoomScopedPollCursor>,
        ext: OpaqueExtensions,
    },
    /// #170: one member device's sealed Space push registration, addressed to
    /// this session's waker device. The waker opens it with its device key,
    /// verifies the member device's signature, and stores one row; nothing in
    /// the frame proves either until it does.
    WakeRegister {
        revision: u32,
        registration: crate::space_wake::SealedSpaceWakeRegistration,
        ext: OpaqueExtensions,
    },
    /// The waker's answer to one `WakeRegister`: the revision the waker holds
    /// for the device (zero when it has none) and whether it stored, found its
    /// row newer or refused it. An unknown state is kept as such and treated
    /// as a refusal; a zero revision is valid.
    WakeRegistered {
        room: RoomId,
        revision: u32,
        state: crate::space_wake::SpaceWakeRegisteredState,
        ext: OpaqueExtensions,
    },
    /// Yapps realtime in a group or Space text channel: the sender's device
    /// takes part in the live session of the app instance `instance` of
    /// `channel` under `live_id` (`on`), or left it. Unsigned and never
    /// forwarded: it speaks for the session's own peer alone, and a receiver
    /// forgets it after `VIEWING_EXPIRY_MS` unless it is renewed.
    AppLive {
        channel: RoomChannelId,
        instance: WebxdcInstanceId,
        live_id: [u8; 16],
        on: bool,
    },
    /// Asks the receiver which accounts it knows to be live in `instance`.
    AppLiveQuery {
        channel: RoomChannelId,
        instance: WebxdcInstanceId,
    },
    /// The answer to one `AppLiveQuery`: 0 to 16 strictly ascending accounts
    /// the receiver knows to be live in `instance`.
    AppLivePeers {
        channel: RoomChannelId,
        instance: WebxdcInstanceId,
        accounts: RoomScopedAppLivePeers,
    },
    /// One app frame of a live session, signed by its sender's device; its
    /// `join_id` carries the sender's `live_id`. Forwarded unchanged between
    /// devices live in the same instance, never stored.
    AppLiveData(AppRealtimeFrame),
    /// A member's press, choice or Yapp call for the bot it names, signed by the member's
    /// device; sent only to the bot's device, never forwarded or stored
    /// (docs/design/bot-accounts.md, "Interactions").
    BotInteraction(BotInteraction),
    /// The bot's answer to one `BotInteraction`, on the session it came in on; never stored.
    BotInteractionReply(BotInteractionReply),
    /// A tag this build does not know. Only decoding produces it, and the
    /// codec reports such a frame as `CanonicalWireError::Unknown` without
    /// reading past the tag, so no decoded frame carries it and no build
    /// sends it.
    Unknown {
        tag: u16,
    },
}

crate::codec::extensions! {
    /// RH3b request correlation only, required: a page echoes its pull's
    /// nonce. A nonce proves no permission, Original, floor or object
    /// entitlement.
    ///
    /// P-RANGED-HISTORY (2026-11-16): the fields that select the serving
    /// order (W1), continue inside a segment (W2) and ask for one chain
    /// (W3). All are odd, critical: a responder that does not know one
    /// must refuse the frame rather than serve the wrong order or the
    /// wrong chain.
    pub struct RoomScopedHistoryExt {
        2 => request_nonce: [u8;16],
        /// W1: `1` serves segments newest first (a `before`/`next` anchor
        /// time and operation); `2` serves chain tails in the fixed chain
        /// order (a `before`/`next` chain position). Required on a pull and
        /// nonzero; a responder refuses an order it does not serve rather
        /// than reading the cursor under the wrong one.
        1 => order: u8,
        /// W2: a chain position `(seq, operation)` a run goes on upward
        /// from. On a pull, and echoed by a page whose last run stopped
        /// inside a segment.
        3 => within: (u64, RoomOperationId),
        /// W3: the writer-lane chain `(scope, device, generation)` a pull
        /// asks for alone: its tail segment, the segment below `before`, or,
        /// with `within`, the rest of a segment.
        5 => chain: (RoomScopeId, DeviceId, u32),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedHistoryPull {
    pub topic: RoomScopeId,
    pub since_ms: u64,
    pub before: Option<(u64, RoomOperationId)>,
    pub max_ops: u16,
    pub ext: RoomScopedHistoryExt,
}

/// One [`RoomScopedHistoryPage`] floor: its chain (a `ChainRef`), the
/// writer-lane position and the operation there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedHistoryFloor {
    pub chain: crate::ids::ChainRef,
    pub seq: u64,
    pub operation_id: RoomOperationId,
}

/// The most seeds one `HistoryPage` names: W5 (P-RANGED-HISTORY,
/// 2026-11-16). A page of short segments covers a 30-day window in about
/// half the round trips eight seeds did. The bound lives in
/// `ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedHistoryPage {
    pub topic: RoomScopeId,
    pub operations: RoomScopedOpsList,
    pub objects: RoomScopedObjectBatch,
    pub next: Option<(u64, RoomOperationId)>,
    pub floors: BoundedVec<RoomScopedHistoryFloor, ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS>,
    pub ext: RoomScopedHistoryExt,
}

impl RoomScopedFrameKind {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        match self {
            Self::HistoryPull(pull) => {
                validate_gossip_topic(&pull.topic)?;
                if pull.ext.request_nonce.is_none_or(|nonce| nonce == [0; 16])
                    || !matches!(pull.ext.order, Some(order) if order != 0)
                    || pull.max_ops == 0
                    || usize::from(pull.max_ops) > ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS
                    || pull.before.is_some_and(|(_, id)| all_zero(id.as_bytes()))
                    || pull
                        .ext
                        .within
                        .is_some_and(|(_, id)| all_zero(id.as_bytes()))
                    || pull.ext.chain.is_some_and(|(scope, device, _)| {
                        all_zero(scope.as_bytes()) || all_zero(device.as_bytes())
                    })
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::HistoryPage(page) => {
                validate_gossip_topic(&page.topic)?;
                // Apply the ordinary payload checks by reference, an operation of a kind this
                // build does not know before its scope is judged. A history page can carry the
                // whole frame budget; cloning it solely to validate would duplicate every
                // operation body/ciphertext.
                for operation in page.operations.as_slice() {
                    validate_operation_entry(
                        operation,
                        RoomScopedSessionShapeError::InvalidOperation,
                    )?;
                }
                if page.ext.request_nonce.is_none_or(|nonce| nonce == [0; 16])
                    || page
                        .ext
                        .within
                        .is_some_and(|(_, id)| all_zero(id.as_bytes()))
                    || page.next.is_some_and(|(_, id)| all_zero(id.as_bytes()))
                    || page.operations.as_slice().iter().any(|operation| {
                        let scope = &operation.unsigned.id_body.scope;
                        scope.kind != RoomScopeKind::WRITER_LANE
                            || derive_room_scoped_gossip_topic(scope).ok() != Some(Some(page.topic))
                    })
                    || page
                        .floors
                        .as_slice()
                        .windows(2)
                        .any(|pair| pair[0].chain >= pair[1].chain)
                    || page.floors.as_slice().iter().any(|floor| {
                        floor.seq == 0
                            || all_zero(floor.chain.as_bytes())
                            || all_zero(floor.operation_id.as_bytes())
                    })
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                for object in page.objects.as_slice() {
                    object.validate_shape()?;
                }
                Ok(())
            }
            Self::Heads {
                scope,
                heads,
                page: _,
            } => {
                scope
                    .validate_structural_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidScope)?;
                if !scope.kind.is_known() {
                    return Err(RoomScopedSessionShapeError::UnknownScope(scope.kind.code()));
                }
                scope
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidScope)?;
                if heads.as_slice().iter().any(|id| all_zero(id.as_bytes()))
                    || heads.as_slice().windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err(RoomScopedSessionShapeError::InvalidHeads);
                }
                Ok(())
            }
            Self::OpsPush { ops, objects, ext } => {
                if let Some(round) = &ext.opening_complete
                    && (all_zero(round.as_bytes())
                        || !ops.is_empty()
                        || !objects.is_empty()
                        || ext.not_held_below.is_some()
                        || ext.opening_catalog.is_some())
                {
                    return Err(RoomScopedSessionShapeError::InvalidHeadsDigest);
                }
                if let Some(catalog) = &ext.opening_catalog {
                    catalog.validate_shape()?;
                    if !ops.is_empty() || !objects.is_empty() || ext.not_held_below.is_some() {
                        return Err(RoomScopedSessionShapeError::InvalidHeadsDigest);
                    }
                }
                for op in ops.as_slice() {
                    validate_operation_entry(op, RoomScopedSessionShapeError::InvalidOperation)?;
                }
                for object in objects.as_slice() {
                    object.validate_shape()?;
                }
                if let Some(chains) = &ext.not_held_below {
                    let chain = |entry: &RoomScopedNotHeld| {
                        (entry.lane_scope, entry.device_id, entry.device_generation)
                    };
                    let chains = chains.as_slice();
                    if chains.iter().any(|entry| {
                        all_zero(entry.lane_scope.as_bytes())
                            || all_zero(entry.device_id.as_bytes())
                            || entry.device_generation == 0
                            || entry.held_from <= 1
                    }) || chains
                        .windows(2)
                        .any(|pair| chain(&pair[0]) >= chain(&pair[1]))
                    {
                        return Err(RoomScopedSessionShapeError::InvalidNotHeld);
                    }
                }
                Ok(())
            }
            Self::WantOps { operation_ids } => {
                validate_operation_id_selector(operation_ids.as_slice())
            }
            Self::JoinRequest(request, invite_operation_id) => {
                request
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidJoinRequest)?;
                if all_zero(invite_operation_id.as_bytes())
                    || request.unsigned.invite_operation_id != *invite_operation_id
                {
                    return Err(RoomScopedSessionShapeError::InvalidJoinRequest);
                }
                Ok(())
            }
            Self::JoinAccepted(operation) => validate_operation_entry(
                operation,
                RoomScopedSessionShapeError::InvalidJoinAcceptance,
            ),
            Self::Close {
                code,
                retry_after_ms,
            } => match (*code == RoomScopedCloseCode::BUSY, retry_after_ms) {
                (true, Some(value)) if ROOM_SCOPED_SESSION_CLOSE_RETRY_AFTER_MS.contains(value) => {
                    Ok(())
                }
                (true, _) => Err(RoomScopedSessionShapeError::InvalidCloseRetryAfter),
                (false, None) => Ok(()),
                (false, Some(_)) => Err(RoomScopedSessionShapeError::InvalidCloseRetryAfter),
            },
            Self::AuthorityPage {
                commitment,
                envelopes,
                page_index: _,
                last: _,
            } => {
                commitment
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidAuthorityCommitment)?;
                let envelopes = envelopes.as_slice();
                if envelopes.is_empty()
                    || envelopes.windows(2).any(|pair| {
                        pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id
                    })
                    || envelopes.iter().any(|envelope| {
                        envelope.unsigned.id_body.account_id != commitment.account_id
                            || envelope.validate_integrity().is_err()
                    })
                {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes);
                }
                Ok(())
            }
            Self::AttachmentPermitRequest {
                origin_operation_id,
                nonce,
                chunk_ranges,
            } => {
                if all_zero(origin_operation_id.as_bytes())
                    || all_zero(nonce.as_bytes())
                    || validate_chunk_ranges(chunk_ranges).is_err()
                {
                    return Err(RoomScopedSessionShapeError::InvalidAttachmentPermitRequest);
                }
                Ok(())
            }
            Self::AttachmentPermitResponse {
                origin_operation_id,
                nonce,
                result,
            } => {
                if all_zero(origin_operation_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAttachmentPermitResponse);
                }
                result
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidAttachmentPermitResponse)
            }
            Self::JoinLinkRequest { display_name, ext } => {
                if let Some(display_name) = display_name {
                    let display_name = display_name.as_str();
                    if display_name.is_empty() || display_name.chars().any(char::is_control) {
                        return Err(RoomScopedSessionShapeError::InvalidJoinLinkDisplayName);
                    }
                }
                if let Some(note) = &ext.note
                    && !is_join_link_note(note.as_str())
                {
                    return Err(RoomScopedSessionShapeError::InvalidJoinLinkNote);
                }
                if ext.proof.is_some_and(|proof| !proof.is_well_formed())
                    || ext.work.is_some_and(|work| !work.is_well_formed())
                    || ext
                        .request
                        .as_ref()
                        .is_some_and(|request| request.validate_shape().is_err())
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::JoinLinkResponse { result } => result.validate_shape(),
            Self::AuthorityRequest { account_id, nonce } => {
                if all_zero(account_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityRequest);
                }
                Ok(())
            }
            Self::AuthorityResponsePage {
                account_id,
                nonce,
                page,
            } => {
                if all_zero(account_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityRequest);
                }
                page.commitment
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidAuthorityCommitment)?;
                if page.commitment.account_id != *account_id {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityCommitment);
                }
                let envelopes = page.envelopes.as_slice();
                if envelopes.is_empty()
                    || envelopes.windows(2).any(|pair| {
                        pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id
                    })
                    || envelopes.iter().any(|envelope| {
                        envelope.unsigned.id_body.account_id != *account_id
                            || envelope.validate_integrity().is_err()
                    })
                {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes);
                }
                Ok(())
            }
            Self::AuthorityUnavailable { account_id, nonce } => {
                if all_zero(account_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityRequest);
                }
                Ok(())
            }
            Self::GossipPush {
                topic,
                entries,
                objects,
            } => {
                validate_gossip_topic(topic)?;
                validate_gossip_push_entries(topic, entries.as_slice())?;
                for object in objects.as_slice() {
                    object.validate_shape()?;
                }
                Ok(())
            }
            Self::GossipIHave {
                topic,
                announcements,
            } => {
                validate_gossip_topic(topic)?;
                validate_gossip_announcements(announcements.as_slice())
            }
            Self::GossipGraft {
                topic,
                operation_id,
                round,
            } => {
                validate_gossip_topic(topic)?;
                if operation_id.is_some_and(|id| all_zero(id.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                validate_gossip_round(*round)
            }
            Self::GossipPrune { topic } => validate_gossip_topic(topic),
            Self::HeadsDigest {
                topic,
                digest,
                request: _,
            } => {
                validate_gossip_topic(topic)?;
                if all_zero(digest.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidHeadsDigest);
                }
                Ok(())
            }
            Self::VoiceState { topic, states } => {
                validate_gossip_topic(topic)?;
                validate_voice_states(topic, states.as_slice())
            }
            Self::VoiceStateRequest { topic } => validate_gossip_topic(topic),
            Self::OpsAdmitted {
                scope,
                operation_ids,
            } => {
                scope
                    .validate_structural_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidOpsAdmittedScope)?;
                if !scope.kind.is_known() {
                    return Err(RoomScopedSessionShapeError::UnknownScope(scope.kind.code()));
                }
                if scope.validate_shape().is_err() || scope.kind != RoomScopeKind::WRITER_LANE {
                    return Err(RoomScopedSessionShapeError::InvalidOpsAdmittedScope);
                }
                validate_operation_id_selector(operation_ids.as_slice())
            }
            Self::PresenceState { topic, states } => {
                validate_gossip_topic(topic)?;
                validate_presence_states(topic, states.as_slice())
            }
            Self::PresenceRequest {
                topic,
                with_last_seen: _,
                after,
            } => {
                validate_gossip_topic(topic)?;
                if after.is_some_and(|after| all_zero(after.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::Typing { topic, signal } => {
                validate_gossip_topic(topic)?;
                validate_typing_signal(topic, signal)
            }
            Self::JoinAlreadyMember => Ok(()),
            Self::MemberProfiles { topic, cards } => {
                validate_gossip_topic(topic)?;
                validate_member_profile_cards(topic, cards.as_slice())
            }
            Self::TopicPull(pull) => pull.validate_shape(),
            Self::TopicPullEnd {
                topic,
                sent,
                complete: _,
            } => {
                validate_gossip_topic(topic)?;
                if usize::from(*sent) > ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW {
                    return Err(RoomScopedSessionShapeError::InvalidTopicPullEnd);
                }
                Ok(())
            }
            Self::Unsupported { kind } => {
                if *kind == 0 {
                    return Err(RoomScopedSessionShapeError::InvalidUnsupportedKind);
                }
                Ok(())
            }
            Self::PresencePush { topic, entries } => {
                validate_gossip_topic(topic)?;
                validate_presence_push_entries(topic, entries.as_slice())
            }
            Self::PresenceIHave {
                topic,
                announcements,
            } => {
                validate_gossip_topic(topic)?;
                validate_gossip_announcements(announcements.as_slice())
            }
            Self::PresenceGraft {
                topic,
                state_id,
                round,
            } => {
                validate_gossip_topic(topic)?;
                if state_id.is_some_and(|id| all_zero(id.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                validate_gossip_round(*round)
            }
            Self::PresencePrune { topic } | Self::ViewersQuery { topic } => {
                validate_gossip_topic(topic)
            }
            Self::PresenceRequestEnd { topic, next } => {
                validate_gossip_topic(topic)?;
                if next.is_some_and(|next| all_zero(next.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::PresenceQuery { topic, accounts } => {
                validate_gossip_topic(topic)?;
                validate_account_list(accounts.as_slice(), false)
            }
            Self::PresenceQueryAnswer {
                topic,
                online_count,
                online,
            } => {
                validate_gossip_topic(topic)?;
                validate_account_list(online.as_slice(), true)?;
                if usize::try_from(*online_count).is_ok_and(|count| count < online.len()) {
                    return Err(RoomScopedSessionShapeError::InvalidPresenceQueryAnswer);
                }
                Ok(())
            }
            Self::Viewing { topic, channel } => {
                validate_gossip_topic(topic)?;
                if channel.is_some_and(|channel| all_zero(channel.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidViewingChannel);
                }
                Ok(())
            }
            Self::Viewers { topic, viewers } => {
                validate_gossip_topic(topic)?;
                validate_account_list(viewers.as_slice(), true)
            }
            Self::MemberCardsRequest { topic, wanted } => {
                validate_gossip_topic(topic)?;
                let accounts: Vec<AccountId> = wanted
                    .as_slice()
                    .iter()
                    .map(|wanted| wanted.account_id)
                    .collect();
                validate_account_list(&accounts, false)
            }
            Self::MentionNotice {
                topic,
                operation_id,
            } => {
                validate_gossip_topic(topic)?;
                if all_zero(operation_id.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ObjectHave { topic, objects } => {
                validate_gossip_topic(topic)?;
                let objects = objects.as_slice();
                if objects.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if objects.iter().any(|object| all_zero(object.as_bytes()))
                    || objects.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::SoundHave { topic, sounds } => {
                validate_gossip_topic(topic)?;
                let sounds = sounds.as_slice();
                if sounds.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if sounds.iter().any(|sound| sound.validate_shape().is_err())
                    || sounds
                        .windows(2)
                        .any(|pair| pair[0].sound_id >= pair[1].sound_id)
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::KeyBundleFetch { hash, parts } => {
                let parts = parts.as_slice();
                if all_zero(hash) || parts.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if parts.windows(2).any(|pair| pair[0] >= pair[1]) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::KeyBundlePart { hash, bytes, .. } => {
                if all_zero(hash) || bytes.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                Ok(())
            }
            Self::CheckpointAttestations {
                topic,
                attestations,
            } => {
                validate_gossip_topic(topic)?;
                let attestations = attestations.as_slice();
                if attestations.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                let order = |attestation: &SignedCheckpointAttestation| {
                    let unsigned = &attestation.unsigned;
                    (
                        unsigned.checkpoint_operation_id,
                        unsigned.account_id,
                        unsigned.device_id,
                    )
                };
                if attestations
                    .iter()
                    .any(|attestation| attestation.validate_shape().is_err())
                    || attestations
                        .windows(2)
                        .any(|pair| order(&pair[0]) >= order(&pair[1]))
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ReportExchange {
                topic,
                offers,
                want,
                ext,
            } => {
                validate_gossip_topic(topic)?;
                let ids: Vec<_> = offers
                    .as_slice()
                    .iter()
                    .map(|o| o.id)
                    .chain(want.as_slice().iter().copied())
                    .collect();
                if ids
                    .iter()
                    .enumerate()
                    .any(|(i, id)| id.as_bytes() == &[0; 32] || ids[..i].contains(id))
                    || offers.as_slice().iter().any(|o| {
                        o.reporter.as_bytes() == &[0; 32]
                            || o.target.is_some_and(|id| id.as_bytes() == &[0; 32])
                            || o.status.is_some_and(|id| id.as_bytes() == &[0; 32])
                    })
                    || (offers.is_empty() && want.is_empty())
                    || ext.encoded_len() > 1024
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ReportRelay {
                topic,
                entries,
                ext,
            } => {
                validate_gossip_topic(topic)?;
                if entries.is_empty() || ext.encoded_len() > 1024 {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ReportStatusRelay {
                topic,
                entries,
                ext,
            } => {
                validate_gossip_topic(topic)?;
                if entries.is_empty() || ext.encoded_len() > 1024 {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ReportReceipt {
                topic,
                reports,
                ext,
            } => {
                validate_gossip_topic(topic)?;
                if ext.status_receipt == Some(false)
                    || reports.is_empty()
                    || ext.encoded_len() > 1024
                    || reports.as_slice().iter().any(|id| all_zero(id.as_bytes()))
                    || reports.as_slice().windows(2).any(|p| p[0] >= p[1])
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::JoinRequestRelay { topic, entries, .. } => {
                validate_gossip_topic(topic)?;
                let entries = entries.as_slice();
                if entries.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if entries
                    .windows(2)
                    .any(|pair| pair[0].requester_account_id() >= pair[1].requester_account_id())
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                if entries
                    .iter()
                    .any(|entry| entry.request.validate_shape().is_err())
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::AuthorityHeads { heads, .. } => {
                let heads = heads.as_slice();
                if heads.iter().any(|head| {
                    all_zero(head.account_id.as_bytes()) || all_zero(head.manifest_id.as_bytes())
                }) || heads
                    .windows(2)
                    .any(|pair| pair[0].account_id >= pair[1].account_id)
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::MemberInviteRequest { nonce } => {
                if *nonce == [0; 16] {
                    return Err(RoomScopedSessionShapeError::InvalidMemberInvite);
                }
                Ok(())
            }
            Self::MemberInviteResponse { nonce, invite } => {
                if *nonce == [0; 16] || invite.as_ref().is_some_and(|invite| invite.is_empty()) {
                    return Err(RoomScopedSessionShapeError::InvalidMemberInvite);
                }
                Ok(())
            }
            Self::KeyWanted {
                epoch_id,
                device_id,
                device_generation,
                ..
            } => {
                if epoch_id.as_bytes() == &[0; 32]
                    || device_id.as_bytes() == &[0; 32]
                    || *device_generation == 0
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ReactionStates {
                topic,
                states,
                next,
            } => {
                validate_gossip_topic(topic)?;
                if let Some(next) = next {
                    validate_reaction_targets(next.targets.as_slice(), Some(&next.cursor))?;
                    if states.as_slice().last().is_some_and(|last| {
                        (
                            last.unsigned.target_create_operation_id,
                            last.unsigned.reactor_account_id,
                        ) >= (next.cursor.target, next.cursor.reactor)
                    }) {
                        return Err(RoomScopedSessionShapeError::InvalidSelector);
                    }
                    if states.is_empty() {
                        return Ok(());
                    }
                }
                validate_reaction_states(topic, states.as_slice())
            }
            Self::ReactionStatesWant {
                topic,
                targets,
                cursor,
                ..
            } => {
                validate_gossip_topic(topic)?;
                validate_reaction_targets(targets.as_slice(), cursor.as_ref())
            }
            Self::PollStates { topic, poll } => validate_poll_states(topic, poll),
            Self::PollStatesWant {
                topic,
                targets,
                cursor,
                ..
            } => {
                validate_gossip_topic(topic)?;
                validate_poll_targets(targets.as_slice(), cursor.as_ref())
            }
            Self::WakeRegister {
                revision,
                registration,
                ..
            } => {
                if *revision == 0 {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                registration
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidSelector)
            }
            // M6: zero revisions and unknown states are answers an older waker
            // legitimately sends; the member treats an unknown state as one it
            // cannot use, never as a decode failure of the whole frame.
            Self::WakeRegistered { room, .. } => {
                if all_zero(room.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::AppLive {
                channel,
                instance,
                live_id,
                on: _,
            } => {
                if all_zero(channel.as_bytes()) || all_zero(instance) || all_zero(live_id) {
                    return Err(RoomScopedSessionShapeError::InvalidAppLive);
                }
                Ok(())
            }
            Self::AppLiveQuery { channel, instance } => {
                if all_zero(channel.as_bytes()) || all_zero(instance) {
                    return Err(RoomScopedSessionShapeError::InvalidAppLive);
                }
                Ok(())
            }
            Self::AppLivePeers {
                channel,
                instance,
                accounts,
            } => {
                if all_zero(channel.as_bytes()) || all_zero(instance) {
                    return Err(RoomScopedSessionShapeError::InvalidAppLive);
                }
                validate_account_list(accounts.as_slice(), true)
            }
            Self::AppLiveData(frame) => frame
                .validate_shape()
                .map_err(|_| RoomScopedSessionShapeError::InvalidAppLive),
            Self::BotInteraction(interaction) => interaction
                .validate_shape()
                .map_err(|_| RoomScopedSessionShapeError::InvalidBotInteraction),
            Self::BotInteractionReply(reply) => reply
                .validate_shape()
                .map_err(|_| RoomScopedSessionShapeError::InvalidBotInteraction),
            Self::Unknown { tag } => Err(RoomScopedSessionShapeError::UnknownFrameKind(*tag)),
        }
    }

    /// The frame's extension region, for the shapes that carry one.
    pub(super) fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        match self {
            Self::JoinLinkRequest { ext, .. } => Some(ext),
            Self::OpsPush { ext, .. } => Some(ext),
            Self::HistoryPull(pull) => Some(&pull.ext),
            Self::HistoryPage(page) => Some(&page.ext),
            Self::JoinRequestRelay { ext, .. } => Some(ext),
            Self::ReportRelay { ext, .. } | Self::ReportStatusRelay { ext, .. } => Some(ext),
            Self::ReportReceipt { ext, .. } => Some(ext),
            Self::ReportExchange { ext, .. } => Some(ext),
            Self::ReactionStatesWant { ext, .. } => Some(ext),
            Self::PollStatesWant { ext, .. } => Some(ext),
            Self::WakeRegister { ext, .. } | Self::WakeRegistered { ext, .. } => Some(ext),
            _ => None,
        }
    }
}
