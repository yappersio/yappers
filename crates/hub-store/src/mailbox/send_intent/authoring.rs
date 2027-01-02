//! Optional mailbox participation in the existing atomic outbox/history authoring path.

use super::{MailboxError, MailboxRepository, MailboxResult, PacketSendOptions};
use hub_core::{
    ids::{AccountId, GovernanceOpId},
    packet::PacketEnvelope,
};
use hub_crypto::{DeviceKeyBundle, EntropySource};

/// Already prepared authoring inputs; existing outbox/frontier checks remain authoritative.
pub struct AuthoredPacket<'a> {
    /// Local certified sender selector used by the existing outbox allocator.
    pub sender: crate::SenderSelector,
    /// Accepted contact that receives the message.
    pub peer: AccountId,
    /// Current local governance frontier, rechecked in the committing transaction.
    pub expected_frontier: &'a [GovernanceOpId],
    /// Existing archive encryption/signing device.
    pub local_device: &'a DeviceKeyBundle,
    /// The DM's content type; a message-creating one fixes the delivery id (A1).
    pub content_type: &'a str,
    /// Exact plaintext passed to the shared semantic history reducer.
    pub plaintext: &'a [u8],
    /// Corrected admission timestamp in milliseconds.
    pub admitted_at_ms: u64,
    /// Existing pending-send request completed by this same transaction.
    pub completes: Option<crate::PendingSendRequest>,
    /// Whether the existing own-history carrier intent is also owed.
    pub carry_to_siblings: bool,
    /// Polls: the definition this poll message owes, kept in the same commit.
    pub owed_poll: Option<&'a hub_core::direct_message::DirectMessagePoll>,
    /// Independent pre-generated mailbox seed and current receipt preference.
    pub mailbox: PacketSendOptions,
}

/// Signed relationship control prepared for the existing atomic document/outbox writer.
pub struct AuthoredRelationshipPacket<'a> {
    /// Current certified local sender used by the existing packet allocator.
    pub sender: crate::SenderSelector,
    /// Other account of the relationship document.
    pub peer: AccountId,
    /// Current local governance heads, rechecked before committing the packet.
    pub expected_frontier: &'a [GovernanceOpId],
    /// Exact locally authored lane event carried by this decision packet.
    pub event: hub_core::ids::RelationshipEventId,
    /// Closed lane authorization of the exact signed event.
    pub lane: &'a hub_viewbase::RelationshipLaneReduction,
    /// Exact signed document records committed beside the outbox artifact.
    pub records: &'a [hub_core::relationship_publication::RelationshipDocumentRecord],
    /// Fresh local account-view growth/peer/evidence admission.
    pub growth: &'a crate::PreparedRelationshipGrowthAdmission,
    /// Pre-generated immutable mailbox seed and receipt policy.
    pub mailbox: PacketSendOptions,
    /// Inbound pending-consent/ticket plan activated only beside this matching acceptance.
    pub acceptance: Option<&'a crate::mailbox::tickets::PreparedRequestAcceptance>,
    /// Exact signed ticket control committed atomically after its matching acceptance packet.
    pub follow_up: Option<&'a super::CompactSend>,
    /// Hostile audit of land/c2 (B2.4): an answer to an accepted friend's re-sync request, an
    /// automatic delivery that replaces the one pending to that friend.
    pub resync_answer: bool,
}

