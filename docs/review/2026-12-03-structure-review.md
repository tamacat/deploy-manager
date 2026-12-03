# 構成管理の構造の見直し（2026-12-03）

GitHub の tamacat の実際のリポジトリに当てはめて、現在の設計（design.md v0.7）が実用になるかを確かめた。結論と、見直した設計・実装計画をまとめる。

> この見直しで進めることにした。モデルは [ADR-0012](../adr/0012-lines-and-observed-artifacts.md)、計画と進み具合は設計書 12.7 にある。M0 で `upstream` に `path` の形を加えた（zabbix の版がディレクトリ名にあるため）。

## 1. 結論

- **現在のモデルは「環境（dev → prod）へ昇格する業務アプリ」だけを前提にしていて、tamacat の実態に合わない。**
  - tamacat で軸になっているのは環境ではなく**系列（バージョンの系統）**。httpd は版ごとのブランチ、zabbix は版ごとのリポジトリになっている。
  - 成果物（Maven・Docker Hub）は**各リポジトリの CI がタグの push や main への push を受けて作っている**。ツールがビルドして送る P3 の方式（ADR-0011）は、この運用では使い道がない。
- **第一段階の目的は「状態の把握」と「更新の自動化」。このうち把握の部分がほとんど無い。**
  - いまあるのは、自分で作った変更要求（CR）の追跡と、設定の差分くらい。
  - リポジトリのブランチやタグ、開いている PR（dependabot・snyk・自動更新）、CI の結果、レジストリのタグや digest は、どれも見えない。
- 見直しの方針:
  - App と環境の間に**系列（Line）**を入れる。
  - **観測（inventory）**を第一段階の中心にする。
  - 成果物は「作る」のではなく「観測して git のコミットやタグに紐づける」。
  - 変更要求・承認・台帳・認証など、作ったものの多くはそのまま使える。

## 2. ご指摘について

「言われた機能や要件に当てはまりそうなものを表示する画面を作っていないか」というご指摘は、そのとおりだった。

- GUI の概要・Finding・環境差分・履歴の各画面は、設計書の言葉（環境・overlay・Finding）から作ったもの。「誰が何を判断するために見るか」という具体的な場面から作ったものではない。
- 動作確認も、作り物のワークスペース（billing/web-api、dev→prod）でしか行っていない。実際のリポジトリには一度も当てていない。
- P3 のイメージのビルドは、ロードマップに「コンテナ」とあったので作った。tamacat が実際にイメージをどう出しているか（CI で作ってタグを付けている）は確かめていなかった。

今後は、機能ごとに「tamacat の実データで、何が見えて何が判断できるようになるか」を完了の条件にする（7 章）。

## 3. 実例の調査結果（GitHub API・Docker Hub、2026-12-03 時点）

### 3.1 tamacat-httpd（1 リポジトリ・版ごとのブランチ）

| 系列 | ブランチ | JDK | リリースの方法 | 成果物 |
|---|---|---|---|---|
| 1.5 | `master`（`v1.5.2-develop` をマージ） | 8 | `v*` タグの push → `release.yml` | Maven のみ |
| 1.6 | `v1.6` | 8 | 同上 | Maven、Docker Hub `tamacat-httpd:1.6.x-tc9.0.x`、`1.6` |
| 1.7 | `v1.7` | 25 | 同上 | Maven、Docker Hub `1.7.0-b<日付>`、`1.7`、`latest` |
| 2.0 | `v2.0`（開発中） | 25 | まだ無い（`release.yml` なし） | — |

- Maven の置き場は、別リポジトリ `tamacat.github.io` の `mvn-repo` ブランチ。つまり**成果物の置き場も git**になっている。
- 依存の更新は `dependency-auto-update.yml` が毎日動き、`tool.properties` に書いたブランチごと（v1.6=JDK8、v1.7・v2.0=JDK25）に `dependency-auto-update/<branch>` ブランチから PR を作る。このツールの更新アダプタと同じものが、すでに CI で動いている。
- git のタグ `v1.7.0-b20261121` と、Docker のタグ `1.7.0-b20261121` が対応している。`1.7` と `latest` は動くタグ。
- イメージには OCI のラベル（source・revision）が付いていない。

