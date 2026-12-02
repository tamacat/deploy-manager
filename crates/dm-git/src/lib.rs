//! system git の呼び出し（docs/design.md 7）。
//!
//! - 読み取り: 作業コピーの状態（ブランチ・HEAD・未コミットの変更・上流との差）、リモート、履歴
//! - 同期: ツールが管理する clone（`state_dir` 配下）だけを clone / fetch / fast-forward する。
//!   ユーザーの作業コピー（`local_repos`）は変更しない
//!
//! 認証はユーザーの git 設定（資格情報ヘルパー、ssh-agent）に従う。端末での入力待ちで止まらないよう
//! `GIT_TERMINAL_PROMPT=0` で実行する。P1 で `dm` 自身を資格情報ヘルパーとして渡す（docs/design.md 6.3）。

use dm_core::{Error, Result};
use dm_exec::Tool;
use serde::Serialize;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

/// git のツール定義を作る（ワークスペースの `[tools.git]` があればそれを使う）。
pub fn tool(def: Option<&dm_core::workspace::ToolDef>, base_dir: &Path) -> Tool {
    let mut t = Tool::from_def("git", def, base_dir);
    if def.and_then(|d| d.timeout_secs).is_none() {
        t = t.with_timeout(Duration::from_secs(600));
    }
    t.extra_env =
        ["SSH_AUTH_SOCK", "GIT_SSH", "GIT_SSH_COMMAND", "GCM_INTERACTIVE"].iter().map(|s| s.to_string()).collect();
    t.set_env = vec![("GIT_TERMINAL_PROMPT".into(), "0".into())];
    t
}

/// git を実行して標準出力を返す。失敗したら標準エラーをエラーにする。
pub fn git(tool: &Tool, cwd: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut all: Vec<OsString> = vec!["-c".into(), "core.quotepath=false".into()];
    all.extend(args.iter().map(OsString::from));
    let out = dm_exec::run(tool, &all, cwd)?;
    if !out.success() {
        return Err(Error::tool(format!("git {}: {}", args.join(" "), out.stderr.trim())));
    }
    Ok(out.stdout)
}

