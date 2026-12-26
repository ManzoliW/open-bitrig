//! What the hub and the machines that join it share: who may use a machine,
//! invite codes, the hub's database and a joined machine's membership. See
//! docs/decisions/025-hub-and-organizations.md.

use rig_proto::hub::{Access, Sharing};

pub mod code;
pub mod db;
pub mod membership;

/// Whether `member` may run code on a machine of `owner`. The hub and the
/// machine both ask this, each with what it knows itself.
pub fn access(sharing: Sharing, owner: &str, allowed: &[String], member: &str) -> Access {
    if member == owner {
        return Access::Allowed;
    }
    match sharing {
        Sharing::Private => Access::Refused,
        Sharing::Ask if allowed.iter().any(|m| m == member) => Access::Allowed,
        Sharing::Ask => Access::Ask,
        Sharing::Org => Access::Allowed,
    }
}

/// Longest name kept for a member, a machine or an organization.
const NAME_LEN: usize = 60;

/// A name another person will read in a terminal or a page: no control
/// characters (terminal escapes) and nothing that reorders or hides text.
/// `None` when nothing is left.
pub fn clean_name(name: &str) -> Option<String> {
    let clean: String = name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .take(NAME_LEN)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_decides_who_may_use_a_machine() {
        let allowed = ["u-2".to_owned()];
        for sharing in [Sharing::Private, Sharing::Ask, Sharing::Org] {
            assert_eq!(access(sharing, "u-1", &[], "u-1"), Access::Allowed);
        }
        assert_eq!(
            access(Sharing::Private, "u-1", &allowed, "u-2"),
            Access::Refused
        );
        assert_eq!(
            access(Sharing::Ask, "u-1", &allowed, "u-2"),
            Access::Allowed
        );
        assert_eq!(access(Sharing::Ask, "u-1", &allowed, "u-3"), Access::Ask);
        assert_eq!(access(Sharing::Org, "u-1", &[], "u-3"), Access::Allowed);
    }

    #[test]
    fn names_cannot_carry_escapes() {
        assert_eq!(
            clean_name(" Ana\u{1b}[2J\u{202e} "),
            Some("Ana[2J".to_owned())
        );
        assert_eq!(clean_name("\u{200b}\n"), None);
        assert_eq!(clean_name(&"x".repeat(500)).unwrap().len(), NAME_LEN);
    }
}
