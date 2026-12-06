<script>
  // 置き場の「確かめる」の結果（registry.test / channel.test）。資格情報と、読めたタグ・版
  import Badge from './Badge.svelte';
  import { t } from '../lib/i18n.js';

  /** versions: 系列の版の形（例: 1.7.*）。あれば、合うタグ・版を分けて見せる（設定の誤りに気づきやすくする） */
  let { r, versions = '' } = $props();
  const globRe = (g) => new RegExp('^' + g.split('*').map((x) => x.replace(/[.+?^${}()|[\]\\]/g, '\\$&')).join('.*') + '$');
  const art = $derived(r.artifact);
  const names = $derived(art?.tag_names ?? art?.version_names ?? []);
  const matched = $derived.by(() => {
    if (!versions) return null;
    const re = globRe(versions);
    return names.filter((n) => re.test(n));
  });
  const credTone = { ok: 'ok', unused: 'muted', error: 'bad' };
  const isTags = $derived(art?.tags !== undefined || !!art?.repository);
</script>

<div class="probe small">
  {#if r.credential}
    <div><Badge tone={credTone[r.credential.state] ?? 'muted'}>{t('資格情報')}</Badge> {r.credential.message}</div>
  {/if}
  {#if r.message}<div class="muted">{r.message}</div>{/if}
  {#if art}
    {#if art.ok}
      <div>
        <Badge tone="ok">{isTags ? t('タグ') : t('版')}</Badge>
        {isTags ? t('読めました: タグ {n} 個', { n: art.tags }) : t('読めました: 版 {n} 個', { n: art.versions })}
        {#if art.release}<span class="muted">（release {art.release}）</span>{/if}<!-- i18n-ignore -->
      </div>
      {#if matched}
        <div>
          {t('系列の版の形')} <span class="mono">{versions}</span> {t('に合うもの:')} <b>{t('{n} 個', { n: matched.length })}</b>
          {#if !matched.length}<span class="bad-text">{t('（合うものがありません。版の形か、置き場の設定を見直してください）')}</span>{/if}
        </div>
        {#if matched.length}<div class="mono selectable">{matched.slice(-12).join(', ')}{matched.length > 12 ? t('（新しい方の 12 個）') : ''}</div>{/if}
        <details><summary class="muted">{t('すべて（{n} 個）', { n: names.length })}</summary><div class="mono muted selectable">{names.join(', ')}</div></details>
      {:else}
        <div class="mono muted selectable">{names.slice(0, 12).join(', ')}{names.length > 12 ? ' …' : ''}</div>
      {/if}
    {:else}
      <div><Badge tone="bad">{isTags ? t('タグ') : t('版')}</Badge> {t('読めません')} <span class="selectable">{art.error}</span></div>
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
