//! ロールの判定（docs/design.md 9.2）。
//!
//! 操作主体は `user:<id>`（人）、`agent:<id>`（AI）、`ci:<id>`（CI）で表し、
//! `roles.toml` の `[[assign]]` の `principal`（`*` を使える）と照合する。
//! 割り当てが 1 つも無いプロジェクトでは、ロールによる制限はしない（P0 からの移行のため）。

use crate::audit::{Actor, ActorKind};
use crate::model::RolesFile;

pub fn principal(actor: &Actor) -> String {
    let kind = match actor.kind {
        ActorKind::Human => "user",
        ActorKind::Agent => "agent",
        ActorKind::Ci => "ci",
    };
    format!("{kind}:{}", actor.id)
}

/// `*` だけを使うワイルドカード一致（大文字小文字は区別しない）。
fn matches(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.to_ascii_lowercase(), text.to_ascii_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let mut rest = t.as_str();
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(part) else { return false };
            rest = r;
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            match rest.find(part) {
                Some(pos) => rest = &rest[pos + part.len()..],
                None => return false,
            }
        }
    }
    true
}

/// 操作主体のロール。
pub fn roles_of(roles: &RolesFile, actor: &Actor) -> Vec<String> {
    let p = principal(actor);
    let mut out: Vec<String> = Vec::new();
    for a in roles.assign.iter().filter(|a| matches(&a.principal, &p)) {
        for r in &a.roles {
            if !out.contains(r) {
                out.push(r.clone());
            }
        }
    }
    out
}

/// いずれかのロールを持つか。割り当てが無いプロジェクトでは常に true。
pub fn has_any(roles: &RolesFile, actor: &Actor, wanted: &[String]) -> bool {
    if roles.assign.is_empty() || wanted.is_empty() {
        return true;
    }
    let mine = roles_of(roles, actor);
    wanted.iter().any(|w| mine.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RoleAssign;

    #[test]
    fn matches_principals() {
        let roles = RolesFile {
            assign: vec![
                RoleAssign { principal: "agent:*".into(), roles: vec!["reader".into(), "proposer".into()] },
                RoleAssign { principal: "user:alice".into(), roles: vec!["approver".into()] },
                RoleAssign { principal: "user:*".into(), roles: vec!["reader".into()] },
            ],
        };
        let ai = Actor { kind: ActorKind::Agent, id: "claude".into() };
        let alice = Actor { kind: ActorKind::Human, id: "Alice".into() };
        let bob = Actor { kind: ActorKind::Human, id: "bob".into() };
        assert_eq!(roles_of(&roles, &ai), ["reader", "proposer"]);
        assert_eq!(roles_of(&roles, &alice), ["approver", "reader"]);
        assert!(has_any(&roles, &alice, &["approver".into()]));
        assert!(!has_any(&roles, &bob, &["approver".into()]));
        assert!(!has_any(&roles, &ai, &["approver".into()]));
        assert!(has_any(&RolesFile::default(), &bob, &["approver".into()]), "割り当てが無ければ制限しない");
        assert!(matches("a*b*c", "aXbYc") && !matches("a*b", "aXc") && matches("*", ""));
    }
}
