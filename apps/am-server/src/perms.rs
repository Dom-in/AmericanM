//! Permissions: principals belong to groups, groups are granted dotted
//! permission names. A grant covers itself and everything below it
//! (`command` covers `command.kick`). The console has every permission.
//!
//! A principal can also be granted permissions directly: they are kept as
//! a group with the principal's own name (`key:...`, `resource.<name>`).
//!
//! The console's `add_ace`, `remove_ace`, `add_principal` and
//! `remove_principal` (FiveM's names) change the permissions while the
//! server runs; they last until it stops. Only grants exist: there is no
//! `deny`.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use crate::config::Permissions;

/// The server's permissions, shared with the scripts.
pub type SharedPermissions = Arc<RwLock<Permissions>>;

pub fn allowed(p: &Permissions, principal: Option<&str>, permission: &str) -> bool {
    let Some(principal) = principal else {
        return true;
    };
    let groups = p.principals.get(principal).into_iter().flatten();
    std::iter::once(principal)
        .chain(groups.map(String::as_str))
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

/// Who an ACE line names.
#[derive(Debug, PartialEq)]
enum Subject {
    Group(String),
    Principal(String),
}

/// `group.admin` is the group `admin`; `identifier.key:ab` and `key:ab`
/// are a player; `resource.chat` is a resource.
fn subject(s: &str) -> Result<Subject, String> {
    if let Some(g) = s.strip_prefix("group.").filter(|g| !g.is_empty()) {
        return Ok(Subject::Group(g.into()));
    }
    let p = s.strip_prefix("identifier.").unwrap_or(s);
    let ok = p.starts_with("key:") && p.len() > 4
        || p.strip_prefix("resource.").is_some_and(|r| !r.is_empty());
    if ok {
        Ok(Subject::Principal(p.into()))
    } else {
        Err(format!(
            "{s:?}: use group.<name>, identifier.key:<hex>, key:<hex> or resource.<name>"
        ))
    }
}

fn add_to(m: &mut BTreeMap<String, Vec<String>>, k: &str, v: &str) {
    let list = m.entry(k.to_owned()).or_default();
    if !list.iter().any(|x| x == v) {
        list.push(v.to_owned());
    }
}

fn remove_from(m: &mut BTreeMap<String, Vec<String>>, k: &str, v: &str) -> bool {
    let Some(list) = m.get_mut(k) else {
        return false;
    };
    let before = list.len();
    list.retain(|x| x != v);
    let removed = list.len() != before;
    if list.is_empty() {
        m.remove(k);
    }
    removed
}

fn ace(
    p: &mut Permissions,
    cmd: &str,
    who: &str,
    perm: &str,
    mode: &str,
) -> Result<String, String> {
    if who.is_empty() || perm.is_empty() {
        return Err(format!(
            "usage: {cmd} <group.name|principal> <permission> allow"
        ));
    }
    match mode.to_ascii_lowercase().as_str() {
        "allow" | "" => {}
        "deny" => {
            return Err(
                "deny is not supported: permissions here only grant; remove the grant instead"
                    .into(),
            );
        }
        other => return Err(format!("{other:?}: allow or deny")),
    }
    let key = match subject(who)? {
        Subject::Group(g) | Subject::Principal(g) => g,
    };
    if cmd == "add_ace" {
        add_to(&mut p.groups, &key, perm);
        Ok(format!("{who} may {perm}"))
    } else if remove_from(&mut p.groups, &key, perm) {
        Ok(format!("{who} no longer may {perm}"))
    } else {
        Err(format!("{who} has no grant {perm}"))
    }
}

fn principal(p: &mut Permissions, cmd: &str, child: &str, parent: &str) -> Result<String, String> {
    if child.is_empty() || parent.is_empty() {
        return Err(format!("usage: {cmd} <principal> group.<name>"));
    }
    let Subject::Principal(child_key) = subject(child)? else {
        return Err("groups inside groups are not supported; name a player or a resource".into());
    };
    let Subject::Group(group) = subject(parent)? else {
        return Err(format!("{parent:?}: the second name must be group.<name>"));
    };
    if cmd == "add_principal" {
        add_to(&mut p.principals, &child_key, &group);
        Ok(format!("{child} is in {parent}"))
    } else if remove_from(&mut p.principals, &child_key, &group) {
        Ok(format!("{child} left {parent}"))
    } else {
        Err(format!("{child} is not in {parent}"))
    }
}

/// Runs one of the permission console commands; `None` when `cmd` is not
/// one of them. The text says what happened.
pub fn console(p: &mut Permissions, cmd: &str, args: &[String]) -> Option<Result<String, String>> {
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
    match cmd {
        "add_ace" | "remove_ace" => Some(ace(p, cmd, arg(0), arg(1), arg(2))),
        "add_principal" | "remove_principal" => Some(principal(p, cmd, arg(0), arg(1))),
        _ => None,
    }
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

    fn run(p: &mut Permissions, line: &str) -> Result<String, String> {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        console(p, &words[0], &words[1..]).unwrap()
    }

    #[test]
    fn console_lines_grant_and_take_back() {
        let mut p = Permissions::default();
        let p = &mut p;
        run(p, "add_ace group.mod command.kick allow").unwrap();
        run(p, "add_ace group.mod command.kick allow").unwrap();
        run(p, "add_principal identifier.key:ab group.mod").unwrap();
        run(p, "add_ace resource.jobs bank.pay allow").unwrap();
        run(p, "add_ace key:cd vip").unwrap();
        assert!(run(p, "add_ace group.mod command deny").is_err());
        assert!(run(p, "add_ace license:xyz command allow").is_err());
        assert!(run(p, "add_principal group.mod group.admin").is_err());
        assert!(run(p, "add_principal key:ab admin").is_err());
        assert!(run(p, "add_ace group.mod").is_err());
        assert_eq!(p.groups["mod"], ["command.kick"]);
        assert!(allowed(p, Some("key:ab"), "command.kick"));
        assert!(!allowed(p, Some("key:ab"), "command.ban"));
        assert!(allowed(p, Some("resource.jobs"), "bank.pay.all"));
        assert!(allowed(p, Some("key:cd"), "vip"));
        run(p, "remove_principal key:ab group.mod").unwrap();
        run(p, "remove_ace resource.jobs bank.pay").unwrap();
        assert!(run(p, "remove_ace resource.jobs bank.pay").is_err());
        assert!(!allowed(p, Some("key:ab"), "command.kick"));
        assert!(!allowed(p, Some("resource.jobs"), "bank.pay"));
        assert!(!p.principals.contains_key("key:ab"));
        assert!(console(p, "status", &[]).is_none());
    }
}
