//! 系列と成果物の設定（S5）: システムの `[[line]]` と `[[line.artifact]]`。
//!
//! - 書き換えは setup と同じ（コメントを残す・読み直して検証・操作ごとに 1 コミット）。人だけの操作。
//! - 追加は表をテキストとして入れる（系列は最後の系列の後ろ、成果物はその系列の終わり）。他の表やコメントを動かさない。
//! - 項目の形（版の形・タグの形・座標など）の検査は、読み込みの検証（`Project::load`）に任せる。誤りになれば元に戻す。

use crate::ops::{load, opt, req};
use crate::schema::{self, enumeration, object, string};
use crate::setup::{insert_block, read_doc, remove_key, reorder_blocks, save, set_text};
use crate::{Access, Context, Op};
use dm_core::model::RepoRole;
use dm_core::project::App;
use dm_core::{Error, Result};
use serde_json::{Value, json};
use std::fs;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, value};

const STATUSES: [&str; 4] = ["active", "maintained", "dev", "eol"];
const KINDS: [&str; 2] = ["maven", "image"];

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "line.create",
            summary: dm_core::text!(
                "システムに系列（リポジトリ × ブランチ）を追加する（system.toml に [[line]] を足す）",
                "Add a line (repository × branch) to a system (adds [[line]] to system.toml)"
            )
            .get(),
            access: Access::LocalWrite,
            ai: false,
            input: || line_schema(true),
            handler: line_create,
        },
        Op {
            name: "line.update",
            summary: dm_core::text!(
                "系列の設定（ブランチ・状態・版の形・リリースのタグの形・JDK）を変える。コメントは残す",
                "Change line settings (branch, status, version pattern, release tag pattern, JDK); comments are kept"
            )
            .get(),
            access: Access::LocalWrite,
            ai: false,
            input: || line_schema(false),
            handler: line_update,
        },
        Op {
            name: "line.delete",
            summary: dm_core::text!(
                "系列を削除する（デプロイ管理・変更の記録が参照していれば削除しない）",
                "Delete a line (not deleted if deployments or change records refer to it)"
            )
            .get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string("line", dm_core::text!("系列 ID", "Line ID").get(), true),
                ])
            },
            handler: line_delete,
        },
        Op {
            name: "line.order",
            summary: dm_core::text!(
                "システムの系列の並び（表示の順）を変える。system.toml の [[line]] の塊を並べ替える",
                "Change the order of a system's lines (display order). Reorders the [[line]] blocks in system.toml"
            )
            .get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string(
                        "order",
                        dm_core::text!(
                            "すべての系列 ID を並べたい順にカンマ区切りで（例: 1.7,1.6）",
                            "All line IDs in the desired order, comma-separated (e.g. 1.7,1.6)"
                        )
                        .get(),
                        true,
                    ),
                ])
            },
            handler: line_order,
        },
        Op {
            name: "artifact.create",
            summary: dm_core::text!(
                "系列から出る成果物（Maven・イメージ）を追加する（[[line.artifact]] を足す）",
                "Add an artifact produced by a line (Maven, image) (adds [[line.artifact]])"
            )
            .get(),
            access: Access::LocalWrite,
            ai: false,
            input: || artifact_schema(true),
            handler: artifact_create,
        },
        Op {
            name: "artifact.update",
            summary: dm_core::text!(
                "成果物の設定を変える（種類は変えられない。コメントは残す）",
                "Change artifact settings (the kind cannot be changed; comments are kept)"
            )
            .get(),
            access: Access::LocalWrite,
            ai: false,
            input: || artifact_schema(false),
            handler: artifact_update,
        },
        Op {
            name: "artifact.delete",
            summary: dm_core::text!("系列から成果物を外す", "Remove an artifact from a line").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string("line", dm_core::text!("系列 ID", "Line ID").get(), true),
                    string("artifact", dm_core::text!("成果物 ID", "Artifact ID").get(), true),
                ])
            },
            handler: artifact_delete,
        },
    ]
}

