//! 連携の設定（S3）: git ホスティングとの接続（`forges/<id>.toml`）と、システムのソース管理（`[[source]]`）。
//!
//! - 書き換えは setup と同じ（コメントを残す・読み直して検証・操作ごとに 1 コミット）。人だけの操作。
//! - 「確かめる」（`forge.test` / `source.test`）は読み取りだけ。`git ls-remote` でブランチとタグを読み、
//!   対応するホスティングでは API で開いている PR を読む。取得（clone）はしない。

use crate::auth;
use crate::ops::{git_tool, load, opt, req};
use crate::schema::{self, enumeration, object, string};
use crate::setup::{commit, read_doc, save, set_text};
use crate::{Access, Context, Op};
use dm_core::model::{ForgeFile, RemoteDef, RepoRole};
use dm_core::project::{App, Project};
use dm_core::{Error, Result};
use dm_forge::api as forge_api;
use serde_json::{Value, json};
use std::fs;
use std::time::Duration;
use toml_edit::{DocumentMut, InlineTable, Item, value};

const KINDS: [&str; 7] = ["github", "gitlab", "azure-devops", "codecommit", "bitbucket", "gitea", "generic"];
const METHODS: [&str; 6] = ["none", "git-credential", "token", "entra", "sigv4", "ssh"];

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "forge.create",
            summary: "git ホスティングとの接続を追加する（forges/<id>.toml を作る）",
            access: Access::LocalWrite,
            ai: false,
            input: || forge_fields_schema(true),
            handler: forge_create,
        },
        Op {
            name: "forge.update",
            summary: "git ホスティングとの接続を変える（種類は変えられない。コメントは残す）",
            access: Access::LocalWrite,
            ai: false,
            input: || forge_fields_schema(false),
            handler: forge_update,
        },
        Op {
            name: "forge.delete",
            summary: "git ホスティングとの接続を削除する（使っているリポジトリがあれば削除しない）",
            access: Access::LocalWrite,
            ai: false,
            input: || object(vec![schema::project(), string("forge", "接続の ID", true)]),
            handler: forge_delete,
        },
        Op {
            name: "forge.test",
            summary: "git ホスティングとの接続を確かめる（資格情報を作れるか。path を指定すればそのリポジトリを読めるか）",
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("forge", "接続の ID", true),
                    string("path", "読んでみるリポジトリのパス", false),
                ])
            },
            handler: forge_test,
        },
        Op {
            name: "source.create",
            summary: "システムのソース管理にリポジトリを連携する（system.toml に [[source]] を足す）",
            access: Access::LocalWrite,
            ai: false,
            input: || source_fields_schema(true),
            handler: source_create,
        },
        Op {
            name: "source.update",
            summary: "ソース管理のリポジトリの連携を変える（主のリモート・ブランチ・更新アダプタ。コメントは残す）",
            access: Access::LocalWrite,
            ai: false,
            input: || source_fields_schema(false),
            handler: source_update,
        },
        Op {
            name: "source.delete",
            summary: "ソース管理のリポジトリの連携を外す（系列・イメージ・反映先・変更の記録が参照していれば外さない）",
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID", true),
                    string("source", "ソースのリポジトリの ID", true),
                ])
            },
            handler: source_delete,
        },
        Op {
            name: "source.test",
            summary: "ソースのリポジトリを読めるか確かめる（既定のブランチ・ブランチ・タグ・開いている PR）。保存前の値（forge・path・url）でも確かめられる",
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", "システム ID（保存済みのリポジトリを確かめるとき）", false),
                    string("source", "ソースのリポジトリの ID（保存済みのリポジトリを確かめるとき）", false),
                    string("forge", "git ホスティングとの接続の ID（保存前の値で確かめるとき）", false),
                    string("path", "ホスティング内のパス（保存前の値で確かめるとき）", false),
                    string("url", "clone に使う URL（保存前の値で確かめるとき）", false),
                    string("branch", "あるか確かめるブランチ", false),
                ])
            },
            handler: source_test,
        },
    ]
}

