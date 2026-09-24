//! Account, device, session, and vault cryptography boundary.
//!
//! Backend types stay private. Public APIs expose only protocol wire types and
//! redacted errors.

pub mod account_governance;
pub mod audio_media;
pub mod audio_session;
pub mod channel_epoch_key_grant;
pub use channel_epoch_key_grant::{open_channel_epoch_key_grant, seal_channel_epoch_key_grant};
pub use signing::verify_channel_epoch_key_grant_signature;
pub mod channel_key_epoch;
pub mod channel_object;
pub mod channel_object_grant;
pub use channel_object_grant::{open_channel_object_key_grant, seal_channel_object_key_grant};
pub use signing::verify_channel_object_key_grant_signature;
pub mod content;
mod provider;

#[cfg(test)]
mod provider_tests;

pub mod device;
pub mod endpoint_secret;
pub mod entropy;
pub mod envelope;
pub mod error;
pub mod governance;
pub mod hub_card;
pub mod hub_card_governance_bootstrap;
pub mod local_message;
pub mod local_space_read;
pub mod outbox_payload;
pub mod pairing;
pub mod pairing_bootstrap;
pub mod pairing_recovery;
pub mod profile_card;
pub mod recovery;
pub mod room_join_session;
pub mod room_member_profile_card;
pub mod room_scoped_session;
pub mod room_session;
pub mod room_sibling_session;
pub mod root;
pub mod seed;
pub mod signing;
pub mod space_attachment_grant;
pub mod space_avatar;
pub mod space_blob_preflight;
pub mod space_mailbox;
pub mod stream_resume;
pub mod stream_session;
pub mod vault;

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
    ChannelEpochKey, VerifiedChannelAttachment, derive_channel_message_key,
    encrypt_channel_attachment_with_epoch, encrypt_channel_object_with_epoch,
    open_channel_attachment_with_epoch, open_channel_object_with_epoch,
};
pub use channel_object::{
    ChannelObjectCryptoError, EncryptedChannelObject, MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES,
    encrypt_channel_object, open_channel_object,
};
pub use content::{
    ContentCryptoError, ContentKey, ContentOfferError, ContentOfferParameters, EncryptedContent,
    MAX_SEALED_CONTENT_SOURCE_BYTES, OpenedContentOffer, SealedContentSource,
    SealedContentSourceError, VerifiedContent, decrypt_content_container_to_staging,
    decrypt_content_container_to_staging_cancellable, encrypt_content_container,
    open_content_metadata, open_content_offer, open_content_source, reseal_content_offer,
    seal_content_metadata, seal_content_offer, seal_content_source,
};
pub use device::{
    DeviceEncryptionKey, DeviceKeyBundle, DeviceSigningKey, LocallyAuthoredSourceOperation,
};
pub use endpoint_secret::IrohEndpointSecret;
pub use entropy::{EntropySource, OsEntropy};
#[cfg(feature = "internal-test-hooks")]
pub use envelope::encrypt_packet_with_recipient_wrap_key_override_for_test;
pub use envelope::{
    PacketMetadata, VerifiedPacket, decrypt_packet, decrypt_verified_packet, encrypt_packet,
    encrypt_packet_with_nonce,
};
pub use error::{CryptoError, EntropyError};
pub use governance::{
    CryptographicallyVerifiedManifestProof, verify_governance_operation_crypto,
    verify_manifest_governance_proof,
};
pub use hub_card::{CryptographicallyVerifiedHubCard, verify_hub_card};
pub use hub_card_governance_bootstrap::{
    CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence,
    verify_hub_card_governance_bootstrap_evidence,
};
pub use local_message::{
    LocalMessageBinding, LocalMessageDirection, LocalMessageError, MAX_LOCAL_MESSAGE_BYTES,
    MAX_SEALED_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message, seal_local_message,
};
pub use local_space_read::{
    LocalSpaceReadBinding, LocalSpaceReadError, LocalSpaceReadOrder,
    MAX_SEALED_LOCAL_SPACE_READ_BYTES, SealedLocalSpaceRead, open_local_space_read,
    seal_local_space_read,
};
pub use outbox_payload::{
    MAX_SEALED_OUTBOX_PAYLOAD_BYTES, OutboxPayloadError, SealedOutboxPayload, open_outbox_payload,
    seal_outbox_payload,
};
pub use pairing::{
    PAIRING_EXPORTER_LABEL, PairingExporterSecret, VerifiedPairingAuthorizationProposal,
    create_pairing_authorization_proposal, open_pairing_confirmation, pairing_exporter_context,
    seal_pairing_confirmation, verify_pairing_approver_route_for_manifest,
    verify_pairing_authorization_proposal, verify_pairing_initial_route_for_manifest,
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
    create_recovery_probe_proof, create_recovery_proof, verify_recovery_probe_proof,
    verify_recovery_proof,
};
pub use room_join_session::{
    ROOM_JOIN_SESSION_EXPORTER_LABEL, RoomJoinSessionExporterSecret,
    create_room_approval_join_session_secret_proof, create_room_join_session_proof,
    create_room_join_session_request_proof, room_join_session_exporter_context,
    verify_room_approval_join_session_secret_proof, verify_room_join_session_proof_signature_only,
    verify_room_join_session_request_proof_signature_only,
};
pub use room_member_profile_card::{
    CryptographicallyVerifiedRoomMemberProfileCard, verify_room_member_profile_card,
};
pub use room_scoped_session::{
    ROOM_SCOPED_SESSION_EXPORTER_LABEL, RoomScopedSessionExporterSecret,
    room_scoped_session_exporter_context, sign_room_scoped_proof,
    verify_room_scoped_proof_signature,
};
pub use room_session::{
    ROOM_SESSION_EXPORTER_LABEL, RoomSessionExporterSecret, create_room_session_proof,
    room_session_exporter_context, verify_room_session_proof_signature_only,
};
pub use room_sibling_session::{
    ROOM_SIBLING_EXPORTER_LABEL, RoomSiblingExporterSecret, create_room_sibling_proof,
    room_sibling_exporter_context, verify_room_sibling_proof_signature_only,
};
pub use root::RootSigningKey;
pub use seed::{AccountMnemonic, AccountRecoveryMaterial};
pub use signing::{
    CryptographicallyVerifiedRoomTerminalGovernanceAcceptanceReceipt, MediaAdmissionSigningKey,
    RoomApprovalJoinSecretProofExpectation, VerifiedReceipt,
    verify_account_governance_page_signature, verify_account_governance_request_signature,
    verify_audio_session_proof_signature, verify_catalog_page_signature,
    verify_catalog_request_signature, verify_content_provider_claim_signature,
    verify_current_carriage_proof_signature, verify_device_operation,
    verify_device_route_signature, verify_friend_cancellation_signature,
    verify_friend_rejection_signature, verify_friend_request_signature,
    verify_hub_card_governance_bootstrap_anchor_signature,
    verify_hub_card_governance_bootstrap_page_signature, verify_mailbox_device_command_signature,
    verify_manifest_authority_binding_signature, verify_manifest_checkpoint,
    verify_manifest_refresh_page_signature, verify_manifest_refresh_request_signature,
    verify_media_admission_lease_signature, verify_media_key_grant_signature,
    verify_packet_signature, verify_pairing_recovery_bootstrap_signature,
    verify_pairing_stable_device_proof, verify_peer_governance_page_signature,
    verify_peer_governance_request_signature, verify_receipt_for_manifest,
    verify_relationship_event_signature, verify_room_approval_join_admission_signature,
    verify_room_approval_join_denial_signature, verify_room_approval_join_request_signature,
    verify_room_approval_join_secret_proof, verify_room_approval_join_secret_proof_signature,
    verify_room_approval_join_status_signature, verify_room_branding_provider_claim_signature,
    verify_room_durability_claim_signature, verify_room_join_session_proof_signature,
    verify_room_join_session_request_proof_signature,
    verify_room_metadata_acceptance_receipt_for_manifest,
    verify_room_metadata_acceptance_receipt_signature, verify_room_open_join_request_signature,
    verify_room_operation_signature, verify_room_provider_hint_signature,
    verify_room_scoped_operation_signature, verify_room_scoped_session_proof_signature,
    verify_room_session_proof_signature, verify_room_sibling_proof_signature,
    verify_room_target_join_request_signature,
    verify_room_terminal_governance_acceptance_receipt_for_manifest,
    verify_room_terminal_governance_acceptance_receipt_signature, verify_root_governance,
    verify_space_attachment_key_grant_signature, verify_space_blob_preflight_proof_signature,
    verify_stream_session_proof_signature,
};
pub use space_attachment_grant::{
    open_space_attachment_key_grant, seal_space_attachment_key_grant,
};
pub use space_avatar::{
    EncryptedSpaceAvatar, SpaceAvatarCryptoError, derive_space_avatar_content_id,
    encrypt_space_avatar, open_space_avatar,
};
pub use space_blob_preflight::{
    SPACE_BLOB_PREFLIGHT_EXPORTER_LABEL, SpaceBlobPreflightExporterSecret,
    create_space_blob_preflight_proof, space_blob_preflight_exporter_context,
    verify_space_blob_preflight_proof_signature_only,
};
pub use space_mailbox::{
    SealedSpaceMailboxObject, SpaceMailboxBundleKey, SpaceMailboxCryptoError,
    SpaceMailboxHandleKey, derive_space_mailbox_channel_handle, derive_space_mailbox_space_handle,
    open_space_mailbox_body, open_space_mailbox_header, open_space_mailbox_key_slot,
    seal_space_mailbox_key_slot, seal_space_mailbox_object,
};
pub use stream_resume::{
    CryptographicallyVerifiedStreamResumeCapability, verify_stream_resume_capability,
};
pub use stream_session::{
    STREAM_SESSION_EXPORTER_LABEL, StreamSessionExporterSecret, bind_stream_session_exporter,
    create_stream_session_proof, stream_session_exporter_context, verify_stream_session_proof,
};
pub use vault::{
    DeviceVaultSession, PasswordKdfParams, PendingPlatformVaultRecord, PreparedPlatformVaultRecord,
    RootVaultSession, UnlockThrottle, VaultCapabilities, VaultError, VaultPassword,
    VaultProtectorKind, VaultRecord, VaultRecordKind, vault_capabilities,
};

pub const CRATE_ROLE: &str = "keys, signatures, encryption, and vault boundary";
