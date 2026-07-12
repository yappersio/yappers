//! Canonical account and peer-relationship document descriptors.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, encode_canonical_body, private},
    domains::IdentifierDomain,
    governance::{DocumentIdBody, derive_document_id},
    ids::{AccountId, DocumentId},
    limits::DOCUMENT_DESCRIPTOR_BYTES,
    wire::{SyncDocumentDescriptorKind, WireVersion},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipDocumentIdBody {
    pub version: WireVersion,
    pub owner_account: AccountId,
    pub peer_account: AccountId,
    pub generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncDocumentDescriptor {
    pub version: WireVersion,
    pub descriptor_kind: SyncDocumentDescriptorKind,
    pub account: Option<DocumentIdBody>,
    pub relationship: Option<RelationshipDocumentIdBody>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedDocumentDescriptor {
    pub version: WireVersion,
    pub descriptor_kind: SyncDocumentDescriptorKind,
    pub account: Option<DocumentIdBody>,
    pub relationship: Option<RelationshipDocumentIdBody>,
}

impl RelationshipDocumentIdBody {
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
            pub fn account(id_body: DocumentIdBody) -> Self {
                Self {
                    version: WireVersion::new(),
                    descriptor_kind: SyncDocumentDescriptorKind::ACCOUNT,
                    account: Some(id_body),
                    relationship: None,
                }
            }

            #[must_use]
            pub fn relationship(id_body: RelationshipDocumentIdBody) -> Self {
                Self {
                    version: WireVersion::new(),
                    descriptor_kind: SyncDocumentDescriptorKind::RELATIONSHIP,
                    account: None,
                    relationship: Some(id_body),
                }
            }

            pub fn validate_shape(&self) -> Result<(), DocumentDescriptorError> {
                if self.descriptor_kind == SyncDocumentDescriptorKind::ACCOUNT {
                    let body = self
                        .account
                        .as_ref()
                        .ok_or(DocumentDescriptorError::DescriptorKindMismatch)?;
                    if self.relationship.is_some() {
                        return Err(DocumentDescriptorError::DescriptorKindMismatch);
                    }
                    encode_canonical_body(body)
                        .map_err(|_| DocumentDescriptorError::InvalidAccountDescriptor)?;
                } else {
                    let body = self
                        .relationship
                        .as_ref()
                        .ok_or(DocumentDescriptorError::DescriptorKindMismatch)?;
                    if self.account.is_some() {
                        return Err(DocumentDescriptorError::DescriptorKindMismatch);
                    }
                    body.validate_shape()?;
                }
                Ok(())
            }

            pub fn derive_document_id(&self) -> Result<DocumentId, DocumentDescriptorError> {
                self.validate_shape()?;
                if let Some(body) = self.account.as_ref() {
                    derive_document_id(body)
                        .map_err(|_| DocumentDescriptorError::InvalidAccountDescriptor)
                } else {
                    derive_relationship_document_id(
                        self.relationship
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
    body: &RelationshipDocumentIdBody,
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

impl private::Sealed for RelationshipDocumentIdBody {}
impl CanonicalBody for RelationshipDocumentIdBody {
    const BODY_NAME: &'static str = "relationship-document-id-body-v1";
    const MAX_BODY_BYTES: usize = DOCUMENT_DESCRIPTOR_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RelationshipDocumentIdBody::validate_shape(self)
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
