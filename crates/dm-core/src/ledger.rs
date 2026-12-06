//! 更新履歴の台帳（`systems/<system>/ledger.jsonl`、追記のみ、ハッシュチェーン）。docs/design.md 5.6。
//!
//! 監査ログ（[`crate::audit`]）が「ツールで行った操作」をワークスペースに記録するのに対し、
//! 台帳は「システムに何が起きたか（提案・検証・承認・publish）」を管理リポジトリに記録し、git で共有する。

use crate::audit::Actor;
use crate::error::{Error, Result};
use crate::id::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LedgerEntry {
    pub seq: u64,
    pub prev: String,
    pub at: String,
    pub project: String,
    /// システム ID。ハッシュの対象なので、記録の上の名前は `app` のまま（docs/adr/0013）
    pub app: String,
    pub env: Option<String>,
    pub actor: Actor,
    /// `change.propose` / `change.validate` / `change.approve` / `publish.run` など
    pub op: String,
    pub change: Option<String>,
    pub result: String,
    /// 根拠（CVE、KEV、ビルド結果、push 先など）
    pub evidence: Value,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
}

const GENESIS: &str = "sha256:0";

fn entry_hash(e: &LedgerEntry) -> String {
    let mut copy = e.clone();
    copy.hash = String::new();
    format!("sha256:{}", sha256_hex(serde_json::to_string(&copy).unwrap_or_default().as_bytes()))
}

fn read_all(path: &Path) -> Result<Vec<LedgerEntry>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path).map_err(|e| Error::io_at(path, e))?;
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            serde_json::from_str(l)
                .map_err(|e| Error::invalid(dm_core::tr!("{} {} 行目: {e}", "{} line {}: {e}", path.display(), i + 1)))
        })
        .collect()
}

/// 1 件追記する。
pub fn append(path: &Path, mut entry: LedgerEntry) -> Result<LedgerEntry> {
    // 台帳は管理リポジトリ（git）の中にあるので、ロックファイルは一時ディレクトリに置く
    let _lock = crate::lock::exclusive(&crate::lock::in_temp(path))?;
    let last = read_all(path)?.pop();
    entry.seq = last.as_ref().map(|e| e.seq + 1).unwrap_or(1);
    entry.prev = last.map(|e| e.hash).unwrap_or_else(|| GENESIS.into());
    entry.hash = entry_hash(&entry);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    let line = serde_json::to_string(&entry).map_err(|e| Error::invalid(e.to_string()))?;
    let mut f = OpenOptions::new().create(true).append(true).open(path).map_err(|e| Error::io_at(path, e))?;
    writeln!(f, "{line}").map_err(|e| Error::io_at(path, e))?;
    Ok(entry)
}

/// チェーンを検証し、全件を返す。
pub fn verify(path: &Path) -> Result<Vec<LedgerEntry>> {
    let entries = read_all(path)?;
    let mut prev = GENESIS.to_string();
    for e in &entries {
        if e.prev != prev {
            return Err(Error::invalid(dm_core::tr!(
                "{}: seq {} が前の記録とつながっていません",
                "{}: seq {} is not chained to the previous record",
                path.display(),
                e.seq
            )));
        }
        if e.hash != entry_hash(e) {
            return Err(Error::invalid(dm_core::tr!(
                "{}: seq {} の内容がハッシュと一致しません",
                "{}: the content of seq {} does not match the hash",
                path.display(),
                e.seq
            )));
        }
        prev = e.hash.clone();
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::ActorKind;

    #[test]
    fn appends_and_verifies() {
        let path = std::env::temp_dir().join(format!("dm-ledger-test-{}.jsonl", std::process::id()));
        let _ = fs::remove_file(&path);
        let e = |op: &str| LedgerEntry {
            seq: 0,
            prev: String::new(),
            at: "t".into(),
            project: "p".into(),
            app: "a".into(),
            env: None,
            actor: Actor { kind: ActorKind::Human, id: "h".into() },
            op: op.into(),
            change: Some("CR-1".into()),
            result: "ok".into(),
            evidence: serde_json::json!({ "cve": ["CVE-1"] }),
            hash: String::new(),
        };
        append(&path, e("change.propose")).unwrap();
        append(&path, e("publish.run")).unwrap();
        assert_eq!(verify(&path).unwrap().len(), 2);
        let text = fs::read_to_string(&path).unwrap().replace("CVE-1", "CVE-2");
        fs::write(&path, text).unwrap();
        assert!(verify(&path).is_err());
        fs::remove_file(&path).ok();
    }
}
