use super::*;
use hub_core::manifest::{ActiveDeviceEntry, DeviceManifest};

enum ReceiptSettlementAuthority<'authority> {
    Current(&'authority crate::PeerGovernanceFrontierGuard),
    /// The receiving device's entry the receipt's artifact authority resolved: from the named
    /// recipient manifest, or from the receiver's base checkpoint when that manifest is below it.
    Historical(&'authority ActiveDeviceEntry),
}

/// The receiving device's entry in `manifest`, the receipt's named recipient manifest.
fn historical_receipt_author<'manifest>(
    verified: &VerifiedReceipt,
    manifest: &'manifest DeviceManifest,
) -> Result<&'manifest ActiveDeviceEntry, OutboxStoreError> {
    let unsigned = &verified.receipt().unsigned;
    if unsigned.recipient_manifest_id != manifest.manifest_id
        || unsigned.receiver_account != manifest.id_body.account_id
    {
        return Err(OutboxStoreError::ReceiptAuthorityMismatch);
    }
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.receiving_device
                && entry.device_generation == unsigned.receiving_device_generation
        })
        .ok_or(OutboxStoreError::ReceiptAuthorityMismatch)
}

struct EnqueuePreflightSnapshot {
    allocation: OutboxAllocation,
    allocator: Option<u64>,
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
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_text_message_with_payload_source_at_governance_frontier<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        local_device: &DeviceKeyBundle,
        content_type: &str,
        plaintext: &[u8],
        admitted_at_ms: u64,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_text_message_completing_send(
            sender,
            to_account,
            expected_frontier,
            local_device,
            content_type,
            plaintext,
            admitted_at_ms,
            None,
            false,
            entropy,
            build,
        )
    }

    /// [`Self::enqueue_new_text_message_with_payload_source_at_governance_frontier`]
    /// completing the send request `completes` when given (FE-02): the same
    /// write drops its unsent row and keeps the delivery as its receipt. A
    /// request that committed already is refused with
    /// [`crate::PendingSendError::AlreadySent`] and nothing is written.
    ///
    /// With `carry_to_siblings` (P-SIBLING-MAILBOX-CARRIER), the same write
    /// also notes the sibling carrier intent of the history log row the DM
    /// change appended, if it appended one: outbox, archive and intent commit
    /// together or not at all.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_text_message_completing_send<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        expected_frontier: &[GovernanceOpId],
        local_device: &DeviceKeyBundle,
        content_type: &str,
        plaintext: &[u8],
        admitted_at_ms: u64,
        completes: Option<crate::PendingSendRequest>,
        carry_to_siblings: bool,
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
            Some(EnqueueEffects {
                profile_publication: None,
                follow_up: None,
                acceptance: None,
                mailbox: None,
                dm_history_share: None,
                resync_answer: false,
                archive: Some(MessageArchiveHook {
                    own_history: None,
                    local_device,
                    content_type,
                    plaintext,
                    admitted_at_ms,
                    completes,
                    carry_to_siblings,
                    owed_poll: None,
                }),
            }),
        )
    }

    /// Enqueues a friend request or decision together with the relationship
    /// event it carries. `build` returns the packet and its sealed payload
    /// source, which a recipient-manifest refresh re-encrypts unchanged.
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
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_inner(
            sender,
            to_account,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
            Some((local_account, target_event_id, verified_lane, records, None)),
            None,
            None,
            None,
        )
    }

    /// Local relationship growth consumes its trusted size/evidence guard in
    /// the same transaction as outbox allocation and relationship publication.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_with_authored_relationship_admission<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        mut build: F,
        local_account: AccountId,
        target_event_id: RelationshipEventId,
        verified_lane: &RelationshipLaneReduction,
        records: &[RelationshipDocumentRecord],
        admission: &crate::relationship::PreparedRelationshipGrowthAdmission,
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
            Some((
                local_account,
                target_event_id,
                verified_lane,
                records,
                Some(admission),
            )),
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
            Some(control),
            None,
        )
    }

    /// Enqueues one new delivery. Allocation, packet construction and the
    /// message-archive insert are prepared outside the write transaction, so
    /// a commit that moves the sender's allocator, the global outbox counters
    /// or the archive usage in between invalidates the preflight; the enqueue
    /// then starts over from a fresh preflight and a freshly built packet, a
    /// bounded number of times.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_new_inner<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        mut build: F,
        authored: Option<AuthoredRelationship<'_>>,
        expected_frontier: Option<&[GovernanceOpId]>,
        audio_control: Option<crate::AudioControl<'_>>,
        effects: Option<EnqueueEffects<'_>>,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(
            OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Option<Vec<u8>>), OutboxStoreError>,
    {
        // One enqueue of a sender at a time in this process (the store's instance lock keeps
        // other processes out): its sequence read before the build is still the sender's
        // newest at the write, so a concurrent send never makes it rebuild and encrypt again.
        let sender_lock = self.store.outbox_sender_lock(sender);
        let _serial = sender_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                audio_control,
                effects.as_ref(),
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
        authored: Option<AuthoredRelationship<'_>>,
        expected_frontier: Option<&[GovernanceOpId]>,
        audio_control: Option<crate::AudioControl<'_>>,
        effects: Option<&EnqueueEffects<'_>>,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(
            OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Option<Vec<u8>>), OutboxStoreError>,
    {
        let message_archive = effects.and_then(|effects| effects.archive.as_ref());
        if sender.device_generation == 0 {
            return Err(OutboxStoreError::InvalidSender);
        }
        let preflight = {
            let read = self.store.database().begin_read()?;
            crate::pairing_bootstrap::enforce_writer_selector_in_read(
                &read,
                crate::pairing_bootstrap::PairingWriterSelector {
                    account_id: sender.account_id,
                    device_id: sender.device_id,
                    device_generation: sender.device_generation,
                },
            )?;
            let outbox = read.open_table(schema::OUTBOX)?;
            let allocators = read.open_table(schema::PACKET_ALLOCATORS)?;
            let usage_table = read.open_table(schema::OUTBOX_USAGE)?;
            let usage = usage_table
                .get(USAGE_KEY)?
                .map(|value| value.value().to_vec())
                .as_deref()
                .map(decode_usage)
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?;
            let allocator_key = sender_key(sender);
            let persisted_allocator = allocators
                .get(allocator_key.as_slice())?
                .map(|value| value.value().to_vec())
                .as_deref()
                .map(decode_allocator)
                .transpose()?;
            if usage.count >= MAX_PENDING_DELIVERIES {
                return Err(OutboxStoreError::CountQuotaExceeded);
            }
            // A1: a message-creating DM's delivery id is the one its salt and this author
            // commit to; every other packet takes a random id.
            let bound = message_archive
                .map(|hook| {
                    hub_core::direct_message::bound_delivery_id(
                        hook.content_type,
                        sender.account_id,
                        hook.plaintext,
                    )
                })
                .transpose()
                .map_err(|_| {
                    OutboxStoreError::MessageArchive(
                        crate::MessageArchiveStoreError::InvalidPlaintext,
                    )
                })?
                .flatten();
            let delivery_id = match bound {
                Some(id) if outbox.get(id.as_bytes().as_slice())?.is_some() => {
                    return Err(OutboxStoreError::DeliveryIdCollision);
                }
                Some(id) => id,
                None => allocate_delivery_id(&outbox, entropy)?,
            };
            let packet_seq = next_packet_seq(persisted_allocator.unwrap_or(0))?;
            let mut nonce = [0_u8; 24];
            entropy.fill(&mut nonce)?;
            let allocation = OutboxAllocation {
                delivery_id,
                delivery_revision: 0,
                packet_seq,
                nonce: PacketNonce::from_bytes(nonce),
            };
            EnqueuePreflightSnapshot {
                allocation,
                allocator: persisted_allocator,
            }
        };
        let allocation = preflight.allocation;
        let (envelope, payload_source) = build(allocation, entropy)?;
        validate_envelope(&envelope, allocation, sender, to_account)?;
        let mailbox = super::mailbox::prepare_compact(
            &envelope,
            effects.and_then(|effects| effects.mailbox),
        )?;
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
        let prepared_message_archive = message_archive
            .map(|hook| {
                crate::message_archive::prepare_direct_message(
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
        // Polls: only a plain DM, the poll's fallback message, owes a definition.
        let prepared_owed_poll = message_archive
            .and_then(|hook| hook.owed_poll.map(|poll| (hook, poll)))
            .map(|(hook, poll)| {
                if envelope.content_type.as_str()
                    != hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE
                {
                    return Err(crate::MessageArchiveStoreError::ChangeRefused);
                }
                crate::message_archive::prepare_owed_poll(
                    hook.local_device,
                    sender.account_id,
                    to_account,
                    envelope.delivery_id,
                    poll,
                    hook.admitted_at_ms,
                    entropy,
                )
            })
            .transpose()?;
        let pending_files = if envelope.content_type.as_str()
            == hub_core::direct_message::DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
        {
            message_archive
                .map(|hook| {
                    decode_canonical_body::<hub_core::direct_message::DirectMessageAttachments>(
                        hook.plaintext,
                    )
                    .map(|body| {
                        body.attachments
                            .as_slice()
                            .iter()
                            .map(|file| (file.content_id, file.ciphertext_blob_hash))
                            .collect::<Vec<_>>()
                    })
                })
                .transpose()?
        } else {
            None
        };
        let write = crate::durable_write(&self.store.database())?;
        if let Some((plan, event)) = effects.and_then(|effects| effects.acceptance) {
            crate::mailbox::tickets::check_request_acceptance_in_write(
                self.store, &write, plan, event,
            )
            .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
        }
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
        // Hostile audit of land/c2 (B2.4): an automatic delivery replaces the one of its kind
        // pending to the same peer, so at most one per kind is ever pending to a peer.
        let automatic = AutomaticKind::of(
            envelope.content_type.as_str(),
            effects.is_some_and(|effects| effects.resync_answer),
        );
        if let Some(kind) = automatic {
            self.replace_pending_automatic_in_write(&write, sender.account_id, to_account, kind)?;
        }

        let delivery;
        {
            let mut outbox = write.open_table(schema::OUTBOX)?;
            let mut revisions = write.open_table(schema::OUTBOX_REVISIONS)?;
            let mut allocators = write.open_table(schema::PACKET_ALLOCATORS)?;
            let mut usage_table = write.open_table(schema::OUTBOX_USAGE)?;

            let usage_bytes = usage_table
                .get(USAGE_KEY)?
                .map(|value| value.value().to_vec());
            let usage = usage_bytes
                .as_deref()
                .map(decode_usage)
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?;
            let allocator_key = sender_key(sender);
            let allocator_bytes = allocators
                .get(allocator_key.as_slice())?
                .map(|value| value.value().to_vec());
            let persisted_allocator = allocator_bytes
                .as_deref()
                .map(decode_allocator)
                .transpose()?;
            // Only this sender's own allocation is compared: other senders' enqueues and acks
            // move the global counters and never invalidate this packet.
            if persisted_allocator != preflight.allocator
                || outbox
                    .get(allocation.delivery_id.as_bytes().as_slice())?
                    .is_some()
                || revisions
                    .get(revision_key(allocation.delivery_id, 0).as_slice())?
                    .is_some()
            {
                return Err(OutboxStoreError::EnqueuePreflightChanged);
            }
            if usage.count >= MAX_PENDING_DELIVERIES {
                return Err(OutboxStoreError::CountQuotaExceeded);
            }
            let next_bytes = usage
                .bytes
                .checked_add(envelope_bytes)
                .filter(|bytes| *bytes <= MAX_PENDING_BYTES)
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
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
            let meta = DeliveryMeta {
                state: OutboxState::Pending,
                sender,
                to_account,
                active_revision: 0,
                created_at_ms: envelope.created_at_ms,
                // The queue clock as the give-up sweep last moved it on (an advance writes its
                // file, so no enqueue does): at most a sweep's rest behind.
                queued_at_ms: self.store.queue_clock().total_ms(),
                queue_seq: allocation.packet_seq,
                attempt_count: 0,
                next_retry_at_ms: first_retry_at_ms(envelope.created_at_ms),
                envelope_bytes,
                last_attempt_at_ms: None,
                terminal_at_ms: None,
                ext: Default::default(),
            };
            let meta_bytes = encode_meta(&meta)?;
            let revision_key = revision_key(allocation.delivery_id, 0);
            let allocator_value = encode_allocator(allocation.packet_seq);
            let usage_value = encode_usage(Usage {
                count: usage.count + 1,
                bytes: next_bytes,
            });
            outbox.insert(
                allocation.delivery_id.as_bytes().as_slice(),
                meta_bytes.as_slice(),
            )?;
            note_queued_at_in_write(&write, meta.queued_at_ms)?;
            reindex_pending_in_write(&write, allocation.delivery_id, &meta)?;
            revisions.insert(revision_key.as_slice(), encoded_revision.as_slice())?;
            if let Some(source) = encoded_payload_source.as_deref() {
                let source_key = payload_source_key(allocation.delivery_id);
                revisions.insert(source_key.as_slice(), source)?;
            }
            allocators.insert(allocator_key.as_slice(), allocator_value.as_slice())?;
            usage_table.insert(USAGE_KEY, usage_value.as_slice())?;
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
            };
        }
        if let Some(kind) = automatic {
            write.open_table(schema::OUTBOX_AUTOMATIC)?.insert(
                automatic_key(sender.account_id, to_account, kind).as_slice(),
                allocation.delivery_id.as_bytes().as_slice(),
            )?;
        }
        // This device's own edit or delete must change one of its own DMs (P-MULTI-DEVICE-DM,
        // D4); nothing waits for a DM it wrote. The sibling carrier intent of the row the change
        // appended commits with it (P-SIBLING-MAILBOX-CARRIER).
        if let (Some(prepared), Some(hook)) = (prepared_message_archive.as_ref(), message_archive) {
            let carrier = hook
                .carry_to_siblings
                .then(|| crate::message_archive::carrier_mark_in_write(&write))
                .transpose()?;
            let outcome =
                crate::message_archive::apply_prepared_direct_message_in_write(&write, prepared)?;
            if outcome != crate::message_archive::ChangeOutcome::Applied {
                return Err(crate::MessageArchiveStoreError::ChangeRefused.into());
            }
            if let Some(row) = prepared_owed_poll.as_deref() {
                crate::message_archive::put_owed_poll_in_write(
                    &write,
                    sender.account_id,
                    to_account,
                    allocation.delivery_id,
                    row,
                )?;
            }
            if let Some(mark) = carrier {
                // The carrier's due time is on this device's clock too, not the DM's stamp.
                crate::message_archive::note_carrier_in_write(
                    &write,
                    mark,
                    prepared,
                    first_retry_at_ms(hook.admitted_at_ms),
                )?;
            }
        }
        crate::local_packet_activity::insert_in_write(
            &write,
            &crate::PacketActivityRecord::sent(&delivery.envelope)?,
        )?;
        if let Some(request) = message_archive.and_then(|hook| hook.completes) {
            crate::pending_sends::complete_pending_send_in_write(
                &write,
                request,
                crate::SendReceipt::Direct {
                    peer_account_id: to_account,
                    delivery_id: delivery.envelope.delivery_id,
                    packet_id: delivery.envelope.packet_id,
                },
            )?;
        }
        if let Some((local_account, target_event_id, verified_lane, records, admission)) = authored
        {
            crate::relationship::publish_authored_relationship_in_write(
                &write,
                local_account,
                target_event_id,
                verified_lane,
                records,
                admission,
            )?;
        }
        if let Some((plan, _)) = effects.and_then(|effects| effects.acceptance) {
            crate::mailbox::tickets::apply_request_acceptance_in_write(&write, plan)
                .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
        }
        // A control this device authors carries its own clock reading as its creation time; the
        // session stores judge their rows' retention horizons against it.
        if let Some(control) = audio_control {
            crate::audio_session::record_control_in_write(
                &write,
                sender.account_id,
                &delivery.envelope,
                control,
                delivery.envelope.created_at_ms,
            )?;
        }
        super::mailbox::insert_compact(&write, mailbox.as_ref(), &delivery.envelope)?;
        if let Some(follow_up) = effects.and_then(|effects| effects.follow_up) {
            super::mailbox::insert_follow_up(&write, follow_up, &delivery.envelope)?;
        }
        if let (Some(prepared), Some(author)) = (
            prepared_message_archive.as_ref(),
            message_archive.and_then(|hook| hook.own_history),
        ) {
            crate::mailbox::send_intent::stage_own_history_in_write(
                self.store, &write, author, prepared,
            )
            .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
        }
        if delivery.envelope.content_type.as_str()
            == hub_core::direct_message::DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
        {
            crate::pins::dm_cleanup::pending_files(
                &write,
                sender.account_id,
                allocation.delivery_id,
                pending_files.as_deref(),
            )?;
        }
        if let Some(publication) = effects.and_then(|effects| effects.profile_publication) {
            crate::profile_card_publication::record_in_write(&write, to_account, publication)?;
        }
        if let Some(commit) = effects.and_then(|effects| effects.dm_history_share) {
            match commit {
                crate::DmHistoryShareCommit::Approval(approval) => {
                    crate::dm_history_share::put_approval_in_write(&write, &approval)?;
                }
                crate::DmHistoryShareCommit::Request(row) => {
                    crate::dm_history_share::put_request_in_write(&write, row)?;
                }
            }
        }
        write.commit()?;
        Ok(delivery)
    }

    /// Cold RAM reconstruction only: all Pending rows of this account, including backoff/future rows.
    /// Uses the existing validated get path; never changes stored meta/source encodings or pending status.
    pub fn pending_account_page(
        &self,
        account_id: AccountId,
        after: Option<DeliveryId>,
        limit: usize,
    ) -> Result<(Vec<OutboxDelivery>, Option<DeliveryId>), OutboxStoreError> {
        if account_id.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(OutboxStoreError::EnvelopeMismatch);
        }
        if !(1..=100).contains(&limit) {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let start = after.map_or([0_u8; DeliveryId::BYTE_LEN], |id| id.into_bytes());
        let end = [255_u8; DeliveryId::BYTE_LEN];
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let mut ids = Vec::with_capacity(limit + 1);
        for row in outbox.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = row?;
            let id = DeliveryId::from_bytes(
                key.value()
                    .try_into()
                    .map_err(|_| OutboxStoreError::Corrupt("invalid outbox delivery key"))?,
            );
            if after == Some(id) {
                continue;
            }
            let meta = decode_meta(value.value())?;
            if meta.state == OutboxState::Pending && meta.sender.account_id == account_id {
                ids.push(id);
                if ids.len() > limit {
                    break;
                }
            }
        }
        let more = ids.len() > limit;
        if more {
            ids.pop();
        }
        let next = more.then(|| *ids.last().expect("nonempty bounded page"));
        drop(outbox);
        drop(read);
        let mut deliveries = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(delivery) = self.get(id)?
                && delivery.state == OutboxState::Pending
                && delivery.envelope.from_account == account_id
            {
                deliveries.push(delivery);
            }
        }
        Ok((deliveries, next))
    }

    pub fn payload_source(
        &self,
        delivery_id: DeliveryId,
    ) -> Result<Option<Vec<u8>>, OutboxStoreError> {
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let Some(meta) = outbox.get(delivery_id.as_bytes().as_slice())? else {
            return Ok(None);
        };
        if decode_meta(meta.value())?.state != OutboxState::Pending {
            return Ok(None);
        }
        let revisions = read.open_table(schema::OUTBOX_REVISIONS)?;
        let key = payload_source_key(delivery_id);
        revisions
            .get(key.as_slice())?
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
        self.refresh_revision_inner(delivery_id, None, None, entropy, |allocation, entropy| {
            build(allocation, entropy)
                .map(|envelope| (envelope, None))
                .map_err(Into::into)
        })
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
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None))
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
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
        )
    }

    /// Authors a renewal after the previous mailbox copy deadline. The previous compact
    /// intent retires as an elapsed copy, not as a still-uncertain live one.
    pub fn renew_revision_at_governance_frontier<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: &[GovernanceOpId],
        now_ms: u64,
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
            Some(now_ms),
            entropy,
            |allocation, entropy| {
                build(allocation, entropy)
                    .map(|envelope| (envelope, None))
                    .map_err(Into::into)
            },
        )
    }

    /// Whether `delivery_id` is pending with no revision left to reseal it into.
    fn revisions_exhausted(&self, delivery_id: DeliveryId) -> Result<bool, OutboxStoreError> {
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let Some(value) = outbox.get(delivery_id.as_bytes().as_slice())? else {
            return Ok(false);
        };
        let meta = decode_meta(value.value())?;
        Ok(meta.state == OutboxState::Pending
            && meta.active_revision.saturating_add(1) >= MAX_REVISIONS_PER_DELIVERY)
    }

    fn refresh_revision_inner<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: Option<&[GovernanceOpId]>,
        cancel_at_ms: Option<u64>,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(
            OutboxAllocation,
            &mut E,
        ) -> Result<(PacketEnvelope, Option<Vec<u8>>), OutboxStoreError>,
    {
        // Never-brick R5: a delivery resealed so often that its revisions ran out would stay
        // pending for good with an envelope no one opens. It is given up as not delivered
        // instead, which frees its place in the queue; the person can send it again.
        if self.revisions_exhausted(delivery_id)? {
            self.transition_terminal(
                delivery_id,
                OutboxState::DeadLetter,
                hub_core::time::unix_now_ms_saturating(),
                false,
            )?;
            return Err(OutboxStoreError::RevisionQuotaExceeded);
        }
        let mut mailbox_seed = [0; 32];
        entropy.fill(&mut mailbox_seed)?;
        let write = crate::durable_write(&self.store.database())?;
        let delivery;
        let replaced;
        {
            let mut outbox = write.open_table(schema::OUTBOX)?;
            let mut revisions = write.open_table(schema::OUTBOX_REVISIONS)?;
            let mut allocators = write.open_table(schema::PACKET_ALLOCATORS)?;
            let mut usage_table = write.open_table(schema::OUTBOX_USAGE)?;

            let meta_bytes = outbox
                .get(delivery_id.as_bytes().as_slice())?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&meta_bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            let active_revision_key = revision_key(delivery_id, meta.active_revision);
            let current_envelope = revisions
                .get(active_revision_key.as_slice())?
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
            if revisions.get(revision_key.as_slice())?.is_some() {
                return Err(OutboxStoreError::Corrupt(
                    "next outbox revision already exists",
                ));
            }
            let usage_bytes = usage_table
                .get(USAGE_KEY)?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?
                .value()
                .to_vec();
            let usage = decode_usage(&usage_bytes)?;
            let allocator_key = sender_key(meta.sender);
            let allocator_bytes = allocators
                .get(allocator_key.as_slice())?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet allocator is missing for pending delivery",
                ))?
                .value()
                .to_vec();
            let last_seq = decode_allocator(&allocator_bytes)?;
            let packet_seq = next_packet_seq(last_seq)?;
            let mut nonce = [0_u8; 24];
            entropy.fill(&mut nonce)?;
            let allocation = OutboxAllocation {
                delivery_id,
                delivery_revision: next_revision,
                packet_seq,
                nonce: PacketNonce::from_bytes(nonce),
            };
            let (envelope, replacement_source) = build(allocation, entropy)?;
            validate_envelope(&envelope, allocation, meta.sender, meta.to_account)?;
            if envelope.kind != current_envelope.kind {
                return Err(OutboxStoreError::PacketKindChanged);
            }
            if current_envelope.kind == PacketKind::GENERIC {
                require_accepted_contact(&write, meta.sender.account_id, meta.to_account)?;
            }
            crate::pairing_bootstrap::enforce_writer_in_write(
                &write,
                writer,
                envelope.sender_manifest_id,
            )?;
            let encoded_revision = encode_revision(&encode_canonical_body(&envelope)?)?;
            let revision_bytes = u64::try_from(encoded_revision.len())
                .map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
            let source_key = payload_source_key(delivery_id);
            let old_source_bytes = revisions
                .get(source_key.as_slice())?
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
            revisions.insert(revision_key.as_slice(), encoded_revision.as_slice())?;
            if let Some(source) = encoded_replacement_source.as_deref() {
                revisions.insert(source_key.as_slice(), source)?;
            }
            let allocator_value = encode_allocator(packet_seq);
            allocators.insert(allocator_key.as_slice(), allocator_value.as_slice())?;
            let usage_value = encode_usage(Usage {
                count: usage.count,
                bytes: next_bytes,
            });
            usage_table.insert(USAGE_KEY, usage_value.as_slice())?;
            meta.active_revision = next_revision;
            meta.next_retry_at_ms = first_retry_at_ms(envelope.created_at_ms);
            meta.envelope_bytes = meta
                .envelope_bytes
                .checked_sub(old_source_bytes)
                .ok_or(OutboxStoreError::Corrupt(
                    "delivery size is smaller than payload source",
                ))?
                .checked_add(revision_bytes)
                .and_then(|bytes| bytes.checked_add(replacement_source_bytes))
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            let meta_value = encode_meta(&meta)?;
            outbox.insert(delivery_id.as_bytes().as_slice(), meta_value.as_slice())?;
            reindex_pending_in_write(&write, delivery_id, &meta)?;
            replaced = current_envelope;
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
            };
        }
        super::mailbox::cancel_compact(
            &write,
            replaced.from_account,
            delivery_id,
            replaced.delivery_revision,
            cancel_at_ms.unwrap_or(delivery.envelope.created_at_ms),
        )?;
        crate::mailbox::send_intent::refresh_revision_in_write(
            &write,
            &replaced,
            &delivery.envelope,
            mailbox_seed,
        )
        .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
        // The delivery keeps one activity row, at its newest revision.
        crate::local_packet_activity::remove_sent_in_write(&write, &replaced)?;
        crate::local_packet_activity::insert_in_write(
            &write,
            &crate::PacketActivityRecord::sent(&delivery.envelope)?,
        )?;
        write.commit()?;
        Ok(delivery)
    }

    pub fn get(&self, delivery_id: DeliveryId) -> Result<Option<OutboxDelivery>, OutboxStoreError> {
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let revisions = read.open_table(schema::OUTBOX_REVISIONS)?;
        let meta_bytes = outbox
            .get(delivery_id.as_bytes().as_slice())?
            .map(|value| value.value().to_vec());
        let Some(meta) = meta_bytes.as_deref().map(decode_meta).transpose()? else {
            return Ok(None);
        };
        if meta.state != OutboxState::Pending {
            return Ok(None);
        }
        let key = revision_key(delivery_id, meta.active_revision);
        let revision = revisions
            .get(key.as_slice())?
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
        Ok(Some(OutboxDelivery {
            state: meta.state,
            envelope,
            attempt_count: meta.attempt_count,
            next_retry_at_ms: meta.next_retry_at_ms,
        }))
    }

    pub fn require_pending_delivery_for_route(
        &self,
        local_account_id: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<OutboxDelivery, OutboxStoreError> {
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let revisions = read.open_table(schema::OUTBOX_REVISIONS)?;
        require_pending_delivery_for_route_in_read(
            &outbox,
            &revisions,
            local_account_id,
            peer_account_id,
            delivery_id,
        )
    }

    pub fn status(
        &self,
        delivery_id: DeliveryId,
    ) -> Result<Option<OutboxStatus>, OutboxStoreError> {
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())?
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
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())?
            .map(|value| value.value().to_vec());
        let Some(meta) = meta.as_deref().map(decode_meta).transpose()? else {
            return Ok(None);
        };
        if meta.state != OutboxState::Delivered {
            return Ok(None);
        }

        let receipts = read.open_table(schema::OUTBOX_RECEIPTS)?;
        let mut start = [0_u8; 52];
        start[..16].copy_from_slice(delivery_id.as_bytes());
        let mut end = [0xff_u8; 52];
        end[..16].copy_from_slice(delivery_id.as_bytes());
        let mut archived = None;
        for entry in receipts.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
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
        let write = crate::durable_write(&self.store.database())?;
        let status;
        {
            let mut outbox = write.open_table(schema::OUTBOX)?;
            let mut attempts = write.open_table(schema::OUTBOX_ATTEMPTS)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())?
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
            attempts.insert(current_attempt_key.as_slice(), attempt_value.as_slice())?;
            if meta.attempt_count > MAX_ATTEMPTS_PER_DELIVERY {
                let expired_key =
                    attempt_key(delivery_id, meta.attempt_count - MAX_ATTEMPTS_PER_DELIVERY);
                attempts
                    .remove(expired_key.as_slice())?
                    .ok_or(OutboxStoreError::Corrupt(
                        "outbox retained attempt history has a gap",
                    ))?;
            }
            let encoded = encode_meta(&meta)?;
            outbox.insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())?;
            reindex_pending_in_write(&write, delivery_id, &meta)?;
            status = OutboxStatus {
                state: meta.state,
                attempt_count: meta.attempt_count,
                next_retry_at_ms,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: None,
            };
        }
        write.commit()?;
        Ok(status)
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
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())?
            .ok_or(OutboxStoreError::DeliveryNotFound)
            .and_then(|value| decode_meta(value.value()))?;
        let attempts = read.open_table(schema::OUTBOX_ATTEMPTS)?;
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
                .get(key.as_slice())?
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

    /// Cancels a pending delivery of this conversation in one durable write. Missing or
    /// terminal deliveries are left unchanged, including DMs archived from a sibling.
    pub fn cancel_pending_for_route(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<bool, OutboxStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let cancelled = self.cancel_pending_for_route_in_write(
            &write,
            local_account,
            peer_account,
            delivery_id,
            cancelled_at_ms,
        )?;
        write.commit()?;
        Ok(cancelled)
    }

    pub(crate) fn pending_for_route_in_write(
        &self,
        write: &redb::WriteTransaction,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<bool, OutboxStoreError> {
        {
            let outbox = write.open_table(schema::OUTBOX)?;
            let Some(value) = outbox.get(delivery_id.as_bytes().as_slice())? else {
                return Ok(false);
            };
            let meta = decode_meta(value.value())?;
            if meta.sender.account_id != local_account || meta.to_account != peer_account {
                return Err(OutboxStoreError::EnvelopeMismatch);
            }
            Ok(meta.state == OutboxState::Pending)
        }
    }

    pub(crate) fn cancel_pending_for_route_in_write(
        &self,
        write: &redb::WriteTransaction,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<bool, OutboxStoreError> {
        if !self.pending_for_route_in_write(write, local_account, peer_account, delivery_id)? {
            return Ok(false);
        }
        self.transition_terminal_in_write(
            write,
            delivery_id,
            OutboxState::Cancelled,
            cancelled_at_ms,
            false,
        )?;
        Ok(true)
    }

    pub fn expire(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.transition_terminal(delivery_id, OutboxState::Expired, now_ms, true)
    }

    /// Never-brick R6 (2026-11-29): ends a friend decision none of whose peer's devices took it
    /// within [`crate::OWNED_FRIEND_DECISION_LIFETIME_MS`] of its creation, so a pair whose
    /// friend is gone for good can still retire. The caller only passes a removal (it reads
    /// the sealed payload); another kind, or a decision inside its lifetime, is refused.
    pub fn expire_owned_friend_decision(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        let delivery = self
            .get(delivery_id)?
            .ok_or(OutboxStoreError::DeliveryNotFound)?;
        if delivery.envelope.kind != PacketKind::FRIEND_DECISION
            || delivery
                .envelope
                .created_at_ms
                .saturating_add(crate::OWNED_FRIEND_DECISION_LIFETIME_MS)
                > now_ms
        {
            return Err(OutboxStoreError::NotExpired);
        }
        self.transition_terminal(delivery_id, OutboxState::Expired, now_ms, false)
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
        self.pending_due_inner(now_ms, limit, None, None)
    }

    pub fn pending_due_for_peer(
        &self,
        now_ms: u64,
        peer_account: AccountId,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.pending_due_inner(now_ms, limit, None, Some(peer_account))
    }

    pub fn pending_due_for_route(
        &self,
        now_ms: u64,
        local_account: AccountId,
        peer_account: AccountId,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.pending_due_inner(now_ms, limit, Some(local_account), Some(peer_account))
    }

    /// Due deliveries in pending-index order: by route, then in the order they were queued. A
    /// route's sweep ranges over that route's rows of the pending index; the other queries read
    /// the pending index, which the pending quota bounds, and never the terminal history.
    fn pending_due_inner(
        &self,
        now_ms: u64,
        limit: usize,
        local_account: Option<AccountId>,
        peer_account: Option<AccountId>,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        if limit == 0 || limit > 100 {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::OUTBOX_PENDING_ROUTES)?;
        let mut due_ids = Vec::new();
        if let (Some(local_account), Some(peer_account)) = (local_account, peer_account) {
            let (start, end) = pending_route_bounds(local_account, peer_account);
            for entry in index.range(start.as_slice()..=end.as_slice())? {
                let (key, next_retry_at_ms) = entry?;
                if next_retry_at_ms.value() <= now_ms {
                    due_ids.push(decode_pending_index_key(key.value())?.2);
                    if due_ids.len() == limit {
                        break;
                    }
                }
            }
        } else {
            for entry in index.iter()? {
                let (key, next_retry_at_ms) = entry?;
                if next_retry_at_ms.value() > now_ms {
                    continue;
                }
                let (from_account, to_account, delivery_id) =
                    decode_pending_index_key(key.value())?;
                if local_account.is_none_or(|local_account| from_account == local_account)
                    && peer_account.is_none_or(|peer_account| to_account == peer_account)
                {
                    due_ids.push(delivery_id);
                    if due_ids.len() == limit {
                        break;
                    }
                }
            }
        }
        let outbox = read.open_table(schema::OUTBOX)?;
        let revisions = read.open_table(schema::OUTBOX_REVISIONS)?;
        let mut due = Vec::with_capacity(due_ids.len());
        for delivery_id in due_ids {
            let meta =
                outbox
                    .get(delivery_id.as_bytes().as_slice())?
                    .ok_or(OutboxStoreError::Corrupt(
                        "pending index row has no outbox delivery",
                    ))?;
            let meta = decode_meta(meta.value())?;
            if meta.state != OutboxState::Pending || meta.next_retry_at_ms > now_ms {
                return Err(OutboxStoreError::Corrupt(
                    "pending index row disagrees with its delivery",
                ));
            }
            let revision_key = revision_key(delivery_id, meta.active_revision);
            let envelope =
                revisions
                    .get(revision_key.as_slice())?
                    .ok_or(OutboxStoreError::Corrupt(
                        "active outbox revision is missing",
                    ))?;
            due.push(OutboxDelivery {
                state: meta.state,
                envelope: decode_revision(envelope.value())?,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
            });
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
        let author = historical_receipt_author(&verified, historical_manifest)?;
        self.apply_receipt_in_write_transaction(
            verified,
            ReceiptSettlementAuthority::Historical(author),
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
        let author = historical_receipt_author(&verified, historical_manifest)?;
        self.apply_direct_receipt_attempt_by_historical_author_with_outcome(
            verified,
            author,
            observed_at_ms,
        )
    }

    /// Settles a direct receipt whose artifact authority resolved the receiving device's entry
    /// (`hub_viewbase::evaluate_standalone_receipt_authorship`), also below a base checkpoint.
    pub fn apply_direct_receipt_attempt_by_historical_author_with_outcome(
        &self,
        verified: VerifiedReceipt,
        historical_author: &ActiveDeviceEntry,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
        self.apply_receipt_in_write_transaction(
            verified,
            ReceiptSettlementAuthority::Historical(historical_author),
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
        // A late receipt (never-brick R4) is checked against the peer's current manifest, read
        // with its frontier guard before the write so the write only compares the frontier.
        // Review minor (land/c2): whether the delivery was given up is read again inside the
        // write; one given up between the two reads is read once more with its guard, so a
        // real receipt racing the give-up sweep is never refused for want of one.
        let historical = matches!(authority, ReceiptSettlementAuthority::Historical(_));
        let mut late_guard = if historical {
            self.late_receipt_guard(receipt)?
        } else {
            None
        };
        let mut write = crate::durable_write(&self.store.database())?;
        if historical
            && late_guard.is_none()
            && delivery_given_up_in_write(&write, receipt.unsigned.delivery_id)?
        {
            drop(write);
            late_guard = self.late_receipt_guard(receipt)?;
            write = crate::durable_write(&self.store.database())?;
        }
        let outcome = apply_receipt_in_write(
            &write,
            receipt,
            &canonical_receipt,
            authority,
            late_guard.as_ref(),
            observed_at_ms,
            record_direct_attempt,
        )?;
        write.commit()?;
        Ok(outcome)
    }

    /// For a receipt naming a delivery given up as not delivered: the peer's current authority
    /// and the frontier it was read at (hostile audit of land/c2), else `None`.
    fn late_receipt_guard(
        &self,
        receipt: &Receipt,
    ) -> Result<Option<crate::PeerGovernanceFrontierGuard>, OutboxStoreError> {
        let unsigned = &receipt.unsigned;
        let read = self.store.database().begin_read()?;
        let given_up = read
            .open_table(schema::OUTBOX)?
            .get(unsigned.delivery_id.as_bytes().as_slice())?
            .map(|meta| decode_meta(meta.value()))
            .transpose()?
            .is_some_and(|meta| meta.state == OutboxState::DeadLetter);
        if !given_up {
            return Ok(None);
        }
        let (_, guard) = crate::peer_governance::snapshot_with_guard_in_read(
            &read,
            unsigned.sender_account,
            unsigned.receiver_account,
        )?;
        Ok(Some(guard))
    }

    fn transition_terminal(
        &self,
        delivery_id: DeliveryId,
        target: OutboxState,
        now_ms: u64,
        require_expiry: bool,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let status =
            self.transition_terminal_in_write(&write, delivery_id, target, now_ms, require_expiry)?;
        write.commit()?;
        Ok(status)
    }

    pub(super) fn transition_terminal_in_write(
        &self,
        write: &redb::WriteTransaction,
        delivery_id: DeliveryId,
        target: OutboxState,
        now_ms: u64,
        require_expiry: bool,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        let status;
        {
            let mut outbox = write.open_table(schema::OUTBOX)?;
            let mut revisions = write.open_table(schema::OUTBOX_REVISIONS)?;
            let mut usage = write.open_table(schema::OUTBOX_USAGE)?;
            let mut receipts = write.open_table(schema::OUTBOX_RECEIPTS)?;
            let mut attempts = write.open_table(schema::OUTBOX_ATTEMPTS)?;
            let mut terminal_index = write.open_table(schema::OUTBOX_TERMINAL_INDEX)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            let revision_key = revision_key(delivery_id, meta.active_revision);
            let revision =
                revisions
                    .get(revision_key.as_slice())?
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
            if require_expiry
                && envelope
                    .expires_at_ms
                    .is_none_or(|expires_at_ms| expires_at_ms > now_ms)
            {
                return Err(OutboxStoreError::NotExpired);
            }
            drop(revision);
            if target == OutboxState::DeadLetter {
                meta.ext.given_up = Some(given_up_digest(
                    envelope.packet_id,
                    envelope.recipient_manifest_id,
                ));
            }
            if target == OutboxState::Cancelled {
                super::mailbox::cancel_compact(
                    write,
                    meta.sender.account_id,
                    delivery_id,
                    meta.active_revision,
                    now_ms,
                )?;
                // A friend decision a newer one replaced takes the ticket exchange waiting on
                // it along: that exchange is never sent before its decision.
                if envelope.kind == PacketKind::FRIEND_DECISION {
                    crate::mailbox::send_intent::cancel_follow_up_in_write(
                        write,
                        delivery_id,
                        now_ms,
                    )
                    .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
                }
            }
            prune_terminal_history(
                write,
                &mut outbox,
                &mut terminal_index,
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
                .get(USAGE_KEY)?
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
            usage.insert(USAGE_KEY, usage_value.as_slice())?;
            meta.state = target;
            meta.next_retry_at_ms = 0;
            meta.envelope_bytes = 0;
            meta.terminal_at_ms = Some(now_ms);
            let encoded = encode_meta(&meta)?;
            outbox.insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())?;
            reindex_pending_in_write(write, delivery_id, &meta)?;
            insert_terminal_index(&mut terminal_index, now_ms, delivery_id)?;
            status = OutboxStatus {
                state: target,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: 0,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: meta.terminal_at_ms,
            };
        }
        Ok(status)
    }

    pub fn audit(&self, sender: SenderSelector) -> Result<(), OutboxStoreError> {
        let read = self.store.database().begin_read()?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let revisions = read.open_table(schema::OUTBOX_REVISIONS)?;
        let usage = read.open_table(schema::OUTBOX_USAGE)?;
        let allocators = read.open_table(schema::PACKET_ALLOCATORS)?;
        let usage_bytes = usage.get(USAGE_KEY)?.map(|value| value.value().to_vec());
        let persisted_usage = usage_bytes.as_deref().map(decode_usage).transpose()?;
        let allocator_key = sender_key(sender);
        let allocator_bytes = allocators
            .get(allocator_key.as_slice())?
            .map(|value| value.value().to_vec());
        let persisted_allocator = allocator_bytes
            .as_deref()
            .map(decode_allocator)
            .transpose()?;
        audit_indexes(
            &outbox,
            &revisions,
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
    late_guard: Option<&crate::PeerGovernanceFrontierGuard>,
    observed_at_ms: u64,
    record_direct_attempt: bool,
) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
    let unsigned = &receipt.unsigned;
    if let ReceiptSettlementAuthority::Historical(author) = &authority {
        hub_crypto::verify_receipt_signature(author, receipt)
            .map_err(|_| OutboxStoreError::ReceiptAuthorityMismatch)?;
    }
    let mut outbox = write.open_table(schema::OUTBOX)?;
    let mut revisions = write.open_table(schema::OUTBOX_REVISIONS)?;
    let mut receipts = write.open_table(schema::OUTBOX_RECEIPTS)?;
    let mut attempts = write.open_table(schema::OUTBOX_ATTEMPTS)?;
    let mut usage = write.open_table(schema::OUTBOX_USAGE)?;
    let mut terminal_index = write.open_table(schema::OUTBOX_TERMINAL_INDEX)?;
    let meta_bytes = outbox
        .get(unsigned.delivery_id.as_bytes().as_slice())?
        .ok_or(OutboxStoreError::DeliveryNotFound)?
        .value()
        .to_vec();
    let mut meta = decode_meta(&meta_bytes)?;
    if meta.state == OutboxState::DeadLetter {
        return apply_late_receipt_in_write(
            write,
            receipt,
            canonical_receipt,
            &authority,
            late_guard,
            meta,
            &mut outbox,
            &mut receipts,
        );
    }
    if meta.state != OutboxState::Pending {
        if meta.state == OutboxState::Delivered {
            let archive_key = receipt_key(
                unsigned.delivery_id,
                unsigned.delivery_revision,
                unsigned.packet_id,
            );
            let archived = receipts
                .get(archive_key.as_slice())?
                .ok_or(OutboxStoreError::ReceiptMismatch)?;
            let archived_receipt: Receipt = decode_canonical_body(archived.value())
                .map_err(|_| OutboxStoreError::Corrupt("archived receipt is not canonical"))?;
            if unsigned.status != ReceiptStatus::RECEIVED
                || unsigned.delivery_revision > meta.active_revision
                || unsigned.sender_account != meta.sender.account_id
                || unsigned.receiver_account != meta.to_account
            {
                return Err(OutboxStoreError::ReceiptMismatch);
            }
            if let ReceiptSettlementAuthority::Current(authority_guard) = &authority
                && (authority_guard.local_account() != unsigned.sender_account
                    || authority_guard.peer_account() != unsigned.receiver_account)
            {
                return Err(OutboxStoreError::PeerGovernanceGuardMismatch);
            }
            if archived_receipt != *receipt {
                // P-MULTI-DEVICE-DM D1: every recipient device answers a fanned-out packet
                // with its own receipt. A later one from another device of the recipient
                // account for the same delivery, revision and packet (the archive key) is
                // already delivered; the first receipt stays archived.
                let first = &archived_receipt.unsigned;
                if first.receiver_account != unsigned.receiver_account
                    || first.recipient_manifest_id != unsigned.recipient_manifest_id
                    || (first.receiving_device == unsigned.receiving_device
                        && first.receiving_device_generation
                            == unsigned.receiving_device_generation)
                {
                    return Err(OutboxStoreError::ReceiptMismatch);
                }
                if let ReceiptSettlementAuthority::Current(authority_guard) = &authority
                    && (authority_guard.refresh_required()
                        || authority_guard.current_manifest().is_some_and(|manifest| {
                            verify_receipt_for_manifest(receipt, manifest).is_err()
                        }))
                {
                    return Err(OutboxStoreError::ReceiptAuthorityMismatch);
                }
            }
            let signal =
                crate::mailbox::send_intent::apply_live_receipt_in_write(write, receipt, None)
                    .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
            if matches!(signal, crate::mailbox::send_intent::LiveSignal::Disabled) {
                return Ok(OutboxReceiptApplyOutcome::SignalDisabled {
                    status: OutboxStatus {
                        state: meta.state,
                        attempt_count: meta.attempt_count,
                        next_retry_at_ms: meta.next_retry_at_ms,
                        last_attempt_at_ms: meta.last_attempt_at_ms,
                        terminal_at_ms: meta.terminal_at_ms,
                    },
                });
            }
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
    if let ReceiptSettlementAuthority::Current(authority_guard) = &authority
        && (authority_guard.local_account() != unsigned.sender_account
            || authority_guard.peer_account() != unsigned.receiver_account)
    {
        return Err(OutboxStoreError::PeerGovernanceGuardMismatch);
    }
    let key = revision_key(unsigned.delivery_id, unsigned.delivery_revision);
    let revision = revisions
        .get(key.as_slice())?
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
    let signal =
        crate::mailbox::send_intent::apply_live_receipt_in_write(write, receipt, Some(&envelope))
            .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
    let status = OutboxStatus {
        state: meta.state,
        attempt_count: meta.attempt_count,
        next_retry_at_ms: meta.next_retry_at_ms,
        last_attempt_at_ms: meta.last_attempt_at_ms,
        terminal_at_ms: meta.terminal_at_ms,
    };
    if matches!(signal, crate::mailbox::send_intent::LiveSignal::Disabled) {
        return Ok(OutboxReceiptApplyOutcome::SignalDisabled { status });
    }
    if matches!(signal, crate::mailbox::send_intent::LiveSignal::Applied)
        && unsigned.delivery_revision != meta.active_revision
    {
        return Ok(OutboxReceiptApplyOutcome::HistoricalSignal { status });
    }
    if record_direct_attempt {
        meta.attempt_count = meta
            .attempt_count
            .checked_add(1)
            .ok_or(OutboxStoreError::AttemptCountExhausted)?;
        meta.last_attempt_at_ms = Some(observed_at_ms);
        let current_attempt_key = attempt_key(unsigned.delivery_id, meta.attempt_count);
        let attempt_value = encode_attempt(observed_at_ms, observed_at_ms);
        attempts.insert(current_attempt_key.as_slice(), attempt_value.as_slice())?;
        if meta.attempt_count > MAX_ATTEMPTS_PER_DELIVERY {
            let expired_key = attempt_key(
                unsigned.delivery_id,
                meta.attempt_count - MAX_ATTEMPTS_PER_DELIVERY,
            );
            attempts
                .remove(expired_key.as_slice())?
                .ok_or(OutboxStoreError::Corrupt(
                    "outbox retained attempt history has a gap",
                ))?;
        }
    }
    prune_terminal_history(
        write,
        &mut outbox,
        &mut terminal_index,
        &mut receipts,
        &mut attempts,
        &revisions,
    )?;
    let usage_bytes = usage
        .get(USAGE_KEY)?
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
    if receipts.get(archive_key.as_slice())?.is_some() {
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
    receipts.insert(archive_key.as_slice(), canonical_receipt)?;
    let usage_value = encode_usage(next_usage);
    usage.insert(USAGE_KEY, usage_value.as_slice())?;
    meta.state = OutboxState::Delivered;
    meta.next_retry_at_ms = 0;
    meta.envelope_bytes = 0;
    meta.terminal_at_ms = Some(observed_at_ms);
    let encoded = encode_meta(&meta)?;
    outbox.insert(
        unsigned.delivery_id.as_bytes().as_slice(),
        encoded.as_slice(),
    )?;
    reindex_pending_in_write(write, unsigned.delivery_id, &meta)?;
    insert_terminal_index(&mut terminal_index, observed_at_ms, unsigned.delivery_id)?;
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
        },
    })
}

/// Hostile audit of land/c2 (B2.4): the kinds of automatic delivery -- answers this device's user
/// did not write -- each latest-state per peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutomaticKind {
    ProfileCard = 1,
    ProfileCardAsk = 2,
    ResyncAnswer = 3,
}

impl AutomaticKind {
    fn of(content_type: &str, resync_answer: bool) -> Option<Self> {
        if resync_answer {
            return Some(Self::ResyncAnswer);
        }
        match content_type {
            hub_core::profile_card::PROFILE_CARD_CONTENT_TYPE => Some(Self::ProfileCard),
            hub_core::profile_card::PROFILE_CARD_REQUEST_CONTENT_TYPE => Some(Self::ProfileCardAsk),
            _ => None,
        }
    }
}

/// The automatic-delivery row of one kind from `local` to `peer`.
fn automatic_key(local: AccountId, peer: AccountId, kind: AutomaticKind) -> [u8; 65] {
    let mut key = [0_u8; 65];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..64].copy_from_slice(peer.as_bytes());
    key[64] = kind as u8;
    key
}

impl OutboxRepository<'_> {
    /// Cancels the delivery of `kind` still pending from `local` to `peer`, which a newer one
    /// replaces: each automatic kind is latest-state per peer, so a peer holds at most one
    /// pending delivery of each and never fills the shared queue. Reads one row.
    fn replace_pending_automatic_in_write(
        &self,
        write: &redb::WriteTransaction,
        local: AccountId,
        peer: AccountId,
        kind: AutomaticKind,
    ) -> Result<(), OutboxStoreError> {
        let pending = |id: DeliveryId| -> Result<bool, OutboxStoreError> {
            let outbox = write.open_table(schema::OUTBOX)?;
            Ok(match outbox.get(id.as_bytes().as_slice())? {
                Some(meta) => decode_meta(meta.value())?.state == OutboxState::Pending,
                None => false,
            })
        };
        let held = |kind: AutomaticKind| -> Result<Option<DeliveryId>, OutboxStoreError> {
            let table = write.open_table(schema::OUTBOX_AUTOMATIC)?;
            let row = table.get(automatic_key(local, peer, kind).as_slice())?;
            Ok(match row {
                Some(value) => {
                    Some(DeliveryId::from_bytes(value.value().try_into().map_err(
                        |_| OutboxStoreError::Corrupt("automatic delivery row"),
                    )?))
                }
                None => None,
            })
        };
        if let Some(replaced) = held(kind)? {
            if pending(replaced)? {
                self.transition_terminal_in_write(
                    write,
                    replaced,
                    OutboxState::Cancelled,
                    hub_core::time::unix_now_ms_saturating(),
                    false,
                )?;
            }
            write
                .open_table(schema::OUTBOX_AUTOMATIC)?
                .remove(automatic_key(local, peer, kind).as_slice())?;
        }
        Ok(())
    }
}

/// Whether the delivery `delivery_id` is given up as not delivered, read inside `write`.
fn delivery_given_up_in_write(
    write: &redb::WriteTransaction,
    delivery_id: DeliveryId,
) -> Result<bool, OutboxStoreError> {
    Ok(write
        .open_table(schema::OUTBOX)?
        .get(delivery_id.as_bytes().as_slice())?
        .map(|meta| decode_meta(meta.value()))
        .transpose()?
        .is_some_and(|meta| meta.state == OutboxState::DeadLetter))
}

/// The digest a given-up delivery keeps of its last revision's packet and recipient manifest.
fn given_up_digest(
    packet_id: hub_core::ids::PacketId,
    recipient_manifest_id: hub_core::ids::ManifestId,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.outbox.given-up-revision.v1");
    hasher.update(packet_id.as_bytes());
    hasher.update(recipient_manifest_id.as_bytes());
    *hasher.finalize().as_bytes()
}

/// Never-brick R4: a delivery given up as not delivered whose receipt still arrives (the peer
/// came back while a copy was held) was delivered after all: a real receipt is never ignored.
/// Its revisions are gone, so the receipt is matched by what the given-up row still names: its
/// own delivery id (only this device makes it), its route, the given-up revision itself and
/// that revision's packet id and recipient manifest id (kept as one digest). The peer's
/// signature was verified by the caller; hostile audit of land/c2: the receiving device must
/// also be active in the peer's current manifest, whatever closure the receipt was judged
/// under, so a device the peer revoked since never settles it. The row keeps its terminal
/// time and terminal index entry and archives the receipt.
#[allow(clippy::too_many_arguments)]
fn apply_late_receipt_in_write(
    write: &redb::WriteTransaction,
    receipt: &Receipt,
    canonical_receipt: &[u8],
    authority: &ReceiptSettlementAuthority<'_>,
    late_guard: Option<&crate::PeerGovernanceFrontierGuard>,
    mut meta: DeliveryMeta,
    outbox: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    receipts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<OutboxReceiptApplyOutcome, OutboxStoreError> {
    let unsigned = &receipt.unsigned;
    if unsigned.status != ReceiptStatus::RECEIVED
        || unsigned.delivery_revision != meta.active_revision
        || unsigned.sender_account != meta.sender.account_id
        || unsigned.receiver_account != meta.to_account
        || meta.ext.given_up
            != Some(given_up_digest(
                unsigned.packet_id,
                unsigned.recipient_manifest_id,
            ))
    {
        return Err(OutboxStoreError::ReceiptMismatch);
    }
    let guard = match authority {
        ReceiptSettlementAuthority::Current(guard) => *guard,
        ReceiptSettlementAuthority::Historical(_) => {
            late_guard.ok_or(OutboxStoreError::ReceiptAuthorityMismatch)?
        }
    };
    if guard.local_account() != unsigned.sender_account
        || guard.peer_account() != unsigned.receiver_account
    {
        return Err(OutboxStoreError::PeerGovernanceGuardMismatch);
    }
    match crate::peer_governance::assert_frontier_guard_in_write(write, guard) {
        Ok(()) => {}
        Err(crate::PeerGovernanceStoreError::FrontierChanged) => {
            return Err(OutboxStoreError::PeerGovernanceFrontierChanged);
        }
        Err(error) => return Err(error.into()),
    }
    if guard.refresh_required()
        || !guard.current_manifest().is_some_and(|manifest| {
            manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == unsigned.receiving_device
                        && entry.device_generation == unsigned.receiving_device_generation
                })
        })
    {
        return Err(OutboxStoreError::ReceiptAuthorityMismatch);
    }
    if let ReceiptSettlementAuthority::Current(authority_guard) = authority
        && authority_guard
            .current_manifest()
            .is_some_and(|manifest| verify_receipt_for_manifest(receipt, manifest).is_err())
    {
        return Err(OutboxStoreError::ReceiptAuthorityMismatch);
    }
    let archive_key = receipt_key(
        unsigned.delivery_id,
        unsigned.delivery_revision,
        unsigned.packet_id,
    );
    if receipts.get(archive_key.as_slice())?.is_none() {
        receipts.insert(archive_key.as_slice(), canonical_receipt)?;
    }
    meta.state = OutboxState::Delivered;
    let encoded = encode_meta(&meta)?;
    outbox.insert(
        unsigned.delivery_id.as_bytes().as_slice(),
        encoded.as_slice(),
    )?;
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
        },
    })
}

fn require_pending_delivery_for_route_in_read<O, R>(
    outbox: &O,
    revisions: &R,
    local_account_id: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<OutboxDelivery, OutboxStoreError>
where
    O: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let meta = outbox
        .get(delivery_id.as_bytes().as_slice())?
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
        .get(revision_key(delivery_id, meta.active_revision).as_slice())?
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
    Ok(OutboxDelivery {
        state: OutboxState::Pending,
        envelope,
        attempt_count: meta.attempt_count,
        next_retry_at_ms: meta.next_retry_at_ms,
    })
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
        Err(crate::account_view::AcceptedContactInWriteError::AccountViewUnavailable) => {
            Err(OutboxStoreError::AccountViewUnavailable)
        }
    }
}

type AuthoredRelationship<'a> = (
    AccountId,
    RelationshipEventId,
    &'a RelationshipLaneReduction,
    &'a [RelationshipDocumentRecord],
    Option<&'a crate::relationship::PreparedRelationshipGrowthAdmission>,
);
