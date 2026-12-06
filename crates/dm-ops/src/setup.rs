//! 設定の操作（S2）: プロジェクトの設定の変更と、システムの追加・変更・削除。
//!
//! - 管理リポジトリの TOML を、人が書いたコメントと並び順を残して書き換える（toml_edit）。
//! - 書き換えたあとに読み直して検証し、読めなくなるなら元に戻す。
//! - 管理リポジトリが git（それ自身が最上位）なら、操作ごとに 1 コミットする。
//! - 人だけの操作（AI には公開しない）。

use crate::ops::{git_tool, load, req};
use crate::schema::{self, object, string};
use crate::{Access, Context, Op};
use dm_core::project::Project;
use dm_core::{Error, Result};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use toml_edit::{Array, DocumentMut, Item, TableLike, value};

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "project.update",
            summary: dm_core::text!("プロジェクトの表示名・説明・提案者自身の承認を認めるかを変える（project.toml。コメントは残す）", "Change the project's display name, description and whether proposers may approve their own changes (project.toml; comments are kept)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("name", dm_core::text!("表示名（空で消す）", "Display name (empty to remove)").get(), false),
                    string("description", dm_core::text!("説明（空で消す）", "Description (empty to remove)").get(), false),
                    schema::boolean(
                        "self_approval",
                        dm_core::text!("提案者自身の承認を認める（1 人で保守するプロジェクト向け。既定は認めない）", "Allow proposers to approve their own changes (for projects maintained by one person; not allowed by default)").get(),
                    ),
                ])
            },
            handler: project_update,
        },
        Op {
            name: "system.create",
            summary: dm_core::text!("システムを追加する（systems/<id>/system.toml を作る）", "Add a system (creates systems/<id>/system.toml)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID（英小文字・数字・-・_）", "System ID (lowercase letters, digits, -, _)").get(), true),
                    string("name", dm_core::text!("表示名", "Display name").get(), false),
                    string("description", dm_core::text!("説明", "Description").get(), false),
                    string("envs", dm_core::text!("使う環境をカンマ区切りで（省略時はプロジェクトの全環境）", "Environments used, comma-separated (defaults to all project environments)").get(), false),
                ])
            },
            handler: system_create,
        },
        Op {
            name: "system.update",
            summary: dm_core::text!("システムの表示名・説明・使う環境を変える（system.toml。コメントは残す）", "Change a system's display name, description and environments (system.toml; comments are kept)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string("name", dm_core::text!("表示名（空で消す）", "Display name (empty to remove)").get(), false),
                    string("description", dm_core::text!("説明（空で消す）", "Description (empty to remove)").get(), false),
                    string("envs", dm_core::text!("使う環境をカンマ区切りで（空でプロジェクトの全環境）", "Environments used, comma-separated (empty for all project environments)").get(), false),
                ])
            },
            handler: system_update,
        },
        Op {
            name: "system.delete",
            summary: dm_core::text!("システムを削除する（変更・承認・台帳などの記録があるシステムは削除しない）", "Delete a system (systems with records such as changes, approvals or ledger entries are not deleted)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || object(vec![schema::project(), string("system", dm_core::text!("システム ID", "System ID").get(), true)]),
            handler: system_delete,
        },
    ]
}

// ---------------------------------------------------------------- プロジェクト

fn project_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let path = p.root.join("project.toml");
    let mut doc = read_doc(&path)?;
    let mut changed = Vec::new();
    for key in ["name", "description"] {
        if set_text(doc.as_table_mut(), key, input.get(key))? {
            changed.push(key);
        }
    }
    if let Some(b) = input.get("self_approval").and_then(Value::as_bool)
        && b != p.def.self_approval
    {
        if b {
            doc["self_approval"] = value(true);
        } else {
            doc.as_table_mut().remove("self_approval");
        }
        changed.push("self_approval");
    }
    let commit = save(
        ctx,
        &p,
        &[(&path, Some(doc.to_string()))],
        &dm_core::tr!("dm: プロジェクト {} の設定を変更", "dm: update settings of project {}", p.id()),
    )?;
    Ok(json!({ "project": p.id(), "changed": changed, "commit": commit }))
}

