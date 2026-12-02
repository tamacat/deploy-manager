//! 依存のスキャン（docs/design.md 8.1、docs/adr/0006）。
//!
//! App の各リポジトリの作業コピーから入力ファイル（lock / pom / SBOM）を見つけ、
//! software-update-checker-cli を子プロセスで実行し、結果を Finding に変換して保存する。

pub mod convert;

use dm_core::finding::Finding;
use dm_core::project::{App, Project};
use dm_core::workspace::Workspace;
use dm_core::{Error, Result};
use dm_exec::Tool;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

pub const TOOL_NAME: &str = "software-update-checker-cli";

/// 自動検出する入力ファイル名（software-update-checker-cli が読める形式）。
const INPUT_FILES: &[&str] = &[
    "pom.xml",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "requirements.txt",
    "constraints.txt",
    "poetry.lock",
    "uv.lock",
    "Cargo.lock",
    "go.mod",
    "gradle.lockfile",
    "bom.json",
    "bom.xml",
];
const INPUT_SUFFIXES: &[&str] = &[".cdx.json", ".cdx.xml", ".spdx.json"];
const SKIP_DIRS: &[&str] =
    &[".git", "node_modules", "target", "build", "dist", "out", ".venv", "venv", "vendor", ".gradle", ".idea"];
const MAX_DEPTH: usize = 4;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct InputScan {
    /// リポジトリからの相対パス
    pub source: String,
    pub components: usize,
    pub findings: usize,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RepoScan {
    pub repo: String,
    pub path: String,
    pub managed: bool,
    pub inputs: Vec<InputScan>,
    pub error: Option<String>,
}

/// App 1 つのスキャン結果（`state/projects/<project>/scan/<app>.json` に保存）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AppScan {
    pub project: String,
    pub app: String,
    pub scanned_at: String,
    pub tool: Option<String>,
    pub tool_verified: bool,
    /// VEX で影響なし・修正済みとした脆弱性 ID（CLI の `--ignore` に渡したもの）
    pub ignored: Vec<String>,
    pub repos: Vec<RepoScan>,
    pub findings: Vec<Finding>,
}

/// 作業コピーから入力ファイルを探す（リポジトリからの相対パス、`/` 区切り）。
pub fn detect_inputs(repo_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(repo_dir, repo_dir, 0, &mut out);
    out.sort();
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                walk(root, &path, depth + 1, out);
            }
        } else if INPUT_FILES.contains(&name.as_str()) || INPUT_SUFFIXES.iter().any(|s| name.ends_with(s)) {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

/// App の VEX（`apps/<app>/vex/*.json`、OpenVEX）から、影響なし・修正済みの脆弱性 ID を集める。
pub fn vex_ignored(app: &App) -> Result<Vec<String>> {
    let dir = app.dir.join("vex");
    let mut out = BTreeSet::new();
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    for entry in fs::read_dir(&dir).map_err(|e| Error::io_at(&dir, e))?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
        let doc: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
        for st in doc.get("statements").and_then(|s| s.as_array()).into_iter().flatten() {
            let status = st.get("status").and_then(|s| s.as_str()).unwrap_or("");
            if !matches!(status, "not_affected" | "fixed") {
                continue;
            }
            let Some(v) = st.get("vulnerability") else { continue };
            for key in ["name", "@id"] {
                if let Some(id) = v.get(key).and_then(|x| x.as_str()) {
                    out.insert(id.to_string());
                }
            }
            for alias in v.get("aliases").and_then(|a| a.as_array()).into_iter().flatten() {
                if let Some(a) = alias.as_str() {
                    out.insert(a.to_string());
                }
            }
        }
    }
    Ok(out.into_iter().collect())
}

pub fn scan_path(ws: &Workspace, project: &str, app: &str) -> PathBuf {
    ws.project_state_dir(project).join("scan").join(format!("{app}.json"))
}

pub fn tool(ws: &Workspace) -> Tool {
    Tool::from_def(TOOL_NAME, ws.tool(TOOL_NAME), &ws.dir())
}

