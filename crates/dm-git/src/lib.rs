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
            return Err(Error::invalid(dm_core::tr!("rev {r:?} は使えません", "rev {r:?} cannot be used")));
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

/// rev をコミット ID にする。
pub fn rev_parse(tool: &Tool, path: &Path, rev: &str) -> Result<String> {
    if rev.starts_with('-') {
        return Err(Error::invalid(dm_core::tr!("rev {rev:?} は使えません", "rev {rev:?} cannot be used")));
    }
    Ok(git(tool, Some(path), &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")])?.trim().to_string())
}

/// `base..head` のコミット（古い順）。
pub fn commits_between(tool: &Tool, path: &Path, base: &str, head: &str) -> Result<Vec<Commit>> {
    let range = format!("{base}..{head}");
    let out = git(tool, Some(path), &["log", "--reverse", "--format=%H%x1f%an%x1f%cI%x1f%s", &range])?;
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

/// `rev` のコミットがリポジトリにあるか。
pub fn has_commit(tool: &Tool, path: &Path, rev: &str) -> bool {
    !rev.starts_with('-') && git(tool, Some(path), &["cat-file", "-e", &format!("{rev}^{{commit}}")]).is_ok()
}

/// 差分の中のファイル 1 件。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// 名前を変えたときの元の名前
    pub old_path: Option<String>,
    /// `A` / `M` / `D` / `R` / `C` / `T`
    pub status: String,
    /// バイナリなら None
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Diff {
    pub base: String,
    pub head: String,
    pub files: Vec<FileChange>,
    /// unified diff（`max_bytes` で打ち切る）
    pub patch: String,
    pub truncated: bool,
}

/// `base` と `head` の差分。`file` を指定するとそのファイルだけのパッチにする（ファイル一覧は全体）。
pub fn diff(tool: &Tool, path: &Path, base: &str, head: &str, file: Option<&str>, max_bytes: usize) -> Result<Diff> {
    for r in [base, head] {
        if r.starts_with('-') {
            return Err(Error::invalid(dm_core::tr!("rev {r:?} は使えません", "rev {r:?} cannot be used")));
        }
    }
    let status = git(tool, Some(path), &["diff", "--no-ext-diff", "-M", "--name-status", "-z", base, head])?;
    let numstat = git(tool, Some(path), &["diff", "--no-ext-diff", "-M", "--numstat", "-z", base, head])?;
    let mut files = parse_name_status(&status);
    for (f, (a, d)) in files.iter_mut().zip(parse_numstat(&numstat)) {
        f.additions = a;
        f.deletions = d;
    }
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "-M", base, head];
    if let Some(f) = file {
        args.push("--");
        args.push(f);
    }
    let mut patch = git(tool, Some(path), &args)?;
    let truncated = patch.len() > max_bytes;
    if truncated {
        let mut end = max_bytes;
        while !patch.is_char_boundary(end) {
            end -= 1;
        }
        patch.truncate(end);
    }
    Ok(Diff { base: base.into(), head: head.into(), files, patch, truncated })
}

/// `--name-status -z`: `M\0path\0` / `R100\0old\0new\0`
fn parse_name_status(out: &str) -> Vec<FileChange> {
    let mut it = out.split('\0').filter(|s| !s.is_empty());
    let mut files = Vec::new();
    while let Some(code) = it.next() {
        let status = code.chars().next().unwrap_or('M').to_string();
        let (old_path, path) = if status == "R" || status == "C" {
            let old = it.next().unwrap_or("").to_string();
            (Some(old), it.next().unwrap_or("").to_string())
        } else {
            (None, it.next().unwrap_or("").to_string())
        };
        files.push(FileChange { path, old_path, status, additions: None, deletions: None });
    }
    files
}

/// `--numstat -z`: `a\td\tpath\0` / `a\td\t\0old\0new\0`（バイナリは `-\t-`）
fn parse_numstat(out: &str) -> Vec<(Option<u32>, Option<u32>)> {
    let mut it = out.split('\0');
    let mut v = Vec::new();
    while let Some(rec) = it.next() {
        if rec.is_empty() {
            continue;
        }
        let mut p = rec.splitn(3, '\t');
        let a = p.next().and_then(|x| x.parse().ok());
        let d = p.next().and_then(|x| x.parse().ok());
        if p.next().unwrap_or("").is_empty() {
            // 名前の変更: 続く 2 つが元の名前と新しい名前
            it.next();
            it.next();
        }
        v.push((a, d));
    }
    v
}

/// 提案用の作業コピーを作る。`src`（作業コピー）を別ディレクトリへ clone し、`base` から `branch` を作る。
/// 元の作業コピーには何も書き込まない。
pub fn prepare_workdir(tool: &Tool, src: &Path, dest: &Path, base: &str, branch: &str) -> Result<String> {
    if dest.exists() {
        return Err(Error::invalid(dm_core::tr!("{} は既にあります", "{} already exists", dest.display())));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    let src_s = src.to_string_lossy().to_string();
    let dest_s = dest.to_string_lossy().to_string();
    git(tool, None, &["clone", "-q", "--no-hardlinks", "--no-checkout", "--", &src_s, &dest_s])?;
    let base_commit = rev_parse(tool, src, base)?;
    git(tool, Some(dest), &["checkout", "-q", "-b", branch, &base_commit])?;
    Ok(base_commit)
}

/// 指定したパスだけをコミットする（他にステージされている変更は含めない）。変更が無ければ None。
pub fn commit_paths(tool: &Tool, repo: &Path, paths: &[&Path], message: &str, sign: bool) -> Result<Option<String>> {
    let rels: Vec<String> =
        paths.iter().map(|p| p.strip_prefix(repo).unwrap_or(p).to_string_lossy().replace('\\', "/")).collect();
    let mut add = vec!["add", "--"];
    add.extend(rels.iter().map(String::as_str));
    git(tool, Some(repo), &add)?;
    let mut diff = vec!["diff", "--cached", "--name-only", "--"];
    diff.extend(rels.iter().map(String::as_str));
    if git(tool, Some(repo), &diff)?.trim().is_empty() {
        return Ok(None);
    }
    let mut commit = vec!["commit", "-q", "-m", message];
    if sign {
        commit.push("-S");
    }
    commit.push("--only");
    commit.push("--");
    commit.extend(rels.iter().map(String::as_str));
    git(tool, Some(repo), &commit)?;
    Ok(Some(rev_parse(tool, repo, "HEAD")?))
}

/// git の設定値（無ければ None）。
pub fn config_get(tool: &Tool, repo: &Path, key: &str) -> Option<String> {
    git(tool, Some(repo), &["config", "--get", key]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// コミットの署名の検証結果。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// git の `%G?`（`G` = 有効、`N` = 署名なし など）
    pub status: String,
    /// 署名者（SSH 署名では allowed_signers のプリンシパル）
    pub signer: String,
    pub key: String,
}

impl Signature {
    pub fn is_good(&self) -> bool {
        self.status == "G"
    }
}

/// コミットの署名を検証する。`allowed_signers` は SSH 署名の検証に使う許可リスト。
pub fn signature(tool: &Tool, repo: &Path, commit: &str, allowed_signers: Option<&Path>) -> Result<Signature> {
    let cfg = allowed_signers.map(|p| format!("gpg.ssh.allowedSignersFile={}", p.to_string_lossy().replace('\\', "/")));
    let mut args: Vec<&str> = Vec::new();
    if let Some(c) = &cfg {
        args.extend(["-c", c.as_str()]);
    }
    args.extend(["log", "-1", "--format=%G?%x1f%GS%x1f%GK", commit, "--"]);
    let out = git(tool, Some(repo), &args)?;
    let mut p = out.trim_end().splitn(3, '\u{1f}');
    Ok(Signature {
        status: p.next().unwrap_or("N").to_string(),
        signer: p.next().unwrap_or("").to_string(),
        key: p.next().unwrap_or("").to_string(),
    })
}

/// ファイルを追加したコミット（最新）。
pub fn commit_adding(tool: &Tool, repo: &Path, file: &Path) -> Result<Option<String>> {
    let rel = file.strip_prefix(repo).unwrap_or(file).to_string_lossy().replace('\\', "/");
    let out = git(tool, Some(repo), &["log", "-1", "--diff-filter=A", "--format=%H", "--", &rel])?;
    Ok(Some(out.trim().to_string()).filter(|s| !s.is_empty()))
}

/// ファイルに未コミットの変更があるか（追跡外を含む）。
pub fn is_dirty(tool: &Tool, repo: &Path, file: &Path) -> Result<bool> {
    let rel = file.strip_prefix(repo).unwrap_or(file).to_string_lossy().replace('\\', "/");
    Ok(!git(tool, Some(repo), &["status", "--porcelain", "--", &rel])?.trim().is_empty())
}

/// 注釈付きタグを作る。
pub fn create_tag(tool: &Tool, repo: &Path, name: &str, commit: &str, message: &str) -> Result<()> {
    if name.starts_with('-') {
        return Err(Error::invalid(dm_core::tr!("タグ名 {name:?} は使えません", "Tag name {name:?} cannot be used")));
    }
    git(tool, Some(repo), &["tag", "-a", "-m", message, name, commit])?;
    Ok(())
}

/// `-c key=value` を付けて git を実行する（資格情報ヘルパーの指定など。ユーザーの git 設定は変えない）。
pub fn git_with(tool: &Tool, cwd: Option<&Path>, config: &[String], args: &[&str]) -> Result<String> {
    let mut all: Vec<&str> = Vec::new();
    for c in config {
        all.push("-c");
        all.push(c);
    }
    all.extend(args);
    git(tool, cwd, &all)
}

/// `refspec` を `url` へ push する（force はしない）。
pub fn push(tool: &Tool, repo: &Path, url: &str, refspec: &str) -> Result<()> {
    push_with(tool, repo, url, refspec, &[])
}

/// 設定を付けて push する（force はしない）。
pub fn push_with(tool: &Tool, repo: &Path, url: &str, refspec: &str, config: &[String]) -> Result<()> {
    if refspec.starts_with('+') || refspec.starts_with('-') {
        return Err(Error::denied(dm_core::text!("force push はしません", "Force push is not performed").get()));
    }
    git_with(tool, Some(repo), config, &["push", "--porcelain", "--", url, refspec])?;
    Ok(())
}

/// リモートの ref が指すコミット（無ければ None）。
pub fn ls_remote(tool: &Tool, url: &str, git_ref: &str) -> Result<Option<String>> {
    ls_remote_with(tool, url, git_ref, &[])
}

/// 設定を付けて ls-remote する。
pub fn ls_remote_with(tool: &Tool, url: &str, git_ref: &str, config: &[String]) -> Result<Option<String>> {
    let peeled = format!("{git_ref}^{{}}");
    let out = git_with(tool, None, config, &["ls-remote", "--", url, git_ref, &peeled])?;
    // 注釈付きタグは `^{}` の行が実際のコミット
    let mut found = None;
    for line in out.lines() {
        let mut it = line.split_whitespace();
        if let (Some(id), Some(name)) = (it.next(), it.next()) {
            if name == format!("{git_ref}^{{}}") {
                return Ok(Some(id.to_string()));
            }
            if name == git_ref {
                found = Some(id.to_string());
            }
        }
    }
    Ok(found)
}

/// `ancestor` が `descendant` の祖先（または同じコミット）か。push が fast-forward になるかの判定に使う。
pub fn is_ancestor(tool: &Tool, repo: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
    for r in [ancestor, descendant] {
        if r.starts_with('-') {
            return Err(Error::invalid(dm_core::tr!("rev {r:?} は使えません", "rev {r:?} cannot be used")));
        }
    }
    let args: Vec<OsString> =
        ["merge-base", "--is-ancestor", ancestor, descendant].iter().map(OsString::from).collect();
    let out = dm_exec::run(tool, &args, Some(repo))?;
    match out.exit_code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Error::tool(format!("git merge-base --is-ancestor: {}", out.stderr.trim()))),
    }
}

/// リモートの ref を取得する（ローカルの ref は変えない。FETCH_HEAD だけが更新される）。
pub fn fetch_ref_with(tool: &Tool, repo: &Path, url: &str, git_ref: &str, config: &[String]) -> Result<()> {
    if git_ref.starts_with('-') || url.starts_with('-') {
        return Err(Error::invalid(dm_core::tr!("ref {git_ref:?} は使えません", "ref {git_ref:?} cannot be used")));
    }
    git_with(tool, Some(repo), config, &["fetch", "-q", "--no-tags", "--", url, git_ref]).map(|_| ())
}

/// リモート（名前か URL）の `src` を手元の `dst` に取得する（`dst` は強制的に更新する。手元専用の ref に使う）。
pub fn fetch_into(tool: &Tool, repo: &Path, remote: &str, src: &str, dst: &str, config: &[String]) -> Result<()> {
    for x in [remote, src, dst] {
        if x.starts_with('-') || x.contains(':') && x != remote || x.is_empty() {
            return Err(Error::invalid(dm_core::tr!("ref {x:?} は使えません", "ref {x:?} cannot be used")));
        }
    }
    let spec = format!("+{src}:{dst}");
    git_with(tool, Some(repo), config, &["fetch", "-q", "--no-tags", "--", remote, &spec]).map(|_| ())
}

/// 2 つの rev の共通の祖先。
pub fn merge_base(tool: &Tool, repo: &Path, a: &str, b: &str) -> Result<String> {
    if a.starts_with('-') || b.starts_with('-') {
        return Err(Error::invalid(dm_core::text!("rev が不正です", "Invalid rev").get()));
    }
    Ok(git(tool, Some(repo), &["merge-base", a, b])?.trim().to_string())
}

/// リモートの既定のブランチ・ブランチ・タグ（接続の確認に使う。取得はしない）。
#[derive(Serialize, Debug, Clone, Default)]
pub struct RemoteRefs {
    /// 既定のブランチ（`HEAD` が指すブランチ。分からなければ None）
    pub default_branch: Option<String>,
    pub branches: Vec<String>,
    pub tags: Vec<String>,
}

/// `git ls-remote --symref` でリモートの ref を読む。`config` は資格情報ヘルパーなどの設定。
pub fn ls_remote_refs(tool: &Tool, url: &str, config: &[String]) -> Result<RemoteRefs> {
    if url.starts_with('-') {
        return Err(Error::invalid(dm_core::tr!("URL {url:?} は使えません", "URL {url:?} cannot be used")));
    }
    let out = git_with(tool, None, config, &["ls-remote", "--symref", "--", url])?;
    let mut refs = RemoteRefs::default();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("ref: ") {
            // ref: refs/heads/main<TAB>HEAD
            let mut it = rest.split('\t');
            if let (Some(target), Some("HEAD")) = (it.next(), it.next()) {
                refs.default_branch = target.strip_prefix("refs/heads/").map(str::to_string);
            }
            continue;
        }
        let Some(name) = line.split('\t').nth(1) else { continue };
        if let Some(b) = name.strip_prefix("refs/heads/") {
            refs.branches.push(b.to_string());
        } else if let Some(t) = name.strip_prefix("refs/tags/")
            && !t.ends_with("^{}")
        {
            refs.tags.push(t.to_string());
        }
    }
    Ok(refs)
}

/// リモートのタグの名前の一覧（`refs/tags/` を除いた名前。注釈付きタグの `^{}` は除く）。
pub fn ls_remote_tags(tool: &Tool, url: &str) -> Result<Vec<String>> {
    if url.starts_with('-') {
        return Err(Error::invalid(dm_core::tr!("URL {url:?} は使えません", "URL {url:?} cannot be used")));
    }
    let out = git(tool, None, &["ls-remote", "--tags", "--refs", "--", url])?;
    Ok(out
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter_map(|n| n.strip_prefix("refs/tags/"))
        .map(str::to_string)
        .collect())
}

// ---------------------------------------------------------------- 観測（読み取りのみ）

/// ref 1 つ（ブランチ・タグ）。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct RefInfo {
    /// `prefix` を除いた名前（例: `origin/v1.7`、`v1.7.0`）
    pub name: String,
    /// 指すコミット（注釈付きタグは中身のコミット）
    pub commit: String,
    /// コミットの日時（UNIX 秒）
    pub commit_time: i64,
    /// タグを作った日時（注釈付きタグ。軽量タグはコミットの日時）
    pub created_time: i64,
    pub subject: String,
}

