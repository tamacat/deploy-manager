//! リリース（旧 M5、docs/design.md 12.7）: 系列のブランチにリリースのタグを push し、
//! CI が作った成果物（Maven の版・イメージのタグ）を観測して確かめる。
//!
//! - タグを作って push するのは人だけ（取り消しが難しい外部への書き込み）。`dry_run` で条件と push 先を返す
//! - 成果物は作らない。CI が作ったものを `inventory.collect`（系列で絞る）で読み、期待する版があれば確認済みにする
//! - 記録は管理リポジトリの `systems/<system>/releases/<line>/<version>.json`。操作ごとに 1 コミット

use crate::change::{git_for, target_of};
use crate::ops::{git_tool, load, opt, req};
use crate::schema::{self, boolean, object, string};
use crate::{Access, Context, Op, auth};
use dm_core::audit::{Actor, ActorKind};
use dm_core::model::LineDef;
use dm_core::pattern::glob_match;
use dm_core::project::{App, Project};
use dm_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

fn target() -> Vec<schema::Prop> {
    vec![
        schema::project(),
        string("system", dm_core::text!("システム ID", "System ID").get(), true),
        string("line", dm_core::text!("系列 ID", "Line ID").get(), true),
    ]
}

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "release.create",
            summary: dm_core::text!(
                "系列のブランチにリリースのタグ（release_tag の形）を打って push する。成果物は CI が作る。force はしない",
                "Tag the line branch with a release tag (release_tag pattern) and push it. Artifacts are built by CI. No force push"
            )
            .get(),
            access: Access::RemoteWrite,
            ai: false,
            input: || {
                let mut props = target();
                props.push(string("version", dm_core::text!("リリースする版（例: 1.7.1）", "Version to release (e.g. 1.7.1)").get(), true));
                props.push(string(
                    "commit",
                    dm_core::text!(
                        "タグを打つコミット（省略時はリモートの系列のブランチの先頭。ブランチに含まれるコミットだけ）",
                        "Commit to tag (default: the head of the line branch on the remote; must be on the branch)"
                    )
                    .get(),
                    false,
                ));
                props.push(boolean("dry_run", dm_core::text!("確認だけ行い、タグを作らない", "Only check, do not create the tag").get()));
                object(props)
            },
            handler: release_create,
        },
        Op {
            name: "release.verify",
            summary: dm_core::text!(
                "リリースの成果物（Maven の版・イメージのタグ）が出たかを、系列の状態を集めて確かめる。そろえば確認済みにする",
                "Check whether the release artifacts (Maven version, image tags) have appeared by collecting the line status; mark verified when all are present"
            )
            .get(),
            access: Access::LocalWrite,
            ai: true,
            input: || {
                let mut props = target();
                props.push(string(
                    "version",
                    dm_core::text!("版（省略時は確認していない最新のリリース）", "Version (default: the newest unverified release)").get(),
                    false,
                ));
                object(props)
            },
            handler: release_verify,
        },
        Op {
            name: "release.list",
            summary: dm_core::text!(
                "このツールで打ったリリースの記録（新しい順）",
                "Release records created by this tool (newest first)"
            )
            .get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string("line", dm_core::text!("系列 ID（省略時はすべて）", "Line ID (default: all)").get(), false),
                ])
            },
            handler: release_list,
        },
    ]
}

/// リリースの記録。
#[derive(Serialize, Deserialize, Debug, Clone)]
struct ReleaseRecord {
    system: String,
    line: String,
    version: String,
    tag: String,
    commit: String,
    branch: String,
    repo: String,
    remote: String,
    url: String,
    at: String,
    actor: Actor,
    /// `pushed`（タグを push した）/ `verified`（成果物を確かめた）
    state: String,
    #[serde(default)]
    verified_at: Option<String>,
    /// 最後に確かめたときの成果物ごとの結果
    #[serde(default)]
    artifacts: Vec<Value>,
}

fn records_dir(app: &App) -> PathBuf {
    app.dir.join("releases")
}

fn record_path(app: &App, line: &str, version: &str) -> PathBuf {
    records_dir(app).join(line).join(format!("{version}.json"))
}

fn read_records(app: &App, line: Option<&str>) -> Vec<ReleaseRecord> {
    let mut out = Vec::new();
    let Ok(dirs) = fs::read_dir(records_dir(app)) else { return out };
    for d in dirs.flatten() {
        let name = d.file_name().to_string_lossy().to_string();
        if line.is_some_and(|l| l != name) {
            continue;
        }
        let Ok(files) = fs::read_dir(d.path()) else { continue };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().is_some_and(|e| e == "json")
                && let Ok(text) = fs::read_to_string(&path)
                && let Ok(r) = serde_json::from_str::<ReleaseRecord>(&text)
            {
                out.push(r);
            }
        }
    }
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out
}

