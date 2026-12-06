<script>
  import Badge from '../components/Badge.svelte';
  import DiffView from '../components/DiffView.svelte';
  import Loader from '../components/Loader.svelte';
  import Modal from '../components/Modal.svelte';
  import Tabs from '../components/Tabs.svelte';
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
  const doMerge = () => act('系列のブランチへの取り込み', 'change.merge', { system: app, change: id }, { inDialog: true });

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
    act('承認', 'change.approve', {
      system: app,
      change: id,
      ...(approve.comment.trim() ? { comment: approve.comment.trim() } : {}),
      ...(approve.unsigned ? { unsigned: true } : {}),
    }, { inDialog: true });

  const doPublish = () => act(`${publish.env} への反映`, 'publish.run', { system: app, change: id, env: publish.env }, { inDialog: true });

  const doClose = () => act('取り下げ', 'change.close', { system: app, change: id, ...(reason.trim() ? { reason: reason.trim() } : {}) }, { inDialog: true });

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
  const outcomeText = {
    INCOMPATIBLE: 'ビルドかテストが通りませんでした（または、新しい Java 向けのクラスを読み込めませんでした）。手で直すか、範囲を狭めて提案し直します',
    INFRA_FAILURE: '依存の取得などの環境の失敗です。もう一度提案すると通ることがあります',
  };
  // 古い記録は改行が ` \n `（バックスラッシュと n）のまま残っている
  const diag = (t) => t.replaceAll(' \\n ', '\n').replaceAll('\\n', '\n');

  const modeLabel = { branch: 'ブランチへ push', mirror: 'ミラー', tag: 'タグを push', 'pull-request': 'PR を作成' };

  const active = (s) => !['verified', 'closed', 'rejected'].includes(s);
</script>

