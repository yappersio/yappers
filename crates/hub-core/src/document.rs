//! Canonical account and peer-relationship document descriptors.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, encode_canonical_body, private},
    domains::IdentifierDomain,
    governance::{DocumentIdBodyV1, derive_document_id},
    ids::{AccountId, DocumentId},
    limits::DOCUMENT_DESCRIPTOR_BYTES,
    wire::{SyncDocumentDescriptorKind, WireVersion},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipDocumentIdBodyV1 {
    pub version: WireVersion,
    pub owner_account: AccountId,
    pub peer_account: AccountId,
    pub generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncDocumentDescriptor {
    pub version: WireVersion,
    pub descriptor_kind: SyncDocumentDescriptorKind,
    pub account_v1: Option<DocumentIdBodyV1>,
    pub relationship_v1: Option<RelationshipDocumentIdBodyV1>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedDocumentDescriptor {
    pub version: WireVersion,
    pub descriptor_kind: SyncDocumentDescriptorKind,
    pub account_v1: Option<DocumentIdBodyV1>,
    pub relationship_v1: Option<RelationshipDocumentIdBodyV1>,
}

impl RelationshipDocumentIdBodyV1 {
    pub fn validate_shape(&self) -> Result<(), DocumentDescriptorError> {
        if self.owner_account == self.peer_account {
            return Err(DocumentDescriptorError::OwnerEqualsPeer);
        }
        if self.generation != 1 {
            return Err(DocumentDescriptorError::InvalidRelationshipGeneration);
        }
        Ok(())
    }
}

macro_rules! descriptor_impl {
    ($type:ty) => {
        impl $type {
            #[must_use]
            pub fn account_v1(id_body: DocumentIdBodyV1) -> Self {
                Self {
                    version: WireVersion::new(),
                    descriptor_kind: SyncDocumentDescriptorKind::ACCOUNT_V1,
                    account_v1: Some(id_body),
                    relationship_v1: None,
                }
            }

            #[must_use]
            pub fn relationship_v1(id_body: RelationshipDocumentIdBodyV1) -> Self {
                Self {
                    version: WireVersion::new(),
                    descriptor_kind: SyncDocumentDescriptorKind::RELATIONSHIP_V1,
                    account_v1: None,
                    relationship_v1: Some(id_body),
                }
            }

            pub fn validate_shape(&self) -> Result<(), DocumentDescriptorError> {
                if self.descriptor_kind == SyncDocumentDescriptorKind::ACCOUNT_V1 {
                    let body = self
                        .account_v1
                        .as_ref()
                        .ok_or(DocumentDescriptorError::DescriptorKindMismatch)?;
                    if self.relationship_v1.is_some() {
                        return Err(DocumentDescriptorError::DescriptorKindMismatch);
                    }
                    encode_canonical_body(body)
                        .map_err(|_| DocumentDescriptorError::InvalidAccountDescriptor)?;
                } else {
                    let body = self
                        .relationship_v1
                        .as_ref()
                        .ok_or(DocumentDescriptorError::DescriptorKindMismatch)?;
                    if self.account_v1.is_some() {
                        return Err(DocumentDescriptorError::DescriptorKindMismatch);
                    }
                    body.validate_shape()?;
                }
                Ok(())
            }

            pub fn derive_document_id(&self) -> Result<DocumentId, DocumentDescriptorError> {
                self.validate_shape()?;
                if let Some(body) = self.account_v1.as_ref() {
                    derive_document_id(body)
                        .map_err(|_| DocumentDescriptorError::InvalidAccountDescriptor)
                } else {
                    derive_relationship_document_id(
                        self.relationship_v1
                            .as_ref()
                            .ok_or(DocumentDescriptorError::DescriptorKindMismatch)?,
                    )
                }
            }
        }
    };
}

descriptor_impl!(SyncDocumentDescriptor);
descriptor_impl!(PersistedDocumentDescriptor);

pub fn derive_relationship_document_id(
    body: &RelationshipDocumentIdBodyV1,
) -> Result<DocumentId, DocumentDescriptorError> {
    let canonical = encode_canonical_body(body)
        .map_err(|_| DocumentDescriptorError::InvalidRelationshipDescriptor)?;
    Ok(DocumentId::from_bytes(blake3::derive_key(
        IdentifierDomain::RelationshipDocument.as_str(),
        &canonical,
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DocumentDescriptorError {
    #[error("relationship document owner must differ from peer")]
    OwnerEqualsPeer,
    #[error("relationship document generation must equal one")]
    InvalidRelationshipGeneration,
    #[error("document descriptor kind does not match its selected body")]
    DescriptorKindMismatch,
    #[error("account document descriptor is invalid")]
    InvalidAccountDescriptor,
    #[error("relationship document descriptor is invalid")]
    InvalidRelationshipDescriptor,
}

impl private::Sealed for RelationshipDocumentIdBodyV1 {}
impl CanonicalBody for RelationshipDocumentIdBodyV1 {
    const BODY_NAME: &'static str = "relationship-document-id-body-v1";
    const MAX_BODY_BYTES: usize = DOCUMENT_DESCRIPTOR_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RelationshipDocumentIdBodyV1::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid relationship document id body"))
    }
}

macro_rules! canonical_descriptor {
    ($type:ty, $name:literal) => {
        impl private::Sealed for $type {}
        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = DOCUMENT_DESCRIPTOR_BYTES;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                <$type>::validate_shape(self)
                    .map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_descriptor!(SyncDocumentDescriptor, "sync-document-descriptor-v1");
canonical_descriptor!(
    PersistedDocumentDescriptor,
    "persisted-document-descriptor-v1"
);
