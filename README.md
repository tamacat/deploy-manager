# deploy-manager

AIエージェントと人間が協力して、アプリの更新作業とセキュリティ脆弱性への対応を行うためのツールです。
人やAIのスキルに依存せず、同じ手順・同じ品質で作業できるようにすることを目指しています。

- 設計: [docs/design.md](docs/design.md)
- 判断の記録: [docs/adr/](docs/adr/)

現在は **P0**（読み取りが中心）の段階です。できることは次のとおりです。

- プロジェクト → アプリ / システム → 環境 の階層で、複数のプロジェクトを管理する（1 プロジェクト = 1 管理リポジトリ）
- 依存の脆弱性・EOL・更新候補を [software-update-checker-cli](https://github.com/tamacat/dependency-auto-update-tool/tree/main/software-update-checker) でスキャンし、優先度順に一覧する
- 環境ごとの設定（base + overlay）の差分を、環境依存とシークレットを除いて比較する
- git ホスティング（GitHub / GitLab / Azure DevOps / CodeCommit / Bitbucket / 汎用 git）のリモートを扱う（P0 は git の操作のみ）
- 同じ操作を CLI（`dm`）と MCP サーバ（`dm-mcp`）から使う。すべての操作を監査ログに残す

## ビルド

Rust 1.85 以降が必要です。

```powershell
cargo build --release
```

`target/release/` に `dm`（CLI）と `dm-mcp`（MCP サーバ）ができます。
スキャンには software-update-checker-cli が必要です。PATH に置くか、`workspace.toml` の `[tools.software-update-checker-cli]` で場所を指定してください。

## 使い方

サンプルのワークスペース（2 プロジェクト）で試せます。詳しくは [examples/README.md](examples/README.md) を見てください。

```powershell
$env:DM_WORKSPACE = "examples/workspace.toml"
dm project list
dm -p billing diff env --app web-api --from stage --to prod
dm -p billing scan run
dm -p billing finding list --min-severity high
dm finding summary
dm --help
```

`--json` を付けると、結果を JSON で出力します。

### 新しいプロジェクト

```powershell
dm project init --id myproj --path C:/work/dm/myproj-mgmt --name "マイプロジェクト"
```

管理リポジトリの雛形を作り、ワークスペースに登録します。できたディレクトリを git で管理してください。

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

AI に公開するのは、読み取りの操作と手元の状態だけを変える操作（`scan_run`、`repo_sync`）だけです。
承認、本番への反映、シークレットの値の取得は公開しません。

## 開発

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all
```

依存クレートを追加するときは、理由を docs に残してください（[ADR-0001](docs/adr/0001-implementation-language.md)、[ADR-0002](docs/adr/0002-external-tools-as-subprocess.md)）。
