//! 検出事項（Finding）の共通モデル。docs/design.md 3.1、8.3。
//!
//! 外部ツールの出力はアダプタ（dm-scan など）でこの形に変換する。
//! 外部ツールの形式に依存するのは変換部分だけにする（docs/adr/0006）。

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum FindingKind {
    /// 悪意あるパッケージ（OSV の MAL-）
    Malicious,
    Vulnerability,
    Eol,
    Deprecated,
    /// 更新候補
    Outdated,
}

impl FindingKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            FindingKind::Malicious => "malicious",
            FindingKind::Vulnerability => "vulnerability",
            FindingKind::Eol => "eol",
            FindingKind::Deprecated => "deprecated",
            FindingKind::Outdated => "outdated",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "malicious" => Self::Malicious,
            "vulnerability" => Self::Vulnerability,
            "eol" => Self::Eol,
            "deprecated" => Self::Deprecated,
            "outdated" => Self::Outdated,
            _ => return None,
        })
    }
}

/// 深刻度。並びは低い順（比較に使う）。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Unknown,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Unknown => "unknown",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "info" => Self::Info,
            "unknown" => Self::Unknown,
            "low" => Self::Low,
            "medium" | "moderate" => Self::Medium,
            "high" => Self::High,
            "critical" => Self::Critical,
            _ => return None,
        })
    }
}

/// 依存コンポーネント。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ComponentRef {
    pub ecosystem: String,
    pub group: Option<String>,
    pub name: String,
    pub version: Option<String>,
    pub purl: Option<String>,
    /// 直接依存か（判定できなければ None）
    pub direct: Option<bool>,
    /// 依存の範囲（入力の値のまま。Maven の compile / runtime / test / provided / import、npm の dev など）。
    /// 読めなかった古い結果では None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// optional の依存（Maven）。使う側には伝わらない
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

/// 成果物に入らない依存の範囲（テスト・開発だけ、実行環境が用意するもの、BOM の取り込み、
/// Go のビルドの対象でバイナリに入らないもの）
pub const NOT_SHIPPED_SCOPES: [&str; 7] = ["test", "dev", "provided", "import", "parent", "system", NOT_LINKED];

/// Go のモジュールが、ビルドの対象（`go_target`）でバイナリに入らない（`go list -deps` に出ない）
pub const NOT_LINKED: &str = "not-linked";
/// Go のモジュールが、ビルドの対象でバイナリに入る
pub const LINKED: &str = "linked";

/// 成果物に入らない依存の Finding の優先度に足す値（入るものの後ろに並べる）
pub const NOT_SHIPPED_PRIORITY: u32 = 10_000;

impl ComponentRef {
    /// 成果物に入る依存か（範囲が分からなければ入るとみなす）
    pub fn shipped(&self) -> bool {
        !self.scope.as_deref().is_some_and(|s| NOT_SHIPPED_SCOPES.contains(&s))
    }
    /// `group:name` / `@scope/name` / `name`
    pub fn display_name(&self) -> String {
        match &self.group {
            Some(g) if self.ecosystem == "npm" => format!("{g}/{}", self.name),
            Some(g) => format!("{g}:{}", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct VulnRef {
    pub id: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub summary: Option<String>,
    pub cvss: Option<f64>,
    #[serde(default)]
    pub kev: bool,
    pub epss: Option<f64>,
    #[serde(default)]
    pub fixed_versions: Vec<String>,
    pub url: Option<String>,
}

impl VulnRef {
    pub fn cve(&self) -> Option<&str> {
        std::iter::once(self.id.as_str()).chain(self.aliases.iter().map(String::as_str)).find(|a| a.starts_with("CVE-"))
    }
}

/// 直せる更新先。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct FixRef {
    pub in_series: Option<String>,
    pub in_major: Option<String>,
    pub minimum: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Finding {
    /// 安定 ID（同じ対象・同じ内容なら同じ ID）
    pub id: String,
    pub kind: FindingKind,
    pub severity: Severity,
    /// 対応の優先度（小さいほど先。docs/design.md 8.3）
    pub priority: u32,
    pub title: String,
    pub project: String,
    #[serde(rename = "system", alias = "app")]
    pub app: String,
    pub repo: String,
    /// 系列（系列のブランチをスキャンしたもの。古い結果には無い）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// リポジトリ内の入力ファイル（`pom.xml` など）
    pub source: String,
    pub component: ComponentRef,
    pub vulnerability: Option<VulnRef>,
    pub fix: Option<FixRef>,
    /// 更新候補（outdated のとき）
    pub latest: Option<String>,
    /// patch / minor / major
    pub update_kind: Option<String>,
    /// 検出したツール（`software-update-checker-cli 0.3.2` など）
    pub detected_by: String,
    pub detected_at: String,
}

/// 優先度（docs/design.md 8.3: 悪意あるパッケージ → KEV → 深刻度 → EPSS → EOL → 通常の更新）。
/// 値が小さいほど先に対応する。同じ帯の中は EPSS が高いほど先。
pub fn priority(kind: FindingKind, severity: Severity, kev: bool, epss: Option<f64>) -> u32 {
    let band = match kind {
        FindingKind::Malicious => 0,
        FindingKind::Vulnerability if kev => 1,
        FindingKind::Vulnerability => match severity {
            Severity::Critical => 2,
            Severity::High => 3,
            Severity::Medium => 4,
            Severity::Low => 5,
            _ => 6,
        },
        FindingKind::Eol => 7,
        FindingKind::Deprecated => 8,
        FindingKind::Outdated => 9,
    };
    let epss_part = epss.map(|e| ((1.0 - e.clamp(0.0, 1.0)) * 999.0).round() as u32).unwrap_or(999);
    band * 1000 + epss_part
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_follows_design_order() {
        let mal = priority(FindingKind::Malicious, Severity::Critical, false, None);
        let kev = priority(FindingKind::Vulnerability, Severity::Low, true, None);
        let crit = priority(FindingKind::Vulnerability, Severity::Critical, false, Some(0.9));
        let crit_low_epss = priority(FindingKind::Vulnerability, Severity::Critical, false, Some(0.01));
        let high = priority(FindingKind::Vulnerability, Severity::High, false, Some(0.99));
        let eol = priority(FindingKind::Eol, Severity::Info, false, None);
        let upd = priority(FindingKind::Outdated, Severity::Info, false, None);
        assert!(mal < kev && kev < crit && crit < crit_low_epss && crit_low_epss < high && high < eol && eol < upd);
    }

    #[test]
    fn severity_order() {
        assert!(Severity::Critical > Severity::High);
        assert!(Severity::Low > Severity::Unknown);
        assert_eq!(Severity::parse("MODERATE"), Some(Severity::Medium));
    }
}