fn forge_fields_schema(create: bool) -> Value {
    let mut v = vec![schema::project(), string("forge", "接続の ID（英小文字・数字・-・_）", true)];
    if create {
        v.push(enumeration("kind", "種類", &KINDS, true));
    }
    v.extend([
        string("description", "説明（空で消す）", false),
        string("base_url", "接続先の URL（GitLab・Gitea・Azure DevOps では必須。空で消す）", false),
        string("region", "リージョン（CodeCommit。空で消す）", false),
        string("api_url", "REST API の URL（GitHub Enterprise Server など。空で消す）", false),
        enumeration("auth_method", "認証の方法", &METHODS, false),
        string("auth_cloud", "認証に使うクラウドの ID（entra・sigv4。空で消す）", false),
        string("auth_env", "トークンを入れた環境変数の名前（token。空で消す）", false),
        string("auth_role", "引き受ける IAM ロール（sigv4。空で消す）", false),
    ]);
    object(v)
}

fn source_fields_schema(create: bool) -> Value {
    object(vec![
        schema::project(),
        string("system", "システム ID", true),
        string("source", "ソースのリポジトリの ID（英小文字・数字・-・_）", true),
        string("forge", "git ホスティングとの接続の ID", create),
        string("path", "ホスティング内のパス（例: tamacat/tamacat-httpd）", create),
        string("url", "clone に使う URL（省略時は接続とパスから作る。SSH の URL など。空で消す）", false),
        string("branch", "既定のブランチ（省略時はリモートの既定のブランチ。空で消す）", false),
        string("updater", "更新アダプタ（maven。空で消す）", false),
    ])
}

// ---------------------------------------------------------------- git ホスティング

fn forge_path(p: &Project, id: &str) -> std::path::PathBuf {
    p.root.join("forges").join(format!("{id}.toml"))
}

/// 種類ごとに必要な項目と、認証の方法ごとに必要な項目を確かめる（書き換えたあとの値で）。
fn check_forge(p: &Project, doc: &DocumentMut) -> Result<()> {
    let s = |k: &str| doc.get(k).and_then(Item::as_str).map(str::to_string);
    let kind = s("kind").unwrap_or_default();
    match kind.as_str() {
        "gitlab" | "gitea" | "azure-devops" if s("base_url").is_none() => {
            return Err(Error::invalid(format!("{kind} では base_url（接続先の URL）が必要です")));
        }
        "codecommit" if s("region").is_none() => {
            return Err(Error::invalid("codecommit では region（リージョン）が必要です"));
        }
        _ => {}
    }
    let a = |k: &str| doc.get("auth").and_then(|t| t.get(k)).and_then(Item::as_str).map(str::to_string);
    // 書かなければ git の資格情報ヘルパー（auth::method と同じ）
    let method = a("method").unwrap_or_else(|| "git-credential".into());
    let need = |k: &str, what: &str| -> Result<String> {
        a(k).ok_or_else(|| Error::invalid(format!("認証の方法 {method} では {what}（auth_{k}）が必要です")))
    };
    match method.as_str() {
        "entra" | "sigv4" => {
            let cloud = need("cloud", "クラウドの ID")?;
            if !p.clouds.contains_key(&cloud) {
                return Err(Error::invalid(format!("クラウド {cloud} がありません（clouds/{cloud}.toml）")));
            }
        }
        "token" => {
            need("env", "トークンを入れた環境変数の名前")?;
        }
        _ => {}
    }
    Ok(())
}

/// 接続の項目（認証を含む）を書き換える。変わった項目の名前を返す。
fn apply_forge(doc: &mut DocumentMut, input: &Value) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for key in ["description", "base_url", "region", "api_url"] {
        if set_text(doc.as_table_mut(), key, input.get(key))? {
            changed.push(key.to_string());
        }
    }
    let fields = [("auth_method", "method"), ("auth_cloud", "cloud"), ("auth_env", "env"), ("auth_role", "role")];
    if fields.iter().any(|(k, _)| input.get(*k).is_some()) {
        if doc.get("auth").and_then(Item::as_table_like).is_none() {
            doc.insert("auth", value(InlineTable::new()));
        }
        let auth = doc.get_mut("auth").and_then(Item::as_table_like_mut).expect("auth");
        for (k, name) in fields {
            if set_text(auth, name, input.get(k))? {
                changed.push(k.to_string());
            }
        }
        // 使わない方式の項目は残さない
        let method = auth.get("method").and_then(Item::as_str).unwrap_or("git-credential").to_string();
        let keep: &[&str] = match method.as_str() {
            "entra" => &["method", "cloud"],
            "sigv4" => &["method", "cloud", "role"],
            "token" => &["method", "env", "user"],
            _ => &["method"],
        };
        let drop: Vec<String> =
            auth.iter().map(|(k, _)| k.to_string()).filter(|k| !keep.contains(&k.as_str())).collect();
        for k in drop {
            auth.remove(&k);
        }
        if auth.is_empty() {
            doc.remove("auth");
        } else if let Some(t) = doc.get_mut("auth").and_then(Item::as_inline_table_mut) {
            // 1 行の表はコメントを持てないので、書式（空白）をそろえ直す
            t.fmt();
        }
    }
    Ok(changed)
}

