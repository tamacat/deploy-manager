# ADR-0001: 実装言語に Rust を使う

- 状態: 提案
- 日付: 2026-12-03

## 背景

本ツールは GUI（人）、CLI・MCP（AI・CI）、ヘッドレス runner（クラウド）を同じロジックで提供する必要がある。また、ツール自身の脆弱性対応を考え、依存が少なく、EOL の短い技術を避けたい。

既存資産は 2 つある。

- dependency-auto-update-tool: Java（JDK 25、実行時依存なし）
- software-update-checker: Rust + Tauri + Svelte（`core` クレートは Tauri 非依存）

## 選択肢

| 案 | 長所 | 短所 |
|---|---|---|
| A. Rust | software-update-checker-core をそのまま流用できる。単一バイナリで CLI / MCP / runner を配布できる。Tauri で GUI。依存を絞りやすい | Java ツールのロジックは子プロセス経由になる |
| B. Java（JDK のみ） | 既存 Java ツールと同じ言語。JDK 標準の HttpClient / HttpServer で依存ゼロにできる | GUI（Swing / JavaFX）が弱い。runner に JDK が必要。Rust の core を作り直すことになる |
| C. Go | 単一バイナリ、標準ライブラリが充実 | 既存資産を流用できない。GUI の選択肢が少ない |

## 決定（案）

A. Rust を採用する。Java ツールは更新アダプタとして子プロセスで呼び出す（[ADR-0002](0002-external-tools-as-subprocess.md)）。

## 結果

- GUI は Tauri（OS の WebView を使い Chromium を同梱しない）。フロントエンドの npm 依存は devDependencies に限り最小にする。
- `cargo-deny`、`cargo-audit` を CI に入れ、本ツール自身でも依存を管理する。
