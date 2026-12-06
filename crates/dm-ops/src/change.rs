//! 変更の提案・検証・承認・反映（P1。docs/design.md 3.2、5.5、5.6、9.3）。
//!
//! ```text
//! change.propose ─▶ change.validate ─▶ change.approve（人・署名付きコミット）─▶ publish.run（git push / イメージ）─▶ change.verify
//! ```
//!
//! 管理リポジトリ（プロジェクトのルート）に次を記録し、操作ごとにコミットする。
//! - `systems/<system>/changes/<CR>.json` … ChangeRequest
//! - `systems/<system>/approvals/<CR>/<approver>.toml` … 承認（署名付きコミットで追加する）
//! - `systems/<system>/ledger.jsonl` … 更新履歴の台帳（ハッシュチェーン）
//! - `systems/<system>/sbom/<CR>.cdx.json` … 反映した内容の SBOM
//!
//! 提案の作業コピーはワークスペースの `state/projects/<p>/work/<CR>/<repo>`（元の作業コピーには書き込まない）。

use crate::ops::{git_tool, load, opt, req, to_value};
use crate::schema::{self, boolean, enumeration, object, string};
use crate::{Access, Channel, Context, Op};
use dm_core::audit::ActorKind;
use dm_core::change::{
    self, ChangeRequest, FindingRef, HistoryEntry, PublishRecord, PullRequestRef, State, Validation,
};
use dm_core::finding::{FindingKind, Severity};
use dm_core::ledger::{self, LedgerEntry};
use dm_core::model::{LineDef, PublishMode, RepoDef, UpdateSettings};
use dm_core::project::{App, Project};
use dm_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn cr() -> schema::Prop {
    string("change", "ChangeRequest ID（CR-…）", true)
}

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "change.propose",
            summary: "依存の更新を提案する（更新アダプタで更新・ビルド確認し、ChangeRequest を作る。リモートには書き込まない）",
            access: Access::LocalWrite,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    string("repo", "リポジトリ ID（省略時は updater のある ソースのリポジトリ）", false),
                    string("line", "系列 ID（系列のブランチと、系列の updater・update（JDK など）で提案する）", false),
                    string("title", "題名", false),
                ])
            },
            handler: change_propose,
        },
        Op {
            name: "change.progress",
            summary: "作成中の提案の進み具合（作業コピーの用意、更新ツールが確かめた候補）を読む",
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project()]),
            handler: change_progress,
        },
        Op {
            name: "change.adopt",
            summary: "既存の PR（dependabot・自動更新ツールなど）を ChangeRequest として取り込む（PR の head を手元に取得するだけで、リモートには書き込まない）",
            access: Access::LocalWrite,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    string("pr", "PR の番号", true),
                    string("line", "系列 ID（省略時は PR の宛先のブランチから決める）", false),
                    string(
                        "repo",
                        "リポジトリ ID（line を指定しないとき。省略時は システムの ソースのリポジトリ）",
                        false,
                    ),
                ])
            },
            handler: change_adopt,
        },
        Op {
            name: "change.validate",
            summary: "提案を検証する（作業コピーを再スキャンし、解消・残存・新規の脆弱性を記録する）",
            access: Access::LocalWrite,
            ai: true,
            input: || object(vec![schema::project(), string("system", "システム ID", true), cr()]),
            handler: change_validate,
        },
        Op {
            name: "change.list",
            summary: "ChangeRequest の一覧",
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID（省略時は全システム）", false),
                    string("line", "系列 ID（app と一緒に指定）", false),
                    enumeration(
                        "state",
                        "状態",
                        &["proposed", "validated", "approved", "published", "verified", "rejected", "closed"],
                        false,
                    ),
                ])
            },
            handler: change_list,
        },
        Op {
            name: "change.show",
            summary: "ChangeRequest の詳細（更新内容、検証結果、承認、環境ごとの publish の可否）",
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("system", "システム ID", true), cr()]),
            handler: change_show,
        },
        Op {
            name: "change.diff",
            summary: "提案の差分（元のコミットから提案のコミットまで。ファイル一覧と unified diff）",
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    cr(),
                    string("file", "このファイルだけのパッチにする", false),
                ])
            },
            handler: change_diff,
        },
        Op {
            name: "change.approve",
            summary: "提案を承認する（承認記録を署名付きコミットで管理リポジトリに追加する）",
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    cr(),
                    string("comment", "コメント", false),
                    boolean("unsigned", "署名せずにコミットする（allow_unsigned_approvals の環境でだけ数える）"),
                ])
            },
            handler: change_approve,
        },
        Op {
            name: "change.close",
            summary: "提案を取り下げる",
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    cr(),
                    string("reason", "理由", false),
                ])
            },
            handler: change_close,
        },
        Op {
            name: "publish.run",
            summary: "環境へ反映する（deploy 先のリポジトリへ git push。昇格順・承認数・ロールを確認する。AI は本番に反映できない）",
            access: Access::RemoteWrite,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    cr(),
                    string("env", "環境", true),
                    boolean("dry_run", "確認だけ行い、push しない"),
                ])
            },
            handler: publish_run,
        },
        Op {
            name: "change.merge",
            summary: "承認した提案を系列のブランチへ取り込む（環境を使わないシステム。提案のコミットを元のブランチへ fast-forward で push する。force はしない）",
            access: Access::RemoteWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    cr(),
                    boolean("dry_run", "確認だけ行い、push しない"),
                ])
            },
            handler: change_merge,
        },
        Op {
            name: "change.review",
            summary: "提案をレビュー用の PR にする（提案のブランチを ソースのリポジトリへ push し、元のブランチへの PR を作る）",
            access: Access::RemoteWrite,
            ai: true,
            input: || object(vec![schema::project(), string("system", "システム ID", true), cr()]),
            handler: change_review,
        },
        Op {
            name: "change.verify",
            summary: "反映先のリモートの ref が反映したコミットを指しているか確認する",
            access: Access::LocalWrite,
            ai: true,
            input: || object(vec![schema::project(), string("system", "システム ID", true), cr()]),
            handler: change_verify,
        },
        Op {
            name: "ledger.verify",
            summary: "更新履歴の台帳（systems/<system>/ledger.jsonl）のハッシュチェーンを検証する",
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("system", "システム ID（省略時は全システム）", false)]),
            handler: ledger_verify,
        },
        Op {
            name: "vex.add",
            summary: "VEX（脆弱性の影響有無の判断）を記録する（systems/<system>/vex/openvex.json）",
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    string("vulnerability", "脆弱性 ID（CVE / GHSA など）", true),
                    enumeration("status", "状態", &["not_affected", "affected", "fixed", "under_investigation"], true),
                    enumeration(
                        "justification",
                        "not_affected の根拠",
                        &[
                            "component_not_present",
                            "vulnerable_code_not_present",
                            "vulnerable_code_not_in_execute_path",
                            "vulnerable_code_cannot_be_controlled_by_adversary",
                            "inline_mitigations_already_exist",
                        ],
                        false,
                    ),
                    string("statement", "判断の説明", false),
                ])
            },
            handler: vex_add,
        },
    ]
}

// ---------------------------------------------------------------- 共通

fn valid_cr_id(id: &str) -> bool {
    id.starts_with("CR-") && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn cr_path(app: &App, id: &str) -> PathBuf {
    app.dir.join("changes").join(format!("{id}.json"))
}

fn ledger_path(app: &App) -> PathBuf {
    app.dir.join("ledger.jsonl")
}

fn approvals_dir(app: &App, id: &str) -> PathBuf {
    app.dir.join("approvals").join(id)
}

fn work_root(ctx: &Context, p: &Project, id: &str) -> PathBuf {
    ctx.ws.project_state_dir(p.id()).join("work").join(id)
}

fn load_cr(app: &App, id: &str) -> Result<ChangeRequest> {
    if !valid_cr_id(id) {
        return Err(Error::invalid(format!("ChangeRequest ID {id:?} は使えません")));
    }
    let path = cr_path(app, id);
    if !path.is_file() {
        return Err(Error::not_found(format!("システム {} に ChangeRequest {id} はありません", app.id)));
    }
    let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
    serde_json::from_str(&text).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))
}

fn write_json(path: &Path, v: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    let mut text = serde_json::to_string_pretty(v).map_err(|e| Error::invalid(e.to_string()))?;
    text.push('\n');
    fs::write(path, text).map_err(|e| Error::io_at(path, e))
}

/// 管理リポジトリが git の作業コピーのルートであることを確かめる（記録はコミットで共有するため）。
fn ensure_mgmt_repo(ctx: &Context, p: &Project) -> Result<dm_exec::Tool> {
    let tool = git_tool(ctx);
    if !dm_git::is_work_tree(&tool, &p.root) {
        return Err(Error::invalid(format!(
            "管理リポジトリ {} が git リポジトリではありません（変更の記録はコミットで共有します。git init してください）",
            p.root.display()
        )));
    }
    Ok(tool)
}

struct Record<'a> {
    env: Option<&'a str>,
    op: &'a str,
    result: &'a str,
    evidence: Value,
}

/// ChangeRequest を保存し、台帳に追記し、まとめてコミットする。
#[allow(clippy::too_many_arguments)]
fn save_and_commit(
    ctx: &Context,
    tool: &dm_exec::Tool,
    p: &Project,
    app: &App,
    cr: &ChangeRequest,
    rec: Record,
    extra: &[PathBuf],
    sign: bool,
) -> Result<Option<String>> {
    let path = cr_path(app, &cr.id);
    write_json(&path, cr)?;
    ledger::append(
        &ledger_path(app),
        LedgerEntry {
            seq: 0,
            prev: String::new(),
            at: dm_core::time::now_utc(),
            project: p.id().into(),
            app: app.id.clone(),
            env: rec.env.map(str::to_string),
            actor: ctx.actor.clone(),
            op: rec.op.into(),
            change: Some(cr.id.clone()),
            result: rec.result.into(),
            evidence: rec.evidence,
            hash: String::new(),
        },
    )?;
    let ledger = ledger_path(app);
    let mut paths: Vec<&Path> = vec![&path, &ledger];
    paths.extend(extra.iter().map(PathBuf::as_path));
    let env = rec.env.map(|e| format!(" [{e}]")).unwrap_or_default();
    let message = format!("dm: {} {} {}{env} → {}\n\n{}", rec.op, app.id, cr.id, cr.state.as_str(), cr.title);
    dm_git::commit_paths(tool, &p.root, &paths, &message, sign)
}

fn source_repo<'a>(app: &'a App, input: &Value) -> Result<&'a RepoDef> {
    match opt(input, "repo") {
        Some(id) => {
            app.repo(id).ok_or_else(|| Error::not_found(format!("システム {} にリポジトリ {id} はありません", app.id)))
        }
        None => {
            let cands: Vec<&RepoDef> = app.def.repos.iter().filter(|r| r.updater.is_some()).collect();
            match cands.as_slice() {
                [one] => Ok(one),
                [] => Err(Error::invalid(format!("システム {} に updater を指定したリポジトリがありません", app.id))),
                _ => Err(Error::invalid("updater のあるリポジトリが複数あります。repo を指定してください")),
            }
        }
    }
}

/// 提案の対象（リポジトリ・系列・元のブランチ・更新アダプタと設定）。
struct ProposeTarget<'a> {
    repo: &'a RepoDef,
    line: Option<&'a LineDef>,
    /// 元のブランチ（None は作業コピーの HEAD）
    branch: Option<String>,
    updater: String,
    settings: UpdateSettings,
}

