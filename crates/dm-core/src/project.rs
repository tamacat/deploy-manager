//! 管理リポジトリの読み込みと検証（docs/design.md 5.1、docs/adr/0007-project-hierarchy.md）。
//!
//! ```text
//! <管理リポジトリ>/
//!   project.toml
//!   envs/<env>.toml
//!   forges/<forge-id>.toml
//!   clouds/<cloud-id>.toml
//!   registries/<registry-id>.toml
//!   channels/<channel-id>.toml
//!   roles.toml
//!   systems/<system>/system.toml           システム（ソース管理の連携・系列・成果物）
//!   systems/<system>/deploy/<env>.toml     環境ごとのデプロイ管理の連携
//!   systems/<system>/config.schema.toml
//!   systems/<system>/config/base/
//!   systems/<system>/config/overlays/<env>/
//! ```
//!
//! 形式の誤り（TOML の構文、未知のキー）は読み込みエラーにする。
//! 参照の不整合（存在しない環境・Forge など）は [`Issue`] として集め、読み込み自体は続ける。

use crate::error::{Error, Result};
use crate::id::is_valid_id;
use crate::model::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// 検証で見つかった問題。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// `error` / `warning`
    pub level: &'static str,
    /// 管理リポジトリからの相対パス
    pub location: String,
    pub message: String,
}

impl Issue {
    fn error(location: impl Into<String>, message: impl Into<String>) -> Self {
        Self { level: "error", location: location.into(), message: message.into() }
    }
    fn warning(location: impl Into<String>, message: impl Into<String>) -> Self {
        Self { level: "warning", location: location.into(), message: message.into() }
    }
}

#[derive(Debug, Clone)]
pub struct Env {
    pub id: String,
    pub def: EnvFile,
}

#[derive(Debug, Clone)]
pub struct App {
    pub id: String,
    /// `systems/<system>/` の絶対パス
    pub dir: PathBuf,
    pub def: AppFile,
    /// 環境 ID → Deployment
    pub deploys: BTreeMap<String, DeployFile>,
    pub schema: SchemaFile,
    /// このシステム が存在する環境（プロジェクトの環境の順序に並べたもの）
    pub envs: Vec<String>,
    /// 系列。`[[line]]` が無ければ ソースのリポジトリごとに 1 つ（ID はリポジトリ ID）
    pub lines: Vec<LineDef>,
}

impl App {
    pub fn repo(&self, id: &str) -> Option<&RepoDef> {
        self.def.repos.iter().find(|r| r.id == id)
    }
    pub fn line(&self, id: &str) -> Option<&LineDef> {
        self.lines.iter().find(|l| l.id == id)
    }
    /// 系列のブランチ（系列 → リポジトリの `branch` の順。どちらも無ければ None = リモートの既定ブランチ）
    pub fn line_branch<'a>(&'a self, line: &'a LineDef) -> Option<&'a str> {
        line.branch.as_deref().or_else(|| self.repo(&line.repo).and_then(|r| r.branch.as_deref()))
    }
    pub fn display_name(&self) -> &str {
        self.def.name.as_deref().unwrap_or(&self.id)
    }
    pub fn config_base_dir(&self) -> PathBuf {
        self.dir.join("config").join("base")
    }
    /// 環境の設定 overlay のディレクトリ（Deployment の `overlay` を反映）。
    pub fn config_overlay_dir(&self, env: &str) -> PathBuf {
        let name = self.deploys.get(env).and_then(|d| d.overlay.as_deref()).unwrap_or(env);
        self.dir.join("config").join("overlays").join(name)
    }
}

#[derive(Debug, Clone)]
pub struct Project {
    /// 管理リポジトリの絶対パス
    pub root: PathBuf,
    pub def: ProjectFile,
    /// `environments` の順
    pub envs: Vec<Env>,
    pub forges: BTreeMap<String, ForgeFile>,
    pub clouds: BTreeMap<String, CloudFile>,
    pub registries: BTreeMap<String, RegistryFile>,
    pub channels: BTreeMap<String, ChannelFile>,
    /// `roles.toml`（割り当てが無ければロールでの制限はしない）
    pub roles: RolesFile,
    /// ID の順
    pub apps: Vec<App>,
    pub issues: Vec<Issue>,
}