### 3.2 zabbix-{5.0,6.0,7.0,8.0}-custom（版ごとに別リポジトリ・1 リポジトリから複数イメージ）

- 各リポジトリの `main` への push で `ci-release.yml` が動き、4 つのイメージを Docker Hub に送る（`zabbix-server-mysql`・`zabbix-web-nginx-mysql`・`zabbix-agent2`・`zabbix-proxy-sqlite3`）。
- **Docker Hub の 1 つのリポジトリを、4 つの git リポジトリが共有している**。タグの頭で区別する（`7.0.32-alpine-b20261202`、`7.0-latest`）。
- **git のタグは無い**。イメージのラベルには `org.opencontainers.image.source`（リポジトリ）はあるが、`revision`（コミット）は無い。このため、**イメージからどのコミットで作ったかをたどれない**。
- 更新の対象は Maven の依存ではなく、上流の版（`ZABBIX_VERSION=7.0.32`、PHP、Alpine）。新しい版の検出は、CI の定期実行（`check-zabbix-version.sh` など）が失敗することで知らせている。

### 3.3 ライブラリ（tamacat-core・dao・logging・tomcat-custom など）

- Maven の置き場（`mvn-repo` ブランチ）へ出し、httpd などが使う。**リポジトリをまたいだ依存**がある（core を出したら、使う側の更新が要る）。
- tamacat-core には snyk・dependabot が作ったブランチが約 35 本残っている。放置されたブランチや PR が見えることにも価値がある。

### 3.4 AWS の場合（業務での想定）

- CodeCommit へ push し、PR のマージでパイプライン（Blue/Green など）が動く。
- これは現在の設計の「deploy リポジトリ＋PR 経由の反映」にそのまま当てはまる。環境（stage・prod）の軸もここで要る。

## 4. 現在のモデルとのずれ

| # | 実態 | 現在のモデル | 影響 |
|---|---|---|---|
| 1 | 系列（版）が軸。ブランチごと（httpd）またはリポジトリごと（zabbix） | Deployment = App × 環境 だけ。リポジトリのブランチは 1 つ（`branch`） | 系列を表せない。v1.6 と v1.7 を別々に把握・更新できない |
| 2 | 系列ごとにツールチェーンが違う（JDK 8 / 25） | `[repo.update] jdk` はリポジトリに 1 つ | 系列ごとの更新ができない |
| 3 | 成果物は CI が作る。ツールはタグを push するだけでよい | ツールが検証でビルドし、自分で送る（ADR-0011） | 作った P3 の大半が使われない。CI の結果と二重になる |
| 4 | 成果物の置き場が複数（Maven = git ブランチ、Docker Hub） | git の反映先と、自分で送るイメージだけ | 出ている版を把握できない |
| 5 | 1 リポジトリ → 複数イメージ。1 イメージのリポジトリ ← 複数の git リポジトリ（タグの頭で区別） | `[[image]]` は App に属し、リポジトリ 1 つから 1 つ | zabbix を表せない |
| 6 | リリースは「git のタグ ↔ Maven の版 ↔ イメージのタグ・digest」の組。git のタグが無いもの（zabbix）もある | Release は設計書にあるだけで未実装 | 更新履歴を版でたどれない |
| 7 | PR は dependabot・snyk・自動更新の CI がすでに作っている | ツールが作った CR だけを扱う | 実際にある PR が見えない |
| 8 | 更新の対象が Maven 以外（上流の版の固定値） | 更新アダプタは maven だけ | zabbix の更新を扱えない（まず検出から） |
| 9 | 環境が無いプロジェクト（OSS）がある | `environments` は必須で、`project.init` は dev〜prod を作る | OSS では環境が形だけになる |

## 5. 見直したモデル