/// 系列を指定したら、系列のブランチ・updater・update（JDK など）を使う。無ければリポジトリの設定。
fn propose_target<'a>(app: &'a App, input: &Value) -> Result<ProposeTarget<'a>> {
    let Some(lid) = opt(input, "line") else {
        let repo = source_repo(app, input)?;
        return Ok(ProposeTarget {
            repo,
            line: None,
            branch: repo.branch.clone(),
            updater: repo.updater.clone().unwrap_or_default(),
            settings: repo.update.clone(),
        });
    };
    let l = app.line(lid).ok_or_else(|| Error::not_found(format!("システム {} に系列 {lid} はありません", app.id)))?;
    if let Some(r) = opt(input, "repo")
        && r != l.repo
    {
        return Err(Error::invalid(format!("系列 {lid} のリポジトリは {} です（repo {r} と違います）", l.repo)));
    }
    let repo = app.repo(&l.repo).ok_or_else(|| Error::not_found(format!("リポジトリ {} がありません", l.repo)))?;
    let updater =
        l.updater.clone().or_else(|| repo.updater.clone()).ok_or_else(|| {
            Error::invalid(format!("系列 {lid} にもリポジトリ {} にも updater がありません", repo.id))
        })?;
    Ok(ProposeTarget {
        repo,
        line: Some(l),
        branch: app.line_branch(l).map(str::to_string),
        updater,
        settings: {
            // 系列の update を使い、JDK が無ければソースの JDK
            let mut s = l.update.clone().unwrap_or_else(|| repo.update.clone());
            s.jdk = s.jdk.or(repo.update.jdk);
            s
        },
    })
}

/// 提案の元にする rev。ツールが管理する clone はリモートのブランチ（fetch した最新）を、
/// 手元の作業コピーは手元のブランチを先に見る。
fn base_rev(
    tool: &dm_exec::Tool,
    checkout: &dm_core::workspace::Checkout,
    repo: &RepoDef,
    branch: Option<&str>,
) -> String {
    let Some(b) = branch else { return "HEAD".into() };
    let primary = repo.remotes.iter().find(|r| r.primary).or(repo.remotes.first());
    let remote = primary.map(|r| format!("refs/remotes/{}/{b}", r.name));
    let local = format!("refs/heads/{b}");
    let order: Vec<String> = if checkout.managed {
        remote.into_iter().chain([local]).collect()
    } else {
        [local].into_iter().chain(remote).collect()
    };
    order.into_iter().find(|r| dm_git::rev_parse(tool, &checkout.path, r).is_ok()).unwrap_or_else(|| b.to_string())
}

/// 直近のスキャン結果のうち、このリポジトリのセキュリティ上の検出事項（提案・取り込みの対象）。
/// `line` があれば、その系列のスキャンの検出事項だけ（系列の無い古いスキャン結果はリポジトリで絞る）。
fn security_findings(ctx: &Context, p: &Project, app: &App, repo: &str, line: Option<&str>) -> Result<Vec<FindingRef>> {
    Ok(dm_scan::load_app_scan(&ctx.ws, p.id(), &app.id)?
        .map(|s| s.findings)
        .unwrap_or_default()
        .into_iter()
        .filter(|f| f.repo == repo && is_security(f.kind))
        .filter(|f| line.is_none() || f.line.is_none() || f.line.as_deref() == line)
        .map(|f| FindingRef {
            id: f.id.clone(),
            title: f.title.clone(),
            vulnerability: f.vulnerability.as_ref().map(|v| v.cve().unwrap_or(&v.id).to_string()),
            component: match &f.component.version {
                Some(v) => format!("{} {v}", f.component.display_name()),
                None => f.component.display_name(),
            },
        })
        .collect())
}

fn workdir_head(tool: &dm_exec::Tool, cr: &ChangeRequest) -> Result<String> {
    let dir = Path::new(&cr.workdir);
    if !dm_git::is_work_tree(tool, dir) {
        return Err(Error::not_found(format!("{}: 提案の作業コピー {} がありません", cr.id, dir.display())));
    }
    let head = dm_git::rev_parse(tool, dir, "HEAD")?;
    if cr.head_commit.as_deref() != Some(head.as_str()) {
        return Err(Error::denied(format!(
            "{}: 提案の作業コピーの HEAD（{head}）が記録（{}）と違います。作業コピーが変更されています",
            cr.id,
            cr.head_commit.as_deref().unwrap_or("-")
        )));
    }
    Ok(head)
}

fn is_security(kind: FindingKind) -> bool {
    matches!(kind, FindingKind::Vulnerability | FindingKind::Malicious)
}

// ---------------------------------------------------------------- propose

/// 作成中の提案の目印（提案の作業場所の直下）
const PROPOSE_MARKER: &str = "propose.json";
/// これより古い目印は、止まった提案の残りとして見せない
const PROGRESS_STALE_SECS: u64 = 2 * 3600;

fn change_progress(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let dir = ctx.ws.project_state_dir(p.id()).join("work");
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&dir) else { return Ok(Value::Array(out)) };
    for e in entries.flatten() {
        let root = e.path();
        let Ok(text) = fs::read_to_string(root.join(PROPOSE_MARKER)) else { continue };
        let Ok(marker) = serde_json::from_str::<Value>(&text) else { continue };
        let (Some(id), Some(system)) = (marker["change"].as_str(), marker["system"].as_str()) else { continue };
        // 提案ができていれば、作成中ではない
        if p.app(system).is_ok_and(|a| a.dir.join("changes").join(format!("{id}.json")).is_file()) {
            continue;
        }
        let log = root.join("updater").join(dm_update::PROGRESS_LOG);
        let newest = [root.join(PROPOSE_MARKER), log.clone()]
            .iter()
            .filter_map(|f| fs::metadata(f).and_then(|m| m.modified()).ok())
            .max();
        if newest.and_then(|t| t.elapsed().ok()).is_none_or(|d| d.as_secs() > PROGRESS_STALE_SECS) {
            continue;
        }
        let mut v = marker.clone();
        match fs::read_to_string(&log) {
            Ok(text) => {
                let pr = dm_update::parse_progress(&text);
                v["stage"] = "validate".into();
                v["candidates"] = json!(pr.candidates);
                v["done"] = to_value(&pr.done);
                v["last_line"] = json!(pr.last_line);
            }
            Err(_) => v["stage"] = "prepare".into(),
        }
        out.push(v);
    }
    Ok(Value::Array(out))
}

fn change_propose(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let target = propose_target(app, input)?;
    let repo = target.repo;
    let updater = target.updater.clone();
    if updater != "maven" {
        return Err(Error::invalid(format!(
            "{} の updater {updater:?} には対応していません（maven のみ。ボットの PR は change.adopt で取り込めます）",
            target.line.map(|l| format!("系列 {}", l.id)).unwrap_or_else(|| format!("リポジトリ {}", repo.id))
        )));
    }
    // ビルドに使う JDK は、clone や更新ツールの実行の前に確かめる（数分待ってから失敗しないように）
    let what = target.line.map(|l| format!("系列 {}", l.id)).unwrap_or_else(|| format!("リポジトリ {}", repo.id));
    let jdk = target.settings.jdk.ok_or_else(|| {
        Error::invalid(format!(
            "{what} のビルドに使う JDK が決まっていません。構成の画面で、系列の「ビルドに使う JDK」（またはソースの JDK）にメジャー版（例: 21）を入れてください"
        ))
    })?;
    dm_update::jdk_home(&ctx.ws, jdk)?;
    let tool = ensure_mgmt_repo(ctx, &p)?;
    let checkout = ctx.ws.checkout(p.id(), &app.id, &repo.id)?;
    if !dm_git::is_work_tree(&tool, &checkout.path) {
        return Err(Error::not_found(format!(
            "{} は git の作業コピーではありません（`dm repo sync` を実行してください）",
            checkout.path.display()
        )));
    }
    // ツールが管理する clone は、提案の前にリモートから取得する（前回の収集・スキャンの時点の古いブランチから提案しない）
    if checkout.managed && !repo.remotes.is_empty() {
        crate::ops::remote_specs(&p, repo)
            .and_then(|specs| dm_git::sync_managed(&tool, &checkout.path, &specs, repo.branch.as_deref()))
            .map_err(|e| {
                Error::tool(format!(
                    "リポジトリ {} をリモートから取得できません（古いブランチから提案しないため止めます）: {}",
                    repo.id, e.message
                ))
            })?;
    }

    // 提案の対象（直近のスキャン結果のうち、このリポジトリのセキュリティ上の検出事項）
    let findings = security_findings(ctx, &p, app, &repo.id, target.line.map(|l| l.id.as_str()))?;

    let id = change::new_id(p.id(), &app.id);
    let branch = format!("dm/{id}");
    let root = work_root(ctx, &p, &id);
    let workdir = root.join(&repo.id);
    let base = base_rev(&tool, &checkout, repo, target.branch.as_deref());
    // 進み具合の目印（change.progress が読む。提案ができるか、失敗して作業場所を消すまで残る）
    fs::create_dir_all(&root).map_err(|e| Error::io_at(&root, e))?;
    let marker = json!({
        "change": id, "system": app.id, "repo": repo.id, "line": target.line.map(|l| l.id.clone()),
        "branch": target.branch, "started_at": dm_core::time::now_utc(), "actor": ctx.actor,
    });
    fs::write(root.join(PROPOSE_MARKER), marker.to_string()).map_err(|e| Error::io_at(&root, e))?;
    let run = || -> Result<(String, dm_update::Outcome)> {
        let base_commit = dm_git::prepare_workdir(&tool, &checkout.path, &workdir, &base, &branch)?;
        let outcome = dm_update::run_maven(&ctx.ws, &workdir, &branch, &target.settings, &root.join("updater"))?;
        Ok((base_commit, outcome))
    };
    let (base_commit, outcome) = match run() {
        Ok(x) => x,
        Err(e) => {
            let _ = fs::remove_dir_all(&root);
            return Err(e);
        }
    };
    if let Some(env_failure) = &outcome.environment_failure {
        let _ = fs::remove_dir_all(&root);
        return Err(Error::tool(format!("更新ツールの事前確認に失敗しました: {env_failure}")));
    }
    let head = dm_git::rev_parse(&tool, &workdir, "HEAD")?;
    let commits = dm_git::commits_between(&tool, &workdir, &base_commit, &head)?;
    let summary = json!({
        "tool": outcome.tool,
        "exit_code": outcome.exit_code,
        "detections": outcome.detections,
        "updates": outcome.updates,
    });
    if commits.is_empty() {
        let _ = fs::remove_dir_all(&root);
        return Ok(json!({
            "created": false,
            "message": "適用できる更新はありませんでした（候補が無いか、ビルド確認に通りませんでした）",
            "repo": target.repo.id,
            "line": target.line.map(|l| l.id.clone()),
            "base_branch": target.branch,
            "jdk": target.settings.jdk,
            "base_commit": base_commit,
            "updater": summary,
        }));
    }

    let fixes: BTreeSet<String> =
        outcome.updates.iter().filter(|u| u.commit.is_some()).flat_map(|u| u.fixes.clone()).collect();
    let applied = outcome.updates.iter().filter(|u| u.commit.is_some()).count();
    let title = opt(input, "title").map(str::to_string).unwrap_or_else(|| {
        format!(
            "{} の依存を更新（{applied} 件{}）",
            target.line.map(|l| format!("{} 系列 {}", repo.id, l.id)).unwrap_or_else(|| repo.id.clone()),
            if fixes.is_empty() { String::new() } else { format!("、脆弱性 {} 件を修正", fixes.len()) }
        )
    });
    let now = dm_core::time::now_utc();
    let cr = ChangeRequest {
        id: id.clone(),
        project: p.id().into(),
        app: app.id.clone(),
        repo: repo.id.clone(),
        line: target.line.map(|l| l.id.clone()),
        title,
        state: State::Proposed,
        proposer: ctx.actor.clone(),
        proposer_email: dm_git::config_get(&tool, &p.root, "user.email"),
        created_at: now.clone(),
        base_branch: target.branch.clone(),
        base_commit: base_commit.clone(),
        branch,
        head_commit: Some(head.clone()),
        workdir: workdir.to_string_lossy().to_string(),
        updater,
        findings,
        updates: outcome.updates.clone(),
        validation: None,
        adopted: None,
        review: None,
        publishes: Vec::new(),
        history: vec![HistoryEntry { at: now, actor: ctx.actor.clone(), from: None, to: State::Proposed, note: None }],
    };
    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record {
            env: None,
            op: "change.propose",
            result: "proposed",
            evidence: json!({ "base_commit": base_commit, "head_commit": head, "commits": commits.len(), "fixes": fixes, "tool": outcome.tool, "line": cr.line, "jdk": target.settings.jdk }),
        },
        &[],
        false,
    )?;
    Ok(json!({
        "created": true,
        "change": cr.id,
        "state": cr.state,
        "title": cr.title,
        "line": cr.line,
        "jdk": target.settings.jdk,
        "branch": cr.branch,
        "workdir": cr.workdir,
        "base_commit": cr.base_commit,
        "head_commit": cr.head_commit,
        "commits": to_value(&commits),
        "updates": to_value(&cr.updates),
        "fixes": fixes,
        "targets": cr.findings.len(),
        "management_commit": commit,
        "next": format!("change.validate で検証してください（change = {}）", cr.id),
    }))
}

