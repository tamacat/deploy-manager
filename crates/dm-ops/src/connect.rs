//! 連携の設定（S3）: git ホスティングとの接続（`forges/<id>.toml`）と、システムのソース管理（`[[source]]`）。
//!
//! - 書き換えは setup と同じ（コメントを残す・読み直して検証・操作ごとに 1 コミット）。人だけの操作。
//! - 「確かめる」（`forge.test` / `source.test`）は読み取りだけ。`git ls-remote` でブランチとタグを読み、
//!   対応するホスティングでは API で開いている PR を読む。取得（clone）はしない。

use crate::auth;
use crate::ops::{git_tool, load, opt, req};
use crate::schema::{self, enumeration, object, string};
use crate::setup::{commit, insert_block, read_doc, save, set_text};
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
            summary: dm_core::text!("git ホスティングとの接続を追加する（forges/<id>.toml を作る）", "Add a git hosting connection (creates forges/<id>.toml)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || forge_fields_schema(true),
            handler: forge_create,
        },
        Op {
            name: "forge.update",
            summary: dm_core::text!("git ホスティングとの接続を変える（種類は変えられない。コメントは残す）", "Change a git hosting connection (the kind cannot be changed; comments are kept)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || forge_fields_schema(false),
            handler: forge_update,
        },
        Op {
            name: "forge.delete",
            summary: dm_core::text!("git ホスティングとの接続を削除する（使っているリポジトリがあれば削除しない）", "Delete a git hosting connection (not deleted if repositories use it)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || object(vec![schema::project(), string("forge", dm_core::text!("接続の ID", "Connection ID").get(), true)]),
            handler: forge_delete,
        },
        Op {
            name: "forge.test",
            summary: dm_core::text!("git ホスティングとの接続を確かめる（資格情報を作れるか。path を指定すればそのリポジトリを読めるか）", "Check a git hosting connection (whether credentials can be obtained; with path, whether that repository can be read)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("forge", dm_core::text!("接続の ID", "Connection ID").get(), true),
                    string("path", dm_core::text!("読んでみるリポジトリのパス", "Path of a repository to try reading").get(), false),
                ])
            },
            handler: forge_test,
        },
        Op {
            name: "source.create",
            summary: dm_core::text!("システムのソース管理にリポジトリを連携する（system.toml に [[source]] を足す）", "Link a repository to the source control of a system (adds [[source]] to system.toml)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || source_fields_schema(true),
            handler: source_create,
        },
        Op {
            name: "source.update",
            summary: dm_core::text!("ソース管理のリポジトリの連携を変える（主のリモート・ブランチ・更新アダプタ・スキャンから外すパス。コメントは残す）", "Change a source repository link (primary remote, branch, update adapter, paths excluded from scans; comments are kept)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || source_fields_schema(false),
            handler: source_update,
        },
        Op {
            name: "source.delete",
            summary: dm_core::text!("ソース管理のリポジトリの連携を外す（系列・イメージ・反映先・変更の記録が参照していれば外さない）", "Unlink a source repository (not unlinked if lines, images, deploy targets or change records refer to it)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string("source", dm_core::text!("ソースのリポジトリの ID", "Source repository ID").get(), true),
                ])
            },
            handler: source_delete,
        },
        Op {
            name: "source.test",
            summary: dm_core::text!("ソースのリポジトリを読めるか確かめる（既定のブランチ・ブランチ・タグ・開いている PR）。保存前の値（forge・path・url）でも確かめられる", "Check that a source repository can be read (default branch, branches, tags, open PRs). Unsaved values (forge, path, url) can also be checked").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID（保存済みのリポジトリを確かめるとき）", "System ID (when checking a saved repository)").get(), false),
                    string("source", dm_core::text!("ソースのリポジトリの ID（保存済みのリポジトリを確かめるとき）", "Source repository ID (when checking a saved repository)").get(), false),
                    string("forge", dm_core::text!("git ホスティングとの接続の ID（保存前の値で確かめるとき）", "Git hosting connection ID (when checking unsaved values)").get(), false),
                    string("path", dm_core::text!("ホスティング内のパス（保存前の値で確かめるとき）", "Path on the host (when checking unsaved values)").get(), false),
                    string("url", dm_core::text!("clone に使う URL（保存前の値で確かめるとき）", "URL used for cloning (when checking unsaved values)").get(), false),
                    string("branch", dm_core::text!("あるか確かめるブランチ", "Branch to check for").get(), false),
                ])
            },
            handler: source_test,
        },
    ]
}

