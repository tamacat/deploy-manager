# deploy-manager ドキュメント

| 文書 | 内容 |
|---|---|
| [design.md](design.md) | 設計書（目的、プロジェクト階層、ドメインモデル、アーキテクチャ、構成管理、git ホスティングの汎用化、認証・承認、セキュリティ、ロードマップ、未決事項） |
| [adr/0001-implementation-language.md](adr/0001-implementation-language.md) | 実装言語に Rust を使う |
| [adr/0002-external-tools-as-subprocess.md](adr/0002-external-tools-as-subprocess.md) | 専門ツールは子プロセスで呼び、構造化データで受け取る |
| [adr/0003-git-as-shared-state.md](adr/0003-git-as-shared-state.md) | 共有状態と承認の記録をプロジェクトごとの管理リポジトリに置く |
| [adr/0004-minimal-cloud-clients.md](adr/0004-minimal-cloud-clients.md) | クラウド API は必要な分だけ自前で実装する |
| [adr/0005-forge-abstraction.md](adr/0005-forge-abstraction.md) | git ホスティングを capability 付きのアダプタで汎用化する |
| [adr/0006-use-software-update-checker-as-is.md](adr/0006-use-software-update-checker-as-is.md) | software-update-checker は CLI として改変せずに利用する |
| [adr/0007-project-hierarchy.md](adr/0007-project-hierarchy.md) | プロジェクト → アプリ / システム → 環境 の階層で管理し、1 プロジェクト = 1 管理リポジトリとする |
| [adr/0008-http-client.md](adr/0008-http-client.md) | HTTP クライアントに ureq（rustls）を使う（P1b、提案） |

ADR の状態は「提案 → 承認 → 廃止 / 置き換え」で管理する。