fn line_schema(create: bool) -> Value {
    object(vec![
        schema::project(),
        string("system", dm_core::text!("システム ID", "System ID").get(), true),
        string(
            "line",
            dm_core::text!(
                "系列 ID（例: 1.7、main。英小文字・数字・.-_）",
                "Line ID (e.g. 1.7, main; lowercase letters, digits, .-_)"
            )
            .get(),
            true,
        ),
        string("source", dm_core::text!("ソース管理のリポジトリ ID", "Source repository ID").get(), create),
        string("name", dm_core::text!("表示名（空で消す）", "Display name (empty to remove)").get(), false),
        string("description", dm_core::text!("説明（空で消す）", "Description (empty to remove)").get(), false),
        string(
            "branch",
            dm_core::text!(
                "ブランチ（空でリポジトリの既定のブランチ）",
                "Branch (empty for the repository's default branch)"
            )
            .get(),
            false,
        ),
        enumeration(
            "status",
            dm_core::text!("状態（active / maintained / dev / eol）", "Status (active / maintained / dev / eol)").get(),
            &STATUSES,
            false,
        ),
        string(
            "versions",
            dm_core::text!(
                "この系列の版の形（例: 1.7.*。空で消す）",
                "Version pattern of this line (e.g. 1.7.*; empty to remove)"
            )
            .get(),
            false,
        ),
        string(
            "release_tag",
            dm_core::text!(
                "リリースの git タグの形（例: v{version}。空でタグを打たない系列）",
                "Release git tag pattern (e.g. v{version}; empty for a line without tags)"
            )
            .get(),
            false,
        ),
        string(
            "jdk",
            dm_core::text!(
                "ビルドに使う JDK のメジャー版（例: 25。空でリポジトリの設定）",
                "Major version of the JDK used for builds (e.g. 25; empty for the repository's setting)"
            )
            .get(),
            false,
        ),
        string(
            "upstream_name",
            dm_core::text!(
                "取り込んでいる上流の名前（例: zabbix。空で上流の設定を消す）",
                "Name of the bundled upstream (e.g. zabbix; empty to remove the upstream settings)"
            )
            .get(),
            false,
        ),
        string(
            "upstream_path",
            dm_core::text!(
                "上流の版を名前に含むパスの形（例: sources/zabbix-{version}）",
                "Pattern of a path whose name contains the upstream version (e.g. sources/zabbix-{version})"
            )
            .get(),
            false,
        ),
        string(
            "upstream_file",
            dm_core::text!(
                "上流の版を書いたファイル（upstream_key と一緒に。path の代わり）",
                "File containing the upstream version (with upstream_key; instead of path)"
            )
            .get(),
            false,
        ),
        string(
            "upstream_key",
            dm_core::text!("そのファイルの KEY=VALUE の KEY", "KEY of KEY=VALUE in that file").get(),
            false,
        ),
        string(
            "upstream_source",
            dm_core::text!(
                "上流の git リポジトリの URL（新しい版をタグから探す）",
                "URL of the upstream git repository (new versions are found from tags)"
            )
            .get(),
            false,
        ),
        string(
            "upstream_source_tag",
            dm_core::text!("上流のタグの形（既定 {version}）", "Upstream tag pattern (default {version})").get(),
            false,
        ),
        string(
            "upstream_track",
            dm_core::text!(
                "追う版の範囲（例: 7.0.*。既定は今の版の先頭 2 つの数字）",
                "Version range to follow (e.g. 7.0.*; defaults to the first two numbers of the current version)"
            )
            .get(),
            false,
        ),
    ])
}

const UPSTREAM_KEYS: [&str; 7] = ["name", "path", "file", "key", "source", "source_tag", "track"];