// ---------------------------------------------------------------- adopt

/// PR の題名から依存の更新を読む（dependabot の `Bump <依存> from <版> to <版>`、Snyk の `Upgrade …` の形）。
fn parse_bump(title: &str) -> Option<(String, String, String)> {
    let lower = title.to_ascii_lowercase();
    let i = ["bump ", "upgrade "].iter().find_map(|w| lower.find(w).map(|i| i + w.len()))?;
    let rest = &title[i..];
    let (target, rest) = rest.split_once(" from ")?;
    let (from, rest) = rest.split_once(" to ")?;
    let to = rest.split_whitespace().next()?;
    let target = target.trim();
    (!target.is_empty() && !target.contains(' ') && !from.contains(' '))
        .then(|| (target.to_string(), from.trim().to_string(), to.to_string()))
}

/// 版の差の大きさ（数字の版だけ。読めなければ空）。
fn classify(from: &str, to: &str) -> String {
    let nums = |v: &str| -> Option<Vec<u64>> {
        v.trim_start_matches('v').split(['.', '-']).take(3).map(|x| x.parse().ok()).collect()
    };
    match (nums(from), nums(to)) {
        (Some(a), Some(b)) if a.first() != b.first() => "MAJOR".into(),
        (Some(a), Some(b)) if a.get(1) != b.get(1) => "MINOR".into(),
        (Some(_), Some(_)) => "PATCH".into(),
        _ => String::new(),
    }
}

fn change_adopt(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let pr_id = req(input, "pr")?.trim_start_matches('#').to_string();
    if pr_id.is_empty() || !pr_id.chars().all(|c| c.is_ascii_digit()) {
        return Err(Error::invalid(format!("PR の番号 {pr_id:?} が不正です")));
    }
    // リポジトリ（系列を指定したら系列のもの）
    let line_in = match opt(input, "line") {
        Some(id) => Some(
            app.line(id).ok_or_else(|| Error::not_found(format!("システム {} に系列 {id} はありません", app.id)))?,
        ),
        None => None,
    };
    let repo = match (line_in, opt(input, "repo")) {
        (Some(l), _) => {
            app.repo(&l.repo).ok_or_else(|| Error::not_found(format!("リポジトリ {} がありません", l.repo)))?
        }
        (None, Some(id)) => app
            .repo(id)
            .ok_or_else(|| Error::not_found(format!("システム {} にリポジトリ {id} はありません", app.id)))?,
        (None, None) => {
            let srcs: Vec<&RepoDef> =
                app.def.repos.iter().filter(|r| r.role == dm_core::model::RepoRole::Source).collect();
            if srcs.len() != 1 {
                return Err(Error::invalid("ソースのリポジトリが複数あります。line か repo を指定してください"));
            }
            srcs[0]
        }
    };
    let rm = repo
        .remotes
        .iter()
        .find(|r| r.primary)
        .or(repo.remotes.first())
        .ok_or_else(|| Error::invalid(format!("リポジトリ {} にリモートがありません", repo.id)))?;
    let f = p.forges.get(&rm.forge).ok_or_else(|| Error::not_found(format!("Forge 接続 {} がありません", rm.forge)))?;
    if !dm_forge::api::supports_observation(f.kind) {
        return Err(Error::invalid(format!("{} の PR の取り込みには未対応です（GitHub のみ）", f.kind.as_str())));
    }

    // PR（開いているもの）
    let mut warnings = Vec::new();
    let cred = if matches!(crate::auth::method(f).as_str(), "none" | "") {
        None
    } else {
        match crate::auth::forge_credential(ctx, &p, &rm.forge) {
            Ok(c) => Some(c),
            Err(e) => {
                warnings.push(format!("資格情報を使えないため認証なしで読みます（{}）", e.message));
                None
            }
        }
    };
    let prs =
        dm_forge::api::list_open_pull_requests(&crate::auth::forge_client(&p, &rm.forge)?, f, &rm.path, cred.as_ref())?;
    let pr = prs
        .into_iter()
        .find(|x| x.id == pr_id)
        .ok_or_else(|| Error::not_found(format!("{} に開いている PR #{pr_id} はありません", rm.path)))?;
    // 系列（指定が無ければ PR の宛先のブランチ）
    let line = match line_in {
        Some(l) => {
            let b = app.line_branch(l);
            if b.is_some_and(|b| b != pr.target_branch) {
                return Err(Error::invalid(format!(
                    "PR #{pr_id} の宛先 {} は系列 {} のブランチ {} と違います",
                    pr.target_branch,
                    l.id,
                    b.unwrap_or("")
                )));
            }
            Some(l)
        }
        None => app.lines.iter().find(|l| l.repo == repo.id && app.line_branch(l) == Some(pr.target_branch.as_str())),
    };

    // 同じ PR を取り込んだ進行中の ChangeRequest があれば、それを返す
    let dir = app.dir.join("changes");
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let id = e.path().file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if let Ok(cr) = load_cr(app, &id)
                && !cr.state.is_terminal()
                && cr.repo == repo.id
                && cr.adopted.as_ref().is_some_and(|a| a.id == pr_id)
            {
                let same = cr.head_commit == pr.head_commit;
                return Ok(json!({
                    "created": false,
                    "change": cr.id,
                    "state": cr.state,
                    "message": if same {
                        format!("PR #{pr_id} は {} として取り込み済みです", cr.id)
                    } else {
                        format!("PR #{pr_id} は {} として取り込み済みですが、PR の head が変わっています。{} を閉じて取り込み直してください", cr.id, cr.id)
                    },
                    "head_changed": !same,
                }));
            }
        }
    }

    let tool = ensure_mgmt_repo(ctx, &p)?;
    let checkout = ctx.ws.checkout(p.id(), &app.id, &repo.id)?;
    if !dm_git::is_work_tree(&tool, &checkout.path) {
        return Err(Error::not_found(format!(
            "{} は git の作業コピーではありません（`dm repo sync` か `dm inventory collect` を実行してください）",
            checkout.path.display()
        )));
    }
    // PR の head と宛先のブランチを手元の専用の ref に取得する（リモートには書き込まない）
    let spec = crate::ops::remote_specs(&p, repo)?
        .into_iter()
        .find(|s| s.name == rm.name)
        .ok_or_else(|| Error::invalid("リモートの URL が分かりません"))?;
    let (gtool, config) = git_for(ctx, &p, &rm.forge);
    let pr_ref = format!("refs/dm/pull/{pr_id}");
    let target_ref = format!("refs/dm/pull/{pr_id}-base");
    dm_git::fetch_into(&gtool, &checkout.path, &spec.url, &format!("refs/pull/{pr_id}/head"), &pr_ref, &config)?;
    dm_git::fetch_into(
        &gtool,
        &checkout.path,
        &spec.url,
        &format!("refs/heads/{}", pr.target_branch),
        &target_ref,
        &config,
    )?;
    let fetched = dm_git::rev_parse(&tool, &checkout.path, &pr_ref)?;
    if pr.head_commit.as_deref().is_some_and(|h| h != fetched) {
        warnings.push(format!(
            "取得した head {fetched} が PR の head と違います（取り込みの間に PR が更新された可能性があります）"
        ));
    }
    let base_commit = dm_git::merge_base(&tool, &checkout.path, &target_ref, &pr_ref)?;

    let id = change::new_id(p.id(), &app.id);
    let branch = format!("dm/{id}");
    let root = work_root(ctx, &p, &id);
    let workdir = root.join(&repo.id);
    let head = match dm_git::prepare_workdir(&tool, &checkout.path, &workdir, &pr_ref, &branch) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_dir_all(&root);
            return Err(e);
        }
    };
    let commits = dm_git::commits_between(&tool, &workdir, &base_commit, &head)?;
    let updates: Vec<change::UpdateEntry> = parse_bump(&pr.title)
        .map(|(target, current, candidate)| change::UpdateEntry {
            classification: classify(&current, &candidate),
            target,
            current,
            candidate,
            fixes: Vec::new(),
            validation: "PR".into(),
            diagnostic: None,
            commit: Some(head.clone()),
        })
        .into_iter()
        .collect();
    let now = dm_core::time::now_utc();
    let cr = ChangeRequest {
        id: id.clone(),
        project: p.id().into(),
        app: app.id.clone(),
        repo: repo.id.clone(),
        line: line.map(|l| l.id.clone()),
        title: format!("PR #{pr_id}: {}", pr.title),
        state: State::Proposed,
        proposer: ctx.actor.clone(),
        proposer_email: dm_git::config_get(&tool, &p.root, "user.email"),
        created_at: now.clone(),
        base_branch: Some(pr.target_branch.clone()),
        base_commit: base_commit.clone(),
        branch,
        head_commit: Some(head.clone()),
        workdir: workdir.to_string_lossy().to_string(),
        updater: "pull-request".into(),
        findings: security_findings(ctx, &p, app, &repo.id, line.map(|l| l.id.as_str()))?,
        updates,
        validation: None,
        adopted: Some(PullRequestRef {
            forge: format!("{}:{}", rm.forge, rm.path),
            id: pr_id.clone(),
            url: pr.url.clone(),
            source_branch: pr.source_branch.clone(),
            target_branch: pr.target_branch.clone(),
            merge_commit: None,
        }),
        review: None,
        publishes: Vec::new(),
        history: vec![HistoryEntry {
            at: now,
            actor: ctx.actor.clone(),
            from: None,
            to: State::Proposed,
            note: Some(format!("PR #{pr_id}（{}）を取り込み", pr.author.as_deref().unwrap_or("-"))),
        }],
    };
    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record {
            env: None,
            op: "change.adopt",
            result: "proposed",
            evidence: json!({ "pr": pr_id, "url": pr.url, "author": pr.author, "bot": pr.bot, "base_commit": base_commit, "head_commit": head, "commits": commits.len(), "line": cr.line }),
        },
        &[],
        false,
    )?;
    Ok(json!({
        "created": true,
        "change": cr.id,
        "state": cr.state,
        "title": cr.title,
        "line": cr.line,
        "pr": { "id": pr_id, "url": pr.url, "author": pr.author, "bot": pr.bot, "source_branch": pr.source_branch, "target_branch": pr.target_branch },
        "base_commit": base_commit,
        "head_commit": head,
        "commits": to_value(&commits),
        "updates": to_value(&cr.updates),
        "warnings": warnings,
        "management_commit": commit,
        "next": format!("change.validate で検証してください（change = {}）", cr.id),
    }))
}