fn forge_fields_schema(create: bool) -> Value {
    let mut v = vec![
        schema::project(),
        string(
            "forge",
            dm_core::text!("接続の ID（英小文字・数字・-・_）", "Connection ID (lowercase letters, digits, -, _)")
                .get(),
            true,
        ),
    ];
    if create {
        v.push(enumeration("kind", dm_core::text!("種類", "Kind").get(), &KINDS, true));
    }
    v.extend([
        string("description", dm_core::text!("説明（空で消す）", "Description (empty to remove)").get(), false),
        string(
            "base_url",
            dm_core::text!(
                "接続先の URL（GitLab・Gitea・Azure DevOps では必須。空で消す）",
                "URL of the host (required for GitLab, Gitea and Azure DevOps; empty to remove)"
            )
            .get(),
            false,
        ),
        string(
            "region",
            dm_core::text!("リージョン（CodeCommit。空で消す）", "Region (CodeCommit; empty to remove)").get(),
            false,
        ),
        string(
            "api_url",
            dm_core::text!(
                "REST API の URL（GitHub Enterprise Server など。空で消す）",
                "REST API URL (GitHub Enterprise Server, etc.; empty to remove)"
            )
            .get(),
            false,
        ),
        enumeration("auth_method", dm_core::text!("認証の方法", "Authentication method").get(), &METHODS, false),
        string(
            "auth_cloud",
            dm_core::text!(
                "認証に使うクラウドの ID（entra・sigv4。空で消す）",
                "ID of the cloud used for authentication (entra, sigv4; empty to remove)"
            )
            .get(),
            false,
        ),
        string(
            "auth_env",
            dm_core::text!(
                "トークンを入れた環境変数の名前（token。空で消す）",
                "Name of the environment variable holding the token (token; empty to remove)"
            )
            .get(),
            false,
        ),
        string(
            "auth_role",
            dm_core::text!("引き受ける IAM ロール（sigv4。空で消す）", "IAM role to assume (sigv4; empty to remove)")
                .get(),
            false,
        ),
    ]);
    object(v)
}

fn source_fields_schema(create: bool) -> Value {
    object(vec![
        schema::project(),
        string("system", dm_core::text!("システム ID", "System ID").get(), true),
        string("source", dm_core::text!("ソースのリポジトリの ID（英小文字・数字・-・_）", "Source repository ID (lowercase letters, digits, -, _)").get(), true),
        string("forge", dm_core::text!("git ホスティングとの接続の ID", "Git hosting connection ID").get(), create),
        string("path", dm_core::text!("ホスティング内のパス（例: tamacat/tamacat-httpd）", "Path on the host (e.g. tamacat/tamacat-httpd)").get(), create),
        string("url", dm_core::text!("clone に使う URL（省略時は接続とパスから作る。SSH の URL など。空で消す）", "URL used for cloning (defaults to one built from the connection and path; e.g. an SSH URL; empty to remove)").get(), false),
        string("branch", dm_core::text!("既定のブランチ（省略時はリモートの既定のブランチ。空で消す）", "Default branch (defaults to the remote's default branch; empty to remove)").get(), false),
        string("updater", dm_core::text!("更新アダプタ（maven。空で消す）", "Update adapter (maven; empty to remove)").get(), false),
        string(
            "jdk",
            dm_core::text!("更新の提案でビルドに使う JDK のメジャー版（例: 21。系列に JDK が無いときに使う。空で消す）", "Major version of the JDK used for builds when proposing updates (e.g. 21; used when the line has no JDK; empty to remove)").get(),
            false,
        ),
        string(
            "scan_exclude",
            dm_core::text!("スキャンから外すパス（改行かカンマで区切る。* を使える。ディレクトリならその下すべて。空で消す）", "Paths excluded from scans (separated by newlines or commas; * allowed; a directory excludes everything under it; empty to remove)").get(),
            false,
        ),
        string(
            "go_target",
            dm_core::text!("Go のビルドの対象（GOOS/GOARCH。改行かカンマで区切って複数書ける。既定 linux/amd64。go.mod の依存のうち、どれかの対象でバイナリに入るものを確かめる。空で消す）", "Go build targets (GOOS/GOARCH; several separated by newlines or commas; default linux/amd64; used to check which go.mod dependencies go into the binary for any target; empty to remove)").get(),
            false,
        ),
        string(
            "go_tags",
            dm_core::text!("Go のビルドタグ（go build -tags に渡すもの。改行かカンマで区切る。空で消す）", "Go build tags (passed to go build -tags; separated by newlines or commas; empty to remove)").get(),
            false,
        ),
        string(
            "go_packages",
            dm_core::text!("Go のビルドする main パッケージ（go.mod からの相対パス。改行かカンマで区切る。例 ./cmd/zabbix_agent2。空ならすべての main パッケージ）", "Go main packages that are built (relative to go.mod; separated by newlines or commas; e.g. ./cmd/zabbix_agent2; empty for every main package)").get(),
            false,
        ),
    ])
}

