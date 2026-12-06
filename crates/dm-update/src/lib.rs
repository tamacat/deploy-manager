//! 更新アダプタ（docs/design.md 8.2）。
//!
//! `maven`: [dependency-auto-update-tool](https://github.com/tamacat/dependency-auto-update-tool) を
//! 子プロセスで実行する。ツールは候補ごとに `mvn clean verify` を実行し、GREEN の候補だけを
//! 作業コピーにコミットする（push はしない）。設定ファイルは実行ごとに一時ディレクトリへ生成し、
//! 結果はツールのレポート（1 行 1 記録の `KEY=value`）から読む。
//!
//! 作業コピーは提案専用の clone（dm-git の `prepare_workdir`）で、ユーザーの作業コピーではない。

use dm_core::change::UpdateEntry;
use dm_core::model::UpdateSettings;
use dm_core::workspace::Workspace;
use dm_core::{Error, Result};
use dm_exec::Tool;
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MAVEN_TOOL: &str = "dependency-auto-update-tool";

/// 検出の記録（DETECTION）。
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Detection {
    pub target: String,
    pub outcome: String,
    pub current: Option<String>,
    pub candidate: Option<String>,
    pub vulnerable: Vec<String>,
    pub fixes: Vec<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Outcome {
    pub tool: String,
    pub exit_code: Option<i32>,
    pub detections: Vec<Detection>,
    pub updates: Vec<UpdateEntry>,
    /// 事前確認の失敗（BRANCH_JDK_MISMATCH / DIRTY_WORKING_TREE）
    pub environment_failure: Option<String>,
    /// レポートの全文（台帳・確認用）
    pub report: String,
}

/// `KEY=value` / `KEY="value"` の並びを読む。
fn parse_fields(line: &str) -> (String, BTreeMap<String, String>) {
    let mut fields = BTreeMap::new();
    let mut chars = line.chars().peekable();
    let mut kind = String::new();
    while let Some(&c) = chars.peek() {
        if c == ' ' {
            break;
        }
        kind.push(c);
        chars.next();
    }
    loop {
        while chars.peek() == Some(&' ') {
            chars.next();
        }
        let mut key = String::new();
        while let Some(&c) = chars.peek() {
            if c == '=' || c == ' ' {
                break;
            }
            key.push(c);
            chars.next();
        }
        if key.is_empty() {
            break;
        }
        if chars.peek() != Some(&'=') {
            continue;
        }
        chars.next();
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                value.push(c);
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                value.push(c);
                chars.next();
            }
        }
        fields.insert(key, value);
    }
    (kind, fields)
}

