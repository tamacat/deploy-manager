# deploy-manager 設計書

- 状態: ドラフト（v0.1）
- 作成日: 2026-12-03
- 関連: [ADR 一覧](adr/)

---

## 1. 目的とスコープ

### 1.1 目的

AIエージェントと人間が協力して、アプリケーションの更新作業とセキュリティ脆弱性への対応を、**人やAIのスキルに依存せず**、同じ手順・同じ品質で行えるようにする。

### 1.2 基本方針

| 方針 | 内容 |
|---|---|
| 手順をツールに置く | 手順は人の頭やAIのプロンプトではなく、ツールの状態遷移・ポリシー・Playbook に置く |
| 入口の違いだけ | 人は GUI、AI は CLI / MCP。どちらも同じ操作定義（同じ API）を呼ぶ |
| AI は提案、承認はポリシーと人 | AI は検出・提案・検証・記録まで。承認と本番反映はポリシーのゲートで止める |
| すべてを記録 | 誰が（human / agent / ci）、何を、なぜ（根拠）行ったかを改ざん検知可能な形で残す |
| ツール自身も安全に | 低依存・長期サポートの技術を選び、ツール自身の脆弱性も自分で管理する |

### 1.3 スコープ

| 領域 | 含むもの |
|---|---|
| 依存ライブラリ | 脆弱性チェック、最新版チェック、互換性チェック（実ビルド検証）、自動更新 |
| 構成管理 | 反映先（コンテナレジストリ・git・S3 など）、環境（prod / stage / test / dev）、環境変数・環境依存設定、シークレット、複数リポジトリ、SBOM、更新履歴 |
| 差分確認 | git の管理・操作・ビューア、変更差分、環境ごとの差異、環境依存を除いた差異、コミット履歴 |
| コンテナ | ビルド、反映、イメージの脆弱性チェック、シークレットチェック |
| クラウド連携 | AWS（IAM Identity Center のデバイス認可、ロール）、Azure、API キー（最終手段） |
| 実行場所 | クラウド上での自動実行（AI / CI）、ローカル GUI からの実行（人） |

### 1.4 スコープ外（当面）

- アプリケーションの実行基盤そのもの（ECS / EKS / App Service の構築）
- 監視・アラート基盤
- 汎用 CI/CD エンジンの置き換え（既存の CI から呼ばれる側になる）

---

## 2. 既存資産

