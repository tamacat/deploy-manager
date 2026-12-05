//! deploy-manager の GUI（Tauri）。docs/design.md 4 章・ADR-0009。
//!
//! 画面からの操作はすべて `dm-ops` の同じ操作定義（CLI・MCP と同じ）を `Channel::Gui` で呼ぶ。
//! Tauri のコマンドは 3 つだけ:
//! - `ops`: 操作の一覧（名前・説明・権限・入力の JSON Schema）
//! - `session`: ワークスペースの場所と操作主体
//! - `run`: 操作の実行（監査ログに残る）
//!
//! ファイル・シェル・HTTP などの Tauri プラグインは使わない。画面はリモートのコンテンツを読み込まない。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use dm_core::audit::{Actor, ActorKind};
use dm_core::workspace::Workspace;
use dm_ops::{Access, Channel, Context};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, State};

/// GUI からは呼ばない操作（git から呼ばれる資格情報ヘルパー）
const HIDDEN: &[&str] = &["git.credential"];

/// 起動時に決まる情報。ワークスペースは操作ごとに読み直す（管理リポジトリの変更を反映するため）
struct Gui {
    workspace: PathBuf,
    actor: Actor,
    /// 書き込みを伴う操作は 1 つずつ実行する（管理リポジトリへのコミットが重ならないように）
    write_lock: Mutex<()>,
}

#[derive(Serialize, Debug, PartialEq)]
struct OpInfo {
    name: &'static str,
    summary: &'static str,
    access: Access,
    ai: bool,
    input: Value,
}

#[derive(Serialize, Debug)]
struct ErrorOut {
    kind: String,
    message: String,
}

impl From<dm_core::Error> for ErrorOut {
    fn from(e: dm_core::Error) -> Self {
        ErrorOut { kind: e.kind.as_str().into(), message: e.message }
    }
}

static APP: OnceLock<AppHandle> = OnceLock::new();

/// 操作からの通知（デバイス認可のコードなど）を画面に送る
fn notify(message: &str) {
    if let Some(app) = APP.get() {
        let _ = app.emit("dm://notify", message);
    }
}

fn op_list() -> Vec<OpInfo> {
    dm_ops::registry()
        .into_iter()
        .filter(|o| !HIDDEN.contains(&o.name))
        .map(|o| OpInfo { name: o.name, summary: o.summary, access: o.access, ai: o.ai, input: (o.input)() })
        .collect()
}

fn run_op(gui: &Gui, name: &str, input: &Value) -> Result<Value, ErrorOut> {
    if HIDDEN.contains(&name) {
        return Err(ErrorOut { kind: "denied".into(), message: format!("{name} は GUI からは使えません") });
    }
    let op = dm_ops::find(name)
        .ok_or_else(|| ErrorOut { kind: "not_found".into(), message: format!("操作 {name} はありません") })?;
    let _guard = match op.access {
        Access::Read => None,
        _ => Some(gui.write_lock.lock().unwrap_or_else(|e| e.into_inner())),
    };
    let ws = Workspace::load(&gui.workspace)?;
    let mut ctx = Context::new(ws, gui.actor.clone(), Channel::Gui);
    ctx.notify = notify;
    Ok(dm_ops::execute(&ctx, name, input)?)
}

#[tauri::command]
fn ops() -> Vec<OpInfo> {
    op_list()
}

#[tauri::command]
fn session(gui: State<'_, Arc<Gui>>) -> Value {
    json!({
        "workspace": gui.workspace.to_string_lossy(),
        "actor": gui.actor,
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// 操作を実行する。時間のかかる操作（スキャン・提案・push・サインイン）で画面を止めないよう、別スレッドで動かす
#[tauri::command]
async fn run(gui: State<'_, Arc<Gui>>, name: String, input: Value) -> Result<Value, ErrorOut> {
    let gui = Arc::clone(gui.inner());
    tauri::async_runtime::spawn_blocking(move || run_op(&gui, &name, &input)).await.unwrap_or_else(|_| {
        Err(ErrorOut { kind: "internal".into(), message: "操作の実行中にエラーが起きました".into() })
    })
}

fn actor_id() -> String {
    std::env::var("DM_ACTOR_ID")
        .or_else(|_| std::env::var("USERNAME"))
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".into())
}

fn workspace_arg(args: &[String]) -> Result<PathBuf, String> {
    let mut it = args.iter();
    let mut path = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "-w" | "--workspace" => path = Some(PathBuf::from(it.next().ok_or("--workspace に値がありません")?)),
            "-h" | "--help" => {
                return Err("Usage: dm-gui [--workspace <workspace.toml>]\nDM_WORKSPACE も使えます。".into());
            }
            other => return Err(format!("不明な引数です: {other}")),
        }
    }
    Ok(path.unwrap_or_else(Workspace::default_path))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let workspace = match workspace_arg(&args) {
        Ok(p) => p,
        Err(m) => {
            eprintln!("{m}");
            std::process::exit(2);
        }
    };
    let gui = Gui { workspace, actor: Actor { kind: ActorKind::Human, id: actor_id() }, write_lock: Mutex::new(()) };
    tauri::Builder::default()
        .manage(Arc::new(gui))
        .setup(|app| {
            let _ = APP.set(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![ops, session, run])
        .run(tauri::generate_context!())
        .expect("GUI を起動できません");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gui(ws: PathBuf) -> Gui {
        Gui { workspace: ws, actor: Actor { kind: ActorKind::Human, id: "t".into() }, write_lock: Mutex::new(()) }
    }

    #[test]
    fn lists_ops_without_credential_helper() {
        let list = op_list();
        assert!(list.iter().any(|o| o.name == "change.approve" && !o.ai));
        assert!(list.iter().any(|o| o.name == "change.diff"));
        assert!(!list.iter().any(|o| o.name == "git.credential"));
        let v = serde_json::to_value(&list[0]).unwrap();
        assert!(v["input"]["type"] == "object" && v["access"].is_string(), "{v}");
    }

    #[test]
    fn runs_ops_as_gui() {
        let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/workspace.toml");
        let g = gui(examples);
        let projects = run_op(&g, "project.list", &json!({})).unwrap();
        assert!(projects.as_array().is_some_and(|p| p.len() == 3), "{projects}");
        let e = run_op(&g, "git.credential", &json!({ "project": "billing" })).unwrap_err();
        assert_eq!(e.kind, "denied");
        let e = run_op(&g, "nope.nope", &json!({})).unwrap_err();
        assert_eq!(e.kind, "not_found");
        let e = run_op(&g, "system.show", &json!({ "project": "billing" })).unwrap_err();
        assert_eq!(e.kind, "invalid", "{}", e.message);
    }

    #[test]
    fn parses_args() {
        assert_eq!(workspace_arg(&["-w".into(), "x.toml".into()]).unwrap(), PathBuf::from("x.toml"));
        assert!(workspace_arg(&["--bogus".into()]).is_err());
        assert!(workspace_arg(&["-w".into()]).is_err());
    }
}
