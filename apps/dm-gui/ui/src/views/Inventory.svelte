<script>
  // 状態: システム × 系列ごとの HEAD・リリース・CI・PR・成果物・指摘（inventory.show と inventory.check）
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import SeverityFilter from '../components/SeverityFilter.svelte';
  import { t } from '../lib/i18n.js';
  import { short, time } from '../lib/format.js';
  import {
    ago,
    artifactText,
    artifactTone,
    ciLabel,
    ciTone,
    countBy,
    day,
    groupFindings,
    key,
    lineStatusLabel,
    lineStatusTone,
    remoteDiffs,
    severityText,
    severityTone,
  } from '../lib/inventory.js';
  import { act, call, go, ui } from '../lib/state.svelte.js';

  let app = $state('');
  let status = $state('');
  // 深刻度: その深刻度の指摘がある系列だけ（'' はすべて）
  let severity = $state('');
  let collecting = $state(false);
  let started = $state(0);
  let now = $state(Date.now());

  async function load() {
    let inv;
    try {
      inv = await call('inventory.show');
    } catch (e) {
      if (e.kind === 'not_found') return { inv: null };
      throw e;
    }
    const check = await call('inventory.check').catch(() => null);
    return { inv, check, groups: groupFindings(check) };
  }

  async function collect() {
    collecting = true;
    started = Date.now();
    const timer = setInterval(() => (now = Date.now()), 1000);
    try {
      await act(t('状態の収集'), 'inventory.collect', app ? { system: app } : {});
    } catch {
      /* 通知済み */
    } finally {
      clearInterval(timer);
      collecting = false;
    }
  }

  /** システム・系列の状態で絞った系列（深刻度の前。深刻度の数に使う） */
  function scoped(d) {
    return (d.inv.lines ?? []).filter((l) => {
      if (app && l.system !== app) return false;
      if (status === 'live' && !['active', 'maintained'].includes(l.status)) return false;
      if (status && status !== 'live' && l.status !== status) return false;
      return true;
    });
  }
  const has = (d, l, s) => (d.groups.lines.get(key(l.system, l.line)) ?? []).some((f) => f.severity === s);

  /** 同じ値・同じ色の成果物をまとめる（zabbix の 4 つのイメージが同じタグを持つなど） */
  function artifactGroups(list, fs) {
    const out = [];
    for (const a of list ?? []) {
      const text = artifactText(a);
      const tone = artifactTone(a, fs);
      const g = out.find((x) => x.text === text && x.tone === tone);
      const name = a.repository ?? a.coordinates;
      if (g) {
        g.ids.push(a.id);
        g.title += `
${name}`;
      } else out.push({ text, tone, ids: [a.id], title: name });
    }
    return out;
  }

  const apps = (d) => [...new Set((d.inv?.lines ?? []).map((l) => l.system))];
  const repoBranches = (r) => {
    const b = r.branches ?? [];
    return {
      total: b.length,
      bot: b.filter((x) => x.kind === 'bot').length,
      stale: b.filter((x) => x.stale && x.kind !== 'line' && x.kind !== 'default').length,
    };
  };
</script>

