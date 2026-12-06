// 表示の設定（テーマ・言語・文字サイズ・タイムゾーン）。この端末の表示の好みとして、ブラウザの保存領域に置く。
// 管理リポジトリ・ワークスペースの設定とは別（人ごと・端末ごとに違ってよいもの）。

/** テーマ: system は OS の設定（ライト / ダーク）に合わせる */
export const THEMES = ['system', 'light', 'dark', 'contrast'];
export const LOCALES = ['ja', 'en'];
export const FONT_SCALES = [0.9, 1, 1.1, 1.25, 1.4];

const KEY = 'deploy-manager.display';

function defaultLocale() {
  try {
    return navigator.language.toLowerCase().startsWith('ja') ? 'ja' : 'en';
  } catch {
    return 'ja';
  }
}

export function isValidTimeZone(tz) {
  if (tz === 'system') return true;
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: tz });
    return true;
  } catch {
    return false;
  }
}

function load() {
  const fallback = { theme: 'system', locale: defaultLocale(), fontScale: 1, timeZone: 'system' };
  try {
    const s = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (!s) return fallback;
    return {
      theme: THEMES.includes(s.theme) ? s.theme : 'system',
      locale: LOCALES.includes(s.locale) ? s.locale : fallback.locale,
      fontScale: typeof s.fontScale === 'number' ? Math.min(1.4, Math.max(0.9, s.fontScale)) : 1,
      timeZone: typeof s.timeZone === 'string' && isValidTimeZone(s.timeZone) ? s.timeZone : 'system',
    };
  } catch {
    return fallback;
  }
}

export const prefs = $state(load());

export function savePrefs() {
  try {
    localStorage.setItem(KEY, JSON.stringify(prefs));
  } catch {
    /* 保存できなくても表示は続ける */
  }
}

const darkQuery = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null;

/** 実際に使うテーマ（system を OS の設定で解く） */
export function effectiveTheme() {
  if (prefs.theme !== 'system') return prefs.theme;
  return darkQuery?.matches ? 'dark' : 'light';
}

/** 文書に表示の設定を当てる。OS のテーマが変わったときも当て直す。戻り値は解除する関数 */
export function applyPrefs() {
  const apply = () => {
    const root = document.documentElement;
    root.dataset.theme = effectiveTheme();
    root.lang = prefs.locale;
    root.style.setProperty('--font-scale', String(prefs.fontScale));
  };
  apply();
  darkQuery?.addEventListener('change', apply);
  return () => darkQuery?.removeEventListener('change', apply);
}

export function systemTimeZone() {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone;
  } catch {
    return 'UTC';
  }
}

export function availableTimeZones() {
  try {
    const list = Intl.supportedValuesOf?.('timeZone');
    if (list?.length) return list.includes('UTC') ? list : ['UTC', ...list];
  } catch {
    /* 下の代表的な一覧 */
  }
  return ['UTC', 'Asia/Tokyo', 'Europe/London', 'America/New_York', 'America/Los_Angeles'];
}

/** 日時を選んだタイムゾーンの部品に分ける */
export function dateParts(d) {
  const out = {};
  const zone = prefs.timeZone === 'system' ? undefined : prefs.timeZone;
  const fmt = new Intl.DateTimeFormat('en-US', {
    timeZone: zone,
    hourCycle: 'h23',
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
  for (const p of fmt.formatToParts(d)) out[p.type] = p.value;
  return out;
}
