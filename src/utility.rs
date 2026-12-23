//! Built-in utility commands, role management parsing and permission helpers.
//!
//! Pure formatting and planning lives here so it can be unit-tested without a
//! network; the binary does the Colibri reads and writes.

use crate::colibri::Role;
use crate::settings::Command;
use atrium_api::types::string::Handle;

pub const ROLE_USAGE: &str = "Usage: !role add|remove MEMBER ROLE... | !role list [MEMBER]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleAction {
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UtilityCommand {
    Ping,
    Help,
    MemberInfo {
        target: Option<String>,
    },
    Roles,
    SpaceInfo,
    TestGreet {
        target: Option<String>,
    },
    RoleList {
        target: Option<String>,
    },
    RoleChange {
        action: RoleAction,
        target: String,
        roles: Vec<String>,
    },
    RoleUsage,
    Rank {
        target: Option<String>,
    },
    Leaderboard,
    Source,
}

fn split_first_word(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if text.is_empty() {
        return None;
    }
    match text.find(char::is_whitespace) {
        Some(i) => Some((&text[..i], &text[i..])),
        None => Some((text, "")),
    }
}

fn first_arg(text: &str) -> Option<String> {
    text.split_whitespace().next().map(str::to_string)
}

/// Splits a role list on whitespace and commas, keeping quoted names intact.
pub fn split_role_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == ',' || ch.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn is_did(value: &str) -> bool {
    value.starts_with("did:") && value.len() > 4
}

/// Whether a command argument names a member: a DID, or a handle with or without `@`.
pub fn is_member(value: &str) -> bool {
    is_did(value) || Handle::new(value.strip_prefix('@').unwrap_or(value).to_string()).is_ok()
}

fn parse_role(after: &str) -> UtilityCommand {
    let Some((sub, rest)) = split_first_word(after) else {
        return UtilityCommand::RoleUsage;
    };
    match sub.to_ascii_lowercase().as_str() {
        "list" => UtilityCommand::RoleList {
            target: first_arg(rest),
        },
        "add" | "remove" => {
            let Some((target, roles_text)) = split_first_word(rest.trim_start()) else {
                return UtilityCommand::RoleUsage;
            };
            if !is_member(target) {
                return UtilityCommand::RoleUsage;
            }
            let roles = split_role_args(roles_text);
            if roles.is_empty() {
                return UtilityCommand::RoleUsage;
            }
            let action = if sub.eq_ignore_ascii_case("add") {
                RoleAction::Add
            } else {
                RoleAction::Remove
            };
            UtilityCommand::RoleChange {
                action,
                target: target.to_string(),
                roles,
            }
        }
        _ => UtilityCommand::RoleUsage,
    }
}

/// Parses a built-in `!command` message. Returns `None` when the name is not a
/// built-in, leaving it to custom commands and triggers.
pub fn parse(text: &str) -> Option<UtilityCommand> {
    let rest = text.trim().strip_prefix('!')?;
    if rest.starts_with(char::is_whitespace) {
        return None;
    }
    let (name, after) = split_first_word(rest)?;
    let after = after.trim();
    Some(match name.to_ascii_lowercase().as_str() {
        "ping" => UtilityCommand::Ping,
        "help" => UtilityCommand::Help,
        "userinfo" | "memberinfo" => UtilityCommand::MemberInfo {
            target: first_arg(after),
        },
        "roles" | "rolelist" => UtilityCommand::Roles,
        "spaceinfo" | "serverinfo" => UtilityCommand::SpaceInfo,
        "testgreet" => UtilityCommand::TestGreet {
            target: first_arg(after),
        },
        "role" => parse_role(after),
        "rank" | "level" => UtilityCommand::Rank {
            target: first_arg(after),
        },
        "leaderboard" | "lb" | "levels" => UtilityCommand::Leaderboard,
        "source" | "license" | "licence" => UtilityCommand::Source,
        _ => return None,
    })
}

pub const REPOSITORY: &str = "https://github.com/ewanc26/clyde";