// ---------------------------------------------------------------- validate

fn change_validate(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let mut cr = load_cr(app, req(input, "change")?)?;
    if !matches!(cr.state, State::Proposed | State::Validated | State::Approved) {
        return Err(Error::denied(format!("{}: 状態 {} の提案は検証できません", cr.id, cr.state.as_str())));
    }
    let tool = ensure_mgmt_repo(ctx, &p)?;
    workdir_head(&tool, &cr)?;
    let repo = app.repo(&cr.repo).ok_or_else(|| Error::not_found(format!("リポジトリ {} がありません", cr.repo)))?;
    let scan = dm_scan::scan_dir(&ctx.ws, &p, app, repo, Path::new(&cr.workdir), cr.line.as_deref())?;

    let after: BTreeSet<&str> = scan.findings.iter().filter(|f| is_security(f.kind)).map(|f| f.id.as_str()).collect();
    let before: BTreeSet<String> = dm_scan::load_app_scan(&ctx.ws, p.id(), &app.id)?
        .map(|s| {
            s.findings
                .into_iter()
                .filter(|f| f.repo == cr.repo && (cr.line.is_none() || f.line.is_none() || f.line == cr.line))
                .map(|f| f.id)
                .collect()
        })
        .unwrap_or_else(|| cr.findings.iter().map(|f| f.id.clone()).collect());
    let resolved: Vec<String> =
        cr.findings.iter().filter(|f| !after.contains(f.id.as_str())).map(|f| f.id.clone()).collect();
    let remaining: Vec<String> =
        cr.findings.iter().filter(|f| after.contains(f.id.as_str())).map(|f| f.id.clone()).collect();
    let introduced: Vec<&dm_core::finding::Finding> =
        scan.findings.iter().filter(|f| is_security(f.kind) && !before.contains(&f.id)).collect();

    let mut notes = Vec::new();
    let mut failed = false;
    let scan_errors: Vec<String> = scan
        .repo
        .error
        .iter()
        .cloned()
        .chain(scan.repo.inputs.iter().filter_map(|i| i.error.as_ref().map(|e| format!("{}: {e}", i.source))))
        .collect();
    if !scan_errors.is_empty() {
        failed = true;
        notes.push(format!("再スキャンに失敗しました: {}", scan_errors.join(" / ")));
    }
    let serious: Vec<&&dm_core::finding::Finding> =
        introduced.iter().filter(|f| f.kind == FindingKind::Malicious || f.severity >= Severity::High).collect();
    if !serious.is_empty() {
        failed = true;
        notes.push(format!("更新で high 以上の脆弱性が新たに {} 件入ります", serious.len()));
    }
    for u in cr.updates.iter().filter(|u| u.commit.is_none()) {
        notes.push(format!("{} {} → {} は適用していません（{}）", u.target, u.current, u.candidate, u.validation));
    }
    if !cr.findings.is_empty() && resolved.is_empty() {
        notes.push("対象の脆弱性は解消していません（バージョン更新のみ）".into());
    }

    // コンテナイメージ（docs/adr/0011）: ビルドして digest を決め、trivy でスキャンする
    let mut images = Vec::new();
    for im in crate::image::images_for(app, &cr) {
        match crate::image::build_and_scan(ctx, app, &cr, im, &work_root(ctx, &p, &cr.id).join("images")) {
            Ok(b) => {
                if !b.blocking.is_empty() {
                    failed = true;
                    notes.push(format!(
                        "イメージ {} に修正版のある脆弱性が {} 件あります（fail_on 以上）: {}",
                        im.id,
                        b.blocking.len(),
                        b.blocking.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
                images.push(b);
            }
            Err(e) => {
                failed = true;
                notes.push(format!("イメージ {} のビルド・スキャンに失敗しました: {}", im.id, e.message));
            }
        }
    }

    cr.validation = Some(Validation {
        at: scan.scanned_at.clone(),
        outcome: if failed { "failed" } else { "passed" }.into(),
        resolved: resolved.clone(),
        remaining: remaining.clone(),
        introduced: introduced.iter().map(|f| f.title.clone()).collect(),
        notes: notes.clone(),
        images: images.clone(),
    });
    if cr.state == State::Approved {
        cr.transition(State::Validated, &ctx.actor, Some("再検証したため、承認をやり直します".into()))?;
    }
    cr.transition(if failed { State::Rejected } else { State::Validated }, &ctx.actor, None)?;

    // SBOM（publish で管理リポジトリへ記録する）
    let sbom =
        dm_scan::cyclonedx(&app.id, cr.head_commit.as_deref().unwrap_or(""), scan.tool.as_deref(), &scan.inventory);
    write_json(&work_root(ctx, &p, &cr.id).join("sbom.cdx.json"), &sbom)?;

    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record {
            env: None,
            op: "change.validate",
            result: cr.state.as_str(),
            evidence: json!({ "resolved": resolved.len(), "remaining": remaining.len(), "introduced": introduced.len(), "tool": scan.tool, "tool_verified": scan.tool_verified, "images": images.iter().map(|b| json!({ "image": b.image, "digest": b.digest, "vulnerabilities": b.vulnerabilities, "blocking": b.blocking.len() })).collect::<Vec<_>>() }),
        },
        &[],
        false,
    )?;
    Ok(json!({
        "change": cr.id,
        "state": cr.state,
        "validation": to_value(&cr.validation),
        "components": scan.inventory.len(),
        "images": images,
        "management_commit": commit,
    }))
}

// ---------------------------------------------------------------- list / show

fn change_list(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let apps: Vec<&App> = match opt(input, "system") {
        Some(id) => vec![p.app(id)?],
        None => p.apps.iter().collect(),
    };
    let state = opt(input, "state");
    let line = opt(input, "line");
    if line.is_some() && opt(input, "system").is_none() {
        return Err(Error::invalid("line を指定するときは app も指定してください"));
    }
    let mut out = Vec::new();
    for app in apps {
        let dir = app.dir.join("changes");
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> =
            entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        files.sort();
        for f in files.iter().rev() {
            let id = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            match load_cr(app, &id) {
                Ok(cr)
                    if state.is_none_or(|s| s == cr.state.as_str())
                        && line.is_none_or(|l| cr.line.as_deref() == Some(l)) =>
                {
                    out.push(json!({
                        "system": app.id,
                        "change": cr.id,
                        "state": cr.state,
                        "title": cr.title,
                        "repo": cr.repo,
                        "line": cr.line,
                        "adopted": cr.adopted.as_ref().map(|r| json!({ "id": r.id, "url": r.url })),
                        "proposer": cr.proposer,
                        "created_at": cr.created_at,
                        "published": cr.published_envs(),
                    }))
                }
                Ok(_) => {}
                Err(e) => out.push(json!({ "system": app.id, "change": id, "error": e.message })),
            }
        }
    }
    Ok(Value::Array(out))
}

fn change_show(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let cr = load_cr(app, req(input, "change")?)?;
    let tool = git_tool(ctx);
    let git_ok = dm_git::is_work_tree(&tool, &p.root);
    let gates: Vec<Value> = app
        .envs
        .iter()
        .map(|env| {
            let g = gates(ctx, &tool, &p, app, &cr, env, git_ok);
            json!({ "env": env, "ready": g.blockers.is_empty(), "blockers": g.blockers, "approvals": g.approvals, "required_approvals": g.required })
        })
        .collect();
    let mut v = to_value(&cr);
    v["gates"] = Value::Array(gates);
    v["approvals"] = to_value(&read_approvals(&tool, &p, app, &cr, git_ok));
    v["self_approval_allowed"] = p.def.self_approval.into();
    Ok(v)
}

/// パッチの上限（GUI・MCP の応答を大きくしすぎない）
const MAX_PATCH: usize = 512 * 1024;

fn change_diff(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let cr = load_cr(app, req(input, "change")?)?;
    let head =
        cr.head_commit.clone().ok_or_else(|| Error::invalid(format!("{}: 提案のコミットがありません", cr.id)))?;
    let tool = git_tool(ctx);
    // 提案の作業コピー、なければ ソースのリポジトリの作業コピー（`repo sync` 済みでレビュー用 PR のブランチを取得したもの）
    let mut dirs = vec![PathBuf::from(&cr.workdir)];
    if let Ok(c) = ctx.ws.checkout(p.id(), &app.id, &cr.repo) {
        dirs.push(c.path);
    }
    let dir = dirs
        .into_iter()
        .find(|d| dm_git::is_work_tree(&tool, d) && dm_git::has_commit(&tool, d, &head) && dm_git::has_commit(&tool, d, &cr.base_commit))
        .ok_or_else(|| {
            Error::not_found(format!(
                "{}: 提案のコミット {head} が手元にありません（提案の作業コピーがないか、ソースのリポジトリに未取得です）",
                cr.id
            ))
        })?;
    let d = dm_git::diff(&tool, &dir, &cr.base_commit, &head, opt(input, "file"), MAX_PATCH)?;
    let mut v = to_value(&d);
    v["change"] = cr.id.into();
    v["commits"] = to_value(&dm_git::commits_between(&tool, &dir, &cr.base_commit, &head)?);
    Ok(v)
}

// ---------------------------------------------------------------- approve

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
struct ApprovalFile {
    change: String,
    head_commit: String,
    approver: String,
    actor: String,
    at: String,
    comment: Option<String>,
    /// 提案者自身の承認（プロジェクトの self_approval で認めたもの）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    self_approval: bool,
}

#[derive(Serialize, Debug, Clone)]
struct ApprovalStatus {
    file: String,
    approver: String,
    at: String,
    commit: Option<String>,
    signed: bool,
    signer: Option<String>,
    /// 承認として数えられない理由（数えられるなら None）
    problem: Option<String>,
}

fn file_key(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@') { c } else { '_' }).collect()
}

fn same_identity(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// 承認者（git の user.email と操作主体の ID）が提案者と同じか。
fn is_proposer(cr: &ChangeRequest, approver_email: &str, actor_id: &str) -> bool {
    same_identity(approver_email, &cr.proposer.id)
        || cr.proposer_email.as_deref().is_some_and(|e| same_identity(approver_email, e))
        || (cr.proposer.kind == ActorKind::Human && same_identity(actor_id, &cr.proposer.id))
}

/// 承認の記録を読み、それぞれ数えられるかを判定する（署名の有無は数える側で見る）。
fn read_approvals(
    tool: &dm_exec::Tool,
    p: &Project,
    app: &App,
    cr: &ChangeRequest,
    git_ok: bool,
) -> Vec<ApprovalStatus> {
    let dir = approvals_dir(app, &cr.id);
    let Ok(entries) = fs::read_dir(&dir) else { return Vec::new() };
    let allowed_signers = p.root.join("allowed_signers");
    let mut files: Vec<PathBuf> =
        entries.flatten().map(|e| e.path()).filter(|f| f.extension().is_some_and(|x| x == "toml")).collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let parsed = fs::read_to_string(&f)
            .map_err(|e| e.to_string())
            .and_then(|t| toml::from_str::<ApprovalFile>(&t).map_err(|e| e.to_string()));
        let a = match parsed {
            Ok(a) => a,
            Err(e) => {
                out.push(ApprovalStatus {
                    file: name,
                    approver: String::new(),
                    at: String::new(),
                    commit: None,
                    signed: false,
                    signer: None,
                    problem: Some(format!("読めません: {e}")),
                });
                continue;
            }
        };
        let mut st = ApprovalStatus {
            file: name,
            approver: a.approver.clone(),
            at: a.at.clone(),
            commit: None,
            signed: false,
            signer: None,
            problem: None,
        };
        let mut problem = None;
        if a.change != cr.id {
            problem = Some("別の ChangeRequest の承認です".to_string());
        } else if cr.head_commit.as_deref() != Some(a.head_commit.as_str()) {
            problem = Some("承認後に内容が変わりました（承認したコミットが現在と違います）".into());
        } else if is_proposer(cr, &a.approver, &a.actor) && !p.def.self_approval {
            problem = Some("提案者自身の承認は数えません（プロジェクトで 1 人での承認を認めていません）".into());
        } else if !git_ok {
            problem = Some("管理リポジトリが git リポジトリではありません".into());
        } else if dm_git::is_dirty(tool, &p.root, &f).unwrap_or(true) {
            problem = Some("承認記録がコミットされていないか、コミット後に書き換えられています".into());
        } else {
            match dm_git::commit_adding(tool, &p.root, &f) {
                Ok(Some(c)) => {
                    let sig = dm_git::signature(
                        tool,
                        &p.root,
                        &c,
                        allowed_signers.is_file().then_some(allowed_signers.as_path()),
                    );
                    st.commit = Some(c);
                    if let Ok(sig) = sig {
                        if sig.is_good() && same_identity(&sig.signer, &a.approver) {
                            st.signed = true;
                        }
                        st.signer = Some(sig.signer).filter(|s| !s.is_empty());
                    }
                }
                Ok(None) => problem = Some("承認記録を追加したコミットが見つかりません".into()),
                Err(e) => problem = Some(e.message),
            }
        }
        st.problem = problem;
        out.push(st);
    }
    out
}

fn change_approve(ctx: &Context, input: &Value) -> Result<Value> {
    if ctx.actor.kind != ActorKind::Human {
        return Err(Error::denied("承認は人だけが行えます"));
    }
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let mut cr = load_cr(app, req(input, "change")?)?;
    // 反映途中（published）でも承認できる（承認の必要な環境の手前まで反映してから承認する運用）
    if !matches!(cr.state, State::Validated | State::Approved | State::Published) {
        return Err(Error::denied(format!(
            "{}: 状態 {} の提案は承認できません（検証済みの提案だけ）",
            cr.id,
            cr.state.as_str()
        )));
    }
    if !dm_core::roles::has_any(&p.roles, &ctx.actor, &["approver".into()]) {
        return Err(Error::denied(format!(
            "{} には approver ロールがありません",
            dm_core::roles::principal(&ctx.actor)
        )));
    }
    let tool = ensure_mgmt_repo(ctx, &p)?;
    workdir_head(&tool, &cr)?;
    let approver = dm_git::config_get(&tool, &p.root, "user.email")
        .ok_or_else(|| Error::invalid("git の user.email が設定されていません（承認者の識別に使います）"))?;
    let self_approval = is_proposer(&cr, &approver, &ctx.actor.id);
    if self_approval && !p.def.self_approval {
        return Err(Error::denied(
            "提案者自身は承認できません（1 人で保守するプロジェクトなら、プロジェクトの設定で「提案者自身の承認を認める」を有効にします）",
        ));
    }
    let head = cr.head_commit.clone().unwrap_or_default();
    let path = approvals_dir(app, &cr.id).join(format!("{}.toml", file_key(&approver)));
    if path.is_file()
        && let Ok(old) = fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| toml::from_str::<ApprovalFile>(&t).map_err(|e| e.to_string()))
        && old.head_commit == head
    {
        return Err(Error::invalid(format!("{approver} は {} を既に承認しています", cr.id)));
    }
    let record = ApprovalFile {
        change: cr.id.clone(),
        head_commit: head.clone(),
        approver: approver.clone(),
        actor: ctx.actor.id.clone(),
        at: dm_core::time::now_utc(),
        comment: opt(input, "comment").map(str::to_string),
        self_approval,
    };
    let text = toml::to_string(&record).map_err(|e| Error::invalid(e.to_string()))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    fs::write(
        &path,
        format!("# 承認記録（deploy-manager）。署名付きコミットで追加したものだけを承認として数える\n{text}"),
    )
    .map_err(|e| Error::io_at(&path, e))?;
    let sign = !input.get("unsigned").and_then(Value::as_bool).unwrap_or(false);
    let note = match (self_approval, record.comment.as_deref()) {
        (false, c) => c.map(str::to_string),
        (true, None) => Some("提案者自身の承認".to_string()),
        (true, Some(c)) => Some(format!("提案者自身の承認: {c}")),
    };
    if cr.state == State::Published {
        cr.history.push(HistoryEntry {
            at: record.at.clone(),
            actor: ctx.actor.clone(),
            from: Some(State::Published),
            to: State::Published,
            note: Some(format!("{approver} が承認{}", note.as_deref().map(|c| format!(": {c}")).unwrap_or_default())),
        });
    } else {
        cr.transition(State::Approved, &ctx.actor, note)?;
    }
    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record {
            env: None,
            op: "change.approve",
            result: "approved",
            evidence: json!({ "approver": approver, "head_commit": head, "signed": sign, "self_approval": self_approval }),
        },
        std::slice::from_ref(&path),
        sign,
    );
    let commit = match commit {
        Ok(c) => c,
        Err(e) => {
            // 署名に失敗した場合など。書いた承認記録は消す（台帳と ChangeRequest は git で戻す）
            let _ = fs::remove_file(&path);
            let _ = dm_git::git(
                &tool,
                Some(&p.root),
                &[
                    "checkout",
                    "-q",
                    "HEAD",
                    "--",
                    &format!("systems/{}/changes/{}.json", app.id, cr.id),
                    &format!("systems/{}/ledger.jsonl", app.id),
                ],
            );
            return Err(Error::tool(format!(
                "承認のコミットに失敗しました（署名の設定: git config user.signingkey / gpg.format を確認してください）: {}",
                e.message
            )));
        }
    };
    Ok(json!({
        "change": cr.id,
        "state": cr.state,
        "approver": approver,
        "signed": sign,
        "self_approval": self_approval,
        "management_commit": commit,
        "file": path.display().to_string(),
        "warning": (!sign).then_some("署名していないため、allow_unsigned_approvals の環境でだけ承認として数えます"),
    }))
}

