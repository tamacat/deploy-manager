<script>
  // 「確かめる」の結果（forge.test / source.test）。資格情報、git で読めたか、PR を読めたか
  import Badge from './Badge.svelte';

  let { r } = $props();
  const repo = $derived(r.repository ?? (r.url !== undefined ? r : null));
  const credTone = { ok: 'ok', unused: 'muted', error: 'bad' };
</script>

<div class="probe small">
  {#if r.credential}
    <div>
      <Badge tone={credTone[r.credential.state] ?? 'muted'}>資格情報</Badge>
      {r.credential.message}
    </div>
  {/if}
  {#if repo}
    {#if repo.ok}
      <div>
        <Badge tone="ok">git</Badge>
        読めました: 既定のブランチ <span class="mono">{repo.default_branch ?? '—'}</span>・ブランチ {repo.branches} 本・タグ {repo.tags} 個
        {#if repo.latest_tags?.length}<span class="muted">（{repo.latest_tags.join(', ')} …）</span>{/if}
      </div>
      {#if repo.branch && !repo.branch.exists}
        <div><Badge tone="warn">ブランチ</Badge> <span class="mono">{repo.branch.name}</span> はありません</div>
      {/if}
    {:else}
      <div><Badge tone="bad">git</Badge> 読めません <span class="selectable">{repo.error}</span></div>
    {/if}
    {#if repo.pull_requests}
      <div>
        {#if repo.pull_requests.open !== undefined}
          <Badge tone="ok">PR</Badge> 開いている PR {repo.pull_requests.open} 件
        {:else if repo.pull_requests.error}
          <Badge tone="warn">PR</Badge> 読めません <span class="selectable">{repo.pull_requests.error}</span>
        {:else}
          <Badge tone="muted">PR</Badge> <span class="muted">{repo.pull_requests.message}</span>
        {/if}
      </div>
    {/if}
    <div class="mono muted selectable">{repo.url}</div>
  {/if}
</div>

<style>
  .probe {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface-2, transparent);
  }
</style>
