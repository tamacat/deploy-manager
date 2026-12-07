//! VEX（脆弱性の影響有無の判断。OpenVEX）を読み、Finding に当てはめる（docs/design.md 8.1）。
//!
//! 判断は `systems/<system>/vex/*.json` に置く。1 つの判断（statement）が効く範囲は次のどれか。
//! - システム全体（`products` が無い、または系列を含まない product）
//! - 系列（product の `@id` が `urn:deploy-manager:<project>:<system>:line:<line>`）
//! - 系列やシステムの中の 1 つの部品（product の `subcomponents` の `@id`。purl なら版を除いて比べる）
//!
//! 1 つの Finding に複数の判断が当てはまるときは、範囲の狭いもの（系列 > システム、部品の指定あり > なし）、
//! 同じ広さなら新しいもの（timestamp、同じならファイルの後ろのもの）を使う。後から affected と記録し直せば、
//! 前の not_affected は効かなくなる。

use dm_core::finding::{ComponentRef, Finding};
use dm_core::project::App;
use dm_core::{Error, Result};
use serde::Serialize;
use serde_json::Value;
use std::fs;

/// Finding を「対応しなくてよい」とする状態
pub const RESOLVING: [&str; 2] = ["not_affected", "fixed"];

/// 1 つの判断（statement の product ごとに 1 つ）。
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Statement {
    /// 脆弱性の ID（name・@id・aliases）
    pub ids: Vec<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub justification: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    pub timestamp: String,
    /// 系列（None ならシステム全体）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// 部品（purl なら版を除いたもの。None なら部品を問わない）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// 読んだファイル（`vex/openvex.json` など、システムのディレクトリからの相対パス）
    pub file: String,
    #[serde(skip)]
    order: usize,
}

impl Statement {
    /// Finding を「対応しなくてよい」とするか
    pub fn resolves(&self) -> bool {
        RESOLVING.contains(&self.status.as_str())
    }

    /// 範囲の狭さ（大きいほど狭い）
    fn specificity(&self) -> u8 {
        u8::from(self.line.is_some()) * 2 + u8::from(self.component.is_some())
    }

    fn matches(&self, f: &Finding) -> bool {
        let Some(v) = &f.vulnerability else { return false };
        let hit = std::iter::once(&v.id).chain(&v.aliases).any(|id| self.ids.iter().any(|x| x == id));
        hit && self.line.as_ref().is_none_or(|l| f.line.as_ref() == Some(l))
            && self.component.as_ref().is_none_or(|c| component_matches(c, &f.component))
    }
}

/// システムの VEX の判断の一覧。
#[derive(Debug, Default, Clone)]
pub struct Vex {
    pub statements: Vec<Statement>,
}

