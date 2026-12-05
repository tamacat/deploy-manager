<script>
  // git ホスティングとの接続の追加・変更（forge.create / forge.update）
  import Modal from './Modal.svelte';
  import { act } from '../lib/state.svelte.js';

  /** forge: 変更するときの接続（project.structure の connections.forges の 1 件）。追加のときは null */
  let { open = $bindable(false), forge = null, clouds = [], git = true } = $props();

  const kinds = [
    { id: 'github', label: 'GitHub', hint: 'github.com（GitHub Enterprise Server は API の URL も）' },
    { id: 'azure-devops', label: 'Azure DevOps', hint: '組織の URL（例: https://dev.azure.com/example-org）' },
    { id: 'codecommit', label: 'AWS CodeCommit', hint: 'リージョン（例: ap-northeast-1）' },
    { id: 'gitlab', label: 'GitLab', hint: 'GitLab の URL（例: https://gitlab.example.com）' },
    { id: 'bitbucket', label: 'Bitbucket', hint: 'bitbucket.org' },
    { id: 'gitea', label: 'Gitea', hint: 'Gitea の URL' },
    { id: 'generic', label: '汎用 git', hint: 'clone URL の前半（例: https://git.example.com/ や 手元のディレクトリ）' },
  ];
  const methods = [
    { id: 'none', label: '認証なし（公開リポジトリだけ）' },
    { id: 'git-credential', label: 'git の資格情報ヘルパー（Git Credential Manager など）' },
    { id: 'token', label: 'トークン（環境変数に入れた PAT など）' },
    { id: 'entra', label: 'Entra ID（Azure。dm がサインインする）', cloud: 'azure' },
    { id: 'sigv4', label: 'AWS IAM（IAM Identity Center。dm がサインインする）', cloud: 'aws' },
    { id: 'ssh', label: 'SSH（あなたの鍵。API は使わない）' },
  ];

  const blank = () => ({
    id: '',
    kind: 'github',
    description: '',
    base_url: '',
    region: '',
    api_url: '',
    auth_method: 'git-credential',
    auth_cloud: '',
    auth_env: '',
    auth_role: '',
  });
  let f = $state(blank());
  $effect(() => {
    if (!open) return;
    f = forge
      ? {
          ...blank(),
          id: forge.id,
          kind: forge.kind,
          description: forge.description ?? '',
          base_url: forge.base_url ?? '',
          region: forge.region ?? '',
          api_url: forge.api_url ?? '',
          auth_method: forge.auth_method ?? 'git-credential',
          auth_cloud: forge.cloud ?? '',
          auth_env: forge.auth_env ?? '',
          auth_role: forge.auth_role ?? '',
        }
      : blank();
  });

  const kind = $derived(kinds.find((k) => k.id === f.kind));
  const method = $derived(methods.find((m) => m.id === f.auth_method));
  const needsBase = $derived(['gitlab', 'gitea', 'azure-devops'].includes(f.kind));
  const showBase = $derived(f.kind !== 'codecommit');
  const cloudChoices = $derived(clouds.filter((c) => !method?.cloud || c.kind === method.cloud));
  const idOk = $derived(/^[a-z0-9][a-z0-9_-]*$/.test(f.id));
  const ok = $derived(
    idOk &&
      (!needsBase || f.base_url.trim()) &&
      (f.kind !== 'codecommit' || f.region.trim()) &&
      (!method?.cloud || f.auth_cloud) &&
      (f.auth_method !== 'token' || f.auth_env.trim()),
  );

  async function save() {
    const input = {
      forge: f.id,
      description: f.description,
      base_url: showBase ? f.base_url : '',
      region: f.kind === 'codecommit' ? f.region : '',
      api_url: f.api_url,
      auth_method: f.auth_method,
      auth_cloud: method?.cloud ? f.auth_cloud : '',
      auth_env: f.auth_method === 'token' ? f.auth_env : '',
      auth_role: f.auth_method === 'sigv4' ? f.auth_role : '',
    };
    if (forge) await act(`接続 ${f.id} の変更`, 'forge.update', input, { inDialog: true });
    else await act(`接続 ${f.id} の追加`, 'forge.create', { ...input, kind: f.kind }, { inDialog: true });
  }
</script>

<Modal bind:open title={forge ? `git ホスティングとの接続 ${forge.id}` : 'git ホスティングとの接続を追加'} confirmLabel={forge ? '保存する' : '追加する'} canConfirm={ok} onconfirm={save}>
  <p class="small muted">リポジトリの読み取り（ブランチ・タグ・PR・CI）と、反映の push に使う接続です。システムのソース管理・デプロイ管理で選びます。</p>
  {#if !forge}
    <label class="field">ID（英小文字・数字・-・_）
      <input bind:value={f.id} placeholder="github" autocomplete="off" />
    </label>
    <label class="field">種類
      <select bind:value={f.kind}>
        {#each kinds as k (k.id)}<option value={k.id}>{k.label}</option>{/each}
      </select>
    </label>
  {:else}
    <div class="small">種類: {kind?.label ?? f.kind}（種類は変えられません）</div>
  {/if}
  <label class="field">説明（省略可）
    <input bind:value={f.description} />
  </label>
  {#if showBase}
    <label class="field">接続先の URL{needsBase ? '' : '（省略可）'}
      <input bind:value={f.base_url} class="mono" placeholder={f.kind === 'github' ? 'https://github.com' : ''} />
      <span class="small muted">{kind?.hint}</span>
    </label>
  {:else}
    <label class="field">リージョン
      <input bind:value={f.region} class="mono" placeholder="ap-northeast-1" />
    </label>
  {/if}
  {#if f.kind === 'github'}
    <label class="field">API の URL（GitHub Enterprise Server のときだけ）
      <input bind:value={f.api_url} class="mono" placeholder="https://github.example.com/api/v3" />
    </label>
  {/if}
  <label class="field">認証の方法
    <select bind:value={f.auth_method}>
      {#each methods as m (m.id)}<option value={m.id}>{m.label}</option>{/each}
    </select>
  </label>
  {#if method?.cloud}
    <label class="field">サインインに使うクラウド
      <select bind:value={f.auth_cloud}>
        <option value="">（選んでください）</option>
        {#each cloudChoices as c (c.id)}<option value={c.id}>{c.id}{c.description ? `（${c.description}）` : ''}</option>{/each}
      </select>
      {#if !cloudChoices.length}<span class="small bad-text">clouds/ に {method.cloud === 'aws' ? 'AWS' : 'Azure'} のクラウドがありません</span>{/if}
    </label>
  {/if}
  {#if f.auth_method === 'sigv4'}
    <label class="field">引き受ける IAM ロール（省略可）
      <input bind:value={f.auth_role} class="mono" />
    </label>
  {/if}
  {#if f.auth_method === 'token'}
    <label class="field">トークンを入れた環境変数の名前（値は設定に書きません）
      <input bind:value={f.auth_env} class="mono" placeholder="GITHUB_TOKEN" />
    </label>
  {/if}
  <p class="small muted">
    forges/{f.id || '<ID>'}.toml を{forge ? '書き換えます（コメントは残します）' : '作ります'}。{git ? '保存すると管理リポジトリにコミットします。' : '管理リポジトリが git ではないため、コミットはしません。'}
  </p>
</Modal>

<style>
  .bad-text {
    color: var(--bad);
  }
</style>
