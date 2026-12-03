//! Backup buddies (P-ACCOUNT-BACKUP): root-signed mutual trust between two friends, and the
//! direct friend exchange that keeps a verified copy of each one's encrypted backup with the
//! other.
//!
//! Each side states its trust in the other with a statement its account ROOT signs, so any
//! holder of the account id verifies it without device authority. The later statement of a
//! grantor about a grantee stands: the higher sequence, and at an equal sequence a revocation.
//! Trust is mutual only while both standing statements grant it.
//!
//! One bi-stream carries one request and one response under [`crate::ALPN_ACCOUNT_BACKUP`]:
//! MEET exchanges trust statements and challenges the responder's copy of the requester's
//! backup, OFFER hands over the requester's newest backup file, and RETRIEVE lets a device
//! restored from the recovery words fetch the copy a friend holds. RELINK, signed by the root
//! as RETRIEVE is, asks a friend that still holds the account as accepted for the friend's own
//! invite ([`BackupBuddyOutcome::INVITE`]), so the restored device can ask it for a re-sync, and
//! SPACES, signed the same way, for the Spaces both accounts are members of
//! ([`BackupBuddyOutcome::SPACES`]). A
//! file (or the invite) follows its request or response as [`BackupFileChunk`] frames, so no
//! frame exceeds the absolute frame body.
use serde::{Deserialize, Serialize};

use crate::{
    account_backup::{AccountBackupVersion, MAX_ACCOUNT_BACKUP_BYTES},
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, WireBody, private,
    },
    ids::{AccountId, IrohEndpointId},
    limits::{FRAME_EXTENSION_BYTES, SMALL_EXTENSION_BYTES},
    message::MessageType,
    space_recovery::SPACE_RECOVERY_DIRECTORY_BYTES,
    wire::{BackupBuddyOutcome, BackupBuddyRequestKind, Ed25519Signature, WireVersion},
};

pub const BACKUP_POSSESSION_DOMAIN: &[u8] = b"hub.account-backup-possession.v1";
pub const BACKUP_BUDDY_CONTROL_BODY_BYTES: usize = 3 * 1024 + FRAME_EXTENSION_BYTES;
/// The most bytes a RELINK answer's invite takes: one canonical friend discovery.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_RELINK_INVITE_BYTES: usize = crate::friend_invite::FRIEND_INVITE_PAYLOAD_BYTES;
pub const BACKUP_FILE_CHUNK_BYTES: usize = 512 * 1024;
pub const BACKUP_FILE_CHUNK_BODY_BYTES: usize =
    BACKUP_FILE_CHUNK_BYTES + 16 + FRAME_EXTENSION_BYTES;

/// The chunk frames that carry the largest backup file.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_BACKUP_FILE_CHUNKS: usize =
    crate::account_backup::MAX_ACCOUNT_BACKUP_BYTES.div_ceil(BACKUP_FILE_CHUNK_BYTES);

/// The chunk frames that carry a file of `file_len` bytes.
#[must_use]
pub const fn backup_file_chunks(file_len: u32) -> usize {
    (file_len as usize).div_ceil(BACKUP_FILE_CHUNK_BYTES)
}

/// One account's statement about holding backups with one friend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupTrustUnsigned {
    pub version: WireVersion,
    pub grantor: AccountId,
    pub grantee: AccountId,
    /// Allocated above every statement of this grantor about this grantee seen so far.
    pub sequence: u64,
    /// True grants trust; false revokes it.
    pub granted: bool,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedBackupTrust {
    pub version: WireVersion,
    pub unsigned: BackupTrustUnsigned,
    pub root_signature: Ed25519Signature,
}

impl SignedBackupTrust {
    /// Order of one grantor's statements about one grantee: the higher sequence stands, and
    /// at an equal sequence a revocation outranks a grant. Signature bytes break otherwise
    /// equivalent ties identically on every device.
    #[must_use]
    pub const fn precedence(&self) -> (u64, bool, [u8; 64]) {
        (
            self.unsigned.sequence,
            !self.unsigned.granted,
            *self.root_signature.as_bytes(),
        )
    }

    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let unsigned = &self.unsigned;
        if unsigned.grantor.as_bytes() == &[0; 32]
            || unsigned.grantee.as_bytes() == &[0; 32]
            || unsigned.grantor == unsigned.grantee
            || unsigned.sequence == 0
            || self.root_signature.as_bytes() == &[0; 64]
        {
            return Err(CanonicalShapeError::new("invalid backup trust statement"));
        }
        nested_unsigned(&self.unsigned)
    }
}

