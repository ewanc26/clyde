//! `clyde doctor`: checks a setup without changing anything.
//!
//! The checks that read stored data are pure functions over what the binary has already
//! fetched, so each can be tested without a network. The binary does the reads and the
//! two socket probes.

use crate::colibri::{Member, Role};
use crate::settings::SpaceSettings;
use crate::utility::{has_role_manage, highest_position, resolve_role};
use anyhow::{anyhow, Result};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub detail: String,
}

impl Check {
    pub fn pass(name: &str, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: Status::Pass,
            detail: detail.into(),
        }
    }
    pub fn warn(name: &str, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: Status::Warn,
            detail: detail.into(),
        }
    }
    pub fn fail(name: &str, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: Status::Fail,
            detail: detail.into(),
        }
    }
}

/// Whether any check failed. Warnings do not count.
pub fn any_failed(checks: &[Check]) -> bool {
    checks.iter().any(|c| c.status == Status::Fail)
}

/// One line per check, then a summary line.
pub fn format_report(checks: &[Check]) -> String {
    let mut lines: Vec<String> = checks
        .iter()
        .map(|c| {
            let mark = match c.status {
                Status::Pass => "ok  ",
                Status::Warn => "warn",
                Status::Fail => "FAIL",
            };
            format!("[{mark}] {}: {}", c.name, c.detail)
        })
        .collect();
    let failed = checks.iter().filter(|c| c.status == Status::Fail).count();
    let warned = checks.iter().filter(|c| c.status == Status::Warn).count();
    lines.push(match (failed, warned) {
        (0, 0) => "All checks passed.".to_string(),
        (0, w) => format!("All checks passed, with {w} warning(s)."),
        (f, _) => format!("{f} check(s) failed."),
    });
    lines.join("\n")
}

/// Whether the bot is a member of the space. Returns the check and the bot's role keys.
pub fn check_membership(members: &[Member], bot_did: &str) -> (Check, Option<Vec<String>>) {
    match members.iter().find(|m| m.did == bot_did) {
        Some(member) => (Check::pass("membership", format!("the bot is one of {} members", members.len())), Some(member.roles.clone())),
        None => (
            Check::fail("membership", "the bot is not a member of the space: join it with the invite (COLIBRI_BOT_INVITE)"),
            None,
        ),
    }
}

/// Whether the bot's roles let it manage other members' roles.
pub fn check_role_manage(bot_roles: &[String], roles: &[Role]) -> Check {
    if has_role_manage(bot_roles, roles) {
        Check::pass("role.manage", "the bot's roles include role.manage")
    } else {
        Check::fail(
            "role.manage",
            "none of the bot's roles grants role.manage, so it cannot grant roles or sync the list",
        )
    }
}

/// Whether settings are stored and valid.
pub fn check_settings(stored: Option<&SpaceSettings>) -> Check {
    match stored {
        None => Check::warn(
            "settings",
            "no settings are stored for this space: run `clyde settings set ROLE LIST_AT_URI`",
        ),
        Some(settings) => match settings.validate() {
            Ok(()) => Check::pass("settings", "the stored settings are valid"),
            Err(e) => Check::fail(
                "settings",
                format!("the stored settings do not validate: {e}"),
            ),
        },
    }
}

/// Every role name the settings refer to, with where it was set.
fn configured_roles(settings: &SpaceSettings) -> Vec<(String, String)> {
    let mut names = vec![("roleName".to_string(), settings.role_name.clone())];
    names.extend(
        settings
            .join_roles
            .iter()
            .map(|r| ("joinRoles".to_string(), r.clone())),
    );
    names.extend(
        settings
            .timed_roles
            .iter()
            .map(|t| ("timedRoles".to_string(), t.role.clone())),
    );
    names.extend(
        settings
            .reaction_roles
            .iter()
            .map(|r| ("reactionRoles".to_string(), r.role.clone())),
    );
    names
}

/// Whether each role the settings name exists, and sits below the bot's highest role.
pub fn check_roles(settings: &SpaceSettings, roles: &[Role], bot_roles: &[String]) -> Vec<Check> {
    let mine = highest_position(bot_roles, roles);
    configured_roles(settings)
        .into_iter()
        .filter(|(_, name)| !name.trim().is_empty())
        .map(|(source, name)| {
            let label = format!("role {name:?}");
            match resolve_role(roles, &name) {
                Err(e) => Check::fail(&label, format!("{source}: {e}")),
                Ok(role) => match mine {
                    Some(top) if role.position >= top => {
                        Check::fail(&label, format!("{source}: the role sits at or above the bot's highest role, so the bot cannot grant it"))
                    }
                    _ => Check::pass(&label, format!("{source}: found, and below the bot's highest role")),
                },
            }
        })
        .collect()
}