/// 改行・カンマ区切りの文字列を項目に分ける
fn split_list(key: &str, v: &Value) -> Result<Vec<String>> {
    let text =
        v.as_str().ok_or_else(|| Error::invalid(dm_core::tr!("{key} は文字列です", "{key} must be a string")))?;
    Ok(text.split(['\n', ',']).map(|s| s.trim().replace('\\', "/")).filter(|s| !s.is_empty()).collect())
}

/// 配列を書く（空なら消す）。変えたら true。前の値が文字列 1 つでも比べる
fn write_list(t: &mut dyn toml_edit::TableLike, key: &str, items: &[String]) -> bool {
    let before: Vec<String> = match t.get(key) {
        Some(i) if i.as_str().is_some() => i.as_str().map(|s| vec![s.to_string()]).unwrap_or_default(),
        Some(i) => {
            i.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
        }
        None => Vec::new(),
    };
    if before == items {
        return false;
    }
    if items.is_empty() {
        t.remove(key);
    } else {
        let mut arr = toml_edit::Array::new();
        for i in items {
            arr.push(i.as_str());
        }
        t.insert(key, value(arr));
    }
    true
}

/// `go_target` を書く（GOOS/GOARCH の並び。空なら消す）。変えたら true
fn set_go_target(t: &mut dyn toml_edit::TableLike, v: Option<&Value>) -> Result<bool> {
    let Some(v) = v else { return Ok(false) };
    let mut items: Vec<String> = Vec::new();
    for s in split_list("go_target", v)? {
        if dm_scan::golang::parse_target(&s).is_none() {
            return Err(Error::invalid(dm_core::tr!(
                "Go のビルドの対象 {s:?} は使えません（GOOS/GOARCH の形。例 linux/amd64）",
                "Go build target {s:?} cannot be used (GOOS/GOARCH, e.g. linux/amd64)"
            )));
        }
        if !items.contains(&s) {
            items.push(s);
        }
    }
    Ok(write_list(t, "go_target", &items))
}

