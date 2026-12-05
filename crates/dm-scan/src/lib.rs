//! 依存のスキャン（docs/design.md 8.1、docs/adr/0006）。
//!
//! システムの各リポジトリの作業コピーから入力ファイル（lock / pom / SBOM）を見つけ、
//! software-update-checker-cli を子プロセスで実行し、結果を Finding に変換して保存する。

pub mod convert;
pub mod trivy;

use dm_core::finding::Finding;
use dm_core::model::RepoDef;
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

/// システム 1 つのスキャン結果（`state/projects/<project>/scan/<app>.json` に保存）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AppScan {
    pub project: String,
    #[serde(rename = "system", alias = "app")]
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
        } else if (INPUT_FILES.contains(&name.as_str()) || INPUT_SUFFIXES.iter().any(|s| name.ends_with(s)))
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// システムの VEX（`systems/<system>/vex/*.json`、OpenVEX）から、影響なし・修正済みの脆弱性 ID を集める。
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

/// スキャンの共通設定。
struct Scanner<'a> {
    ws: &'a Workspace,
    tool: Tool,
    cache: PathBuf,
    ignored: Vec<String>,
    project: &'a str,
    app: &'a str,
    scanned_at: String,
}

/// 1 リポジトリ分の結果。
struct RepoResult {
    scan: RepoScan,
    tool: Option<String>,
    findings: Vec<Finding>,
    inventory: Vec<convert::InventoryItem>,
}

impl<'a> Scanner<'a> {
    fn new(ws: &'a Workspace, project: &'a Project, app: &'a App) -> Result<(Scanner<'a>, bool)> {
        let tool = tool(ws);
        let program = tool.resolve()?;
        let verified = tool.verify(&program)?;
        let state = ws.project_state_dir(project.id());
        fs::create_dir_all(&state).map_err(|e| Error::io_at(&state, e))?;
        Ok((
            Scanner {
                ws,
                tool,
                cache: state.join("http-cache.json"),
                ignored: vex_ignored(app)?,
                project: project.id(),
                app: &app.id,
                scanned_at: dm_core::time::now_utc(),
            },
            verified,
        ))
    }

    fn scan_repo(&self, repo: &RepoDef, dir: &Path, managed: bool) -> RepoResult {
        let mut out = RepoResult {
            scan: RepoScan {
                repo: repo.id.clone(),
                path: dir.display().to_string(),
                managed,
                inputs: Vec::new(),
                error: None,
            },
            tool: None,
            findings: Vec::new(),
            inventory: Vec::new(),
        };
        if !dir.is_dir() {
            out.scan.error = Some(if managed {
                "作業コピーがありません（`dm repo sync` で clone してください）".into()
            } else {
                "local_repos で指定した場所がありません".into()
            });
            return out;
        }
        let inputs = if repo.scan.is_empty() { detect_inputs(dir) } else { repo.scan.clone() };
        if inputs.is_empty() {
            out.scan.error = Some("スキャンできる入力ファイル（lock / pom / SBOM）が見つかりません".into());
        }
        for source in inputs {
            let mut is =
                InputScan { source: source.clone(), components: 0, findings: 0, warnings: Vec::new(), error: None };
            if !dir.join(&source).is_file() {
                is.error = Some("ファイルがありません".into());
                out.scan.inputs.push(is);
                continue;
            }
            let mut args: Vec<OsString> = vec![
                source.clone().into(),
                "--format".into(),
                "json".into(),
                "--no-fail".into(),
                "--cache".into(),
                self.cache.clone().into(),
                "--lang".into(),
                self.ws.lang().into(),
            ];
            if !self.ignored.is_empty() {
                args.push("--ignore".into());
                args.push(self.ignored.join(",").into());
            }
            match dm_exec::run(&self.tool, &args, Some(dir)) {
                Err(e) => is.error = Some(e.message),
                Ok(o) if !o.success() => {
                    is.error = Some(format!("終了コード {:?}: {}", o.exit_code, o.stderr.trim()));
                }
                Ok(o) => {
                    let parsed = serde_json::from_str::<serde_json::Value>(&o.stdout)
                        .map_err(|e| format!("JSON を読めません: {e}"))
                        .and_then(|doc| {
                            convert::convert(
                                &doc,
                                &convert::Context {
                                    project: self.project,
                                    app: self.app,
                                    repo: &repo.id,
                                    source: &source,
                                    detected_at: &self.scanned_at,
                                },
                            )
                        });
                    match parsed {
                        Err(e) => is.error = Some(e),
                        Ok(c) => {
                            is.components = c.components;
                            is.findings = c.findings.len();
                            is.warnings = c.warnings;
                            out.tool.get_or_insert(c.tool);
                            out.findings.extend(c.findings);
                            out.inventory.extend(c.inventory);
                        }
                    }
                }
            }
            out.scan.inputs.push(is);
        }
        out
    }
}