/// 上流の版（`upstream`）。画面で扱うのは 1 つだけ（2 つ以上ある系列は設定ファイルで書く）。
/// `upstream_name` を空にすると消す。変わったら true。
fn set_upstream(t: &mut Table, input: &Value) -> Result<bool> {
    if !UPSTREAM_KEYS.iter().any(|k| input.get(format!("upstream_{k}")).is_some()) {
        return Ok(false);
    }
    let before = t.get("upstream").map(|u| u.to_string());
    let count = match t.get("upstream") {
        Some(Item::ArrayOfTables(a)) => a.len(),
        Some(Item::Value(toml_edit::Value::Array(a))) => a.len(),
        _ => 0,
    };
    if count > 1 {
        return Err(Error::invalid(
            dm_core::text!(
                "上流が 2 つ以上ある系列は、画面では変えられません（system.toml で書いてください）",
                "Lines with two or more upstreams cannot be changed on screen (edit system.toml)"
            )
            .get(),
        ));
    }
    if input.get("upstream_name").and_then(Value::as_str).map(str::trim) == Some("") {
        remove_key(t, "upstream");
        return Ok(t.get("upstream").map(|u| u.to_string()) != before);
    }
    // 1 行の配列（upstream = [{ ... }]）か、[[line.upstream]] の表のどちらでも、最初の 1 つを書き換える
    if t.get("upstream").is_none() {
        let mut arr = Array::new();
        arr.push(InlineTable::new());
        t.insert("upstream", value(arr));
    }
    let pin: &mut dyn TableLike = match t.get_mut("upstream").expect("upstream") {
        Item::ArrayOfTables(a) => a.get_mut(0).expect("pin"),
        Item::Value(toml_edit::Value::Array(a)) => {
            a.get_mut(0).and_then(toml_edit::Value::as_inline_table_mut).ok_or_else(|| {
                Error::invalid(dm_core::text!("upstream の形が読めません", "Cannot read the form of upstream").get())
            })?
        }
        _ => {
            return Err(Error::invalid(
                dm_core::text!("upstream の形が読めません", "Cannot read the form of upstream").get(),
            ));
        }
    };
    for k in UPSTREAM_KEYS {
        set_text(pin, k, input.get(format!("upstream_{k}").as_str()))?;
    }
    // path と file・key はどちらか一方（新しく入れた方を残す）
    let new_path = input.get("upstream_path").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    if new_path {
        pin.remove("file");
        pin.remove("key");
    } else if pin.get("file").is_some() {
        pin.remove("path");
    }
    if let Some(Item::Value(toml_edit::Value::Array(a))) = t.get_mut("upstream") {
        if let Some(p) = a.get_mut(0).and_then(toml_edit::Value::as_inline_table_mut) {
            p.fmt();
        }
        a.fmt();
    }
    Ok(t.get("upstream").map(|u| u.to_string()) != before)
}

fn artifact_schema(create: bool) -> Value {
    let mut v = vec![
        schema::project(),
        string("system", dm_core::text!("システム ID", "System ID").get(), true),
        string("line", dm_core::text!("系列 ID", "Line ID").get(), true),
        string(
            "artifact",
            dm_core::text!(
                "成果物 ID（系列の中で一意。例: jar、image）",
                "Artifact ID (unique within the line, e.g. jar, image)"
            )
            .get(),
            true,
        ),
    ];
    if create {
        v.push(enumeration(
            "kind",
            dm_core::text!("種類（maven / image）", "Kind (maven / image)").get(),
            &KINDS,
            true,
        ));
    }
    v.extend([
        string(
            "channel",
            dm_core::text!("maven: 置き場（channels/<id>.toml）", "maven: repository (channels/<id>.toml)").get(),
            false,
        ),
        string("coordinates", "maven: groupId:artifactId", false),
        string(
            "registry",
            dm_core::text!("image: レジストリ（registries/<id>.toml）", "image: registry (registries/<id>.toml)").get(),
            false,
        ),
        string(
            "repository",
            dm_core::text!(
                "image: レジストリ上のリポジトリ名（例: tamacat/tamacat-httpd）",
                "image: repository name on the registry (e.g. tamacat/tamacat-httpd)"
            )
            .get(),
            false,
        ),
        string(
            "tags",
            dm_core::text!(
                "image: タグの形をカンマ区切りで（例: {version}, 1.7, latest。空で {version}）",
                "image: tag patterns, comma-separated (e.g. {version}, 1.7, latest; empty for {version})"
            )
            .get(),
            false,
        ),
    ]);
    object(v)
}