fn change_close(ctx: &Context, input: &Value) -> Result<Value> {
    if ctx.actor.kind != ActorKind::Human {
        return Err(Error::denied("取り下げは人だけが行えます"));
    }
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let mut cr = load_cr(app, req(input, "change")?)?;
    let tool = ensure_mgmt_repo(ctx, &p)?;
    let reason = opt(input, "reason").map(str::to_string);
    cr.transition(State::Closed, &ctx.actor, reason.clone())?;
    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record { env: None, op: "change.close", result: "closed", evidence: json!({ "reason": reason }) },
        &[],
        false,
    )?;
    Ok(json!({ "change": cr.id, "state": cr.state, "management_commit": commit }))
}

// ---------------------------------------------------------------- publish

struct Gates {
    blockers: Vec<String>,
    approvals: usize,
    required: u32,
}

/// 環境へ publish できるかを判定する（docs/design.md 9.3）。
fn gates(
    ctx: &Context,
    tool: &dm_exec::Tool,
    p: &Project,
    app: &App,
    cr: &ChangeRequest,
    env: &str,
    git_ok: bool,
) -> Gates {
    let mut blockers = Vec::new();
    let Ok(env_def) = p.env(env) else {
        return Gates { blockers: vec![format!("環境 {env} はありません")], approvals: 0, required: 0 };
    };
    let required = env_def.def.approvals;
    if !app.envs.iter().any(|e| e == env) {
        blockers.push(format!("システム {} は環境 {env} を使いません", app.id));
    }
    if !matches!(cr.state, State::Validated | State::Approved | State::Published) {
        blockers.push(format!("状態が {} です（検証済みの提案だけ反映できます）", cr.state.as_str()));
    }
    if cr.published_envs().contains(&env) {
        blockers.push(format!("{env} には反映済みです"));
    }
    // 昇格順: 前の環境に反映済みであること
    if let Some(pos) = app.envs.iter().position(|e| e == env) {
        let missing: Vec<&String> =
            app.envs[..pos].iter().filter(|e| !cr.published_envs().contains(&e.as_str())).collect();
        if !missing.is_empty() {
            blockers.push(format!(
                "先に {} へ反映してください（昇格順）",
                missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    // 承認（ツール独自の署名付き承認記録と、レビュー用 PR の承認）
    let sources = approval_sources(&env_def.def);
    let mut approvals: BTreeSet<String> = BTreeSet::new();
    if sources.iter().any(|s| s == "signed-commit") {
        approvals.extend(
            read_approvals(tool, p, app, cr, git_ok)
                .into_iter()
                .filter(|a| a.problem.is_none() && (a.signed || env_def.def.allow_unsigned_approvals))
                .map(|a| a.approver.to_ascii_lowercase()),
        );
    }
    if required > 0 && sources.iter().any(|s| s == "forge-pr") && cr.review.is_some() {
        match review_approvals(ctx, p, cr) {
            Ok(names) => approvals.extend(names.into_iter().map(|n| format!("forge:{}", n.to_ascii_lowercase()))),
            Err(e) => blockers.push(format!("レビュー用 PR の承認を取得できません: {}", e.message)),
        }
    }
    if (approvals.len() as u32) < required {
        blockers.push(format!(
            "承認が足りません（{} / {required}、数えるもの: {}{}）",
            approvals.len(),
            sources.join(" / "),
            if env_def.def.allow_unsigned_approvals { "" } else { "。承認記録は署名付きのみ" }
        ));
    }
    if !dm_core::roles::has_any(&p.roles, &ctx.actor, &env_def.def.publish_roles) {
        blockers.push(format!(
            "{} には {env} への反映に必要なロール（{}）がありません",
            dm_core::roles::principal(&ctx.actor),
            env_def.def.publish_roles.join(" / ")
        ));
    }
    if ctx.channel == Channel::Mcp && env_def.def.production {
        blockers.push(format!("{env} は本番環境です。AI（MCP）からは反映できません"));
    }
    let deploy = app.deploys.get(env);
    if let Some(it) = deploy.and_then(|d| d.image.as_ref()) {
        blockers.extend(crate::image::blockers(p, app, cr, env, it));
    }
    match deploy.and_then(|d| d.target.as_ref()) {
        None if deploy.is_some_and(|d| d.image.is_some()) => {}
        None => blockers.push(format!("systems/{}/deploy/{env}.toml に [git] も [image] もありません", app.id)),
        Some(t) if t.mode == PublishMode::PullRequest => {
            match target_of(p, app, &t.repo, t.remote.as_deref()) {
                Ok(tg) if !p.forges.get(&tg.forge).is_some_and(|f| dm_forge::api::supports_pull_requests(f.kind)) => {
                    blockers.push(format!("リモート {} の git ホスティングでは PR を作れません", tg.remote))
                }
                Err(e) => blockers.push(e.message),
                _ => {}
            }
            if t.branch.is_none() {
                blockers.push(format!(
                    "systems/{}/deploy/{env}.toml の [git] に branch（PR の向き先）がありません",
                    app.id
                ));
            }
        }
        Some(_) => {}
    }
    if !git_ok {
        blockers.push("管理リポジトリが git リポジトリではありません".into());
    }
    // ほかの条件を満たすときだけ、反映先のブランチへ fast-forward できるかを確かめる（リモートへの問い合わせを伴うため）
    if blockers.is_empty()
        && let Some(t) = app.deploys.get(env).and_then(|d| d.target.as_ref())
        && matches!(t.mode, PublishMode::Branch | PublishMode::Mirror)
        && let Some(branch) = t.branch.as_deref()
        && let Some(msg) = fast_forward_blocker(ctx, p, app, cr, t, branch)
    {
        blockers.push(msg);
    }
    Gates { blockers, approvals: approvals.len(), required }
}

/// 反映先のブランチが提案のコミットの祖先でなければ、理由を返す（force push はしないので push できない）。
fn fast_forward_blocker(
    ctx: &Context,
    p: &Project,
    app: &App,
    cr: &ChangeRequest,
    target: &dm_core::model::PublishTarget,
    branch: &str,
) -> Option<String> {
    let head = cr.head_commit.as_deref()?;
    let git_ref = format!("refs/heads/{branch}");
    let check = || -> Result<Option<String>> {
        let tg = target_of(p, app, &target.repo, target.remote.as_deref())?;
        let (tool, config) = git_for(ctx, p, &tg.forge);
        let Some(remote) = dm_git::ls_remote_with(&tool, &tg.url, &git_ref, &config)? else {
            return Ok(None); // まだブランチが無い（新しく作る）
        };
        if remote == head {
            return Ok(None);
        }
        let workdir = Path::new(&cr.workdir);
        if !dm_git::is_work_tree(&tool, workdir) {
            return Err(Error::not_found(format!("提案の作業コピー {} がありません", workdir.display())));
        }
        if !dm_git::has_commit(&tool, workdir, &remote) {
            dm_git::fetch_ref_with(&tool, workdir, &tg.url, &git_ref, &config)?;
        }
        if dm_git::is_ancestor(&tool, workdir, &remote, head)? {
            return Ok(None);
        }
        Ok(Some(format!(
            "反映先の {branch}（{}）が提案のコミットの祖先ではありません。fast-forward にならないため push できません（force push はしません。反映先を提案の元にそろえるか、提案を作り直してください）",
            &remote[..remote.len().min(12)]
        )))
    };
    match check() {
        Ok(m) => m,
        Err(e) => Some(format!("反映先の {branch} を確認できません: {}", e.message)),
    }
}

fn render_tag(pattern: &str, app: &str, env: &str, cr: &str, seq: u32) -> String {
    let date: String = dm_core::time::now_utc().chars().filter(|c| c.is_ascii_digit()).take(8).collect();
    pattern
        .replace("{date}", &date)
        .replace("{app}", app)
        .replace("{env}", env)
        .replace("{change}", cr)
        .replace("{seq}", &seq.to_string())
}

fn valid_ref_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(['-', '/', '.'])
        && !s.ends_with(['/', '.'])
        && !s.contains("..")
        && !s.contains("//")
        && !s.contains("@{")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// push 先（リモート名、URL、git ホスティング接続、ホスティング上のパス）。
struct Target {
    remote: String,
    url: String,
    forge: String,
    path: String,
}

fn target_of(p: &Project, app: &App, repo_id: &str, remote: Option<&str>) -> Result<Target> {
    let repo = app.repo(repo_id).ok_or_else(|| {
        Error::invalid(format!("デプロイ管理の反映先のリポジトリ {repo_id} がシステム {} にありません", app.id))
    })?;
    let specs = crate::ops::remote_specs(p, repo)?;
    let spec = match remote {
        Some(name) => specs.into_iter().find(|s| s.name == name),
        None => specs.into_iter().find(|s| s.primary),
    }
    .ok_or_else(|| Error::invalid(format!("リポジトリ {repo_id} に push 先のリモートがありません")))?;
    let def =
        repo.remotes.iter().find(|r| r.name == spec.name).ok_or_else(|| Error::invalid("リモートがありません"))?;
    Ok(Target { remote: spec.name, url: spec.url, forge: def.forge.clone(), path: def.path.clone() })
}

/// push / ls-remote に使う git（dm を資格情報ヘルパーにする設定と、その環境変数）。
fn git_for(ctx: &Context, p: &Project, forge: &str) -> (dm_exec::Tool, Vec<String>) {
    let mut tool = git_tool(ctx);
    let config = crate::auth::git_helper_config(ctx, p, forge);
    if !config.is_empty() {
        tool.extra_env.extend(crate::auth::git_helper_env(p, forge));
    }
    (tool, config)
}

fn approval_sources(env: &dm_core::model::EnvFile) -> Vec<String> {
    if env.approval_sources.is_empty() { vec!["signed-commit".into()] } else { env.approval_sources.clone() }
}

/// レビュー用 PR の承認者（PR の作成者と提案者を除き、現在の提案のコミットに対する承認だけ）。
fn review_approvals(ctx: &Context, p: &Project, cr: &ChangeRequest) -> Result<Vec<String>> {
    let Some(r) = &cr.review else { return Ok(Vec::new()) };
    let pr = fetch_pr(ctx, p, r)?;
    let head = cr.head_commit.as_deref();
    if pr.head_commit.as_deref() != head {
        return Ok(Vec::new()); // PR の内容が提案と違う
    }
    Ok(pr
        .approvals
        .into_iter()
        .filter(|a| a.commit.as_deref().is_none_or(|c| Some(c) == head))
        .filter(|a| pr.author.as_deref().is_none_or(|au| !same_identity(au, &a.reviewer)))
        .filter(|a| {
            !same_identity(&a.reviewer, &cr.proposer.id)
                && !cr.proposer_email.as_deref().is_some_and(|e| same_identity(e, &a.reviewer))
        })
        .map(|a| a.reviewer)
        .collect())
}

/// PullRequestRef.forge は「<forge-id>:<ホスティング上のパス>」の形で保存する。
fn split_pr_forge(r: &PullRequestRef) -> Result<(&str, &str)> {
    r.forge.split_once(':').ok_or_else(|| Error::invalid(format!("PR の記録 {} が読めません", r.forge)))
}

fn fetch_pr(ctx: &Context, p: &Project, r: &PullRequestRef) -> Result<dm_forge::api::PullRequest> {
    let (forge_id, path) = split_pr_forge(r)?;
    let f = p.forges.get(forge_id).ok_or_else(|| Error::not_found(format!("Forge 接続 {forge_id} がありません")))?;
    let cred = crate::auth::forge_credential(ctx, p, forge_id)?;
    dm_forge::api::get_pull_request(&crate::auth::forge_client(p, forge_id)?, f, path, &cred, &r.id)
}

fn create_pr(
    ctx: &Context,
    p: &Project,
    t: &Target,
    source: &str,
    target: &str,
    title: &str,
    body: &str,
) -> Result<PullRequestRef> {
    let f = p.forges.get(&t.forge).ok_or_else(|| Error::not_found(format!("Forge 接続 {} がありません", t.forge)))?;
    let cred = crate::auth::forge_credential(ctx, p, &t.forge)?;
    let pr = dm_forge::api::create_pull_request(
        &crate::auth::forge_client(p, &t.forge)?,
        f,
        &t.path,
        &cred,
        &dm_forge::api::NewPullRequest { source_branch: source, target_branch: target, title, body },
    )?;
    Ok(PullRequestRef {
        forge: format!("{}:{}", t.forge, t.path),
        id: pr.id,
        url: pr.url,
        source_branch: source.into(),
        target_branch: target.into(),
        merge_commit: None,
    })
}

fn pr_body(cr: &ChangeRequest, env: Option<&str>) -> String {
    let mut b =
        format!("deploy-manager の提案 {}{}\n\n", cr.id, env.map(|e| format!("（{e} への反映）")).unwrap_or_default());
    b.push_str("| 依存 | 現在 | 更新後 | 区分 | ビルド |\n|---|---|---|---|---|\n");
    for u in &cr.updates {
        b.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            u.target, u.current, u.candidate, u.classification, u.validation
        ));
    }
    let fixes: BTreeSet<&String> = cr.updates.iter().filter(|u| u.commit.is_some()).flat_map(|u| &u.fixes).collect();
    if !fixes.is_empty() {
        b.push_str(&format!("\n修正される脆弱性: {}\n", fixes.into_iter().cloned().collect::<Vec<_>>().join(", ")));
    }
    if let Some(v) = &cr.validation {
        b.push_str(&format!(
            "\n検証: {}（解消 {} / 残存 {} / 新規 {}）\n",
            v.outcome,
            v.resolved.len(),
            v.remaining.len(),
            v.introduced.len()
        ));
    }
    b.push_str(&format!("\nコミット: {}\n", cr.head_commit.as_deref().unwrap_or("-")));
    b
}

fn publish_run(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let mut cr = load_cr(app, req(input, "change")?)?;
    let env = req(input, "env")?;
    let tool = git_tool(ctx);
    let git_ok = dm_git::is_work_tree(&tool, &p.root);
    let g = gates(ctx, &tool, &p, app, &cr, env, git_ok);
    let dry_run = input.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    if dry_run || !g.blockers.is_empty() {
        let v = json!({ "change": cr.id, "env": env, "ready": g.blockers.is_empty(), "blockers": g.blockers, "approvals": g.approvals, "required_approvals": g.required, "dry_run": dry_run });
        if dry_run {
            return Ok(v);
        }
        return Err(Error::denied(format!("{env} へは反映できません: {}", g.blockers.join(" / "))));
    }
    let head = workdir_head(&tool, &cr)?;
    let deploy = app.deploys.get(env).cloned().unwrap_or_default();

    // イメージを先に反映する（git の反映先の CD がイメージを参照するため）
    let image = match &deploy.image {
        Some(t) => Some(crate::image::publish(ctx, &p, app, &cr, env, t)?),
        None => None,
    };
    let git = match deploy.target.clone() {
        Some(target) => Some(publish_git(ctx, &tool, &p, app, &cr, env, &head, target).map_err(|e| match &image {
            Some(i) => Error::new(
                e.kind,
                format!(
                    "イメージ（{}@{}）は反映しましたが、git の反映に失敗しました: {}",
                    i.repository, i.digest, e.message
                ),
            ),
            None => e,
        })?),
        None => None,
    };
    if git.is_none() && image.is_none() {
        return Err(Error::invalid(format!("systems/{}/deploy/{env}.toml に [git] も [image] もありません", app.id)));
    }

    // 以降はリモートへの反映後。記録に失敗しても push は取り消さない（エラーで知らせる）
    let release = match (&git, &image) {
        (Some(g), _) => g.release.clone(),
        (None, Some(i)) => {
            format!("{}:{}@{}", i.repository, i.tags.first().map(String::as_str).unwrap_or(""), i.digest)
        }
        (None, None) => String::new(),
    };
    let record = PublishRecord {
        env: env.into(),
        at: dm_core::time::now_utc(),
        actor: ctx.actor.clone(),
        repo: git.as_ref().map(|g| g.repo.clone()).unwrap_or_default(),
        remote: git.as_ref().map(|g| g.remote.clone()).unwrap_or_default(),
        url: git.as_ref().map(|g| g.url.clone()).unwrap_or_default(),
        git_ref: git.as_ref().map(|g| g.git_ref.clone()).unwrap_or_default(),
        commit: head.clone(),
        release: release.clone(),
        image: image.clone(),
        verified: false,
        pull_request: git.as_ref().and_then(|g| g.pull_request.clone()),
    };
    let pull_request = record.pull_request.clone();
    cr.publishes.push(record.clone());
    cr.transition(State::Published, &ctx.actor, Some(format!("{env}: {release}")))?;

    let mut extra = Vec::new();
    let sbom_src = work_root(ctx, &p, &cr.id).join("sbom.cdx.json");
    let sbom_dst = app.dir.join("sbom").join(format!("{}.cdx.json", cr.id));
    if sbom_src.is_file() && !sbom_dst.is_file() {
        if let Some(parent) = sbom_dst.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
        }
        fs::copy(&sbom_src, &sbom_dst).map_err(|e| Error::io_at(&sbom_dst, e))?;
        extra.push(sbom_dst.clone());
    }
    let fixes: BTreeSet<&String> = cr.updates.iter().filter(|u| u.commit.is_some()).flat_map(|u| &u.fixes).collect();
    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record {
            env: Some(env),
            op: "publish.run",
            result: "published",
            evidence: json!({ "repo": record.repo, "remote": record.remote, "url": record.url, "ref": record.git_ref, "commit": head, "release": release, "image": image, "approvals": g.approvals, "fixes": fixes, "sbom": sbom_dst.is_file() }),
        },
        &extra,
        false,
    )
    .map_err(|e| Error::io(format!("反映は完了しましたが、記録のコミットに失敗しました: {}", e.message)))?;
    Ok(json!({
        "change": cr.id,
        "env": env,
        "state": cr.state,
        "pushed": git.as_ref().map(|g| json!({ "remote": g.remote, "url": g.url, "ref": g.git_ref, "commit": head })),
        "image": image,
        "release": release,
        "pull_request": pull_request,
        "management_commit": commit,
        "next": if pull_request.is_some() {
            "PR がマージされたら change.verify で確認してください"
        } else {
            "change.verify でリモートへの反映を確認してください"
        },
    }))
}

