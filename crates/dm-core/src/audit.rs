//! 監査ログ（追記のみ、ハッシュチェーン）。docs/design.md 5.6、11。
//!
//! 1 行 1 件の JSON Lines。各行は前の行のハッシュ（`prev`）を含み、自分のハッシュ（`hash`）は
//! `hash` を除いた内容から計算する。途中の行を書き換えると [`verify`] で検出できる。

use crate::error::{Error, Result};
use crate::id::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

/// 操作主体の種別。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    Human,
    Agent,
    Ci,
}

impl ActorKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "human" => Self::Human,
            "agent" => Self::Agent,
            "ci" => Self::Ci,
            _ => return None,
        })
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AuditRecord {
    pub seq: u64,
    pub prev: String,
    pub at: String,
    pub actor: Actor,
    /// 入口（`cli` / `mcp` / `gui`）
    pub channel: String,
    pub project: Option<String>,
    pub op: String,
    pub input: Value,
    /// `ok` / `error` / `denied`
    pub result: String,
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
}

const GENESIS: &str = "sha256:0";

fn record_hash(r: &AuditRecord) -> String {
    let mut copy = r.clone();
    copy.hash = String::new();
    let body = serde_json::to_string(&copy).unwrap_or_default();
    format!("sha256:{}", sha256_hex(body.as_bytes()))
}

fn last_record(path: &Path) -> Result<Option<AuditRecord>> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(path).map_err(|e| Error::io_at(path, e))?;
    match text.lines().rev().find(|l| !l.trim().is_empty()) {
        None => Ok(None),
        Some(line) => serde_json::from_str(line).map(Some).map_err(|e| {
            Error::invalid(dm_core::tr!(
                "{}: 監査ログの最終行を読めません: {e}",
                "{}: cannot read the last line of the audit log: {e}",
                path.display()
            ))
        }),
    }
}

/// 1 件追記する。`seq`・`prev`・`hash` はここで埋める。
pub fn append(path: &Path, mut record: AuditRecord) -> Result<AuditRecord> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    // 最終行の読み取りから追記までを、他のプロセス（GUI・CLI・MCP）と排他する
    let _lock = crate::lock::exclusive(&crate::lock::beside(path))?;
    let last = last_record(path)?;
    record.seq = last.as_ref().map(|r| r.seq + 1).unwrap_or(1);
    record.prev = last.map(|r| r.hash).unwrap_or_else(|| GENESIS.to_string());
    record.hash = record_hash(&record);
    let line = serde_json::to_string(&record).map_err(|e| Error::invalid(e.to_string()))?;
    let mut f = OpenOptions::new().create(true).append(true).open(path).map_err(|e| Error::io_at(path, e))?;
    writeln!(f, "{line}").map_err(|e| Error::io_at(path, e))?;
    Ok(record)
}

/// チェーンを検証する。問題が無ければ件数を返す。
pub fn verify(path: &Path) -> Result<u64> {
    if !path.is_file() {
        return Ok(0);
    }
    let text = fs::read_to_string(path).map_err(|e| Error::io_at(path, e))?;
    let mut prev = GENESIS.to_string();
    let mut count = 0;
    for (i, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let r: AuditRecord = serde_json::from_str(line)
            .map_err(|e| Error::invalid(dm_core::tr!("{} 行目を読めません: {e}", "Cannot read line {}: {e}", i + 1)))?;
        if r.prev != prev {
            return Err(Error::invalid(dm_core::tr!(
                "{} 行目（seq {}）: 前の行とつながっていません",
                "Line {} (seq {}): not chained to the previous line",
                i + 1,
                r.seq
            )));
        }
        if r.hash != record_hash(&r) {
            return Err(Error::invalid(dm_core::tr!(
                "{} 行目（seq {}）: 内容がハッシュと一致しません",
                "Line {} (seq {}): the content does not match the hash",
                i + 1,
                r.seq
            )));
        }
        prev = r.hash;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(op: &str) -> AuditRecord {
        AuditRecord {
            seq: 0,
            prev: String::new(),
            at: "2026-12-03T00:00:00Z".into(),
            actor: Actor { kind: ActorKind::Agent, id: "test".into() },
            channel: "cli".into(),
            project: Some("demo".into()),
            op: op.into(),
            input: serde_json::json!({}),
            result: "ok".into(),
            message: None,
            hash: String::new(),
        }
    }

    #[test]
    fn chains_and_detects_tampering() {
        let path = std::env::temp_dir().join(format!("dm-audit-test-{}.jsonl", std::process::id()));
        let _ = fs::remove_file(&path);
        append(&path, rec("a")).unwrap();
        let second = append(&path, rec("b")).unwrap();
        assert_eq!(second.seq, 2);
        assert_eq!(verify(&path).unwrap(), 2);

        let text = fs::read_to_string(&path).unwrap().replace("\"op\":\"a\"", "\"op\":\"x\"");
        fs::write(&path, text).unwrap();
        assert!(verify(&path).is_err());
        fs::remove_file(&path).ok();
    }
}
