//! 成果物の置き場の設定（S5）: コンテナレジストリ（`registries/<id>.toml`）と Maven の置き場（`channels/<id>.toml`）。
//!
//! - 書き換えは setup と同じ（コメントを残す・読み直して検証・操作ごとに 1 コミット）。人だけの操作。
//! - `registry.test` / `channel.test` は読み取りだけ（レジストリのタグの一覧、`maven-metadata.xml` の版）。

use crate::auth;
use crate::inventory::fetch_maven;
use crate::ops::{load, opt, req};
use crate::schema::{self, enumeration, object, string};
use crate::setup::{commit, read_doc, remove_key, save, set_text};
use crate::{Access, Context, Op};
use dm_core::model::ArtifactKind;
use dm_core::project::Project;
use dm_core::{Error, Result};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use toml_edit::{Array, DocumentMut, InlineTable, Item, value};

const REGISTRY_METHODS: [&str; 4] = ["none", "token", "ecr", "acr"];

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "registry.create",
            summary: dm_core::text!("コンテナレジストリとの接続を追加する（registries/<id>.toml を作る）", "Add a container registry connection (creates registries/<id>.toml)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || registry_schema(true),
            handler: registry_create,
        },
        Op {
            name: "registry.update",
            summary: dm_core::text!("コンテナレジストリとの接続を変える（コメントは残す）", "Change a container registry connection (comments are kept)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || registry_schema(false),
            handler: registry_update,
        },
        Op {
            name: "registry.delete",
            summary: dm_core::text!("コンテナレジストリとの接続を削除する（使っている成果物・イメージがあれば削除しない）", "Delete a container registry connection (not deleted if artifacts or images use it)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || object(vec![schema::project(), string("registry", dm_core::text!("レジストリの ID", "Registry ID").get(), true)]),
            handler: registry_delete,
        },
        Op {
            name: "registry.test",
            summary: dm_core::text!("コンテナレジストリとの接続を確かめる（資格情報を作れるか。repository を指定すればタグを読めるか）", "Check a container registry connection (whether credentials can be obtained; with repository, whether tags can be read)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("registry", dm_core::text!("レジストリの ID", "Registry ID").get(), true),
                    string("repository", dm_core::text!("読んでみるリポジトリ（例: tamacat/tamacat-httpd）", "Repository to try reading (e.g. tamacat/tamacat-httpd)").get(), false),
                ])
            },
            handler: registry_test,
        },
        Op {
            name: "channel.create",
            summary: dm_core::text!("Maven の置き場を追加する（channels/<id>.toml を作る）", "Add a Maven repository (creates channels/<id>.toml)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || channel_schema(true),
            handler: channel_create,
        },
        Op {
            name: "channel.update",
            summary: dm_core::text!("Maven の置き場を変える（コメントは残す）", "Change a Maven repository (comments are kept)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || channel_schema(false),
            handler: channel_update,
        },
        Op {
            name: "channel.delete",
            summary: dm_core::text!("Maven の置き場を削除する（使っている成果物があれば削除しない）", "Delete a Maven repository (not deleted if artifacts use it)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || object(vec![schema::project(), string("channel", dm_core::text!("置き場の ID", "Repository ID").get(), true)]),
            handler: channel_delete,
        },
        Op {
            name: "channel.test",
            summary: dm_core::text!("Maven の置き場を確かめる（coordinates を指定すれば maven-metadata.xml の版を読めるか）", "Check a Maven repository (with coordinates, whether the versions in maven-metadata.xml can be read)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("channel", dm_core::text!("置き場の ID", "Repository ID").get(), true),
                    string("coordinates", dm_core::text!("読んでみる成果物（groupId:artifactId）", "Artifact to try reading (groupId:artifactId)").get(), false),
                ])
            },
            handler: channel_test,
        },
    ]
}