fn write_record(path: &Path, r: &ReleaseRecord) -> Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| Error::io_at(d, e))?;
    }
    let mut text = serde_json::to_string_pretty(r).map_err(|e| Error::invalid(e.to_string()))?;
    text.push('\n');
    fs::write(path, text).map_err(|e| Error::io_at(path, e))
}

/// 版として使える文字（タグ名・ファイル名になるため）。
fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
        && !v.contains("..")
}

/// 系列の版とタグ名を確かめる。
fn tag_for(app: &App, l: &LineDef, version: &str) -> Result<String> {
    let pattern = l.release_tag.as_deref().ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "系列 {} にリリースのタグの形（release_tag）がありません。構成の画面で系列に入れてください",
            "Line {} has no release tag pattern (release_tag). Set it on the line in the Structure screen",
            l.id
        ))
    })?;
    if !valid_version(version) {
        return Err(Error::invalid(dm_core::tr!(
            "版 {version:?} は使えません（英数字で始まり、英数字と . - _ + だけ）",
            "Version {version:?} cannot be used (must start with a letter or digit and contain only letters, digits and . - _ +)"
        )));
    }
    if let Some(g) = &l.versions
        && !glob_match(g, version)
    {
        return Err(Error::invalid(dm_core::tr!(
            "版 {version} は系列 {} の版の形 {g} に合いません",
            "Version {version} does not match the version pattern {g} of line {}",
            l.id
        )));
    }
    let tag = pattern.replace("{version}", version);
    if tag.contains('{') || tag.contains('}') {
        return Err(Error::invalid(dm_core::tr!(
            "リリースのタグの形 {pattern} に {{version}} 以外の置き換えがあるため、このツールではタグを打てません（システム {}）",
            "The release tag pattern {pattern} has placeholders other than {{version}}, so this tool cannot create the tag (system {})",
            app.id
        )));
    }
    Ok(tag)
}

fn line_of<'a>(app: &'a App, id: &str) -> Result<&'a LineDef> {
    app.line(id).ok_or_else(|| {
        Error::not_found(dm_core::tr!("システム {} に系列 {id} はありません", "System {} has no line {id}", app.id))
    })
}

