// 画面の文言（日本語・英語）。
// - キーは日本語の文言そのもの。`t('{n} 件', { n })` のように {name} を引数で置き換える。
// - 英語の辞書（./i18n/en.js）に無い文言は日本語のまま出す。漏れは `npm run i18n:check` で見つける。
// - 言語を足すときは、同じ形の辞書を作って DICTIONARIES に登録する。

import { prefs } from './prefs.svelte.js';
import en from './i18n/en.js';

const DICTIONARIES = { en };

/** 選んだ言語の文言。画面の中で呼べば、言語を切り替えたときに表示も変わる */
export function t(ja, params) {
  const text = (prefs.locale !== 'ja' && DICTIONARIES[prefs.locale]?.[ja]) || ja;
  if (!params) return text;
  return text.replace(/\{(\w+)\}/g, (whole, name) => {
    const v = params[name];
    return v === undefined || v === null ? whole : String(v);
  });
}

export const isEnglish = () => prefs.locale === 'en';

/**
 * 値が日本語の文言の対応表（`{ critical: '重大' }` など）を、読むときに訳すようにする。
 * `severityLabel[s]` のように使う側は変えずに、選んだ言語の文言になる
 */
export function tmap(obj) {
  return new Proxy(obj, { get: (o, k) => (typeof o[k] === 'string' ? t(o[k]) : o[k]) });
}
