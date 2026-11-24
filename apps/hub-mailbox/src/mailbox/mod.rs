//! Mailbox service adapters with bounded scheduling and durable store replies.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod config;
mod error;
mod policy;
mod preparation;
mod protocol;
mod push;
mod scheduler;
mod service;
mod signals;
mod stats;
mod work;

pub use config::{ClockSource, ServiceConfig, native_capacity_probe, system_clock};
pub use error::{ServiceConfigError, ServiceStartError};
pub(crate) use push::PushDispatchTurn;
pub use push::{PushAdapterError, PushGateway};
pub use service::{Service, ServiceStatistics, Session};
pub use stats::MailboxStats;

#[cfg(test)]
mod tests;
