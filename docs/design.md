# deploy-manager 設計書

- 状態: ドラフト（v0.12）
- 作成日: 2026-12-03
- 関連: [ADR 一覧](adr/)

## 変更履歴

| 版 | 日付 | 内容 |
|---|---|---|
| v0.1 | 2026-12-03 | 初版 |
| v0.2 | 2026-12-03 | プロジェクト階層を導入。git ホスティングを汎用化（複数・CI/CD 別ホスティング対応）。反映のスコープを「リモートリポジトリへの push まで」に限定。software-update-checker は CLI として利用するだけにする |
| v0.3 | 2026-12-03 | P1a の実装に合わせて追記（12.2）。承認は反映途中（published）でも行えるようにした（承認の必要な環境の手前まで先に反映する運用のため）。HTTP クライアントの選定を [ADR-0008](adr/0008-http-client.md) に分離 |
| v0.4 | 2026-12-03 | P1b の実装に合わせて追記（12.3）。git ホスティングの PR API、資格情報ヘルパー、AWS SSO / Entra ID の認証。環境ごとの承認の根拠（`approval_sources`）を追加。トークンの保存先は当面ファイル（権限を絞る）とし、OS のキーストアは P2 に回した。GitHub App は未対応（トークン / git の資格情報） |
| v0.5 | 2026-12-03 | P2 の実装に合わせて追記（12.4）。GUI は別の Cargo workspace にした（[ADR-0009](adr/0009-gui.md)）。提案の差分の操作（`change.diff`）を追加。監査ログ・台帳の追記をファイルロックで排他（並行実行でチェーンが切れる不具合の修正）。Rust の最低版を 1.89 に上げた |
| v0.6 | 2026-12-03 | 仕上げの作業を追記（12.5）。反映の可否に fast-forward の確認を追加。Entra ID のリフレッシュトークンを OS のキーストアに保存（[ADR-0010](adr/0010-os-keystore.md)）。2 つの workspace の依存の検査（`scripts/check-deps.sh`、`deny.toml`） |
| v0.7 | 2026-12-03 | P3 の最初の区切りを追記（12.6）。コンテナイメージを検証でビルド・スキャンし、digest を変えずにレジストリの環境タグへ昇格する（[ADR-0011](adr/0011-container-images.md)）。`registries/<id>.toml`、`[[image]]`、`deploy/<env>.toml` の `[image]` を追加。クレート `dm-oci` を追加 |
| v0.8 | 2026-12-03 | 実際のリポジトリ（GitHub の tamacat）に当てはめて構造を見直した（[構造の見直し](review/2026-12-03-structure-review.md)）。App の下に系列（`[[line]]`）と成果物（`[[line.artifact]]`）、成果物の置き場（`channels/`）を追加し、環境を任意にした（[ADR-0012](adr/0012-lines-and-observed-artifacts.md)）。ロードマップを、観測を中心にした M0〜M5 に組み直した（12.7） |
| v0.9 | 2026-12-03 | M1（観測の収集）を実装し、tamacat の実リポジトリで確かめた結果を追記（12.7）。`inventory.collect` / `inventory.show`、レジストリの `blob_hosts`、Windows での長いパス |
| v0.10 | 2026-12-04 | M2（検査と更新の履歴）を実装し、結果を追記（12.7）。`inventory.check` / `inventory.diff` / `inventory.history`。日時ごとのスナップショットを全体の状態として保存する |
| v0.11 | 2026-12-05 | M3（観測を中心にした GUI）を実装し、結果を追記（12.7）。状態・系列の詳細・検査・変化の画面。ナビゲーションを観測・更新・その他に分けた |
| v0.12 | 2026-12-05 | M4（系列ごとの更新、既存の PR の取り込み、上流の版の検出）を実装し、結果を追記（12.7）。`change.propose` の `line`、`change.adopt`、`upstream` の `source`・`source_tag`・`track` |
| v0.32 | 2026-12-12 | 既にある管理リポジトリを登録する `project.register` を足した。clone した管理リポジトリの `project.toml` の id で `workspace.toml` に登録する（ID・場所の重複は断る。読むのは手元のファイルと git だけ）。画面はサイドバーの「既にある管理リポジトリを登録」 |
| v0.31 | 2026-12-08 | Go のビルドの対象を複数書けるようにした（[計画の立て直し](review/2026-12-05-plan-reset.md) 22 節）。ソースの `go_target` は 1 つでも並びでもよく、どれかの対象でバイナリに入るモジュールを `linked` にする。ビルドタグ（`go_tags`）を `go list -tags` に渡す。結果の `go` は `targets`・`tags` |
| v0.30 | 2026-12-08 | Go の依存がバイナリに入るかを確かめるようにした（[計画の立て直し](review/2026-12-05-plan-reset.md) 21 節）。ワークスペースに Go（`[tools.go]`）があれば、go.mod ごとに main パッケージから `go list -deps` でたどり、ビルドの対象（ソースの `go_target`。既定 `linux/amd64`）で出てこないモジュールの Finding を範囲 `not-linked`（成果物に入らない）にする。main パッケージはソースの `go_packages`（既定はモジュールのすべて）。系列のブランチはモジュールのディレクトリを一時的なインデックスで取り出す。結果はスキャンの入力ごとの `go` |
| v0.29 | 2026-12-08 | VEX を系列・部品ごとに記録できるようにした（[計画の立て直し](review/2026-12-05-plan-reset.md) 20 節）。`vex.add` に `line` と `component`（OpenVEX の `products` と `subcomponents`）。判断は CLI の `--ignore` に渡さず、dm が Finding に当てはめる（範囲の狭いもの、同じなら新しいもの）。`finding.list` に `hide_vex_resolved` と `vex_resolved`、Finding に `vex`。対応不要としたものは更新の提案から外す。画面の Finding に判断の表示と記録のダイアログ |
| v0.28 | 2026-12-07 | Finding に依存の範囲を足した（[計画の立て直し](review/2026-12-05-plan-reset.md) 19 節）。software-update-checker-cli の JSON に `scope` と `optional` を出してもらい（上流の変更）、成果物に入らない範囲（test・dev・provided・import・parent・system）の Finding は深刻度を変えずに優先度を後ろへ回す。`finding.list` に `shipped_only` と `not_shipped`。ソースに `scan_exclude`（スキャンから外すパス。成果物に入らない道具の lock など） |
| v0.27 | 2026-12-07 | リリース（旧 M5 の前半）を足した（[計画の立て直し](review/2026-12-05-plan-reset.md) 18 節）。`release.create`（系列のブランチに `release_tag` の形の注釈付きタグを打って push。人だけ。`dry_run`）、`release.verify`（系列の状態を集め、CI が出した Maven の版・イメージのタグがあれば確認済み）、`release.list`。記録は `systems/<system>/releases/<line>/<version>.json`。画面は系列の詳細の「リリースのタグを打つ」と「リリースの記録」。CLI は操作の後ろの `--version` を操作の入力として読む |
| v0.26 | 2026-12-06 | 表示の設定を足した（テーマ: OS に従う・ライト・ダーク・高コントラスト、言語: 日本語・英語、文字の大きさ、タイムゾーン。端末に保存）。英語は画面の文とツールの文（エラー・検査の結果・操作と入力の説明・コミットのメッセージ）の両方に当てる。Rust は `dm_core::i18n`（`tr!` / `text!`。日本語と英語を並べて書く）、CLI・MCP は `DM_LANG`、GUI は操作ごとに言語を渡す。保存済みの記録（スナップショットの検査の文・変更の経緯）は書いたときの言語のまま。画面の訳の漏れは `npm run i18n:check`、ツールの訳の漏れは英語での操作の説明のテストで見る |
| v0.25 | 2026-12-06 | 状態・検査・Finding の画面をそろえた。見出しの下に絞り込みの行（システム → 画面ごとの選択 → 深刻度）を置き、深刻度は同じ形の絞り込み（数は選ぶと出る行の数）にした。「重さ」を「深刻度」にした。`finding.list` に `severity`（その深刻度だけ）と、深刻度ごとの件数 `counts` を足した |
| v0.24 | 2026-12-06 | 系列の並べ替え `line.order`（人だけ。`[[line]]` の塊をテキストで並べ替え、読み直して確かめる）を足した。ソースの既定のブランチがリモートの既定と同じときは、フォームで追従と固定の違いを出す（[計画の立て直し](review/2026-12-05-plan-reset.md) 17.2） |
| v0.23 | 2026-12-06 | スキャンを系列ごとにした（[計画の立て直し](review/2026-12-05-plan-reset.md) 17 節）。系列のブランチの入力ファイルを git から取り出してスキャンし、Finding に系列（`line`）を付ける（同じリポジトリに系列が 2 つ以上なら ID に含める）。提案・検証は系列の Finding で行う。`finding.list` に `line` |
| v0.22 | 2026-12-06 | 残した課題を直した（[計画の立て直し](review/2026-12-05-plan-reset.md) 16 節）。`change.progress`（作成中の提案の進み具合）を足し、提案の前にツールが管理する clone をリモートから取得するようにした。取り込みの確認は、取り込んだコミットを含んでいればよい。画面は入らなかった更新の理由、提案・スキャンの進み具合、系列を選んだ提案 |
| v0.21 | 2026-12-06 | S8（外部への書き込み）を手元の bare リポジトリで通した（[計画の立て直し](review/2026-12-05-plan-reset.md) 15 節）。環境を使わないシステムの完了の段として `change.merge`（承認した提案を系列のブランチへ fast-forward で push。人だけ）を足した（8 章） |
| v0.20 | 2026-12-05 | 1 人で保守するプロジェクトのため、`project.toml` に `self_approval`（提案者自身の承認を認める。既定は認めない）を足した（9.3、[計画の立て直し](review/2026-12-05-plan-reset.md) 14.5）。`project.update` と構成の画面のプロジェクトの設定で変える。認めた承認は記録に残す |
| v0.19 | 2026-12-05 | S7（実際のリポジトリで スキャン → 提案 → 検証 → 承認 を画面で通す）の結果を追記した（[計画の立て直し](review/2026-12-05-plan-reset.md) 14 節）。ソースにビルドの JDK（`[[source]] update.jdk`、`source.create`・`source.update` の `jdk`）を書けるようにし、系列に JDK が無いときに使う。提案は JDK が決まっていなければアダプタを動かす前に止める。画面はシステムごとのスキャン、提案のダイアログの設定の表示、変更の詳細の要約（入る更新・直す脆弱性・入らない更新）、提案者の承認の抑止、レビュー用 PR の push の確認を足した |
| v0.18 | 2026-12-05 | S6（tamacat を空から作り直す）の結果を追記した（[計画の立て直し](review/2026-12-05-plan-reset.md) 13 節）。系列の上流の版（`upstream` を 1 つ）を `line.create`・`line.update` で書けるようにし、画面に系列の「もとに追加」（設定と、選んだ成果物を写す）を足した。階層は変えない |
| v0.17 | 2026-12-05 | S5（系列・成果物・置き場）を実装した（[計画の立て直し](review/2026-12-05-plan-reset.md) 12 節）。`registry.*`・`channel.*`・`line.create`・`line.update`・`line.delete`・`artifact.*`（設定は人だけ）、`registry.test`・`channel.test`（読み取り）。表の追加は子の表を含む塊の終わりにテキストで入れる |
| v0.16 | 2026-12-05 | S4（環境の設定とデプロイ管理）を実装した（[計画の立て直し](review/2026-12-05-plan-reset.md) 11 節）。`env.create`・`env.update`・`env.order`・`env.delete`、`deploy.update`・`deploy.delete`（人だけ）、`deploy.test`（読み取り）。キーを消すとき、その前のコメントは次の項目へ移して残す |
| v0.15 | 2026-12-05 | S3（git ホスティングとの接続とリポジトリの連携）を実装した（[計画の立て直し](review/2026-12-05-plan-reset.md) 10 節）。`forge.create`・`forge.update`・`forge.delete`、`source.create`・`source.update`・`source.delete`（人だけ）、`forge.test`・`source.test`（読み取り）。書き換えで新しく設定の誤りが出るなら元に戻す |
| v0.14 | 2026-12-05 | S2（プロジェクトとシステムを作る）を実装した（[計画の立て直し](review/2026-12-05-plan-reset.md) 9 節）。`project.update`・`system.create`・`system.update`・`system.delete`（人だけ）。`project.init` は管理リポジトリを git にする。TOML はコメントを残して書き換える（toml_edit） |
| v0.13 | 2026-12-05 | 管理の構造を見直した（[ADR-0013](adr/0013-systems-and-linkage.md)、[計画の立て直し](review/2026-12-05-plan-reset.md)）。App をシステムと呼び、`systems/<id>/system.toml` に置く。リポジトリは役割を持たず、ソース管理（`[[source]]`）とデプロイ管理（`deploy/<env>.toml` の `[git]`）の連携情報として書く。構成の画面（`project.structure`）を追加。12.7 以前の記述は当時の形式（`apps/`・`[[repo]]`・`[target]`）のまま残す |

