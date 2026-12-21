//! clyde: keeps a role on a Colibri Social space in step with the members
//! of a Bluesky list, and generates the bot's own avatar.

pub mod announce;
pub mod announced;
pub mod automod;
pub mod commands;
pub mod avatar;
pub mod warns;
pub mod doctor;
pub mod cases;
pub mod bluesky;
pub mod colibri;
pub mod config;
pub mod duration;
pub mod events;
pub mod feeds;
pub mod grant;
pub mod jetstream;
pub mod levels;
pub mod lockdown;
pub mod noise;
pub mod notes;
pub mod png;
pub mod profile;
pub mod purge;
pub mod logging;
pub mod message_cache;
pub mod reaction_roles;
pub mod repeaters;
pub mod reports;
pub mod richtext;
pub mod schedule;
pub mod settings;
pub mod starboard;
pub mod sticky;
pub mod suggestions;
pub mod polls;
pub mod reminders;
pub mod template;
pub mod welcome;
pub mod time;
pub mod tls;
pub mod utility;

pub const PLC_URL: &str = "https://plc.directory";