fn registry_schema(create: bool) -> Value {
    let id = string(
        "registry",
        dm_core::text!("レジストリの ID（英小文字・数字・-・_）", "Registry ID (lowercase letters, digits, -, _)")
            .get(),
        true,
    );
    let mut v = vec![schema::project(), id];
    v.push(string(
        "url",
        dm_core::text!("レジストリの URL（https://<ホスト>）", "Registry URL (https://<host>)").get(),
        create,
    ));
    v.extend([
        string("description", dm_core::text!("説明（空で消す）", "Description (empty to remove)").get(), false),
        string(
            "token_hosts",
            dm_core::text!(
                "トークンサービスのホストをカンマ区切りで（Docker Hub は auth.docker.io）",
                "Token service hosts, comma-separated (auth.docker.io for Docker Hub)"
            )
            .get(),
            false,
        ),
        string(
            "blob_hosts",
            dm_core::text!(
                "blob の取得のリダイレクト先をカンマ区切りで（Docker Hub は *.docker.com）",
                "Redirect hosts for blob downloads, comma-separated (*.docker.com for Docker Hub)"
            )
            .get(),
            false,
        ),
        enumeration(
            "auth_method",
            dm_core::text!("認証の方法", "Authentication method").get(),
            &REGISTRY_METHODS,
            false,
        ),
        string(
            "auth_cloud",
            dm_core::text!(
                "ecr / acr: サインインに使うクラウド（clouds/<id>.toml）",
                "ecr / acr: cloud used for sign-in (clouds/<id>.toml)"
            )
            .get(),
            false,
        ),
        string("auth_role", dm_core::text!("ecr: 引き受ける IAM ロール", "ecr: IAM role to assume").get(), false),
        string(
            "auth_region",
            dm_core::text!(
                "ecr: リージョン（省略時はクラウドの region）",
                "ecr: region (defaults to the cloud's region)"
            )
            .get(),
            false,
        ),
        string(
            "auth_env",
            dm_core::text!(
                "token: トークンを入れた環境変数の名前",
                "token: name of the environment variable holding the token"
            )
            .get(),
            false,
        ),
        string(
            "auth_user",
            dm_core::text!("token: ユーザー名（省略時は token）", "token: user name (default: token)").get(),
            false,
        ),
    ]);
    object(v)
}

fn channel_schema(create: bool) -> Value {
    object(vec![
        schema::project(),
        string(
            "channel",
            dm_core::text!("置き場の ID（英小文字・数字・-・_）", "Repository ID (lowercase letters, digits, -, _)")
                .get(),
            true,
        ),
        string(
            "url",
            dm_core::text!(
                "Maven リポジトリの URL（例: https://repo1.maven.org/maven2/）",
                "Maven repository URL (e.g. https://repo1.maven.org/maven2/)"
            )
            .get(),
            create,
        ),
        string("description", dm_core::text!("説明（空で消す）", "Description (empty to remove)").get(), false),
    ])
}

fn list_input(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_str).map(|s| s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
}

fn set_list(doc: &mut DocumentMut, key: &str, list: Option<Vec<String>>) -> bool {
    let Some(list) = list else { return false };
    let before = doc.get(key).map(|v| v.to_string());
    if list.is_empty() {
        remove_key(doc.as_table_mut(), key);
    } else {
        let arr = Array::from_iter(list.iter().map(String::as_str));
        match doc.get_mut(key).and_then(Item::as_value_mut) {
            Some(v) => {
                let decor = v.decor().clone();
                *v = arr.into();
                *v.decor_mut() = decor;
            }
            None => doc[key] = value(arr),
        }
    }
    doc.get(key).map(|v| v.to_string()) != before
}

fn check_url(doc: &DocumentMut) -> Result<()> {
    let url = doc.get("url").and_then(Item::as_str).unwrap_or_default();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(Error::invalid(dm_core::tr!(
            "url {url:?} は https:// で始まる URL にしてください",
            "url {url:?} must start with https://"
        )));
    }
    Ok(())
}

/// 置き場を使っている成果物（`<system>/<line>/<artifact>`）とイメージ。
fn store_users(p: &Project, kind: ArtifactKind, id: &str) -> Vec<String> {
    let mut v = Vec::new();
    for a in &p.apps {
        for l in &a.lines {
            for art in &l.artifacts {
                let uses = match kind {
                    ArtifactKind::Maven => art.channel.as_deref() == Some(id),
                    ArtifactKind::Image => art.registry.as_deref() == Some(id),
                };
                if uses {
                    v.push(dm_core::tr!("{}/{}/{}（成果物）", "{}/{}/{} (artifact)", a.id, l.id, art.id));
                }
            }
        }
        if kind == ArtifactKind::Image {
            for img in a.def.images.iter().filter(|i| i.registry == id) {
                v.push(dm_core::tr!("{}/{}（イメージ）", "{}/{} (image)", a.id, img.id));
            }
        }
    }
    v
}

// ---------------------------------------------------------------- レジストリ

fn registry_path(p: &Project, id: &str) -> PathBuf {
    p.root.join("registries").join(format!("{id}.toml"))
}