fn is_line_id(id: &str) -> bool {
    let mut b = id.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'_'))
}

/// `[[line]]` の中から系列を探す（表と、配列の中の位置）。
fn line_table<'a>(doc: &'a mut DocumentMut, a: &App, id: &str) -> Result<&'a mut Table> {
    let not_found = || {
        Error::not_found(dm_core::tr!(
            "システム {} に系列 {id} がありません（system.toml の [[line]]）",
            "System {} has no line {id} ([[line]] in system.toml)",
            a.id
        ))
    };
    doc.get_mut("line")
        .and_then(Item::as_array_of_tables_mut)
        .and_then(|arr| arr.iter_mut().find(|t| t.get("id").and_then(Item::as_str) == Some(id)))
        .ok_or_else(not_found)
}

pub(crate) fn set_jdk(t: &mut Table, v: Option<&Value>) -> Result<bool> {
    let Some(s) = v.and_then(Value::as_str).map(str::trim) else { return Ok(false) };
    let jdk: Option<i64> = if s.is_empty() {
        None
    } else {
        Some(
            s.parse::<u32>()
                .map_err(|_| {
                    Error::invalid(dm_core::tr!(
                        "jdk {s:?} は数で指定してください（例: 25）",
                        "jdk {s:?} must be a number (e.g. 25)"
                    ))
                })?
                .into(),
        )
    };
    let before = t.get("update").map(|u| u.to_string());
    match jdk {
        Some(n) => {
            if t.get("update").and_then(Item::as_table_like).is_none() {
                t.insert("update", value(InlineTable::new()));
            }
            let u = t.get_mut("update").and_then(Item::as_table_like_mut).expect("update");
            match u.get_mut("jdk").and_then(Item::as_value_mut) {
                Some(old) => {
                    let decor = old.decor().clone();
                    *old = n.into();
                    *old.decor_mut() = decor;
                }
                None => {
                    u.insert("jdk", value(n));
                }
            }
        }
        None => {
            if let Some(u) = t.get_mut("update").and_then(Item::as_table_like_mut) {
                u.remove("jdk");
                if u.is_empty() {
                    remove_key(t, "update");
                }
            }
        }
    }
    if let Some(u) = t.get_mut("update").and_then(Item::as_inline_table_mut) {
        u.fmt();
    }
    Ok(t.get("update").map(|u| u.to_string()) != before)
}

// ---------------------------------------------------------------- 系列

fn line_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let id = req(input, "line")?;
    if !is_line_id(id) {
        return Err(Error::invalid(dm_core::tr!(
            "系列 ID {id:?} は使えません（英小文字・数字・.-_）",
            "Line ID {id:?} cannot be used (lowercase letters, digits, .-_)"
        )));
    }
    if a.def.lines.iter().any(|l| l.id == id) {
        return Err(Error::invalid(dm_core::tr!(
            "システム {} には既に系列 {id} があります",
            "System {} already has line {id}",
            a.id
        )));
    }
    let source = req(input, "source")?;
    if !a.def.repos.iter().any(|r| r.id == source && r.role == RepoRole::Source) {
        return Err(Error::invalid(dm_core::tr!(
            "{source} はシステム {} のソース管理にありません",
            "{source} is not in the source control of system {}",
            a.id
        )));
    }
    // 表を作ってから、テキストとして最後の系列の後ろに入れる
    let mut t = DocumentMut::new();
    t.insert("id", value(id));
    for key in ["name", "description"] {
        set_text(t.as_table_mut(), key, input.get(key))?;
    }
    t.insert("source", value(source));
    for key in ["branch", "status", "versions", "release_tag"] {
        set_text(t.as_table_mut(), key, input.get(key))?;
    }
    set_jdk(t.as_table_mut(), input.get("jdk"))?;
    set_upstream(t.as_table_mut(), input)?;
    let block = format!("[[line]]\n{t}");
    let file = a.dir.join("system.toml");
    let text = fs::read_to_string(&file).map_err(|e| Error::io_at(&file, e))?;
    let text = insert_block(&text, &block, "line", None);
    // 最初の系列を書くと、リポジトリごとの暗黙の系列は使わなくなる
    let replaced: Vec<&str> =
        if a.def.lines.is_empty() { a.lines.iter().map(|l| l.id.as_str()).collect() } else { Vec::new() };
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(text))],
        &dm_core::tr!("dm: システム {} に系列 {id} を追加", "dm: add line {id} to system {}", a.id),
    )?;
    Ok(json!({
        "project": p.id(), "system": a.id, "line": id, "implicit_replaced": replaced, "commit": commit,
    }))
}

