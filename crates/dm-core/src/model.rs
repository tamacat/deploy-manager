//! 管理リポジトリのファイル形式（TOML）。
//!
//! 打ち間違いを早く見つけるため、原則として未知のキーはエラーにする（`deny_unknown_fields`）。
//! 接続先ごとに項目が変わる認証設定などは表（`toml::Table`）のまま受け取る。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 文字列 1 つか、文字列の配列を読む（設定で 1 つのときは配列にしなくてよい値）
pub fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

/// `project.toml`
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    /// プロジェクト ID（`[a-z0-9][a-z0-9_-]*`）
    pub id: String,
    /// 表示名
    pub name: Option<String>,
    pub description: Option<String>,
    /// 環境の並び。先頭から順に昇格する（例: dev → test → stage → prod）。
    /// 環境へ反映しないプロジェクト（OSS の配布物など）では空でよい（docs/adr/0012）
    #[serde(default)]
    pub environments: Vec<String>,
    /// 提案者自身の承認を認める（1 人で保守するプロジェクト向け。docs/design.md 9.3）。
    /// 既定は認めない（職務の分離）。認めた承認は記録に `self_approval = true` を残す
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub self_approval: bool,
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
    /// 承認として数えるもの（`signed-commit` = ツール独自の署名付き承認記録、`forge-pr` = レビュー用 PR の承認）。
    /// 省略時は `["signed-commit"]`
    #[serde(default)]
    pub approval_sources: Vec<String>,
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
    /// REST API の URL（省略時は種類と base_url から決める。GitHub Enterprise Server やテストで指定する）
    pub api_url: Option<String>,
    /// 認証の設定（docs/design.md 6.3）。`method` は次のいずれか
    /// - `entra`（`cloud` = Azure のクラウド ID）: Entra ID のトークン。git にも dm が資格情報を渡す
    /// - `sigv4`（`cloud` = AWS のクラウド ID、`role`）: IAM の一時認証情報。git にも dm が資格情報を渡す
    /// - `token`（`env` = トークンを入れた環境変数名）: PAT など。最終手段
    /// - `git-credential`: ユーザーの git の資格情報ヘルパー（Git Credential Manager など）から取得する
    /// - `ssh`: git は SSH（ユーザーの鍵）。API は使わない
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

/// `registries/<registry-id>.toml`（コンテナレジストリ。docs/adr/0011）
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RegistryFile {
    pub description: Option<String>,
    /// `https://<host>`（例: `https://123456789012.dkr.ecr.ap-northeast-1.amazonaws.com`）
    pub url: String,
    /// トークンサービスがレジストリと別のホストにある場合に許可するホスト（Docker Hub の `auth.docker.io` など）
    #[serde(default)]
    pub token_hosts: Vec<String>,
    /// blob の取得でリダイレクトされる先（CDN。Docker Hub は `*.docker.com`）。観測でイメージのラベルを読むときに使う
    #[serde(default)]
    pub blob_hosts: Vec<String>,
    /// 認証の設定。`method` は次のいずれか
    /// - `ecr`（`cloud` = AWS のクラウド ID、`role`、`region`）: ECR の認可トークン
    /// - `acr`（`cloud` = Azure のクラウド ID）: Entra ID のトークンを ACR のトークンに交換する
    /// - `token`（`env` = トークンを入れた環境変数名、`user`）: PAT など（GHCR など）
    /// - `none`: 認証なし
    #[serde(default)]
    pub auth: toml::Table,
}

/// リポジトリの使われ方（内部の区別。設定には書かない）。ソース管理（`[[source]]`）に書いたものが
/// `Source`、デプロイ管理（`deploy/<env>.toml` の `[git]`）にだけ書いたものが `Deploy`（docs/adr/0013）。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RepoRole {
    /// ソース管理のリポジトリ。観測・スキャン・更新の提案の対象
    #[default]
    Source,
    /// デプロイ管理のリポジトリ（CD が監視する）。反映はここへの push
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
    /// Forge 内のパス（例: `project-x/_git/web-api`）。API（PR など）の対象にもなる
    pub path: String,
    /// clone / push に使う URL（省略時は Forge 接続と path から作る。SSH の URL を使う場合などに指定する）
    pub url: Option<String>,
    /// 正とするリモートか
    #[serde(default)]
    pub primary: bool,
}

