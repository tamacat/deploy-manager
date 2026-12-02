<script>
  let { tabs, active = $bindable() } = $props();
</script>

<div class="tabs" role="tablist">
  {#each tabs as t (t.id)}
    <button
      type="button"
      role="tab"
      class="tab"
      class:active={active === t.id}
      aria-selected={active === t.id}
      onclick={() => (active = t.id)}>
      {t.label}{#if t.count !== undefined}<span class="count">{t.count}</span>{/if}
    </button>
  {/each}
</div>

<style>
  .tabs {
    display: flex;
    gap: 2px;
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
  }
  .tab {
    border: 0;
    border-bottom: 2px solid transparent;
    border-radius: 0;
    background: transparent;
    color: var(--fg-2);
    padding: 8px 14px;
    font-weight: 550;
  }
  .tab:hover:not(:disabled) {
    background: transparent;
    color: var(--fg);
  }
  .tab.active {
    color: var(--accent);
    border-bottom-color: var(--accent);
  }
  .count {
    margin-left: 6px;
    padding: 0 6px;
    border-radius: 999px;
    background: var(--muted-bg);
    font-size: 11.5px;
    color: var(--fg-2);
  }
</style>
