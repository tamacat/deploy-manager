# examples

deploy-manager の動作確認用のサンプルです。2 つのプロジェクト（`billing`・`portal`）を登録したワークスペースです。

```
examples/
  workspace.toml          ワークスペース（相対パスはこのディレクトリから解決）
  projects/billing/       管理リポジトリの例（Azure DevOps で開発、CodeCommit へ反映）
  projects/portal/        管理リポジトリの例（GitHub）
  sources/                App のソースの代わり（local_repos で作業コピーとして指定）
  state/                  実行すると作られる（clone、スキャン結果、監査ログ）。git では管理しない
```

`sources/` の依存は、スキャンの動作を確かめるため、**既知の脆弱性がある古い版を意図的に指定しています**。実際のアプリでは使わないでください。

## 使い方

```powershell
$env:DM_WORKSPACE = "examples/workspace.toml"
cargo run -p dm-cli -- project list
cargo run -p dm-cli -- -p billing project validate
cargo run -p dm-cli -- -p billing diff env --app web-api --from stage --to prod
cargo run -p dm-cli -- -p billing scan run          # software-update-checker-cli が必要
cargo run -p dm-cli -- -p billing finding list
```

`scan run` には software-update-checker-cli が必要です。PATH に置くか、`workspace.toml` の `[tools.software-update-checker-cli]` で場所を指定してください。
