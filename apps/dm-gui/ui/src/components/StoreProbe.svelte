<script>
  // 置き場の「確かめる」の結果（registry.test / channel.test）。資格情報と、読めたタグ・版
  import Badge from './Badge.svelte';

  let { r } = $props();
  const credTone = { ok: 'ok', unused: 'muted', error: 'bad' };
  const t = $derived(r.artifact);
  const names = $derived(t?.tag_names ?? t?.version_names ?? []);
</script>

<div class="probe small">
  {#if r.credential}
    <div><Badge tone={credTone[r.credential.state] ?? 'muted'}>資格情報</Badge> {r.credential.message}</div>
  {/if}
  {#if r.message}<div class="muted">{r.message}</div>{/if}
  {#if t}
    {#if t.ok}
      <div>
        <Badge tone="ok">{t.tags !== undefined ? 'タグ' : '版'}</Badge>
        読めました: {t.tags !== undefined ? `タグ ${t.tags} 個` : `版 ${t.versions} 個`}
        {#if t.release}<span class="muted">（release {t.release}）</span>{/if}
      </div>
      <div class="mono muted selectable">{names.slice(0, 12).join(', ')}{names.length > 12 ? ' …' : ''}</div>
    {:else}
      <div><Badge tone="bad">{t.repository ? 'タグ' : '版'}</Badge> 読めません <span class="selectable">{t.error}</span></div>
    {/if}
  {:else if !r.message}
    <div class="muted">{r.url}</div>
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
  }
</style>