fn forge_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "forge")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(format!("接続の ID {id:?} は使えません（英小文字・数字・-・_）")));
    }
    let path = forge_path(&p, id);
    if path.exists() || p.forges.contains_key(id) {
        return Err(Error::invalid(format!("接続 {id} は既にあります（forges/{id}.toml）")));
    }
    let kind = req(input, "kind")?;
    if !KINDS.contains(&kind) {
        return Err(Error::invalid(format!("種類 {kind} には対応していません（{}）", KINDS.join(" / "))));
    }
    let mut doc = DocumentMut::new();
    doc.insert("kind", value(kind));
    apply_forge(&mut doc, input)?;
    check_forge(&p, &doc)?;
    let text = format!("# git ホスティングとの接続（docs/design.md 5.2・6.3）\n{doc}");
    let commit = save(ctx, &p, &[(&path, Some(text))], &format!("dm: git ホスティングとの接続 {id} を追加"))?;
    Ok(json!({ "project": p.id(), "forge": id, "path": format!("forges/{id}.toml"), "commit": commit }))
}

fn forge_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "forge")?;
    if !p.forges.contains_key(id) {
        return Err(Error::not_found(format!("接続 {id} がありません（forges/{id}.toml）")));
    }
    let path = forge_path(&p, id);
    let mut doc = read_doc(&path)?;
    let changed = apply_forge(&mut doc, input)?;
    check_forge(&p, &doc)?;
    let commit =
        save(ctx, &p, &[(&path, Some(doc.to_string()))], &format!("dm: git ホスティングとの接続 {id} を変更"))?;
    Ok(json!({ "project": p.id(), "forge": id, "changed": changed, "commit": commit }))
}

/// 接続を使っているリポジトリ（`<system>/<repo>`）。ソース管理・デプロイ管理の両方。
fn forge_users(p: &Project, id: &str) -> Vec<String> {
    p.apps
        .iter()
        .flat_map(|a| {
            a.def.repos.iter().filter(|r| r.remotes.iter().any(|m| m.forge == id)).map(move |r| {
                let kind = if r.role == RepoRole::Deploy { "デプロイ管理" } else { "ソース管理" };
                format!("{}/{}（{kind}）", a.id, r.id)
            })
        })
        .collect()
}

fn forge_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "forge")?;
    let path = forge_path(&p, id);
    if !path.is_file() {
        return Err(Error::not_found(format!("接続 {id} がありません（forges/{id}.toml）")));
    }
    let users = forge_users(&p, id);
    if !users.is_empty() {
        return Err(Error::invalid(format!("接続 {id} は使われているため削除できません: {}", users.join("、"))));
    }
    fs::remove_file(&path).map_err(|e| Error::io_at(&path, e))?;
    let commit = commit(ctx, &p, &[&path], &format!("dm: git ホスティングとの接続 {id} を削除"))?;
    Ok(json!({ "project": p.id(), "forge": id, "deleted": true, "commit": commit }))
}

fn forge_test(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "forge")?;
    let f = p.forges.get(id).ok_or_else(|| Error::not_found(format!("接続 {id} がありません（forges/{id}.toml）")))?;
    let mut v =
        json!({ "project": p.id(), "forge": id, "kind": f.kind.as_str(), "credential": credential(ctx, &p, id, f) });
    if let Some(path) = opt(input, "path") {
        v["repository"] = probe(ctx, &p, id, f, path, None, None);
    }
    Ok(v)
}

