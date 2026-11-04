//! Signing preimages whose designated signature is inside a CB child.
//!
//! Rebuild only that child's length prefix. All unrelated signed bytes and both
//! extension regions remain present, as the signup and RecordGet contracts require.

use super::{
    records::RecordKind,
    requests::{Describe, RecordGet},
};
use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalWireError, OpaqueExtensions, bounded_bytes, canonical_body, encode_canonical_body,
    },
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct SignupPreimage {
    signup: Option<BoundedBytes<743>>,
    ext: OpaqueExtensions,
}
canonical_body!(SignupPreimage, "mailbox-signup-preimage", 778; ext=32);

#[derive(Serialize, Deserialize)]
struct ReadPreimage {
    kind: RecordKind,
    record_id: Option<[u8; 32]>,
    page_index: u32,
    read_proof: Option<BoundedBytes<144>>,
    ext: OpaqueExtensions,
}
canonical_body!(ReadPreimage, "mailbox-read-preimage", 220; ext=32);

impl Describe {
    /// Signup signature body: the complete Describe with only signup.signature
    /// omitted and its CB length recomputed. Both extension regions are bound.
    pub fn signup_unsigned_bytes(&self) -> Result<Vec<u8>, CanonicalWireError> {
        encode_canonical_body(self)?;
        let signup = self
            .signup
            .as_ref()
            .map(|bytes| {
                bytes
                    .decode()
                    .and_then(|body| body.unsigned_bytes())
                    .and_then(|bytes| bounded_bytes(bytes, "mailbox nested signature preimage"))
            })
            .transpose()?;
        encode_canonical_body(&SignupPreimage {
            signup,
            ext: self.ext.clone(),
        })
    }
}
impl RecordGet {
    /// Read-grant signature body: the whole RecordGet with only
    /// read_proof.signature omitted and that child's CB length recomputed.
    pub fn read_unsigned_bytes(&self) -> Result<Vec<u8>, CanonicalWireError> {
        encode_canonical_body(self)?;
        let read_proof = self
            .read_proof
            .as_ref()
            .map(|bytes| {
                bytes
                    .decode()
                    .and_then(|body| body.unsigned_bytes())
                    .and_then(|bytes| bounded_bytes(bytes, "mailbox nested signature preimage"))
            })
            .transpose()?;
        encode_canonical_body(&ReadPreimage {
            kind: self.kind,
            record_id: self.record_id,
            page_index: self.page_index,
            read_proof,
            ext: self.ext.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    //! A CB varint width change must be part of signature omission.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::CanonicalBytes;
    use crate::mailbox::ids::GrantId;
    use crate::mailbox::requests::RecordReadProof;
    use crate::{codec::decode_canonical_body, wire::Ed25519Signature};

    #[test]
    fn read_preimage_rewrites_child_length_and_preserves_both_regions() {
        let ext: OpaqueExtensions =
            postcard::from_bytes(&[63, 2, 61].into_iter().chain([9; 61]).collect::<Vec<_>>())
                .unwrap();
        let proof = RecordReadProof {
            grant_id: GrantId::from_bytes([1; 16]),
            signature: Ed25519Signature::from_bytes([7; 64]),
            ext,
        };
        let request = RecordGet {
            kind: RecordKind::ACCOUNT_AUTHORITY,
            record_id: Some([3; 32]),
            page_index: 300,
            read_proof: Some(CanonicalBytes::from_value(&proof).unwrap()),
            ext: postcard::from_bytes(&[3, 4, 1, 8]).unwrap(),
        };
        let signed = encode_canonical_body(&request).unwrap();
        let unsigned = request.read_unsigned_bytes().unwrap();
        assert_eq!(signed.len() - unsigned.len(), 65); // Signature + shrinking CB varint.
        let decoded = decode_canonical_body::<ReadPreimage>(&unsigned).unwrap();
        assert_eq!(
            decoded.read_proof.unwrap().as_slice(),
            proof.unsigned_bytes().unwrap()
        );
        assert_eq!(decoded.ext, request.ext);
    }
}
