//! 観測（inventory）: リポジトリ・系列・成果物の実際の状態を集めて、スナップショットとして保存する
//! （docs/adr/0012、docs/design.md 12.7 の M1）。
//!
//! | 対象 | 集めるもの |
//! |---|---|
//! | git（ツールが管理する clone を fetch） | ブランチ（系列 / 既定 / ボット / その他、放置）、系列の HEAD、リモート間の差、最新のリリースタグと未リリースのコミット、上流の版 |
//! | git ホスティング（GitHub） | 開いている PR、系列の HEAD と PR の CI の状態 |
//! | コンテナレジストリ | タグの一覧、版のタグと動くタグの digest、最新の版のイメージのラベル |
//! | Maven リポジトリ | `maven-metadata.xml` の版 |
//!
//! 外部への問い合わせは読み取りだけ。失敗はその項目の `errors` に記録して続ける。
//! 保存先: `state/projects/<project>/inventory/<日時>.json`（その時点の全体の状態。範囲を絞った収集は前回に重ねる）と
//! `latest.json`（最新と同じ）。日時ごとのファイルが更新の履歴になる（M2: [`check`]・[`diff`]）。

mod check;
mod diff;

use crate::ops::{git_tool, load, opt, remote_specs};
use crate::schema::{boolean, integer, object, string};
use crate::{Access, Context, Op, auth, schema};
use dm_core::model::{ArtifactDef, ArtifactKind, ForgeFile, LineDef, RepoDef};
use dm_core::pattern::{compare_versions, glob_match, is_literal, match_pattern};
use dm_core::project::{App, Project};
use dm_core::{Error, Result};
use dm_forge::api::{self as forge_api, Credential};
use dm_http::{Client, Request};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// この日数より古いコミットのブランチを「放置」とする
const STALE_DAYS: i64 = 90;
/// ボットや自動更新が作るブランチの接頭辞
const BOT_PREFIXES: &[&str] = &["dependabot/", "renovate/", "snyk-", "dependency-auto-update/", "dm/"];
/// 版のタグのうち digest を調べる数（新しい順）
const IMAGE_TAGS_RESOLVED: usize = 5;
/// 一覧に残す件数
const LIST_LIMIT: usize = 10;
/// 表示するラベル
const LABELS: &[&str] = &[
    "org.opencontainers.image.source",
    "org.opencontainers.image.revision",
    "org.opencontainers.image.version",
    "org.opencontainers.image.created",
];

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "inventory.collect",
            summary: dm_core::text!("リポジトリ・系列・成果物の状態を集めて保存する（git の fetch、git ホスティング・レジストリ・Maven の読み取り）", "Collect and save the status of repositories, lines and artifacts (git fetch, reading git hosts, registries and Maven)").get(),
            access: Access::LocalWrite,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID（省略時は全システム）", "System ID (defaults to all systems)").get(), false),
                    string("line", dm_core::text!("系列 ID（app と一緒に指定）", "Line ID (given together with app)").get(), false),
                    boolean("no_fetch", dm_core::text!("git の fetch をしない（手元の clone の状態で集める）", "Do not git fetch (collect from the state of the local clone)").get()),
                    boolean("no_network", dm_core::text!("git ホスティング・レジストリ・Maven に問い合わせない", "Do not query git hosts, registries or Maven").get()),
                ])
            },
            handler: collect,
        },
        Op {
            name: "inventory.show",
            summary: dm_core::text!("最後に集めた状態（inventory.collect の結果）を表示する", "Show the last collected status (the result of inventory.collect)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), false),
                    string("line", dm_core::text!("系列 ID（app と一緒に指定）", "Line ID (given together with app)").get(), false),
                ])
            },
            handler: show,
        },
        Op {
            name: "inventory.check",
            summary: dm_core::text!("集めた状態を検査する（リリースと成果物の紐づけ、成果物の無いリリース・古い動くタグ・CI の失敗・放置されたブランチなど）", "Check the collected status (links between releases and artifacts, releases without artifacts, stale moving tags, CI failures, abandoned branches, etc.)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), false),
                    string("line", dm_core::text!("系列 ID（app と一緒に指定）", "Line ID (given together with app)").get(), false),
                    string("snapshot", dm_core::text!("スナップショット（inventory.history の snapshot。省略時は最新）", "Snapshot (snapshot from inventory.history; defaults to the latest)").get(), false),
                ])
            },
            handler: check_op,
        },
        Op {
            name: "inventory.diff",
            summary: dm_core::text!("2 つのスナップショットの差（HEAD・リリース・CI・PR・上流の版・成果物・ブランチの変化）", "Difference between two snapshots (changes in HEAD, releases, CI, PRs, upstream versions, artifacts and branches)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("from", dm_core::text!("比べる元のスナップショット（省略時は to の 1 つ前）", "Snapshot to compare from (defaults to the one before to)").get(), false),
                    string("to", dm_core::text!("比べる先のスナップショット（省略時は最新）", "Snapshot to compare to (defaults to the latest)").get(), false),
                    string("system", dm_core::text!("システム ID", "System ID").get(), false),
                    string("line", dm_core::text!("系列 ID（app と一緒に指定）", "Line ID (given together with app)").get(), false),
                ])
            },
            handler: diff_op,
        },
        Op {
            name: "inventory.history",
            summary: dm_core::text!("保存したスナップショットの一覧（新しい順）", "List saved snapshots (newest first)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), integer("limit", dm_core::text!("件数（既定 20）", "Count (default 20)").get(), 1, 1000)]),
            handler: history,
        },
    ]
}

fn inventory_dir(ctx: &Context, p: &Project) -> PathBuf {
    ctx.ws.project_state_dir(p.id()).join("inventory")
}

/// 同じ実行の中で使い回すもの（資格情報・HTTP クライアント・問い合わせの結果）。
struct Session<'a> {
    ctx: &'a Context,
    p: &'a Project,
    network: bool,
    now: i64,
    forge_creds: RefCell<BTreeMap<String, Option<Credential>>>,
    warnings: RefCell<Vec<String>>,
    registries: RefCell<BTreeMap<String, Cached<RegistryRef>>>,
    tags: RefCell<BTreeMap<RepoKey, Cached<Vec<String>>>>,
    digests: RefCell<BTreeMap<TagKey, Option<String>>>,
    images: RefCell<BTreeMap<TagKey, Cached<Option<dm_oci::ImageInfo>>>>,
    maven: RefCell<BTreeMap<RepoKey, Cached<MavenMeta>>>,
    /// 上流のリポジトリの URL → タグの名前
    upstream_tags: RefCell<BTreeMap<String, Cached<Vec<String>>>>,
}