---

## 1. 目的とスコープ

### 1.1 目的

AIエージェントと人間が協力して、アプリケーションの更新作業とセキュリティ脆弱性への対応を、**人やAIのスキルに依存せず**、同じ手順・同じ品質で行えるようにする。複数のプロジェクト・複数のアプリ / システム・複数の環境を 1 つのツールで扱う。

### 1.2 基本方針

| 方針 | 内容 |
|---|---|
| 手順をツールに置く | 手順は人の頭やAIのプロンプトではなく、ツールの状態遷移・ポリシー・Playbook に置く |
| 入口の違いだけ | 人は GUI、AI は CLI / MCP。どちらも同じ操作定義（同じ API）を呼ぶ |
| AI は提案、承認はポリシーと人 | AI は検出・提案・検証・記録まで。承認と本番向けの反映はポリシーのゲートで止める |
| すべてを記録 | 誰が（human / agent / ci）、何を、なぜ（根拠）行ったかを改ざん検知可能な形で残す |
| 特定のサービスに縛られない | git ホスティング・クラウド・実行基盤はアダプタで差し替える。複数を同時に使える |
| ツール自身も安全に | 低依存・長期サポートの技術を選び、ツール自身の脆弱性も自分で管理する |

### 1.3 スコープ

| 領域 | 含むもの |
|---|---|
| 管理の単位 | プロジェクト → アプリ / システム → 環境 の階層（[3.1](#31-管理の階層)） |
| 依存ライブラリ | 脆弱性チェック、最新版チェック、互換性チェック（実ビルド検証）、自動更新 |
| 構成管理 | 環境（prod / stage / test / dev など）、環境変数・環境依存設定、シークレット、複数リポジトリ、SBOM、更新履歴 |
| git ホスティング | GitHub / GitLab / Azure DevOps (Azure Repos) / AWS CodeCommit / Bitbucket / 汎用 git。**CI 用と CD 用でホスティングが分かれる構成、複数の併用**に対応 |
| 差分確認 | git の管理・操作・ビューア、変更差分、環境ごとの差異、環境依存を除いた差異、コミット履歴 |
| 反映 | **リモートリポジトリへの push まで**（[5.5](#55-反映リモートリポジトリへの-push-まで)）。その先の CD（パイプライン）は既存の仕組みに任せる |
| コンテナ | ビルド、イメージの脆弱性チェック、レジストリへの push（digest 単位の昇格）、シークレットチェック（後続） |
| クラウド連携 | AWS（IAM Identity Center のデバイス認可、ロール）、Azure（Entra ID）、API キー（最終手段）。まずは git ホスティングの認証とシークレット参照に使う |
| 実行場所 | クラウド上での自動実行（AI / CI）、ローカル GUI からの実行（人） |

### 1.4 スコープ外（当面）

- 実行基盤（ECS / EKS / App Service / オンプレ等）へのデプロイ。実行基盤は未定のため、push 後の CD は既存のパイプライン（Azure Pipelines、CodePipeline、GitHub Actions、Argo CD 等）に任せる
- 監視・アラート基盤
- 汎用 CI/CD エンジンの置き換え（既存の CI から呼ばれる側になる）

---

## 2. 既存資産

[`tamacat/dependency-auto-update-tool`](https://github.com/tamacat/dependency-auto-update-tool) に 2 つの資産がある。どちらも**改変せずに利用する**。足りない機能は上流（同リポジトリ）をエンハンスして取り込む。

| 資産 | 言語 | 内容 | 本ツールでの扱い |
|---|---|---|---|
| dependency-auto-update-tool | Java（JDK 25、実行時依存なし） | Maven の更新候補検出 → `mvn clean verify` で実ビルド検証（GREEN / INCOMPATIBLE / INFRA_FAILURE）→ コミット / プッシュ。脆弱性修正を優先 | **更新アダプタ（Maven）として子プロセスで実行**。構造化レポートを入力にする |
| software-update-checker | Rust（CLI / Tauri GUI） | pom / SBOM / 各種 lock を取り込み、OSV・CISA KEV・EPSS・endoflife.date・deps.dev でチェック。CLI は `--format text\|json\|sarif`、`--fail-on`、`--ignore`、`--disable-source`、`--cache` に対応。netguard（通信先の許可リストと流量制御） | **CLI（`software-update-checker-cli`）を子プロセスで実行し、JSON / SARIF を取り込む**（[ADR-0006](adr/0006-use-software-update-checker-as-is.md)）。ソースやクレートは取り込まない |

---

## 3. ドメインモデル

### 3.1 管理の階層

```
Workspace（ローカル / runner ごと。登録したプロジェクトの一覧）
└── Project（管理の単位。= 管理リポジトリ 1 つ。権限の境界）
    ├── Environment 定義（prod / stage / test / dev …。プロジェクト共通）
    ├── Forge 接続（git ホスティング。複数可）
    ├── Cloud 接続（AWS アカウント / Azure テナント。複数可）
    ├── Policy / Playbook / Role 割り当て
    ├── Registry・Channel（成果物の置き場。コンテナレジストリ、Maven リポジトリ）
    └── System（システム。管理の単位。複数）
        ├── ソース管理（system.toml）
        │   ├── Source（連携する git リポジトリ。複数可。リモートを複数持てる）
        │   └── Line（系列 = Source × ブランチ。版ごとのブランチ・版ごとのリポジトリ）
        │       ├── Artifact（系列から出る成果物。CI が作ったものを観測する）
        │       └── Release（観測から作る。git のタグ・コミット ↔ 成果物の版・digest）
        └── デプロイ管理（deploy/<env>.toml。環境へ反映する場合だけ）
            └── Deployment（= Line × Environment）
                ├── 反映先（[git]: ソースのリポジトリか、別のリポジトリ。ブランチ / タグ / PR）
                ├── イメージ（[image]）
                ├── 設定 overlay
                └── 現在のリリース
```

リポジトリは管理の単位ではなく、ソース管理・デプロイ管理の**連携情報**として書く（[ADR-0013](adr/0013-systems-and-linkage.md)）。
管理の枠組み（プロジェクト → システム → 環境）を先に決め、そこへ必要な連携を設定する。

| 概念 | 説明 |
|---|---|
| Workspace | ツールを使う場所ごとの設定。登録したプロジェクトとそのローカル clone の場所、使う認証情報の参照を持つ。プロジェクトをまたぐ状態は持たない |
| Project | 管理の単位であり、権限・認証情報・監査の境界。**1 プロジェクト = 1 管理リポジトリ**（[ADR-0007](adr/0007-project-hierarchy.md)）。プロジェクトごとに別の git ホスティング・別のクラウドアカウントを使ってよい |
| Environment | プロジェクト共通の環境定義（名前、順序、承認ポリシー、使う Forge / Cloud 接続）。環境へ反映しないプロジェクト（OSS の配布物など）では無くてよい |
| System | システム（設定の上の名前。コードの型は `App`）。ソース管理とデプロイ管理を持つ。どの環境に存在するかを選べる（全環境に存在する必要はない） |
| Source | ソース管理で連携する git リポジトリ（`[[source]]`）。1 つ以上のリモート（Forge 接続 + パス）を持つ。観測・スキャン・更新の提案の対象 |
| Line | 系列（バージョンの系統）= Source × ブランチ。状態（active / maintained / dev / eol）、版の形、リリースタグの形、更新の設定（JDK など）、上流の版、成果物を持つ。書かなければソースのリポジトリごとに 1 つ（[ADR-0012](adr/0012-lines-and-observed-artifacts.md)） |
| Artifact | 系列から出る成果物（Maven の座標、イメージのリポジトリとタグの形）。CI が作ったものを観測して git に紐づける |
| Deployment | Line × Environment（デプロイ管理）。反映先（ソースのリポジトリか、別のリポジトリとの連携）・イメージ・設定 overlay・現在のリリースを持つ |
| Release | 「Repo × コミット（git タグ）」「成果物（版・digest 等）」「SBOM」「設定ハッシュ」の組。不変。観測から作る |
| Finding | 検出事項（脆弱性、更新候補、EOL、悪意あるパッケージ、シークレット漏えい、環境ドリフト） |
| ChangeRequest | Finding に対する変更。状態遷移を持つ作業単位 |
| Playbook | 手順の宣言的な定義（ステップ、ゲート、必要な権限） |
| Actor | 操作主体。`human` / `agent` / `ci` の種別と、プロジェクトごとのロールを持つ |
| LedgerEntry | 更新履歴の 1 件。追記のみ、ハッシュチェーンで連結 |

識別子はプロジェクト内で一意にし、外部からは `<project>/<system>/<env>` の形で参照する（例: `billing/web-api/prod`）。

### 3.2 ChangeRequest の状態遷移

```
          ┌────────────┐
 Finding →│  detected  │
          └─────┬──────┘
                │ triage（AI が下書き、人が確認。対応しない場合は VEX を記録して closed）
          ┌─────▼──────┐
          │  proposed  │ ブランチ・差分・根拠（CVE / KEV / EPSS / 修正版）
          └─────┬──────┘
                │ validate（ビルド / テスト / スキャン / シークレットスキャン）
          ┌─────▼──────┐   失敗 → rejected（理由: INCOMPATIBLE / INFRA_FAILURE を区別）
          │ validated  │
          └─────┬──────┘
                │ approve（ポリシー評価 + 必要なら人の承認。9.3）
          ┌─────▼──────┐
          │  approved  │
          └─────┬──────┘
                │ publish(env)：反映先リモートへの push。dev → … → prod の順に、環境ごとにゲート
          ┌─────▼──────┐
          │ published  │ (env ごとの状態を持つ。push したコミット / タグを記録)
          └─────┬──────┘
                │ verify（push 結果の確認、SBOM 更新、台帳記録。CD 側の結果は取れる場合のみ参照）
          ┌─────▼──────┐
          │  verified  │
          └────────────┘
```

- 遷移はすべて `dm-core` のみが行う。GUI / CLI / MCP は遷移を「要求」するだけ。
- 遷移ごとにポリシー評価を行い、結果（許可 / 拒否と理由）を監査ログに残す。
- ChangeRequest は 1 つのシステムに属する。複数のシステムにまたがる対応（共通ライブラリの脆弱性など）は、親の ChangeRequest でまとめて追跡する。

### 3.3 Playbook

手順を宣言的に書き、誰が実行しても同じ手順・同じゲートを通る。Playbook はプロジェクトの管理リポジトリに置き、プロジェクトごとに調整できる（共通の既定はツールに同梱）。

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
action = ["build.verify", "deps.scan", "secret.scan"]
actor = ["agent", "ci"]

[[gate]]
before = "publish:prod"
require = { approvals = 2, roles = ["approver"], actor_kind = "human" }

[[gate]]
before = "publish:*"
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
               │  dm-ops   │   プロジェクトの選択・権限チェック・監査ログはここを必ず通る
               └─────┬─────┘
               ┌─────▼─────┐
               │  dm-core  │   ドメインモデル / 状態遷移 / ポリシー / 台帳
               └─────┬─────┘
   ┌────────┬────────┼─────────┬───────────┬───────────┬──────────┐
┌──▼───┐┌───▼────┐┌──▼───┐┌────▼─────┐┌────▼─────┐┌────▼───┐┌─────▼───┐
│dm-   ││dm-     ││dm-git││dm-forge  ││dm-config ││dm-cloud││dm-exec  │
│scan  ││update  ││      ││          ││          ││        ││         │
└──┬───┘└───┬────┘└──┬───┘└────┬─────┘└────┬─────┘└───┬────┘└────┬────┘
   │        │        │         │           │          │          │
 software- Java CLI  git CLI  GitHub /    base +     AWS SSO    外部ツールの
 update-   (Maven)  （clone,  GitLab /    overlay    STS/SigV4  実行基盤
 checker-  他アダプタ fetch,   Azure      secret ref Azure
 cli               push）    DevOps /               Entra ID
                             CodeCommit /
                             Bitbucket / 汎用
```

### 4.2 クレート構成

```
deploy-manager/
  Cargo.toml                 workspace
  crates/
    dm-core/                 ドメインモデル（プロジェクト階層）、状態遷移、ポリシー評価、監査ログ、台帳
    dm-ops/                  操作定義（名前・入出力スキーマ・必要権限）と実行
    dm-scan/                 software-update-checker-cli の実行と結果の取り込み（自前の Finding モデルへ変換）
    dm-update/               更新アダプタ IF と実装（maven = Java CLI 呼び出し）
    dm-git/                  git 操作（system git）、差分、履歴、ビューア用データ、資格情報ヘルパー
    dm-forge/                git ホスティングのアダプタ（PR、承認状況、ブランチ保護、CI 状態の取得）
    dm-config/               設定の重ね合わせ、スキーマ、正規化差分、シークレット参照
    dm-cloud/                AWS（SSO OIDC / SSO / STS / SigV4 / ECR）、Azure（デバイスコード / MI / ACR）、OS のキーストア
    dm-oci/                  OCI のアーカイブの読み取りと、レジストリ（Distribution API）への push・タグの付け替え
    dm-exec/                 外部ツールの子プロセス実行（版固定・チェックサム検証・タイムアウト・環境変数の制限）
  apps/
    dm-cli/                  `dm [-p <project>] <noun> <verb> [--json]`
    dm-mcp/                  MCP サーバ（stdio）
    dm-gui/                  Tauri + Svelte（依存が大きいので別の Cargo workspace。ADR-0009）
    dm-runner/               ヘッドレス実行（スケジュール実行、CI からの起動）
```

### 4.3 入口の一本化（`dm-ops`）

- 操作は `dm-ops` に 1 回だけ定義する（名前、説明、入力 / 出力の JSON Schema、必要なロール、AI に公開するか）。
- CLI のサブコマンド、MCP のツール、GUI の Tauri コマンドはここから生成する。**入口ごとの機能差や権限の抜け道を構造的に作らない**。
- すべての操作は対象プロジェクトを明示して実行する（`-p <project>`、MCP では引数 `project`）。権限・認証情報はプロジェクトごとに解決し、別プロジェクトの認証情報を使うことはない。
- 出力は常に構造化データ（JSON）。CLI は `--json` で同じものを出す。

| 操作の例 | 人（GUI） | AI（MCP） | CI |
|---|---|---|---|
| `project.list` / `app.list` / `env.list` | ○ | ○ | ○ |
| `finding.list` / `finding.show` | ○ | ○ | ○ |
| `diff.env` / `diff.release` / `git.log` | ○ | ○ | ○ |
| `change.propose` / `change.validate` | ○ | ○ | ○ |
| `change.approve` | ○ | **公開しない** | × |
| `publish.run`（非本番） | ○ | ポリシー次第 | ○ |
| `publish.run`（本番） | ○（承認済みのみ） | **公開しない** | 承認済みのみ |
| `secret.read` | × | **公開しない** | 反映時の内部処理のみ |

### 4.4 外部ツールの扱い（`dm-exec`）

本体の依存を増やさず機能を足すため、専門ツールは子プロセスで呼ぶ（[ADR-0002](adr/0002-external-tools-as-subprocess.md)）。

| 用途 | 既定候補 | 受け取る形式 |
|---|---|---|
| 依存の脆弱性・最新版・EOL | software-update-checker-cli | JSON / SARIF |
| Maven 更新 | dependency-auto-update-tool | 構造化レポート |
| SBOM 生成 | cyclonedx-maven-plugin 等の各エコシステムのツール、syft | CycloneDX |
| シークレット検出 | gitleaks（または trivy secret） | SARIF |
| コンテナのビルド・イメージスキャン | podman / docker（`build`・`save`）、trivy（`image --input`） | OCI のアーカイブ（digest）、trivy の JSON |

- 版を設定ファイルで固定し、**実行前にチェックサム（と署名）を検証**する。
- タイムアウト、作業ディレクトリの分離、環境変数の受け渡しは許可リスト方式。
- 結果は Finding に正規化する。外部ツールの出力形式に依存するのは各アダプタの内部だけにする。

---

## 5. 構成管理

### 5.1 管理リポジトリ（プロジェクトごと）

プロジェクトの状態と承認の記録は、**プロジェクトごとの管理リポジトリ**に置く（[ADR-0003](adr/0003-git-as-shared-state.md)、[ADR-0007](adr/0007-project-hierarchy.md)）。管理リポジトリ自体もどの git ホスティングに置いてもよい。

```
<管理リポジトリ>/
  project.toml                         プロジェクト定義（名前、環境の順序、既定ポリシー）
  forges/<forge-id>.toml               git ホスティングへの接続
  clouds/<cloud-id>.toml               クラウドへの接続（AWS アカウント / Azure テナント）
  registries/<registry-id>.toml        コンテナレジストリ
  channels/<channel-id>.toml           成果物の置き場（Maven リポジトリ）
  envs/<env>.toml                      環境定義（承認ポリシー、使う接続）
  roles.toml                           ロールの割り当て（プロジェクト内）
  playbooks/*.toml                     手順
  policies/*.toml                      ゲートの条件
  systems/<id>/system.toml             ソース管理（[[source]]、系列と成果物、イメージ）と、存在する環境
  systems/<id>/deploy/<env>.toml       デプロイ管理（反映先 [git] / [image]、使う overlay）
  systems/<id>/config/base/            共通設定
  systems/<id>/config/overlays/<env>/  環境ごとの上書き
  systems/<id>/config.schema.toml      設定キーの属性
  systems/<id>/releases/<release-id>.toml リリースの組
  systems/<id>/sbom/<release-id>.cdx.json SBOM
  systems/<id>/vex/*.json              影響なしの判断（OpenVEX / CycloneDX VEX）
  systems/<id>/ledger.jsonl            更新履歴（追記のみ、ハッシュチェーン）
  approvals/<change-id>/*.toml         ツール独自の承認記録（署名付き。9.3）
```

Workspace 側の設定（各ユーザー / runner の手元。管理リポジトリには置かない）:

```toml
# %APPDATA%\deploy-manager\workspace.toml（Linux / macOS は XDG / Application Support）
[[project]]
id = "billing"
path = "C:/work/dm/billing-mgmt"          # 管理リポジトリの clone

[[project]]
id = "portal"
path = "C:/work/dm/portal-mgmt"
```

### 5.2 git ホスティング接続とリポジトリ

```toml
# forges/azdo-main.toml
kind = "azure-devops"                   # github | gitlab | azure-devops | codecommit | bitbucket | gitea | generic
base_url = "https://dev.azure.com/example-org"
auth = { method = "entra", cloud = "azure-corp" }   # entra | pat | ssh | sigv4 | github-app | token

# forges/codecommit-tokyo.toml
kind = "codecommit"
region = "ap-northeast-1"
auth = { method = "sigv4", cloud = "aws-prod", role = "dm-publisher" }
```

```toml
# systems/web-api/system.toml（ソース管理）
name = "web-api"
envs = ["dev", "test", "stage", "prod"]

[[source]]
id = "api"
updater = "maven"
remotes = [
  { name = "origin", forge = "azdo-main", path = "project-x/_git/web-api", primary = true },
]
```

```toml
# systems/web-api/deploy/stage.toml（デプロイ管理。CD 用の別のリポジトリへ反映する）
[git]
forge = "codecommit-tokyo"
path = "web-api-delivery"
mode = "branch"
branch = "env/stage"

# systems/batch/deploy/dev.toml（ソースと同じリポジトリの環境ブランチへ反映する）
[git]
source = "batch"
mode = "branch"
branch = "release/dev"
```

系列（版ごとのブランチ）と、そこから出る成果物の例（[ADR-0012](adr/0012-lines-and-observed-artifacts.md)。全体は `examples/projects/tamacat`）:

```toml
# systems/httpd/system.toml
[[source]]
id = "httpd"
updater = "maven"
remotes = [{ name = "origin", forge = "github", path = "tamacat/tamacat-httpd", primary = true }]

[[line]]
id = "1.7"
source = "httpd"
branch = "v1.7"
status = "active"                        # active | maintained | dev | eol
versions = "1.7.*"                       # 成果物の版・タグをこの系列に振り分ける
release_tag = "v{version}"
update = { jdk = 25 }                    # 系列ごとの更新の設定

[[line.artifact]]
id = "jar"
kind = "maven"
channel = "tamacat-mvn"                  # channels/tamacat-mvn.toml
coordinates = "org.tamacat:tamacat-httpd"

[[line.artifact]]
id = "image"
kind = "image"
registry = "dockerhub"
repository = "tamacat/tamacat-httpd"
tags = ["{version}", "1.7", "latest"]   # {version} {date} {upstream.<name>}。置き換えの無いタグは動くタグ
```

- 版ごとに別リポジトリの場合は、リポジトリごとに系列を書く。上流の版（取り込んでいる Zabbix など）は `upstream = [{ name = "zabbix", path = "sources/zabbix-{version}" }]`（または `file` + `key`）で読む。
- 環境へ反映するシステムで系列が複数あるときは、`deploy/<env>.toml` の `line` でどの系列を出すかを選ぶ。
- 1 つのリポジトリが複数のリモートを持てる（例: 開発は Azure Repos、CD 用に CodeCommit へミラー）。`primary` のリモートを正とし、他との差（未反映コミット）を検出する。
- リポジトリに役割は書かない。どこに書いたかで使い方が決まる（[ADR-0013](adr/0013-systems-and-linkage.md)）:
  - ソース管理（`[[source]]`）: 開発のリポジトリ。観測・スキャン・更新の提案（ブランチ、PR）はここに対して行う
  - デプロイ管理（`deploy/<env>.toml` の `[git]`）: 反映（publish）の push 先。`source = "<id>"` でソースのリポジトリ（の環境ブランチ / タグ）、`forge` + `path`（+ `url`）で CD が監視する別のリポジトリ。同じ `forge` + `path` を書いた環境は 1 つのリポジトリとして扱う
- 同じプロジェクト内で、システムごと・環境ごとに異なるホスティングを使ってよい。

### 5.3 環境依存設定と差分

設定キーにスキーマで属性を付け、差分を 3 つのビューで見せる。

```toml
# systems/web-api/config.schema.toml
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
| 昇格差分 | stage → prod で変わるもの（コミット、設定、依存、SBOM の差） | 本番向け反映前のレビュー |

- 差分は同じシステムの環境間で取る。プロジェクトをまたいだ比較は、同じ構成のアプリを複数プロジェクトで運用する場合に限り、読み取り専用の機能として後で検討する。

### 5.4 シークレット

- **値はツールにも管理リポジトリにも置かない**。参照だけを持つ。
  - `aws-sm://<arn>`、`aws-ssm://<name>`、`azure-kv://<vault>/<name>`、`sops://<path>#<key>`
- 必要な処理（設定の生成など）の中でだけ解決し、ログ・レポート・MCP の応答には出さない。
- AI と GUI には **HMAC 指紋**（プロジェクトごとの鍵で計算）だけを返す。
  - 「prod と dev で同じ値を使っている」「ローテーションされていない」を値を見せずに検出できる。
- ソースへのシークレット混入は gitleaks 等で検出し、Finding にする。
- git ホスティングやクラウドの長期の認証情報（リフレッシュトークン等）は OS のキーストアに保存する（[ADR-0010](adr/0010-os-keystore.md)。短命のアクセストークンは所有者だけが読めるファイル）。

### 5.5 反映（リモートリポジトリへの push まで）

実行基盤が未定のため、本ツールの「反映（publish）」は **反映先リモートへの push で完了**とする。その後のビルド・デプロイは、push を契機に動く既存の CD（Azure Pipelines、CodePipeline、GitHub Actions、Argo CD 等）に任せる。

| 反映の方式 | 内容 |
|---|---|
| ブランチへの push | 反映先のリポジトリの環境ブランチ（例: `env/stage`）へ fast-forward で push。force push は禁止 |
| タグの push | リリースタグ（例: `web-api/2026.12.03-1`）を作成して push。タグは署名付きを推奨 |
| PR 経由 | `dm/<CR>/<env>` ブランチを push して反映先ブランチへの PR を作成し、ホスティング側のマージで反映（ブランチ保護を使う場合）。マージを確認したら `verified` |
| ミラー | ソースの特定コミットを、別ホスティングの反映先のリポジトリへそのまま push |
| イメージ | 検証でビルドしたイメージ（digest）をレジストリへ送り、環境のタグを付ける。次の環境では同じ digest にタグを付けるだけ（[ADR-0011](adr/0011-container-images.md)）。git の反映先と併用でき、その場合はイメージを先に反映する |

- push の前に、反映するコミットがリリースの組と一致することを検証する。
- push の結果（リモート、ref、コミット）を台帳に記録する。CD の実行結果は、ホスティングの API から取れる場合に参照情報として記録する（任意）。
- S3 への反映は同じ「publish 先」の一種として後続段階で追加する（マニフェスト付き同期）。コンテナレジストリへの反映は P3 で追加した（digest 単位の昇格。12.6）。

### 5.6 SBOM と更新履歴

- リリースごとに CycloneDX の SBOM を保存する。
- 保存済みの SBOM を定期的に software-update-checker-cli でチェックし、**新しく公開された脆弱性を既存リリースについても検出**する。
- 対応しない判断（影響なし・到達しない等）は VEX として記録する（`systems/<id>/vex/openvex.json`）。判断はシステム全体、系列、系列やシステムの中の 1 つの部品のどれかに効く（8.1）。
- 台帳 `systems/<id>/ledger.jsonl` の 1 件（記録の上のキーは、ハッシュの対象なので `app` のまま。[ADR-0013](adr/0013-systems-and-linkage.md)）:

```json
{"seq":42,"prev":"sha256:…","at":"2026-12-03T01:23:45Z",
 "project":"billing","app":"web-api","env":"stage",
 "actor":{"kind":"agent","id":"claude@runner-1","role":"proposer"},
 "op":"publish.run","change":"CR-0107","result":"published",
 "evidence":{"cve":["CVE-2026-12345"],"kev":false,"epss":0.12,"build":"GREEN",
             "push":{"forge":"codecommit-tokyo","repo":"web-api-delivery","ref":"refs/heads/env/stage","commit":"9f3c…"}}}
```

---

## 6. git ホスティングの汎用化（`dm-forge`）

### 6.1 方針

- **git の操作（clone / fetch / push）は全ホスティング共通で system の git CLI を使う**。ホスティングの差は認証と API だけに閉じ込める（[ADR-0005](adr/0005-forge-abstraction.md)）。
- ホスティング固有の機能（PR、承認、ブランチ保護、CI 状態）はアダプタが「できること（capability）」を宣言し、ツールは capability を見て使い分ける。できない場合はツール独自の仕組みで代替する。

### 6.2 capability

| capability | 内容 | 使えないときの代替 |
|---|---|---|
| `git` | clone / fetch / push | （必須） |
| `pull_request` | PR の作成・更新・状態取得 | ブランチを push し、ChangeRequest 上で差分をレビュー |
| `approval_read` | PR の承認者・承認数の取得 | ツール独自の承認記録（9.3） |
| `branch_protection_read` | 保護設定の取得（必要承認数など） | ポリシーで承認数を定義し、ツールが強制 |
| `ci_status_read` | パイプライン / ビルドの結果取得 | 記録しない |
| `commit_signature` | 署名検証結果の取得 | ローカルで `git verify-commit` |

| アダプタ | git | PR | 承認取得 | 保護取得 | CI 状態 | 認証 |
|---|---|---|---|---|---|---|
| github | ○ | ○ | ○ | ○ | ○（Actions / Checks） | GitHub App、トークン、SSH |
| gitlab | ○ | ○（MR） | ○ | ○ | ○ | トークン、SSH |
| azure-devops | ○ | ○ | ○（reviewer vote） | ○（branch policy） | ○（Pipelines） | Entra ID トークン、PAT、SSH |
| codecommit | ○ | ○ | ○（approval rule） | △（approval rule template） | ×（CodePipeline / CodeBuild 側で別途） | SigV4（IAM ロール / SSO）、SSH |
| bitbucket | ○ | ○ | ○ | ○ | ○ | トークン、SSH |
| generic | ○ | × | × | × | × | SSH、HTTPS（資格情報ヘルパー） |

（○: 対応予定、△: 一部、×: なし。実装はロードマップの順に進める）

### 6.3 認証

- system git には **`dm` 自身を git の資格情報ヘルパーとして登録**する（`git -c credential.helper="dm git-credential -p <project>"`）。プロジェクトと Forge 接続から、短期の資格情報をその場で発行して渡す。
  - Azure DevOps: Entra ID のアクセストークン（デバイスコードフロー / Managed Identity / Workload Identity Federation）。PAT は最終手段
  - CodeCommit: IAM の一時認証情報（SSO / AssumeRole）から SigV4 で HTTPS 用の資格情報を生成（AWS CLI の credential helper と同じ方式）
  - GitHub: GitHub App のインストールトークン（短期。未実装）。P1b はトークン（環境変数）か、ユーザーの git の資格情報（`git credential fill`）
- ユーザーのグローバル git 設定は変更しない（コマンド実行時の `-c` でのみ指定）。
- SSH を使う場合は、ユーザーの ssh-agent / 鍵設定をそのまま使う。

### 6.4 CI と CD でホスティングが分かれる構成

```
 開発者 / AI ──PR──▶ [Azure Repos: web-api]  ── Azure Pipelines（CI: ビルド・テスト）
                              │
                   dm publish（承認済みコミットのみ）
                              ▼
                     [CodeCommit: web-api-delivery]  ── CodePipeline（CD）
```

- 承認は ChangeRequest 単位でツールの台帳に集約する。各ホスティングの PR 承認は「根拠」として取り込む（どのホスティングで誰が承認したか）。
- 複数ホスティングにまたがっても、「どのコミットが、どの承認を経て、どの環境向けリモートに push されたか」を 1 本の台帳で追える。

---

## 7. 差分確認・git ビューア

| 機能 | 内容 |
|---|---|
| リポジトリ一覧 | プロジェクト / システムごとのリポジトリ、リモート、ブランチ、未反映コミット、環境ごとの反映済みコミット |
| リモート間の差 | 同じリポジトリの複数リモート（ミラー）の差 |
| コミット履歴 | 作成者、署名検証、関連 ChangeRequest / CVE |
| 変更差分 | コミット間、ブランチ間、**リリース間**（複数リポジトリをまとめて） |
| 環境差分 | 5.3 の 3 ビュー |
| 依存差分 | SBOM 同士の差（追加・削除・版の変化・脆弱性の増減） |

- git 操作は **system の git CLI** を呼ぶ（挙動の一致、署名設定の流用）。読み取り専用の高速処理には gix の利用を検討する。

---

## 8. 依存ライブラリの更新と脆弱性対応

### 8.1 チェック（software-update-checker-cli）

```
software-update-checker-cli <lock / pom / SBOM> --format json --no-fail \
  --cache <workspace cache>/<project>/http-cache.json --lang ja
```

- VEX の判断は CLI の `--ignore` に渡さない（渡すと結果から消え、系列ごとに分けられない）。dm が読み込みのときに Finding へ当てはめ、`finding.list` などで `vex`（状態・根拠・説明・範囲）として返す。
  - 範囲は OpenVEX の `products` で表す。系列は `urn:deploy-manager:<project>:<system>:line:<line>`、部品はその `subcomponents` の `@id`（purl。版は除いて比べる）。`products` の無い判断はシステム全体に効く。
  - 1 つの Finding に複数の判断が当てはまるときは、範囲の狭いもの（系列 > システム、部品の指定あり > なし）、同じ広さなら新しいものを使う。後から affected と記録し直せば戻る。
  - not_affected・fixed は「対応不要」。`finding.list` の `hide_vex_resolved` で除け、更新の提案（`change.propose`）の対象と、検証で新しく出た脆弱性から外す。イメージの検査（trivy）は系列が決まらないので、システム全体の判断だけを使う。

- 結果の JSON を `dm-scan` が自前の Finding モデルへ変換する。CLI の出力形式に依存するのは変換部分だけにする。
- 系列ごとにスキャンする。作業コピーと違うブランチの系列は、そのブランチの入力ファイルだけを git から取り出してスキャンし（作業コピーは変えない）、Finding に系列を付ける。同じリポジトリに系列が 2 つ以上あるときは、Finding の ID に系列を含める
- 本ツール側では CLI の版を固定し、上流の版を上げるときは記録済みの出力（テスト用データ）で変換を確認してから上げる。
- 足りない情報（推移的依存の直し方、必要な Java の判定など、現状 GUI にしかないもの）が必要になった場合は、上流の CLI をエンハンスして JSON に出してもらう。
- 依存の範囲（v0.28）: CLI の JSON の `component.scope`（Maven の compile / runtime / test / provided / import / parent、npm の dev など。入力の値のまま）と `component.optional` を Finding に残す。成果物に入らない範囲（test・dev・provided・import・parent・system）の Finding は、深刻度はそのままにして優先度を後ろへ回す（入るものの後ろに並ぶ）。`finding.list` の `shipped_only` で除け、除いた数を `not_shipped` で返す。画面の Finding は既定で「成果物に入る依存だけ」。optional は使う側には伝わらないが、成果物（配布物・イメージ）に入るかは作り方次第なので、入るものとして数え、札だけ付ける
- Go のバイナリに入るか（v0.30）: go.mod には、すべての OS のビルドとテストで使うモジュールが並ぶ。ワークスペースに Go（`[tools.go]`）があれば、go.mod のディレクトリで `go list -e -deps` を main パッケージ（ソースの `go_packages`。既定はモジュールのすべての main パッケージ）から実行し、ビルドの対象（ソースの `go_target`。既定 `linux/amd64`。`GOOS`・`GOARCH` と `CGO_ENABLED=1`）で出てこないモジュールの Finding を範囲 `not-linked` にする（成果物に入らない範囲。出てくるものは `linked`）。対象は複数書ける（v0.31。例 `["linux/amd64", "windows/amd64"]`）。そのときは対象ごとにたどり、どれかで出てくれば `linked`。ビルドタグはソースの `go_tags`（`-tags` に渡す）。どのモジュールか分からないパッケージ（取得できなかったもの）があれば、結果が欠けるので Finding を変えない。Go が無いときも変えない。`go list` はモジュールのソースが無ければ取得する（vendor/ があればそれを使う）。系列のブランチは、モジュールのディレクトリを一時的なインデックス（`GIT_INDEX_FILE`）で `state/projects/<p>/scan/go/<system>/<line>` に取り出し、コミットが変わったときだけ作り直す。結果はスキャンの入力ごとの `go`（対象・たどった main パッケージ・入るモジュールの数・入らないモジュール・失敗の理由）
- スキャンから外すパス（v0.28）: ソースの `scan_exclude`（リポジトリからの相対パス。`*` を使える。ディレクトリならその下すべて）。成果物に入らない道具の lock（上流のソースにある開発用の package-lock.json など）を外す。外したファイルはスキャンの結果（`excluded`）に残す

### 8.2 更新アダプタ IF

```
detect   → 候補一覧（現行版、候補版、更新の大きさ、修正する脆弱性）
validate → 候補ごとに実ビルド / テスト。GREEN / INCOMPATIBLE / INFRA_FAILURE
apply    → ブランチ作成、コミット、（設定により）push と PR 作成
```

- 入出力は JSON（スキーマを `dm-update` で定義）。言語ごとのアダプタは独立プロセス。
- Maven: dependency-auto-update-tool をそのまま使う（ブランチごとの JDK、版の範囲ポリシー、Java 要件による候補除外を活かす）。push は本ツール側（`dm-git` + 資格情報ヘルパー）で行い、アダプタには push させない（ホスティングの汎用化と承認ゲートのため）。
- npm / cargo / pip などは段階的に追加。

### 8.3 優先順位

1. 悪意あるパッケージ（OSV `MAL-`）
2. CISA KEV に載っているもの
3. 深刻度（CVSS）
4. EPSS
5. EOL が近い / 過ぎたもの
6. 通常の更新

### 8.4 AI の役割（triage）

- 修正版の選定、推移的依存の直し方の案、到達可能性のメモ、VEX の下書き。
- 結果は「提案」として ChangeRequest に添付し、人が GUI で確認する。

---

## 9. 認証・権限・承認

### 9.1 実行場所ごとの認証

| 実行場所 | AWS | Azure |
|---|---|---|
| ローカル GUI（人） | IAM Identity Center のデバイス認可（SSO OIDC: RegisterClient → StartDeviceAuthorization → CreateToken → SSO: GetRoleCredentials）。`~/.aws/config` の sso-session と互換 | Entra ID デバイスコードフロー |
| CI（各ホスティングのパイプライン） | OIDC → STS AssumeRoleWithWebIdentity | Workload Identity Federation |
| クラウド上の runner | タスクロール / インスタンスプロファイル | Managed Identity |
| 最終手段 | アクセスキー（シークレットマネージャに保存、期限付き、警告表示） | サービスプリンシパルのシークレット / PAT（同左） |

- **長期キーは原則使わない**。リフレッシュトークンは OS のキーストアに保存する（Windows の資格情報マネージャー、Linux の Secret Service。使えないときは所有者だけが読めるファイル。[ADR-0010](adr/0010-os-keystore.md)）。
- クラウド API は必要な分だけ自前実装する（[ADR-0004](adr/0004-minimal-cloud-clients.md)）。

### 9.2 ロール（プロジェクトごとに割り当て）

| ロール | 想定主体 | できること |
|---|---|---|
| `reader` | 全員、AI | 一覧、差分、履歴、Finding の参照 |
| `proposer` | AI、開発者 | ブランチ作成、検証の実行、PR 作成、triage |
| `publisher-nonprod` | CI、開発者 | 非本番環境への publish |
| `approver` | 人 | 承認 |
| `publisher-prod` | 人（承認済みの CI） | 本番環境への publish |
| `admin` | 人 | ポリシー・ロール・Playbook の変更（変更自体も承認が必要） |

- ロールの割り当て（`roles.toml`）はプロジェクトごと。あるプロジェクトの `admin` が他のプロジェクトに権限を持つことはない。
- 環境ごとの権限は `envs/<env>.toml` で「どのロールが publish できるか」を定義する（環境名で prod を決め打ちしない）。
- ホスティング・クラウド側の権限（IAM ロール、リポジトリ権限）もこの区分に合わせて分ける。AI が使う runner には本番向け publish の権限を持たせない。

### 9.3 承認（ホスティングに依存しない）

- 承認の正は **ChangeRequest ごとの承認記録**。次のいずれか（ポリシーで指定）で満たす。
  1. ホスティングの PR 承認（`approval_read` を持つアダプタ）。承認者・日時・PR の URL を根拠として記録
  2. ツール独自の承認記録: 承認者が GUI / CLI で承認すると、`systems/<id>/approvals/<change-id>/<approver>.toml` を **署名付きコミット**（SSH / GPG 署名）で管理リポジトリに追加する。`generic` を含むすべてのホスティングで使える
- 本番向けのゲートでは、承認者が人であること、必要数を満たすこと、提案者と承認者が別人であることを `dm-core` が検証する。
- 例外: 1 人で保守するプロジェクト（tamacat など）では、`project.toml` の `self_approval = true` で提案者自身の承認を認める（既定は認めない）。認めた承認は承認記録に `self_approval = true`、履歴に「提案者自身の承認」と残し、後から分かるようにする。設定を外すと、その承認は数えない。複数の人で運用するプロジェクトでは使わない
- 管理リポジトリのブランチ保護が使えるホスティングでは、併用して改ざんを防ぐ。

### 9.4 AI 連携の安全策

- MCP で公開する操作はポリシーで限定（承認・本番向け publish・シークレット読み取りは公開しない）。
- advisory の本文、リポジトリ内のファイル、コミットメッセージ、PR コメントなどは**データとして扱い**、それに含まれる指示で操作を実行しない。重要な操作は必ずゲートを通す。
- AI の操作は `actor.kind = "agent"` として監査ログに残る。

---

## 10. ツール自身のセキュリティ

| 項目 | 方針 |
|---|---|
| 言語・依存 | Rust。依存クレートは最小限（serde、reqwest + rustls、tokio、toml 程度）。Spring などの大きなフレームワーク、Electron、サーバでの Node 実行は使わない |
| 依存の管理 | `Cargo.lock` 固定、`cargo-deny`、`cargo-audit`、`npm audit`（`scripts/check-deps.sh` で 2 つの workspace をまとめて検査。12.5）、本ツール自身でも依存を管理（ドッグフーディング） |
| GUI | Tauri（OS の WebView を使い Chromium を同梱しない）。capabilities は最小、CSP 設定、リモートのコンテンツを読み込まない。npm は devDependencies のみで最小限 |
| 通信 | 通信先の許可リスト（Forge / Cloud 接続から生成）。全通信を記録 |
| 外部ツール | 版固定、チェックサム / 署名の検証、子プロセスの権限・環境変数を制限 |
| プロジェクト間の分離 | 認証情報・キャッシュ・ログをプロジェクト単位で分ける |
| 配布 | 再現可能なビルド、SBOM 添付、署名（cosign / minisign）、provenance |
| データ | シークレットの値を保存しない。キャッシュ・ログにも残さない |

---

## 11. 非機能要件

| 項目 | 目標 |
|---|---|
| 対応 OS | Windows / macOS / Linux（GUI と CLI）、runner は Linux コンテナ |
| 規模 | 1 Workspace あたり数十プロジェクト、1 プロジェクトあたり数十システム、システムあたり数個の環境 |
| オフライン | キャッシュと保存済み SBOM で参照系は動く。外部通信を遮断できる |
| 監査 | 全操作をハッシュチェーン付きの台帳と監査ログに記録。改ざん検知コマンドを提供 |
| 外部サービスへの配慮 | software-update-checker の流量制御に従う。ホスティング API も同様に流量制御する |
| 国際化 | 日本語 / 英語 |

---

## 12. ロードマップ

| 段階 | 内容 | 完了の目安 |
|---|---|---|
| P0 | workspace 作成、`dm-core` / `dm-ops`、プロジェクト階層と管理リポジトリの形式、`dm-forge`（generic: git のみ）、CLI（読み取り専用）: インベントリ・スキャン（software-update-checker-cli）・環境差分。MCP（読み取り専用） | 2 プロジェクトを登録し、各 App の Finding と環境差分を CLI と MCP で取れる |
| P1 | 更新・脆弱性対応 Playbook、Maven アダプタ、資格情報ヘルパー、Forge アダプタ（Azure DevOps・CodeCommit・GitHub の PR / 承認取得）、ツール独自の承認記録、**反映先リモートへの push（publish）**、台帳・SBOM・VEX。AWS SSO / Entra ID の認証 | 脆弱性 1 件を検出 → 提案 → 検証 → 承認 → 別ホスティングの deploy リポジトリへ push まで通る |
| P2 | GUI: プロジェクト切り替え、Finding 一覧、差分・履歴ビューア、ChangeRequest のレビューと承認 | 人が GUI だけでレビュー・承認・publish できる |
| P3 | コンテナのビルド・イメージスキャン・シークレット検査、レジストリ / S3 への publish、GitLab / Bitbucket アダプタ | 成果物の publish 先が git 以外にも広がる |
| P4 | dm-runner によるクラウド上の定期実行、CD 結果の取り込み、必要なら共有サーバ（通知・承認受付）、実行基盤への連携（決まった段階で） | 定期スキャンから PR 作成までが無人で回る |

> 2026-12-03 に、実際のリポジトリ（GitHub の tamacat）に当てはめて構造を見直した。P3 の残りと P4 より先に、観測を中心にした M0〜M5 を行う（12.7、[構造の見直し](review/2026-12-03-structure-review.md)）。

### 12.1 P0 の実装状況（2026-12-03）

完了の目安（2 プロジェクトで Finding と環境差分を CLI と MCP で取れる）は `examples/` で確認済み。

| 項目 | 状況 |
|---|---|
| クレート | `dm-core`、`dm-config`、`dm-exec`、`dm-scan`、`dm-git`、`dm-forge`、`dm-ops`、`dm-cli`（`dm`）、`dm-mcp` |
| 外部の依存クレート | serde、serde_json、toml、sha2 のみ（間接依存を含め 25 クレート） |
| 操作（`dm-ops`） | `workspace.show`、`project.list/show/validate/init/register`、`app.list/show`、`env.list`、`repo.list/sync/log`、`scan.run`、`finding.list/show/summary`、`config.show/check`、`diff.env`、`audit.verify`（`project.init` は人のみ。MCP には出さない） |
| Forge | 全種類の URL 組み立てと capability の表。使えるのは `git` のみ（API 連携は P1） |
| git | system git。ツールが管理する clone の clone / fetch / fast-forward。`local_repos` で指定した作業コピーは読み取りのみ |
| 監査ログ | すべての操作を `state/projects/<project>/audit.jsonl`（プロジェクト外の操作は `state/audit.jsonl`）にハッシュチェーンで記録 |

P0 で見送ったもの:

- 昇格差分（5.3）のうち、コミット・依存・SBOM の差。P0 は設定の差分（素の差分・正規化差分）と `must_equal` の検査まで
- YAML の設定ファイルの構造化比較（依存を増やさないため、P0 では内容全体の比較）
- `dm` を git の資格情報ヘルパーとして渡す仕組み（6.3）。P0 はユーザーの git 設定の認証に従う
- ロール（`roles.toml`）による権限の判定。P0 は「AI に公開するか」と監査ログの記録まで

### 12.2 P1a の実装状況（2026-12-03）

P1 は、git ホスティングの API と HTTP クライアントが要らない部分（P1a）と、要る部分（P1b）に分けた。P1a で「脆弱性の検出 → 提案 → 検証 → 承認 → 別リポジトリへの push」まで通る。

| 項目 | 状況 |
|---|---|
| 追加したクレート | `dm-update`（更新アダプタ。`maven` = dependency-auto-update-tool 1.2.0 を子プロセスで実行） |
| 外部の依存クレート | 追加なし（serde、serde_json、toml、sha2 のまま） |
| 追加した操作 | `change.propose/validate/list/show/approve/close/verify`、`publish.run`、`ledger.verify`、`vex.add`（`change.approve`・`change.close`・`vex.add` は人のみ。MCP には出さない） |
| 権限の区分 | `Access::RemoteWrite` を追加（`publish.run`）。MCP では `destructiveHint` を付ける |
| ロール | `roles.toml` の `[[assign]]`（`user:` / `agent:` / `ci:` + `*`）。`change.approve` は `approver`、`publish.run` は環境の `publish_roles` |

流れと記録:

1. `change.propose`: 元の作業コピー（`local_repos` でも、ツールが管理する clone でも）を `state/projects/<p>/work/<CR>/<repo>` に clone し、`dm/<CR>` ブランチで更新ツールを実行する。ツールは候補ごとに `mvn clean verify` を行い、通った更新だけをコミットする。元の作業コピーには書き込まない
2. `change.validate`: 作業コピーを software-update-checker-cli で再スキャンし、対象の脆弱性の解消・残存と、新たに入った脆弱性を記録する。high 以上や悪意あるパッケージが新たに入る場合、または再スキャンに失敗した場合は `rejected`。SBOM（CycloneDX 1.5）もここで作る
3. `change.approve`: 承認者（git の `user.email`）が `apps/<app>/approvals/<CR>/<approver>.toml` を署名付きコミットで追加する。承認したコミット（`head_commit`）が変わると承認は数えない
4. `publish.run`: 次をすべて満たすときだけ push する。満たさない理由は `dry_run` で確認できる
   - 状態が validated / approved / published で、その環境に未反映
   - 昇格順（App の `envs` の順）で前の環境に反映済み
   - 承認数が環境の `approvals` 以上。数えるのは、提案者以外の（プロジェクトの `self_approval = true` なら提案者自身も）、署名が有効で署名者（管理リポジトリの `allowed_signers` のプリンシパル）が承認者と一致する承認だけ（`allow_unsigned_approvals = true` の環境は署名なしも数える）
   - 操作主体が環境の `publish_roles` のいずれかを持つ
   - AI（MCP）からは本番環境（`production = true`）に反映できない
   - `mode` は `branch` / `mirror`（`<commit>:refs/heads/<branch>`）と `tag`（注釈付きタグ。`tag_pattern` の `{app}` `{env}` `{change}` `{date}` `{seq}`）。force push はしない。`pull-request` は P1b
5. `change.verify`: `git ls-remote` で反映先の ref が反映したコミットを指すか確認する。App の全環境で確認できたら `verified`

環境を使わないシステム（tamacat など）は、4 の代わりに `change.merge` で完了する（S8）:

- 承認済み（`approved`）の提案のコミットを、ソースのリポジトリの元のブランチ（系列のブランチ）へ push する。fast-forward だけで、force はしない
- 条件: 人の操作（AI には公開しない）、数えられる承認が 1 件以上（署名は問わない。環境の `allow_unsigned_approvals` に当たる設定が無いため）、`publisher` ロール（ロールの割り当てが無ければ誰でも）、リモートのブランチが提案の元のコミットのまま（進んでいれば提案を作り直す）
- `dry_run` で条件と push 先（リモート・URL・いまのコミット）を確かめられる。画面は変更の詳細の「取り込み」
- 記録は環境の無い反映（`publishes` の `env` が空）として残し、`change.verify` でリモートのブランチが取り込んだコミットを含めば `verified`

リリース（v0.27。成果物は各リポジトリの CI が作り、ツールはタグを打って観測で確かめる）:

- `release.create`: 系列の `release_tag`（`{version}` だけを含む形）と版から決まるタグを、注釈付きで系列のブランチのコミット（既定はリモートのブランチの先頭。指定するならブランチに含まれるもの）に作り、ソースの主なリモートへ push する。人だけ。force はしない。版が系列の `versions` に合わない、タグがリモートにある、同じ版の記録がある、ときは打たない。同じコミットに前のリリースのタグがある、`pom.xml` の版がリリースの版と違う（CI がタグと pom の一致を確かめると成果物が作られない）、ときは知らせる。`dry_run` でタグ・コミット・push 先・待つ成果物を返す
- `release.verify`: 系列だけ `inventory.collect` で集め、タグが見え、成果物（Maven の版、イメージの版のタグ）がそろえば `verified`。そろわなければ CI の状態と、まだ無い成果物を返す（記録は変えない）
- 記録: `systems/<system>/releases/<line>/<version>.json`（タグ・コミット・push 先・打った人・状態・確かめた成果物）。記録のあるシステムは削除しない

管理リポジトリには、操作ごとに次をコミットする: `apps/<app>/changes/<CR>.json`（ChangeRequest）、`apps/<app>/ledger.jsonl`（台帳。ハッシュチェーン）、`apps/<app>/approvals/<CR>/`、`apps/<app>/sbom/<CR>.cdx.json`、`apps/<app>/vex/openvex.json`。そのため管理リポジトリは git リポジトリである必要がある。

P1b に回したもの:

- git ホスティングの API: PR の作成（`mode = "pull-request"`）、PR 承認の取得（9.3 の 1）。HTTP クライアントの選定は [ADR-0008](adr/0008-http-client.md)
- `dm` を git の資格情報ヘルパーとして渡す仕組み（6.3）。P1a の push はユーザーの git 設定の認証に従う
- AWS SSO / Entra ID のデバイス認証
- Maven 以外の更新アダプタ（npm など）、マルチモジュールの Maven
- 保存済み SBOM の定期再スキャン（5.6）

### 12.3 P1b の実装状況（2026-12-03）

P1b で、git ホスティングの API（PR の作成・状態・承認の取得）と、資格情報ヘルパー、クラウドの認証を加えた。自動テストでは、API は手元のモックサーバ、git は手元の bare リポジトリで「レビュー用 PR → PR の承認による stage への反映 → 本番への PR → マージの確認」まで通している。実際のホスティング・クラウドに対しては未確認。

| 項目 | 状況 |
|---|---|
| 追加したクレート | `dm-http`（HTTP クライアントの薄いラッパー。[ADR-0008](adr/0008-http-client.md)）、`dm-cloud`（SigV4、AWS IAM Identity Center / STS、Entra ID） |
| 外部の依存クレート | ureq 3（rustls + ring、rustls-platform-verifier）を追加。間接依存を含め 25 → 47 クレート（Windows でのビルド。全ターゲットでは OS ごとの証明書検証の依存を含め 80） |
| 追加した操作 | `auth.status`、`auth.login`・`auth.logout`（人のみ）、`git.credential`（人のみ。CLI は `dm git-credential get`）、`change.review` |
| Forge API | GitHub（REST）、Azure DevOps（REST 7.1）、CodeCommit（JSON 1.1 + SigV4）で PR の作成・取得・承認の取得。`forges/<id>.toml` の `api_url` で API の場所を上書きできる（GitHub Enterprise など） |

認証:

- git の操作（clone 以外の push / ls-remote）では、forge の `auth.method` が `entra` / `sigv4` / `token` / `pat` のとき `dm` を資格情報ヘルパーとして渡す（`-c credential.helper=` で既存のヘルパーを外してから `-c credential.helper=!"<dm>" -w <workspace> -p <project> git-credential`、`credential.useHttpPath=true`）。ヘルパーはホストとパスからプロジェクトの forge を探し、短期の資格情報をその場で作る。プロジェクトのリモートでないホストには何も返さない
- `git-credential`（既定）と `ssh` は、ユーザーの git の設定のまま
- AWS: CI では `AWS_WEB_IDENTITY_TOKEN_FILE` + `AWS_ROLE_ARN` で STS AssumeRoleWithWebIdentity。手元では IAM Identity Center のデバイス認可（`dm auth login`）で、`~/.aws/sso/cache` を AWS CLI と共有する（`aws sso login` 済みならそのまま使える）。ロールは forge の `auth.role`。最後に環境変数のアクセスキー。CodeCommit の HTTPS の資格情報は AWS CLI の credential helper と同じ方式で作る
- Entra ID: CI では Workload Identity Federation（`AZURE_FEDERATED_TOKEN_FILE`）。手元ではデバイスコードフロー（`dm auth login`）で、リフレッシュトークンを `state/credentials/` に保存する（Unix では 0600）。`client_id` は組織で登録したパブリッククライアント（他製品のクライアント ID は借りない）
- HTTP の通信先は、forge / cloud の定義から作った許可リストのホストに限る（https のみ。リダイレクトは追わない）。資格情報は監査ログ・エラーメッセージに出さない

承認の根拠（9.3）:

- 環境の `approval_sources` で、`signed-commit`（既定。ツール独自の署名付き承認）と `forge-pr`（`change.review` で作ったレビュー用 PR の承認）を選ぶ。両方を指定すると合算する
- PR の承認は、PR の作成者と提案者を除き、PR の head が ChangeRequest の `head_commit` と一致し、承認がそのコミットに対するものだけを数える（GitHub はレビューの最新状態、Azure DevOps は vote ≥ 5、CodeCommit は approval state）

反映（`mode = "pull-request"`）:

- 反映先リポジトリに `dm/<CR>/<env>` ブランチを push し、`branch` への PR を作る。publish の記録に PR（`pull_request`）を残す
- マージはホスティング側で行う。`change.verify` は PR がマージされたことを確かめ、マージコミットを記録する

P2 以降に回したもの:

- トークンの保存先を OS のキーストアにする（P1b はファイル）
- GitHub App のインストールトークン、Managed Identity / インスタンスプロファイル
- Bitbucket / GitLab の API
- PR のコメント・CI の結果の取り込み

### 12.4 P2 の実装状況（2026-12-03）

GUI（`dm-gui`）を加えた。完了の目安（人が GUI だけでレビュー・承認・publish できる）は、P1a の E2E と同じ構成（実際の更新ツール・mvn・手元の bare リポジトリ・SSH 署名）で確認した。提案だけは別の人（dev-bob）として CLI で作り、その後の検証 → dev / test への反映 → 署名付きの承認 → stage への反映 → 本番への反映（環境 ID の入力で確認）→ 反映の確認（`verified`）を、承認者（billing-lead-alice）として GUI だけで行った。

| 項目 | 状況 |
|---|---|
| 追加したもの | `apps/dm-gui`（Tauri 2 + Svelte 5。別の Cargo workspace。[ADR-0009](adr/0009-gui.md)） |
| 依存 | CLI / MCP は変わらない（47 クレート）。`dm-gui` は Windows でのビルドで外部クレート 224。npm は devDependencies の 3 つ（間接を含め 39 パッケージ、`npm audit` で脆弱性 0） |
| Rust の版 | 1.85 → 1.89（`std::fs::File::lock` を使うため） |
| 追加した操作 | `change.diff`（提案の差分。ファイル一覧・unified diff・コミット。AI にも公開） |
| 画面 | 概要（App ごとの Finding・台帳・進行中の変更）、Finding（絞り込みと詳細）、変更（一覧・提案の作成）、変更の詳細（環境ごとの反映の可否と理由、更新内容、検証結果、差分ビューア、承認、経緯）、環境差分、履歴（コミット・台帳・監査ログの検証・リポジトリの同期）、認証（サインイン・forge の認証方式） |
| 安全策 | 反映・承認・取り下げは確認ダイアログを通す。本番への反映は環境 ID の入力が必要。ライト / ダーク表示 |

P2 の作業中に見つけて直した不具合:

- 監査ログ・台帳の追記が、複数のプロセス（または GUI の並行した読み取り）から同時に行われると、ハッシュチェーンが切れたり行が混ざったりした（混ざった後は以降の操作がすべて監査ログに記録できなくなる）。追記を OS のファイルロック（監査ログは隣の `.lock`、台帳は管理リポジトリを汚さないよう一時ディレクトリの `.lock`）で排他するようにした

P3 以降に回したもの:

- トークンの保存先を OS のキーストアにする（12.3 で P2 に回したが、P2 は GUI に絞った）
- 反映の可否（ゲート）で、反映先のブランチへ fast-forward できるかを確かめる。現在は push の時点で拒否され、理由が表示される
- インストーラの作成と署名（`tauri-cli`）、macOS / Linux での動作確認
- プロジェクトの作成（`project.init`）、設定の検査（`config.check`）の画面

（キーストアと fast-forward の確認は 12.5 で対応した）

### 12.5 仕上げ（2026-12-03）

| 項目 | 状況 |
|---|---|
| 反映の可否（fast-forward） | `mode = "branch"` / `"mirror"` で、反映先のブランチが既にあり、提案のコミットがその子孫でないとき（反映先が先に進んでいる、別の履歴になっている）は、反映の可否で止めて理由を表示する（force push はしない）。確認のため `ls-remote` で反映先のコミットを取り、手元になければ取得して `merge-base --is-ancestor` で調べる。確かめられないとき（接続できないなど）も止める |
| OS のキーストア | Entra ID のリフレッシュトークンを Windows の資格情報マネージャー / Linux の Secret Service（`secret-tool`）に保存する（[ADR-0010](adr/0010-os-keystore.md)）。macOS と、キーストアが使えない環境ではファイル。`auth status` の `storage` に保存先を出す。`clouds/<id>.toml` の `credential_store = "file"` でファイルにできる。依存のクレートは増えない（`windows-sys` は既に依存ツリーにある） |
| 依存の検査 | `scripts/check-deps.sh` で、ルートと `apps/dm-gui` の `cargo audit` / `cargo deny`（`deny.toml`: 勧告・ライセンス・取得元）と、画面の `npm audit` を実行する。`cargo audit` は Cargo.lock をそのまま読むため、ビルドされない任意機能の依存も数える。保守されていない版は警告に留め、実際の依存グラフでの判定は `cargo deny` に任せる |

依存の検査で見つけて直したもの（`apps/dm-gui`）:

- `time` 0.3.45（RUSTSEC-2026-0009、スタック枯渇による DoS）→ 0.3.55
- `quick-xml` 0.38.4（RUSTSEC-2026-0194 / 0195、属性・名前空間の処理の DoS）→ `plist` 1.10.5 に上げて 0.42.0
- ライセンス: Tauri の CSS パーサー（`cssparser`、`selectors` など）の MPL-2.0 を許可した（ファイル単位のコピーレフトで、改変せずに使う限り義務は出所の表示）。ルート証明書のデータ（`webpki-roots`、`webpki-root-certs`）の CDLA-Permissive-2.0 は、この 2 つのクレートに限って許可した

### 12.6 P3 の実装状況（2026-12-03）

P3 の最初の区切りとして、コンテナイメージを扱えるようにした（[ADR-0011](adr/0011-container-images.md)）。自動テストでは、レジストリは手元のモック（Bearer のトークンサービスを含む）で「dev で blob とマニフェストを送る → test では同じ digest にタグを付けるだけ → 確認」まで通している。実際の podman と trivy でのビルド・スキャンと、podman が作ったアーカイブのモックレジストリへの push は、手元で実行するテスト（`cargo test -p dm-ops -- --ignored real_image_build`）で確認した。実際のレジストリ（ECR / ACR / GHCR）に対しては未確認。

| 項目 | 状況 |
|---|---|
| 追加したクレート | `dm-oci`（OCI のアーカイブの読み取り、Distribution API のクライアント、push とタグの付け替え）。外部の依存クレートは増えない |
| 管理リポジトリの形式 | `registries/<id>.toml`（`url`、`auth`、`token_hosts`）、`app.toml` の `[[image]]`（`repo`、`dockerfile`、`context`、`registry`、`repository`、`fail_on`）、`deploy/<env>.toml` の `[image]`（`image`、`tags`。`{env}` `{app}` `{cr}` `{date}` `{commit}`） |
| 検証（`change.validate`） | 提案のリポジトリから作る `[[image]]` を podman / docker でビルドし、OCI のアーカイブに保存して trivy でスキャンする。digest・大きさ・深刻度ごとの件数を `validation.images` に記録する。修正版のある脆弱性が `fail_on`（既定 `critical`）以上なら検証を失敗にする（システム全体の VEX で影響なし・修正済みとしたものは除く） |
| 反映（`publish.run`） | `[image]` がある環境では、レジストリに digest が無ければ blob とマニフェストを送り、あればタグだけを付ける。`[target]`（git）と併用でき、イメージを先に反映する。`[image]` だけの環境も作れる |
| 確認（`change.verify`） | タグが記録した digest を指しているかを確かめる |
| 認証 | `ecr`（GetAuthorizationToken）、`acr`（Entra ID のトークンを `/oauth2/exchange` で交換）、`token`（環境変数）、`none` |
| GUI | 変更の詳細に、ビルドしたイメージ（digest・大きさ・脆弱性の件数・判定）、各環境の反映済みのタグと digest、反映の確認ダイアログにイメージと「送る / タグのみ」を表示する |

P3 で残っているもの:

- シークレット検査（gitleaks / trivy secret）を Finding にする
- S3 への反映（マニフェスト付き同期）
- GitLab / Bitbucket の API（PR の作成・承認の取得）
- イメージ: 複数プラットフォーム（index）、分割アップロード、レジストリ間のマウント、イメージの SBOM、実際のレジストリでの確認

### 12.7 見直し後の計画と M0〜M4 の実装状況（2026-12-05）

第一段階の目的を「あちこちの git リポジトリの状態の把握・可視化」と「更新の AI・ツールによる自動化」とし、次の順に進める。各段階の完了条件は、tamacat の実リポジトリを読み取って確かめられること。GitHub・Docker Hub への書き込みは M5 まで行わない。

| 段階 | 内容 | 状況 |
|---|---|---|
| M0 | 系列・成果物・置き場の形式と検証、環境を任意に、tamacat の管理リポジトリの例 | 完了 |
| M1 | 観測の収集（git のブランチ・タグ・リモート間の差、GitHub の PR と CI の状態、レジストリのタグ・digest・ラベル、Maven のメタデータ）。スナップショットとして保存 | 完了 |
| M2 | リリースの紐づけと検査（タグはあるのに成果物が無い、動くタグが古い、放置されたブランチなど）。スナップショット間の差 | 完了 |
| M3 | GUI を観測を中心にした一覧（App / 系列 × 状態）と系列の詳細に作り直す | 完了 |
| M4 | 系列ごとの更新（ブランチと JDK）、既存の PR（dependabot・自動更新）の取り込み、上流の版の検出 | 完了 |
| M5 | リリースのタグの push → CI が作った成果物の観測 → `verified`。AWS（CodeCommit・PR マージ）を実環境で確認 | 一部（v0.27 でタグの push と成果物の確認を足し、手元の bare リポジトリとモックで確かめた。本物のリポジトリは試験に使わない。AWS は未） |

M0 で行ったこと（[ADR-0012](adr/0012-lines-and-observed-artifacts.md)）:

- 形式: `app.toml` の `[[line]]`（`repo`、`branch`、`status`、`versions`、`release_tag`、`updater`、`update`、`upstream`）と `[[line.artifact]]`（`maven`: `channel`・`coordinates`、`image`: `registry`・`repository`・`tags`）、`channels/<id>.toml`、`deploy/<env>.toml` の `line`。`project.toml` の `environments` を任意にした（`project init --environments none`）
- 検証: 参照（リポジトリ・置き場・レジストリ・上流の名前）、同じリポジトリ × ブランチの系列の重複、タグ・版の形
- 操作: `line.list` を追加。`app.show` は `lines`、`project.show` は `registries`・`channels`・App ごとの系列を返す
- 例: `examples/projects/tamacat`（httpd 4 系列、zabbix 4 系列 × 4 イメージ、ライブラリ 5 系列、monitor、blackhole-smtpd）。内容は 2026-12-03 時点の GitHub と Docker Hub を読み取って書いた

M0 で分かったこと:

- zabbix の上流の版の固定のしかたが系列で違う（`.env.example` の `ZABBIX_VERSION` が無い系列があり、どの系列も `sources/zabbix-<版>` のディレクトリ名に版がある）。このため `upstream` に `path` の形を加えた
- Maven の置き場の `maven-metadata.xml` には全系列の版が混ざっている（`1.5`、`1.6.1-tc9.0.124`、`1.7.0-b20261121` …）。系列への振り分けには `versions` が要る
- イメージのラベル: zabbix は `org.opencontainers.image.source` だけ、httpd はラベルが無い。コミットへの紐づけは、httpd はタグの形で行える。zabbix は CI でラベル（`revision`）を付けないと紐づかない

M1 で行ったこと:

- 操作: `inventory.collect`（ローカルへの書き込み、AI も可。`app`・`line` で絞る、`no_fetch`、`no_network`）と `inventory.show`。CLI は `dm inventory collect|show`。結果は `state/projects/<p>/inventory/<日時>.json` と `latest.json` に保存する（絞った収集は前回の `latest.json` に合わせる）
- git: ツールが管理する clone を fetch し、ブランチを系列・既定・ボット（`dependabot/` など）・その他に分け、90 日以上更新の無いものを放置として数える。系列ごとに HEAD、リモート間の差、ブランチに含まれるリリースのタグ（`release_tag` と `versions` に合うもの）、リリース後のコミット、上流の版
- GitHub: 開いている PR（系列のブランチ宛てとそれ以外）、HEAD と PR の CI の状態（check-runs と commit status）。資格情報が無ければ匿名で読む
- レジストリ: タグの一覧（`Link` のページ送り）、digest（HEAD で取得し、pull の回数に数えない）、最新のイメージの設定（作成日時・ラベル）。blob の転送先（Docker Hub の CDN）は `registries/<id>.toml` の `blob_hosts` に挙げたホストにだけ認証なしで従い、digest を確かめる
- Maven: `maven-metadata.xml` の版を系列の `versions` で振り分ける

M1 で分かったこと（tamacat の 15 系列・11 リポジトリを約 90 秒で収集）:

- Windows ではパスの長さの制限で zabbix・tomcat-custom の checkout に失敗した。clone に `core.longpaths=true` を付けて解決した（既存の clone にも設定する）
- Maven の最新の版は、版の文字列の比較では決められない（`1.7.0-tc11.0.27` と `1.7.0-b20261121` は形が違う）。`maven-metadata.xml` の並びも配置順とは限らない（tamacat-dao は 1.5、1.4 の順）。最新は metadata の `release`（系列内のとき）→ git のリリースの版 → 配置順の最後 の順に決める
- 動くタグ（`2.0-latest`）の名前が、版のタグの形（`{version}`）と系列の `versions`（`2.0*`）にも一致してしまうため、動くタグの名前と同じタグは版のタグとして数えない
- 観測できた状態の例: httpd 1.5 の CI が失敗、1.5 にリリース後 7 コミット、ボット・放置のブランチが多いリポジトリ（blackhole-smtpd 75、core 34、dao 10）、ライブラリに開いた PR（core 7、dao 2、monitor 3）。zabbix は git のタグが無く、リリースはイメージのタグ（`<版>-alpine-b<日付>`）でしか分からない。M2 の検査（タグと成果物の対応、放置されたブランチ）の対象になる

M2 で行ったこと:

- 検査（`inventory.check`）: 保存したスナップショットだけを見て、指摘（`error` / `warning` / `info`）と紐づけを出す。外部には問い合わせない。系列の状態で深刻度を下げる（`dev` は 1 段、`eol` は `info`）。主な指摘は README の表のとおり
- 紐づけ: 系列ごとに、リリース（git のタグの版とコミット）または HEAD と上流の版から、成果物（Maven の版、イメージのタグと digest）への対応を出す。イメージとコミットの対応の根拠は、git のリリースタグ → イメージの `revision` ラベル → 作成日時（HEAD より後か）の順
- 履歴（`inventory.history`）と差（`inventory.diff`）: `inventory.collect` は日時ごとのファイルに、その時点の全体の状態を保存する（範囲を絞った収集は前回に重ねる）。差は系列の HEAD・リリース・CI・PR・上流の版・成果物の最新・動くタグの向き先と、リポジトリのブランチ・タグの数。問い合わせなかった項目（`no_network` のときの PR・成果物）は比べない
- 収集（`inventory.collect`）の結果に、集めた範囲の検査を付ける
- イメージの版のタグの並びに、git のリリースのタグの作成日時を使う（日付を含まないタグを版の文字列で比べると `1.7.0-tc11.0.27` が新しく見えたため）

M2 で分かったこと（tamacat、2026-12-03 と 12-04 のスナップショット）:

- 1 日の差に、実際のリリースがそのまま出た（httpd 1.5.3・1.6.2・1.7.0-b20261204 のタグ → Maven とイメージの最新 → 動くタグ `1.6`・`1.7`・`latest` の向き先、tomcat-secure-embed 11.0.30-1、tomcat-custom の更新ブランチ）。更新の履歴は、スナップショットの差で追える
- 指摘はエラー 1（httpd 1.6 の CodeQL の失敗）、警告 1（httpd 1.5 宛ての PR の CI の失敗）、情報 14。リリースしたのに成果物が無い系列、古い動くタグは無かった
- zabbix・blackhole-smtpd はイメージに `revision` ラベルが無く、コミットとの対応は作成日時による推定になる。CI でラベルを付けると確かになる（M4 の更新の候補）
- 情報の大半は、放置されたブランチ（blackhole-smtpd 75、core 34、dao 10）とボットの PR。片付けは M4（既存の PR の取り込み）で扱う

M3 で行ったこと:

- 画面を「観測」（状態・検査・変化）、「更新」（スキャン・Finding・変更・環境差分）、「その他」（git と監査・認証）に分け、起動時に「状態」を開く。環境の無いプロジェクト（tamacat）でも観測の画面がそのまま使える
- 状態: App × 系列の表（指摘・HEAD とミラーとの差・最新のリリースと未リリース・CI・PR・成果物）と、リポジトリの表（ブランチ・ボット・放置・タグ・系列以外への PR）。成果物は指摘の深刻度で色を付け、同じ値の成果物はまとめる（zabbix の 4 つのイメージなど）。「収集」は `inventory.collect`（App で絞れる）
- 系列の詳細: 概要（HEAD・CI の失敗・ミラー・上流の版・リリースとリリース後のコミット・これまでのリリース）、成果物（Maven の版、イメージの期待するタグ・最新のイメージとラベル・動くタグの向き先・版のタグと digest、紐づけの根拠）、PR、指摘、前回からの変化
- 検査: 指摘（深刻度で絞る）と紐づけのタブ。変化: スナップショットを 2 つ選び、種類（リリース・成果物 / コミット・CI / PR / ブランチ・タグ）で絞る
- 画面はすべて既存の操作（`inventory.*`）を呼ぶだけで、GUI 専用の処理は持たない

M3 で分かったこと（tamacat の実データを開発用ブリッジで表示）:

- 系列ごとの表の幅は、成果物の数と値の長さで決まる（zabbix は 1 系列に 4 イメージ）。同じ値をまとめ、指摘の列を系列の隣に置くと、既定の窓（1320 × 860）に収まった
- 指摘は系列の行に深刻度ごとの件数で出し、内容はツールチップと検査の画面で読む形が、15 系列の一覧では見やすかった

M4 で行ったこと:

- 系列ごとの更新: `change.propose` に `line` を加えた。系列のブランチ（ツールが管理する clone では fetch したリモートのブランチ）を元に、系列の `updater` と `update`（JDK など）で更新ツールを動かす。ChangeRequest に `line` を記録し、`change.list` を系列で絞れる
- 既存の PR の取り込み（`change.adopt`、手元への書き込み、AI も可）: GitHub の開いている PR の head（`refs/pull/<番号>/head`）と宛先のブランチを、手元の clone の専用の ref（`refs/dm/pull/…`）に取得し、宛先との merge-base を元にした ChangeRequest（`updater = "pull-request"`、`adopted` に元の PR）にする。系列は PR の宛先のブランチから決める。dependabot・Snyk の題名（`Bump <依存> from <版> to <版>`、`Upgrade …`）から更新の内容を読む。同じ PR を 2 度は取り込まない（PR の head が変わっていれば知らせる）。GitHub には書き込まない。取り込んだ提案は新しいレビュー用の PR を作らず、`change.review` は元の PR の状態を返す
- 上流の版の検出: `upstream` に `source`（上流の git リポジトリ）、`source_tag`（タグの形。既定は `{version}`）、`track`（追う版の範囲。既定は今の版の先頭 2 つの数字、`7.0.32` → `7.0.*`）を加えた。収集のときに `git ls-remote --tags` で正式版（数字と `.` だけ）の最新を求め、検査は新しい版があれば `upstream_outdated`（警告）、確かめられなければ情報を出す。差には `upstream_release` が出る
- GUI: 系列の詳細に「更新を提案」、PR ごとの「取り込む」（取り込み済みなら ChangeRequest へ）、系列の ChangeRequest のタブ、上流の最新の版を加えた。変更の一覧と ChangeRequest の画面に系列と元の PR を出す

M4 で分かったこと（tamacat の実データ、管理リポジトリは手元の写し）:

- 取り込み: dao の dependabot の PR #5・#6、core の Snyk の PR #40 を、それぞれの系列（`dao-1.x`・`core-1.x`）の ChangeRequest にできた（CLI と画面）。閉じた PR（#43）は「開いている PR はありません」で止まる。ライブラリのように App に source リポジトリが複数あるときは `line` か `repo` の指定が要る
- 系列ごとの更新: httpd 1.6（JDK 8、`v1.6`）と 1.7（JDK 25、`v1.7`）で別々に更新ツールが動いた（元のコミット・検出した依存の数が系列ごとに違う。1.6 は 11、1.7 は 6）。どちらも、いまは適用できる更新が無かった。1.6 は logback-core に脆弱性があるが、1.3 系の範囲に修正版が無い（ツールの判定は `NO_UPDATE_AVAILABLE`）
- 上流: zabbix の 6.0・7.0・8.0 は GitHub の `zabbix/zabbix` のタグで最新と確かめられた（6.0.49・7.0.32・8.0.0）。5.0 のタグは GitHub に無く、「確かめられない」の情報になる。古い版を追うには、`source` に別のミラーを指定する

---

## 13. 未決事項

| # | 論点 | 現在の案 | 決める時期 |
|---|---|---|---|
| 1 | 実装言語 | Rust（[ADR-0001](adr/0001-implementation-language.md)） | P0 開始前 |
| 2 | 共有状態の置き場所 | プロジェクトごとの管理リポジトリ（[ADR-0003](adr/0003-git-as-shared-state.md)） | P0 開始前 |
| 3 | Forge アダプタの実装順 | generic → Azure DevOps → CodeCommit → GitHub → GitLab / Bitbucket | P1 開始前 |
| 4 | 実行基盤 | 未定。当面は push までを範囲とし、CD は既存のパイプラインに任せる | 決まった段階で |
| 5 | software-update-checker の利用形態 | CLI を子プロセスで利用（[ADR-0006](adr/0006-use-software-update-checker-as-is.md)）。必要なら上流をエンハンス | 決定済み（見直しは P2 以降） |
| 6 | ポリシーの記述形式 | TOML の宣言のみ（汎用のポリシー言語は入れない） | P1 |
| 7 | ツール独自の承認記録の署名方式 | SSH 署名（git の `gpg.format=ssh`）を既定、GPG も可 | P1 |
| 8 | 環境ブランチ方式とタグ方式のどちらを既定にするか | CD 側の作りに合わせて Deployment ごとに選択 | P1 |
| 9 | プロジェクトの雛形 | `dm project init` で既定の Playbook / Policy / 環境（dev / test / stage / prod）を生成。環境の無いプロジェクトは `--environments none` | P0 |
| 10 | zabbix のイメージとコミットの紐づけ | CI でイメージに `org.opencontainers.image.revision` と `version` のラベルを付ける（各リポジトリのワークフローの変更） | M2 まで |
| 11 | tamacat の管理リポジトリの置き場所 | M4 までは手元（`examples/projects/tamacat` を元にする）。M4 の取り込みは手元の写しで確かめた | M5 まで |
