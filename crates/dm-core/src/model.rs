//! 管理リポジトリのファイル形式（TOML）。
//!
//! 打ち間違いを早く見つけるため、原則として未知のキーはエラーにする（`deny_unknown_fields`）。
//! 接続先ごとに項目が変わる認証設定などは表（`toml::Table`）のまま受け取る。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `project.toml`
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    /// プロジェクト ID（`[a-z0-9][a-z0-9_-]*`）
    pub id: String,
    /// 表示名
    pub name: Option<String>,
    pub description: Option<String>,
    /// 環境の並び。先頭から順に昇格する（例: dev → test → stage → prod）
    pub environments: Vec<String>,
}

/// `envs/<env>.toml`
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct EnvFile {
    /// 表示名
    pub name: Option<String>,
    pub description: Option<String>,
    /// 本番環境か（承認ゲートの既定やポリシーで使う。環境名では判定しない）
    #[serde(default)]
    pub production: bool,
    /// この環境へ publish できるロール
    #[serde(default)]
    pub publish_roles: Vec<String>,
    /// publish 前に必要な人の承認数
    #[serde(default)]
    pub approvals: u32,
    /// 署名の無い承認記録も数える（既定は署名付きコミットの承認だけを数える。docs/design.md 9.3）
    #[serde(default)]
    pub allow_unsigned_approvals: bool,
}

/// git ホスティングの種類（docs/adr/0005-forge-abstraction.md）。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum ForgeKind {
    Github,
    Gitlab,
    AzureDevops,
    Codecommit,
    Bitbucket,
    Gitea,
    Generic,
}

impl ForgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ForgeKind::Github => "github",
            ForgeKind::Gitlab => "gitlab",
            ForgeKind::AzureDevops => "azure-devops",
            ForgeKind::Codecommit => "codecommit",
            ForgeKind::Bitbucket => "bitbucket",
            ForgeKind::Gitea => "gitea",
            ForgeKind::Generic => "generic",
        }
    }
}

/// `forges/<forge-id>.toml`
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ForgeFile {
    pub kind: ForgeKind,
    pub description: Option<String>,
    /// 接続先の URL（例: `https://dev.azure.com/example-org`）。generic では clone URL の前半
    pub base_url: Option<String>,
    /// AWS CodeCommit のリージョン
    pub region: Option<String>,
    /// 認証の設定（`method = "entra" | "pat" | "ssh" | "sigv4" | "github-app" | "token"` など）。
    /// P0 では読み込むだけで使わない（git の認証はユーザーの git 設定に従う）
    #[serde(default)]
    pub auth: toml::Table,
}

/// クラウドの種類。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CloudKind {
    Aws,
    Azure,
}

/// `clouds/<cloud-id>.toml`（P0 では読み込むだけ）
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CloudFile {
    pub kind: CloudKind,
    pub description: Option<String>,
    #[serde(flatten)]
    pub settings: toml::Table,
}

/// リポジトリの役割（docs/design.md 5.2）。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RepoRole {
    /// 開発のリポジトリ。更新の提案はここに対して行う
    #[default]
    Source,
    /// CD が監視するリポジトリ。publish はここへの push
    Deploy,
}

/// リポジトリのリモート。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RemoteDef {
    /// git のリモート名（例: `origin`）
    pub name: String,
    /// Forge 接続の ID（`forges/<id>.toml`）
    pub forge: String,
    /// Forge 内のパス（例: `project-x/_git/web-api`）
    pub path: String,
    /// 正とするリモートか
    #[serde(default)]
    pub primary: bool,
}

/// `apps/<app>/app.toml` の `[[repo]]`
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RepoDef {
    pub id: String,
    #[serde(default)]
    pub role: RepoRole,
    /// 既定のブランチ（省略時はリモートの既定ブランチ）
    pub branch: Option<String>,
    /// 更新アダプタ（`maven`）
    pub updater: Option<String>,
    /// 更新アダプタの設定
    #[serde(default)]
    pub update: UpdateSettings,
    /// スキャンする入力ファイル（リポジトリからの相対パス）。省略時は自動検出
    #[serde(default)]
    pub scan: Vec<String>,
    #[serde(default)]
    pub remotes: Vec<RemoteDef>,
}

/// 更新アダプタの設定（`[repo.update]`）。
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct UpdateSettings {
    /// ビルドに使う JDK のメジャー版（maven）。ワークスペースの `[jdk]` から場所を引く
    pub jdk: Option<u32>,
    /// 脆弱性の修正のために許す更新の大きさ（`OFF` / `PATCH_ONLY` / `MINOR` / `MAJOR`）
    pub security_fix_policy: Option<String>,
    /// 依存ごとの更新の範囲（`groupId:artifactId` → `PATCH_ONLY` / `MINOR` / `MAJOR`）
    #[serde(default)]
    pub policy: std::collections::BTreeMap<String, String>,
}

/// `roles.toml` の `[[assign]]`（docs/design.md 9.2）。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RoleAssign {
    /// `user:<id>` / `agent:<id>` / `ci:<id>`。`*` を使える（例: `agent:*`）
    pub principal: String,
    pub roles: Vec<String>,
}

/// `roles.toml`
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct RolesFile {
    #[serde(default)]
    pub assign: Vec<RoleAssign>,
}

/// `apps/<app>/app.toml`
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct AppFile {
    /// 表示名
    pub name: Option<String>,
    pub description: Option<String>,
    /// この App が存在する環境。省略時はプロジェクトの全環境
    pub envs: Option<Vec<String>>,
    #[serde(rename = "repo", default)]
    pub repos: Vec<RepoDef>,
}

/// publish の方式（docs/design.md 5.5）。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PublishMode {
    Branch,
    Tag,
    PullRequest,
    Mirror,
}

/// Deployment の反映先。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct PublishTarget {
    /// push 先のリポジトリ（同じ App の `[[repo]]` の id）
    pub repo: String,
    /// push 先のリモート名（省略時は primary）
    pub remote: Option<String>,
    pub mode: PublishMode,
    /// `branch` / `pull-request` / `mirror` の対象ブランチ
    pub branch: Option<String>,
    /// `tag` のタグ名の形（例: `web-api/{date}-{seq}`）
    pub tag_pattern: Option<String>,
}

/// `apps/<app>/deploy/<env>.toml`
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct DeployFile {
    pub description: Option<String>,
    /// 使う設定 overlay（`config/overlays/<name>`）。省略時は環境名
    pub overlay: Option<String>,
    pub target: Option<PublishTarget>,
}

/// 設定キーの属性（`apps/<app>/config.schema.toml` の `[keys."<pattern>"]`）。
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KeyAttr {
    pub description: Option<String>,
    /// 環境ごとに違って当然のキー（正規化差分から除く）
    #[serde(default)]
    pub env_specific: bool,
    /// シークレット。値は持たず参照（`aws-sm://` など）だけを書く
    #[serde(default)]
    pub secret: bool,
    /// これらの環境の間で値が一致すべき
    #[serde(default)]
    pub must_equal: Vec<String>,
}

/// `apps/<app>/config.schema.toml`
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct SchemaFile {
    /// キーのパターン → 属性。パターンは `key`、`file:key` のどちらでもよく、`*` を使える
    #[serde(default)]
    pub keys: BTreeMap<String, KeyAttr>,
}