```
Project（管理リポジトリ 1 つ。権限の境界）           例: tamacat-oss / billing
├── Forge・Cloud・Registry・Channel（接続と、成果物の置き場）
├── Environment（任意。無くてもよい）
└── App（束ねる単位: システム / プロダクト）          例: httpd、zabbix、libs
    ├── Repo（git リポジトリ。複数のリモート）
    └── Line（系列。= Repo × ブランチ）              例: httpd 1.7 = httpd@v1.7、zabbix 7.0 = zabbix-7.0-custom@main
        ├── 状態: active / maintained / eol / dev
        ├── 更新の設定（updater、JDK、上流の版の固定値）
        ├── Artifact（出す成果物と、版・タグの形）   例: Maven の座標、イメージ（リポジトリ + タグの形）×N
        ├── Release（観測して作る。git タグ・コミット ↔ 成果物の版・digest）
        └── Deployment（任意。Line × 環境。反映先 = deploy リポジトリ・ブランチ・PR）
```

- 系列が 1 つしかない App は、暗黙の `main` 系列だけを持つ。業務アプリはこれまでどおりの書き方で済む。
- **Release は観測から作る**。CI が作った成果物を、決まりに従って git に紐づける。
  - タグの形で紐づける: git のタグ `v{version}` ↔ イメージのタグ `{version}`（httpd）
  - ラベルで紐づける: `org.opencontainers.image.revision`（zabbix は CI でラベルを追加すると紐づく）
  - どちらでも紐づかないもの（現状の zabbix）は、「コミット不明」として表示する。
- 書き方の例（案）:

```toml
# apps/httpd/app.toml
name = "tamacat-httpd"

[[repo]]
id = "httpd"
remotes = [{ name = "origin", forge = "github", path = "tamacat/tamacat-httpd", primary = true }]

[[line]]
id = "1.7"
repo = "httpd"
branch = "v1.7"
status = "maintained"
release_tag = "v{version}"                  # git のタグの形（{version} を取り出す）
update = { updater = "maven", jdk = 25 }

[[line.artifact]]
kind = "maven"
channel = "tamacat-mvn"                      # channels/tamacat-mvn.toml（mvn-repo ブランチ / URL）
coordinates = "org.tamacat:tamacat-httpd"

[[line.artifact]]
kind = "image"
registry = "dockerhub"
repository = "tamacat/tamacat-httpd"
tags = ["{version}", "1.7", "latest"]        # 版のタグと、動くタグ

# apps/zabbix/app.toml（系列ごとに別リポジトリ、1 系列から 4 イメージ）
[[line]]
id = "7.0"
repo = "zabbix-7.0"
branch = "main"
upstream = [{ name = "zabbix", file = ".env.example", key = "ZABBIX_VERSION" }]   # まずは検出だけ

[[line.artifact]]
kind = "image"
registry = "dockerhub"
repository = "tamacat/zabbix-server-mysql"
tags = ["{upstream.zabbix}-alpine-b{date}", "7.0-latest"]
# … web-nginx-mysql・agent2・proxy-sqlite3 も同じ形で書く
```

## 6. 第一段階の範囲

**目的: あちこちの git リポジトリの状態を把握・可視化し、更新を AI やツールで自動化する。**

| 区分 | 含むもの |
|---|---|
| 把握（観測） | 系列ごとの HEAD（コミット・日時）、リモート間の差（GitHub ↔ CodeCommit のミラーなど）、ブランチの分類（系列 / ボット / 放置）、最新のリリースタグと、それ以降のリリースしていないコミット、開いている PR（作成者がボットか人か、CI の結果）、成果物（Maven の版、イメージのタグ → digest・ラベル）、それらの紐づけ |
| 検査 | タグはあるのに成果物が無い、成果物があるのにタグが無い、動くタグ（`1.7`・`latest`）が最新のリリースを指していない、EOL の系列に更新が来ている、放置されたボットのブランチ・PR、リモート間のずれ |
| 履歴 | 観測結果を時系列で残し、前回からの変化（新しいリリース・PR・タグの移動）を出す |
| 更新 | 系列ごとの依存更新の提案（既存の dependency-auto-update-tool を系列のブランチと JDK で実行）。ボットや CI が作った PR を CR として取り込み、検証・承認する。上流の版（Zabbix・PHP）は検出して Finding にする |
| 反映 | 「リリースのタグを push する」と「PR をマージする」まで。成果物は CI が作り、ツールは観測で確認する（`verified`） |