/// git への反映の結果。
struct GitPublished {
    repo: String,
    remote: String,
    /// 表示用（資格情報を伏せたもの）
    url: String,
    git_ref: String,
    release: String,
    pull_request: Option<PullRequestRef>,
}

/// git の反映先へ push する（branch / mirror / tag / pull-request）。
#[allow(clippy::too_many_arguments)]
fn publish_git(
    ctx: &Context,
    tool: &dm_exec::Tool,
    p: &Project,
    app: &App,
    cr: &ChangeRequest,
    env: &str,
    head: &str,
    target: dm_core::model::PublishTarget,
) -> Result<GitPublished> {
    let tg = target_of(p, app, &target.repo, target.remote.as_deref())?;
    let (remote, url) = (tg.remote.clone(), tg.url.clone());
    let (push_tool, git_config) = git_for(ctx, p, &tg.forge);
    let workdir = PathBuf::from(&cr.workdir);
    let mut pr_branches: Option<(String, String)> = None;

    let (git_ref, refspec, release) = match target.mode {
        PublishMode::Branch | PublishMode::Mirror => {
            let branch = target.branch.clone().ok_or_else(|| {
                Error::invalid(format!("systems/{}/deploy/{env}.toml の [git] に branch がありません", app.id))
            })?;
            if !valid_ref_name(&branch) {
                return Err(Error::invalid(format!("ブランチ名 {branch:?} は使えません")));
            }
            let r = format!("refs/heads/{branch}");
            (r.clone(), format!("{head}:{r}"), format!("{branch}@{}", &head[..head.len().min(12)]))
        }
        PublishMode::Tag => {
            let pattern = target.tag_pattern.clone().unwrap_or_else(|| "{app}/{date}-{seq}".into());
            let mut tag = None;
            for seq in 1..=999 {
                let t = render_tag(&pattern, &app.id, env, &cr.id, seq);
                if !valid_ref_name(&t) {
                    return Err(Error::invalid(format!("タグ名 {t:?} は使えません（tag_pattern を確認してください）")));
                }
                let exists_remote =
                    dm_git::ls_remote_with(&push_tool, &url, &format!("refs/tags/{t}"), &git_config)?.is_some();
                let exists_local = dm_git::rev_parse(tool, &workdir, &format!("refs/tags/{t}")).is_ok();
                if !exists_remote && !exists_local {
                    tag = Some(t);
                    break;
                }
                if !pattern.contains("{seq}") {
                    return Err(Error::invalid(format!(
                        "タグ {t} は既にあります（tag_pattern に {{seq}} を入れてください）"
                    )));
                }
            }
            let t = tag.ok_or_else(|| Error::invalid("空いているタグ名が見つかりません"))?;
            dm_git::create_tag(tool, &workdir, &t, head, &format!("{} {} → {env}\n\n{}", app.id, cr.id, cr.title))?;
            let r = format!("refs/tags/{t}");
            (r.clone(), format!("{r}:{r}"), t)
        }
        PublishMode::PullRequest => {
            let branch = target.branch.clone().unwrap_or_default();
            let source = format!("dm/{}/{env}", cr.id);
            if !valid_ref_name(&branch) || !valid_ref_name(&source) {
                return Err(Error::invalid(format!("ブランチ名 {branch:?} は使えません")));
            }
            pr_branches = Some((source.clone(), branch.clone()));
            (format!("refs/heads/{branch}"), format!("{head}:refs/heads/{source}"), String::new())
        }
    };

    dm_git::push_with(&push_tool, &workdir, &url, &refspec, &git_config)?;
    let mut release = release;
    let mut pull_request = None;
    if let Some((source, branch)) = &pr_branches {
        let title = format!("[dm] {} {} → {env}: {}", app.id, cr.id, cr.title);
        let pr = create_pr(ctx, p, &tg, source, branch, &title, &pr_body(cr, Some(env))).map_err(|e| {
            Error::tool(format!("ブランチ {source} は push しましたが、PR を作れませんでした: {}", e.message))
        })?;
        release = pr.url.clone();
        pull_request = Some(pr);
    }
    Ok(GitPublished { repo: target.repo, remote, url: dm_forge::redact_url(&url), git_ref, release, pull_request })
}

