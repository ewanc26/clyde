//! Member reports: `!report [MESSAGE_URI] REASON...` posts a report to the
//! space's reports channel.

use crate::colibri::{self, Session, Write};
use crate::settings::SpaceSettings;
use anyhow::{bail, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Optional Colibri message at-uri the report is about.
    pub message_uri: Option<String>,
    pub reason: String,
}

impl Report {
    pub fn validate(&self) -> Result<()> {
        if self.message_uri.is_none() && self.reason.trim().is_empty() {
            bail!("a report needs a message link or a reason");
        }
        if self.reason.chars().count() > 1000 {
            bail!("the report reason must be at most 1000 characters");
        }
        Ok(())
    }
}

/// Parses a `!report` message. Returns `None` when the text is not a report command.
pub fn parse_command(text: &str) -> Option<Report> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("!report")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim();
    if let Some((first, after)) = rest.split_once(char::is_whitespace) {
        if colibri::parse_message_uri(first).is_some() {
            return Some(Report {
                message_uri: Some(first.to_string()),
                reason: after.trim().to_string(),
            });
        }
    } else if !rest.is_empty() && colibri::parse_message_uri(rest).is_some() {
        return Some(Report {
            message_uri: Some(rest.to_string()),
            reason: String::new(),
        });
    }
    Some(Report {
        message_uri: None,
        reason: rest.to_string(),
    })
}

/// The line posted to the reports channel for a report.
pub fn report_line(author: &str, report: &Report) -> String {
    match &report.message_uri {
        Some(uri) if report.reason.is_empty() => format!("🚩 Report from {author} on {uri}"),
        Some(uri) => format!("🚩 Report from {author} on {uri}: {}", report.reason),
        None => format!("🚩 Report from {author}: {}", report.reason),
    }
}

/// Posts a report to the space's reports channel. `None` when no channel is set.
pub async fn send(
    http: &reqwest::Client,
    s: &Session,
    settings: &SpaceSettings,
    author: &str,
    report: &Report,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.reports_channel else {
        return Ok(None);
    };
    report.validate()?;
    let line = report_line(author, report);
    Ok(Some(colibri::post_message(http, s, channel, &line).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_command_reads_a_reason_or_a_message_uri() {
        assert_eq!(
            parse_command("!report spam everywhere"),
            Some(Report {
                message_uri: None,
                reason: "spam everywhere".into()
            })
        );
        let uri = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a/did:plc:a/social.colibri.beta.message/3n4m";
        assert_eq!(
            parse_command(&format!("!report {uri} rude")),
            Some(Report {
                message_uri: Some(uri.into()),
                reason: "rude".into()
            })
        );
        assert_eq!(
            parse_command(&format!("  !report  {uri}  ")),
            Some(Report {
                message_uri: Some(uri.into()),
                reason: String::new()
            })
        );
        assert_eq!(parse_command("!reporter spam"), None);
        assert_eq!(
            parse_command("!report"),
            Some(Report {
                message_uri: None,
                reason: String::new()
            })
        );
        assert_eq!(parse_command("please report this"), None);
    }

    #[test]
    fn report_line_formats_reasons_and_message_links() {
        let plain = Report {
            message_uri: None,
            reason: "spam".into(),
        };
        assert_eq!(
            report_line("did:plc:a", &plain),
            "🚩 Report from did:plc:a: spam"
        );
        let link = Report {
            message_uri: Some("at:space/x".into()),
            reason: "rude".into(),
        };
        assert_eq!(
            report_line("did:plc:a", &link),
            "🚩 Report from did:plc:a on at:space/x: rude"
        );
        let link_only = Report {
            message_uri: Some("at:space/x".into()),
            reason: String::new(),
        };
        assert_eq!(
            report_line("did:plc:a", &link_only),
            "🚩 Report from did:plc:a on at:space/x"
        );
    }

    #[test]
    fn validation_requires_a_reason_or_message_and_limits_length() {
        assert!(Report {
            message_uri: None,
            reason: " ".into()
        }
        .validate()
        .is_err());
        assert!(Report {
            message_uri: None,
            reason: "x".repeat(1001)
        }
        .validate()
        .is_err());
        assert!(Report {
            message_uri: Some("at:space/x".into()),
            reason: String::new()
        }
        .validate()
        .is_ok());
    }

    #[tokio::test]
    async fn send_honours_dry_run_and_missing_channel() {
        let http = reqwest::Client::new();
        let s = Session {
            client: None,
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
            modules: None,
        };
        let report = Report {
            message_uri: None,
            reason: "spam".into(),
        };
        let with_channel = SpaceSettings::from_record(&json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc",
            "reportsChannel": "at:space/did:plc:space/social.colibri.beta.channel.text/3n4rep"
        }))
        .unwrap();
        assert_eq!(
            send(&http, &s, &with_channel, "did:plc:a", &report)
                .await
                .unwrap(),
            Some(Write::DryRun)
        );
        let without = SpaceSettings::from_record(&json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc"
        }))
        .unwrap();
        assert_eq!(
            send(&http, &s, &without, "did:plc:a", &report)
                .await
                .unwrap(),
            None
        );
    }
}
