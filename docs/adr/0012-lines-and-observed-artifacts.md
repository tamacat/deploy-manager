# ADR-0012: App の下に系列（Line）を置き、成果物は CI が作ったものを観測して紐づける

- 状態: 採用
- 日付: 2026-12-03
- 関連: [ADR-0007](0007-project-hierarchy.md)（プロジェクト階層）、[ADR-0011](0011-container-images.md)（コンテナイメージ）、設計書 3.1・5.1・5.2・12、[構造の見直し](../review/2026-12-03-structure-review.md)

## 背景

これまでのモデルは、Deployment = App × 環境（dev → prod へ昇格する）だけを軸にしていた。GitHub の tamacat の実際のリポジトリに当てはめると、次の点が合わなかった（詳細は[構造の見直し](../review/2026-12-03-structure-review.md)）。

- 軸は環境ではなく**系列（バージョンの系統）**になっている。
  - tamacat-httpd は 1 つのリポジトリの版ごとのブランチ（`master`＝1.5、`v1.6`、`v1.7`、`v2.0`）。
  - zabbix カスタムビルドは版ごとの別リポジトリ（`zabbix-5.0-custom` … `8.0`）。
- 系列ごとにツールチェーンが違う（httpd 1.6 は JDK 8、1.7 は JDK 25）。
- 成果物（Maven、Docker Hub）は**各リポジトリの CI** が、タグの push や main への push を受けて作る。
  - 1 つのリポジトリから複数のイメージが出る（zabbix は 4 つ）。
  - 1 つのイメージのリポジトリを複数の git リポジトリが共有し、タグの頭で区別する。
- 環境へ反映しないプロジェクト（OSS の配布物）がある。

第一段階の目的は「あちこちの git リポジトリの状態の把握・可視化」と「更新の自動化」。そのためにはまず、系列と成果物を管理リポジトリに書けなければならない。

## 決定

- **App の下に系列（`[[line]]`）を置く。系列 = リポジトリ × ブランチ。**
  - `status`（`active` / `maintained` / `dev` / `eol`）と、`versions`（版の形。`1.7.*` など。成果物の版やタグを系列に振り分ける）を持つ。
  - `release_tag`（リリースの git タグの形。`v{version}`）も持つ。
  - 系列ごとに `updater` と `[update]`（JDK など）を書ける。書けばリポジトリの設定の代わりに使う。
  - 上流の版の固定値（`upstream`）を書ける。`file` + `key`（`KEY=VALUE` の行）か、`path`（`sources/zabbix-{version}` のようなパスの形）で読む。まずは新しい版の検出に使う。
    - M4 で、上流の git リポジトリ（`source`）、そのタグの形（`source_tag`）、追う版の範囲（`track`）を加えた。新しい版はタグから求める（`git ls-remote`）。
  - `[[line]]` を書かない App は、source リポジトリごとに 1 つの系列を持つとみなす（ID はリポジトリ ID）。これまでの管理リポジトリは書き換えずに読める。
  - 系列 ID は版の番号を使えるように `.` を許す（`1.7`）。リポジトリ ID は状態ディレクトリのパスにも使うので、これまでどおり `.` を許さない。
- **成果物（`[[line.artifact]]`）は「系列から出るもの」として書き、CI が作ったものを観測して git に紐づける。**
  - `kind = "maven"`: 置き場（`channels/<id>.toml`）と `groupId:artifactId`。
  - `kind = "image"`: レジストリ（`registries/<id>.toml`）、リポジトリ名、タグの形。
    - タグの形には `{version}` `{date}` `{upstream.<name>}` を使える。置き換えを含まないタグ（`1.7`、`latest`）は動くタグとして扱う。
  - レジストリのリポジトリを、App や系列をまたいで共有してよい（タグの形で区別する）。
- **成果物の置き場を `channels/<id>.toml` に書く。** いまは Maven リポジトリ（`kind = "maven"`、`url`）だけ。イメージはこれまでどおり `registries/` に書く。
- **環境は任意にする。** `project.toml` の `environments` は省略・空でよい。環境へ反映する場合は、Deployment（`deploy/<env>.toml`）に `line` を書いて、どの系列を出すかを選ぶ。系列が 1 つなら省略できる。
- **リリース（Release）は観測から作る。** 系列の git タグ・コミットと、成果物の版・digest を組にする。紐づけは次のどちらかで行う。
  - タグの形の対応（`v{version}` ↔ `{version}`）
  - イメージのラベル（`org.opencontainers.image.revision`）
  - 実装は M1・M2（観測の収集と紐づけ）で行う。

## 結果

- tamacat の管理リポジトリの例（`examples/projects/tamacat`）で、httpd（4 系列、Maven とイメージ）・zabbix（4 系列 × 4 イメージ）・ライブラリ・monitor・blackhole-smtpd を書ける。`project validate` を通る。
- ADR-0011（ツールが検証でビルドし、自分でレジストリへ送る）は、CI の無いリポジトリ向けの選択肢として残す。第一段階では拡張しない。
- App の `[[image]]` と Deployment の `[image]` は ADR-0011 の方式のためのもの。系列の `[[line.artifact]]`（観測する成果物）とは別物として扱う。
- 環境の無いプロジェクトでは、承認・反映（環境ごとのゲート）は使わない。反映が要る場面（リリースのタグの push）は M5 で系列単位に設計する。
- 未決:
  - 系列の更新（`change.propose` に系列を渡す）は M4 で扱う。
  - リポジトリをまたいだ依存（tamacat-core を出したら、使う側を更新する）は後で扱う。