/// The reply to `!source`: the licence and where to read the source of this exact build.
/// The AGPL asks a network service to offer its users the source of the version they use.
pub fn source_text(version: &str, commit: Option<&str>) -> String {
    // A Docker build without the argument compiles in an empty commit.
    match commit.filter(|commit| !commit.is_empty()) {
        Some(commit) => format!(
            "Clyde {version} ({commit}) is free software under the GNU AGPL-3.0. Source for this version: {REPOSITORY}/tree/{commit}"
        ),
        None => format!("Clyde {version} is free software under the GNU AGPL-3.0. Source: {REPOSITORY}"),
    }
}

/// Built-in commands plus the space's custom commands, for `!help`.
pub fn help_text(commands: &[Command]) -> String {
    let mut lines = vec![
        "Built-ins: !ping, !help, !userinfo [MEMBER], !roles, !spaceinfo, !testgreet [MEMBER], !role add|remove MEMBER ROLE..., !role list [MEMBER], !rank [MEMBER], !leaderboard, !source".to_string(),
    ];
    if commands.is_empty() {
        lines.push("No custom commands are set for this space.".into());
    } else {
        let mut names: Vec<String> = commands.iter().map(|c| format!("!{}", c.name)).collect();
        names.sort();
        lines.push(format!("Custom commands: {}", names.join(", ")));
    }
    lines.join("\n")
}

