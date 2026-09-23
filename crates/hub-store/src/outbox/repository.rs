use super::*;
use crate::RoomInviteDeliveryStoreError;
use hub_core::manifest::DeviceManifest;

enum ReceiptSettlementAuthority<'authority> {
    Current(&'authority crate::PeerGovernanceFrontierGuard),
    Historical(&'authority DeviceManifest),
}

struct EnqueuePreflightSnapshot {
    allocation: OutboxAllocation,
    usage: Usage,
    evidence_count: u64,
    allocator: Option<u64>,
    delivery_absent: bool,
    generic_delivery_ownership_absent: bool,
    revision_absent: bool,
    sequence_absent: bool,
    nonce_absent: bool,
}

impl<'store> OutboxRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn enqueue_new<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None))
                    .map_err(Into::into)
            },
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    pub fn enqueue_new_with_payload_source<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    pub fn enqueue_new_with_payload_source_at_governance_frontier<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
            None,
            Some(expected_frontier),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_text_message_with_payload_source_at_governance_frontier<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        local_device: &DeviceKeyBundle,
        plaintext: &[u8],
        admitted_at_ms: u64,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
            None,
            Some(expected_frontier),
            None,
            None,
            None,
            None,
            Some(MessageArchiveHook {
                local_device,
                plaintext,
                admitted_at_ms,
            }),
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_with_content_provider_claim<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        local_account_id: AccountId,
        expected_provider_revision: Option<u64>,
        provider_governance: &CompleteGovernance,
        provider_authority_guard: &crate::RoomAccountAuthorityGuard,
        claim: ContentProviderClaim,
        now_ms: u64,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        if claim.unsigned.provider_account_id != local_account_id
            || claim.unsigned.audience.contact_account_id != Some(to_account)
            || sender.account_id != local_account_id
        {
            return Err(crate::ContentProviderStoreError::AudienceMismatch.into());
        }
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
            None,
            Some(expected_frontier),
            None,
            Some(ContentProviderClaimHook {
                local_account_id,
                expected_revision: expected_provider_revision,
                provider_governance,
                provider_authority_guard,
                claim,
                now_ms,
            }),
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_with_content_finalization<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        expected_transfer_revision: u64,
        lease_token: crate::ContentTransferLeaseToken,
        published: &crate::PublishedContent,
        now_ms: u64,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
            None,
            Some(expected_frontier),
            Some(ContentFinalizationHook {
                expected_revision: expected_transfer_revision,
                lease_token,
                published,
                now_ms,
            }),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_with_authored_relationship<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        mut build: F,
        local_account: AccountId,
        target_event_id: RelationshipEventId,
        verified_lane: &RelationshipLaneReduction,
        records: &[RelationshipDocumentRecord],
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None))
                    .map_err(Into::into)
            },
            Some((local_account, target_event_id, verified_lane, records)),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    pub fn enqueue_new_stream_control<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        control: crate::stream_session::StreamControl<'_>,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None))
                    .map_err(Into::into)
            },
            None,
            Some(expected_frontier),
            None,
            None,
            Some(control),
            None,
            None,
            None,
            None,
            None,
        )
    }

    pub fn enqueue_new_audio_control<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        control: crate::AudioControl<'_>,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None))
                    .map_err(Into::into)
            },
            None,
            Some(expected_frontier),
            None,
            None,
            None,
            Some(control),
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_room_invite<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        expected_sender_frontier: &[GovernanceOpId],
        expected_room_revision: u64,
        candidate: &hub_room::AcceptedRoomCoreCandidate,
        authority_guards: &[crate::RoomAccountAuthorityGuard],
        intent: &crate::OutgoingRoomInviteIntent,
        dispatched_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, OutboxStoreError> {
        let (recipient, recipient_descriptor) = self
            .store
            .hub_cards()
            .current_with_descriptor(intent.invite.target_account_id)?;
        let recipient = recipient.ok_or(OutboxStoreError::RecipientHubCardMissing)?;
        let sender = SenderSelector {
            account_id: intent.local_account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let hook = RoomInviteEnqueueHook {
            expected_room_revision,
            candidate,
            authority_guards,
            intent,
            recipient_descriptor: recipient_descriptor.clone(),
        };
        let result = self.enqueue_new_inner(
            sender,
            intent.invite.target_account_id,
            entropy,
            |_, _| unreachable!("typed room invite path owns packet construction"),
            None,
            Some(expected_sender_frontier),
            None,
            None,
            None,
            None,
            None,
            Some((
                hook,
                device,
                sender_manifest,
                recipient.manifest(),
                dispatched_at_ms,
            )),
            None,
            None,
        );
        match result {
            Err(OutboxStoreError::RoomInviteDelivery(
                crate::RoomInviteDeliveryStoreError::Conflict,
            )) => self.revalidate_existing_room_invite(
                sender,
                expected_sender_frontier,
                expected_room_revision,
                candidate,
                authority_guards,
                intent,
                &recipient_descriptor,
                device,
                sender_manifest,
                recipient.manifest(),
            ),
            other => other,
        }
    }

    pub fn enqueue_room_join_grant<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        expected_sender_frontier: &[GovernanceOpId],
        intent: &crate::OutgoingRoomJoinGrantIntent,
        dispatched_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, OutboxStoreError> {
        let (recipient, recipient_descriptor) = self
            .store
            .hub_cards()
            .current_with_descriptor(intent.grant.bootstrap_membership.member_account_id)?;
        let recipient = recipient.ok_or(OutboxStoreError::RecipientHubCardMissing)?;
        let sender = SenderSelector {
            account_id: intent.local_account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let hook = RoomJoinGrantEnqueueHook {
            intent,
            recipient_descriptor,
        };
        self.enqueue_new_inner(
            sender,
            intent.grant.bootstrap_membership.member_account_id,
            entropy,
            |_, _| unreachable!("typed room join grant path owns packet construction"),
            None,
            Some(expected_sender_frontier),
            None,
            None,
            None,
            None,
            None,
            None,
            Some((
                hook,
                device,
                sender_manifest,
                recipient.manifest(),
                dispatched_at_ms,
            )),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn refresh_room_join_grant<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        expected_sender_frontier: &[GovernanceOpId],
        expected_room_revision: u64,
        candidate: &hub_room::AcceptedRoomCoreCandidate,
        authority_guards: &[crate::RoomAccountAuthorityGuard],
        intent: &crate::OutgoingRoomJoinGrantIntent,
        entropy: &mut E,
    ) -> Result<RoomJoinGrantRefreshOutcome, OutboxStoreError> {
        let current = self
            .pending_room_join_grant_delivery(
                intent.local_account_id,
                intent.grant.bootstrap_membership.room_id,
                intent
                    .grant
                    .bootstrap_membership
                    .membership_witness
                    .operation_id,
            )?
            .ok_or(OutboxStoreError::NotPending)?;
        require_refresh_mailbox_copy_retired(current.delivery.mailbox_copy)?;
        let (recipient, recipient_descriptor) = self
            .store
            .hub_cards()
            .current_with_descriptor(intent.grant.bootstrap_membership.member_account_id)?;
        let recipient = recipient.ok_or(OutboxStoreError::RecipientHubCardMissing)?;
        let hook = RoomJoinGrantRefreshHook {
            expected_room_revision,
            candidate,
            authority_guards,
            intent,
            device,
            recipient_descriptor,
        };
        {
            let write = durable_write(self.store.database())?;
            let writer = crate::pairing_bootstrap::PairingWriterSelector {
                account_id: intent.local_account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
            };
            crate::pairing_bootstrap::enforce_writer_selector_in_write(&write, writer)?;
            crate::governance::assert_frontier_in_write(
                &write,
                intent.local_account_id,
                expected_sender_frontier,
            )?;
            crate::pairing_bootstrap::enforce_writer_in_write(
                &write,
                writer,
                sender_manifest.manifest_id,
            )?;
            crate::hub_card::assert_current_descriptor_in_write(
                &write,
                &hook.recipient_descriptor,
            )?;
            require_accepted_contact(
                &write,
                intent.local_account_id,
                intent.grant.bootstrap_membership.member_account_id,
            )?;
            let outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let meta = outbox
                .get(current.dispatch.delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_meta(value.value()))
                .transpose()?
                .ok_or(OutboxStoreError::DeliveryNotFound)?;
            require_refresh_mailbox_copy_retired(meta.mailbox_copy)?;
            room_join_grant::assert_refresh_source_in_write(
                &write,
                meta,
                &current.delivery.envelope,
                &hook,
            )?;
            drop(outbox);
            write.commit().map_err(StoreError::from)?;
        }
        if current.delivery.envelope.sender_manifest_id == sender_manifest.manifest_id
            && current.delivery.envelope.recipient_manifest_id == recipient.manifest().manifest_id
        {
            return Ok(RoomJoinGrantRefreshOutcome::NoChange(current.delivery));
        }
        let dispatched_at_ms = current.dispatch.dispatched_at_ms;
        let delivery = self.refresh_revision_inner(
            current.dispatch.delivery_id,
            Some(expected_sender_frontier),
            None,
            Some(hook),
            entropy,
            |allocation, entropy| {
                let plaintext = encode_canonical_body(&intent.grant)?;
                let envelope = hub_crypto::encrypt_packet_with_nonce(
                    device,
                    sender_manifest,
                    recipient.manifest(),
                    hub_crypto::PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: dispatched_at_ms,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: hub_core::wire::ContentType::new(
                            ROOM_JOIN_GRANTED_CONTENT_TYPE.to_owned(),
                        )
                        .map_err(|_| crate::RoomJoinGrantStoreError::InvalidRecord)?,
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &plaintext,
                    entropy,
                )?;
                Ok((envelope, None, None))
            },
        )?;
        Ok(RoomJoinGrantRefreshOutcome::Refreshed(delivery))
    }

    pub fn accept_room_invite<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        expected_sender_frontier: &[GovernanceOpId],
        incoming: &crate::RoomInviteDeliveryRecord,
        accepted_at_ms: u64,
        entropy: &mut E,
    ) -> Result<RoomJoinRequestAcceptOutcome, OutboxStoreError> {
        if incoming.local_account_id != incoming.invite.target_account_id || accepted_at_ms == 0 {
            return Err(crate::RoomInviteDeliveryStoreError::InvalidRecord.into());
        }
        if incoming.status != crate::RoomInviteDeliveryStatus::IncomingPending {
            return self
                .revalidate_existing_room_join_request(
                    device,
                    sender_manifest,
                    expected_sender_frontier,
                    incoming,
                )
                .map(|existing| existing.outcome);
        }
        let (recipient, recipient_descriptor) = self
            .store
            .hub_cards()
            .current_with_descriptor(incoming.invite.inviter_account_id)?;
        let recipient = recipient.ok_or(OutboxStoreError::RecipientHubCardMissing)?;
        let sender = SenderSelector {
            account_id: incoming.local_account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let hook = RoomJoinRequestAcceptHook {
            incoming,
            recipient_descriptor: recipient_descriptor.clone(),
        };
        let result = self.enqueue_new_inner(
            sender,
            incoming.invite.inviter_account_id,
            entropy,
            |_, _| unreachable!("typed room join request path owns packet construction"),
            None,
            Some(expected_sender_frontier),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some((
                hook,
                device,
                sender_manifest,
                recipient.manifest(),
                accepted_at_ms,
            )),
        );
        match result {
            Ok(_) => {
                let mut outcome = self
                    .revalidate_existing_room_join_request(
                        device,
                        sender_manifest,
                        expected_sender_frontier,
                        incoming,
                    )?
                    .outcome;
                outcome.write = RoomJoinRequestAcceptWrite::Inserted;
                Ok(outcome)
            }
            Err(OutboxStoreError::RoomInviteDelivery(
                crate::RoomInviteDeliveryStoreError::Conflict,
            )) => self
                .revalidate_existing_room_join_request(
                    device,
                    sender_manifest,
                    expected_sender_frontier,
                    incoming,
                )
                .map(|existing| existing.outcome),
            Err(error) => Err(error),
        }
    }

    fn revalidate_existing_room_join_request(
        &self,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        expected_sender_frontier: &[GovernanceOpId],
        incoming: &crate::RoomInviteDeliveryRecord,
    ) -> Result<room_join_request::ExistingAcceptedRoomJoinRequest, OutboxStoreError> {
        let (recipient, recipient_descriptor) = self
            .store
            .hub_cards()
            .current_with_descriptor(incoming.invite.inviter_account_id)?;
        let recipient = recipient.ok_or(OutboxStoreError::RecipientHubCardMissing)?;
        let write = durable_write(self.store.database())?;
        let writer = crate::pairing_bootstrap::PairingWriterSelector {
            account_id: incoming.local_account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        crate::pairing_bootstrap::enforce_writer_selector_in_write(&write, writer)?;
        crate::governance::assert_frontier_in_write(
            &write,
            incoming.local_account_id,
            expected_sender_frontier,
        )?;
        crate::pairing_bootstrap::enforce_writer_in_write(
            &write,
            writer,
            sender_manifest.manifest_id,
        )?;
        crate::hub_card::assert_current_descriptor_in_write(&write, &recipient_descriptor)?;
        require_accepted_contact(
            &write,
            incoming.local_account_id,
            incoming.invite.inviter_account_id,
        )?;
        let outcome = room_join_request::existing_accepted_delivery_in_write(
            &write,
            incoming,
            device,
            sender_manifest,
            recipient.manifest(),
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn refresh_room_invite<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        expected_sender_frontier: &[GovernanceOpId],
        expected_room_revision: u64,
        candidate: &hub_room::AcceptedRoomCoreCandidate,
        authority_guards: &[crate::RoomAccountAuthorityGuard],
        intent: &crate::OutgoingRoomInviteIntent,
        entropy: &mut E,
    ) -> Result<RoomInviteRefreshOutcome, OutboxStoreError> {
        let (recipient, recipient_descriptor) = self
            .store
            .hub_cards()
            .current_with_descriptor(intent.invite.target_account_id)?;
        let recipient = recipient.ok_or(OutboxStoreError::RecipientHubCardMissing)?;
        let sender = SenderSelector {
            account_id: intent.local_account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let write = durable_write(self.store.database())?;
        let writer = crate::pairing_bootstrap::PairingWriterSelector {
            account_id: sender.account_id,
            device_id: sender.device_id,
            device_generation: sender.device_generation,
        };
        crate::pairing_bootstrap::enforce_writer_selector_in_write(&write, writer)?;
        crate::governance::assert_frontier_in_write(
            &write,
            sender.account_id,
            expected_sender_frontier,
        )?;
        crate::pairing_bootstrap::enforce_writer_in_write(
            &write,
            writer,
            sender_manifest.manifest_id,
        )?;
        crate::hub_card::assert_current_descriptor_in_write(&write, &recipient_descriptor)?;
        crate::RoomCoreRepository::assert_outgoing_invite_dispatch_in_write(
            &write,
            expected_room_revision,
            candidate,
            sender.account_id,
            authority_guards,
            intent,
        )?;
        require_accepted_contact(&write, sender.account_id, intent.invite.target_account_id)?;

        let dispatch = {
            let lifecycle = write
                .open_table(schema::ROOM_INVITE_DELIVERIES)
                .map_err(StoreError::from)?;
            room_invite::load_by_identity(
                &lifecycle,
                intent.local_account_id,
                intent.invite.room_id,
                intent.invite.invite_operation_id,
            )?
            .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?
        };
        if dispatch.local_account_id != intent.local_account_id
            || dispatch.room_id != intent.invite.room_id
            || dispatch.invite_operation_id != intent.invite.invite_operation_id
            || dispatch.status != crate::OutgoingRoomInviteDispatchStatus::Pending
        {
            return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
        }

        let manifests_are_current = {
            let outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let meta = outbox
                .get(dispatch.delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_meta(value.value()))
                .transpose()?
                .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?;
            let binding = dispatch
                .revisions
                .last()
                .expect("validated room invite dispatch");
            require_refresh_mailbox_copy_retired(meta.mailbox_copy)?;
            if meta.state != OutboxState::Pending
                || meta.owner != DeliveryOwner::RoomInvite
                || meta.sender != sender
                || meta.to_account != intent.invite.target_account_id
                || meta.active_revision != binding.revision
            {
                return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
            }
            let envelope = revisions
                .get(revision_key(dispatch.delivery_id, meta.active_revision).as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_revision(value.value()))
                .transpose()?
                .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?;
            envelope.sender_manifest_id == sender_manifest.manifest_id
                && envelope.recipient_manifest_id == recipient.manifest().manifest_id
        };
        if manifests_are_current {
            let delivery = self.existing_room_invite_delivery_in_write(
                &write,
                &dispatch,
                device,
                sender_manifest,
                recipient.manifest(),
                intent,
            )?;
            write.commit().map_err(StoreError::from)?;
            return Ok(RoomInviteRefreshOutcome::NoChange(delivery));
        }

        let delivery;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut allocators = write
                .open_table(schema::PACKET_ALLOCATORS)
                .map_err(StoreError::from)?;
            let mut nonces = write
                .open_table(schema::PACKET_NONCES)
                .map_err(StoreError::from)?;
            let mut sequences = write
                .open_table(schema::PACKET_SEQUENCES)
                .map_err(StoreError::from)?;
            let mut evidence_usage = write
                .open_table(schema::PACKET_EVIDENCE_USAGE)
                .map_err(StoreError::from)?;
            let mut usage_table = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;
            let meta_bytes = outbox
                .get(dispatch.delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&meta_bytes)?;
            let binding = dispatch
                .revisions
                .last()
                .expect("validated room invite dispatch");
            if meta.mailbox_copy.is_some() {
                return Err(OutboxStoreError::MailboxCopyRetirementRequired);
            }
            if meta.state != OutboxState::Pending
                || meta.owner != DeliveryOwner::RoomInvite
                || meta.sender != sender
                || meta.to_account != intent.invite.target_account_id
                || meta.active_revision != binding.revision
                || meta.created_at_ms != dispatch.dispatched_at_ms
            {
                return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
            }
            let current = revisions
                .get(revision_key(dispatch.delivery_id, meta.active_revision).as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_revision(value.value()))
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt(
                    "active room invite revision is missing",
                ))?;
            validate_envelope(
                &current,
                OutboxAllocation {
                    delivery_id: dispatch.delivery_id,
                    delivery_revision: meta.active_revision,
                    packet_seq: current.packet_seq,
                    nonce: current.nonce,
                },
                meta.sender,
                meta.to_account,
            )
            .map_err(|_| OutboxStoreError::Corrupt("stored room invite envelope is invalid"))?;
            room_invite::validate_stored_envelope(
                intent,
                dispatch.delivery_id,
                binding,
                &current,
                dispatch.dispatched_at_ms,
            )
            .map_err(OutboxStoreError::from)?;
            if current.from_device != device.device_id()
                || current.from_device_generation != device.generation()
                || hub_crypto::verify_packet_signature(device.signing_key().public_key(), &current)
                    .is_err()
            {
                return Err(OutboxStoreError::Corrupt(
                    "stored room invite signature is invalid",
                ));
            }
            let source_key = payload_source_key(dispatch.delivery_id);
            let source_bytes = revisions
                .get(source_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_payload_source(value.value()).map(ToOwned::to_owned))
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt(
                    "room invite sealed source is missing",
                ))?;
            let source = hub_crypto::SealedOutboxPayload::decode(&source_bytes)?;
            if source.plaintext_commitment() != &binding.plaintext_commitment {
                return Err(OutboxStoreError::Corrupt(
                    "room invite sealed source commitment is inconsistent",
                ));
            }
            let plaintext = hub_crypto::open_outbox_payload(
                device,
                intent.local_account_id,
                dispatch.delivery_id,
                &source,
            )?;
            if plaintext != encode_canonical_body(&intent.invite)? {
                return Err(OutboxStoreError::Corrupt(
                    "room invite sealed source does not match durable intent",
                ));
            }
            let next_revision = meta
                .active_revision
                .checked_add(1)
                .filter(|revision| *revision < MAX_REVISIONS_PER_DELIVERY)
                .ok_or(OutboxStoreError::RevisionQuotaExceeded)?;
            let next_key = revision_key(dispatch.delivery_id, next_revision);
            if revisions
                .get(next_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(OutboxStoreError::Corrupt(
                    "next room invite revision already exists",
                ));
            }
            let usage = usage_table
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| decode_usage(value.value()))
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?;
            let evidence_count = evidence_usage
                .get(EVIDENCE_USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| decode_evidence_usage(value.value()))
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet evidence usage is missing",
                ))?;
            if evidence_count >= MAX_PACKET_SEQUENCES {
                return Err(OutboxStoreError::SequenceQuotaExceeded);
            }
            let allocator_key = sender_key(sender);
            let last_seq = allocators
                .get(allocator_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_allocator(value.value()))
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet allocator is missing for room invite refresh",
                ))?;
            validate_allocator_evidence(&sequences, &nonces, sender, Some(last_seq))?;
            let packet_seq = next_packet_seq(last_seq)?;
            let mut nonce = [0_u8; 24];
            entropy.fill(&mut nonce)?;
            let prepared = room_invite::PreparedRoomInviteDispatch::new(
                intent,
                device,
                sender_manifest,
                recipient.manifest(),
                OutboxAllocation {
                    delivery_id: dispatch.delivery_id,
                    delivery_revision: next_revision,
                    packet_seq,
                    nonce: PacketNonce::from_bytes(nonce),
                },
                dispatch.dispatched_at_ms,
                entropy,
            )?;
            let envelope = prepared.envelope().clone();
            let encoded_revision = encode_revision(&encode_canonical_body(&envelope)?)?;
            let revision_bytes = u64::try_from(encoded_revision.len())
                .map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
            let next_bytes = usage
                .bytes
                .checked_add(revision_bytes)
                .filter(|bytes| *bytes <= MAX_PENDING_BYTES)
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            let nonce_key = nonce_key(sender, envelope.nonce.as_bytes());
            if nonces
                .get(nonce_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(OutboxStoreError::NonceReuse);
            }
            let refreshed = room_invite::append_refreshed_binding_in_write(
                &write,
                &dispatch,
                crate::OutgoingRoomInviteRevisionBinding {
                    revision: next_revision,
                    packet_id: envelope.packet_id,
                    recipient_manifest_id: envelope.recipient_manifest_id,
                    plaintext_commitment: *source.plaintext_commitment(),
                },
            )?;
            revisions
                .insert(next_key.as_slice(), encoded_revision.as_slice())
                .map_err(StoreError::from)?;
            let allocator_value = encode_allocator(packet_seq);
            allocators
                .insert(allocator_key.as_slice(), allocator_value.as_slice())
                .map_err(StoreError::from)?;
            let nonce_value = encode_nonce_evidence(packet_seq, envelope.packet_id);
            nonces
                .insert(nonce_key.as_slice(), nonce_value.as_slice())
                .map_err(StoreError::from)?;
            let sequence_key = sequence_key(sender, packet_seq);
            let sequence_value =
                encode_sequence_evidence(envelope.nonce.as_bytes(), envelope.packet_id);
            sequences
                .insert(sequence_key.as_slice(), sequence_value.as_slice())
                .map_err(StoreError::from)?;
            let evidence_value = encode_evidence_usage(evidence_count + 1);
            evidence_usage
                .insert(EVIDENCE_USAGE_KEY, evidence_value.as_slice())
                .map_err(StoreError::from)?;
            let usage_value = encode_usage(Usage {
                count: usage.count,
                bytes: next_bytes,
            });
            usage_table
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            meta.active_revision = refreshed
                .revisions
                .last()
                .expect("refreshed room invite has binding")
                .revision;
            meta.next_retry_at_ms = envelope.created_at_ms;
            meta.envelope_bytes = meta
                .envelope_bytes
                .checked_add(revision_bytes)
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            let meta_value = encode_meta(meta);
            outbox
                .insert(
                    dispatch.delivery_id.as_bytes().as_slice(),
                    meta_value.as_slice(),
                )
                .map_err(StoreError::from)?;
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                mailbox_copy: None,
            };
        }
        crate::activity_publication::insert_outgoing_in_write(&write, &delivery.envelope)?;
        write.commit().map_err(StoreError::from)?;
        Ok(RoomInviteRefreshOutcome::Refreshed(delivery))
    }

    #[allow(clippy::too_many_arguments)]
    fn revalidate_existing_room_invite(
        &self,
        sender: SenderSelector,
        expected_sender_frontier: &[GovernanceOpId],
        expected_room_revision: u64,
        candidate: &hub_room::AcceptedRoomCoreCandidate,
        authority_guards: &[crate::RoomAccountAuthorityGuard],
        intent: &crate::OutgoingRoomInviteIntent,
        recipient_descriptor: &crate::hub_card::HubCardCurrentDescriptorGuard,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        recipient_manifest: &hub_core::manifest::DeviceManifest,
    ) -> Result<OutboxDelivery, OutboxStoreError> {
        let write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        let writer = crate::pairing_bootstrap::PairingWriterSelector {
            account_id: sender.account_id,
            device_id: sender.device_id,
            device_generation: sender.device_generation,
        };
        crate::pairing_bootstrap::enforce_writer_selector_in_write(&write, writer)?;
        crate::governance::assert_frontier_in_write(
            &write,
            sender.account_id,
            expected_sender_frontier,
        )?;
        crate::pairing_bootstrap::enforce_writer_in_write(
            &write,
            writer,
            sender_manifest.manifest_id,
        )?;
        crate::hub_card::assert_current_descriptor_in_write(&write, recipient_descriptor)?;
        crate::RoomCoreRepository::assert_outgoing_invite_dispatch_in_write(
            &write,
            expected_room_revision,
            candidate,
            sender.account_id,
            authority_guards,
            intent,
        )?;
        let lifecycle = write
            .open_table(schema::ROOM_INVITE_DELIVERIES)
            .map_err(StoreError::from)?;
        let existing = room_invite::load_by_identity(
            &lifecycle,
            intent.local_account_id,
            intent.invite.room_id,
            intent.invite.invite_operation_id,
        )?
        .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?;
        self.existing_room_invite_delivery_in_write(
            &write,
            &existing,
            device,
            sender_manifest,
            recipient_manifest,
            intent,
        )
    }

    fn existing_room_invite_delivery_in_write(
        &self,
        write: &redb::WriteTransaction,
        dispatch: &crate::OutgoingRoomInviteDispatch,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        recipient_manifest: &hub_core::manifest::DeviceManifest,
        intent: &crate::OutgoingRoomInviteIntent,
    ) -> Result<OutboxDelivery, OutboxStoreError> {
        if dispatch.local_account_id != intent.local_account_id
            || dispatch.room_id != intent.invite.room_id
            || dispatch.invite_operation_id != intent.invite.invite_operation_id
            || dispatch.status != crate::OutgoingRoomInviteDispatchStatus::Pending
        {
            return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
        }
        let outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = write
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let sequences = write
            .open_table(schema::PACKET_SEQUENCES)
            .map_err(StoreError::from)?;
        let nonces = write
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let meta = outbox
            .get(dispatch.delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_meta(value.value()))
            .transpose()?
            .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?;
        if meta.state != OutboxState::Pending
            || meta.owner != DeliveryOwner::RoomInvite
            || meta.active_revision
                != dispatch
                    .revisions
                    .last()
                    .expect("validated room invite dispatch")
                    .revision
        {
            return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
        }
        let envelope = revisions
            .get(revision_key(dispatch.delivery_id, meta.active_revision).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_revision(value.value()))
            .transpose()?
            .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?;
        let source = revisions
            .get(payload_source_key(dispatch.delivery_id).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_payload_source(value.value()).map(ToOwned::to_owned))
            .transpose()?
            .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?;
        let source = hub_crypto::SealedOutboxPayload::decode(&source)?;
        let binding = dispatch
            .revisions
            .last()
            .filter(|binding| binding.revision == meta.active_revision)
            .ok_or(crate::RoomInviteDeliveryStoreError::InvalidRecord)?;
        validate_envelope(
            &envelope,
            OutboxAllocation {
                delivery_id: dispatch.delivery_id,
                delivery_revision: meta.active_revision,
                packet_seq: envelope.packet_seq,
                nonce: envelope.nonce,
            },
            meta.sender,
            meta.to_account,
        )
        .map_err(|_| crate::RoomInviteDeliveryStoreError::Conflict)?;
        if sender_manifest.validate_integrity().is_err()
            || recipient_manifest.validate_integrity().is_err()
            || sender_manifest.id_body.account_id != intent.local_account_id
            || recipient_manifest.id_body.account_id != intent.invite.target_account_id
        {
            return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
        }
        let sender_entry = sender_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == envelope.from_device
                    && entry.device_generation == envelope.from_device_generation
            })
            .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?;
        if sender_entry.signing_public_key != device.signing_key().public_key() {
            return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
        }
        hub_crypto::verify_packet_signature(sender_entry.signing_public_key, &envelope)
            .map_err(|_| crate::RoomInviteDeliveryStoreError::Conflict)?;
        let sequence = sequences
            .get(sequence_key(meta.sender, envelope.packet_seq).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_sequence_evidence(value.value()))
            .transpose()?;
        let nonce = nonces
            .get(nonce_key(meta.sender, envelope.nonce.as_bytes()).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_nonce_evidence(value.value()))
            .transpose()?;
        if sequence != Some((*envelope.nonce.as_bytes(), envelope.packet_id))
            || nonce != Some((envelope.packet_seq, envelope.packet_id))
        {
            return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
        }
        let plaintext = hub_crypto::open_outbox_payload(
            device,
            intent.local_account_id,
            dispatch.delivery_id,
            &source,
        )?;
        let decoded: hub_core::room_join::RoomInvite = decode_canonical_body(&plaintext)?;
        if envelope.from_account != intent.local_account_id
            || envelope.from_device != device.device_id()
            || envelope.from_device_generation != device.generation()
            || envelope.sender_manifest_id != sender_manifest.manifest_id
            || envelope.to_account != intent.invite.target_account_id
            || envelope.recipient_manifest_id != recipient_manifest.manifest_id
            || envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != ROOM_INVITE_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::INLINE
            || envelope.expires_at_ms.is_some()
            || envelope.created_at_ms != dispatch.dispatched_at_ms
            || decoded != intent.invite
            || envelope.packet_id != binding.packet_id
            || envelope.recipient_manifest_id != binding.recipient_manifest_id
            || source.plaintext_commitment() != &binding.plaintext_commitment
        {
            return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
        }
        Ok(OutboxDelivery {
            state: meta.state,
            envelope,
            attempt_count: meta.attempt_count,
            next_retry_at_ms: meta.next_retry_at_ms,
            mailbox_copy: meta.mailbox_copy,
        })
    }

    /// Enqueues one new delivery. Allocation, packet construction and the
    /// message-archive insert are prepared outside the write transaction, so
    /// a commit that moves the sender's allocator, the global outbox counters
    /// or the archive usage in between invalidates the preflight; the enqueue
    /// then starts over from a fresh preflight and a freshly built packet, a
    /// bounded number of times.
    #[allow(clippy::too_many_arguments)]
    fn enqueue_new_inner<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        mut build: F,
        authored: Option<(
            AccountId,
            RelationshipEventId,
            &RelationshipLaneReduction,
            &[RelationshipDocumentRecord],
        )>,
        expected_frontier: Option<&[GovernanceOpId]>,
        content_finalization: Option<ContentFinalizationHook<'_>>,
        content_provider_claim: Option<ContentProviderClaimHook<'_>>,
        stream_control: Option<crate::stream_session::StreamControl<'_>>,
        audio_control: Option<crate::AudioControl<'_>>,
        message_archive: Option<MessageArchiveHook<'_>>,
        room_invite: Option<(
            RoomInviteEnqueueHook<'_>,
            &DeviceKeyBundle,
            &hub_core::manifest::DeviceManifest,
            &hub_core::manifest::DeviceManifest,
            u64,
        )>,
        room_join_grant: Option<(
            RoomJoinGrantEnqueueHook<'_>,
            &DeviceKeyBundle,
            &hub_core::manifest::DeviceManifest,
            &hub_core::manifest::DeviceManifest,
            u64,
        )>,
        room_join_request: Option<(
            RoomJoinRequestAcceptHook<'_>,
            &DeviceKeyBundle,
            &hub_core::manifest::DeviceManifest,
            &hub_core::manifest::DeviceManifest,
            u64,
        )>,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(
            OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Option<Vec<u8>>), OutboxStoreError>,
    {
        let mut attempts = 0;
        loop {
            attempts += 1;
            match self.enqueue_new_attempt(
                sender,
                to_account,
                entropy,
                &mut build,
                authored,
                expected_frontier,
                content_finalization.as_ref(),
                content_provider_claim.as_ref(),
                stream_control,
                audio_control,
                message_archive.as_ref(),
                room_invite.as_ref(),
                room_join_grant.as_ref(),
                room_join_request.as_ref(),
            ) {
                Err(
                    OutboxStoreError::EnqueuePreflightChanged
                    | OutboxStoreError::MessageArchive(
                        crate::MessageArchiveStoreError::PreparedStateChanged,
                    ),
                ) if attempts < MAX_ENQUEUE_PREFLIGHT_ATTEMPTS => {}
                result => return result,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_new_attempt<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        build: &mut F,
        authored: Option<(
            AccountId,
            RelationshipEventId,
            &RelationshipLaneReduction,
            &[RelationshipDocumentRecord],
        )>,
        expected_frontier: Option<&[GovernanceOpId]>,
        content_finalization: Option<&ContentFinalizationHook<'_>>,
        content_provider_claim: Option<&ContentProviderClaimHook<'_>>,
        stream_control: Option<crate::stream_session::StreamControl<'_>>,
        audio_control: Option<crate::AudioControl<'_>>,
        message_archive: Option<&MessageArchiveHook<'_>>,
        room_invite: Option<&(
            RoomInviteEnqueueHook<'_>,
            &DeviceKeyBundle,
            &hub_core::manifest::DeviceManifest,
            &hub_core::manifest::DeviceManifest,
            u64,
        )>,
        room_join_grant: Option<&(
            RoomJoinGrantEnqueueHook<'_>,
            &DeviceKeyBundle,
            &hub_core::manifest::DeviceManifest,
            &hub_core::manifest::DeviceManifest,
            u64,
        )>,
        room_join_request: Option<&(
            RoomJoinRequestAcceptHook<'_>,
            &DeviceKeyBundle,
            &hub_core::manifest::DeviceManifest,
            &hub_core::manifest::DeviceManifest,
            u64,
        )>,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(
            OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Option<Vec<u8>>), OutboxStoreError>,
    {
        if sender.device_generation == 0 {
            return Err(OutboxStoreError::InvalidSender);
        }
        let preflight = {
            let read = self
                .store
                .database()
                .begin_read()
                .map_err(StoreError::from)?;
            crate::pairing_bootstrap::enforce_writer_selector_in_read(
                &read,
                crate::pairing_bootstrap::PairingWriterSelector {
                    account_id: sender.account_id,
                    device_id: sender.device_id,
                    device_generation: sender.device_generation,
                },
            )?;
            let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let ownerships = read
                .open_table(schema::ROOM_INVITE_DELIVERIES)
                .map_err(StoreError::from)?;
            let revisions = read
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let allocators = read
                .open_table(schema::PACKET_ALLOCATORS)
                .map_err(StoreError::from)?;
            let nonces = read
                .open_table(schema::PACKET_NONCES)
                .map_err(StoreError::from)?;
            let sequences = read
                .open_table(schema::PACKET_SEQUENCES)
                .map_err(StoreError::from)?;
            let evidence_usage = read
                .open_table(schema::PACKET_EVIDENCE_USAGE)
                .map_err(StoreError::from)?;
            let usage_table = read
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;
            let usage = usage_table
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .as_deref()
                .map(decode_usage)
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?;
            let evidence_count = evidence_usage
                .get(EVIDENCE_USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .as_deref()
                .map(decode_evidence_usage)
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet evidence usage is missing",
                ))?;
            if evidence_count >= MAX_PACKET_SEQUENCES {
                return Err(OutboxStoreError::SequenceQuotaExceeded);
            }
            let allocator_key = sender_key(sender);
            let persisted_allocator = allocators
                .get(allocator_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .as_deref()
                .map(decode_allocator)
                .transpose()?;
            validate_allocator_evidence(&sequences, &nonces, sender, persisted_allocator)?;
            if usage.count >= MAX_PENDING_DELIVERIES {
                return Err(OutboxStoreError::CountQuotaExceeded);
            }
            let delivery_id = allocate_delivery_id(&outbox, &ownerships, entropy)?;
            let packet_seq = next_packet_seq(persisted_allocator.unwrap_or(0))?;
            let mut nonce = [0_u8; 24];
            entropy.fill(&mut nonce)?;
            let allocation = OutboxAllocation {
                delivery_id,
                delivery_revision: 0,
                packet_seq,
                nonce: PacketNonce::from_bytes(nonce),
            };
            let delivery_absent = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .is_none();
            let generic_delivery_ownership_absent =
                crate::room_invite_delivery::delivery_ownership_from_table(
                    &ownerships,
                    delivery_id,
                )?
                .is_none();
            let revision_absent = revisions
                .get(revision_key(delivery_id, 0).as_slice())
                .map_err(StoreError::from)?
                .is_none();
            let sequence_absent = sequences
                .get(sequence_key(sender, packet_seq).as_slice())
                .map_err(StoreError::from)?
                .is_none();
            let nonce_absent = nonces
                .get(nonce_key(sender, allocation.nonce.as_bytes()).as_slice())
                .map_err(StoreError::from)?
                .is_none();
            if !nonce_absent {
                return Err(OutboxStoreError::NonceReuse);
            }
            if !delivery_absent
                || !generic_delivery_ownership_absent
                || !revision_absent
                || !sequence_absent
            {
                return Err(OutboxStoreError::Corrupt(
                    "outbox enqueue preflight candidate is already present",
                ));
            }
            EnqueuePreflightSnapshot {
                allocation,
                usage,
                evidence_count,
                allocator: persisted_allocator,
                delivery_absent,
                generic_delivery_ownership_absent,
                revision_absent,
                sequence_absent,
                nonce_absent,
            }
        };
        let allocation = preflight.allocation;
        let prepared_room_invite;
        let prepared_room_join_grant;
        let prepared_room_join_request;
        let (envelope, payload_source) =
            if let Some((hook, device, sender_manifest, recipient_manifest, dispatched_at_ms)) =
                room_invite
            {
                let prepared = room_invite::PreparedRoomInviteDispatch::new(
                    hook.intent,
                    device,
                    sender_manifest,
                    recipient_manifest,
                    allocation,
                    *dispatched_at_ms,
                    entropy,
                )?;
                let source = prepared.source().encode()?;
                let envelope = prepared.envelope().clone();
                prepared_room_invite = Some(prepared);
                prepared_room_join_grant = None;
                prepared_room_join_request = None;
                (envelope, Some(source))
            } else if let Some((
                hook,
                device,
                sender_manifest,
                recipient_manifest,
                dispatched_at_ms,
            )) = room_join_grant
            {
                let prepared = room_join_grant::PreparedRoomJoinGrantDispatch::new(
                    hook.intent,
                    device,
                    sender_manifest,
                    recipient_manifest,
                    allocation,
                    *dispatched_at_ms,
                    entropy,
                )?;
                let source = prepared.source().encode()?;
                let envelope = prepared.envelope().clone();
                prepared_room_invite = None;
                prepared_room_join_grant = Some(prepared);
                prepared_room_join_request = None;
                (envelope, Some(source))
            } else if let Some((
                hook,
                device,
                sender_manifest,
                recipient_manifest,
                accepted_at_ms,
            )) = room_join_request
            {
                let prepared = room_join_request::PreparedRoomJoinRequestDispatch::new(
                    hook.incoming,
                    device,
                    sender_manifest,
                    recipient_manifest,
                    allocation,
                    *accepted_at_ms,
                    entropy,
                )?;
                let source = prepared.source().encode()?;
                let envelope = prepared.envelope().clone();
                prepared_room_invite = None;
                prepared_room_join_grant = None;
                prepared_room_join_request = Some(prepared);
                (envelope, Some(source))
            } else {
                prepared_room_invite = None;
                prepared_room_join_grant = None;
                prepared_room_join_request = None;
                build(allocation, entropy)?
            };
        validate_envelope(&envelope, allocation, sender, to_account)?;
        let owner = if prepared_room_invite.is_some() {
            DeliveryOwner::RoomInvite
        } else if prepared_room_join_grant.is_some() {
            DeliveryOwner::RoomJoinGrant
        } else if prepared_room_join_request.is_some() {
            DeliveryOwner::RoomJoinRequest
        } else {
            DeliveryOwner::Generic
        };
        enforce_room_control_path(envelope.content_type.as_str(), owner)?;
        let encoded_revision = encode_revision(&encode_canonical_body(&envelope)?)?;
        let encoded_payload_source = payload_source
            .as_deref()
            .map(encode_payload_source)
            .transpose()?;
        let envelope_bytes = encoded_payload_source
            .as_ref()
            .map_or(encoded_revision.len(), |source| {
                encoded_revision.len() + source.len()
            });
        let envelope_bytes =
            u64::try_from(envelope_bytes).map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
        let next_bytes = preflight
            .usage
            .bytes
            .checked_add(envelope_bytes)
            .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
        if next_bytes > MAX_PENDING_BYTES {
            return Err(OutboxStoreError::ByteQuotaExceeded);
        }
        let prepared_message_archive = message_archive
            .map(|hook| {
                crate::message_archive::prepare_insert(
                    self.store,
                    hook.local_device,
                    sender.account_id,
                    LocalMessageDirection::Outgoing,
                    &envelope,
                    hook.plaintext,
                    hook.admitted_at_ms,
                    entropy,
                )
            })
            .transpose()?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        crate::pairing_bootstrap::enforce_writer_selector_in_write(
            &write,
            crate::pairing_bootstrap::PairingWriterSelector {
                account_id: sender.account_id,
                device_id: sender.device_id,
                device_generation: sender.device_generation,
            },
        )?;
        if let Some(expected_frontier) = expected_frontier {
            crate::governance::assert_frontier_in_write(
                &write,
                sender.account_id,
                expected_frontier,
            )?;
        }

        let delivery;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut allocators = write
                .open_table(schema::PACKET_ALLOCATORS)
                .map_err(StoreError::from)?;
            let mut nonces = write
                .open_table(schema::PACKET_NONCES)
                .map_err(StoreError::from)?;
            let mut sequences = write
                .open_table(schema::PACKET_SEQUENCES)
                .map_err(StoreError::from)?;
            let mut evidence_usage = write
                .open_table(schema::PACKET_EVIDENCE_USAGE)
                .map_err(StoreError::from)?;
            let mut usage_table = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;
            let ownerships = write
                .open_table(schema::ROOM_INVITE_DELIVERIES)
                .map_err(StoreError::from)?;

            let usage_bytes = usage_table
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let usage = usage_bytes
                .as_deref()
                .map(decode_usage)
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?;
            let evidence_count = evidence_usage
                .get(EVIDENCE_USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(OutboxStoreError::Corrupt(
                    "packet evidence usage is missing",
                ))?;
            let evidence_count = decode_evidence_usage(&evidence_count)?;
            let allocator_key = sender_key(sender);
            let allocator_bytes = allocators
                .get(allocator_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let persisted_allocator = allocator_bytes
                .as_deref()
                .map(decode_allocator)
                .transpose()?;
            validate_allocator_evidence(&sequences, &nonces, sender, persisted_allocator)?;
            if !preflight.delivery_absent
                || !preflight.generic_delivery_ownership_absent
                || !preflight.revision_absent
                || !preflight.sequence_absent
                || !preflight.nonce_absent
                || usage != preflight.usage
                || evidence_count != preflight.evidence_count
                || persisted_allocator != preflight.allocator
                || outbox
                    .get(allocation.delivery_id.as_bytes().as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                || crate::room_invite_delivery::delivery_ownership_from_table(
                    &ownerships,
                    allocation.delivery_id,
                )?
                .is_some()
                || revisions
                    .get(revision_key(allocation.delivery_id, 0).as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                || sequences
                    .get(sequence_key(sender, allocation.packet_seq).as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                || nonces
                    .get(nonce_key(sender, allocation.nonce.as_bytes()).as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
            {
                return Err(OutboxStoreError::EnqueuePreflightChanged);
            }
            drop(ownerships);
            if usage.count >= MAX_PENDING_DELIVERIES {
                return Err(OutboxStoreError::CountQuotaExceeded);
            }
            if envelope.kind == PacketKind::GENERIC {
                require_accepted_contact(&write, sender.account_id, to_account)?;
            }
            crate::pairing_bootstrap::enforce_writer_in_write(
                &write,
                crate::pairing_bootstrap::PairingWriterSelector {
                    account_id: sender.account_id,
                    device_id: sender.device_id,
                    device_generation: sender.device_generation,
                },
                envelope.sender_manifest_id,
            )?;
            let nonce_key = nonce_key(sender, envelope.nonce.as_bytes());
            let meta = DeliveryMeta {
                state: OutboxState::Pending,
                owner,
                sender,
                to_account,
                active_revision: 0,
                created_at_ms: envelope.created_at_ms,
                attempt_count: 0,
                next_retry_at_ms: envelope.created_at_ms,
                envelope_bytes,
                last_attempt_at_ms: None,
                terminal_at_ms: None,
                mailbox_copy: None,
            };
            let meta_bytes = encode_meta(meta);
            let revision_key = revision_key(allocation.delivery_id, 0);
            let allocator_value = encode_allocator(allocation.packet_seq);
            let usage_value = encode_usage(Usage {
                count: usage.count + 1,
                bytes: next_bytes,
            });
            if owner == DeliveryOwner::Generic {
                loop {
                    let claim = crate::room_invite_delivery::claim_delivery_in_write(
                        &write,
                        crate::room_invite_delivery::generic_delivery_ownership(
                            sender.account_id,
                            allocation.delivery_id,
                        ),
                    );
                    match claim {
                        Ok(()) => break,
                        Err(
                            error @ (RoomInviteDeliveryStoreError::CountQuotaExceeded
                            | RoomInviteDeliveryStoreError::ByteQuotaExceeded),
                        ) => {
                            let mut receipts = write
                                .open_table(schema::OUTBOX_RECEIPTS)
                                .map_err(StoreError::from)?;
                            let mut attempts = write
                                .open_table(schema::OUTBOX_ATTEMPTS)
                                .map_err(StoreError::from)?;
                            if !support::prune_terminal_generic_for_capacity(
                                &write,
                                &mut outbox,
                                &mut receipts,
                                &mut attempts,
                                &revisions,
                            )? {
                                return Err(error.into());
                            }
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            outbox
                .insert(
                    allocation.delivery_id.as_bytes().as_slice(),
                    meta_bytes.as_slice(),
                )
                .map_err(StoreError::from)?;
            revisions
                .insert(revision_key.as_slice(), encoded_revision.as_slice())
                .map_err(StoreError::from)?;
            if let Some(source) = encoded_payload_source.as_deref() {
                let source_key = payload_source_key(allocation.delivery_id);
                revisions
                    .insert(source_key.as_slice(), source)
                    .map_err(StoreError::from)?;
            }
            allocators
                .insert(allocator_key.as_slice(), allocator_value.as_slice())
                .map_err(StoreError::from)?;
            let nonce_evidence = encode_nonce_evidence(allocation.packet_seq, envelope.packet_id);
            nonces
                .insert(nonce_key.as_slice(), nonce_evidence.as_slice())
                .map_err(StoreError::from)?;
            let sequence_key = sequence_key(sender, allocation.packet_seq);
            let sequence_evidence =
                encode_sequence_evidence(envelope.nonce.as_bytes(), envelope.packet_id);
            sequences
                .insert(sequence_key.as_slice(), sequence_evidence.as_slice())
                .map_err(StoreError::from)?;
            let evidence_usage_value = encode_evidence_usage(evidence_count + 1);
            evidence_usage
                .insert(EVIDENCE_USAGE_KEY, evidence_usage_value.as_slice())
                .map_err(StoreError::from)?;
            usage_table
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                mailbox_copy: meta.mailbox_copy,
            };
        }
        if let Some(prepared) = prepared_message_archive.as_ref() {
            crate::message_archive::apply_prepared_in_write_default(&write, prepared)?;
        }
        if let (Some((hook, ..)), Some(prepared)) = (room_invite, prepared_room_invite.as_ref()) {
            crate::hub_card::assert_current_descriptor_in_write(
                &write,
                &hook.recipient_descriptor,
            )?;
            crate::RoomCoreRepository::assert_outgoing_invite_dispatch_in_write(
                &write,
                hook.expected_room_revision,
                hook.candidate,
                sender.account_id,
                hook.authority_guards,
                hook.intent,
            )?;
            room_invite::bind_in_write(&write, prepared)?;
        }
        if let (Some((hook, ..)), Some(prepared)) =
            (room_join_grant, prepared_room_join_grant.as_ref())
        {
            crate::hub_card::assert_current_descriptor_in_write(
                &write,
                &hook.recipient_descriptor,
            )?;
            room_join_grant::bind_in_write(&write, prepared)?;
        }
        if let (Some((hook, ..)), Some(prepared)) =
            (room_join_request, prepared_room_join_request.as_ref())
        {
            crate::hub_card::assert_current_descriptor_in_write(
                &write,
                &hook.recipient_descriptor,
            )?;
            room_join_request::bind_acceptance_in_write(&write, prepared)?;
        }
        crate::activity_publication::insert_outgoing_in_write(&write, &delivery.envelope)?;
        if let Some((local_account, target_event_id, verified_lane, records)) = authored {
            crate::relationship::publish_authored_relationship_in_write(
                &write,
                local_account,
                target_event_id,
                verified_lane,
                records,
            )?;
        }
        if let Some(finalization) = content_finalization {
            crate::content_meta::complete_finalization_in_write(
                &write,
                finalization.expected_revision,
                finalization.lease_token,
                finalization.published,
                delivery.envelope.delivery_id,
                finalization.now_ms,
            )?;
        }
        if let Some(provider) = content_provider_claim {
            crate::content_provider_store::apply_contact_claim_exact_in_write(
                &write,
                provider.local_account_id,
                provider.expected_revision,
                provider.provider_governance,
                provider.provider_authority_guard,
                provider.claim.clone(),
                provider.now_ms,
            )?;
        }
        if let Some(control) = stream_control {
            crate::stream_session::record_control_in_write(
                &write,
                sender.account_id,
                &delivery.envelope,
                control,
            )?;
        }
        if let Some(control) = audio_control {
            crate::audio_session::record_control_in_write(
                &write,
                sender.account_id,
                &delivery.envelope,
                control,
            )?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(delivery)
    }

    pub fn refresh_room_join_request<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        sender_manifest: &hub_core::manifest::DeviceManifest,
        expected_sender_frontier: &[GovernanceOpId],
        incoming_identity: &crate::RoomInviteDeliveryRecord,
        entropy: &mut E,
    ) -> Result<RoomJoinRequestRefreshOutcome, OutboxStoreError> {
        let current = self.revalidate_existing_room_join_request(
            device,
            sender_manifest,
            expected_sender_frontier,
            incoming_identity,
        )?;
        let durable_incoming = self
            .store
            .room_invite_deliveries()
            .get(
                incoming_identity.local_account_id,
                incoming_identity.invite.room_id,
                incoming_identity.invite.invite_operation_id,
            )?
            .ok_or(crate::RoomInviteDeliveryStoreError::IntentNotFound)?;
        let (recipient, recipient_descriptor) = self
            .store
            .hub_cards()
            .current_with_descriptor(incoming_identity.invite.inviter_account_id)?;
        let recipient = recipient.ok_or(OutboxStoreError::RecipientHubCardMissing)?;
        let current_delivery = current
            .pending_delivery
            .ok_or(OutboxStoreError::NotPending)?;
        if current_delivery.mailbox_copy.is_some() {
            return Err(OutboxStoreError::MailboxCopyRetirementRequired);
        }
        if current_delivery.envelope.sender_manifest_id == sender_manifest.manifest_id
            && current_delivery.envelope.recipient_manifest_id == recipient.manifest().manifest_id
        {
            return Ok(RoomJoinRequestRefreshOutcome::NoChange(current_delivery));
        }
        let request = current.outcome.request;
        let accepted_at_ms = current_delivery.envelope.created_at_ms;
        let hook = RoomJoinRequestRefreshHook {
            incoming: &durable_incoming,
            request: &request,
            device,
            recipient_descriptor,
        };
        let delivery = self.refresh_revision_inner(
            current_delivery.envelope.delivery_id,
            Some(expected_sender_frontier),
            Some(hook),
            None,
            entropy,
            |allocation, entropy| {
                let plaintext = encode_canonical_body(&request)?;
                let envelope = hub_crypto::encrypt_packet_with_nonce(
                    device,
                    sender_manifest,
                    recipient.manifest(),
                    hub_crypto::PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: accepted_at_ms,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: hub_core::wire::ContentType::new(
                            ROOM_JOIN_REQUEST_CONTENT_TYPE.to_owned(),
                        )
                        .map_err(|_| crate::RoomInviteDeliveryStoreError::InvalidRecord)?,
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &plaintext,
                    entropy,
                )?;
                Ok((envelope, None, None))
            },
        )?;
        Ok(RoomJoinRequestRefreshOutcome::Refreshed(delivery))
    }

    pub fn payload_source(
        &self,
        delivery_id: DeliveryId,
    ) -> Result<Option<Vec<u8>>, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let Some(meta) = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
        else {
            return Ok(None);
        };
        if decode_meta(meta.value())?.state != OutboxState::Pending {
            return Ok(None);
        }
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let key = payload_source_key(delivery_id);
        revisions
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_payload_source(value.value()).map(ToOwned::to_owned))
            .transpose()
    }

    pub fn refresh_revision<E, F>(
        &self,
        delivery_id: DeliveryId,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.refresh_revision_inner(
            delivery_id,
            None,
            None,
            None,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None, None))
                    .map_err(Into::into)
            },
        )
    }

    pub fn refresh_revision_at_governance_frontier<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: &[GovernanceOpId],
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.refresh_revision_inner(
            delivery_id,
            Some(expected_frontier),
            None,
            None,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None, None))
                    .map_err(Into::into)
            },
        )
    }

    pub fn refresh_revision_with_payload_source_at_governance_frontier<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: &[GovernanceOpId],
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.refresh_revision_inner(
            delivery_id,
            Some(expected_frontier),
            None,
            None,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source), None))
            },
        )
    }

    pub fn refresh_content_offer_revision_at_governance_frontier<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: &[GovernanceOpId],
        now_ms: u64,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(
            OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Vec<u8>, ContentOffer), OutboxStoreError>,
    {
        self.refresh_revision_inner(
            delivery_id,
            Some(expected_frontier),
            None,
            None,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source, offer)| {
                    (envelope, Some(source), Some((offer, now_ms)))
                })
            },
        )
    }

    fn refresh_revision_inner<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: Option<&[GovernanceOpId]>,
        room_join_request: Option<RoomJoinRequestRefreshHook<'_>>,
        room_join_grant: Option<RoomJoinGrantRefreshHook<'_>>,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(
            OutboxAllocation,
            &mut E,
        ) -> Result<
            (PacketEnvelope, Option<Vec<u8>>, Option<(ContentOffer, u64)>),
            OutboxStoreError,
        >,
    {
        if room_join_request.is_some() && room_join_grant.is_some() {
            return Err(OutboxStoreError::Corrupt(
                "outbox refresh has multiple typed room control owners",
            ));
        }
        let write = durable_write(self.store.database())?;
        let delivery;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut allocators = write
                .open_table(schema::PACKET_ALLOCATORS)
                .map_err(StoreError::from)?;
            let mut nonces = write
                .open_table(schema::PACKET_NONCES)
                .map_err(StoreError::from)?;
            let mut sequences = write
                .open_table(schema::PACKET_SEQUENCES)
                .map_err(StoreError::from)?;
            let mut evidence_usage = write
                .open_table(schema::PACKET_EVIDENCE_USAGE)
                .map_err(StoreError::from)?;
            let mut usage_table = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;

            let meta_bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&meta_bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            if meta.mailbox_copy.is_some() {
                return Err(OutboxStoreError::MailboxCopyRetirementRequired);
            }
            let active_revision_key = revision_key(delivery_id, meta.active_revision);
            let current_envelope = revisions
                .get(active_revision_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "active outbox revision is missing",
                ))?
                .value()
                .to_vec();
            let current_envelope = decode_revision(&current_envelope)?;
            validate_envelope(
                &current_envelope,
                OutboxAllocation {
                    delivery_id,
                    delivery_revision: meta.active_revision,
                    packet_seq: current_envelope.packet_seq,
                    nonce: current_envelope.nonce,
                },
                meta.sender,
                meta.to_account,
            )
            .map_err(|_| OutboxStoreError::Corrupt("stored envelope identity is invalid"))?;
            if room_join_request.is_some() {
                room_join_request::assert_refresh_source_in_write(
                    &write,
                    meta,
                    &current_envelope,
                    room_join_request.as_ref().expect("checked"),
                )?;
            } else if room_join_grant.is_some() {
                room_join_grant::assert_refresh_source_in_write(
                    &write,
                    meta,
                    &current_envelope,
                    room_join_grant.as_ref().expect("checked"),
                )?;
            } else {
                room_invite::assert_generic_mutation_allowed_in_write(
                    &write,
                    meta,
                    &current_envelope,
                )?;
                room_join_request::assert_generic_mutation_allowed_in_write(
                    &write,
                    meta,
                    &current_envelope,
                )?;
                room_join_grant::assert_generic_mutation_allowed_in_write(
                    &write,
                    meta,
                    &current_envelope,
                )?;
                enforce_generic_mutation_content_type(current_envelope.content_type.as_str())?;
            }
            let writer = crate::pairing_bootstrap::PairingWriterSelector {
                account_id: meta.sender.account_id,
                device_id: meta.sender.device_id,
                device_generation: meta.sender.device_generation,
            };
            crate::pairing_bootstrap::enforce_writer_selector_in_write(&write, writer)?;
            if let Some(expected_frontier) = expected_frontier {
                crate::governance::assert_frontier_in_write(
                    &write,
                    meta.sender.account_id,
                    expected_frontier,
                )?;
            }
            let next_revision = meta
                .active_revision
                .checked_add(1)
                .filter(|revision| *revision < MAX_REVISIONS_PER_DELIVERY)
                .ok_or(OutboxStoreError::RevisionQuotaExceeded)?;
            let revision_key = revision_key(delivery_id, next_revision);
            if revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(OutboxStoreError::Corrupt(
                    "next outbox revision already exists",
                ));
            }
            let usage_bytes = usage_table
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?
                .value()
                .to_vec();
            let usage = decode_usage(&usage_bytes)?;
            let evidence_bytes = evidence_usage
                .get(EVIDENCE_USAGE_KEY)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet evidence usage is missing",
                ))?
                .value()
                .to_vec();
            let evidence_count = decode_evidence_usage(&evidence_bytes)?;
            if evidence_count >= MAX_PACKET_SEQUENCES {
                return Err(OutboxStoreError::SequenceQuotaExceeded);
            }
            let allocator_key = sender_key(meta.sender);
            let allocator_bytes = allocators
                .get(allocator_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet allocator is missing for pending delivery",
                ))?
                .value()
                .to_vec();
            let last_seq = decode_allocator(&allocator_bytes)?;
            validate_allocator_evidence(&sequences, &nonces, meta.sender, Some(last_seq))?;
            let packet_seq = next_packet_seq(last_seq)?;
            let mut nonce = [0_u8; 24];
            entropy.fill(&mut nonce)?;
            let allocation = OutboxAllocation {
                delivery_id,
                delivery_revision: next_revision,
                packet_seq,
                nonce: PacketNonce::from_bytes(nonce),
            };
            let (envelope, replacement_source, replacement_offer) = build(allocation, entropy)?;
            validate_envelope(&envelope, allocation, meta.sender, meta.to_account)?;
            if room_join_request.is_some() {
                enforce_room_control_path(
                    envelope.content_type.as_str(),
                    DeliveryOwner::RoomJoinRequest,
                )?;
            } else if room_join_grant.is_some() {
                enforce_room_control_path(
                    envelope.content_type.as_str(),
                    DeliveryOwner::RoomJoinGrant,
                )?;
            } else {
                enforce_generic_mutation_content_type(envelope.content_type.as_str())?;
            }
            if envelope.kind != current_envelope.kind {
                return Err(OutboxStoreError::PacketKindChanged);
            }
            if current_envelope.kind == PacketKind::GENERIC {
                require_accepted_contact(&write, meta.sender.account_id, meta.to_account)?;
            }
            if replacement_offer.as_ref().is_some_and(|(offer, _)| {
                envelope.kind != PacketKind::GENERIC
                    || envelope.payload_class != PayloadClass::CONTENT_REF
                    || envelope.content_type.as_str() != CONTENT_OFFER_CONTENT_TYPE
                    || envelope.to_account != offer.recipient_account
                    || envelope.recipient_manifest_id != offer.recipient_manifest_id
            }) {
                return Err(OutboxStoreError::EnvelopeMismatch);
            }
            crate::pairing_bootstrap::enforce_writer_in_write(
                &write,
                writer,
                envelope.sender_manifest_id,
            )?;
            if let Some(hook) = room_join_request.as_ref() {
                crate::hub_card::assert_current_descriptor_in_write(
                    &write,
                    &hook.recipient_descriptor,
                )?;
                let dispatch = {
                    let lifecycle = write
                        .open_table(schema::ROOM_INVITE_DELIVERIES)
                        .map_err(StoreError::from)?;
                    room_join_request::load_by_identity(
                        &lifecycle,
                        hook.incoming.local_account_id,
                        hook.incoming.invite.room_id,
                        hook.incoming.invite.invite_operation_id,
                    )?
                    .ok_or(crate::RoomInviteDeliveryStoreError::Conflict)?
                };
                let source = revisions
                    .get(payload_source_key(delivery_id).as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| decode_payload_source(value.value()).map(ToOwned::to_owned))
                    .transpose()?
                    .ok_or(OutboxStoreError::Corrupt(
                        "room join request sealed source is missing",
                    ))?;
                let source = hub_crypto::SealedOutboxPayload::decode(&source)?;
                let refreshed = room_join_request::append_refreshed_binding_in_write(
                    &write,
                    hook.incoming,
                    &dispatch,
                    OutgoingRoomJoinRequestRevisionBinding {
                        revision: next_revision,
                        packet_id: envelope.packet_id,
                        recipient_manifest_id: envelope.recipient_manifest_id,
                        plaintext_commitment: *source.plaintext_commitment(),
                    },
                )?;
                if refreshed.revisions.last().is_none_or(|binding| {
                    binding.revision != next_revision || binding.packet_id != envelope.packet_id
                }) {
                    return Err(crate::RoomInviteDeliveryStoreError::Conflict.into());
                }
            } else if let Some(hook) = room_join_grant.as_ref() {
                crate::hub_card::assert_current_descriptor_in_write(
                    &write,
                    &hook.recipient_descriptor,
                )?;
                let dispatch = {
                    let lifecycle = write
                        .open_table(schema::ROOM_INVITE_DELIVERIES)
                        .map_err(StoreError::from)?;
                    room_join_grant::load_by_identity(
                        &lifecycle,
                        hook.intent.local_account_id,
                        hook.intent.grant.bootstrap_membership.room_id,
                        hook.intent
                            .grant
                            .bootstrap_membership
                            .membership_witness
                            .operation_id,
                    )?
                    .ok_or(crate::RoomJoinGrantStoreError::Conflict)?
                };
                let source = revisions
                    .get(payload_source_key(delivery_id).as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| decode_payload_source(value.value()).map(ToOwned::to_owned))
                    .transpose()?
                    .ok_or(OutboxStoreError::Corrupt(
                        "room join grant sealed source is missing",
                    ))?;
                let source = hub_crypto::SealedOutboxPayload::decode(&source)?;
                let refreshed = room_join_grant::append_refreshed_binding_in_write(
                    &write,
                    &dispatch,
                    &envelope,
                    OutgoingRoomJoinGrantRevisionBinding {
                        revision: next_revision,
                        packet_id: envelope.packet_id,
                        recipient_manifest_id: envelope.recipient_manifest_id,
                        plaintext_commitment: *source.plaintext_commitment(),
                    },
                )?;
                if refreshed.revisions.last().is_none_or(|binding| {
                    binding.revision != next_revision || binding.packet_id != envelope.packet_id
                }) {
                    return Err(crate::RoomJoinGrantStoreError::Conflict.into());
                }
            }
            let encoded_revision = encode_revision(&encode_canonical_body(&envelope)?)?;
            let revision_bytes = u64::try_from(encoded_revision.len())
                .map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
            let source_key = payload_source_key(delivery_id);
            let old_source_bytes = revisions
                .get(source_key.as_slice())
                .map_err(StoreError::from)?
                .map(|source| {
                    decode_payload_source(source.value())?;
                    u64::try_from(source.value().len())
                        .map_err(|_| OutboxStoreError::Corrupt("payload source size overflow"))
                })
                .transpose()?
                .unwrap_or(0);
            let encoded_replacement_source = replacement_source
                .as_deref()
                .map(encode_payload_source)
                .transpose()?;
            let replacement_source_bytes = encoded_replacement_source
                .as_ref()
                .map(|source| {
                    u64::try_from(source.len()).map_err(|_| OutboxStoreError::ByteQuotaExceeded)
                })
                .transpose()?
                .unwrap_or(old_source_bytes);
            let next_bytes = usage
                .bytes
                .checked_sub(old_source_bytes)
                .ok_or(OutboxStoreError::Corrupt(
                    "outbox usage is smaller than payload source",
                ))?
                .checked_add(revision_bytes)
                .and_then(|bytes| bytes.checked_add(replacement_source_bytes))
                .filter(|bytes| *bytes <= MAX_PENDING_BYTES)
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            let nonce_key = nonce_key(meta.sender, envelope.nonce.as_bytes());
            if nonces
                .get(nonce_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(OutboxStoreError::NonceReuse);
            }
            revisions
                .insert(revision_key.as_slice(), encoded_revision.as_slice())
                .map_err(StoreError::from)?;
            if let Some(source) = encoded_replacement_source.as_deref() {
                revisions
                    .insert(source_key.as_slice(), source)
                    .map_err(StoreError::from)?;
            }
            let allocator_value = encode_allocator(packet_seq);
            allocators
                .insert(allocator_key.as_slice(), allocator_value.as_slice())
                .map_err(StoreError::from)?;
            let nonce_value = encode_nonce_evidence(packet_seq, envelope.packet_id);
            nonces
                .insert(nonce_key.as_slice(), nonce_value.as_slice())
                .map_err(StoreError::from)?;
            let sequence_key = sequence_key(meta.sender, packet_seq);
            let sequence_value =
                encode_sequence_evidence(envelope.nonce.as_bytes(), envelope.packet_id);
            sequences
                .insert(sequence_key.as_slice(), sequence_value.as_slice())
                .map_err(StoreError::from)?;
            let evidence_value = encode_evidence_usage(evidence_count + 1);
            evidence_usage
                .insert(EVIDENCE_USAGE_KEY, evidence_value.as_slice())
                .map_err(StoreError::from)?;
            let usage_value = encode_usage(Usage {
                count: usage.count,
                bytes: next_bytes,
            });
            usage_table
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            meta.active_revision = next_revision;
            meta.next_retry_at_ms = envelope.created_at_ms;
            meta.envelope_bytes = meta
                .envelope_bytes
                .checked_sub(old_source_bytes)
                .ok_or(OutboxStoreError::Corrupt(
                    "delivery size is smaller than payload source",
                ))?
                .checked_add(revision_bytes)
                .and_then(|bytes| bytes.checked_add(replacement_source_bytes))
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            let meta_value = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), meta_value.as_slice())
                .map_err(StoreError::from)?;
            if let Some((offer, now_ms)) = replacement_offer {
                crate::content_meta::replace_outgoing_offer_in_write(&write, &offer, now_ms)?;
            }
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                mailbox_copy: meta.mailbox_copy,
            };
        }
        crate::activity_publication::insert_outgoing_in_write(&write, &delivery.envelope)?;
        write.commit().map_err(StoreError::from)?;
        Ok(delivery)
    }

    pub fn get(&self, delivery_id: DeliveryId) -> Result<Option<OutboxDelivery>, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let sequences = read
            .open_table(schema::PACKET_SEQUENCES)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let meta_bytes = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let Some(meta) = meta_bytes.as_deref().map(decode_meta).transpose()? else {
            return Ok(None);
        };
        if meta.state != OutboxState::Pending {
            return Ok(None);
        }
        let key = revision_key(delivery_id, meta.active_revision);
        let revision = revisions
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "active outbox revision is missing",
            ))?;
        let envelope = decode_revision(revision.value())?;
        validate_envelope(
            &envelope,
            OutboxAllocation {
                delivery_id,
                delivery_revision: meta.active_revision,
                packet_seq: envelope.packet_seq,
                nonce: envelope.nonce,
            },
            meta.sender,
            meta.to_account,
        )
        .map_err(|_| OutboxStoreError::Corrupt("stored envelope identity is invalid"))?;
        let sequence_key = sequence_key(meta.sender, envelope.packet_seq);
        let sequence = sequences
            .get(sequence_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "outbox packet sequence evidence is missing",
            ))?;
        if decode_sequence_evidence(sequence.value())?
            != (*envelope.nonce.as_bytes(), envelope.packet_id)
        {
            return Err(OutboxStoreError::Corrupt(
                "outbox packet sequence evidence is inconsistent",
            ));
        }
        let nonce_key = nonce_key(meta.sender, envelope.nonce.as_bytes());
        let nonce = nonces
            .get(nonce_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "outbox packet nonce evidence is missing",
            ))?;
        if decode_nonce_evidence(nonce.value())? != (envelope.packet_seq, envelope.packet_id) {
            return Err(OutboxStoreError::Corrupt(
                "outbox packet nonce evidence is inconsistent",
            ));
        }
        Ok(Some(OutboxDelivery {
            state: meta.state,
            envelope,
            attempt_count: meta.attempt_count,
            next_retry_at_ms: meta.next_retry_at_ms,
            mailbox_copy: meta.mailbox_copy,
        }))
    }

    pub fn require_pending_generic_delivery_for_route(
        &self,
        local_account_id: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<OutboxDelivery, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let sequences = read
            .open_table(schema::PACKET_SEQUENCES)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let lifecycle = read
            .open_table(schema::ROOM_INVITE_DELIVERIES)
            .map_err(StoreError::from)?;
        let (meta, delivery) = require_pending_delivery_for_route_in_read(
            &outbox,
            &revisions,
            &sequences,
            &nonces,
            local_account_id,
            peer_account_id,
            delivery_id,
        )?;
        if meta.owner != DeliveryOwner::Generic {
            return Err(OutboxStoreError::TypedRoomControlRequired);
        }
        if is_reserved_room_control(delivery.envelope.content_type.as_str()) {
            return Err(OutboxStoreError::Corrupt(
                "generic delivery has reserved room control content",
            ));
        }
        room_invite::assert_no_dispatch_by_delivery_in_read(
            &lifecycle,
            local_account_id,
            delivery_id,
        )?;
        room_join_request::assert_no_dispatch_by_delivery_in_read(
            &lifecycle,
            local_account_id,
            delivery_id,
        )?;
        room_join_grant::assert_no_dispatch_by_delivery_in_read(
            &lifecycle,
            local_account_id,
            delivery_id,
        )?;
        Ok(delivery)
    }

    pub fn require_pending_room_invite_delivery_for_route(
        &self,
        local_account_id: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<PendingRoomInviteDelivery, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let sequences = read
            .open_table(schema::PACKET_SEQUENCES)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let lifecycle = read
            .open_table(schema::ROOM_INVITE_DELIVERIES)
            .map_err(StoreError::from)?;
        let (meta, delivery) = require_pending_delivery_for_route_in_read(
            &outbox,
            &revisions,
            &sequences,
            &nonces,
            local_account_id,
            peer_account_id,
            delivery_id,
        )?;
        room_invite::require_pending_delivery_in_read(
            &lifecycle,
            meta,
            delivery,
            local_account_id,
            peer_account_id,
        )
    }

    pub fn require_pending_room_join_request_delivery_for_route(
        &self,
        local_account_id: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<PendingRoomJoinRequestDelivery, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let sequences = read
            .open_table(schema::PACKET_SEQUENCES)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let lifecycle = read
            .open_table(schema::ROOM_INVITE_DELIVERIES)
            .map_err(StoreError::from)?;
        let (meta, delivery) = require_pending_delivery_for_route_in_read(
            &outbox,
            &revisions,
            &sequences,
            &nonces,
            local_account_id,
            peer_account_id,
            delivery_id,
        )?;
        room_join_request::require_pending_delivery_in_read(
            &lifecycle,
            meta,
            delivery,
            local_account_id,
            peer_account_id,
        )
    }

    pub fn require_pending_room_join_grant_delivery_for_route(
        &self,
        local_account_id: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<PendingRoomJoinGrantDelivery, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let sequences = read
            .open_table(schema::PACKET_SEQUENCES)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let (meta, delivery) = require_pending_delivery_for_route_in_read(
            &outbox,
            &revisions,
            &sequences,
            &nonces,
            local_account_id,
            peer_account_id,
            delivery_id,
        )?;
        room_join_grant::require_pending_delivery_in_read(
            &read,
            meta,
            delivery,
            local_account_id,
            peer_account_id,
        )
    }

    pub fn status(
        &self,
        delivery_id: DeliveryId,
    ) -> Result<Option<OutboxStatus>, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        Ok(meta
            .as_deref()
            .map(decode_meta)
            .transpose()?
            .map(|meta| OutboxStatus {
                state: meta.state,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: meta.terminal_at_ms,
            }))
    }

    pub fn archived_received_receipt_identity(
        &self,
        delivery_id: DeliveryId,
    ) -> Result<Option<OutboxReceivedReceiptIdentity>, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let Some(meta) = meta.as_deref().map(decode_meta).transpose()? else {
            return Ok(None);
        };
        if meta.state != OutboxState::Delivered {
            return Ok(None);
        }

        let receipts = read
            .open_table(schema::OUTBOX_RECEIPTS)
            .map_err(StoreError::from)?;
        let mut start = [0_u8; 52];
        start[..16].copy_from_slice(delivery_id.as_bytes());
        let mut end = [0xff_u8; 52];
        end[..16].copy_from_slice(delivery_id.as_bytes());
        let mut archived = None;
        for entry in receipts
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            let key: [u8; 52] = key
                .value()
                .try_into()
                .map_err(|_| OutboxStoreError::Corrupt("receipt archive key is invalid"))?;
            let receipt: Receipt = decode_canonical_body(value.value())
                .map_err(|_| OutboxStoreError::Corrupt("receipt archive is not canonical"))?;
            let unsigned = &receipt.unsigned;
            if unsigned.status != ReceiptStatus::RECEIVED
                || unsigned.delivery_id != delivery_id
                || unsigned.delivery_revision > meta.active_revision
                || unsigned.sender_account != meta.sender.account_id
                || unsigned.receiver_account != meta.to_account
                || key[16..20] != unsigned.delivery_revision.to_be_bytes()
                || key[20..] != *unsigned.packet_id.as_bytes()
            {
                return Err(OutboxStoreError::Corrupt(
                    "receipt archive does not match delivery metadata",
                ));
            }
            if archived
                .replace(OutboxReceivedReceiptIdentity {
                    delivery_revision: unsigned.delivery_revision,
                    packet_id: unsigned.packet_id,
                })
                .is_some()
            {
                return Err(OutboxStoreError::Corrupt(
                    "terminal delivery receipt archive count is invalid",
                ));
            }
        }
        archived
            .ok_or(OutboxStoreError::Corrupt(
                "terminal delivery receipt archive count is invalid",
            ))
            .map(Some)
    }

    pub fn record_attempt(
        &self,
        delivery_id: DeliveryId,
        attempted_at_ms: u64,
        next_retry_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        if next_retry_at_ms < attempted_at_ms {
            return Err(OutboxStoreError::InvalidRetrySchedule);
        }
        let write = durable_write(self.store.database())?;
        let status;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut attempts = write
                .open_table(schema::OUTBOX_ATTEMPTS)
                .map_err(StoreError::from)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            meta.attempt_count = meta
                .attempt_count
                .checked_add(1)
                .ok_or(OutboxStoreError::AttemptCountExhausted)?;
            meta.next_retry_at_ms = next_retry_at_ms;
            meta.last_attempt_at_ms = Some(attempted_at_ms);
            let current_attempt_key = attempt_key(delivery_id, meta.attempt_count);
            let attempt_value = encode_attempt(attempted_at_ms, next_retry_at_ms);
            attempts
                .insert(current_attempt_key.as_slice(), attempt_value.as_slice())
                .map_err(StoreError::from)?;
            if meta.attempt_count > MAX_ATTEMPTS_PER_DELIVERY {
                let expired_key =
                    attempt_key(delivery_id, meta.attempt_count - MAX_ATTEMPTS_PER_DELIVERY);
                attempts
                    .remove(expired_key.as_slice())
                    .map_err(StoreError::from)?
                    .ok_or(OutboxStoreError::Corrupt(
                        "outbox retained attempt history has a gap",
                    ))?;
            }
            let encoded = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
            status = OutboxStatus {
                state: meta.state,
                attempt_count: meta.attempt_count,
                next_retry_at_ms,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: None,
            };
        }
        write.commit().map_err(StoreError::from)?;
        Ok(status)
    }

    pub fn record_mailbox_acknowledgement(
        &self,
        delivery_id: DeliveryId,
        copy: OutboxMailboxCopyState,
    ) -> Result<OutboxMailboxCopyState, OutboxStoreError> {
        if copy.requested_copy_expires_at_ms <= copy.acknowledged_at_ms {
            return Err(OutboxStoreError::InvalidMailboxCopy);
        }
        let write = durable_write(self.store.database())?;
        let selected;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            if copy.delivery_revision != meta.active_revision {
                return Err(OutboxStoreError::MailboxCopyMismatch);
            }
            selected = meta.mailbox_copy.map_or(copy, |current| {
                let same_route = current.delivery_revision == copy.delivery_revision
                    && current.mailbox_endpoint_id == copy.mailbox_endpoint_id
                    && current.mailbox_inbox_id == copy.mailbox_inbox_id
                    && current.submission_capability_id == copy.submission_capability_id;
                if same_route {
                    OutboxMailboxCopyState {
                        acknowledged_at_ms: current.acknowledged_at_ms.max(copy.acknowledged_at_ms),
                        requested_copy_expires_at_ms: current
                            .requested_copy_expires_at_ms
                            .max(copy.requested_copy_expires_at_ms),
                        ..current
                    }
                } else {
                    copy
                }
            });
            meta.mailbox_copy = Some(selected);
            let encoded = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(selected)
    }

    pub fn clear_mailbox_copy_if_matches(
        &self,
        delivery_id: DeliveryId,
        expected_packet_id: PacketId,
        expected_copy: OutboxMailboxCopyState,
    ) -> Result<(), OutboxStoreError> {
        let write = durable_write(self.store.database())?;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            if expected_copy.delivery_revision != meta.active_revision
                || meta.mailbox_copy != Some(expected_copy)
            {
                return Err(OutboxStoreError::MailboxCopyMismatch);
            }
            let key = revision_key(delivery_id, meta.active_revision);
            let revision = revisions
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "active outbox revision is missing",
                ))?;
            if decode_revision(revision.value())?.packet_id != expected_packet_id {
                return Err(OutboxStoreError::MailboxCopyMismatch);
            }
            meta.mailbox_copy = None;
            let encoded = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn attempt_history(
        &self,
        delivery_id: DeliveryId,
        limit: usize,
    ) -> Result<Vec<OutboxAttempt>, OutboxStoreError> {
        if limit > MAX_ATTEMPT_QUERY {
            return Err(OutboxStoreError::InvalidAttemptLimit);
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::DeliveryNotFound)
            .and_then(|value| decode_meta(value.value()))?;
        let attempts = read
            .open_table(schema::OUTBOX_ATTEMPTS)
            .map_err(StoreError::from)?;
        let retained_start = meta
            .attempt_count
            .saturating_sub(MAX_ATTEMPTS_PER_DELIVERY - 1)
            .max(1);
        let requested_start = meta
            .attempt_count
            .saturating_sub(u32::try_from(limit).expect("bounded limit") - 1)
            .max(retained_start);
        let mut history = Vec::with_capacity(limit.min(meta.attempt_count as usize));
        for attempt_number in (requested_start..=meta.attempt_count).rev() {
            let key = attempt_key(delivery_id, attempt_number);
            let value = attempts
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "outbox retained attempt history has a gap",
                ))?;
            let (attempted_at_ms, next_retry_at_ms) = decode_attempt(value.value())?;
            history.push(OutboxAttempt {
                attempt_number,
                attempted_at_ms,
                next_retry_at_ms,
            });
        }
        Ok(history)
    }

    pub fn cancel(
        &self,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.transition_terminal(delivery_id, OutboxState::Cancelled, cancelled_at_ms, false)
    }

    pub fn expire(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.transition_terminal(delivery_id, OutboxState::Expired, now_ms, true)
    }

    pub fn dead_letter(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.transition_terminal(delivery_id, OutboxState::DeadLetter, now_ms, true)
    }

    pub fn pending_due(
        &self,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.pending_due_inner(now_ms, limit, None, None, None)
    }

    pub fn pending_due_for_peer(
        &self,
        now_ms: u64,
        peer_account: AccountId,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.pending_due_inner(now_ms, limit, None, Some(peer_account), None)
    }

    pub fn pending_due_for_route(
        &self,
        now_ms: u64,
        local_account: AccountId,
        peer_account: AccountId,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.pending_due_inner(now_ms, limit, Some(local_account), Some(peer_account), None)
    }

    pub fn pending_generic_due_for_route(
        &self,
        now_ms: u64,
        local_account: AccountId,
        peer_account: AccountId,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.pending_due_inner(
            now_ms,
            limit,
            Some(local_account),
            Some(peer_account),
            Some(DeliveryOwner::Generic),
        )
    }

    fn pending_due_inner(
        &self,
        now_ms: u64,
        limit: usize,
        local_account: Option<AccountId>,
        peer_account: Option<AccountId>,
        owner_filter: Option<DeliveryOwner>,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        if limit == 0 || limit > 100 {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let mut due = Vec::with_capacity(limit);
        for entry in outbox.iter().map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            let meta = decode_meta(value.value())?;
            if meta.state != OutboxState::Pending || meta.next_retry_at_ms > now_ms {
                continue;
            }
            if !matches_owner_filter(meta.owner, owner_filter) {
                continue;
            }
            let delivery_id = DeliveryId::from_bytes(
                key.value()
                    .try_into()
                    .map_err(|_| OutboxStoreError::Corrupt("outbox key length is invalid"))?,
            );
            let revision_key = revision_key(delivery_id, meta.active_revision);
            let envelope = revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "active outbox revision is missing",
                ))?;
            let envelope = decode_revision(envelope.value())?;
            if local_account.is_some_and(|local_account| envelope.from_account != local_account)
                || peer_account.is_some_and(|peer_account| envelope.to_account != peer_account)
            {
                continue;
            }
            due.push(OutboxDelivery {
                state: meta.state,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                mailbox_copy: meta.mailbox_copy,
            });
            if due.len() == limit {
                break;
            }
        }
        Ok(due)
    }

    pub fn apply_receipt(
        &self,
        verified: VerifiedReceipt,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        Ok(self
            .apply_receipt_with_outcome(verified, authority_guard, observed_at_ms)?
            .status())
    }

    pub fn apply_receipt_with_historical_authority(
        &self,
        verified: VerifiedReceipt,
        historical_manifest: &DeviceManifest,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        Ok(self
            .apply_receipt_with_historical_authority_with_outcome(
                verified,
                historical_manifest,
                observed_at_ms,
            )?
            .status())
    }

    pub fn apply_receipt_with_historical_authority_with_outcome(
        &self,
        verified: VerifiedReceipt,
        historical_manifest: &DeviceManifest,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
        self.apply_receipt_in_write_transaction(
            verified,
            ReceiptSettlementAuthority::Historical(historical_manifest),
            observed_at_ms,
            false,
        )
    }

    pub fn apply_direct_receipt_attempt_with_historical_authority_with_outcome(
        &self,
        verified: VerifiedReceipt,
        historical_manifest: &DeviceManifest,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
        self.apply_receipt_in_write_transaction(
            verified,
            ReceiptSettlementAuthority::Historical(historical_manifest),
            observed_at_ms,
            true,
        )
    }

    pub fn apply_receipt_with_outcome(
        &self,
        verified: VerifiedReceipt,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
        self.apply_receipt_in_write_transaction(
            verified,
            ReceiptSettlementAuthority::Current(authority_guard),
            observed_at_ms,
            false,
        )
    }

    fn apply_receipt_in_write_transaction(
        &self,
        verified: VerifiedReceipt,
        authority: ReceiptSettlementAuthority<'_>,
        observed_at_ms: u64,
        record_direct_attempt: bool,
    ) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
        let receipt = verified.receipt();
        let canonical_receipt = encode_canonical_body(receipt)?;
        let write = durable_write(self.store.database())?;
        let outcome = apply_receipt_in_write(
            &write,
            receipt,
            &canonical_receipt,
            authority,
            observed_at_ms,
            record_direct_attempt,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    fn transition_terminal(
        &self,
        delivery_id: DeliveryId,
        target: OutboxState,
        now_ms: u64,
        require_expiry: bool,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        let write = durable_write(self.store.database())?;
        let status;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut usage = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;
            let mut receipts = write
                .open_table(schema::OUTBOX_RECEIPTS)
                .map_err(StoreError::from)?;
            let mut attempts = write
                .open_table(schema::OUTBOX_ATTEMPTS)
                .map_err(StoreError::from)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            let revision_key = revision_key(delivery_id, meta.active_revision);
            let revision = revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "active outbox revision is missing",
                ))?;
            let envelope = decode_revision(revision.value())?;
            validate_envelope(
                &envelope,
                OutboxAllocation {
                    delivery_id,
                    delivery_revision: meta.active_revision,
                    packet_seq: envelope.packet_seq,
                    nonce: envelope.nonce,
                },
                meta.sender,
                meta.to_account,
            )
            .map_err(|_| OutboxStoreError::Corrupt("stored envelope identity is invalid"))?;
            room_invite::assert_generic_mutation_allowed_in_write(&write, meta, &envelope)?;
            room_join_request::assert_generic_mutation_allowed_in_write(&write, meta, &envelope)?;
            room_join_grant::assert_generic_mutation_allowed_in_write(&write, meta, &envelope)?;
            enforce_generic_mutation_content_type(envelope.content_type.as_str())?;
            if require_expiry
                && envelope
                    .expires_at_ms
                    .is_none_or(|expires_at_ms| expires_at_ms > now_ms)
            {
                return Err(OutboxStoreError::NotExpired);
            }
            drop(revision);
            prune_terminal_history(
                &write,
                &mut outbox,
                &mut receipts,
                &mut attempts,
                &revisions,
            )?;
            remove_revisions(
                &mut revisions,
                delivery_id,
                meta.active_revision,
                meta.envelope_bytes,
            )?;
            let usage_bytes = usage
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?
                .value()
                .to_vec();
            let current_usage = decode_usage(&usage_bytes)?;
            let next_usage = Usage {
                count: current_usage
                    .count
                    .checked_sub(1)
                    .ok_or(OutboxStoreError::Corrupt("outbox usage count underflow"))?,
                bytes: current_usage
                    .bytes
                    .checked_sub(meta.envelope_bytes)
                    .ok_or(OutboxStoreError::Corrupt("outbox usage bytes underflow"))?,
            };
            let usage_value = encode_usage(next_usage);
            usage
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            meta.state = target;
            meta.next_retry_at_ms = 0;
            meta.envelope_bytes = 0;
            meta.terminal_at_ms = Some(now_ms);
            meta.mailbox_copy = None;
            let encoded = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
            status = OutboxStatus {
                state: target,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: 0,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: meta.terminal_at_ms,
            };
        }
        write.commit().map_err(StoreError::from)?;
        Ok(status)
    }

    pub fn audit(&self, sender: SenderSelector) -> Result<(), OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let usage = read
            .open_table(schema::OUTBOX_USAGE)
            .map_err(StoreError::from)?;
        let allocators = read
            .open_table(schema::PACKET_ALLOCATORS)
            .map_err(StoreError::from)?;
        let usage_bytes = usage
            .get(USAGE_KEY)
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let persisted_usage = usage_bytes.as_deref().map(decode_usage).transpose()?;
        let allocator_key = sender_key(sender);
        let allocator_bytes = allocators
            .get(allocator_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let persisted_allocator = allocator_bytes
            .as_deref()
            .map(decode_allocator)
            .transpose()?;
        audit_indexes(
            &outbox,
            &revisions,
            &nonces,
            persisted_usage,
            sender,
            persisted_allocator,
        )
    }
}