fn line_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let id = req(input, "line")?;
    if let Some(s) = opt(input, "source")
        && !a.def.repos.iter().any(|r| r.id == s && r.role == RepoRole::Source)
    {
        return Err(Error::invalid(dm_core::tr!(
            "{s} はシステム {} のソース管理にありません",
            "{s} is not in the source control of system {}",
            a.id
        )));
    }
    let file = a.dir.join("system.toml");
    let mut doc = read_doc(&file)?;
    let t = line_table(&mut doc, a, id)?;
    let mut changed = Vec::new();
    for key in ["name", "description", "source", "branch", "status", "versions", "release_tag"] {
        if key == "source" && opt(input, key).is_none() {
            continue; // ソースは消せない
        }
        if set_text(t, key, input.get(key))? {
            changed.push(key);
        }
    }
    if set_jdk(t, input.get("jdk"))? {
        changed.push("jdk");
    }
    if set_upstream(t, input)? {
        changed.push("upstream");
    }
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(doc.to_string()))],
        &dm_core::tr!("dm: システム {} の系列 {id} を変更", "dm: update line {id} of system {}", a.id),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "line": id, "changed": changed, "commit": commit }))
}

/// 系列を参照しているもの（削除できない理由）。
fn line_users(a: &App, id: &str) -> Vec<String> {
    let mut v = Vec::new();
    for (env, d) in &a.deploys {
        if d.line.as_deref() == Some(id) {
            v.push(dm_core::tr!("デプロイ管理 {env}", "deployment {env}"));
        }
    }
    let n = fs::read_dir(a.dir.join("changes"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            fs::read_to_string(e.path())
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .is_some_and(|cr| cr["line"] == id)
        })
        .count();
    if n > 0 {
        v.push(dm_core::tr!("変更の記録 {n} 件", "{n} change records"));
    }
    v
}

fn line_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let id = req(input, "line")?;
    if !a.def.lines.iter().any(|l| l.id == id) {
        return Err(Error::not_found(dm_core::tr!(
            "システム {} に系列 {id} がありません（system.toml の [[line]]）",
            "System {} has no line {id} ([[line]] in system.toml)",
            a.id
        )));
    }
    let users = line_users(a, id);
    if !users.is_empty() {
        return Err(Error::invalid(dm_core::tr!(
            "系列 {id} は参照されているため削除できません: {}",
            "Line {id} is referenced and cannot be deleted: {}",
            users.join(dm_core::text!("、", ",").get())
        )));
    }
    let file = a.dir.join("system.toml");
    let mut doc = read_doc(&file)?;
    let arr = doc.get_mut("line").and_then(Item::as_array_of_tables_mut).expect("[[line]]");
    let i = arr.iter().position(|t| t.get("id").and_then(Item::as_str) == Some(id)).expect("line");
    arr.remove(i);
    if arr.is_empty() {
        doc.remove("line");
    }
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(doc.to_string()))],
        &dm_core::tr!("dm: システム {} から系列 {id} を削除", "dm: delete line {id} from system {}", a.id),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "line": id, "deleted": true, "commit": commit }))
}

