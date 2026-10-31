//! Shared account credentials use one control fixture in each test crate.
#[path = "../../src/friend_test_support/account.rs"]
mod account;
#[path = "../../src/friend_test_support/setup.rs"]
pub(super) mod setup;
pub(crate) use account::Account;
