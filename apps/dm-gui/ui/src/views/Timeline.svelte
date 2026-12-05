<script>
  // 変化: 保存したスナップショットの一覧と、2 つの差（inventory.history / inventory.diff）
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import { time } from '../lib/format.js';
  import { changeKindLabel, changeKindTone } from '../lib/inventory.js';
  import { call, go, ui } from '../lib/state.svelte.js';

  let from = $state('');
  let to = $state('');
  let kind = $state('');

  const loadHistory = () => call('inventory.history', { limit: 200 });

  function loadDiff() {
    const input = {};
    if (from) input.from = from;
    if (to) input.to = to;
    return call('inventory.diff', input).catch((e) => {
      if (e.kind === 'not_found') return null;
      throw e;
    });
  }

  const scopeText = (s) => {
    if (!s) return '—';
    const t = s.system ? (s.line ? `${s.system} / ${s.line}` : s.system) : '全体';
    return s.network === false ? `${t}（git のみ）` : t;
  };
  const place = (c) => (c.line != null ? `${c.system} / ${c.line}` : c.repo ? `${c.system}（${c.repo}）` : c.system);
  const groups = [
    ['', 'すべて'],
    ['release', 'リリース・成果物'],
    ['head', 'コミット・CI'],
    ['pr', 'PR'],
    ['branch', 'ブランチ・タグ'],
  ];
  const inGroup = (c, g) =>
    !g ||
    (g === 'release' && ['release', 'artifact', 'moving_tag', 'upstream'].includes(c.kind)) ||
    (g === 'head' && ['head', 'ci'].includes(c.kind)) ||
    (g === 'pr' && c.kind.startsWith('pr_')) ||
    (g === 'branch' && ['branches_added', 'branches_removed', 'tags', 'line_added', 'line_removed'].includes(c.kind));
</script>

<div class="stack">
  <header>
    <h1>変化</h1>
    <div class="muted small">収集するたびに保存した状態（スナップショット）を比べ、リリース・成果物・コミット・PR・ブランチの変化を並べます</div>
  </header>

  <Loader load={loadHistory} deps={[ui.project, ui.tick]}>
    {#snippet children(hist)}
      {#if hist.length < 2}
        <div class="card">
          <div class="empty">比べるには 2 回以上収集してください（保存したスナップショット: {hist.length}）</div>
        </div>
      {:else}
        <div class="row wrap">
          <label class="field">比べる元
            <select bind:value={from}>
              <option value="">「先」の 1 つ前</option>
              {#each hist as h (h.snapshot)}<option value={h.snapshot}>{time(h.collected_at)}（{scopeText(h.scope)}）</option>{/each}
            </select>
          </label>
          <span class="arrow">→</span>
          <label class="field">比べる先
            <select bind:value={to}>
              <option value="">最新</option>
              {#each hist as h (h.snapshot)}<option value={h.snapshot}>{time(h.collected_at)}（{scopeText(h.scope)}）</option>{/each}
            </select>
          </label>
          <label class="field">種類
            <select bind:value={kind}>
              {#each groups as [g, label] (g)}<option value={g}>{label}</option>{/each}
            </select>
          </label>
        </div>

        <Loader load={loadDiff} deps={[from, to, ui.tick]}>
          {#snippet children(d)}
            {#if !d}
              <div class="card"><div class="empty">選んだスナップショットより前のものがありません</div></div>
            {:else}
              {@const cs = d.changes.filter((c) => inGroup(c, kind))}
              <section class="card">
                <header>
                  <h2>{time(d.from.collected_at)} → {time(d.to.collected_at)}</h2>
                  <span class="muted small">{cs.length} 件</span>
                </header>
                <div class="flush">
                  {#if cs.length}
                    <table>
                      <thead><tr><th>場所</th><th>種類</th><th>変化</th></tr></thead>
                      <tbody>
                        {#each cs as c, n (n)}
                          {@const first = n === 0 || place(cs[n - 1]) !== place(c)}
                          <tr class:clickable={c.line != null} class:group={first && n > 0}
                            onclick={() => c.line != null && go('line', { app: c.system, line: c.line })}>
                            <td class="nowrap small">{first ? place(c) : ''}</td>
                            <td class="nowrap"><Badge tone={changeKindTone[c.kind] ?? 'muted'}>{changeKindLabel[c.kind] ?? c.kind}</Badge></td>
                            <td class="selectable">{c.message}</td>
                          </tr>
                        {/each}
                      </tbody>
                    </table>
                  {:else}
                    <div class="empty">変化はありません</div>
                  {/if}
                </div>
              </section>
            {/if}
          {/snippet}
        </Loader>

        <section class="card">
          <header><h2>保存したスナップショット</h2></header>
          <div class="flush">
            <table>
              <thead><tr><th>日時</th><th>集めた範囲</th><th class="num">系列</th><th class="num">リポジトリ</th><th>名前</th></tr></thead>
              <tbody>
                {#each hist as h (h.snapshot)}
                  <tr>
                    <td>{time(h.collected_at)}</td>
                    <td class="small">{scopeText(h.scope)}</td>
                    <td class="num">{h.lines ?? '—'}</td>
                    <td class="num">{h.repos ?? '—'}</td>
                    <td class="mono small muted">{h.snapshot}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>
      {/if}
    {/snippet}
  </Loader>
</div>

<style>
  .arrow {
    align-self: flex-end;
    padding-bottom: 6px;
    color: var(--fg-3);
  }
  .nowrap {
    white-space: nowrap;
  }
  tr.group td {
    border-top: 2px solid var(--border-strong);
  }
</style>