fn release_create(ctx: &Context, input: &Value) -> Result<Value> {
    if ctx.actor.kind != ActorKind::Human {
        return Err(Error::denied(
            dm_core::text!("リリースのタグは人だけが打てます", "Only humans can create release tags").get(),
        ));
    }
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let l = line_of(app, req(input, "line")?)?;
    let version = req(input, "version")?.trim();
    let tag = tag_for(app, l, version)?;
    let dry_run = input.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let repo = app.repo(&l.repo).ok_or_else(|| {
        Error::invalid(dm_core::tr!("系列 {} のソース {} がありません", "Line {} has no source {}", l.id, l.repo))
    })?;
    let target = target_of(&p, app, &l.repo, None)?;
    let (git, config) = git_for(ctx, &p, &target.forge);
    let tool = git_tool(ctx);
    let checkout = ctx.ws.checkout(p.id(), &app.id, &repo.id)?;

    // 手元の clone をリモートにそろえる（古いブランチにタグを打たないため）
    if checkout.managed && !repo.remotes.is_empty() {
        crate::ops::remote_specs(&p, repo)
            .and_then(|specs| dm_git::sync_managed(&tool, &checkout.path, &specs, repo.branch.as_deref()))
            .map_err(|e| {
                Error::tool(dm_core::tr!(
                    "リポジトリ {} をリモートから取得できません: {}",
                    "Cannot fetch repository {} from the remote: {}",
                    repo.id,
                    e.message
                ))
            })?;
    }
    if !dm_git::is_work_tree(&tool, &checkout.path) {
        return Err(Error::not_found(dm_core::tr!(
            "{} は git の作業コピーではありません（状態を集めるか `dm repo sync` を実行してください）",
            "{} is not a git working copy (collect the status or run `dm repo sync`)",
            checkout.path.display()
        )));
    }
    let branch = match app.line_branch(l) {
        Some(b) => b.to_string(),
        None => dm_git::symbolic_ref(&tool, &checkout.path, &format!("refs/remotes/{}/HEAD", target.remote))
            .map(|s| s.split_once('/').map(|(_, b)| b.to_string()).unwrap_or(s))
            .ok_or_else(|| {
                Error::invalid(dm_core::tr!(
                    "系列 {} のブランチが決まりません（系列かソースにブランチを書いてください）",
                    "The branch of line {} cannot be determined (set a branch on the line or source)",
                    l.id
                ))
            })?,
    };

    let mut blockers: Vec<String> = Vec::new();
    let branch_ref = format!("refs/heads/{branch}");
    let tag_ref = format!("refs/tags/{tag}");
    let remote_head = dm_git::ls_remote_with(&git, &target.url, &branch_ref, &config)?;
    if remote_head.is_none() {
        blockers.push(dm_core::tr!(
            "リモート（{}）にブランチ {branch} がありません",
            "Branch {branch} does not exist on the remote ({})",
            target.remote
        ));
    }
    // リモートのブランチの先頭を手元に取る（タグを打つコミットがブランチに含まれるかを確かめるため）
    if remote_head.is_some() {
        dm_git::fetch_ref_with(&git, &checkout.path, &target.url, &branch_ref, &config)?;
    }
    let commit = match opt(input, "commit").map(str::trim).filter(|c| !c.is_empty()) {
        None => remote_head.clone(),
        Some(c) => match dm_git::rev_parse(&tool, &checkout.path, &format!("{c}^{{commit}}")) {
            Ok(full) => {
                if let Some(h) = &remote_head
                    && !dm_git::is_ancestor(&tool, &checkout.path, &full, h).unwrap_or(false)
                {
                    blockers.push(dm_core::tr!(
                        "コミット {c} はリモートのブランチ {branch} に含まれていません",
                        "Commit {c} is not on the remote branch {branch}"
                    ));
                }
                Some(full)
            }
            Err(_) => {
                blockers.push(dm_core::tr!("コミット {c} が見つかりません", "Commit {c} was not found"));
                None
            }
        },
    };
    if let Some(at) = dm_git::ls_remote_with(&git, &target.url, &tag_ref, &config)? {
        blockers.push(dm_core::tr!(
            "タグ {tag} はリモートにすでにあります（{}）",
            "Tag {tag} already exists on the remote ({})",
            &at[..at.len().min(12)]
        ));
    }
    let local_tag = dm_git::rev_parse(&tool, &checkout.path, &format!("{tag_ref}^{{commit}}")).ok();
    if let (Some(lt), Some(c)) = (&local_tag, &commit)
        && lt != c
    {
        blockers.push(dm_core::tr!(
            "手元の clone にタグ {tag} が別のコミット（{}）を指して残っています",
            "Tag {tag} remains in the local clone pointing to another commit ({})",
            &lt[..lt.len().min(12)]
        ));
    }
    if record_path(app, &l.id, version).exists() {
        blockers.push(dm_core::tr!(
            "版 {version} のリリースの記録がすでにあります",
            "A release record for version {version} already exists"
        ));
    }
    // 知らせるだけのこと: 同じコミットにすでにリリースのタグがある（成果物の作り直しになる）
    let mut warnings: Vec<String> = Vec::new();
    if let (Some(c), Some(pattern)) = (&commit, l.release_tag.as_deref()) {
        let same: Vec<String> = dm_git::git(&tool, Some(&checkout.path), &["tag", "--points-at", c])
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|t| *t != tag && dm_core::pattern::match_pattern(pattern, t).is_some())
            .map(str::to_string)
            .collect();
        if !same.is_empty() {
            warnings.push(dm_core::tr!(
                "このコミットにはすでにリリースのタグ {} があります（前のリリースから変更がありません）",
                "This commit already has release tag {} (no changes since that release)",
                same.join(", ")
            ));
        }
    }
    // pom.xml の版（CI がタグと pom の版の一致を確かめることが多い。tamacat-httpd の release.yml など）
    let mut pom_version = None;
    if let Some(c) = &commit
        && let Some(pom) = dm_git::show_file(&tool, &checkout.path, c, "pom.xml")
        && let Some(pv) = pom_project_version(&pom)
    {
        if pv != version {
            warnings.push(dm_core::tr!(
                "pom.xml の版は {pv} で、リリースの版 {version} と違います（CI がタグと pom の版の一致を確かめるなら、成果物は作られません。先に pom の版を上げたコミットを系列のブランチに入れてください）",
                "The version in pom.xml is {pv}, which differs from the release version {version} (if CI checks that the tag matches the pom version, no artifacts will be built; first put a commit that bumps the pom version on the line branch)"
            ));
        }
        pom_version = Some(pv);
    }
    let artifacts: Vec<Value> = l.artifacts.iter().map(expected_artifact).collect();
    let plan = json!({
        "system": app.id, "line": l.id, "version": version, "tag": tag, "commit": commit, "branch": branch,
        "target": { "repo": repo.id, "remote": target.remote, "url": dm_forge::redact_url(&target.url) },
        "artifacts": artifacts, "warnings": warnings, "pom_version": pom_version,
    });
    if dry_run {
        let mut out = plan;
        out["ready"] = json!(blockers.is_empty());
        out["blockers"] = json!(blockers);
        out["dry_run"] = json!(true);
        return Ok(out);
    }
    if !blockers.is_empty() {
        return Err(Error::denied(dm_core::tr!(
            "タグを打てません: {}",
            "Cannot create the tag: {}",
            blockers.join(" / ")
        )));
    }
    let commit = commit.expect("blockers が空ならコミットはある");

    // タグを作って push する。push できなければ手元のタグを消す
    if local_tag.is_none() {
        dm_git::create_tag(
            &tool,
            &checkout.path,
            &tag,
            &commit,
            &format!("{} {} {version}", app.display_name(), l.id),
        )?;
    }
    if let Err(e) = dm_git::push_with(&git, &checkout.path, &target.url, &format!("{tag_ref}:{tag_ref}"), &config) {
        if local_tag.is_none() {
            let _ = dm_git::git(&tool, Some(&checkout.path), &["tag", "-d", &tag]);
        }
        return Err(e);
    }

    let record = ReleaseRecord {
        system: app.id.clone(),
        line: l.id.clone(),
        version: version.to_string(),
        tag: tag.clone(),
        commit: commit.clone(),
        branch,
        repo: repo.id.clone(),
        remote: target.remote.clone(),
        url: dm_forge::redact_url(&target.url),
        at: dm_core::time::now_utc(),
        actor: ctx.actor.clone(),
        state: "pushed".into(),
        verified_at: None,
        artifacts: Vec::new(),
    };
    let path = record_path(app, &l.id, version);
    write_record(&path, &record)?;
    let committed = crate::setup::commit(
        ctx,
        &p,
        &[&path],
        &dm_core::tr!("dm: {} {} のリリース {tag}", "dm: release {tag} of {} {}", app.id, l.id),
    )
    .map_err(|e| {
        Error::io(dm_core::tr!(
            "タグは push しましたが、記録のコミットに失敗しました: {}",
            "The tag was pushed, but committing the record failed: {}",
            e.message
        ))
    })?;
    let mut out = plan;
    out["pushed"] = json!(true);
    out["commit"] = json!(commit);
    out["record_commit"] = committed;
    out["next"] = json!(
        dm_core::text!(
            "CI が成果物を作り終えたら、release.verify で確かめてください",
            "When CI has built the artifacts, check them with release.verify"
        )
        .get()
    );
    Ok(out)
}

