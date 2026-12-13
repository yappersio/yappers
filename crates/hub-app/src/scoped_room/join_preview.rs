//! Test round 1, T8: the Space join preview. Before a join request is sent,
//! a device holding an invite link, a join link or a Space code learns what
//! it joins -- the Space's name, how many members it has and how many are
//! online, who invited, the invite's expiry and the Space's join policy --
//! or why it cannot: the link expired, was revoked, is not for this account,
//! is no link at all, or nobody answers. A card showing a link in a message
//! reads its joined, expired and revoked states the same way, so repeated
//! previews are cheap.
//!
//! ## Design
//!
//! What this device can tell alone it tells alone ([`preview_join`]): a
//! link that does not parse is [`ScopedJoinPreviewStatus::Invalid`]; a Space
//! the local account belongs to -- by its admitted state or its account's
//! Space directory -- is [`ScopedJoinPreviewStatus::AlreadyMember`], with
//! the details read locally; an invite link targeting another account is
//! [`ScopedJoinPreviewStatus::NotForYou`]; and one whose invite expired by
//! the local clock, past [`ALLOWED_CLOCK_SKEW_MS`], is
//! [`ScopedJoinPreviewStatus::Expired`]. Every link also carries the Space
//! name its device signed ([`crate::ScopedLinkDisplayHint`]), shown while
//! nobody answers.
//!
//! Everything else it asks the device the link names, over the preview's own
//! ALPN (`hub_core::room_join_preview`), before any handshake: the asker is
//! no member, and holding the link is what authorizes the preview -- a join
//! link's request names the link's unguessable room id, an invite link's
//! also the invite the link carries. The answering device
//! ([`answer_preview`]) reads its own admitted state: an unknown Space or
//! invite is unknown, which the asker shows as invalid; an invite that was
//! cancelled, no longer lets its target join, expired or was accepted says
//! so; a join link under an invite-only policy, or on a device whose account
//! left the Space, is revoked. A Space the account's directory hides here (a
//! leave or removal another device of the account recorded) is unknown,
//! after the same reads, as one this device never held (owner decision
//! 2026-10-25). Only a link that can join is answered with the details. The
//! answering device need not be the inviter's own: any
//! member device the link names answers from the same state, which is all
//! a link can reach, since it names exactly one device.
//!
//! The preview carries no icon: the Space avatar is members-only (ADR 0055
//! owner decision 22), and a preview is answered to a non-member.
//!
//! ## Privacy (M-06)
//!
//! A link's addresses are its author's to choose, and a card in a message
//! previews with nobody asking ([`ScopedPreviewDial::Unasked`]). Such a preview
//! dials nothing and reads [`ScopedJoinPreviewStatus::NeedsClick`] (hostile
//! audit PR-1): any dial would tell the link's author this device's address
//! and when it read the message -- a tracking pixel -- and could probe its
//! own network or a relay the author runs. This is the rule image and page
//! embeds follow: merely showing a row tells no sender-chosen server anything.
//! The card still shows the link's own signed name. A preview the user asked
//! for ([`ScopedPreviewDial::UserAsked`]) dials the
//! link's public addresses and its relays, never an address that is not
//! public (`hub_net::without_private_addresses`). A card showing a link an
//! accepted friend sent in a direct message ([`ScopedPreviewDial::FromFriend`])
//! dials only when the device the link names is one of that friend's own
//! current devices, and then through the route direct messages already take
//! to it, never the link's own addresses or relays: it tells nobody anything
//! a direct message to that friend does not. Any other link (one a friend
//! passed on) reads `NeedsClick`, as for a card nobody asked for.
//!
//! ## Cost
//!
//! The answering side waits on at most [`PREVIEW_READS`] connections at once
//! for their request, [`PREVIEW_READS_PER_SOURCE`] of them per source address
//! (a direct /24 or /64, or every relayed source together). External findings
//! 5, A4 and hostile audit PR-2: no stranger holds a place from anyone else.
//! An endpoint's new connection takes the place of its own one still silent;
//! past its source's share it takes the place of that source's oldest silent
//! connection, and with every place taken, of the oldest silent connection of
//! the source holding the most -- an honest asker sends its request at once --
//! so connections that never ask cannot crowd out one that does, and a new
//! connection is never refused for them. A request is read under
//! [`PREVIEW_READ_TIMEOUT`] before it takes an answering slot, so a silent
//! connection holds none; then it is answered within
//! [`PREVIEW_SERVE_DEADLINE`]: at most [`PREVIEW_CONCURRENCY`] at once, one
//! per asking endpoint, [`PREVIEW_SLOTS_PER_SOURCE`] per direct source address
//! and [`PREVIEW_SLOTS_RELAYED`] for every relayed source together, so no two
//! sources hold every slot (hostile audit of land/c2), answering [`RoomJoinPreviewStatus::BUSY`] past that, and at most
//! [`PREVIEWS_PER_PEER`] per asking endpoint each [`PREVIEW_PEER_WINDOW`],
//! counted only for a request that got a slot. Past [`PREVIEW_PEERS_TRACKED`]
//! asking endpoints the window of the one first seen longest ago is
//! forgotten, never a new one refused. The asking side bounds each exchange by
//! [`PREVIEW_EXCHANGE_DEADLINE`] and keeps each answer, and each code it
//! resolved, in a small [`ScopedJoinPreviewCache`] for [`PREVIEW_ANSWER_TTL`]
//! ([`PREVIEW_UNREACHABLE_TTL`] for nobody answering); what the local state
//! tells is read afresh every time, so a card turns to joined as soon as the
//! join lands.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use hub_core::{
    codec::{CanonicalWireError, WireBody, decode_canonical_body, encode_canonical_body},
    domain::ProfileDisplayName,
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    message::MessageType,
    room_join_preview::{
        ROOM_JOIN_PREVIEW_ALPN, RoomJoinPreview, RoomJoinPreviewExt, RoomJoinPreviewRequest,
        RoomJoinPreviewResponse, RoomJoinPreviewStatus,
    },
    room_permissions::RoomHistoryEntitlement,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedJoinPolicy, decode_room_scoped_control_action,
    },
    wire::WireVersion,
};
use hub_crypto::{PermanentCode, ShortCode};
use hub_net::{
    GenericFrameIoError, IrohEndpointAddr, ScopedDialer, ScopedLink, ScopedLinkError,
    ScopedListener, ScopedRecvStream, ScopedSendStream, SourceAddress,
    short_code_registry::ShortCodeRegistry,
};
use hub_room::GovernanceState;
use tokio::{io::AsyncWriteExt, time::Instant};

