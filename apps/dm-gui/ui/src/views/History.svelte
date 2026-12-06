<script>
  import Badge from '../components/Badge.svelte';
  import { t } from '../lib/i18n.js';
  import Loader from '../components/Loader.svelte';
  import { short, time } from '../lib/format.js';
  import { act, call, ui } from '../lib/state.svelte.js';

  let apps = $state([]);
  let app = $state('');
  let repo = $state('');
  let rev = $state('');
  let syncing = $state(false);

  call('system.list').then((list) => {
    apps = list;
    pick(list[0]?.id ?? '');
  });

  function pick(id) {
    app = id;
    repo = apps.find((a) => a.id === id)?.repos[0]?.id ?? '';
  }

  const repos = $derived(apps.find((a) => a.id === app)?.repos ?? []);
  const loadLog = () => call('repo.log', { system: app, repo, limit: 100, ...(rev.trim() ? { rev: rev.trim() } : {}) });
  const loadLedger = () => Promise.all([call('ledger.verify'), call('audit.verify')]);

  async function sync() {
    syncing = true;
    try {
      await act(t('同期'), 'repo.sync', { system: app });
    } catch {
      /* 通知済み */
    } finally {
      syncing = false;
    }
  }
</script>

<div class="stack">
  <header class="row spread wrap">
    <h1>{t('履歴')}</h1>
    <div class="row wrap">
      <select value={app} onchange={(e) => pick(e.currentTarget.value)} aria-label={t('システム')}>
        {#each apps as a (a.id)}<option value={a.id}>{a.name}</option>{/each}
      </select>
      <select bind:value={repo} aria-label={t('リポジトリ')}>
        {#each repos as r (r.id)}<option value={r.id}>{r.role === 'deploy' ? t('{name}（{id}）', { name: r.id, id: t('デプロイ管理') }) : r.id}</option>{/each}
      </select>
      <input bind:value={rev} placeholder={t('ブランチ・タグ（既定 HEAD）')} aria-label="rev" size="22" />
      <button disabled={syncing || !app} onclick={sync} title={t('ツールが管理する clone を fetch / fast-forward する')}>
        {syncing ? t('同期中…') : t('リポジトリを同期')}
      </button>
    </div>
  </header>

  <div class="cols">
    <section class="card">
      <header><h2>{t('コミット')}</h2><span class="muted small mono">{app}/{repo}</span></header>
      {#if app && repo}
        <Loader load={loadLog} deps={[ui.project, ui.tick, app, repo, rev]}>
          {#snippet children(log)}
            <div class="flush">
              {#if log.length}
                <table>
                  <thead><tr><th>{t('コミット')}</th><th>{t('内容')}</th><th>{t('作成者')}</th><th>{t('日時')}</th></tr></thead>
                  <tbody>
                    {#each log as c (c.commit)}
                      <tr>
                        <td class="mono small selectable">{short(c.commit)}</td>
                        <td>{c.subject}</td>
                        <td class="small">{c.author}</td>
                        <td class="small muted">{time(c.date)}</td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              {:else}
                <div class="empty">{t('コミットはありません')}</div>
              {/if}
            </div>
          {/snippet}
        </Loader>
      {/if}
    </section>

    <section class="card">
      <header><h2>{t('台帳と監査ログ')}</h2></header>
      <Loader load={loadLedger} deps={[ui.project, ui.tick]}>
        {#snippet children([ledger, audit])}
          <div class="flush">
            <table>
              <thead><tr><th>{t('システム')}</th><th>{t('台帳')}</th><th class="num">{t('件数')}</th><th>{t('最後の記録')}</th></tr></thead>
              <tbody>
                {#each ledger as l (l.system)}
                  <tr>
                    <td>{l.system}</td>
                    <td><Badge tone={l.ok ? 'ok' : 'bad'}>{l.ok ? t('正常') : t('不整合')}</Badge></td>
                    <td class="num">{l.entries}</td>
                    <td class="small">
                      {#if l.last}<span class="mono">{l.last.change}</span> {l.last.op} → {l.last.result}<div class="muted">{time(l.last.at)}</div>{:else}—{/if}
                      {#if l.error}<div class="bad-text">{l.error}</div>{/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
          <div class="body small">
            {t('監査ログ:')} <Badge tone={audit.ok ? 'ok' : 'bad'}>{audit.ok ? t('ハッシュチェーン正常') : t('不整合')}</Badge>
            {t('{n} 件', { n: audit.records })}
            {#if audit.error}<div class="bad-text">{audit.error}</div>{/if}
          </div>
        {/snippet}
      </Loader>
    </section>
  </div>
</div>

<style>
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1.6fr) minmax(320px, 1fr);
    gap: 16px;
    align-items: start;
  }
  .cols .flush {
    max-height: calc(100vh - 200px);
  }
  .bad-text {
    color: var(--bad);
  }
  @media (max-width: 1100px) {
    .cols {
      grid-template-columns: 1fr;
    }
  }
</style>
