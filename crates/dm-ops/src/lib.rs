//! 操作の定義と実行（docs/design.md 4.3）。
//!
//! 操作は [`registry`] に 1 回だけ定義する。CLI のサブコマンド、MCP のツール、GUI のコマンドは
//! ここから作り、入口ごとの機能差や権限の抜け道を作らない。
//!
//! [`execute`] は必ず次の順で処理する。
//! 1. 操作の存在確認
//! 2. 入口ごとの公開範囲の確認（AI に公開しない操作は MCP から呼べない）
//! 3. 入力の検証（JSON Schema の部分集合）
//! 4. 実行
//! 5. 監査ログへの記録（プロジェクトの操作は `state/projects/<project>/audit.jsonl`）

mod auth;
mod change;
mod connect;
mod envs;
mod image;
mod inventory;
mod lines;
mod ops;
mod release;
mod schema;
mod setup;
mod stores;
mod structure;

use dm_core::audit::{self, Actor, AuditRecord};
use dm_core::workspace::Workspace;
use dm_core::{Error, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;

pub use schema::validate;

/// 入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Cli,
    Mcp,
    Gui,
}

impl Channel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Channel::Cli => "cli",
            Channel::Mcp => "mcp",
            Channel::Gui => "gui",
        }
    }
}

/// 操作が及ぼす影響。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// 読み取りのみ（状態を変えない。外部への問い合わせは含みうる）
    Read,
    /// 手元の状態だけを変える（ツールが管理する clone、スキャン結果、ファイルの作成）。リモートへの書き込みはしない
    LocalWrite,
    /// リモート（git ホスティングなど）へ書き込む（publish）。取り消しが難しい
    RemoteWrite,
}

pub struct Context {
    pub ws: Workspace,
    pub actor: Actor,
    pub channel: Channel,
    /// 人への通知（デバイス認可のコードの表示など）。CLI は標準エラーに出す
    pub notify: fn(&str),
}

fn ignore(_: &str) {}

impl Context {
    pub fn new(ws: Workspace, actor: Actor, channel: Channel) -> Context {
        Context { ws, actor, channel, notify: ignore }
    }
}

/// 操作の定義。
pub struct Op {
    /// `noun.verb`
    pub name: &'static str,
    pub summary: &'static str,
    pub access: Access,
    /// AI（MCP）に公開するか
    pub ai: bool,
    /// 入力の JSON Schema
    pub input: fn() -> Value,
    pub handler: fn(&Context, &Value) -> Result<Value>,
}

impl Op {
    /// MCP のツール名（`.` は使えないクライアントがあるため `_` にする）。
    pub fn tool_name(&self) -> String {
        self.name.replace('.', "_")
    }
}

pub fn registry() -> Vec<Op> {
    let mut all = ops::all();
    all.extend(change::all());
    all.extend(auth::all());
    all.extend(inventory::all());
    all.extend(structure::all());
    all.extend(setup::all());
    all.extend(connect::all());
    all.extend(envs::all());
    all.extend(stores::all());
    all.extend(lines::all());
    all.extend(release::all());
    all
}

pub fn find(name: &str) -> Option<Op> {
    registry().into_iter().find(|o| o.name == name || o.tool_name() == name)
}

fn audit_path(ws: &Workspace, project: Option<&str>) -> PathBuf {
    match project {
        Some(p) if dm_core::id::is_valid_id(p) && ws.entry(p).is_ok() => ws.project_state_dir(p).join("audit.jsonl"),
        _ => ws.state_dir.join("audit.jsonl"),
    }
}

/// 操作を実行する。
pub fn execute(ctx: &Context, name: &str, input: &Value) -> Result<Value> {
    let op = find(name)
        .ok_or_else(|| Error::not_found(dm_core::tr!("操作 {name} はありません", "There is no operation {name}")))?;
    let input = if input.is_null() { Value::Object(Default::default()) } else { input.clone() };
    let project = input.get("project").and_then(Value::as_str).map(str::to_string);

    let result = if ctx.channel == Channel::Mcp && !op.ai {
        Err(Error::denied(dm_core::tr!(
            "{} は AI（MCP）には公開していません",
            "{} is not exposed to AI (MCP)",
            op.name
        )))
    } else {
        validate(&(op.input)(), &input).and_then(|_| (op.handler)(ctx, &input))
    };

    let record = AuditRecord {
        seq: 0,
        prev: String::new(),
        at: dm_core::time::now_utc(),
        actor: ctx.actor.clone(),
        channel: ctx.channel.as_str().into(),
        project: project.clone(),
        op: op.name.into(),
        input,
        result: match &result {
            Ok(_) => "ok".into(),
            Err(e) if e.kind == dm_core::error::ErrorKind::Denied => "denied".into(),
            Err(_) => "error".into(),
        },
        message: result.as_ref().err().map(|e| e.message.clone()),
        hash: String::new(),
    };
    let logged = audit::append(&audit_path(&ctx.ws, project.as_deref()), record);
    if let Err(e) = logged
        && op.access != Access::Read
        && result.is_ok()
    {
        return Err(Error::io(dm_core::tr!(
            "操作は完了しましたが、監査ログに記録できませんでした: {}",
            "The operation completed, but it could not be recorded in the audit log: {}",
            e.message
        )));
    }
    result
}

#[cfg(test)]
mod tests;
