# ADR-0011: コンテナイメージは検証でビルドし、digest を変えずに環境へ昇格する

- 状態: 採用
- 日付: 2026-12-03
- 関連: [ADR-0002](0002-external-tools-as-subprocess.md)（外部ツールは子プロセス）、[ADR-0004](0004-minimal-cloud-clients.md)（OCI は Distribution API を直接呼ぶ）、設計書 5.5・12.6

## 背景

P3 の目標は「成果物の publish 先が git 以外にも広がる」こと。最初にコンテナイメージを扱う。決める必要があったのは次の点。

- いつ、どこでビルドするか（提案の検証か、反映のときか、CI か）
- 環境ごとに何を送るか（環境ごとにビルドするか、同じものを昇格させるか）
- レジストリへの push をコンテナエンジン（`podman push`）に任せるか、自前で行うか
- レジストリの認証（ECR / ACR / GHCR など）

## 決定

- **ビルドは `change.validate` で行う**。提案の作業コピーから podman / docker（子プロセス）でビルドし、OCI のアーカイブ（`save --format oci-archive`、docker は `save`）に保存する。その場で trivy（子プロセス）でスキャンし、**マニフェストの digest** を検証結果（`validation.images`）に記録する。
  - 承認者は「この digest のイメージ」を承認する。反映でビルドし直さないので、承認したものと反映するものが一致する。
  - 修正版のある脆弱性が `fail_on`（既定 `critical`）以上なら検証を失敗にする。VEX で影響なしとした脆弱性は数えない。
  - ビルド後は手元のエンジンからタグを消す（エンジンのイメージ置き場を散らかさない）。
- **環境への昇格は digest を変えない**。最初に反映する環境で blob とマニフェストをレジストリへ送り、以降の環境では同じ digest のマニフェストにタグ（既定 `{env}`）を付けるだけにする。`change.verify` はタグが記録した digest を指しているかを確かめる。
- **レジストリとの通信は OCI Distribution API を直接呼ぶ**（`dm-oci`。ADR-0004 のとおり）。
  - エンジンの `push` を使わないのは、資格情報をエンジンの設定（`~/.docker/config.json` など）に書かずに済ませるため、digest を確実に保つため、podman / docker の差を吸収するため。
  - 認証は 401 の `WWW-Authenticate` に従う（Bearer はトークンサービスから取得、Basic はそのまま）。トークンサービスがレジストリと別のホスト（Docker Hub の `auth.docker.io` など）の場合は `token_hosts` で明示的に許可する。
  - blob は 1 回の PUT で送る（モノリシックアップロード）。レジストリに既にある blob は送らない。
- レジストリの資格情報は `registries/<id>.toml` の `auth.method` で選ぶ。
  - `ecr`: AWS の一時認証情報（forge の `sigv4` と同じ解決順）で `GetAuthorizationToken` を呼ぶ
  - `acr`: Entra ID のアクセストークン（スコープ `https://containerregistry.azure.net/.default`）を `/oauth2/exchange` で ACR のリフレッシュトークンに交換する
  - `token`: 環境変数のトークン（GHCR の PAT など）
  - `none`: 認証なし
- 反映先は `deploy/<env>.toml` の `[image]`（`image`、`tags`）。git の `[target]` と併用でき、その場合はイメージを先に反映する（git の反映先を見て動く CD がイメージを参照できるように）。イメージの反映後に git の反映が失敗したときは、イメージは反映済みであることをエラーに含める。
- アーカイブの読み取り（tar）は自前で実装する（通常ファイル・GNU の長い名前・PAX の path だけを扱う）。クレートは増やさない。

## 結果

- 追加したクレート `dm-oci` は既存の依存（dm-http、sha2、serde_json）だけを使う。外部の依存クレートは増えない。
- trivy の `--input` は OCI のアーカイブ（tar）を読めないため、スキャンのときだけ OCI Image Layout のディレクトリに展開する（展開するのは `index.json`・`oci-layout`・`blobs/sha256/<digest>` だけ）。
- 複数プラットフォームのイメージ（index）は扱わない（手元のビルドは単一プラットフォーム）。
- 大きなレイヤーはメモリに読み込んでから送る。分割アップロード（chunked upload）とレジストリ間のマウントは必要になった段階で加える。
- 手元でのビルドのため、ビルドの再現性はビルドする人の環境（ベースイメージの取得時点など）に依存する。digest を記録して承認・反映するので、反映されるものは検証したものと一致する。