/// Every channel space-ref the settings refer to, with where it was set.
pub fn configured_channels(settings: &SpaceSettings) -> Vec<(String, String)> {
    let named = [
        ("announceChannel", &settings.announce_channel),
        ("welcomeChannel", &settings.welcome_channel),
        ("farewellChannel", &settings.farewell_channel),
        ("birthdayChannel", &settings.birthday_channel),
        ("logChannel", &settings.log_channel),
        ("logMessageChannel", &settings.log_message_channel),
        ("logMemberChannel", &settings.log_member_channel),
        ("logJoinChannel", &settings.log_join_channel),
        ("logServerChannel", &settings.log_server_channel),
        ("suggestionsChannel", &settings.suggestions_channel),
        ("suggestionsLogChannel", &settings.suggestions_log_channel),
        ("reportsChannel", &settings.reports_channel),
        ("starboardChannel", &settings.starboard_channel),
    ];
    let mut out: Vec<(String, String)> = named
        .into_iter()
        .filter_map(|(name, value)| value.as_ref().map(|v| (name.to_string(), v.clone())))
        .collect();
    out.extend(
        settings
            .repeaters
            .iter()
            .map(|r| ("repeaters".to_string(), r.channel.clone())),
    );
    out.extend(
        settings
            .feeds
            .iter()
            .map(|f| ("feeds".to_string(), f.channel.clone())),
    );
    out.extend(
        settings
            .reaction_roles
            .iter()
            .map(|r| ("reactionRoles".to_string(), r.channel.clone())),
    );
    out
}

/// Whether every configured channel is one of the space's text channels.
pub fn check_channels(settings: &SpaceSettings, text_channels: &[String]) -> Vec<Check> {
    let configured = configured_channels(settings);
    if configured.is_empty() {
        return vec![Check::pass("channels", "no channels are configured")];
    }
    configured
        .into_iter()
        .map(|(source, channel)| {
            let label = format!("channel {source}");
            if text_channels.contains(&channel) {
                Check::pass(&label, "found")
            } else {
                Check::fail(
                    &label,
                    format!("{channel} is not a text channel of this space"),
                )
            }
        })
        .collect()
}

/// OAuth mode, modules and file modes. Password mode reports itself.
pub fn check_auth(cfg: &crate::config::Config) -> Vec<Check> {
    match &cfg.auth {
        crate::oauth::Auth::Password(_) => {
            vec![Check::pass("auth", "password mode")]
        }
        crate::oauth::Auth::OAuth(settings) => {
            let mut checks = vec![Check::pass(
                "auth",
                format!(
                    "oauth mode, modules {}",
                    settings.modules.names().join(", ")
                ),
            )];
            for (name, path) in [
                ("oauth key file", &settings.key_file),
                ("oauth session file", &settings.session_file),
            ] {
                checks.push(match std::fs::metadata(path) {
                    Ok(meta) => {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let mode = meta.permissions().mode() & 0o777;
                            if mode == 0o600 {
                                Check::pass(name, format!("{} mode 0600", path.display()))
                            } else {
                                Check::fail(
                                    name,
                                    format!("{} mode {mode:o}, want 600", path.display()),
                                )
                            }
                        }
                        #[cfg(not(unix))]
                        Check::pass(name, format!("{} exists", path.display()))
                    }
                    Err(_) => Check::fail(
                        name,
                        format!("{} is missing; run `clyde authorize`", path.display()),
                    ),
                });
            }
            checks
        }
    }
}