impl Project {
    pub fn id(&self) -> &str {
        &self.def.id
    }
    pub fn app(&self, id: &str) -> Result<&App> {
        self.apps
            .iter()
            .find(|a| a.id == id)
            .ok_or_else(|| Error::not_found(format!("プロジェクト {} にシステム {id} はありません", self.id())))
    }
    pub fn env(&self, id: &str) -> Result<&Env> {
        self.envs
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| Error::not_found(format!("プロジェクト {} に環境 {id} はありません", self.id())))
    }
    pub fn has_errors(&self) -> bool {
        self.issues.iter().any(|i| i.level == "error")
    }

    /// 管理リポジトリを読み込む。
    pub fn load(root: &Path) -> Result<Project> {
        let root = fs::canonicalize(root).map_err(|e| Error::io_at(root, e))?;
        let root = strip_verbatim(root);
        let mut issues = Vec::new();

        let def: ProjectFile = read_toml(&root, "project.toml")?;
        if !is_valid_id(&def.id) {
            issues.push(Issue::error(
                "project.toml",
                format!("プロジェクト ID {:?} は使えません（英小文字・数字・-・_）", def.id),
            ));
        }

        // 環境
        let env_files: BTreeMap<String, EnvFile> = read_dir_tomls(&root, "envs")?;
        let mut envs = Vec::new();
        let mut seen = BTreeSet::new();
        for id in &def.environments {
            if !is_valid_id(id) {
                issues.push(Issue::error("project.toml", format!("環境 ID {id:?} は使えません")));
            }
            if !seen.insert(id.clone()) {
                issues.push(Issue::error("project.toml", format!("環境 {id} が重複しています")));
                continue;
            }
            envs.push(Env { id: id.clone(), def: env_files.get(id).cloned().unwrap_or_default() });
        }
        for id in env_files.keys() {
            if !seen.contains(id) {
                issues.push(Issue::error(
                    format!("envs/{id}.toml"),
                    format!("環境 {id} は project.toml の environments にありません"),
                ));
            }
        }
        for e in &envs {
            if e.def.production && e.def.approvals == 0 {
                issues.push(Issue::warning(
                    format!("envs/{}.toml", e.id),
                    "本番環境なのに approvals が 0 です（人の承認なしで publish できます）",
                ));
            }
        }

        // 接続
        let forges: BTreeMap<String, ForgeFile> = read_dir_tomls(&root, "forges")?;
        for (id, f) in &forges {
            let loc = format!("forges/{id}.toml");
            if !is_valid_id(id) {
                issues.push(Issue::error(&loc, format!("Forge ID {id:?} は使えません")));
            }
            if f.kind == ForgeKind::Codecommit && f.region.is_none() {
                issues.push(Issue::error(&loc, "codecommit には region が必要です"));
            }
            if matches!(f.kind, ForgeKind::AzureDevops | ForgeKind::Gitlab | ForgeKind::Gitea) && f.base_url.is_none() {
                issues.push(Issue::error(&loc, format!("{} には base_url が必要です", f.kind.as_str())));
            }
        }
        let clouds: BTreeMap<String, CloudFile> = read_dir_tomls(&root, "clouds")?;
        let registries: BTreeMap<String, RegistryFile> = read_dir_tomls(&root, "registries")?;
        for (id, r) in &registries {
            let loc = format!("registries/{id}.toml");
            if !is_valid_id(id) {
                issues.push(Issue::error(&loc, format!("レジストリ ID {id:?} は使えません")));
            }
            if url_host(&r.url).is_none_or(|h| h.trim_end_matches('/').contains('/')) {
                issues
                    .push(Issue::error(&loc, "url は https://<ホスト> にしてください（http は手元のレジストリだけ）"));
            }
            match r.auth.get("method").and_then(|m| m.as_str()).unwrap_or("none") {
                "none" | "token" => {}
                "ecr" | "acr"
                    if r.auth.get("cloud").and_then(|c| c.as_str()).is_some_and(|c| clouds.contains_key(c)) => {}
                "ecr" | "acr" => {
                    issues.push(Issue::error(&loc, "auth.cloud に clouds/ のクラウド ID を指定してください"))
                }
                other => issues.push(Issue::error(
                    &loc,
                    format!("auth.method {other:?} は使えません（ecr / acr / token / none）"),
                )),
            }
        }
        let channels: BTreeMap<String, ChannelFile> = read_dir_tomls(&root, "channels")?;
        for (id, c) in &channels {
            let loc = format!("channels/{id}.toml");
            if !is_valid_id(id) {
                issues.push(Issue::error(&loc, format!("チャネル ID {id:?} は使えません")));
            }
            if c.kind != ArtifactKind::Maven {
                issues.push(Issue::error(&loc, "kind は maven にしてください（イメージは registries/ に書きます）"));
            }
            if url_host(&c.url).is_none() {
                issues.push(Issue::error(&loc, "url は https:// にしてください（http は手元だけ）"));
            }
        }
        let roles: RolesFile = read_optional_toml(&root, "roles.toml")?.unwrap_or_default();

        // システム
        let env_ids: Vec<String> = envs.iter().map(|e| e.id.clone()).collect();
        let mut apps = Vec::new();
        // 以前の形式（apps/<id>/app.toml）は読まない。移行を促す（docs/adr/0013）
        if list_dirs(&root.join("apps"))?.iter().any(|(_, d)| d.join("app.toml").is_file()) {
            issues.push(Issue::error(
                "apps",
                "以前の形式（apps/<id>/app.toml）です。systems/<id>/system.toml へ移してください（[[repo]] → [[source]]、反映先は deploy/<env>.toml の [git]。docs/adr/0013）",
            ));
        }
        for (id, dir) in list_dirs(&root.join("systems"))? {
            if !dir.join("system.toml").is_file() {
                continue;
            }
            let refs = Refs { env_ids: &env_ids, forges: &forges, registries: &registries, channels: &channels };
            apps.push(load_app(&root, &id, &dir, &refs, &mut issues)?);
        }

        Ok(Project { root, def, envs, forges, clouds, registries, channels, roles, apps, issues })
    }
}

