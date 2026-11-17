//! The waker side of Space push (#170): stores member registrations, takes
//! the Space's active-waker place by presence order, and asks each member's
//! own mailbox for a content-free wake when a typed mention, role mention,
//! reply or ALL-level message earns one. No token, secret or Space record
//! leaves the member's mailbox; this side holds only notification-level
//! policy and a dialable route.

mod mailbox;
mod registrations;
mod runtime;

#[cfg(test)]
pub(crate) use mailbox::SpaceWakeDelivery;
pub(crate) use registrations::RoomRegistrationIndex;

#[cfg(test)]
pub(crate) use runtime::SpaceWaker;
pub(crate) use runtime::SpaceWakerRuntime;
