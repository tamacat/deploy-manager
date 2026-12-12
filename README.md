# deploy-manager

AIエージェントと人間が協力して、アプリの更新作業とセキュリティ脆弱性への対応を行うためのツールです。
人やAIのスキルに依存せず、同じ手順・同じ品質で作業できるようにすることを目指しています。

- 設計: [docs/design.md](docs/design.md)
- 判断の記録: [docs/adr/](docs/adr/)

現在は **P2** の段階です。できることは次のとおりです。

- プロジェクト → アプリ / システム → 環境 の階層で、複数のプロジェクトを管理する（1 プロジェクト = 1 管理リポジトリ）
- 依存の脆弱性・EOL・更新候補を [software-update-checker-cli](https://github.com/tamacat/dependency-auto-update-tool/tree/main/software-update-checker) でスキャンし、優先度順に一覧する
- 環境ごとの設定（base + overlay）の差分を、環境依存とシークレットを除いて比較する
- git ホスティング（GitHub / GitLab / Azure DevOps / CodeCommit / Bitbucket / 汎用 git）のリモートを扱う（PR の作成・承認の取得は GitHub / Azure DevOps / CodeCommit）
- 同じ操作を CLI（`dm`）と MCP サーバ（`dm-mcp`）から使う。すべての操作を監査ログに残す
- Maven の依存更新を提案・検証し（[dependency-auto-update-tool](https://github.com/tamacat/dependency-auto-update-tool)）、人の署名付き承認を経て、環境ごとの反映先リポジトリへ push する。経緯は管理リポジトリの台帳・SBOM・VEX に残す
- GUI（`dm-gui`）で、システム・系列ごとのリポジトリと成果物の状態・検査・変化を見る。Finding・差分・検証結果を確認し、承認と環境ごとの反映を行う
- git ホスティングの PR を承認の根拠にしたり、PR 経由で反映したりする。push の認証は `dm` が短期の資格情報を作って git に渡す（AWS IAM Identity Center / Entra ID / トークン）

2026-12-03 に、実際のリポジトリ（GitHub の tamacat）に当てはめて構造を見直しました（[構造の見直し](docs/review/2026-12-03-structure-review.md)）。
いまは、リポジトリの状態を把握できるようにする段階（M0〜M5。[設計書 12.7](docs/design.md)）を進めています。
M0 では、システム（当時は App）の下に系列（版ごとのブランチ・版ごとのリポジトリ）とそこから出る成果物を書けるようにし、環境を任意にしました（[ADR-0012](docs/adr/0012-lines-and-observed-artifacts.md)）。
M1 では、リポジトリ・系列・成果物の実際の状態を集めて保存できるようにしました（`inventory collect` / `inventory show`）。
M2 では、集めた状態の検査（リリースと成果物の紐づけ、注意すべき状態）と、スナップショット間の差（更新の履歴）を加えました（`inventory check` / `inventory diff` / `inventory history`）。
M3 では、GUI を観測を中心に組み直しました（状態・系列の詳細・検査・変化の画面）。
M4 では、系列ごとの更新（系列のブランチと JDK）、既存の PR（dependabot など）の ChangeRequest への取り込み、上流の新しい版の検出を加えました（`change propose --line` / `change adopt`）。

## ビルド

Rust 1.89 以降が必要です。

```powershell
cargo build --release
```

`target/release/` に `dm`（CLI）と `dm-mcp`（MCP サーバ）ができます。
GUI（`dm-gui`）は依存が大きいので別の Cargo workspace です（[GUI](#gui) を見てください）。
スキャンには software-update-checker-cli が必要です。PATH に置くか、`workspace.toml` の `[tools.software-update-checker-cli]` で場所を指定してください。
Go（`[tools.go]`、または PATH）があれば、go.mod の依存のうちバイナリに入らないもの（ほかの OS 向けのコードやテストの道具だけが使うもの）を `go list` で見分け、その Finding を成果物に入らない扱いにします。ビルドの対象はソースの `go_target`（既定 `linux/amd64`。Linux と Windows のように複数書くと、どれかでバイナリに入るものを入るとみなす）、ビルドタグは `go_tags`、たどる main パッケージは `go_packages`（既定はモジュールのすべて）で変えられます。

## 使い方

サンプルのワークスペース（3 プロジェクト）で試せます。詳しくは [examples/README.md](examples/README.md) を見てください。

```powershell
$env:DM_WORKSPACE = "examples/workspace.toml"
dm project list
dm -p tamacat line list
dm -p billing diff env --system web-api --from stage --to prod
dm -p billing scan run
dm -p billing finding list --min-severity high
dm finding summary
dm --help
```

`--json` を付けると、結果を JSON で出力します。

### 新しいプロジェクト

```powershell
dm project init --id myproj --path C:/work/dm/myproj-mgmt --name "マイプロジェクト"
# ほかの人が作った管理リポジトリは、git で clone してから登録する（ID は project.toml から読む。リモートには接続しない）
git clone <管理リポジトリの URL> C:/work/dm/billing-mgmt
dm project register --path C:/work/dm/billing-mgmt
dm -p myproj project update --description "説明"
dm -p myproj system create --system web-api --name "請求 API" --envs dev,prod   # 省略時はプロジェクトの全環境
dm -p myproj system update --system web-api --envs ""                         # 空でプロジェクトの全環境に戻す
dm -p myproj system delete --system web-api                                   # 変更・承認・台帳などの記録があれば断る

# git ホスティングとの接続と、ソース管理のリポジトリの連携
dm -p myproj forge create --forge github --kind github --auth_method git-credential
dm -p myproj source test --forge github --path tamacat/tamacat-httpd              # 保存の前に読めるか確かめる
dm -p myproj source create --system web-api --source api --forge github --path tamacat/tamacat-httpd --updater maven
dm -p myproj source test --system web-api --source api                           # 既定のブランチ・ブランチ・タグ・開いている PR

# 環境（昇格の順・承認の決まり）と、システムの環境ごとのデプロイ管理
dm -p myproj env create --env stage --before prod --approvals 1 --publish-roles publisher-nonprod
dm -p myproj env update --env prod --production --approvals 2 --approval-sources signed-commit,forge-pr
dm -p myproj env order --order dev,stage,prod
dm -p myproj deploy update --system web-api --env prod --target source --source api --mode pull-request --branch release/prod
dm -p myproj deploy update --system web-api --env stage --target repo --forge codecommit-tokyo --path web-api-delivery --mode tag --tag-pattern "web-api/{date}-{seq}"
dm -p myproj deploy test --system web-api --env prod                             # 反映先を読めるか・ブランチがあるか
dm -p myproj env delete --env stage                                              # デプロイ管理などが参照していれば断る

# 成果物の置き場と、系列・成果物
dm -p myproj registry create --registry dockerhub --url https://registry-1.docker.io --token-hosts auth.docker.io --blob-hosts "*.docker.com"
dm -p myproj channel create --channel tamacat-mvn --url https://raw.githubusercontent.com/tamacat/tamacat.github.io/mvn-repo/
dm -p myproj line create --system web-api --line 1.7 --source api --branch v1.7 --versions "1.7.*" --release-tag "v{version}" --jdk 25
dm -p myproj artifact create --system web-api --line 1.7 --artifact jar --kind maven --channel tamacat-mvn --coordinates org.tamacat:tamacat-httpd
dm -p myproj artifact create --system web-api --line 1.7 --artifact image --kind image --registry dockerhub --repository tamacat/tamacat-httpd --tags "{version},1.7,latest"
dm -p myproj registry test --registry dockerhub --repository tamacat/tamacat-httpd   # タグを読めるか
dm -p myproj channel test --channel tamacat-mvn --coordinates org.tamacat:tamacat-httpd  # 版を読めるか
```

`project init` は管理リポジトリの雛形を作って git にし（最初のコミットまで）、ワークスペースに登録します。
環境（dev → prod）へ反映しないプロジェクト（OSS の配布物など）は `--environments none` で作ります。
設定の操作は、人が書いたコメントと並び順を残して TOML を書き換え、管理リポジトリが git なら操作ごとにコミットします。AI（MCP）には公開しません。
GUI では、サイドバーの「新しいプロジェクト」と、構成の画面（プロジェクトの「編集」、システムの追加・編集・削除、接続のタブの git ホスティングとの接続、システムのソース管理の連携、環境のタブの環境の追加・並べ替え・承認の決まり、システムのデプロイ管理、系列と成果物、接続のタブのレジストリと Maven の置き場）から行えます。
系列を保存すると、その系列だけ状態を集めて系列の画面を開きます。系列の「もとに追加」で、ある系列の設定と成果物を写して新しい系列を作れます（タグの中の系列 ID は置き換え）。上流の版（`upstream`）も系列のダイアログで 1 つ書けます。
「確かめる」（`forge test` / `source test` / `deploy test` / `registry test` / `channel test`）は読むだけです。`git ls-remote` でブランチとタグを読み、GitHub では API で開いている PR を読みます（clone はしません）。

### 系列と成果物

版ごとのブランチ（または版ごとのリポジトリ）を系列として書き、系列から出る成果物（Maven、コンテナイメージ）を並べます。
成果物は各リポジトリの CI が作ったものを観測して、git のタグ・コミットに紐づけます。
書き方は [examples/projects/tamacat](examples/projects/tamacat) と [ADR-0012](docs/adr/0012-lines-and-observed-artifacts.md) を見てください。

### 状態の観測（M1）

```powershell
dm -p tamacat inventory collect                       # 全システム（git の fetch、GitHub・レジストリ・Maven の読み取り）
dm -p tamacat inventory collect --system httpd --line 1.7
dm -p tamacat inventory show
```

系列ごとに、次の項目を集めます。
- HEAD
- 他のリモート（ミラー）との差
- 最新のリリースタグと、それ以降の未リリースのコミット
- 開いている PR と CI の状態（GitHub）
- 上流の版
- 成果物: Maven の版、イメージの版のタグ・動くタグ（`1.7`、`latest`）が指す digest・最新のイメージのラベル

リポジトリごとに、ボットのブランチや放置されたブランチ、系列以外への PR も集めます。

- 外部への問い合わせは読み取りだけです。結果は `state/projects/<project>/inventory/` に、日時ごとのファイルと `latest.json` として保存します。
- `--no-fetch` を付けると手元の clone の状態で集め、`--no-network` を付けると git 以外へ問い合わせません。
- GitHub の API は forge の資格情報を使います。使えなければ認証なしで呼びます（公開リポジトリ。回数の制限は 1 時間に 60 回）。
- Docker Hub のイメージのラベルを読むには、`registries/<id>.toml` の `blob_hosts = ["*.docker.com"]` が必要です（設定の blob が CDN へリダイレクトされるため）。

### 検査と更新の履歴（M2）

```powershell
dm -p tamacat inventory check                         # 最新の状態の指摘と、リリースと成果物の紐づけ
dm -p tamacat inventory check --system httpd --line 1.7
dm -p tamacat inventory history                       # 保存したスナップショット
dm -p tamacat inventory diff                          # 最新とその 1 つ前の差
dm -p tamacat inventory diff --from 20261203T142322Z --system httpd
```

検査は保存した状態だけを見ます（外部には問い合わせません）。指摘は重い順に `error` / `warning` / `info` です。系列が `dev` なら 1 段、`eol` なら `info` まで下げます。

| 深刻度 | 主な指摘 |
|---|---|
| error | リリースのタグはあるのに成果物（Maven の版、イメージのタグ）が無い、HEAD の CI が失敗、収集のエラー |
| warning | リリース後の未リリースのコミット、リリースのタグが無い、動くタグが最新の版を指していない・無い、ミラーとの差、PR の CI の失敗、イメージが HEAD より古い（ブランチから作る系列） |
| info | ボットの PR（取り込みの候補）、開いている PR、放置されたブランチ、系列以外への PR、コミットのラベルが無いイメージ |

紐づけは、系列ごとに「どのコミット・版がどの成果物になったか」を、根拠（git のリリースタグ / イメージのラベル / 作成日時）と一緒に出します。
`inventory collect` は毎回、その時点の全体の状態を日時ごとのファイルに保存します（範囲を絞った収集も前回の状態に重ねます）。`inventory diff` はその間の HEAD・リリース・CI・PR・上流の版・成果物・動くタグ・ブランチの変化を並べます。

### 系列ごとの更新と PR の取り込み（M4）

```powershell
dm -p tamacat change propose --system httpd --line 1.6     # v1.6 を JDK 8 で更新・検証
dm -p tamacat change propose --system httpd --line 1.7     # v1.7 を JDK 25 で
dm -p tamacat change adopt --system libs --line dao-1.x --pr 6   # 開いている PR を ChangeRequest に
dm -p tamacat change list --system libs --line dao-1.x
```

`change propose --line` は系列のブランチを元に、系列の `updater` と `update`（`jdk` など）で提案します。系列に JDK が無ければソースの `update.jdk` を使い（画面ではソースと系列のダイアログの「ビルドに使う JDK」）、どちらも無ければアダプタを動かす前に止めます。
画面のスキャンは、すべてのシステムをまとめても、システムのカードから 1 つずつでも行えます。
Finding には依存の範囲（`scope`）が付き、成果物に入らない依存（test・provided・dev など）は優先度が後ろになります（深刻度は変えません）。`finding list --shipped-only` と画面の「成果物に入る依存だけ」（既定）で除けます。範囲を出すには software-update-checker-cli が `component.scope` を JSON に出す版である必要があります。
成果物に入らない道具の lock ファイル（上流のソースにある開発用の package-lock.json など）は、ソースの `scan_exclude`（画面ではソースのダイアログの「スキャンから外すパス」）でスキャンから外せます。
脆弱性が影響しないと判断したら、VEX として記録します（`vex add --line <系列> --component <purl>`、画面では Finding の詳細の「判断を記録する」）。系列や部品を指定すると、その範囲だけに効きます。影響なし・修正済みとしたものは、`finding list --hide-vex-resolved` と画面の「VEX で対応不要としたものを隠す」（既定）で除け、更新の提案の対象から外れます。
`change adopt` は GitHub の開いている PR の head を手元に取得し、PR の宛先のブランチの系列の ChangeRequest にします（GitHub には書き込みません）。dependabot・Snyk の題名から更新の内容を読みます。取り込んだ後は、ほかの提案と同じく検証・承認・反映に進めます。

上流の新しい版は、`upstream` に上流の git リポジトリを書くと、収集のときにタグから調べます（検査の `upstream_outdated`）。

```toml
upstream = [{ name = "zabbix", path = "sources/zabbix-{version}", source = "https://github.com/zabbix/zabbix.git" }]
# source_tag = "v{version}"（タグの形。既定は "{version}"）、track = "7.0.*"（追う範囲。既定は今の版の先頭 2 つ）
```

### MCP サーバ

```json
{
  "mcpServers": {
    "deploy-manager": {
      "command": "C:/path/to/dm-mcp.exe",
      "args": ["--workspace", "C:/path/to/workspace.toml"]
    }
  }
}
```

AI に公開するのは、読み取りの操作、手元の状態だけを変える操作（`scan_run`、`repo_sync`、`change_propose` など）と、本番以外への反映（`publish_run`）です。
承認、本番への反映、シークレットの値の取得は行えません。

### 依存の更新と反映（P1a）

管理リポジトリは git リポジトリにしてください（ChangeRequest・承認・台帳をコミットで記録します）。
`workspace.toml` に dependency-auto-update-tool の jar（`[tools.dependency-auto-update-tool]`）と JDK の場所（`[jdk]`）を、
`system.toml` の `[source.update]` にビルドに使う JDK のメジャー版を指定します（[examples/workspace.toml](examples/workspace.toml)）。

```powershell
dm -p billing scan run --system web-api
dm -p billing change propose --system web-api                  # 更新して mvn verify。ChangeRequest を作る
dm -p billing change validate --system web-api --change CR-…   # 再スキャンして解消・残存・新規を記録
dm -p billing publish run --system web-api --change CR-… --env dev
dm -p billing change approve --system web-api --change CR-…    # 人のみ。署名付きコミットで承認を記録
dm -p billing publish run --system web-api --change CR-… --env prod --dry-run
dm -p billing change verify --system web-api --change CR-…
dm -p billing ledger verify
```

承認は、提案者以外の人が、git の SSH / GPG 署名付きコミットで行います（`git config gpg.format ssh`、`user.signingkey`）。
環境を使わないシステムは、承認した提案を `change merge`（画面では変更の詳細の「取り込み」）で系列のブランチへ fast-forward で push して完了します（`--dry_run=true` で確かめるだけ）。
リリースは `release create --system <s> --line <l> --version <版>` で系列のブランチにリリースのタグ（`release_tag` の形）を打って push し、CI が成果物を作り終えたら `release verify` で Maven の版とイメージのタグが出たかを確かめます（画面では系列の詳細の「リリースのタグを打つ」と「リリースの記録」）。タグを打つのは人だけです。
1 人で保守するプロジェクトでは、`project.toml` の `self_approval = true`（画面では構成のプロジェクトの設定「提案者自身の承認を認める」）で提案者自身も承認でき、その承認は「提案者自身の承認」として記録に残ります。
署名の検証には管理リポジトリ直下の `allowed_signers`（`git` の形式。プリンシパルは承認者の `user.email`）を使います。
CLI の操作主体の ID は `DM_ACTOR_ID`（省略時はログオン名）で、`roles.toml` の `user:<ID>` と照合します。

### GUI

Node.js（画面のビルドだけに使います）と、Windows では WebView2（Windows 11 は標準）が必要です。

```powershell
cd apps/dm-gui/ui
npm ci
npm run build
cd ..
cargo build --release
./target/release/dm-gui --workspace C:/path/to/workspace.toml
```

画面は「設定」（構成）、「観測」（状態・検査・変化）、「更新」（スキャン・Finding・変更・環境差分）、「その他」（git と監査・認証）に分かれています。

- 構成: プロジェクトの管理の枠組み（システムごとのソース管理・デプロイ管理、系列・成果物、環境、接続、ロール）と、設定の進み具合・誤りを示します。起動時に開きます（CLI は `dm project structure`）。プロジェクトの表示名・説明の変更と、システムの追加・編集・削除もここで行います
- 状態: システム × 系列ごとに、指摘、HEAD、最新のリリースと未リリースのコミット、CI、PR、成果物を一覧します。行を選ぶと系列の詳細（HEAD とミラーとの差・リリース・成果物の動くタグと版のタグ・PR・指摘・前回からの変化）を開きます。「収集」で `inventory collect` を実行します（システムで絞るとそのシステムだけ）
- 検査: 指摘を深刻度で絞り込み、リリース・コミットと成果物の紐づけを示します
- 変化: 保存したスナップショットを 2 つ選んで、その間の変化を並べます
- 系列の詳細からは、その系列の更新の提案（「更新を提案」）と、PR の取り込み（PR のタブの「取り込む」）ができます。系列の ChangeRequest は「変更」のタブに出ます

画面からの操作は CLI・MCP と同じ操作定義を通り、監査ログに `gui` として残ります。操作主体の ID は CLI と同じ（`DM_ACTOR_ID` またはログオン名）です。
本番への反映は、確認のため環境 ID の入力が必要です。

サイドバーの「表示の設定」で、テーマ（OS の設定に従う・ライト・ダーク・高コントラスト）、言語（日本語・English）、文字の大きさ、時刻の表示のタイムゾーンを変えられます。設定はこの端末に保存し、管理リポジトリには書きません。言語は画面の文だけでなく、ツールが返す文（エラー・検査の結果・操作の説明・コミットのメッセージ）にも使います。
CLI と MCP サーバの言語は環境変数 `DM_LANG`（`ja` / `en`。既定は日本語）で決めます。
画面の訳の漏れは `npm run i18n:check`（`apps/dm-gui/ui`）で確かめられます。

画面の開発では `apps/dm-gui/ui/.env.local` に `DM_WORKSPACE=<workspace.toml>` を書いて `npm run dev` を実行すると、ブラウザ（http://localhost:5173）で実際のワークスペースを使って確かめられます（`dm` を子プロセスで呼ぶ開発用のブリッジ。`cargo build -p dm-cli` が必要）。

### 認証と PR（P1b）

forge の `auth.method` が `entra` / `sigv4` / `token` / `pat` のとき、push などの git の操作に `dm` を資格情報ヘルパーとして渡します（ユーザーの git 設定は変えません）。
`git-credential`（既定）と `ssh` はユーザーの git の設定に従います。

```powershell
dm -p myproj auth status
dm -p myproj auth login --cloud <cloud-id>                 # 人のみ。デバイスコードをブラウザで入力する
dm -p myproj change review --system web-api --change CR-…    # 提案のブランチを push してレビュー用 PR を作る
```

- `envs/<env>.toml` の `approval_sources = ["forge-pr"]` で、レビュー用 PR の承認（作成者・提案者を除き、提案のコミットに対するもの）を承認数に数えます。既定は `["signed-commit"]`（署名付き承認）です。
- `deploy/<env>.toml` の `[git] mode = "pull-request"` は、`dm/<CR>/<env>` ブランチを push して `branch` への PR を作ります。マージはホスティング側で行い、`change verify` でマージを確認します。
- `system.toml` の `[[source]]` のリモートや、`deploy/<env>.toml` の `[git]` に `url` を書くと、forge から組み立てる URL の代わりに使います。forge の `api_url` で API の場所を変えられます（GitHub Enterprise など）。
- CI では、AWS は `AWS_ROLE_ARN` + `AWS_WEB_IDENTITY_TOKEN_FILE`、Azure は `AZURE_CLIENT_ID` + `AZURE_TENANT_ID` + `AZURE_FEDERATED_TOKEN_FILE` を使います。
- Entra ID のリフレッシュトークンは OS のキーストア（Windows の資格情報マネージャー、Linux の Secret Service。`secret-tool` が必要）に保存します。使えないときと macOS では `state/credentials/` のファイルです。`clouds/<id>.toml` の `credential_store = "file"` でファイルにできます（[ADR-0010](docs/adr/0010-os-keystore.md)）。
- 環境ブランチ・ミラーへの反映は fast-forward のときだけ行います。反映先が先に進んでいるときは、反映の可否に理由が表示されます（force push はしません）。

### コンテナイメージ（P3）

`system.toml` に `[[image]]` を書くと、`change validate` で提案の作業コピーからイメージをビルドし（podman / docker）、trivy でスキャンして digest を記録します。
`deploy/<env>.toml` の `[image]` で、その digest をレジストリへ送り、環境のタグを付けます。次の環境では同じ digest にタグを付けるだけで、作り直しません（[ADR-0011](docs/adr/0011-container-images.md)）。

```toml
# registries/ecr-tokyo.toml
url = "https://123456789012.dkr.ecr.ap-northeast-1.amazonaws.com"
auth = { method = "ecr", cloud = "aws-main", role = "deploy-publisher" }   # acr / token / none

# systems/web-api/system.toml
[[image]]
id = "api"
source = "api"                  # ビルドするソース管理のリポジトリ
registry = "ecr-tokyo"
repository = "billing/web-api"
fail_on = "critical"            # 修正版のある脆弱性がこれ以上なら検証を失敗にする（none で無効）

# systems/web-api/deploy/stage.toml
[image]
image = "api"
tags = ["{env}", "{env}-{commit}"]
```

- podman / docker と trivy は PATH から探します（workspace.toml の `[tools.podman]` / `[tools.trivy]` でも指定できます）。
- `[git]` と `[image]` は併用でき、イメージを先に反映します。
- GHCR など: `auth = { method = "token", env = "GHCR_TOKEN", user = "<ユーザー名>" }`。トークンサービスが別ホストのレジストリ（Docker Hub など）は `token_hosts` で許可します。

## 開発

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all
# GUI（別の workspace）
cd apps/dm-gui; cargo test; cargo clippy --all-targets
# 実際の podman / docker と trivy でのビルド・スキャン（手元のみ）
cargo test -p dm-ops -- --ignored real_image_build
```

依存の検査（ルートと GUI の `cargo audit` / `cargo deny`、画面の `npm audit`）は次のスクリプトでまとめて実行します。`cargo install --locked cargo-audit cargo-deny` が必要です。

```powershell
bash scripts/check-deps.sh
```

GitHub Actions の CI（[.github/workflows/ci.yml](.github/workflows/ci.yml)）は、master への push・PR・毎週月曜に、次を実行します。

- ルートの workspace: 書式、clippy（警告をエラーに）、テスト（Linux と Windows）
- GUI: 訳の確認、画面のビルド、clippy（Linux）
- 依存の検査（`scripts/check-deps.sh`）。毎週の実行で、依存を変えていなくても新しく出た勧告に気づけます

依存クレートを追加するときは、理由を docs に残してください（[ADR-0001](docs/adr/0001-implementation-language.md)、[ADR-0002](docs/adr/0002-external-tools-as-subprocess.md)）。
