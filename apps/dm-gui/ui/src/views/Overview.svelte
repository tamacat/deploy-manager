<script>
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import SeverityBar from '../components/SeverityBar.svelte';
  import { stateLabel, stateTone, time } from '../lib/format.js';
  import { act, call, go, ui } from '../lib/state.svelte.js';

  let { project } = $props();
  // スキャン中の対象（'' は全システム、null はしていない）
  let scanning = $state(null);
  let started = $state(0);
  let now = $state(0);
  $effect(() => {
    if (scanning === null) return;
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });
  const elapsed = $derived(Math.max(0, Math.round((now - started) / 1000)));

  async function load() {
    const [summary, apps, changes, validation, ledger] = await Promise.all([
      call('finding.summary'),
      call('system.list'),
      call('change.list'),
      call('project.validate'),
      call('ledger.verify').catch((e) => ({ error: e.message })),
    ]);
    const s = summary.find((x) => x.project === ui.project) ?? { systems: [] };
    return { summary: s, systems: apps, changes, validation, ledger };
  }

  async function scan(system = '') {
    scanning = system;
    started = now = Date.now();
    try {
      await act(system ? `${system} のスキャン` : 'スキャン', 'scan.run', system ? { system } : {});
    } catch {
      /* 通知済み */
    } finally {
      scanning = null;
    }
  }

  const open = (c) => c.state !== 'verified' && c.state !== 'closed' && c.state !== 'rejected';
</script>

<div class="stack">
  <header class="row spread">
    <div>
      <h1>{project?.name ?? ui.project}</h1>
      <div class="muted small">{project?.environments?.join(' → ')}</div>
    </div>
    <button class="primary" disabled={scanning !== null} onclick={() => scan()} title="software-update-checker-cli で全システムをスキャンする（システムの数だけ時間がかかります）">
      {scanning === '' ? 'スキャン中…' : 'すべてスキャン'}
    </button>
  </header>
  {#if scanning !== null}
    <div class="card"><div class="body small">
      <b>スキャン中（{scanning || 'すべてのシステム'}）</b> · 経過 {elapsed < 60 ? `${elapsed} 秒` : `${Math.floor(elapsed / 60)} 分 ${elapsed % 60} 秒`}
      <div class="muted">リポジトリを取得し、software-update-checker で依存と脆弱性を調べています。リポジトリの数と大きさによって数分かかります。終わると下の数が変わります。</div>
    </div></div>
  {/if}

  <Loader {load} deps={[ui.project, ui.tick]}>
    {#snippet children(d)}
      {#if !d.validation.ok}
        <div class="card warn">
          <div class="body">
            <strong>管理リポジトリの定義に問題があります</strong>（エラー {d.validation.errors} / 警告 {d.validation.warnings}）
            <ul>
              {#each d.validation.issues as i, n (n)}
                <li class="small"><Badge tone={i.level === 'error' ? 'bad' : 'warn'}>{i.level === 'error' ? 'エラー' : '警告'}</Badge> <code>{i.location}</code> {i.message}</li>
              {/each}
            </ul>
          </div>
        </div>
      {/if}

      <section class="apps">
        {#each d.systems as a (a.id)}
          {@const s = d.summary.systems.find((x) => x.system === a.id)}
          {@const cs = d.changes.filter((c) => c.system === a.id && open(c))}
          {@const lg = Array.isArray(d.ledger) ? d.ledger.find((l) => l.system === a.id) : null}
          <article class="card app">
            <header>
              <div class="grow">
                <h2>{a.name}</h2>
                <div class="muted small">{a.id} · {a.envs.join(' → ')}</div>
              </div>
              {#if s?.kev}<Badge tone="bad" title="CISA KEV（悪用が確認された脆弱性）">KEV {s.kev}</Badge>{/if}
            </header>
            <div class="body stack">
              {#if s?.scanned_at}
                <div>
                  <div class="row spread small muted">
                    <span>Finding {s.findings} 件</span><span>スキャン {time(s.scanned_at)}</span>
                  </div>
                  <div style="margin-top:6px"><SeverityBar counts={s.by_severity} /></div>
                  {#if s.top}<div class="top small ellipsis" title={s.top}>最優先: {s.top}</div>{/if}
                </div>
              {:else}
                <div class="muted small">まだスキャンしていません</div>
              {/if}
              <div class="row wrap">
                <button class="small" disabled={scanning !== null} onclick={() => scan(a.id)} title="このシステムのリポジトリだけスキャンする">
                  {scanning === a.id || scanning === '' ? 'スキャン中…' : 'スキャン'}
                </button>
                <button class="small" onclick={() => go('findings', { system: a.id })}>Finding を見る</button>
                <button class="small" onclick={() => go('changes', { system: a.id })}>変更 {cs.length ? `（進行中 ${cs.length}）` : ''}</button>
                {#if lg}
                  <span class="grow"></span>
                  <Badge tone={lg.ok ? 'ok' : 'bad'} title="台帳のハッシュチェーン">台帳 {lg.ok ? '正常' : '不整合'} · {lg.entries}</Badge>
                {/if}
              </div>
            </div>
          </article>
        {/each}
      </section>

      <section class="card">
        <header><h2>進行中の変更</h2></header>
        <div class="flush">
          {#if d.changes.filter(open).length}
            <table>
              <thead><tr><th>ChangeRequest</th><th>システム</th><th>題名</th><th>状態</th><th>反映済み</th><th>作成</th></tr></thead>
              <tbody>
                {#each d.changes.filter(open) as c (c.change)}
                  <tr class="clickable" onclick={() => go('change', { app: c.system, change: c.change })}>
                    <td class="mono">{c.change}</td>
                    <td>{c.system}</td>
                    <td>{c.title}</td>
                    <td><Badge tone={stateTone[c.state]}>{stateLabel[c.state]}</Badge></td>
                    <td class="small">{c.published.join(', ') || '—'}</td>
                    <td class="small muted">{time(c.created_at)}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <div class="empty">進行中の変更はありません</div>
          {/if}
        </div>
      </section>
    {/snippet}
  </Loader>
</div>

<style>
  .apps {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(340px, 1fr));
    gap: 16px;
  }
  .app h2 {
    font-size: 15px;
  }
  .top {
    margin-top: 8px;
    color: var(--fg-2);
  }
  .warn {
    border-left: 4px solid var(--warn);
  }
  .warn ul {
    margin: 6px 0 0;
    padding-left: 18px;
  }
</style>
