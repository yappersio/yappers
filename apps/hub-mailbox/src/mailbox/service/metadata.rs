//! Public signed service metadata for operator catalog assembly; no account actor is granted.
//! Existing canonical bodies and domains are reused without a second file/wire format.

use super::Service;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{replies::DescribeReply, service::CatalogEntry},
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::PersistentDomain;
use hub_mailbox_store::{Result, StoreError};

impl Service {
    /// Returns the normal no-signup signed description using the same refresh path as Describe.
    /// Server time stays absent while the dedicated-host clock is unhealthy.
    pub fn public_description(&self) -> Result<DescribeReply> {
        let sample = self.shared.sample()?;
        let time = self.shared.store()?.time_for_reply(sample)?;
        self.shared.description_reply(time, None)
    }

    /// Signs the existing CatalogEntry for this configured endpoint/relay set.
    ///
    /// Operators may publish these exact bytes through an approved release or
    /// user configuration channel. Receiving this self-signature installs no trust;
    /// clients still require their independently configured service pin.
    pub fn catalog_entry(&self) -> Result<CatalogEntry> {
        let config = &self.shared.config;
        let mut entry = CatalogEntry {
            service_key: config.service_key.public_key().into_bytes(),
            store_id: self.store_id(),
            endpoints: BoundedVec::new(vec![config.endpoint_key.public_key().into_bytes()])
                .map_err(|_| StoreError::Malformed)?,
            trusted_relays: config.relays.clone(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        entry.signature = config.service_key.sign_persistent(
            PersistentDomain::Catalog,
            &[],
            &entry.unsigned_bytes()?,
        )?;
        Ok(entry)
    }
}
