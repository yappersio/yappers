//! One decoder per seed row. Each decoder checks that its row alone is well formed and that any
//! signature it carries verifies; a failure drops that row and the scan goes on.
//!
//! A decoder never trusts a row because a neighbouring row decoded: a manifest that names a
//! device is read on its own, and a signed operation is verified with the key that manifest
//! names. The manifest set used for that check is read before the scan; a row whose author
//! manifest is absent is damaged, never silently accepted.

use std::collections::BTreeMap;

use hub_core::{
    account_backup::MAX_ACCOUNT_BACKUP_BYTES,
    account_backup_buddy::SignedBackupTrust,
    codec::decode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{DeviceId, ManifestId},
    mailbox::storage_types::client_ticket::ClientTicketRow,
    manifest::DeviceManifest,
    relationship::SignedRelationshipEvent,
};
use redb::{ReadableDatabase, ReadableTable};

use super::seeds::SeedDecoder;
use crate::{
    message_archive::{changes, codec, keys, reactions},
    physical_blobs::codec as blob_codec,
    schema,
};

/// The signed authority one scan learned from its manifests.
#[derive(Default)]
pub struct SeedContext {
    manifests: BTreeMap<ManifestId, DeviceManifest>,
}

impl SeedContext {
    /// Reads the old store's trusted manifests before any seed row is decoded. A missing or
    /// damaged table leaves an empty context; its rows then count as damaged, never as read.
    pub fn load(database: &impl ReadableDatabase) -> Self {
        let mut context = Self::default();
        let Ok(read) = database.begin_read() else {
            return context;
        };
        let Ok(table) = read.open_table(schema::MANIFESTS) else {
            return context;
        };
        let Ok(rows) = table.iter() else {
            return context;
        };
        for row in rows.flatten() {
            let (key, value) = row;
            let key = key.value();
            if key.len() != 32 + 32 {
                continue;
            }
            let account_id = hub_core::ids::AccountId::from_bytes(
                key[..32].try_into().expect("fixed manifest key"),
            );
            let manifest_id =
                ManifestId::from_bytes(key[32..].try_into().expect("fixed manifest key"));
            if let Ok(manifest) =
                crate::manifest::value::decode_value(value.value(), account_id, manifest_id)
            {
                context.manifests.insert(manifest_id, manifest);
            }
        }
        context
    }

    fn device_key(
        &self,
        manifest_id: ManifestId,
        device_id: DeviceId,
        generation: u32,
    ) -> Option<hub_core::wire::Ed25519PublicKey> {
        self.manifests
            .get(&manifest_id)?
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|device| device.device_id == device_id && device.device_generation == generation)
            .map(|device| device.signing_public_key)
    }
}

/// Whether one row decodes and verifies.
pub fn verify(decoder: SeedDecoder, context: &SeedContext, key: &[u8], value: &[u8]) -> bool {
    match decoder {
        SeedDecoder::Count => true,
        SeedDecoder::SourceOperation => source_operation(context, value),
        SeedDecoder::Governance => governance(value),
        SeedDecoder::Manifest => manifest(key, value),
        SeedDecoder::Document => document(key, value),
        SeedDecoder::DocumentOrigin => document_origin(key, value),
        SeedDecoder::Checkpoint => !key.is_empty() && !value.is_empty(),
        SeedDecoder::RelationshipEvent => relationship_event(context, key, value),
        SeedDecoder::PeerGovernance => governance(value),
        SeedDecoder::HubCard => hub_card(value),
        SeedDecoder::Block => crate::account_blocks::decode_value(value).is_ok(),
        SeedDecoder::BlockInterval => crate::account_blocks::decode_interval(key, value).is_ok(),
        SeedDecoder::ContactName => contact_name(value),
        SeedDecoder::RestoredIgnore => crate::restored_ignores::decode(key, value).is_some(),
        SeedDecoder::MailboxTicket => mailbox_ticket(value),
        SeedDecoder::RoomOrigin => crate::room_scoped_room_origin::decode_value(value).is_ok(),
        SeedDecoder::RoomLinkKey => crate::own_room_link_keys::decode_value(value).is_ok(),
        SeedDecoder::BackupTrust => backup_trust(value),
        SeedDecoder::BackupFriend => backup_friend(key, value),
        SeedDecoder::BackupFloor => backup_floor(key, value),
        SeedDecoder::HeldCopy => {
            crate::account_backup_buddies::decode_held_key(key).is_some()
                && !value.is_empty()
                && value.len() <= MAX_ACCOUNT_BACKUP_BYTES
        }
        SeedDecoder::HeldCopyMeta => held_copy_meta(key, value),
        SeedDecoder::DmRecord => dm_record(key, value),
        SeedDecoder::DmConversation => dm_conversation(key, value),
        SeedDecoder::DmReaction => reactions::archived_reaction(key, value).is_ok(),
        SeedDecoder::DmEdit => dm_edit(key, value),
        SeedDecoder::DmTombstone => dm_tombstone(key, value),
        SeedDecoder::DmAttachment => !key.is_empty() && !value.is_empty(),
        SeedDecoder::DmReadCursor => dm_read_cursor(key, value),
        SeedDecoder::BlobOwner => blob_owner(key, value),
        #[cfg(test)]
        SeedDecoder::Panic => panic!("test decoder"),
    }
}