/// API の資格情報を作れるか（作れた・使わない・作れない）。
pub(crate) fn credential(ctx: &Context, p: &Project, id: &str, f: &ForgeFile) -> Value {
    let method = auth::method(f);
    let local = f.kind == dm_core::model::ForgeKind::Generic
        && !f.base_url.as_deref().is_some_and(|b| b.starts_with("https://") || b.starts_with("http://"));
    if local {
        return json!({ "method": method, "state": "unused", "message": "手元のパス（資格情報は使いません）" });
    }
    match method.as_str() {
        "" | "none" => {
            json!({ "method": "none", "state": "unused", "message": "認証なし（公開リポジトリだけ読めます）" })
        }
        "ssh" => {
            json!({ "method": method, "state": "unused", "message": "git は SSH（あなたの鍵）。API は使いません" })
        }
        _ => match auth::forge_credential(ctx, p, id) {
            Ok(_) => json!({ "method": method, "state": "ok", "message": "資格情報を作れました" }),
            Err(e) => json!({ "method": method, "state": "error", "message": e.message }),
        },
    }
}

/// リポジトリを読めるか確かめる。git（ls-remote）と、対応するホスティングでは API（開いている PR）。
pub(crate) fn probe(
    ctx: &Context,
    p: &Project,
    forge_id: &str,
    f: &ForgeFile,
    path: &str,
    url: Option<&str>,
    branch: Option<&str>,
) -> Value {
    let def = RemoteDef {
        name: "origin".into(),
        forge: forge_id.into(),
        path: path.into(),
        url: url.map(str::to_string),
        primary: true,
    };
    let url = match dm_forge::remote_def_url(f, &def, &p.root) {
        Ok(u) => u,
        Err(e) => return json!({ "ok": false, "error": e.message }),
    };
    let mut tool = git_tool(ctx).with_timeout(Duration::from_secs(60));
    tool.extra_env.extend(auth::git_helper_env(p, forge_id));
    let config = auth::git_helper_config(ctx, p, forge_id);
    let mut v = json!({ "url": url });
    match dm_git::ls_remote_refs(&tool, &url, &config) {
        Ok(r) => {
            v["ok"] = json!(true);
            v["default_branch"] = json!(r.default_branch);
            v["branches"] = json!(r.branches.len());
            // 画面で選べるように、既定のブランチを先頭にして一部を返す
            let mut names = r.branches.clone();
            names.sort_by_key(|b| (Some(b) != r.default_branch.as_ref(), b.clone()));
            v["branch_names"] = json!(names.into_iter().take(50).collect::<Vec<_>>());
            v["tags"] = json!(r.tags.len());
            v["latest_tags"] = json!(r.tags.iter().rev().take(5).collect::<Vec<_>>());
            if let Some(b) = branch {
                v["branch"] = json!({ "name": b, "exists": r.branches.iter().any(|x| x == b) });
            }
        }
        Err(e) => {
            v["ok"] = json!(false);
            v["error"] = json!(e.message);
        }
    }
    v["pull_requests"] = if !forge_api::supports_observation(f.kind) {
        json!({ "supported": false, "message": format!("{} の PR の読み取りは画面の確認では未対応", f.kind.as_str()) })
    } else {
        let cred = match auth::method(f).as_str() {
            "" | "none" | "ssh" => None,
            _ => auth::forge_credential(ctx, p, forge_id).ok(),
        };
        match auth::forge_client(p, forge_id)
            .and_then(|http| forge_api::list_open_pull_requests(&http, f, path, cred.as_ref()))
        {
            Ok(list) => json!({ "supported": true, "open": list.len() }),
            Err(e) => json!({ "supported": true, "error": e.message }),
        }
    };
    v
}

// ---------------------------------------------------------------- ソース管理

fn system_file(a: &App) -> std::path::PathBuf {
    a.dir.join("system.toml")
}