/// `prefix`（例: `refs/remotes/origin/`、`refs/tags/`）の下の ref。`merged` を指定すると、その rev から到達できるものだけ。
pub fn list_refs(tool: &Tool, repo: &Path, prefix: &str, merged: Option<&str>) -> Result<Vec<RefInfo>> {
    if prefix.starts_with('-') || merged.is_some_and(|m| m.starts_with('-')) {
        return Err(Error::invalid(dm_core::tr!("ref {prefix:?} は使えません", "ref {prefix:?} cannot be used")));
    }
    let fmt = "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(committerdate:unix)%1f%(*committerdate:unix)%1f%(creatordate:unix)%1f%(subject)";
    let merged_arg = merged.map(|m| format!("--merged={m}"));
    let mut args = vec!["for-each-ref", fmt];
    if let Some(m) = &merged_arg {
        args.push(m);
    }
    args.push(prefix);
    let out = git(tool, Some(repo), &args)?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.splitn(7, '\u{1f}').collect();
            if p.len() < 7 {
                return None;
            }
            let name = p[0].strip_prefix(prefix).unwrap_or(p[0]).to_string();
            let (commit, ctime) =
                if p[2].is_empty() { (p[1], p[3]) } else { (p[2], if p[4].is_empty() { p[3] } else { p[4] }) };
            Some(RefInfo {
                name,
                commit: commit.to_string(),
                commit_time: ctime.parse().unwrap_or(0),
                created_time: p[5].parse().unwrap_or(0),
                subject: p[6].to_string(),
            })
        })
        .collect())
}