use crate::{
    HubApp, ResolvedShortCode, ScopedInviteLink, ScopedJoinLink, ScopedLinkDisplayHint,
    ShortCodeUseError, scoped_invite_link::SCOPED_INVITE_LINK_PREFIX,
    scoped_join_link::SCOPED_JOIN_LINK_PREFIX,
};

use super::{
    ScopedEndpointHint, ScopedRoomUseCases, governance, member_profiles,
    session_runtime::current_time_ms, space_directory,
};

/// The longest an asking device spends on one preview exchange or one code
/// resolution: dial, request and answer.
const PREVIEW_EXCHANGE_DEADLINE: Duration = Duration::from_secs(8);
/// The longest a code resolution takes: long enough for the DHT to answer (Wave R1)
/// while our pkarr servers are gone, which takes seconds where they take a moment.
const CODE_RESOLVE_DEADLINE: Duration = Duration::from_secs(20);
/// The longest an answering device spends on one preview connection.
const PREVIEW_SERVE_DEADLINE: Duration = Duration::from_secs(10);
/// Bound on reading one preview frame, either side.
const PREVIEW_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Bound on writing one preview frame, either side.
const PREVIEW_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an answering device waits, after its answer, for the asker to
/// close the connection before it closes it itself.
const PREVIEW_CLOSE_GRACE: Duration = Duration::from_secs(2);
/// The most previews one device answers at once.
const PREVIEW_CONCURRENCY: usize = 4;
/// The most connections one device waits on for their request at once.
const PREVIEW_READS: usize = 64;
/// The most connections one source address has waited on at once: a direct
/// /24 or /64, or every relayed source together ([`SourceAddress`]).
const PREVIEW_READS_PER_SOURCE: usize = PREVIEW_READS / 4;
/// The most previews one asking endpoint holds at once.
const PREVIEW_SLOTS_PER_ENDPOINT: usize = 1;
/// The most previews one direct source address (a /24 or /64) holds at once
/// (hostile audit of land/c2): one, so no two sources hold every slot.
const PREVIEW_SLOTS_PER_SOURCE: usize = 1;
/// The most previews every relayed source together holds at once: their own
/// share, as none of them shows an address ([`SourceAddress`]).
const PREVIEW_SLOTS_RELAYED: usize = PREVIEW_CONCURRENCY / 2;
/// The most previews one device answers one asking endpoint per
/// [`PREVIEW_PEER_WINDOW`].
const PREVIEWS_PER_PEER: u32 = 6;
const PREVIEW_PEER_WINDOW: Duration = Duration::from_secs(60);
/// The most asking endpoints an answering device remembers at once; past
/// it, the window that started longest ago is forgotten.
const PREVIEW_PEERS_TRACKED: usize = 1_024;
/// How long an asking device keeps an answer, or a resolved code.
const PREVIEW_ANSWER_TTL: Duration = Duration::from_secs(30);
/// How long an asking device keeps "nobody answered".
const PREVIEW_UNREACHABLE_TTL: Duration = Duration::from_secs(5);
/// The most answers, and the most codes, an asking device keeps.
const PREVIEW_CACHE_ENTRIES: usize = 64;
/// The application close code of a preview connection.
const PREVIEW_CLOSE_DONE: u32 = 0;

/// What a link or code previews as (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedJoinPreview {
    /// The link the input stands for; `None` for an input that is no link,
    /// or a code that stands for none this device could read.
    pub link: Option<ScopedJoinPreviewLink>,
    pub status: ScopedJoinPreviewStatus,
}

/// The link a preview read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedJoinPreviewLink {
    pub room_id: RoomId,
    pub kind: ScopedJoinLinkKind,
    /// The Space name the link's device signed into the link.
    pub hinted_name: Option<String>,
    /// The link's text: the input itself, or what the code stands for.
    pub link_text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedJoinLinkKind {
    /// A `yapinvite1:` link, which joins at once.
    Invite,
    /// A `yapjoin1:` link, which asks to join under the Space's policy.
    Join,
}

/// A preview's verdict (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedJoinPreviewStatus {
    /// The link can join.
    Open(ScopedJoinPreviewDetails),
    /// The local account belongs to the Space already; the details when
    /// this device holds its state.
    AlreadyMember(Option<ScopedJoinPreviewDetails>),
    Expired,
    Revoked,
    /// The invite link targets another account.
    NotForYou,
    /// No link, no code standing for one, or a Space or invite its device
    /// does not know.
    Invalid,
    /// Nobody answered, or the answering device is busy.
    Unreachable,
    /// The link's device runs a build without join previews: it refused the
    /// preview protocol in the handshake (D7, `PeerLacksProtocol`) and needs
    /// to update.
    NeedsUpdate,
    /// M-06: the link names an address that is not public, or a relay the
    /// user did not choose, so a preview nobody asked for dialed nothing; the
    /// user may ask for one ([`ScopedPreviewDial::UserAsked`]).
    NeedsClick,
}

/// M-06: whether a preview may dial the device its link names on its own
/// (see the module doc's "Privacy").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedPreviewDial {
    /// A card showing a link in a message: dials nothing (hostile audit PR-1).
    Unasked,
    /// A card showing a link this accepted friend sent in a direct message:
    /// dials only that friend's own device, through its direct-message route
    /// (see the module doc's "Privacy").
    FromFriend(AccountId),
    /// The user asked for the preview: dials the link's public addresses and
    /// its relays.
    UserAsked,
}

/// What a link joins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedJoinPreviewDetails {
    pub space_name: String,
    pub member_count: u32,
    pub online_count: Option<u32>,
    /// The invite's issuer or, for a join link, the account of the device
    /// that answered, when its name is known.
    pub inviter_name: Option<String>,
    pub join_policy: RoomScopedJoinPolicy,
    pub invite_expires_at_ms: Option<u64>,
    /// The history a member joining now reads (ADR 0055 slice S35);
    /// `None` when the answering device did not say, or named a policy this
    /// build does not know. A join then shows the history line as before.
    pub history_policy: Option<RoomHistoryEntitlement>,
}

