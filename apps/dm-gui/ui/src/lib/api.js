// バックエンド（dm-ops）の呼び出し。
// Tauri の中では `run` コマンド、`npm run dev` のブラウザでは開発用ブリッジ（vite.config.js）を使う。

import { prefs } from './prefs.svelte.js';
import { t } from './i18n.js';

const tauri = typeof window !== 'undefined' ? window.__TAURI__ : undefined;

export class OpError extends Error {
  constructor(kind, message) {
    super(message);
    this.kind = kind;
  }
}

/** 操作を実行する（監査ログに残る）。失敗すると OpError を投げる */
export async function run(name, input = {}) {
  if (tauri) {
    try {
      return await tauri.core.invoke('run', { name, input, lang: prefs.locale });
    } catch (e) {
      throw new OpError(e?.kind ?? 'internal', e?.message ?? String(e));
    }
  }
  let r;
  try {
    r = await fetch('/__dm/run', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ name, input, lang: prefs.locale }),
    });
  } catch (e) {
    throw new OpError('internal', t('バックエンドに接続できません: {message}', { message: e.message }));
  }
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new OpError(v.error?.kind ?? 'internal', v.error?.message ?? r.statusText);
  return v;
}

/** ワークスペースの場所と操作主体 */
export async function session() {
  if (tauri) return tauri.core.invoke('session');
  const r = await fetch('/__dm/session');
  const v = await r.json();
  if (!r.ok) throw new OpError(v.error?.kind ?? 'internal', v.error?.message ?? r.statusText);
  return v;
}

/** 操作からの通知（デバイス認可のコードなど）を受け取る。戻り値は解除する関数 */
export async function onNotify(fn) {
  if (!tauri) return () => {};
  return tauri.event.listen('dm://notify', (e) => fn(String(e.payload)));
}
