//! ワークスペース（ツールを使う場所ごとの設定）。docs/design.md 5.1。
//!
//! ```toml
//! # workspace.toml
//! state_dir = "state"          # 省略時は workspace.toml と同じ場所の state/
//! lang = "ja"
//!
//! [tools.software-update-checker-cli]
//! path = "C:/tools/software-update-checker-cli.exe"
//! sha256 = "…"                 # 指定すると実行前に検証する
//! timeout_secs = 900
//!
//! [[project]]
//! id = "billing"
//! path = "C:/work/dm/billing-mgmt"   # 管理リポジトリの clone
//! [project.local_repos]
//! "web-api/api" = "C:/src/web-api"   # 手元の作業コピーを使う（読み取りのみ）
//! ```
//!
//! 相対パスは workspace.toml のあるディレクトリから解決する。
//! プロジェクトをまたぐ状態はここに置かない（状態は `state_dir/<project>/` に分ける）。

use crate::error::{Error, Result};
use crate::project::{Project, strip_verbatim};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 外部ツールの設定。
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct ToolDef {
    /// 実行ファイル。名前だけなら PATH から探す
    pub path: String,
    /// 実行ファイルの SHA-256。指定すると実行前に検証し、違えば実行しない
    pub sha256: Option<String>,
    pub timeout_secs: Option<u64>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ProjectEntry {
    pub id: String,
    /// 管理リポジトリの場所
    pub path: String,
    /// `<app>/<repo>` → 手元の作業コピー。指定したものは clone せず、読み取りだけに使う
    #[serde(default)]
    pub local_repos: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFile {
    pub state_dir: Option<String>,
    pub lang: Option<String>,
    #[serde(default)]
    pub tools: BTreeMap<String, ToolDef>,
    /// JDK のメジャー版 → JDK の場所（更新アダプタ maven が使う）。例: `"25" = "C:/jdk-25"`
    #[serde(default)]
    pub jdk: BTreeMap<String, String>,
    #[serde(rename = "project", default)]
    pub projects: Vec<ProjectEntry>,
}

/// リポジトリの作業コピーの場所。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub path: PathBuf,
    /// ツールが clone して管理するもの（`state_dir` 配下）か。false ならユーザーの作業コピー
    pub managed: bool,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    /// workspace.toml の絶対パス（ファイルが無い場合も想定の場所）
    pub file: PathBuf,
    pub def: WorkspaceFile,
    pub state_dir: PathBuf,
}

impl Workspace {
    /// 既定の workspace.toml の場所。`DM_WORKSPACE` → OS の設定ディレクトリ。
    pub fn default_path() -> PathBuf {
        if let Some(p) = std::env::var_os("DM_WORKSPACE").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        let base = if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else if cfg!(target_os = "macos") {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        };
        base.unwrap_or_else(|| PathBuf::from(".")).join("deploy-manager").join("workspace.toml")
    }

    /// workspace.toml を読む。ファイルが無ければ空のワークスペースにする。
    pub fn load(file: &Path) -> Result<Workspace> {
        let file = absolute(file);
        let def: WorkspaceFile = if file.is_file() {
            let text = fs::read_to_string(&file).map_err(|e| Error::io_at(&file, e))?;
            toml::from_str(&text).map_err(|e| Error::invalid(format!("{}: {e}", file.display())))?
        } else {
            WorkspaceFile::default()
        };
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
        let state_dir = dir.join(def.state_dir.as_deref().unwrap_or("state"));
        let mut seen = std::collections::BTreeSet::new();
        for p in &def.projects {
            if !seen.insert(&p.id) {
                return Err(Error::invalid(dm_core::tr!(
                    "{}: プロジェクト {} が重複しています",
                    "{}: project {} is duplicated",
                    file.display(),
                    p.id
                )));
            }
        }
        Ok(Workspace { file, def, state_dir })
    }

    pub fn dir(&self) -> PathBuf {
        self.file.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    /// workspace.toml からの相対パスを解決する。
    pub fn resolve(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        if path.is_absolute() { path.to_path_buf() } else { self.dir().join(path) }
    }

    pub fn lang(&self) -> &str {
        self.def.lang.as_deref().unwrap_or("ja")
    }

    pub fn entry(&self, project: &str) -> Result<&ProjectEntry> {
        self.def.projects.iter().find(|p| p.id == project).ok_or_else(|| {
            Error::not_found(dm_core::tr!(
                "プロジェクト {project} はワークスペース（{}）に登録されていません",
                "Project {project} is not registered in the workspace ({})",
                self.file.display()
            ))
        })
    }

    /// プロジェクトの管理リポジトリを読み込む。project.toml の id と登録名が違う場合はエラー。
    pub fn load_project(&self, project: &str) -> Result<Project> {
        let entry = self.entry(project)?;
        let p = Project::load(&self.resolve(&entry.path))?;
        if p.id() != project {
            return Err(Error::invalid(dm_core::tr!(
                "ワークスペースでは {project} として登録されていますが、project.toml の id は {} です",
                "Registered as {project} in the workspace, but the id in project.toml is {}",
                p.id()
            )));
        }
        Ok(p)
    }

    /// プロジェクトの状態の保存先（clone、スキャン結果、キャッシュ）。
    pub fn project_state_dir(&self, project: &str) -> PathBuf {
        self.state_dir.join("projects").join(project)
    }

    /// リポジトリの作業コピーの場所。
    pub fn checkout(&self, project: &str, app: &str, repo: &str) -> Result<Checkout> {
        let entry = self.entry(project)?;
        if let Some(p) = entry.local_repos.get(&format!("{app}/{repo}")) {
            let path = self.resolve(p);
            let path = fs::canonicalize(&path).map(strip_verbatim).unwrap_or(path);
            return Ok(Checkout { path, managed: false });
        }
        Ok(Checkout { path: self.project_state_dir(project).join("repos").join(app).join(repo), managed: true })
    }

    pub fn tool(&self, name: &str) -> Option<&ToolDef> {
        self.def.tools.get(name)
    }
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_paths_and_checkouts() {
        let dir = std::env::temp_dir().join(format!("dm-ws-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("workspace.toml");
        fs::write(
            &file,
            r#"
[[project]]
id = "billing"
path = "projects/billing"
[project.local_repos]
"web-api/api" = "src/api"
"#,
        )
        .unwrap();
        let ws = Workspace::load(&file).unwrap();
        assert_eq!(ws.state_dir, dir.join("state"));
        let c = ws.checkout("billing", "web-api", "api").unwrap();
        assert!(!c.managed);
        assert_eq!(c.path, dir.join("src/api"));
        let c = ws.checkout("billing", "web-api", "front").unwrap();
        assert!(c.managed);
        assert!(c.path.ends_with(Path::new("projects").join("billing").join("repos").join("web-api").join("front")));
        assert!(ws.checkout("nope", "a", "b").is_err());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_is_empty_workspace() {
        let ws = Workspace::load(Path::new("does-not-exist/workspace.toml")).unwrap();
        assert!(ws.def.projects.is_empty());
    }
}
