<script>
  import Badge from '../components/Badge.svelte';
  import { t } from '../lib/i18n.js';
  import Loader from '../components/Loader.svelte';
  import Modal from '../components/Modal.svelte';
  import ProposeProgress from '../components/ProposeProgress.svelte';
  import { STATES, actor, stateLabel, stateTone, time } from '../lib/format.js';
  import { act, call, go, notice, ui } from '../lib/state.svelte.js';

  let app = $state(ui.filter?.system ?? '');
  let st = $state('');
  let proposing = $state(false);
  let propose = $state({ app: '', line: '', title: '' });
  let running = $state(false);
  // 提案の対象: システムの系列（更新アダプタと JDK が決まっているものだけ選べる）
  let lines = $state([]);
  $effect(() => {
    const sys = propose.app;
    lines = [];
    if (!proposing || !sys) return;
    call('line.list', { system: sys })
      .then((v) => {
        if (propose.app !== sys) return;
        lines = (Array.isArray(v) ? v : (v.lines ?? [])).filter((l) => l.system === undefined || l.system === sys);
        const ok = lines.find((l) => l.updater && l.build_jdk);
        if (!propose.line || !lines.some((l) => l.id === propose.line)) propose.line = ok?.id ?? '';
      })
      .catch(() => (lines = []));
  });
  const chosen = $derived(lines.find((l) => l.id === propose.line));

  const apps = call('system.list').catch(() => []);

  function load() {
    const input = {};
    if (app) input.system = app;
    if (st) input.state = st;
    return call('change.list', input);
  }

  async function doPropose() {
    const input = { system: propose.app };
    if (propose.line) input.line = propose.line;
    if (propose.title.trim()) input.title = propose.title.trim();
    running = true;
    let v;
    try {
      v = await act(t('提案'), 'change.propose', input, { inDialog: true });
    } finally {
      running = false;
    }
    if (v?.created && v.change) go('change', { app: propose.app, change: v.change });
    else if (v?.message) notice('info', v.message, 0);
  }
</script>

<div class="stack">
  <header class="row spread wrap">
    <h1>{t('変更（ChangeRequest）')}</h1>
    <div class="row wrap">
      {#await apps then list}
        <select bind:value={app} aria-label={t('システム')}>
          <option value="">{t('すべてのシステム')}</option>
          {#each list as a (a.id)}<option value={a.id}>{a.name}</option>{/each}
        </select>
        <select bind:value={st} aria-label={t('状態')}>
          <option value="">{t('すべての状態')}</option>
          {#each STATES as s (s)}<option value={s}>{stateLabel[s]}</option>{/each}
        </select>
        <button
          class="primary"
          onclick={() => {
            propose = { app: app || list[0]?.id || '', line: '', title: '' };
            proposing = true;
          }}>{t('提案を作る')}</button>
      {/await}
    </div>
  </header>

  <section class="card">
    <Loader {load} deps={[ui.project, ui.tick, app, st]}>
      {#snippet children(list)}
        <div class="flush">
          {#if list.length}
            <table>
              <thead>
                <tr><th>ChangeRequest</th><th>{t('システム / リポジトリ')}</th><th>{t('題名')}</th><th>{t('状態')}</th><th>{t('反映済みの環境')}</th><th>{t('提案者')}</th><th>{t('作成')}</th></tr>
              </thead>
              <tbody>
                {#each list as c (c.change)}
                  <tr class="clickable" onclick={() => go('change', { app: c.system, change: c.change })}>
                    <td class="mono">{c.change}</td>
                    <td class="small">{c.system} / {c.repo}{#if c.line} <Badge tone="muted">{t('系列 {line}', { line: c.line })}</Badge>{/if}{#if c.adopted} <Badge tone="accent">PR #{c.adopted.id}</Badge>{/if}</td>
                    <td>{c.title}</td>
                    <td><Badge tone={stateTone[c.state]}>{stateLabel[c.state] ?? c.state}</Badge></td>
                    <td class="small">{c.published.join(' → ') || '—'}</td>
                    <td class="small">{actor(c.proposer)}</td>
                    <td class="small muted">{time(c.created_at)}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <div class="empty">{t('ChangeRequest はありません')}</div>
          {/if}
        </div>
      {/snippet}
    </Loader>
  </section>
</div>

<Modal bind:open={proposing} title={t('依存の更新を提案する')} confirmLabel={t('提案する')} canConfirm={!!propose.app && (!lines.length || !!(chosen?.updater && chosen?.build_jdk))} onconfirm={doPropose}>
  <p class="muted small" style="margin:0">
    {t('作業コピーを別の場所に clone して更新ツールを実行し、候補ごとにビルドとテストを行います。通った更新だけをコミットします。数分かかることがあります。元の作業コピーには書き込みません。')}
  </p>
  {#await apps then list}
    <label class="field">{t('システム')}
      <select bind:value={propose.app}>
        {#each list as a (a.id)}<option value={a.id}>{t('{name}（{id}）', { name: a.name, id: a.id })}</option>{/each}
      </select>
    </label>
  {/await}
  {#if lines.length}
    <label class="field">{t('系列（系列のブランチと JDK で提案します）')}
      <select bind:value={propose.line}>
        {#each lines as l (l.id)}
          <option value={l.id} disabled={!(l.updater && l.build_jdk)}>
            {t('{name}（{id}）', { name: l.id, id: `${l.repo}@${l.branch ?? t('既定')}${l.updater ? ` · JDK ${l.build_jdk ?? t('なし')}` : ` · ${t('更新アダプタなし')}`}` })}
          </option>
        {/each}
      </select>
    </label>
    {#if !lines.some((l) => l.updater && l.build_jdk)}
      <div class="small bad-text">{t('提案できる系列がありません（更新アダプタと JDK のある系列が要ります）。構成の画面で設定してください')}</div>
    {/if}
  {/if}
  <label class="field">{t('題名（省略可）')}
    <input bind:value={propose.title} placeholder={t('自動で付けます')} />
  </label>
  <ProposeProgress active={running} system={propose.app} line={propose.line} />
</Modal>

<style>
  .bad-text {
    color: var(--bad);
  }
</style>
