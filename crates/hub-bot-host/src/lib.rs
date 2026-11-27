//! The bot host shared by `yappers-server` and the desktop app's local bots: the bot protocol,
//! the script supervisor, events, packages, the key-value store, the log ring, and the control
//! commands an owner runs. It reaches a bot's account only through [`account::BotAccount`], so it
//! has no GUI dependency and no dependency on the app's state layer.
pub mod account;
pub mod bot;
pub mod control;
pub mod events;
pub mod files;
pub mod host;
pub mod kv;
pub mod logs;
pub mod owner;
pub mod package;
pub mod protocol;
pub mod rate;
pub mod script;
pub mod supervisor;
