#![allow(dead_code)]
use super::store_api as hub_store;
use super::*;

pub(super) struct RecoveredPublicationFixture {
    pub(super) candidate: StagedRelationshipPublication,
    pub(super) current_peer_governance: PeerGovernanceSnapshot,
    pub(super) current_lane: RelationshipLaneReduction,
    pub(super) publication: ValidatedRelationshipDocumentPublication,
}

pub(super) struct Fixture {
    pub(super) root: hub_crypto::RootSigningKey,
    pub(super) device: DeviceKeyBundle,
    pub(super) peer: AccountId,
    pub(super) peer_root: hub_crypto::RootSigningKey,
    pub(super) peer_device: DeviceKeyBundle,
    pub(super) sender_manifest: DeviceManifest,
    pub(super) initial_sender_manifest: DeviceManifest,
    pub(super) peer_manifest: DeviceManifest,
    pub(super) peer_authorize: GovernanceEnvelope,
    pub(super) sender_governance: RelationshipGovernanceEvidence,
    pub(super) initial_sender_governance: RelationshipGovernanceEvidence,
    pub(super) governance: CompleteGovernance,
    pub(super) initial_governance: CompleteGovernance,
    pub(super) manifest_id: ManifestId,
    pub(super) alternate_manifest_id: ManifestId,
    pub(super) catalog: ManifestCatalog,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut ScriptEntropy::new()).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([8; 32]);
        let authorize = root
            .authorize_device(
                &device,
                endpoint_secret.endpoint_id(),
                MailboxInboxId::from_bytes([9; 32]),
                refs([]),
                0,
            )
            .unwrap();
        let initial_governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = initial_governance.reduction().manifest.clone().unwrap();
        let initial_sender_governance =
            RelationshipGovernanceEvidence::new(vec![authorize.clone()]).unwrap();
        let alternate = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[14; 32], [15; 32], [16; 32]],
                index: 0,
            },
        )
        .unwrap();
        let alternate_authorize = root
            .authorize_device(
                &alternate,
                IrohEndpointId::from_bytes([18; 32]),
                MailboxInboxId::from_bytes([19; 32]),
                refs([authorize.unsigned.governance_op_id]),
                1,
            )
            .unwrap();
        let operations = [authorize.clone(), alternate_authorize];
        let governance = validate_complete_governance(root.account_id(), &operations).unwrap();
        let mut sender_governance = operations.to_vec();
        sender_governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let sender_governance = RelationshipGovernanceEvidence::new(sender_governance).unwrap();
        let alternate_manifest = governance.reduction().manifest.clone().unwrap();
        let peer_root = AccountMnemonic::import(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let peer_device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[24; 32], [25; 32], [26; 32]],
                index: 0,
            },
        )
        .unwrap();
        let peer_authorize = peer_root
            .authorize_device(
                &peer_device,
                IrohEndpointId::from_bytes([28; 32]),
                MailboxInboxId::from_bytes([29; 32]),
                refs([]),
                0,
            )
            .unwrap();
        let peer_governance = validate_complete_governance(
            peer_root.account_id(),
            std::slice::from_ref(&peer_authorize),
        )
        .unwrap();
        let peer_manifest = peer_governance.reduction().manifest.clone().unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, std::slice::from_ref(&authorize))
            .unwrap();
        catalog
            .validate_and_insert(&alternate_manifest, &operations)
            .unwrap();
        catalog
            .validate_and_insert(&peer_manifest, std::slice::from_ref(&peer_authorize))
            .unwrap();
        Self {
            root,
            device,
            peer: peer_root.account_id(),
            peer_root,
            peer_device,
            sender_manifest: alternate_manifest.clone(),
            initial_sender_manifest: manifest.clone(),
            peer_manifest,
            peer_authorize,
            sender_governance,
            initial_sender_governance,
            governance,
            initial_governance,
            manifest_id: manifest.manifest_id,
            alternate_manifest_id: alternate_manifest.manifest_id,
            catalog,
        }
    }

    pub(super) fn account(&self) -> AccountId {
        self.root.account_id()
    }

    pub(super) fn prepare_recovered_publication(
        &self,
        store: &Store,
        marker: u8,
    ) -> RecoveredPublicationFixture {
        let event = self.event(1, None, marker);
        let staged_lane =
            self.reduce_with_governance(&self.initial_governance, std::slice::from_ref(&event));
        let (packet, _plaintext) = self.relationship_packet_with_manifest(
            &event,
            u64::from(marker),
            marker,
            &self.initial_sender_manifest,
        );
        let staging =
            self.staging_with_governance(&packet, &event, self.initial_sender_governance.clone());
        store
            .relationships()
            .receive_staged_relationship(&packet, &staging, &staged_lane, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        let candidate = store
            .relationships()
            .load_staged_publication(self.peer, packet.envelope().packet_id)
            .unwrap()
            .unwrap();
        store
            .peer_governance()
            .merge_verified_closure(self.peer, self.account(), self.sender_governance.as_slice())
            .unwrap();
        let current_peer_governance = store
            .peer_governance()
            .snapshot(self.peer, self.account())
            .unwrap()
            .unwrap();
        let current_lane = self.reduce(std::slice::from_ref(&event));
        let publication = prepare_relationship_document_publication(
            staging.relationship_descriptor.clone(),
            None,
            staging.records.as_slice(),
        )
        .unwrap();
        RecoveredPublicationFixture {
            candidate,
            current_peer_governance,
            current_lane,
            publication,
        }
    }

    pub(super) fn sender_governance_after_current(&self) -> Vec<GovernanceEnvelope> {
        let device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[72; 32], [73; 32], [74; 32]],
                index: 0,
            },
        )
        .unwrap();
        let references = GovernanceRefs::new(
            self.sender_manifest
                .id_body
                .governance_heads
                .as_slice()
                .to_vec(),
        )
        .unwrap();
        let authorization = self
            .root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([75; 32]),
                self.sender_manifest.id_body.mailbox_inbox_id,
                references,
                2,
            )
            .unwrap();
        let mut operations = self.sender_governance.as_slice().to_vec();
        operations.push(authorization);
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        operations
    }

    pub(super) fn authority_guard(&self, store: &Store) -> hub_store::PeerGovernanceFrontierGuard {
        store
            .peer_governance()
            .snapshot_with_guard(self.peer, self.account())
            .unwrap()
            .1
    }

    pub(super) fn governance_after_peer_revoke(&self) -> Vec<GovernanceEnvelope> {
        let replacement = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[61; 32], [62; 32], [63; 32]],
                index: 0,
            },
        )
        .unwrap();
        let authorization = self
            .peer_root
            .authorize_device(
                &replacement,
                IrohEndpointId::from_bytes([64; 32]),
                self.peer_manifest.id_body.mailbox_inbox_id,
                refs([self.peer_authorize.unsigned.governance_op_id]),
                1,
            )
            .unwrap();
        let revoke = self
            .peer_root
            .revoke_device(
                self.peer_device.device_id(),
                self.peer_device.generation(),
                0,
                None,
                refs([authorization.unsigned.governance_op_id]),
                2,
            )
            .unwrap();
        vec![self.peer_authorize.clone(), authorization, revoke]
    }

    pub(super) fn selector(&self) -> RelationshipLaneSelector {
        RelationshipLaneSelector {
            event_account: self.account(),
            peer_account: self.peer,
            device_id: self.device.device_id(),
            device_generation: 1,
        }
    }

    pub(super) fn event(
        &self,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        self.event_with_manifest(self.manifest_id, sequence, previous, marker)
    }

    pub(super) fn event_with_manifest(
        &self,
        manifest_id: ManifestId,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let payload = RelationshipContactRequested {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: self.peer,
            display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
            avatar_included: false,
        };
        let id_body = RelationshipEventIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account(),
            peer_account: self.peer,
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest_id,
            lane_seq: sequence,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        self.device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            })
            .unwrap()
    }

    pub(super) fn decision_event(
        &self,
        request: &SignedRelationshipEvent,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let requested = decode_canonical_body::<RelationshipContactRequested>(
            request.unsigned.id_body.event_body.as_slice(),
        )
        .unwrap();
        let payload = RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: requested.request_id,
            peer_account: self.account(),
            requested_event_id: request.unsigned.event_id,
        };
        let id_body = RelationshipEventIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.peer,
            peer_account: self.account(),
            author_device_id: self.peer_device.device_id(),
            author_device_generation: self.peer_device.generation(),
            author_manifest_id: self.peer_manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(vec![request.unsigned.event_id])
                .unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
            event_body: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        self.peer_device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            })
            .unwrap()
    }

    pub(super) fn reduce_decision(
        &self,
        event: &SignedRelationshipEvent,
    ) -> RelationshipLaneReduction {
        let governance =
            validate_complete_governance(self.peer, std::slice::from_ref(&self.peer_authorize))
                .unwrap();
        reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: self.peer,
                peer_account: self.account(),
                device_id: self.peer_device.device_id(),
                device_generation: self.peer_device.generation(),
            },
            governance: &governance,
            events: std::slice::from_ref(event),
            freeze_openings: &[],
            manifests: &self.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap()
    }

    pub(super) fn reduce(&self, events: &[SignedRelationshipEvent]) -> RelationshipLaneReduction {
        self.reduce_with_governance(&self.governance, events)
    }

    pub(super) fn reduce_with_governance(
        &self,
        governance: &CompleteGovernance,
        events: &[SignedRelationshipEvent],
    ) -> RelationshipLaneReduction {
        reduce_relationship_lane(RelationshipLaneInput {
            selector: self.selector(),
            governance,
            events,
            freeze_openings: &[],
            manifests: &self.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap()
    }

    pub(super) fn relationship_packet(
        &self,
        event: &SignedRelationshipEvent,
        sequence: u64,
        marker: u8,
    ) -> (VerifiedPacket, Vec<u8>) {
        self.relationship_packet_with_manifest(event, sequence, marker, &self.sender_manifest)
    }

    pub(super) fn relationship_packet_with_manifest(
        &self,
        event: &SignedRelationshipEvent,
        sequence: u64,
        marker: u8,
        sender_manifest: &DeviceManifest,
    ) -> (VerifiedPacket, Vec<u8>) {
        self.relationship_packet_with_evidence(
            event,
            sequence,
            marker,
            sender_manifest,
            std::slice::from_ref(event),
            &[],
        )
    }

    pub(super) fn relationship_packet_with_evidence(
        &self,
        event: &SignedRelationshipEvent,
        sequence: u64,
        marker: u8,
        sender_manifest: &DeviceManifest,
        events: &[SignedRelationshipEvent],
        trailing_plaintext: &[u8],
    ) -> (VerifiedPacket, Vec<u8>) {
        let selected = decode_canonical_body::<RelationshipContactRequested>(
            event.unsigned.id_body.event_body.as_slice(),
        )
        .unwrap();
        let sender_entry = sender_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.device.device_id())
            .unwrap();
        let card = self
            .device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: sender_entry.iroh_endpoint_id,
                route: None,
                manifest_id: sender_manifest.manifest_id,
                manifest_generation: sender_manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([50; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: sender_manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap();
        let payload = FriendRequestPayload {
            version: WireVersion::new(),
            request_id: selected.request_id,
            proof: RelationshipLaneProofCarrier::active(
                hub_core::relationship::RelationshipLaneProof {
                    version: WireVersion::new(),
                    target_event_id: event.unsigned.event_id,
                    events: hub_core::relationship::RelationshipLaneEvents::new(events.to_vec())
                        .unwrap(),
                },
            ),
            return_hub_card: card,
            display_name: selected.display_name,
            small_avatar: None,
            ext: Default::default(),
        };
        let mut plaintext = encode_canonical_body(&payload).unwrap();
        plaintext.extend_from_slice(trailing_plaintext);
        let envelope = encrypt_packet(
            &self.device,
            sender_manifest,
            &self.peer_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: sequence,
                created_at_ms: 1_000 + sequence,
                expires_at_ms: None,
                kind: PacketKind::FRIEND_REQUEST,
                content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut PatternEntropy(marker),
        )
        .unwrap();
        decrypt_verified_packet(
            &self.peer_device,
            &self.peer_manifest,
            sender_manifest,
            &envelope,
            10_000,
        )
        .map(|verified| {
            let plaintext = verified.plaintext().to_vec();
            (verified, plaintext)
        })
        .unwrap()
    }

    pub(super) fn decision_packet(
        &self,
        request: &SignedRelationshipEvent,
        decision: &SignedRelationshipEvent,
        sequence: u64,
        marker: u8,
    ) -> (VerifiedPacket, Vec<u8>) {
        let requested = decode_canonical_body::<RelationshipContactRequested>(
            request.unsigned.id_body.event_body.as_slice(),
        )
        .unwrap();
        let sender_entry = self
            .peer_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.peer_device.device_id())
            .unwrap();
        let card = self
            .peer_device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.peer,
                rotation_epoch: 1,
                signer_device_id: self.peer_device.device_id(),
                signer_device_generation: self.peer_device.generation(),
                signer_public_key: self.peer_device.signing_key().public_key(),
                iroh_endpoint_id: sender_entry.iroh_endpoint_id,
                route: None,
                manifest_id: self.peer_manifest.manifest_id,
                manifest_generation: self.peer_manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([65; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.peer_manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap();
        let payload = FriendDecisionPayload {
            version: WireVersion::new(),
            request_id: requested.request_id,
            decision_kind: FriendDecisionKind::ACCEPTED,
            proof: self.proof(decision),
            return_hub_card: card,
            ext: Default::default(),
        };
        let plaintext = encode_canonical_body(&payload).unwrap();
        let envelope = encrypt_packet(
            &self.peer_device,
            &self.peer_manifest,
            &self.sender_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: sequence,
                created_at_ms: 1_000 + sequence,
                expires_at_ms: None,
                kind: PacketKind::FRIEND_DECISION,
                content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut PatternEntropy(marker),
        )
        .unwrap();
        decrypt_verified_packet(
            &self.device,
            &self.sender_manifest,
            &self.peer_manifest,
            &envelope,
            10_000,
        )
        .map(|verified| {
            let plaintext = verified.plaintext().to_vec();
            (verified, plaintext)
        })
        .unwrap()
    }

    pub(super) fn proof(&self, event: &SignedRelationshipEvent) -> RelationshipLaneProofCarrier {
        RelationshipLaneProofCarrier::active(hub_core::relationship::RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: hub_core::relationship::RelationshipLaneEvents::new(vec![event.clone()])
                .unwrap(),
        })
    }

    pub(super) fn staging(
        &self,
        packet: &VerifiedPacket,
        event: &SignedRelationshipEvent,
    ) -> RelationshipStaging {
        self.staging_with_governance(packet, event, self.sender_governance.clone())
    }

    pub(super) fn staging_with_governance(
        &self,
        packet: &VerifiedPacket,
        event: &SignedRelationshipEvent,
        governance: RelationshipGovernanceEvidence,
    ) -> RelationshipStaging {
        self.staging_with_evidence(packet, event, governance, std::slice::from_ref(event))
    }

    pub(super) fn staging_with_evidence(
        &self,
        packet: &VerifiedPacket,
        event: &SignedRelationshipEvent,
        governance: RelationshipGovernanceEvidence,
        events: &[SignedRelationshipEvent],
    ) -> RelationshipStaging {
        let envelope = packet.envelope();
        let descriptor = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: self.peer,
            peer_account: self.account(),
            generation: 1,
        };
        let proof =
            RelationshipLaneProofCarrier::active(hub_core::relationship::RelationshipLaneProof {
                version: WireVersion::new(),
                target_event_id: event.unsigned.event_id,
                events: hub_core::relationship::RelationshipLaneEvents::new(events.to_vec())
                    .unwrap(),
            });
        let mut records = events
            .iter()
            .map(|event| RelationshipDocumentRecord::relationship_event(event).unwrap())
            .collect::<Vec<_>>();
        records.sort_by_key(|record| record.event_id);
        let records = RelationshipDocumentRecords::new(records).unwrap();
        let body = RelationshipStagingHashBody {
            version: WireVersion::new(),
            local_account: self.peer,
            packet_id: envelope.packet_id,
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            target_event_id: event.unsigned.event_id,
            relationship_descriptor: descriptor,
            proof,
            governance,
            records,
        };
        let staging_hash = derive_relationship_staging_hash(&body).unwrap();
        RelationshipStaging {
            version: body.version,
            local_account: body.local_account,
            packet_id: body.packet_id,
            delivery_id: body.delivery_id,
            delivery_revision: body.delivery_revision,
            target_event_id: body.target_event_id,
            relationship_descriptor: body.relationship_descriptor,
            proof: body.proof,
            governance: body.governance,
            records: body.records,
            staging_hash,
        }
    }

    pub(super) fn decision_staging(
        &self,
        packet: &VerifiedPacket,
        event: &SignedRelationshipEvent,
    ) -> RelationshipStaging {
        let envelope = packet.envelope();
        let descriptor = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: self.account(),
            peer_account: self.peer,
            generation: 1,
        };
        let proof = self.proof(event);
        let records = RelationshipDocumentRecords::new(vec![
            RelationshipDocumentRecord::relationship_event(event).unwrap(),
        ])
        .unwrap();
        let governance =
            RelationshipGovernanceEvidence::new(vec![self.peer_authorize.clone()]).unwrap();
        let body = RelationshipStagingHashBody {
            version: WireVersion::new(),
            local_account: self.account(),
            packet_id: envelope.packet_id,
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            target_event_id: event.unsigned.event_id,
            relationship_descriptor: descriptor,
            proof,
            governance,
            records,
        };
        let staging_hash = derive_relationship_staging_hash(&body).unwrap();
        RelationshipStaging {
            version: body.version,
            local_account: body.local_account,
            packet_id: body.packet_id,
            delivery_id: body.delivery_id,
            delivery_revision: body.delivery_revision,
            target_event_id: body.target_event_id,
            relationship_descriptor: body.relationship_descriptor,
            proof: body.proof,
            governance: body.governance,
            records: body.records,
            staging_hash,
        }
    }

    pub(super) fn persist_account_view_evidence(
        &self,
        store: &Store,
        include_current_sender: bool,
    ) {
        store
            .governance()
            .append(&self.peer_authorize, &[])
            .unwrap();
        let mut peer_catalog = ManifestCatalog::new();
        peer_catalog
            .validate_and_insert(
                &self.peer_manifest,
                std::slice::from_ref(&self.peer_authorize),
            )
            .unwrap();
        store
            .manifests()
            .put_trusted(
                &peer_catalog
                    .validated_manifest(self.peer_manifest.manifest_id)
                    .unwrap(),
            )
            .unwrap();
        store
            .manifests()
            .put_trusted(
                &self
                    .catalog
                    .validated_manifest(self.initial_sender_manifest.manifest_id)
                    .unwrap(),
            )
            .unwrap();
        if include_current_sender {
            store
                .manifests()
                .put_trusted(
                    &self
                        .catalog
                        .validated_manifest(self.sender_manifest.manifest_id)
                        .unwrap(),
                )
                .unwrap();
        }
    }

    pub(super) fn publish_staged_relationship(
        &self,
        store: &Store,
        marker: u8,
    ) -> (
        SignedRelationshipEvent,
        RelationshipLaneReduction,
        hub_core::ids::PacketId,
    ) {
        let event = self.event(1, None, marker);
        let reduction = self.reduce(std::slice::from_ref(&event));
        let (packet, _plaintext) = self.relationship_packet(&event, 1, marker);
        let staging = self.staging(&packet, &event);
        let packet_id = packet.envelope().packet_id;
        store
            .relationships()
            .receive_staged_relationship(&packet, &staging, &reduction, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        let candidate = store
            .relationships()
            .load_staged_publication(self.peer, packet_id)
            .unwrap()
            .unwrap();
        let publication = prepare_relationship_document_publication(
            staging.relationship_descriptor.clone(),
            None,
            staging.records.as_slice(),
        )
        .unwrap();
        store
            .relationships()
            .publish_staged_relationship(&candidate, &reduction, &publication)
            .unwrap();
        (event, reduction, packet_id)
    }

    /// Stages and publishes one relationship carried under the sender's initial governance, so
    /// its later manifest stays untrusted.
    pub(super) fn publish_initially_staged_relationship(
        &self,
        store: &Store,
        marker: u8,
    ) -> (RelationshipLaneReduction, hub_core::ids::PacketId) {
        let event = self.event(1, None, marker);
        let reduction =
            self.reduce_with_governance(&self.initial_governance, std::slice::from_ref(&event));
        let (packet, _plaintext) = self.relationship_packet_with_manifest(
            &event,
            1,
            marker,
            &self.initial_sender_manifest,
        );
        let staging =
            self.staging_with_governance(&packet, &event, self.initial_sender_governance.clone());
        let packet_id = packet.envelope().packet_id;
        store
            .relationships()
            .receive_staged_relationship(&packet, &staging, &reduction, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        let candidate = store
            .relationships()
            .load_staged_publication(self.peer, packet_id)
            .unwrap()
            .unwrap();
        let publication = prepare_relationship_document_publication(
            staging.relationship_descriptor.clone(),
            None,
            staging.records.as_slice(),
        )
        .unwrap();
        store
            .relationships()
            .publish_staged_relationship(&candidate, &reduction, &publication)
            .unwrap();
        (reduction, packet_id)
    }

    pub(super) fn stage_relationship(
        &self,
        store: &Store,
        marker: u8,
    ) -> hub_core::relationship_publication::RelationshipPublication {
        let event = self.event(1, None, marker);
        let reduction = self.reduce(std::slice::from_ref(&event));
        let (packet, _plaintext) = self.relationship_packet(&event, u64::from(marker), marker);
        let staging = self.staging(&packet, &event);
        store
            .relationships()
            .receive_staged_relationship(&packet, &staging, &reduction, |context| {
                Ok(self.verified_receipt(context))
            })
            .unwrap();
        store
            .relationships()
            .load_staged_publication(self.peer, packet.envelope().packet_id)
            .unwrap()
            .unwrap()
            .marker
    }

    pub(super) fn validated_checkpoint(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        peer_lane: &RelationshipLaneReduction,
    ) -> ValidatedAccountViewCheckpoint {
        self.validated_checkpoint_with_token(candidate, peer_lane, candidate.evidence_token())
    }

    pub(super) fn validated_checkpoint_with_token(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        peer_lane: &RelationshipLaneReduction,
        evidence_token: [u8; 32],
    ) -> ValidatedAccountViewCheckpoint {
        let local_governance =
            validate_complete_governance(candidate.account_id(), candidate.governance()).unwrap();
        let documents = DocumentCatalog::new(candidate.account_id(), &[]).unwrap();
        let base = reduce_account(AccountReducerInput {
            account_id: candidate.account_id(),
            governance: &local_governance,
            sources: &[],
            documents: &documents,
        })
        .unwrap();

        let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: candidate.account_id(),
            peer_account: self.account(),
            lanes: &[],
            quarantine: RelationshipDirectionQuarantine::default(),
        })
        .unwrap();
        let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: self.account(),
            peer_account: candidate.account_id(),
            lanes: std::slice::from_ref(peer_lane),
            quarantine: RelationshipDirectionQuarantine::default(),
        })
        .unwrap();
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account: candidate.account_id(),
            peer_account: self.account(),
            local_direction: &local_direction,
            peer_direction: &peer_direction,
        })
        .unwrap();
        let source_operations: [&hub_viewbase::AcceptedSourceOperation; 0] = [];
        let private_policies =
            reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
                local_account: candidate.account_id(),
                peer_account: self.account(),
                source_operations: &source_operations,
                public_pair: &pair,
            })
            .unwrap();
        let relationship = project_account_relationship(&pair, &private_policies).unwrap();
        let built = build_account_view(&base, &[relationship], evidence_token).unwrap();

        assert_eq!(candidate.quarantine_frontier().lane_count, 0);
        assert_eq!(candidate.quarantine_frontier().selector_count, 0);
        assert_eq!(candidate.quarantine_frontier().peer_gate_count, 1);
        let mut next_quarantine =
            RelationshipQuarantineFrontier::empty(candidate.account_id()).unwrap();
        next_quarantine.revision = candidate.quarantine_frontier().revision + 1;
        let document_frontiers = candidate
            .documents()
            .iter()
            .map(|document| AccountDocumentFrontier {
                document_id: document.document_id,
                descriptor: document.descriptor.clone(),
                revision: document.revision,
                heads: SyncHeads::new(document.heads.clone()).unwrap(),
            })
            .collect();
        let peer_frontiers = candidate
            .peer_governance()
            .iter()
            .map(|peer| peer.frontier.clone().unwrap())
            .collect();
        let frontier = AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: candidate.account_id(),
            governance_heads: AccountGovernanceHeads::new(candidate.governance_frontier().to_vec())
                .unwrap(),
            source_heads: base.snapshot().id_body.source_heads.clone(),
            quarantine: next_quarantine,
            documents: AccountDocumentFrontiers::new(document_frontiers).unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(peer_frontiers).unwrap(),
        };
        prepare_account_view_checkpoint(&built, frontier, std::collections::BTreeMap::new())
            .unwrap()
    }

    pub(super) fn verified_receipt(&self, context: InboxReceiveContext<'_>) -> VerifiedReceipt {
        verify_receipt_for_manifest(&self.receipt(context), &self.peer_manifest).unwrap()
    }

    pub(super) fn verified_local_receipt(
        &self,
        context: InboxReceiveContext<'_>,
    ) -> VerifiedReceipt {
        let receipt = self
            .device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.device.device_id(),
                receiving_device_generation: self.device.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
                ext: Default::default(),
            })
            .unwrap();
        verify_receipt_for_manifest(&receipt, &self.sender_manifest).unwrap()
    }

    pub(super) fn receipt(&self, context: InboxReceiveContext<'_>) -> Receipt {
        self.peer_device
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.peer_device.device_id(),
                receiving_device_generation: self.peer_device.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
                ext: Default::default(),
            })
            .unwrap()
    }
}

pub(super) struct PatternEntropy(pub(super) u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

pub(super) struct ScriptEntropy {
    pub(super) values: [[u8; 32]; 3],
    pub(super) index: usize,
}

impl ScriptEntropy {
    pub(super) fn new() -> Self {
        Self {
            values: [[4; 32], [5; 32], [6; 32]],
            index: 0,
        }
    }
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        let value = self
            .values
            .get(self.index)
            .ok_or(EntropyError::Unavailable)?;
        for (index, byte) in destination.iter_mut().enumerate() {
            *byte = value[index % value.len()];
        }
        self.index += 1;
        Ok(())
    }
}

pub(super) fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
    GovernanceRefs::new(ids.into()).unwrap()
}
