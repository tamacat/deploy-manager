// 画面の文言の検査（npm run i18n:check）。
// 1. t('…') のキーが英語の辞書にあるか
// 2. t() で包んでいない日本語が残っていないか（コメントは除く。意図して残す行は末尾に `i18n-ignore` と書く）
// 3. 辞書にあって、どこからも使われないキー
// 見つかれば一覧を出して終了コード 1 で終わる。
import { readFileSync, readdirSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const src = path.resolve(here, '../src');
const en = (await import(pathToFileURL(path.join(src, 'lib/i18n/en.js')).href)).default;

const JA = /[぀-ヿ㐀-鿿！-～　-〿]/;

function files(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const p = path.join(dir, name);
    if (statSync(p).isDirectory()) {
      if (path.relative(src, p).replaceAll('\\', '/') === 'lib/i18n') continue;
      out.push(...files(p));
    } else if (/\.(svelte|js)$/.test(name)) out.push(p);
  }
  return out;
}

/** コメントを同じ長さの空白にする（行の番号を保つ） */
function stripComments(text) {
  const blank = (m) => m.replace(/[^\n]/g, ' ');
  return text
    .replace(/<!--[\s\S]*?-->/g, blank)
    .replace(/\/\*[\s\S]*?\*\//g, blank)
    .replace(/(^|[\s;{}(),])\/\/[^\n]*/g, (m, pre) => pre + blank(m.slice(pre.length)));
}

// t('…') / t("…") / t(`…`)（文字列の中の \' などは考えない。文言には ’ を使わない）
const CALL = /\bt\(\s*(?:'((?:[^'\\]|\\.)*)'|"((?:[^"\\]|\\.)*)"|`((?:[^`\\]|\\.)*)`)/g;

// tmap({ … }) の値（文字列）もキーとして扱う
const TMAP = /\btmap\(\{[\s\S]*?\}\)/g;
const QUOTED = /'((?:[^'\\]|\\.)*)'|"((?:[^"\\]|\\.)*)"/g;

const used = new Set();
const missing = [];
const raw = [];
for (const f of files(src)) {
  const rel = path.relative(src, f).replaceAll('\\', '/');
  const original = readFileSync(f, 'utf8');
  const text = stripComments(original);
  const lines = original.split('\n');
  for (const m of text.matchAll(CALL)) {
    const key = (m[1] ?? m[2] ?? m[3]).replace(/\\(.)/g, '$1');
    used.add(key);
    if (JA.test(key) && !(key in en)) {
      const line = text.slice(0, m.index).split('\n').length;
      missing.push(`${rel}:${line}  ${key}`);
    }
  }
  for (const block of text.matchAll(TMAP)) {
    for (const q of block[0].matchAll(QUOTED)) {
      const key = q[1] ?? q[2];
      if (!JA.test(key)) continue;
      used.add(key);
      if (!(key in en)) missing.push(`${rel}:${text.slice(0, block.index).split('\n').length}  ${key}`);
    }
  }
  const blank = (m) => m.replace(/[^\n]/g, ' ');
  const without = text.replace(CALL, blank).replace(TMAP, blank);
  without.split('\n').forEach((l, i) => {
    if (JA.test(l) && !lines[i].includes('i18n-ignore')) raw.push(`${rel}:${i + 1}  ${l.trim()}`);
  });
}
const unused = Object.keys(en).filter((k) => !used.has(k));

const report = (title, list) => {
  if (!list.length) return;
  console.log(`\n${title}（${list.length}）`);
  for (const x of list) console.log(`  ${x}`);
};
report('t() で包んでいない日本語', raw);
report('英語の辞書に無いキー', missing);
report('使われていない辞書のキー', unused);
const ok = !raw.length && !missing.length;
console.log(ok ? `\ni18n: OK（キー ${used.size}、辞書 ${Object.keys(en).length}）` : '\ni18n: NG');
process.exit(ok ? 0 : 1);