/// システムの検証で参照するプロジェクトの定義。
struct Refs<'a> {
    env_ids: &'a [String],
    forges: &'a BTreeMap<String, ForgeFile>,
    registries: &'a BTreeMap<String, RegistryFile>,
    channels: &'a BTreeMap<String, ChannelFile>,
}

/// `https://<ホスト>[/…]` のホスト以降。http は手元（127.0.0.1 / localhost）だけ許す。
fn url_host(url: &str) -> Option<&str> {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://").filter(|h| h.starts_with("127.0.0.1:") || h.starts_with("localhost:")))
        .filter(|h| !h.is_empty() && !h.starts_with('/'))
}

/// リポジトリ内の相対パスか。
fn is_relative_inside(p: &str) -> bool {
    !p.is_empty() && !Path::new(p).is_absolute() && !p.split(['/', '\\']).any(|x| x == "..")
}

/// 系列 ID（版の番号を使えるように `.` も許す）。
fn is_valid_line_id(id: &str) -> bool {
    let mut b = id.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'_'))
}

/// レジストリ上のリポジトリ名（英小文字・数字・`._-`、`/` 区切り）。
fn is_valid_repository(r: &str) -> bool {
    r.split('/').all(|p| {
        !p.is_empty()
            && p.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'))
    })
}

/// 形（`{…}` の置き換えを含む文字列）の置き換えの名前を取り出す。括弧の対応が崩れていれば None。
pub fn placeholders(pattern: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut rest = pattern;
    while let Some(i) = rest.find(['{', '}']) {
        if rest.as_bytes()[i] == b'}' {
            return None;
        }
        let after = &rest[i + 1..];
        let j = after.find('}')?;
        let name = &after[..j];
        if name.is_empty() || name.contains('{') {
            return None;
        }
        out.push(name);
        rest = &after[j + 1..];
    }
    Some(out)
}

