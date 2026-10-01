//! Local fetch policy, bound to the descriptor a caller reviewed. These types
//! are not signed, transmitted to peers or stored with an attachment.

pub const AUTO_ATTACHMENT_FETCH_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentFetchPurpose {
    Automatic,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentFetchMetadata {
    pub file_name: String,
    pub media_type: String,
    pub plaintext_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentFetchIntent {
    pub purpose: AttachmentFetchPurpose,
    pub expected_metadata: AttachmentFetchMetadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AttachmentFetchIntentError {
    #[error("the attachment metadata changed after it was reviewed")]
    MetadataChanged,
    #[error("automatic downloads require a nonempty attachment of at most 8 MiB")]
    AutomaticSizeLimit,
    #[error("the attachment reference does not match its immutable origin")]
    ReferenceMismatch,
}

impl AttachmentFetchIntent {
    pub fn manual(expected_metadata: AttachmentFetchMetadata) -> Self {
        Self {
            purpose: AttachmentFetchPurpose::Manual,
            expected_metadata,
        }
    }

    pub fn automatic(expected_metadata: AttachmentFetchMetadata) -> Self {
        Self {
            purpose: AttachmentFetchPurpose::Automatic,
            expected_metadata,
        }
    }

    pub(crate) fn validate(
        &self,
        current: &AttachmentFetchMetadata,
    ) -> Result<(), AttachmentFetchIntentError> {
        if current != &self.expected_metadata {
            return Err(AttachmentFetchIntentError::MetadataChanged);
        }
        if self.purpose == AttachmentFetchPurpose::Automatic
            && (current.plaintext_bytes == 0
                || current.plaintext_bytes > AUTO_ATTACHMENT_FETCH_BYTES)
        {
            return Err(AttachmentFetchIntentError::AutomaticSizeLimit);
        }
        Ok(())
    }
}

impl From<&crate::ScopedMessageAttachmentReference> for AttachmentFetchMetadata {
    fn from(reference: &crate::ScopedMessageAttachmentReference) -> Self {
        Self {
            file_name: reference.file_name.clone(),
            media_type: reference.media_type.clone(),
            plaintext_bytes: reference.plaintext_bytes,
        }
    }
}

impl From<&crate::ConversationAttachment> for AttachmentFetchMetadata {
    fn from(reference: &crate::ConversationAttachment) -> Self {
        Self {
            file_name: reference.file_name.clone(),
            media_type: reference.media_type.clone(),
            plaintext_bytes: reference.plaintext_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(plaintext_bytes: u64) -> AttachmentFetchMetadata {
        AttachmentFetchMetadata {
            file_name: "photo.png".to_owned(),
            media_type: "image/png".to_owned(),
            plaintext_bytes,
        }
    }

    #[test]
    fn automatic_fetch_accepts_the_boundary_and_refuses_zero_or_larger_sizes() {
        for size in [1, AUTO_ATTACHMENT_FETCH_BYTES] {
            let current = metadata(size);
            assert_eq!(
                AttachmentFetchIntent::automatic(current.clone()).validate(&current),
                Ok(())
            );
        }
        for size in [0, AUTO_ATTACHMENT_FETCH_BYTES + 1, u64::MAX] {
            let current = metadata(size);
            assert_eq!(
                AttachmentFetchIntent::automatic(current.clone()).validate(&current),
                Err(AttachmentFetchIntentError::AutomaticSizeLimit)
            );
        }
    }

    #[test]
    fn manual_fetch_keeps_the_existing_size_policy() {
        for size in [0, AUTO_ATTACHMENT_FETCH_BYTES + 1] {
            let current = metadata(size);
            assert_eq!(
                AttachmentFetchIntent::manual(current.clone()).validate(&current),
                Ok(())
            );
        }
    }

    #[test]
    fn both_fetch_purposes_require_every_reviewed_metadata_field() {
        let expected = metadata(100);
        let mut renamed = expected.clone();
        renamed.file_name = "photo.exe".to_owned();
        let mut retyped = expected.clone();
        retyped.media_type = "application/octet-stream".to_owned();
        let mut resized = expected.clone();
        resized.plaintext_bytes += 1;
        for purpose in [
            AttachmentFetchPurpose::Automatic,
            AttachmentFetchPurpose::Manual,
        ] {
            let intent = AttachmentFetchIntent {
                purpose,
                expected_metadata: expected.clone(),
            };
            for current in [&renamed, &retyped, &resized] {
                assert_eq!(
                    intent.validate(current),
                    Err(AttachmentFetchIntentError::MetadataChanged)
                );
            }
        }
    }
}
