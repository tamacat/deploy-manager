<script>
  // 構成: プロジェクトの管理の枠組み（システム・リポジトリ・系列・成果物・環境・接続・ロール）と、
  // 設定の進み具合・誤りを 1 か所で見る。project.structure を呼ぶだけ。
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import Tabs from '../components/Tabs.svelte';
  import { time } from '../lib/format.js';
  import { lineStatusLabel, lineStatusTone } from '../lib/inventory.js';
  import Modal from '../components/Modal.svelte';
  import ForgeForm from '../components/ForgeForm.svelte';
  import SourceForm from '../components/SourceForm.svelte';
  import ProbeResult from '../components/ProbeResult.svelte';
  import EnvForm from '../components/EnvForm.svelte';
  import DeployForm from '../components/DeployForm.svelte';
  import StoreForm from '../components/StoreForm.svelte';
  import StoreProbe from '../components/StoreProbe.svelte';
  import LineForm from '../components/LineForm.svelte';
  import ArtifactForm from '../components/ArtifactForm.svelte';
  import { run } from '../lib/api.js';
  import { act, call, go, ui } from '../lib/state.svelte.js';

  // 他の画面から「構成の画面を開く」（{ system }）で来たら、システムのタブのそのシステムを開く
  const focus = ui.filter?.system ?? '';
  let tab = $state(focus ? 'systems' : 'overview');
  function scrollToFocus(node, id) {
    if (id === focus) setTimeout(() => node.scrollIntoView({ block: 'start' }), 0);
  }

  const load = () => call('project.structure');

  // ---- 設定の変更（S2）。書き込みは管理リポジトリの TOML（コメントは残す）と、git ならコミット
  let projForm = $state({ open: false, name: '', description: '', self_approval: false });
  const editProject = (p) =>
    (projForm = { open: true, name: p.name ?? '', description: p.description ?? '', self_approval: !!p.self_approval });
  async function saveProject() {
    await act('プロジェクトの設定', 'project.update', { name: projForm.name, description: projForm.description, self_approval: projForm.self_approval }, { inDialog: true });
    ui.projects = await run('project.list');
  }

  // mode: create | edit。envs は選んだ環境の ID（全部選べば「プロジェクトの全環境」として書かない）
  let sysForm = $state({ open: false, mode: 'create', id: '', name: '', description: '', envs: [] });
  const sysIdOk = $derived(/^[a-z0-9][a-z0-9_-]*$/.test(sysForm.id));
  const newSystem = (d) =>
    (sysForm = { open: true, mode: 'create', id: '', name: '', description: '', envs: d.environments.map((e) => e.id) });
  const editSystem = (a) =>
    (sysForm = { open: true, mode: 'edit', id: a.id, name: a.name ?? '', description: a.description ?? '', envs: [...a.envs] });
  async function saveSystem(d) {
    const input = { system: sysForm.id, name: sysForm.name, description: sysForm.description };
    if (d.environments.length) input.envs = d.environments.map((e) => e.id).filter((e) => sysForm.envs.includes(e)).join(',');
    if (sysForm.mode === 'create') {
      await act(`システム ${sysForm.id} の追加`, 'system.create', input, { inDialog: true });
      tab = 'systems';
    } else {
      await act(`システム ${sysForm.id} の変更`, 'system.update', input, { inDialog: true });
    }
  }
  const toggleEnv = (id, on) => (sysForm.envs = on ? [...sysForm.envs, id] : sysForm.envs.filter((e) => e !== id));

  // 削除・外すの確認（システム・接続・ソースで共通）
  let confirmForm = $state({ open: false, title: '', body: '', note: '', label: '削除する', run: null });
  const ask = (title, body, note, run, label = '削除する') => (confirmForm = { open: true, title, body, note, run, label });
  const deleteSystem = (a, d) =>
    ask(
      `システム ${a.id} を削除`,
      `「${a.name ?? a.id}」の設定（systems/${a.id}/ の下すべて。デプロイ管理・環境ごとの設定を含む）を削除します。`,
      `変更・承認・台帳などの記録があるシステムは、経緯を残すため削除できません。${
        d.management.git ? '削除はコミットするので、git の履歴から戻せます。' : '管理リポジトリが git ではないため、削除すると戻せません。'
      }`,
      () => act(`システム ${a.id} の削除`, 'system.delete', { system: a.id }, { inDialog: true }),
    );
  const deleteForge = (f) =>
    ask(
      `接続 ${f.id} を削除`,
      `git ホスティングとの接続 ${f.id}（forges/${f.id}.toml）を削除します。`,
      '使っているリポジトリ（ソース管理・デプロイ管理）がある接続は削除できません。',
      () => act(`接続 ${f.id} の削除`, 'forge.delete', { forge: f.id }, { inDialog: true }),
    );
  const deleteSource = (a, r) =>
    ask(
      `ソース ${r.id} を外す`,
      `システム ${a.id} のソース管理から、リポジトリ ${r.id} の連携を外します（system.toml の [[source]] を消します。リポジトリそのものは消しません）。`,
      '系列・イメージ・デプロイ管理・変更の記録が参照しているリポジトリは外せません。',
      () => act(`ソース ${r.id} を外す`, 'source.delete', { system: a.id, source: r.id }, { inDialog: true }),
      '外す',
    );

  // 接続・ソースの追加と変更（ダイアログは部品に分ける）
  let forgeForm = $state({ open: false, forge: null });
  let sourceForm = $state({ open: false, system: '', source: null });

  // 環境（S4）: 追加・変更はダイアログ、並びは ↑↓、削除は確認のあと
  let envForm = $state({ open: false, env: null });
  const moveEnv = (d, n, delta) => {
    const ids = d.environments.map((e) => e.id);
    [ids[n], ids[n + delta]] = [ids[n + delta], ids[n]];
    act('環境の並べ替え', 'env.order', { order: ids.join(',') });
  };
  // 系列の並び（表示の順だけ。system.toml の [[line]] の塊を並べ替える）
  const moveLine = (a, n, delta) => {
    const ids = a.lines.map((l) => l.id);
    [ids[n], ids[n + delta]] = [ids[n + delta], ids[n]];
    act('系列の並べ替え', 'line.order', { system: a.id, order: ids.join(',') });
  };
  const deleteEnv = (e) =>
    ask(
      `環境 ${e.id} を削除`,
      `環境 ${e.id}（envs/${e.id}.toml と project.toml の environments の 1 件）を削除します。`,
      'デプロイ管理・システムの使う環境・設定の overlay・台帳が参照している環境は削除できません。先にそれらを外してください。',
      () => act(`環境 ${e.id} の削除`, 'env.delete', { env: e.id }, { inDialog: true }),
    );
  // デプロイ管理（S4）
  let deployForm = $state({ open: false, system: null, dp: null });
  const deleteDeploy = (a, dp) =>
    ask(
      `${a.id} の環境 ${dp.env} のデプロイ管理を外す`,
      `systems/${a.id}/deploy/${dp.env}.toml を消します。この環境へは反映できなくなります（変更の記録は残ります）。`,
      '反映先のリポジトリそのものは変えません。',
      () => act(`${a.id} の環境 ${dp.env} のデプロイ管理を外す`, 'deploy.delete', { system: a.id, env: dp.env }, { inDialog: true }),
      '外す',
    );
  async function probeDeploy(a, dp) {
    const key = `deploy/${a.id}/${dp.env}`;
    probes[key] = { busy: true };
    try {
      probes[key] = await call('deploy.test', { system: a.id, env: dp.env });
    } catch (e) {
      probes[key] = { failed: e.message };
    }
  }

  // 置き場・系列・成果物（S5）
  let storeForm = $state({ open: false, kind: 'registry', store: null });
  const deleteStore = (kind, s) =>
    ask(
      `${kind === 'registry' ? 'レジストリ' : 'Maven の置き場'} ${s.id} を削除`,
      `${kind === 'registry' ? 'registries' : 'channels'}/${s.id}.toml を削除します。`,
      '使っている成果物・イメージがある置き場は削除できません。',
      () => act(`${s.id} の削除`, `${kind}.delete`, { [kind]: s.id }, { inDialog: true }),
    );
  async function probeStore(kind, s) {
    const key = `${kind}/${s.id}`;
    probes[key] = { busy: true };
    try {
      probes[key] = await call(`${kind}.test`, { [kind]: s.id });
    } catch (e) {
      probes[key] = { failed: e.message };
    }
  }
  let lineForm = $state({ open: false, system: null, line: null, base: null });
  let artifactForm = $state({ open: false, system: null, line: null, artifact: null });
  const deleteLine = (a, l) =>
    ask(
      `系列 ${l.id} を削除`,
      `システム ${a.id} の系列 ${l.id}（system.toml の [[line]] と、その成果物）を削除します。`,
      'デプロイ管理・変更の記録が参照している系列は削除できません。集めた状態の記録は残ります。',
      () => act(`系列 ${l.id} の削除`, 'line.delete', { system: a.id, line: l.id }, { inDialog: true }),
    );
  const deleteArtifact = (a, l, x) =>
    ask(
      `成果物 ${x.id} を外す`,
      `系列 ${l.id} から成果物 ${x.id}（${x.kind === 'maven' ? x.coordinates : `${x.registry}/${x.repository}`}）を外します。`,
      '置き場の成果物そのものは消しません。',
      () => act(`成果物 ${x.id} を外す`, 'artifact.delete', { system: a.id, line: l.id, artifact: x.id }, { inDialog: true }),
      '外す',
    );

  // 「確かめる」の結果（キー: forge/<id> か source/<system>/<id> か deploy/<system>/<env> か registry|channel/<id>）
  let probes = $state({});
  async function probeForge(f) {
    const key = `forge/${f.id}`;
    probes[key] = { busy: true };
    try {
      probes[key] = await call('forge.test', { forge: f.id });
    } catch (e) {
      probes[key] = { failed: e.message };
    }
  }
  async function probeSource(a, r) {
    const key = `source/${a.id}/${r.id}`;
    probes[key] = { busy: true };
    try {
      probes[key] = await call('source.test', { system: a.id, source: r.id });
    } catch (e) {
      probes[key] = { failed: e.message };
    }
  }

  // コミットするかどうかの説明（管理リポジトリが git でなければ書くだけ）
  const commitNote = (d) =>
    d.management.git
      ? '保存すると管理リポジトリにコミットします。'
      : '管理リポジトリが git ではないため、ファイルを書き換えるだけでコミットはしません。';

  // 設定の順序と、それぞれが何に使われるか
  const usage = {
    project: '管理リポジトリ（設定・変更の記録・承認・台帳を git で共有する）',
    forges: 'リポジトリの clone、PR と CI の読み取り、反映の push に使う',
    systems: '管理の単位。ソース管理（系列・成果物）と、環境ごとのデプロイ管理をまとめる',
    repos: 'ソース管理（system.toml の [[source]]）は観測・スキャン・更新の提案の対象。デプロイ管理（deploy/<環境>.toml の [git]）は承認後に反映する先',
    environments: '反映の順序（昇格）、必要な承認の数、反映できるロール',
    lines: '版ごとのブランチ。状態の観測と更新の提案の単位',
    artifacts: '系列から出る Maven の版・イメージ。リリースとの対応を検査する',
    roles: '誰が提案・承認・反映できるか',
  };
  const stateMark = { done: '✓', todo: '!', skipped: '–', optional: '·' };
  const stateTone = { done: 'ok', todo: 'bad', skipped: 'muted', optional: 'muted' };
  const stateText = { done: '設定済み', todo: '要設定', skipped: '使わない', optional: '任意' };
  const forgeLabel = {
    github: 'GitHub',
    'azure-devops': 'Azure DevOps',
    codecommit: 'CodeCommit',
    gitlab: 'GitLab',
    bitbucket: 'Bitbucket',
    generic: '汎用 git',
  };
  const authLabel = {
    none: '認証なし',
    entra: 'Entra ID',
    sigv4: 'AWS IAM',
    token: 'トークン',
    'git-credential': 'git の資格情報',
    ssh: 'SSH',
  };
  const supportTone = { available: 'ok', partial: 'warn', planned: 'muted', unsupported: 'muted' };
  const capLabel = {
    git: 'git',
    pull_request: 'PR',
    approval_read: '承認の読み取り',
    branch_protection_read: 'ブランチ保護',
    ci_status_read: 'CI',
    commit_signature: '署名',
  };

  // 反映の書き方（どのブランチ・タグへ）。リポジトリは where で出す
  const how = (t) => (t.mode === 'tag' ? `タグ ${t.tag_pattern ?? ''}` : `${t.mode === 'pull-request' ? 'PR で ' : ''}${t.branch ?? '既定のブランチ'}`);
  // 反映先のリポジトリ: ソース管理のリポジトリか、デプロイ管理で連携した別のリポジトリ
  const deployRepo = (a, t) => (t ? a.deploy_repos.find((r) => r.id === t.repo) : null);
  const remoteText = (r) => r.remotes.map((m) => `${forgeLabel[m.forge_kind] ?? m.forge}: ${m.path}`).join(', ');
  const usedText = (u) => [u.system, u.repo ?? u.line, u.artifact ?? u.image].filter(Boolean).join(' / ');