fn apply_registry(p: &Project, doc: &mut DocumentMut, input: &Value) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for key in ["description", "url"] {
        if set_text(doc.as_table_mut(), key, input.get(key))? {
            changed.push(key.to_string());
        }
    }
    for key in ["token_hosts", "blob_hosts"] {
        if set_list(doc, key, list_input(input.get(key))) {
            changed.push(key.to_string());
        }
    }
    let fields = [
        ("auth_method", "method"),
        ("auth_cloud", "cloud"),
        ("auth_role", "role"),
        ("auth_region", "region"),
        ("auth_env", "env"),
        ("auth_user", "user"),
    ];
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
        let method = auth.get("method").and_then(Item::as_str).unwrap_or("none").to_string();
        if !REGISTRY_METHODS.contains(&method.as_str()) {
            return Err(Error::invalid(dm_core::tr!(
                "認証の方法 {method} は使えません（{}）",
                "Authentication method {method} cannot be used ({})",
                REGISTRY_METHODS.join(" / ")
            )));
        }
        let keep: &[&str] = match method.as_str() {
            "ecr" => &["method", "cloud", "role", "region"],
            "acr" => &["method", "cloud"],
            "token" => &["method", "env", "user"],
            _ => &["method"],
        };
        let drop: Vec<String> =
            auth.iter().map(|(k, _)| k.to_string()).filter(|k| !keep.contains(&k.as_str())).collect();
        for k in drop {
            auth.remove(&k);
        }
        let s = |k: &str| auth.get(k).and_then(Item::as_str).map(str::to_string);
        match method.as_str() {
            "token" if s("env").is_none() => {
                return Err(Error::invalid(dm_core::text!("認証の方法 token には env（トークンを入れた環境変数の名前）が必要です", "Authentication method token requires env (the name of the environment variable holding the token)").get()));
            }
            "ecr" | "acr" => {
                let want = if method == "ecr" { "aws" } else { "azure" };
                let cloud = s("cloud").unwrap_or_default();
                match p.clouds.get(&cloud) {
                    None => {
                        return Err(Error::invalid(dm_core::tr!(
                            "認証の方法 {method} にはクラウド（clouds/<id>.toml の {want}）が必要です",
                            "Authentication method {method} requires a cloud ({want} in clouds/<id>.toml)"
                        )));
                    }
                    Some(c)
                        if serde_json::to_value(c.kind).ok().and_then(|v| v.as_str().map(String::from)).as_deref()
                            != Some(want) =>
                    {
                        return Err(Error::invalid(dm_core::tr!(
                            "クラウド {cloud} は {want} ではありません",
                            "Cloud {cloud} is not {want}"
                        )));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if let Some(t) = doc.get_mut("auth").and_then(Item::as_inline_table_mut) {
            t.fmt();
        }
    }
    check_url(doc)?;
    Ok(changed)
}

fn registry_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "registry")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(dm_core::tr!(
            "レジストリの ID {id:?} は使えません（英小文字・数字・-・_）",
            "Registry ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    let path = registry_path(&p, id);
    if path.exists() {
        return Err(Error::invalid(dm_core::tr!(
            "レジストリ {id} は既にあります（registries/{id}.toml）",
            "Registry {id} already exists (registries/{id}.toml)"
        )));
    }
    let mut doc = DocumentMut::new();
    let mut input = input.clone();
    if input.get("auth_method").is_none() {
        input["auth_method"] = json!("none");
    }
    apply_registry(&p, &mut doc, &input)?;
    let text = dm_core::tr!(
        "# コンテナレジストリとの接続（docs/adr/0011）\n{doc}",
        "# Container registry connection (docs/adr/0011)\n{doc}"
    );
    let commit =
        save(ctx, &p, &[(&path, Some(text))], &dm_core::tr!("dm: レジストリ {id} を追加", "dm: add registry {id}"))?;
    Ok(json!({ "project": p.id(), "registry": id, "path": format!("registries/{id}.toml"), "commit": commit }))
}

fn registry_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "registry")?;
    if !p.registries.contains_key(id) {
        return Err(Error::not_found(dm_core::tr!(
            "レジストリ {id} がありません（registries/{id}.toml）",
            "Registry {id} does not exist (registries/{id}.toml)"
        )));
    }
    let path = registry_path(&p, id);
    let mut doc = read_doc(&path)?;
    let changed = apply_registry(&p, &mut doc, input)?;
    let commit = save(
        ctx,
        &p,
        &[(&path, Some(doc.to_string()))],
        &dm_core::tr!("dm: レジストリ {id} を変更", "dm: update registry {id}"),
    )?;
    Ok(json!({ "project": p.id(), "registry": id, "changed": changed, "commit": commit }))
}

