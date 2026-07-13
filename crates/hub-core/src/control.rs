//! Bounded outer carriers for pairing and mailbox control protocols.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalShapeError, WireBody, decode_canonical_body, encode_canonical_body,
        private,
    },
    ids::PairingSessionId,
    limits::{CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES},
    mailbox::{MailboxError, MailboxRecord},
    message::MessageType,
    pairing::{PairingCompletion, PairingConfirmation, PairingPreAuthorizationTranscript},
    wire::{MailboxCommandCarrierKind, PairingCarrierKind, WireVersion},
};

pub type ControlPayload = BoundedBytes<CONTROL_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBody {
    pub version: WireVersion,
    pub control_kind: PairingCarrierKind,
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    pub schema_version: u16,
    pub payload: ControlPayload,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxCommand {
    pub version: WireVersion,
    pub command_kind: MailboxCommandCarrierKind,
    pub schema_version: u16,
    pub payload: ControlPayload,
}

impl std::fmt::Debug for MailboxCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MailboxCommand")
            .field("command_kind", &self.command_kind)
            .field("schema_version", &self.schema_version)
            .finish_non_exhaustive()
    }
}

impl PairingBody {
    pub fn from_pre_authorization(
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<Self, PairingControlError> {
        Self::from_payload(
            PairingCarrierKind::PRE_AUTHORIZATION,
            transcript,
            transcript,
        )
    }

    pub fn decode_pre_authorization(
        &self,
    ) -> Result<PairingPreAuthorizationTranscript, PairingControlError> {
        if self.control_kind != PairingCarrierKind::PRE_AUTHORIZATION {
            return Err(PairingControlError::UnexpectedKind);
        }
        let transcript =
            decode_canonical_body::<PairingPreAuthorizationTranscript>(self.payload.as_slice())
                .map_err(|_| PairingControlError::InvalidPayload)?;
        self.validate_transcript_envelope(&transcript)?;
        Ok(transcript)
    }

    pub fn from_confirmation(
        transcript: &PairingPreAuthorizationTranscript,
        confirmation: &PairingConfirmation,
    ) -> Result<Self, PairingControlError> {
        Self::from_payload(PairingCarrierKind::CONFIRMATION, transcript, confirmation)
    }

    pub fn decode_confirmation_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<PairingConfirmation, PairingControlError> {
        if self.control_kind != PairingCarrierKind::CONFIRMATION {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        decode_canonical_body(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)
    }

    pub fn from_completion(
        transcript: &PairingPreAuthorizationTranscript,
        initiator_confirmation: &PairingConfirmation,
    ) -> Result<Self, PairingControlError> {
        let completion = PairingCompletion::for_confirmation(
            transcript.offer.session_id,
            initiator_confirmation,
        )
        .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(PairingCarrierKind::COMPLETION, transcript, &completion)
    }

    pub fn decode_completion_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        initiator_confirmation: &PairingConfirmation,
    ) -> Result<PairingCompletion, PairingControlError> {
        if self.control_kind != PairingCarrierKind::COMPLETION {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        let completion = decode_canonical_body::<PairingCompletion>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        let expected = PairingCompletion::for_confirmation(
            transcript.offer.session_id,
            initiator_confirmation,
        )
        .map_err(|_| PairingControlError::InvalidPayload)?;
        if completion != expected {
            return Err(PairingControlError::ConfirmationDigestMismatch);
        }
        Ok(completion)
    }

    fn from_payload<T: CanonicalBody>(
        control_kind: PairingCarrierKind,
        transcript: &PairingPreAuthorizationTranscript,
        payload: &T,
    ) -> Result<Self, PairingControlError> {
        Ok(Self {
            version: WireVersion::new(),
            control_kind,
            session_id: transcript.offer.session_id,
            expires_at_ms: transcript.offer.expires_at_ms,
            schema_version: 1,
            payload: ControlPayload::new(
                encode_canonical_body(payload).map_err(|_| PairingControlError::InvalidPayload)?,
            )
            .map_err(|_| PairingControlError::InvalidPayload)?,
        })
    }

    fn validate_transcript_envelope(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), PairingControlError> {
        if self.session_id != transcript.offer.session_id {
            return Err(PairingControlError::SessionMismatch);
        }
        if self.expires_at_ms != transcript.offer.expires_at_ms {
            return Err(PairingControlError::ExpiryMismatch);
        }
        Ok(())
    }

    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        if self.schema_version != 1 {
            return Err(ControlShapeError::InvalidPairingSchema);
        }
        if self.expires_at_ms == 0 {
            return Err(ControlShapeError::ZeroPairingExpiry);
        }
        if self.payload.is_empty() {
            return Err(ControlShapeError::EmptyPairingPayload);
        }
        Ok(())
    }
}

impl MailboxCommand {
    pub fn from_record(record: &MailboxRecord) -> Result<Self, MailboxError> {
        Ok(Self {
            version: WireVersion::new(),
            command_kind: MailboxCommandCarrierKind::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: ControlPayload::new(encode_canonical_body(record)?)?,
        })
    }

    pub fn decode_record(&self) -> Result<MailboxRecord, MailboxError> {
        if self.schema_version != 1 {
            return Err(MailboxError::UnexpectedRecord);
        }
        Ok(decode_canonical_body(self.payload.as_slice())?)
    }

    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        if self.schema_version != 1 {
            return Err(ControlShapeError::InvalidMailboxSchema);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlShapeError {
    #[error("pairing carrier schema version must be exactly one")]
    InvalidPairingSchema,
    #[error("mailbox carrier schema version must be exactly one")]
    InvalidMailboxSchema,
    #[error("pairing expiry must be nonzero")]
    ZeroPairingExpiry,
    #[error("pairing carrier payload must not be empty")]
    EmptyPairingPayload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingControlError {
    #[error("pairing carrier contains an invalid payload")]
    InvalidPayload,
    #[error("pairing carrier kind is not valid for this exchange step")]
    UnexpectedKind,
    #[error("pairing carrier session does not match the transcript")]
    SessionMismatch,
    #[error("pairing carrier expiry does not match the transcript")]
    ExpiryMismatch,
    #[error("pairing completion does not acknowledge the exact initiator confirmation")]
    ConfirmationDigestMismatch,
}

macro_rules! canonical_control_body {
    ($type:ty, $name:literal, $message_type:expr, $validator:path) => {
        impl private::Sealed for $type {}

        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = DEVICE_SYNC_CONTROL_BODY_BYTES;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                $validator(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }

        impl WireBody for $type {
            const MESSAGE_TYPE: MessageType = $message_type;
        }
    };
}

canonical_control_body!(
    PairingBody,
    "pairing-body-v1",
    MessageType::Pairing,
    PairingBody::validate_shape
);
canonical_control_body!(
    MailboxCommand,
    "mailbox-command-v1",
    MessageType::MailboxCommand,
    MailboxCommand::validate_shape
);
