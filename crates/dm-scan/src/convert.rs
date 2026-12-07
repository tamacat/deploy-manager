//! software-update-checker-cli の JSON（`--format json`）を Finding に変換する。
//!
//! CLI の出力形式に依存するのはこのファイルだけにする（docs/adr/0006）。
//! 将来の項目追加に耐えるよう、型付きの構造体ではなく `serde_json::Value` から必要な項目だけを読む。
//! 確認済みの版: 0.3.2（`tests/fixtures/suc-0.3.2-npm.json`）。

use dm_core::finding::*;
use dm_core::id::stable_id;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 変換の文脈（どのプロジェクト・App・リポジトリ・入力ファイルの結果か）。
pub struct Context<'a> {
    pub project: &'a str,
    pub app: &'a str,
    pub repo: &'a str,
    pub source: &'a str,
    pub detected_at: &'a str,
    /// 系列（Finding に付ける）
    pub line: Option<&'a str>,
    /// ID に系列を含めるか（同じリポジトリに系列が 2 つ以上あるとき。1 つなら ID は今までどおり）
    pub line_in_id: bool,
}

/// 変換結果。
#[derive(Debug, Clone, Default)]
pub struct Converted {
    pub tool: String,
    pub components: usize,
    pub findings: Vec<Finding>,
    pub warnings: Vec<String>,
    /// 依存の一覧（SBOM の作成に使う）
    pub inventory: Vec<InventoryItem>,
}

/// SBOM に載せる依存 1 件。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct InventoryItem {
    pub component: ComponentRef,
    #[serde(default)]
    pub licenses: Vec<String>,
}

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn component(v: &Value) -> ComponentRef {
    ComponentRef {
        ecosystem: s(v, "ecosystem").unwrap_or_else(|| "other".into()),
        group: s(v, "group"),
        name: s(v, "name").unwrap_or_default(),
        version: s(v, "version"),
        purl: s(v, "purl"),
        direct: v.get("direct").and_then(Value::as_bool),
        scope: s(v, "scope"),
        optional: v.get("optional").and_then(Value::as_bool).unwrap_or(false),
    }
}

fn fix(v: Option<&Value>) -> Option<FixRef> {
    let v = v.filter(|v| v.is_object())?;
    let f = FixRef { in_series: s(v, "inSeries"), in_major: s(v, "inMajor"), minimum: s(v, "minimum") };
    (f != FixRef::default()).then_some(f)
}

fn component_key(c: &ComponentRef) -> String {
    c.purl.clone().unwrap_or_else(|| format!("{}@{}", c.display_name(), c.version.as_deref().unwrap_or("")))
}

fn label(c: &ComponentRef) -> String {
    match &c.version {
        Some(v) => format!("{} {v}", c.display_name()),
        None => c.display_name(),
    }
}