impl From<RoomJoinPreview> for ScopedJoinPreviewDetails {
    fn from(preview: RoomJoinPreview) -> Self {
        Self {
            space_name: preview.space_name.into_inner(),
            member_count: preview.member_count,
            online_count: preview.online_count,
            inviter_name: preview.inviter_name.map(ProfileDisplayName::into_inner),
            join_policy: preview.join_policy,
            invite_expires_at_ms: preview.invite_expires_at_ms,
            history_policy: preview
                .ext
                .history_policy
                .filter(|history| history.is_known()),
        }
    }
}

/// Previews over a running account network (see the module doc): what it
/// reaches with, owned, so a caller holds nothing of the network while a
/// preview waits on a peer. Built by
/// `crate::AccountNetworkSupervisor::scoped_join_previewer`.
pub struct ScopedJoinPreviewer {
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    registry: Option<Arc<dyn ShortCodeRegistry>>,
    cache: Arc<ScopedJoinPreviewCache>,
}

impl ScopedJoinPreviewer {
    /// The app's paste forms (shortCode.ts). Leave signed link text intact.
    pub fn join_input(text: &str) -> String {
        let trimmed = text.trim();
        let input = trimmed
            .split_once('#')
            .and_then(|(prefix, fragment)| {
                let prefix = prefix.to_ascii_lowercase();
                let path = prefix
                    .strip_prefix("https://")
                    .or_else(|| prefix.strip_prefix("http://"))
                    .unwrap_or(&prefix);
                matches!(
                    path,
                    "yapp.contact/" | "yapp.contact/space" | "yapp.contact/space/"
                )
                .then_some(fragment.trim())
            })
            .unwrap_or(trimmed);
        if input.len() > hub_core::friend_code::PERMANENT_CODE_MAX_INPUT_CHARS
            || input.starts_with(SCOPED_INVITE_LINK_PREFIX)
            || input.starts_with(SCOPED_JOIN_LINK_PREFIX)
        {
            return input.to_owned();
        }
        let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
        let upper = compact.to_ascii_uppercase();
        if upper.starts_with(hub_core::friend_code::PERMANENT_CODE_PREFIX) {
            return upper;
        }
        if upper.len() == hub_core::friend_code::PERMANENT_CODE_BODY_CHARS && upper.is_ascii() {
            return format!("{}{upper}", hub_core::friend_code::PERMANENT_CODE_PREFIX);
        }
        compact.replace(
            [
                '\u{2010}', '\u{2011}', '\u{2012}', '\u{2013}', '\u{2014}', '\u{2015}', '\u{2212}',
            ],
            "-",
        )
    }

    /// Whether the host must resolve a code before it can lock the named room.
    pub fn is_space_code(text: &str) -> bool {
        is_space_code(&Self::join_input(text))
    }

    pub(crate) fn new(
        app: Arc<HubApp>,
        dialer: Arc<dyn ScopedDialer>,
        registry: Option<Arc<dyn ShortCodeRegistry>>,
        cache: Arc<ScopedJoinPreviewCache>,
    ) -> Self {
        Self {
            app,
            dialer,
            registry,
            cache,
        }
    }

    /// Previews `input` -- an invite link, a join link or a Space code -- as
    /// of `now_ms`: what it joins, as the link's device answers, or why it
    /// cannot. `dial` says whether the user asked (M-06).
    pub async fn preview(
        &self,
        input: &str,
        now_ms: u64,
        dial: ScopedPreviewDial,
    ) -> ScopedJoinPreview {
        let network = PreviewNetwork {
            dialer: self.dialer.as_ref(),
            registry: self.registry.as_deref(),
            cache: &self.cache,
            dial,
        };
        preview_join(&self.app, Some(network), input, now_ms).await
    }
}

/// What a network preview reaches with: the dialer, the short-code registry
/// when one is available, the asking side's cache, and whether the user
/// asked (M-06).
struct PreviewNetwork<'a> {
    dialer: &'a dyn ScopedDialer,
    registry: Option<&'a dyn ShortCodeRegistry>,
    cache: &'a ScopedJoinPreviewCache,
    dial: ScopedPreviewDial,
}

/// A parsed invite or join link.
// Parsed bounded link carriers stay inline without another allocation during preview.
#[allow(clippy::large_enum_variant)]
enum PreviewedLink {
    Invite(ScopedInviteLink),
    Join(ScopedJoinLink),
}

impl PreviewedLink {
    fn parse(text: &str) -> Option<Self> {
        if text.starts_with(SCOPED_INVITE_LINK_PREFIX) {
            ScopedInviteLink::parse(text).ok().map(Self::Invite)
        } else {
            ScopedJoinLink::parse(text).ok().map(Self::Join)
        }
    }

    fn room_id(&self) -> RoomId {
        match self {
            Self::Invite(link) => link.room_id(),
            Self::Join(link) => link.room_id(),
        }
    }

    fn endpoint_hint(&self) -> &ScopedEndpointHint {
        match self {
            Self::Invite(link) => link.issuer_endpoint_hint(),
            Self::Join(link) => link.issuer_endpoint_hint(),
        }
    }

    fn display_hint(&self) -> Option<&ScopedLinkDisplayHint> {
        match self {
            Self::Invite(link) => link.display_hint(),
            Self::Join(link) => link.display_hint(),
        }
    }

    fn invite_operation_id(&self) -> Option<RoomOperationId> {
        match self {
            Self::Invite(link) => Some(link.invite_operation().unsigned.operation_id),
            Self::Join(_) => None,
        }
    }

    fn describe(&self, link_text: String) -> ScopedJoinPreviewLink {
        ScopedJoinPreviewLink {
            room_id: self.room_id(),
            kind: match self {
                Self::Invite(_) => ScopedJoinLinkKind::Invite,
                Self::Join(_) => ScopedJoinLinkKind::Join,
            },
            hinted_name: self
                .display_hint()
                .map(ScopedLinkDisplayHint::space_name)
                .map(str::to_owned),
            link_text,
        }
    }
}

