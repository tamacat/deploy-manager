//! 環境とデプロイ管理の設定（S4）: 環境の追加・変更・並べ替え・削除（`project.toml` の `environments` と
//! `envs/<env>.toml`）と、システムごとのデプロイ管理（`systems/<system>/deploy/<env>.toml`）。
//!
//! - 書き換えは setup と同じ（コメントを残す・読み直して検証・操作ごとに 1 コミット）。人だけの操作。
//! - `deploy.test` は読み取りだけ（反映先のリポジトリを `git ls-remote` で読む）。

use crate::connect;
use crate::ops::{load, opt, req};
use crate::schema::{self, boolean, enumeration, integer, object, string};
use crate::setup::{read_doc, remove_key, save, set_text};
use crate::{Access, Context, Op};
use dm_core::project::{App, Project};
use dm_core::{Error, Result};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, value};

const APPROVAL_SOURCES: [&str; 2] = ["signed-commit", "forge-pr"];
const MODES: [&str; 4] = ["branch", "tag", "pull-request", "mirror"];

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "env.create",
            summary: "環境を追加する（project.toml の environments に足し、envs/<id>.toml を作る）",
            access: Access::LocalWrite,
            ai: false,
            input: || env_fields_schema(true),
            handler: env_create,
        },
        Op {
            name: "env.update",
            summary: "環境の設定（表示名・本番か・承認の決まり・反映できるロール）を変える。コメントは残す",
            access: Access::LocalWrite,
            ai: false,
            input: || env_fields_schema(false),
            handler: env_update,
        },
        Op {
            name: "env.order",
            summary: "環境の並び（昇格の順）を変える",
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("order", "すべての環境 ID を昇格の順にカンマ区切りで（例: dev,test,prod）", true),
                ])
            },
            handler: env_order,
        },
        Op {
            name: "env.delete",
            summary: "環境を削除する（デプロイ管理・システムの環境の指定・設定・台帳が参照していれば削除しない）",
            access: Access::LocalWrite,
            ai: false,
            input: || object(vec![schema::project(), string("env", "環境 ID", true)]),
            handler: env_delete,
        },
        Op {
            name: "deploy.update",
            summary: "システムの環境ごとのデプロイ管理（反映先の git・イメージ・系列）を設定する（deploy/<env>.toml）",
            access: Access::LocalWrite,
            ai: false,
            input: deploy_fields_schema,
            handler: deploy_update,
        },
        Op {
            name: "deploy.delete",
            summary: "システムの環境ごとのデプロイ管理を外す（deploy/<env>.toml を消す）",
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![schema::project(), string("system", "システム ID", true), string("env", "環境 ID", true)])
            },
            handler: deploy_delete,
        },
        Op {
            name: "deploy.test",
            summary: "デプロイ管理の反映先のリポジトリを読めるか確かめる（git ls-remote。ブランチがあるか）",
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![schema::project(), string("system", "システム ID", true), string("env", "環境 ID", true)])
            },
            handler: deploy_test,
        },
    ]
}

fn env_fields_schema(create: bool) -> Value {
    let mut v = vec![
        schema::project(),
        string("env", "環境 ID（英小文字・数字・-・_）", true),
        string("name", "表示名（空で消す）", false),
        string("description", "説明（空で消す）", false),
        boolean("production", "本番環境か（承認の既定やポリシーで使う）"),
        integer("approvals", "反映の前に必要な人の承認の数", 0, 10),
        string("publish_roles", "この環境へ反映できるロールをカンマ区切りで（空で制限なし）", false),
        string(
            "approval_sources",
            "承認として数えるもの（signed-commit, forge-pr）をカンマ区切りで（空で既定）",
            false,
        ),
        boolean("allow_unsigned_approvals", "署名の無い承認記録も数える"),
    ];
    if create {
        v.push(string("before", "この環境の前に入れる（省略時は最後）", false));
    }
    object(v)
}

