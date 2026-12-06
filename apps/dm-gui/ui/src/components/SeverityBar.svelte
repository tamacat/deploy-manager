<script>
  import { SEVERITIES, severityLabel } from '../lib/format.js';
  import { t } from '../lib/i18n.js';
  // 深刻度ごとの件数を積み上げの帯で示す
  let { counts = {} } = $props();
  const total = $derived(SEVERITIES.reduce((s, k) => s + (counts[k] ?? 0), 0));
</script>

{#if total}
  <div class="bar" role="img" aria-label={SEVERITIES.map((k) => `${severityLabel[k]} ${counts[k] ?? 0}`).join(t('、'))}>
    {#each SEVERITIES as k (k)}
      {#if counts[k]}
        <span class="seg" style:flex-grow={counts[k]} style:background="var(--sev-{k})" title="{severityLabel[k]} {counts[k]}"></span>
      {/if}
    {/each}
  </div>
  <div class="legend">
    {#each SEVERITIES as k (k)}
      {#if counts[k]}
        <span><i style:background="var(--sev-{k})"></i>{severityLabel[k]} <b>{counts[k]}</b></span>
      {/if}
    {/each}
  </div>
{:else}
  <div class="muted small">{t('Finding はありません')}</div>
{/if}

<style>
  .bar {
    display: flex;
    height: 8px;
    border-radius: 4px;
    overflow: hidden;
    gap: 2px;
    background: var(--surface-2);
  }
  .seg {
    flex-basis: 0;
    min-width: 4px;
  }
  .legend {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    margin-top: 8px;
    font-size: 12.5px;
    color: var(--fg-2);
  }
  .legend span {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }
  .legend i {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    display: inline-block;
  }
  .legend b {
    font-variant-numeric: tabular-nums;
    color: var(--fg);
  }
</style>
