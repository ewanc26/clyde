//! Birthdays: members set their own month and day with `!birthday set MM-DD`, and the bot
//! posts a message on the day in the space's birthday channel.
//!
//! Birthdays are kept in a local state file, never in a public record, and never include a
//! year. Dates are checked against the UTC calendar. A 29 February birthday is celebrated on
//! 28 February in years that have no 29 February.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::template;

pub const BIRTHDAY_USAGE: &str =
    "Usage: !birthday set MM-DD (for example !birthday set 03-14), or !birthday clear.";
pub const INVALID_DATE: &str = "That is not a real date. Use MM-DD, for example 03-14.";
pub const DEFAULT_MESSAGE: &str = "🎂 Happy birthday, {mention}!";
pub const CLEARED: &str = "Your birthday has been cleared.";
pub const SAVED: &str = "Your birthday has been saved. Only the month and day are kept.";

#[derive(Debug, Clone, PartialEq)]
pub enum BirthdayCommand {
    Usage,
    Set(String),
    Clear,
    Invalid,
}

/// Parses `!birthday ...`. Returns `None` when the message is not a birthday command.
pub fn parse(text: &str) -> Option<BirthdayCommand> {
    let rest = text.trim().strip_prefix("!birthday")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut words = rest.split_whitespace();
    Some(match words.next() {
        None => BirthdayCommand::Usage,
        Some("clear") if words.next().is_none() => BirthdayCommand::Clear,
        Some("set") => match words.next() {
            Some(date) if words.next().is_none() => match parse_month_day(date) {
                Some(md) => BirthdayCommand::Set(md),
                None => BirthdayCommand::Invalid,
            },
            _ => BirthdayCommand::Usage,
        },
        Some(_) => BirthdayCommand::Usage,
    })
}

/// Accepts `MM-DD` only and returns it in the same form. 29 February is allowed.
pub fn parse_month_day(text: &str) -> Option<String> {
    let (m, d) = text.split_once('-')?;
    if m.len() != 2
        || d.len() != 2
        || !m.chars().all(|c| c.is_ascii_digit())
        || !d.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let month: u32 = m.parse().ok()?;
    let day: u32 = d.parse().ok()?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(month, true) {
        return None;
    }
    Some(format!("{month:02}-{day:02}"))
}

fn days_in_month(month: u32, leap: bool) -> u32 {
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Today's date in UTC: the full date, the month and day, and whether this year is a leap year.
#[derive(Debug, Clone, PartialEq)]
pub struct Today {
    pub ymd: String,
    pub md: String,
    pub leap: bool,
}

pub fn today_from_secs(secs: u64) -> Today {
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    Today {
        ymd: format!("{year:04}-{month:02}-{day:02}"),
        md: format!("{month:02}-{day:02}"),
        leap: is_leap_year(year),
    }
}

/// Converts days since 1970-01-01 to a (year, month, day) date.
/// This is Howard Hinnant's `civil_from_days` algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Whether a stored `MM-DD` birthday falls on today. 29 February falls on 28 February in
/// years without a 29 February.
pub fn matches_today(date: &str, today: &Today) -> bool {
    if date == "02-29" {
        today.md == "02-29" || (today.md == "02-28" && !today.leap)
    } else {
        date == today.md
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub space: String,
    pub did: String,
    /// `MM-DD`.
    pub date: String,
    /// The UTC date (`YYYY-MM-DD`) of the last birthday message, so a restart never posts twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_posted: Option<String>,
}

/// Birthdays for every space this bot runs in, keyed by space DID and member DID.
pub struct Birthdays {
    path: PathBuf,
    entries: Vec<Entry>,
}

impl Birthdays {
    /// Loads the file. A missing file is an empty store.
    pub fn load(path: &Path) -> Result<Self> {
        let entries = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
                .with_context(|| format!("could not parse birthdays file {}", path.display()))?,
            Ok(_) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            entries,
        })
    }

    pub fn get(&self, space: &str, did: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.space == space && e.did == did)
            .map(|e| e.date.as_str())
    }

    /// Sets or replaces a member's birthday. The last posted date is kept.
    pub fn set(&mut self, space: &str, did: &str, date: &str) -> Result<()> {
        match self
            .entries
            .iter_mut()
            .find(|e| e.space == space && e.did == did)
        {
            Some(entry) => entry.date = date.to_string(),
            None => self.entries.push(Entry {
                space: space.to_string(),
                did: did.to_string(),
                date: date.to_string(),
                last_posted: None,
            }),
        }
        self.save()
    }

    /// Removes a member's birthday. Returns whether one was set.
    pub fn clear(&mut self, space: &str, did: &str) -> Result<bool> {
        let before = self.entries.len();
        self.entries.retain(|e| !(e.space == space && e.did == did));
        let removed = self.entries.len() != before;
        self.save()?;
        Ok(removed)
    }

    /// Members in `space` whose birthday is today and who have not been wished yet today.
    pub fn due(&self, space: &str, today: &Today) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| {
                e.space == space
                    && matches_today(&e.date, today)
                    && e.last_posted.as_deref() != Some(today.ymd.as_str())
            })
            .map(|e| e.did.clone())
            .collect()
    }

    /// Records that a member was wished today. Save this before posting, so a restart
    /// between the two never posts the same birthday twice.
    pub fn mark_posted(&mut self, space: &str, did: &str, ymd: &str) -> Result<()> {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.space == space && e.did == did)
        {
            entry.last_posted = Some(ymd.to_string());
        }
        self.save()
    }

    fn save(&self) -> Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        let text = serde_json::to_string_pretty(&self.entries)?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("could not write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("could not replace {}", self.path.display()))?;
        Ok(())
    }
}

