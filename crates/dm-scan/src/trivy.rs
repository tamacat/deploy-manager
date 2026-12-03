//! trivy（イメージの脆弱性スキャン）の JSON 出力の取り込み（docs/design.md 4.4、docs/adr/0002）。
//!
//! trivy の形式に依存するのはこのモジュールだけにする。

use dm_core::finding::Severity;
use serde_json::Value;

pub const TOOL_NAME: &str = "trivy";

/// イメージの脆弱性 1 件。
#[derive(Debug, Clone, PartialEq)]
pub struct ImageVuln {
    pub id: String,
    pub package: String,
    pub installed: String,
    /// 修正版（無ければ空）
    pub fixed: String,
    pub severity: Severity,
}

/// `trivy image --format json` の出力から脆弱性を取り出す。
pub fn image_vulns(report: &Value) -> Vec<ImageVuln> {
    let mut out = Vec::new();
    for r in report["Results"].as_array().into_iter().flatten() {
        for v in r["Vulnerabilities"].as_array().into_iter().flatten() {
            let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            out.push(ImageVuln {
                id: s("VulnerabilityID"),
                package: s("PkgName"),
                installed: s("InstalledVersion"),
                fixed: s("FixedVersion"),
                severity: Severity::parse(v["Severity"].as_str().unwrap_or("unknown")).unwrap_or(Severity::Unknown),
            });
        }
    }
    out
}

/// trivy の引数（アーカイブを読む。ネットワークは脆弱性 DB の更新だけに使う）。
pub fn image_args(archive: &str) -> Vec<String> {
    ["image", "--input", archive, "--format", "json", "--quiet", "--scanners", "vuln"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_trivy_json() {
        let report = json!({ "Results": [
            { "Target": "x (debian 12)", "Vulnerabilities": [
                { "VulnerabilityID": "CVE-2026-0001", "PkgName": "openssl", "InstalledVersion": "3.0.1", "FixedVersion": "3.0.2", "Severity": "CRITICAL" },
                { "VulnerabilityID": "CVE-2026-0002", "PkgName": "zlib", "InstalledVersion": "1.2", "Severity": "LOW" }
            ]},
            { "Target": "app.jar" }
        ]});
        let v = image_vulns(&report);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].severity, Severity::Critical);
        assert_eq!(v[1].fixed, "");
        assert!(image_vulns(&json!({})).is_empty());
    }
}