/// A restored device's request for the copy a friend holds. The owner's root signs the holder
/// endpoint addressed, the actual claimant endpoint and a fresh nonce, so the holder serves it
/// to that endpoint only. A restoring device knows its holders by endpoint, not by account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRetrieveUnsigned {
    pub version: WireVersion,
    pub owner: AccountId,
    pub holder_endpoint_id: IrohEndpointId,
    pub claimant_endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub ext: BackupRetrieveExt,
}

crate::codec::extensions! {
    /// Freshness window of a root-signed backup retrieve request.
    pub struct BackupRetrieveExt {
        2 => expires_at_ms: u64,
    }
}

/// How long a root-signed backup retrieve request stays fresh.
pub const BACKUP_RETRIEVE_WINDOW_MS: u64 = 5 * 60 * 1_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedBackupRetrieve {
    pub version: WireVersion,
    pub unsigned: BackupRetrieveUnsigned,
    pub root_signature: Ed25519Signature,
}

impl SignedBackupRetrieve {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let unsigned = &self.unsigned;
        if unsigned.owner.as_bytes() == &[0; 32]
            || unsigned.holder_endpoint_id.as_bytes() == &[0; 32]
            || unsigned.claimant_endpoint_id.as_bytes() == &[0; 32]
            || unsigned.holder_endpoint_id == unsigned.claimant_endpoint_id
            || unsigned.nonce == [0; 32]
            || self.root_signature.as_bytes() == &[0; 64]
        {
            return Err(CanonicalShapeError::new("invalid backup retrieve request"));
        }
        nested_unsigned(&self.unsigned)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupBuddyRequest {
    pub version: WireVersion,
    pub kind: BackupBuddyRequestKind,
    /// The requester's standing statement about the responder (MEET, OFFER).
    pub trust: Option<SignedBackupTrust>,
    /// A fresh challenge over the copy the responder holds of the requester's backup.
    pub nonce: [u8; 32],
    /// The length of the requester's newest backup file, which follows in chunks (OFFER only).
    pub file_len: u32,
    /// The restored device's root-signed request (RETRIEVE only).
    pub retrieve: Option<SignedBackupRetrieve>,
    pub ext: OpaqueExtensions,
}

/// What a holder keeps of an owner's backup, and its answer to the owner's challenge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupHeldCopy {
    pub backup_version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    /// [`backup_possession_proof`] over the request's nonce and the stored file.
    pub proof: [u8; 32],
}

// Additive response extension: the sequence the holder already has for the requester's trust
// statement when it refused the offered one as stale. Older builds ignore the even field.
crate::codec::extensions! {
    /// Optional holder feedback on a refused trust statement.
    pub struct BackupBuddyResponseExt {
        2 => held_sequence: u64,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupBuddyResponse {
    pub version: WireVersion,
    pub outcome: BackupBuddyOutcome,
    /// The responder's standing statement about the requester.
    pub trust: Option<SignedBackupTrust>,
    /// A5: the responder keeps two copies of the requester's (or, for RETRIEVE, the owner's)
    /// backup. `held` is the newest copy that chains to what it held, with its proof.
    pub held: Option<BackupHeldCopy>,
    /// The length of `held`'s file, which follows in chunks (RETRIEVE only).
    pub file_len: u32,
    /// The newest copy that does not chain to `held`, with its proof; only beside `held`.
    pub other: Option<BackupHeldCopy>,
    /// The length of `other`'s file, which follows `held`'s file in chunks (RETRIEVE only).
    pub other_file_len: u32,
    pub ext: BackupBuddyResponseExt,
}

/// One piece of a backup file. Every chunk but the last is exactly
/// [`BACKUP_FILE_CHUNK_BYTES`] long.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFileChunk {
    pub version: WireVersion,
    pub bytes: BoundedBytes<BACKUP_FILE_CHUNK_BYTES>,
    pub ext: OpaqueExtensions,
}

/// Possession proof: BLAKE3 over the domain, both accounts, the challenge nonce and the exact
/// stored file. Only a holder of the very bytes answers a fresh nonce; a reply from another
/// meeting, owner or holder never matches.
#[must_use]
pub fn backup_possession_proof(
    owner: AccountId,
    holder: AccountId,
    nonce: &[u8; 32],
    file: &[u8],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(BACKUP_POSSESSION_DOMAIN);
    hasher.update(owner.as_bytes());
    hasher.update(holder.as_bytes());
    hasher.update(nonce);
    hasher.update(file);
    *hasher.finalize().as_bytes()
}

fn nested_unsigned<T: CanonicalBody>(unsigned: &T) -> Result<(), CanonicalShapeError> {
    crate::codec::encode_canonical_body(unsigned).map_err(|error| match error {
        crate::codec::CanonicalWireError::Unknown(part) => CanonicalShapeError::from_unknown(part),
        _ => CanonicalShapeError::new("invalid nested backup statement"),
    })?;
    Ok(())
}

impl private::Sealed for BackupTrustUnsigned {}
impl CanonicalBody for BackupTrustUnsigned {
    const BODY_NAME: &'static str = "account-backup-trust-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 512;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}
impl private::Sealed for SignedBackupTrust {}
impl CanonicalBody for SignedBackupTrust {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }
    const BODY_NAME: &'static str = "account-backup-trust-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 1024;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Self::validate_shape(self)
    }
}
impl private::Sealed for BackupRetrieveUnsigned {}
impl CanonicalBody for BackupRetrieveUnsigned {
    const BODY_NAME: &'static str = "account-backup-retrieve-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 512;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}
impl private::Sealed for SignedBackupRetrieve {}
impl CanonicalBody for SignedBackupRetrieve {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }
    const BODY_NAME: &'static str = "account-backup-retrieve-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 1024;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Self::validate_shape(self)
    }
}

