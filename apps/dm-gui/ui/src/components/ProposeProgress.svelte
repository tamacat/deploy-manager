<script>
  // 作成中の提案の進み具合（change.progress を数秒ごとに読む）。提案のダイアログで、待っている間に出す
  import { call } from '../lib/state.svelte.js';

  /** active: 提案を実行中か。system・line: どの提案を見るか */
  let { active = false, system = '', line = '' } = $props();

  let p = $state(null);
  let now = $state(Date.now());

  $effect(() => {
    if (!active) {
      p = null;
      return;
    }
    let stop = false;
    const tick = async () => {
      now = Date.now();
      try {
        const list = await call('change.progress');
        if (stop) return;
        p = list.find((x) => x.system === system && (!line || x.line === line)) ?? null;
      } catch {
        /* 読めなければ次に */
      }
    };
    tick();
    const t = setInterval(tick, 2000);
    return () => {
      stop = true;
      clearInterval(t);
    };
  });

  const elapsed = (start) => {
    const s = Math.max(0, Math.round((now - Date.parse(start)) / 1000));
    return s < 60 ? `${s} 秒` : `${Math.floor(s / 60)} 分 ${s % 60} 秒`;
  };
  const resultLabel = { GREEN: '通った', INCOMPATIBLE: '通らない', INFRA_FAILURE: '環境の失敗' };
  const name = (t) => t.split(':').pop();
</script>

{#if active}
  <div class="progress small">
    {#if !p}
      <div class="muted">提案を始めています…</div>
    {:else}
      <div class="row spread">
        <b>{p.stage === 'prepare' ? '作業コピーを用意しています（clone・checkout）' : '候補ごとにビルドとテストをしています'}</b>
        <span class="muted">経過 {elapsed(p.started_at)}</span>
      </div>
      {#if p.stage === 'validate'}
        {#if !p.candidates?.length}
          <div class="muted">更新の候補を探しています…</div>
        {:else}
          <div class="muted">候補 {p.candidates.length} 件のうち {p.done.length} 件を確かめました</div>
          <ul>
            {#each p.candidates as c (c)}
              {@const d = p.done.find((x) => x.target === c)}
              <li>
                <span class="mono">{name(c)}</span>
                {#if d}
                  <span class={d.commit ? 'ok-text' : 'bad-text'}>{d.current} → {d.candidate}: {resultLabel[d.validation] ?? d.validation}</span>
                {:else if p.done.length === p.candidates.indexOf(c)}
                  <span class="muted">確かめています…</span>
                {:else}
                  <span class="muted">待ち</span>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        {#if p.last_line}<div class="mono muted ellipsis" title={p.last_line}>{p.last_line}</div>{/if}
      {/if}
    {/if}
  </div>
{/if}

<style>
  .progress {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  ul {
    margin: 0;
    padding-left: 18px;
  }
  .ok-text {
    color: var(--ok);
  }
  .bad-text {
    color: var(--bad);
  }
</style>
