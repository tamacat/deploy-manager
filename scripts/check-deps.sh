#!/bin/sh
# 依存の検査（docs/design.md 12.5）。両方の Cargo workspace と GUI の npm 依存を調べる。
#   - cargo audit: RustSec の勧告（脆弱性・取り下げ・保守されていない版）
#   - cargo deny : 勧告・ライセンス・取得元（deny.toml）
#   - npm audit  : GUI のフロントエンド（devDependencies のみ）
# 必要なもの: cargo install --locked cargo-audit cargo-deny、npm
# 1 つでも失敗すれば終了コード 1。勧告のデータベースを取得するためネットワークを使う。
set -u
cd "$(dirname "$0")/.." || exit 2

failed=""
run() {
    name=$1
    shift
    printf '\n== %s\n' "$name"
    if "$@"; then
        printf -- '-- ok: %s\n' "$name"
    else
        printf -- '-- 失敗: %s\n' "$name"
        failed="$failed\n  - $name"
    fi
}

for tool in cargo-audit cargo-deny; do
    if ! cargo "${tool#cargo-}" --version >/dev/null 2>&1; then
        echo "$tool がありません: cargo install --locked $tool" >&2
        exit 2
    fi
done

# cargo audit は Cargo.lock をそのまま読むため、有効にしていない任意機能の依存（ビルドされない）も数える。
# 脆弱性・unsound・取り下げは失敗にし、保守されていない版は警告に留める（実際の依存グラフでの判定は cargo deny）
audit="cargo audit --deny unsound --deny yanked"
run "cargo audit（ルート）" $audit
run "cargo audit（apps/dm-gui）" $audit --file apps/dm-gui/Cargo.lock
run "cargo deny（ルート）" cargo deny --all-features check
run "cargo deny（apps/dm-gui）" cargo deny --manifest-path apps/dm-gui/Cargo.toml --config deny.toml check
if command -v npm >/dev/null 2>&1; then
    run "npm audit（apps/dm-gui/ui）" npm --prefix apps/dm-gui/ui audit --audit-level=low
else
    echo "npm がないため npm audit を飛ばします" >&2
    failed="$failed\n  - npm audit（npm がありません）"
fi

if [ -n "$failed" ]; then
    printf '\n依存の検査に失敗しました:%b\n' "$failed"
    exit 1
fi
printf '\n依存の検査はすべて通りました\n'