fn load_app(root: &Path, id: &str, dir: &Path, refs: &Refs, issues: &mut Vec<Issue>) -> Result<App> {
    let Refs { env_ids, forges, registries, .. } = *refs;
    let rel = format!("systems/{id}");
    if !is_valid_id(id) {
        issues.push(Issue::error(&rel, format!("システム ID {id:?} は使えません")));
    }
    let mut def: AppFile = read_toml(root, &format!("{rel}/system.toml"))?;

    // 存在する環境（プロジェクトの順序に並べる）
    let envs: Vec<String> = match &def.envs {
        None => env_ids.to_vec(),
        Some(list) => {
            for e in list {
                if !env_ids.contains(e) {
                    issues.push(Issue::error(
                        format!("{rel}/system.toml"),
                        format!("環境 {e} はプロジェクトにありません"),
                    ));
                }
            }
            env_ids.iter().filter(|e| list.contains(e)).cloned().collect()
        }
    };

    // ソース管理のリポジトリ
    let mut repo_ids = BTreeSet::new();
    for r in &def.repos {
        let loc = format!("{rel}/system.toml#source.{}", r.id);
        if !is_valid_id(&r.id) {
            issues.push(Issue::error(&loc, format!("リポジトリ ID {:?} は使えません", r.id)));
        }
        if !repo_ids.insert(r.id.clone()) {
            issues.push(Issue::error(&loc, format!("リポジトリ {} が重複しています", r.id)));
        }
        let mut names = BTreeSet::new();
        for rm in &r.remotes {
            if !names.insert(rm.name.clone()) {
                issues.push(Issue::error(&loc, format!("リモート名 {} が重複しています", rm.name)));
            }
            if !forges.contains_key(&rm.forge) {
                issues.push(Issue::error(
                    &loc,
                    format!("Forge 接続 {} がありません（forges/{}.toml）", rm.forge, rm.forge),
                ));
            }
        }
        let primaries = r.remotes.iter().filter(|rm| rm.primary).count();
        if primaries > 1 {
            issues.push(Issue::error(&loc, "primary のリモートが複数あります"));
        } else if primaries == 0 && r.remotes.len() > 1 {
            issues.push(Issue::warning(&loc, "リモートが複数あるのに primary がありません（先頭を正とします）"));
        }
        if r.remotes.is_empty() {
            issues.push(Issue::warning(
                &loc,
                "リモートがありません（ワークスペースの local_repos で場所を指定した場合だけ使えます）",
            ));
        }
        for s in &r.scan {
            if !is_relative_inside(s) {
                issues.push(Issue::error(&loc, format!("scan のパス {s:?} はリポジトリ内の相対パスにしてください")));
            }
        }
    }

    // イメージ
    let mut image_ids = BTreeSet::new();
    for im in &def.images {
        let loc = format!("{rel}/system.toml#image.{}", im.id);
        if !is_valid_id(&im.id) || !image_ids.insert(im.id.clone()) {
            issues.push(Issue::error(&loc, format!("イメージ ID {:?} が使えないか重複しています", im.id)));
        }
        if !repo_ids.contains(&im.repo) {
            issues.push(Issue::error(&loc, format!("source {} はこのシステムのソース管理にありません", im.repo)));
        }
        if !registries.contains_key(&im.registry) {
            issues.push(Issue::error(
                &loc,
                format!("レジストリ {} がありません（registries/{}.toml）", im.registry, im.registry),
            ));
        }
        if !is_valid_repository(&im.repository) {
            issues.push(Issue::error(
                &loc,
                format!("repository {:?} は使えません（英小文字・数字・._-、/ 区切り）", im.repository),
            ));
        }
        for p in [&im.dockerfile, &im.context].into_iter().flatten() {
            if Path::new(p).is_absolute() || p.split(['/', '\\']).any(|x| x == "..") {
                issues.push(Issue::error(&loc, format!("{p:?} はリポジトリ内の相対パスにしてください")));
            }
        }
        if let Some(f) = &im.fail_on
            && f != "none"
            && crate::finding::Severity::parse(f).is_none()
        {
            issues.push(Issue::error(
                &loc,
                format!("fail_on {f:?} は使えません（critical / high / medium / low / none）"),
            ));
        }
    }

    // 系列
    let lines = load_lines(&rel, &def, refs, issues);

    // デプロイ管理（環境ごと）
    let mut deploys: BTreeMap<String, DeployFile> = read_dir_tomls(dir, "deploy").map_err(|e| prefix_err(&rel, e))?;
    let mut deploy_repos: Vec<RepoDef> = Vec::new();
    for (env, d) in deploys.iter_mut() {
        let loc = format!("{rel}/deploy/{env}.toml");
        if !envs.contains(env) {
            issues.push(Issue::error(&loc, format!("環境 {env} はこのシステムの envs にありません")));
        }
        match &d.line {
            Some(l) if !lines.iter().any(|x| &x.id == l) => {
                issues.push(Issue::error(&loc, format!("line {l} はこのシステムの系列にありません")))
            }
            None if lines.len() > 1 && (d.git.is_some() || d.image.is_some()) => issues.push(Issue::warning(
                &loc,
                "このシステムには系列が複数あります。どの系列を出すかを line に書いてください",
            )),
            _ => {}
        }
        if let Some(it) = &d.image {
            if !image_ids.contains(&it.image) {
                issues.push(Issue::error(
                    &loc,
                    format!("image.image {} はこのシステムの [[image]] にありません", it.image),
                ));
            }
            for t in &it.tags {
                if t.is_empty() || !t.chars().all(|c| c.is_ascii_alphanumeric() || "._-{}".contains(c)) {
                    issues.push(Issue::error(&loc, format!("image.tags の {t:?} は使えません")));
                }
            }
        }
        let Some(g) = &d.git else { continue };
        let Some((repo, remote)) = deploy_repo(g, &def.repos, &mut deploy_repos, refs, &loc, issues) else {
            continue;
        };
        d.target = Some(PublishTarget {
            repo,
            remote,
            mode: g.mode,
            branch: g.branch.clone(),
            tag_pattern: g.tag_pattern.clone(),
        });
        let t = &g;
        match t.mode {
            PublishMode::Tag if t.tag_pattern.is_none() => {
                issues.push(Issue::error(&loc, "mode = \"tag\" には tag_pattern が必要です"))
            }
            PublishMode::Branch | PublishMode::PullRequest | PublishMode::Mirror if t.branch.is_none() => {
                issues.push(Issue::error(&loc, "この mode には branch が必要です"))
            }
            _ => {}
        }
    }

    // 設定スキーマと overlay
    let schema: SchemaFile = read_optional_toml(root, &format!("{rel}/config.schema.toml"))?.unwrap_or_default();
    for (pattern, attr) in &schema.keys {
        for e in &attr.must_equal {
            if !envs.contains(e) {
                issues.push(Issue::error(
                    format!("{rel}/config.schema.toml"),
                    format!("keys.{pattern:?} の must_equal の環境 {e} はこのシステムにありません"),
                ));
            }
        }
        if attr.secret && attr.env_specific {
            issues.push(Issue::warning(
                format!("{rel}/config.schema.toml"),
                format!("keys.{pattern:?} は secret と env_specific の両方です"),
            ));
        }
    }
    let overlay_names: BTreeSet<String> =
        envs.iter().map(|e| deploys.get(e).and_then(|d| d.overlay.clone()).unwrap_or_else(|| e.clone())).collect();
    for (name, _) in list_dirs(&dir.join("config").join("overlays"))? {
        if !overlay_names.contains(&name) {
            issues.push(Issue::warning(
                format!("{rel}/config/overlays/{name}"),
                "どの環境からも使われていない overlay です",
            ));
        }
    }

    def.repos.extend(deploy_repos);
    Ok(App { id: id.to_string(), dir: dir.to_path_buf(), def, deploys, schema, envs, lines })
}