/// App をスキャンして結果を保存する。
pub fn scan_app(ws: &Workspace, project: &Project, app: &App) -> Result<AppScan> {
    let tool = tool(ws);
    let program = tool.resolve()?;
    let verified = tool.verify(&program)?;
    let ignored = vex_ignored(app)?;
    let state = ws.project_state_dir(project.id());
    fs::create_dir_all(&state).map_err(|e| Error::io_at(&state, e))?;
    let cache = state.join("http-cache.json");
    let scanned_at = dm_core::time::now_utc();

    let mut result = AppScan {
        project: project.id().into(),
        app: app.id.clone(),
        scanned_at: scanned_at.clone(),
        tool: None,
        tool_verified: verified,
        ignored: ignored.clone(),
        repos: Vec::new(),
        findings: Vec::new(),
    };

    for repo in &app.def.repos {
        let checkout = ws.checkout(project.id(), &app.id, &repo.id)?;
        let mut rs = RepoScan {
            repo: repo.id.clone(),
            path: checkout.path.display().to_string(),
            managed: checkout.managed,
            inputs: Vec::new(),
            error: None,
        };
        if !checkout.path.is_dir() {
            rs.error = Some(if checkout.managed {
                "作業コピーがありません（`dm repo sync` で clone してください）".into()
            } else {
                "local_repos で指定した場所がありません".into()
            });
            result.repos.push(rs);
            continue;
        }
        let inputs = if repo.scan.is_empty() { detect_inputs(&checkout.path) } else { repo.scan.clone() };
        if inputs.is_empty() {
            rs.error = Some("スキャンできる入力ファイル（lock / pom / SBOM）が見つかりません".into());
        }
        for source in inputs {
            let mut is =
                InputScan { source: source.clone(), components: 0, findings: 0, warnings: Vec::new(), error: None };
            if !checkout.path.join(&source).is_file() {
                is.error = Some("ファイルがありません".into());
                rs.inputs.push(is);
                continue;
            }
            let mut args: Vec<OsString> = vec![
                source.clone().into(),
                "--format".into(),
                "json".into(),
                "--no-fail".into(),
                "--cache".into(),
                cache.clone().into(),
                "--lang".into(),
                ws.lang().into(),
            ];
            if !ignored.is_empty() {
                args.push("--ignore".into());
                args.push(ignored.join(",").into());
            }
            match dm_exec::run(&tool, &args, Some(&checkout.path)) {
                Err(e) => is.error = Some(e.message),
                Ok(out) if !out.success() => {
                    is.error = Some(format!("終了コード {:?}: {}", out.exit_code, out.stderr.trim()));
                }
                Ok(out) => {
                    let parsed = serde_json::from_str::<serde_json::Value>(&out.stdout)
                        .map_err(|e| format!("JSON を読めません: {e}"))
                        .and_then(|doc| {
                            convert::convert(
                                &doc,
                                &convert::Context {
                                    project: project.id(),
                                    app: &app.id,
                                    repo: &repo.id,
                                    source: &source,
                                    detected_at: &scanned_at,
                                },
                            )
                        });
                    match parsed {
                        Err(e) => is.error = Some(e),
                        Ok(c) => {
                            is.components = c.components;
                            is.findings = c.findings.len();
                            is.warnings = c.warnings;
                            result.tool.get_or_insert(c.tool);
                            result.findings.extend(c.findings);
                        }
                    }
                }
            }
            rs.inputs.push(is);
        }
        result.repos.push(rs);
    }

    result.findings.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.title.cmp(&b.title)));
    let path = scan_path(ws, project.id(), &app.id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    let json = serde_json::to_string_pretty(&result).map_err(|e| Error::invalid(e.to_string()))?;
    fs::write(&path, json).map_err(|e| Error::io_at(&path, e))?;
    Ok(result)
}

/// 保存済みのスキャン結果を読む（無ければ None）。
pub fn load_app_scan(ws: &Workspace, project: &str, app: &str) -> Result<Option<AppScan>> {
    let path = scan_path(ws, project, app);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
    serde_json::from_str(&text).map(Some).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_inputs_and_skips_vendor_dirs() {
        let root = std::env::temp_dir().join(format!("dm-scan-detect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for rel in [
            "pom.xml",
            "web/package-lock.json",
            "web/node_modules/x/package-lock.json",
            "sbom/app.cdx.json",
            "README.md",
        ] {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        assert_eq!(detect_inputs(&root), ["pom.xml", "sbom/app.cdx.json", "web/package-lock.json"]);
        fs::remove_dir_all(&root).ok();
    }
}
