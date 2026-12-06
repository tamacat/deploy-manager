<script>
  import Badge from '../components/Badge.svelte';
  import { t } from '../lib/i18n.js';
  import Loader from '../components/Loader.svelte';
  import { statusLabel } from '../lib/format.js';
  import { call, ui } from '../lib/state.svelte.js';

  let apps = $state([]);
  let app = $state('');
  let from = $state('');
  let to = $state('');
  let view = $state('normalized');
  let hideSame = $state(true);

  call('system.list').then((list) => {
    apps = list;
    pick(list[0]?.id ?? '');
  });

  function pick(id) {
    app = id;
    const envs = apps.find((a) => a.id === id)?.envs ?? [];
    from = envs.at(-2) ?? envs[0] ?? '';
    to = envs.at(-1) ?? '';
  }

  const envs = $derived(apps.find((a) => a.id === app)?.envs ?? []);
  const load = () => call('diff.env', { system: app, from, to, view });
  const tone = { added: 'ok', removed: 'bad', changed: 'warn', same: 'muted' };
</script>

<div class="stack">
  <header class="row spread wrap">
    <h1>{t('環境差分')}</h1>
    <div class="row wrap">
      <select value={app} onchange={(e) => pick(e.currentTarget.value)} aria-label={t('システム')}>
        {#each apps as a (a.id)}<option value={a.id}>{a.name}</option>{/each}
      </select>
      <select bind:value={from} aria-label={t('比較元')}>
        {#each envs as e (e)}<option value={e}>{e}</option>{/each}
      </select>
      <span class="muted">→</span>
      <select bind:value={to} aria-label={t('比較先')}>
        {#each envs as e (e)}<option value={e}>{e}</option>{/each}
      </select>
      <select bind:value={view} aria-label={t('ビュー')}>
        <option value="normalized">{t('正規化（環境依存・シークレットを除く）')}</option>
        <option value="raw">{t('素の差分')}</option>
      </select>
      <label class="row small"><input type="checkbox" bind:checked={hideSame} /> {t('同じ値を隠す')}</label>
    </div>
  </header>

  {#if app && from && to}
    <section class="card">
      <Loader {load} deps={[ui.project, ui.tick, app, from, to, view]}>
        {#snippet children(d)}
          {@const rows = hideSame ? d.entries.filter((e) => e.status !== 'same') : d.entries}
          <div class="meta small muted">
            {d.from} → {d.to} · {t('差分 {n} 件', { n: d.entries.filter((e) => e.status !== 'same').length })}
            {#if d.excluded}· {t('除外 {n} 件（環境依存・シークレット）', { n: d.excluded })}{/if}
          </div>
          {#each d.warnings as w, i (i)}
            <div class="warning small">⚠ {w}</div>
          {/each}
          <div class="flush">
            {#if rows.length}
              <table>
                <thead><tr><th>{t('ファイル')}</th><th>{t('キー')}</th><th>{t('状態')}</th><th>{d.from}</th><th>{d.to}</th></tr></thead>
                <tbody>
                  {#each rows as e, i (i)}
                    <tr>
                      <td class="mono small">{e.file}</td>
                      <td class="mono">{e.key ?? '—'}{#if e.class && e.class !== 'normal'} <Badge>{e.class}</Badge>{/if}</td>
                      <td><Badge tone={tone[e.status]}>{statusLabel[e.status] ?? e.status}</Badge></td>
                      <td class="mono small val selectable">{e.from ?? '—'}</td>
                      <td class="mono small val selectable">{e.to ?? '—'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('差分はありません')}</div>
            {/if}
          </div>
        {/snippet}
      </Loader>
    </section>
  {/if}
</div>

<style>
  .meta {
    padding: 10px 16px;
    border-bottom: 1px solid var(--border);
  }
  .warning {
    padding: 8px 16px;
    background: var(--warn-bg);
    color: var(--warn);
    border-bottom: 1px solid var(--border);
  }
  .val {
    max-width: 360px;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
</style>