/// `go_tags` を書く（空なら消す）。変えたら true
fn set_go_tags(t: &mut dyn toml_edit::TableLike, v: Option<&Value>) -> Result<bool> {
    let Some(v) = v else { return Ok(false) };
    let items = split_list("go_tags", v)?;
    if let Some(bad) =
        items.iter().find(|s| !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
    {
        return Err(Error::invalid(dm_core::tr!(
            "Go のビルドタグ {bad:?} は使えません",
            "Go build tag {bad:?} cannot be used"
        )));
    }
    Ok(write_list(t, "go_tags", &items))
}

/// `go_packages` を書く（`./` で始まる相対パスにそろえる。空なら消す）。変えたら true
fn set_go_packages(t: &mut dyn toml_edit::TableLike, v: Option<&Value>) -> Result<bool> {
    let Some(v) = v else { return Ok(false) };
    let mut items = Vec::new();
    for raw in split_list("go_packages", v)? {
        let rel = raw.trim_start_matches("./").trim_end_matches('/');
        if raw.starts_with('/') || rel.split('/').any(|seg| seg == "..") || rel.contains(char::is_whitespace) {
            return Err(Error::invalid(dm_core::tr!(
                "Go のパッケージ {raw} は使えません（go.mod からの相対パスで書いてください。例 ./cmd/app）",
                "Go package {raw} cannot be used (write a path relative to go.mod, e.g. ./cmd/app)"
            )));
        }
        items.push(if rel.is_empty() || rel == "." { ".".to_string() } else { format!("./{rel}") });
    }
    Ok(write_list(t, "go_packages", &items))
}

/// `scan_exclude` を書く（改行・カンマ区切りの文字列 → 配列。空なら消す）。変えたら true
fn set_scan_exclude(t: &mut dyn toml_edit::TableLike, v: Option<&Value>) -> Result<bool> {
    let Some(v) = v else { return Ok(false) };
    let items: Vec<String> = split_list("scan_exclude", v)?
        .into_iter()
        .map(|s| s.trim_start_matches("./").trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(bad) = items.iter().find(|s| s.starts_with('/') || s.split('/').any(|seg| seg == "..")) {
        return Err(Error::invalid(dm_core::tr!(
            "スキャンから外すパス {bad} は使えません（リポジトリからの相対パスで書いてください）",
            "Excluded path {bad} cannot be used (write a path relative to the repository)"
        )));
    }
    Ok(write_list(t, "scan_exclude", &items))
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
            return Err(Error::invalid(dm_core::tr!(
                "{kind} では base_url（接続先の URL）が必要です",
                "{kind} requires base_url (the URL of the host)"
            )));
        }
        "codecommit" if s("region").is_none() => {
            return Err(Error::invalid(
                dm_core::text!("codecommit では region（リージョン）が必要です", "codecommit requires region").get(),
            ));
        }
        _ => {}
    }
    let a = |k: &str| doc.get("auth").and_then(|t| t.get(k)).and_then(Item::as_str).map(str::to_string);
    // 書かなければ git の資格情報ヘルパー（auth::method と同じ）
    let method = a("method").unwrap_or_else(|| "git-credential".into());
    let need = |k: &str, what: &str| -> Result<String> {
        a(k).ok_or_else(|| {
            Error::invalid(dm_core::tr!(
                "認証の方法 {method} では {what}（auth_{k}）が必要です",
                "Authentication method {method} requires {what} (auth_{k})"
            ))
        })
    };
    match method.as_str() {
        "entra" | "sigv4" => {
            let cloud = need("cloud", dm_core::text!("クラウドの ID", "the cloud ID").get())?;
            if !p.clouds.contains_key(&cloud) {
                return Err(Error::invalid(dm_core::tr!(
                    "クラウド {cloud} がありません（clouds/{cloud}.toml）",
                    "Cloud {cloud} does not exist (clouds/{cloud}.toml)"
                )));
            }
        }
        "token" => {
            need(
                "env",
                dm_core::text!(
                    "トークンを入れた環境変数の名前",
                    "the name of the environment variable holding the token"
                )
                .get(),
            )?;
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
        return Err(Error::invalid(dm_core::tr!(
            "接続の ID {id:?} は使えません（英小文字・数字・-・_）",
            "Connection ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    let path = forge_path(&p, id);
    if path.exists() || p.forges.contains_key(id) {
        return Err(Error::invalid(dm_core::tr!(
            "接続 {id} は既にあります（forges/{id}.toml）",
            "Connection {id} already exists (forges/{id}.toml)"
        )));
    }
    let kind = req(input, "kind")?;
    if !KINDS.contains(&kind) {
        return Err(Error::invalid(dm_core::tr!(
            "種類 {kind} には対応していません（{}）",
            "Kind {kind} is not supported ({})",
            KINDS.join(" / ")
        )));
    }
    let mut doc = DocumentMut::new();
    doc.insert("kind", value(kind));
    apply_forge(&mut doc, input)?;
    check_forge(&p, &doc)?;
    let text = dm_core::tr!(
        "# git ホスティングとの接続（docs/design.md 5.2・6.3）\n{doc}",
        "# Git hosting connection (docs/design.md 5.2, 6.3)\n{doc}"
    );
    let commit = save(
        ctx,
        &p,
        &[(&path, Some(text))],
        &dm_core::tr!("dm: git ホスティングとの接続 {id} を追加", "dm: add git hosting connection {id}"),
    )?;
    Ok(json!({ "project": p.id(), "forge": id, "path": format!("forges/{id}.toml"), "commit": commit }))
}

fn forge_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "forge")?;
    if !p.forges.contains_key(id) {
        return Err(Error::not_found(dm_core::tr!(
            "接続 {id} がありません（forges/{id}.toml）",
            "Connection {id} does not exist (forges/{id}.toml)"
        )));
    }
    let path = forge_path(&p, id);
    let mut doc = read_doc(&path)?;
    let changed = apply_forge(&mut doc, input)?;
    check_forge(&p, &doc)?;
    let commit = save(
        ctx,
        &p,
        &[(&path, Some(doc.to_string()))],
        &dm_core::tr!("dm: git ホスティングとの接続 {id} を変更", "dm: update git hosting connection {id}"),
    )?;
    Ok(json!({ "project": p.id(), "forge": id, "changed": changed, "commit": commit }))
}

/// 接続を使っているリポジトリ（`<system>/<repo>`）。ソース管理・デプロイ管理の両方。
fn forge_users(p: &Project, id: &str) -> Vec<String> {
    p.apps
        .iter()
        .flat_map(|a| {
            a.def.repos.iter().filter(|r| r.remotes.iter().any(|m| m.forge == id)).map(move |r| {
                let kind = if r.role == RepoRole::Deploy {
                    dm_core::text!("デプロイ管理", "deployment").get()
                } else {
                    dm_core::text!("ソース管理", "source control").get()
                };
                dm_core::tr!("{}/{}（{kind}）", "{}/{} ({kind})", a.id, r.id)
            })
        })
        .collect()
}

fn forge_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "forge")?;
    let path = forge_path(&p, id);
    if !path.is_file() {
        return Err(Error::not_found(dm_core::tr!(
            "接続 {id} がありません（forges/{id}.toml）",
            "Connection {id} does not exist (forges/{id}.toml)"
        )));
    }
    let users = forge_users(&p, id);
    if !users.is_empty() {
        return Err(Error::invalid(dm_core::tr!(
            "接続 {id} は使われているため削除できません: {}",
            "Connection {id} is in use and cannot be deleted: {}",
            users.join(dm_core::text!("、", ",").get())
        )));
    }
    fs::remove_file(&path).map_err(|e| Error::io_at(&path, e))?;
    let commit = commit(
        ctx,
        &p,
        &[&path],
        &dm_core::tr!("dm: git ホスティングとの接続 {id} を削除", "dm: delete git hosting connection {id}"),
    )?;
    Ok(json!({ "project": p.id(), "forge": id, "deleted": true, "commit": commit }))
}

fn forge_test(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "forge")?;
    let f = p.forges.get(id).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "接続 {id} がありません（forges/{id}.toml）",
            "Connection {id} does not exist (forges/{id}.toml)"
        ))
    })?;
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
        return json!({ "method": method, "state": "unused", "message": dm_core::text!("手元のパス（資格情報は使いません）", "Local path (no credentials are used)").get() });
    }
    match method.as_str() {
        "" | "none" => {
            json!({ "method": "none", "state": "unused", "message": dm_core::text!("認証なし（公開リポジトリだけ読めます）", "No authentication (only public repositories can be read)").get() })
        }
        "ssh" => {
            json!({ "method": method, "state": "unused", "message": dm_core::text!("git は SSH（あなたの鍵）。API は使いません", "git uses SSH (your key). The API is not used").get() })
        }
        _ => match auth::forge_credential(ctx, p, id) {
            Ok(_) => {
                json!({ "method": method, "state": "ok", "message": dm_core::text!("資格情報を作れました", "Credentials obtained").get() })
            }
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
        json!({ "supported": false, "message": dm_core::tr!("{} の PR の読み取りは画面の確認では未対応", "Reading PRs of {} is not supported in the screen check", f.kind.as_str()) })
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
        return Err(Error::invalid(dm_core::tr!(
            "リポジトリの ID {id:?} は使えません（英小文字・数字・-・_）",
            "Repository ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    if a.def.repos.iter().any(|r| r.id == id) {
        return Err(Error::invalid(dm_core::tr!(
            "システム {} には既にリポジトリ {id} があります",
            "System {} already has repository {id}",
            a.id
        )));
    }
    let forge = req(input, "forge")?;
    if !p.forges.contains_key(forge) {
        return Err(Error::invalid(dm_core::tr!(
            "接続 {forge} がありません（forges/{forge}.toml）",
            "Connection {forge} does not exist (forges/{forge}.toml)"
        )));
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
    crate::lines::set_jdk(t.as_table_mut(), input.get("jdk"))?;
    set_scan_exclude(t.as_table_mut(), input.get("scan_exclude"))?;
    set_go_target(t.as_table_mut(), input.get("go_target"))?;
    set_go_tags(t.as_table_mut(), input.get("go_tags"))?;
    set_go_packages(t.as_table_mut(), input.get("go_packages"))?;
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
    let text = insert_block(&text, &block, "source", None);
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(text))],
        &dm_core::tr!(
            "dm: システム {} のソース管理に {id} を連携",
            "dm: link {id} to the source control of system {}",
            a.id
        ),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "source": id, "commit": commit }))
}

