<script>
  // 置き場の「確かめる」の結果（registry.test / channel.test）。資格情報と、読めたタグ・版
  import Badge from './Badge.svelte';

  /** versions: 系列の版の形（例: 1.7.*）。あれば、合うタグ・版を分けて見せる（設定の誤りに気づきやすくする） */
  let { r, versions = '' } = $props();
  const globRe = (g) => new RegExp('^' + g.split('*').map((x) => x.replace(/[.+?^${}()|[\]\\]/g, '\\$&')).join('.*') + '$');
  const matched = $derived.by(() => {
    if (!versions) return null;
    const re = globRe(versions);
    return (t?.tag_names ?? t?.version_names ?? []).filter((n) => re.test(n));
  });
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
      {#if matched}
        <div>
          系列の版の形 <span class="mono">{versions}</span> に合うもの: <b>{matched.length} 個</b>
          {#if !matched.length}<span class="bad-text">（合うものがありません。版の形か、置き場の設定を見直してください）</span>{/if}
        </div>
        {#if matched.length}<div class="mono selectable">{matched.slice(-12).join(', ')}{matched.length > 12 ? '（新しい方の 12 個）' : ''}</div>{/if}
        <details><summary class="muted">すべて（{names.length} 個）</summary><div class="mono muted selectable">{names.join(', ')}</div></details>
      {:else}
        <div class="mono muted selectable">{names.slice(0, 12).join(', ')}{names.length > 12 ? ' …' : ''}</div>
      {/if}
    {:else}
      <div><Badge tone="bad">{t.repository ? 'タグ' : '版'}</Badge> 読めません <span class="selectable">{t.error}</span></div>
    {/if}
  {:else if !r.message}
    <div class="muted">{r.url}</div>
  {/if}
</div>

<style>
  .bad-text {
    color: var(--bad);
  }
  .probe {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
</style>
