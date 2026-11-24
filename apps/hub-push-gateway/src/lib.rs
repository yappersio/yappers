//! Test-only access to the existing gateway handler and provider seam.
#![cfg(feature = "swarm-hooks")]
#![allow(dead_code)]
mod apns;
mod config;
mod fcm;
mod jwt;
mod limits;
mod providers;
mod server;
mod stats;
pub use config::{LimitsSection, MailboxRate};
pub use providers::{PushFuture, Pusher};
pub use server::{Gateway, router};
pub use stats::PushStats;
