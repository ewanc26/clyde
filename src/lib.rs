//! clyde: keeps a role on a Colibri Social space in step with the members
//! of a Bluesky list, and generates the bot's own avatar.

pub mod announce;
pub mod announced;
pub mod atp;
pub mod automod;
pub mod avatar;
pub mod birthdays;
pub mod bluesky;
pub mod cases;
pub mod colibri;
pub mod commands;
pub mod config;
pub mod doctor;
pub mod duration;
pub mod events;
pub mod feeds;
pub mod grant;
pub mod jetstream;
pub mod levels;
pub mod lockdown;
pub mod logging;
pub mod message_cache;
pub mod noise;
pub mod notes;
pub mod oauth;
pub mod png;
pub mod polls;
pub mod profile;
pub mod purge;
pub mod reaction_roles;
pub mod reminders;
pub mod repeaters;
pub mod reports;
pub mod richtext;
pub mod schedule;
pub mod settings;
pub mod starboard;
pub mod sticky;
pub mod suggestions;
pub mod template;
pub mod time;
pub mod tls;
pub mod utility;
pub mod warns;
pub mod welcome;

pub const PLC_URL: &str = "https://plc.directory";
