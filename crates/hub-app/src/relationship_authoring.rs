//! Signed request nodes and ordinary decision authoring share the friend action owner.
//! Local consent, exact outbox intent and reply capabilities commit through repository gates.
use std::{
    borrow::Borrow,
    collections::{BTreeMap, BTreeSet},
};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FriendDecisionBody, FriendDecisionPayload, FriendDisplayName,
        FriendRequestBody,
    },
    hub_card::HubCard,
    ids::{AccountId, FriendRequestId, RelationshipEventId},
    manifest::DeviceManifest,
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipLaneEvents,
        RelationshipLaneProof, RelationshipRequestWithdrawn, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::RelationshipDocumentRecord,
    wire::{
        ContactState, ContentType, FriendDecisionKind, PacketKind, PayloadClass,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, PacketMetadata, encrypt_packet_for_devices,
    seal_outbox_payload, verify_hub_card,
};
use hub_store::{OutboxDelivery, OutboxStoreError, SenderSelector};
use hub_viewbase::{RelationshipLaneInput, RelationshipLaneSelector, reduce_relationship_lane};

use crate::{
    HubApp, LocalManifestAuthority, RebuildAccountViewError,
    friend_ingress::{ValidatedManifestAuthority, validate_local_manifest_authority},
};

/// Existing application owner for explicit local request and decision actions.
pub struct FriendRequestAuthoring<'app> {
    app: &'app HubApp,
}

mod request;

impl<'app> FriendRequestAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }
}

mod accept;
mod end;
mod enqueue;
mod helpers;
mod types;
use helpers::*;
pub(crate) use helpers::{
    outlived_friendships_in_view, pair_holds_removal, relationship_heads_by_peer,
    standing_friendships, standing_friendships_for_peers, standing_friendships_in_view,
};
pub use types::*;

/// One friend decision [`FriendRequestAuthoring::enqueue_decision`] authors:
/// its event's kind and canonical body, the one event it names, and the
/// decision packet's request and kind.
struct DecisionDraft<'a> {
    peer_account: AccountId,
    request_id: FriendRequestId,
    decision_kind: FriendDecisionKind,
    event_kind: RelationshipEventKind,
    event_body: Vec<u8>,
    causal_parent: RelationshipEventId,
    /// Test round #32: a re-sync acceptance's copy of the requester's own older events.
    history: Option<hub_core::relationship::RelationshipLaneEvents>,
    /// Hostile audit of land/c2 (B2.4): whether this is a re-sync acceptance of an already
    /// accepted friend, with or without `history`: an automatic delivery that replaces the one
    /// pending to that friend.
    resync: bool,
    acceptance: Option<&'a hub_store::mailbox::tickets::PreparedRequestAcceptance>,
}