fn line_order(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let order: Vec<&str> = req(input, "order")?.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    let now: Vec<&str> = a.def.lines.iter().map(|l| l.id.as_str()).collect();
    if now.is_empty() {
        return Err(Error::invalid(dm_core::tr!(
            "システム {} には system.toml に書いた系列がありません（暗黙の系列は並べ替えられません）",
            "System {} has no lines written in system.toml (implicit lines cannot be reordered)",
            a.id
        )));
    }
    let (mut x, mut y) = (order.clone(), now.clone());
    x.sort_unstable();
    y.sort_unstable();
    if x != y {
        return Err(Error::invalid(dm_core::tr!(
            "order にはすべての系列を 1 回ずつ並べてください（{}）",
            "List every line exactly once in order ({})",
            now.join(", ")
        )));
    }
    let file = a.dir.join("system.toml");
    let text = fs::read_to_string(&file).map_err(|e| Error::io_at(&file, e))?;
    let idx: Vec<usize> = order.iter().map(|id| now.iter().position(|n| n == id).expect("line")).collect();
    let text = reorder_blocks(&text, "line", &idx);
    // 読み直して、並びがその通りになったかを確かめる（テキストの切り分けを誤ったときに書かない）
    let doc: DocumentMut = text.parse().map_err(|e| {
        Error::invalid(dm_core::tr!(
            "並べ替えた system.toml が読めません: {e}",
            "Cannot read the reordered system.toml: {e}"
        ))
    })?;
    let got: Vec<&str> = doc
        .get("line")
        .and_then(Item::as_array_of_tables)
        .map(|a| a.iter().filter_map(|t| t.get("id").and_then(Item::as_str)).collect())
        .unwrap_or_default();
    if got != order {
        return Err(Error::invalid(dm_core::tr!(
            "system.toml の [[line]] をテキストとして並べ替えられませんでした（{}）。ファイルで並べ替えてください",
            "Could not reorder [[line]] in system.toml as text ({}). Reorder them in the file",
            got.join(", ")
        )));
    }
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(text))],
        &dm_core::tr!(
            "dm: システム {} の系列の並びを {} に変更",
            "dm: change the line order of system {} to {}",
            a.id,
            order.join(", ")
        ),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "order": order, "commit": commit }))
}

// ---------------------------------------------------------------- 成果物

/// 種類で使う項目を書き、使わない項目は消す。変わった項目の名前を返す。
fn apply_artifact(t: &mut dyn TableLike, kind: &str, input: &Value) -> Result<Vec<&'static str>> {
    let mut changed = Vec::new();
    let (keep, drop): (&[&'static str], &[&str]) = if kind == "maven" {
        (&["channel", "coordinates"], &["registry", "repository", "tags"])
    } else {
        (&["registry", "repository"], &["channel", "coordinates"])
    };
    for k in drop {
        if remove_key(t, k).is_some() {
            changed.push("kind");
        }
    }
    for k in keep {
        if set_text(t, k, input.get(*k))? {
            changed.push(*k);
        }
    }
    if kind == "image"
        && let Some(s) = input.get("tags").and_then(Value::as_str)
    {
        let list: Vec<&str> = s.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        let before = t.get("tags").map(|v| v.to_string());
        if list.is_empty() {
            remove_key(t, "tags");
        } else {
            let arr = Array::from_iter(list.iter().copied());
            match t.get_mut("tags").and_then(Item::as_value_mut) {
                Some(v) => {
                    let decor = v.decor().clone();
                    *v = arr.into();
                    *v.decor_mut() = decor;
                }
                None => {
                    t.insert("tags", value(arr));
                }
            }
        }
        if t.get("tags").map(|v| v.to_string()) != before {
            changed.push("tags");
        }
    }
    changed.dedup();
    Ok(changed)
}

