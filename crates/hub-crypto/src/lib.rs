//! Account, device, session, and vault cryptography boundary.
//!
//! Backend types stay private. Public APIs expose only protocol wire types and
//! redacted errors.

pub mod account_backup;
pub mod account_governance;
pub mod audience_key;
pub mod audio_media;
pub mod audio_session;
pub mod channel_epoch_key_grant;
pub use channel_epoch_key_grant::{open_compact_key_grant, seal_compact_key_grant};
pub mod channel_key_epoch;
pub mod channel_object;
pub mod channel_object_grant;
pub mod chat_lock_code;
pub use channel_object_grant::{open_channel_object_key_grant, seal_channel_object_key_grant};
pub use signing::verify_channel_object_key_grant_signature;
mod canonical;
mod checked;
pub mod content;
pub mod data_at_rest;
pub use data_at_rest::{DataAtRestKey, DataPurpose};
mod provider;

#[cfg(test)]
mod provider_tests;

pub mod device;
pub mod dm_poke;
pub mod dm_typing;
pub mod endpoint_secret;
pub mod entropy;
pub mod envelope;
pub mod error;
/// Root authorization for friend-assisted history on its independent carrier.
pub mod friend_recovery;
pub mod friend_safety;
pub mod governance;
pub mod hub_card;
pub mod hub_card_governance_bootstrap;
pub mod local_history;
pub mod local_message;
pub mod local_webxdc;
pub mod mailbox;
pub mod outbox_payload;
pub mod pairing;
pub mod pairing_bootstrap;
pub mod pairing_recovery;
pub mod profile_card;
pub mod push;
pub mod recovery;
pub mod replay;
pub mod webxdc_realtime;
pub use friend_recovery::verify_friend_recovery_read;
pub mod reporting;
pub mod restore_rendezvous;
pub mod room_join_link;
pub mod room_scoped_session;
pub mod root;
pub mod seed;
pub mod short_code;
pub mod sibling_locator;
pub mod signing;
pub mod space_avatar;
pub mod space_wake;
pub mod vault;
pub mod voice_link;
pub mod work;