fn deploy_fields_schema() -> Value {
    object(vec![
        schema::project(),
        string("system", "システム ID", true),
        string("env", "環境 ID", true),
        string("description", "説明（空で消す）", false),
        string("line", "この環境へ出す系列（空で省略。系列が 1 つなら不要）", false),
        string("overlay", "使う設定 overlay（空で環境名）", false),
        enumeration(
            "target",
            "反映先の git: none（使わない）/ source（ソースと同じリポジトリ）/ repo（別のリポジトリ）",
            &["none", "source", "repo"],
            false,
        ),
        string("source", "target=source: ソース管理のリポジトリ ID", false),
        string("remote", "target=source: リモート名（空で主のリモート）", false),
        string("forge", "target=repo: git ホスティングとの接続", false),
        string("path", "target=repo: ホスティング内のパス", false),
        string("url", "target=repo: push に使う URL（空で接続とパスから作る）", false),
        enumeration("mode", "反映の方式", &MODES, false),
        string("branch", "branch / pull-request / mirror の対象ブランチ", false),
        string("tag_pattern", "tag のタグ名の形（例: web-api/{date}-{seq}）", false),
        string("image", "反映するイメージ（[[image]] の id。空でイメージを反映しない）", false),
        string("image_tags", "イメージに付けるタグの形をカンマ区切りで（空で既定の {env}）", false),
    ])
}

// ---------------------------------------------------------------- 共通

fn list_input(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_str).map(|s| s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
}

/// 値を書き換える。前後のコメントは残す。`default` と同じ値で、まだ書かれていなければ書かない。変わったら true。
fn set_value(doc: &mut dyn TableLike, key: &str, new: toml_edit::Value, is_default: bool) -> bool {
    let before = doc.get(key).map(|v| v.to_string().trim().to_string());
    match doc.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = new;
            *old.decor_mut() = decor;
        }
        None if is_default => return false,
        None => {
            doc.insert(key, Item::Value(new));
        }
    }
    doc.get(key).map(|v| v.to_string().trim().to_string()) != before
}

/// 文字列の配列。空なら消す。
fn set_list(doc: &mut dyn TableLike, key: &str, list: Option<Vec<String>>) -> bool {
    let Some(list) = list else { return false };
    if list.is_empty() {
        return remove_key(doc, key).is_some();
    }
    set_value(doc, key, Array::from_iter(list.iter().map(String::as_str)).into(), false)
}

fn env_path(p: &Project, id: &str) -> PathBuf {
    p.root.join("envs").join(format!("{id}.toml"))
}

/// `project.toml` の `environments` を置き換えた文書。
fn with_environments(p: &Project, envs: &[String]) -> Result<DocumentMut> {
    let mut doc = read_doc(&p.root.join("project.toml"))?;
    let arr = Array::from_iter(envs.iter().map(String::as_str));
    match doc.get_mut("environments").and_then(Item::as_value_mut) {
        Some(v) => {
            let decor = v.decor().clone();
            *v = arr.into();
            *v.decor_mut() = decor;
        }
        None => doc["environments"] = value(arr),
    }
    Ok(doc)
}

// ---------------------------------------------------------------- 環境

/// 環境の項目を文書に書く。変わった項目の名前を返す。
fn apply_env(doc: &mut DocumentMut, input: &Value) -> Result<Vec<&'static str>> {
    let mut changed = Vec::new();
    for key in ["name", "description"] {
        if set_text(doc.as_table_mut(), key, input.get(key))? {
            changed.push(key);
        }
    }
    let t = doc.as_table_mut();
    if let Some(b) = input.get("production").and_then(Value::as_bool)
        && set_value(t, "production", b.into(), !b)
    {
        changed.push("production");
    }
    if let Some(n) = input.get("approvals").and_then(Value::as_i64)
        && set_value(t, "approvals", n.into(), n == 0)
    {
        changed.push("approvals");
    }
    if let Some(b) = input.get("allow_unsigned_approvals").and_then(Value::as_bool)
        && set_value(t, "allow_unsigned_approvals", b.into(), !b)
    {
        changed.push("allow_unsigned_approvals");
    }
    let roles = list_input(input.get("publish_roles"));
    if let Some(rs) = &roles {
        // 割り当ての無いロールは誤りにしない（あとで roles.toml に足せる）が、名前の形は確かめる
        if let Some(bad) = rs.iter().find(|r| !dm_core::id::is_valid_id(r)) {
            return Err(Error::invalid(format!("ロール {bad:?} は使えません（英小文字・数字・-・_）")));
        }
    }
    if set_list(t, "publish_roles", roles) {
        changed.push("publish_roles");
    }
    let sources = list_input(input.get("approval_sources"));
    if let Some(bad) = sources.iter().flatten().find(|s| !APPROVAL_SOURCES.contains(&s.as_str())) {
        return Err(Error::invalid(format!(
            "approval_sources の {bad} は使えません（{}）",
            APPROVAL_SOURCES.join(", ")
        )));
    }
    if set_list(t, "approval_sources", sources) {
        changed.push("approval_sources");
    }
    Ok(changed)
}