fn artifact_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let line = req(input, "line")?;
    let index = a.def.lines.iter().position(|l| l.id == line).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "システム {} に系列 {line} がありません（成果物は [[line]] に書いた系列に付けます）",
            "System {} has no line {line} (artifacts are attached to lines written as [[line]])",
            a.id
        ))
    })?;
    let id = req(input, "artifact")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(dm_core::tr!(
            "成果物 ID {id:?} は使えません（英小文字・数字・-・_）",
            "Artifact ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    if a.def.lines[index].artifacts.iter().any(|x| x.id == id) {
        return Err(Error::invalid(dm_core::tr!(
            "系列 {line} には既に成果物 {id} があります",
            "Line {line} already has artifact {id}"
        )));
    }
    let kind = req(input, "kind")?;
    if !KINDS.contains(&kind) {
        return Err(Error::invalid(dm_core::tr!(
            "種類 {kind} は使えません（maven / image）",
            "Kind {kind} cannot be used (maven / image)"
        )));
    }
    let mut t = DocumentMut::new();
    t.insert("id", value(id));
    t.insert("kind", value(kind));
    apply_artifact(t.as_table_mut(), kind, input)?;
    let block = format!("[[line.artifact]]\n{t}");
    let file = a.dir.join("system.toml");
    let text = fs::read_to_string(&file).map_err(|e| Error::io_at(&file, e))?;
    let text = insert_block(&text, &block, "line", Some(index));
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(text))],
        &dm_core::tr!(
            "dm: システム {} の系列 {line} に成果物 {id} を追加",
            "dm: add artifact {id} to line {line} of system {}",
            a.id
        ),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "line": line, "artifact": id, "commit": commit }))
}

fn artifact_table<'a>(doc: &'a mut DocumentMut, a: &App, line: &str, id: &str) -> Result<&'a mut Table> {
    let t = line_table(doc, a, line)?;
    t.get_mut("artifact")
        .and_then(Item::as_array_of_tables_mut)
        .and_then(|arr| arr.iter_mut().find(|t| t.get("id").and_then(Item::as_str) == Some(id)))
        .ok_or_else(|| {
            Error::not_found(dm_core::tr!("系列 {line} に成果物 {id} がありません", "Line {line} has no artifact {id}"))
        })
}

fn artifact_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let line = req(input, "line")?;
    let id = req(input, "artifact")?;
    let file = a.dir.join("system.toml");
    let mut doc = read_doc(&file)?;
    let t = artifact_table(&mut doc, a, line, id)?;
    let kind = t.get("kind").and_then(Item::as_str).unwrap_or("maven").to_string();
    let changed = apply_artifact(t, &kind, input)?;
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(doc.to_string()))],
        &dm_core::tr!(
            "dm: システム {} の系列 {line} の成果物 {id} を変更",
            "dm: update artifact {id} of line {line} of system {}",
            a.id
        ),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "line": line, "artifact": id, "changed": changed, "commit": commit }))
}

fn artifact_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let line = req(input, "line")?;
    let id = req(input, "artifact")?;
    let file = a.dir.join("system.toml");
    let mut doc = read_doc(&file)?;
    artifact_table(&mut doc, a, line, id)?;
    let t = line_table(&mut doc, a, line)?;
    let arr = t.get_mut("artifact").and_then(Item::as_array_of_tables_mut).expect("[[line.artifact]]");
    let i = arr.iter().position(|x| x.get("id").and_then(Item::as_str) == Some(id)).expect("artifact");
    arr.remove(i);
    if arr.is_empty() {
        t.remove("artifact");
    }
    let commit = save(
        ctx,
        &p,
        &[(&file, Some(doc.to_string()))],
        &dm_core::tr!(
            "dm: システム {} の系列 {line} から成果物 {id} を外す",
            "dm: remove artifact {id} from line {line} of system {}",
            a.id
        ),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "line": line, "artifact": id, "deleted": true, "commit": commit }))
}
