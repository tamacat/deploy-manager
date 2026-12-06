// 観測（inventory.*）の表示に使う共通の処理
import { dateParts } from './prefs.svelte.js';
import { t, tmap } from './i18n.js';

export const lineStatusLabel = tmap({ active: '現行', maintained: '保守', dev: '開発中', eol: '終了' });
export const lineStatusTone = { active: 'ok', maintained: 'info', dev: 'accent', eol: 'muted' };

export const severityTone = { error: 'bad', warning: 'warn', info: 'info' };
export const severityText = tmap({ error: 'エラー', warning: '警告', info: '情報' });
const rank = { error: 0, warning: 1, info: 2 };

export const ciLabel = tmap({ success: '成功', failure: '失敗', pending: '実行中', none: 'なし', unknown: '不明' });
export const ciTone = { success: 'ok', failure: 'bad', pending: 'info', none: 'muted', unknown: 'warn' };

export const changeKindLabel = tmap({
  head: 'HEAD',
  release: 'リリース',
  ci: 'CI',
  pr_opened: 'PR',
  pr_closed: 'PR',
  upstream: '上流',
  upstream_release: '上流の新版',
  artifact: '成果物',
  moving_tag: '動くタグ',
  line_added: '系列',
  line_removed: '系列',
  branches_added: 'ブランチ',
  branches_removed: 'ブランチ',
  tags: 'タグ',
});
export const changeKindTone = {
  release: 'ok',
  artifact: 'ok',
  moving_tag: 'accent',
  ci: 'info',
  head: 'info',
  upstream: 'accent',
  upstream_release: 'warn',
};

export const key = (app, line) => `${app}/${line}`;

/** 系列ごとの指摘（`app/line` → 指摘の一覧）と、リポジトリごとの指摘（`app/repo` → 一覧） */
export function groupFindings(check) {
  const lines = new Map();
  const repos = new Map();
  for (const f of check?.findings ?? []) {
    const [m, k] = f.line != null ? [lines, key(f.system, f.line)] : [repos, key(f.system, f.repo)];
    if (!m.has(k)) m.set(k, []);
    m.get(k).push(f);
  }
  return { lines, repos };
}

/** いちばん重い指摘の深刻度（無ければ null） */
export function worst(list) {
  let w = null;
  for (const f of list ?? []) if (w === null || rank[f.severity] < rank[w]) w = f.severity;
  return w;
}

export function countBy(list) {
  const c = { error: 0, warning: 0, info: 0 };
  for (const f of list ?? []) c[f.severity] = (c[f.severity] ?? 0) + 1;
  return c;
}

/** 成果物を短く表す（Maven は最新の版、イメージはリリース・上流の版に当たるタグか最新の版のタグ） */
export function artifactText(a) {
  if (a.note === 'no_network') return t('未取得');
  if (a.errors?.length) return t('エラー');
  if (a.kind === 'maven') return a.latest ?? t('なし');
  if (a.current) return a.current.tag ?? t('無い');
  return a.version_tags?.[0]?.tag ?? a.latest?.tag ?? t('なし');
}

/** 成果物の色: その成果物への指摘の深刻度。指摘が無ければ ok */
export function artifactTone(a, findings) {
  if (a.note) return 'muted';
  if (a.errors?.length) return 'warn';
  const w = worst((findings ?? []).filter((f) => f.artifact === a.id));
  return w ? severityTone[w] : 'ok';
}

/** 系列の HEAD と他のリモートの差 */
export function remoteDiffs(l) {
  const out = [];
  for (const r of l.remotes ?? []) {
    if (r.exists === false) out.push({ text: t('{remote}: ブランチなし', { remote: r.remote }), tone: 'warn' });
    else if (r.missing > 0 || r.extra > 0)
      out.push({ text: `${r.remote}: ${r.missing > 0 ? t('未反映 {n}', { n: r.missing }) : ''}${r.extra > 0 ? ` ${t('独自 {n}', { n: r.extra })}` : ''}`.trim(), tone: 'warn' });
  }
  return out;
}

/** ISO 8601 からの経過を短く表す */
export function ago(iso, now = Date.now()) {
  const ms = new Date(iso).getTime();
  if (Number.isNaN(ms)) return '';
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 90) return t('たった今');
  if (s < 5400) return t('{n} 分前', { n: Math.round(s / 60) });
  if (s < 172800) return t('{n} 時間前', { n: Math.round(s / 3600) });
  return t('{n} 日前', { n: Math.round(s / 86400) });
}

/** 日付（YYYY-MM-DD。表示の設定のタイムゾーン） */
export function day(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return String(iso).slice(0, 10);
  const p = dateParts(d);
  return `${p.year}-${p.month}-${p.day}`;
}