/// `systems/<system>/system.toml` の `[[source]]`（ソース管理の連携）。デプロイ管理のリポジトリも、
/// 読み込みのときにこの形にする（`role = Deploy`）。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RepoDef {
    pub id: String,
    #[serde(skip)]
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
    /// スキャンから外すパス（リポジトリからの相対パス。`*` を使える。ディレクトリを書けばその下すべて）。
    /// 成果物に入らない道具の lock（上流のソースにあるアイコン生成の package-lock.json など）を外す
    #[serde(default)]
    pub scan_exclude: Vec<String>,
    /// Go のビルドの対象（`GOOS/GOARCH`。1 つなら文字列、複数なら配列。既定 `linux/amd64`）。Go のツールがあれば、
    /// go.mod の依存のうち、どれかの対象でバイナリに入るものを `go list` で確かめ、どの対象にも入らないものの
    /// Finding を成果物に入らない扱いにする（Linux のイメージと Windows の配布物を作るなら両方を書く）
    #[serde(default, deserialize_with = "one_or_many", skip_serializing_if = "Vec::is_empty")]
    pub go_target: Vec<String>,
    /// Go のビルドタグ（`go build -tags` に渡すもの。すべての対象に使う）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub go_tags: Vec<String>,
    /// Go のビルドする main パッケージ（go.mod のディレクトリからの相対パス。例 `./cmd/zabbix_agent2`）。
    /// 空ならモジュールのすべての main パッケージ
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub go_packages: Vec<String>,
    #[serde(default)]
    pub remotes: Vec<RemoteDef>,
}

/// 更新アダプタの設定（`[source.update]`）。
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

/// `systems/<system>/system.toml`（システム = 管理の単位）
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct AppFile {
    /// 表示名
    pub name: Option<String>,
    pub description: Option<String>,
    /// このシステムが使う環境。省略時はプロジェクトの全環境
    pub envs: Option<Vec<String>>,
    /// ソース管理の連携（ソースのある git リポジトリ）。読み込みのあと、デプロイ管理のリポジトリも加える
    #[serde(rename = "source", default)]
    pub repos: Vec<RepoDef>,
    /// コンテナイメージ（docs/adr/0011）
    #[serde(rename = "image", default)]
    pub images: Vec<ImageDef>,
    /// 系列（docs/adr/0012）。省略時はソースのリポジトリごとに 1 つの系列とみなす
    #[serde(rename = "line", default)]
    pub lines: Vec<LineDef>,
}

/// 系列の状態。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum LineStatus {
    /// 主に開発・リリースしている系列
    #[default]
    Active,
    /// 保守だけを行う系列（修正・依存の更新はする）
    Maintained,
    /// 開発中でまだリリースしていない系列
    Dev,
    /// 保守を終えた系列（更新の提案はしない）
    Eol,
}

/// `systems/<system>/system.toml` の `[[line]]`。系列（バージョンの系統）= ソースのリポジトリ × ブランチ（docs/adr/0012）。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LineDef {
    /// 系列 ID（例: `1.7`、`main`）。英小文字・数字・`.`・`-`・`_`
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    /// ソースのリポジトリ（同じシステムの `[[source]]` の id）
    #[serde(rename = "source")]
    pub repo: String,
    /// ブランチ（省略時はリポジトリの `branch`、それも無ければリモートの既定ブランチ）
    pub branch: Option<String>,
    #[serde(default)]
    pub status: LineStatus,
    /// この系列の版の形（`*` を使える。例: `1.7.*`）。成果物の版やタグを系列に振り分ける
    pub versions: Option<String>,
    /// リリースの git タグの形（`{version}` を 1 つ含む。例: `v{version}`）。タグを打たない系列では省略
    pub release_tag: Option<String>,
    /// 更新アダプタ（省略時はリポジトリの `updater`）
    pub updater: Option<String>,
    /// 更新アダプタの設定（あればリポジトリの `[source.update]` の代わりに使う。系列ごとに JDK が違う場合など）
    pub update: Option<UpdateSettings>,
    /// 取り込んでいる上流の版（例: Zabbix 本体）。まずは新しい版の検出に使う
    #[serde(default)]
    pub upstream: Vec<UpstreamPin>,
    /// この系列から出る成果物
    #[serde(rename = "artifact", default)]
    pub artifacts: Vec<ArtifactDef>,
}

/// 上流の版の固定値（`[[line.upstream]]`）。次のどちらかで読む。
/// - `file` + `key`: リポジトリ内のファイルの `KEY=VALUE`（または `KEY: VALUE`）の行
/// - `path`: リポジトリ内のパスの形（`{version}` を 1 つ含む。例: `sources/zabbix-{version}`）
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct UpstreamPin {
    /// 名前（タグの形の `{upstream.<name>}` で参照する）
    pub name: String,
    /// リポジトリからの相対パス
    pub file: Option<String>,
    pub key: Option<String>,
    /// 版を名前に含むファイル・ディレクトリの形
    pub path: Option<String>,
    /// 上流の git リポジトリ（新しい版をタグから探す。`git ls-remote` で読むだけ）
    pub source: Option<String>,
    /// 上流のタグの形（既定 `{version}`）
    pub source_tag: Option<String>,
    /// 追う版の範囲（glob。既定は今の版の先頭 2 つの数字、例: `7.0.32` → `7.0.*`）
    pub track: Option<String>,
}

/// 成果物の種類。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    /// Maven リポジトリの成果物（`channel` + `coordinates`）
    Maven,
    /// コンテナイメージ（`registry` + `repository` + `tags`）
    Image,
}

