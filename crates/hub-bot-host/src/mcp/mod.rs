//! A bot's MCP server (docs/design/bot-mcp.md): an AI agent operates the bot through the Model
//! Context Protocol, never with more power than the bot has in each Space and only in Spaces
//! whose owner or Admin allowed it ([`crate::ai_consent`]).
//!
//! - [`access`]: on/off, the token's hash and the operator's settings, sealed.
//! - [`engine`]: the tools and every check of a call (transport-free).
//! - [`server`]: the `rmcp` server over stdio and authenticated streamable HTTP.
pub mod access;
pub mod engine;
pub mod server;

#[cfg(test)]
mod tests;