// ---------------------------------------------------------------- システム

fn system_create(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "system")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(dm_core::tr!(
            "システム ID {id:?} は使えません（英小文字・数字・-・_）",
            "System ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    let dir = p.root.join("systems").join(id);
    if dir.exists() {
        return Err(Error::invalid(dm_core::tr!(
            "システム {id} は既にあります（systems/{id}）",
            "System {id} already exists (systems/{id})"
        )));
    }
    let envs = envs_input(&p, input.get("envs"))?;

    let mut doc = DocumentMut::new();
    for key in ["name", "description"] {
        set_text(doc.as_table_mut(), key, input.get(key))?;
    }
    if let Some(envs) = &envs {
        doc["envs"] = value(Array::from_iter(envs.iter().map(String::as_str)));
    }
    let mut text = dm_core::tr!(
        "# システム {id}。ソース管理の連携（[[source]]）・系列（[[line]]）・成果物をここに書く。\n\
         # 環境ごとのデプロイ管理は deploy/<環境>.toml（docs/adr/0013）\n",
        "# System {id}. Write source control links ([[source]]), lines ([[line]]) and artifacts here.\n# Per-environment deployment goes in deploy/<env>.toml (docs/adr/0013)\n"
    );
    text.push_str(&doc.to_string());
    let path = dir.join("system.toml");
    let commit =
        save(ctx, &p, &[(&path, Some(text))], &dm_core::tr!("dm: システム {id} を追加", "dm: add system {id}"))?;
    Ok(json!({ "project": p.id(), "system": id, "path": format!("systems/{id}/system.toml"), "commit": commit }))
}

fn system_update(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let path = a.dir.join("system.toml");
    let mut doc = read_doc(&path)?;
    let mut changed = Vec::new();
    for key in ["name", "description"] {
        if set_text(doc.as_table_mut(), key, input.get(key))? {
            changed.push(key);
        }
    }
    if input.get("envs").is_some() {
        let envs = envs_input(&p, input.get("envs"))?;
        let before = doc.get("envs").map(|v| v.to_string());
        match envs {
            None => {
                remove_key(doc.as_table_mut(), "envs");
            }
            Some(envs) => {
                let arr = Array::from_iter(envs.iter().map(String::as_str));
                match doc.get_mut("envs").and_then(Item::as_value_mut) {
                    // 値だけ差し替えて、前後のコメントは残す
                    Some(v) => {
                        let decor = v.decor().clone();
                        *v = arr.into();
                        *v.decor_mut() = decor;
                    }
                    None => doc["envs"] = value(arr),
                }
            }
        }
        if doc.get("envs").map(|v| v.to_string()) != before {
            changed.push("envs");
        }
    }
    let commit = save(
        ctx,
        &p,
        &[(&path, Some(doc.to_string()))],
        &dm_core::tr!("dm: システム {} の設定を変更", "dm: update settings of system {}", a.id),
    )?;
    Ok(json!({ "project": p.id(), "system": a.id, "changed": changed, "commit": commit }))
}

/// 記録（変更・承認・台帳・リリース・SBOM・VEX）があるシステムは削除しない。経緯を失わないため。
const RECORDS: [&str; 6] = ["changes", "approvals", "ledger.jsonl", "releases", "sbom", "vex"];

fn system_delete(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let records: Vec<&str> = RECORDS.iter().copied().filter(|r| has_content(&a.dir.join(r))).collect();
    if !records.is_empty() {
        return Err(Error::invalid(dm_core::tr!(
            "システム {} には記録があるため削除できません（{}）。経緯を残すため、記録のあるシステムは削除しません",
            "System {} has records and cannot be deleted ({}). Systems with records are not deleted, to keep their history",
            a.id,
            records.join(dm_core::text!("、", ",").get())
        )));
    }
    let dir = a.dir.clone();
    let id = a.id.clone();
    fs::remove_dir_all(&dir).map_err(|e| Error::io_at(&dir, e))?;
    let commit = commit(ctx, &p, &[&dir], &dm_core::tr!("dm: システム {id} を削除", "dm: delete system {id}"))?;
    Ok(json!({ "project": p.id(), "system": id, "deleted": true, "commit": commit }))
}

// ---------------------------------------------------------------- 共通

pub(crate) fn read_doc(path: &Path) -> Result<DocumentMut> {
    let text = fs::read_to_string(path).map_err(|e| Error::io_at(path, e))?;
    text.parse::<DocumentMut>().map_err(|e| Error::invalid(format!("{}: {e}", path.display())))
}

/// 文字列の項目を書き換える。入力に無ければ変えない、空なら消す。変わったら true。
pub(crate) fn set_text(doc: &mut dyn TableLike, key: &str, v: Option<&Value>) -> Result<bool> {
    let Some(v) = v else { return Ok(false) };
    let s = v
        .as_str()
        .ok_or_else(|| Error::invalid(dm_core::tr!("{key} は文字列で指定してください", "{key} must be a string")))?
        .trim();
    let before = doc.get(key).and_then(Item::as_str).map(str::to_string);
    if s.is_empty() {
        remove_key(doc, key);
    } else if before.as_deref() != Some(s) {
        match doc.get_mut(key).and_then(Item::as_value_mut) {
            // 値だけ差し替えて、行末のコメントなどは残す
            Some(old) => {
                let decor = old.decor().clone();
                *old = s.into();
                *old.decor_mut() = decor;
            }
            None => {
                doc.insert(key, value(s));
            }
        }
    }
    Ok(before.as_deref() != Some(s).filter(|s| !s.is_empty()))
}

/// キーを消す。そのキーの前に書かれたコメント（ファイルの先頭のコメントなど）は、次の項目へ移して残す。
pub(crate) fn remove_key(doc: &mut dyn TableLike, key: &str) -> Option<Item> {
    let keys: Vec<String> = doc.iter().map(|(k, _)| k.to_string()).collect();
    let pos = keys.iter().position(|k| k == key)?;
    let comment = match doc.get(key) {
        Some(Item::Table(t)) => t.decor().prefix(),
        _ => doc.key(key).and_then(|k| k.leaf_decor().prefix()),
    }
    .and_then(|p| p.as_str())
    .filter(|p| p.contains('#'))
    .map(str::to_string);
    let removed = doc.remove(key);
    if let (Some(c), Some(next)) = (comment, keys.get(pos + 1)) {
        let joined = |old: Option<&toml_edit::RawString>| format!("{c}{}", old.and_then(|p| p.as_str()).unwrap_or(""));
        match doc.get_mut(next) {
            Some(Item::Table(t)) => {
                let p = joined(t.decor().prefix());
                t.decor_mut().set_prefix(p);
            }
            _ => {
                if let Some(mut k) = doc.key_mut(next) {
                    let p = joined(k.leaf_decor().prefix());
                    k.leaf_decor_mut().set_prefix(p);
                }
            }
        }
    }
    removed
}

/// `[[name]]` の塊を入れる。`nth` が None なら最後の `[[name]]` の後ろ、Some(k) なら k 番目（0 から）の `[[name]]` の
/// 終わり（その子の表 `[name.*]`・`[[name.*]]` を含む）に入れる。`[[name]]` が無ければ末尾に。
/// 他の表やコメントの位置を動かさないため、テキストとして入れる。
pub(crate) fn insert_block(text: &str, block: &str, name: &str, nth: Option<usize>) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = |l: &str| {
        let t = l.trim_start();
        t.starts_with('[').then(|| t.split('#').next().unwrap_or("").trim_end().to_string())
    };
    let me = format!("[[{name}]]");
    let subs = [format!("[{name}."), format!("[[{name}.")];
    let starts: Vec<usize> =
        lines.iter().enumerate().filter(|(_, l)| header(l).as_deref() == Some(me.as_str())).map(|(i, _)| i).collect();
    let start = match nth {
        None => starts.last().copied(),
        Some(k) => starts.get(k).copied(),
    };
    let at = match start {
        None => lines.len(),
        Some(i) => {
            // 次の見出し（子の表以外）の前。その見出しの直前のコメント・空行は次の表のものとみなす
            let mut end = lines.len();
            for (j, l) in lines.iter().enumerate().skip(i + 1) {
                if let Some(h) = header(l)
                    && !subs.iter().any(|s| h.starts_with(s.as_str()))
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

/// `[[name]]` の塊（子の表と、見出しの直前に続くコメントを含む）を並べ替える。`order[k]` は、k 番目の場所に置く
/// 塊の、いまの番号（0 から）。塊の間の空行・コメント・他の表は動かさない。`order` は塊の数と同じ長さの並べ替え。
pub(crate) fn reorder_blocks(text: &str, name: &str, order: &[usize]) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = |l: &str| {
        let t = l.trim_start();
        t.starts_with('[').then(|| t.split('#').next().unwrap_or("").trim_end().to_string())
    };
    let comment = |l: &str| l.trim_start().starts_with('#');
    let me = format!("[[{name}]]");
    let subs = [format!("[{name}."), format!("[[{name}.")];
    let starts: Vec<usize> =
        lines.iter().enumerate().filter(|(_, l)| header(l).as_deref() == Some(me.as_str())).map(|(i, _)| i).collect();
    let spans: Vec<(usize, usize)> = starts
        .iter()
        .map(|&i| {
            let mut s = i;
            while s > 0 && comment(lines[s - 1]) {
                s -= 1;
            }
            let mut e = lines.len();
            for (j, l) in lines.iter().enumerate().skip(i + 1) {
                if let Some(h) = header(l)
                    && !subs.iter().any(|p| h.starts_with(p.as_str()))
                {
                    e = j;
                    break;
                }
            }
            while e > i + 1 && (lines[e - 1].trim().is_empty() || comment(lines[e - 1])) {
                e -= 1;
            }
            (s, e)
        })
        .collect();
    assert_eq!(order.len(), spans.len(), "order は塊の数と同じ長さ");
    let block = |k: usize| {
        let (s, e) = spans[k];
        let mut b = lines[s..e].concat();
        if !b.ends_with('\n') {
            b.push('\n');
        }
        b
    };
    let mut out = String::new();
    let mut at = 0;
    for (slot, &(s, e)) in spans.iter().enumerate() {
        out.push_str(&lines[at..s].concat());
        out.push_str(&block(order[slot]));
        at = e;
    }
    out.push_str(&lines[at..].concat());
    out
}

/// 使う環境の入力（カンマ区切り）。省略・空はプロジェクトの全環境（None）。全環境を並べた場合も None にする。
fn envs_input(p: &Project, v: Option<&Value>) -> Result<Option<Vec<String>>> {
    let Some(s) = v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
    let picked: Vec<&str> = s.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    let all: Vec<&str> = p.envs.iter().map(|e| e.id.as_str()).collect();
    if let Some(bad) = picked.iter().find(|e| !all.contains(e)) {
        return Err(Error::invalid(if all.is_empty() {
            dm_core::tr!(
                "このプロジェクトは環境を使いません（環境 {bad} は指定できません）",
                "This project does not use environments (environment {bad} cannot be specified)"
            )
        } else {
            dm_core::tr!(
                "環境 {bad} はプロジェクトにありません（{}）",
                "Environment {bad} is not in the project ({})",
                all.join(", ")
            )
        }));
    }
    // 昇格の順はプロジェクトの並びにそろえる
    let ordered: Vec<String> = all.iter().filter(|e| picked.contains(e)).map(|e| e.to_string()).collect();
    Ok(if ordered.len() == all.len() { None } else { Some(ordered) })
}

pub(crate) fn has_content(path: &Path) -> bool {
    if path.is_dir() { fs::read_dir(path).is_ok_and(|mut d| d.next().is_some()) } else { path.is_file() }
}

/// ファイルを書き（None は削除）、読み直して検証する。読めなくなるなら元に戻して誤りにする。
/// 通ればコミットする。
pub(crate) fn save(ctx: &Context, p: &Project, files: &[(&Path, Option<String>)], message: &str) -> Result<Value> {
    let before: Vec<Option<String>> = files.iter().map(|(f, _)| fs::read_to_string(f).ok()).collect();
    let created_dirs: Vec<PathBuf> =
        files.iter().filter_map(|(f, _)| f.parent()).filter(|d| !d.exists()).map(Path::to_path_buf).collect();
    let restore = || {
        for ((f, _), old) in files.iter().zip(&before) {
            match old {
                Some(t) => {
                    let _ = fs::write(f, t);
                }
                None => {
                    let _ = fs::remove_file(f);
                }
            }
        }
        for d in &created_dirs {
            let _ = fs::remove_dir_all(d);
        }
    };
    for (f, text) in files {
        let r = match text {
            Some(t) => f
                .parent()
                .map_or(Ok(()), |d| fs::create_dir_all(d).map_err(|e| Error::io_at(d, e)))
                .and_then(|_| fs::write(f, t).map_err(|e| Error::io_at(f, e))),
            None => fs::remove_file(f).map_err(|e| Error::io_at(f, e)),
        };
        if let Err(e) = r {
            restore();
            return Err(e);
        }
    }
    match Project::load(&p.root) {
        Err(e) => {
            restore();
            return Err(Error::invalid(dm_core::tr!(
                "書き換えると設定が読めなくなるため、元に戻しました: {}",
                "Reverted because the change would make the settings unreadable: {}",
                e.message
            )));
        }
        // 書き換えで新しく設定の誤りが出るなら元に戻す（参照の切れなど。読み込みの検証をそのまま使う）
        Ok(after) => {
            let new: Vec<String> = after
                .issues
                .iter()
                .filter(|i| i.level == "error")
                .filter(|i| !p.issues.iter().any(|b| b.location == i.location && b.message == i.message))
                .map(|i| format!("{}: {}", i.location, i.message))
                .collect();
            if !new.is_empty() {
                restore();
                return Err(Error::invalid(dm_core::tr!(
                    "設定の誤りになるため、元に戻しました: {}",
                    "Reverted because the change would cause a configuration error: {}",
                    new.join(" / ")
                )));
            }
        }
    }
    let paths: Vec<&Path> = files.iter().map(|(f, _)| *f).collect();
    commit(ctx, p, &paths, message)
}

/// 管理リポジトリが git（それ自身が最上位）ならコミットする。git でなければ書くだけ。
pub(crate) fn commit(ctx: &Context, p: &Project, paths: &[&Path], message: &str) -> Result<Value> {
    let tool = git_tool(ctx);
    if !dm_git::is_work_tree(&tool, &p.root) {
        return Ok(
            json!({ "git": false, "note": dm_core::text!("管理リポジトリが git ではないため、コミットしていません", "Not committed because the management repository is not git").get() }),
        );
    }
    // 消したパスのうち、コミットされたことのないもの（git が知らないもの）は渡さない
    let paths: Vec<&Path> = paths
        .iter()
        .copied()
        .filter(|f| {
            f.exists() || {
                let rel = f.strip_prefix(&p.root).unwrap_or(f).to_string_lossy().replace('\\', "/");
                dm_git::git(&tool, Some(&p.root), &["ls-files", "--", &rel]).is_ok_and(|s| !s.trim().is_empty())
            }
        })
        .collect();
    if paths.is_empty() {
        return Ok(json!({ "git": true, "id": null }));
    }
    let id = dm_git::commit_paths(&tool, &p.root, &paths, message, false)?;
    Ok(json!({ "git": true, "id": id }))
}
