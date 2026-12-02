// 画面全体の状態（選択中のプロジェクト・画面・ChangeRequest、通知）
import { run } from './api.js';

export const ui = $state({
  session: null,
  projects: [],
  project: null,
  /** overview | findings | changes | diff | history | auth */
  view: 'overview',
  /** 開いている ChangeRequest（{ app, change }） */
  change: null,
  notices: [],
  /** 操作からの通知（デバイス認可のコードなど） */
  messages: [],
  /** 画面の再読み込みのきっかけ */
  tick: 0,
});

let seq = 0;

/** 画面右下の通知。tone: ok | bad | info */
export function notice(tone, text, ms = 6000) {
  const id = ++seq;
  ui.notices.push({ id, tone, text });
  if (ms) setTimeout(() => dismiss(id), ms);
}

export function dismiss(id) {
  const i = ui.notices.findIndex((n) => n.id === id);
  if (i >= 0) ui.notices.splice(i, 1);
}

export function go(view, change = null) {
  ui.view = view;
  ui.change = change;
}

export function refresh() {
  ui.tick++;
}

/** 選択中のプロジェクトを入力に加えて実行する */
export function call(name, input = {}) {
  return run(name, { project: ui.project, ...input });
}

/**
 * 書き込みを伴う操作。結果を通知し、画面を読み直す。
 * ダイアログから呼ぶときは inDialog: true（エラーはダイアログに出すので通知しない）
 */
export async function act(label, name, input = {}, { inDialog = false } = {}) {
  try {
    const v = await call(name, input);
    notice('ok', `${label}: 完了しました`);
    refresh();
    return v;
  } catch (e) {
    if (!inDialog) notice('bad', `${label}: ${e.message}`, 0);
    throw e;
  }
}
