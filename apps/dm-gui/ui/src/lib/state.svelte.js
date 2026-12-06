// 画面全体の状態（選択中のプロジェクト・画面・ChangeRequest、通知）
import { run } from './api.js';
import { t } from './i18n.js';

export const ui = $state({
  session: null,
  projects: [],
  project: null,
  /** inventory | line | checks | timeline | overview | findings | changes | change | diff | history | auth */
  view: 'structure',
  /** 開いている ChangeRequest（{ app, change }） */
  change: null,
  /** 開いている系列（{ app, line }） */
  line: null,
  /** 一覧の画面（findings・changes）を開くときの絞り込み（{ system }） */
  filter: null,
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

/** 画面を切り替える。arg は change（{ app, change }）・line（{ app, line }）の画面と、一覧の絞り込み（{ system }）で使う */
export function go(view, arg = null) {
  ui.view = view;
  ui.change = view === 'change' ? arg : null;
  ui.line = view === 'line' ? arg : null;
  ui.filter = view === 'findings' || view === 'changes' || view === 'structure' ? arg : null;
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
    notice('ok', t('{label}: 完了しました', { label }));
    refresh();
    return v;
  } catch (e) {
    if (!inDialog) notice('bad', `${label}: ${e.message}`, 0);
    throw e;
  }
}
