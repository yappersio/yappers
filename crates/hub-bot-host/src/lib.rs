//! The bot host shared by `yappers-server` and the desktop app's local bots: the bot protocol,
//! the script supervisor, events, packages, the key-value store, the log ring, and the control
//! commands an owner runs. It reaches a bot's account only through [`account::BotAccount`], so it
//! has no GUI dependency and no dependency on the app's state layer.
//!
//! Without the `host` feature only [`account`] and [`control`] build: the control commands and
//! [`control::RemoteController`], the owner's side, which the phone app uses.
pub mod account;
#[cfg(feature = "host")]
pub mod add;
#[cfg(feature = "host")]
pub mod ai_consent;
#[cfg(feature = "host")]
pub mod bot;
pub mod control;
#[cfg(feature = "host")]
pub mod cut_off;
#[cfg(feature = "host")]
pub mod events;
#[cfg(feature = "host")]
pub mod files;
#[cfg(feature = "host")]
pub mod host;
#[cfg(feature = "host")]
pub mod kv;
#[cfg(feature = "host")]
pub mod lifecycle;
#[cfg(feature = "host")]
pub mod logs;
#[cfg(feature = "mcp")]
pub mod mcp;
#[cfg(feature = "host")]
pub mod mirrors;
#[cfg(feature = "host")]
pub mod owner;
#[cfg(feature = "host")]
pub mod package;
#[cfg(feature = "host")]
pub mod protocol;
#[cfg(feature = "host")]
pub mod rate;
#[cfg(feature = "host")]
pub mod schedule;
#[cfg(feature = "host")]
pub mod script;
#[cfg(feature = "host")]
pub mod supervisor;
#[cfg(feature = "host")]
pub mod text;