/// Previews `input` -- an invite link, a join link or a Space code -- as of
/// `now_ms` (see the module doc): what this device tells alone, and with
/// `network` what the link's device answers. Without `network`, anything
/// the local state does not settle is [`ScopedJoinPreviewStatus::Unreachable`].
async fn preview_join(
    app: &Arc<HubApp>,
    network: Option<PreviewNetwork<'_>>,
    input: &str,
    now_ms: u64,
) -> ScopedJoinPreview {
    let input = input.trim();
    let is_link =
        input.starts_with(SCOPED_INVITE_LINK_PREFIX) || input.starts_with(SCOPED_JOIN_LINK_PREFIX);
    let link_text = if is_link {
        input.to_owned()
    } else {
        let resolved = match &network {
            Some(network) => resolve_code(app, network, input, now_ms).await,
            None if is_space_code(input) => Err(ScopedJoinPreviewStatus::Unreachable),
            None => Err(ScopedJoinPreviewStatus::Invalid),
        };
        match resolved {
            Ok(link_text) => link_text,
            Err(status) => return ScopedJoinPreview { link: None, status },
        }
    };
    let Some(link) = PreviewedLink::parse(&link_text) else {
        return ScopedJoinPreview {
            link: None,
            status: ScopedJoinPreviewStatus::Invalid,
        };
    };
    let local = app.scoped_rooms().local_preview(&link, now_ms);
    let status = match (local, network) {
        (Some(status), _) => status,
        (None, Some(network)) => remote_preview(app, &network, &link, &link_text, now_ms).await,
        (None, None) => ScopedJoinPreviewStatus::Unreachable,
    };
    ScopedJoinPreview {
        link: Some(link.describe(link_text)),
        status,
    }
}

/// The link text the Space code `input` stands for, or why there is none.
async fn resolve_code(
    app: &Arc<HubApp>,
    network: &PreviewNetwork<'_>,
    input: &str,
    now_ms: u64,
) -> Result<String, ScopedJoinPreviewStatus> {
    // A code this cache answered already is not parsed, let alone resolved again.
    if let Some(kept) = network.cache.code(input) {
        return kept;
    }
    // Parsing normalizes the spelling. Only requesting a record day
    // derives a root. A bot's pasted code and the join box's grouped
    // spelling should hit the same preview entry.
    let short = ShortCode::parse(input).ok();
    let key = if let Some(code) = &short {
        let key = code.display();
        if key != input
            && let Some(kept) = network.cache.code(&key)
        {
            return kept;
        }
        key
    } else if PermanentCode::is_code_text(input) {
        input.to_owned()
    } else {
        return Err(ScopedJoinPreviewStatus::Invalid);
    };
    let Some(registry) = network.registry else {
        return Err(ScopedJoinPreviewStatus::Unreachable);
    };
    let short_codes = app.short_codes();
    let resolving = async {
        match short {
            Some(code) => {
                short_codes
                    .resolve_current_short(registry, code, now_ms)
                    .await
            }
            None => short_codes.resolve(registry, input, now_ms).await,
        }
    };
    let resolved = match tokio::time::timeout(CODE_RESOLVE_DEADLINE, resolving).await {
        Ok(Ok(ResolvedShortCode::SpaceInvite { link_text }))
        | Ok(Ok(ResolvedShortCode::SpaceJoin { link_text })) => Ok(link_text),
        Ok(Ok(ResolvedShortCode::FriendInvite { .. } | ResolvedShortCode::BotAdd { .. })) => {
            Err(ScopedJoinPreviewStatus::Invalid)
        }
        Ok(Err(error)) => Err(code_error_status(error)),
        Err(_elapsed) => Err(ScopedJoinPreviewStatus::Unreachable),
    };
    network.cache.keep_code(key, resolved.clone());
    resolved
}

/// Whether `input` reads as a code, without requesting any record keys.
fn is_space_code(input: &str) -> bool {
    ShortCode::is_code_text(input) || PermanentCode::is_code_text(input)
}

fn code_error_status(error: ShortCodeUseError) -> ScopedJoinPreviewStatus {
    match error {
        ShortCodeUseError::UnsupportedDiscovery => ScopedJoinPreviewStatus::NeedsUpdate,
        ShortCodeUseError::Malformed
        | ShortCodeUseError::NotFound
        | ShortCodeUseError::Unreadable
        | ShortCodeUseError::Unbound
        | ShortCodeUseError::TicketMalformed
        | ShortCodeUseError::Revoked
        | ShortCodeUseError::TooLarge => ScopedJoinPreviewStatus::Invalid,
        ShortCodeUseError::Expired => ScopedJoinPreviewStatus::Expired,
        ShortCodeUseError::Unreachable
        | ShortCodeUseError::TooManyCodes
        | ShortCodeUseError::Storage
        | ShortCodeUseError::EntropyUnavailable
        | ShortCodeUseError::BindingUnavailable => ScopedJoinPreviewStatus::Unreachable,
    }
}

/// What the device `link` names answers for it, kept for a while. M-06 and
/// hostile audit PR-1: a preview nobody asked for dials nothing
/// ([`ScopedJoinPreviewStatus::NeedsClick`], kept by nobody), and no preview
/// dials an address that is not public.
async fn remote_preview(
    app: &HubApp,
    network: &PreviewNetwork<'_>,
    link: &PreviewedLink,
    link_text: &str,
    now_ms: u64,
) -> ScopedJoinPreviewStatus {
    if let Some(kept) = network.cache.answer(link_text) {
        return kept;
    }
    let request = RoomJoinPreviewRequest {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: link.room_id(),
        invite_operation_id: link.invite_operation_id(),
    };
    let asked = match (link.endpoint_hint().endpoint_addr(), network.dial) {
        (Ok(_), ScopedPreviewDial::Unasked) => return ScopedJoinPreviewStatus::NeedsClick,
        (Ok(_), ScopedPreviewDial::FromFriend(friend)) => {
            let endpoint = link.endpoint_hint().iroh_endpoint_id();
            match friend_device_route(app, friend, endpoint, now_ms) {
                Some(route) => ask_preview(network.dialer, route, &request).await,
                None => return ScopedJoinPreviewStatus::NeedsClick,
            }
        }
        (Ok(remote), ScopedPreviewDial::UserAsked) => {
            match hub_net::without_private_addresses(remote) {
                remote if remote.is_empty() => Err("the link names no public address".to_owned()),
                remote => ask_preview(network.dialer, remote, &request).await,
            }
        }
        (Err(error), _) => Err(error.to_string()),
    };
    let status = match asked {
        Ok(Some(response)) => remote_status(response),
        Ok(None) => ScopedJoinPreviewStatus::NeedsUpdate,
        Err(error) => {
            tracing::debug!(%error, "scoped join preview: the link's device did not answer");
            ScopedJoinPreviewStatus::Unreachable
        }
    };
    network
        .cache
        .keep_answer(link_text.to_owned(), status.clone());
    status
}

