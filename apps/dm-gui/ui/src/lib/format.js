export const SEVERITIES = ['critical', 'high', 'medium', 'low', 'info'];

export const severityLabel = {
  critical: '重大',
  high: '高',
  medium: '中',
  low: '低',
  info: '情報',
};

export const kindLabel = {
  malicious: '悪意あるパッケージ',
  vulnerability: '脆弱性',
  eol: 'EOL',
  deprecated: '非推奨',
  outdated: '更新あり',
};

export const STATES = ['proposed', 'validated', 'approved', 'published', 'verified', 'rejected', 'closed'];

export const stateLabel = {
  proposed: '提案',
  validated: '検証済み',
  approved: '承認済み',
  published: '反映中',
  verified: '確認済み',
  rejected: '却下',
  closed: '取り下げ',
};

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

export const statusLabel = { added: '追加', removed: '削除', changed: '変更', same: '同じ' };

/** ISO 8601 を手元の時刻で短く表す */
export function time(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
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

export const actor = (a) => (a ? `${a.id}${a.kind && a.kind !== 'human' ? `（${a.kind}）` : ''}` : '—');

export function count(n, unit = '件') {
  return `${n ?? 0} ${unit}`;
}
