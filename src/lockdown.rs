//! Channel lockdown planning: a lockdown adds a channel permission override
//! denying `message.send` to the space's default role, keeping every other
//! override and permission untouched.

use crate::colibri::PermissionOverride;

pub const SEND_PERMISSION: &str = "message.send";

/// The overrides after locking `default_role` out of posting in the channel.
pub fn lock(current: &[PermissionOverride], default_role: &str) -> Vec<PermissionOverride> {
    apply(current, default_role, true)
}

/// The overrides after lifting the posting restriction from `default_role`.
pub fn unlock(current: &[PermissionOverride], default_role: &str) -> Vec<PermissionOverride> {
    apply(current, default_role, false)
}

fn apply(
    current: &[PermissionOverride],
    default_role: &str,
    lock: bool,
) -> Vec<PermissionOverride> {
    let mut overrides = current.to_vec();
    let position = overrides
        .iter()
        .position(|o| o.role.as_deref() == Some(default_role));
    let mut entry = match position {
        Some(index) => overrides.remove(index),
        None => PermissionOverride::default(),
    };
    entry.role = Some(default_role.to_string());
    entry.member = None;

    if lock {
        entry
            .allow
            .retain(|permission| permission != SEND_PERMISSION);
        if !entry
            .deny
            .iter()
            .any(|permission| permission == SEND_PERMISSION)
        {
            entry.deny.push(SEND_PERMISSION.to_string());
        }
    } else {
        entry
            .deny
            .retain(|permission| permission != SEND_PERMISSION);
    }

    if !entry.allow.is_empty() || !entry.deny.is_empty() {
        match position {
            Some(index) => overrides.insert(index, entry),
            None => overrides.push(entry),
        }
    }
    overrides
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role_override(role: &str, allow: &[&str], deny: &[&str]) -> PermissionOverride {
        PermissionOverride {
            role: Some(role.into()),
            member: None,
            allow: allow.iter().map(|s| s.to_string()).collect(),
            deny: deny.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn member_override(member: &str, allow: &[&str], deny: &[&str]) -> PermissionOverride {
        PermissionOverride {
            role: None,
            member: Some(member.into()),
            allow: allow.iter().map(|s| s.to_string()).collect(),
            deny: deny.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn lock_denies_send_for_the_default_role_and_keeps_other_overrides() {
        let existing = vec![
            role_override("mods", &["channel.view"], &[]),
            member_override("did:plc:helper", &[], &["message.attach"]),
        ];
        let next = lock(&existing, "member");
        assert_eq!(next.len(), 3);
        assert_eq!(next[0], existing[0]);
        assert_eq!(next[1], existing[1]);
        assert_eq!(next[2], role_override("member", &[], &[SEND_PERMISSION]));
    }

    #[test]
    fn lock_moves_send_out_of_allow_and_keeps_other_permissions() {
        let existing = vec![role_override(
            "member",
            &["message.send", "channel.view"],
            &["message.react"],
        )];
        let next = lock(&existing, "member");
        assert_eq!(
            next,
            vec![role_override(
                "member",
                &["channel.view"],
                &["message.react", SEND_PERMISSION]
            )]
        );
    }

    #[test]
    fn unlock_removes_only_the_send_deny_and_drops_an_empty_override() {
        let locked = vec![
            role_override("member", &[], &[SEND_PERMISSION]),
            role_override("mods", &["channel.view"], &[]),
        ];
        let next = unlock(&locked, "member");
        assert_eq!(next, vec![role_override("mods", &["channel.view"], &[])]);

        let locked_with_more = vec![role_override(
            "member",
            &["channel.view"],
            &[SEND_PERMISSION, "message.attach"],
        )];
        let next = unlock(&locked_with_more, "member");
        assert_eq!(
            next,
            vec![role_override(
                "member",
                &["channel.view"],
                &["message.attach"]
            )]
        );
    }

    #[test]
    fn unlock_is_a_no_op_when_the_channel_is_not_locked() {
        let existing = vec![role_override("mods", &["channel.view"], &[])];
        assert_eq!(unlock(&existing, "member"), existing);
        let locked = lock(&existing, "member");
        assert_eq!(
            lock(&locked, "member"),
            locked,
            "locking twice changes nothing"
        );
        assert_eq!(unlock(&locked, "member"), existing);
    }
}