/// One preview exchange with `remote` under [`PREVIEW_EXCHANGE_DEADLINE`]:
/// the answer, `None` for a device that needs to update or answered in a
/// newer form, or why nobody answered.
async fn ask_preview(
    dialer: &dyn ScopedDialer,
    remote: IrohEndpointAddr,
    request: &RoomJoinPreviewRequest,
) -> Result<Option<RoomJoinPreviewResponse>, String> {
    let exchange = request_preview(dialer, remote, request);
    match tokio::time::timeout(PREVIEW_EXCHANGE_DEADLINE, exchange).await {
        Ok(Err(PreviewExchangeError::Link(ScopedLinkError::PeerLacksProtocol(refusal)))) => {
            tracing::debug!(%refusal, "scoped join preview: the link's device needs to update");
            Ok(None)
        }
        Ok(Err(PreviewExchangeError::Canonical(CanonicalWireError::Unknown(part)))) => {
            tracing::debug!(?part, "scoped join preview: newer answer");
            Ok(None)
        }
        Ok(result) => result.map(Some).map_err(|error| error.to_string()),
        Err(_elapsed) => Err("timed out".to_owned()),
    }
}

/// The route direct messages take to the device `endpoint`, when it is one of
/// the current devices of `friend`, an accepted and unblocked contact of the
/// local account; `None` otherwise (see the module doc's "Privacy").
fn friend_device_route(
    app: &HubApp,
    friend: AccountId,
    endpoint: IrohEndpointId,
    now_ms: u64,
) -> Option<IrohEndpointAddr> {
    let local = app.store().local_identity().ok()??.account_id();
    let accepted = app
        .current_view(local)
        .ok()?
        .accepted_contacts()
        .any(|contact| contact == friend);
    if !accepted || !matches!(app.account_block(local, friend), Ok(None)) {
        return None;
    }
    crate::delivery_retry::recipient_devices::refresh_candidates(app, local, friend, now_ms)
        .ok()?
        .into_iter()
        .map(|candidate| candidate.destination)
        .find(|route| route.id.as_bytes() == endpoint.as_bytes())
}

/// The verdict an answer carries. An accepted invite reaches this side only
/// for an invite link targeting the local account (`local_preview` settles
/// every other), which joined through it on another device.
fn remote_status(response: RoomJoinPreviewResponse) -> ScopedJoinPreviewStatus {
    match (response.status, response.preview) {
        (RoomJoinPreviewStatus::OPEN, Some(preview)) => {
            ScopedJoinPreviewStatus::Open(preview.into())
        }
        (RoomJoinPreviewStatus::EXPIRED, _) => ScopedJoinPreviewStatus::Expired,
        (RoomJoinPreviewStatus::REVOKED, _) => ScopedJoinPreviewStatus::Revoked,
        (RoomJoinPreviewStatus::ACCEPTED, _) => ScopedJoinPreviewStatus::AlreadyMember(None),
        (RoomJoinPreviewStatus::BUSY, _) => ScopedJoinPreviewStatus::Unreachable,
        _ => ScopedJoinPreviewStatus::Invalid,
    }
}

/// One preview exchange with the device at `remote` (see the module doc).
async fn request_preview(
    dialer: &dyn ScopedDialer,
    remote: IrohEndpointAddr,
    request: &RoomJoinPreviewRequest,
) -> Result<RoomJoinPreviewResponse, PreviewExchangeError> {
    let link = dialer.dial(remote, ROOM_JOIN_PREVIEW_ALPN).await?;
    let result = exchange_preview(link.as_ref(), request).await;
    link.close(PREVIEW_CLOSE_DONE, b"");
    result
}

async fn exchange_preview(
    link: &dyn ScopedLink,
    request: &RoomJoinPreviewRequest,
) -> Result<RoomJoinPreviewResponse, PreviewExchangeError> {
    let (mut send, mut recv) = link.open_bi().await?;
    write_body(&mut send, request).await?;
    read_body(&mut recv).await
}

impl ScopedRoomUseCases {
    /// Previews `input` with this device's own state alone (see the module
    /// doc): for a caller whose network is not running, which still tells a
    /// joined, expired, foreign or malformed link, and shows the name the
    /// link carries.
    pub async fn preview_join_offline(&self, input: &str, now_ms: u64) -> ScopedJoinPreview {
        preview_join(&self.app, None, input, now_ms).await
    }

    /// The display hint a link to `room_id` carries (test round 1, T8): the
    /// Space's current name, signed with `endpoint_secret`, the key of the
    /// endpoint the link names. `None` when this device holds no name for
    /// the Space.
    #[must_use]
    pub fn link_display_hint(
        &self,
        room_id: RoomId,
        endpoint_secret: &iroh::SecretKey,
    ) -> Option<ScopedLinkDisplayHint> {
        let state = governance::state(&self.app, room_id).ok()?;
        let name = state.name()?.clone();
        ScopedLinkDisplayHint::sign(endpoint_secret, room_id, name)
    }