fn registry_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "registry")?;
    let path = registry_path(&p, id);
    if !path.is_file() {
        return Err(Error::not_found(dm_core::tr!(
            "レジストリ {id} がありません（registries/{id}.toml）",
            "Registry {id} does not exist (registries/{id}.toml)"
        )));
    }
    let users = store_users(&p, ArtifactKind::Image, id);
    if !users.is_empty() {
        return Err(Error::invalid(dm_core::tr!(
            "レジストリ {id} は使われているため削除できません: {}",
            "Registry {id} is in use and cannot be deleted: {}",
            users.join(dm_core::text!("、", ",").get())
        )));
    }
    fs::remove_file(&path).map_err(|e| Error::io_at(&path, e))?;
    let commit = commit(ctx, &p, &[&path], &dm_core::tr!("dm: レジストリ {id} を削除", "dm: delete registry {id}"))?;
    Ok(json!({ "project": p.id(), "registry": id, "deleted": true, "commit": commit }))
}

fn registry_test(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "registry")?;
    let r = p.registries.get(id).ok_or_else(|| {
        Error::not_found(dm_core::tr!("レジストリ {id} がありません", "Registry {id} does not exist"))
    })?;
    let method = r.auth.get("method").and_then(|v| v.as_str()).unwrap_or("none").to_string();
    let reg = auth::registry(ctx, &p, id);
    let credential = match (&reg, method.as_str()) {
        (Err(e), _) => json!({ "method": method, "state": "error", "message": e.message }),
        (Ok(_), "none") => {
            json!({ "method": method, "state": "unused", "message": dm_core::text!("認証なし（公開イメージだけ読めます）", "No authentication (only public images can be read)").get() })
        }
        (Ok(_), _) => {
            json!({ "method": method, "state": "ok", "message": dm_core::text!("資格情報を作れました", "Credentials obtained").get() })
        }
    };
    let mut v = json!({ "project": p.id(), "registry": id, "url": r.url, "credential": credential });
    if let Some(repo) = opt(input, "repository") {
        let repo = repo.trim().trim_matches('/');
        let mut t = json!({ "repository": repo, "url": format!("{}/{repo}", r.url.trim_end_matches('/')) });
        match reg.and_then(|reg| reg.list_tags(repo)) {
            Ok(mut tags) => {
                tags.sort_by(|a, b| natural_cmp(b, a));
                t["ok"] = json!(true);
                t["tags"] = json!(tags.len());
                t["tag_names"] = json!(tags.iter().take(30).collect::<Vec<_>>());
            }
            Err(e) => {
                t["ok"] = json!(false);
                t["error"] = json!(e.message);
            }
        }
        v["artifact"] = t;
    }
    Ok(v)
}

/// 版の並び（数字の部分は数として比べる）。
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |s: &str| -> Vec<(u64, String)> {
        let mut out = Vec::new();
        let mut num = String::new();
        let mut txt = String::new();
        for c in s.chars() {
            if c.is_ascii_digit() {
                if !txt.is_empty() {
                    out.push((u64::MAX, std::mem::take(&mut txt)));
                }
                num.push(c);
            } else {
                if !num.is_empty() {
                    out.push((num.parse().unwrap_or(u64::MAX), String::new()));
                    num.clear();
                }
                txt.push(c);
            }
        }
        if !num.is_empty() {
            out.push((num.parse().unwrap_or(u64::MAX), String::new()));
        }
        if !txt.is_empty() {
            out.push((u64::MAX, txt));
        }
        out
    };
    parts(a).cmp(&parts(b))
}

// ---------------------------------------------------------------- Maven の置き場

fn channel_path(p: &Project, id: &str) -> PathBuf {
    p.root.join("channels").join(format!("{id}.toml"))
}