/// The birthday message body and its mention facet. The mention facet is added only when the
/// template contains `{mention}`. `name` is the member's handle, or the stand-in
/// used when it could not be found.
pub fn message(
    template_text: Option<&str>,
    space: &str,
    did: &str,
    name: &str,
) -> (String, Vec<Value>) {
    let template_text = template_text.unwrap_or(DEFAULT_MESSAGE);
    let mention = if name == crate::welcome::UNKNOWN_MEMBER {
        name.to_string()
    } else {
        format!("@{name}")
    };
    let marked = format!("{}{mention}", template::MARK);
    let body = template::render(
        template_text,
        &[
            ("user", name),
            ("mention", &marked),
            ("did", did),
            ("space", space),
            ("server", space),
        ],
    );
    // Only where `{mention}` was substituted, never on matching words elsewhere.
    let start = body.find(template::MARK);
    let body = body.replace(template::MARK, "");
    let facets = match start {
        Some(start) => vec![json!({
            "index": { "byteStart": start, "byteEnd": start + mention.len() },
            "features": [{ "$type": "social.colibri.beta.richtext.facet#mention", "did": did }],
        })],
        None => Vec::new(),
    };
    (body, facets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today(md: &str, ymd: &str, leap: bool) -> Today {
        Today {
            ymd: ymd.into(),
            md: md.into(),
            leap,
        }
    }

    #[test]
    fn parses_set_clear_and_usage() {
        assert_eq!(
            parse("!birthday set 03-14"),
            Some(BirthdayCommand::Set("03-14".into()))
        );
        assert_eq!(parse("!birthday clear"), Some(BirthdayCommand::Clear));
        assert_eq!(parse("!birthday"), Some(BirthdayCommand::Usage));
        assert_eq!(parse("!birthday set"), Some(BirthdayCommand::Usage));
        assert_eq!(
            parse("!birthday set 03-14 extra"),
            Some(BirthdayCommand::Usage)
        );
        assert_eq!(parse("!birthday set 02-30"), Some(BirthdayCommand::Invalid));
        assert_eq!(parse("!birthdays"), None);
        assert_eq!(parse("hello"), None);
    }

    #[test]
    fn accepts_only_real_month_day_pairs() {
        assert_eq!(parse_month_day("03-14"), Some("03-14".into()));
        assert_eq!(parse_month_day("02-29"), Some("02-29".into()));
        assert_eq!(parse_month_day("02-30"), None);
        assert_eq!(parse_month_day("04-31"), None);
        assert_eq!(parse_month_day("13-01"), None);
        assert_eq!(parse_month_day("00-10"), None);
        assert_eq!(parse_month_day("3-14"), None);
        assert_eq!(parse_month_day("03/14"), None);
        assert_eq!(parse_month_day("03-1x"), None);
    }

    #[test]
    fn converts_seconds_to_utc_dates() {
        // 2024-02-29 00:00:00 UTC
        let t = today_from_secs(1_709_164_800);
        assert_eq!(t, today("02-29", "2024-02-29", true));
        // 1970-01-01
        assert_eq!(today_from_secs(0).ymd, "1970-01-01");
        // 2026-12-31 23:59:59 UTC
        assert_eq!(today_from_secs(1_798_761_599).ymd, "2026-12-31");
    }

    #[test]
    fn twenty_ninth_of_february_is_wished_on_the_twenty_eighth_in_common_years() {
        assert!(matches_today("02-29", &today("02-29", "2024-02-29", true)));
        assert!(!matches_today("02-29", &today("02-28", "2024-02-28", true)));
        assert!(matches_today("02-29", &today("02-28", "2025-02-28", false)));
        assert!(!matches_today(
            "02-29",
            &today("03-01", "2025-03-01", false)
        ));
        assert!(matches_today("03-14", &today("03-14", "2025-03-14", false)));
    }

    #[test]
    fn due_skips_members_already_wished_today_and_other_spaces() {
        let mut store = Birthdays {
            path: PathBuf::new(),
            entries: vec![],
        };
        store.set("space-a", "did:plc:a", "03-14").unwrap();
        store.set("space-a", "did:plc:b", "03-14").unwrap();
        store.set("space-b", "did:plc:c", "03-14").unwrap();
        store.set("space-a", "did:plc:d", "03-15").unwrap();
        let day = today("03-14", "2026-03-14", false);

        let mut due = store.due("space-a", &day);
        due.sort();
        assert_eq!(due, vec!["did:plc:a".to_string(), "did:plc:b".to_string()]);

        store
            .mark_posted("space-a", "did:plc:a", "2026-03-14")
            .unwrap();
        assert_eq!(store.due("space-a", &day), vec!["did:plc:b".to_string()]);
        // Next year, the same day is due again.
        assert_eq!(
            store
                .due("space-a", &today("03-14", "2027-03-14", false))
                .len(),
            2
        );
    }

    #[test]
    fn setting_again_keeps_the_last_posted_date_and_clear_removes_it() {
        let mut store = Birthdays {
            path: PathBuf::new(),
            entries: vec![],
        };
        store.set("s", "did:plc:a", "03-14").unwrap();
        store.mark_posted("s", "did:plc:a", "2026-03-14").unwrap();
        store.set("s", "did:plc:a", "04-01").unwrap();
        assert_eq!(store.get("s", "did:plc:a"), Some("04-01"));
        assert!(store.due("s", &today("04-01", "2026-04-01", false)).len() == 1);
        assert!(store.clear("s", "did:plc:a").unwrap());
        assert!(!store.clear("s", "did:plc:a").unwrap());
        assert_eq!(store.get("s", "did:plc:a"), None);
    }

    #[test]
    fn message_uses_the_template_and_adds_a_mention_facet() {
        let (body, facets) = message(None, "space", "did:plc:a", "ada.test");
        assert_eq!(body, "🎂 Happy birthday, @ada.test!");
        assert_eq!(facets.len(), 1);
        assert_eq!(facets[0]["index"]["byteStart"], "🎂 Happy birthday, ".len());
        assert_eq!(facets[0]["features"][0]["did"], "did:plc:a");

        let (custom, none) = message(Some("Cheers {user}"), "space", "did:plc:a", "ada.test");
        assert_eq!(custom, "Cheers ada.test");
        assert!(none.is_empty());
    }

    #[test]
    fn conditions_can_test_the_mention() {
        let template = r#"{if: mention == "@ada.test" ? Hi {mention} : Happy birthday}"#;
        let (body, facets) = message(Some(template), "space", "did:plc:a", "ada.test");
        assert_eq!(body, "Hi @ada.test");
        assert_eq!(facets[0]["index"]["byteStart"], 3);
        assert_eq!(facets[0]["index"]["byteEnd"], body.len());
    }

    #[test]
    fn a_member_without_a_handle_is_still_mentioned() {
        let name = crate::welcome::UNKNOWN_MEMBER;
        let (body, facets) = message(None, "space", "did:plc:a", name);
        assert_eq!(body, "🎂 Happy birthday, a member!");
        assert_eq!(facets[0]["features"][0]["did"], "did:plc:a");

        let (body, facets) = message(Some("Cheers {user}"), "space", "did:plc:a", name);
        assert_eq!(body, "Cheers a member");
        assert!(facets.is_empty());

        let text = "a member has a birthday: {mention}";
        let (_, facets) = message(Some(text), "space", "did:plc:a", name);
        assert_eq!(
            facets[0]["index"]["byteStart"],
            "a member has a birthday: ".len()
        );
    }
}
