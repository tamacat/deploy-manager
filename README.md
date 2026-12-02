# deploy-manager

AIエージェントと人間が協力して、アプリの更新作業とセキュリティ脆弱性への対応を行うためのツールです。
人やAIのスキルに依存せず、同じ手順・同じ品質で作業できるようにすることを目指しています。

- 設計: [docs/design.md](docs/design.md)
- 判断の記録: [docs/adr/](docs/adr/)

現在は **P1a** の段階です。できることは次のとおりです。

- プロジェクト → アプリ / システム → 環境 の階層で、複数のプロジェクトを管理する（1 プロジェクト = 1 管理リポジトリ）
- 依存の脆弱性・EOL・更新候補を [software-update-checker-cli](https://github.com/tamacat/dependency-auto-update-tool/tree/main/software-update-checker) でスキャンし、優先度順に一覧する
- 環境ごとの設定（base + overlay）の差分を、環境依存とシークレットを除いて比較する
- git ホスティング（GitHub / GitLab / Azure DevOps / CodeCommit / Bitbucket / 汎用 git）のリモートを扱う（P0 は git の操作のみ）
- 同じ操作を CLI（`dm`）と MCP サーバ（`dm-mcp`）から使う。すべての操作を監査ログに残す
- Maven の依存更新を提案・検証し（[dependency-auto-update-tool](https://github.com/tamacat/dependency-auto-update-tool)）、人の署名付き承認を経て、環境ごとの反映先リポジトリへ push する。経緯は管理リポジトリの台帳・SBOM・VEX に残す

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

AI に公開するのは、読み取りの操作、手元の状態だけを変える操作（`scan_run`、`repo_sync`、`change_propose` など）と、本番以外への反映（`publish_run`）です。
承認、本番への反映、シークレットの値の取得は行えません。

### 依存の更新と反映（P1a）

管理リポジトリは git リポジトリにしてください（ChangeRequest・承認・台帳をコミットで記録します）。
`workspace.toml` に dependency-auto-update-tool の jar（`[tools.dependency-auto-update-tool]`）と JDK の場所（`[jdk]`）を、
`app.toml` の `[repo.update]` にビルドに使う JDK のメジャー版を指定します（[examples/workspace.toml](examples/workspace.toml)）。

```powershell
dm -p billing scan run --app web-api
dm -p billing change propose --app web-api                  # 更新して mvn verify。ChangeRequest を作る
dm -p billing change validate --app web-api --change CR-…   # 再スキャンして解消・残存・新規を記録
dm -p billing publish run --app web-api --change CR-… --env dev
dm -p billing change approve --app web-api --change CR-…    # 人のみ。署名付きコミットで承認を記録
dm -p billing publish run --app web-api --change CR-… --env prod --dry-run
dm -p billing change verify --app web-api --change CR-…
dm -p billing ledger verify
```

承認は、提案者以外の人が、git の SSH / GPG 署名付きコミットで行います（`git config gpg.format ssh`、`user.signingkey`）。
署名の検証には管理リポジトリ直下の `allowed_signers`（`git` の形式。プリンシパルは承認者の `user.email`）を使います。
CLI の操作主体の ID は `DM_ACTOR_ID`（省略時はログオン名）で、`roles.toml` の `user:<ID>` と照合します。

## 開発

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all
```

依存クレートを追加するときは、理由を docs に残してください（[ADR-0001](docs/adr/0001-implementation-language.md)、[ADR-0002](docs/adr/0002-external-tools-as-subprocess.md)）。