impl private::Sealed for BackupBuddyRequest {}
impl CanonicalBody for BackupBuddyRequest {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        if let Some(trust) = &self.trust {
            crate::codec::validate_nested_body(trust)?;
        }
        if let Some(retrieve) = &self.retrieve {
            crate::codec::validate_nested_body(retrieve)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "account-backup-buddy-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BACKUP_BUDDY_CONTROL_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.kind.code()));
        }
        let file = self.file_len as usize;
        let shaped = match self.kind {
            BackupBuddyRequestKind::MEET => {
                self.trust.is_some() && file == 0 && self.retrieve.is_none()
            }
            BackupBuddyRequestKind::OFFER => {
                self.trust.is_some()
                    && (1..=MAX_ACCOUNT_BACKUP_BYTES).contains(&file)
                    && self.retrieve.is_none()
            }
            BackupBuddyRequestKind::RETRIEVE
            | BackupBuddyRequestKind::RELINK
            | BackupBuddyRequestKind::SPACES => {
                self.trust.is_none() && file == 0 && self.retrieve.is_some()
            }
            _ => false,
        };
        if !shaped || self.nonce == [0; 32] {
            return Err(CanonicalShapeError::new("invalid backup buddy request"));
        }
        if let Some(trust) = &self.trust {
            trust.validate_shape()?;
        }
        if let Some(retrieve) = &self.retrieve {
            retrieve.validate_shape()?;
            if retrieve.unsigned.nonce != self.nonce {
                return Err(CanonicalShapeError::new("backup retrieve nonce mismatch"));
            }
        }
        Ok(())
    }
}
impl WireBody for BackupBuddyRequest {
    const MESSAGE_TYPE: MessageType = MessageType::BackupBuddyRequest;
}

impl private::Sealed for BackupBuddyResponse {}
impl CanonicalBody for BackupBuddyResponse {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        if let Some(trust) = &self.trust {
            crate::codec::validate_nested_body(trust)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "account-backup-buddy-response-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BACKUP_BUDDY_CONTROL_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.outcome.is_known() {
            return Err(CanonicalShapeError::unknown(self.outcome.code()));
        }
        if self.other.is_some() && self.held.is_none()
            || self.other_file_len != 0 && (self.other.is_none() || self.file_len == 0)
            || self.other_file_len as usize > MAX_ACCOUNT_BACKUP_BYTES
        {
            return Err(CanonicalShapeError::new(
                "second backup copy without the first",
            ));
        }
        if self.outcome == BackupBuddyOutcome::INVITE {
            // RELINK: only the invite follows; no backup copy is named.
            if self.held.is_some()
                || self.trust.is_some()
                || !(1..=MAX_RELINK_INVITE_BYTES).contains(&(self.file_len as usize))
            {
                return Err(CanonicalShapeError::new("invalid backup buddy invite"));
            }
            return Ok(());
        }
        if self.outcome == BackupBuddyOutcome::SPACES {
            // SPACES: only the shared Space directory follows.
            if self.held.is_some()
                || self.trust.is_some()
                || !(1..=SPACE_RECOVERY_DIRECTORY_BYTES).contains(&(self.file_len as usize))
            {
                return Err(CanonicalShapeError::new("invalid backup buddy space list"));
            }
            return Ok(());
        }
        let refused = self.outcome != BackupBuddyOutcome::OK;
        if refused && (self.held.is_some() || self.file_len != 0)
            || self.file_len as usize > MAX_ACCOUNT_BACKUP_BYTES
        {
            return Err(CanonicalShapeError::new("invalid backup buddy response"));
        }
        if self.file_len != 0 && self.held.is_none() {
            return Err(CanonicalShapeError::new("backup file without its version"));
        }
        if let Some(trust) = &self.trust {
            trust.validate_shape()?;
        }
        Ok(())
    }
}
impl WireBody for BackupBuddyResponse {
    const MESSAGE_TYPE: MessageType = MessageType::BackupBuddyResponse;
}