fn source_operation(context: &SeedContext, value: &[u8]) -> bool {
    let Ok(operation) = crate::source_log::decode_value(value) else {
        return false;
    };
    let body = &operation.unsigned.id_body;
    let Some(signing_key) = context.device_key(
        body.author_manifest_id,
        body.author_device_id,
        body.author_device_generation,
    ) else {
        return false;
    };
    hub_crypto::verify_device_operation(signing_key, &operation).is_ok()
}

fn governance(value: &[u8]) -> bool {
    let Ok(operation) = decode_canonical_body::<GovernanceEnvelope>(value) else {
        return false;
    };
    hub_crypto::verify_governance_operation_crypto(
        operation.unsigned.id_body.account_id,
        &operation,
    )
    .is_ok()
}

fn manifest(key: &[u8], value: &[u8]) -> bool {
    if key.len() != 32 + 32 {
        return false;
    }
    let account_id =
        hub_core::ids::AccountId::from_bytes(key[..32].try_into().expect("fixed manifest key"));
    let manifest_id = ManifestId::from_bytes(key[32..].try_into().expect("fixed manifest key"));
    crate::manifest::value::decode_value(value, account_id, manifest_id).is_ok()
}

fn document(key: &[u8], value: &[u8]) -> bool {
    let Ok((account_id, document_id)) = crate::documents::decode_document_key(key) else {
        return false;
    };
    crate::documents::decode_document(account_id, document_id, value).is_ok()
}

fn document_origin(key: &[u8], value: &[u8]) -> bool {
    crate::documents::decode_document_key(key).is_ok()
        && decode_canonical_body::<hub_core::governance::DocumentIdBody>(value).is_ok()
}

fn relationship_event(context: &SeedContext, key: &[u8], value: &[u8]) -> bool {
    let Ok(event) = crate::relationship::codec::decode_row::<SignedRelationshipEvent>(value) else {
        return false;
    };
    let body = &event.unsigned.id_body;
    let Some(signing_key) = context.device_key(
        body.author_manifest_id,
        body.author_device_id,
        body.author_device_generation,
    ) else {
        return false;
    };
    hub_crypto::verify_relationship_event_signature(signing_key, &event).is_ok()
        && key.len() == 32 + 32
}

fn hub_card(value: &[u8]) -> bool {
    let Ok(card) = crate::hub_card::stored::decode_value(value) else {
        return false;
    };
    hub_crypto::verify_hub_card_signature(&card).is_ok()
}

fn contact_name(value: &[u8]) -> bool {
    value.len() <= 256 && std::str::from_utf8(value).is_ok()
}

fn mailbox_ticket(value: &[u8]) -> bool {
    decode_canonical_body::<ClientTicketRow>(value).is_ok()
}

fn backup_trust(value: &[u8]) -> bool {
    let Ok(trust) = decode_canonical_body::<SignedBackupTrust>(value) else {
        return false;
    };
    hub_crypto::account_backup::verify_backup_trust(&trust).is_ok()
}

fn backup_friend(key: &[u8], value: &[u8]) -> bool {
    if key.len() != 64 {
        return false;
    }
    let owner =
        hub_core::ids::AccountId::from_bytes(key[..32].try_into().expect("fixed owner key"));
    crate::account_backup_friends::decode(owner, key, value).is_ok()
}

fn backup_floor(key: &[u8], value: &[u8]) -> bool {
    if key.len() != 32 {
        return false;
    }
    crate::own_account_backup_versions::decode_state(value).is_ok()
}

fn held_copy_meta(key: &[u8], value: &[u8]) -> bool {
    crate::account_backup_buddies::decode_held_key(key).is_some_and(|(owner, _)| {
        crate::account_backup_buddies::decode_meta(owner, value).is_some()
    })
}

fn dm_record(key: &[u8], value: &[u8]) -> bool {
    let Ok((account_id, archive_seq)) = keys::decode_record_key(key) else {
        return false;
    };
    codec::decode_record(account_id, archive_seq, value).is_ok()
}

fn dm_conversation(key: &[u8], value: &[u8]) -> bool {
    keys::decode_conversation_index_key(key).is_ok() && value.len() == 16
}

fn dm_edit(key: &[u8], value: &[u8]) -> bool {
    let Ok((account_id, target)) = changes::decode_change_key(key) else {
        return false;
    };
    changes::decode_edit(account_id, target, value).is_ok()
}

fn dm_tombstone(key: &[u8], value: &[u8]) -> bool {
    changes::decode_change_key(key).is_ok() && changes::decode_tombstone(value).is_ok()
}

fn dm_read_cursor(key: &[u8], value: &[u8]) -> bool {
    keys::decode_conversation_key(key).is_ok() && value.len() == 8 && value.iter().any(|b| *b != 0)
}

fn blob_owner(key: &[u8], value: &[u8]) -> bool {
    let Ok((blob, _locator)) = blob_codec::decode_owner_key(key) else {
        return false;
    };
    blob_codec::decode_owner(blob, value).is_ok()
}
