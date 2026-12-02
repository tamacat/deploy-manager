# ADR-0005: git ホスティングを capability 付きのアダプタで汎用化する

- 状態: 提案
- 日付: 2026-12-03

## 背景

利用する git ホスティングは 1 つではない。

- GitHub、GitLab、Azure DevOps (Azure Repos)、AWS CodeCommit、Bitbucket、社内の汎用 git サーバ
- CI 用と CD 用でホスティングが分かれる（例: 開発は Azure Repos + Azure Pipelines、CD は CodeCommit + CodePipeline）
- プロジェクトごと、App ごとに使うホスティングが違う

PR・承認・ブランチ保護・CI 状態の API はホスティングごとに違い、汎用 git には無い。

## 決定（案）

- **git の操作（clone / fetch / push）は全ホスティング共通で system の git CLI を使う**。ホスティングの差は「認証」と「API で得る付加機能」に閉じ込める。
- 認証は `dm` 自身を git の資格情報ヘルパーとして実行時に指定し（`-c credential.helper=…`）、プロジェクトと Forge 接続から短期の資格情報を発行する（Entra ID トークン、CodeCommit の SigV4、GitHub App トークン等）。ユーザーのグローバル git 設定は変更しない。
- 付加機能はアダプタが capability（`pull_request`、`approval_read`、`branch_protection_read`、`ci_status_read`、`commit_signature`）を宣言する。ツールは capability を見て使い分け、無い場合はツール独自の仕組み（承認記録など）で代替する。
- リポジトリは複数のリモートを持てる。役割（`source` / `deploy`）で、提案先と反映（push）先を区別する。
- 実装順は generic → Azure DevOps → CodeCommit → GitHub → GitLab / Bitbucket（暫定）。

## 結果

- ホスティングを追加しても、コアの手順（Playbook、ゲート、台帳）は変わらない。
- ホスティングごとの提供状況や API の変化はアダプタ内で吸収する。
- PR 承認を正とせず「根拠」として取り込むため、複数ホスティングにまたがる変更も 1 本の台帳で追える。
