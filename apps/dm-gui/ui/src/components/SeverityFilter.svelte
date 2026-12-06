<script>
  import { t } from '../lib/i18n.js';
  // 深刻度の絞り込み（状態・検査・Finding で同じ形）。数は、選ぶと出る行の数
  /**
   * levels: [{ id, label, tone, count }]（重い順）。total: 「すべて」の数
   * value: 選んだ深刻度の id（'' はすべて）
   */
  let { levels, total, value = $bindable('') } = $props();
</script>

<div class="sev-filter" role="group" aria-label={t('深刻度')}>
  <span class="small muted">{t('深刻度')}</span>
  <button type="button" class="seg" class:on={value === ''} aria-pressed={value === ''} onclick={() => (value = '')}>
    {t('すべて')} <span class="n">{total}</span>
  </button>
  {#each levels as l (l.id)}
    <button
      type="button"
      class="seg {l.tone}"
      class:on={value === l.id}
      class:zero={!l.count}
      aria-pressed={value === l.id}
      disabled={!l.count && value !== l.id}
      onclick={() => (value = value === l.id ? '' : l.id)}>
      <span class="dot"></span>{l.label} <span class="n">{l.count ?? 0}</span>
    </button>
  {/each}
</div>

<style>
  .sev-filter {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-wrap: wrap;
  }
  .sev-filter > .small {
    margin-right: 2px;
  }
  .seg {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    border-radius: 999px;
    padding: 3px 10px;
    font-size: 12.5px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--fg-2);
  }
  .seg.on {
    border-color: var(--accent);
    color: var(--fg);
    background: var(--surface-2);
  }
  .seg.zero {
    opacity: 0.5;
  }
  .n {
    font-variant-numeric: tabular-nums;
    font-weight: 650;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--fg-3);
  }
  .bad .dot {
    background: var(--bad);
  }
  .warn .dot {
    background: var(--warn);
  }
  .info .dot {
    background: var(--info);
  }
  .sev-critical .dot {
    background: var(--sev-critical);
  }
  .sev-high .dot {
    background: var(--sev-high);
  }
  .sev-medium .dot {
    background: var(--sev-medium);
  }
  .sev-low .dot {
    background: var(--sev-low);
  }
  .sev-info .dot,
  .sev-unknown .dot {
    background: var(--sev-info);
  }
</style>
