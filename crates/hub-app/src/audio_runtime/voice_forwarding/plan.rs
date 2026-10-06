//! What the link manager tells a voice session about a large call
//! (P-VOICE-FORWARDERS): who this device is, what each link is for now, and
//! whose voice may arrive and from whom. A call in mesh mode has no plan;
//! every link then carries only its peer's own frames.

use std::{collections::BTreeMap, sync::Arc};

use hub_audio::VoiceLinkId;
use hub_core::{
    ids::{RoomChannelId, RoomId},
    voice_state::VoiceJoinId,
    wire::Ed25519PublicKey,
};
use hub_crypto::DeviceKeyBundle;
use tokio::sync::mpsc;

use crate::audio_runtime::voice_engine::VoiceSpeaker;

/// This device as the speaker of its own signed frames.
#[derive(Clone)]
pub(crate) struct LocalSpeech {
    pub(crate) device: Arc<DeviceKeyBundle>,
    pub(crate) speaker: VoiceSpeaker,
    pub(crate) room_id: RoomId,
    pub(crate) channel_id: RoomChannelId,
    pub(crate) join_id: VoiceJoinId,
}

/// What one link of a large call is for. A link the plan does not name is a
/// mesh link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkRole {
    /// Its peer forwards: this device sends it its own signed frames, and
    /// from `home` takes everyone else's.
    Forwarder { home: bool },
    /// This device forwards, and its peer, `speaker`, takes its audio from
    /// here; a deafened one gets only keepalives.
    Listener {
        speaker: VoiceSpeaker,
        deafened: bool,
    },
    /// This device forwards and its peer is another forwarder's listener:
    /// its speech arrives here, nothing goes back.
    Passive,
    /// Neither side forwards: the link stands for a screen share only
    /// (P-VOICE-FORWARDERS section 3.12), and no voice goes on it.
    ShareOnly,
}

/// One participant whose voice may arrive in a bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Directed {
    pub(crate) speaker: VoiceSpeaker,
    /// Its device's key in its account's current manifest.
    pub(crate) signing_key: Ed25519PublicKey,
    /// It holds Speak standing: a forwarder forwards it.
    pub(crate) speaks: bool,
    /// It speaks and the local account has not blocked it: it plays here.
    pub(crate) heard: bool,
}

/// What the voice session, or the person, tells the link manager about a
/// large call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForwardEvent {
    /// Nothing came from the home forwarder for [`HOME_STALL_MS`].
    ///
    /// [`HOME_STALL_MS`]: super::forwarder::HOME_STALL_MS
    HomeStalled { link: VoiceLinkId },
    /// A listener stayed congested at one speaker: it should move.
    ListenerStruggling { link: VoiceLinkId },
    /// The person asked for another route: the home forwarder is passed
    /// over for now, as one that withholds voices would be.
    AnotherRoute,
}

/// One large call's plan (see the module doc).
pub(crate) struct ForwardingPlan {
    pub(crate) local: LocalSpeech,
    /// This device claims to forward.
    pub(crate) forwarding: bool,
    pub(crate) roles: BTreeMap<VoiceLinkId, LinkRole>,
    /// The call's participants by their live joins, this device's excepted.
    pub(crate) directory: BTreeMap<VoiceJoinId, Directed>,
    pub(crate) events: mpsc::UnboundedSender<ForwardEvent>,
}
