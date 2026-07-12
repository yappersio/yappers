//! Default Hub resolver and durable mailbox service.

mod config;
mod service;

pub use config::{HUB_MAILBOX_DATA_DIR_ENV, MailboxConfigError, MailboxServiceConfig};
pub use service::{MailboxService, MailboxServiceError};
