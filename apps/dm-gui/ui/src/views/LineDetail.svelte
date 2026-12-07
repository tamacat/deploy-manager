<script>
  // 系列の詳細: HEAD・リリース・成果物（紐づけ・動くタグ）・PR・指摘・前回からの変化
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import Modal from '../components/Modal.svelte';
  import ProposeProgress from '../components/ProposeProgress.svelte';
  import Tabs from '../components/Tabs.svelte';
  import { t, tmap } from '../lib/i18n.js';
  import { actor, scopeLabel, severityLabel, shortDigest, stateLabel, stateTone, time, vexLabel, vexTone } from '../lib/format.js';
  import {
    ciLabel,
    ciTone,
    changeKindLabel,
    changeKindTone,
    day,
    lineStatusLabel,
    lineStatusTone,
    severityText,
    severityTone,
  } from '../lib/inventory.js';
  import { act, call, go, notice, refresh, ui } from '../lib/state.svelte.js';

  let { app, line } = $props();
  let tab = $state('overview');
  let collecting = $state(false);
  let proposing = $state(false);
  // 提案の前に見せる系列の設定（更新アダプタ・JDK）
  let cfg = $state(null);
  $effect(() => {
    if (!proposing) return;
    cfg = null;
    call('line.list', { system: app })
      .then((ls) => (cfg = ls.find((x) => x.id === line) ?? { missing: true }))
      .catch((e) => (cfg = { error: e.message }));
  });
  let adopting = $state(null);

  async function load() {
    const [inv, check, diff, crs, scan, rel] = await Promise.all([
      call('inventory.show', { system: app, line }),
      call('inventory.check', { system: app, line }).catch(() => null),
      call('inventory.diff', { system: app, line }).catch(() => null),
      call('change.list', { system: app, line }).catch(() => []),
      call('finding.list', { system: app, line, limit: 500 }).catch(() => null),
      call('release.list', { system: app, line }).catch(() => null),
    ]);
    const l = inv.lines[0];
    const repo = (inv.repos ?? []).find((r) => r.repo === l.repo);
    const findings = (check?.findings ?? []).filter((f) => f.line === line);
    const link = (check?.links ?? []).find((x) => x.line === line);
    const changes = (diff?.changes ?? []).filter((c) => c.line === line || (c.line == null && c.repo === l.repo));
    // 取り込み済みの PR（進行中の ChangeRequest）
    const adopted = new Map(crs.filter((c) => c.adopted && !TERMINAL.includes(c.state)).map((c) => [c.adopted.id, c.change]));
    return { inv, l, repo, findings, link, diff, changes, crs, adopted, scan, releases: rel?.releases ?? [] };
  }

  async function collect() {
    collecting = true;
    try {
      await act(t('{target} の収集', { target: `${app}/${line}` }), 'inventory.collect', { system: app, line });
    } catch {
      /* 通知済み */
    } finally {
      collecting = false;
    }
  }

  const TERMINAL = ['verified', 'rejected', 'closed'];

  function opened(v) {
    if (v?.change) go('change', { app, change: v.change });
    if (v?.message && !v.created) notice('info', v.message, 0);
  }

  let running = $state(false);
  async function doPropose() {
    running = true;
    try {
      opened(await act(t('{target} の更新の提案', { target: `${app}/${line}` }), 'change.propose', { system: app, line }, { inDialog: true }));
    } finally {
      running = false;
    }
  }

  async function adopt(pr) {
    adopting = pr;
    try {
      opened(await act(t('PR #{n} の取り込み', { n: pr }), 'change.adopt', { system: app, line, pr }));
    } catch {
      /* 通知済み */
    } finally {
      adopting = null;
    }
  }

  // リリース: 系列のブランチにタグを打って push する（release.create）。先に dry_run で条件と push 先を見せる
  let releasing = $state(false);
  let relVersion = $state('');
  let relPlan = $state(null);
  let relChecking = $state(false);
  let lastRelease = $state(null);

  // 前のリリースの版からの候補: 最後が日付（20261204）なら今日の日付、ほかは最後の数字を 1 つ進める（1.7.0 → 1.7.1）
  function nextVersion(v) {
    const m = /^(.*?)(\d+)$/.exec(v ?? '');
    if (!m) return '';
    if (/^20\d{6}$/.test(m[2])) {
      const d = new Date();
      const today = `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}`;
      return today > m[2] ? `${m[1]}${today}` : '';
    }
    return `${m[1]}${Number(m[2]) + 1}`;
  }

  function openRelease(l) {
    lastRelease = l.release?.version ?? null;
    relVersion = nextVersion(lastRelease);
    relPlan = null;
    releasing = true;
  }

  let relSeq = 0;
  $effect(() => {
    if (!releasing) return;
    const version = relVersion.trim();
    const seq = ++relSeq;
    relPlan = null;
    if (!version) return;
    relChecking = true;
    const timer = setTimeout(() => {
      call('release.create', { system: app, line, version, dry_run: true })
        .then((v) => seq === relSeq && (relPlan = v))
        .catch((e) => seq === relSeq && (relPlan = { error: e.message }))
        .finally(() => seq === relSeq && (relChecking = false));
    }, 400);
    return () => clearTimeout(timer);
  });

  async function doRelease() {
    const version = relVersion.trim();
    await act(t('{target} のリリース {version}', { target: `${app}/${line}`, version }), 'release.create', { system: app, line, version }, { inDialog: true });
    tab = 'releases';
  }

  let verifying = $state(null);
  let verified = $state({});
  async function verifyRelease(r) {
    verifying = r.version;
    try {
      const v = await call('release.verify', { system: app, line, version: r.version });
      verified[r.version] = v;
      if (v.verified) notice('ok', t('{tag} の成果物がそろいました', { tag: r.tag }));
      else notice('info', t('{tag} の成果物はまだそろっていません', { tag: r.tag }));
      refresh();
    } catch (e) {
      notice('bad', e.message, 0);
    } finally {
      verifying = null;
    }
  }

  const basisText = tmap({ release_tag: 'git のリリースタグ', label: 'イメージのラベル（revision）', time: 'イメージの作成日時', version: '版' });
  const linkFor = (link, id) => link?.artifacts?.find((a) => a.id === id);
