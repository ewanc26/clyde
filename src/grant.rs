//! Deciding which members get the role, and applying the grants.

use crate::colibri::{self, Member, Role, Session};
use crate::utility::{apply_role_plan, RoleChangeContext};
use anyhow::{bail, Result};
use std::collections::HashSet;

/// Finds the record key of the one role with this exact name.
pub fn find_role_key(roles: &[Role], name: &str) -> Result<String> {
    let matches: Vec<&Role> = roles.iter().filter(|r| r.name == name).collect();
    match matches.as_slice() {
        [] => bail!("No role named \"{name}\" in this space"),
        [one] => Ok(one.rkey.clone()),
        _ => bail!("More than one role named \"{name}\" in this space; rename one of them"),
    }
}

/// The complete role set after the grant, or `None` if the member already has it.
pub fn roles_after_grant(current: &[String], role_key: &str) -> Option<Vec<String>> {
    if current.iter().any(|r| r == role_key) {
        return None;
    }
    let mut next = current.to_vec();
    next.push(role_key.to_string());
    Some(next)
}

/// The complete role set after granting every role in `grants` that is missing, or `None` if none is missing.
pub fn roles_after_join(current: &[String], grants: &[String]) -> Option<Vec<String>> {
    let mut next = current.to_vec();
    for key in grants {
        if !next.contains(key) {
            next.push(key.clone());
        }
    }
    (next.len() > current.len()).then_some(next)
}

/// Which members should be granted the role: listed, present, and without it.
pub fn plan_grants<'a>(
    members: &'a [Member],
    listed: &HashSet<String>,
    role_key: &str,
) -> Vec<(&'a Member, Vec<String>)> {
    members
        .iter()
        .filter(|m| listed.contains(&m.did))
        .filter_map(|m| roles_after_grant(&m.roles, role_key).map(|next| (m, next)))
        .collect()
}

/// Whether a bulk run adds or removes the role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkAction {
    Add,
    Remove,
}

/// Who a bulk change would touch, and who it skips and why.
#[derive(Debug, Default)]
pub struct BulkPlan<'a> {
    /// Members to write, with their complete new role sets.
    pub changes: Vec<(&'a Member, Vec<String>)>,
    /// Members who already were in the target state.
    pub already: usize,
    /// Members the caller may not change under the role-position rules.
    pub blocked: usize,
    /// Members who would change but were past the limit.
    pub past_limit: usize,
}

/// Plans a bulk add or remove of `role` for every member, optionally only those
/// who hold `has`. The caller's own permission rules are applied per member
/// through `apply_role_plan`, so the same checks as `!role` run here.
pub fn plan_bulk<'a>(
    members: &'a [Member],
    all_roles: &[Role],
    caller_roles: &[String],
    role: &Role,
    action: BulkAction,
    has: Option<&str>,
    limit: Option<usize>,
) -> BulkPlan<'a> {
    let mut plan = BulkPlan::default();
    for member in members {
        if has.is_some_and(|key| !member.roles.iter().any(|r| r == key)) {
            continue;
        }
        let ctx = RoleChangeContext {
            caller_did: "",
            caller_roles,
            target_did: &member.did,
            target_roles: &member.roles,
            all_roles,
        };
        let (add, remove): (&[Role], &[Role]) = match action {
            BulkAction::Add => (std::slice::from_ref(role), &[]),
            BulkAction::Remove => (&[], std::slice::from_ref(role)),
        };
        match apply_role_plan(&member.roles, add, remove, &ctx) {
            Err(_) => plan.blocked += 1,
            Ok(change) if change.added.is_empty() && change.removed.is_empty() => plan.already += 1,
            Ok(change) => {
                if limit.is_some_and(|max| plan.changes.len() >= max) {
                    plan.past_limit += 1;
                } else {
                    plan.changes.push((member, change.next));
                }
            }
        }
    }
    plan
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub checked: usize,
    pub granted: usize,
    /// Grants that a dry run skipped.
    pub would_grant: usize,
    pub failed: usize,
}

/// Grants the role to every listed member who lacks it, returning the members read
/// (with roles updated for grants that actually landed). A failure on one member is
/// logged and counted, and the run carries on.
pub async fn reconcile_members(
    http: &reqwest::Client,
    session: &Session,
    space: &str,
    listed: &HashSet<String>,
    role_key: &str,
    log: &impl Fn(&str),
) -> Result<(Outcome, Vec<Member>)> {
    let mut members = colibri::list_members(http, session, space).await?;
    let mut outcome = Outcome {
        checked: members.len(),
        ..Outcome::default()
    };
    let plan: Vec<(String, Vec<String>)> = plan_grants(&members, listed, role_key)
        .into_iter()
        .map(|(m, next)| (m.did.clone(), next))
        .collect();
    let mut applied: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for (did, next) in plan {
        match colibri::set_member_roles(http, session, space, &did, &next).await {
            Ok(colibri::Write::Applied) => {
                outcome.granted += 1;
                log(&format!("granted role to {did}"));
                applied.insert(did, next);
            }
            Ok(colibri::Write::DryRun) => {
                outcome.would_grant += 1;
                log(&format!("[dry run] would grant role to {did}"));
            }
            Err(e) => {
                outcome.failed += 1;
                log(&format!("could not grant role to {did}: {e}"));
            }
        }
    }
    for member in &mut members {
        if let Some(next) = applied.remove(&member.did) {
            member.roles = next;
        }
    }
    Ok((outcome, members))
}

