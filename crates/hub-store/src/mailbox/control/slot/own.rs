//! Narrow grant-zero proofs recheck current slot authority before releasing a command.
use super::*;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{
        copy::{Copy, Wake},
        ids::{CopyId, GrantId},
        requests::{Put, Status},
    },
};

impl PreparedSlot {
    /// Signs an exact own-history Put for this slot's current encryption epoch.
    /// Contact grants and wake-bearing copies cannot use the slot signer.
    pub fn own_put(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
        exporter: &[u8; 32],
        id: [u8; 16],
        copy: CanonicalBytes<Copy, 278762>,
    ) -> MailboxResult<Put> {
        self.recheck(store, device)?;
        let header = copy.decode()?.header.decode()?;
        if id == [0; 16]
            || !header.grant_id.is_zero()
            || header.wake != Wake::NONE
            || header.epoch != self.roster.decode()?.epoch
        {
            return Err(MailboxError::InvalidInput("own Put scope"));
        }
        let mut request = Put {
            copy,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        request.signature = self.signer.sign_command(
            exporter,
            &id,
            FrameKind::PUT.code(),
            &request.unsigned_bytes()?,
        )?;
        Ok(request)
    }

    /// Signs Status for exact sorted grant-zero identities, including retained old epochs.
    /// A Status result cannot authorize a new copy or renew its deadline.
    pub fn own_status(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
        exporter: &[u8; 32],
        id: [u8; 16],
        copies: &[CopyId],
    ) -> MailboxResult<Status> {
        self.recheck(store, device)?;
        if id == [0; 16]
            || copies.is_empty()
            || copies.windows(2).any(|pair| pair.first() >= pair.get(1))
        {
            return Err(MailboxError::InvalidInput("own Status identities"));
        }
        let mut request = Status {
            grant_id: GrantId::from_bytes([0; 16]),
            ids: BoundedVec::new(copies.to_vec())
                .map_err(|_| MailboxError::InvalidInput("own Status bound"))?,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        request.signature = self.signer.sign_command(
            exporter,
            &id,
            FrameKind::STATUS.code(),
            &request.unsigned_bytes()?,
        )?;
        Ok(request)
    }
}