pub use account_governance::{
    CryptographicallyVerifiedAccountGovernanceClosure, verify_account_governance_pages,
    verify_account_governance_pages_for_bootstrap,
};
pub use audio_media::{
    MediaFrameError, MediaFrameKey, MediaFrameOpener, MediaFrameSealer, open_media_key_grant,
    seal_media_key_grant,
};
pub use audio_session::{
    AUDIO_SESSION_EXPORTER_LABEL, AudioSessionExporterSecret, audio_session_exporter_context,
    bind_audio_session_exporter, create_audio_session_proof, verify_audio_session_proof,
};
pub use channel_key_epoch::{
    ChannelEpochKey, ChannelHistoryKey, StreamedChannelObject, VerifiedChannelAttachment,
    channel_attachment_plaintext_hash, derive_channel_epoch_key_commitment,
    derive_channel_history_key_commitment, derive_channel_message_key,
    encrypt_channel_attachment_stream_with_epoch, encrypt_channel_attachment_with_epoch,
    encrypt_channel_object_with_epoch, open_channel_attachment_with_epoch,
    open_channel_history_link, open_channel_object_with_epoch, open_poll_definition,
    open_poll_vote, open_reaction_set, seal_channel_history_link, seal_poll_definition,
    seal_poll_vote, seal_reaction_set,
};
pub use channel_object::{
    ChannelObjectCryptoError, EncryptedChannelObject, MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES,
    encrypt_channel_object, open_channel_object,
};
pub use content::{
    ContentCryptoError, ContentKey, EncryptedContent, MAX_SEALED_CONTENT_SOURCE_BYTES,
    SealedContentSource, SealedContentSourceError, VerifiedContent,
    decrypt_content_container_to_staging, decrypt_content_container_to_staging_cancellable,
    encrypt_content_container, encrypt_content_container_stream, open_content_source,
    plaintext_content_hash, seal_content_source,
};
pub use device::{DeviceEncryptionKey, DeviceKeyBundle, DeviceSigningKey};
pub use endpoint_secret::IrohEndpointSecret;
pub use entropy::{EntropySource, OsEntropy, new_delivery_id_salt};
#[cfg(any(test, feature = "internal-test-hooks"))]
pub use envelope::decrypt_packet;
#[cfg(feature = "internal-test-hooks")]
pub use envelope::encrypt_packet_with_recipient_wrap_key_override_for_test;
pub use envelope::{
    PacketMetadata, VerifiedPacket, decrypt_verified_mailbox_packet, decrypt_verified_packet,
    decrypt_verified_packet_from_author, encrypt_mailbox_packet,
    encrypt_mailbox_packet_for_devices, encrypt_packet, encrypt_packet_for_devices,
    encrypt_packet_with_nonce, local_mailbox_receipt, open_kept_packet,
};
pub use error::{CryptoError, EntropyError};
pub use governance::{
    CryptographicallyVerifiedManifestProof, verify_governance_operation_crypto,
    verify_manifest_governance_proof,
};
#[cfg(any(test, feature = "internal-test-hooks"))]
pub use hub_card::TestValidatedManifest;
pub use hub_card::{
    CryptographicallyVerifiedHubCard, GovernanceValidatedManifest, check_hub_card, verify_hub_card,
};
pub use hub_card_governance_bootstrap::{
    CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence,
    verify_hub_card_governance_bootstrap_evidence,
};
pub use local_message::{
    LocalMessageBinding, LocalMessageDirection, LocalMessageError, MAX_LOCAL_MESSAGE_BYTES,
    MAX_SEALED_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message,
    open_local_message_body, seal_local_message, seal_local_message_body,
};
pub use local_webxdc::{
    MAX_SEALED_WEBXDC_STORAGE_BYTES, MAX_WEBXDC_INSTANCE_BYTES, MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES,
    WebxdcAddressKey, WebxdcStorageError, WebxdcStorageKey,
};
pub use outbox_payload::{
    MAX_SEALED_OUTBOX_PAYLOAD_BYTES, OutboxPayloadError, SealedOutboxPayload, open_outbox_payload,
    seal_outbox_payload,
};
pub use pairing::{
    PAIRING_EXPORTER_LABEL, PairingExporterSecret, VerifiedPairingAuthorizationProposal,
    create_pairing_authorization_proposal,
    create_pairing_authorization_proposal_with_slot_proposals, open_pairing_confirmation,
    pairing_exporter_context, seal_pairing_confirmation,
    verify_pairing_approver_route_for_manifest, verify_pairing_authorization_proposal,
    verify_pairing_initial_route_for_manifest,
};
pub use pairing_bootstrap::{
    OpenedPairingBootstrap, open_pairing_bootstrap, open_pairing_bootstrap_confirmation,
    seal_pairing_bootstrap, seal_pairing_bootstrap_confirmation,
};
pub use pairing_recovery::{
    OpenedPairingRecoveryBootstrap, PAIRING_RECOVERY_EXPORTER_LABEL, PairingRecoveryExporterSecret,
    PreparedPairingRecoveryRequest, VerifiedPairingRecoveryRequest,
    create_pairing_recovery_installed, create_pairing_recovery_request,
    open_pairing_recovery_bootstrap, pairing_recovery_exporter_context,
    prepare_pairing_recovery_request, seal_pairing_recovery_bootstrap,
    verify_pairing_recovery_installed, verify_pairing_recovery_request,
};
pub use profile_card::{CryptographicallyVerifiedProfileCard, verify_profile_card};
pub use recovery::{
    create_recovery_ancestry_header_proof, create_recovery_ancestry_page_proof,
    create_recovery_ancestry_request_proof, create_recovery_claim_header_proof,
    create_recovery_claim_page_proof, create_recovery_probe_proof,
    verify_recovery_ancestry_header_proof, verify_recovery_ancestry_page_proof,
    verify_recovery_ancestry_request_proof, verify_recovery_claim_header_proof,
    verify_recovery_claim_page_proof, verify_recovery_probe_proof,
};
pub use restore_rendezvous::{
    RestoreRecordKind, RestoreRendezvousSecrets, SealedRendezvousGrant, open_rendezvous_grant,
    open_restore_locator, restore_holder_proof, restore_record_kind, seal_rendezvous_grant,
    verify_restore_rendezvous_grant,
};
pub use room_join_link::{
    RoomJoinLinkKey, RoomJoinLinkSeal, RoomJoinLinkSealScope, open_join_link_key,
    seal_join_link_key, sign_join_link_request, verify_join_link_possession,
    verify_join_link_request,
};
pub use room_scoped_session::{
    ROOM_SCOPED_SESSION_EXPORTER_LABEL, RoomScopedSessionExporterSecret,
    room_scoped_session_exporter_context, sign_room_scoped_proof,
    verify_room_scoped_proof_signature,
};
pub use root::RootSigningKey;
pub use seed::{AccountMnemonic, AccountRecoveryMaterial};
pub use short_code::{
    CodeSubject, LOOKUP_TICKET_CLOCK_TOLERANCE_MS, LOOKUP_TICKET_LIFETIME_MS, OpenedShortTicket,
    PERMANENT_CODE_LINK_PREFIX, PERMANENT_CODE_PREFIX, PermanentCode, SHORT_CODE_CHARS,
    SHORT_CODE_CHUNK_BYTES, SHORT_CODE_LABEL_BYTES, SHORT_CODE_MAX_CHUNKS,
    SHORT_CODE_MAX_LIFETIME_MS, SHORT_CODE_MAX_PUBLISH_DAYS, SHORT_CODE_MAX_TICKET_BYTES,
    SHORT_CODE_SECRET_BYTES, ShortCode, ShortCodeError, ShortCodePublisher, ShortCodeRecords,
    ShortCodeSecret, ShortTicket, ShortTicketKind, generate_code_secret, open_permanent_ticket,
    open_short_ticket, seal_permanent_ticket, seal_retirement, seal_short_ticket,
    seal_space_short_retirement, seal_space_short_ticket, short_code_publish_days,
    short_code_record_day, short_ticket_chunk_count,
};
#[cfg(any(test, feature = "internal-test-hooks"))]
pub use short_code::{forget_record_root_for_test, record_root_computations_for_test};
pub use signing::{
    MediaAdmissionSigningKey, VerifiedReceipt, verify_account_governance_page_signature,
    verify_account_governance_request_signature, verify_app_realtime_frame_signature,
    verify_audio_session_proof_signature, verify_bot_add_request_signature,
    verify_bot_interaction_signature, verify_catalog_page_signature,
    verify_catalog_request_signature, verify_checkpoint_attestation_signature,
    verify_current_carriage_proof_signature, verify_device_operation,
    verify_device_route_signature, verify_dm_history_share_grant_signature,
    verify_draw_relay_signature, verify_friend_cancellation_signature,
    verify_friend_rejection_signature, verify_friend_request_signature,
    verify_hub_card_governance_bootstrap_anchor_signature,
    verify_hub_card_governance_bootstrap_page_signature, verify_hub_card_signature,
    verify_manifest_authority_binding_signature, verify_manifest_checkpoint,
    verify_manifest_refresh_page_signature, verify_manifest_refresh_request_signature,
    verify_media_admission_lease_signature, verify_media_key_grant_signature,
    verify_packet_signature, verify_pairing_recovery_bootstrap_signature,
    verify_pairing_stable_device_proof, verify_peer_governance_page_signature,
    verify_peer_governance_request_signature, verify_presence_state_signature,
    verify_receipt_for_manifest, verify_receipt_signature, verify_relationship_event_signature,
    verify_room_member_profile_card, verify_room_scoped_operation_signature,
    verify_room_scoped_poll_definition_state, verify_room_scoped_poll_end_state,
    verify_room_scoped_poll_vote_state, verify_room_scoped_reaction_state,
    verify_room_scoped_session_proof_signature, verify_room_target_join_request_signature,
    verify_root_governance, verify_soundboard_play_signature,
    verify_sticker_pack_manifest_signature, verify_typing_signal_signature,
    verify_video_frame_signature, verify_voice_frame_signature,
    verify_voice_link_device_proof_signature, verify_voice_state_signature,
};
pub use space_avatar::{
    CoverSlot, EncryptedSpaceAvatar, SpaceAvatarCryptoError, derive_space_avatar_content_id,
    derive_space_cover_content_id, encrypt_space_avatar, encrypt_space_cover, open_space_avatar,
    open_space_cover,
};
pub use vault::{
    DeviceRecoveryMaterial, DeviceVaultSession, MAX_PASSWORD_VERIFIER_BYTES,
    OpenedDeviceVaultBinding, PasswordKdfParams, PasswordVerifier, PendingPlatformVaultRecord,
    PreparedPlatformVaultRecord, RootVaultSession, UnlockThrottle, VaultCapabilities, VaultError,
    VaultPassword, VaultProtectorKind, VaultRecord, VaultRecordKind, purge_system_dek_cache,
    vault_capabilities,
};
#[cfg(feature = "internal-test-hooks")]
pub use vault::{platform_discard_calls_for_test, reset_platform_discard_calls_for_test};
pub use voice_link::{
    VOICE_LINK_EXPORTER_LABEL, VoiceLinkExporterSecret, sign_voice_link_proof,
    verify_voice_link_proof, voice_link_exporter_context,
};
pub use work::{
    WorkChallenge, WorkError, WorkEvaluator, WorkParams, friend_request_work_challenge,
    join_link_work_challenge, solve_work, verify_friend_request_work, verify_work,
};