pub fn convert(doc: &Value, ctx: &Context) -> Result<Converted, String> {
    let tool_v = doc.get("tool").ok_or(
        dm_core::text!(
            "tool がありません（software-update-checker-cli の JSON ではないようです）",
            "No tool field (does not look like software-update-checker-cli JSON)"
        )
        .get(),
    )?;
    let tool = format!(
        "{}-cli {}",
        s(tool_v, "name").unwrap_or_else(|| "software-update-checker".into()),
        s(tool_v, "version").unwrap_or_else(|| "?".into())
    );
    let mut out = Converted { tool: tool.clone(), ..Default::default() };
    out.warnings = doc.get("input").map(|i| strings(i, "warnings")).unwrap_or_default();
    let components = doc.get("components").and_then(Value::as_array).cloned().unwrap_or_default();
    out.components = components.len();
    out.inventory = components
        .iter()
        .map(|c| InventoryItem {
            component: component(c),
            licenses: c.get("check").map(|ch| strings(ch, "licenses")).unwrap_or_default(),
        })
        .collect();

    let base = |kind: FindingKind,
                severity: Severity,
                kev: bool,
                epss: Option<f64>,
                title: String,
                c: ComponentRef,
                extra: &str| Finding {
        id: {
            let key = component_key(&c);
            let mut parts = vec![ctx.project, ctx.app, ctx.repo, ctx.source, kind.as_str(), key.as_str(), extra];
            if ctx.line_in_id
                && let Some(l) = ctx.line
            {
                parts.push(l);
            }
            stable_id("F", &parts)
        },
        kind,
        severity,
        // 成果物に入らない依存（test・provided・dev など）は、入るものの後ろに並べる。深刻度は変えない
        priority: priority(kind, severity, kev, epss) + if c.shipped() { 0 } else { NOT_SHIPPED_PRIORITY },
        title,
        project: ctx.project.into(),
        app: ctx.app.into(),
        repo: ctx.repo.into(),
        line: ctx.line.map(str::to_string),
        source: ctx.source.into(),
        component: c,
        vulnerability: None,
        fix: None,
        latest: None,
        update_kind: None,
        detected_by: tool.clone(),
        detected_at: ctx.detected_at.into(),
    };

    for f in doc.get("findings").and_then(Value::as_array).into_iter().flatten() {
        let c = component(f.get("component").unwrap_or(&Value::Null));
        match f.get("type").and_then(Value::as_str) {
            Some("vulnerability") => {
                let v = f.get("vulnerability").unwrap_or(&Value::Null);
                let id = s(v, "id").unwrap_or_default();
                let malicious = v.get("malicious").and_then(Value::as_bool).unwrap_or(false) || id.starts_with("MAL-");
                let kev = v.get("kev").is_some_and(|k| !k.is_null());
                let epss = v.get("epss").and_then(|e| e.get("score")).and_then(Value::as_f64);
                let (kind, severity) = if malicious {
                    (FindingKind::Malicious, Severity::Critical)
                } else {
                    (
                        FindingKind::Vulnerability,
                        s(v, "severity").and_then(|x| Severity::parse(&x)).unwrap_or(Severity::Unknown),
                    )
                };
                let vuln = VulnRef {
                    id: id.clone(),
                    aliases: strings(v, "aliases"),
                    summary: s(v, "summary"),
                    cvss: v.get("score").and_then(Value::as_f64),
                    kev,
                    epss,
                    fixed_versions: strings(v, "fixedVersions"),
                    url: s(v, "url"),
                };
                let mut title = format!("{} {}", label(&c), vuln.cve().unwrap_or(&id));
                if let Some(sum) = &vuln.summary {
                    title.push_str(&format!(": {sum}"));
                }
                let mut finding = base(kind, severity, kev, epss, title, c, &id);
                finding.vulnerability = Some(vuln);
                finding.fix = fix(f.get("fix"));
                out.findings.push(finding);
            }
            Some("eol") => {
                let product = s(f, "product").unwrap_or_default();
                let cycle = s(f, "cycle").unwrap_or_default();
                let since = f
                    .get("eolFrom")
                    .and_then(Value::as_str)
                    .map(|d| dm_core::tr!("（{d} から）", " (since {d})"))
                    .unwrap_or_default();
                let title = dm_core::tr!(
                    "{} はサポート終了: {product} {cycle}{since}",
                    "{} is end-of-life: {product} {cycle}{since}",
                    label(&c)
                );
                out.findings.push(base(
                    FindingKind::Eol,
                    Severity::Medium,
                    false,
                    None,
                    title,
                    c,
                    &format!("{product}/{cycle}"),
                ));
            }
            Some("deprecated") => {
                let reason = s(f, "reason").unwrap_or_default();
                let title = dm_core::tr!("{} は非推奨: {reason}", "{} is deprecated: {reason}", label(&c));
                out.findings.push(base(FindingKind::Deprecated, Severity::Low, false, None, title, c, ""));
            }
            Some(other) => out.warnings.push(dm_core::tr!(
                "未対応の finding の種類 {other:?} を無視しました",
                "Ignored an unsupported finding type {other:?}"
            )),
            None => out.warnings.push(
                dm_core::text!("type の無い finding を無視しました", "Ignored a finding without a type").get().into(),
            ),
        }
    }

    // 更新候補（直接依存のみ。判定できないものも含める）
    for comp in &components {
        let c = component(comp);
        if c.direct == Some(false) {
            continue;
        }
        let Some(version) = comp.get("check").and_then(|ch| ch.get("version")).filter(|v| v.is_object()) else {
            continue;
        };
        let kind = s(version, "updateKind").unwrap_or_default();
        if !matches!(kind.as_str(), "patch" | "minor" | "major") {
            continue;
        }
        let latest = match kind.as_str() {
            "patch" => s(version, "latestInMinor"),
            "minor" => s(version, "latestInMajor"),
            _ => s(version, "latest"),
        }
        .or_else(|| s(version, "latest"));
        let title = dm_core::tr!("{} → {}（{kind}）", "{} → {} ({kind})", label(&c), latest.as_deref().unwrap_or("?"));
        let mut finding = base(FindingKind::Outdated, Severity::Info, false, None, title, c, "");
        finding.latest = latest;
        finding.update_kind = Some(kind);
        out.findings.push(finding);
    }

    out.findings.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.title.cmp(&b.title)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Context<'static> {
        Context {
            project: "portal",
            app: "portal-web",
            repo: "web",
            source: "package-lock.json",
            detected_at: "2026-12-03T00:00:00Z",
            line: None,
            line_in_id: false,
        }
    }

    #[test]
    fn converts_recorded_output() {
        let doc: Value = serde_json::from_str(include_str!("../tests/fixtures/suc-0.3.2-npm.json")).unwrap();
        let out = convert(&doc, &ctx()).unwrap();
        assert_eq!(out.tool, "software-update-checker-cli 0.3.2");
        assert_eq!(out.components, 2);
        assert_eq!(out.inventory.len(), 2);
        assert_eq!(out.inventory[0].licenses, ["MIT"]);
        let vulns: Vec<&Finding> = out.findings.iter().filter(|f| f.kind == FindingKind::Vulnerability).collect();
        assert_eq!(vulns.len(), 7);
        // 先頭は critical の minimist（優先度順）
        let first = &out.findings[0];
        assert_eq!(first.component.name, "minimist");
        assert_eq!(first.severity, Severity::Critical);
        assert_eq!(first.vulnerability.as_ref().unwrap().cve(), Some("CVE-2021-44906"));
        assert_eq!(first.fix.as_ref().unwrap().minimum.as_deref(), Some("1.2.6"));
        assert!(first.title.starts_with("minimist 1.2.0 CVE-2021-44906"), "{}", first.title);
        // 更新候補は優先度が最も低い
        let outdated: Vec<&Finding> = out.findings.iter().filter(|f| f.kind == FindingKind::Outdated).collect();
        assert!(!outdated.is_empty());
        assert!(out.findings.last().unwrap().kind == FindingKind::Outdated);
        let lodash = outdated.iter().find(|f| f.component.name == "lodash").unwrap();
        assert_eq!(lodash.update_kind.as_deref(), Some("minor"));
        // ID は安定で、一意
        let again = convert(&doc, &ctx()).unwrap();
        assert_eq!(out.findings[0].id, again.findings[0].id);
        let ids: std::collections::BTreeSet<&str> = out.findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids.len(), out.findings.len());
    }

    #[test]
    fn keeps_scope_and_orders_unshipped_last() {
        let vuln = |name: &str, scope: Option<&str>, optional: bool| {
            serde_json::json!({"type": "vulnerability",
                "component": {"ecosystem": "maven", "group": "g", "name": name, "version": "1", "scope": scope, "optional": optional},
                "vulnerability": {"id": format!("GHSA-{name}"), "severity": "medium"}})
        };
        let doc = serde_json::json!({
            "tool": {"name": "software-update-checker", "version": "0.3.3"},
            "findings": [vuln("t", Some("test"), false), vuln("p", Some("provided"), false), vuln("o", Some("compile"), true), vuln("old", None, false)],
            "components": []
        });
        let out = convert(&doc, &ctx()).unwrap();
        let order: Vec<(&str, bool)> =
            out.findings.iter().map(|f| (f.component.name.as_str(), f.component.shipped())).collect();
        // 入る依存（optional・範囲の分からない古い形を含む）が先、test・provided は後ろ。深刻度は変えない
        assert_eq!(order, [("o", true), ("old", true), ("p", false), ("t", false)]);
        assert!(out.findings.iter().all(|f| f.severity == Severity::Medium));
        assert!(out.findings[0].component.optional);
        assert_eq!(out.findings[3].component.scope.as_deref(), Some("test"));
        assert!(out.findings[2].priority >= NOT_SHIPPED_PRIORITY);
    }

    #[test]
    fn handles_malicious_eol_and_unknown_types() {
        let doc = serde_json::json!({
            "tool": {"name": "software-update-checker", "version": "9.9.9"},
            "findings": [
                {"type": "vulnerability", "component": {"ecosystem": "npm", "name": "evil", "version": "1.0.0"},
                 "vulnerability": {"id": "MAL-2025-1", "aliases": [], "severity": "unknown", "malicious": true}},
                {"type": "vulnerability", "component": {"ecosystem": "maven", "group": "org.apache.logging.log4j", "name": "log4j-core", "version": "2.14.1"},
                 "vulnerability": {"id": "GHSA-jfh8-c2jp-5v3q", "aliases": ["CVE-2021-44228"], "severity": "critical", "score": 10.0,
                                   "kev": {"cve": "CVE-2021-44228"}, "epss": {"score": 0.94}}},
                {"type": "eol", "component": {"ecosystem": "maven", "name": "tomcat", "version": "8.5.0"},
                 "product": "tomcat", "cycle": "8.5", "eolFrom": "2024-03-31"},
                {"type": "something-new", "component": {"name": "x"}}
            ],
            "components": []
        });
        let out = convert(&doc, &ctx()).unwrap();
        let kinds: Vec<FindingKind> = out.findings.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FindingKind::Malicious, FindingKind::Vulnerability, FindingKind::Eol]);
        assert!(out.findings[1].vulnerability.as_ref().unwrap().kev);
        assert!(out.findings[1].title.contains("org.apache.logging.log4j:log4j-core 2.14.1 CVE-2021-44228"));
        assert!(out.findings[2].title.contains("2024-03-31"));
        assert_eq!(out.warnings.len(), 1);
        assert!(convert(&serde_json::json!({}), &ctx()).is_err());
    }
}
