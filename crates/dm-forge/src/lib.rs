//! git ホスティングのアダプタ（docs/design.md 6、docs/adr/0005-forge-abstraction.md）。
//!
//! git の操作（clone / fetch / push）は全ホスティング共通で system git を使い、
//! ホスティングの差は「リモート URL」「認証」「API で得る付加機能（capability）」に閉じ込める。
//!
//! PR の作成・取得と PR の承認の取得は [`api`]（P1b。github / azure-devops / codecommit）。
//! ブランチ保護・CI 状態は今後（`planned`）。

pub mod api;

use dm_core::model::{ForgeFile, ForgeKind};
use dm_core::{Error, Result};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Git,
    PullRequest,
    ApprovalRead,
    BranchProtectionRead,
    CiStatusRead,
    CommitSignature,
}

pub const ALL_CAPABILITIES: [Capability; 6] = [
    Capability::Git,
    Capability::PullRequest,
    Capability::ApprovalRead,
    Capability::BranchProtectionRead,
    Capability::CiStatusRead,
    Capability::CommitSignature,
];

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// 使える
    Available,
    /// ホスティングは対応しているが、このツールは未実装
    Planned,
    /// 一部のみ（CodeCommit の承認ルールテンプレートなど）
    Partial,
    /// ホスティングに機能が無い。ツール独自の仕組みで代替する
    Unsupported,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityStatus {
    pub capability: Capability,
    pub support: Support,
}

/// ホスティングの種類ごとの capability（docs/design.md 6.2 の表）。
pub fn capabilities(kind: ForgeKind) -> Vec<CapabilityStatus> {
    use Capability::*;
    ALL_CAPABILITIES
        .iter()
        .map(|&capability| {
            let support = match (kind, capability) {
                (_, Git) => Support::Available,
                (ForgeKind::Github | ForgeKind::AzureDevops | ForgeKind::Codecommit, PullRequest | ApprovalRead) => {
                    Support::Available
                }
                // ローカルの `git verify-commit` で代替できる
                (ForgeKind::Generic, CommitSignature) => Support::Planned,
                (ForgeKind::Generic, _) => Support::Unsupported,
                (ForgeKind::Codecommit, BranchProtectionRead) => Support::Partial,
                (ForgeKind::Codecommit, CiStatusRead) => Support::Unsupported,
                _ => Support::Planned,
            };
            CapabilityStatus { capability, support }
        })
        .collect()
}

/// `path` がそのまま使える URL（スキーム付き、または scp 形式の SSH）か。
fn is_full_url(path: &str) -> bool {
    path.contains("://") || (path.contains('@') && path.contains(':') && !path.contains('\\'))
}

