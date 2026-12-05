# examples

deploy-manager の動作確認用のサンプルです。3 つのプロジェクト（`billing`・`portal`・`tamacat`）を登録したワークスペースです。

```
examples/
  workspace.toml          ワークスペース（相対パスはこのディレクトリから解決）
  projects/billing/       管理リポジトリの例（Azure DevOps で開発、CodeCommit へ反映）
  projects/portal/        管理リポジトリの例（GitHub）
  projects/tamacat/       管理リポジトリの例（GitHub の tamacat の OSS。環境なし、系列と成果物）
  sources/                システムのソースの代わり（local_repos で作業コピーとして指定）
  state/                  実行すると作られる（clone、スキャン結果、監査ログ）。git では管理しない
```

`sources/` の依存は、スキャンの動作を確かめるため、**既知の脆弱性がある古い版を意図的に指定しています**。実際のアプリでは使わないでください。

## 使い方

```powershell
$env:DM_WORKSPACE = "examples/workspace.toml"
cargo run -p dm-cli -- project list
cargo run -p dm-cli -- -p billing project validate
cargo run -p dm-cli -- -p billing diff env --system web-api --from stage --to prod
cargo run -p dm-cli -- -p billing scan run          # software-update-checker-cli が必要
cargo run -p dm-cli -- -p billing finding list
```

`scan run` には software-update-checker-cli が必要です。PATH に置くか、`workspace.toml` の `[tools.software-update-checker-cli]` で場所を指定してください。

## 依存の更新と反映（P1a）

`examples/projects/` は git リポジトリではないため、`change.*` / `publish.run` はそのままでは使えません（ChangeRequest・承認・台帳をコミットで記録するため）。
試すときは `projects/billing` を別の場所にコピーして `git init` し、`systems/web-api/deploy/*.toml` の `[git]`（反映先の CodeCommit のリポジトリ）を、
手元の bare リポジトリを指す `generic` の forge（例: `forges/local.toml` に `kind = "generic"`、`base_url = "<bare リポジトリの親ディレクトリ>"`）に向けてください。
本番（`prod`）とステージング（`stage`）は承認が必要です。承認者の公開鍵を管理リポジトリ直下の `allowed_signers` に書きます。

## 認証（P1b）

`billing` は Azure DevOps（Entra ID）と CodeCommit（IAM Identity Center）の例です。`clouds/` の ID・URL はすべてダミーなので、実際に使うときは自分の組織の値に置き換えてください。

```powershell
cargo run -p dm-cli -- -p billing auth status
```

## 系列と成果物（tamacat）

`projects/tamacat` は、GitHub の tamacat の実際のリポジトリ（2026-12-03 時点）を書いた例です。環境は無く、版ごとのブランチ（httpd）や版ごとのリポジトリ（zabbix）を系列として書き、系列から出る成果物（Maven、Docker Hub のイメージ）を並べています（[ADR-0012](../docs/adr/0012-lines-and-observed-artifacts.md)）。

```powershell
$env:DM_WORKSPACE = "examples/workspace.toml"
cargo run -p dm-cli -- -p tamacat project validate
cargo run -p dm-cli -- -p tamacat line list
cargo run -p dm-cli -- -p tamacat system show --system zabbix
```

実際の状態を集めるには `inventory collect` を使います（GitHub・Docker Hub・Maven の置き場を読み取るだけで、書き込みはしません）。全リポジトリを clone するため、初回は数分かかり、数百 MB のディスクを使います。clone と結果は `examples/state/` に置かれます。

```powershell
cargo run -p dm-cli -- -p tamacat inventory collect --system httpd
cargo run -p dm-cli -- -p tamacat inventory show
```