/// pom.xml のプロジェクトの版（`<parent>` の版と、依存・ビルドの中の版は除く）。`${...}` の版は読まない。
fn pom_project_version(pom: &str) -> Option<String> {
    let mut text = pom.to_string();
    if let (Some(s), Some(e)) = (text.find("<parent>"), text.find("</parent>"))
        && s < e
    {
        text.replace_range(s..e + "</parent>".len(), "");
    }
    let end = ["<properties>", "<dependencyManagement>", "<dependencies>", "<build>", "<profiles>", "<modules>"]
        .iter()
        .filter_map(|m| text.find(m))
        .min()
        .unwrap_or(text.len());
    let head = &text[..end];
    let s = head.find("<version>")? + "<version>".len();
    let e = head[s..].find("</version>")? + s;
    let v = head[s..e].trim();
    (!v.is_empty() && !v.contains("${")).then(|| v.to_string())
}

/// 系列の成果物と、確かめる内容（設定から）。
fn expected_artifact(a: &dm_core::model::ArtifactDef) -> Value {
    json!({
        "id": a.id, "kind": a.kind,
        "coordinates": a.coordinates, "repository": a.repository, "tags": a.tags,
    })
}

fn release_verify(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let l = line_of(app, req(input, "line")?)?;
    let mut rec = match opt(input, "version") {
        Some(v) => {
            let path = record_path(app, &l.id, v);
            let text = fs::read_to_string(&path).map_err(|_| {
                Error::not_found(dm_core::tr!(
                    "系列 {} に版 {v} のリリースの記録がありません",
                    "Line {} has no release record for version {v}",
                    l.id
                ))
            })?;
            serde_json::from_str::<ReleaseRecord>(&text).map_err(|e| Error::invalid(e.to_string()))?
        }
        None => read_records(app, Some(&l.id)).into_iter().find(|r| r.state != "verified").ok_or_else(|| {
            Error::not_found(dm_core::tr!(
                "系列 {} に確かめていないリリースはありません",
                "Line {} has no unverified release",
                l.id
            ))
        })?,
    };

    // 系列だけ状態を集める（git のタグ・CI・成果物）
    let snap = crate::inventory::collect(ctx, &json!({ "project": p.id(), "system": app.id, "line": l.id }))?;
    let line_v = snap["lines"]
        .as_array()
        .and_then(|ls| ls.iter().find(|x| x["line"] == l.id.as_str()))
        .cloned()
        .unwrap_or(Value::Null);
    let (checks, all_ok, tag_seen) = evaluate(&line_v, &rec);
    let ci = ci_of(ctx, &p, app, l, &rec.commit, &line_v);

    let path = record_path(app, &l.id, &rec.version);
    let mut record_commit = Value::Null;
    if all_ok && rec.state != "verified" {
        rec.state = "verified".into();
        rec.verified_at = Some(dm_core::time::now_utc());
        rec.artifacts = checks.clone();
        write_record(&path, &rec)?;
        record_commit = crate::setup::commit(
            ctx,
            &p,
            &[&path],
            &dm_core::tr!("dm: {} {} のリリース {} を確認", "dm: verify release {} of {} {}", app.id, l.id, rec.tag),
        )?;
    }
    Ok(json!({
        "system": app.id, "line": l.id, "version": rec.version, "tag": rec.tag, "commit": rec.commit,
        "state": rec.state, "verified": rec.state == "verified", "tag_seen": tag_seen,
        "ci": ci, "artifacts": checks, "snapshot": snap["snapshot"], "record_commit": record_commit,
        "next": if all_ok { Value::Null } else {
            json!(dm_core::text!(
                "成果物がまだそろっていません。CI の結果を確かめ、終わってから release.verify をもう一度実行してください",
                "Not all artifacts are present yet. Check the CI result and run release.verify again when it has finished"
            ).get())
        },
    }))
}