/// Role names ordered by position, with defaults marked.
pub fn format_roles(roles: &[Role]) -> String {
    if roles.is_empty() {
        return "No roles are set in this space.".into();
    }
    let mut sorted: Vec<&Role> = roles.iter().collect();
    sorted.sort_by(|a, b| {
        b.position
            .cmp(&a.position)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let names: Vec<String> = sorted
        .iter()
        .map(|r| {
            if r.default {
                format!("{} (default)", r.name)
            } else {
                r.name.clone()
            }
        })
        .collect();
    format!("Roles: {}", names.join(", "))
}

/// Member DID and the readable names of the roles they hold.
pub fn format_member_info(did: &str, role_keys: &[String], roles: &[Role]) -> String {
    let mut names: Vec<String> = roles
        .iter()
        .filter(|r| role_keys.contains(&r.rkey))
        .map(|r| r.name.clone())
        .collect();
    for key in role_keys {
        if !roles.iter().any(|r| &r.rkey == key) {
            names.push(key.clone());
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    if names.is_empty() {
        format!("Member: {did} | Roles: none")
    } else {
        format!("Member: {did} | Roles: {}", names.join(", "))
    }
}

/// Space DID plus member, role and text-channel counts.
pub fn format_space_info(space: &str, members: usize, roles: usize, channels: usize) -> String {
    format!("Space: {space} | Members: {members} | Roles: {roles} | Text channels: {channels}")
}

/// Resolves a role name case-insensitively, refusing ambiguous or missing names.
pub fn resolve_role<'a>(roles: &'a [Role], name: &str) -> Result<&'a Role, String> {
    let exact: Vec<&Role> = roles.iter().filter(|r| r.name == name).collect();
    if exact.len() == 1 {
        return Ok(exact[0]);
    }
    if exact.len() > 1 {
        return Err(format!(
            "More than one role named \"{name}\" in this space."
        ));
    }
    let lower = name.to_lowercase();
    let insensitive: Vec<&Role> = roles
        .iter()
        .filter(|r| r.name.to_lowercase() == lower)
        .collect();
    match insensitive.as_slice() {
        [] => Err(format!("No role named \"{name}\" in this space.")),
        [one] => Ok(one),
        _ => Err(format!(
            "More than one role named \"{name}\" in this space."
        )),
    }
}

/// Resolves and de-duplicates a list of role names.
pub fn resolve_roles(roles: &[Role], names: &[String]) -> Result<Vec<Role>, String> {
    let mut out: Vec<Role> = Vec::new();
    for name in names {
        let role = resolve_role(roles, name)?.clone();
        if !out.iter().any(|r| r.rkey == role.rkey) {
            out.push(role);
        }
    }
    Ok(out)
}

/// The highest role position a member holds, or `None` with no known roles.
pub fn highest_position(role_keys: &[String], roles: &[Role]) -> Option<i64> {
    roles
        .iter()
        .filter(|r| role_keys.contains(&r.rkey))
        .map(|r| r.position)
        .max()
}

/// Whether a member holds `role.manage`, directly or through admin/owner roles.
pub fn has_role_manage(role_keys: &[String], roles: &[Role]) -> bool {
    let held: Vec<&Role> = roles
        .iter()
        .filter(|r| role_keys.contains(&r.rkey))
        .collect();
    if held.iter().any(|r| r.protected) {
        return true;
    }
    if held
        .iter()
        .any(|r| r.permissions.iter().any(|p| p == "community.admin"))
    {
        return true;
    }
    held.iter()
        .any(|r| r.permissions.iter().any(|p| p == "role.manage"))
}

/// Whether the caller's highest role position is strictly above `position`.
pub fn outranks_position(caller_roles: &[String], roles: &[Role], position: i64) -> bool {
    highest_position(caller_roles, roles).is_some_and(|mine| mine > position)
}

/// Whether the caller strictly outranks another member by highest position.
pub fn outranks_member(caller_roles: &[String], target_roles: &[String], roles: &[Role]) -> bool {
    match (
        highest_position(caller_roles, roles),
        highest_position(target_roles, roles),
    ) {
        (Some(mine), Some(theirs)) => mine > theirs,
        (Some(_), None) => true,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleChangePlan {
    pub next: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// The caller, target and full role list for a role change.
pub struct RoleChangeContext<'a> {
    pub caller_did: &'a str,
    pub caller_roles: &'a [String],
    pub target_did: &'a str,
    pub target_roles: &'a [String],
    pub all_roles: &'a [Role],
}

/// Validates a role change and computes the complete new role set and readable
/// diff. Default roles are always kept; protected roles and roles at or above
/// the caller's highest position cannot be changed.
pub fn apply_role_plan(
    current: &[String],
    add: &[Role],
    remove: &[Role],
    ctx: &RoleChangeContext<'_>,
) -> Result<RoleChangePlan, String> {
    if !has_role_manage(ctx.caller_roles, ctx.all_roles) {
        return Err("You need the role.manage permission to manage roles.".into());
    }
    if ctx.caller_did != ctx.target_did
        && !outranks_member(ctx.caller_roles, ctx.target_roles, ctx.all_roles)
    {
        return Err("You cannot change roles for a member who outranks you.".into());
    }
    let mut next = current.to_vec();
    for role in ctx.all_roles {
        if role.default && !next.contains(&role.rkey) {
            next.push(role.rkey.clone());
        }
    }
    let mut touched: Vec<&Role> = Vec::new();
    for role in remove {
        if role.default {
            return Err(format!(
                "The role \"{}\" is held by every member and cannot be removed.",
                role.name
            ));
        }
        if next.iter().any(|key| key == &role.rkey) {
            next.retain(|key| key != &role.rkey);
            touched.push(role);
        }
    }
    for role in add {
        if !next.iter().any(|key| key == &role.rkey) {
            next.push(role.rkey.clone());
            if !role.default {
                touched.push(role);
            }
        }
    }
    for role in &touched {
        if role.protected {
            return Err(format!(
                "The role \"{}\" is protected and cannot be changed.",
                role.name
            ));
        }
        if !outranks_position(ctx.caller_roles, ctx.all_roles, role.position) {
            return Err(format!(
                "You cannot change the role \"{}\" because it outranks you.",
                role.name
            ));
        }
    }
    let mut added: Vec<String> = add
        .iter()
        .filter(|r| !current.contains(&r.rkey) && !r.default)
        .map(|r| r.name.clone())
        .collect();
    let mut removed: Vec<String> = remove
        .iter()
        .filter(|r| current.contains(&r.rkey) && !r.default)
        .map(|r| r.name.clone())
        .collect();
    added.sort_by_key(|name| name.to_lowercase());
    removed.sort_by_key(|name| name.to_lowercase());
    Ok(RoleChangePlan {
        next,
        added,
        removed,
    })
}

/// A readable summary of role changes, such as `+Supporter, -Members`.
pub fn format_role_change(plan: &RoleChangePlan) -> String {
    let mut parts = Vec::new();
    parts.extend(plan.added.iter().map(|name| format!("+{name}")));
    parts.extend(plan.removed.iter().map(|name| format!("-{name}")));
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn default_role(rkey: &str, name: &str) -> Role {
        Role {
            default: true,
            ..role(rkey, name, 0, &["message.send"])
        }
    }

    fn owner_role() -> Role {
        Role {
            protected: true,
            ..role("owner", "Owner", 1000, &["role.manage"])
        }
    }

    #[test]
    fn parses_builtins_and_aliases() {
        assert_eq!(parse("!ping"), Some(UtilityCommand::Ping));
        assert_eq!(parse("!source"), Some(UtilityCommand::Source));
        assert_eq!(parse("!Licence"), Some(UtilityCommand::Source));
        assert_eq!(parse("  !HELP please"), Some(UtilityCommand::Help));
        assert_eq!(
            parse("!userinfo"),
            Some(UtilityCommand::MemberInfo { target: None })
        );
        assert_eq!(
            parse("!memberinfo did:plc:a"),
            Some(UtilityCommand::MemberInfo {
                target: Some("did:plc:a".into())
            })
        );
        assert_eq!(parse("!roles"), Some(UtilityCommand::Roles));
        assert_eq!(parse("!spaceinfo"), Some(UtilityCommand::SpaceInfo));
        assert_eq!(
            parse("!testgreet did:plc:a"),
            Some(UtilityCommand::TestGreet {
                target: Some("did:plc:a".into())
            })
        );
        assert_eq!(parse("!rank"), Some(UtilityCommand::Rank { target: None }));
        assert_eq!(
            parse("!rank did:plc:a"),
            Some(UtilityCommand::Rank {
                target: Some("did:plc:a".into())
            })
        );
        assert_eq!(parse("!leaderboard"), Some(UtilityCommand::Leaderboard));
        assert_eq!(parse("!lb"), Some(UtilityCommand::Leaderboard));
        assert_eq!(parse("!wat"), None);
        assert_eq!(parse("! ping"), None);
    }

    #[test]
    fn parses_role_commands_and_quoted_bulk_role_lists() {
        assert_eq!(
            parse("!role list"),
            Some(UtilityCommand::RoleList { target: None })
        );
        assert_eq!(
            parse("!role list did:plc:a"),
            Some(UtilityCommand::RoleList {
                target: Some("did:plc:a".into())
            })
        );
        assert_eq!(
            parse("!role add did:plc:a Supporter \"Cool Role\", Moderator"),
            Some(UtilityCommand::RoleChange {
                action: RoleAction::Add,
                target: "did:plc:a".into(),
                roles: vec!["Supporter".into(), "Cool Role".into(), "Moderator".into()],
            })
        );
        assert_eq!(
            parse("!role remove did:plc:a Supporter"),
            Some(UtilityCommand::RoleChange {
                action: RoleAction::Remove,
                target: "did:plc:a".into(),
                roles: vec!["Supporter".into()],
            })
        );
        assert_eq!(
            parse("!role add not-a-did Supporter"),
            Some(UtilityCommand::RoleUsage)
        );
        assert_eq!(
            parse("!role add did:plc:a"),
            Some(UtilityCommand::RoleUsage)
        );
        assert_eq!(parse("!role nope"), Some(UtilityCommand::RoleUsage));
    }

    #[test]
    fn formats_help_roles_members_and_space_info() {
        let rules = Command {
            name: "rules".into(),
            reply: "Be kind.".into(),
            rich: false,
        };
        let help = help_text(&[rules]);
        assert!(help.contains("!ping"));
        assert!(help.contains("!role add|remove"));
        assert!(help.contains("!rank"));
        assert!(help.contains("!leaderboard"));
        assert!(help.contains("Custom commands: !rules"));
        assert!(help_text(&[]).contains("No custom commands"));

        let roles = vec![
            default_role("m", "Members"),
            role("s", "Supporter", 10, &[]),
            owner_role(),
        ];
        let text = format_roles(&roles);
        assert!(text.starts_with("Roles: Owner, Supporter, Members (default)"));

        let member = format_member_info(
            "did:plc:a",
            &["m".into(), "s".into(), "missing".into()],
            &roles,
        );
        assert_eq!(
            member,
            "Member: did:plc:a | Roles: Members, missing, Supporter"
        );
        assert_eq!(
            format_member_info("did:plc:a", &[], &roles),
            "Member: did:plc:a | Roles: none"
        );

        assert_eq!(
            format_space_info("did:plc:space", 4, 3, 8),
            "Space: did:plc:space | Members: 4 | Roles: 3 | Text channels: 8"
        );
    }

    #[test]
    fn resolves_roles_case_insensitively_and_deduplicates() {
        let roles = vec![
            role("s", "Supporter", 0, &[]),
            role("m", "Moderator", 10, &[]),
        ];
        assert_eq!(resolve_role(&roles, "supporter").unwrap().rkey, "s");
        assert!(resolve_role(&roles, "missing").is_err());
        let resolved = resolve_roles(&roles, &["Supporter".into(), "supporter".into()]).unwrap();
        assert_eq!(resolved.len(), 1);
    }

    #[test]
    fn permission_helpers_match_colibri_roles() {
        let roles = vec![
            default_role("members", "Members"),
            role("mod", "Moderator", 10, &["role.manage"]),
            role("admin", "Admin", 50, &["community.admin"]),
            owner_role(),
        ];
        assert!(!has_role_manage(&["members".into()], &roles));
        assert!(has_role_manage(&["mod".into()], &roles));
        assert!(has_role_manage(&["admin".into()], &roles));
        assert!(has_role_manage(&["owner".into()], &roles));
        assert!(outranks_position(&["mod".into()], &roles, 5));
        assert!(!outranks_position(&["mod".into()], &roles, 10));
        assert!(outranks_member(
            &["mod".into()],
            &["members".into()],
            &roles
        ));
        assert!(!outranks_member(
            &["members".into()],
            &["mod".into()],
            &roles
        ));
        assert!(!outranks_member(&["mod".into()], &["mod".into()], &roles));
    }

    fn ctx<'a>(
        caller_did: &'a str,
        caller_roles: &'a [String],
        target_did: &'a str,
        target_roles: &'a [String],
        all_roles: &'a [Role],
    ) -> RoleChangeContext<'a> {
        RoleChangeContext {
            caller_did,
            caller_roles,
            target_did,
            target_roles,
            all_roles,
        }
    }

    #[test]
    fn role_plan_applies_bulk_changes_and_keeps_defaults() {
        let roles = vec![
            default_role("members", "Members"),
            role("newbie", "Newbie", 5, &[]),
            role("sup", "Supporter", 10, &[]),
            role("helper", "Helper", 15, &[]),
            role("mod", "Moderator", 20, &["role.manage"]),
        ];
        let current = vec!["members".to_string(), "sup".to_string()];
        let caller_roles = vec!["mod".to_string()];
        let plan = apply_role_plan(
            &current,
            &[roles[3].clone(), roles[1].clone()],
            &[roles[2].clone()],
            &ctx(
                "did:plc:owner",
                &caller_roles,
                "did:plc:target",
                &current,
                &roles,
            ),
        )
        .unwrap();
        assert_eq!(
            plan.next,
            vec![
                "members".to_string(),
                "helper".to_string(),
                "newbie".to_string()
            ]
        );
        assert_eq!(plan.added, vec!["Helper".to_string(), "Newbie".to_string()]);
        assert_eq!(plan.removed, vec!["Supporter".to_string()]);
        assert_eq!(format_role_change(&plan), "+Helper, +Newbie, -Supporter");
    }

    #[test]
    fn role_plan_rejects_missing_permission_outranking_roles_and_default_removal() {
        let roles = vec![
            default_role("members", "Members"),
            role("helper", "Helper", 5, &[]),
            role("mod", "Moderator", 20, &["role.manage"]),
            role("senior", "Senior", 30, &[]),
            owner_role(),
        ];
        let target = vec!["members".to_string(), "helper".to_string()];
        let mod_roles = vec!["mod".to_string()];
        let member_roles = vec!["members".to_string()];
        // No role.manage.
        assert!(apply_role_plan(
            &target,
            &[],
            &[roles[1].clone()],
            &ctx("did:plc:a", &member_roles, "did:plc:b", &target, &roles)
        )
        .unwrap_err()
        .contains("role.manage"));
        // Role position equal/higher than caller's.
        assert!(apply_role_plan(
            &target,
            &[roles[3].clone()],
            &[],
            &ctx("did:plc:a", &mod_roles, "did:plc:b", &target, &roles)
        )
        .unwrap_err()
        .contains("outranks you"));
        // Target member outranks caller.
        let senior = vec!["senior".to_string()];
        assert!(apply_role_plan(
            &target,
            &[roles[1].clone()],
            &[],
            &ctx("did:plc:a", &mod_roles, "did:plc:b", &senior, &roles)
        )
        .unwrap_err()
        .contains("member who outranks you"));
        // Default role cannot be removed.
        assert!(apply_role_plan(
            &target,
            &[],
            &[roles[0].clone()],
            &ctx("did:plc:a", &mod_roles, "did:plc:b", &target, &roles)
        )
        .unwrap_err()
        .contains("cannot be removed"));
        // Protected role cannot be changed even by another role.manage holder.
        assert!(apply_role_plan(
            &target,
            &[roles[4].clone()],
            &[],
            &ctx("did:plc:a", &mod_roles, "did:plc:b", &target, &roles)
        )
        .unwrap_err()
        .contains("protected"));
    }

    #[test]
    fn role_plan_is_a_noop_for_already_held_or_absent_roles() {
        let roles = vec![
            default_role("members", "Members"),
            role("sup", "Supporter", 10, &[]),
            role("mod", "Moderator", 20, &["role.manage"]),
        ];
        let current = vec!["members".to_string(), "sup".to_string()];
        let caller = vec!["mod".to_string()];
        let plan = apply_role_plan(
            &current,
            &[roles[1].clone()],
            &[roles[2].clone()],
            &ctx("did:plc:a", &caller, "did:plc:b", &current, &roles),
        )
        .unwrap();
        assert_eq!(plan.next, current);
        assert!(plan.added.is_empty());
        assert!(plan.removed.is_empty());
        assert_eq!(format_role_change(&plan), "");
    }

    #[test]
    fn source_reply_names_the_licence_and_links_the_exact_commit_when_known() {
        let with = source_text("0.1.0", Some("abc123def456"));
        assert!(with.contains("AGPL-3.0") && with.contains("0.1.0"));
        assert!(with.contains("https://github.com/ewanc26/clyde/tree/abc123def456"));
        let without = source_text("0.1.0", None);
        assert!(without.ends_with("Source: https://github.com/ewanc26/clyde"));
        assert_eq!(source_text("0.1.0", Some("")), without);
    }

    #[test]
    fn members_are_named_by_handle_or_did() {
        for value in ["did:plc:abc", "ada.test", "@ada.test"] {
            assert!(is_member(value), "{value}");
        }
        for value in ["did:", "ada", "@", "Moderator"] {
            assert!(!is_member(value), "{value}");
        }
        assert_eq!(
            parse("!role add @ada.test Helper"),
            Some(UtilityCommand::RoleChange {
                action: RoleAction::Add,
                target: "@ada.test".into(),
                roles: vec!["Helper".into()],
            })
        );
        assert_eq!(parse("!role add Helper"), Some(UtilityCommand::RoleUsage));
    }
}
