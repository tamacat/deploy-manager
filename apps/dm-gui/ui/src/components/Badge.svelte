<script>
  /** tone: ok | bad | warn | info | accent | muted | sev-critical … */
  let { tone = 'muted', title = undefined, children } = $props();
</script>

<span class="badge {tone}" {title}>{@render children()}</span>

<style>
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 1px 8px;
    border-radius: 999px;
    font-size: 12px;
    font-weight: 600;
    line-height: 1.6;
    white-space: nowrap;
    background: var(--muted-bg);
    color: var(--fg-2);
  }
  .ok {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .bad {
    background: var(--bad-bg);
    color: var(--bad);
  }
  .warn {
    background: var(--warn-bg);
    color: var(--warn);
  }
  .info {
    background: var(--info-bg);
    color: var(--info);
  }
  .accent {
    background: var(--accent-bg);
    color: var(--accent);
  }
  .sev-critical,
  .sev-high,
  .sev-medium,
  .sev-low,
  .sev-info {
    color: #fff;
  }
  .sev-critical {
    background: var(--sev-critical);
  }
  .sev-high {
    background: var(--sev-high);
  }
  .sev-medium {
    background: var(--sev-medium);
  }
  .sev-low {
    background: var(--sev-low);
  }
  .sev-info {
    background: var(--sev-info);
  }
  /* 暗いテーマでは、明るい地の色に暗い文字 */
  :global(:root[data-theme='dark']) .sev-critical,
  :global(:root[data-theme='dark']) .sev-high,
  :global(:root[data-theme='dark']) .sev-medium,
  :global(:root[data-theme='dark']) .sev-low,
  :global(:root[data-theme='dark']) .sev-info,
  :global(:root[data-theme='contrast']) .sev-critical,
  :global(:root[data-theme='contrast']) .sev-high,
  :global(:root[data-theme='contrast']) .sev-medium,
  :global(:root[data-theme='contrast']) .sev-low,
  :global(:root[data-theme='contrast']) .sev-info {
    color: #11151c;
  }
</style>