fn join(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

fn with_git_suffix(url: String) -> String {
    if url.ends_with(".git") { url } else { format!("{url}.git") }
}

/// リモートの URL を作る。
///
/// - `path` が完全な URL（`https://…`、`ssh://…`、`git@host:…`）ならそのまま使う
/// - generic の `base_url` がローカルの相対パスなら、管理リポジトリからの相対として解決する
pub fn remote_url(forge: &ForgeFile, path: &str, project_root: &Path) -> Result<String> {
    if is_full_url(path) {
        return Ok(path.to_string());
    }
    let base = forge.base_url.as_deref();
    Ok(match forge.kind {
        ForgeKind::Generic => match base {
            None => path.to_string(),
            Some(b) if is_full_url(b) => join(b, path),
            Some(b) => {
                let base_path = Path::new(b);
                let base_path =
                    if base_path.is_absolute() { base_path.to_path_buf() } else { project_root.join(base_path) };
                base_path.join(path).to_string_lossy().replace('\\', "/")
            }
        },
        ForgeKind::Github => with_git_suffix(join(base.unwrap_or("https://github.com"), path)),
        ForgeKind::Bitbucket => with_git_suffix(join(base.unwrap_or("https://bitbucket.org"), path)),
        ForgeKind::Gitlab | ForgeKind::Gitea => with_git_suffix(join(
            base.ok_or_else(|| {
                Error::invalid(dm_core::tr!("{} には base_url が必要です", "{} requires base_url", forge.kind.as_str()))
            })?,
            path,
        )),
        ForgeKind::AzureDevops => join(
            base.ok_or_else(|| {
                Error::invalid(
                    dm_core::text!("azure-devops には base_url が必要です", "azure-devops requires base_url").get(),
                )
            })?,
            path,
        ),
        ForgeKind::Codecommit => {
            let region = forge.region.as_deref().ok_or_else(|| {
                Error::invalid(dm_core::text!("codecommit には region が必要です", "codecommit requires region").get())
            })?;
            let host =
                base.map(str::to_string).unwrap_or_else(|| format!("https://git-codecommit.{region}.amazonaws.com"));
            join(&join(&host, "v1/repos"), path)
        }
    })
}

/// リモートの clone / push の URL（`url` があればそれを、無ければ Forge 接続と `path` から作る）。
pub fn remote_def_url(forge: &ForgeFile, def: &dm_core::model::RemoteDef, project_root: &Path) -> Result<String> {
    match &def.url {
        Some(u) => Ok(u.clone()),
        None => remote_url(forge, &def.path, project_root),
    }
}

/// URL から資格情報（`user:pass@`）を取り除く（表示・記録用）。
pub fn redact_url(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://")
        && let Some((userinfo, host)) = rest.split_once('@')
        && !userinfo.contains('/')
    {
        let user = userinfo.split(':').next().unwrap_or("");
        return if userinfo.contains(':') { format!("{scheme}://{user}:***@{host}") } else { url.to_string() };
    }
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forge(kind: ForgeKind, base: Option<&str>, region: Option<&str>) -> ForgeFile {
        ForgeFile {
            kind,
            description: None,
            base_url: base.map(str::to_string),
            region: region.map(str::to_string),
            api_url: None,
            auth: Default::default(),
        }
    }

    #[test]
    fn builds_remote_urls() {
        let root = Path::new("/mgmt");
        let cases = [
            (forge(ForgeKind::Github, None, None), "org/repo", "https://github.com/org/repo.git"),
            (
                forge(ForgeKind::Gitlab, Some("https://gl.example.com/"), None),
                "g/r.git",
                "https://gl.example.com/g/r.git",
            ),
            (
                forge(ForgeKind::AzureDevops, Some("https://dev.azure.com/example-org"), None),
                "project-x/_git/web-api",
                "https://dev.azure.com/example-org/project-x/_git/web-api",
            ),
            (
                forge(ForgeKind::Codecommit, None, Some("ap-northeast-1")),
                "web-api-delivery",
                "https://git-codecommit.ap-northeast-1.amazonaws.com/v1/repos/web-api-delivery",
            ),
            (forge(ForgeKind::Bitbucket, None, None), "ws/repo", "https://bitbucket.org/ws/repo.git"),
            (
                forge(ForgeKind::Generic, Some("https://git.example.com/scm"), None),
                "a.git",
                "https://git.example.com/scm/a.git",
            ),
            (forge(ForgeKind::Generic, None, None), "git@git.example.com:team/a.git", "git@git.example.com:team/a.git"),
            (forge(ForgeKind::Github, None, None), "ssh://git@github.com/o/r.git", "ssh://git@github.com/o/r.git"),
        ];
        for (f, path, want) in cases {
            assert_eq!(remote_url(&f, path, root).unwrap(), want, "{:?} {path}", f.kind);
        }
        let local = remote_url(&forge(ForgeKind::Generic, Some("../remotes"), None), "a.git", root).unwrap();
        assert!(local.ends_with("/mgmt/../remotes/a.git"), "{local}");
        assert!(remote_url(&forge(ForgeKind::AzureDevops, None, None), "x", root).is_err());
    }

    #[test]
    fn capability_table() {
        let generic = capabilities(ForgeKind::Generic);
        assert_eq!(generic[0], CapabilityStatus { capability: Capability::Git, support: Support::Available });
        assert!(generic.iter().any(|c| c.capability == Capability::PullRequest && c.support == Support::Unsupported));
        let cc = capabilities(ForgeKind::Codecommit);
        assert!(cc.iter().any(|c| c.capability == Capability::CiStatusRead && c.support == Support::Unsupported));
        assert!(cc.iter().any(|c| c.capability == Capability::PullRequest && c.support == Support::Available));
    }

    #[test]
    fn redacts_credentials() {
        assert_eq!(redact_url("https://user:tok@host/x"), "https://user:***@host/x");
        assert_eq!(redact_url("https://user@host/x"), "https://user@host/x");
        assert_eq!(redact_url("git@host:x"), "git@host:x");
    }
}