fn channel_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "channel")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(dm_core::tr!(
            "置き場の ID {id:?} は使えません（英小文字・数字・-・_）",
            "Repository ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    let path = channel_path(&p, id);
    if path.exists() {
        return Err(Error::invalid(dm_core::tr!(
            "置き場 {id} は既にあります（channels/{id}.toml）",
            "Repository {id} already exists (channels/{id}.toml)"
        )));
    }
    let mut doc = DocumentMut::new();
    doc.insert("kind", value("maven"));
    for key in ["description", "url"] {
        set_text(doc.as_table_mut(), key, input.get(key))?;
    }
    check_url(&doc)?;
    let text = dm_core::tr!("# Maven の置き場（docs/adr/0012）\n{doc}", "# Maven repository (docs/adr/0012)\n{doc}");
    let commit = save(
        ctx,
        &p,
        &[(&path, Some(text))],
        &dm_core::tr!("dm: Maven の置き場 {id} を追加", "dm: add Maven repository {id}"),
    )?;
    Ok(json!({ "project": p.id(), "channel": id, "path": format!("channels/{id}.toml"), "commit": commit }))
}

fn channel_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "channel")?;
    if !p.channels.contains_key(id) {
        return Err(Error::not_found(dm_core::tr!(
            "置き場 {id} がありません（channels/{id}.toml）",
            "Repository {id} does not exist (channels/{id}.toml)"
        )));
    }
    let path = channel_path(&p, id);
    let mut doc = read_doc(&path)?;
    let mut changed = Vec::new();
    for key in ["description", "url"] {
        if set_text(doc.as_table_mut(), key, input.get(key))? {
            changed.push(key);
        }
    }
    check_url(&doc)?;
    let commit = save(
        ctx,
        &p,
        &[(&path, Some(doc.to_string()))],
        &dm_core::tr!("dm: Maven の置き場 {id} を変更", "dm: update Maven repository {id}"),
    )?;
    Ok(json!({ "project": p.id(), "channel": id, "changed": changed, "commit": commit }))
}

fn channel_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "channel")?;
    let path = channel_path(&p, id);
    if !path.is_file() {
        return Err(Error::not_found(dm_core::tr!(
            "置き場 {id} がありません（channels/{id}.toml）",
            "Repository {id} does not exist (channels/{id}.toml)"
        )));
    }
    let users = store_users(&p, ArtifactKind::Maven, id);
    if !users.is_empty() {
        return Err(Error::invalid(dm_core::tr!(
            "置き場 {id} は使われているため削除できません: {}",
            "Repository {id} is in use and cannot be deleted: {}",
            users.join(dm_core::text!("、", ",").get())
        )));
    }
    fs::remove_file(&path).map_err(|e| Error::io_at(&path, e))?;
    let commit =
        commit(ctx, &p, &[&path], &dm_core::tr!("dm: Maven の置き場 {id} を削除", "dm: delete Maven repository {id}"))?;
    Ok(json!({ "project": p.id(), "channel": id, "deleted": true, "commit": commit }))
}

fn channel_test(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "channel")?;
    let ch = p
        .channels
        .get(id)
        .ok_or_else(|| Error::not_found(dm_core::tr!("置き場 {id} がありません", "Repository {id} does not exist")))?;
    let mut v = json!({ "project": p.id(), "channel": id, "url": ch.url });
    match opt(input, "coordinates") {
        None => {
            v["message"] = json!(
                dm_core::text!(
                    "成果物（groupId:artifactId）を指定すると、版を読めるか確かめます",
                    "Specify an artifact (groupId:artifactId) to check that its versions can be read"
                )
                .get()
            )
        }
        Some(c) => {
            let mut t = json!({ "coordinates": c });
            match fetch_maven(&p, id, c.trim()) {
                Ok(m) if m.versions.is_empty() => {
                    t["ok"] = json!(false);
                    t["error"] = json!(
                        dm_core::text!(
                            "maven-metadata.xml がありません（まだ出していないか、座標が違います）",
                            "maven-metadata.xml does not exist (not published yet, or wrong coordinates)"
                        )
                        .get()
                    );
                }
                Ok(m) => {
                    let mut vs = m.versions.clone();
                    vs.sort_by(|a, b| natural_cmp(b, a));
                    t["ok"] = json!(true);
                    t["versions"] = json!(vs.len());
                    t["version_names"] = json!(vs.iter().take(30).collect::<Vec<_>>());
                    t["release"] = json!(m.release);
                    t["last_updated"] = json!(m.last_updated);
                }
                Err(e) => {
                    t["ok"] = json!(false);
                    t["error"] = json!(e.message);
                }
            }
            v["artifact"] = t;
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn orders_versions_naturally() {
        let mut v = vec!["1.7.10", "1.7.9", "latest", "1.10.0", "1.7.0"];
        v.sort_by(|a, b| super::natural_cmp(b, a));
        assert_eq!(v, ["latest", "1.10.0", "1.7.10", "1.7.9", "1.7.0"]);
    }
}