fn env_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "env")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(format!("環境 ID {id:?} は使えません（英小文字・数字・-・_）")));
    }
    if p.envs.iter().any(|e| e.id == id) {
        return Err(Error::invalid(format!("環境 {id} は既にあります")));
    }
    let path = env_path(&p, id);
    if path.exists() {
        return Err(Error::invalid(format!("envs/{id}.toml が既にあります")));
    }
    let mut order: Vec<String> = p.envs.iter().map(|e| e.id.clone()).collect();
    match opt(input, "before") {
        Some(b) => {
            let i = order
                .iter()
                .position(|e| e == b)
                .ok_or_else(|| Error::invalid(format!("環境 {b} はありません（before）")))?;
            order.insert(i, id.to_string());
        }
        None => order.push(id.to_string()),
    }
    let mut doc = DocumentMut::new();
    apply_env(&mut doc, input)?;
    let text = format!(
        "# 環境 {id}。反映の前に必要な承認（approvals）と、反映できるロール（publish_roles）を書く。\n\
         # 並び（昇格の順）は project.toml の environments\n{doc}"
    );
    let project = with_environments(&p, &order)?;
    let project_path = p.root.join("project.toml");
    let commit = save(
        ctx,
        &p,
        &[(&project_path, Some(project.to_string())), (&path, Some(text))],
        &format!("dm: 環境 {id} を追加"),
    )?;
    // 使う環境を明示しているシステムには、自動では加わらない
    let explicit: Vec<&str> = p.apps.iter().filter(|a| a.def.envs.is_some()).map(|a| a.id.as_str()).collect();
    Ok(json!({ "project": p.id(), "env": id, "order": order, "not_added_to": explicit, "commit": commit }))
}

fn env_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let e = p.env(req(input, "env")?)?;
    let path = env_path(&p, &e.id);
    let mut doc = if path.is_file() { read_doc(&path)? } else { DocumentMut::new() };
    let changed = apply_env(&mut doc, input)?;
    let commit = save(ctx, &p, &[(&path, Some(doc.to_string()))], &format!("dm: 環境 {} の設定を変更", e.id))?;
    Ok(json!({ "project": p.id(), "env": e.id, "changed": changed, "commit": commit }))
}

fn env_order(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let order = list_input(input.get("order")).unwrap_or_default();
    let mut now: Vec<String> = p.envs.iter().map(|e| e.id.clone()).collect();
    let mut sorted = order.clone();
    sorted.sort();
    now.sort();
    if sorted != now {
        return Err(Error::invalid(format!(
            "order にはすべての環境を 1 回ずつ並べてください（{}）",
            p.envs.iter().map(|e| e.id.as_str()).collect::<Vec<_>>().join(", ")
        )));
    }
    let doc = with_environments(&p, &order)?;
    let path = p.root.join("project.toml");
    let commit =
        save(ctx, &p, &[(&path, Some(doc.to_string()))], &format!("dm: 環境の並びを {} に変更", order.join(" → ")))?;
    Ok(json!({ "project": p.id(), "order": order, "commit": commit }))
}

/// 環境を参照しているもの（削除できない理由）。
fn env_users(p: &Project, id: &str) -> Vec<String> {
    let mut v = Vec::new();
    for a in &p.apps {
        if a.def.envs.as_ref().is_some_and(|l| l.iter().any(|e| e == id)) {
            v.push(format!("システム {} の使う環境", a.id));
        }
        if a.deploys.contains_key(id) {
            v.push(format!("システム {} のデプロイ管理", a.id));
        }
        if a.config_overlay_dir(id).is_dir() {
            v.push(format!("システム {} の設定 overlay", a.id));
        }
        if a.schema.keys.values().any(|k| k.must_equal.iter().any(|e| e == id)) {
            v.push(format!("システム {} の設定スキーマ（must_equal）", a.id));
        }
        let ledger = fs::read_to_string(a.dir.join("ledger.jsonl")).unwrap_or_default();
        let n = ledger
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r["env"].as_str() == Some(id))
            .count();
        if n > 0 {
            v.push(format!("システム {} の台帳 {n} 件", a.id));
        }
    }
    v
}

