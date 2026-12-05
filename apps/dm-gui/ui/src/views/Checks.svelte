<script>
  // 検査: 指摘（重さで絞る）と、リリース・コミットから成果物への紐づけ（inventory.check）
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import Tabs from '../components/Tabs.svelte';
  import { shortDigest, time } from '../lib/format.js';
  import { lineStatusLabel, lineStatusTone, severityText, severityTone } from '../lib/inventory.js';
  import { call, go, ui } from '../lib/state.svelte.js';

  let tab = $state('all');
  let app = $state('');

  async function load() {
    try {
      return await call('inventory.check');
    } catch (e) {
      if (e.kind === 'not_found') return null;
      throw e;
    }
  }

  const where = (f) => (f.line != null ? `${f.system} / ${f.line}` : `${f.system}（${f.repo}）`);
  const basisText = { release_tag: 'タグ', label: 'ラベル', time: '作成日時', version: '版' };

  function artState(a) {
    if (a.kind === 'maven') {
      if (a.state === 'missing') return { text: `${a.release_version} が無い`, tone: 'bad' };
      return { text: a.latest ?? 'なし', tone: a.state === 'published' ? 'ok' : 'muted' };
    }
    if ('tag' in a && a.tag == null) return { text: '期待するタグが無い', tone: 'bad' };
    const tone = a.at_head === false ? 'warn' : a.basis ? 'ok' : 'muted';
    return { text: a.tag ?? a.newest ?? 'なし', tone };
  }
</script>

<div class="stack">
  <Loader {load} deps={[ui.project, ui.tick]}>
    {#snippet children(d)}
      <header class="row spread wrap">
        <div>
          <h1>検査</h1>
          <div class="muted small">{d ? `${time(d.collected_at)} に収集した状態を検査（外部には問い合わせません）` : 'まだ収集していません'}</div>
        </div>
        {#if d}
          <select bind:value={app} aria-label="システム">
            <option value="">すべてのシステム</option>
            {#each [...new Set(d.links.map((l) => l.system))] as a (a)}<option value={a}>{a}</option>{/each}
          </select>
        {/if}
      </header>
      {#if !d}
        <div class="card"><div class="empty">「状態」で収集すると、検査の結果がここに出ます</div></div>
      {:else}
        {@const fs = d.findings.filter((f) => !app || f.system === app)}
        <Tabs
          tabs={[
            { id: 'all', label: 'すべての指摘', count: fs.length },
            { id: 'error', label: 'エラー', count: fs.filter((f) => f.severity === 'error').length },
            { id: 'warning', label: '警告', count: fs.filter((f) => f.severity === 'warning').length },
            { id: 'info', label: '情報', count: fs.filter((f) => f.severity === 'info').length },
            { id: 'links', label: '紐づけ' },
          ]}
          bind:active={tab} />

        {#if tab === 'links'}
          <section class="card">
            <header><h2>リリース・コミットと成果物</h2><span class="small muted">根拠: タグ（git のリリースタグ）/ ラベル（revision）/ 作成日時（HEAD より後か）</span></header>
            <div class="flush">
              <table>
                <thead><tr><th>システム / 系列</th><th>元</th><th>成果物</th></tr></thead>
                <tbody>
                  {#each d.links.filter((l) => (!app || l.system === app) && l.artifacts?.length) as l (`${l.system}/${l.line}`)}
                    <tr class="clickable" onclick={() => go('line', { app: l.system, line: l.line })}>
                      <td class="nowrap"><strong>{l.system} / {l.line}</strong> <Badge tone={lineStatusTone[l.status]}>{lineStatusLabel[l.status] ?? l.status}</Badge></td>
                      <td class="small">
                        {#if l.release}<span class="mono">{l.release.tag}</span> <span class="mono muted">{l.release.commit?.slice(0, 8)}</span>
                        {:else}HEAD <span class="mono">{l.head?.slice(0, 8)}</span>{/if}
                        {#each l.upstream ?? [] as u (u.name)}<div class="muted">上流 {u.name} = <span class="mono">{u.value}</span></div>{/each}
                      </td>
                      <td>
                        {#each l.artifacts as a (a.id)}
                          {@const st = artState(a)}
                          <div class="art">
                            <span class="muted small">{a.id}</span>
                            <Badge tone={st.tone}>{st.text}</Badge>
                            {#if a.digest}<span class="mono small muted">{shortDigest(a.digest)}</span>{/if}
                            {#if a.basis}<span class="small muted">（{basisText[a.basis] ?? a.basis}{a.at_head === false ? '・HEAD より前' : ''}）</span>{/if}
                          </div>
                        {/each}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          </section>
        {:else}
          {@const shown = fs.filter((f) => tab === 'all' || f.severity === tab)}
          <section class="card">
            <div class="flush">
              {#if shown.length}
                <table>
                  <thead><tr><th>重さ</th><th>場所</th><th>内容</th></tr></thead>
                  <tbody>
                    {#each shown as f, n (n)}
                      <tr class:clickable={f.line != null} onclick={() => f.line != null && go('line', { app: f.system, line: f.line })}>
                        <td class="nowrap"><Badge tone={severityTone[f.severity]}>{severityText[f.severity]}</Badge></td>
                        <td class="nowrap small">{where(f)}{#if f.artifact} <span class="muted">{f.artifact}</span>{/if}</td>
                        <td class="selectable">{f.message} <span class="code muted small">{f.code}</span></td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              {:else}
                <div class="empty">指摘はありません</div>
              {/if}
            </div>
          </section>
        {/if}
      {/if}
    {/snippet}
  </Loader>
</div>

<style>
  .nowrap {
    white-space: nowrap;
  }
  .art {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    margin-bottom: 3px;
  }
  .code {
    font-family: var(--mono);
    margin-left: 4px;
  }
</style>