type Cached<T> = std::result::Result<T, String>;
type RegistryRef = std::rc::Rc<dm_oci::Registry>;
/// (レジストリ, リポジトリ, タグ)
type TagKey = (String, String, String);
/// (レジストリ, リポジトリ) / (チャネル, 座標)
type RepoKey = (String, String);

#[derive(Clone)]
pub(crate) struct MavenMeta {
    pub(crate) versions: Vec<String>,
    pub(crate) release: Option<String>,
    pub(crate) last_updated: Option<String>,
}

impl<'a> Session<'a> {
    fn warn(&self, w: String) {
        let mut ws = self.warnings.borrow_mut();
        if !ws.contains(&w) {
            ws.push(w);
        }
    }

    /// git ホスティングの API の認証情報。使えなければ認証なし（公開リポジトリ）で呼ぶ。
    fn forge_cred(&self, forge_id: &str, f: &ForgeFile) -> Option<Credential> {
        if let Some(c) = self.forge_creds.borrow().get(forge_id) {
            return c.clone();
        }
        let c = if matches!(auth::method(f).as_str(), "none" | "") {
            None
        } else {
            match auth::forge_credential(self.ctx, self.p, forge_id) {
                Ok(c) => Some(c),
                Err(e) => {
                    self.warn(dm_core::tr!(
                        "{forge_id}: 資格情報を使えないため認証なしで問い合わせます（{}）",
                        "{forge_id}: querying without authentication because credentials are not available ({})",
                        e.message
                    ));
                    None
                }
            }
        };
        self.forge_creds.borrow_mut().insert(forge_id.to_string(), c.clone());
        c
    }

    fn registry(&self, id: &str) -> Cached<RegistryRef> {
        if let Some(r) = self.registries.borrow().get(id) {
            return r.clone();
        }
        let r = auth::registry(self.ctx, self.p, id).map(std::rc::Rc::new).map_err(|e| e.message);
        self.registries.borrow_mut().insert(id.to_string(), r.clone());
        r
    }

    fn tags(&self, registry: &str, repository: &str) -> Cached<Vec<String>> {
        let key = (registry.to_string(), repository.to_string());
        if let Some(t) = self.tags.borrow().get(&key) {
            return t.clone();
        }
        let t = self.registry(registry).and_then(|r| r.list_tags(repository).map_err(|e| e.message));
        self.tags.borrow_mut().insert(key, t.clone());
        t
    }

    fn digest(&self, registry: &str, repository: &str, tag: &str) -> Option<String> {
        let key = (registry.to_string(), repository.to_string(), tag.to_string());
        if let Some(d) = self.digests.borrow().get(&key) {
            return d.clone();
        }
        let d = match self.registry(registry) {
            Ok(r) => match r.manifest_digest(repository, tag) {
                Ok(d) => d,
                Err(e) => {
                    self.warn(dm_core::tr!(
                        "{repository}:{tag} の digest を取得できません: {}",
                        "Cannot get the digest of {repository}:{tag}: {}",
                        e.message
                    ));
                    None
                }
            },
            Err(_) => None,
        };
        self.digests.borrow_mut().insert(key, d.clone());
        d
    }

    fn image(&self, registry: &str, repository: &str, tag: &str) -> Cached<Option<dm_oci::ImageInfo>> {
        let key = (registry.to_string(), repository.to_string(), tag.to_string());
        if let Some(i) = self.images.borrow().get(&key) {
            return i.clone();
        }
        let i = self.registry(registry).and_then(|r| r.image_info(repository, tag).map_err(|e| e.message));
        self.images.borrow_mut().insert(key, i.clone());
        i
    }

    fn upstream_tags(&self, url: &str) -> Cached<Vec<String>> {
        if let Some(t) = self.upstream_tags.borrow().get(url) {
            return t.clone();
        }
        let t = dm_git::ls_remote_tags(&git_tool(self.ctx), url).map_err(|e| e.message);
        self.upstream_tags.borrow_mut().insert(url.to_string(), t.clone());
        t
    }

    fn maven(&self, channel: &str, coordinates: &str) -> Cached<MavenMeta> {
        let key = (channel.to_string(), coordinates.to_string());
        if let Some(m) = self.maven.borrow().get(&key) {
            return m.clone();
        }
        let m = fetch_maven(self.p, channel, coordinates).map_err(|e| e.message);
        self.maven.borrow_mut().insert(key, m.clone());
        m
    }
}