fn env_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let e = p.env(req(input, "env")?)?;
    let users = env_users(&p, &e.id);
    if !users.is_empty() {
        return Err(Error::invalid(format!("環境 {} は参照されているため削除できません: {}", e.id, users.join("、"))));
    }
    let order: Vec<String> = p.envs.iter().filter(|x| x.id != e.id).map(|x| x.id.clone()).collect();
    let doc = with_environments(&p, &order)?;
    let project_path = p.root.join("project.toml");
    let path = env_path(&p, &e.id);
    let mut files = vec![(project_path.as_path(), Some(doc.to_string()))];
    if path.is_file() {
        files.push((path.as_path(), None));
    }
    let commit = save(ctx, &p, &files, &format!("dm: 環境 {} を削除", e.id))?;
    Ok(json!({ "project": p.id(), "env": e.id, "deleted": true, "order": order, "commit": commit }))
}

// ---------------------------------------------------------------- デプロイ管理

fn deploy_path(a: &App, env: &str) -> PathBuf {
    a.dir.join("deploy").join(format!("{env}.toml"))
}

fn sub_table<'a>(doc: &'a mut DocumentMut, key: &str) -> &'a mut Table {
    if !doc.contains_table(key) {
        doc.insert(key, Item::Table(Table::new()));
    }
    doc[key].as_table_mut().expect("table")
}

fn deploy_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let env = req(input, "env")?;
    if !a.envs.iter().any(|e| e == env) {
        return Err(Error::invalid(format!(
            "環境 {env} はシステム {} の使う環境にありません（{}）",
            a.id,
            a.envs.join(", ")
        )));
    }
    let path = deploy_path(a, env);
    let created = !path.is_file();
    let mut doc = if created { DocumentMut::new() } else { read_doc(&path)? };
    let mut changed: Vec<&str> = Vec::new();
    for key in ["description", "line", "overlay"] {
        if set_text(doc.as_table_mut(), key, input.get(key))? {
            changed.push(key);
        }
    }
    if let Some(l) = opt(input, "line")
        && !a.lines.iter().any(|x| x.id == l)
    {
        return Err(Error::invalid(format!("系列 {l} はシステム {} にありません", a.id)));
    }

    // [git]
    match opt(input, "target") {
        Some("none") => {
            if remove_key(doc.as_table_mut(), "git").is_some() {
                changed.push("git");
            }
        }
        Some(target) => {
            let before = doc.get("git").map(|g| g.to_string());
            let g = sub_table(&mut doc, "git");
            let (keep, drop): (&[&str], &[&str]) = if target == "source" {
                (&["source", "remote"], &["forge", "path", "url"])
            } else {
                (&["forge", "path", "url"], &["source", "remote"])
            };
            for k in drop {
                remove_key(g, k);
            }
            for k in keep {
                set_text(g, k, input.get(*k))?;
            }
            if target == "source" {
                let src = g.get("source").and_then(Item::as_str).unwrap_or_default().to_string();
                if !a.def.repos.iter().any(|r| r.id == src && r.role == dm_core::model::RepoRole::Source) {
                    return Err(Error::invalid(if src.is_empty() {
                        "target=source には source（ソース管理のリポジトリ）が必要です".to_string()
                    } else {
                        format!("{src} はシステム {} のソース管理にありません", a.id)
                    }));
                }
            } else {
                let forge = g.get("forge").and_then(Item::as_str).unwrap_or_default().to_string();
                if !p.forges.contains_key(&forge) {
                    return Err(Error::invalid(if forge.is_empty() {
                        "target=repo には forge（git ホスティングとの接続）が必要です".to_string()
                    } else {
                        format!("接続 {forge} がありません（forges/{forge}.toml）")
                    }));
                }
                if let Some(v) = g.get_mut("path").and_then(Item::as_value_mut)
                    && let Some(s) = v.as_str()
                {
                    let t = s.trim().trim_matches('/').to_string();
                    if t != s {
                        *v = t.into();
                    }
                }
                if g.get("path").and_then(Item::as_str).is_none_or(str::is_empty) {
                    return Err(Error::invalid("target=repo には path が必要です"));
                }
            }
            for k in ["mode", "branch", "tag_pattern"] {
                set_text(g, k, input.get(k))?;
            }
            let mode = g.get("mode").and_then(Item::as_str).unwrap_or_default().to_string();
            if !MODES.contains(&mode.as_str()) {
                return Err(Error::invalid(format!("mode を指定してください（{}）", MODES.join(" / "))));
            }
            // 方式で使わない項目は消す
            if mode == "tag" {
                remove_key(g, "branch");
            } else {
                remove_key(g, "tag_pattern");
            }
            // 並びをそろえる（読みやすさのため）
            let order = ["source", "remote", "forge", "path", "url", "mode", "branch", "tag_pattern"];
            g.sort_values_by(|k1, _, k2, _| {
                let i = |k: &str| order.iter().position(|o| *o == k).unwrap_or(order.len());
                i(k1.get()).cmp(&i(k2.get()))
            });
            if doc.get("git").map(|g| g.to_string()) != before {
                changed.push("git");
            }
        }
        None => {}
    }

    // [image]
    if let Some(img) = input.get("image").and_then(Value::as_str).map(str::trim) {
        let before = doc.get("image").map(|g| g.to_string());
        if img.is_empty() {
            remove_key(doc.as_table_mut(), "image");
        } else {
            if !a.def.images.iter().any(|i| i.id == img) {
                return Err(Error::invalid(format!("イメージ {img} はシステム {} の [[image]] にありません", a.id)));
            }
            let t = sub_table(&mut doc, "image");
            set_text(t, "image", Some(&json!(img)))?;
            set_list(t, "tags", list_input(input.get("image_tags")));
        }
        if doc.get("image").map(|g| g.to_string()) != before {
            changed.push("image");
        }
    } else if let Some(tags) = list_input(input.get("image_tags"))
        && let Some(t) = doc.get_mut("image").and_then(Item::as_table_mut)
        && set_list(t, "tags", Some(tags))
    {
        changed.push("image");
    }

    let text = if created {
        format!(
            "# システム {} の環境 {env} のデプロイ管理。[git] は反映先の git、[image] は反映するイメージ\n{doc}",
            a.id
        )
    } else {
        doc.to_string()
    };
    let message = if created {
        format!("dm: システム {} の環境 {env} のデプロイ管理を設定", a.id)
    } else {
        format!("dm: システム {} の環境 {env} のデプロイ管理を変更", a.id)
    };
    let commit = save(ctx, &p, &[(&path, Some(text))], &message)?;
    Ok(json!({
        "project": p.id(), "system": a.id, "env": env, "created": created, "changed": changed, "commit": commit,
    }))
}

