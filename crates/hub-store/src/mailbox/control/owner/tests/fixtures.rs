//! Owner convergence tests reuse the same real signed fixtures as app integration.
use super::*;
pub(super) use crate::mailbox::test_support::{owner_image as image, owner_service as service};
pub(super) fn install(f: &Fixture, state: MailboxSyncState) {
    let pin = service().public_key();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| Some(pin))
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
}