    /// What the local state alone says of `link` as of `now_ms`, `None` when
    /// it settles nothing (see the module doc).
    fn local_preview(&self, link: &PreviewedLink, now_ms: u64) -> Option<ScopedJoinPreviewStatus> {
        let local_account_id = self.local_account_id().ok()?;
        let room_id = link.room_id();
        let state = governance::state(&self.app, room_id).ok();
        let member = state
            .as_deref()
            .is_some_and(|state| state.is_member(local_account_id));
        let listed = || {
            self.space_directory()
                .is_ok_and(|directory| space_directory::directory_lists(&directory, room_id))
        };
        if member || listed() {
            let details = match state.as_deref() {
                Some(state) if member => self.member_preview(link, state, local_account_id),
                _ => None,
            };
            return Some(ScopedJoinPreviewStatus::AlreadyMember(details));
        }
        let PreviewedLink::Invite(invite_link) = link else {
            return None;
        };
        let Some((target_account_id, expires_at_ms)) = invite_action(invite_link) else {
            return Some(ScopedJoinPreviewStatus::Invalid);
        };
        if target_account_id != local_account_id {
            return Some(ScopedJoinPreviewStatus::NotForYou);
        }
        if now_ms >= expires_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS) {
            return Some(ScopedJoinPreviewStatus::Expired);
        }
        None
    }

    /// The details of `link`'s Space, from `state`, which the local account
    /// `local_account_id` is a member of, naming an invite link's issuer as
    /// the inviter; a join link names none, since which member's device it
    /// dials is not known here.
    fn member_preview(
        &self,
        link: &PreviewedLink,
        state: &GovernanceState,
        local_account_id: AccountId,
    ) -> Option<ScopedJoinPreviewDetails> {
        let (inviter, invite_expires_at_ms) = match link {
            PreviewedLink::Invite(link) => {
                let issuer = link.invite_operation().unsigned.id_body.author_account_id;
                (
                    Some(issuer),
                    invite_action(link).map(|(_, expires_at_ms)| expires_at_ms),
                )
            }
            PreviewedLink::Join(_) => (None, None),
        };
        let room_id = link.room_id();
        self.preview_details(
            state,
            room_id,
            local_account_id,
            inviter,
            invite_expires_at_ms,
        )
        .map(ScopedJoinPreviewDetails::from)
    }

    /// The details a preview of `room_id` shows, from `state`, which the
    /// local account `local_account_id` is a member of: `inviter` names the
    /// account whose display name it carries, if any. `None` when the state
    /// holds no name or no member.
    fn preview_details(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        local_account_id: AccountId,
        inviter: Option<AccountId>,
        invite_expires_at_ms: Option<u64>,
    ) -> Option<RoomJoinPreview> {
        // An unnamed group answers with its empty name; the reader shows a fallback.
        let space_name = state.name()?.clone();
        let member_count = u32::try_from(state.member_count()).unwrap_or(u32::MAX);
        if member_count == 0 {
            return None;
        }
        let online_count = self
            .space_online_count(room_id)
            .ok()
            .flatten()
            .map(|online| online.min(member_count));
        let inviter_name = inviter.and_then(|inviter| {
            let name = ProfileDisplayName::new(member_profiles::member_display_name(
                &self.app,
                room_id,
                state,
                local_account_id,
                inviter,
            )?)
            .ok()?;
            (!name.is_empty()).then_some(name)
        });
        Some(RoomJoinPreview {
            space_name,
            member_count,
            online_count,
            inviter_name,
            join_policy: state.join_policy(),
            invite_expires_at_ms,
            ext: RoomJoinPreviewExt {
                // The policy this device enforces for the next join (S35).
                history_policy: Some(state.history_policy()),
                ..Default::default()
            },
        })
    }
}

/// The target and expiry of the invite `link` carries, `None` when its
/// operation is no targeted invite.
fn invite_action(link: &ScopedInviteLink) -> Option<(AccountId, u64)> {
    match decode_room_scoped_control_action(link.invite_operation()) {
        Ok(DecodedRoomScopedControlAction::TargetInviteCreated(action)) => {
            Some((action.target_account_id, action.expires_at_ms))
        }
        _ => None,
    }
}

/// This device's answer to `request` as of `now_ms` (see the module doc).
fn answer_preview(
    app: &Arc<HubApp>,
    request: &RoomJoinPreviewRequest,
    now_ms: u64,
) -> RoomJoinPreviewResponse {
    let closed = RoomJoinPreviewResponse::closed;
    let use_cases = app.scoped_rooms();
    let Ok(local_account_id) = use_cases.local_account_id() else {
        return closed(RoomJoinPreviewStatus::UNKNOWN);
    };
    let room_id = request.room_id;
    let directory = use_cases.space_directory().ok();
    let Ok(state) = governance::state(app, room_id) else {
        return closed(RoomJoinPreviewStatus::UNKNOWN);
    };
    let hidden = directory.as_deref().is_some_and(|directory| {
        super::space_directory::space_hidden(directory, &state, local_account_id)
    });
    if hidden || state.genesis_operation_id().is_none() {
        return closed(RoomJoinPreviewStatus::UNKNOWN);
    }
    if !state.is_member(local_account_id) || state.is_archived() {
        return closed(RoomJoinPreviewStatus::REVOKED);
    }
    let (inviter, invite_expires_at_ms) = match request.invite_operation_id {
        Some(invite_id) => {
            let Some(invite) = state.invite(invite_id) else {
                return closed(RoomJoinPreviewStatus::UNKNOWN);
            };
            if invite.accepted_by.is_some() {
                return closed(RoomJoinPreviewStatus::ACCEPTED);
            }
            if invite.cancelled {
                return closed(RoomJoinPreviewStatus::REVOKED);
            }
            if now_ms >= invite.expires_at_ms {
                return closed(RoomJoinPreviewStatus::EXPIRED);
            }
            let open = state
                .open_invites_to(invite.target_account_id, now_ms)
                .any(|(open_id, _)| open_id == invite_id);
            if !open {
                return closed(RoomJoinPreviewStatus::REVOKED);
            }
            (Some(invite.issuer_account_id), Some(invite.expires_at_ms))
        }
        None => match state.join_policy() {
            RoomScopedJoinPolicy::APPROVAL | RoomScopedJoinPolicy::OPEN => {
                (Some(local_account_id), None)
            }
            _ => return closed(RoomJoinPreviewStatus::REVOKED),
        },
    };
    use_cases
        .preview_details(
            &state,
            room_id,
            local_account_id,
            inviter,
            invite_expires_at_ms,
        )
        .map_or_else(
            || closed(RoomJoinPreviewStatus::UNKNOWN),
            RoomJoinPreviewResponse::open,
        )
}

/// Answers the previews the account's protocol server accepts on
/// `inbound`, for as long as its router lives (see the module doc).
pub(crate) fn attach_join_preview_server(
    app: &Arc<HubApp>,
    inbound: tokio::sync::mpsc::Receiver<Arc<dyn ScopedLink>>,
) {
    let listener = crate::account_network_runtime::ChannelScopedListener::new(inbound);
    tokio::spawn(serve_join_previews(Arc::downgrade(app), Arc::new(listener)));
}

/// Answers every preview `listener` accepts until it closes or `app` is
/// gone, under the bounds of the module doc's "Cost".
pub(super) async fn serve_join_previews(app: Weak<HubApp>, listener: Arc<dyn ScopedListener>) {
    let admission = Arc::new(PreviewAdmission::default());
    while let Ok(link) = listener.accept().await {
        if app.strong_count() == 0 {
            link.close(PREVIEW_CLOSE_DONE, b"");
            return;
        }
        let reading = admission.start_read(
            link.remote().endpoint_id(),
            SourceAddress::of(link.source_ip()).wide(),
            &link,
        );
        let id = reading.id;
        let task = tokio::spawn({
            let app = app.clone();
            let admission = Arc::clone(&admission);
            async move {
                let serving = serve_preview(&app, &admission, link.as_ref(), reading);
                if let Ok(Err(error)) = tokio::time::timeout(PREVIEW_SERVE_DEADLINE, serving).await
                {
                    tracing::debug!(?error, "scoped join preview: answering a preview failed");
                }
                link.close(PREVIEW_CLOSE_DONE, b"");
            }
        });
        admission.track_read(id, task.abort_handle());
    }
}

