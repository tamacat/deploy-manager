<script>
  // Finding: スキャンの検出事項（優先度の順）。絞り込みは システム → 系列 → 種類 → 深刻度
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import SeverityFilter from '../components/SeverityFilter.svelte';
  import { t, tmap } from '../lib/i18n.js';
  import { kindLabel, scopeLabel, severityLabel, time } from '../lib/format.js';
  import { call, ui } from '../lib/state.svelte.js';

  let app = $state(ui.filter?.system ?? '');
  // 系列の画面から来たときは、その系列だけ（「すべて」に戻せる）
  let line = $state(ui.filter?.line ?? '');
  let kind = $state('');
  let severity = $state('');
  // 成果物に入る依存だけ（test・provided・dev などを除く）。既定で絞る
  let shippedOnly = $state(true);
  let notShipped = $state(0);
  let selected = $state(null);
  // 深刻度ごとの数（finding.list の counts。絞り込みの数に使う）
  let counts = $state(null);

  const apps = call('system.list').catch(() => []);

  function load() {
    const input = { limit: 500 };
    if (app) input.system = app;
    if (app && line) input.line = line;
    if (kind) input.kind = kind;
    if (severity) input.severity = severity;
    if (shippedOnly) input.shipped_only = true;
    return call('finding.list', input).then((r) => {
      counts = r.counts ?? null;
      notShipped = r.not_shipped ?? 0;
      return r;
    });
  }

  function detail(id) {
    return call('finding.show', { id });
  }
</script>

