//! Debug-level diagnostic log targets for two swarm coverage probes. Every
//! line names ids by their first four bytes ([`crate::latency_trace::Short`])
//! and carries no content; with the targets off, an event costs one level
//! check.
//!
//! - [`APPS`] (`hub_app::scoped_room::apps`): a channel or app room Yapp's
//!   update queue -- what is queued or skipped when an update is stored, what
//!   is queued again when one gains effect, and each queued update's verdict
//!   in a sync pass (rank 69, yappers-server-samples).
//! - [`JOIN`] (`hub_app::scoped_room::join_diag`): invite redemption (which
//!   issuer is dialed and who answers), a member finishing the join of an
//!   invite it holds, authority answers, and topic pull requests, windows and
//!   ends (rank 59, app-mirror).

/// The Yapp update queue target.
pub(super) const APPS: &str = "hub_app::scoped_room::apps";

/// The join, authority relay and topic pull target.
pub(super) const JOIN: &str = "hub_app::scoped_room::join_diag";
