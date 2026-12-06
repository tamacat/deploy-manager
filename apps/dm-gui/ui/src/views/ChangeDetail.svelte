<script>
  import Badge from '../components/Badge.svelte';
  import DiffView from '../components/DiffView.svelte';
  import Loader from '../components/Loader.svelte';
  import Modal from '../components/Modal.svelte';
  import Tabs from '../components/Tabs.svelte';
  import { t, tmap } from '../lib/i18n.js';
  import { actor, bytes, severities, short, shortDigest, stateLabel, stateTone, time } from '../lib/format.js';
  import { act, call, go, ui } from '../lib/state.svelte.js';

  let { app, id } = $props();
  let tab = $state('summary');
  let busy = $state('');
  let diffFile = $state('');

  // ダイアログ
  let approveOpen = $state(false);
  let approve = $state({ comment: '', unsigned: false });
  let publishOpen = $state(false);
  let publish = $state(null);
  let confirmText = $state('');
  let closeOpen = $state(false);
  let reviewOpen = $state(false);
  let mergeOpen = $state(false);
  let mergePlan = $state(null);

  // 環境を使わないシステム: 承認した提案を系列のブランチへ取り込む（change.merge）。先に dry_run で確かめる
  const checkMerge = () => call('change.merge', { system: app, change: id, dry_run: true });
  async function openMerge() {
    mergePlan = await checkMerge();
    mergeOpen = true;
  }
  const doMerge = () => act(t('系列のブランチへの取り込み'), 'change.merge', { system: app, change: id }, { inDialog: true });

  // 人が読む要約: 入る更新・直る脆弱性・入らなかった更新
  function summarize(cr) {
    const applied = cr.updates.filter((u) => u.commit);
    const rejected = cr.updates.filter((u) => !u.commit);
    const count = (us) => us.reduce((n, u) => n + (u.fixes?.length ?? 0), 0);
    const name = (u) => u.target.split(':').pop();
    return { applied, rejected, fixed: count(applied), blocked: count(rejected), name };
  }
  // 提案者と同じ操作主体は承認できない（git の user.email が同じときも断られる）。プロジェクトで認めていればできる
  const isProposer = (cr) => !!ui.session?.actor?.id && cr.proposer?.id === ui.session.actor.id;
  const blockedAsProposer = (cr) => isProposer(cr) && !cr.self_approval_allowed;
  let reason = $state('');

  async function load() {
    const [cr, envs, appInfo] = await Promise.all([
      call('change.show', { system: app, change: id }),
      call('env.list'),
      call('system.show', { system: app }),
    ]);
    return { cr, envs, appInfo };
  }

  const loadDiff = () => call('change.diff', { system: app, change: id, ...(diffFile ? { file: diffFile } : {}) });

  async function simple(label, name, extra = {}) {
    busy = name;
    try {
      await act(label, name, { system: app, change: id, ...extra });
    } catch {
      /* 通知済み */
    } finally {
      busy = '';
    }
  }

  const doApprove = () =>
    act(t('承認'), 'change.approve', {
      system: app,
      change: id,
      ...(approve.comment.trim() ? { comment: approve.comment.trim() } : {}),
      ...(approve.unsigned ? { unsigned: true } : {}),
    }, { inDialog: true });

  const doPublish = () => act(t('{env} への反映', { env: publish.env }), 'publish.run', { system: app, change: id, env: publish.env }, { inDialog: true });

  const doClose = () => act(t('取り下げ'), 'change.close', { system: app, change: id, ...(reason.trim() ? { reason: reason.trim() } : {}) }, { inDialog: true });

  function openPublish(d, gate) {
    const env = d.envs.find((e) => e.id === gate.env) ?? { id: gate.env };
    const dep = d.appInfo.deployments.find((x) => x.env === gate.env);
    const image = dep?.image ? d.appInfo.images.find((i) => i.id === dep.image.image) : null;
    const built = image ? d.cr.validation?.images?.find((b) => b.image === image.id) : null;
    const promoted = image ? d.cr.publishes.find((p) => p.image?.image === image.id) : null;
    publish = {
      env: gate.env,
      envInfo: env,
      target: dep?.target,
      image: dep?.image ? { ...dep.image, def: image, digest: built?.digest, promoted } : null,
      gate,
      head: d.cr.head_commit,
    };
    confirmText = '';
    publishOpen = true;
  }

  // 更新ツールの検証の結果（入らなかったもの）
  const outcomeText = tmap({
    INCOMPATIBLE: 'ビルドかテストが通りませんでした（または、新しい Java 向けのクラスを読み込めませんでした）。手で直すか、範囲を狭めて提案し直します',
    INFRA_FAILURE: '依存の取得などの環境の失敗です。もう一度提案すると通ることがあります',
  });
  // 古い記録は改行が ` \n `（バックスラッシュと n）のまま残っている
  const diag = (s) => s.replaceAll(' \\n ', '\n').replaceAll('\\n', '\n');

  const modeLabel = tmap({ branch: 'ブランチへ push', mirror: 'ミラー', tag: 'タグを push', 'pull-request': 'PR を作成' });

  const active = (s) => !['verified', 'closed', 'rejected'].includes(s);