</script>

<div class="stack">
  <Loader {load} deps={[ui.project, ui.tick]}>
    {#snippet children(d)}
      {@const s = d.summary}
      <header class="row spread wrap">
        <div>
          <h1>
            {d.project.name ?? d.project.id} <span class="muted small mono">{d.project.id}</span>
            <button type="button" class="ghost small" onclick={() => editProject(d.project)} title="表示名・説明・承認の決まりを変える">編集</button>
          </h1>
          {#if d.project.description}<div class="muted">{d.project.description}</div>{/if}
          {#if d.project.self_approval}<div class="small muted">承認: 提案者自身の承認を認める（1 人で保守）</div>{/if}
        </div>
        <div class="row wrap">
          {#if s.errors}<Badge tone="bad">誤り {s.errors}</Badge>{/if}
          {#if s.warnings}<Badge tone="warn">注意 {s.warnings}</Badge>{/if}
          {#if !s.errors && !s.warnings}<Badge tone="ok">設定の誤りなし</Badge>{/if}
        </div>
      </header>

      <Tabs
        tabs={[
          { id: 'overview', label: '概要' },
          { id: 'systems', label: 'システム', count: s.systems },
          { id: 'envs', label: '環境', count: s.environments },
          { id: 'conn', label: '接続', count: s.connections },
          { id: 'roles', label: 'ロール', count: d.roles.assign.length },
          { id: 'issues', label: '誤り・注意', count: d.issues.length },
        ]}
        bind:active={tab} />

      {#if tab === 'overview'}
        <div class="grid2">
          <section class="card">
            <header><h2>設定の進み具合</h2><span class="small muted">上から順に設定します</span></header>
            <div class="flush">
              <table>
                <tbody>
                  {#each d.setup as st, n (st.id)}
                    <tr>
                      <td class="num muted">{n + 1}</td>
                      <td class="nowrap"><Badge tone={stateTone[st.state]}>{stateMark[st.state]} {stateText[st.state]}</Badge></td>
                      <td>
                        <div><strong>{st.label}</strong> <span class="small">{st.detail}</span></div>
                        <div class="small muted">{usage[st.id]}</div>
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          </section>

          <section class="card">
            <header><h2>管理リポジトリ</h2></header>
            <div class="body">
              <dl class="props">
                <dt>場所</dt><dd class="mono small selectable">{d.project.root}</dd>
                <dt>git</dt>
                <dd>
                  {#if !d.management.git}
                    <Badge tone="bad">git リポジトリではない</Badge>
                    <div class="small muted">変更・承認・台帳はコミットで記録するため、更新の操作には git が必要です</div>
                  {:else if !d.management.own_repository}
                    <Badge tone="warn">別のリポジトリの中</Badge>
                    <div class="small muted mono selectable">{d.management.toplevel}</div>
                  {:else}
                    <Badge tone="ok">git</Badge>
                    <span class="mono small">{d.management.branch ?? '—'}</span>
                    {#if d.management.changes}<Badge tone="warn">未コミット {d.management.changes}</Badge>{/if}
                  {/if}
                </dd>
                {#if d.management.git}
                  <dt>最新のコミット</dt>
                  <dd class="small"><span class="mono">{d.management.commit?.slice(0, 10)}</span> {time(d.management.date)} {d.management.subject}</dd>
                  <dt>共有先</dt>
                  <dd class="mono small selectable">
                    {#each d.management.remotes as r (r.name)}<div>{r.name}: {r.url}</div>{:else}<span class="muted">なし（手元だけ）</span>{/each}
                  </dd>
                {/if}
                <dt>ワークスペース</dt><dd class="mono small selectable">{d.workspace}</dd>
              </dl>
            </div>
          </section>
        </div>

        <section class="card">
          <header>
            <h2>全体の構成</h2>
            <span class="row">
              <span class="small muted">システム → ソース管理（リポジトリ → 系列 → 成果物）・デプロイ管理（環境ごとの反映先）</span>
              <button type="button" class="small" onclick={() => newSystem(d)}>＋ システムを追加</button>
            </span>
          </header>
          <div class="body tree">
            {#each d.systems as a (a.id)}
              <div class="app">
                <div class="row wrap">
                  <strong>{a.name ?? a.id}</strong> <span class="mono small muted">{a.id}</span>
                  {#if a.issues.length}<Badge tone={a.issues.some((i) => i.level === 'error') ? 'bad' : 'warn'}>誤り・注意 {a.issues.length}</Badge>{/if}
                </div>
                <div class="small muted section">ソース管理</div>
                <ul>
                  {#each a.sources as r (r.id)}
                    <li>
                      <span class="mono">{r.id}</span>
                      <span class="small muted">{remoteText(r)}</span>
                      {#if r.checkout?.cloned}<Badge tone="ok">手元にあり</Badge>{:else}<Badge tone="warn">未取得</Badge>{/if}
                      {#if r.lines.length}
                        <ul>
                          {#each a.lines.filter((l) => l.repo === r.id) as l (l.id)}
                            <li>
                              <span class="mono">{l.id}</span>
                              <span class="small muted">@{l.branch ?? '既定のブランチ'}</span>
                              <Badge tone={lineStatusTone[l.status]}>{lineStatusLabel[l.status] ?? l.status}</Badge>
                              {#if l.artifacts.length}<span class="small">成果物 {l.artifacts.map((x) => x.id).join(', ')}</span>{/if}
                            </li>
                          {/each}
                        </ul>
                      {/if}
                    </li>
                  {:else}
                    <li class="bad-text small">ソース管理のリポジトリがありません</li>
                  {/each}
                </ul>
                {#if a.deployments.length}
                  <div class="small muted section">デプロイ管理</div>
                  <ul>
                    {#each a.deployments as dp (dp.env)}
                      {@const other = deployRepo(a, dp.target)}
                      <li class="small">
                        <span class="mono">{dp.env}</span> →
                        {#if !dp.target && !dp.image}
                          <span class="muted">反映先なし</span>
                        {/if}
                        {#if dp.target}
                          {#if other}
                            <span>{remoteText(other)}</span>
                          {:else}
                            <span>ソース <span class="mono">{dp.target.repo}</span></span>
                          {/if}
                          <span class="muted">の {how(dp.target)}</span>
                          {#if other}
                            {#if other.checkout?.cloned}<Badge tone="ok">手元にあり</Badge>{:else}<Badge tone="warn">未取得</Badge>{/if}
                          {/if}
                        {/if}
                        {#if dp.image}<span class="muted">· イメージ {dp.image.image}</span>{/if}
                      </li>
                    {/each}
                  </ul>
                {/if}
              </div>
            {:else}
              <div class="empty">
                システムがありません。システムは管理の単位です。追加してから、ソース管理（リポジトリ）とデプロイ管理（環境ごとの反映先）を連携させます。
              </div>
            {/each}
          </div>
        </section>
      {:else if tab === 'systems'}
        <div class="row spread">
          <span class="small muted">システムは管理の単位です。名前と使う環境を決め、ソース管理とデプロイ管理を連携させます。</span>
          <button type="button" class="primary" onclick={() => newSystem(d)}>＋ システムを追加</button>
        </div>
        {#each d.systems as a (a.id)}
          <section class="card" class:focus={a.id === focus} use:scrollToFocus={a.id}>
            <header>
              <div class="row wrap">
                <h2>{a.name ?? a.id}</h2>
                <span class="mono small muted">{a.id}</span>
                {#if a.envs.length}<span class="small muted">環境: {a.envs.join(' → ')}</span>{/if}
              </div>
              <span class="row">
                <span class="mono small muted" title="設定ファイル">{a.dir}</span>
                <button type="button" class="small" onclick={() => editSystem(a)}>編集</button>
                <button type="button" class="small danger" onclick={() => deleteSystem(a, d)}>削除</button>
              </span>
            </header>
            <div class="body stack">
              {#if a.description}<div class="muted">{a.description}</div>{/if}
              {#each a.issues as i, n (n)}
                <div><Badge tone={i.level === 'error' ? 'bad' : 'warn'}>{i.level === 'error' ? '誤り' : '注意'}</Badge> <span class="mono small">{i.location}</span> {i.message}</div>
              {/each}

              <div>
                <div class="row spread">
                  <h3>ソース管理 <span class="small muted">system.toml の [[source]]</span></h3>
                  <button type="button" class="small" onclick={() => (sourceForm = { open: true, system: a.id, source: null })}>＋ リポジトリを連携</button>
                </div>
                <table class="compact">
                  <thead><tr><th>ID</th><th>リモート</th><th>ブランチ</th><th>更新</th><th>手元</th><th></th></tr></thead>
                  <tbody>
                    {#each a.sources as r (r.id)}
                      <tr>
                        <td class="mono">{r.id}</td>
                        <td class="small">
                          {#each r.remotes as m (m.name)}
                            <div>
                              <span class="mono">{m.name}</span>{#if m.primary} <Badge tone="muted">主</Badge>{/if}
                              {forgeLabel[m.forge_kind] ?? m.forge}（{m.forge}）
                              <div class="mono muted selectable wrap-any">{m.url ?? m.path}</div>
                            </div>
                          {/each}
                        </td>
                        <td class="mono small">{r.branch ?? '既定'}</td>
                        <td class="small">{r.updater ?? '—'}{#if r.update?.jdk} · JDK {r.update.jdk}{/if}</td>
                        <td class="small">
                          {#if r.checkout?.cloned}<Badge tone="ok">あり</Badge>{:else}<Badge tone="warn">未取得</Badge>{/if}
                          {#if r.checkout && !r.checkout.managed}<div class="muted">作業コピーを使う</div>{/if}
                          <div class="mono muted selectable wrap-any">{r.checkout?.path}</div>
                        </td>
                        <td class="nowrap">
                          <button type="button" class="small" onclick={() => probeSource(a, r)} disabled={probes[`source/${a.id}/${r.id}`]?.busy}>確かめる</button>
                          <button type="button" class="small" onclick={() => (sourceForm = { open: true, system: a.id, source: r })}>編集</button>
                          <button type="button" class="small danger" onclick={() => deleteSource(a, r)}>外す</button>
                        </td>
                      </tr>
                      {@const pr = probes[`source/${a.id}/${r.id}`]}
                      {#if pr}
                        <tr class="probe-row">
                          <td colspan="6">
                            {#if pr.busy}<span class="small muted">確かめています…</span>
                            {:else if pr.failed}<span class="small bad-text selectable">{pr.failed}</span>
                            {:else}<ProbeResult r={pr} />{/if}
                          </td>
                        </tr>
                      {/if}
                    {:else}
                      <tr><td colspan="6" class="bad-text small">ソース管理のリポジトリがありません。「＋ リポジトリを連携」で追加します</td></tr>
                    {/each}
                  </tbody>
                </table>
              </div>

              <div>
                <div class="row spread">
                  <h3>系列 {#if a.implicit_lines}<span class="small muted">（未設定。リポジトリの既定のブランチを 1 つの系列として扱う）</span>{/if}</h3>
                  <button type="button" class="small" disabled={!a.sources.length} onclick={() => (lineForm = { open: true, system: a, line: null, base: null })}>＋ 系列を追加</button>
                </div>
                <table class="compact">
                  <thead><tr><th>ID</th><th>リポジトリ@ブランチ</th><th>状態</th><th>版の形</th><th>リリースのタグ</th><th>更新</th><th>成果物</th><th>反映する環境</th><th></th></tr></thead>
                  <tbody>
                    {#each a.lines as l, n (l.id)}
                      <tr class="clickable" onclick={() => go('line', { app: a.id, line: l.id })} title="系列の状態を開く">
                        <td class="mono nowrap">
                          {l.id}
                          {#if !a.implicit_lines && a.lines.length > 1}
                            <button type="button" class="ghost small" disabled={n === 0} onclick={(ev) => (ev.stopPropagation(), moveLine(a, n, -1))} title="前へ">↑</button>
                            <button type="button" class="ghost small" disabled={n === a.lines.length - 1} onclick={(ev) => (ev.stopPropagation(), moveLine(a, n, 1))} title="後ろへ">↓</button>
                          {/if}
                        </td>
                        <td class="mono small">{l.repo}@{l.branch ?? '既定'}</td>
                        <td><Badge tone={lineStatusTone[l.status]}>{lineStatusLabel[l.status] ?? l.status}</Badge></td>
                        <td class="mono small">{l.versions ?? '—'}</td>
                        <td class="mono small">{l.release_tag ?? '—'}</td>
                        <td class="small nowrap">
                          {l.updater ?? '—'}{#if l.updater}<span class:bad-text={!l.build_jdk} title="更新の提案でビルドに使う JDK">{l.build_jdk ? ` · JDK ${l.build_jdk}` : ' · JDK なし'}</span>{/if}
                        </td>
                        <td class="small">
                          {#each l.artifacts as x (x.id)}
                            <div class="art">
                              <span class="mono">{x.id}</span> <span class="muted">{x.kind === 'maven' ? `Maven ${x.coordinates ?? ''}` : `${x.registry}/${x.repository}`}</span>
                              <button type="button" class="ghost small" onclick={(ev) => (ev.stopPropagation(), (artifactForm = { open: true, system: a, line: l, artifact: x }))}>編集</button>
                              <button type="button" class="ghost small danger" onclick={(ev) => (ev.stopPropagation(), deleteArtifact(a, l, x))}>外す</button>
                            </div>
                          {:else}—{/each}
                          {#if !l.implicit}
                            <button type="button" class="ghost small" onclick={(ev) => (ev.stopPropagation(), (artifactForm = { open: true, system: a, line: l, artifact: null }))}>＋ 成果物</button>
                          {/if}
                        </td>
                        <td class="small">{l.envs.join(', ') || '—'}</td>
                        <td class="nowrap">
                          <button type="button" class="small" onclick={(ev) => (ev.stopPropagation(), (lineForm = { open: true, system: a, line: l, base: null }))}>{l.implicit ? '系列として書く' : '編集'}</button>
                          {#if !l.implicit}
                            <button type="button" class="small" title="この系列の設定と成果物を写して、新しい系列を作る" onclick={(ev) => (ev.stopPropagation(), (lineForm = { open: true, system: a, line: null, base: l }))}>もとに追加</button>
                            <button type="button" class="small danger" onclick={(ev) => (ev.stopPropagation(), deleteLine(a, l))}>削除</button>
                          {/if}
                        </td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              </div>

              {#if a.deployments.length}
                <div>
                  <h3>デプロイ管理 <span class="small muted">deploy/&lt;環境&gt;.toml。承認のあと、環境ごとに何をどこへ反映するか</span></h3>
                  <table class="compact">
                    <thead><tr><th>環境</th><th>系列</th><th>git の反映先（[git]）</th><th>イメージ（[image]）</th><th>設定の overlay</th><th></th></tr></thead>
                    <tbody>
                      {#each a.deployments as dp (dp.env)}
                        {@const other = deployRepo(a, dp.target)}
                        <tr>
                          <td class="mono">{dp.env}</td>
                          <td class="mono small">{dp.line ?? '—'}</td>
                          <td class="small">
                            {#if !dp.target}
                              <span class="muted">—</span>
                            {:else if other}
                              {#each other.remotes as m (m.name)}
                                <div>{forgeLabel[m.forge_kind] ?? m.forge}（{m.forge}）<div class="mono muted selectable wrap-any">{m.url ?? m.path}</div></div>
                              {/each}
                              <div>{how(dp.target)} {#if other.checkout?.cloned}<Badge tone="ok">手元にあり</Badge>{:else}<Badge tone="warn">未取得</Badge>{/if}</div>
                            {:else}
                              ソース <span class="mono">{dp.target.repo}</span> の {how(dp.target)}
                            {/if}
                          </td>
                          <td class="small mono">{dp.image ? `${dp.image.image} → ${dp.image.tags?.join(', ')}` : '—'}</td>
                          <td class="small"><span class="mono">{dp.overlay}</span> {#if !dp.overlay_exists}<Badge tone="muted">ディレクトリなし</Badge>{/if}</td>
                          <td class="nowrap">
                            {#if dp.configured}
                              <button type="button" class="small" onclick={() => probeDeploy(a, dp)} disabled={!dp.target || probes[`deploy/${a.id}/${dp.env}`]?.busy}>確かめる</button>
                              <button type="button" class="small" onclick={() => (deployForm = { open: true, system: a, dp })}>編集</button>
                              <button type="button" class="small danger" onclick={() => deleteDeploy(a, dp)}>外す</button>
                            {:else}
                              <button type="button" class="small" onclick={() => (deployForm = { open: true, system: a, dp })}>＋ 設定する</button>
                            {/if}
                          </td>
                        </tr>
                        {@const pr = probes[`deploy/${a.id}/${dp.env}`]}
                        {#if pr}
                          <tr class="probe-row">
                            <td colspan="6">
                              {#if pr.busy}<span class="small muted">確かめています…</span>
                              {:else if pr.failed}<span class="small bad-text selectable">{pr.failed}</span>
                              {:else}<ProbeResult r={pr} />{/if}
                            </td>
                          </tr>
                        {/if}
                      {/each}
                    </tbody>
                  </table>
                </div>
              {:else}
                <div class="small muted">デプロイ管理: このプロジェクトは環境を使わないため、設定は要りません（環境は「環境」のタブで追加できます）</div>
              {/if}
            </div>
          </section>
        {:else}
          <div class="card"><div class="empty">システムがありません</div></div>
        {/each}
      {:else if tab === 'envs'}
        <div class="row spread">
          <span class="small muted">変更は上から順に昇格して反映します。環境ごとに、反映の前に必要な承認と、反映できるロールを決めます。</span>
          <button type="button" class="primary" onclick={() => (envForm = { open: true, env: null })}>＋ 環境を追加</button>
        </div>
        <section class="card">
          <div class="flush">
            {#if d.environments.length}
              <table>
                <thead><tr><th>順</th><th>環境</th><th>本番</th><th>必要な承認</th><th>反映できるロール</th><th>反映するシステム</th><th></th></tr></thead>
                <tbody>
                  {#each d.environments as e, n (e.id)}
                    <tr>
                      <td class="num muted nowrap">
                        {n + 1}
                        <button type="button" class="ghost small" disabled={n === 0} onclick={() => moveEnv(d, n, -1)} title="前へ（先に反映する）">↑</button>
                        <button type="button" class="ghost small" disabled={n === d.environments.length - 1} onclick={() => moveEnv(d, n, 1)} title="後ろへ">↓</button>
                      </td>
                      <td><span class="mono">{e.id}</span> {e.name ?? ''}{#if e.description}<div class="small muted">{e.description}</div>{/if}</td>
                      <td>{#if e.production}<Badge tone="bad">本番</Badge>{:else}—{/if}</td>
                      <td>{e.approvals ? `${e.approvals} 人` : 'なし'}</td>
                      <td class="small">{e.publish_roles.join(', ') || '制限なし'}</td>
                      <td class="small">{e.systems.join(', ') || '—'}</td>
                      <td class="nowrap">
                        <button type="button" class="small" onclick={() => (envForm = { open: true, env: e })}>編集</button>
                        <button type="button" class="small danger" onclick={() => deleteEnv(e)}>削除</button>
                      </td>
                    </tr>
                    {#each e.issues ?? [] as i, k (k)}
                      <tr class="probe-row"><td></td><td colspan="6" class="small"><Badge tone={i.level === 'error' ? 'bad' : 'warn'}>{i.level === 'error' ? '誤り' : '注意'}</Badge> {i.message}</td></tr>
                    {/each}
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">
                環境はありません。このプロジェクトは環境へ反映せず、状態の観測と更新の提案だけに使います（OSS の配布物など）。この設定は飛ばせます。<br />
                環境（dev → stage → prod など）へ反映するなら、「＋ 環境を追加」で作ります。
              </div>
            {/if}
          </div>
        </section>
      {:else if tab === 'conn'}
        <section class="card">
          <header>
            <h2>git ホスティング</h2>
            <span class="row">
              <span class="small muted">forges/&lt;ID&gt;.toml</span>
              <button type="button" class="small" onclick={() => (forgeForm = { open: true, forge: null })}>＋ 接続を追加</button>
            </span>
          </header>
          <div class="flush">
            {#if d.connections.forges.length}
              <table>
                <thead><tr><th>ID</th><th>種類・場所</th><th>認証</th><th>できること</th><th>使っているリポジトリ</th><th></th></tr></thead>
                <tbody>
                  {#each d.connections.forges as f (f.id)}
                    <tr>
                      <td class="mono">{f.id}{#if f.description}<div class="small muted">{f.description}</div>{/if}</td>
                      <td class="small">{forgeLabel[f.kind] ?? f.kind}<div class="mono muted">{f.base_url ?? f.api_url ?? f.region ?? ''}</div></td>
                      <td class="small">{authLabel[f.auth_method] ?? f.auth_method ?? '—'}{#if f.cloud}<div class="muted">クラウド {f.cloud}</div>{/if}</td>
                      <td class="small caps">
                        {#each f.capabilities as c (c.capability)}<Badge tone={supportTone[c.support]} title={c.support}>{capLabel[c.capability] ?? c.capability}</Badge>{/each}
                      </td>
                      <td class="small">{#each f.used_by as u, n (n)}<div>{usedText(u)}</div>{:else}<Badge tone="warn">未使用</Badge>{/each}</td>
                      <td class="nowrap">
                        <button type="button" class="small" onclick={() => probeForge(f)} disabled={probes[`forge/${f.id}`]?.busy} title="資格情報を作れるか確かめる">確かめる</button>
                        <button type="button" class="small" onclick={() => (forgeForm = { open: true, forge: f })}>編集</button>
                        <button type="button" class="small danger" onclick={() => deleteForge(f)}>削除</button>
                      </td>
                    </tr>
                    {@const pr = probes[`forge/${f.id}`]}
                    {#if pr}
                      <tr class="probe-row">
                        <td colspan="6">
                          {#if pr.busy}<span class="small muted">確かめています…</span>
                          {:else if pr.failed}<span class="small bad-text selectable">{pr.failed}</span>
                          {:else}<ProbeResult r={pr} /><div class="small muted">リポジトリを読めるかは、システムのソース管理の「確かめる」で見ます</div>{/if}
                        </td>
                      </tr>
                    {/if}
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">git ホスティングとの接続がありません。「＋ 接続を追加」で、GitHub・Azure DevOps・CodeCommit などへの接続を作ります</div>
            {/if}
          </div>
        </section>
        <section class="card">
          <header>
            <h2>イメージのレジストリ・Maven の置き場</h2>
            <span class="row">
              <span class="small muted">registries/・channels/</span>
              <button type="button" class="small" onclick={() => (storeForm = { open: true, kind: 'registry', store: null })}>＋ レジストリ</button>
              <button type="button" class="small" onclick={() => (storeForm = { open: true, kind: 'channel', store: null })}>＋ Maven の置き場</button>
            </span>
          </header>
          <div class="flush">
            {#if d.connections.registries.length || d.connections.channels.length}
              <table>
                <thead><tr><th>ID</th><th>種類</th><th>URL</th><th>使っている成果物</th><th></th></tr></thead>
                <tbody>
                  {#each d.connections.registries as r (r.id)}
                    <tr>
                      <td class="mono">{r.id}{#if r.description}<div class="small muted">{r.description}</div>{/if}</td>
                      <td class="small">レジストリ</td>
                      <td class="mono small wrap-any">{r.url}</td>
                      <td class="small">{r.used_by.length ? `${r.used_by.length} 件（${[...new Set(r.used_by.map((u) => u.system))].join(', ')}）` : '未使用'}</td>
                      <td class="nowrap">
                        <button type="button" class="small" onclick={() => probeStore('registry', r)} disabled={probes[`registry/${r.id}`]?.busy} title="資格情報を作れるか確かめる">確かめる</button>
                        <button type="button" class="small" onclick={() => (storeForm = { open: true, kind: 'registry', store: r })}>編集</button>
                        <button type="button" class="small danger" onclick={() => deleteStore('registry', r)}>削除</button>
                      </td>
                    </tr>
                    {@const pr = probes[`registry/${r.id}`]}
                    {#if pr}
                      <tr class="probe-row"><td colspan="5">
                        {#if pr.busy}<span class="small muted">確かめています…</span>
                        {:else if pr.failed}<span class="small bad-text selectable">{pr.failed}</span>
                        {:else}<StoreProbe r={pr} /><div class="small muted">タグを読めるかは、系列の成果物の「確かめる」で見ます</div>{/if}
                      </td></tr>
                    {/if}
                  {/each}
                  {#each d.connections.channels as c (c.id)}
                    <tr>
                      <td class="mono">{c.id}{#if c.description}<div class="small muted">{c.description}</div>{/if}</td>
                      <td class="small">Maven</td>
                      <td class="mono small">{c.url}</td>
                      <td class="small">{c.used_by.length ? `${c.used_by.length} 件（${[...new Set(c.used_by.map((u) => u.system))].join(', ')}）` : '未使用'}</td>
                      <td class="nowrap">
                        <button type="button" class="small" onclick={() => (storeForm = { open: true, kind: 'channel', store: c })}>編集</button>
                        <button type="button" class="small danger" onclick={() => deleteStore('channel', c)}>削除</button>
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">ありません（成果物を観測しないなら不要です）。「＋ レジストリ」「＋ Maven の置き場」で、Docker Hub・ECR・GHCR や Maven リポジトリを追加します</div>
            {/if}
          </div>
        </section>
        <section class="card">
          <header><h2>クラウド</h2><span class="small muted">clouds/&lt;ID&gt;.toml。git ホスティングの認証に使う</span></header>
          <div class="flush">
            {#if d.connections.clouds.length}
              <table>
                <thead><tr><th>ID</th><th>種類</th><th>説明</th><th>使っている接続</th></tr></thead>
                <tbody>
                  {#each d.connections.clouds as c (c.id)}
                    <tr>
                      <td class="mono">{c.id}</td>
                      <td class="small">{c.kind === 'aws' ? 'AWS' : 'Azure'}</td>
                      <td class="small">{c.description ?? ''}</td>
                      <td class="small mono">{c.used_by.join(', ') || '未使用'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">ありません（AWS・Entra ID の認証を使うときに設定します）</div>
            {/if}
          </div>
        </section>
      {:else if tab === 'roles'}
        <section class="card">
          <header><h2>ロールの割り当て</h2><span class="small muted">roles.toml</span></header>
          <div class="flush">
            {#if d.roles.assign.length}
              <table>
                <thead><tr><th>対象</th><th>ロール</th></tr></thead>
                <tbody>
                  {#each d.roles.assign as r, n (n)}
                    <tr><td class="mono">{r.principal}</td><td>{#each r.roles as x (x)}<Badge tone="muted">{x}</Badge> {/each}</td></tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">割り当てがありません。ロールによる制限をしません（だれでも提案・承認・反映の操作を呼べます）。</div>
            {/if}
          </div>
        </section>
      {:else if tab === 'issues'}
        <section class="card">
          <div class="flush">
            {#if d.issues.length}
              <table>
                <tbody>
                  {#each d.issues as i, n (n)}
                    <tr>
                      <td class="nowrap"><Badge tone={i.level === 'error' ? 'bad' : 'warn'}>{i.level === 'error' ? '誤り' : '注意'}</Badge></td>
                      <td class="mono small">{i.location}</td>
                      <td>{i.message}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <div class="empty">設定の誤り・注意はありません</div>
            {/if}
          </div>
        </section>
      {/if}

      <Modal bind:open={projForm.open} title="プロジェクトの設定" confirmLabel="保存する" onconfirm={saveProject}>
        <label class="field">表示名
          <input bind:value={projForm.name} placeholder={d.project.id} />
        </label>
        <label class="field">説明
          <textarea rows="3" bind:value={projForm.description}></textarea>
        </label>
        <fieldset class="field">
          <legend>承認</legend>
          <label class="check small"><input type="checkbox" bind:checked={projForm.self_approval} /> 提案者自身の承認を認める（1 人で保守するプロジェクト）</label>
          <p class="small muted m0">
            既定では、提案した人（操作主体か git の user.email が同じ人）は承認できません（職務の分離）。
            有効にすると、提案者が自分で確かめて承認でき、その承認は「提案者自身の承認」として記録に残ります。
            環境の承認数（approvals）にも数えるので、複数の人で運用するプロジェクトでは有効にしないでください。
          </p>
        </fieldset>
        <p class="small muted">project.toml を書き換えます（コメントは残します）。{commitNote(d)}</p>
      </Modal>

      <Modal
        bind:open={sysForm.open}
        title={sysForm.mode === 'create' ? 'システムを追加' : `システム ${sysForm.id} の設定`}
        confirmLabel={sysForm.mode === 'create' ? '追加する' : '保存する'}
        canConfirm={sysIdOk && (!d.environments.length || sysForm.envs.length > 0)}
        onconfirm={() => saveSystem(d)}>
        {#if sysForm.mode === 'create'}
          <label class="field">ID（英小文字・数字・-・_。あとから変えられません）
            <input bind:value={sysForm.id} placeholder="web-api" autocomplete="off" />
            {#if sysForm.id && !sysIdOk}<span class="bad-text small">使えない文字が含まれています</span>{/if}
          </label>
        {/if}
        <label class="field">表示名
          <input bind:value={sysForm.name} placeholder={sysForm.id || '請求 API'} />
        </label>
        <label class="field">説明
          <textarea rows="2" bind:value={sysForm.description}></textarea>
        </label>
        {#if d.environments.length}
          <fieldset class="envs">
            <legend class="small">使う環境（昇格の順はプロジェクトの並び。すべて選ぶとプロジェクトの全環境）</legend>
            {#each d.environments as e (e.id)}
              <label>
                <input type="checkbox" checked={sysForm.envs.includes(e.id)} onchange={(ev) => toggleEnv(e.id, ev.currentTarget.checked)} />
                <span class="mono">{e.id}</span>{#if e.production} <Badge tone="warn">本番</Badge>{/if}
              </label>
            {/each}
          </fieldset>
        {:else}
          <p class="small muted">このプロジェクトは環境を使いません。システムはソース管理だけで、状態の観測と更新の提案に使います。</p>
        {/if}
        <p class="small muted">
          {sysForm.mode === 'create' ? `systems/${sysForm.id || '<ID>'}/system.toml を作ります。` : 'system.toml を書き換えます（コメントは残します）。'}{commitNote(d)}
        </p>
      </Modal>

      <Modal bind:open={confirmForm.open} title={confirmForm.title} confirmLabel={confirmForm.label} tone="danger" onconfirm={() => confirmForm.run()}>
        <p>{confirmForm.body}</p>
        <p class="small muted">{confirmForm.note}</p>
      </Modal>

      <StoreForm bind:open={storeForm.open} kind={storeForm.kind} store={storeForm.store} clouds={d.connections.clouds} git={d.management.git} />
      <LineForm bind:open={lineForm.open} system={lineForm.system} line={lineForm.line} base={lineForm.base} git={d.management.git} />
      <ArtifactForm
        bind:open={artifactForm.open}
        system={artifactForm.system}
        line={artifactForm.line}
        artifact={artifactForm.artifact}
        registries={d.connections.registries}
        channels={d.connections.channels}
        git={d.management.git} />
      <EnvForm bind:open={envForm.open} env={envForm.env} envs={d.environments} roles={d.roles.names} git={d.management.git} />
      <DeployForm bind:open={deployForm.open} system={deployForm.system} dp={deployForm.dp} forges={d.connections.forges} git={d.management.git} />
      <ForgeForm bind:open={forgeForm.open} forge={forgeForm.forge} clouds={d.connections.clouds} git={d.management.git} />
      <SourceForm
        bind:open={sourceForm.open}
        system={sourceForm.system}
        source={sourceForm.source}
        forges={d.connections.forges}
        git={d.management.git} />
    {/snippet}
  </Loader>
</div>

<style>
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
  table.compact td,
  table.compact th {
    padding: 4px 8px;
    vertical-align: top;
  }
  .num {
    width: 2em;
    text-align: right;
  }
  .nowrap {
    white-space: nowrap;
  }
  .tree .app {
    padding: 8px 0;
    border-bottom: 1px solid var(--border);
  }
  .tree .app:last-child {
    border-bottom: 0;
  }
  .tree ul {
    margin: 4px 0;
    padding-left: 20px;
  }
  .tree li {
    margin: 3px 0;
  }
  .art {
    display: flex;
    gap: 4px;
    align-items: baseline;
    flex-wrap: wrap;
  }
  .probe-row td {
    border-top: 0;
    padding-top: 0;
  }
  .envs {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 16px;
    margin: 0;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  .envs legend {
    padding: 0 4px;
    color: var(--fg-2);
  }
  .envs label {
    display: flex;
    align-items: center;
    gap: 5px;
  }
  .tree .section {
    margin-top: 6px;
    padding-left: 4px;
  }
  .caps :global(.badge) {
    margin: 0 2px 2px 0;
  }
  .bad-text {
    color: var(--bad);
  }
  .card.focus {
    border-color: var(--accent, var(--border-strong));
  }
  .wrap-any {
    overflow-wrap: anywhere;
    min-width: 12ch;
  }
</style>
