//! A bot's MCP server (docs/design/bot-mcp.md): an AI agent operates the bot through the Model
//! Context Protocol, never with more power than the bot has in each Space and only in Spaces
//! whose owner or Admin allowed it ([`crate::ai_consent`]).
//!
//! - [`access`]: on/off, the token's hash and the operator's settings, sealed.
//! - [`engine`]: the tools and every check of a call (transport-free).
//! - [`server`]: the `rmcp` server over stdio and authenticated streamable HTTP, and the
//!   listener that is bound only while a bot has MCP on.
//! - [`owner_dms`]: what a desktop local bot's engine reaches beyond the bot's own account:
//!   the DMs of the person running the app, only as far as they allowed.
pub mod access;
pub mod engine;
pub mod owner_dms;
pub mod paths;
pub mod scope;
pub mod server;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_local;