pub(crate) fn collect(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let (only_app, only_line) = (opt(input, "system"), opt(input, "line"));
    if only_line.is_some() && only_app.is_none() {
        return Err(Error::invalid(
            dm_core::text!("line を指定するときは app も指定してください", "When specifying line, also specify app")
                .get(),
        ));
    }
    let apps: Vec<&App> = match only_app {
        Some(id) => vec![p.app(id)?],
        None => p.apps.iter().collect(),
    };
    if let (Some(a), Some(l)) = (apps.first(), only_line)
        && a.line(l).is_none()
    {
        return Err(Error::not_found(dm_core::tr!(
            "システム {} に系列 {l} はありません",
            "System {} has no line {l}",
            a.id
        )));
    }
    let fetch = !input.get("no_fetch").and_then(Value::as_bool).unwrap_or(false);
    let network = !input.get("no_network").and_then(Value::as_bool).unwrap_or(false);
    let s = Session {
        ctx,
        p: &p,
        network,
        now: dm_core::time::now_secs(),
        forge_creds: RefCell::default(),
        warnings: RefCell::default(),
        registries: RefCell::default(),
        tags: RefCell::default(),
        digests: RefCell::default(),
        images: RefCell::default(),
        maven: RefCell::default(),
        upstream_tags: RefCell::default(),
    };

    let mut repos = Vec::new();
    let mut lines = Vec::new();
    for a in apps {
        for r in &a.def.repos {
            let a_lines: Vec<&LineDef> =
                a.lines.iter().filter(|l| l.repo == r.id && only_line.is_none_or(|id| l.id == id)).collect();
            if only_line.is_some() && a_lines.is_empty() {
                continue;
            }
            let (repo_v, line_vs) = observe_repo(&s, a, r, &a_lines, fetch);
            repos.push(repo_v);
            lines.extend(line_vs);
        }
    }

    let collected_at = dm_core::time::now_utc();
    let snapshot = json!({
        "project": p.id(),
        "collected_at": collected_at,
        "scope": { "system": only_app, "line": only_line, "fetch": fetch, "network": network },
        "repos": repos,
        "lines": lines,
        "warnings": s.warnings.borrow().clone(),
    });

    // 保存（範囲を絞った場合は前回の結果に重ねる。日時ごとのファイルも全体の状態にして、履歴として比べられるようにする）
    let dir = inventory_dir(ctx, &p);
    fs::create_dir_all(&dir).map_err(|e| Error::io_at(&dir, e))?;
    let base = collected_at.replace([':', '-'], "");
    let mut stamp = base.clone();
    let mut n = 1;
    while dir.join(format!("{stamp}.json")).exists() {
        n += 1;
        stamp = format!("{base}-{n}");
    }
    let file = dir.join(format!("{stamp}.json"));
    let mut merged = match (only_app, read_latest(&dir)) {
        (Some(app), Some(prev)) => merge(prev, &snapshot, app, only_line),
        _ => snapshot.clone(),
    };
    merged["scope"] = snapshot["scope"].clone();
    write_json(&file, &merged)?;
    write_json(&dir.join("latest.json"), &merged)?;

    let mut out = snapshot;
    out["file"] = json!(file.display().to_string());
    out["snapshot"] = json!(stamp);
    // 集めた範囲の検査の結果
    out["check"] = check::check(&out);
    Ok(out)
}

/// 保存したスナップショットの名前（古い順）。
fn snapshots(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_string))
        .filter(|n| n != "latest" && !n.ends_with(".json"))
        .collect();
    names.sort();
    names
}

fn not_collected(p: &Project) -> Error {
    Error::not_found(dm_core::tr!(
        "プロジェクト {} の状態はまだ集めていません（inventory collect を実行してください）",
        "The status of project {} has not been collected yet (run inventory collect)",
        p.id()
    ))
}

/// スナップショットを読む（名前の省略時は最新）。
fn read_snapshot(dir: &Path, p: &Project, name: Option<&str>) -> Result<Value> {
    match name {
        None => read_latest(dir).ok_or_else(|| not_collected(p)),
        Some(n) => {
            if !snapshots(dir).iter().any(|x| x == n) {
                return Err(Error::not_found(dm_core::tr!(
                    "スナップショット {n} はありません（inventory history で一覧）",
                    "There is no snapshot {n} (list them with inventory history)"
                )));
            }
            let path = dir.join(format!("{n}.json"));
            let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
            serde_json::from_str(&text).map(upgrade).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))
        }
    }
}

/// 以前の形式（システムを `app` と書いた）のスナップショットを、今の形式に読み替える。
fn upgrade(mut v: Value) -> Value {
    for key in ["lines", "repos"] {
        for e in v.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(o) = e.as_object_mut()
                && !o.contains_key("system")
                && let Some(app) = o.remove("app")
            {
                o.insert("system".into(), app);
            }
        }
    }
    if let Some(scope) = v.get_mut("scope").and_then(Value::as_object_mut)
        && !scope.contains_key("system")
        && let Some(app) = scope.remove("app")
    {
        scope.insert("system".into(), app);
    }
    v
}

/// システム・系列で絞る。
fn filter(mut v: Value, only_app: Option<&str>, only_line: Option<&str>) -> Result<Value> {
    let keep = |e: &Value| {
        only_app.is_none_or(|a| e["system"] == a) && only_line.is_none_or(|l| e.get("line").is_none_or(|x| x == l))
    };
    for key in ["repos", "lines"] {
        if let Some(list) = v[key].as_array_mut() {
            list.retain(|e| keep(e));
        }
    }
    if let Some(l) = only_line {
        // 系列を指定したら、その系列のリポジトリだけ
        let repos: Vec<String> = v["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x["repo"].as_str().map(str::to_string))
            .collect();
        if let Some(list) = v["repos"].as_array_mut() {
            list.retain(|r| r["repo"].as_str().is_some_and(|id| repos.iter().any(|x| x == id)));
        }
        if v["lines"].as_array().is_none_or(|x| x.is_empty()) {
            return Err(Error::not_found(dm_core::tr!(
                "系列 {l} の状態はありません",
                "There is no status for line {l}"
            )));
        }
    }
    Ok(v)
}

/// app・line の指定を確かめる。
fn scope_input<'a>(p: &Project, input: &'a Value) -> Result<(Option<&'a str>, Option<&'a str>)> {
    let (only_app, only_line) = (opt(input, "system"), opt(input, "line"));
    if only_line.is_some() && only_app.is_none() {
        return Err(Error::invalid(
            dm_core::text!("line を指定するときは app も指定してください", "When specifying line, also specify app")
                .get(),
        ));
    }
    if let Some(a) = only_app {
        p.app(a)?;
    }
    Ok((only_app, only_line))
}

fn check_op(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let (only_app, only_line) = scope_input(&p, input)?;
    let snap = read_snapshot(&inventory_dir(ctx, &p), &p, opt(input, "snapshot"))?;
    let v = filter(snap, only_app, only_line)?;
    let mut out = check::check(&v);
    out["project"] = json!(p.id());
    out["collected_at"] = v["collected_at"].clone();
    Ok(out)
}

