# ADR-0004: クラウド API は必要な分だけ自前で実装する

- 状態: 提案
- 日付: 2026-12-03

## 背景

AWS SDK for Rust や Azure SDK は依存クレートが多く、更新頻度も高い。本ツールが使う API は限られている。

| クラウド | 使う API |
|---|---|
| AWS | SSO OIDC（RegisterClient / StartDeviceAuthorization / CreateToken）、SSO（GetRoleCredentials）、STS（AssumeRole / AssumeRoleWithWebIdentity）、ECR（GetAuthorizationToken）、S3（Get / Put / List / Head）、Secrets Manager / SSM（値の取得） |
| Azure | Entra ID（デバイスコード、クライアント資格情報、Managed Identity のトークン取得）、Key Vault（シークレット取得）、ACR（トークン交換） |

## 決定（案）

- `dm-cloud` に SigV4 署名と上記 API の最小クライアントを実装する（HTTP クライアントは [ADR-0008](0008-http-client.md)。ほかはハッシュ・HMAC 用の小さなクレートのみ）。
- `~/.aws/config` の profile / sso-session、SSO トークンのキャッシュ形式は AWS CLI と互換にする。
- OCI レジストリへの push / pull / コピーは OCI Distribution API を直接呼ぶ（ECR / ACR は認証部分のみクラウド固有）。

## 結果

- 依存が少なく、通信先が netguard の許可リストで管理しやすい。
- API の仕様変更への追随と、署名処理のテスト（公式のテストベクタ）を自分たちで持つ必要がある。
- 対応 API を増やす必要が大きくなった場合は、SDK の採用を再検討する。
