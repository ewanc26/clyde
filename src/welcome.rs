//! Welcome messages: when a member joins a space that has a welcome channel,
//! post a short greeting there.

use crate::colibri::{self, Session, Write};
use crate::settings::SpaceSettings;
use anyhow::Result;

/// The greeting posted for a new member.
pub fn welcome_text() -> &'static str {
    "👋 Welcome to the space! Say hello to everyone here."
}

/// Posts the greeting if the space has a welcome channel. `None` means there is no channel.
pub async fn welcome(http: &reqwest::Client, session: &Session, settings: &SpaceSettings, _did: &str) -> Result<Option<Write>> {
    let Some(channel) = &settings.welcome_channel else { return Ok(None) };
    Ok(Some(colibri::post_message(http, session, channel, welcome_text()).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_greeting_is_not_empty() {
        assert!(!welcome_text().trim().is_empty());
    }
}