fn apply_receipt_in_write(
    write: &redb::WriteTransaction,
    receipt: &Receipt,
    canonical_receipt: &[u8],
    authority: ReceiptSettlementAuthority<'_>,
    observed_at_ms: u64,
    record_direct_attempt: bool,
) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
    let unsigned = &receipt.unsigned;
    if let ReceiptSettlementAuthority::Historical(manifest) = &authority {
        verify_receipt_for_manifest(receipt, manifest)
            .map_err(|_| OutboxStoreError::ReceiptAuthorityMismatch)?;
    }
    let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
    let mut revisions = write
        .open_table(schema::OUTBOX_REVISIONS)
        .map_err(StoreError::from)?;
    let mut receipts = write
        .open_table(schema::OUTBOX_RECEIPTS)
        .map_err(StoreError::from)?;
    let mut attempts = write
        .open_table(schema::OUTBOX_ATTEMPTS)
        .map_err(StoreError::from)?;
    let mut usage = write
        .open_table(schema::OUTBOX_USAGE)
        .map_err(StoreError::from)?;
    let meta_bytes = outbox
        .get(unsigned.delivery_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::DeliveryNotFound)?
        .value()
        .to_vec();
    let mut meta = decode_meta(&meta_bytes)?;
    if meta.state != OutboxState::Pending {
        if meta.state == OutboxState::Delivered {
            let archive_key = receipt_key(
                unsigned.delivery_id,
                unsigned.delivery_revision,
                unsigned.packet_id,
            );
            let archived = receipts
                .get(archive_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::ReceiptMismatch)?;
            let archived_receipt: Receipt = decode_canonical_body(archived.value())
                .map_err(|_| OutboxStoreError::Corrupt("archived receipt is not canonical"))?;
            if archived_receipt != *receipt {
                return Err(OutboxStoreError::ReceiptMismatch);
            }
            if unsigned.status != ReceiptStatus::RECEIVED
                || unsigned.delivery_revision > meta.active_revision
                || unsigned.sender_account != meta.sender.account_id
                || unsigned.receiver_account != meta.to_account
            {
                return Err(OutboxStoreError::ReceiptMismatch);
            }
            if let ReceiptSettlementAuthority::Current(authority_guard) = &authority {
                if authority_guard.local_account() != unsigned.sender_account
                    || authority_guard.peer_account() != unsigned.receiver_account
                {
                    return Err(OutboxStoreError::PeerGovernanceGuardMismatch);
                }
            }
            room_invite::assert_duplicate_receipt_in_write(write, meta.owner, unsigned)?;
            room_join_request::assert_duplicate_receipt_in_write(write, meta.owner, unsigned)?;
            room_join_grant::assert_duplicate_receipt_in_write(write, meta.owner, unsigned)?;
            return Ok(OutboxReceiptApplyOutcome::AlreadyDelivered {
                status: OutboxStatus {
                    state: meta.state,
                    attempt_count: meta.attempt_count,
                    next_retry_at_ms: meta.next_retry_at_ms,
                    last_attempt_at_ms: meta.last_attempt_at_ms,
                    terminal_at_ms: meta.terminal_at_ms,
                },
            });
        }
        return Err(OutboxStoreError::NotPending);
    }
    if unsigned.status != ReceiptStatus::RECEIVED
        || unsigned.delivery_revision > meta.active_revision
        || unsigned.sender_account != meta.sender.account_id
        || unsigned.receiver_account != meta.to_account
    {
        return Err(OutboxStoreError::ReceiptMismatch);
    }
    if let ReceiptSettlementAuthority::Current(authority_guard) = &authority {
        if authority_guard.local_account() != unsigned.sender_account
            || authority_guard.peer_account() != unsigned.receiver_account
        {
            return Err(OutboxStoreError::PeerGovernanceGuardMismatch);
        }
    }
    let key = revision_key(unsigned.delivery_id, unsigned.delivery_revision);
    let revision = revisions
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt(
            "receipt references a missing outbox revision",
        ))?;
    let envelope = decode_revision(revision.value())?;
    if unsigned.packet_id != envelope.packet_id
        || unsigned.recipient_manifest_id != envelope.recipient_manifest_id
    {
        return Err(OutboxStoreError::ReceiptMismatch);
    }
    drop(revision);
    if let ReceiptSettlementAuthority::Current(authority_guard) = authority {
        match crate::peer_governance::assert_frontier_guard_in_write(write, authority_guard) {
            Ok(()) => {}
            Err(crate::PeerGovernanceStoreError::FrontierChanged) => {
                return Err(OutboxStoreError::PeerGovernanceFrontierChanged);
            }
            Err(error) => return Err(error.into()),
        }
        if authority_guard.refresh_required()
            || authority_guard
                .current_manifest()
                .is_some_and(|manifest| verify_receipt_for_manifest(receipt, manifest).is_err())
        {
            return Err(OutboxStoreError::ReceiptAuthorityMismatch);
        }
    }
    let owner = room_invite::settle_received_in_write(
        write,
        meta.owner,
        unsigned,
        &envelope,
        observed_at_ms,
    )?
    .or(room_join_request::settle_received_in_write(
        write,
        meta.owner,
        unsigned,
        &envelope,
        observed_at_ms,
    )?)
    .or(room_join_grant::settle_received_in_write(
        write,
        meta.owner,
        unsigned,
        &envelope,
        observed_at_ms,
    )?)
    .unwrap_or(AppliedOutboxDeliveryOwner::Generic);
    if record_direct_attempt {
        meta.attempt_count = meta
            .attempt_count
            .checked_add(1)
            .ok_or(OutboxStoreError::AttemptCountExhausted)?;
        meta.last_attempt_at_ms = Some(observed_at_ms);
        let current_attempt_key = attempt_key(unsigned.delivery_id, meta.attempt_count);
        let attempt_value = encode_attempt(observed_at_ms, observed_at_ms);
        attempts
            .insert(current_attempt_key.as_slice(), attempt_value.as_slice())
            .map_err(StoreError::from)?;
        if meta.attempt_count > MAX_ATTEMPTS_PER_DELIVERY {
            let expired_key = attempt_key(
                unsigned.delivery_id,
                meta.attempt_count - MAX_ATTEMPTS_PER_DELIVERY,
            );
            attempts
                .remove(expired_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "outbox retained attempt history has a gap",
                ))?;
        }
    }
    prune_terminal_history(write, &mut outbox, &mut receipts, &mut attempts, &revisions)?;
    let usage_bytes = usage
        .get(USAGE_KEY)
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?
        .value()
        .to_vec();
    let current_usage = decode_usage(&usage_bytes)?;
    let next_usage = Usage {
        count: current_usage
            .count
            .checked_sub(1)
            .ok_or(OutboxStoreError::Corrupt("outbox usage count underflow"))?,
        bytes: current_usage
            .bytes
            .checked_sub(meta.envelope_bytes)
            .ok_or(OutboxStoreError::Corrupt("outbox usage bytes underflow"))?,
    };
    let archive_key = receipt_key(
        unsigned.delivery_id,
        unsigned.delivery_revision,
        unsigned.packet_id,
    );
    if receipts
        .get(archive_key.as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(OutboxStoreError::Corrupt(
            "receipt archive key already exists for pending delivery",
        ));
    }
    remove_revisions(
        &mut revisions,
        unsigned.delivery_id,
        meta.active_revision,
        meta.envelope_bytes,
    )?;
    receipts
        .insert(archive_key.as_slice(), canonical_receipt)
        .map_err(StoreError::from)?;
    let usage_value = encode_usage(next_usage);
    usage
        .insert(USAGE_KEY, usage_value.as_slice())
        .map_err(StoreError::from)?;
    meta.state = OutboxState::Delivered;
    meta.next_retry_at_ms = 0;
    meta.envelope_bytes = 0;
    meta.terminal_at_ms = Some(observed_at_ms);
    meta.mailbox_copy = None;
    let encoded = encode_meta(meta);
    outbox
        .insert(
            unsigned.delivery_id.as_bytes().as_slice(),
            encoded.as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(OutboxReceiptApplyOutcome::Applied {
        status: OutboxStatus {
            state: OutboxState::Delivered,
            attempt_count: meta.attempt_count,
            next_retry_at_ms: 0,
            last_attempt_at_ms: meta.last_attempt_at_ms,
            terminal_at_ms: meta.terminal_at_ms,
        },
        delivery: AppliedOutboxDelivery {
            local_account_id: meta.sender.account_id,
            peer_account_id: meta.to_account,
            delivery_id: unsigned.delivery_id,
            owner,
        },
    })
}

