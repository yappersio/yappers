//! Swarm-only governance evidence and replica-order fixtures; excluded from normal builds.
use super::{ScopedRoomError, ScopedRoomUseCases, governance, index};
use hub_core::ids::{RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .filter_map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect()
}

impl ScopedRoomUseCases {
    /// The intensive run's governance checkpoint check: `room`'s newest effective Space
    /// checkpoint on this device and the state root this device recomputed for it, both hex;
    /// `None` before the first one.
    pub fn swarm_newest_checkpoint(
        &self,
        room: RoomId,
    ) -> Result<Option<(String, String)>, ScopedRoomError> {
        Ok(governance::newest_checkpoint(&self.app, room)?
            .map(|(operation, root)| (hex(operation.as_bytes()), hex(&root))))
    }

    /// ADR 0062 round 3: the canonical bytes, hex, of `room`'s Space-scope operation
    /// `operation_id`, for a real-network run to hand it to other devices as a relaying member
    /// would.
    pub fn swarm_export_space_operations(
        &self,
        room: RoomId,
        operation_id: RoomOperationId,
    ) -> Result<Vec<String>, ScopedRoomError> {
        let operations = super::authoring::fetch_scope_operations(
            self.app.store(),
            super::authoring::space_scope(room),
        )?;
        let mut out = Vec::new();
        for operation in operations {
            if operation.unsigned.operation_id == operation_id {
                out.push(hex(&hub_core::codec::encode_canonical_body(&operation)?));
            }
        }
        Ok(out)
    }

    /// ADR 0066 coverage (rank 57): the canonical bytes, hex, of every record this device holds
    /// in `channel`'s channel scope and in its own writer lane there -- `operation_ids` and all
    /// they name, which a relaying member may lack (a private channel's scope) -- with the
    /// channel object of each message among them as `commitment:ciphertext` hex: what a removed
    /// member's stale device hands an accomplice to relay. Refused unless every one of
    /// `operation_ids` is among them.
    pub fn swarm_export_channel_records(
        &self,
        room: RoomId,
        channel: hub_core::ids::RoomChannelId,
        operation_ids: &[RoomOperationId],
    ) -> Result<(Vec<String>, Vec<String>), ScopedRoomError> {
        let local = self.local_account_id()?;
        let mut scopes = vec![super::authoring::channel_scope(room, channel)];
        if let Some(membership) =
            governance::state(&self.app, room)?.channel_lane_basis(channel, local)
        {
            scopes.push(super::authoring::writer_scope(
                room, channel, local, membership,
            ));
        }
        let (mut operations, mut objects) = (Vec::new(), Vec::new());
        let mut found = 0;
        for scope in scopes {
            for operation in super::authoring::fetch_scope_operations(self.app.store(), scope)? {
                found += usize::from(operation_ids.contains(&operation.unsigned.operation_id));
                if operation.unsigned.id_body.operation_kind
                    == hub_core::room_operation::RoomOperationKind::MESSAGE
                {
                    let publication =
                        hub_core::channel_publication::decode_scoped_channel_publication(
                            &operation,
                        )?;
                    let object_id =
                        hub_core::channel_object::derive_channel_object_commitment_digest(
                            &publication.commitment,
                        )?;
                    if let Some(object) = self.app.store().room_scoped_object(object_id)? {
                        let commitment =
                            hub_core::codec::encode_canonical_body(&object.commitment)?;
                        objects.push(format!("{}:{}", hex(&commitment), hex(&object.ciphertext)));
                    }
                }
                operations.push(hex(&hub_core::codec::encode_canonical_body(&operation)?));
            }
        }
        if found < operation_ids.len() {
            return Err(ScopedRoomError::Pending {
                missing: operation_ids.len() - found,
            });
        }
        Ok((operations, objects))
    }

    /// ADR 0062 round 3: admits `operations` (hex canonical bytes) into `room` as if a session
    /// peer had relayed them, with `objects` (`commitment:ciphertext` hex, from
    /// [`Self::swarm_export_channel_records`]), and tells what admission made of each.
    pub fn swarm_relay_operations(
        &self,
        room: RoomId,
        operations: &[String],
        objects: &[String],
    ) -> Result<serde_json::Value, ScopedRoomError> {
        let mut decoded = Vec::new();
        for hex in operations {
            decoded.push(hub_core::codec::decode_canonical_body::<
                hub_core::room_scoped_operation::SignedRoomScopedOperation,
            >(&unhex(hex))?);
        }
        let mut carried = Vec::new();
        for object in objects {
            let Some((commitment, ciphertext)) = object.split_once(':') else {
                continue;
            };
            carried.push(hub_store::RoomScopedAdmissionObject {
                commitment: hub_core::codec::decode_canonical_body(&unhex(commitment))?,
                ciphertext: unhex(ciphertext),
            });
        }
        let report = self.import_operations(room, decoded, carried)?;
        Ok(serde_json::json!({
            "admitted": report.admitted.len(),
            "pending": report.pending.iter().map(|p| format!("{:?}", p.reason)).collect::<Vec<_>>(),
            "rejected": report.rejected.iter().map(|r| format!("{:?}", r.reason)).collect::<Vec<_>>(),
        }))
    }