/// デプロイ管理の `[git]` を、システムのリポジトリ（id）とリモート名にする。ソース管理と同じリポジトリなら
/// それを使い、別のリポジトリなら反映先のリポジトリとして加える（同じものは 1 つにまとめる）。
fn deploy_repo(
    g: &GitDeploy,
    sources: &[RepoDef],
    deploy_repos: &mut Vec<RepoDef>,
    refs: &Refs,
    loc: &str,
    issues: &mut Vec<Issue>,
) -> Option<(String, Option<String>)> {
    match (&g.source, &g.forge, &g.path) {
        (Some(src), None, None) if g.url.is_none() => {
            let Some(r) = sources.iter().find(|r| &r.id == src) else {
                issues.push(Issue::error(loc, format!("git.source {src} はこのシステムのソース管理にありません")));
                return None;
            };
            if let Some(name) = &g.remote
                && !r.remotes.iter().any(|rm| &rm.name == name)
            {
                issues.push(Issue::error(loc, format!("git.remote {name} はリポジトリ {} にありません", r.id)));
            }
            Some((r.id.clone(), g.remote.clone()))
        }
        (None, Some(forge), Some(path)) => {
            if !refs.forges.contains_key(forge) {
                issues.push(Issue::error(loc, format!("git ホスティング {forge} がありません（forges/{forge}.toml）")));
            }
            if g.remote.is_some() {
                issues.push(Issue::warning(loc, "git.remote は source を書いたときだけ使います"));
            }
            // ソース管理と同じリポジトリなら、そのリポジトリ・リモートへ反映する
            for r in sources {
                if let Some(rm) = r.remotes.iter().find(|rm| &rm.forge == forge && &rm.path == path) {
                    return Some((r.id.clone(), Some(rm.name.clone())));
                }
            }
            if let Some(r) = deploy_repos.iter().find(|r| r.remotes[0].forge == *forge && r.remotes[0].path == *path) {
                return Some((r.id.clone(), None));
            }
            let base: String = path
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' { c } else { '-' })
                .collect::<String>()
                .trim_matches(['-', '_'])
                .to_string();
            let base = if base.is_empty() { "deploy".to_string() } else { base };
            let taken = |id: &str| sources.iter().chain(deploy_repos.iter()).any(|r| r.id == id);
            let mut id = base.clone();
            let mut n = 2;
            while taken(&id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            deploy_repos.push(RepoDef {
                id: id.clone(),
                role: RepoRole::Deploy,
                branch: None,
                updater: None,
                update: UpdateSettings::default(),
                scan: Vec::new(),
                remotes: vec![RemoteDef {
                    name: "origin".into(),
                    forge: forge.clone(),
                    path: path.clone(),
                    url: g.url.clone(),
                    primary: true,
                }],
            });
            Some((id, None))
        }
        _ => {
            issues.push(Issue::error(loc, "[git] には source か、forge と path を書いてください（どちらか一方）"));
            None
        }
    }
}

/// 系列を検証し、`[[line]]` が無ければ ソースのリポジトリごとの系列を作る。
fn load_lines(rel: &str, def: &AppFile, refs: &Refs, issues: &mut Vec<Issue>) -> Vec<LineDef> {
    if def.lines.is_empty() {
        return def
            .repos
            .iter()
            .filter(|r| r.role == RepoRole::Source)
            .map(|r| LineDef {
                id: r.id.clone(),
                name: None,
                description: None,
                repo: r.id.clone(),
                branch: None,
                status: LineStatus::Active,
                versions: None,
                release_tag: None,
                updater: None,
                update: None,
                upstream: Vec::new(),
                artifacts: Vec::new(),
            })
            .collect();
    }
    let mut ids = BTreeSet::new();
    let mut refs_seen = BTreeSet::new();
    for l in &def.lines {
        let loc = format!("{rel}/system.toml#line.{}", l.id);
        if !is_valid_line_id(&l.id) || !ids.insert(l.id.clone()) {
            issues.push(Issue::error(
                &loc,
                format!("系列 ID {:?} が使えないか重複しています（英小文字・数字・.-_）", l.id),
            ));
        }
        match def.repos.iter().find(|r| r.id == l.repo) {
            None => {
                issues.push(Issue::error(&loc, format!("source {} はこのシステムのソース管理にありません", l.repo)))
            }
            Some(r) => {
                let branch = l.branch.as_deref().or(r.branch.as_deref()).unwrap_or("");
                if !refs_seen.insert((l.repo.clone(), branch.to_string())) {
                    issues.push(Issue::error(
                        &loc,
                        format!("リポジトリ {} のブランチ {:?} を使う系列が複数あります", l.repo, branch),
                    ));
                }
            }
        }
        if let Some(v) = &l.versions
            && (v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || "._-+*".contains(c)))
        {
            issues.push(Issue::error(&loc, format!("versions {v:?} は使えません（英数字・._-+ と *）")));
        }
        if let Some(t) = &l.release_tag {
            let ok = placeholders(t).is_some_and(|p| p == ["version"])
                && t.chars().all(|c| c.is_ascii_alphanumeric() || "._-/{}".contains(c));
            if !ok {
                issues.push(Issue::error(
                    &loc,
                    format!("release_tag {t:?} は {{version}} を 1 つだけ含む形にしてください"),
                ));
            }
        }
        let mut names = BTreeSet::new();
        for u in &l.upstream {
            if !is_valid_id(&u.name) || !names.insert(u.name.clone()) {
                issues.push(Issue::error(&loc, format!("upstream の name {:?} が使えないか重複しています", u.name)));
            }
            match (&u.file, &u.key, &u.path) {
                (Some(file), Some(key), None) => {
                    if !is_relative_inside(file) {
                        issues.push(Issue::error(
                            &loc,
                            format!("upstream の file {file:?} はリポジトリ内の相対パスにしてください"),
                        ));
                    }
                    if key.trim().is_empty() {
                        issues.push(Issue::error(&loc, "upstream の key が空です"));
                    }
                }
                (None, None, Some(path)) => {
                    if !is_relative_inside(path) || placeholders(path).is_none_or(|p| p != ["version"]) {
                        issues.push(Issue::error(
                            &loc,
                            format!("upstream の path {path:?} は {{version}} を 1 つ含むリポジトリ内の相対パスにしてください"),
                        ));
                    }
                }
                _ => issues.push(Issue::error(
                    &loc,
                    format!("upstream {} には file と key、または path のどちらかを書いてください", u.name),
                )),
            }
            // 新しい版を探す上流のリポジトリ（https / ssh / file の git の URL）
            if let Some(src) = &u.source
                && !(src.starts_with("https://") || src.starts_with("ssh://") || src.starts_with("file://"))
            {
                issues.push(Issue::error(
                    &loc,
                    format!("upstream の source {src:?} は https:// / ssh:// / file:// の URL にしてください"),
                ));
            }
            if let Some(t) = &u.source_tag
                && placeholders(t).is_none_or(|p| p != ["version"])
            {
                issues.push(Issue::error(
                    &loc,
                    format!("upstream の source_tag {t:?} は {{version}} を 1 つ含めてください"),
                ));
            }
            if (u.source_tag.is_some() || u.track.is_some()) && u.source.is_none() {
                issues.push(Issue::warning(
                    &loc,
                    format!("upstream {} の source_tag・track は source が無いと使いません", u.name),
                ));
            }
        }
        let mut art_ids = BTreeSet::new();
        for a in &l.artifacts {
            let aloc = format!("{loc}.artifact.{}", a.id);
            if !is_valid_id(&a.id) || !art_ids.insert(a.id.clone()) {
                issues.push(Issue::error(&aloc, format!("成果物 ID {:?} が使えないか重複しています", a.id)));
            }
            match a.kind {
                ArtifactKind::Maven => {
                    if a.registry.is_some() || a.repository.is_some() || !a.tags.is_empty() {
                        issues.push(Issue::error(&aloc, "maven には registry・repository・tags を書けません"));
                    }
                    match &a.channel {
                        None => issues.push(Issue::error(&aloc, "maven には channel が必要です")),
                        Some(c) if !refs.channels.contains_key(c) => {
                            issues.push(Issue::error(&aloc, format!("チャネル {c} がありません（channels/{c}.toml）")))
                        }
                        _ => {}
                    }
                    let coords_ok = a.coordinates.as_deref().is_some_and(|c| {
                        let parts: Vec<&str> = c.split(':').collect();
                        parts.len() == 2
                            && parts.iter().all(|p| {
                                !p.is_empty() && p.chars().all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch))
                            })
                    });
                    if !coords_ok {
                        issues.push(Issue::error(&aloc, "coordinates は groupId:artifactId の形にしてください"));
                    }
                }
                ArtifactKind::Image => {
                    if a.channel.is_some() || a.coordinates.is_some() {
                        issues.push(Issue::error(&aloc, "image には channel・coordinates を書けません"));
                    }
                    match &a.registry {
                        None => issues.push(Issue::error(&aloc, "image には registry が必要です")),
                        Some(r) if !refs.registries.contains_key(r) => issues
                            .push(Issue::error(&aloc, format!("レジストリ {r} がありません（registries/{r}.toml）"))),
                        _ => {}
                    }
                    if !a.repository.as_deref().is_some_and(is_valid_repository) {
                        issues.push(Issue::error(
                            &aloc,
                            "repository が無いか使えません（英小文字・数字・._-、/ 区切り）",
                        ));
                    }
                    for t in &a.tags {
                        let known = placeholders(t).is_some_and(|ps| {
                            ps.iter().all(|p| {
                                matches!(*p, "version" | "date")
                                    || p.strip_prefix("upstream.").is_some_and(|n| names.contains(n))
                            })
                        });
                        let chars = t.chars().all(|c| c.is_ascii_alphanumeric() || "._-{}".contains(c));
                        if t.is_empty() || !known || !chars {
                            issues.push(Issue::error(
                                &aloc,
                                format!("tags の {t:?} は使えません（{{version}} {{date}} {{upstream.<name>}} と英数字・._-）"),
                            ));
                        }
                    }
                }
            }
        }
    }
    def.lines.clone()
}