impl MailboxRepository<'_> {
    /// Commits a signed relationship decision, live outbox and compact mailbox
    /// intent in the same existing durable write. No semantic DM is fabricated.
    pub fn author_and_enqueue_relationship<E, F>(
        &self,
        input: AuthoredRelationshipPacket<'_>,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_mailbox_relationship(input, entropy, build)
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
    /// Commits a non-archive friend/control packet and its compact intent in the
    /// existing outbox write. It creates no semantic message/history record.
    /// Existing sender/frontier, relationship, allocation and quota checks remain.
    pub fn author_and_enqueue_packet<E, F>(
        &self,
        sender: crate::SenderSelector,
        peer: AccountId,
        expected_frontier: &[GovernanceOpId],
        mailbox: PacketSendOptions,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_mailbox_packet(
                sender,
                peer,
                expected_frontier,
                mailbox,
                None,
                None,
                None,
                entropy,
                build,
            )
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
    /// Commits the friend packet of a stored mini app update and settles the packet the update
    /// owes, in one write. [`crate::OutboxStoreError::AppUpdateSettled`] when it is queued
    /// already; nothing is written then.
    #[allow(clippy::too_many_arguments)]
    pub fn author_and_enqueue_owed_app_update<E, F>(
        &self,
        sender: crate::SenderSelector,
        peer: AccountId,
        expected_frontier: &[GovernanceOpId],
        mailbox: PacketSendOptions,
        owed: &crate::WebxdcOwedPacket,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_mailbox_packet(
                sender,
                peer,
                expected_frontier,
                mailbox,
                None,
                None,
                Some(owed),
                entropy,
                build,
            )
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
    /// #182: commits an ask's outgoing row and its request packet in one write.
    #[allow(clippy::too_many_arguments)]
    pub fn author_and_enqueue_dm_history_share_request<E, F>(
        &self,
        sender: crate::SenderSelector,
        peer: AccountId,
        expected_frontier: &[GovernanceOpId],
        mailbox: PacketSendOptions,
        request: &crate::OutgoingShare,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_mailbox_packet(
                sender,
                peer,
                expected_frontier,
                mailbox,
                None,
                Some(crate::DmHistoryShareCommit::Request(request)),
                None,
                entropy,
                build,
            )
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
    /// #182: commits an approved share's row, decision log entry and grant packet in one write.
    #[allow(clippy::too_many_arguments)]
    pub fn author_and_enqueue_dm_history_share_grant<E, F>(
        &self,
        sender: crate::SenderSelector,
        peer: AccountId,
        expected_frontier: &[GovernanceOpId],
        mailbox: PacketSendOptions,
        approval: crate::DmHistoryShareApproval<'_>,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_mailbox_packet(
                sender,
                peer,
                expected_frontier,
                mailbox,
                None,
                Some(crate::DmHistoryShareCommit::Approval(approval)),
                None,
                entropy,
                build,
            )
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
    /// Profile publication joins the same fresh-authorization write as its outbox artifact.
    #[allow(clippy::too_many_arguments)]
    pub fn author_and_enqueue_profile_card<E, F>(
        &self,
        sender: crate::SenderSelector,
        peer: AccountId,
        expected_frontier: &[GovernanceOpId],
        mailbox: PacketSendOptions,
        publication: crate::ProfileCardPublication,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_mailbox_packet(
                sender,
                peer,
                expected_frontier,
                mailbox,
                Some(publication),
                None,
                None,
                entropy,
                build,
            )
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
    /// Commits history, live outbox, pending-send receipt and compact mailbox intent
    /// in one existing durable write. Full frozen-body quota cannot reject compact
    /// ordinary authoring: the sealed packet already lives in the house outbox.
    pub fn author_and_enqueue<E, F>(
        &self,
        input: AuthoredPacket<'_>,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_mailbox_message(input, None, entropy, build)
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
    /// Uses the same history/outbox write while a prepared composer stages one
    /// own-history packet with its actual appended log sequence before grace.
    /// The small carrier intent remains retryable when optional byte quota is full.
    pub fn author_and_enqueue_with_own_history<E, F>(
        &self,
        input: AuthoredPacket<'_>,
        composer: &dyn super::OwnHistoryComposer,
        entropy: &mut E,
        build: F,
    ) -> MailboxResult<crate::OutboxDelivery>
    where
        E: EntropySource,
        F: FnMut(
            crate::OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>), crate::OutboxStoreError>,
    {
        let author = if input.carry_to_siblings {
            self.prepare_own_history_author(input.local_device, composer)?
        } else {
            None
        };
        self.store
            .outbox()
            .enqueue_mailbox_message(input, author.as_ref(), entropy, build)
            .map_err(|error| MailboxError::Outbox(Box::new(error)))
    }
}
