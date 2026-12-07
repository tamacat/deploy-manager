import { dateParts } from './prefs.svelte.js';
import { t, tmap } from './i18n.js';
export const SEVERITIES = ['critical', 'high', 'medium', 'low', 'info'];

export const severityLabel = tmap({
  critical: '重大',
  high: '高',
  medium: '中',
  low: '低',
  unknown: '不明',
  info: '情報',
});

// 依存の範囲（成果物に入らないものだけ札を出す。compile・runtime は出さない）
export const scopeLabel = tmap({
  test: 'テストだけ',
  dev: '開発だけ',
  provided: '実行環境が用意',
  import: 'BOM の取り込み',
  parent: '親 POM',
  system: 'system',
  'not-linked': 'バイナリに入らない',
});

// VEX（脆弱性の影響有無の判断）の状態と、影響なしの根拠（OpenVEX）
export const vexLabel = tmap({
  not_affected: '影響なし',
  fixed: '修正済み',
  affected: '影響あり',
  under_investigation: '調査中',
});

export const vexTone = { not_affected: 'ok', fixed: 'ok', affected: 'bad', under_investigation: 'warn' };

export const justificationLabel = tmap({
  component_not_present: '部品が入っていない',
  vulnerable_code_not_present: '脆弱なコードが入っていない',
  vulnerable_code_not_in_execute_path: '脆弱なコードが実行されない',
  vulnerable_code_cannot_be_controlled_by_adversary: '攻撃者が条件を作れない',
  inline_mitigations_already_exist: '緩和策がある',
});

export const kindLabel = tmap({
  malicious: '悪意あるパッケージ',
  vulnerability: '脆弱性',
  eol: 'EOL',
  deprecated: '非推奨',
  outdated: '更新あり',
});

export const STATES = ['proposed', 'validated', 'approved', 'published', 'verified', 'rejected', 'closed'];

export const stateLabel = tmap({
  proposed: '提案',
  validated: '検証済み',
  approved: '承認済み',
  published: '反映中',
  verified: '確認済み',
  rejected: '却下',
  closed: '取り下げ',
});

/** 状態ごとのバッジの色 */
export const stateTone = {
  proposed: 'info',
  validated: 'info',
  approved: 'accent',
  published: 'accent',
  verified: 'ok',
  rejected: 'bad',
  closed: 'muted',
};

export const statusLabel = tmap({ added: '追加', removed: '削除', changed: '変更', same: '同じ' });

/** ISO 8601 を、表示の設定のタイムゾーンで短く表す */
export function time(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const p = dateParts(d);
  return `${p.year}-${p.month}-${p.day} ${p.hour}:${p.minute}`;
}

export const short = (sha) => (sha ? String(sha).slice(0, 10) : '—');

/** `sha256:<hex>` を短く表す */
export const shortDigest = (d) => (d ? `${String(d).replace(/^sha256:/, '').slice(0, 12)}` : '—');

/** バイト数を読みやすく表す */
export function bytes(n) {
  if (n == null) return '—';
  const units = ['B', 'KB', 'MB', 'GB'];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i ? v.toFixed(1) : v} ${units[i]}`;
}

/** 深刻度の並び（高い順） */
export const severities = ['critical', 'high', 'medium', 'low', 'unknown'];

export const actor = (a) => (a ? (a.kind && a.kind !== 'human' ? t('{name}（{id}）', { name: a.id, id: a.kind }) : a.id) : '—');

export function count(n) {
  return t('{n} 件', { n: n ?? 0 });
}