impl private::Sealed for BackupFileChunk {}
impl CanonicalBody for BackupFileChunk {
    const BODY_NAME: &'static str = "account-backup-file-chunk-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BACKUP_FILE_CHUNK_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.bytes.is_empty() {
            return Err(CanonicalShapeError::new("empty backup file chunk"));
        }
        Ok(())
    }
}
impl WireBody for BackupFileChunk {
    const MESSAGE_TYPE: MessageType = MessageType::BackupFileChunk;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        codec::{decode_canonical_body, encode_canonical_body},
        ids::DeviceId,
    };

    fn trust(sequence: u64, granted: bool) -> SignedBackupTrust {
        SignedBackupTrust {
            version: WireVersion::new(),
            unsigned: BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor: AccountId::from_bytes([1; 32]),
                grantee: AccountId::from_bytes([2; 32]),
                sequence,
                granted,
                ext: OpaqueExtensions::default(),
            },
            root_signature: Ed25519Signature::from_bytes([3; 64]),
        }
    }

    #[test]
    fn later_statements_stand_and_a_revocation_outranks_an_equal_grant() {
        assert!(trust(2, true).precedence() > trust(1, false).precedence());
        assert!(trust(2, false).precedence() > trust(2, true).precedence());
        let mut own = trust(1, true);
        own.unsigned.grantee = own.unsigned.grantor;
        assert!(own.validate_shape().is_err());
        assert!(trust(0, true).validate_shape().is_err());
    }

    /// HUNT-sync-backup-6: the optional stale-sequence reply is additive: an even, ignorable
    /// field that old builds drop and new builds carry exactly.
    #[test]
    fn a_stale_trust_reply_carries_an_optional_ignorable_sequence() {
        let response = BackupBuddyResponse {
            version: WireVersion::new(),
            outcome: BackupBuddyOutcome::NOT_TRUSTED,
            trust: None,
            held: None,
            file_len: 0,
            other: None,
            other_file_len: 0,
            ext: BackupBuddyResponseExt {
                held_sequence: Some(42),
                ..Default::default()
            },
        };
        let bytes = encode_canonical_body(&response).unwrap();
        assert_eq!(
            decode_canonical_body::<BackupBuddyResponse>(&bytes).unwrap(),
            response
        );
        let without = BackupBuddyResponse {
            ext: Default::default(),
            ..response
        };
        assert_eq!(
            decode_canonical_body::<BackupBuddyResponse>(&encode_canonical_body(&without).unwrap())
                .unwrap(),
            without
        );
    }

    #[test]
    fn requests_carry_exactly_their_kind_fields_and_roundtrip() {
        let meet = BackupBuddyRequest {
            version: WireVersion::new(),
            kind: BackupBuddyRequestKind::MEET,
            trust: Some(trust(1, true)),
            nonce: [4; 32],
            file_len: 0,
            retrieve: None,
            ext: OpaqueExtensions::default(),
        };
        let bytes = encode_canonical_body(&meet).unwrap();
        assert_eq!(
            decode_canonical_body::<BackupBuddyRequest>(&bytes).unwrap(),
            meet
        );
        let mut offer_without_file = meet.clone();
        offer_without_file.kind = BackupBuddyRequestKind::OFFER;
        assert!(encode_canonical_body(&offer_without_file).is_err());
        let mut unchallenged = meet;
        unchallenged.nonce = [0; 32];
        assert!(encode_canonical_body(&unchallenged).is_err());
        let refused_with_copy = BackupBuddyResponse {
            version: WireVersion::new(),
            outcome: BackupBuddyOutcome::NOT_TRUSTED,
            trust: None,
            held: Some(BackupHeldCopy {
                backup_version: AccountBackupVersion {
                    counter: 1,
                    author_device_id: DeviceId::from_bytes([5; 32]),
                },
                ciphertext_hash: [6; 32],
                proof: [7; 32],
            }),
            file_len: 0,
            other: None,
            other_file_len: 0,
            ext: Default::default(),
        };
        assert!(encode_canonical_body(&refused_with_copy).is_err());
        assert_eq!(backup_file_chunks(1), 1);
        assert_eq!(backup_file_chunks(BACKUP_FILE_CHUNK_BYTES as u32), 1);
        assert_eq!(backup_file_chunks(MAX_ACCOUNT_BACKUP_BYTES as u32), 32);
        const {
            assert!(BACKUP_FILE_CHUNK_BODY_BYTES <= crate::limits::ABSOLUTE_FRAME_BODY_BYTES);
        }
        assert_eq!(BackupBuddyRequest::MESSAGE_TYPE.code(), 0x0028);
        assert_eq!(BackupBuddyResponse::MESSAGE_TYPE.code(), 0x0029);
        assert_eq!(BackupFileChunk::MESSAGE_TYPE.code(), 0x002a);
        assert_eq!(crate::ALPN_ACCOUNT_BACKUP, b"/hub/account-backup/1");
    }

    #[test]
    fn a_critical_field_inside_a_signed_statement_is_unknown_and_an_ignorable_one_is_kept() {
        let with_field = |field: u16| {
            let mut statement = trust(1, true);
            statement.unsigned.ext.unknown.push(field, vec![7]);
            BackupBuddyRequest {
                version: WireVersion::new(),
                kind: BackupBuddyRequestKind::MEET,
                trust: Some(statement),
                nonce: [4; 32],
                file_len: 0,
                retrieve: None,
                ext: OpaqueExtensions::default(),
            }
        };
        let critical = postcard::to_allocvec(&with_field(9)).unwrap();
        assert!(matches!(
            decode_canonical_body::<BackupBuddyRequest>(&critical),
            Err(crate::codec::CanonicalWireError::Unknown(
                crate::codec::UnknownPart::CriticalField(9)
            ))
        ));
        let ignorable = with_field(8);
        let bytes = encode_canonical_body(&ignorable).unwrap();
        assert_eq!(
            decode_canonical_body::<BackupBuddyRequest>(&bytes).unwrap(),
            ignorable
        );
    }

    /// The canonical bytes of a body ending in an empty region, encoded without validation.
    fn unvalidated<T: Serialize>(value: &T) -> Vec<u8> {
        let mut bytes = postcard::to_allocvec(value).unwrap();
        assert_eq!(bytes.pop(), Some(0));
        bytes
    }

    #[test]
    fn a_newer_request_kind_or_outcome_is_unknown_and_a_known_one_keeps_its_shape() {
        use crate::codec::{CanonicalWireError, UnknownPart};

        let request = BackupBuddyRequest {
            version: WireVersion::new(),
            kind: BackupBuddyRequestKind::from_code(9).unwrap(),
            trust: None,
            nonce: [4; 32],
            file_len: 0,
            retrieve: None,
            ext: OpaqueExtensions::default(),
        };
        assert!(matches!(
            decode_canonical_body::<BackupBuddyRequest>(&unvalidated(&request)),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(9)))
        ));
        let mut meet_without_trust = request;
        meet_without_trust.kind = BackupBuddyRequestKind::MEET;
        assert!(matches!(
            decode_canonical_body::<BackupBuddyRequest>(&unvalidated(&meet_without_trust)),
            Err(CanonicalWireError::InvalidShape { .. })
        ));

        let response = BackupBuddyResponse {
            version: WireVersion::new(),
            outcome: BackupBuddyOutcome::from_code(8).unwrap(),
            trust: None,
            held: None,
            file_len: 0,
            other: None,
            other_file_len: 0,
            ext: Default::default(),
        };
        assert!(matches!(
            decode_canonical_body::<BackupBuddyResponse>(&unvalidated(&response)),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(8)))
        ));
    }

    /// RELINK carries a root-signed request as RETRIEVE does; its INVITE answer carries only
    /// an invite of bounded length, never a backup version or a trust statement.
    #[test]
    fn a_relink_answer_carries_only_a_bounded_invite() {
        use crate::codec::CanonicalWireError;

        let relink = BackupBuddyRequest {
            version: WireVersion::new(),
            kind: BackupBuddyRequestKind::RELINK,
            trust: None,
            nonce: [4; 32],
            file_len: 0,
            retrieve: None,
            ext: OpaqueExtensions::default(),
        };
        assert!(matches!(
            decode_canonical_body::<BackupBuddyRequest>(&unvalidated(&relink)),
            Err(CanonicalWireError::InvalidShape { .. })
        ));
        let invite = |file_len: u32, held: Option<BackupHeldCopy>| BackupBuddyResponse {
            version: WireVersion::new(),
            outcome: BackupBuddyOutcome::INVITE,
            trust: None,
            held,
            file_len,
            other: None,
            other_file_len: 0,
            ext: Default::default(),
        };
        let good = invite(MAX_RELINK_INVITE_BYTES as u32, None);
        assert_eq!(
            decode_canonical_body::<BackupBuddyResponse>(&encode_canonical_body(&good).unwrap())
                .unwrap(),
            good
        );
        let held = BackupHeldCopy {
            backup_version: AccountBackupVersion {
                counter: 1,
                author_device_id: crate::ids::DeviceId::from_bytes([1; 32]),
            },
            ciphertext_hash: [2; 32],
            proof: [3; 32],
        };
        for bad in [
            invite(0, None),
            invite(MAX_RELINK_INVITE_BYTES as u32 + 1, None),
            invite(10, Some(held)),
        ] {
            assert!(matches!(
                decode_canonical_body::<BackupBuddyResponse>(&unvalidated(&bad)),
                Err(CanonicalWireError::InvalidShape { .. })
            ));
        }
    }

    /// A5: a RETRIEVE answer names both held copies, and their files follow in that order. A
    /// second copy never stands without the first, nor a second file without the first.
    #[test]
    fn a_response_carries_two_copies_and_never_a_second_alone() {
        use crate::codec::CanonicalWireError;

        let copy = |counter| BackupHeldCopy {
            backup_version: AccountBackupVersion {
                counter,
                author_device_id: DeviceId::from_bytes([1; 32]),
            },
            ciphertext_hash: [2; 32],
            proof: [3; 32],
        };
        let both = BackupBuddyResponse {
            version: WireVersion::new(),
            outcome: BackupBuddyOutcome::OK,
            trust: None,
            held: Some(copy(9)),
            file_len: 100,
            other: Some(copy(3)),
            other_file_len: 50,
            ext: Default::default(),
        };
        assert_eq!(
            decode_canonical_body::<BackupBuddyResponse>(&encode_canonical_body(&both).unwrap())
                .unwrap(),
            both
        );
        let meet = BackupBuddyResponse {
            file_len: 0,
            other_file_len: 0,
            ..both.clone()
        };
        assert!(encode_canonical_body(&meet).is_ok());
        for bad in [
            BackupBuddyResponse {
                held: None,
                file_len: 0,
                ..both.clone()
            },
            BackupBuddyResponse {
                file_len: 0,
                ..both.clone()
            },
            BackupBuddyResponse {
                other: None,
                ..both.clone()
            },
            BackupBuddyResponse {
                outcome: BackupBuddyOutcome::NOT_HELD,
                held: None,
                file_len: 0,
                other_file_len: 0,
                ..both
            },
        ] {
            assert!(matches!(
                decode_canonical_body::<BackupBuddyResponse>(&unvalidated(&bad)),
                Err(CanonicalWireError::InvalidShape { .. })
            ));
        }
    }

    #[test]
    fn possession_proofs_bind_nonce_accounts_and_exact_bytes() {
        let owner = AccountId::from_bytes([1; 32]);
        let holder = AccountId::from_bytes([2; 32]);
        let proof = backup_possession_proof(owner, holder, &[9; 32], b"file");
        assert_eq!(
            proof,
            backup_possession_proof(owner, holder, &[9; 32], b"file")
        );
        assert_ne!(
            proof,
            backup_possession_proof(owner, holder, &[8; 32], b"file")
        );
        assert_ne!(
            proof,
            backup_possession_proof(holder, owner, &[9; 32], b"file")
        );
        assert_ne!(
            proof,
            backup_possession_proof(owner, holder, &[9; 32], b"filf")
        );
    }
}