/// Opens a websocket and drops it, to show the host is reachable. Gives up after ten seconds.
pub async fn probe_socket(
    name: &str,
    url: &str,
    bearer: Option<&str>,
    ca_file: Option<&str>,
) -> Check {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let attempt = async {
        let mut request = url.into_client_request()?;
        if let Some(token) = bearer {
            request
                .headers_mut()
                .insert("authorization", format!("Bearer {token}").parse()?);
        }
        let connector = tokio_tungstenite::Connector::Rustls(crate::tls::client_config(ca_file)?);
        let (socket, _) =
            tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(connector))
                .await
                .map_err(|e| anyhow!("{e}"))?;
        drop(socket);
        Ok::<(), anyhow::Error>(())
    };
    let result: Result<()> = match tokio::time::timeout(Duration::from_secs(10), attempt).await {
        Ok(result) => result,
        Err(_) => Err(anyhow!("timed out after 10 seconds")),
    };
    match result {
        Ok(()) => Check::pass(name, "connected"),
        Err(e) => Check::fail(name, format!("could not connect: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Repeater, SpaceSettings};
    use serde_json::json;

    fn role(rkey: &str, name: &str, position: i64, permissions: &[&str]) -> Role {
        Role {
            rkey: rkey.into(),
            name: name.into(),
            default: false,
            permissions: permissions.iter().map(|p| p.to_string()).collect(),
            position,
            protected: false,
        }
    }

    fn settings() -> SpaceSettings {
        serde_json::from_value(json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc",
        }))
        .expect("minimal settings deserialize")
    }

    #[test]
    fn membership_passes_with_roles_and_fails_without() {
        let members = vec![Member {
            did: "did:plc:bot".into(),
            roles: vec!["r1".into()],
        }];
        let (check, roles) = check_membership(&members, "did:plc:bot");
        assert_eq!(check.status, Status::Pass);
        assert_eq!(roles, Some(vec!["r1".to_string()]));
        let (check, roles) = check_membership(&members, "did:plc:other");
        assert_eq!(check.status, Status::Fail);
        assert_eq!(roles, None);
    }

    #[test]
    fn role_manage_needs_the_permission() {
        let roles = vec![
            role("a", "Bot", 5, &["role.manage"]),
            role("b", "Plain", 1, &[]),
        ];
        assert_eq!(
            check_role_manage(&["a".into()], &roles).status,
            Status::Pass
        );
        assert_eq!(
            check_role_manage(&["b".into()], &roles).status,
            Status::Fail
        );
    }

    #[test]
    fn missing_settings_warn_and_invalid_settings_fail() {
        assert_eq!(check_settings(None).status, Status::Warn);
        assert_eq!(check_settings(Some(&settings())).status, Status::Pass);
        let mut bad = settings();
        bad.role_name = String::new();
        assert_eq!(check_settings(Some(&bad)).status, Status::Fail);
    }

    #[test]
    fn roles_must_exist_and_sit_below_the_bot() {
        let roles = vec![
            role("bot", "Bot", 5, &["role.manage"]),
            role("m", "Member", 2, &[]),
            role("boss", "Boss", 9, &[]),
        ];
        let mut s = settings();
        s.role_name = "Member".into();
        s.join_roles = vec!["Boss".into(), "Ghost".into()];
        let checks = check_roles(&s, &roles, &["bot".into()]);
        let by = |needle: &str| {
            checks
                .iter()
                .find(|c| c.name.contains(needle))
                .unwrap()
                .status
        };
        assert_eq!(by("Member"), Status::Pass);
        assert_eq!(by("Boss"), Status::Fail);
        assert_eq!(by("Ghost"), Status::Fail);
    }

    #[test]
    fn channels_must_be_text_channels_of_the_space() {
        let mut s = settings();
        s.log_channel = Some("at:space/a".into());
        s.welcome_channel = Some("at:space/gone".into());
        s.repeaters = vec![Repeater {
            name: "tip".into(),
            channel: "at:space/a".into(),
            text: "hi".into(),
            interval_seconds: 60,
            rich: false,
            enabled: true,
        }];
        let checks = check_channels(&s, &["at:space/a".to_string()]);
        assert_eq!(
            checks.iter().filter(|c| c.status == Status::Pass).count(),
            2
        );
        let failed: Vec<_> = checks.iter().filter(|c| c.status == Status::Fail).collect();
        assert_eq!(failed.len(), 1);
        assert!(failed[0].name.contains("welcomeChannel"));
        assert_eq!(check_channels(&settings(), &[])[0].status, Status::Pass);
    }

    #[test]
    fn report_lists_each_check_and_summarises() {
        let checks = vec![
            Check::pass("a", "fine"),
            Check::warn("b", "hm"),
            Check::fail("c", "broken"),
        ];
        let report = format_report(&checks);
        assert!(
            report.contains("[ok  ] a: fine")
                && report.contains("[warn] b: hm")
                && report.contains("[FAIL] c: broken")
        );
        assert!(report.ends_with("1 check(s) failed."));
        assert!(any_failed(&checks));
        assert!(!any_failed(&checks[..2]));
        assert!(format_report(&checks[..1]).ends_with("All checks passed."));
    }
}