[`tamacat/dependency-auto-update-tool`](https://github.com/tamacat/dependency-auto-update-tool) に 2 つの資産がある。

| 資産 | 言語 | 内容 | 本ツールでの扱い |
|---|---|---|---|
| dependency-auto-update-tool | Java（JDK 25、実行時依存なし） | Maven の更新候補検出 → `mvn clean verify` で実ビルド検証（GREEN / INCOMPATIBLE / INFRA_FAILURE）→ コミット / プッシュ。脆弱性修正を優先 | **更新アダプタ（Maven）として子プロセスで実行**。JSON レポートを契約とする |
| software-update-checker | Rust + Tauri + Svelte | `core` クレート（Tauri 非依存）で pom / SBOM / 各種 lock を取り込み、OSV・CISA KEV・EPSS・endoflife.date・deps.dev でチェック。`netguard`（通信先の許可リストと流量制御）、通信ログ、Java 要件ナレッジ、SARIF 出力 | **`dm-scan` の基盤として流用**（取り込み、チェック、netguard、通信ログ） |

---

## 3. ドメインモデル

### 3.1 主要な概念

| 概念 | 説明 |
|---|---|
| Project | 管理対象全体。管理リポジトリ 1 つに対応 |
| App | デプロイ単位。1 つ以上のソースリポジトリと成果物を持つ |
| Environment | dev / test / stage / prod など。反映先・クラウドの認証情報・承認ポリシーを持つ |
| Target | 反映先（OCI レジストリ、git リポジトリ / ブランチ、S3 バケット / プレフィックス） |
| Release | 「リポジトリ × コミット」「イメージ digest」「SBOM」「設定ハッシュ」の組。不変 |
| Finding | 検出事項（脆弱性、更新候補、EOL、悪意あるパッケージ、シークレット漏えい、環境ドリフト） |
| ChangeRequest | Finding に対する変更。状態遷移を持つ作業単位 |
| Playbook | 手順の宣言的な定義（ステップ、ゲート、必要な権限） |
| Actor | 操作主体。`human` / `agent` / `ci` の種別とロールを持つ |
| LedgerEntry | 更新履歴の 1 件。追記のみ、ハッシュチェーンで連結 |

### 3.2 ChangeRequest の状態遷移

```
          ┌────────────┐
 Finding →│  detected  │
          └─────┬──────┘
                │ triage（AI が下書き、人が確認。対応しない場合は VEX を記録して closed）
          ┌─────▼──────┐
          │  proposed  │ ブランチ・差分・根拠（CVE / KEV / EPSS / 修正版）
          └─────┬──────┘
                │ validate（ビルド / テスト / イメージスキャン / シークレットスキャン）
          ┌─────▼──────┐   失敗 → rejected（理由: INCOMPATIBLE / INFRA_FAILURE を区別）
          │ validated  │
          └─────┬──────┘
                │ approve（ポリシー評価 + 必要なら人の承認）
          ┌─────▼──────┐
          │  approved  │
          └─────┬──────┘
                │ deploy(env) を dev → test → stage → prod の順に。環境ごとにゲート
          ┌─────▼──────┐
          │ deployed   │ (env ごとの状態を持つ)
          └─────┬──────┘
                │ verify（反映後チェック、SBOM 更新、台帳記録）
          ┌─────▼──────┐
          │  verified  │
          └────────────┘
```

- 遷移はすべて `dm-core` のみが行う。GUI / CLI / MCP は遷移を「要求」するだけ。
- 遷移ごとにポリシー評価を行い、結果（許可 / 拒否と理由）を監査ログに残す。

### 3.3 Playbook

手順を宣言的に書き、誰が実行しても同じ手順・同じゲートを通る。

```toml
# playbooks/vuln-response.toml（例）
name = "vuln-response"
trigger = { finding = ["vulnerability", "malicious"] }

[[step]]
id = "triage"
actor = ["agent", "human"]
outputs = ["fix_version", "reachability_note", "vex_status"]

[[step]]
id = "propose"
action = "update.apply"        # 更新アダプタを呼ぶ
actor = ["agent", "ci"]

[[step]]
id = "validate"
action = ["build.verify", "image.scan", "secret.scan"]
actor = ["agent", "ci"]

[[gate]]
before = "deploy:prod"
require = { approvals = 2, roles = ["dm-deployer-prod"], actor_kind = "human" }

[[gate]]
before = "deploy:*"
require = { findings_max_severity = "medium", kev = false }
```

---

## 4. アーキテクチャ

### 4.1 全体像

```
   人（GUI）            AIエージェント（MCP）       CI / クラウド（CLI, runner）
      │                       │                            │
  ┌───▼────┐            ┌─────▼────┐                 ┌─────▼─────┐
  │ dm-gui │            │  dm-mcp  │                 │ dm-cli /  │
  │ Tauri  │            │  stdio   │                 │ dm-runner │
  └───┬────┘            └─────┬────┘                 └─────┬─────┘
      └──────────────┬────────┴────────────────────────────┘
               ┌─────▼─────┐   操作定義（JSON Schema）から 3 つの入口を生成
               │  dm-ops   │   権限チェック・監査ログはここを必ず通る
               └─────┬─────┘
               ┌─────▼─────┐
               │  dm-core  │   ドメインモデル / 状態遷移 / ポリシー / 台帳
               └─────┬─────┘
   ┌────────┬────────┼─────────┬───────────┬───────────┬──────────┐
┌──▼───┐┌───▼────┐┌──▼───┐┌────▼─────┐┌────▼──────┐┌───▼────┐┌────▼────┐
│dm-   ││dm-     ││dm-git││dm-config ││dm-artifact││dm-cloud││dm-exec  │
│scan  ││update  ││      ││          ││           ││        ││         │
└──┬───┘└───┬────┘└──┬───┘└────┬─────┘└────┬──────┘└───┬────┘└────┬────┘
   │        │        │         │           │           │          │
 OSV/KEV  Java CLI  git      base +      OCI / git   AWS SSO    trivy /
 EPSS/EOL (Maven)   CLI      overlay     / S3        STS/SigV4  gitleaks /
 deps.dev 他アダプタ          secret ref              Azure      buildah 等
```

### 4.2 クレート構成

```
deploy-manager/
  Cargo.toml                 workspace
  crates/
    dm-core/                 ドメインモデル、状態遷移、ポリシー評価、監査ログ、台帳
    dm-ops/                  操作定義（名前・入出力スキーマ・必要権限）と実行
    dm-scan/                 software-update-checker-core を取り込み（取り込み / チェック / netguard / 通信ログ）
    dm-update/               更新アダプタ IF と実装（maven = Java CLI 呼び出し）
    dm-git/                  git 操作、差分、履歴、ビューア用データ
    dm-config/               設定の重ね合わせ、スキーマ、正規化差分、シークレット参照
    dm-artifact/             OCI Distribution API、git への反映、S3 同期
    dm-cloud/                AWS（SSO OIDC / SSO / STS / SigV4）、Azure（デバイスコード / MI）
    dm-exec/                 外部ツールの子プロセス実行（版固定・チェックサム検証・タイムアウト・サンドボックス）
  apps/
    dm-cli/                  `dm <noun> <verb> [--json]`
    dm-mcp/                  MCP サーバ（stdio）
    dm-gui/                  Tauri + Svelte
    dm-runner/               ヘッドレス実行（スケジュール実行、CI からの起動）
```

### 4.3 入口の一本化（`dm-ops`）

- 操作は `dm-ops` に 1 回だけ定義する（名前、説明、入力 / 出力の JSON Schema、必要なロール、AI に公開するか）。
- CLI のサブコマンド、MCP のツール、GUI の Tauri コマンドはここから生成する。**入口ごとの機能差や権限の抜け道を構造的に作らない**。
- 出力は常に構造化データ（JSON）。CLI は `--json` で同じものを出す。

| 操作の例 | 人（GUI） | AI（MCP） | CI |
|---|---|---|---|
| `finding.list` / `finding.show` | ○ | ○ | ○ |
| `diff.env` / `diff.release` / `git.log` | ○ | ○ | ○ |
| `change.propose` / `change.validate` | ○ | ○ | ○ |
| `change.approve` | ○ | **公開しない** | × |
| `deploy.run`（非本番） | ○ | ポリシー次第 | ○ |
| `deploy.run`（本番） | ○（承認済みのみ） | **公開しない** | 承認済みのみ |
| `secret.read` | × | **公開しない** | 反映時の内部処理のみ |

### 4.4 外部ツールの扱い（`dm-exec`）

本体の依存を増やさず機能を足すため、専門ツールは子プロセスで呼ぶ。

| 用途 | 既定候補 | 受け取る形式 |
|---|---|---|
| イメージの脆弱性・SBOM | trivy（または syft + grype） | CycloneDX / SARIF |
| シークレット検出 | gitleaks（または trivy secret） | SARIF |
| コンテナビルド | buildah / podman / docker（環境にあるもの） | 終了コード、digest |
| Maven 更新 | dependency-auto-update-tool | JSON レポート |

- 版を設定ファイルで固定し、**実行前にチェックサム（と署名）を検証**する。
- タイムアウト、作業ディレクトリの分離、環境変数の受け渡しは許可リスト方式。
- スキャン結果は自前のチェック（OSV など）と突き合わせ、Finding に正規化する。

---

## 5. 構成管理

### 5.1 管理リポジトリ（GitOps 型）

共有状態と承認の記録は、まず **git リポジトリと PR** に置く（[ADR-0003](adr/0003-git-as-shared-state.md)）。

```
<管理リポジトリ>/
  dm.toml                              プロジェクト定義
  apps/<app>/app.toml                  ソースリポジトリ、ビルド、成果物、反映先
  apps/<app>/config/base/              共通設定
  apps/<app>/config/overlays/<env>/    環境ごとの上書き
  schema/<app>.config.toml             設定キーの属性
  envs/<env>/env.toml                  反映先、クラウドのアカウント / ロール、承認ポリシー
  playbooks/*.toml                     手順
  policies/*.toml                      ゲートの条件
  releases/<app>/<release-id>.toml     リリースの組（リポジトリ×コミット、digest、設定ハッシュ）
  sbom/<app>/<release-id>.cdx.json     SBOM
  vex/<app>/*.json                     影響なしの判断（OpenVEX / CycloneDX VEX）
  ledger/<app>.jsonl                   更新履歴（追記のみ、ハッシュチェーン）
```

`app.toml` の例:

```toml
name = "web-api"

[[repo]]
id = "api"
url = "https://github.com/example/web-api.git"
branch = "main"
updater = "maven"           # 更新アダプタ

[[repo]]
id = "frontend"
url = "https://github.com/example/web-front.git"
updater = "npm"

[artifact]
kind = "oci"
build = { context = ".", dockerfile = "Dockerfile", repo = "api" }

[target.dev]
kind = "oci"
ref = "123456789012.dkr.ecr.ap-northeast-1.amazonaws.com/web-api"
```

### 5.2 環境依存設定と差分

設定キーにスキーマで属性を付け、差分を 3 つのビューで見せる。

```toml
# schema/web-api.config.toml
[keys."db.url"]
env_specific = true          # 環境ごとに違って当然
[keys."db.password"]
secret = true                # 値は持たない。参照のみ
[keys."feature.new_checkout"]
must_equal = ["stage", "prod"]   # stage と prod で一致すべき
```

| ビュー | 内容 | 用途 |
|---|---|---|
| 素の差分 | 環境間の全差分 | 全体把握 |
| 正規化差分 | `env_specific` と `secret` を除外した差分 | **意図しない環境差（ドリフト）の検出** |
| 昇格差分 | stage → prod で変わるもの（コミット、設定、依存、SBOM の差、イメージ digest） | 本番反映前のレビュー |

- 実際に稼働中の設定（クラウド側）と管理リポジトリの差もドリフトとして Finding にする（P3 以降）。

### 5.3 シークレット

- **値はツールにも管理リポジトリにも置かない**。参照だけを持つ。
  - `aws-sm://<arn>`、`aws-ssm://<name>`、`azure-kv://<vault>/<name>`、`sops://<path>#<key>`
- 反映時にだけ解決し、メモリ上で反映先へ渡す。ログ・レポート・MCP の応答には出さない。
- AI と GUI には **HMAC 指紋**（管理リポジトリごとの鍵で計算）だけを返す。
  - 「prod と dev で同じ値を使っている」「ローテーションされていない」を値を見せずに検出できる。
- ソースやイメージへのシークレット混入は gitleaks / trivy で検出し、Finding にする。

### 5.4 複数リポジトリとリリース

- リリースは「リポジトリ × コミット」の組として固定する（不変）。
- リリースに SBOM・イメージ digest・設定ハッシュを結び付け、どの環境にどのリリースが入っているかを台帳から引ける。

### 5.5 反映（build once, promote by digest）

| 反映先 | 方法 |
|---|---|
| OCI レジストリ | 1 回だけビルドし、環境間は **digest 指定でコピー**（再ビルドしない）。タグは digest への別名 |
| git リポジトリ | deploy ブランチ / タグへの PR を作成。マージで反映 |
| S3 | マニフェスト（パス、サイズ、SHA-256）を作って同期。反映後に検証 |

### 5.6 SBOM と更新履歴

- リリースごとに CycloneDX の SBOM を保存（アプリ依存はアダプタ / スキャナ、イメージは trivy / syft）。
- 保存済みの SBOM を定期的に OSV / KEV と照合し、**新しく公開された脆弱性を既存リリースについても検出**する。
- 対応しない判断（影響なし・到達しない等）は VEX として記録し、次回以降の検出から除く。
- 台帳 `ledger/<app>.jsonl` の 1 件:

```json
{"seq":42,"prev":"sha256:…","at":"2026-12-03T01:23:45Z",
 "actor":{"kind":"agent","id":"claude@runner-1","role":"dm-proposer"},
 "op":"change.validate","change":"CR-0107","result":"validated",
 "evidence":{"cve":["CVE-2026-12345"],"kev":false,"epss":0.12,"build":"GREEN","scan":"sarif:…"}}
```

---

## 6. 差分確認・git ビューア

| 機能 | 内容 |
|---|---|
| リポジトリ一覧 | 管理対象リポジトリのブランチ、未反映コミット、環境ごとの反映済みコミット |
| コミット履歴 | 作成者、署名検証、関連 ChangeRequest / CVE |
| 変更差分 | コミット間、ブランチ間、**リリース間**（複数リポジトリをまとめて） |
| 環境差分 | 5.2 の 3 ビュー |
| 依存差分 | SBOM 同士の差（追加・削除・版の変化・脆弱性の増減） |

- git 操作は **system の git CLI** を呼ぶ（挙動の一致、認証ヘルパー・署名設定の流用）。読み取り専用の高速処理には gix の利用を検討する。

---

## 7. 依存ライブラリの更新と脆弱性対応

### 7.1 更新アダプタ IF

```
detect   → 候補一覧（現行版、候補版、更新の大きさ、修正する脆弱性）
validate → 候補ごとに実ビルド / テスト。GREEN / INCOMPATIBLE / INFRA_FAILURE
apply    → ブランチ作成、コミット、（設定により）プッシュと PR 作成
```

- 入出力は JSON（スキーマを `dm-update` で定義）。言語ごとのアダプタは独立プロセス。
- Maven: dependency-auto-update-tool をそのまま使う（ブランチごとの JDK、版の範囲ポリシー、Java 要件による候補除外を活かす）。
- npm / cargo / pip などは段階的に追加（software-update-checker の取り込み処理で検出、更新は各ツールの CLI）。

### 7.2 優先順位

software-update-checker と同じ順序を基本とする。

1. 悪意あるパッケージ（OSV `MAL-`）
2. CISA KEV に載っているもの
3. 深刻度（CVSS）
4. EPSS
5. EOL が近い / 過ぎたもの
6. 通常の更新

### 7.3 AI の役割（triage）

- 修正版の選定（同じ系列 / 同じメジャー / 系列を問わない）、推移的依存の直し方の案、到達可能性のメモ、VEX の下書き。
- 結果は「提案」として ChangeRequest に添付し、人が GUI で確認する。

---

## 8. 認証・権限・クラウド連携

### 8.1 実行場所ごとの認証

| 実行場所 | AWS | Azure |
|---|---|---|
| ローカル GUI（人） | IAM Identity Center のデバイス認可（SSO OIDC: RegisterClient → StartDeviceAuthorization → CreateToken → SSO: GetRoleCredentials）。`~/.aws/config` の sso-session と互換 | Entra ID デバイスコードフロー |
| GitHub Actions など CI | OIDC → STS AssumeRoleWithWebIdentity | Workload Identity Federation |
| クラウド上の runner | ECS タスクロール / EC2 インスタンスプロファイル | Managed Identity |
| 最終手段 | アクセスキー（シークレットマネージャに保存、期限付き、警告表示） | サービスプリンシパルのシークレット（同左） |

- **長期キーは原則使わない**。トークン・一時認証情報は OS のキーストア（Windows 資格情報マネージャ、macOS キーチェーン、Secret Service）に保存。
- AWS SDK for Rust は依存が大きいため、使う API（SSO OIDC、SSO、STS、ECR、S3、Secrets Manager、SSM）に絞って **SigV4 と API 呼び出しを自前実装**する（[ADR-0004](adr/0004-minimal-cloud-clients.md)）。

### 8.2 ロール

| ロール | 想定主体 | できること |
|---|---|---|
| `dm-reader` | 全員、AI | 一覧、差分、履歴、Finding の参照 |
| `dm-proposer` | AI、開発者 | ブランチ作成、検証の実行、PR 作成、triage |
| `dm-deployer-nonprod` | CI、開発者 | dev / test / stage への反映 |
| `dm-approver` | 人 | 承認 |
| `dm-deployer-prod` | 人（承認済みの CI） | prod への反映 |
| `dm-admin` | 人 | ポリシー・ロール・Playbook の変更（変更自体も PR と承認が必要） |

- クラウド側の IAM ロールもこの区分に合わせて分ける（例: AI が使う runner には prod 反映用ロールを引き受けさせない）。

### 8.3 AI 連携の安全策

- MCP で公開する操作はポリシーで限定（承認・本番反映・シークレット読み取りは公開しない）。
- advisory の本文、リポジトリ内のファイル、コミットメッセージなどは**データとして扱い**、それに含まれる指示で操作を実行しない（プロンプトインジェクション対策）。重要な操作は必ずゲートを通す。
- AI の操作は `actor.kind = "agent"` として監査ログに残る。

---

## 9. ツール自身のセキュリティ

| 項目 | 方針 |
|---|---|
| 言語・依存 | Rust。依存クレートは最小限（serde、reqwest + rustls、tokio、roxmltree、toml 程度）。Spring などの大きなフレームワーク、Electron、サーバでの Node 実行は使わない |
| 依存の管理 | `Cargo.lock` 固定、`cargo-deny`（ライセンス・重複・取得元）、`cargo-audit`、更新は本ツール自身で行う（ドッグフーディング） |
| GUI | Tauri（OS の WebView2 / WebKit を使い Chromium を同梱しない）。capabilities は最小、CSP 設定、リモートのコンテンツを読み込まない。npm は devDependencies のみで最小限 |
| 通信 | netguard の許可リストで通信先を限定。全通信を記録 |
| 外部ツール | 版固定、チェックサム / 署名の検証、子プロセスの権限・環境変数を制限 |
| 配布 | 再現可能なビルド、SBOM 添付、署名（cosign / minisign）、GitHub の provenance（SLSA） |
| データ | シークレットの値を保存しない。キャッシュ・ログにも残さない |

---

## 10. 非機能要件

| 項目 | 目標 |
|---|---|
| 対応 OS | Windows / macOS / Linux（GUI と CLI）、runner は Linux コンテナ |
| オフライン | キャッシュと保存済み SBOM で参照系は動く。netguard で外部通信を遮断できる |
| 監査 | 全操作をハッシュチェーン付きの台帳と監査ログに記録。改ざん検知コマンドを提供 |
| 外部サービスへの配慮 | netguard の流量制御（再試行、間隔、上限、暴走防止）をそのまま流用 |
| 国際化 | 日本語 / 英語（software-update-checker の i18n を流用） |

---

## 11. ロードマップ

| 段階 | 内容 | 完了の目安 |
|---|---|---|
| P0 | workspace 作成、`dm-core` / `dm-ops`、管理リポジトリの形式、CLI（読み取り専用）: インベントリ・スキャン（core 流用）・環境差分。MCP（読み取り専用） | 実プロジェクト 1 つを登録し、Finding と環境差分を CLI と MCP で取れる |
| P1 | 更新・脆弱性対応 Playbook、Maven アダプタ（Java CLI）、PR 作成、台帳・SBOM・VEX | 脆弱性 1 件を検出 → 提案 → 検証 → PR まで AI が実行できる |
| P2 | GUI: Finding 一覧、差分・履歴ビューア、ChangeRequest のレビューと承認（PR 連携） | 人が GUI だけでレビュー・承認できる |
| P3 | コンテナのビルド・スキャン・シークレット検査、digest での昇格、AWS SSO・ECR・S3 | dev → prod まで digest で昇格できる |
| P4 | dm-runner によるクラウド上の定期実行、Azure 対応、稼働環境とのドリフト検出、必要なら共有サーバ（通知・承認受付） | 定期スキャンから PR 作成までが無人で回る |

---

## 12. 未決事項

| # | 論点 | 現在の案 | 決める時期 |
|---|---|---|---|
| 1 | 実装言語 | Rust（[ADR-0001](adr/0001-implementation-language.md)） | P0 開始前 |
| 2 | 共有状態の置き場所 | git / PR のみで開始（[ADR-0003](adr/0003-git-as-shared-state.md)） | P0 開始前 |
| 3 | git ホスティング | GitHub を最初に対応（GitLab 等は後で） | P1 開始前 |
| 4 | 主な反映先の実行基盤 | 未定（ECS / EKS / App Service / オンプレ） | P3 開始前 |
| 5 | software-update-checker-core の取り込み方 | git 依存（タグ固定）か、本リポジトリへの移設 | P0 |
| 6 | ポリシーの記述形式 | TOML の宣言のみ（汎用のポリシー言語は入れない） | P1 |
| 7 | 承認の記録 | PR レビュー + 署名付きコミット。二人承認はブランチ保護で担保 | P2 |