impl Vex {
    /// `systems/<system>/vex/*.json` を読む（無ければ空）。
    pub fn load(app: &App) -> Result<Vex> {
        let dir = app.dir.join("vex");
        let mut out = Vex::default();
        if !dir.is_dir() {
            return Ok(out);
        }
        let mut files: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| Error::io_at(&dir, e))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        files.sort();
        for path in files {
            let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
            let doc: Value =
                serde_json::from_str(&text).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
            let name = format!("vex/{}", path.file_name().unwrap_or_default().to_string_lossy());
            out.extend(&doc, &name);
        }
        Ok(out)
    }

    /// OpenVEX の文書から判断を読み足す。
    pub fn extend(&mut self, doc: &Value, file: &str) {
        let doc_time = doc.get("timestamp").and_then(Value::as_str).unwrap_or("");
        for st in doc.get("statements").and_then(Value::as_array).into_iter().flatten() {
            let Some(v) = st.get("vulnerability") else { continue };
            let mut ids: Vec<String> = ["name", "@id"]
                .iter()
                .filter_map(|k| v.get(*k).and_then(Value::as_str))
                .chain(v.get("aliases").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str))
                .map(str::to_string)
                .collect();
            ids.sort();
            ids.dedup();
            let Some(status) = st.get("status").and_then(Value::as_str) else { continue };
            if ids.is_empty() {
                continue;
            }
            let s = |k: &str| st.get(k).and_then(Value::as_str).map(str::to_string);
            let base = Statement {
                ids,
                status: status.to_string(),
                justification: s("justification"),
                statement: s("impact_statement").or_else(|| s("status_notes")),
                timestamp: s("timestamp").unwrap_or_else(|| doc_time.to_string()),
                line: None,
                component: None,
                file: file.to_string(),
                order: 0,
            };
            let products: Vec<&Value> = st.get("products").and_then(Value::as_array).into_iter().flatten().collect();
            let mut scopes: Vec<(Option<String>, Option<String>)> = Vec::new();
            for p in &products {
                let line = p.get("@id").and_then(Value::as_str).and_then(line_of_product);
                let subs: Vec<String> = p
                    .get("subcomponents")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.get("@id").and_then(Value::as_str))
                    .map(normalize_component)
                    .collect();
                if subs.is_empty() {
                    scopes.push((line, None));
                } else {
                    scopes.extend(subs.into_iter().map(|c| (line.clone(), Some(c))));
                }
            }
            if scopes.is_empty() {
                scopes.push((None, None));
            }
            for (line, component) in scopes {
                let order = self.statements.len();
                self.statements.push(Statement { line, component, order, ..base.clone() });
            }
        }
    }

    /// Finding に当てはまる判断（範囲の狭いもの、同じなら新しいもの）。
    pub fn decide(&self, f: &Finding) -> Option<&Statement> {
        self.statements.iter().filter(|s| s.matches(f)).max_by(|a, b| {
            a.specificity()
                .cmp(&b.specificity())
                .then_with(|| a.timestamp.cmp(&b.timestamp))
                .then_with(|| a.order.cmp(&b.order))
        })
    }

    /// Finding を「対応しなくてよい」とするか
    pub fn resolves(&self, f: &Finding) -> bool {
        self.decide(f).is_some_and(Statement::resolves)
    }

    /// 系列・部品を問わない（システム全体の）判断で「対応しなくてよい」とした脆弱性 ID。
    /// 系列の分からないもの（イメージのスキャン）に使う。
    pub fn system_wide_resolved(&self) -> Vec<String> {
        let mut latest: std::collections::BTreeMap<&str, &Statement> = std::collections::BTreeMap::new();
        for s in self.statements.iter().filter(|s| s.line.is_none() && s.component.is_none()) {
            for id in &s.ids {
                let e = latest.entry(id.as_str()).or_insert(s);
                if (s.timestamp.as_str(), s.order) >= (e.timestamp.as_str(), e.order) {
                    *e = s;
                }
            }
        }
        latest.into_iter().filter(|(_, s)| s.resolves()).map(|(id, _)| id.to_string()).collect()
    }
}

/// 系列の product の `@id`（`urn:deploy-manager:<project>:<system>:line:<line>`）
pub fn product_id(project: &str, system: &str, line: Option<&str>) -> String {
    match line {
        Some(l) => format!("urn:deploy-manager:{project}:{system}:line:{l}"),
        None => format!("urn:deploy-manager:{project}:{system}"),
    }
}

fn line_of_product(id: &str) -> Option<String> {
    id.strip_prefix("urn:deploy-manager:")?.rsplit_once(":line:").map(|(_, l)| l.to_string()).filter(|l| !l.is_empty())
}

/// 部品の識別子をそろえる（purl は版・qualifier・subpath を除く）。
pub fn normalize_component(id: &str) -> String {
    let id = id.trim();
    if let Some(rest) = id.strip_prefix("pkg:") {
        let end = rest.find(['@', '?', '#']).unwrap_or(rest.len());
        return format!("pkg:{}", &rest[..end]);
    }
    id.to_string()
}

/// Finding の部品を VEX で指すときの識別子（purl があれば版を除いた purl、無ければ表示名）。
pub fn component_id(c: &ComponentRef) -> String {
    match &c.purl {
        Some(p) if p.starts_with("pkg:") => normalize_component(p),
        _ => c.display_name(),
    }
}

