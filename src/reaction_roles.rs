//! Reaction-role decision logic, extracted so it can be tested without Colibri.

use crate::settings::ReactionRoleMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub channel: String,
    pub message: String,
    pub emoji: String,
    pub role_key: String,
    pub mode: ReactionRoleMode,
}

/// Works out the member's complete new role set after a reaction change.
/// Returns `None` when the member's roles would not change.
pub fn plan(
    bindings: &[Binding],
    channel: &str,
    message: &str,
    emoji: &str,
    added: bool,
    current: &[String],
) -> Option<Vec<String>> {
    let panel: Vec<&Binding> = bindings
        .iter()
        .filter(|b| b.channel == channel && b.message == message)
        .collect();
    let matching: Vec<&Binding> = panel.iter().copied().filter(|b| b.emoji == emoji).collect();
    if matching.is_empty() {
        return None;
    }
    let mode = matching
        .first()
        .map(|b| b.mode)
        .unwrap_or(ReactionRoleMode::Normal);
    let matching_keys: Vec<String> = matching.iter().map(|b| b.role_key.clone()).collect();
    let panel_keys: Vec<String> = panel.iter().map(|b| b.role_key.clone()).collect();
    let mut next: Vec<String> = current.to_vec();

    match mode {
        ReactionRoleMode::Normal => {
            if added {
                for key in &matching_keys {
                    if !next.contains(key) {
                        next.push(key.clone());
                    }
                }
            } else {
                next.retain(|role| !matching_keys.contains(role));
            }
        }
        ReactionRoleMode::Reversed => {
            if added {
                next.retain(|role| !matching_keys.contains(role));
            } else {
                for key in &matching_keys {
                    if !next.contains(key) {
                        next.push(key.clone());
                    }
                }
            }
        }
        ReactionRoleMode::Verify => {
            if added {
                for key in &matching_keys {
                    if !next.contains(key) {
                        next.push(key.clone());
                    }
                }
            }
        }
        ReactionRoleMode::Unique => {
            if added {
                next.retain(|role| !panel_keys.contains(role));
                for key in &matching_keys {
                    if !next.contains(key) {
                        next.push(key.clone());
                    }
                }
            } else {
                next.retain(|role| !matching_keys.contains(role));
            }
        }
        ReactionRoleMode::Binding => {
            if added {
                let already_has_panel_role = next.iter().any(|role| panel_keys.contains(role));
                if !already_has_panel_role {
                    for key in &matching_keys {
                        if !next.contains(key) {
                            next.push(key.clone());
                        }
                    }
                }
            }
        }
    }

    if next == current {
        None
    } else {
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(message: &str, emoji: &str, role: &str, mode: ReactionRoleMode) -> Binding {
        Binding {
            channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4ch".into(),
            message: message.into(),
            emoji: emoji.into(),
            role_key: role.into(),
            mode,
        }
    }

    const CHANNEL: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4ch";

    #[test]
    fn normal_grants_on_add_and_removes_on_remove() {
        let bindings = vec![binding("panel", "🎨", "red", ReactionRoleMode::Normal)];
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🎨", true, &[]).unwrap(),
            vec!["red"]
        );
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🎨", false, &["red".into()]).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🎨", true, &["red".into()]),
            None
        );
    }

    #[test]
    fn reversed_swaps_the_reaction_semantics() {
        let bindings = vec![binding("panel", "🎨", "red", ReactionRoleMode::Reversed)];
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🎨", true, &["red".into()]).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🎨", false, &[]).unwrap(),
            vec!["red"]
        );
    }

    #[test]
    fn verify_only_grants_and_never_removes() {
        let bindings = vec![binding("panel", "✅", "verified", ReactionRoleMode::Verify)];
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "✅", true, &[]).unwrap(),
            vec!["verified"]
        );
        assert_eq!(
            plan(
                &bindings,
                CHANNEL,
                "panel",
                "✅",
                false,
                &["verified".into()]
            ),
            None
        );
    }

    #[test]
    fn unique_switches_roles_on_the_same_panel() {
        let bindings = vec![
            binding("panel", "🔴", "red", ReactionRoleMode::Unique),
            binding("panel", "🔵", "blue", ReactionRoleMode::Unique),
        ];
        assert_eq!(
            plan(
                &bindings,
                CHANNEL,
                "panel",
                "🔵",
                true,
                &["red".into(), "other".into()]
            )
            .unwrap(),
            vec!["other", "blue"]
        );
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🔵", false, &["blue".into()]).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn binding_keeps_the_first_choice_and_ignores_remove() {
        let bindings = vec![
            binding("panel", "🅰️", "a", ReactionRoleMode::Binding),
            binding("panel", "🅱️", "b", ReactionRoleMode::Binding),
        ];
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🅰️", true, &[]).unwrap(),
            vec!["a"]
        );
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🅱️", true, &["a".into()]),
            None
        );
        assert_eq!(
            plan(&bindings, CHANNEL, "panel", "🅰️", false, &["a".into()]),
            None
        );
    }

    #[test]
    fn other_panels_and_emojis_are_ignored() {
        let bindings = vec![binding("panel", "🎨", "red", ReactionRoleMode::Unique)];
        assert_eq!(plan(&bindings, CHANNEL, "other", "🎨", true, &[]), None);
        assert_eq!(plan(&bindings, CHANNEL, "panel", "😀", true, &[]), None);
    }
}