第一段階に**含めないもの**:
- ツール自身によるイメージのビルドと送信（ADR-0011）
- 設定値の CRUD・overlay（業務の環境の場面で必要になってから）
- S3、シークレット検査、複数プラットフォーム

## 7. 実装計画

各段階の完了条件は、**tamacat の実リポジトリを読み取って確かめられること**とする。GitHub・Docker Hub への書き込み（PR・タグ）は M5 まで行わない。M5 で書き込むときも、事前に確認をとる。

| 段階 | 内容 | 完了の条件（tamacat の実データで） |
|---|---|---|
| M0 | このモデルを ADR と設計書に反映する。`[[line]]`・`[[line.artifact]]`・`channels/` の形式と検証。環境を任意にする。tamacat の管理リポジトリ（例）を作る | httpd・zabbix・libs・monitor を書いた管理リポジトリが `project.validate` を通る |
| M1 | 観測の収集（`inventory.collect` / `inventory.show`）。git: ブランチ・タグ・リモート間の差。GitHub API: PR の一覧・コミットの CI の状態。レジストリ: タグの一覧・digest・ラベル。Maven: `maven-metadata.xml`。結果は状態ディレクトリにスナップショットとして保存する | CLI / MCP で「httpd 1.7 の最新リリース、それ以降の未リリースのコミット、開いている PR、Docker Hub の `1.7` が指す digest」が出る |
| M2 | リリースの紐づけ（タグの形・ラベル）と、検査（6 章）。スナップショット間の差 | httpd の各リリースで git のタグ・Maven・イメージがそろう。zabbix は「コミット不明」と出る。tamacat-core の放置ブランチが検査に出る |
| M3 | GUI を観測中心に作り直す。一覧（行 = App / 系列、列 = HEAD・最新リリース・未リリース・PR・成果物・検査）と、系列の詳細（リリースの年表、PR、成果物）。今の概要画面を置き換える | 一覧の画面だけで「どの系列にリリース待ちの変更や対応待ちの PR があるか」が分かる |
| M4 | 系列ごとの更新。CR に `line` を持たせる。既存の PR の取り込み。上流の版の検出（Finding） | v1.6（JDK 8）と v1.7（JDK 25）に別々の更新提案ができる。dependabot の PR が CR として見える |
| M5 | リリース操作。系列のブランチにリリースのタグを push し、CI が出した成果物を観測して `verified` にする。AWS の場合（CodeCommit・PR マージ）を実環境で確かめる | 手元のミラー、または確認をとったうえで実際のリポジトリで、タグの push → 成果物の観測 → `verified` まで通る |

### 既存の実装の扱い

| 対象 | 扱い |
|---|---|
| CR の状態遷移・承認（署名）・台帳・監査ログ・ゲート | そのまま使う（CR に系列を足す） |
| forge の PR API・資格情報・AWS / Entra 認証・キーストア | そのまま使う（PR の一覧と CI の状態を足す） |
| スキャン（software-update-checker）・Maven の更新アダプタ | そのまま使う（系列ごとに実行） |
| dm-oci（レジストリのクライアント） | 観測（タグ・digest・ラベルの取得）に使う。送る機能は残すが拡張しない |
| ADR-0011（検証でビルド・自分で送る） | 第一段階では止める。CI の無いリポジトリ向けの選択肢として残す |
| 設定の overlay・環境差分の画面 | 止める（業務の環境の場面で見直す） |
| GUI の概要・Finding・履歴 | M3 で作り直す（Finding は系列の詳細の一部にする） |

## 8. 決めてほしいこと

1. 系列（Line）を入れたこのモデルで進めてよいか。
2. tamacat の管理リポジトリの置き場所。M0〜M4 は手元だけでもよい。
3. CI 側で、イメージに `org.opencontainers.image.revision` と `version` のラベルを付けるか。zabbix と httpd の各リポジトリのワークフローの変更になる。付ければ、イメージとコミットを確実に紐づけられる。
