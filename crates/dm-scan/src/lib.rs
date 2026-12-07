//! 依存のスキャン（docs/design.md 8.1、docs/adr/0006）。
//!
//! システムの各リポジトリの作業コピーから入力ファイル（lock / pom / SBOM）を見つけ、
//! software-update-checker-cli を子プロセスで実行し、結果を Finding に変換して保存する。

pub mod convert;
pub mod golang;
pub mod trivy;
pub mod vex;

use dm_core::finding::Finding;
use dm_core::model::{LineDef, RepoDef};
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
    /// go.mod の依存がビルドの対象でバイナリに入るか（Go のツールがあるときだけ）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub go: Option<golang::GoBuild>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RepoScan {
    pub repo: String,
    /// 系列（系列のブランチをスキャンしたとき）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// スキャンしたブランチ（作業コピーのままなら None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// スキャンしたコミット（系列のブランチから入力ファイルを取り出したとき）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub path: String,
    pub managed: bool,
    pub inputs: Vec<InputScan>,
    /// 設定（`scan_exclude`）でスキャンから外した入力ファイル
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<String>,
    pub error: Option<String>,
}

/// スキャンから外すパスか（`*` の glob に一致するか、書いたディレクトリの下にある）。
pub fn is_excluded(path: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| {
        let p = p.trim_end_matches('/');
        dm_core::pattern::glob_match(p, path) || {
            // ディレクトリ: その下すべて（`*` を含む形も、先頭の部分で照らす）
            let depth = p.split('/').count();
            let head: Vec<&str> = path.split('/').take(depth).collect();
            head.len() == depth && path.split('/').count() > depth && dm_core::pattern::glob_match(p, &head.join("/"))
        }
    })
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
    project: &'a str,
    app: &'a str,
    scanned_at: String,
    /// Go のツール（見つからなければ None。go.mod の依存がバイナリに入るかは確かめない）
    go: Option<Tool>,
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
                project: project.id(),
                app: &app.id,
                scanned_at: dm_core::time::now_utc(),
                go: Some(golang::tool(ws)).filter(|t| t.resolve().is_ok()),
            },
            verified,
        ))
    }

    /// `go_root` は Go のモジュールのソースを取り出した場所（系列のブランチ。None なら `dir` にソースがある）
    fn scan_repo(
        &self,
        repo: &RepoDef,
        dir: &Path,
        go_root: Option<&Path>,
        managed: bool,
        line: Option<&str>,
        line_in_id: bool,
    ) -> RepoResult {
        let mut out = RepoResult {
            scan: RepoScan {
                repo: repo.id.clone(),
                line: line.map(str::to_string),
                branch: None,
                commit: None,
                path: dir.display().to_string(),
                managed,
                inputs: Vec::new(),
                excluded: Vec::new(),
                error: None,
            },
            tool: None,
            findings: Vec::new(),
            inventory: Vec::new(),
        };
        if !dir.is_dir() {
            out.scan.error = Some(if managed {
                dm_core::text!(
                    "作業コピーがありません（`dm repo sync` で clone してください）",
                    "There is no working copy (clone it with `dm repo sync`)"
                )
                .get()
                .into()
            } else {
                dm_core::text!(
                    "local_repos で指定した場所がありません",
                    "The location given in local_repos does not exist"
                )
                .get()
                .into()
            });
            return out;
        }
        let found = if repo.scan.is_empty() { detect_inputs(dir) } else { repo.scan.clone() };
        let (excluded, inputs): (Vec<String>, Vec<String>) =
            found.into_iter().partition(|f| is_excluded(f, &repo.scan_exclude));
        out.scan.excluded = excluded;
        if inputs.is_empty() {
            out.scan.error = Some(
                dm_core::text!(
                    "スキャンできる入力ファイル（lock / pom / SBOM）が見つかりません",
                    "No input files to scan (lock / pom / SBOM) were found"
                )
                .get()
                .into(),
            );
        }
        for source in inputs {
            let mut is = InputScan {
                source: source.clone(),
                components: 0,
                findings: 0,
                warnings: Vec::new(),
                error: None,
                go: None,
            };
            if !dir.join(&source).is_file() {
                is.error = Some(dm_core::text!("ファイルがありません", "File not found").get().into());
                out.scan.inputs.push(is);
                continue;
            }
            let args: Vec<OsString> = vec![
                source.clone().into(),
                "--format".into(),
                "json".into(),
                "--no-fail".into(),
                "--cache".into(),
                self.cache.clone().into(),
                "--lang".into(),
                self.ws.lang().into(),
            ];
            match dm_exec::run(&self.tool, &args, Some(dir)) {
                Err(e) => is.error = Some(e.message),
                Ok(o) if !o.success() => {
                    is.error =
                        Some(dm_core::tr!("終了コード {:?}: {}", "Exit code {:?}: {}", o.exit_code, o.stderr.trim()));
                }
                Ok(o) => {
                    let parsed = serde_json::from_str::<serde_json::Value>(&o.stdout)
                        .map_err(|e| dm_core::tr!("JSON を読めません: {e}", "Cannot read the JSON: {e}"))
                        .and_then(|doc| {
                            convert::convert(
                                &doc,
                                &convert::Context {
                                    project: self.project,
                                    app: self.app,
                                    repo: &repo.id,
                                    source: &source,
                                    detected_at: &self.scanned_at,
                                    line,
                                    line_in_id,
                                },
                            )
                        });
                    match parsed {
                        Err(e) => is.error = Some(e),
                        Ok(mut c) => {
                            if is_go_mod(&source) {
                                is.go = self.go_build(repo, go_root.unwrap_or(dir), &source, &mut c.findings);
                            }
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

impl Scanner<'_> {
    /// go.mod の依存がバイナリに入るかを確かめ、入らないものの Finding を成果物に入らない扱いにする。
    /// Go のツールが無ければ None（Finding は変えない）
    fn go_build(&self, repo: &RepoDef, root: &Path, source: &str, findings: &mut [Finding]) -> Option<golang::GoBuild> {
        let tool = self.go.as_ref()?;
        let targets =
            if repo.go_target.is_empty() { vec![golang::DEFAULT_TARGET.to_string()] } else { repo.go_target.clone() };
        let module_dir = root.join(source).parent().map(Path::to_path_buf).unwrap_or_else(|| root.to_path_buf());
        let mut r = golang::GoBuild { targets: targets.clone(), tags: repo.go_tags.clone(), ..Default::default() };
        match golang::resolve(tool, &module_dir, &targets, &repo.go_packages, &repo.go_tags) {
            Err(e) => r.error = Some(e.message),
            Ok((packages, modules)) => {
                r.packages = packages;
                r.linked = modules.len();
                r.not_linked = golang::apply(findings, source, &modules);
            }
        }
        Some(r)
    }
}

fn is_go_mod(source: &str) -> bool {
    source == "go.mod" || source.ends_with("/go.mod")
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
        repos: Vec::new(),
        findings: Vec::new(),
    };
    let git = dm_git::tool(ws.tool("git"), &ws.dir());
    for repo in &app.def.repos {
        let checkout = ws.checkout(project.id(), &app.id, &repo.id)?;
        let lines: Vec<&LineDef> = app.lines.iter().filter(|l| l.repo == repo.id).collect();
        let mut results = Vec::new();
        if lines.is_empty() {
            results.push(scanner.scan_repo(repo, &checkout.path, None, checkout.managed, None, false));
        }
        // 系列ごとに、そのブランチの入力ファイルをスキャンする（作業コピーのブランチと同じなら作業コピーのまま）
        let current = checkout.path.is_dir().then(|| dm_git::symbolic_ref(&git, &checkout.path, "HEAD")).flatten();
        let multi = lines.len() > 1;
        for l in &lines {
            let branch = app.line_branch(l);
            let r = match branch {
                Some(b) if current.as_deref() != Some(b) => {
                    scan_line_branch(&scanner, &git, ws, project, app, repo, &checkout, l, b, multi)
                }
                _ => {
                    let mut r = scanner.scan_repo(repo, &checkout.path, None, checkout.managed, Some(&l.id), multi);
                    r.scan.branch = branch.map(str::to_string).or(current.clone());
                    r
                }
            };
            results.push(r);
        }
        for r in results {
            if result.tool.is_none() {
                result.tool = r.tool;
            }
            result.findings.extend(r.findings);
            result.repos.push(r.scan);
        }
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

/// 系列のブランチの入力ファイルだけを取り出す場所（`state/projects/<p>/scan/lines/<system>/<line>`）
fn line_dir(ws: &Workspace, project: &str, app: &str, line: &str) -> PathBuf {
    ws.project_state_dir(project).join("scan").join("lines").join(app).join(line)
}

/// 系列のブランチの Go のモジュールのソースを取り出す場所（`state/projects/<p>/scan/go/<system>/<line>`）
fn go_dir(ws: &Workspace, project: &str, app: &str, line: &str) -> PathBuf {
    ws.project_state_dir(project).join("scan").join("go").join(app).join(line)
}

/// 入力ファイルとして読むパスか（自動検出と同じ規則: 名前・深さ・飛ばすディレクトリ）
fn is_input_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let Some((name, dirs)) = parts.split_last() else { return false };
    dirs.len() <= MAX_DEPTH
        && dirs.iter().all(|d| !SKIP_DIRS.contains(d) && !d.starts_with('.'))
        && (INPUT_FILES.contains(name) || INPUT_SUFFIXES.iter().any(|s| name.ends_with(s)))
}

/// 系列のブランチの rev（ツールが管理する clone はリモートのブランチを先に、手元の作業コピーは手元のブランチを先に見る）
fn line_rev(git: &Tool, dir: &Path, repo: &RepoDef, branch: &str, managed: bool) -> Option<String> {
    let primary = repo.remotes.iter().find(|r| r.primary).or(repo.remotes.first());
    let remote = primary.map(|r| format!("refs/remotes/{}/{branch}", r.name));
    let local = format!("refs/heads/{branch}");
    let order: Vec<String> =
        if managed { remote.into_iter().chain([local]).collect() } else { [local].into_iter().chain(remote).collect() };
    order.into_iter().find_map(|r| dm_git::rev_parse(git, dir, &r).ok())
}

/// `rev` の時点の入力ファイル（`explicit` が空なら自動検出の規則で）を `dest` に取り出す。作業コピーは変えない。
pub fn extract_inputs(git: &Tool, repo_dir: &Path, rev: &str, dest: &Path, explicit: &[String]) -> Result<Vec<String>> {
    let files = dm_git::tree_files(git, repo_dir, rev)?;
    let wanted: Vec<String> = if explicit.is_empty() {
        files.into_iter().filter(|f| is_input_path(f)).collect()
    } else {
        files.into_iter().filter(|f| explicit.contains(f)).collect()
    };
    let _ = fs::remove_dir_all(dest);
    fs::create_dir_all(dest).map_err(|e| Error::io_at(dest, e))?;
    for f in &wanted {
        let Some(text) = dm_git::show_file(git, repo_dir, rev, f) else { continue };
        let target = dest.join(f);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
        }
        fs::write(&target, text).map_err(|e| Error::io_at(&target, e))?;
    }
    Ok(wanted)
}

/// 作業コピーと違うブランチの系列: そのブランチの入力ファイルを git から取り出してスキャンする（作業コピーは変えない）
#[allow(clippy::too_many_arguments)]
fn scan_line_branch(
    scanner: &Scanner,
    git: &Tool,
    ws: &Workspace,
    project: &Project,
    app: &App,
    repo: &RepoDef,
    checkout: &dm_core::workspace::Checkout,
    line: &LineDef,
    branch: &str,
    multi: bool,
) -> RepoResult {
    let dest = line_dir(ws, project.id(), &app.id, &line.id);
    let fail = |msg: String| RepoResult {
        scan: RepoScan {
            repo: repo.id.clone(),
            line: Some(line.id.clone()),
            branch: Some(branch.to_string()),
            commit: None,
            path: checkout.path.display().to_string(),
            managed: checkout.managed,
            inputs: Vec::new(),
            excluded: Vec::new(),
            error: Some(msg),
        },
        tool: None,
        findings: Vec::new(),
        inventory: Vec::new(),
    };
    if !checkout.path.is_dir() {
        return fail(
            dm_core::text!(
                "作業コピーがありません（収集するか `dm repo sync` で取得してください）",
                "There is no working copy (collect, or fetch it with `dm repo sync`)"
            )
            .get()
            .into(),
        );
    }
    let Some(rev) = line_rev(git, &checkout.path, repo, branch, checkout.managed) else {
        return fail(dm_core::tr!(
            "ブランチ {branch} が手元にありません（収集すると取得します）",
            "Branch {branch} is not available locally (collecting fetches it)"
        ));
    };
    let excluded = match extract_inputs(git, &checkout.path, &rev, &dest, &repo.scan) {
        Ok(all) => {
            // 外したファイルは取り出した場所から消す（scan_repo でも外すが、残さない）
            let ex: Vec<String> = all.into_iter().filter(|f| is_excluded(f, &repo.scan_exclude)).collect();
            for f in &ex {
                let _ = fs::remove_file(dest.join(f));
            }
            ex
        }
        Err(e) => return fail(e.message),
    };
    // Go のモジュールは、バイナリに入るかを確かめるためにソースも要る。入力ファイルとは別の場所に、
    // コミットが変わったときだけ取り出す
    let go_root = go_dir(ws, project.id(), &app.id, &line.id);
    if scanner.go.is_some() {
        let all = dm_git::tree_files(git, &checkout.path, &rev).unwrap_or_default();
        let mods: Vec<&str> = all
            .iter()
            .filter(|f| is_go_mod(f) && is_input_path(f) && !excluded.contains(f))
            .filter(|f| repo.scan.is_empty() || repo.scan.contains(f))
            .map(|f| f.strip_suffix("go.mod").unwrap_or("").trim_end_matches('/'))
            .collect();
        for m in mods {
            let target = if m.is_empty() { go_root.clone() } else { go_root.join(m) };
            let marker = target.join(".dm-rev");
            if fs::read_to_string(&marker).ok().as_deref() != Some(rev.as_str())
                && dm_git::export_dir(git, &checkout.path, &rev, m, &target).is_ok()
            {
                let _ = fs::write(&marker, &rev);
            }
        }
    }
    let mut r = scanner.scan_repo(repo, &dest, Some(&go_root), checkout.managed, Some(&line.id), multi);
    r.scan.excluded = excluded;
    r.scan.branch = Some(branch.to_string());
    r.scan.commit = Some(rev);
    r.scan.path = checkout.path.display().to_string();
    r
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

/// `line` は提案の系列。系列のスキャンと同じ規則で Finding の ID を作る（同じリポジトリに系列が 2 つ以上なら ID に系列を含める）。
pub fn scan_dir(
    ws: &Workspace,
    project: &Project,
    app: &App,
    repo: &RepoDef,
    dir: &Path,
    line: Option<&str>,
) -> Result<DirScan> {
    let (scanner, verified) = Scanner::new(ws, project, app)?;
    let lines: Vec<&LineDef> = app.lines.iter().filter(|l| l.repo == repo.id).collect();
    // 系列の指定が無ければ、リポジトリの系列が 1 つのときはそれとみなす
    let line = line.or_else(|| (lines.len() == 1).then(|| lines[0].id.as_str()));
    let mut r = scanner.scan_repo(repo, dir, None, true, line, lines.len() > 1);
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
    fn excludes_paths_by_pattern_and_directory() {
        let ex = |patterns: &[&str], path: &str| {
            is_excluded(path, &patterns.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        // ディレクトリ（`*` を含む形も）なら、その下すべて
        assert!(ex(&["sources/*/sass/icons"], "sources/zabbix-7.0.32/sass/icons/package-lock.json"));
        assert!(ex(&["sources/*/sass/icons/"], "sources/zabbix-8.0.0/sass/icons/package-lock.json"));
        assert!(!ex(&["sources/*/sass/icons"], "sources/zabbix-7.0.32/src/go/go.mod"));
        // ファイルそのもの、`*` の glob
        assert!(ex(&["web/package-lock.json"], "web/package-lock.json"));
        assert!(ex(&["*/package-lock.json"], "web/package-lock.json"));
        assert!(!ex(&["web"], "webapp/package-lock.json"));
        assert!(!ex(&[], "pom.xml"));
    }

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

#[cfg(test)]
mod line_tests {
    use super::*;

    #[test]
    fn input_paths() {
        assert!(is_input_path("pom.xml"));
        assert!(is_input_path("sub/module/pom.xml"));
        assert!(is_input_path("sbom/app.cdx.json"));
        assert!(!is_input_path("target/pom.xml"));
        assert!(!is_input_path(".github/pom.xml"));
        assert!(!is_input_path("a/b/c/d/e/pom.xml"));
        assert!(!is_input_path("README.md"));
    }

    /// 系列のブランチの入力ファイルだけを、作業コピーを変えずに取り出す。
    #[test]
    fn extracts_inputs_at_rev() {
        use std::process::Command;
        let dir = std::env::temp_dir().join(format!("dm-scan-extract-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        fs::create_dir_all(repo.join("sub")).unwrap();
        let git_cmd = |args: &[&str]| {
            let o = Command::new("git").args(args).current_dir(&repo).output().unwrap();
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        git_cmd(&["init", "-q", "-b", "main"]);
        git_cmd(&["config", "user.email", "t@example.invalid"]);
        git_cmd(&["config", "user.name", "t"]);
        git_cmd(&["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("pom.xml"), "<project>main</project>").unwrap();
        git_cmd(&["add", "."]);
        git_cmd(&["commit", "-q", "-m", "main"]);
        git_cmd(&["checkout", "-q", "-b", "v1"]);
        fs::write(repo.join("pom.xml"), "<project>v1</project>").unwrap();
        fs::write(repo.join("sub/pom.xml"), "<project>sub</project>").unwrap();
        fs::write(repo.join("README.md"), "x").unwrap();
        git_cmd(&["add", "."]);
        git_cmd(&["commit", "-q", "-m", "v1"]);
        git_cmd(&["checkout", "-q", "main"]);

        let git = dm_git::tool(None, &dir);
        let dest = dir.join("out");
        let got = extract_inputs(&git, &repo, "refs/heads/v1", &dest, &[]).unwrap();
        assert_eq!(got, ["pom.xml", "sub/pom.xml"]);
        assert_eq!(fs::read_to_string(dest.join("pom.xml")).unwrap(), "<project>v1</project>");
        assert!(!dest.join("README.md").exists());
        // 作業コピーは main のまま
        assert_eq!(fs::read_to_string(repo.join("pom.xml")).unwrap(), "<project>main</project>");
        fs::remove_dir_all(&dir).ok();
    }
}