/// 集めた系列の状態から、リリースのタグと成果物を確かめる。戻り値は（成果物ごとの結果、すべてそろったか、タグが見えたか）。
fn evaluate(line_v: &Value, rec: &ReleaseRecord) -> (Vec<Value>, bool, bool) {
    let releases = line_v["releases"].as_array().cloned().unwrap_or_default();
    let tag_seen = releases.iter().any(|r| r["tag"] == rec.tag.as_str() && r["commit"] == rec.commit.as_str());
    let is_latest = line_v["release"]["version"] == rec.version.as_str();
    let mut ok = tag_seen;
    let mut out = Vec::new();
    for a in line_v["artifacts"].as_array().into_iter().flatten() {
        let mut r = json!({ "id": a["id"], "kind": a["kind"] });
        if let Some(errs) = a["errors"].as_array() {
            r["found"] = json!(false);
            r["error"] = json!(errs.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" / "));
            ok = false;
            out.push(r);
            continue;
        }
        match a["kind"].as_str() {
            Some("maven") => {
                let listed = a["versions"].as_array().is_some_and(|vs| vs.iter().any(|x| x == rec.version.as_str()));
                let found = listed || (is_latest && a["has_release"] == true);
                r["coordinates"] = a["coordinates"].clone();
                r["version"] = json!(rec.version);
                r["found"] = json!(found);
                ok &= found;
            }
            Some("image") => {
                r["repository"] = a["repository"].clone();
                let by_version = a["version_tags"]
                    .as_array()
                    .and_then(|ts| ts.iter().find(|t| t["vars"]["version"] == rec.version.as_str()).cloned());
                let tag = by_version
                    .as_ref()
                    .map(|t| t["tag"].clone())
                    .or_else(|| is_latest.then(|| a["current"]["tag"].clone()).filter(|t| !t.is_null()));
                let found = tag.is_some();
                r["tag"] = tag.unwrap_or(Value::Null);
                r["digest"] = by_version.map(|t| t["digest"].clone()).unwrap_or(Value::Null);
                r["found"] = json!(found);
                // 動くタグ（latest など）の向き先は、確認の条件にしない（知らせるだけ）
                r["moving_tags"] = a["moving_tags"].clone();
                ok &= found;
            }
            _ => {}
        }
        out.push(r);
    }
    (out, ok, tag_seen)
}