/// 環境を使わないシステムの取り込み（`change.merge`）の可否。
struct MergePlan {
    blockers: Vec<String>,
    approvals: usize,
    target: Option<Target>,
    branch: String,
    remote_commit: Option<String>,
}

fn merge_plan(ctx: &Context, tool: &dm_exec::Tool, p: &Project, app: &App, cr: &ChangeRequest) -> MergePlan {
    let mut blockers = Vec::new();
    match cr.state {
        State::Approved => {}
        State::Published | State::Verified => blockers.push("取り込み済みです".to_string()),
        s => blockers.push(format!("状態 {} の提案は取り込めません（承認済みの提案だけ）", s.as_str())),
    }
    let git_ok = dm_git::is_work_tree(tool, &p.root);
    let approvals = read_approvals(tool, p, app, cr, git_ok).iter().filter(|a| a.problem.is_none()).count();
    if approvals == 0 {
        blockers.push("数えられる承認がありません（承認のタブで理由を確かめてください）".into());
    }
    if !dm_core::roles::has_any(&p.roles, &ctx.actor, &["publisher".into()]) {
        blockers.push(format!("{} には publisher ロールがありません", dm_core::roles::principal(&ctx.actor)));
    }
    let branch = cr.base_branch.clone().unwrap_or_default();
    if branch.is_empty() || !valid_ref_name(&branch) {
        blockers.push("提案の元のブランチが分かりません".into());
    }
    let target = match target_of(p, app, &cr.repo, None) {
        Ok(t) => Some(t),
        Err(e) => {
            blockers.push(e.message);
            None
        }
    };
    let mut remote_commit = None;
    if let Some(t) = &target
        && !branch.is_empty()
    {
        let (git, config) = git_for(ctx, p, &t.forge);
        match dm_git::ls_remote_with(&git, &t.url, &format!("refs/heads/{branch}"), &config) {
            Ok(Some(c)) => {
                if c != cr.base_commit && Some(c.as_str()) != cr.head_commit.as_deref() {
                    blockers.push(format!(
                        "リモートの {branch} が提案の後に進んでいます（提案の元 {}、いま {}）。提案を作り直してください",
                        &cr.base_commit[..cr.base_commit.len().min(10)],
                        &c[..c.len().min(10)]
                    ));
                }
                remote_commit = Some(c);
            }
            Ok(None) => blockers.push(format!("リモートに {branch} がありません")),
            Err(e) => blockers.push(format!("リモートを読めません: {}", e.message)),
        }
    }
    MergePlan { blockers, approvals, target, branch, remote_commit }
}

fn change_merge(ctx: &Context, input: &Value) -> Result<Value> {
    if ctx.actor.kind != ActorKind::Human {
        return Err(Error::denied("取り込みは人だけが行えます"));
    }
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let mut cr = load_cr(app, req(input, "change")?)?;
    if !app.envs.is_empty() {
        return Err(Error::invalid(format!("システム {} は環境を使うため、publish.run で環境へ反映します", app.id)));
    }
    let tool = git_tool(ctx);
    let plan = merge_plan(ctx, &tool, &p, app, &cr);
    let dry_run = input.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let target_json = plan.target.as_ref().map(|t| {
        json!({ "repo": cr.repo, "remote": t.remote, "url": dm_forge::redact_url(&t.url), "branch": plan.branch, "remote_commit": plan.remote_commit })
    });
    if dry_run || !plan.blockers.is_empty() {
        if dry_run {
            return Ok(
                json!({ "change": cr.id, "ready": plan.blockers.is_empty(), "blockers": plan.blockers, "approvals": plan.approvals, "target": target_json, "head_commit": cr.head_commit, "dry_run": true }),
            );
        }
        return Err(Error::denied(format!("取り込めません: {}", plan.blockers.join(" / "))));
    }
    let target = plan.target.expect("blockers が空なら反映先はある");
    let tool = ensure_mgmt_repo(ctx, &p)?;
    let head = workdir_head(&tool, &cr)?;
    let git_ref = format!("refs/heads/{}", plan.branch);
    let (push_tool, git_config) = git_for(ctx, &p, &target.forge);
    // force はしない（リモートが進んでいれば git が断る）
    dm_git::push_with(&push_tool, Path::new(&cr.workdir), &target.url, &format!("{head}:{git_ref}"), &git_config)?;

    let release = format!("{}@{}", plan.branch, &head[..head.len().min(12)]);
    let record = PublishRecord {
        env: String::new(),
        at: dm_core::time::now_utc(),
        actor: ctx.actor.clone(),
        repo: cr.repo.clone(),
        remote: target.remote.clone(),
        url: dm_forge::redact_url(&target.url),
        git_ref: git_ref.clone(),
        commit: head.clone(),
        release: release.clone(),
        image: None,
        verified: false,
        pull_request: None,
    };
    cr.publishes.push(record.clone());
    cr.transition(State::Published, &ctx.actor, Some(format!("系列のブランチ {} へ取り込み: {release}", plan.branch)))?;
    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record {
            env: None,
            op: "change.merge",
            result: "merged",
            evidence: json!({ "repo": record.repo, "remote": record.remote, "url": record.url, "ref": git_ref, "commit": head, "previous": plan.remote_commit, "approvals": plan.approvals }),
        },
        &[],
        false,
    )
    .map_err(|e| Error::io(format!("取り込みは完了しましたが、記録のコミットに失敗しました: {}", e.message)))?;
    Ok(json!({
        "change": cr.id,
        "state": cr.state,
        "pushed": { "remote": record.remote, "url": record.url, "ref": git_ref, "commit": head, "previous": plan.remote_commit },
        "release": release,
        "management_commit": commit,
        "next": "change.verify でリモートのブランチが取り込んだコミットを指すか確かめてください",
    }))
}

