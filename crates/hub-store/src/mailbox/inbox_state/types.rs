//! Closed receive preparation keeps authenticated identities away from outer claims.

use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, DeliveryId},
    mailbox::{
        copy::CopyHeader,
        ids::{GrantId, StoreId},
        inspect::InspectedInner,
        storage_types::client_receive::{ClientAckRow, ClientHeldIdentity},
    },
};
use hub_crypto::{VerifiedPacket, VerifiedReceipt};
use zeroize::Zeroizing;

/// One owner-derived copy-identity key; construction never parses peer input.
/// No Debug implementation exposes the contact capability key.
pub struct CopyIdentityKey {
    pub(super) store: StoreId,
    pub(super) grant: GrantId,
    pub(super) key: Zeroizing<[u8; 32]>,
}
impl CopyIdentityKey {
    /// Named source bound to this locally owned copy capability.
    pub const fn store(&self) -> StoreId {
        self.store
    }
    /// Grant binding of this locally owned copy capability.
    pub const fn grant(&self) -> GrantId {
        self.grant
    }
    pub(crate) fn key(&self) -> &[u8; 32] {
        &self.key
    }
    /// Derives the exact copy identity without exposing its private PRF key.
    pub fn derived_copy_id(
        &self,
        logical: DeliveryId,
        revision: u32,
        kind: hub_core::mailbox::copy::InnerKind,
    ) -> Result<hub_core::mailbox::ids::CopyId, hub_crypto::CryptoError> {
        hub_crypto::mailbox::copy_id(
            &self.key,
            self.store,
            logical.as_bytes(),
            revision,
            kind.code(),
        )
    }
    /// Captures a key from authenticated current/retained local mailbox state.
    pub fn new(store: StoreId, grant: GrantId, key: Zeroizing<[u8; 32]>) -> Self {
        Self { store, grant, key }
    }
}

/// Application effect selected only after ordinary content type/schema validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveContent {
    /// Reuse the existing DM, edit, delete and reaction archive reducer.
    DirectMessage,
    /// Existing profile, rendezvous, stream/audio or opaque friend-packet category.
    OtherKnown,
    /// Decision already committed by the existing relationship verifier and private inbox.
    RelationshipDecision,
    /// Park a decrypted packet of an unknown content type/schema under house rules.
    UnknownContent,
}

/// Bounded caller context for a decrypted outer wrapper; it conveys no author permission.
pub struct ReceiveInput<'a> {
    /// Local account whose slot performed Get.
    pub account: AccountId,
    /// Contact selected from the owner's grant binding, never an outer claimed sender.
    pub peer: AccountId,
    /// Store that supplied the body.
    pub store: StoreId,
    /// Exact authenticated outer header.
    pub header: &'a CopyHeader,
    /// Canonical inner opened with the selected current/retained outer key.
    pub inner: &'a InspectedInner,
    /// At most two owner-derived keys for matching copies at named stores.
    pub copy_keys: &'a [CopyIdentityKey],
    /// Corrected receive time.
    pub now_ms: u64,
    /// Chosen coalescing jitter, between 5,000 and 30,000 ms.
    pub receipt_delay_ms: u64,
    /// Shared application content classification.
    pub content: ReceiveContent,
}

pub(super) enum Effect {
    Message(Box<crate::message_archive::PreparedDirectMessage>),
    Other(Box<crate::inbox::content::PreparedFriendContent>),
    Park(crate::ParkedUnknown),
    NotAddressed,
    Rejected,
    RelationshipDecision,
}

/// Opaque validation and preparation result consumed by one durable commit.
/// Construction validates portable authority and captures an authority-cache CAS;
/// it never fetches a sender manifest or creates outward receipt work itself.
pub struct PreparedReceive {
    pub(super) replay: Option<super::super::parked::ParkedReplayWitness>,
    pub(super) local: super::local::LocalReceiveWitness,
    pub(super) account: AccountId,
    pub(super) peer: AccountId,
    pub(super) authority: Option<[u8; 32]>,
    pub(super) packet: Option<VerifiedPacket>,
    pub(super) receipt: Option<VerifiedReceipt>,
    pub(super) receipt_seq: Option<u64>,
    pub(super) held: ClientHeldIdentity,
    pub(super) acks: Vec<ClientAckRow>,
    pub(super) effect: Effect,
    pub(super) receipt_not_before_ms: u64,
    pub(super) effect_now_ms: u64,
    pub(super) dm_authored_at_ms: Option<u64>,
}
impl PreparedReceive {
    /// Whether this prepared item uses the existing semantic message/history reducer.
    pub fn has_history_effect(&self) -> bool {
        matches!(self.effect, Effect::Message(_))
    }
    /// Whether the local effect is understood, excluding opaque parking and missing slots.
    pub fn has_known_effect(&self) -> bool {
        matches!(
            self.effect,
            Effect::Message(_) | Effect::Other(_) | Effect::RelationshipDecision
        )
    }
    /// A validated profile carrier for the existing best-effort postcommit cache.
    /// Its profile signature/current-route validation remains that cache's responsibility.
    pub fn profile_card(&self) -> Option<&hub_core::profile_card::ProfileCard> {
        match &self.effect {
            Effect::Other(effect) => effect.profile(),
            _ => None,
        }
    }
    /// The mini app instance this receive updates, if it carries a friend's app update.
    pub fn app_update_instance(&self) -> Option<hub_core::webxdc::WebxdcInstanceId> {
        match &self.effect {
            Effect::Other(effect) => effect.app_update(),
            _ => None,
        }
    }
    /// The key and value bytes the held identity charges when this commit persists it,
    /// including the peer-share flag the commit adds (MB-2).
    pub fn held_charge_bytes(&self) -> super::super::MailboxResult<(usize, usize)> {
        let key = super::held_key(
            self.account,
            &super::identity(
                self.account,
                self.peer,
                self.held.logical_id,
                self.held.revision,
                self.held.kind,
            ),
        );
        let mut held = self.held.clone();
        held.ext.peer_share = Some(true);
        Ok((key.len(), encode_canonical_body(&held)?.len()))
    }
}

/// Durable outcome with no private house receipt exposed to the network adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiveCommit {
    /// Logical carrier whose signatures/addressing were checked.
    pub logical_id: DeliveryId,
    /// Whether this commit added a semantic history effect for the first time.
    pub new_delivery: bool,
    /// Whether optional outward receipt work was newly queued.
    pub receipt_queued: bool,
    /// Missing signed recipient slot requires independent sibling catch-up.
    pub catchup_pending: bool,
    /// Authenticated logical content was rejected without creating holder or receipt evidence.
    pub rejected: bool,
}