fn diff_op(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let (only_app, only_line) = scope_input(&p, input)?;
    let dir = inventory_dir(ctx, &p);
    let all = snapshots(&dir);
    let to = match opt(input, "to") {
        Some(t) => t.to_string(),
        None => all.last().cloned().ok_or_else(|| not_collected(&p))?,
    };
    let from = match opt(input, "from") {
        Some(f) => f.to_string(),
        None => all.iter().rev().find(|x| x.as_str() < to.as_str()).cloned().ok_or_else(|| {
            Error::not_found(dm_core::tr!(
                "{to} より前のスナップショットがありません（比べるには 2 回以上集めてください）",
                "There is no snapshot before {to} (collect at least twice to compare)"
            ))
        })?,
    };
    let a = filter(read_snapshot(&dir, &p, Some(&from))?, only_app, only_line)?;
    let b = filter(read_snapshot(&dir, &p, Some(&to))?, only_app, only_line)?;
    Ok(json!({
        "project": p.id(),
        "from": { "snapshot": from, "collected_at": a["collected_at"] },
        "to": { "snapshot": to, "collected_at": b["collected_at"] },
        "changes": diff::diff(&a, &b),
    }))
}

fn history(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
    let dir = inventory_dir(ctx, &p);
    let list: Vec<Value> = snapshots(&dir)
        .iter()
        .rev()
        .take(limit)
        .map(|n| match read_snapshot(&dir, &p, Some(n)) {
            Ok(v) => json!({
                "snapshot": n,
                "collected_at": v["collected_at"],
                "scope": v["scope"],
                "lines": v["lines"].as_array().map_or(0, Vec::len),
                "repos": v["repos"].as_array().map_or(0, Vec::len),
            }),
            Err(e) => json!({ "snapshot": n, "error": e.message }),
        })
        .collect();
    Ok(json!(list))
}

fn show(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let (only_app, only_line) = scope_input(&p, input)?;
    let v = read_snapshot(&inventory_dir(ctx, &p), &p, None)?;
    filter(v, only_app, only_line)
}