fn component_matches(want: &str, c: &ComponentRef) -> bool {
    want == component_id(c) || want == c.display_name() || want == c.name
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_core::finding::{FindingKind, Severity, VulnRef};
    use serde_json::json;

    fn finding(line: &str, purl: &str, id: &str, aliases: &[&str]) -> Finding {
        Finding {
            id: format!("F-{line}-{id}"),
            kind: FindingKind::Vulnerability,
            severity: Severity::High,
            priority: 0,
            title: String::new(),
            project: "p".into(),
            app: "agent".into(),
            repo: "r".into(),
            line: Some(line.into()),
            source: "go.mod".into(),
            component: ComponentRef {
                ecosystem: "golang".into(),
                group: Some("github.com/example".into()),
                name: "dbdriver".into(),
                version: Some("v4.0.0".into()),
                purl: Some(purl.into()),
                direct: Some(true),
                scope: None,
                optional: false,
            },
            vulnerability: Some(VulnRef {
                id: id.into(),
                aliases: aliases.iter().map(|s| s.to_string()).collect(),
                summary: None,
                cvss: None,
                kev: false,
                epss: None,
                fixed_versions: vec![],
                url: None,
            }),
            fix: None,
            latest: None,
            update_kind: None,
            detected_by: String::new(),
            detected_at: String::new(),
        }
    }

    #[test]
    fn line_and_component_scoped_statements() {
        let mut vex = Vex::default();
        vex.extend(
            &json!({ "statements": [
                { "vulnerability": { "name": "CVE-1" }, "status": "not_affected", "justification": "vulnerable_code_not_present",
                  "timestamp": "2026-12-01T00:00:00Z",
                  "products": [{ "@id": "urn:deploy-manager:p:agent:line:1.0",
                                 "subcomponents": [{ "@id": "pkg:golang/github.com/example/dbdriver/v4@v4.0.0" }] }] },
                { "vulnerability": { "name": "CVE-2" }, "status": "not_affected", "impact_statement": "old form",
                  "timestamp": "2026-11-01T00:00:00Z" },
            ]}),
            "vex/openvex.json",
        );
        let purl = "pkg:golang/github.com/example/dbdriver/v4@v4.0.0";
        // 系列と部品が合うものだけ
        assert!(vex.resolves(&finding("1.0", purl, "GO-1", &["CVE-1"])));
        assert!(!vex.resolves(&finding("2.0", purl, "GO-1", &["CVE-1"])), "ほかの系列には効かない");
        assert!(!vex.resolves(&finding("1.0", "pkg:golang/github.com/example/wire/v2@v2.0.0", "GO-1", &["CVE-1"])));
        // 版が変わっても同じ部品
        assert!(vex.resolves(&finding("1.0", "pkg:golang/github.com/example/dbdriver/v4@v4.0.1", "GO-1", &["CVE-1"])));
        // products の無い古い形はシステム全体
        assert!(vex.resolves(&finding("2.0", purl, "CVE-2", &[])));
        assert_eq!(vex.system_wide_resolved(), vec!["CVE-2".to_string()]);
        let s = vex.decide(&finding("1.0", purl, "GO-1", &["CVE-1"])).unwrap();
        assert_eq!(s.line.as_deref(), Some("1.0"));
        assert_eq!(s.component.as_deref(), Some("pkg:golang/github.com/example/dbdriver/v4"));
    }

    #[test]
    fn narrower_then_newer_statement_wins() {
        let mut vex = Vex::default();
        vex.extend(
            &json!({ "statements": [
                { "vulnerability": { "name": "CVE-1" }, "status": "affected", "timestamp": "2026-12-05T00:00:00Z" },
                { "vulnerability": { "name": "CVE-1" }, "status": "not_affected", "justification": "component_not_present",
                  "timestamp": "2026-12-01T00:00:00Z", "products": [{ "@id": "urn:deploy-manager:p:agent:line:1.0" }] },
                { "vulnerability": { "name": "CVE-3" }, "status": "not_affected", "justification": "component_not_present",
                  "timestamp": "2026-12-01T00:00:00Z" },
                { "vulnerability": { "name": "CVE-3" }, "status": "affected", "timestamp": "2026-12-02T00:00:00Z" },
            ]}),
            "vex/openvex.json",
        );
        let purl = "pkg:golang/x@1";
        // 系列の判断はシステム全体の判断より強い（新しさに関係なく）
        assert!(vex.resolves(&finding("1.0", purl, "CVE-1", &[])));
        assert!(!vex.resolves(&finding("2.0", purl, "CVE-1", &[])));
        // 同じ広さなら新しいもの（affected に戻した）
        assert!(!vex.resolves(&finding("1.0", purl, "CVE-3", &[])));
        assert_eq!(vex.decide(&finding("1.0", purl, "CVE-3", &[])).unwrap().status, "affected");
        assert!(vex.system_wide_resolved().is_empty());
    }

    #[test]
    fn product_ids_round_trip() {
        assert_eq!(line_of_product(&product_id("p", "agent", Some("1.0"))).as_deref(), Some("1.0"));
        assert_eq!(line_of_product(&product_id("p", "line", Some("1.0"))).as_deref(), Some("1.0"));
        assert_eq!(line_of_product(&product_id("p", "agent", None)), None);
        assert_eq!(line_of_product("pkg:oci/agent"), None);
        assert_eq!(normalize_component("pkg:npm/%40a/b@1.0?x=1#y"), "pkg:npm/%40a/b");
        assert_eq!(normalize_component("org.example:lib"), "org.example:lib");
    }
}