/// `a...b` の (a にだけあるコミット数, b にだけあるコミット数)。
pub fn ahead_behind(tool: &Tool, repo: &Path, a: &str, b: &str) -> Result<(u32, u32)> {
    if a.starts_with('-') || b.starts_with('-') {
        return Err(Error::invalid(dm_core::text!("rev が不正です", "Invalid rev").get()));
    }
    let out = git(tool, Some(repo), &["rev-list", "--left-right", "--count", &format!("{a}...{b}"), "--"])?;
    let mut it = out.split_whitespace().map(|n| n.parse::<u32>().unwrap_or(0));
    Ok((it.next().unwrap_or(0), it.next().unwrap_or(0)))
}

/// シンボリック ref の先（例: `refs/remotes/origin/HEAD` → `origin/main`）。
pub fn symbolic_ref(tool: &Tool, repo: &Path, name: &str) -> Option<String> {
    git(tool, Some(repo), &["symbolic-ref", "--quiet", "--short", name]).ok().map(|s| s.trim().to_string())
}

/// `rev` の時点のファイルの内容（無ければ None）。
pub fn show_file(tool: &Tool, repo: &Path, rev: &str, path: &str) -> Option<String> {
    if rev.starts_with('-') {
        return None;
    }
    git(tool, Some(repo), &["show", &format!("{rev}:{path}")]).ok()
}

