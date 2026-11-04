//! Frozen signed public requests keep their seed, exact per-store bytes and deadline across retries.
use crate::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    ids::AccountId,
    mailbox::{
        copy::Copy,
        ids::StoreId,
        mailbox_body,
        request::{RequestBootstrap, RequestPlain},
        work::Admission,
    },
};
crate::wire::open_u16_registry!(
    /// Local public-request transport state; custody is not friendship or a user read.
    RequestDeliveryState { READY=0, COMMITTED=1, RETRY=2, TERMINAL=3, UNSUPPORTED=4 }
);
crate::wire::open_u16_registry!(
    /// Durable whole-intent outcome, never a renewed logical request on retry.
    RequestIntentPhase { OPEN=0, COMPLETE=1, CANCELLED=2, EXPIRED=3, UNSUPPORTED=4 }
);
impl crate::codec::ValidateField for RequestDeliveryState {}
impl crate::codec::ValidateField for RequestIntentPhase {}
impl crate::mailbox::limits::WireMaximum for RequestDeliveryState {
    const MAX: usize = 3;
}
impl crate::mailbox::limits::WireMaximum for RequestIntentPhase {
    const MAX: usize = 3;
}
crate::codec::extensions! {
    /// Mailbox placement is absent for a direct-only request intent.
    pub struct RequestIntentExtensions {
        /// Root-verified destination bootstrap frozen with the selected copies.
        1 => bootstrap: RequestBootstrap,
        /// Earliest direct-only retry, using the existing request retry cadence.
        2 => direct_retry_at_ms: u64,
    }
}
mailbox_body! {
    /// Exact fixed-class transport copy plus independently replaceable admission evidence.
    ClientRequestDestination,max=4852,ext=64,{
        /// Originally selected store, never silently expanded by a retry.
        store:StoreId,
        /// Immutable frozen header and ciphertext, including original deadline.
        copy:CanonicalBytes<Copy,4329>,
        /// Invitation or scoped work proof may change without resealing.
        admission:CanonicalBytes<Admission,421>,
        /// Bounded transport custody state.
        state:RequestDeliveryState,
        /// Corrected earliest retry time.
        retry_at_ms:u64,
        /// Number of scheduled attempts, saturating rather than resetting identity.
        attempts:u32,
    };validate=validate_destination
}
mailbox_body! {
    /// One signed logical first-contact attempt persisted before its first RequestPut.
    ClientRequestIntent,max=43150,ext=520,ext_type=RequestIntentExtensions,{
        /// Local sender account.
        account:AccountId,
        /// Intended recipient account.
        peer:AccountId,
        /// Exact stable signed request identity.
        request_id:[u8;16],
        /// Original signed request and offline reply ticket.
        request:CanonicalBytes<RequestPlain,3638>,
        /// Original fresh random intent seed, never logged.
        seed:[u8;32],
        /// One/two named stores with at most four retained authorized epoch variants each.
        destinations:BoundedVec<CanonicalBytes<ClientRequestDestination,4852>,8>,
        /// Original signed transport deadline, never extended by retries.
        not_after:u64,
        /// Own current authority commitment checked during initial persistence.
        authority_fingerprint:[u8;32],
        /// Durable whole-intent phase.
        phase:RequestIntentPhase,
    };validate=validate_intent
}
fn validate_destination(
    value: &ClientRequestDestination,
) -> Result<(), crate::codec::CanonicalShapeError> {
    if !value.state.is_known() {
        return Err(crate::codec::CanonicalShapeError::unknown(
            value.state.code(),
        ));
    }
    Ok(())
}

fn validate_intent(value: &ClientRequestIntent) -> Result<(), crate::codec::CanonicalShapeError> {
    if !value.phase.is_known() {
        return Err(crate::codec::CanonicalShapeError::unknown(
            value.phase.code(),
        ));
    }
    if value.destinations.is_empty() != value.ext.bootstrap.is_none() {
        return Err(crate::codec::CanonicalShapeError::new(
            "request destinations disagree with its mailbox bootstrap",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