fn matches_owner_filter(owner: DeliveryOwner, owner_filter: Option<DeliveryOwner>) -> bool {
    owner_filter.is_none_or(|expected_owner| owner == expected_owner)
}

fn require_refresh_mailbox_copy_retired(
    mailbox_copy: Option<OutboxMailboxCopyState>,
) -> Result<(), OutboxStoreError> {
    if mailbox_copy.is_some() {
        return Err(OutboxStoreError::MailboxCopyRetirementRequired);
    }
    Ok(())
}

fn require_pending_delivery_for_route_in_read<O, R, S, N>(
    outbox: &O,
    revisions: &R,
    sequences: &S,
    nonces: &N,
    local_account_id: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<(DeliveryMeta, OutboxDelivery), OutboxStoreError>
where
    O: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
    S: ReadableTable<&'static [u8], &'static [u8]>,
    N: ReadableTable<&'static [u8], &'static [u8]>,
{
    let meta = outbox
        .get(delivery_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_meta(value.value()))
        .transpose()?
        .ok_or(OutboxStoreError::DeliveryNotFound)?;
    if meta.state != OutboxState::Pending {
        return Err(OutboxStoreError::NotPending);
    }
    if meta.sender.account_id != local_account_id || meta.to_account != peer_account_id {
        return Err(OutboxStoreError::EnvelopeMismatch);
    }
    let envelope = revisions
        .get(revision_key(delivery_id, meta.active_revision).as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt(
            "active outbox revision is missing",
        ))?;
    let envelope = decode_revision(envelope.value())?;
    validate_envelope(
        &envelope,
        OutboxAllocation {
            delivery_id,
            delivery_revision: meta.active_revision,
            packet_seq: envelope.packet_seq,
            nonce: envelope.nonce,
        },
        meta.sender,
        meta.to_account,
    )
    .map_err(|_| OutboxStoreError::Corrupt("stored envelope identity is invalid"))?;
    let sequence = sequences
        .get(sequence_key(meta.sender, envelope.packet_seq).as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt(
            "outbox packet sequence evidence is missing",
        ))?;
    if decode_sequence_evidence(sequence.value())?
        != (*envelope.nonce.as_bytes(), envelope.packet_id)
    {
        return Err(OutboxStoreError::Corrupt(
            "outbox packet sequence evidence is inconsistent",
        ));
    }
    let nonce = nonces
        .get(nonce_key(meta.sender, envelope.nonce.as_bytes()).as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt(
            "outbox packet nonce evidence is missing",
        ))?;
    if decode_nonce_evidence(nonce.value())? != (envelope.packet_seq, envelope.packet_id) {
        return Err(OutboxStoreError::Corrupt(
            "outbox packet nonce evidence is inconsistent",
        ));
    }
    Ok((
        meta,
        OutboxDelivery {
            state: OutboxState::Pending,
            envelope,
            attempt_count: meta.attempt_count,
            next_retry_at_ms: meta.next_retry_at_ms,
            mailbox_copy: meta.mailbox_copy,
        },
    ))
}

fn require_accepted_contact(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), OutboxStoreError> {
    match crate::account_view::require_accepted_contact_in_write(write, local_account, peer_account)
    {
        Ok(()) => Ok(()),
        Err(crate::account_view::AcceptedContactInWriteError::Store(error)) => {
            Err(OutboxStoreError::Store(error))
        }
        Err(crate::account_view::AcceptedContactInWriteError::NotAccepted) => {
            Err(OutboxStoreError::ContactNotAccepted)
        }
    }
}

fn is_reserved_room_control(content_type: &str) -> bool {
    matches!(
        content_type,
        ROOM_INVITE_CONTENT_TYPE | ROOM_JOIN_REQUEST_CONTENT_TYPE | ROOM_JOIN_GRANTED_CONTENT_TYPE
    )
}

pub(super) fn enforce_room_control_path(
    content_type: &str,
    owner: DeliveryOwner,
) -> Result<(), OutboxStoreError> {
    let matches_owner = match owner {
        DeliveryOwner::Generic => !is_reserved_room_control(content_type),
        DeliveryOwner::RoomInvite => content_type == ROOM_INVITE_CONTENT_TYPE,
        DeliveryOwner::RoomJoinRequest => content_type == ROOM_JOIN_REQUEST_CONTENT_TYPE,
        DeliveryOwner::RoomJoinGrant => content_type == ROOM_JOIN_GRANTED_CONTENT_TYPE,
    };
    if !matches_owner {
        return Err(OutboxStoreError::ReservedRoomControlContent);
    }
    Ok(())
}

fn enforce_generic_mutation_content_type(content_type: &str) -> Result<(), OutboxStoreError> {
    if is_reserved_room_control(content_type) {
        return Err(OutboxStoreError::TypedRoomControlRequired);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_owner_filter_excludes_room_invites() {
        assert!(matches_owner_filter(
            DeliveryOwner::Generic,
            Some(DeliveryOwner::Generic)
        ));
        assert!(!matches_owner_filter(
            DeliveryOwner::RoomInvite,
            Some(DeliveryOwner::Generic)
        ));
        assert!(!matches_owner_filter(
            DeliveryOwner::RoomJoinRequest,
            Some(DeliveryOwner::Generic)
        ));
        assert!(!matches_owner_filter(
            DeliveryOwner::RoomJoinGrant,
            Some(DeliveryOwner::Generic)
        ));
    }

    #[test]
    fn grant_no_change_rejects_mailbox_copy_added_after_snapshot() {
        let current_transaction_mailbox = Some(OutboxMailboxCopyState {
            delivery_revision: 0,
            mailbox_endpoint_id: IrohEndpointId::from_bytes([1; 32]),
            mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
            submission_capability_id: CapabilityId::from_bytes([3; 32]),
            acknowledged_at_ms: 4,
            requested_copy_expires_at_ms: 5,
        });
        assert!(matches!(
            require_refresh_mailbox_copy_retired(current_transaction_mailbox),
            Err(OutboxStoreError::MailboxCopyRetirementRequired)
        ));
    }
}