/// `rev` の時点のすべてのファイルのパス（`/` 区切り）。
pub fn tree_files(tool: &Tool, repo: &Path, rev: &str) -> Result<Vec<String>> {
    if rev.starts_with('-') {
        return Err(Error::invalid(dm_core::tr!("rev {rev:?} は使えません", "rev {rev:?} cannot be used")));
    }
    let out = git(tool, Some(repo), &["ls-tree", "-r", "--name-only", "-z", rev])?;
    Ok(out.split('\0').filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// `rev` の時点の、ディレクトリ直下の名前（`dir` が空ならリポジトリの最上位）。
pub fn tree_names(tool: &Tool, repo: &Path, rev: &str, dir: &str) -> Result<Vec<String>> {
    if rev.starts_with('-') {
        return Err(Error::invalid(dm_core::tr!("rev {rev:?} は使えません", "rev {rev:?} cannot be used")));
    }
    let spec = if dir.is_empty() { rev.to_string() } else { format!("{rev}:{}", dir.trim_end_matches('/')) };
    let out = git(tool, Some(repo), &["ls-tree", "--name-only", &spec])?;
    Ok(out.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// `rev` の時点の `dir`（リポジトリからの相対パス。空なら全体）の中身を `dest` に書き出す。
/// 一時的なインデックス（`GIT_INDEX_FILE`）を使うので、リポジトリのインデックスと作業ツリーは変えない。
/// `dest` は作り直す。改行は変えない（`core.autocrlf` の設定によらず、コミットの中身のまま書き出す）。
pub fn export_dir(tool: &Tool, repo: &Path, rev: &str, dir: &str, dest: &Path) -> Result<()> {
    let dir = dir.trim_matches('/');
    if rev.starts_with('-') || dir.split('/').any(|s| s == "..") {
        return Err(Error::invalid(dm_core::tr!("{rev}:{dir} は使えません", "{rev}:{dir} cannot be used")));
    }
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest).map_err(|e| Error::io_at(dest, e))?;
    let index = dest.with_extension("dm-index");
    let mut t = tool.clone();
    t.set_env.push(("GIT_INDEX_FILE".into(), index.to_string_lossy().into_owned()));
    let tree = if dir.is_empty() { rev.to_string() } else { format!("{rev}:{dir}") };
    let prefix = format!("--prefix={}/", dest.to_string_lossy().replace('\\', "/").trim_end_matches('/'));
    let out = git(&t, Some(repo), &["read-tree", &tree])
        .and_then(|_| git(&t, Some(repo), &["-c", "core.autocrlf=false", "checkout-index", "-a", "-f", &prefix]));
    let _ = std::fs::remove_file(&index);
    out.map(|_| ())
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
    let primary = remotes
        .iter()
        .find(|r| r.primary)
        .or(remotes.first())
        .ok_or_else(|| Error::invalid(dm_core::text!("リモートがありません", "There is no remote").get()))?;
    let mut warnings = Vec::new();
    let action = if !dest.join(".git").exists() {
        if dest.exists() && dest.read_dir().map(|mut d| d.next().is_some()).unwrap_or(false) {
            return Err(Error::invalid(dm_core::tr!(
                "{} は git の作業コピーではありません（空ではないため clone しません）",
                "{} is not a git working copy (not cloning because it is not empty)",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
        }
        let dest_s = dest.to_string_lossy().to_string();
        let mut args = vec!["clone", "-q", "--origin", primary.name.as_str()];
        // Windows では深いパス（zabbix のソースなど）で checkout に失敗するため、長いパスを許す（clone の設定として残る）
        if cfg!(windows) {
            args.extend(["-c", "core.longpaths=true"]);
        }
        if let Some(b) = branch {
            args.extend(["--branch", b]);
        }
        args.extend(["--", primary.url.as_str(), dest_s.as_str()]);
        git(tool, None, &args)?;
        for r in remotes.iter().filter(|r| r.name != primary.name) {
            git(tool, Some(dest), &["remote", "add", &r.name, &r.url])?;
            // 他のリモート（ミラーなど）も取得しておく（リモート間の差を見るため）
            if let Err(e) = git(tool, Some(dest), &["fetch", "--tags", &r.name]) {
                warnings.push(dm_core::tr!("{} を fetch できません: {}", "Cannot fetch {}: {}", r.name, e.message));
            }
        }
        "cloned"
    } else {
        if cfg!(windows) && git(tool, Some(dest), &["config", "--local", "--get", "core.longpaths"]).is_err() {
            git(tool, Some(dest), &["config", "--local", "core.longpaths", "true"])?;
        }
        let current = remotes_map(tool, dest)?;
        for r in remotes {
            match current.iter().find(|c| c.name == r.name) {
                None => {
                    git(tool, Some(dest), &["remote", "add", &r.name, &r.url])?;
                }
                Some(c) if c.url != r.url => {
                    git(tool, Some(dest), &["remote", "set-url", &r.name, &r.url])?;
                    warnings.push(dm_core::tr!(
                        "リモート {} の URL を管理リポジトリの定義に合わせました",
                        "Updated the URL of remote {} to match the management repository",
                        r.name
                    ));
                }
                Some(_) => {}
            }
        }
        let mut fetched = 0;
        for r in remotes {
            match git(tool, Some(dest), &["fetch", "--prune", "--tags", &r.name]) {
                Ok(_) => fetched += 1,
                Err(e) => {
                    warnings.push(dm_core::tr!("{} を fetch できません: {}", "Cannot fetch {}: {}", r.name, e.message))
                }
            }
        }
        if fetched == 0 {
            return Err(Error::tool(dm_core::tr!(
                "どのリモートからも fetch できません: {}",
                "Cannot fetch from any remote: {}",
                warnings.join(" / ")
            )));
        }
        let info = head(tool, dest)?;
        if info.changes > 0 {
            warnings.push(
                dm_core::text!(
                    "未コミットの変更があるため fast-forward しません",
                    "Not fast-forwarding because there are uncommitted changes"
                )
                .get()
                .into(),
            );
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
    fn exports_a_directory_without_touching_the_index() {
        let tool = t();
        let dir = temp("export");
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join("src/go/cmd")).unwrap();
        git(&tool, Some(&repo), &["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(repo.join("src/go/go.mod"), "module x\n").unwrap();
        std::fs::write(repo.join("src/go/cmd/main.go"), "package main\n").unwrap();
        commit(&tool, &repo, "README", "one");
        let rev = rev_parse(&tool, &repo, "HEAD").unwrap();
        // 作業ツリーの変更（インデックスに足したもの）はそのまま残る
        std::fs::write(repo.join("README"), "changed").unwrap();
        git(&tool, Some(&repo), &["add", "README"]).unwrap();
        let dest = dir.join("out").join("src/go");
        export_dir(&tool, &repo, &rev, "src/go", &dest).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("go.mod")).unwrap(), "module x\n");
        assert!(dest.join("cmd/main.go").is_file());
        assert!(!dest.join("README").exists(), "指定したディレクトリの中だけ");
        assert!(!dest.with_extension("dm-index").exists(), "一時的なインデックスは消す");
        let staged = git(&tool, Some(&repo), &["diff", "--cached", "--name-only"]).unwrap();
        assert_eq!(staged.trim(), "README", "リポジトリのインデックスは変えない");
        assert!(export_dir(&tool, &repo, &rev, "../x", &dest).is_err());
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn diffs_files_and_patch() {
        let tool = t();
        let dir = temp("diff");
        git(&tool, Some(&dir), &["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(dir.join("keep.txt"), "a\nb\nc\nd\ne\nf\n").unwrap();
        commit(&tool, &dir, "pom.xml", "<v>1</v>\n");
        let base = rev_parse(&tool, &dir, "HEAD").unwrap();
        std::fs::write(dir.join("pom.xml"), "<v>2</v>\n").unwrap();
        git(&tool, Some(&dir), &["mv", "keep.txt", "moved file.txt"]).unwrap();
        std::fs::write(dir.join("bin.dat"), [0u8, 1, 2, 0]).unwrap();
        commit(&tool, &dir, "new.txt", "x\n");
        let head = rev_parse(&tool, &dir, "HEAD").unwrap();

        assert!(has_commit(&tool, &dir, &head));
        assert!(!has_commit(&tool, &dir, "0000000000000000000000000000000000000001"));
        let d = diff(&tool, &dir, &base, &head, None, 1 << 20).unwrap();
        let by = |p: &str| d.files.iter().find(|f| f.path == p).unwrap_or_else(|| panic!("{p}: {:?}", d.files));
        assert_eq!(
            (by("pom.xml").status.as_str(), by("pom.xml").additions, by("pom.xml").deletions),
            ("M", Some(1), Some(1))
        );
        let m = by("moved file.txt");
        assert_eq!((m.status.as_str(), m.old_path.as_deref()), ("R", Some("keep.txt")));
        assert_eq!((by("bin.dat").status.as_str(), by("bin.dat").additions), ("A", None));
        assert_eq!(by("new.txt").additions, Some(1));
        assert!(d.patch.contains("+<v>2</v>") && !d.truncated);

        let one = diff(&tool, &dir, &base, &head, Some("pom.xml"), 1 << 20).unwrap();
        assert!(one.patch.contains("pom.xml") && !one.patch.contains("new.txt"));
        assert_eq!(one.files.len(), 4);
        assert!(diff(&tool, &dir, &base, &head, None, 10).unwrap().truncated);
        assert!(diff(&tool, &dir, "--output=x", &head, None, 10).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// SSH 鍵で署名したテスト用リポジトリ（鍵が作れない環境では None）。
    pub(crate) fn signed_repo(tool: &Tool, dir: &Path) -> Option<PathBuf> {
        let key = dir.join("key");
        let ok = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "t@example.invalid", "-f"])
            .arg(&key)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return None;
        }
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(tool, Some(&repo), &["init", "-q", "-b", "main"]).unwrap();
        let key_s = key.to_string_lossy().replace('\\', "/");
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@example.invalid"),
            ("gpg.format", "ssh"),
            ("user.signingkey", key_s.as_str()),
            ("commit.gpgsign", "false"),
        ] {
            git(tool, Some(&repo), &["config", k, v]).unwrap();
        }
        let pubkey = std::fs::read_to_string(dir.join("key.pub")).unwrap();
        std::fs::write(dir.join("allowed_signers"), format!("t@example.invalid namespaces=\"git\" {}", pubkey.trim()))
            .unwrap();
        Some(repo)
    }

    #[test]
    fn reads_remote_refs() {
        let tool = tool(None, Path::new("."));
        let dir = std::env::temp_dir().join(format!("dm-git-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&tool, Some(&dir), &["init", "-q", "-b", "trunk"]).unwrap();
        commit(&tool, &dir, "a.txt", "first");
        git(&tool, Some(&dir), &["branch", "v1"]).unwrap();
        git(&tool, Some(&dir), &["tag", "-a", "-m", "r", "v1.0"]).unwrap();
        let url = dir.to_string_lossy().replace('\\', "/");
        let r = ls_remote_refs(&tool, &url, &[]).unwrap();
        assert_eq!(r.default_branch.as_deref(), Some("trunk"));
        assert_eq!(r.branches, ["trunk", "v1"]);
        assert_eq!(r.tags, ["v1.0"]);
        assert!(ls_remote_refs(&tool, &dir.join("nope").to_string_lossy(), &[]).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn commits_signs_pushes_and_tags() {
        let tool = t();
        let base = temp("sign");
        let Some(repo) = signed_repo(&tool, &base) else {
            eprintln!("ssh-keygen が使えないため省略");
            return;
        };
        let a = repo.join("a.txt");
        std::fs::write(&a, "1").unwrap();
        std::fs::write(repo.join("other.txt"), "staged but not ours").unwrap();
        git(&tool, Some(&repo), &["add", "other.txt"]).unwrap();
        let c1 = commit_paths(&tool, &repo, &[&a], "unsigned", false).unwrap().unwrap();
        assert!(is_dirty(&tool, &repo, &repo.join("other.txt")).unwrap(), "指定外のファイルはコミットしない");
        assert_eq!(commit_paths(&tool, &repo, &[&a], "no change", false).unwrap(), None);
        let b = repo.join("b.txt");
        std::fs::write(&b, "2").unwrap();
        let c2 = commit_paths(&tool, &repo, &[&b], "signed", true).unwrap().unwrap();
        assert_eq!(commit_adding(&tool, &repo, &b).unwrap().as_deref(), Some(c2.as_str()));

        let allowed = base.join("allowed_signers");
        let s1 = signature(&tool, &repo, &c1, Some(&allowed)).unwrap();
        assert_eq!(s1.status, "N");
        let s2 = signature(&tool, &repo, &c2, Some(&allowed)).unwrap();
        assert!(s2.is_good(), "{s2:?}");
        assert_eq!(s2.signer, "t@example.invalid");

        let remote = base.join("remote.git");
        git(&tool, None, &["init", "-q", "--bare", &remote.to_string_lossy()]).unwrap();
        let url = remote.to_string_lossy().replace('\\', "/");
        push(&tool, &repo, &url, &format!("{c2}:refs/heads/env/dev")).unwrap();
        assert_eq!(ls_remote(&tool, &url, "refs/heads/env/dev").unwrap().as_deref(), Some(c2.as_str()));
        create_tag(&tool, &repo, "app/1", &c2, "release").unwrap();
        push(&tool, &repo, &url, "refs/tags/app/1:refs/tags/app/1").unwrap();
        assert_eq!(ls_remote(&tool, &url, "refs/tags/app/1").unwrap().as_deref(), Some(c2.as_str()));
        assert!(push(&tool, &repo, &url, &format!("+{c1}:refs/heads/env/dev")).is_err());
        assert!(
            push(&tool, &repo, &url, &format!("{c1}:refs/heads/env/dev")).is_err(),
            "fast-forward でない push は拒否"
        );

        let work = base.join("work");
        let base_commit = prepare_workdir(&tool, &repo, &work, "HEAD", "dm/CR-1").unwrap();
        assert_eq!(base_commit, c2);
        assert_eq!(head(&tool, &work).unwrap().branch.as_deref(), Some("dm/CR-1"));
        assert!(commits_between(&tool, &work, &c1, &c2).unwrap().len() == 1);
        std::fs::remove_dir_all(&base).ok();
    }
}