/// `path` がリポジトリの最上位（作業コピーそのもの）か。
/// 別のリポジトリの中にあるだけのディレクトリは作業コピーとみなさない（親リポジトリの状態を誤って表示しないため）。
pub fn is_work_tree(tool: &Tool, path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let Ok(top) = git(tool, Some(path), &["rev-parse", "--show-toplevel"]) else { return false };
    match (std::fs::canonicalize(top.trim()), std::fs::canonicalize(path)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct HeadInfo {
    /// detached なら None
    pub branch: Option<String>,
    pub commit: String,
    pub subject: String,
    pub date: String,
    /// 追跡しているブランチ（`origin/main` など）
    pub upstream: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    /// 未コミットの変更（追跡外のファイルを含む）の数
    pub changes: usize,
}

pub fn head(tool: &Tool, path: &Path) -> Result<HeadInfo> {
    let line = git(tool, Some(path), &["log", "-1", "--format=%H%x1f%cI%x1f%s"])?;
    let mut parts = line.trim_end().splitn(3, '\u{1f}');
    let commit = parts.next().unwrap_or("").to_string();
    let date = parts.next().unwrap_or("").to_string();
    let subject = parts.next().unwrap_or("").to_string();
    let branch =
        git(tool, Some(path), &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok().map(|s| s.trim().to_string());
    let upstream = git(tool, Some(path), &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let (ahead, behind) = match &upstream {
        Some(_) => match git(tool, Some(path), &["rev-list", "--left-right", "--count", "HEAD...@{u}"]) {
            Ok(s) => {
                let mut it = s.split_whitespace().map(|n| n.parse::<u32>().ok());
                (it.next().flatten(), it.next().flatten())
            }
            Err(_) => (None, None),
        },
        None => (None, None),
    };
    let changes = git(tool, Some(path), &["status", "--porcelain"])?.lines().filter(|l| !l.is_empty()).count();
    Ok(HeadInfo { branch, commit, subject, date, upstream, ahead, behind, changes })
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

pub fn remotes(tool: &Tool, path: &Path) -> Result<Vec<Remote>> {
    let out = git(tool, Some(path), &["remote", "-v"])?;
    let mut list: Vec<Remote> = Vec::new();
    for line in out.lines() {
        let mut it = line.split_whitespace();
        if let (Some(name), Some(url)) = (it.next(), it.next())
            && !list.iter().any(|r| r.name == name)
        {
            list.push(Remote { name: name.into(), url: url.into() });
        }
    }
    Ok(list)
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub commit: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

/// 履歴（新しい順）。`rev` を省略すると HEAD。
pub fn log(tool: &Tool, path: &Path, rev: Option<&str>, limit: u32) -> Result<Vec<Commit>> {
    let n = format!("-n{}", limit.clamp(1, 1000));
    let mut args = vec!["log", &n, "--format=%H%x1f%an%x1f%cI%x1f%s"];
    if let Some(r) = rev {
        if r.starts_with('-') {
            return Err(Error::invalid(format!("rev {r:?} は使えません")));
        }
        args.push(r);
        args.push("--");
    }
    let out = git(tool, Some(path), &args)?;
    Ok(out
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let mut p = l.splitn(4, '\u{1f}');
            Commit {
                commit: p.next().unwrap_or("").into(),
                author: p.next().unwrap_or("").into(),
                date: p.next().unwrap_or("").into(),
                subject: p.next().unwrap_or("").into(),
            }
        })
        .collect())
}

/// 同期の対象リモート。
#[derive(Debug, Clone)]
pub struct RemoteSpec {
    pub name: String,
    pub url: String,
    pub primary: bool,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct SyncResult {
    /// `cloned` / `updated` / `fetched` / `skipped`
    pub action: &'static str,
    pub head: Option<HeadInfo>,
    pub warnings: Vec<String>,
}

/// ツールが管理する clone を同期する。
///
/// - 無ければ primary から clone し、他のリモートを追加する
/// - あればリモートの URL をそろえて fetch し、変更が無く上流があれば fast-forward する
pub fn sync_managed(tool: &Tool, dest: &Path, remotes: &[RemoteSpec], branch: Option<&str>) -> Result<SyncResult> {
    let primary =
        remotes.iter().find(|r| r.primary).or(remotes.first()).ok_or_else(|| Error::invalid("リモートがありません"))?;
    let mut warnings = Vec::new();
    let action = if !dest.join(".git").exists() {
        if dest.exists() && dest.read_dir().map(|mut d| d.next().is_some()).unwrap_or(false) {
            return Err(Error::invalid(format!(
                "{} は git の作業コピーではありません（空ではないため clone しません）",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
        }
        let dest_s = dest.to_string_lossy().to_string();
        let mut args = vec!["clone", "--origin", primary.name.as_str()];
        if let Some(b) = branch {
            args.extend(["--branch", b]);
        }
        args.extend(["--", primary.url.as_str(), dest_s.as_str()]);
        git(tool, None, &args)?;
        for r in remotes.iter().filter(|r| r.name != primary.name) {
            git(tool, Some(dest), &["remote", "add", &r.name, &r.url])?;
        }
        "cloned"
    } else {
        let current = remotes_map(tool, dest)?;
        for r in remotes {
            match current.iter().find(|c| c.name == r.name) {
                None => {
                    git(tool, Some(dest), &["remote", "add", &r.name, &r.url])?;
                }
                Some(c) if c.url != r.url => {
                    git(tool, Some(dest), &["remote", "set-url", &r.name, &r.url])?;
                    warnings.push(format!("リモート {} の URL を管理リポジトリの定義に合わせました", r.name));
                }
                Some(_) => {}
            }
        }
        let mut fetched = 0;
        for r in remotes {
            match git(tool, Some(dest), &["fetch", "--prune", "--tags", &r.name]) {
                Ok(_) => fetched += 1,
                Err(e) => warnings.push(format!("{} を fetch できません: {}", r.name, e.message)),
            }
        }
        if fetched == 0 {
            return Err(Error::tool(format!("どのリモートからも fetch できません: {}", warnings.join(" / "))));
        }
        let info = head(tool, dest)?;
        if info.changes > 0 {
            warnings.push("未コミットの変更があるため fast-forward しません".into());
            "fetched"
        } else if info.upstream.is_some() && info.behind.unwrap_or(0) > 0 {
            git(tool, Some(dest), &["merge", "--ff-only", "@{u}"])?;
            "updated"
        } else {
            "fetched"
        }
    };
    Ok(SyncResult { action, head: Some(head(tool, dest)?), warnings })
}

fn remotes_map(tool: &Tool, path: &Path) -> Result<Vec<Remote>> {
    // fetch 用の URL だけを見る
    let out = git(tool, Some(path), &["remote", "-v"])?;
    Ok(out
        .lines()
        .filter(|l| l.ends_with("(fetch)"))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some(Remote { name: it.next()?.into(), url: it.next()?.into() })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn t() -> Tool {
        tool(None, Path::new("."))
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dm-git-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn commit(tool: &Tool, dir: &Path, file: &str, msg: &str) {
        std::fs::write(dir.join(file), msg).unwrap();
        git(tool, Some(dir), &["add", "."]).unwrap();
        git(
            tool,
            Some(dir),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                msg,
            ],
        )
        .unwrap();
    }

    #[test]
    fn clones_fetches_and_fast_forwards() {
        let tool = t();
        let base = temp("sync");
        let upstream = base.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        git(&tool, Some(&upstream), &["init", "-q", "-b", "main"]).unwrap();
        commit(&tool, &upstream, "a.txt", "first");

        let dest = base.join("clone");
        let remotes = [RemoteSpec { name: "origin".into(), url: upstream.to_string_lossy().into(), primary: true }];
        let r = sync_managed(&tool, &dest, &remotes, None).unwrap();
        assert_eq!(r.action, "cloned");
        assert_eq!(r.head.as_ref().unwrap().subject, "first");
        assert!(is_work_tree(&tool, &dest));

        commit(&tool, &upstream, "b.txt", "second");
        let r = sync_managed(&tool, &dest, &remotes, None).unwrap();
        assert_eq!(r.action, "updated");
        let h = r.head.unwrap();
        assert_eq!(h.subject, "second");
        assert_eq!(h.branch.as_deref(), Some("main"));
        assert_eq!(h.upstream.as_deref(), Some("origin/main"));
        assert_eq!((h.ahead, h.behind, h.changes), (Some(0), Some(0), 0));

        let entries = log(&tool, &dest, None, 10).unwrap();
        assert_eq!(entries.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["second", "first"]);
        assert!(log(&tool, &dest, Some("--all"), 1).is_err());
        assert_eq!(super::remotes(&tool, &dest).unwrap()[0].name, "origin");

        std::fs::write(dest.join("dirty.txt"), "x").unwrap();
        let r = sync_managed(&tool, &dest, &remotes, None).unwrap();
        assert_eq!(r.action, "fetched");
        assert_eq!(r.head.unwrap().changes, 1);
        std::fs::remove_dir_all(&base).ok();
    }
}