<div class="stack">
  <header>
    <h1>Finding</h1>
    <div class="muted small">{t('スキャンで見つかった依存の脆弱性・EOL・更新の候補。優先度の順（悪意あるパッケージ → KEV → 深刻度 → EPSS → EOL → 更新の候補）')}</div>
  </header>
  <div class="filters">
    {#await apps then list}
      <select bind:value={app} aria-label={t('システム')}>
        <option value="">{t('すべてのシステム')}</option>
        {#each list as a (a.id)}<option value={a.id}>{a.id}</option>{/each}
      </select>
    {/await}
    {#if line}<button class="small" title={t('系列の絞り込みを外す')} onclick={() => (line = '')}>{t('系列 {line}', { line })} ×</button>{/if}
    <select bind:value={kind} aria-label={t('種類')}>
      <option value="">{t('すべての種類')}</option>
      {#each Object.entries(kindLabel) as [k, l] (k)}<option value={k}>{l}</option>{/each}
    </select>
    <label class="row small shipped" title={t('test・provided・dev など、成果物に入らない範囲の依存を除きます')}>
      <input type="checkbox" bind:checked={shippedOnly} />
      {t('成果物に入る依存だけ')}{#if notShipped}<span class="muted">{shippedOnly ? t('（{n} 件を除外）', { n: notShipped }) : t('（入らないもの {n} 件を含む）', { n: notShipped })}</span>{/if}
    </label>
    <!-- 深刻度の数は、システム・系列・種類で絞った後の数（深刻度を選んでも変わらない） -->
    <SeverityFilter
      bind:value={severity}
      total={counts ? Object.values(counts).reduce((x, y) => x + y, 0) : 0}
      levels={['critical', 'high', 'medium', 'low', 'unknown', 'info']
        .filter((s) => s !== 'unknown' || counts?.unknown)
        .map((s) => ({ id: s, label: severityLabel[s] ?? t('不明'), tone: `sev-${s}`, count: counts?.[s] ?? 0 }))} />
  </div>

  <div class="split" class:open={selected}>
    <section class="card list">
      <Loader {load} deps={[ui.project, ui.tick, app, line, kind, severity, shippedOnly]}>
        {#snippet children(d)}
          <div class="meta small muted">
            {d.shown < d.total ? t('{total} 件のうち {shown} 件を表示', { total: d.total, shown: d.shown }) : t('{n} 件', { n: d.total })}
            {#if d.not_scanned?.length}· {t('未スキャン: {list}', { list: d.not_scanned.join(', ') })}{/if}
            {#each d.scanned ?? [] as s (s.system)}
              {#each s.errors ?? [] as e, i (i)}<div class="scan-error">{s.system}: {e}</div>{/each}
            {/each}
          </div>
          <div class="flush">
            {#if d.findings.length}
              <table>
                <thead>
                  <tr><th class="fit">{t('深刻度')}</th><th class="fit">{t('場所')}</th><th>{t('コンポーネント')}</th><th>{t('現在 → 修正')}</th><th>{t('内容')}</th><th class="num fit">EPSS</th></tr>
                </thead>
                <tbody>
                  {#each d.findings as f (f.id)}
                    <tr class="clickable" class:selected={selected === f.id} onclick={() => (selected = f.id)}>
                      <td class="fit">
                        <Badge tone="sev-{f.severity}">{severityLabel[f.severity] ?? f.severity}</Badge>
                        {#if f.kev}<Badge tone="bad" title="CISA KEV">KEV</Badge>{/if}
                      </td>
                      <td class="fit small">{f.line != null ? `${f.system} / ${f.line}` : t('{name}（{id}）', { name: f.system, id: f.repo })}</td>
                      <td class="mono comp">
                        {f.component}
                        {#if scopeLabel[f.scope]}<Badge tone="muted" title={t('依存の範囲: {scope}', { scope: f.scope })}>{scopeLabel[f.scope]}</Badge>{/if}
                        {#if f.optional}<Badge tone="muted" title={t('optional の依存（使う側には伝わりません）')}>optional</Badge>{/if}
                      </td>
                      <td class="mono small ver">{f.version ?? '—'} → <span class="fix">{f.fix ?? '—'}</span></td>
                      <td class="title"><span class="kind small muted">{kindLabel[f.kind] ?? f.kind}</span>{f.title}</td>
                      <td class="num small fit">{f.epss != null ? (f.epss * 100).toFixed(1) + '%' : '—'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('条件に合う Finding はありません')}</div>
            {/if}
          </div>
        {/snippet}
      </Loader>
    </section>

    {#if selected}
      <aside class="card detail">
        <header>
          <h2 class="mono small">{selected}</h2>
          <button class="ghost small" aria-label={t('閉じる')} onclick={() => (selected = null)}>×</button>
        </header>
        <Loader load={() => detail(selected)} deps={[selected]}>
          {#snippet children(f)}
            <div class="body stack">
              <div class="selectable">{f.title}</div>
              <dl class="props">
                <dt>{t('深刻度')}</dt><dd><Badge tone="sev-{f.severity}">{severityLabel[f.severity]}</Badge></dd>
                <dt>{t('コンポーネント')}</dt><dd class="mono selectable">{f.component.purl ?? f.component.name}</dd>
                <dt>{t('直接の依存')}</dt><dd>{f.component.direct ? t('はい') : t('いいえ（推移的）')}</dd>
                <dt>{t('依存の範囲')}</dt>
                <dd>
                  <span class="mono">{f.component.scope ?? '—'}</span>{#if f.component.optional} <Badge tone="muted">optional</Badge>{/if}
                  {#if scopeLabel[f.component.scope]}<div class="small muted">{t('成果物に入らない依存です（{label}）', { label: scopeLabel[f.component.scope] })}</div>
                  {:else if f.component.scope == null}<div class="small muted">{t('範囲を読めなかった結果です（スキャンし直すと分かります）')}</div>{/if}
                </dd>
                <dt>{t('検出元')}</dt><dd class="mono">{f.repo}/{f.source}</dd>
                <dt>{t('修正版')}</dt><dd class="mono">{f.fix?.minimum ?? '—'}{#if f.fix?.in_series}{t('（同系列 {version}）', { version: f.fix.in_series })}{/if}</dd>
                {#if f.vulnerability}
                  {@const v = f.vulnerability}
                  <dt>ID</dt><dd class="mono selectable">{v.id}{#if v.aliases?.length} / {v.aliases.join(', ')}{/if}</dd>
                  <dt>CVSS</dt><dd>{v.cvss ?? '—'}</dd>
                  <dt>EPSS</dt><dd>{v.epss != null ? (v.epss * 100).toFixed(2) + '%' : '—'}</dd>
                  <dt>KEV</dt><dd>{v.kev ? t('登録あり（悪用が確認済み）') : t('なし')}</dd>
                  <dt>{t('修正された版')}</dt><dd class="mono small">{v.fixed_versions?.join(', ') || '—'}</dd>
                  <dt>{t('参照')}</dt><dd class="mono small selectable" title={t('外部のページは開きません。必要ならコピーしてブラウザで開いてください')}>{v.url ?? '—'}</dd>
                {/if}
                <dt>{t('検出')}</dt><dd class="small">{t('{name}（{id}）', { name: time(f.detected_at), id: f.detected_by })}</dd>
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
    grid-template-columns: minmax(0, 1fr);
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
  .list th {
    white-space: nowrap;
  }
  .comp {
    min-width: 9ch;
    max-width: 220px;
    overflow-wrap: anywhere;
  }
  .title {
    min-width: 200px;
    overflow-wrap: anywhere;
  }
  /* Go の擬似版（v0.0.0-2023…-hash）のような長い版は折り返す */
  .ver {
    min-width: 14ch;
    max-width: 240px;
    overflow-wrap: anywhere;
  }
  .kind {
    margin-right: 6px;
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