    /// Signed read floors from the same governance state the readers use.
    pub fn swarm_history_evidence(
        &self,
        room: RoomId,
    ) -> Result<serde_json::Value, ScopedRoomError> {
        use hub_room::ScopedChannelHistory;
        use serde_json::json;
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room)?;
        let membership = state
            .membership(local)
            .ok_or(ScopedRoomError::NotSpaceMember {
                room_id: room,
                account_id: local,
            })?;
        let hex = crate::swarm_hooks::sync_trace_hex;
        let channels: serde_json::Map<String, serde_json::Value> = state.channels()
            .map(|(channel, _)| {
                let evidence = match state.channel_history(local, channel) {
                    None => json!({"kind":"no_access"}),
                    Some(ScopedChannelHistory::AllRetained) => json!({"kind":"all_retained"}),
                    Some(ScopedChannelHistory::FromAnchor(anchor)) => json!({"kind":"from_anchor",
                        "createdAtMs":anchor.created_at_ms,"operationId":hex(anchor.operation_id.as_bytes())}),
                };
                (hex(channel.as_bytes()), evidence)
            }).collect();
        Ok(json!({"membershipOperationId":hex(membership.as_bytes()), "channels":channels}))
    }

    /// Multi-account Seeder: how many operations this account authored in `room`, over every
    /// scope this store knows of it (Space, channels, its writer lanes and catalogs), so a probe
    /// sees any own authoring of a serving-only app as a count that grew.
    pub fn swarm_own_operation_count(&self, room: RoomId) -> Result<u64, ScopedRoomError> {
        let local = self.local_account_id()?;
        let mut count = 0_u64;
        for scope in self.app.store().room_scoped_known_scopes(room)? {
            let operations = super::authoring::fetch_scope_operations(self.app.store(), scope)?;
            count += operations
                .iter()
                .filter(|operation| operation.unsigned.id_body.author_account_id == local)
                .count() as u64;
        }
        Ok(count)
    }

    /// Multi-account Seeder: when `room`'s owed key rotation is due on this device, if one is
    /// owed (a manager that admitted a loss while it only served records one).
    pub fn swarm_owed_rotation_due(&self, room: RoomId) -> Result<Option<u64>, ScopedRoomError> {
        Ok(self.app.store().room_scoped_owed_rotation_earliest(room)?)
    }

    /// Space flood #1: the channel-object bytes of `account`'s in `channel`
    /// this device retains, one point read of its budget row.
    pub fn swarm_object_budget(
        &self,
        room: RoomId,
        channel: hub_core::ids::RoomChannelId,
        account: hub_core::ids::AccountId,
    ) -> Result<u64, ScopedRoomError> {
        let topic = index::channel_topic(room, channel)?;
        index::IndexBatch::new(&self.app, room).budget(topic, account)
    }

    /// Two point reads, scoped to a channel this Space actually contains.
    pub fn swarm_message_created_at(
        &self,
        room: RoomId,
        operation: RoomOperationId,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room)?;
        super::authoring::require_space_member(&state, room, local)?;
        let Some(place) = index::content_place(self.app.store(), operation)? else {
            return Ok(None);
        };
        if state.channel(place.channel_id).is_none() {
            return Ok(None);
        }
        index::history_position_time(self.app.store(), operation)
    }

    /// Raw causal evidence for the probe, without exporting a filter verdict.
    pub fn swarm_word_filter_position(
        &self,
        room: RoomId,
        revision: RoomOperationId,
    ) -> Result<serde_json::Value, ScopedRoomError> {
        let state = governance::state(&self.app, room)?;
        super::authoring::require_space_member(&state, room, self.local_account_id()?)?;
        let Some((anchor, at)) = index::revision_anchor(&self.app, room, revision)? else {
            return Ok(serde_json::Value::Null);
        };
        let heads = index::anchor_heads(&anchor);
        let mut records = Vec::new();
        for version in state.word_filter_versions() {
            if governance::anchor_holds(&self.app, room, &heads, version.operation_id)? {
                records.push(crate::swarm_hooks::sync_trace_hex(
                    version.operation_id.as_bytes(),
                ));
            }
        }
        Ok(serde_json::json!({"anchoredAtMs":at, "records":records}))
    }

    /// Models a sibling's directory LEFT arriving before its Space governance.
    /// Uses the ordinary signed account writer and never changes the Room membership.
    pub fn swarm_directory_left(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        now_ms: u64,
    ) -> Result<RoomOperationId, String> {
        let local = self.local_account_id().map_err(|e| e.to_string())?;
        let membership = governance::state(&self.app, room)
            .map_err(|e| e.to_string())?
            .membership(local)
            .ok_or("fixture requires current membership")?;
        self.record_space_left(device, room, membership, now_ms)
            .map_err(|e| e.to_string())?;
        Ok(membership)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_fixture_module_requires_swarm_hooks() {
        assert!(include_str!("mod.rs").lines().collect::<Vec<_>>().windows(2).any(|lines|
            lines == [r#"#[cfg(feature = "swarm-hooks")]"#, "mod swarm_coverage;"]));
    }

    #[test]
    fn directory_fixture_hides_without_ending_membership() {
        let directory = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("swarm-directory-fixture");
        let created = app
            .create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let local = created.account().identity().account_id();
        let device = app.unlock_local_device_password(&password, 1).unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        let rooms = app.scoped_rooms();
        let room = rooms
            .create_space(device.signing_device(), "fixture", now)
            .unwrap()
            .room_id;
        let incarnation = rooms
            .swarm_directory_left(device.signing_device(), room, now + 1)
            .unwrap();
        let state = governance::state(&app, room).unwrap();
        assert!(state.is_member(local));
        assert_eq!(state.membership(local), Some(incarnation));
        assert!(super::super::space_directory::space_hidden(
            &rooms.space_directory().unwrap(),
            &state,
            local
        ));
    }
}