/// `[[line.artifact]]`。系列から出る成果物。CI が作ったものを観測して、git のコミット・タグに紐づける。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDef {
    /// 系列内で一意な ID（例: `jar`、`image`、`server`）
    pub id: String,
    pub kind: ArtifactKind,
    /// maven: 置き場（`channels/<id>.toml`）
    pub channel: Option<String>,
    /// maven: `groupId:artifactId`
    pub coordinates: Option<String>,
    /// image: レジストリ（`registries/<id>.toml`）
    pub registry: Option<String>,
    /// image: レジストリ上のリポジトリ名（例: `tamacat/tamacat-httpd`）
    pub repository: Option<String>,
    /// image: タグの形（既定: `["{version}"]`）。`{version}` `{date}` `{upstream.<name>}` を使える。
    /// 置き換えを含まないタグ（`1.7`、`latest`）は動くタグとして扱う
    #[serde(default)]
    pub tags: Vec<String>,
}

/// `channels/<id>.toml`。レジストリ以外の成果物の置き場（docs/adr/0012）。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ChannelFile {
    pub kind: ArtifactKind,
    pub description: Option<String>,
    /// Maven リポジトリの URL（例: `https://repo1.maven.org/maven2/`）
    pub url: String,
}

/// `systems/<system>/system.toml` の `[[image]]`。提案の検証でビルド・スキャンし、反映でレジストリへ送る。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ImageDef {
    pub id: String,
    /// ビルドするソースのリポジトリ（同じシステムの `[[source]]` の id）
    #[serde(rename = "source")]
    pub repo: String,
    /// リポジトリからの相対パス（既定: `Dockerfile`）
    pub dockerfile: Option<String>,
    /// ビルドのコンテキスト（リポジトリからの相対パス。既定: `.`）
    pub context: Option<String>,
    /// 送り先のレジストリ（`registries/<id>.toml`）
    pub registry: String,
    /// レジストリ上のリポジトリ名（例: `billing/web-api`）
    pub repository: String,
    /// 修正版のある脆弱性がこの深刻度以上なら検証を失敗にする（既定: `critical`。`none` で失敗にしない）
    pub fail_on: Option<String>,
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

/// デプロイ管理の git の連携（`deploy/<env>.toml` の `[git]`）。ソースと同じリポジトリなら `source`、
/// 別のリポジトリなら `forge` と `path`（と必要なら `url`）を書く。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct GitDeploy {
    /// ソースと同じリポジトリへ反映する（`[[source]]` の id）
    pub source: Option<String>,
    /// 反映先のリポジトリの git ホスティング（`forges/<id>.toml`）
    pub forge: Option<String>,
    /// git ホスティング内のパス
    pub path: Option<String>,
    /// push に使う URL（省略時は git ホスティングと path から作る）
    pub url: Option<String>,
    /// `source` のリモート名（省略時は primary）
    pub remote: Option<String>,
    pub mode: PublishMode,
    /// `branch` / `pull-request` / `mirror` の対象ブランチ
    pub branch: Option<String>,
    /// `tag` のタグ名の形（例: `web-api/{date}-{seq}`）
    pub tag_pattern: Option<String>,
}

/// 反映先（内部の形。`[git]` を読み込みのときにこの形にする）。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct PublishTarget {
    /// push 先のリポジトリ（システムのリポジトリの id）
    pub repo: String,
    /// push 先のリモート名（省略時は primary）
    pub remote: Option<String>,
    pub mode: PublishMode,
    /// `branch` / `pull-request` / `mirror` の対象ブランチ
    pub branch: Option<String>,
    /// `tag` のタグ名の形（例: `web-api/{date}-{seq}`）
    pub tag_pattern: Option<String>,
}

/// Deployment のイメージの反映先（`[image]`）。digest は環境の間で変えない（タグだけを付ける）。
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ImageTarget {
    /// `[[image]]` の id
    pub image: String,
    /// 付けるタグの形（既定: `["{env}"]`）。`{env}` `{app}` `{cr}` `{date}` `{commit}`（先頭 12 文字）を使える
    #[serde(default)]
    pub tags: Vec<String>,
}

/// `systems/<system>/deploy/<env>.toml`（環境ごとのデプロイ管理）
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct DeployFile {
    pub description: Option<String>,
    /// この環境へ出す系列（`[[line]]` の id）。系列が 1 つなら省略できる
    pub line: Option<String>,
    /// 使う設定 overlay（`config/overlays/<name>`）。省略時は環境名
    pub overlay: Option<String>,
    /// git の反映先の連携
    pub git: Option<GitDeploy>,
    /// git の反映先（`git` から作る内部の形）
    #[serde(skip)]
    pub target: Option<PublishTarget>,
    /// イメージの反映先（`target` と両方あるときは、イメージを先に反映する）
    pub image: Option<ImageTarget>,
}

/// 設定キーの属性（`systems/<system>/config.schema.toml` の `[keys."<pattern>"]`）。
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

/// `systems/<system>/config.schema.toml`
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct SchemaFile {
    /// キーのパターン → 属性。パターンは `key`、`file:key` のどちらでもよく、`*` を使える
    #[serde(default)]
    pub keys: BTreeMap<String, KeyAttr>,
}