fn source_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let id = req(input, "source")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(format!("リポジトリの ID {id:?} は使えません（英小文字・数字・-・_）")));
    }
    if a.def.repos.iter().any(|r| r.id == id) {
        return Err(Error::invalid(format!("システム {} には既にリポジトリ {id} があります", a.id)));
    }
    let forge = req(input, "forge")?;
    if !p.forges.contains_key(forge) {
        return Err(Error::invalid(format!("接続 {forge} がありません（forges/{forge}.toml）")));
    }
    let path = req(input, "path")?.trim().trim_matches('/');
    check_updater(input)?;

    // 新しい [[source]] の表を、最後の [[source]] の後ろ（無ければファイルの末尾）にテキストとして入れる。
    // 他の表やコメントの位置を動かさないため
    let mut t = DocumentMut::new();
    t.insert("id", value(id));
    for key in ["branch", "updater"] {
        set_text(t.as_table_mut(), key, input.get(key))?;
    }
    let mut remote = InlineTable::new();
    remote.insert("name", "origin".into());
    remote.insert("forge", forge.into());
    remote.insert("path", path.into());
    if let Some(u) = opt(input, "url") {
        remote.insert("url", u.trim().into());
    }
    remote.insert("primary", true.into());
    let mut arr = toml_edit::Array::new();
    arr.push_formatted(remote.into());
    t.insert("remotes", value(arr));
    let block = format!("[[source]]\n{t}");

    let file = system_file(a);
    let text = fs::read_to_string(&file).map_err(|e| Error::io_at(&file, e))?;
    let text = insert_source_block(&text, &block);
    let commit = save(ctx, &p, &[(&file, Some(text))], &format!("dm: システム {} のソース管理に {id} を連携", a.id))?;
    Ok(json!({ "project": p.id(), "system": a.id, "source": id, "commit": commit }))
}

/// `[[source]]` の塊を、最後の `[[source]]`（とその `[source.*]`）の後ろに入れる。無ければ末尾に。
fn insert_source_block(text: &str, block: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = |l: &str| {
        let t = l.trim_start();
        t.starts_with('[').then(|| t.trim_end().to_string())
    };
    let last_source = lines.iter().rposition(|l| header(l).as_deref() == Some("[[source]]"));
    let at = match last_source {
        None => lines.len(),
        Some(i) => {
            // 次の見出し（[source.*] 以外）の前。その見出しの直前のコメント・空行は次の表のものとみなす
            let mut end = lines.len();
            for (j, l) in lines.iter().enumerate().skip(i + 1) {
                if let Some(h) = header(l)
                    && !h.starts_with("[source.")
                {
                    end = j;
                    break;
                }
            }
            while end > i + 1 && (lines[end - 1].trim().is_empty() || lines[end - 1].trim_start().starts_with('#')) {
                end -= 1;
            }
            end
        }
    };
    let mut out = String::new();
    for l in &lines[..at] {
        out.push_str(l);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(block);
    let rest: String = lines[at..].concat();
    if !rest.is_empty() {
        if !rest.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(&rest);
    }
    out
}

fn check_updater(input: &Value) -> Result<()> {
    match opt(input, "updater") {
        None | Some("maven") => Ok(()),
        Some(u) => Err(Error::invalid(format!("更新アダプタ {u} には対応していません（maven）"))),
    }
}

/// system.toml の `[[source]]` のうち、ID が一致する表。
fn source_table<'a>(doc: &'a mut DocumentMut, id: &str) -> Option<&'a mut toml_edit::Table> {
    doc.get_mut("source")?.as_array_of_tables_mut()?.iter_mut().find(|t| t.get("id").and_then(Item::as_str) == Some(id))
}

fn source_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let id = req(input, "source")?;
    let repo = a
        .def
        .repos
        .iter()
        .find(|r| r.id == id && r.role == RepoRole::Source)
        .ok_or_else(|| Error::not_found(format!("システム {} のソース管理にリポジトリ {id} がありません", a.id)))?;
    if let Some(f) = opt(input, "forge")
        && !p.forges.contains_key(f)
    {
        return Err(Error::invalid(format!("接続 {f} がありません（forges/{f}.toml）")));
    }
    for key in ["forge", "path"] {
        if input.get(key).is_some_and(|v| v.as_str().is_some_and(|s| s.trim().is_empty())) {
            return Err(Error::invalid(format!("{key} は空にできません")));
        }
    }
    check_updater(input)?;
    let file = system_file(a);
    let mut doc = read_doc(&file)?;
    let t = source_table(&mut doc, id)
        .ok_or_else(|| Error::invalid(format!("system.toml に [[source]] id = {id:?} が見つかりません")))?;
    let mut changed = Vec::new();
    for key in ["branch", "updater"] {
        if set_text(t, key, input.get(key))? {
            changed.push(key.to_string());
        }
    }
    // 主のリモート（primary。無ければ先頭）を書き換える
    if ["forge", "path", "url"].iter().any(|k| input.get(*k).is_some()) {
        let idx = repo.remotes.iter().position(|m| m.primary).unwrap_or(0);
        let arr = t
            .get_mut("remotes")
            .and_then(Item::as_array_mut)
            .ok_or_else(|| Error::invalid(format!("[[source]] {id} の remotes は 1 行の配列で書いてください")))?;
        let remote = arr
            .get_mut(idx)
            .and_then(toml_edit::Value::as_inline_table_mut)
            .ok_or_else(|| Error::invalid(format!("[[source]] {id} にリモートがありません")))?;
        for key in ["forge", "path", "url"] {
            let v = input.get(key).map(|v| json!(v.as_str().unwrap_or_default().trim().trim_matches('/')));
            if set_text(remote, key, v.as_ref())? {
                changed.push(key.to_string());
            }
        }
        remote.fmt();
    }
    let commit =
        save(ctx, &p, &[(&file, Some(doc.to_string()))], &format!("dm: システム {} のソース {id} の連携を変更", a.id))?;
    Ok(json!({ "project": p.id(), "system": a.id, "source": id, "changed": changed, "commit": commit }))
}

