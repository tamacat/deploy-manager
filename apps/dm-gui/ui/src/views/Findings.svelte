<script>
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import { kindLabel, severityLabel, time } from '../lib/format.js';
  import { call, ui } from '../lib/state.svelte.js';

  let app = $state(ui.filter?.system ?? '');
  // 系列の画面から来たときは、その系列だけ（「すべて」に戻せる）
  let line = $state(ui.filter?.line ?? '');
  let kind = $state('');
  let minSeverity = $state('');
  let selected = $state(null);

  const apps = call('system.list').catch(() => []);

  function load() {
    const input = { limit: 500 };
    if (app) input.system = app;
    if (app && line) input.line = line;
    if (kind) input.kind = kind;
    if (minSeverity) input.min_severity = minSeverity;
    return call('finding.list', input);
  }

  function detail(id) {
    return call('finding.show', { id });
  }
</script>

<div class="stack">
  <header class="row spread wrap">
    <h1>Finding</h1>
    <div class="row wrap">
      {#await apps then list}
        <select bind:value={app} aria-label="システム">
          <option value="">すべてのシステム</option>
          {#each list as a (a.id)}<option value={a.id}>{a.name}</option>{/each}
        </select>
      {/await}
      {#if line}<button class="small" title="系列の絞り込みを外す" onclick={() => (line = '')}>系列 {line} ×</button>{/if}
      <select bind:value={kind} aria-label="種類">
        <option value="">すべての種類</option>
        {#each Object.entries(kindLabel) as [k, l] (k)}<option value={k}>{l}</option>{/each}
      </select>
      <select bind:value={minSeverity} aria-label="深刻度">
        <option value="">すべての深刻度</option>
        {#each ['critical', 'high', 'medium', 'low'] as s (s)}<option value={s}>{severityLabel[s]}以上</option>{/each}
      </select>
    </div>
  </header>

  <div class="split" class:open={selected}>
    <section class="card list">
      <Loader {load} deps={[ui.project, ui.tick, app, line, kind, minSeverity]}>
        {#snippet children(d)}
          <div class="meta small muted">
            {d.shown} / {d.total} 件
            {#if d.not_scanned?.length}· 未スキャン: {d.not_scanned.join(', ')}{/if}
            {#each d.scanned ?? [] as s (s.system)}
              {#each s.errors ?? [] as e, i (i)}<div class="scan-error">{s.system}: {e}</div>{/each}
            {/each}
          </div>
          <div class="flush">
            {#if d.findings.length}
              <table>
                <thead>
                  <tr><th>深刻度</th><th>種類</th><th>コンポーネント</th><th>現在 → 修正</th><th>内容</th><th class="num">EPSS</th><th>システム</th></tr>
                </thead>
                <tbody>
                  {#each d.findings as f (f.id)}
                    <tr class="clickable" class:selected={selected === f.id} onclick={() => (selected = f.id)}>
                      <td class="nowrap">
                        <Badge tone="sev-{f.severity}">{severityLabel[f.severity] ?? f.severity}</Badge>
                        {#if f.kev}<Badge tone="bad" title="CISA KEV">KEV</Badge>{/if}
                      </td>
                      <td class="small nowrap">{kindLabel[f.kind] ?? f.kind}</td>
                      <td class="mono comp">{f.component}</td>
                      <td class="mono small nowrap">{f.version ?? '—'} → <span class="fix">{f.fix ?? '—'}</span></td>
                      <td class="title">{f.title}</td>
                      <td class="num small">{f.epss != null ? (f.epss * 100).toFixed(1) + '%' : '—'}</td>
                      <td class="small nowrap">{f.system}/{f.repo}{#if f.line && f.line !== f.repo}<span class="muted"> · {f.line}</span>{/if}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">条件に合う Finding はありません</div>
            {/if}
          </div>
        {/snippet}
      </Loader>
    </section>

    {#if selected}
      <aside class="card detail">
        <header>
          <h2 class="mono small">{selected}</h2>
          <button class="ghost small" aria-label="閉じる" onclick={() => (selected = null)}>×</button>
        </header>
        <Loader load={() => detail(selected)} deps={[selected]}>
          {#snippet children(f)}
            <div class="body stack">
              <div class="selectable">{f.title}</div>
              <dl class="props">
                <dt>深刻度</dt><dd><Badge tone="sev-{f.severity}">{severityLabel[f.severity]}</Badge></dd>
                <dt>コンポーネント</dt><dd class="mono selectable">{f.component.purl ?? f.component.name}</dd>
                <dt>直接の依存</dt><dd>{f.component.direct ? 'はい' : 'いいえ（推移的）'}</dd>
                <dt>検出元</dt><dd class="mono">{f.repo}/{f.source}</dd>
                <dt>修正版</dt><dd class="mono">{f.fix?.minimum ?? '—'}{#if f.fix?.in_series}（同系列 {f.fix.in_series}）{/if}</dd>
                {#if f.vulnerability}
                  {@const v = f.vulnerability}
                  <dt>ID</dt><dd class="mono selectable">{v.id}{#if v.aliases?.length} / {v.aliases.join(', ')}{/if}</dd>
                  <dt>CVSS</dt><dd>{v.cvss ?? '—'}</dd>
                  <dt>EPSS</dt><dd>{v.epss != null ? (v.epss * 100).toFixed(2) + '%' : '—'}</dd>
                  <dt>KEV</dt><dd>{v.kev ? '登録あり（悪用が確認済み）' : 'なし'}</dd>
                  <dt>修正された版</dt><dd class="mono small">{v.fixed_versions?.join(', ') || '—'}</dd>
                  <dt>参照</dt><dd class="mono small selectable" title="外部のページは開きません。必要ならコピーしてブラウザで開いてください">{v.url ?? '—'}</dd>
                {/if}
                <dt>検出</dt><dd class="small">{time(f.detected_at)}（{f.detected_by}）</dd>
              </dl>
              {#if f.vulnerability?.summary}<p class="selectable summary">{f.vulnerability.summary}</p>{/if}
            </div>
          {/snippet}
        </Loader>
      </aside>
    {/if}
  </div>
</div>

<style>
  .split {
    display: grid;
    grid-template-columns: 1fr;
    gap: 16px;
    align-items: start;
  }
  .split.open {
    grid-template-columns: minmax(0, 1fr) 380px;
  }
  .list .flush {
    max-height: calc(100vh - 190px);
  }
  .meta {
    padding: 10px 16px;
    border-bottom: 1px solid var(--border);
  }
  .scan-error {
    color: var(--warn);
  }
  .comp {
    min-width: 200px;
    overflow-wrap: anywhere;
  }
  .nowrap {
    white-space: nowrap;
  }
  .title {
    min-width: 240px;
  }
  .fix {
    color: var(--ok);
    font-weight: 600;
  }
  .detail {
    position: sticky;
    top: 0;
  }
  .summary {
    margin: 0;
    color: var(--fg-2);
  }
  @media (max-width: 1100px) {
    .split.open {
      grid-template-columns: 1fr;
    }
  }
</style>