/// Grants the role to every listed member who lacks it. A failure on one member
/// is logged and counted, and the run carries on.
pub async fn reconcile(
    http: &reqwest::Client,
    session: &Session,
    space: &str,
    listed: &HashSet<String>,
    role_key: &str,
    log: &impl Fn(&str),
) -> Result<Outcome> {
    Ok(
        reconcile_members(http, session, space, listed, role_key, log)
            .await?
            .0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_roles_are_added_once_and_only_when_missing() {
        let current = vec!["a".to_string()];
        assert_eq!(
            roles_after_join(&current, &["b".into(), "a".into()]),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(roles_after_join(&current, &["a".into()]), None);
        assert_eq!(roles_after_join(&current, &[]), None);
    }

    fn role(rkey: &str, name: &str) -> Role {
        Role {
            rkey: rkey.into(),
            name: name.into(),
            default: false,
            permissions: vec![],
            position: 0,
            protected: false,
        }
    }

    #[test]
    fn finds_exact_name_and_refuses_missing_or_duplicate() {
        let roles = vec![role("3aaa", "Members"), role("3bbb", "Supporter")];
        assert_eq!(find_role_key(&roles, "Supporter").unwrap(), "3bbb");
        assert!(find_role_key(&roles, "supporter").is_err());
        let dup = [roles.clone(), vec![role("3ccc", "Supporter")]].concat();
        assert!(find_role_key(&dup, "Supporter").is_err());
    }

    #[test]
    fn grant_keeps_existing_roles_and_skips_held_ones() {
        assert_eq!(
            roles_after_grant(&["3aaa".into()], "3bbb"),
            Some(vec!["3aaa".into(), "3bbb".into()])
        );
        assert_eq!(
            roles_after_grant(&["3aaa".into(), "3bbb".into()], "3bbb"),
            None
        );
    }

    #[test]
    fn plans_only_listed_members_missing_the_role() {
        let members = vec![
            Member {
                did: "did:plc:a".into(),
                roles: vec![],
            },
            Member {
                did: "did:plc:b".into(),
                roles: vec!["3bbb".into()],
            },
            Member {
                did: "did:plc:c".into(),
                roles: vec![],
            },
        ];
        let listed: HashSet<String> = ["did:plc:a".to_string(), "did:plc:b".to_string()].into();
        let plan = plan_grants(&members, &listed, "3bbb");
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].0.did, "did:plc:a");
        assert_eq!(plan[0].1, vec!["3bbb".to_string()]);
    }

    #[test]
    fn parses_invite_links() {
        let (did, code) =
            colibri::parse_invite("https://colibri.social/invite/did:plc:abc/smMRczbHs3").unwrap();
        assert_eq!((did.as_str(), code.as_str()), ("did:plc:abc", "smMRczbHs3"));
        assert!(colibri::parse_invite("https://colibri.social/nope").is_err());
    }

    fn member(did: &str, roles: &[&str]) -> Member {
        Member {
            did: did.into(),
            roles: roles.iter().map(|r| r.to_string()).collect(),
        }
    }

    fn owner(position: i64) -> Role {
        Role {
            rkey: "3ccc".into(),
            name: "Owner".into(),
            default: false,
            permissions: vec!["role.manage".into()],
            position,
            protected: false,
        }
    }

    fn ranked(rkey: &str, name: &str, position: i64, default: bool) -> Role {
        Role {
            rkey: rkey.into(),
            name: name.into(),
            default,
            permissions: vec![],
            position,
            protected: false,
        }
    }

    #[test]
    fn bulk_add_skips_members_who_have_the_role_and_respects_the_limit() {
        let roles = vec![
            ranked("3aaa", "Members", 0, true),
            ranked("3bbb", "Supporter", 5, false),
        ];
        let members = vec![
            member("did:plc:a", &["3aaa"]),
            member("did:plc:b", &["3aaa", "3bbb"]),
            member("did:plc:c", &["3aaa"]),
            member("did:plc:d", &["3aaa"]),
        ];
        let caller = vec!["3ccc".to_string()];
        let all: Vec<Role> = [roles.clone(), vec![owner(99)]].concat();
        let plan = plan_bulk(
            &members,
            &all,
            &caller,
            &roles[1],
            BulkAction::Add,
            None,
            Some(2),
        );
        assert_eq!(plan.already, 1);
        assert_eq!(plan.changes.len(), 2);
        assert_eq!(plan.past_limit, 1);
        assert_eq!(
            plan.changes[0].1,
            vec!["3aaa".to_string(), "3bbb".to_string()]
        );
    }

    #[test]
    fn bulk_filters_by_held_role_and_blocks_members_above_the_caller() {
        let supporter = ranked("3bbb", "Supporter", 5, false);
        let admin = ranked("3eee", "Admin", 70, false);
        let all = vec![
            ranked("3aaa", "Members", 0, true),
            supporter.clone(),
            owner(60),
            admin,
        ];
        let members = vec![
            member("did:plc:a", &["3aaa"]),
            member("did:plc:b", &["3aaa", "3bbb"]),
            member("did:plc:x", &["3aaa", "3bbb", "3eee"]),
        ];
        let caller = vec!["3ccc".to_string()];
        let filtered = plan_bulk(
            &members,
            &all,
            &caller,
            &supporter,
            BulkAction::Remove,
            Some("3bbb"),
            None,
        );
        assert_eq!(filtered.changes.len(), 1);
        assert_eq!(filtered.changes[0].0.did, "did:plc:b");
        assert_eq!(filtered.changes[0].1, vec!["3aaa".to_string()]);
        assert_eq!(
            filtered.blocked, 1,
            "a member above the caller must be skipped, not changed"
        );
        let unfiltered = plan_bulk(
            &members,
            &all,
            &caller,
            &supporter,
            BulkAction::Remove,
            None,
            None,
        );
        assert_eq!(unfiltered.already, 1);
        assert_eq!(unfiltered.blocked, 1);
    }
}