<div class="stack">
  <Loader {load} deps={[ui.project, ui.tick]}>
    {#snippet children(d)}
      <header class="row spread wrap">
        <div>
          <h1>{t('状態')}</h1>
          <div class="muted small">
            {#if d.inv}
              {t('{time} に収集（{ago}）· 系列 {lines} · リポジトリ {repos}', { time: time(d.inv.collected_at), ago: ago(d.inv.collected_at, now), lines: d.inv.lines?.length ?? 0, repos: d.inv.repos?.length ?? 0 })}
            {:else}
              {t('まだ収集していません')}
            {/if}
          </div>
        </div>
        <div class="row wrap">
          <button class="primary" disabled={collecting} onclick={collect}
            title={t('git の fetch と、GitHub・レジストリ・Maven の読み取り（書き込みはしません）')}>
            {collecting ? t('収集中… {n} 秒', { n: Math.round((now - started) / 1000) }) : app ? t('{name} を収集', { name: app }) : t('収集')}
          </button>
        </div>
      </header>

      {#if !d.inv}
        <div class="card">
          <div class="empty">
            <p>{t('リポジトリ・系列・成果物の状態をまだ集めていません。')}</p>
            <p class="small">{t('「収集」で、管理しているリポジトリを fetch し、PR・CI・レジストリ・Maven を読み取ります。初回は clone のため数分かかります。')}</p>
          </div>
        </div>
      {:else}
        {@const inScope = scoped(d)}
        <div class="filters">
          <select bind:value={app} aria-label={t('システム')}>
            <option value="">{t('すべてのシステム')}</option>
            {#each apps(d) as a (a)}<option value={a}>{a}</option>{/each}
          </select>
          <select bind:value={status} aria-label={t('系列の状態')}>
            <option value="">{t('すべての状態')}</option>
            <option value="live">{t('現行・保守')}</option>
            {#each Object.entries(lineStatusLabel) as [k, v] (k)}<option value={k}>{v}</option>{/each}
          </select>
          {#if d.check}
            <SeverityFilter
              bind:value={severity}
              total={inScope.length}
              levels={['error', 'warning', 'info'].map((s) => ({ id: s, label: severityText[s], tone: severityTone[s], count: inScope.filter((l) => has(d, l, s)).length }))} />
          {/if}
        </div>

        {@const rows = inScope.filter((l) => !severity || has(d, l, severity))}
        <section class="card">
          <div class="flush">
            {#if rows.length}
              <table class="lines">
                <thead>
                  <tr><th>{t('システム')}</th><th>{t('系列')}</th><th>{t('指摘')}</th><th>HEAD</th><th>{t('最新リリース')}</th><th>CI</th><th>PR</th><th>{t('成果物')}</th></tr>
                </thead>
                <tbody>
                  {#each rows as l, i (key(l.system, l.line))}
                    {@const fs = d.groups.lines.get(key(l.system, l.line)) ?? []}
                    {@const c = countBy(fs)}
                    {@const first = i === 0 || rows[i - 1].system !== l.system}
                    {@const prs = l.pull_requests ?? []}
                    <tr class="clickable" class:group={first && i > 0} onclick={() => go('line', { app: l.system, line: l.line })}>
                      <td class="app">{first ? l.system : ''}</td>
                      <td class="nowrap">
                        <strong>{l.line}</strong>
                        <Badge tone={lineStatusTone[l.status]}>{lineStatusLabel[l.status] ?? l.status}</Badge>
                        <div class="mono small muted">{l.repo}@{l.branch ?? '—'}</div>
                      </td>
                      <td>
                        <div class="issues">
                          {#each ['error', 'warning', 'info'] as s (s)}
                            {#if c[s]}<Badge tone={severityTone[s]} title={fs.filter((f) => f.severity === s).map((f) => f.message).join('\n')}>{severityText[s]} {c[s]}</Badge>{/if}
                          {/each}
                          {#if !fs.length}<span class="muted">—</span>{/if}
                        </div>
                      </td>
                      <td class="head">
                        {#if l.head}
                          <div class="small"><span class="mono">{short(l.head.commit).slice(0, 8)}</span> <span class="muted">{day(l.head.date)}</span></div>
                          <div class="small ellipsis subject" title={l.head.subject}>{l.head.subject}</div>
                          {#each remoteDiffs(l) as r (r.text)}<Badge tone={r.tone}>{r.text}</Badge>{/each}
                        {:else}
                          <span class="small" style="color: var(--bad)">{l.errors?.[0] ?? '—'}</span>
                        {/if}
                      </td>
                      <td class="nowrap">
                        {#if l.release}
                          <div class="mono small">{l.release.tag}</div>
                          {#if l.release.commits_since > 0}<Badge tone="warn" title={t('リリースのタグの後のコミット')}>{t('未リリース {n}', { n: l.release.commits_since })}</Badge>
                          {:else}<span class="muted small">{day(l.release.date)}</span>{/if}
                        {:else if 'release' in l}
                          <span class="muted small">{t('なし')}</span>
                        {:else}
                          <span class="muted small" title={t('系列に release_tag が無い（ブランチから成果物を作る）')}>—</span>
                        {/if}
                      </td>
                      <td>{#if l.ci}<Badge tone={ciTone[l.ci.state]} title={l.ci.failed?.join(', ')}>{ciLabel[l.ci.state] ?? l.ci.state}</Badge>{:else}<span class="muted">—</span>{/if}</td>
                      <td class="nowrap small">
                        {#if prs.length}
                          {prs.length}
                          {#if prs.some((p) => p.bot)}<span class="muted">{t('（ボット {n}）', { n: prs.filter((p) => p.bot).length })}</span>{/if}
                          {#if prs.some((p) => p.ci?.state === 'failure')}<Badge tone="bad">{t('CI 失敗')}</Badge>{/if}
                        {:else}<span class="muted">—</span>{/if}
                      </td>
                      <td class="arts">
                        {#each artifactGroups(l.artifacts, fs) as g (g.ids.join())}
                          <div class="art {g.tone}" title={g.title}>
                            <span class="mono">{g.text}</span> <span class="muted">{g.ids.join(', ')}</span>
                          </div>
                        {/each}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('条件に合う系列はありません')}</div>
            {/if}
          </div>
        </section>

        <section class="card">
          <header><h2>{t('リポジトリ')}</h2><span class="muted small">{t('ブランチ・タグ・系列以外への PR')}</span></header>
          <div class="flush">
            <table>
              <thead>
                <tr><th>{t('システム')}</th><th>{t('リポジトリ')}</th><th>{t('既定のブランチ')}</th><th class="num">{t('ブランチ')}</th><th class="num">{t('ボット')}</th><th class="num">{t('放置（90 日）')}</th><th class="num">{t('タグ')}</th><th class="num">{t('系列以外への PR')}</th><th>{t('指摘')}</th></tr>
              </thead>
              <tbody>
                {#each (d.inv.repos ?? []).filter((r) => !app || r.system === app) as r (key(r.system, r.repo))}
                  {@const b = repoBranches(r)}
                  {@const fs = d.groups.repos.get(key(r.system, r.repo)) ?? []}
                  <tr>
                    <td>{r.system}</td>
                    <td class="mono">{r.repo}</td>
                    <td class="mono small">{r.default_branch ?? '—'}</td>
                    <td class="num">{b.total}</td>
                    <td class="num">{b.bot || '—'}</td>
                    <td class="num">{#if b.stale}<span class="warn-text">{b.stale}</span>{:else}—{/if}</td>
                    <td class="num">{r.tags ?? '—'}</td>
                    <td class="num">{r.pull_requests?.length || '—'}</td>
                    <td class="small">
                      {#each r.errors ?? [] as e, n (n)}<div class="err ellipsis" title={e}>{e}</div>{/each}
                      {#if fs.some((f) => f.severity !== 'info')}<Badge tone="warn">{fs.filter((f) => f.severity !== 'info').length}</Badge>{/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>

        {#if d.inv.warnings?.length}
          <section class="card">
            <header><h2>{t('収集時の警告')}</h2></header>
            <div class="body small">
              {#each d.inv.warnings as w, n (n)}<div class="selectable">{w}</div>{/each}
            </div>
          </section>
        {/if}
      {/if}
    {/snippet}
  </Loader>
</div>

<style>
  .lines td {
    vertical-align: top;
  }
  .lines tr.group td {
    border-top: 2px solid var(--border-strong);
  }
  .app {
    font-weight: 650;
    white-space: nowrap;
  }
  .nowrap {
    white-space: nowrap;
  }
  .head {
    min-width: 180px;
    max-width: 260px;
  }
  .subject {
    color: var(--fg-2);
  }
  .arts {
    min-width: 180px;
  }
  .issues {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 3px;
  }
  .art {
    display: block;
    width: fit-content;
    max-width: 300px;
    margin: 0 0 3px;
    padding: 1px 8px;
    border-radius: 6px;
    font-size: 12px;
    border: 1px solid var(--border);
    border-left-width: 3px;
  }
  .art.ok {
    border-left-color: var(--ok);
  }
  .art.bad {
    border-left-color: var(--bad);
    background: var(--bad-bg);
  }
  .art.warn {
    border-left-color: var(--warn);
    background: var(--warn-bg);
  }
  .art.info {
    border-left-color: var(--info);
  }
  .art.muted {
    border-left-color: var(--border-strong);
  }
  .warn-text {
    color: var(--warn);
    font-weight: 600;
  }
  .err {
    color: var(--bad);
    max-width: 360px;
  }
  .empty p {
    margin: 4px 0;
  }
</style>