/// ソースのリポジトリを参照しているもの（外せない理由）。
fn source_users(a: &App, id: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in a.def.lines.iter().filter(|l| l.repo == id) {
        v.push(format!("系列 {}", l.id));
    }
    for i in a.def.images.iter().filter(|i| i.repo == id) {
        v.push(format!("イメージ {}", i.id));
    }
    for (env, d) in &a.deploys {
        if d.git.as_ref().and_then(|g| g.source.as_deref()) == Some(id) {
            v.push(format!("デプロイ管理 {env}"));
        }
    }
    // 変更の記録（ChangeRequest）が参照している
    let changes = a.dir.join("changes");
    let n = fs::read_dir(&changes)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            fs::read_to_string(e.path())
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .is_some_and(|cr| cr["repo"] == id)
        })
        .count();
    if n > 0 {
        v.push(format!("変更の記録 {n} 件"));
    }
    v
}

fn source_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let id = req(input, "source")?;
    if !a.def.repos.iter().any(|r| r.id == id && r.role == RepoRole::Source) {
        return Err(Error::not_found(format!("システム {} のソース管理にリポジトリ {id} がありません", a.id)));
    }
    let users = source_users(a, id);
    if !users.is_empty() {
        return Err(Error::invalid(format!("リポジトリ {id} は参照されているため外せません: {}", users.join("、"))));
    }
    let file = system_file(a);
    let mut doc = read_doc(&file)?;
    let arr = doc.get_mut("source").and_then(Item::as_array_of_tables_mut).expect("[[source]]");
    let i = arr.iter().position(|t| t.get("id").and_then(Item::as_str) == Some(id)).expect("source");
    arr.remove(i);
    if arr.is_empty() {
        doc.remove("source");
    }
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(doc.to_string()))],
        &format!("dm: システム {} のソース管理から {id} を外す", a.id),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "source": id, "deleted": true, "commit": commit }))
}

fn source_test(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    // 保存済みのリポジトリか、保存前の値か
    let (forge_id, path, url, branch) = match (opt(input, "system"), opt(input, "source"), opt(input, "forge")) {
        (Some(s), Some(id), None) => {
            let a = p.app(s)?;
            let r =
                a.repo(id).ok_or_else(|| Error::not_found(format!("システム {s} にリポジトリ {id} がありません")))?;
            let m = r
                .remotes
                .iter()
                .find(|m| m.primary)
                .or(r.remotes.first())
                .ok_or_else(|| Error::invalid(format!("リポジトリ {id} にリモートがありません")))?;
            (
                m.forge.clone(),
                m.path.clone(),
                m.url.clone(),
                opt(input, "branch").map(str::to_string).or(r.branch.clone()),
            )
        }
        (_, _, Some(f)) => (
            f.to_string(),
            req(input, "path")?.trim().trim_matches('/').to_string(),
            opt(input, "url").map(str::to_string),
            opt(input, "branch").map(str::to_string),
        ),
        _ => return Err(Error::invalid("system と source か、forge と path を指定してください")),
    };
    let f = p.forges.get(&forge_id).ok_or_else(|| Error::invalid(format!("接続 {forge_id} がありません")))?;
    let mut v = probe(ctx, &p, &forge_id, f, &path, url.as_deref(), branch.as_deref());
    v["forge"] = json!(forge_id);
    v["path"] = json!(path);
    v["credential"] = credential(ctx, &p, &forge_id, f);
    Ok(v)
}