</script>

<Loader {load} deps={[ui.project, ui.tick, app, id]}>
  {#snippet children(d)}
    {@const cr = d.cr}
    {@const sm = summarize(cr)}
    <div class="stack">
      <div class="crumbs small"><button class="ghost small" onclick={() => go('changes')}>← {t('変更の一覧')}</button></div>
      <header class="head">
        <div class="grow">
          <div class="row wrap">
            <span class="mono muted">{cr.id}</span>
            <Badge tone={stateTone[cr.state]}>{stateLabel[cr.state] ?? cr.state}</Badge>
            {#if cr.validation}
              <Badge
                tone={cr.validation.outcome !== 'passed' ? 'bad' : cr.validation.resolved.length ? 'ok' : 'warn'}
                title={t('再スキャンによる検証。新しい脆弱性が入っていなければ合格です（脆弱性が直ったかどうかは、解消の数で見ます）')}>
                {t('検証 {result}（解消 {resolved}・残存 {remaining}）', { result: cr.validation.outcome === 'passed' ? t('合格') : t('不合格'), resolved: cr.validation.resolved.length, remaining: cr.validation.remaining.length })}
              </Badge>
            {/if}
          </div>
          <h1>{cr.title}</h1>
          <div class="muted small">
            {cr.system} / {cr.repo}{#if cr.line} · {t('系列 {line}', { line: cr.line })}{/if} · {t('提案 {who}', { who: actor(cr.proposer) })} · {time(cr.created_at)} ·
            <span class="mono">{cr.base_branch ?? ''}@{short(cr.base_commit)} → {cr.branch}@{short(cr.head_commit)}</span>
          </div>
          {#if cr.adopted}
            <div class="small">{t('取り込んだ PR #{n}（{from} → {to}）:', { n: cr.adopted.id, from: cr.adopted.source_branch, to: cr.adopted.target_branch })} <span class="mono selectable">{cr.adopted.url}</span></div>
          {/if}
          {#if cr.review}
            <div class="small">{t('レビュー用 PR:')} <span class="mono selectable">{cr.review.url}</span></div>
          {/if}
        </div>
        <div class="actions row wrap">
          {#if cr.state === 'proposed'}
            <button class="primary" disabled={!!busy} onclick={() => simple(t('検証'), 'change.validate')}>
              {busy === 'change.validate' ? t('検証中…') : t('検証する')}
            </button>
          {/if}
          {#if !cr.review && !cr.adopted && ['proposed', 'validated', 'approved'].includes(cr.state)}
            <button disabled={!!busy} onclick={() => (reviewOpen = true)} title={t('提案のブランチをソースのリポジトリへ push し、PR を作る（外部への書き込み）')}>
              {busy === 'change.review' ? t('PR を作成中…') : t('レビュー用 PR を作る')}
            </button>
          {/if}
          <!-- 環境の無いシステムは、承認 1 件で取り込める。承認済みの後は承認のボタンを出さない -->
          {#if ['validated', 'approved', 'published'].includes(cr.state) && (cr.gates.length || cr.state === 'validated')}
            <button
              class="primary"
              disabled={!!busy}
              onclick={() => {
                approve = { comment: '', unsigned: false };
                approveOpen = true;
              }}>{t('承認する')}</button>
          {/if}
          {#if cr.publishes.some((p) => !p.verified)}
            <button disabled={!!busy} onclick={() => simple(t('反映の確認'), 'change.verify')}>
              {busy === 'change.verify' ? t('確認中…') : t('反映を確認')}
            </button>
          {/if}
          {#if active(cr.state)}
            <button
              class="danger"
              disabled={!!busy}
              onclick={() => {
                reason = '';
                closeOpen = true;
              }}>{t('取り下げ')}</button>
          {/if}
        </div>
      </header>

      <div class="card summary" class:warn-card={cr.findings.length && !sm.fixed}>
        <div class="body small">
          {t('この提案で入る更新:')} <b>{t('{n} 件', { n: sm.applied.length })}</b>{#if sm.applied.length}{t('（{list}）', { list: sm.applied.map(sm.name).join(', ') })}{/if}{t('。')}
          {t('直す脆弱性:')} <b>{t('{n} 件', { n: sm.fixed })}</b>{#if cr.findings.length}{t('（このリポジトリの対象 {n} 件のうち）', { n: cr.findings.length })}{/if}{t('。')}
          {#if sm.rejected.length}
            {t('ビルド・テストが通らず入っていない更新:')} <b>{t('{n} 件', { n: sm.rejected.length })}</b>{t('（{list}）', { list: sm.rejected.map(sm.name).join(', ') + (sm.blocked ? t('。直せたはずの脆弱性 {n} 件', { n: sm.blocked }) : '') })}{t('。')}
          {/if}
          {#if cr.findings.length && !sm.fixed}
            <div class="bad-text">{t('この提案では脆弱性は直りません。入らなかった更新は、手で直すか、JDK や更新の範囲を見直して提案し直してください。')}</div>
          {/if}
        </div>
      </div>

      <!-- 環境ごとの反映（昇格の流れ） -->
      {#if !cr.gates.length}
        {@const merged = cr.publishes.find((p) => !p.env)}
        <section class="card">
          <header><h2>{t('取り込み')}</h2><span class="muted small">{t('環境を使わないシステムは、承認した提案を系列のブランチへ取り込んで完了です')}</span></header>
          <div class="body small stack">
            {#if merged}
              <div class="row wrap">
                <Badge tone={merged.verified ? 'ok' : 'accent'}>{merged.verified ? t('確認済み') : t('取り込み済み')}</Badge>
                <span class="mono">{merged.remote} {merged.git_ref.replace('refs/heads/', '')} ← {short(merged.commit)}</span>
                <span class="muted">{time(merged.at)} · {actor(merged.actor)}</span>
              </div>
              <div class="mono muted selectable wrap-any">{merged.url}</div>
              {#if !merged.verified}<div>{t('「反映を確認」で、リモートの {branch} が取り込んだコミットを指しているか確かめます。', { branch: merged.git_ref.replace('refs/heads/', '') })}</div>{/if}
            {:else if cr.state === 'approved'}
              {#await checkMerge()}
                <div class="muted">{t('リモートのブランチを確かめています…')}</div>
              {:then m}
                <div>
                  {t('提案のコミット {commit} を、リモート {remote} のブランチ {branch} へ fast-forward で push します（force はしません）。', { commit: short(cr.head_commit), remote: m.target?.remote, branch: m.target?.branch })}
                </div>
                {#if m.target}<div class="mono muted selectable wrap-any">{m.target.url} {t('（いま {commit}）', { commit: short(m.target.remote_commit) })}</div>{/if}
                {#if m.ready}
                  <div><button class="primary" disabled={!!busy} onclick={openMerge}>{t('{branch} へ取り込む', { branch: m.target.branch })}</button></div>
                {:else}
                  <ul class="blockers">{#each m.blockers as b, n (n)}<li>{b}</li>{/each}</ul>
                {/if}
              {:catch e}
                <div class="bad-text">{t('確かめられません: {error}', { error: e.message })}</div>
              {/await}
            {:else if ['proposed', 'validated'].includes(cr.state)}
              <div class="muted">{t('承認されると、提案のコミットを系列のブランチ {branch} へ取り込めます（fast-forward で push。force はしません）。', { branch: cr.base_branch })}</div>
            {:else}
              <div class="muted">{t('この提案は取り込みません（{state}）。', { state: stateLabel[cr.state] ?? cr.state })}</div>
            {/if}
          </div>
        </section>
      {:else}
      <section class="card">
        <header><h2>{t('反映')}</h2><span class="muted small">{t('昇格の順に反映します。反映先リモートへの push で完了です')}</span></header>
        <div class="pipeline">
          {#each cr.gates as g, i (g.env)}
            {@const env = d.envs.find((e) => e.id === g.env)}
            {@const pub = cr.publishes.find((p) => p.env === g.env)}
            <div class="stage" class:done={!!pub} class:ready={g.ready && !pub}>
              <div class="row spread">
                <strong>{env?.name ?? g.env}</strong>
                {#if env?.production}<Badge tone="warn">{t('本番')}</Badge>{/if}
              </div>
              <div class="small muted mono">{g.env}</div>
              <div class="small">{t('承認 {n} / {required}', { n: g.approvals, required: g.required_approvals })}</div>
              {#if pub}
                <div class="small">
                  <Badge tone={pub.verified ? 'ok' : 'accent'}>{pub.verified ? t('確認済み') : t('反映済み')}</Badge>
                </div>
                <div class="small mono ellipsis" title={pub.release ?? pub.git_ref}>{pub.release ?? pub.git_ref}</div>
                {#if pub.image}
                  <div class="small mono ellipsis" title="{pub.image.repository}@{pub.image.digest}">
                    {pub.image.tags.join(', ')} @{shortDigest(pub.image.digest)}{pub.image.pushed ? '' : t('（タグのみ）')}
                  </div>
                {/if}
                <div class="small muted">{time(pub.at)} · {actor(pub.actor)}</div>
              {:else if g.ready}
                <button class="primary small" disabled={!!busy} onclick={() => openPublish(d, g)}>{t('{env} へ反映', { env: g.env })}</button>
              {:else}
                <ul class="blockers">
                  {#each g.blockers as b, n (n)}<li>{b}</li>{/each}
                </ul>
              {/if}
            </div>
            {#if i < cr.gates.length - 1}<div class="arrow" aria-hidden="true">→</div>{/if}
          {/each}
        </div>
      </section>
      {/if}

      <Tabs
        bind:active={tab}
        tabs={[
          { id: 'summary', label: t('内容'), count: cr.updates.length },
          { id: 'diff', label: t('差分') },
          { id: 'approvals', label: t('承認'), count: cr.approvals.length },
          { id: 'history', label: t('経緯'), count: cr.history.length },
        ]} />

      {#if tab === 'summary'}
        <section class="card">
          <header><h2>{t('更新')}</h2></header>
          <div class="flush">
            <table>
              <thead><tr><th>{t('対象')}</th><th>{t('現在 → 更新後')}</th><th>{t('分類')}</th><th>{t('ビルド')}</th><th>{t('修正する脆弱性')}</th><th>{t('コミット')}</th></tr></thead>
              <tbody>
                {#each cr.updates as u, n (n)}
                  <tr>
                    <td class="mono">{u.target}</td>
                    <td class="mono small">{u.current} → <b>{u.candidate}</b></td>
                    <td class="small">{u.classification ?? '—'}</td>
                    <td>
                      {#if u.commit}<Badge tone="ok">{u.validation ?? t('通過')}</Badge>{:else}<Badge tone="bad" title={u.diagnostic ?? ''}>{u.validation ?? t('不採用')}</Badge>{/if}
                    </td>
                    <td class="small">{u.fixes?.length ? t('{n} 件', { n: u.fixes.length }) : '—'}</td>
                    <td class="mono small">{short(u.commit)}</td>
                  </tr>
                  {#if !u.commit}
                    <tr class="reason">
                      <td colspan="6">
                        <details>
                          <summary class="small">{t('入らなかった理由: {reason}', { reason: outcomeText[u.validation] ?? u.validation ?? t('不明') })}</summary>
                          {#if u.diagnostic}
                            <div class="small muted">{t('更新ツールが残した、ビルド（{command}）の出力の最後の部分です（最大 40 行）。全体のログは残っていません。', { command: 'mvn clean verify' })}</div>
                            <pre class="diag selectable">{diag(u.diagnostic)}</pre>
                          {:else}
                            <div class="small muted">{t('更新ツールは理由を残していません。')}</div>
                          {/if}
                        </details>
                      </td>
                    </tr>
                  {/if}
                {/each}
              </tbody>
            </table>
          </div>
        </section>
        {#if cr.validation}
          {@const v = cr.validation}
          <section class="card">
            <header><h2>{t('検証（再スキャン）')}</h2><span class="muted small">{time(v.at)}</span></header>
            <div class="body">
              <div class="metrics">
                <div><b class="ok">{v.resolved.length}</b><span>{t('解消')}</span></div>
                <div><b class:warn={v.remaining.length}>{v.remaining.length}</b><span>{t('残存')}</span></div>
                <div><b class:bad={v.introduced.length}>{v.introduced.length}</b><span>{t('新たに入った')}</span></div>
              </div>
              {#if v.notes?.length}
                <ul class="small">{#each v.notes as n, i (i)}<li>{n}</li>{/each}</ul>
              {/if}
            </div>
          </section>
          {#if v.images?.length}
            <section class="card">
              <header><h2>{t('イメージ')}</h2><span class="muted small">{t('検証でビルドし、この digest を全環境へ反映します')}</span></header>
              <div class="flush">
                <table>
                  <thead><tr><th>{t('イメージ')}</th><th>digest</th><th>{t('大きさ')}</th><th>{t('脆弱性（trivy）')}</th><th>{t('判定')}</th></tr></thead>
                  <tbody>
                    {#each v.images as b (b.image)}
                      <tr>
                        <td class="mono">{b.image}</td>
                        <td class="mono small selectable" title={b.digest}>{shortDigest(b.digest)}</td>
                        <td class="small">{bytes(b.size)}</td>
                        <td class="small">
                          {#each severities.filter((s) => b.vulnerabilities?.[s]) as s (s)}
                            <span class="sev-count">{s} {b.vulnerabilities[s]}</span>
                          {:else}<span class="muted">{t('なし')}</span>{/each}
                        </td>
                        <td>
                          {#if b.blocking?.length}
                            <Badge tone="bad" title={b.blocking.join('\n')}>{t('修正版のある脆弱性 {n} 件', { n: b.blocking.length })}</Badge>
                          {:else}<Badge tone="ok">{t('通過')}</Badge>{/if}
                        </td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              </div>
            </section>
          {/if}
        {/if}
        {#if cr.findings.length}
          <section class="card">
            <header><h2>{t('対象の Finding')}</h2><span class="muted small">{t('{n} 件', { n: cr.findings.length })}</span></header>
            <div class="flush scroll-y">
              <table>
                <tbody>
                  {#each cr.findings as f (f.id)}
                    <tr>
                      <td class="mono small" style="white-space:nowrap">{f.vulnerability ?? f.id}</td>
                      <td class="small">{f.title}</td>
                      <td>
                        {#if cr.validation?.resolved.includes(f.id)}<Badge tone="ok">{t('解消')}</Badge>
                        {:else if cr.validation?.remaining.includes(f.id)}<Badge tone="warn">{t('残存')}</Badge>{/if}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          </section>
        {/if}
      {:else if tab === 'diff'}
        <Loader load={loadDiff} deps={[id, diffFile, ui.tick]}>
          {#snippet children(df)}
            <div class="diff-layout">
              <aside class="card">
                <header><h3>{t('コミット')}</h3></header>
                <ol class="commits small">
                  {#each df.commits as c (c.commit)}
                    <li><span class="mono muted">{short(c.commit)}</span> {c.subject}</li>
                  {/each}
                </ol>
                <header class="sub"><h3>{t('ファイル')}</h3>
                  {#if diffFile}<button class="ghost small" onclick={() => (diffFile = '')}>{t('すべて')}</button>{/if}
                </header>
                <ul class="files small">
                  {#each df.files as f (f.path)}
                    <li>
                      <button class="ghost file" class:sel={diffFile === f.path} onclick={() => (diffFile = f.path)}>
                        <Badge tone={f.status === 'A' ? 'ok' : f.status === 'D' ? 'bad' : 'info'}>{f.status}</Badge>
                        <span class="mono grow ellipsis" title={f.old_path ? `${f.old_path} → ${f.path}` : f.path}>{f.path}</span>
                        <span class="add">+{f.additions ?? '?'}</span><span class="del">−{f.deletions ?? '?'}</span>
                      </button>
                    </li>
                  {/each}
                </ul>
              </aside>
              <div class="grow">
                {#if df.truncated}<div class="trunc small">{t('差分が大きいため途中までを表示しています。ファイルを選ぶとそのファイルだけを表示します。')}</div>{/if}
                <DiffView patch={df.patch} />
              </div>
            </div>
          {/snippet}
        </Loader>
      {:else if tab === 'approvals'}
        <section class="card">
          <header><h2>{t('承認')}</h2><span class="muted small">{t('承認は提案のコミット {commit} に対して数えます', { commit: short(cr.head_commit) })}</span></header>
          <div class="flush">
            {#if cr.approvals.length}
              <table>
                <thead><tr><th>{t('承認者')}</th><th>{t('署名')}</th><th>{t('承認したコミット')}</th><th>{t('日時')}</th><th>{t('問題')}</th></tr></thead>
                <tbody>
                  {#each cr.approvals as a (a.file)}
                    <tr>
                      <td>{a.approver}</td>
                      <td>{#if a.signed}<Badge tone="ok" title={a.signer ?? ''}>{t('署名あり')}</Badge>{:else}<Badge tone="warn">{t('署名なし')}</Badge>{/if}</td>
                      <td class="mono small">{short(a.commit)}</td>
                      <td class="small">{time(a.at)}</td>
                      <td class="small">{a.problem ?? '—'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">{t('まだ承認はありません')}</div>
            {/if}
          </div>
        </section>
      {:else}
        <section class="card">
          <header><h2>{t('経緯')}</h2></header>
          <ol class="timeline">
            {#each cr.history as h, n (n)}
              <li>
                <div class="row wrap">
                  {#if h.from}<Badge tone={stateTone[h.from]}>{stateLabel[h.from] ?? h.from}</Badge> →{/if}
                  <Badge tone={stateTone[h.to]}>{stateLabel[h.to] ?? h.to}</Badge>
                  <span class="small muted">{time(h.at)} · {actor(h.actor)}</span>
                </div>
                {#if h.note}<div class="small selectable">{h.note}</div>{/if}
              </li>
            {/each}
          </ol>
        </section>
      {/if}
    </div>

    <Modal bind:open={mergeOpen} title={t('系列のブランチへ取り込む')} confirmLabel={t('push して取り込む')} tone="danger" canConfirm={!!mergePlan?.ready} onconfirm={doMerge}>
      {#if mergePlan?.target}
        <p class="m0">
          {t('提案のコミット {commit} を、リモート {remote}（{url}）のブランチ {branch} へ push します。', { commit: short(cr.head_commit), remote: mergePlan.target.remote, url: mergePlan.target.url, branch: mergePlan.target.branch })}
        </p>
        <p class="m0 small">{t('いまのリモートの {branch}: {before} → 取り込み後: {after}（fast-forward。force はしません）', { branch: mergePlan.target.branch, before: short(mergePlan.target.remote_commit), after: short(cr.head_commit) })}</p>
        <p class="m0 small">{t('数えられる承認: {n} 件', { n: mergePlan.approvals })}</p>
      {/if}
      <p class="m0 small warn-text">{t('リモートへの書き込みです。リリースのタグを付ければ CI が成果物を作ります。取り消すには、元に戻すコミットを別に取り込みます。')}</p>
    </Modal>

    <Modal bind:open={approveOpen} title={t('提案を承認する')} confirmLabel={t('承認する')} canConfirm={!blockedAsProposer(cr)} onconfirm={doApprove}>
      {#if blockedAsProposer(cr)}
        <div class="bad-text small">
          {t('あなた（{id}）はこの提案の提案者です。承認は別の人が行います（git の user.email が提案者と違う人）。1 人で保守するプロジェクトなら、構成の画面のプロジェクトの設定で「提案者自身の承認を認める」を有効にします。', { id: ui.session.actor.id })}
        </div>
      {:else if isProposer(cr)}
        <div class="warn-text small">
          {t('あなた（{id}）はこの提案の提案者です。このプロジェクトは提案者自身の承認を認めているため承認できます。記録には「提案者自身の承認」と残ります。', { id: ui.session.actor.id })}
        </div>
      {/if}
      <p class="m0">
        {t('{id} のコミット {commit} を承認します。承認は管理リポジトリへの署名付きコミットで記録します（git の user.email と署名鍵を使います）。', { id: cr.id, commit: short(cr.head_commit) })}
      </p>
      <p class="m0 small muted">{t('差分・検証結果を確認してから承認してください。')}{cr.self_approval_allowed ? t('このプロジェクトは提案者自身の承認を認めています。') : t('提案者本人（操作主体か git の user.email が同じ人）は承認できません。')}</p>
      <label class="field">{t('コメント（省略可）')}<textarea rows="3" bind:value={approve.comment}></textarea></label>
      <label class="row small"><input type="checkbox" bind:checked={approve.unsigned} /> {t('署名せずに記録する（{note}）', { note: cr.gates?.length ? t('allow_unsigned_approvals の環境でだけ数えます') : t('環境の無いプロジェクトでは反映の条件に使わないため、署名鍵が無ければこちら') })}</label>
    </Modal>

    <Modal
      bind:open={publishOpen}
      title={t('{env} へ反映する', { env: publish?.env })}
      confirmLabel={t('push する')}
      tone={publish?.envInfo?.production ? 'danger' : 'primary'}
      canConfirm={!publish?.envInfo?.production || confirmText === publish?.env}
      onconfirm={doPublish}>
      {#if publish}
        <dl class="props">
          <dt>{t('環境')}</dt><dd>{t('{name}（{id}）', { name: publish.envInfo.name ?? publish.env, id: publish.env })}{#if publish.envInfo.production} <Badge tone="warn">{t('本番')}</Badge>{/if}</dd>
          <dt>{t('コミット')}</dt><dd class="mono">{publish.head}</dd>
          {#if publish.image}
            <dt>{t('イメージ')}</dt>
            <dd>
              <span class="mono">{publish.image.def?.repository ?? publish.image.image}</span>
              <span class="mono small"> @{shortDigest(publish.image.digest)}</span>
              <div class="small muted">
                {publish.image.promoted ? t('{env} と同じ digest にタグを付けます', { env: publish.image.promoted.env }) : t('レジストリへ送ります')}
                {t('（タグ: {tags}）', { tags: (publish.image.tags?.length ? publish.image.tags : ['{env}']).join(', ') })}
              </div>
            </dd>
          {/if}
          {#if publish.target}
            <dt>{t('反映先')}</dt><dd>{publish.target.remote ? t('{name}（{id}）', { name: publish.target.repo, id: publish.target.remote }) : publish.target.repo}</dd>
            <dt>{t('方式')}</dt>
            <dd>
              {modeLabel[publish.target.mode] ?? publish.target.mode}
              {#if publish.target.branch}<span class="mono"> → {publish.target.branch}</span>{/if}
              {#if publish.target.tag_pattern}<span class="mono"> {publish.target.tag_pattern}</span>{/if}
            </dd>
          {/if}
          <dt>{t('承認')}</dt><dd>{publish.gate.approvals} / {publish.gate.required_approvals}</dd>
        </dl>
        <p class="m0 small warn-text">{publish.image ? t('反映先（レジストリ・リモート）へ push します。push の後は CD が動きます。取り消すには別の変更が必要です。') : t('反映先リモートへ push します。push の後は CD が動きます。取り消すには別の変更が必要です。')}</p>
        {#if publish.envInfo.production}
          <label class="field">{t('確認のため環境 ID「{env}」を入力してください', { env: publish.env })}
            <input bind:value={confirmText} autocomplete="off" />
          </label>
        {/if}
      {/if}
    </Modal>

    <Modal bind:open={reviewOpen} title={t('レビュー用 PR を作る')} confirmLabel={t('push して PR を作る')} tone="danger" onconfirm={() => simple(t('レビュー用 PR'), 'change.review')}>
      <p class="m0">
        {t('提案のブランチ {branch} を、リポジトリ {repo} のリモートへ push し、{base} への PR を作ります。', { branch: cr.branch, repo: cr.repo, base: cr.base_branch ?? t('元のブランチ') })}
      </p>
      <p class="m0 small bad-text">{t('git ホスティングへの書き込みです。取り消すには、ホスティングでブランチと PR を消します。')}</p>
    </Modal>
    <Modal bind:open={closeOpen} title={t('提案を取り下げる')} confirmLabel={t('取り下げる')} tone="danger" onconfirm={doClose}>
      <p class="m0">{t('{id} を取り下げます。反映済みの環境はそのままです。', { id: cr.id })}</p>
      <label class="field">{t('理由（省略可）')}<textarea rows="2" bind:value={reason}></textarea></label>
    </Modal>
  {/snippet}
</Loader>

<style>
  .summary.warn-card {
    border-left: 4px solid var(--warn);
  }
  .sev-count {
    display: inline-block;
    margin-right: 8px;
    white-space: nowrap;
  }
  .crumbs {
    margin-bottom: -8px;
  }
  .head {
    display: flex;
    gap: 16px;
    align-items: flex-start;
    flex-wrap: wrap;
  }
  .head h1 {
    margin: 4px 0;
  }
  .actions {
    justify-content: flex-end;
  }
  .pipeline {
    display: flex;
    align-items: stretch;
    gap: 8px;
    padding: 14px 16px;
    overflow-x: auto;
  }
  .stage {
    flex: 1;
    min-width: 170px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface-2);
  }
  .stage.done {
    border-color: color-mix(in srgb, var(--ok) 50%, var(--border));
    background: var(--ok-bg);
  }
  .stage.ready {
    border-color: var(--accent);
    background: var(--accent-bg);
  }
  .stage button {
    align-self: flex-start;
    margin-top: 4px;
  }
  .arrow {
    align-self: center;
    color: var(--fg-3);
  }
  .blockers {
    margin: 2px 0 0;
    padding-left: 16px;
    font-size: 12px;
    color: var(--fg-2);
  }
  .metrics {
    display: flex;
    gap: 32px;
  }
  .metrics div {
    display: flex;
    flex-direction: column;
  }
  .metrics b {
    font-size: 24px;
    font-variant-numeric: tabular-nums;
  }
  .metrics span {
    font-size: 12px;
    color: var(--fg-3);
  }
  b.ok {
    color: var(--ok);
  }
  b.warn {
    color: var(--warn);
  }
  b.bad {
    color: var(--bad);
  }
  .scroll-y {
    max-height: 360px;
  }
  .diff-layout {
    display: grid;
    grid-template-columns: 320px minmax(0, 1fr);
    gap: 16px;
    align-items: start;
  }
  .diff-layout aside {
    position: sticky;
    top: 0;
  }
  .diff-layout header.sub {
    border-top: 1px solid var(--border);
  }
  .commits,
  .files {
    margin: 0;
    padding: 8px 12px 10px 28px;
  }
  .files {
    list-style: none;
    padding-left: 6px;
    max-height: 50vh;
    overflow: auto;
  }
  .commits li {
    margin: 3px 0;
  }
  button.file {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    text-align: left;
    padding: 4px 6px;
  }
  button.file.sel {
    background: var(--accent-bg);
  }
  .add {
    color: var(--ok);
    font-weight: 600;
  }
  .del {
    color: var(--bad);
    font-weight: 600;
  }
  .trunc {
    margin-bottom: 8px;
    padding: 6px 10px;
    border-radius: 6px;
    background: var(--warn-bg);
    color: var(--warn);
  }
  .timeline {
    list-style: none;
    margin: 0;
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .timeline li {
    padding-left: 14px;
    border-left: 2px solid var(--border);
  }
  .m0 {
    margin: 0;
  }
  .wrap-any {
    overflow-wrap: anywhere;
  }
  .warn-text {
    color: var(--warn);
  }
  @media (max-width: 1000px) {
    .diff-layout {
      grid-template-columns: 1fr;
    }
  }
  tr.reason td {
    padding-top: 0;
    border-top: none;
  }
  pre.diag {
    max-height: 320px;
    overflow: auto;
    margin: 4px 0 0;
    padding: 8px;
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    background: var(--bg-subtle, rgba(127, 127, 127, 0.08));
    border-radius: 4px;
  }
</style>
