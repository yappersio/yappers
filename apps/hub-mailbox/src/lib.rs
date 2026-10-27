//! Bounded mailbox service and hosting adapters; custody lives in hub-mailbox-store.

/// Dedicated service identities and exclusive local process ownership.
pub mod hosting;
/// Current service, dedicated worker admission, clock and R5 gateway adapters.
pub mod mailbox;
mod push;

pub use mailbox::{
    ClockSource, PushGateway, Service, ServiceConfig, ServiceConfigError, ServiceStartError,
    Session, native_capacity_probe, system_clock,
};