fn prefix_err(prefix: &str, e: Error) -> Error {
    Error::new(e.kind, format!("{prefix}/{}", e.message))
}

/// Windows の `\\?\` 付きパスを通常の形にする（表示と外部ツールへの受け渡しのため）。
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

fn read_toml<T: DeserializeOwned>(root: &Path, rel: &str) -> Result<T> {
    let path = root.join(rel);
    let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
    toml::from_str(&text).map_err(|e| Error::invalid(format!("{rel}: {e}")))
}

fn read_optional_toml<T: DeserializeOwned>(root: &Path, rel: &str) -> Result<Option<T>> {
    if root.join(rel).is_file() { read_toml(root, rel).map(Some) } else { Ok(None) }
}

/// `<base>/<sub>/*.toml` をファイル名（拡張子なし）→ 内容で読む。ディレクトリが無ければ空。
fn read_dir_tomls<T: DeserializeOwned>(base: &Path, sub: &str) -> Result<BTreeMap<String, T>> {
    let dir = base.join(sub);
    let mut out = BTreeMap::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    let mut entries: Vec<_> = fs::read_dir(&dir).map_err(|e| Error::io_at(&dir, e))?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") || !path.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        let value = read_toml(base, &format!("{sub}/{stem}.toml"))?;
        out.insert(stem.to_string(), value);
    }
    Ok(out)
}

