//! One-shot local read failure for the publisher classifier's real repository boundary.
use hub_core::ids::AccountId;
use std::sync::Mutex;
type Failure = (AccountId, [u8; 16], u32, usize);
static FAILURE: Mutex<Option<Failure>> = Mutex::new(None);
/// Fails the selected staged-page read after the requested number of matching successful reads.
pub fn inject_staged_page_failure(
    account: AccountId,
    job: [u8; 16],
    index: u32,
    successful_reads: usize,
) {
    *FAILURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((account, job, index, successful_reads));
}
pub(crate) fn staged_page_failure(account: AccountId, job: [u8; 16], index: u32) -> bool {
    let mut failure = FAILURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((owner, selected, page, remaining)) = failure.as_mut() else {
        return false;
    };
    if (*owner, *selected, *page) != (account, job, index) {
        return false;
    }
    if *remaining > 0 {
        *remaining -= 1;
        return false;
    }
    *failure = None;
    true
}

static PUBLICATION_FAILURE: Mutex<Option<AccountId>> = Mutex::new(None);
/// Refuses one account's authority commit after complete encrypted staging, before any put can escape.
pub fn inject_publication_failure(account: AccountId) {
    *PUBLICATION_FAILURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(account);
}
pub(crate) fn publication_failure(account: AccountId) -> bool {
    let mut failure = PUBLICATION_FAILURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *failure != Some(account) {
        return false;
    }
    failure.take();
    true
}