fn change_verify(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let mut cr = load_cr(app, req(input, "change")?)?;
    let tool = ensure_mgmt_repo(ctx, &p)?;
    let mut results = Vec::new();
    let mut changed = false;
    for rec in cr.publishes.iter_mut() {
        if rec.verified {
            results.push(json!({ "env": rec.env, "ref": rec.git_ref, "image": rec.image.as_ref().map(|i| &i.digest), "verified": true }));
            continue;
        }
        let mut result = json!({ "env": rec.env });
        let mut ok = true;
        // イメージ: タグが記録した digest を指していること
        if let Some(img) = &rec.image {
            let (img_ok, tags) = crate::image::verify(ctx, &p, app, img)?;
            ok &= img_ok;
            result["image"] =
                json!({ "repository": img.repository, "digest": img.digest, "tags": tags, "verified": img_ok });
        }
        if let Some(prr) = rec.pull_request.clone() {
            // PR 経由: PR がマージされたら反映済み
            let pr = fetch_pr(ctx, &p, &prr)?;
            let merged = pr.state == dm_forge::api::PrState::Merged;
            ok &= merged;
            if merged && let Some(r) = rec.pull_request.as_mut() {
                r.merge_commit = pr.merge_commit.clone();
            }
            result["pull_request"] = json!(prr.url);
            result["state"] = to_value(&pr.state);
            result["merge_commit"] = json!(pr.merge_commit);
        } else if !rec.git_ref.is_empty() {
            let tg = target_of(&p, app, &rec.repo, Some(&rec.remote))?;
            let (git, config) = git_for(ctx, &p, &tg.forge);
            let remote_commit = dm_git::ls_remote_with(&git, &tg.url, &rec.git_ref, &config)?;
            let mut same = remote_commit.as_deref() == Some(rec.commit.as_str());
            // 系列のブランチへの取り込み（環境の無い反映）は、後から積まれたコミットがあっても、取り込んだコミットを含んでいればよい
            if !same
                && rec.env.is_empty()
                && let Some(rc) = remote_commit.as_deref()
                && dm_git::fetch_ref_with(&git, Path::new(&cr.workdir), &tg.url, &rec.git_ref, &config).is_ok()
            {
                same = dm_git::is_ancestor(&git, Path::new(&cr.workdir), &rec.commit, rc).unwrap_or(false);
                result["contains"] = json!(same);
            }
            ok &= same;
            result["ref"] = json!(rec.git_ref);
            result["expected"] = json!(rec.commit);
            result["remote"] = json!(remote_commit);
        }
        if ok {
            rec.verified = true;
            changed = true;
        }
        result["verified"] = json!(ok);
        results.push(result);
    }
    let all_envs = app.envs.iter().all(|e| cr.publishes.iter().any(|r| &r.env == e && r.verified));
    if all_envs && cr.state == State::Published {
        let note = if app.envs.is_empty() {
            "系列のブランチへの取り込みを確認"
        } else {
            "全環境への反映を確認"
        };
        cr.transition(State::Verified, &ctx.actor, Some(note.into()))?;
        changed = true;
    }
    let commit = if changed {
        save_and_commit(
            ctx,
            &tool,
            &p,
            app,
            &cr,
            Record {
                env: None,
                op: "change.verify",
                result: cr.state.as_str(),
                evidence: json!({ "results": results }),
            },
            &[],
            false,
        )?
    } else {
        None
    };
    Ok(json!({ "change": cr.id, "state": cr.state, "results": results, "management_commit": commit }))
}

fn change_review(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let mut cr = load_cr(app, req(input, "change")?)?;
    if !matches!(cr.state, State::Validated | State::Approved | State::Published) {
        return Err(Error::denied(format!(
            "{}: 状態 {} の提案はレビューに出せません（検証済みの提案だけ）",
            cr.id,
            cr.state.as_str()
        )));
    }
    if !dm_core::roles::has_any(&p.roles, &ctx.actor, &["proposer".into()]) {
        return Err(Error::denied(format!(
            "{} には proposer ロールがありません",
            dm_core::roles::principal(&ctx.actor)
        )));
    }
    let tool = ensure_mgmt_repo(ctx, &p)?;
    // 既存の PR から取り込んだ提案は、新しい PR を作らずに元の PR の状態を返す
    if let Some(r) = cr.review.clone().or_else(|| cr.adopted.clone()) {
        let pr = fetch_pr(ctx, &p, &r)?;
        return Ok(
            json!({ "change": cr.id, "created": false, "pull_request": r, "state": pr.state, "approvals": pr.approvals }),
        );
    }
    let head = workdir_head(&tool, &cr)?;
    let repo = app.repo(&cr.repo).ok_or_else(|| Error::not_found(format!("リポジトリ {} がありません", cr.repo)))?;
    let tg = target_of(&p, app, &repo.id, None)?;
    if !p.forges.get(&tg.forge).is_some_and(|f| dm_forge::api::supports_pull_requests(f.kind)) {
        return Err(Error::invalid(format!("リモート {} の git ホスティングでは PR を作れません", tg.remote)));
    }
    let base =
        cr.base_branch.clone().or_else(|| repo.branch.clone()).ok_or_else(|| {
            Error::invalid(format!("リポジトリ {} に branch（PR の向き先）を指定してください", repo.id))
        })?;
    let (git, config) = git_for(ctx, &p, &tg.forge);
    dm_git::push_with(&git, Path::new(&cr.workdir), &tg.url, &format!("{head}:refs/heads/{}", cr.branch), &config)?;
    let title = format!("[dm] {}", cr.title);
    let pr = create_pr(ctx, &p, &tg, &cr.branch, &base, &title, &pr_body(&cr, None)).map_err(|e| {
        Error::tool(format!("ブランチ {} は push しましたが、PR を作れませんでした: {}", cr.branch, e.message))
    })?;
    cr.review = Some(pr.clone());
    cr.history.push(HistoryEntry {
        at: dm_core::time::now_utc(),
        actor: ctx.actor.clone(),
        from: Some(cr.state),
        to: cr.state,
        note: Some(format!("レビュー用 PR: {}", pr.url)),
    });
    let commit = save_and_commit(
        ctx,
        &tool,
        &p,
        app,
        &cr,
        Record {
            env: None,
            op: "change.review",
            result: "review-requested",
            evidence: json!({ "pull_request": pr.url, "branch": cr.branch, "commit": head }),
        },
        &[],
        false,
    )?;
    Ok(json!({ "change": cr.id, "created": true, "pull_request": pr, "management_commit": commit }))
}

// ---------------------------------------------------------------- ledger / vex

fn ledger_verify(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let apps: Vec<&App> = match opt(input, "system") {
        Some(id) => vec![p.app(id)?],
        None => p.apps.iter().collect(),
    };
    let mut out = Vec::new();
    for app in apps {
        let path = ledger_path(app);
        match ledger::verify(&path) {
            Ok(entries) => out.push(json!({ "system": app.id, "ok": true, "entries": entries.len(), "last": entries.last().map(|e| json!({ "seq": e.seq, "at": e.at, "op": e.op, "change": e.change, "result": e.result })) })),
            Err(e) => out.push(json!({ "system": app.id, "ok": false, "error": e.message })),
        }
    }
    Ok(Value::Array(out))
}

fn vex_add(ctx: &Context, input: &Value) -> Result<Value> {
    if ctx.actor.kind != ActorKind::Human {
        return Err(Error::denied("VEX の記録は人だけが行えます"));
    }
    let p = load(ctx, input)?;
    let app = p.app(req(input, "system")?)?;
    let tool = ensure_mgmt_repo(ctx, &p)?;
    let vuln = req(input, "vulnerability")?;
    if !vuln.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')) {
        return Err(Error::invalid(format!("脆弱性 ID {vuln:?} は使えません")));
    }
    let status = req(input, "status")?;
    let justification = opt(input, "justification");
    if status == "not_affected" && justification.is_none() && opt(input, "statement").is_none() {
        return Err(Error::invalid("not_affected には justification か statement が必要です（OpenVEX）"));
    }
    let path = app.dir.join("vex").join("openvex.json");
    let mut doc: Value = if path.is_file() {
        let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
        serde_json::from_str(&text).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?
    } else {
        json!({
            "@context": "https://openvex.dev/ns/v0.2.0",
            "@id": format!("urn:deploy-manager:vex:{}:{}", p.id(), app.id),
            "author": "deploy-manager",
            "version": 0,
            "statements": [],
        })
    };
    let now = dm_core::time::now_utc();
    let mut st = json!({
        "vulnerability": { "name": vuln },
        "status": status,
        "timestamp": now,
    });
    if let Some(j) = justification {
        st["justification"] = j.into();
    }
    if let Some(s) = opt(input, "statement") {
        st["impact_statement"] = s.into();
    }
    let statements = doc
        .get_mut("statements")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| Error::invalid(format!("{}: statements がありません", path.display())))?;
    statements.push(st.clone());
    doc["version"] = (doc.get("version").and_then(Value::as_u64).unwrap_or(0) + 1).into();
    doc["timestamp"] = now.clone().into();
    write_json(&path, &doc)?;
    ledger::append(
        &ledger_path(app),
        LedgerEntry {
            seq: 0,
            prev: String::new(),
            at: now,
            project: p.id().into(),
            app: app.id.clone(),
            env: None,
            actor: ctx.actor.clone(),
            op: "vex.add".into(),
            change: None,
            result: status.into(),
            evidence: st.clone(),
            hash: String::new(),
        },
    )?;
    let ledger = ledger_path(app);
    let commit = dm_git::commit_paths(
        &tool,
        &p.root,
        &[&path, &ledger],
        &format!("dm: vex.add {} {vuln} → {status}", app.id),
        false,
    )?;
    Ok(json!({ "system": app.id, "file": path.display().to_string(), "statement": st, "management_commit": commit }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn propose_targets_follow_the_line() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/projects/tamacat");
        let p = Project::load(&root).unwrap();
        let app = p.app("httpd").unwrap();
        let t = |line: &str| propose_target(app, &json!({ "line": line })).unwrap();
        let (a, b) = (t("1.6"), t("1.7"));
        assert_eq!((a.branch.as_deref(), a.settings.jdk), (Some("v1.6"), Some(8)));
        assert_eq!((b.branch.as_deref(), b.settings.jdk), (Some("v1.7"), Some(25)));
        assert_eq!((a.updater.as_str(), a.line.map(|l| l.id.as_str())), ("maven", Some("1.6")));
        assert!(propose_target(app, &json!({ "line": "9.9" })).is_err());
        assert!(propose_target(app, &json!({ "line": "1.7", "repo": "other" })).is_err());
        // 系列を指定しなければリポジトリの設定
        let r = propose_target(app, &json!({})).unwrap();
        assert!(r.line.is_none() && r.updater == "maven");
    }

    #[test]
    fn reads_dependabot_titles() {
        assert_eq!(
            parse_bump("Bump org.postgresql:postgresql from 42.7.3 to 42.7.4 in /dao"),
            Some(("org.postgresql:postgresql".into(), "42.7.3".into(), "42.7.4".into()))
        );
        assert_eq!(
            parse_bump("chore(deps): bump actions/checkout from 4 to 5").map(|x| x.0),
            Some("actions/checkout".into())
        );
        assert_eq!(
            parse_bump("[Snyk] Upgrade org.slf4j:slf4j-api from 2.0.11 to 2.0.12"),
            Some(("org.slf4j:slf4j-api".into(), "2.0.11".into(), "2.0.12".into()))
        );
        assert_eq!(parse_bump("Update docs"), None);
        assert_eq!(parse_bump("Bump the maven group with 3 updates"), None);
        assert_eq!(classify("4", "5"), "MAJOR");
        assert_eq!(classify("1.2.3", "1.3.0"), "MINOR");
        assert_eq!(classify("v1.2.3", "1.2.4"), "PATCH");
        assert_eq!(classify("abc", "1.0"), "");
    }

    #[test]
    fn names_and_tags() {
        assert!(valid_cr_id("CR-20261203-abc123") && !valid_cr_id("CR-../x") && !valid_cr_id("x"));
        assert!(valid_ref_name("env/stage") && valid_ref_name("web-api/20261203-1"));
        for bad in ["", "-x", "a..b", "a//b", "a b", "x@{1}", "/a", "a/", "+main"] {
            assert!(!valid_ref_name(bad), "{bad}");
        }
        let t = render_tag("{app}/{date}-{seq}", "web-api", "prod", "CR-1", 3);
        assert!(t.starts_with("web-api/20") && t.ends_with("-3"), "{t}");
        assert_eq!(file_key("Alice Smith <a@example.com>"), "Alice_Smith__a@example.com_");
        assert!(same_identity("A@Example.com ", "a@example.com"));
    }
}