<Loader {load} deps={[ui.project, ui.tick, app, id]}>
  {#snippet children(d)}
    {@const cr = d.cr}
    {@const sm = summarize(cr)}
    <div class="stack">
      <div class="crumbs small"><button class="ghost small" onclick={() => go('changes')}>← 変更の一覧</button></div>
      <header class="head">
        <div class="grow">
          <div class="row wrap">
            <span class="mono muted">{cr.id}</span>
            <Badge tone={stateTone[cr.state]}>{stateLabel[cr.state] ?? cr.state}</Badge>
            {#if cr.validation}
              <Badge
                tone={cr.validation.outcome !== 'passed' ? 'bad' : cr.validation.resolved.length ? 'ok' : 'warn'}
                title="再スキャンによる検証。新しい脆弱性が入っていなければ合格です（脆弱性が直ったかどうかは、解消の数で見ます）">
                検証 {cr.validation.outcome === 'passed' ? '合格' : '不合格'}（解消 {cr.validation.resolved.length}・残存 {cr.validation.remaining.length}）
              </Badge>
            {/if}
          </div>
          <h1>{cr.title}</h1>
          <div class="muted small">
            {cr.system} / {cr.repo}{#if cr.line}{` · 系列 ${cr.line}`}{/if} · 提案 {actor(cr.proposer)} · {time(cr.created_at)} ·
            <span class="mono">{cr.base_branch ?? ''}@{short(cr.base_commit)} → {cr.branch}@{short(cr.head_commit)}</span>
          </div>
          {#if cr.adopted}
            <div class="small">取り込んだ PR #{cr.adopted.id}（{cr.adopted.source_branch} → {cr.adopted.target_branch}）: <span class="mono selectable">{cr.adopted.url}</span></div>
          {/if}
          {#if cr.review}
            <div class="small">レビュー用 PR: <span class="mono selectable">{cr.review.url}</span></div>
          {/if}
        </div>
        <div class="actions row wrap">
          {#if cr.state === 'proposed'}
            <button class="primary" disabled={!!busy} onclick={() => simple('検証', 'change.validate')}>
              {busy === 'change.validate' ? '検証中…' : '検証する'}
            </button>
          {/if}
          {#if !cr.review && !cr.adopted && ['proposed', 'validated', 'approved'].includes(cr.state)}
            <button disabled={!!busy} onclick={() => (reviewOpen = true)} title="提案のブランチをソースのリポジトリへ push し、PR を作る（外部への書き込み）">
              {busy === 'change.review' ? 'PR を作成中…' : 'レビュー用 PR を作る'}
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
              }}>承認する</button>
          {/if}
          {#if cr.publishes.some((p) => !p.verified)}
            <button disabled={!!busy} onclick={() => simple('反映の確認', 'change.verify')}>
              {busy === 'change.verify' ? '確認中…' : '反映を確認'}
            </button>
          {/if}
          {#if active(cr.state)}
            <button
              class="danger"
              disabled={!!busy}
              onclick={() => {
                reason = '';
                closeOpen = true;
              }}>取り下げ</button>
          {/if}
        </div>
      </header>

      <div class="card summary" class:warn-card={cr.findings.length && !sm.fixed}>
        <div class="body small">
          この提案で入る更新: <b>{sm.applied.length} 件</b>{#if sm.applied.length}（{sm.applied.map(sm.name).join('、')}）{/if}。
          直す脆弱性: <b>{sm.fixed} 件</b>{#if cr.findings.length}（このリポジトリの対象 {cr.findings.length} 件のうち）{/if}。
          {#if sm.rejected.length}
            ビルド・テストが通らず入っていない更新: <b>{sm.rejected.length} 件</b>（{sm.rejected.map(sm.name).join('、')}{#if sm.blocked}。直せたはずの脆弱性 {sm.blocked} 件{/if}）。
          {/if}
          {#if cr.findings.length && !sm.fixed}
            <div class="bad-text">この提案では脆弱性は直りません。入らなかった更新は、手で直すか、JDK や更新の範囲を見直して提案し直してください。</div>
          {/if}
        </div>
      </div>

      <!-- 環境ごとの反映（昇格の流れ） -->
      {#if !cr.gates.length}
        {@const merged = cr.publishes.find((p) => !p.env)}
        <section class="card">
          <header><h2>取り込み</h2><span class="muted small">環境を使わないシステムは、承認した提案を系列のブランチへ取り込んで完了です</span></header>
          <div class="body small stack">
            {#if merged}
              <div class="row wrap">
                <Badge tone={merged.verified ? 'ok' : 'accent'}>{merged.verified ? '確認済み' : '取り込み済み'}</Badge>
                <span class="mono">{merged.remote} {merged.git_ref.replace('refs/heads/', '')} ← {short(merged.commit)}</span>
                <span class="muted">{time(merged.at)} · {actor(merged.actor)}</span>
              </div>
              <div class="mono muted selectable wrap-any">{merged.url}</div>
              {#if !merged.verified}<div>「反映を確認」で、リモートの {merged.git_ref.replace('refs/heads/', '')} が取り込んだコミットを指しているか確かめます。</div>{/if}
            {:else if cr.state === 'approved'}
              {#await checkMerge()}
                <div class="muted">リモートのブランチを確かめています…</div>
              {:then m}
                <div>
                  提案のコミット <span class="mono">{short(cr.head_commit)}</span> を、リモート
                  <span class="mono">{m.target?.remote}</span> のブランチ <span class="mono">{m.target?.branch}</span> へ fast-forward で push します（force はしません）。
                </div>
                {#if m.target}<div class="mono muted selectable wrap-any">{m.target.url}（いま {short(m.target.remote_commit)}）</div>{/if}
                {#if m.ready}
                  <div><button class="primary" disabled={!!busy} onclick={openMerge}>{m.target.branch} へ取り込む</button></div>
                {:else}
                  <ul class="blockers">{#each m.blockers as b, n (n)}<li>{b}</li>{/each}</ul>
                {/if}
              {:catch e}
                <div class="bad-text">確かめられません: {e.message}</div>
              {/await}
            {:else if ['proposed', 'validated'].includes(cr.state)}
              <div class="muted">承認されると、提案のコミットを系列のブランチ <span class="mono">{cr.base_branch}</span> へ取り込めます（fast-forward で push。force はしません）。</div>
            {:else}
              <div class="muted">この提案は取り込みません（{stateLabel[cr.state] ?? cr.state}）。</div>
            {/if}
          </div>
        </section>
      {:else}
      <section class="card">
        <header><h2>反映</h2><span class="muted small">昇格の順に反映します。反映先リモートへの push で完了です</span></header>
        <div class="pipeline">
          {#each cr.gates as g, i (g.env)}
            {@const env = d.envs.find((e) => e.id === g.env)}
            {@const pub = cr.publishes.find((p) => p.env === g.env)}
            <div class="stage" class:done={!!pub} class:ready={g.ready && !pub}>
              <div class="row spread">
                <strong>{env?.name ?? g.env}</strong>
                {#if env?.production}<Badge tone="warn">本番</Badge>{/if}
              </div>
              <div class="small muted mono">{g.env}</div>
              <div class="small">承認 {g.approvals} / {g.required_approvals}</div>
              {#if pub}
                <div class="small">
                  <Badge tone={pub.verified ? 'ok' : 'accent'}>{pub.verified ? '確認済み' : '反映済み'}</Badge>
                </div>
                <div class="small mono ellipsis" title={pub.release ?? pub.git_ref}>{pub.release ?? pub.git_ref}</div>
                {#if pub.image}
                  <div class="small mono ellipsis" title="{pub.image.repository}@{pub.image.digest}">
                    {pub.image.tags.join(', ')} @{shortDigest(pub.image.digest)}{pub.image.pushed ? '' : '（タグのみ）'}
                  </div>
                {/if}
                <div class="small muted">{time(pub.at)} · {actor(pub.actor)}</div>
              {:else if g.ready}
                <button class="primary small" disabled={!!busy} onclick={() => openPublish(d, g)}>{g.env} へ反映</button>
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
          { id: 'summary', label: '内容', count: cr.updates.length },
          { id: 'diff', label: '差分' },
          { id: 'approvals', label: '承認', count: cr.approvals.length },
          { id: 'history', label: '経緯', count: cr.history.length },
        ]} />

      {#if tab === 'summary'}
        <section class="card">
          <header><h2>更新</h2></header>
          <div class="flush">
            <table>
              <thead><tr><th>対象</th><th>現在 → 更新後</th><th>分類</th><th>ビルド</th><th>修正する脆弱性</th><th>コミット</th></tr></thead>
              <tbody>
                {#each cr.updates as u, n (n)}
                  <tr>
                    <td class="mono">{u.target}</td>
                    <td class="mono small">{u.current} → <b>{u.candidate}</b></td>
                    <td class="small">{u.classification ?? '—'}</td>
                    <td>
                      {#if u.commit}<Badge tone="ok">{u.validation ?? '通過'}</Badge>{:else}<Badge tone="bad" title={u.diagnostic ?? ''}>{u.validation ?? '不採用'}</Badge>{/if}
                    </td>
                    <td class="small">{u.fixes?.length ? `${u.fixes.length} 件` : '—'}</td>
                    <td class="mono small">{short(u.commit)}</td>
                  </tr>
                  {#if !u.commit}
                    <tr class="reason">
                      <td colspan="6">
                        <details>
                          <summary class="small">入らなかった理由: {outcomeText[u.validation] ?? u.validation ?? '不明'}</summary>
                          {#if u.diagnostic}
                            <div class="small muted">更新ツールが残した、ビルド（mvn clean verify）の出力の最後の部分です（最大 40 行）。全体のログは残っていません。</div>
                            <pre class="diag selectable">{diag(u.diagnostic)}</pre>
                          {:else}
                            <div class="small muted">更新ツールは理由を残していません。</div>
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
            <header><h2>検証（再スキャン）</h2><span class="muted small">{time(v.at)}</span></header>
            <div class="body">
              <div class="metrics">
                <div><b class="ok">{v.resolved.length}</b><span>解消</span></div>
                <div><b class:warn={v.remaining.length}>{v.remaining.length}</b><span>残存</span></div>
                <div><b class:bad={v.introduced.length}>{v.introduced.length}</b><span>新たに入った</span></div>
              </div>
              {#if v.notes?.length}
                <ul class="small">{#each v.notes as n, i (i)}<li>{n}</li>{/each}</ul>
              {/if}
            </div>
          </section>
          {#if v.images?.length}
            <section class="card">
              <header><h2>イメージ</h2><span class="muted small">検証でビルドし、この digest を全環境へ反映します</span></header>
              <div class="flush">
                <table>
                  <thead><tr><th>イメージ</th><th>digest</th><th>大きさ</th><th>脆弱性（trivy）</th><th>判定</th></tr></thead>
                  <tbody>
                    {#each v.images as b (b.image)}
                      <tr>
                        <td class="mono">{b.image}</td>
                        <td class="mono small selectable" title={b.digest}>{shortDigest(b.digest)}</td>
                        <td class="small">{bytes(b.size)}</td>
                        <td class="small">
                          {#each severities.filter((s) => b.vulnerabilities?.[s]) as s (s)}
                            <span class="sev-count">{s} {b.vulnerabilities[s]}</span>
                          {:else}<span class="muted">なし</span>{/each}
                        </td>
                        <td>
                          {#if b.blocking?.length}
                            <Badge tone="bad" title={b.blocking.join('\n')}>修正版のある脆弱性 {b.blocking.length} 件</Badge>
                          {:else}<Badge tone="ok">通過</Badge>{/if}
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
            <header><h2>対象の Finding</h2><span class="muted small">{cr.findings.length} 件</span></header>
            <div class="flush scroll-y">
              <table>
                <tbody>
                  {#each cr.findings as f (f.id)}
                    <tr>
                      <td class="mono small" style="white-space:nowrap">{f.vulnerability ?? f.id}</td>
                      <td class="small">{f.title}</td>
                      <td>
                        {#if cr.validation?.resolved.includes(f.id)}<Badge tone="ok">解消</Badge>
                        {:else if cr.validation?.remaining.includes(f.id)}<Badge tone="warn">残存</Badge>{/if}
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
                <header><h3>コミット</h3></header>
                <ol class="commits small">
                  {#each df.commits as c (c.commit)}
                    <li><span class="mono muted">{short(c.commit)}</span> {c.subject}</li>
                  {/each}
                </ol>
                <header class="sub"><h3>ファイル</h3>
                  {#if diffFile}<button class="ghost small" onclick={() => (diffFile = '')}>すべて</button>{/if}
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
                {#if df.truncated}<div class="trunc small">差分が大きいため途中までを表示しています。ファイルを選ぶとそのファイルだけを表示します。</div>{/if}
                <DiffView patch={df.patch} />
              </div>
            </div>
          {/snippet}
        </Loader>
      {:else if tab === 'approvals'}
        <section class="card">
          <header><h2>承認</h2><span class="muted small">承認は提案のコミット {short(cr.head_commit)} に対して数えます</span></header>
          <div class="flush">
            {#if cr.approvals.length}
              <table>
                <thead><tr><th>承認者</th><th>署名</th><th>承認したコミット</th><th>日時</th><th>問題</th></tr></thead>
                <tbody>
                  {#each cr.approvals as a (a.file)}
                    <tr>
                      <td>{a.approver}</td>
                      <td>{#if a.signed}<Badge tone="ok" title={a.signer ?? ''}>署名あり</Badge>{:else}<Badge tone="warn">署名なし</Badge>{/if}</td>
                      <td class="mono small">{short(a.commit)}</td>
                      <td class="small">{time(a.at)}</td>
                      <td class="small">{a.problem ?? '—'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">まだ承認はありません</div>
            {/if}
          </div>
        </section>
      {:else}
        <section class="card">
          <header><h2>経緯</h2></header>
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

    <Modal bind:open={mergeOpen} title="系列のブランチへ取り込む" confirmLabel="push して取り込む" tone="danger" canConfirm={!!mergePlan?.ready} onconfirm={doMerge}>
      {#if mergePlan?.target}
        <p class="m0">
          提案のコミット <span class="mono">{short(cr.head_commit)}</span> を、リモート <span class="mono">{mergePlan.target.remote}</span>
          （<span class="mono selectable wrap-any">{mergePlan.target.url}</span>）のブランチ <span class="mono">{mergePlan.target.branch}</span> へ push します。
        </p>
        <p class="m0 small">いまのリモートの <span class="mono">{mergePlan.target.branch}</span>: <span class="mono">{short(mergePlan.target.remote_commit)}</span> → 取り込み後: <span class="mono">{short(cr.head_commit)}</span>（fast-forward。force はしません）</p>
        <p class="m0 small">数えられる承認: {mergePlan.approvals} 件</p>
      {/if}
      <p class="m0 small warn-text">リモートへの書き込みです。リリースのタグを付ければ CI が成果物を作ります。取り消すには、元に戻すコミットを別に取り込みます。</p>
    </Modal>

    <Modal bind:open={approveOpen} title="提案を承認する" confirmLabel="承認する" canConfirm={!blockedAsProposer(cr)} onconfirm={doApprove}>
      {#if blockedAsProposer(cr)}
        <div class="bad-text small">
          あなた（{ui.session.actor.id}）はこの提案の提案者です。承認は別の人が行います（git の user.email が提案者と違う人）。
          1 人で保守するプロジェクトなら、構成の画面のプロジェクトの設定で「提案者自身の承認を認める」を有効にします。
        </div>
      {:else if isProposer(cr)}
        <div class="warn-text small">
          あなた（{ui.session.actor.id}）はこの提案の提案者です。このプロジェクトは提案者自身の承認を認めているため承認できます。記録には「提案者自身の承認」と残ります。
        </div>
      {/if}
      <p class="m0">
        <span class="mono">{cr.id}</span> のコミット <span class="mono">{short(cr.head_commit)}</span> を承認します。
        承認は管理リポジトリへの <b>署名付きコミット</b> で記録します（git の user.email と署名鍵を使います）。
      </p>
      <p class="m0 small muted">差分・検証結果を確認してから承認してください。{cr.self_approval_allowed ? 'このプロジェクトは提案者自身の承認を認めています。' : '提案者本人（操作主体か git の user.email が同じ人）は承認できません。'}</p>
      <label class="field">コメント（省略可）<textarea rows="3" bind:value={approve.comment}></textarea></label>
      <label class="row small"><input type="checkbox" bind:checked={approve.unsigned} /> 署名せずに記録する（{cr.gates?.length ? 'allow_unsigned_approvals の環境でだけ数えます' : '環境の無いプロジェクトでは反映の条件に使わないため、署名鍵が無ければこちら'}）</label>
    </Modal>

    <Modal
      bind:open={publishOpen}
      title="{publish?.env} へ反映する"
      confirmLabel="push する"
      tone={publish?.envInfo?.production ? 'danger' : 'primary'}
      canConfirm={!publish?.envInfo?.production || confirmText === publish?.env}
      onconfirm={doPublish}>
      {#if publish}
        <dl class="props">
          <dt>環境</dt><dd>{publish.envInfo.name ?? publish.env}（{publish.env}）{#if publish.envInfo.production} <Badge tone="warn">本番</Badge>{/if}</dd>
          <dt>コミット</dt><dd class="mono">{publish.head}</dd>
          {#if publish.image}
            <dt>イメージ</dt>
            <dd>
              <span class="mono">{publish.image.def?.repository ?? publish.image.image}</span>
              <span class="mono small"> @{shortDigest(publish.image.digest)}</span>
              <div class="small muted">
                {publish.image.promoted ? `${publish.image.promoted.env} と同じ digest にタグを付けます` : 'レジストリへ送ります'}
                （タグ: <span class="mono">{(publish.image.tags?.length ? publish.image.tags : ['{env}']).join(', ')}</span>）
              </div>
            </dd>
          {/if}
          {#if publish.target}
            <dt>反映先</dt><dd>{publish.target.repo}{publish.target.remote ? `（${publish.target.remote}）` : ''}</dd>
            <dt>方式</dt>
            <dd>
              {modeLabel[publish.target.mode] ?? publish.target.mode}
              {#if publish.target.branch}<span class="mono"> → {publish.target.branch}</span>{/if}
              {#if publish.target.tag_pattern}<span class="mono"> {publish.target.tag_pattern}</span>{/if}
            </dd>
          {/if}
          <dt>承認</dt><dd>{publish.gate.approvals} / {publish.gate.required_approvals}</dd>
        </dl>
        <p class="m0 small warn-text">反映先{publish.image ? '（レジストリ・リモート）' : 'リモート'}へ push します。push の後は CD が動きます。取り消すには別の変更が必要です。</p>
        {#if publish.envInfo.production}
          <label class="field">確認のため環境 ID「{publish.env}」を入力してください
            <input bind:value={confirmText} autocomplete="off" />
          </label>
        {/if}
      {/if}
    </Modal>

    <Modal bind:open={reviewOpen} title="レビュー用 PR を作る" confirmLabel="push して PR を作る" tone="danger" onconfirm={() => simple('レビュー用 PR', 'change.review')}>
      <p class="m0">
        提案のブランチ <span class="mono">{cr.branch}</span> を、リポジトリ <span class="mono">{cr.repo}</span> のリモートへ <b>push</b> し、
        <span class="mono">{cr.base_branch ?? '元のブランチ'}</span> への PR を作ります。
      </p>
      <p class="m0 small bad-text">git ホスティングへの書き込みです。取り消すには、ホスティングでブランチと PR を消します。</p>
    </Modal>
    <Modal bind:open={closeOpen} title="提案を取り下げる" confirmLabel="取り下げる" tone="danger" onconfirm={doClose}>
      <p class="m0">{cr.id} を取り下げます。反映済みの環境はそのままです。</p>
      <label class="field">理由（省略可）<textarea rows="2" bind:value={reason}></textarea></label>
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