fn deploy_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let env = req(input, "env")?;
    let path = deploy_path(a, env);
    if !path.is_file() {
        return Err(Error::not_found(format!("systems/{}/deploy/{env}.toml がありません", a.id)));
    }
    // 変更の記録で、この環境へ反映済み・反映待ちのものがあっても、記録そのものは残る。設定だけを外す
    let commit = save(ctx, &p, &[(&path, None)], &format!("dm: システム {} の環境 {env} のデプロイ管理を外す", a.id))?;
    Ok(json!({ "project": p.id(), "system": a.id, "env": env, "deleted": true, "commit": commit }))
}

fn deploy_test(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let env = req(input, "env")?;
    let d = a
        .deploys
        .get(env)
        .ok_or_else(|| Error::not_found(format!("システム {} の環境 {env} にデプロイ管理がありません", a.id)))?;
    let t = d
        .target
        .as_ref()
        .ok_or_else(|| Error::invalid(format!("システム {} の環境 {env} のデプロイ管理に [git] がありません", a.id)))?;
    let r = a.repo(&t.repo).ok_or_else(|| Error::invalid(format!("リポジトリ {} がありません", t.repo)))?;
    let m = match &t.remote {
        Some(name) => r.remotes.iter().find(|m| &m.name == name),
        None => r.remotes.iter().find(|m| m.primary).or(r.remotes.first()),
    }
    .ok_or_else(|| Error::invalid(format!("リポジトリ {} にリモートがありません", r.id)))?;
    let f = p.forges.get(&m.forge).ok_or_else(|| Error::invalid(format!("接続 {} がありません", m.forge)))?;
    let mut v = connect::probe(ctx, &p, &m.forge, f, &m.path, m.url.as_deref(), t.branch.as_deref());
    v["forge"] = json!(m.forge);
    v["path"] = json!(m.path);
    v["repo"] = json!(r.id);
    v["mode"] = serde_json::to_value(t.mode).unwrap_or(Value::Null);
    v["tag_pattern"] = json!(t.tag_pattern);
    v["credential"] = connect::credential(ctx, &p, &m.forge, f);
    Ok(v)
}