/// Answers the one preview request `link` carries: reads it under
/// [`PREVIEW_READ_TIMEOUT`], holding `reading` only that long, before taking a
/// slot, then answers `BUSY` unless the request is admitted.
async fn serve_preview(
    app: &Weak<HubApp>,
    admission: &Arc<PreviewAdmission>,
    link: &dyn ScopedLink,
    reading: PreviewRead,
) -> Result<(), PreviewExchangeError> {
    let read = tokio::time::timeout(PREVIEW_READ_TIMEOUT, read_preview_request(link)).await;
    drop(reading);
    let (mut send, _recv, request) = read.map_err(|_| PreviewExchangeError::ReadTimedOut)??;
    let slot = admission.try_admit(
        link.remote().endpoint_id(),
        SourceAddress::of(link.source_ip()).wide(),
        Instant::now(),
    );
    let response = match (slot.as_ref(), app.upgrade(), current_time_ms()) {
        (Some(_), Some(app), Some(now_ms)) => answer_preview(&app, &request, now_ms),
        _ => RoomJoinPreviewResponse::closed(RoomJoinPreviewStatus::BUSY),
    };
    write_body(&mut send, &response).await?;
    send.shutdown().await?;
    drop(slot);
    let _ = tokio::time::timeout(PREVIEW_CLOSE_GRACE, link.closed()).await;
    Ok(())
}

/// The request `link` carries and the stream to answer it on.
async fn read_preview_request(
    link: &dyn ScopedLink,
) -> Result<(ScopedSendStream, ScopedRecvStream, RoomJoinPreviewRequest), PreviewExchangeError> {
    let (send, mut recv) = link.accept_bi().await?;
    let request = read_body::<RoomJoinPreviewRequest>(&mut recv).await?;
    Ok((send, recv, request))
}

/// What one answering device admits at once and per window (see the module
/// doc's "Cost"): the connections it waits on for their request, live slots
/// by asking endpoint and source address, and each endpoint's answered count.
#[derive(Default)]
struct PreviewAdmission {
    book: Mutex<PreviewAdmissionBook>,
}

#[derive(Default)]
struct PreviewAdmissionBook {
    /// The connections waited on for their request, oldest first, at most
    /// [`PREVIEW_READS`].
    reading: Vec<WaitingRead>,
    next_read: u64,
    limiter: PreviewLimiter,
    total: usize,
    by_endpoint: BTreeMap<IrohEndpointId, usize>,
    by_source: BTreeMap<SourceAddress, usize>,
}

impl PreviewAdmission {
    /// Leave to wait on `link`, of the asking endpoint `peer` from `source`,
    /// for its request: never refused, it first ends the silent connection
    /// [`read_to_end`] picks (see the module doc's "Cost").
    fn start_read(
        self: &Arc<Self>,
        peer: IrohEndpointId,
        source: SourceAddress,
        link: &Arc<dyn ScopedLink>,
    ) -> PreviewRead {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let waiting: Vec<(IrohEndpointId, SourceAddress)> = book
            .reading
            .iter()
            .map(|read| (read.peer, read.source))
            .collect();
        let ended = read_to_end(&waiting, peer, source).map(|index| book.reading.remove(index));
        let id = book.next_read;
        book.next_read = book.next_read.wrapping_add(1);
        book.reading.push(WaitingRead {
            id,
            peer,
            source,
            link: Arc::clone(link),
            task: None,
        });
        drop(book);
        // Ended outside the lock: the ended task's own read leave takes it when it stops.
        if let Some(ended) = ended {
            if let Some(task) = ended.task {
                task.abort();
            }
            ended.link.close(PREVIEW_CLOSE_DONE, b"");
        }
        PreviewRead {
            admission: Arc::clone(self),
            id,
        }
    }

    /// Notes the task waiting on the read `id`, so ending it stops the task.
    fn track_read(&self, id: u64, task: tokio::task::AbortHandle) {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(read) = book.reading.iter_mut().find(|read| read.id == id) {
            read.task = Some(task);
        }
    }

    /// One live slot for the asking endpoint `peer` from `source` at `now`,
    /// or `None` while its window, endpoint or source share is spent. A
    /// request refused for want of a slot spends none of its window.
    fn try_admit(
        self: &Arc<Self>,
        peer: IrohEndpointId,
        source: SourceAddress,
        now: Instant,
    ) -> Option<PreviewSlot> {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let endpoint_slots = book.by_endpoint.get(&peer).copied().unwrap_or_default();
        let source_slots = book.by_source.get(&source).copied().unwrap_or_default();
        let source_share = if source == SourceAddress::Relayed {
            PREVIEW_SLOTS_RELAYED
        } else {
            PREVIEW_SLOTS_PER_SOURCE
        };
        if book.total >= PREVIEW_CONCURRENCY
            || endpoint_slots >= PREVIEW_SLOTS_PER_ENDPOINT
            || source_slots >= source_share
            || !book.limiter.allow(peer, now)
        {
            return None;
        }
        book.total += 1;
        *book.by_endpoint.entry(peer).or_default() += 1;
        *book.by_source.entry(source).or_default() += 1;
        Some(PreviewSlot {
            admission: Arc::clone(self),
            peer,
            source,
        })
    }
}

/// The connection whose waiting read a new one of `peer` from `source` ends,
/// given those waiting (`(endpoint, source)`, oldest first): the endpoint's
/// own; else, with its source's share spent, that source's oldest; else, with
/// every place taken, the oldest of the source holding the most. `None` while
/// there is room.
fn read_to_end(
    waiting: &[(IrohEndpointId, SourceAddress)],
    peer: IrohEndpointId,
    source: SourceAddress,
) -> Option<usize> {
    if let Some(index) = waiting.iter().position(|read| read.0 == peer) {
        return Some(index);
    }
    let held = |source: SourceAddress| waiting.iter().filter(|read| read.1 == source).count();
    if held(source) >= PREVIEW_READS_PER_SOURCE {
        return waiting.iter().position(|read| read.1 == source);
    }
    if waiting.len() < PREVIEW_READS {
        return None;
    }
    // Review: among sources holding equally many, the one waiting longest gives way, never
    // the newest read (a spray of fresh sources would otherwise end each honest read at once).
    let (index, _) = waiting
        .iter()
        .enumerate()
        .max_by_key(|(index, read)| (held(read.1), std::cmp::Reverse(*index)))?;
    Some(index)
}