/// タグを打ったコミットの CI の状態（HEAD なら集めた値を使う）。
fn ci_of(ctx: &Context, p: &Project, app: &App, l: &LineDef, commit: &str, line_v: &Value) -> Value {
    if line_v["head"]["commit"] == commit && !line_v["ci"].is_null() {
        return line_v["ci"].clone();
    }
    let Some(repo) = app.repo(&l.repo) else { return Value::Null };
    let Some(rm) = repo.remotes.iter().find(|x| x.primary).or(repo.remotes.first()) else { return Value::Null };
    let Some(f) = p.forges.get(&rm.forge) else { return Value::Null };
    if !dm_forge::api::supports_observation(f.kind) {
        return Value::Null;
    }
    let cred = if matches!(auth::method(f).as_str(), "none" | "") {
        None
    } else {
        auth::forge_credential(ctx, p, &rm.forge).ok()
    };
    match auth::forge_client(p, &rm.forge)
        .and_then(|http| dm_forge::api::commit_ci_status(&http, f, &rm.path, cred.as_ref(), commit))
    {
        Ok(st) => json!(st),
        Err(e) => json!({ "state": "unknown", "error": e.message }),
    }
}

fn release_list(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let line = opt(input, "line");
    if let Some(id) = line {
        line_of(app, id)?;
    }
    let records = read_records(app, line);
    Ok(json!({ "system": app.id, "line": line, "releases": records }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(version: &str) -> ReleaseRecord {
        ReleaseRecord {
            system: "httpd".into(),
            line: "1.7".into(),
            version: version.into(),
            tag: format!("v{version}"),
            commit: "c0ffee".into(),
            branch: "v1.7".into(),
            repo: "httpd".into(),
            remote: "origin".into(),
            url: "https://example.invalid/x.git".into(),
            at: "2026-12-07T00:00:00Z".into(),
            actor: Actor { kind: ActorKind::Human, id: "me".into() },
            state: "pushed".into(),
            verified_at: None,
            artifacts: Vec::new(),
        }
    }

    #[test]
    fn versions() {
        assert!(valid_version("1.7.1"));
        assert!(valid_version("1.7.0-b20261207"));
        assert!(!valid_version("-1"));
        assert!(!valid_version("1/2"));
        assert!(!valid_version("1..2"));
        assert!(!valid_version(""));
    }

    #[test]
    fn pom_versions() {
        let pom = "<project><parent><version>9</version></parent><artifactId>a</artifactId><version>1.7.1</version>                   <dependencies><dependency><version>2</version></dependency></dependencies></project>";
        assert_eq!(pom_project_version(pom).as_deref(), Some("1.7.1"));
        assert_eq!(pom_project_version("<project><version>${revision}</version></project>"), None);
        assert_eq!(pom_project_version("<project><dependencies><version>2</version></dependencies></project>"), None);
    }

    #[test]
    fn evaluate_artifacts() {
        let line = json!({
            "releases": [{ "tag": "v1.7.1", "version": "1.7.1", "commit": "c0ffee" }],
            "release": { "version": "1.7.1" },
            "artifacts": [
                { "id": "jar", "kind": "maven", "versions": ["1.7.1", "1.7.0"], "has_release": true },
                { "id": "image", "kind": "image", "version_tags": [{ "tag": "1.7.1", "vars": { "version": "1.7.1" }, "digest": "sha256:1" }], "moving_tags": [] },
            ],
        });
        let (checks, ok, seen) = evaluate(&line, &rec("1.7.1"));
        assert!(ok && seen);
        assert_eq!(checks[1]["tag"], "1.7.1");

        // イメージがまだ無い（CI が終わっていない）
        let mut pending = line.clone();
        pending["artifacts"][1]["version_tags"] = json!([]);
        pending["artifacts"][1]["current"] = json!({ "tag": null });
        let (checks, ok, _) = evaluate(&pending, &rec("1.7.1"));
        assert!(!ok);
        assert_eq!(checks[1]["found"], false);

        // タグが見えない（別のコミットを指している）
        let (_, ok, seen) = evaluate(&line, &ReleaseRecord { commit: "other".into(), ..rec("1.7.1") });
        assert!(!ok && !seen);
    }
}