</script>

<div class="stack">
  <Loader {load} deps={[app, line, ui.tick]}>
    {#snippet children(d)}
      {@const l = d.l}
      <header class="row spread wrap">
        <div class="row wrap">
          <button class="ghost" onclick={() => go('inventory')} aria-label={t('状態に戻る')}>←</button>
          <h1>{app} / {line}</h1>
          <Badge tone={lineStatusTone[l.status]}>{lineStatusLabel[l.status] ?? l.status}</Badge>
          <span class="mono small muted">{l.repo}@{l.branch ?? '—'}</span>
        </div>
        <div class="row">
          <span class="muted small">{t('{time} に収集', { time: time(d.inv.collected_at) })}</span>
          <button disabled={collecting} onclick={collect}>{collecting ? t('収集中…') : t('この系列を収集')}</button>
          {#if l.release !== undefined}<button onclick={() => openRelease(l)}>{t('リリースのタグを打つ')}</button>{/if}
          <button class="primary" onclick={() => (proposing = true)}>{t('更新を提案')}</button>
        </div>
      </header>

      {#if l.errors?.length}
        <div class="card errbox"><div class="body">{#each l.errors as e, n (n)}<div class="selectable">{e}</div>{/each}</div></div>
      {/if}

      <Tabs
        tabs={[
          { id: 'overview', label: t('概要') },
          { id: 'artifacts', label: t('成果物'), count: l.artifacts?.length ?? 0 },
          { id: 'prs', label: 'PR', count: l.pull_requests?.length ?? 0 },
          { id: 'findings', label: t('指摘'), count: d.findings.length },
          { id: 'scan', label: t('依存の検出'), count: d.scan?.findings?.length ?? 0 },
          { id: 'crs', label: t('変更'), count: d.crs.length },
          { id: 'releases', label: t('リリースの記録'), count: d.releases.length },
          { id: 'changes', label: t('前回からの変化'), count: d.changes.length },
        ]}
        bind:active={tab} />

      {#if tab === 'overview'}
        <div class="grid2">
          <section class="card">
            <header><h2>HEAD</h2>{#if l.ci}<Badge tone={ciTone[l.ci.state]}>CI {ciLabel[l.ci.state] ?? l.ci.state}</Badge>{/if}</header>
            <div class="body">
              {#if l.head}
                <dl class="props">
                  <dt>{t('コミット')}</dt><dd class="mono selectable">{l.head.commit}</dd>
                  <dt>{t('日時')}</dt><dd>{time(l.head.date)}</dd>
                  <dt>{t('件名')}</dt><dd class="selectable">{l.head.subject}</dd>
                  {#if l.ci?.failed?.length}<dt>{t('失敗した CI')}</dt><dd class="bad-text">{l.ci.failed.join(', ')}</dd>{/if}
                  {#if l.ci?.pending?.length}<dt>{t('実行中の CI')}</dt><dd>{l.ci.pending.join(', ')}</dd>{/if}
                  {#each l.remotes ?? [] as r (r.remote)}
                    <dt>{r.remote}</dt>
                    <dd>
                      {#if r.exists === false}<Badge tone="warn">{t('ブランチなし')}</Badge>
                      {:else if r.missing || r.extra}<Badge tone="warn">{t('未反映 {missing} / 独自 {extra}', { missing: r.missing, extra: r.extra })}</Badge> <span class="mono small">{r.commit?.slice(0, 10)}</span>
                      {:else}<Badge tone="ok">{t('同じ')}</Badge>{/if}
                    </dd>
                  {/each}
                  {#each l.upstream ?? [] as u (u.name)}
                    <dt>{t('上流 {name}', { name: u.name })}</dt>
                    <dd>
                      <span class="mono">{u.value ?? ''}</span>{#if u.error}<span class="bad-text">{u.error}</span>{/if}
                      {#if u.outdated}<Badge tone="warn">{t('新しい版 {version}', { version: u.latest })}</Badge>{:else if u.latest}<Badge tone="ok">{t('最新')}</Badge>{/if}
                      {#if u.track}<span class="small muted">{t('（追う範囲 {range}）', { range: u.track })}</span>{/if}
                      {#if u.source_error}<div class="bad-text small selectable">{u.source_error}</div>{/if}
                    </dd>
                  {/each}
                </dl>
              {:else}
                <div class="muted">—</div>
              {/if}
            </div>
          </section>

          <section class="card">
            <header><h2>{t('リリース')}</h2>{#if l.release?.commits_since > 0}<Badge tone="warn">{t('未リリース {n}', { n: l.release.commits_since })}</Badge>{/if}</header>
            <div class="body stack">
              {#if l.release}
                <dl class="props">
                  <dt>{t('タグ')}</dt><dd class="mono selectable">{l.release.tag}</dd>
                  <dt>{t('版')}</dt><dd class="mono">{l.release.version}</dd>
                  <dt>{t('コミット')}</dt><dd class="mono selectable">{l.release.commit}</dd>
                  <dt>{t('日時')}</dt><dd>{time(l.release.date)}</dd>
                </dl>
                {#if l.release.unreleased?.length}
                  <div>
                    <h3>{t('リリース後のコミット')}</h3>
                    <ul class="commits">
                      {#each l.release.unreleased as c (c.commit)}
                        <li><span class="mono small">{c.commit.slice(0, 8)}</span> <span class="muted small">{day(c.date)}</span> {c.subject}</li>
                      {/each}
                    </ul>
                  </div>
                {/if}
              {:else if 'release' in l}
                <div class="muted">{t('リリースのタグ（release_tag と versions に合うもの）がありません')}</div>
              {:else}
                <div class="muted small">{t('この系列は release_tag を持たず、ブランチから成果物を作ります。成果物とコミットはラベルか作成日時で紐づけます。')}</div>
              {/if}
              {#if l.releases?.length > 1}
                <div>
                  <h3>{t('これまでのリリース')}</h3>
                  <table class="compact">
                    <tbody>
                      {#each l.releases as r (r.tag)}
                        <tr><td class="mono small">{r.tag}</td><td class="mono small muted">{r.commit.slice(0, 8)}</td><td class="small muted">{day(r.date)}</td></tr>
                      {/each}
                    </tbody>
                  </table>
                </div>
              {/if}
            </div>
          </section>
        </div>
      {:else if tab === 'artifacts'}
        {#each l.artifacts ?? [] as a (a.id)}
          {@const lk = linkFor(d.link, a.id)}
          {@const fs = d.findings.filter((f) => f.artifact === a.id)}
          <section class="card">
            <header>
              <div class="row wrap">
                <h2>{a.id}</h2>
                <Badge tone="muted">{a.kind === 'maven' ? 'Maven' : t('イメージ')}</Badge>
                <span class="mono small muted selectable">{a.coordinates ?? `${a.registry}/${a.repository}`}</span>
              </div>
              {#if lk?.basis}<span class="small muted">{t('紐づけ: {basis}', { basis: basisText[lk.basis] ?? lk.basis })}</span>{/if}
            </header>
            <div class="body stack">
              {#each fs as f, n (n)}<div><Badge tone={severityTone[f.severity]}>{severityText[f.severity]}</Badge> {f.message}</div>{/each}
              {#if a.note === 'no_network'}
                <div class="muted">{t('ネットワークに問い合わせずに収集したため、成果物は読み取っていません')}</div>
              {:else if a.errors?.length}
                {#each a.errors as e, n (n)}<div class="bad-text selectable">{e}</div>{/each}
              {:else if a.kind === 'maven'}
                <dl class="props">
                  <dt>{t('最新')}</dt><dd class="mono">{a.latest ?? '—'}</dd>
                  {#if l.release}<dt>{t('リリース {version}', { version: l.release.version })}</dt><dd>{#if a.has_release}<Badge tone="ok">{t('配置済み')}</Badge>{:else}<Badge tone="bad">{t('無い')}</Badge>{/if}</dd>{/if}
                  <dt>{t('metadata の release')}</dt><dd class="mono">{a.metadata_release ?? '—'}</dd>
                  <dt>{t('更新')}</dt><dd class="mono small">{a.last_updated ?? '—'}</dd>
                  <dt>{t('系列の版（{n}）', { n: a.versions_total })}</dt><dd class="mono small">{a.versions?.join(', ')}</dd>
                </dl>
              {:else}
                <dl class="props">
                  {#if a.current}
                    <dt>{t('期待するタグ')}</dt>
                    <dd>
                      <span class="mono small">{Object.entries(a.current.expected).map(([k, v]) => `${k}=${v}`).join(', ')}</span> →
                      {#if a.current.tag}<span class="mono">{a.current.tag}</span> <span class="mono small muted">{shortDigest(lk?.digest)}</span>{:else}<Badge tone="bad">{t('無い')}</Badge>{/if}
                    </dd>
                  {/if}
                  {#if a.latest}
                    <dt>{t('最新のイメージ')}</dt>
                    <dd><span class="mono">{a.latest.tag}</span> <span class="muted small">{time(a.latest.created)}</span>
                      {#if lk?.at_head === false}<Badge tone="warn">{t('HEAD より前')}</Badge>{:else if lk?.at_head}<Badge tone="ok">{t('HEAD 以降')}</Badge>{/if}</dd>
                    <dt>{t('ラベル')}</dt>
                    <dd class="mono small selectable">
                      {#each Object.entries(a.latest.labels ?? {}) as [k, v] (k)}<div>{k}={v}</div>{:else}<span class="muted">{t('なし')}</span>{/each}
                    </dd>
                  {/if}
                  <dt>{t('タグ')}</dt><dd>{t('{n} 件（版のタグ {v}）', { n: a.tags_total, v: a.version_tags_total })}</dd>
                </dl>
                {#if a.moving_tags?.length}
                  <div>
                    <h3>{t('動くタグ')}</h3>
                    <table class="compact">
                      <thead><tr><th>{t('タグ')}</th><th>digest</th><th>{t('指している版のタグ')}</th></tr></thead>
                      <tbody>
                        {#each a.moving_tags as m (m.tag)}
                          {@const stale = a.version_tags?.[0] && m.exists && !m.points_to?.includes(a.version_tags[0].tag)}
                          <tr>
                            <td class="mono">{m.tag}</td>
                            <td class="mono small">{m.exists ? shortDigest(m.digest) : '—'}</td>
                            <td>
                              {#if !m.exists}<Badge tone="warn">{t('タグが無い')}</Badge>
                              {:else if m.points_to?.length}<span class="mono small">{m.points_to.join(', ')}</span>{#if stale} <Badge tone="warn">{t('最新ではない')}</Badge>{/if}
                              {:else}<Badge tone="warn">{t('新しい版のタグに無い')}</Badge>{/if}
                            </td>
                          </tr>
                        {/each}
                      </tbody>
                    </table>
                  </div>
                {/if}
                {#if a.version_tags?.length}
                  <div>
                    <h3>{t('新しい版のタグ')}</h3>
                    <table class="compact">
                      <thead><tr><th>{t('タグ')}</th><th>{t('置き換え')}</th><th>digest</th></tr></thead>
                      <tbody>
                        {#each a.version_tags as t (t.tag)}
                          <tr>
                            <td class="mono">{t.tag}</td>
                            <td class="mono small muted">{Object.entries(t.vars ?? {}).map(([k, v]) => `${k}=${v}`).join(' ')}</td>
                            <td class="mono small">{shortDigest(t.digest)}</td>
                          </tr>
                        {/each}
                      </tbody>
                    </table>
                  </div>
                {/if}
              {/if}
            </div>
          </section>
        {:else}
          <div class="card"><div class="empty">{t('この系列には成果物の定義がありません')}</div></div>
        {/each}
      {:else if tab === 'prs'}
        <section class="card">
          <div class="flush">
            {#if l.pull_requests?.length}
              <table>
                <thead><tr><th>#</th><th>{t('題名')}</th><th>{t('作成者')}</th><th>{t('ブランチ')}</th><th>CI</th><th>{t('更新')}</th><th></th></tr></thead>
                <tbody>
                  {#each l.pull_requests as p (p.id)}
                    <tr>
                      <td class="mono">{p.id}</td>
                      <td>{p.title} {#if p.bot}<Badge tone="accent">{t('ボット')}</Badge>{/if}{#if p.draft}<Badge>{t('下書き')}</Badge>{/if}
                        <div class="mono small muted selectable" title={t('外部のページは開きません')}>{p.url}</div></td>
                      <td class="small">{p.author ?? '—'}</td>
                      <td class="mono small">{p.source_branch} → {p.target_branch}</td>
                      <td>{#if p.ci}<Badge tone={ciTone[p.ci.state]} title={p.ci.failed?.join(', ')}>{ciLabel[p.ci.state] ?? p.ci.state}</Badge>{:else}—{/if}</td>
                      <td class="small muted">{time(p.updated_at)}</td>
                      <td class="nowrap">
                        {#if d.adopted.has(p.id)}
                          <button class="ghost" onclick={() => go('change', { app, change: d.adopted.get(p.id) })}>{d.adopted.get(p.id)}</button>
                        {:else}
                          <button disabled={adopting != null} title={t('PR の head を取得して ChangeRequest にします（GitHub には書き込みません）')} onclick={() => adopt(p.id)}>
                            {adopting === p.id ? t('取り込み中…') : t('取り込む')}
                          </button>
                        {/if}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{'pull_requests' in l ? t('この系列への開いている PR はありません') : t('PR は読み取っていません')}</div>
            {/if}
          </div>
        </section>
      {:else if tab === 'findings'}
        <section class="card">
          <div class="flush">
            {#if d.findings.length}
              <table>
                <tbody>
                  {#each d.findings as f, n (n)}
                    <tr><td class="nowrap"><Badge tone={severityTone[f.severity]}>{severityText[f.severity]}</Badge></td><td class="small muted">{f.artifact ?? ''}</td><td>{f.message}</td></tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('指摘はありません')}</div>
            {/if}
          </div>
        </section>
      {:else if tab === 'scan'}
        <section class="card">
          <header>
            <h2>{t('依存の検出（スキャン）')}</h2>
            <span class="muted small">{t('系列のブランチ {branch} の依存の脆弱性・更新候補', { branch: l.branch ?? '' })}{#if d.scan?.scanned?.[0]?.scanned_at} · {time(d.scan.scanned[0].scanned_at)}{/if}</span>
            <button class="small" onclick={() => go('findings', { system: app, line })}>{t('Finding の画面で見る')}</button>
          </header>
          <div class="flush">
            {#if !d.scan}
              <div class="empty">{t('読めませんでした')}</div>
            {:else if d.scan.not_scanned?.length}
              <div class="empty">{t('まだスキャンしていません（スキャンの画面で、このシステムをスキャンします）')}</div>
            {:else if d.scan.findings.length}
              <table>
                <thead><tr><th>{t('深刻度')}</th><th>{t('コンポーネント')}</th><th>{t('現在 → 修正')}</th><th>{t('内容')}</th></tr></thead>
                <tbody>
                  {#each d.scan.findings as f (f.id)}
                    <tr>
                      <td class="nowrap"><Badge tone="sev-{f.severity}">{severityLabel[f.severity] ?? f.severity}</Badge>{#if f.kev} <Badge tone="bad">KEV</Badge>{/if}{#if f.vex} <Badge tone={vexTone[f.vex.status] ?? 'muted'}>VEX: {vexLabel[f.vex.status] ?? f.vex.status}</Badge>{/if}</td>
                      <td class="mono small">{f.component}{#if scopeLabel[f.scope]} <Badge tone="muted">{scopeLabel[f.scope]}</Badge>{/if}{#if f.optional} <Badge tone="muted">optional</Badge>{/if}</td>
                      <td class="mono small nowrap">{f.version ?? '—'} → {f.fix ?? '—'}</td>
                      <td class="small">{f.title}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('この系列のブランチには検出事項がありません（系列ごとのスキャンより前の結果なら、もう一度スキャンします）')}</div>
            {/if}
          </div>
        </section>
      {:else if tab === 'crs'}
        <section class="card">
          <div class="flush">
            {#if d.crs.length}
              <table>
                <thead><tr><th>ChangeRequest</th><th>{t('題名')}</th><th>{t('状態')}</th><th>{t('反映済みの環境')}</th><th>{t('提案者')}</th><th>{t('作成')}</th></tr></thead>
                <tbody>
                  {#each d.crs as c (c.change)}
                    <tr class="clickable" onclick={() => go('change', { app, change: c.change })}>
                      <td class="mono">{c.change}</td>
                      <td>{c.title}{#if c.adopted} <Badge tone="accent">PR #{c.adopted.id}</Badge>{/if}</td>
                      <td><Badge tone={stateTone[c.state]}>{stateLabel[c.state] ?? c.state}</Badge></td>
                      <td class="small">{c.published.join(' → ') || '—'}</td>
                      <td class="small">{actor(c.proposer)}</td>
                      <td class="small muted">{time(c.created_at)}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('この系列の ChangeRequest はありません')}</div>
            {/if}
          </div>
        </section>
      {:else if tab === 'releases'}
        <section class="card">
          <header><h2>{t('リリースの記録')}</h2><span class="muted small">{t('このツールで打ったタグ。成果物は CI が作り、「確かめる」で Maven の版とイメージのタグが出たかを見ます')}</span></header>
          <div class="flush">
            {#if d.releases.length}
              <table>
                <thead><tr><th>{t('版')}</th><th>{t('タグ')}</th><th>{t('コミット')}</th><th>{t('状態')}</th><th>{t('成果物')}</th><th>{t('打った人')}</th><th>{t('日時')}</th><th></th></tr></thead>
                <tbody>
                  {#each d.releases as r (r.version)}
                    {@const v = verified[r.version]}
                    {@const arts = v?.artifacts ?? r.artifacts}
                    <tr>
                      <td class="mono">{r.version}</td>
                      <td class="mono">{r.tag}</td>
                      <td class="mono small">{r.commit.slice(0, 10)}</td>
                      <td>
                        {#if r.state === 'verified'}<Badge tone="ok">{t('確認済み')}</Badge>
                        {:else}<Badge tone="warn">{t('成果物を待っている')}</Badge>{/if}
                        {#if v?.ci && v.ci.state}<Badge tone={ciTone[v.ci.state]}>CI {ciLabel[v.ci.state] ?? v.ci.state}</Badge>{/if}
                      </td>
                      <td class="small">
                        {#each arts ?? [] as a (a.id)}
                          <div>
                            <Badge tone={a.found ? 'ok' : 'warn'}>{a.found ? t('あり') : t('まだ無い')}</Badge>
                            <span class="mono">{a.kind === 'maven' ? `${a.coordinates}:${a.version}` : `${a.repository}:${a.tag ?? r.version}`}</span>
                            {#if a.error}<div class="bad-text selectable">{a.error}</div>{/if}
                          </div>
                        {:else}
                          <span class="muted">—</span>
                        {/each}
                        {#if v && !v.tag_seen}<div class="bad-text">{t('集めた状態にタグ {tag} が見えません', { tag: r.tag })}</div>{/if}
                      </td>
                      <td class="small">{actor(r.actor)}</td>
                      <td class="small muted">{time(r.at)}</td>
                      <td>
                        {#if r.state !== 'verified'}
                          <button class="small" disabled={verifying !== null} onclick={() => verifyRelease(r)}>{verifying === r.version ? t('確かめています…') : t('確かめる')}</button>
                        {/if}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('このツールで打ったリリースはまだありません')}</div>
            {/if}
          </div>
        </section>
      {:else if tab === 'changes'}
        <section class="card">
          <header>
            <h2>{t('前回からの変化')}</h2>
            {#if d.diff}<span class="small muted">{time(d.diff.from.collected_at)} → {time(d.diff.to.collected_at)}</span>{/if}
          </header>
          <div class="flush">
            {#if !d.diff}
              <div class="empty">{t('比べるスナップショットがまだありません（2 回以上集めると出ます）')}</div>
            {:else if d.changes.length}
              <table>
                <tbody>
                  {#each d.changes as c, n (n)}
                    <tr><td class="nowrap"><Badge tone={changeKindTone[c.kind] ?? 'muted'}>{changeKindLabel[c.kind] ?? c.kind}</Badge></td><td>{c.message}</td></tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('前回から変化はありません')}</div>
            {/if}
          </div>
        </section>
      {/if}
    {/snippet}
  </Loader>
</div>

<Modal
  bind:open={proposing}
  title={t('{target} の更新を提案する', { target: `${app} / ${line}` })}
  confirmLabel={t('提案する')}
  canConfirm={!!(cfg?.updater && cfg?.build_jdk)}
  onconfirm={doPropose}>
  <p class="muted small" style="margin:0">
    {t('系列のブランチを別の場所に clone し、更新ツールを実行します。候補ごとにビルドとテストを行い、通った更新だけをコミットします。数分かかることがあります。元の作業コピーとリモートには書き込みません。')}
  </p>
  {#if !cfg}
    <div class="small muted">{t('系列の設定を読んでいます…')}</div>
  {:else if cfg.error}
    <div class="small bad-text">{cfg.error}</div>
  {:else}
    <dl class="kv small">
      <dt>{t('元のブランチ')}</dt><dd class="mono">{cfg.repo}@{cfg.branch ?? t('（既定のブランチ）')}</dd>
      <dt>{t('更新アダプタ')}</dt><dd>{cfg.updater ?? '—'}</dd>
      <dt>{t('ビルドの JDK')}</dt><dd>{cfg.build_jdk ?? '—'}{#if cfg.build_jdk && !cfg.jdk}<span class="muted">{t('（ソースの設定）')}</span>{/if}</dd>
    </dl>
    {#if !cfg.updater}
      <div class="small bad-text">{t('更新アダプタがありません。構成の画面で、ソース {repo} の「更新アダプタ」を Maven にしてください', { repo: cfg.repo })}</div>
    {:else if !cfg.build_jdk}
      <div class="small bad-text">{t('ビルドに使う JDK が決まっていません。構成の画面で系列 {line} を編集し、「ビルドに使う JDK」にメジャー版（例: 21）を入れてください', { line })}</div>
      <div><button class="small" onclick={() => ((proposing = false), go('structure', { system: app }))}>{t('構成の画面を開く')}</button></div>
    {/if}
  {/if}
  <ProposeProgress active={running} system={app} {line} />
</Modal>

<Modal
  bind:open={releasing}
  title={t('{target} のリリースのタグを打つ', { target: `${app} / ${line}` })}
  confirmLabel={t('タグを push する')}
  canConfirm={!!relPlan?.ready && relPlan.version === relVersion.trim()}
  onconfirm={doRelease}>
  <p class="muted small" style="margin:0">
    {t('系列のブランチのコミットに注釈付きのタグを作り、リモートへ push します。タグの push で CI が成果物（Maven・イメージ）を作ります。push したタグは取り消せないものとして扱ってください。force はしません。')}
  </p>
  <label class="field">{t('版')}
    <input class="mono" bind:value={relVersion} placeholder="1.7.1" />
  </label>
  {#if lastRelease}<div class="small muted">{t('前のリリース: {version}', { version: lastRelease })}</div>{/if}
  {#if relChecking && !relPlan}
    <div class="small muted">{t('確かめています…')}</div>
  {:else if relPlan?.error}
    <div class="small bad-text selectable">{relPlan.error}</div>
  {:else if relPlan}
    <dl class="kv small">
      <dt>{t('タグ')}</dt><dd class="mono">{relPlan.tag}</dd>
      <dt>{t('コミット')}</dt><dd class="mono selectable">{relPlan.commit ?? '—'}</dd>
      <dt>{t('ブランチ')}</dt><dd class="mono">{relPlan.branch}</dd>
      {#if relPlan.pom_version}<dt>{t('pom.xml の版')}</dt><dd class="mono">{relPlan.pom_version}</dd>{/if}
      <dt>{t('push 先')}</dt><dd class="mono selectable">{relPlan.target.remote} {relPlan.target.url}</dd>
      <dt>{t('待つ成果物')}</dt>
      <dd>
        {#each relPlan.artifacts as a (a.id)}
          <div class="mono">{a.kind === 'maven' ? `${a.coordinates}:${relPlan.version}` : `${a.repository} (${(a.tags ?? []).join(', ')})`}</div>
        {:else}
          <span class="muted">{t('（成果物の設定なし）')}</span>
        {/each}
      </dd>
    </dl>
    {#each relPlan.warnings ?? [] as w, n (n)}<div class="small warn-text">{w}</div>{/each}
    {#each relPlan.blockers ?? [] as b, n (n)}<div class="small bad-text">{b}</div>{/each}
  {/if}
</Modal>

<style>
  .kv {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 2px 12px;
    margin: 0;
  }
  .kv dt {
    color: var(--fg-2);
  }
  .kv dd {
    margin: 0;
  }
  .grid2 {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(420px, 1fr));
    gap: 16px;
    align-items: start;
  }
  h3 {
    margin-bottom: 6px;
    font-size: 13px;
    color: var(--fg-2);
  }
  .commits {
    margin: 0;
    padding-left: 18px;
  }
  .commits li {
    margin: 2px 0;
  }
  table.compact td,
  table.compact th {
    padding: 4px 8px;
  }
  .bad-text {
    color: var(--bad);
  }
  .warn-text {
    color: var(--warn);
  }
  .errbox {
    border-left: 4px solid var(--bad);
    color: var(--bad);
  }
  .nowrap {
    white-space: nowrap;
  }
</style>