fn check_updater(input: &Value) -> Result<()> {
    match opt(input, "updater") {
        None | Some("maven") => Ok(()),
        Some(u) => Err(Error::invalid(dm_core::tr!(
            "更新アダプタ {u} には対応していません（maven）",
            "Update adapter {u} is not supported (maven)"
        ))),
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
    let repo = a.def.repos.iter().find(|r| r.id == id && r.role == RepoRole::Source).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "システム {} のソース管理にリポジトリ {id} がありません",
            "The source control of system {} has no repository {id}",
            a.id
        ))
    })?;
    if let Some(f) = opt(input, "forge")
        && !p.forges.contains_key(f)
    {
        return Err(Error::invalid(dm_core::tr!(
            "接続 {f} がありません（forges/{f}.toml）",
            "Connection {f} does not exist (forges/{f}.toml)"
        )));
    }
    for key in ["forge", "path"] {
        if input.get(key).is_some_and(|v| v.as_str().is_some_and(|s| s.trim().is_empty())) {
            return Err(Error::invalid(dm_core::tr!("{key} は空にできません", "{key} cannot be empty")));
        }
    }
    check_updater(input)?;
    let file = system_file(a);
    let mut doc = read_doc(&file)?;
    let t = source_table(&mut doc, id).ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "system.toml に [[source]] id = {id:?} が見つかりません",
            "[[source]] id = {id:?} not found in system.toml"
        ))
    })?;
    let mut changed = Vec::new();
    for key in ["branch", "updater"] {
        if set_text(t, key, input.get(key))? {
            changed.push(key.to_string());
        }
    }
    if crate::lines::set_jdk(t, input.get("jdk"))? {
        changed.push("jdk".to_string());
    }
    if set_scan_exclude(t, input.get("scan_exclude"))? {
        changed.push("scan_exclude".to_string());
    }
    if set_go_target(t, input.get("go_target"))? {
        changed.push("go_target".to_string());
    }
    if set_go_tags(t, input.get("go_tags"))? {
        changed.push("go_tags".to_string());
    }
    if set_go_packages(t, input.get("go_packages"))? {
        changed.push("go_packages".to_string());
    }
    // 主のリモート（primary。無ければ先頭）を書き換える
    if ["forge", "path", "url"].iter().any(|k| input.get(*k).is_some()) {
        let idx = repo.remotes.iter().position(|m| m.primary).unwrap_or(0);
        let arr = t.get_mut("remotes").and_then(Item::as_array_mut).ok_or_else(|| {
            Error::invalid(dm_core::tr!(
                "[[source]] {id} の remotes は 1 行の配列で書いてください",
                "Write remotes of [[source]] {id} as a single-line array"
            ))
        })?;
        let remote = arr.get_mut(idx).and_then(toml_edit::Value::as_inline_table_mut).ok_or_else(|| {
            Error::invalid(dm_core::tr!("[[source]] {id} にリモートがありません", "[[source]] {id} has no remote"))
        })?;
        for key in ["forge", "path", "url"] {
            let v = input.get(key).map(|v| json!(v.as_str().unwrap_or_default().trim().trim_matches('/')));
            if set_text(remote, key, v.as_ref())? {
                changed.push(key.to_string());
            }
        }
        remote.fmt();
    }
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(doc.to_string()))],
        &dm_core::tr!("dm: システム {} のソース {id} の連携を変更", "dm: update source {id} of system {}", a.id),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "source": id, "changed": changed, "commit": commit }))
}

