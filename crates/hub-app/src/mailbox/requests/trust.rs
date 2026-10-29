//! Local service trust is independent of connection availability and carried endpoint hints.

use super::{ControlError, RecordSource};
use hub_core::{
    mailbox::{authority::AuthorityLocator, ids::StoreId},
    wire::Ed25519PublicKey,
};

pub(super) fn pinned_sources<S: RecordSource>(
    locator: &AuthorityLocator,
    sources: &[S],
    registry: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<Vec<(StoreId, Ed25519PublicKey)>, ControlError> {
    let mut pins = Vec::new();
    for route in locator.routes.as_slice() {
        let introduction = route.decode()?.store.decode()?;
        let pin = registry(introduction.store_id).ok_or(ControlError::TrustBinding)?;
        if pin.as_bytes() != &introduction.service_key {
            return Err(ControlError::TrustBinding);
        }
        hub_crypto::mailbox::verify_persistent(
            pin,
            hub_crypto::mailbox::PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes()?,
            introduction.signature,
        )
        .map_err(hub_store::mailbox::MailboxError::from)?;
        pins.push((introduction.store_id, pin));
    }
    for source in sources {
        if !pins
            .iter()
            .any(|(id, pin)| *id == source.store() && *pin == source.service_key())
        {
            return Err(ControlError::TrustBinding);
        }
    }
    Ok(pins)
}
