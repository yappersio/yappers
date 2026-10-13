use super::*;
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
            None,
            Some(MessageArchiveHook {
                local_device,
                plaintext,
                admitted_at_ms,
                completes,
                carry_to_siblings,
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
            Some(control),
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
            Option<&crate::relationship::PreparedRelationshipGrowthAdmission>,
        )>,
        expected_frontier: Option<&[GovernanceOpId]>,
        stream_control: Option<crate::stream_session::StreamControl<'_>>,
        audio_control: Option<crate::AudioControl<'_>>,
        message_archive: Option<MessageArchiveHook<'_>>,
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
                stream_control,
                audio_control,
                message_archive.as_ref(),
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
            Option<&crate::relationship::PreparedRelationshipGrowthAdmission>,
        )>,
        expected_frontier: Option<&[GovernanceOpId]>,
        stream_control: Option<crate::stream_session::StreamControl<'_>>,
        audio_control: Option<crate::AudioControl<'_>>,
        message_archive: Option<&MessageArchiveHook<'_>>,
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
            let delivery_id = allocate_delivery_id(&outbox, entropy)?;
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
            if !delivery_absent || !revision_absent || !sequence_absent {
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
                revision_absent,
                sequence_absent,
                nonce_absent,
            }
        };
        let allocation = preflight.allocation;
        let (envelope, payload_source) = build(allocation, entropy)?;
        validate_envelope(&envelope, allocation, sender, to_account)?;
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
            outbox
                .insert(
                    allocation.delivery_id.as_bytes().as_slice(),
                    meta_bytes.as_slice(),
                )
                .map_err(StoreError::from)?;
            reindex_pending_in_write(&write, allocation.delivery_id, &meta)?;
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
            let evidence_usage_value = encode_evidence_usage(next_evidence_count(evidence_count)?);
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
            if let Some(mark) = carrier {
                crate::message_archive::note_carrier_in_write(
                    &write,
                    mark,
                    prepared,
                    hook.admitted_at_ms,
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
        // A control this device authors carries its own clock reading as its creation time; the
        // session stores judge their rows' retention horizons against it.
        if let Some(control) = stream_control {
            crate::stream_session::record_control_in_write(
                &write,
                sender.account_id,
                &delivery.envelope,
                control,
                delivery.envelope.created_at_ms,
            )?;
        }
        if let Some(control) = audio_control {
            crate::audio_session::record_control_in_write(
                &write,
                sender.account_id,
                &delivery.envelope,
                control,
                delivery.envelope.created_at_ms,
            )?;
        }
        write.commit().map_err(StoreError::from)?;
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let mut ids = Vec::with_capacity(limit + 1);
        for row in outbox
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = row.map_err(StoreError::from)?;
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
        self.refresh_revision_inner(delivery_id, None, entropy, |allocation, entropy| {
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
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(envelope, source)| (envelope, Some(source)))
            },
        )
    }

    fn refresh_revision_inner<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: Option<&[GovernanceOpId]>,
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
        let write = durable_write(&self.store.database())?;
        let delivery;
        let replaced;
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
            let evidence_count = next_evidence_count(decode_evidence_usage(&evidence_bytes)?)?;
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
            let evidence_value = encode_evidence_usage(evidence_count);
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
            reindex_pending_in_write(&write, delivery_id, &meta)?;
            replaced = current_envelope;
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                mailbox_copy: meta.mailbox_copy,
            };
        }
        // The delivery keeps one activity row, at its newest revision.
        crate::local_packet_activity::remove_sent_in_write(&write, &replaced)?;
        crate::local_packet_activity::insert_in_write(
            &write,
            &crate::PacketActivityRecord::sent(&delivery.envelope)?,
        )?;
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

    pub fn require_pending_delivery_for_route(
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
        require_pending_delivery_for_route_in_read(
            &outbox,
            &revisions,
            &sequences,
            &nonces,
            local_account_id,
            peer_account_id,
            delivery_id,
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
        let write = durable_write(&self.store.database())?;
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
            reindex_pending_in_write(&write, delivery_id, &meta)?;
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
        let write = durable_write(&self.store.database())?;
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
        let write = durable_write(&self.store.database())?;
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

    /// Cancels a pending delivery of this conversation in one durable write. Missing or
    /// terminal deliveries are left unchanged, including DMs archived from a sibling.
    pub fn cancel_pending_for_route(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<bool, OutboxStoreError> {
        let write = durable_write(&self.store.database())?;
        let cancelled = self.cancel_pending_for_route_in_write(
            &write,
            local_account,
            peer_account,
            delivery_id,
            cancelled_at_ms,
        )?;
        write.commit().map_err(StoreError::from)?;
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
            let outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let Some(value) = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
            else {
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

    /// Due deliveries in delivery-id order. A route's sweep ranges over that route's rows of the
    /// pending index; the other queries read the pending index, which the pending quota bounds,
    /// and never the terminal history.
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let index = read
            .open_table(schema::OUTBOX_PENDING_ROUTES)
            .map_err(StoreError::from)?;
        let mut due_ids = Vec::new();
        if let (Some(local_account), Some(peer_account)) = (local_account, peer_account) {
            let (start, end) = pending_route_bounds(local_account, peer_account);
            for entry in index
                .range(start.as_slice()..=end.as_slice())
                .map_err(StoreError::from)?
            {
                let (key, next_retry_at_ms) = entry.map_err(StoreError::from)?;
                if next_retry_at_ms.value() <= now_ms {
                    due_ids.push(decode_pending_index_key(key.value())?.2);
                    if due_ids.len() == limit {
                        break;
                    }
                }
            }
        } else {
            for entry in index.iter().map_err(StoreError::from)? {
                let (key, next_retry_at_ms) = entry.map_err(StoreError::from)?;
                if next_retry_at_ms.value() > now_ms {
                    continue;
                }
                let (from_account, to_account, delivery_id) =
                    decode_pending_index_key(key.value())?;
                if local_account.is_none_or(|local_account| from_account == local_account)
                    && peer_account.is_none_or(|peer_account| to_account == peer_account)
                {
                    due_ids.push(delivery_id);
                }
            }
            due_ids.sort_unstable();
            due_ids.truncate(limit);
        }
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let mut due = Vec::with_capacity(due_ids.len());
        for delivery_id in due_ids {
            let meta = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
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
            let envelope = revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "active outbox revision is missing",
                ))?;
            due.push(OutboxDelivery {
                state: meta.state,
                envelope: decode_revision(envelope.value())?,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                mailbox_copy: meta.mailbox_copy,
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
        let write = durable_write(&self.store.database())?;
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
        let write = durable_write(&self.store.database())?;
        let status =
            self.transition_terminal_in_write(&write, delivery_id, target, now_ms, require_expiry)?;
        write.commit().map_err(StoreError::from)?;
        Ok(status)
    }

    fn transition_terminal_in_write(
        &self,
        write: &redb::WriteTransaction,
        delivery_id: DeliveryId,
        target: OutboxState,
        now_ms: u64,
        require_expiry: bool,
    ) -> Result<OutboxStatus, OutboxStoreError> {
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
            let mut terminal_index = write
                .open_table(schema::OUTBOX_TERMINAL_INDEX)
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
            if require_expiry
                && envelope
                    .expires_at_ms
                    .is_none_or(|expires_at_ms| expires_at_ms > now_ms)
            {
                return Err(OutboxStoreError::NotExpired);
            }
            drop(revision);
            prune_terminal_history(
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
    let mut terminal_index = write
        .open_table(schema::OUTBOX_TERMINAL_INDEX)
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
    prune_terminal_history(
        &mut outbox,
        &mut terminal_index,
        &mut receipts,
        &mut attempts,
        &revisions,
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

fn require_pending_delivery_for_route_in_read<O, R, S, N>(
    outbox: &O,
    revisions: &R,
    sequences: &S,
    nonces: &N,
    local_account_id: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<OutboxDelivery, OutboxStoreError>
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
    Ok(OutboxDelivery {
        state: OutboxState::Pending,
        envelope,
        attempt_count: meta.attempt_count,
        next_retry_at_ms: meta.next_retry_at_ms,
        mailbox_copy: meta.mailbox_copy,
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
