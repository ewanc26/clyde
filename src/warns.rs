//! Warning thresholds: after every Nth warning inside an optional window, kick, ban or tempban.
//!
//! Counting and the decision are pure so they can be tested; the binary reads the cases and
//! performs the action. Counting every Nth warning (3rd, 6th, ...) means a member who is kicked,
//! rejoins and is warned once more is not punished again for the same three warnings.

use crate::cases::{Case, CaseAction, StoredCase};
use crate::settings::{SpaceSettings, WarnAction};
use crate::time::parse_iso_secs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Punishment {
    Kick,
    Ban,
    Tempban { seconds: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Threshold {
    pub count: usize,
    pub punishment: Punishment,
    /// Only warnings newer than this many seconds are counted. `None` counts them all.
    pub window_secs: Option<u64>,
}

impl Punishment {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Kick => "kick",
            Self::Ban => "ban",
            Self::Tempban { .. } => "tempban",
        }
    }
}

/// The threshold stored in the settings, if one is set and complete.
pub fn from_settings(settings: &SpaceSettings) -> Option<Threshold> {
    let count = settings.warn_threshold? as usize;
    let punishment = match settings.warn_action? {
        WarnAction::Kick => Punishment::Kick,
        WarnAction::Ban => Punishment::Ban,
        WarnAction::Tempban => Punishment::Tempban {
            seconds: settings.warn_tempban_secs?,
        },
    };
    Some(Threshold {
        count,
        punishment,
        window_secs: settings.warn_window_secs,
    })
}

/// How many of the member's warnings in the space fall inside the window at `now_secs`.
pub fn count_warnings(
    cases: &[StoredCase],
    space: &str,
    subject: &str,
    now_secs: i64,
    window_secs: Option<u64>,
) -> usize {
    cases
        .iter()
        .map(|stored| &stored.case)
        .filter(|case: &&Case| {
            case.action == CaseAction::Warn && case.space == space && case.subject == subject
        })
        .filter(|case| match window_secs {
            None => true,
            Some(window) => {
                parse_iso_secs(&case.created_at).is_some_and(|at| now_secs - at <= window as i64)
            }
        })
        .count()
}

/// Whether a warning count has just reached the threshold: every `count`-th warning does.
pub fn reached(threshold: &Threshold, warnings: usize) -> bool {
    threshold.count > 0 && warnings > 0 && warnings.is_multiple_of(threshold.count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warn_at(subject: &str, created_at: &str) -> StoredCase {
        StoredCase {
            rkey: "k".into(),
            case: Case {
                space: "did:plc:space".into(),
                action: CaseAction::Warn,
                subject: subject.into(),
                moderator: "did:plc:mod".into(),
                reason: None,
                created_at: created_at.into(),
            },
        }
    }

    fn threshold(count: usize, window_secs: Option<u64>) -> Threshold {
        Threshold {
            count,
            punishment: Punishment::Kick,
            window_secs,
        }
    }

    #[test]
    fn counts_only_this_members_warnings_in_this_space() {
        let mut cases = vec![
            warn_at("did:plc:a", "2026-12-01T00:00:00.000Z"),
            warn_at("did:plc:b", "2026-12-01T00:00:00.000Z"),
        ];
        let mut kick = warn_at("did:plc:a", "2026-12-01T00:00:00.000Z");
        kick.case.action = CaseAction::Kick;
        let mut other_space = warn_at("did:plc:a", "2026-12-01T00:00:00.000Z");
        other_space.case.space = "did:plc:elsewhere".into();
        cases.extend([kick, other_space]);
        assert_eq!(
            count_warnings(&cases, "did:plc:space", "did:plc:a", i64::MAX / 2, None),
            1
        );
    }

    #[test]
    fn the_window_drops_old_warnings() {
        let now = parse_iso_secs("2026-12-20T00:00:00.000Z").unwrap();
        let cases = vec![
            warn_at("did:plc:a", "2026-12-19T00:00:00.000Z"),
            warn_at("did:plc:a", "2026-11-01T00:00:00.000Z"),
        ];
        assert_eq!(
            count_warnings(&cases, "did:plc:space", "did:plc:a", now, Some(7 * 86_400)),
            1
        );
        assert_eq!(
            count_warnings(&cases, "did:plc:space", "did:plc:a", now, None),
            2
        );
    }

    #[test]
    fn every_nth_warning_reaches_the_threshold() {
        let t = threshold(3, None);
        assert!(!reached(&t, 0));
        assert!(!reached(&t, 2));
        assert!(reached(&t, 3));
        assert!(!reached(&t, 4));
        assert!(reached(&t, 6));
        assert!(reached(&threshold(1, None), 1));
    }

    #[test]
    fn settings_need_a_threshold_an_action_and_a_tempban_length() {
        let mut s: SpaceSettings = serde_json::from_value(serde_json::json!({
            "space": "did:plc:space", "roleName": "R", "list": "at://did:plc:bot/app.bsky.graph.list/1"
        }))
        .unwrap();
        assert_eq!(from_settings(&s), None);
        s.warn_threshold = Some(3);
        assert_eq!(from_settings(&s), None);
        s.warn_action = Some(WarnAction::Tempban);
        assert_eq!(from_settings(&s), None);
        s.warn_tempban_secs = Some(86_400);
        s.warn_window_secs = Some(604_800);
        assert_eq!(
            from_settings(&s),
            Some(Threshold {
                count: 3,
                punishment: Punishment::Tempban { seconds: 86_400 },
                window_secs: Some(604_800)
            })
        );
        s.warn_action = Some(WarnAction::Ban);
        assert_eq!(from_settings(&s).unwrap().punishment, Punishment::Ban);
    }
}
