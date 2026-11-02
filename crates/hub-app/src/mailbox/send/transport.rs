//! Ordinary contact writers use the exact frozen ticket/copy on an already
//! privacy-routed, pinned session. This adapter never dials, signs root control,
//! creates work puzzles, changes deadlines or interprets custody as delivery.
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox::{
        copy::Copy,
        ids::{CopyId, StoreId},
        ops::FrameKind,
        replies::{PutReply, StatusReply},
        requests::{Put, Status},
        service::StoreIntroduction,
        ticket::StoreTicket,
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::mailbox::{MailboxSigningKey, PersistentDomain, verify_persistent};
use hub_net::protocols::mailbox::{ClientError, MailboxSession};

/// One nonzero contact grant and its already connected explicitly pinned service.
/// Caller-owned repository checks authorize every attempt and preserve its source CAS.
pub struct ContactSendTransport {
    session: MailboxSession,
    ticket: StoreTicket,
    signer: MailboxSigningKey,
}
impl ContactSendTransport {
    /// Checks exact current ticket/introduction semantics and TLS endpoint binding.
    /// The pin comes from installed configuration; a carried signature adds no trust.
    pub fn new(
        session: MailboxSession,
        ticket: StoreTicket,
        introduction: &StoreIntroduction,
        pin: Ed25519PublicKey,
        corrected_now_ms: u64,
    ) -> Result<Self, ClientError> {
        let ticket = decode_canonical_body::<StoreTicket>(&encode_canonical_body(&ticket)?)?;
        let introduction =
            decode_canonical_body::<StoreIntroduction>(&encode_canonical_body(introduction)?)?;
        if ticket.grant_id.is_zero()
            || ticket.store_id != introduction.store_id
            || introduction.service_key != pin.into_bytes()
            || introduction.endpoint != *session.binding().remote_endpoint()
            || introduction.expires_at < corrected_now_ms
        {
            return Err(ClientError::Authentication);
        }
        verify_persistent(
            pin,
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes()?,
            introduction.signature,
        )?;
        let signer = MailboxSigningKey::from_seed(ticket.write_seed.into());
        Ok(Self {
            session,
            ticket,
            signer,
        })
    }

    /// Stable service selected by the original frozen capability.
    pub const fn store(&self) -> StoreId {
        self.ticket.store_id
    }

    /// Exact frozen capability; callers compare all canonical bytes before I/O.
    pub fn ticket(&self) -> &StoreTicket {
        &self.ticket
    }

    /// Sends one exact repository-reconstructed copy with a fresh session proof.
    /// Only the possession signature changes; a successful reply means custody.
    pub async fn put(
        &self,
        id: [u8; 16],
        copy: CanonicalBytes<Copy, 278762>,
    ) -> Result<PutReply, ClientError> {
        let header = copy.decode()?.header.decode()?;
        if header.grant_id != self.ticket.grant_id || header.epoch != self.ticket.epoch {
            return Err(ClientError::Authentication);
        }
        let mut request = Put {
            copy,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        request.signature = self.signer.sign_command(
            self.session.binding().exporter(),
            &id,
            FrameKind::PUT.code(),
            &request.unsigned_bytes()?,
        )?;
        self.session.put(id, &request).await
    }

    /// Resolves exact retained identities under this grant without exposing ACK timing.
    /// Current and earlier epoch variants use their own original transport object.
    pub async fn status(
        &self,
        id: [u8; 16],
        copies: &[CopyId],
    ) -> Result<StatusReply, ClientError> {
        let mut request = Status {
            grant_id: self.ticket.grant_id,
            ids: BoundedVec::new(copies.to_vec()).map_err(|_| ClientError::RequestIdentity)?,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        request.signature = self.signer.sign_command(
            self.session.binding().exporter(),
            &id,
            FrameKind::STATUS.code(),
            &request.unsigned_bytes()?,
        )?;
        self.session.status(id, &request).await
    }
}

#[cfg(test)]
mod tests;