/// サブディレクトリの (名前, パス) を名前順に返す。無ければ空。
fn list_dirs(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .map_err(|e| Error::io_at(dir, e))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.path())))
        .filter(|(n, _)| !n.starts_with('.'))
        .collect();
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dm-core-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn loads_minimal_project_and_reports_reference_issues() {
        let root = temp_dir("min");
        write(&root, "project.toml", "id = \"demo\"\nenvironments = [\"dev\", \"prod\"]\n");
        write(&root, "envs/prod.toml", "production = true\n");
        write(&root, "forges/git.toml", "kind = \"generic\"\nbase_url = \"https://git.example.com\"\n");
        write(
            &root,
            "systems/api/system.toml",
            r#"
envs = ["dev", "prod", "qa"]
[[source]]
id = "src"
remotes = [{ name = "origin", forge = "git", path = "api.git", primary = true },
           { name = "mirror", forge = "nope", path = "api.git" }]
"#,
        );
        write(&root, "systems/api/deploy/prod.toml", "[git]\nsource = \"src\"\nmode = \"branch\"\n");
        // ソースと別のリポジトリへの反映（デプロイ管理の連携）
        write(
            &root,
            "systems/api/deploy/dev.toml",
            "[git]\nforge = \"git\"\npath = \"group/api-delivery.git\"\nmode = \"branch\"\nbranch = \"env/dev\"\n",
        );
        write(&root, "systems/api/config/overlays/staging/app.properties", "a=1\n");

        let p = Project::load(&root).unwrap();
        assert_eq!(p.id(), "demo");
        assert_eq!(p.envs.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["dev", "prod"]);
        let app = p.app("api").unwrap();
        assert_eq!(app.envs, ["dev", "prod"]);
        // dev は別のリポジトリ（反映先として加わる）、prod はソースと同じリポジトリ
        let dev = app.deploys["dev"].target.as_ref().unwrap();
        assert_eq!(dev.repo, "api-delivery-git");
        let delivery = app.repo("api-delivery-git").unwrap();
        assert_eq!((delivery.role, delivery.remotes[0].path.as_str()), (RepoRole::Deploy, "group/api-delivery.git"));
        assert_eq!(app.deploys["prod"].target.as_ref().unwrap().repo, "src");
        assert_eq!(app.lines.len(), 1, "反映先のリポジトリは系列にならない");
        let msgs: Vec<&str> = p.issues.iter().map(|i| i.message.as_str()).collect();
        assert!(msgs.iter().any(|m| m.contains("環境 qa はプロジェクトにありません")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("Forge 接続 nope がありません")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("approvals が 0")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("branch が必要")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("使われていない overlay")), "{msgs:?}");
        assert!(p.has_errors());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rejects_unknown_keys() {
        let root = temp_dir("unknown");
        write(&root, "project.toml", "id = \"demo\"\nenvironments = [\"dev\"]\nenvironmets = []\n");
        let err = Project::load(&root).unwrap_err();
        assert!(err.message.contains("project.toml"), "{err}");
        fs::remove_dir_all(&root).ok();
    }

    /// 環境の無いプロジェクトで、系列と成果物を読み、参照の誤りを集める。
    #[test]
    fn loads_lines_and_artifacts_without_environments() {
        let root = temp_dir("lines");
        write(&root, "project.toml", "id = \"oss\"\n");
        write(&root, "forges/github.toml", "kind = \"github\"\n");
        write(
            &root,
            "registries/dockerhub.toml",
            "url = \"https://registry-1.docker.io\"\ntoken_hosts = [\"auth.docker.io\"]\n",
        );
        write(&root, "channels/mvn.toml", "kind = \"maven\"\nurl = \"https://repo.example.com/maven2/\"\n");
        write(
            &root,
            "systems/httpd/system.toml",
            r#"
[[source]]
id = "httpd"
remotes = [{ name = "origin", forge = "github", path = "o/httpd", primary = true }]

[[line]]
id = "1.7"
source = "httpd"
branch = "v1.7"
status = "maintained"
versions = "1.7.*"
release_tag = "v{version}"
update = { jdk = 25 }

[[line.artifact]]
id = "jar"
kind = "maven"
channel = "mvn"
coordinates = "org.example:httpd"

[[line.artifact]]
id = "image"
kind = "image"
registry = "dockerhub"
repository = "o/httpd"
tags = ["{version}", "1.7", "latest"]

[[line]]
id = "2.0"
source = "httpd"
branch = "v2.0"
status = "dev"
"#,
        );
        write(
            &root,
            "systems/bad/system.toml",
            r#"
[[source]]
id = "src"

[[line]]
id = "Main"
source = "src"
release_tag = "release"

[[line]]
id = "other"
source = "nope"

[[line]]
id = "x"
source = "src"
upstream = [{ name = "zbx", file = "../.env", key = "V", source = "git@example:z.git" }, { name = "php", path = "sources/php", source_tag = "php-" }]

[[line.artifact]]
id = "img"
kind = "image"
registry = "quay"
repository = "o/img"
tags = ["{upstream.node}-{date}"]

[[line.artifact]]
id = "lib"
kind = "maven"
channel = "central"
coordinates = "only-artifact"
"#,
        );
        write(&root, "systems/plain/system.toml", "[[source]]\nid = \"api\"\n");
        // 設定に役割は書けない（ソース管理・デプロイ管理のどちらに書いたかで決まる）
        write(&root, "systems/roled/system.toml", "[[source]]\nid = \"api\"\nrole = \"deploy\"\n");

        let err = Project::load(&root).unwrap_err();
        assert!(err.message.contains("role"), "{err}");
        fs::remove_dir_all(root.join("systems/roled")).unwrap();
        // 以前の形式が残っていれば移行を促す
        write(
            &root,
            "apps/old/app.toml",
            "[[repo]]
id = \"api\"
",
        );
        let p = Project::load(&root).unwrap();
        assert!(p.issues.iter().any(|i| i.location == "apps" && i.level == "error"), "{:?}", p.issues);
        fs::remove_dir_all(root.join("apps")).unwrap();
        let p = Project::load(&root).unwrap();
        assert!(p.envs.is_empty());
        let httpd = p.app("httpd").unwrap();
        assert_eq!(httpd.lines.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["1.7", "2.0"]);
        let l17 = httpd.line("1.7").unwrap();
        assert_eq!(httpd.line_branch(l17), Some("v1.7"));
        assert_eq!(l17.status, LineStatus::Maintained);
        assert_eq!(l17.update.as_ref().and_then(|u| u.jdk), Some(25));
        assert_eq!(l17.artifacts.len(), 2);
        assert!(!p.issues.iter().any(|i| i.location.starts_with("systems/httpd")), "{:?}", p.issues);
        // [[line]] の無いシステムはソースのリポジトリごとに系列を持つ
        let plain = p.app("plain").unwrap();
        assert_eq!(plain.lines.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["api"]);

        let msgs: Vec<&str> =
            p.issues.iter().filter(|i| i.location.starts_with("systems/bad")).map(|i| i.message.as_str()).collect();
        for want in [
            "系列 ID \"Main\"",
            "release_tag \"release\"",
            "source nope はこのシステムのソース管理にありません",
            "ブランチ \"\" を使う系列が複数あります",
            "upstream の file \"../.env\"",
            "upstream の path \"sources/php\"",
            "upstream の source \"git@example:z.git\"",
            "upstream の source_tag \"php-\"",
            "source が無いと使いません",
            "レジストリ quay がありません",
            "tags の \"{upstream.node}-{date}\"",
            "チャネル central がありません",
            "groupId:artifactId",
        ] {
            assert!(msgs.iter().any(|m| m.contains(want)), "{want}: {msgs:?}");
        }
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn placeholder_names() {
        assert_eq!(placeholders("v{version}"), Some(vec!["version"]));
        assert_eq!(placeholders("{upstream.zabbix}-alpine-b{date}"), Some(vec!["upstream.zabbix", "date"]));
        assert_eq!(placeholders("latest"), Some(vec![]));
        assert_eq!(placeholders("{a"), None);
        assert_eq!(placeholders("a}"), None);
        assert_eq!(placeholders("{}"), None);
    }
}
