//! Permissions: principals belong to groups, groups are granted dotted
//! permission names. A grant covers itself and everything below it
//! (`command` covers `command.kick`). The console has every permission.

use crate::config::Permissions;

pub fn allowed(p: &Permissions, principal: Option<&str>, permission: &str) -> bool {
    let Some(principal) = principal else {
        return true;
    };
    let Some(groups) = p.principals.get(principal) else {
        return false;
    };
    groups
        .iter()
        .filter_map(|g| p.groups.get(g))
        .flatten()
        .any(|grant| covers(grant, permission))
}

fn covers(grant: &str, permission: &str) -> bool {
    grant == permission
        || permission
            .strip_prefix(grant)
            .is_some_and(|rest| rest.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_cover_their_subtree_only() {
        let mut p = Permissions::default();
        p.principals.insert("key:a".into(), vec!["admin".into()]);
        p.principals.insert("key:m".into(), vec!["mod".into()]);
        p.groups.insert("admin".into(), vec!["command".into()]);
        p.groups.insert("mod".into(), vec!["command.kick".into()]);
        assert!(allowed(&p, Some("key:a"), "command.ban"));
        assert!(allowed(&p, Some("key:m"), "command.kick"));
        assert!(!allowed(&p, Some("key:m"), "command.ban"));
        assert!(!allowed(&p, Some("key:m"), "command.kickall"));
        assert!(!allowed(&p, Some("key:x"), "command.kick"));
        assert!(allowed(&p, None, "anything"));
    }
}
