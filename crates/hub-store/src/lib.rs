//! Durable source-chain, document, inbox, and outbox storage boundary.
//!
//! Phase 00 deliberately provides no in-memory substitute for durability.
//! Phase 03 introduces the versioned redb schema and transaction semantics.

pub const CRATE_ROLE: &str = "durable logs, documents, inbox, and outbox boundary";