fn sort_findings(findings: &mut [Finding]) {
    findings.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.title.cmp(&b.title)));
}

/// システムをスキャンして結果を保存する。
pub fn scan_app(ws: &Workspace, project: &Project, app: &App) -> Result<AppScan> {
    let (scanner, verified) = Scanner::new(ws, project, app)?;
    let mut result = AppScan {
        project: project.id().into(),
        app: app.id.clone(),
        scanned_at: scanner.scanned_at.clone(),
        tool: None,
        tool_verified: verified,
        ignored: scanner.ignored.clone(),
        repos: Vec::new(),
        findings: Vec::new(),
    };
    for repo in &app.def.repos {
        let checkout = ws.checkout(project.id(), &app.id, &repo.id)?;
        let r = scanner.scan_repo(repo, &checkout.path, checkout.managed);
        if result.tool.is_none() {
            result.tool = r.tool;
        }
        result.findings.extend(r.findings);
        result.repos.push(r.scan);
    }
    sort_findings(&mut result.findings);
    let path = scan_path(ws, project.id(), &app.id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    let json = serde_json::to_string_pretty(&result).map_err(|e| Error::invalid(e.to_string()))?;
    fs::write(&path, json).map_err(|e| Error::io_at(&path, e))?;
    Ok(result)
}

/// 任意のディレクトリ（提案の作業コピーなど）を 1 リポジトリとしてスキャンした結果。保存はしない。
/// Finding の ID は通常のスキャンと同じ規則で作るため、比較できる。
#[derive(Serialize, Debug, Clone)]
pub struct DirScan {
    pub scanned_at: String,
    pub tool: Option<String>,
    pub tool_verified: bool,
    pub repo: RepoScan,
    pub findings: Vec<Finding>,
    pub inventory: Vec<convert::InventoryItem>,
}

pub fn scan_dir(ws: &Workspace, project: &Project, app: &App, repo: &RepoDef, dir: &Path) -> Result<DirScan> {
    let (scanner, verified) = Scanner::new(ws, project, app)?;
    let mut r = scanner.scan_repo(repo, dir, true);
    sort_findings(&mut r.findings);
    Ok(DirScan {
        scanned_at: scanner.scanned_at,
        tool: r.tool,
        tool_verified: verified,
        repo: r.scan,
        findings: r.findings,
        inventory: r.inventory,
    })
}

/// 最小の CycloneDX 1.5 SBOM（JSON）。
pub fn cyclonedx(
    app: &str,
    version: &str,
    tool: Option<&str>,
    inventory: &[convert::InventoryItem],
) -> serde_json::Value {
    let mut seen = BTreeSet::new();
    let components: Vec<serde_json::Value> = inventory
        .iter()
        .filter(|i| seen.insert(i.component.purl.clone().unwrap_or_else(|| i.component.display_name())))
        .map(|i| {
            let c = &i.component;
            let mut v = serde_json::json!({ "type": "library", "name": c.name });
            if let Some(g) = &c.group {
                v["group"] = g.clone().into();
            }
            if let Some(ver) = &c.version {
                v["version"] = ver.clone().into();
            }
            if let Some(purl) = &c.purl {
                v["purl"] = purl.clone().into();
                v["bom-ref"] = purl.clone().into();
            }
            if !i.licenses.is_empty() {
                v["licenses"] =
                    i.licenses.iter().map(|l| serde_json::json!({ "expression": l })).collect::<Vec<_>>().into();
            }
            v
        })
        .collect();
    let properties: Vec<serde_json::Value> =
        tool.map(|t| vec![serde_json::json!({ "name": "deploy-manager:scanner", "value": t })]).unwrap_or_default();
    serde_json::json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "timestamp": dm_core::time::now_utc(),
            "tools": { "components": [ { "type": "application", "name": "deploy-manager", "version": env!("CARGO_PKG_VERSION") } ] },
            "component": { "type": "application", "name": app, "version": version },
            "properties": properties,
        },
        "components": components,
    })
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
