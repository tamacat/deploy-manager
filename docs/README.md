# deploy-manager ドキュメント

| 文書 | 内容 |
|---|---|
| [design.md](design.md) | 設計書（目的、ドメインモデル、アーキテクチャ、構成管理、認証、セキュリティ、ロードマップ、未決事項） |
| [adr/0001-implementation-language.md](adr/0001-implementation-language.md) | 実装言語に Rust を使う |
| [adr/0002-external-tools-as-subprocess.md](adr/0002-external-tools-as-subprocess.md) | 専門ツールは子プロセスで呼び、構造化データで受け取る |
| [adr/0003-git-as-shared-state.md](adr/0003-git-as-shared-state.md) | 共有状態と承認の記録を git リポジトリと PR に置く |
| [adr/0004-minimal-cloud-clients.md](adr/0004-minimal-cloud-clients.md) | クラウド API は必要な分だけ自前で実装する |

ADR の状態は「提案 → 承認 → 廃止 / 置き換え」で管理する。