fn list(s: Option<&String>) -> Vec<String> {
    s.map(|v| v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

/// アダプタの標準出力の写し（提案の作業場所の `updater/` の中）。
pub const PROGRESS_LOG: &str = "progress.log";

/// 値の中の改行（ツールは ` \n ` に置き換えて 1 行にする）を戻す。
fn unescape(v: &str) -> String {
    v.replace(" \\n ", "\n").replace("\\n", "\n")
}

/// 進み具合: 見つけた候補の数と、確かめ終えた候補（レポートの途中まで）。
#[derive(Serialize, Debug, Clone, Default)]
pub struct Progress {
    pub candidates: Vec<String>,
    pub done: Vec<UpdateEntry>,
    /// 最後の行（いま何をしているか）
    pub last_line: Option<String>,
}

pub fn parse_progress(text: &str) -> Progress {
    let (detections, done, _) = parse_report(text);
    Progress {
        candidates: detections.iter().filter(|d| d.candidate.is_some()).map(|d| d.target.clone()).collect(),
        done,
        last_line: text.lines().rev().map(str::trim).find(|l| !l.is_empty()).map(|l| l.chars().take(300).collect()),
    }
}

/// レポートを読む。
pub fn parse_report(report: &str) -> (Vec<Detection>, Vec<UpdateEntry>, Option<String>) {
    let mut detections = Vec::new();
    let mut updates = Vec::new();
    let mut env_failure = None;
    for line in report.lines() {
        let (kind, f) = parse_fields(line);
        match kind.as_str() {
            "DETECTION" => detections.push(Detection {
                target: f.get("target").cloned().unwrap_or_default(),
                outcome: f.get("outcome").cloned().unwrap_or_default(),
                current: f.get("current").cloned(),
                candidate: f.get("candidate").cloned(),
                vulnerable: list(f.get("vulnerable")),
                fixes: list(f.get("fixes")),
            }),
            "RESULT" => {
                let target = f.get("target").cloned().unwrap_or_default();
                let fixes =
                    detections.iter().rev().find(|d| d.target == target).map(|d| d.fixes.clone()).unwrap_or_default();
                let commit = match f.get("apply").map(String::as_str) {
                    Some("COMMITTED_NO_PUSH_ATTEMPTED" | "COMMITTED_AND_PUSHED" | "COMMITTED_PUSH_FAILED") => {
                        f.get("commitId").cloned()
                    }
                    _ => None,
                };
                let diagnostic = f.get("validationDiagnostic").or(f.get("applyDiagnostic")).map(|v| unescape(v));
                updates.push(UpdateEntry {
                    target,
                    current: f.get("current").cloned().unwrap_or_default(),
                    candidate: f.get("candidate").cloned().unwrap_or_default(),
                    classification: f.get("classification").cloned().unwrap_or_default(),
                    fixes,
                    validation: f.get("validation").cloned().unwrap_or_default(),
                    diagnostic,
                    commit,
                });
            }
            "ENVIRONMENT_FAILURE" => {
                env_failure = Some(format!(
                    "{}: {}",
                    f.get("type").cloned().unwrap_or_default(),
                    f.get("message").cloned().unwrap_or_default()
                ));
            }
            _ => {}
        }
    }
    (detections, updates, env_failure)
}

fn props_path(p: &Path) -> String {
    // properties では `\` がエスケープになるため `/` にする
    p.to_string_lossy().replace('\\', "/")
}

fn escape_key(k: &str) -> String {
    k.replace(':', "\\:").replace('=', "\\=").replace(' ', "\\ ")
}

/// ツールの設定ファイル（tool.properties / jdk-home.properties）を作る。
pub fn write_config(
    dir: &Path,
    branch: &str,
    jdk: u32,
    jdk_home: &Path,
    settings: &UpdateSettings,
) -> Result<(PathBuf, PathBuf)> {
    fs::create_dir_all(dir).map_err(|e| Error::io_at(dir, e))?;
    let mut tool = String::from(
        dm_core::text!(
            "# deploy-manager が生成（実行ごとに作り直す）\ncommitPushMode=LOCAL_COMMIT_MANUAL_APPROVAL\n",
            "# Generated by deploy-manager (recreated on every run)\ncommitPushMode=LOCAL_COMMIT_MANUAL_APPROVAL\n"
        )
        .get(),
    );
    tool.push_str(&format!("reportDir={}\n", props_path(&dir.join("reports"))));
    if let Some(p) = &settings.security_fix_policy {
        if !matches!(p.as_str(), "OFF" | "PATCH_ONLY" | "MINOR" | "MAJOR") {
            return Err(Error::invalid(dm_core::tr!(
                "security_fix_policy {p:?} は OFF / PATCH_ONLY / MINOR / MAJOR のいずれかです",
                "security_fix_policy {p:?} must be one of OFF / PATCH_ONLY / MINOR / MAJOR"
            )));
        }
        tool.push_str(&format!("securityFixPolicy={p}\n"));
    }
    tool.push_str(&format!("branch.{}.expectedJdkMajor={jdk}\n", escape_key(branch)));
    for (dep, policy) in &settings.policy {
        if !matches!(policy.as_str(), "PATCH_ONLY" | "MINOR" | "MAJOR") {
            return Err(Error::invalid(dm_core::tr!(
                "policy {dep:?} = {policy:?} は PATCH_ONLY / MINOR / MAJOR のいずれかです",
                "policy {dep:?} = {policy:?} must be one of PATCH_ONLY / MINOR / MAJOR"
            )));
        }
        tool.push_str(&format!("policy.{}={policy}\n", escape_key(dep)));
    }
    let jdk_props = format!("jdkHome.{}={}\n", escape_key(branch), props_path(jdk_home));
    let tool_path = dir.join("tool.properties");
    let jdk_path = dir.join("jdk-home.properties");
    fs::write(&tool_path, tool).map_err(|e| Error::io_at(&tool_path, e))?;
    fs::write(&jdk_path, jdk_props).map_err(|e| Error::io_at(&jdk_path, e))?;
    Ok((tool_path, jdk_path))
}

/// JDK のメジャー版から JDK の場所を引く（ワークスペースの `[jdk]`）。
pub fn jdk_home(ws: &Workspace, major: u32) -> Result<PathBuf> {
    let home = ws.def.jdk.get(&major.to_string()).ok_or_else(|| {
        Error::invalid(dm_core::tr!("JDK {major} の場所がありません（workspace.toml の [jdk] に \"{major}\" = \"<JDK の場所>\" を書いてください）", "No location for JDK {major} (add \"{major}\" = \"<JDK location>\" to [jdk] in workspace.toml)"))
    })?;
    let path = ws.resolve(home);
    if !path.is_dir() {
        return Err(Error::not_found(dm_core::tr!(
            "JDK {major} の場所 {} がありません",
            "Location {} of JDK {major} does not exist",
            path.display()
        )));
    }
    Ok(path)
}

/// maven アダプタを実行する。`workdir` は提案用の作業コピー（`branch` を checkout 済み）。
pub fn run_maven(
    ws: &Workspace,
    workdir: &Path,
    branch: &str,
    settings: &UpdateSettings,
    tmp: &Path,
) -> Result<Outcome> {
    let jdk = settings.jdk.ok_or_else(|| {
        Error::invalid(
            dm_core::text!(
                "ビルドに使う JDK のメジャー版（系列か [[source]] の update.jdk）を指定してください",
                "Specify the major version of the JDK used for builds (update.jdk of the line or [[source]])"
            )
            .get(),
        )
    })?;
    let home = jdk_home(ws, jdk)?;
    if !workdir.join("pom.xml").is_file() {
        return Err(Error::invalid(
            dm_core::text!(
                "pom.xml がリポジトリの直下にありません（maven アダプタは単一モジュールのみ対応）",
                "pom.xml is not at the root of the repository (the maven adapter supports single-module projects only)"
            )
            .get(),
        ));
    }

    // ツール本体（jar）はチェックサムを検証してから使う
    let jar_def = ws.tool(MAVEN_TOOL).ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "workspace.toml の [tools.{MAVEN_TOOL}] path に jar の場所を指定してください",
            "Set the jar location in path of [tools.{MAVEN_TOOL}] in workspace.toml"
        ))
    })?;
    let jar = Tool::from_def(MAVEN_TOOL, Some(jar_def), &ws.dir());
    let jar_path = jar.resolve()?;
    let verified = jar.verify(&jar_path)?;

    // ツール自身は JDK 25 以降で動く。[tools.java] があればそれを、無ければ [jdk] の 25 → PATH の java
    let mut java = match ws.tool("java") {
        Some(def) => Tool::from_def("java", Some(def), &ws.dir()),
        None => match jdk_home(ws, 25) {
            Ok(h) => {
                let exe = if cfg!(windows) { "java.exe" } else { "java" };
                Tool::from_def(
                    "java",
                    Some(&dm_core::workspace::ToolDef {
                        path: props_path(&h.join("bin").join(exe)),
                        sha256: None,
                        timeout_secs: None,
                    }),
                    &ws.dir(),
                )
            }
            Err(_) => Tool::from_def("java", None, &ws.dir()),
        },
    };
    java.timeout = jar_def.timeout_secs.map(Duration::from_secs).unwrap_or(Duration::from_secs(3600));
    java.extra_env =
        ["JAVA_HOME", "MAVEN_HOME", "M2_HOME", "MAVEN_OPTS", "MAVEN_ARGS"].iter().map(|s| s.to_string()).collect();

    let (tool_props, jdk_props) = write_config(tmp, branch, jdk, &home, settings)?;
    let args: Vec<OsString> =
        vec!["-jar".into(), jar_path.clone().into(), workdir.into(), tool_props.into(), jdk_props.into()];
    // 標準出力は進み具合として tmp/progress.log にも書く（change.progress が読む）
    let out = dm_exec::run_logged(&java, &args, Some(tmp), &tmp.join(PROGRESS_LOG))?;

    // レポートファイル（最新）を読む。無ければ標準出力から
    let reports = tmp.join("reports");
    let mut report = String::new();
    if let Ok(entries) = fs::read_dir(&reports) {
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        if let Some(last) = files.last() {
            report = fs::read_to_string(last).map_err(|e| Error::io_at(last, e))?;
        }
    }
    if report.is_empty() {
        report = out.stdout.clone();
    }
    if out.exit_code == Some(2) {
        return Err(Error::tool(dm_core::tr!(
            "{MAVEN_TOOL} の設定エラー: {}",
            "{MAVEN_TOOL} configuration error: {}",
            out.stderr.trim()
        )));
    }
    let (detections, updates, environment_failure) = parse_report(&report);
    let name = jar_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| MAVEN_TOOL.into());
    Ok(Outcome {
        tool: if verified {
            dm_core::tr!("{name}（チェックサム検証済み）", "{name} (checksum verified)")
        } else {
            name
        },
        exit_code: out.exit_code,
        detections,
        updates,
        environment_failure,
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"# dependency-auto-update-tool report -- started 2026-12-03T00:00:00Z
DETECTION target="org.apache.logging.log4j:log4j-core" outcome=CANDIDATE_FOUND current=2.14.1 candidate=2.25.4 classification=MINOR vulnerable="GHSA-jfh8-c2jp-5v3q,GHSA-7rjr-3q55-vv33" fixes="GHSA-7rjr-3q55-vv33,GHSA-jfh8-c2jp-5v3q" securityEscalated=true
DETECTION target="org.postgresql:postgresql" outcome=CANDIDATE_FOUND current=42.2.18 candidate=42.2.29 classification=PATCH
DETECTION target="${jackson.version}[com.fasterxml.jackson.core:jackson-databind]" outcome=NO_UPDATE_AVAILABLE
RESULT target="org.apache.logging.log4j:log4j-core" current=2.14.1 candidate=2.25.4 classification=MINOR validation=GREEN apply=COMMITTED_NO_PUSH_ATTEMPTED commitId=abc123
RESULT target="org.postgresql:postgresql" current=42.2.18 candidate=42.2.29 classification=PATCH validation=INCOMPATIBLE validationDiagnostic="BUILD FAILURE \n [ERROR] x"
# run finished 2026-12-03T00:01:00Z
"#;

    #[test]
    fn parses_report() {
        let (d, u, env) = parse_report(REPORT);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].fixes, ["GHSA-7rjr-3q55-vv33", "GHSA-jfh8-c2jp-5v3q"]);
        assert_eq!(d[2].target, "${jackson.version}[com.fasterxml.jackson.core:jackson-databind]");
        assert_eq!(u.len(), 2);
        assert_eq!(u[0].commit.as_deref(), Some("abc123"));
        assert_eq!(u[0].fixes.len(), 2);
        assert_eq!(u[1].validation, "INCOMPATIBLE");
        assert_eq!(u[1].commit, None);
        assert_eq!(u[1].diagnostic.as_deref(), Some("BUILD FAILURE\n[ERROR] x"), "改行を戻す");
        // 進み具合: 候補 2 件のうち 1 件を確かめ終えたところ
        let half: String = REPORT.lines().take(5).map(|l| format!("{l}\n")).collect();
        let p = parse_progress(&half);
        assert_eq!(p.candidates.len(), 2);
        assert_eq!(p.done.len(), 1);
        assert!(p.last_line.unwrap().starts_with("RESULT"));
        assert!(env.is_none());
        let (_, _, env) = parse_report("ENVIRONMENT_FAILURE type=DIRTY_WORKING_TREE message=\"dirty\"\n");
        assert_eq!(env.as_deref(), Some("DIRTY_WORKING_TREE: dirty"));
    }

    #[test]
    fn writes_config() {
        let dir = std::env::temp_dir().join(format!("dm-update-test-{}", std::process::id()));
        let mut s = UpdateSettings { jdk: Some(21), security_fix_policy: Some("MAJOR".into()), ..Default::default() };
        s.policy.insert("org.example:lib".into(), "MINOR".into());
        let (t, j) = write_config(&dir, "dm/CR-1", 21, Path::new(r"C:\jdk 21"), &s).unwrap();
        let tool = fs::read_to_string(t).unwrap();
        assert!(tool.contains("branch.dm/CR-1.expectedJdkMajor=21"));
        assert!(tool.contains("policy.org.example\\:lib=MINOR"));
        assert!(tool.contains("securityFixPolicy=MAJOR"));
        assert!(fs::read_to_string(j).unwrap().contains("jdkHome.dm/CR-1=C:/jdk 21"));
        s.security_fix_policy = Some("ALL".into());
        assert!(write_config(&dir, "b", 21, Path::new("x"), &s).is_err());
        fs::remove_dir_all(&dir).ok();
    }
}