fn write_json(path: &Path, v: &Value) -> Result<()> {
    let text = serde_json::to_string_pretty(v).map_err(|e| Error::io(e.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| Error::io_at(&tmp, e))?;
    fs::rename(&tmp, path).map_err(|e| Error::io_at(path, e))
}

fn read_latest(dir: &Path) -> Option<Value> {
    fs::read_to_string(dir.join("latest.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).map(upgrade)
}

/// 前回の結果の、今回集めた範囲（システム・系列）を置き換える。
fn merge(mut prev: Value, now: &Value, app: &str, line: Option<&str>) -> Value {
    let lines_now: Vec<Value> = now["lines"].as_array().cloned().unwrap_or_default();
    let repos_now: Vec<Value> = now["repos"].as_array().cloned().unwrap_or_default();
    if let Some(list) = prev["lines"].as_array_mut() {
        list.retain(|l| !(l["system"] == app && line.is_none_or(|id| l["line"] == id)));
        list.extend(lines_now);
    }
    if let Some(list) = prev["repos"].as_array_mut() {
        list.retain(|r| !(r["system"] == app && repos_now.iter().any(|n| n["repo"] == r["repo"])));
        list.extend(repos_now);
    }
    prev["collected_at"] = now["collected_at"].clone();
    prev["warnings"] = now["warnings"].clone();
    prev
}

// ---------------------------------------------------------------- git

fn branch_kind(name: &str, line_branches: &[String], default: Option<&str>) -> &'static str {
    if line_branches.iter().any(|b| b == name) {
        "line"
    } else if default == Some(name) {
        "default"
    } else if BOT_PREFIXES.iter().any(|p| name.starts_with(p)) {
        "bot"
    } else {
        "other"
    }
}

fn observe_repo(s: &Session, a: &App, r: &RepoDef, lines: &[&LineDef], fetch: bool) -> (Value, Vec<Value>) {
    let tool = git_tool(s.ctx);
    let mut errors: Vec<String> = Vec::new();
    let mut repo_v = json!({ "system": a.id, "repo": r.id, "role": r.role });
    let checkout = match s.ctx.ws.checkout(s.p.id(), &a.id, &r.id) {
        Ok(c) => c,
        Err(e) => {
            repo_v["errors"] = json!([e.message]);
            return (
                repo_v,
                lines
                    .iter()
                    .map(|l| {
                        line_error(
                            a,
                            l,
                            dm_core::text!(
                                "作業コピーの場所を決められません",
                                "Cannot determine the location of the working copy"
                            )
                            .get(),
                        )
                    })
                    .collect(),
            );
        }
    };
    repo_v["path"] = json!(checkout.path.display().to_string());
    repo_v["managed"] = json!(checkout.managed);

    // fetch（ツールが管理する clone だけ）
    if fetch && checkout.managed && !r.remotes.is_empty() {
        match remote_specs(s.p, r)
            .and_then(|specs| dm_git::sync_managed(&tool, &checkout.path, &specs, r.branch.as_deref()))
        {
            Ok(res) => {
                repo_v["fetch"] = json!(res.action);
                errors.extend(res.warnings);
            }
            Err(e) => errors.push(dm_core::tr!("fetch できません: {}", "Cannot fetch: {}", e.message)),
        }
    }
    if !dm_git::is_work_tree(&tool, &checkout.path) {
        errors.push(
            dm_core::text!(
                "作業コピーがありません（fetch できなかったか、no_fetch で未取得）",
                "There is no working copy (fetch failed, or not fetched because of no_fetch)"
            )
            .get()
            .into(),
        );
        repo_v["errors"] = json!(errors);
        return (
            repo_v,
            lines
                .iter()
                .map(|l| {
                    line_error(
                        a,
                        l,
                        dm_core::text!("リポジトリの作業コピーがありません", "The repository has no working copy")
                            .get(),
                    )
                })
                .collect(),
        );
    }
    let path = checkout.path.as_path();

    // リモートとブランチ
    let primary = r.remotes.iter().find(|x| x.primary).or(r.remotes.first());
    let primary_name = primary.map(|x| x.name.clone());
    let (prefix, ref_prefix) = match &primary_name {
        Some(n) if dm_git::list_refs(&tool, path, &format!("refs/remotes/{n}/"), None).is_ok_and(|v| !v.is_empty()) => {
            (format!("refs/remotes/{n}/"), format!("{n}/"))
        }
        _ => ("refs/heads/".to_string(), String::new()),
    };
    let default_branch = primary_name
        .as_deref()
        .and_then(|n| dm_git::symbolic_ref(&tool, path, &format!("refs/remotes/{n}/HEAD")))
        .map(|s| s.split_once('/').map(|(_, b)| b.to_string()).unwrap_or(s));
    let branches = dm_git::list_refs(&tool, path, &prefix, None).unwrap_or_else(|e| {
        errors.push(e.message);
        Vec::new()
    });
    let branches: Vec<dm_git::RefInfo> = branches.into_iter().filter(|b| b.name != "HEAD").collect();
    let line_branches: Vec<String> =
        lines.iter().filter_map(|l| a.line_branch(l).map(str::to_string).or_else(|| default_branch.clone())).collect();
    let stale_before = s.now - STALE_DAYS * 86_400;
    let branch_vs: Vec<Value> = branches
        .iter()
        .map(|b| {
            json!({
                "name": b.name,
                "commit": b.commit,
                "date": dm_core::time::format_utc(b.commit_time),
                "subject": b.subject,
                "kind": branch_kind(&b.name, &line_branches, default_branch.as_deref()),
                "stale": b.commit_time < stale_before,
            })
        })
        .collect();
    let tags = dm_git::list_refs(&tool, path, "refs/tags/", None).unwrap_or_default();
    repo_v["default_branch"] = json!(default_branch);
    repo_v["remotes"] = json!(r.remotes.iter().map(|x| json!({ "name": x.name, "forge": x.forge, "path": x.path, "primary": Some(&x.name) == primary_name.as_ref() })).collect::<Vec<_>>());
    repo_v["branches"] = json!(branch_vs);
    repo_v["tags"] = json!(tags.len());

    // PR（GitHub）
    let forge = primary.and_then(|x| s.p.forges.get(&x.forge).map(|f| (x, f)));
    let mut prs: Vec<forge_api::OpenPullRequest> = Vec::new();
    let mut pr_note = None;
    if !s.network {
        pr_note = Some("no_network".to_string());
    } else {
        match forge {
            Some((rm, f)) if forge_api::supports_observation(f.kind) => {
                let cred = s.forge_cred(&rm.forge, f);
                match auth::forge_client(s.p, &rm.forge)
                    .and_then(|http| forge_api::list_open_pull_requests(&http, f, &rm.path, cred.as_ref()))
                {
                    Ok(list) => prs = list,
                    Err(e) => errors.push(dm_core::tr!(
                        "PR の一覧を取得できません: {}",
                        "Cannot get the PR list: {}",
                        e.message
                    )),
                }
            }
            Some((_, f)) => {
                pr_note = Some(dm_core::tr!(
                    "{} の PR の一覧には未対応",
                    "Listing PRs of {} is not supported",
                    f.kind.as_str()
                ))
            }
            None => pr_note = Some(dm_core::text!("リモートがありません", "There is no remote").get().into()),
        }
    }
    let ci_of = |commit: &str| -> Value {
        match forge {
            Some((rm, f)) if s.network && forge_api::supports_observation(f.kind) => {
                let cred = s.forge_cred(&rm.forge, f);
                match auth::forge_client(s.p, &rm.forge)
                    .and_then(|http| forge_api::commit_ci_status(&http, f, &rm.path, cred.as_ref(), commit))
                {
                    Ok(st) => json!(st),
                    Err(e) => json!({ "state": "unknown", "error": e.message }),
                }
            }
            _ => Value::Null,
        }
    };
    let pr_json = |pr: &forge_api::OpenPullRequest, with_ci: bool| -> Value {
        let mut v = json!(pr);
        if with_ci && let Some(c) = &pr.head_commit {
            v["ci"] = ci_of(c);
        }
        v
    };
    let line_branch_set: Vec<&String> = line_branches.iter().collect();
    if s.network {
        repo_v["pull_requests"] = json!(
            prs.iter()
                .filter(|pr| !line_branch_set.iter().any(|b| **b == pr.target_branch))
                .map(|pr| pr_json(pr, false))
                .collect::<Vec<_>>()
        );
    }
    repo_v["pull_requests_note"] = json!(pr_note);

    // 系列
    let mut line_vs = Vec::new();
    for l in lines {
        let branch = a.line_branch(l).map(str::to_string).or_else(|| default_branch.clone());
        let mut v = json!({
            "system": a.id, "line": l.id, "repo": r.id, "branch": branch, "status": l.status,
        });
        let mut lerr: Vec<String> = Vec::new();
        let Some(branch) = branch else {
            lerr.push(
                dm_core::text!(
                    "既定のブランチが分かりません（系列に branch を書いてください）",
                    "The default branch is unknown (set branch on the line)"
                )
                .get()
                .into(),
            );
            v["errors"] = json!(lerr);
            line_vs.push(v);
            continue;
        };
        let full = format!("{prefix}{branch}");
        let Some(head) = branches.iter().find(|b| b.name == branch) else {
            lerr.push(dm_core::tr!(
                "ブランチ {ref_prefix}{branch} がありません",
                "Branch {ref_prefix}{branch} does not exist"
            ));
            v["errors"] = json!(lerr);
            line_vs.push(v);
            continue;
        };
        v["head"] = json!({
            "commit": head.commit,
            "date": dm_core::time::format_utc(head.commit_time),
            "subject": head.subject,
        });

        // 他のリモートとの差（ミラーなど）
        let mut others = Vec::new();
        for rm in r.remotes.iter().filter(|x| Some(&x.name) != primary_name.as_ref()) {
            let other = format!("refs/remotes/{}/{branch}", rm.name);
            let exists = dm_git::list_refs(&tool, path, &other, None).is_ok_and(|x| !x.is_empty());
            if !exists {
                others.push(json!({ "remote": rm.name, "exists": false }));
                continue;
            }
            match dm_git::ahead_behind(&tool, path, &full, &other) {
                Ok((ahead, behind)) => others.push(json!({
                    "remote": rm.name, "exists": true,
                    "commit": dm_git::rev_parse(&tool, path, &other).ok(),
                    "missing": ahead, "extra": behind,
                })),
                Err(e) => lerr.push(e.message),
            }
        }
        v["remotes"] = json!(others);

        // リリース（git のタグ）
        let mut release_version: Option<String> = None;
        let mut release_times: BTreeMap<String, i64> = BTreeMap::new();
        if let Some(pattern) = &l.release_tag {
            let merged = dm_git::list_refs(&tool, path, "refs/tags/", Some(&full)).unwrap_or_default();
            let mut rel: Vec<(String, &dm_git::RefInfo)> = merged
                .iter()
                .filter_map(|t| {
                    let m = match_pattern(pattern, &t.name)?;
                    let ver = m.get("version")?.clone();
                    l.versions.as_deref().is_none_or(|g| glob_match(g, &ver)).then_some((ver, t))
                })
                .collect();
            rel.sort_by(|x, y| y.1.created_time.cmp(&x.1.created_time).then_with(|| compare_versions(&y.0, &x.0)));
            release_times = rel.iter().map(|(ver, t)| (ver.clone(), t.created_time)).collect();
            v["releases"] = json!(rel.iter().take(LIST_LIMIT).map(|(ver, t)| json!({
                "tag": t.name, "version": ver, "commit": t.commit, "date": dm_core::time::format_utc(t.created_time),
            })).collect::<Vec<_>>());
            if let Some((ver, t)) = rel.first() {
                release_version = Some(ver.clone());
                let since = dm_git::commits_between(&tool, path, &t.commit, &full).unwrap_or_default();
                v["release"] = json!({
                    "tag": t.name, "version": ver, "commit": t.commit,
                    "date": dm_core::time::format_utc(t.created_time),
                    "commits_since": since.len(),
                    "unreleased": since.iter().rev().take(LIST_LIMIT).collect::<Vec<_>>(),
                });
            } else {
                v["release"] = Value::Null;
            }
        }

        // 上流の版
        let mut upstream_vals: BTreeMap<String, String> = BTreeMap::new();
        let mut ups = Vec::new();
        for u in &l.upstream {
            let value = read_upstream(&tool, path, &full, u);
            if let Ok(val) = &value {
                upstream_vals.insert(u.name.clone(), val.clone());
            }
            let mut e = match &value {
                Ok(val) => json!({ "name": u.name, "value": val }),
                Err(e) => json!({ "name": u.name, "error": e }),
            };
            // 上流の新しい版（上流のリポジトリのタグ）
            if let Some(src) = &u.source
                && s.network
            {
                let track = u.track.clone().or_else(|| value.as_ref().ok().map(|v| default_track(v)));
                e["source"] = json!(src);
                e["track"] = json!(track);
                match s.upstream_tags(src) {
                    Ok(tags) => {
                        let pattern = u.source_tag.as_deref().unwrap_or("{version}");
                        if let Some((ver, tag)) = latest_upstream(&tags, pattern, track.as_deref()) {
                            e["latest"] = json!(ver);
                            e["latest_tag"] = json!(tag);
                            if let Ok(cur) = &value {
                                e["outdated"] = json!(compare_versions(&ver, cur) == Ordering::Greater);
                            }
                        } else {
                            e["source_error"] = json!(dm_core::tr!(
                                "上流のタグ（{} 件）に、追う範囲 {} の {pattern} の形の正式版がありません",
                                "No release in the upstream tags ({}) matches the pattern {pattern} in the tracked range {}",
                                tags.len(),
                                track.as_deref().unwrap_or("*")
                            ));
                        }
                    }
                    Err(err) => e["source_error"] = json!(err),
                }
            }
            ups.push(e);
        }
        v["upstream"] = json!(ups);

        // CI と PR
        if s.network {
            v["ci"] = ci_of(&head.commit);
        }
        // 問い合わせていないときは PR を書かない（差で「閉じた」と誤らないため）
        if s.network {
            v["pull_requests"] = json!(
                prs.iter().filter(|pr| pr.target_branch == branch).map(|pr| pr_json(pr, true)).collect::<Vec<_>>()
            );
        }

        // 成果物
        let current = CurrentVersions { release: release_version, release_times, upstream: upstream_vals };
        v["artifacts"] = json!(l.artifacts.iter().map(|art| observe_artifact(s, l, art, &current)).collect::<Vec<_>>());
        if !lerr.is_empty() {
            v["errors"] = json!(lerr);
        }
        line_vs.push(v);
    }
    if !errors.is_empty() {
        repo_v["errors"] = json!(errors);
    }
    (repo_v, line_vs)
}

fn line_error(a: &App, l: &LineDef, msg: &str) -> Value {
    json!({ "system": a.id, "line": l.id, "repo": l.repo, "branch": a.line_branch(l), "status": l.status, "errors": [msg] })
}

/// 上流の版を系列の先頭のコミットから読む。
fn read_upstream(
    tool: &dm_exec::Tool,
    repo: &Path,
    rev: &str,
    u: &dm_core::model::UpstreamPin,
) -> std::result::Result<String, String> {
    if let (Some(file), Some(key)) = (&u.file, &u.key) {
        let text = dm_git::show_file(tool, repo, rev, file)
            .ok_or_else(|| dm_core::tr!("{file} がありません", "{file} does not exist"))?;
        for line in text.lines() {
            let line = line.trim();
            let rest = line.strip_prefix(key.as_str()).map(str::trim_start);
            if let Some(rest) = rest
                && let Some(val) = rest.strip_prefix('=').or_else(|| rest.strip_prefix(':'))
            {
                let val = val.trim().trim_matches(['"', '\'']);
                if !val.is_empty() {
                    return Ok(val.to_string());
                }
            }
        }
        return Err(dm_core::tr!("{file} に {key} がありません", "{file} has no {key}"));
    }
    if let Some(pattern) = &u.path {
        let (dir, last) = pattern.rsplit_once('/').unwrap_or(("", pattern));
        if dir.contains('{') {
            return Err(dm_core::text!(
                "path の {version} は最後の要素にだけ書けます",
                "{version} in path can only be in the last element"
            )
            .get()
            .into());
        }
        let names = dm_git::tree_names(tool, repo, rev, dir).map_err(|e| e.message)?;
        let mut found: Vec<String> =
            names.iter().filter_map(|n| match_pattern(last, n).and_then(|m| m.get("version").cloned())).collect();
        found.sort_by(|a, b| compare_versions(b, a));
        return found
            .into_iter()
            .next()
            .ok_or_else(|| dm_core::tr!("{pattern} に一致するものがありません", "Nothing matches {pattern}"));
    }
    Err(dm_core::text!("upstream の定義がありません", "There is no upstream definition").get().into())
}

/// 追う版の範囲の既定: 今の版の先頭 2 つの数字（`7.0.32` → `7.0.*`）。
fn default_track(current: &str) -> String {
    let parts: Vec<&str> = current.split('.').take(2).collect();
    format!("{}.*", parts.join("."))
}

/// 上流のタグから、追う範囲の最新の版（正式版だけ。数字と `.` の版）。戻り値は (版, タグ)。
fn latest_upstream(tags: &[String], pattern: &str, track: Option<&str>) -> Option<(String, String)> {
    let mut found: Vec<(String, String)> = tags
        .iter()
        .filter_map(|t| {
            let ver = match_pattern(pattern, t)?.get("version")?.clone();
            let release = !ver.is_empty() && ver.chars().all(|c| c.is_ascii_digit() || c == '.');
            (release && track.is_none_or(|g| glob_match(g, &ver))).then(|| (ver, t.clone()))
        })
        .collect();
    found.sort_by(|a, b| compare_versions(&b.0, &a.0));
    found.into_iter().next()
}

// ---------------------------------------------------------------- 成果物

struct CurrentVersions {
    /// 最新のリリースの版（git のタグから）
    release: Option<String>,
    /// リリースの版ごとのタグの作成日時（イメージのタグを新しい順に並べるため）
    release_times: BTreeMap<String, i64>,
    /// 上流の版
    upstream: BTreeMap<String, String>,
}

fn observe_artifact(s: &Session, l: &LineDef, art: &ArtifactDef, cur: &CurrentVersions) -> Value {
    let mut v = json!({ "id": art.id, "kind": art.kind });
    if !s.network {
        v["note"] = json!("no_network");
        return v;
    }
    match art.kind {
        ArtifactKind::Maven => {
            let (channel, coords) =
                (art.channel.clone().unwrap_or_default(), art.coordinates.clone().unwrap_or_default());
            v["coordinates"] = json!(coords);
            match s.maven(&channel, &coords) {
                Err(e) => v["errors"] = json!([e]),
                Ok(meta) => {
                    let mut vers: Vec<String> = meta
                        .versions
                        .iter()
                        .filter(|x| l.versions.as_deref().is_none_or(|g| glob_match(g, x)))
                        .cloned()
                        .collect();
                    // 版の文字列の比較では 1.7.0-tc11.0.27 と 1.7.0-b20261121 のような形の違う版を正しく並べられない。
                    // maven-metadata.xml の versions はおおむね配置した順（後ろほど新しい）だが、入れ替わっていることもある。
                    // そのため最新は「metadata の release（系列内のとき）→ git のリリースの版 → 配置順の最後」の順で決める
                    vers.reverse();
                    let latest = [meta.release.as_ref(), cur.release.as_ref()]
                        .into_iter()
                        .flatten()
                        .find(|x| vers.contains(*x))
                        .or(vers.first());
                    v["versions_total"] = json!(vers.len());
                    v["latest"] = json!(latest);
                    v["versions"] = json!(vers.iter().take(LIST_LIMIT).collect::<Vec<_>>());
                    v["metadata_release"] = json!(meta.release);
                    v["last_updated"] = json!(meta.last_updated);
                    if let Some(rv) = &cur.release {
                        v["has_release"] = json!(meta.versions.iter().any(|x| x == rv));
                    }
                }
            }
        }
        ArtifactKind::Image => {
            let (reg, repo) = (art.registry.clone().unwrap_or_default(), art.repository.clone().unwrap_or_default());
            v["registry"] = json!(reg);
            v["repository"] = json!(repo);
            let tags = match s.tags(&reg, &repo) {
                Ok(t) => t,
                Err(e) => {
                    v["errors"] = json!([e]);
                    return v;
                }
            };
            let patterns: Vec<String> = if art.tags.is_empty() { vec!["{version}".into()] } else { art.tags.clone() };
            // 版のタグ（置き換えを含む形に一致し、版が系列の versions に合うもの）
            let mut versioned: Vec<(String, BTreeMap<String, String>)> = Vec::new();
            // 動くタグ（latest など、置き換えを含まない形）そのものは版のタグとして数えない
            for t in tags.iter().filter(|t| !patterns.iter().any(|p| is_literal(p) && p == *t)) {
                for pat in patterns.iter().filter(|x| !is_literal(x)) {
                    if let Some(m) = match_pattern(pat, t) {
                        let ok = m.iter().all(|(k, val)| {
                            !(k == "version" || k.starts_with("upstream."))
                                || l.versions.as_deref().is_none_or(|g| glob_match(g, val))
                        });
                        if ok {
                            versioned.push((t.clone(), m));
                            break;
                        }
                    }
                }
            }
            let key = |m: &BTreeMap<String, String>| -> String {
                m.get("version")
                    .or_else(|| m.iter().find(|(k, _)| k.starts_with("upstream.")).map(|(_, v)| v))
                    .cloned()
                    .unwrap_or_default()
            };
            // 新しい順: タグの日付（{date}）→ git のリリースのタグの作成日時 → 版の比較。
            // 版の文字列だけでは 1.7.0-tc11.0.27 と 1.7.0-b20261121 のような形の違う版を並べられないため
            let when = |m: &BTreeMap<String, String>| -> Option<i64> {
                m.get("version").and_then(|v| cur.release_times.get(v).copied())
            };
            versioned.sort_by(|(ta, a), (tb, b)| {
                let by_date = b.get("date").cmp(&a.get("date"));
                if a.contains_key("date") && b.contains_key("date") && by_date != Ordering::Equal {
                    return by_date;
                }
                match (when(a), when(b)) {
                    (Some(x), Some(y)) if x != y => return y.cmp(&x),
                    (Some(_), None) => return Ordering::Less,
                    (None, Some(_)) => return Ordering::Greater,
                    _ => {}
                }
                compare_versions(&key(b), &key(a)).then_with(|| tb.cmp(ta))
            });
            let resolved: Vec<Value> = versioned
                .iter()
                .take(IMAGE_TAGS_RESOLVED)
                .map(|(t, m)| json!({ "tag": t, "vars": m, "digest": s.digest(&reg, &repo, t) }))
                .collect();
            let moving: Vec<Value> = patterns
                .iter()
                .filter(|x| is_literal(x))
                .map(|t| {
                    let exists = tags.iter().any(|x| x == t);
                    let digest = if exists { s.digest(&reg, &repo, t) } else { None };
                    let points_to: Vec<&str> = resolved
                        .iter()
                        .filter(|r| digest.is_some() && r["digest"].as_str() == digest.as_deref())
                        .filter_map(|r| r["tag"].as_str())
                        .collect();
                    json!({ "tag": t, "exists": exists, "digest": digest, "points_to": points_to })
                })
                .collect();
            v["tags_total"] = json!(tags.len());
            v["version_tags_total"] = json!(versioned.len());
            v["version_tags"] = json!(resolved);
            v["moving_tags"] = json!(moving);
            // 期待するタグ（最新のリリースの版、取り込んでいる上流の版）があるか
            let mut expect = BTreeMap::new();
            if let Some(rv) = &cur.release {
                expect.insert("version".to_string(), rv.clone());
            }
            for (k, val) in &cur.upstream {
                expect.insert(format!("upstream.{k}"), val.clone());
            }
            if !expect.is_empty() {
                let found = versioned.iter().find(|(_, m)| {
                    m.iter().filter(|(k, _)| expect.contains_key(*k)).all(|(k, val)| expect.get(k) == Some(val))
                        && m.keys().any(|k| expect.contains_key(k))
                });
                v["current"] = json!({ "expected": expect, "tag": found.map(|(t, _)| t) });
            }
            // 最新の版のイメージのラベル
            if let Some((t, _)) = versioned.first() {
                match s.image(&reg, &repo, t) {
                    Ok(Some(info)) => {
                        let labels: BTreeMap<&String, &String> =
                            info.labels.iter().filter(|(k, _)| LABELS.contains(&k.as_str())).collect();
                        v["latest"] = json!({
                            "tag": t, "digest": info.digest, "media_type": info.media_type,
                            "created": info.created, "labels": labels,
                        });
                    }
                    Ok(None) => {}
                    Err(e) => v["latest"] = json!({ "tag": t, "error": e }),
                }
            }
        }
    }
    v
}

/// Maven リポジトリの `maven-metadata.xml`。
pub(crate) fn fetch_maven(p: &Project, channel: &str, coordinates: &str) -> Result<MavenMeta> {
    let ch = p.channels.get(channel).ok_or_else(|| {
        Error::not_found(dm_core::tr!("チャネル {channel} がありません", "Channel {channel} does not exist"))
    })?;
    let (group, artifact) = coordinates.split_once(':').ok_or_else(|| {
        Error::invalid(dm_core::tr!("座標 {coordinates:?} が不正です", "Invalid coordinates {coordinates:?}"))
    })?;
    let url = format!("{}/{}/{artifact}/maven-metadata.xml", ch.url.trim_end_matches('/'), group.replace('.', "/"));
    let host = dm_http::parse_url(&ch.url).map(|(_, h)| h).unwrap_or_default();
    let resp = Client::new(vec![host]).send(&Request::get(url))?;
    if resp.status == 404 {
        return Ok(MavenMeta { versions: Vec::new(), release: None, last_updated: None });
    }
    let text = resp
        .error_for_status(&dm_core::tr!("{coordinates} の maven-metadata.xml", "maven-metadata.xml of {coordinates}"))?
        .text();
    Ok(parse_maven_metadata(&text))
}

fn parse_maven_metadata(text: &str) -> MavenMeta {
    let all = |text: &str, tag: &str| -> Vec<String> {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(i) = rest.find(&open) {
            let after = &rest[i + open.len()..];
            let Some(j) = after.find(&close) else { break };
            out.push(after[..j].trim().to_string());
            rest = &after[j + close.len()..];
        }
        out
    };
    // 版の一覧は <versions> の中だけ（直下の <version> はメタデータ自体の版のことがある）
    let versions = all(text, "versions").into_iter().next().unwrap_or_default();
    MavenMeta {
        versions: all(&versions, "version").into_iter().filter(|v| !v.is_empty()).collect(),
        release: all(text, "release").into_iter().next(),
        last_updated: all(text, "lastUpdated").into_iter().next(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_metadata() {
        let m = parse_maven_metadata(
            "<metadata><groupId>o</groupId><artifactId>a</artifactId><version>9</version><versioning><release>1.7.0</release><versions><version>1.5</version><version>1.7.0</version></versions><lastUpdated>20261121</lastUpdated></versioning></metadata>",
        );
        // 直下の <version> は数えない
        assert_eq!(m.versions, ["1.5", "1.7.0"]);
        assert_eq!(m.release.as_deref(), Some("1.7.0"));
        assert_eq!(m.last_updated.as_deref(), Some("20261121"));
    }

    #[test]
    fn upstream_latest() {
        let tags: Vec<String> = ["7.0.31", "7.0.32", "7.0.33rc1", "7.0.4", "7.2.0", "6.0.49", "zabbix-7.0.40"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(default_track("7.0.32"), "7.0.*");
        // rc は除き、7.0.4 より 7.0.32 が新しい
        assert_eq!(latest_upstream(&tags, "{version}", Some("7.0.*")), Some(("7.0.32".into(), "7.0.32".into())));
        assert_eq!(latest_upstream(&tags, "zabbix-{version}", None), Some(("7.0.40".into(), "zabbix-7.0.40".into())));
        assert_eq!(latest_upstream(&tags, "{version}", Some("9.*")), None);
    }

    #[test]
    fn branch_kinds() {
        let lines = vec!["v1.7".to_string()];
        assert_eq!(branch_kind("v1.7", &lines, Some("master")), "line");
        assert_eq!(branch_kind("master", &lines, Some("master")), "default");
        assert_eq!(branch_kind("dependabot/maven/x", &lines, None), "bot");
        assert_eq!(branch_kind("snyk-upgrade-1", &lines, None), "bot");
        assert_eq!(branch_kind("feature/x", &lines, None), "other");
    }
}