/// ソースのリポジトリを参照しているもの（外せない理由）。
fn source_users(a: &App, id: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in a.def.lines.iter().filter(|l| l.repo == id) {
        v.push(dm_core::tr!("系列 {}", "line {}", l.id));
    }
    for i in a.def.images.iter().filter(|i| i.repo == id) {
        v.push(dm_core::tr!("イメージ {}", "image {}", i.id));
    }
    for (env, d) in &a.deploys {
        if d.git.as_ref().and_then(|g| g.source.as_deref()) == Some(id) {
            v.push(dm_core::tr!("デプロイ管理 {env}", "deployment {env}"));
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
        v.push(dm_core::tr!("変更の記録 {n} 件", "{n} change records"));
    }
    v
}

fn source_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let id = req(input, "source")?;
    if !a.def.repos.iter().any(|r| r.id == id && r.role == RepoRole::Source) {
        return Err(Error::not_found(dm_core::tr!(
            "システム {} のソース管理にリポジトリ {id} がありません",
            "The source control of system {} has no repository {id}",
            a.id
        )));
    }
    let users = source_users(a, id);
    if !users.is_empty() {
        return Err(Error::invalid(dm_core::tr!(
            "リポジトリ {id} は参照されているため外せません: {}",
            "Repository {id} is referenced and cannot be unlinked: {}",
            users.join(dm_core::text!("、", ",").get())
        )));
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
        &dm_core::tr!(
            "dm: システム {} のソース管理から {id} を外す",
            "dm: unlink {id} from the source control of system {}",
            a.id
        ),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "source": id, "deleted": true, "commit": commit }))
}

