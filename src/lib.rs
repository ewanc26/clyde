//! clyde: keeps a role on a Colibri Social space in step with the members
//! of a Bluesky list, and generates the bot's own avatar.

pub mod avatar;
pub mod bluesky;
pub mod colibri;
pub mod config;
pub mod events;
pub mod grant;
pub mod jetstream;
pub mod noise;
pub mod png;
pub mod profile;
pub mod settings;

pub const PLC_URL: &str = "https://plc.directory";
