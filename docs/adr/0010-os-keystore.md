# ADR-0010: 資格情報を OS のキーストアに置く（クレートを足さず OS の API を直接呼ぶ）

- 状態: 採用
- 日付: 2026-12-03
- 関連: [ADR-0002](0002-external-tools-as-subprocess.md)（外部ツールは子プロセス）、[ADR-0004](0004-minimal-cloud-clients.md)（クラウドの最小クライアント）、設計書 5.4・9.1・12.5

## 背景

P1b では、Entra ID のリフレッシュトークンとアクセストークンを `state/credentials/` のファイル（Unix では 0600）に置いた。設計書 9.1 は「OS のキーストアに保存する」としており、P2 では GUI を優先して先送りしていた。決める必要があったのは次の点。

- 何をキーストアに置くか（すべてのトークンか、長期のものだけか）
- どう呼ぶか（`keyring` などのクレートを足すか、OS の API を直接呼ぶか）
- キーストアが使えない環境（ヘッドレスの Linux、CI、macOS の未検証）での扱い

## 決定

- **キーストアに置くのは長期の資格情報だけ**（現在は Entra ID のリフレッシュトークン）。短命のアクセストークン（1 時間程度）は、これまでどおり所有者だけが読めるキャッシュファイルに置く。
  - Windows の資格情報マネージャーは値の上限が 2,560 バイトで、Entra ID のアクセストークン（JWT）は超えることがある。
  - 漏れたときの影響が大きいのは、長く使えるリフレッシュトークンのほう。
- AWS IAM Identity Center のトークンは `~/.aws/sso/cache` のまま（AWS CLI と共有するため。12.3）。
- **クレートは足さない**。
  - Windows: 資格情報マネージャー（`CredWriteW` / `CredReadW` / `CredDeleteW`、汎用資格情報、`CRED_PERSIST_LOCAL_MACHINE`）を `windows-sys` で呼ぶ。`windows-sys` 0.61 は rustls-platform-verifier が既に使っており、依存のクレートは増えない。
  - Linux: Secret Service を libsecret の `secret-tool` で使う（ADR-0002 と同じく子プロセス。値はコマンドラインに載せず標準入力で渡す）。D-Bus のクレート（zbus など）は依存が大きいため使わない。
  - macOS: 当面はファイル。この環境でビルド・確認ができないため、Keychain（Security.framework）への対応は動作を確かめられる段階で行う。
- 名前は `deploy-manager:entra:<tenant>:<client_id>`。値はログ・エラーメッセージ・`auth status` に出さない。
- **キーストアに書けないとき（`secret-tool` がない、Secret Service が動いていない、値が上限を超える）はファイルに置く**。`auth status` の `storage` に保存先を出す。
- `clouds/<id>.toml` の `credential_store = "file"` で、OS のキーストアを使わないようにできる（既定は `os`）。
- 以前の版がキャッシュファイルに置いたリフレッシュトークンは、次に使うときキーストアへ移し、ファイルからは消す。`auth logout` は両方から消す。

## 検討した案

| 案 | 判断 |
|---|---|
| `keyring` クレート | 各 OS の実装を機能で選ぶ作りで、Linux の Secret Service では zbus などの依存が増える。Windows では結局 `windows-sys` を呼ぶだけで、得るものが少ない |
| すべてのトークンをキーストアに置く | Windows の上限（2,560 バイト）を超えることがあり、分割して保存する手間に見合わない。アクセストークンは短命 |
| ファイルのまま（暗号化する） | 鍵の置き場所が同じ問題になる。OS のキーストアはログオンの資格情報で保護される |

## 結果

- Windows では、リフレッシュトークンがファイルに残らない（資格情報マネージャーの「Windows 資格情報 → 汎用資格情報」に `deploy-manager:…` として見える）。
- Linux では `libsecret-tools`（`secret-tool`）があり、Secret Service が動いていればキーストアに置く。ない環境（CI など）ではファイルに置く。CI では Workload Identity Federation を使うため、リフレッシュトークンはそもそも保存しない。
- テストは、Windows の資格情報マネージャーに一意の名前で値を書いて消す 1 件だけが実際のキーストアを使う。他はファイルの保存先に差し替えて動かす。