fn source_test(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    // 保存済みのリポジトリか、保存前の値か
    let (forge_id, path, url, branch) = match (opt(input, "system"), opt(input, "source"), opt(input, "forge")) {
        (Some(s), Some(id), None) => {
            let a = p.app(s)?;
            let r = a.repo(id).ok_or_else(|| {
                Error::not_found(dm_core::tr!(
                    "システム {s} にリポジトリ {id} がありません",
                    "System {s} has no repository {id}"
                ))
            })?;
            let m = r.remotes.iter().find(|m| m.primary).or(r.remotes.first()).ok_or_else(|| {
                Error::invalid(dm_core::tr!("リポジトリ {id} にリモートがありません", "Repository {id} has no remote"))
            })?;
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
        _ => {
            return Err(Error::invalid(
                dm_core::text!(
                    "system と source か、forge と path を指定してください",
                    "Specify system and source, or forge and path"
                )
                .get(),
            ));
        }
    };
    let f = p.forges.get(&forge_id).ok_or_else(|| {
        Error::invalid(dm_core::tr!("接続 {forge_id} がありません", "Connection {forge_id} does not exist"))
    })?;
    let mut v = probe(ctx, &p, &forge_id, f, &path, url.as_deref(), branch.as_deref());
    v["forge"] = json!(forge_id);
    v["path"] = json!(path);
    v["credential"] = credential(ctx, &p, &forge_id, f);
    Ok(v)
}