/// One connection waited on for its request.
struct WaitingRead {
    id: u64,
    peer: IrohEndpointId,
    source: SourceAddress,
    link: Arc<dyn ScopedLink>,
    task: Option<tokio::task::AbortHandle>,
}

/// Leave to wait on one connection for its request, released when dropped.
struct PreviewRead {
    admission: Arc<PreviewAdmission>,
    id: u64,
}

impl Drop for PreviewRead {
    fn drop(&mut self) {
        self.admission
            .book
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reading
            .retain(|read| read.id != self.id);
    }
}

/// One live preview slot, released when dropped.
struct PreviewSlot {
    admission: Arc<PreviewAdmission>,
    peer: IrohEndpointId,
    source: SourceAddress,
}

impl Drop for PreviewSlot {
    fn drop(&mut self) {
        let mut book = self
            .admission
            .book
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        book.total = book.total.saturating_sub(1);
        release(&mut book.by_endpoint, self.peer);
        release(&mut book.by_source, self.source);
    }
}

/// Drops one count of `key`, forgetting the key when none is left.
fn release<K: Ord>(counts: &mut BTreeMap<K, usize>, key: K) {
    if let Some(count) = counts.get_mut(&key) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            counts.remove(&key);
        }
    }
}

/// How many previews each asking endpoint was answered in its current
/// window (see the module doc's "Cost").
#[derive(Default)]
struct PreviewLimiter {
    windows: BTreeMap<IrohEndpointId, (Instant, u32)>,
}

impl PreviewLimiter {
    /// Counts one preview of `peer` at `now`; whether it may be answered.
    fn allow(&mut self, peer: IrohEndpointId, now: Instant) -> bool {
        let ended =
            |started: &Instant| now.saturating_duration_since(*started) >= PREVIEW_PEER_WINDOW;
        if !self.windows.contains_key(&peer) {
            self.windows.retain(|_, (started, _)| !ended(started));
            if self.windows.len() >= PREVIEW_PEERS_TRACKED
                && let Some(oldest) = self
                    .windows
                    .iter()
                    .min_by_key(|(_, (started, _))| *started)
                    .map(|(endpoint, _)| *endpoint)
            {
                self.windows.remove(&oldest);
            }
        }
        let window = self.windows.entry(peer).or_insert((now, 0));
        if ended(&window.0) {
            *window = (now, 0);
        }
        if window.1 >= PREVIEWS_PER_PEER {
            return false;
        }
        window.1 += 1;
        true
    }
}

/// The asking side's kept answers and resolved codes (see the module doc's
/// "Cost"): one per runtime, each entry kept until it expires, the one
/// expiring soonest dropped to make room.
#[derive(Default)]
pub(crate) struct ScopedJoinPreviewCache {
    book: Mutex<PreviewCacheBook>,
}

#[derive(Default)]
struct PreviewCacheBook {
    codes: BTreeMap<String, (Instant, Result<String, ScopedJoinPreviewStatus>)>,
    answers: BTreeMap<String, (Instant, ScopedJoinPreviewStatus)>,
}

impl ScopedJoinPreviewCache {
    fn book(&self) -> std::sync::MutexGuard<'_, PreviewCacheBook> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn code(&self, code: &str) -> Option<Result<String, ScopedJoinPreviewStatus>> {
        kept(&self.book().codes, code)
    }

    fn keep_code(&self, code: String, resolved: Result<String, ScopedJoinPreviewStatus>) {
        let ttl = match &resolved {
            Err(ScopedJoinPreviewStatus::Unreachable) => PREVIEW_UNREACHABLE_TTL,
            _ => PREVIEW_ANSWER_TTL,
        };
        keep(&mut self.book().codes, code, resolved, ttl);
    }

    fn answer(&self, link_text: &str) -> Option<ScopedJoinPreviewStatus> {
        kept(&self.book().answers, link_text)
    }

    fn keep_answer(&self, link_text: String, status: ScopedJoinPreviewStatus) {
        let ttl = match status {
            ScopedJoinPreviewStatus::Unreachable => PREVIEW_UNREACHABLE_TTL,
            _ => PREVIEW_ANSWER_TTL,
        };
        keep(&mut self.book().answers, link_text, status, ttl);
    }
}

/// `key`'s entry of `entries` while it has not expired.
fn kept<T: Clone>(entries: &BTreeMap<String, (Instant, T)>, key: &str) -> Option<T> {
    let (expires, value) = entries.get(key)?;
    (Instant::now() < *expires).then(|| value.clone())
}

/// Keeps `value` under `key` for `ttl`, dropping expired entries first and,
/// at [`PREVIEW_CACHE_ENTRIES`], the one expiring soonest.
fn keep<T>(entries: &mut BTreeMap<String, (Instant, T)>, key: String, value: T, ttl: Duration) {
    let now = Instant::now();
    entries.retain(|_, (expires, _)| now < *expires);
    if entries.len() >= PREVIEW_CACHE_ENTRIES && !entries.contains_key(&key) {
        let soonest = entries
            .iter()
            .min_by_key(|(_, (expires, _))| *expires)
            .map(|(key, _)| key.clone());
        if let Some(soonest) = soonest {
            entries.remove(&soonest);
        }
    }
    entries.insert(key, (now + ttl, value));
}

async fn write_body<T: WireBody>(
    send: &mut ScopedSendStream,
    value: &T,
) -> Result<(), PreviewExchangeError> {
    let body = encode_canonical_body(value)?;
    hub_net::write_frame_generic(send, T::MESSAGE_TYPE, &body, PREVIEW_WRITE_TIMEOUT).await?;
    Ok(())
}

async fn read_body<T: WireBody>(recv: &mut ScopedRecvStream) -> Result<T, PreviewExchangeError> {
    let frame =
        hub_net::read_frame_generic(recv, &[MessageType::RoomScoped], PREVIEW_READ_TIMEOUT).await?;
    Ok(decode_canonical_body(frame.body())?)
}

/// Why one preview exchange failed; either side only logs it.
#[derive(Debug, thiserror::Error)]
enum PreviewExchangeError {
    #[error(transparent)]
    Link(#[from] ScopedLinkError),
    #[error(transparent)]
    Frame(#[from] GenericFrameIoError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("timed out reading the preview request")]
    ReadTimedOut,
}

#[cfg(test)]
#[path = "join_preview_tests.rs"]
mod tests;
