# ADR-0008: HTTP クライアントに ureq（rustls）を使う

- 状態: 採用
- 日付: 2026-12-03
- 関連: [ADR-0004](0004-minimal-cloud-clients.md)（クラウド API の最小実装）、[ADR-0005](0005-forge-abstraction.md)（git ホスティングの抽象化）

## 背景

P1a までは HTTP を直接使わずに済んでいる（git は system git、脆弱性 DB への問い合わせは software-update-checker-cli が行う）。P1b では次のために HTTP クライアントが必要になる。

- git ホスティングの API（Azure DevOps / GitHub / CodeCommit）: PR の作成、PR 承認の取得
- AWS SSO OIDC のデバイス認証、STS、Entra ID のデバイスコード認証
- 将来の OCI レジストリ・S3（P3）

本ツールは依存を少なくし、脆弱性が多いものや EOL が短いものを避ける方針（設計書 10 章）。現在の依存は serde、serde_json、toml、sha2 のみ（間接依存を含め 25 クレート）。処理はすべて同期で、非同期ランタイムを使っていない。

## 選択肢

| 案 | 長所 | 短所 |
|---|---|---|
| reqwest + rustls（ADR-0004 の当初案） | 広く使われている。HTTP/2 | tokio と hyper を引き込み、依存が大きく増える。同期 API も内部で tokio を使う |
| **ureq 3 + rustls** | 同期。依存が少ない。プロキシ・タイムアウト・TLS 検証あり | HTTP/1.1 のみ（本用途では問題ない） |
| curl を子プロセスで呼ぶ | Rust の依存が増えない | 資格情報をコマンドライン・環境変数で渡すことになり、漏えいの面が増える。エラー処理が弱い |
| 標準ライブラリだけで HTTP/1.1 + TLS を自作 | 依存が増えない | TLS を自作できない。現実的でない |

## 決定

- `dm-http`（薄いラッパー）を作り、`ureq` 3 系を `rustls` で使う。証明書は OS のストア（`rustls-platform-verifier` 相当）を使い、社内 CA・プロキシに対応する。
- タイムアウト、リダイレクトの上限、応答サイズの上限、`User-Agent`（汎用の名前のみ。個人情報を含めない）を既定で設定する。
- 認証ヘッダーは `dm-http` の型で包み、ログ・監査ログ・エラーメッセージに出さない。
- 通信先はプロジェクトの forge / cloud の定義から作った許可リストに限る（任意の URL へは送らない）。
- ADR-0004 の「reqwest + rustls」はこの ADR で置き換える。

## 結果

- 非同期ランタイムを入れずに済み、依存の増加を抑えられる（採用前に `cargo tree` で増分を確認し、設計書に記録する）。
- HTTP/2 が必要になった場合や、並列取得が性能上の問題になった場合は見直す。
- `cargo audit` / `cargo deny` で ureq・rustls・ring（または aws-lc-rs）の脆弱性を継続的に確認する。

## 実装（P1b）

- ureq 3.5（`rustls` + `platform-verifier`、既定の機能は無効）。暗号ライブラリは ring。間接依存を含め 25 → 47 クレート（Windows でのビルド）
- `dm-http` は https のみ（ループバックだけ http を許す）、許可リストにないホストへは送らない、リダイレクトは追わない、接続 15 秒・全体 120 秒、応答は 16 MiB まで
- テスト用に手元の HTTP モックサーバ（`dm_http::mock`）を持ち、外部に接続せずに API の処理を確かめる
