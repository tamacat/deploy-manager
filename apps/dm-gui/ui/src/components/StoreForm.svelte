<script>
  // 成果物の置き場の追加・変更: コンテナレジストリ（registry.create / registry.update）と
  // Maven の置き場（channel.create / channel.update）
  import Modal from './Modal.svelte';
  import { act } from '../lib/state.svelte.js';

  /** kind: 'registry' | 'channel'。store: 変更するときの置き場（connections.registries / channels の 1 件）。clouds: connections.clouds */
  let { open = $bindable(false), kind = 'registry', store = null, clouds = [], git = true } = $props();

  const methods = [
    { id: 'none', label: '認証なし（公開イメージだけ）' },
    { id: 'token', label: 'トークン（環境変数に入れた PAT など。GHCR・Docker Hub）' },
    { id: 'ecr', label: 'Amazon ECR（AWS IAM。dm がサインインする）', cloud: 'aws' },
    { id: 'acr', label: 'Azure Container Registry（Entra ID。dm がサインインする）', cloud: 'azure' },
  ];
  const blank = () => ({
    id: '',
    description: '',
    url: '',
    token_hosts: '',
    blob_hosts: '',
    auth_method: 'none',
    auth_cloud: '',
    auth_role: '',
    auth_region: '',
    auth_env: '',
    auth_user: '',
  });
  let f = $state(blank());
  $effect(() => {
    if (!open) return;
    f = store
      ? {
          ...blank(),
          id: store.id,
          description: store.description ?? '',
          url: store.url ?? '',
          token_hosts: (store.token_hosts ?? []).join(', '),
          blob_hosts: (store.blob_hosts ?? []).join(', '),
          auth_method: store.auth_method ?? 'none',
          auth_cloud: store.auth_cloud ?? '',
          auth_role: store.auth_role ?? '',
          auth_region: store.auth_region ?? '',
          auth_env: store.auth_env ?? '',
          auth_user: store.auth_user ?? '',
        }
      : blank();
  });
  const dockerHub = () =>
    Object.assign(f, { url: 'https://registry-1.docker.io', token_hosts: 'auth.docker.io', blob_hosts: '*.docker.com' });

  const isReg = $derived(kind === 'registry');
  const method = $derived(methods.find((m) => m.id === f.auth_method));
  const cloudChoices = $derived(clouds.filter((c) => !method?.cloud || c.kind === method.cloud));
  const idOk = $derived(/^[a-z0-9][a-z0-9_-]*$/.test(f.id));
  const urlOk = $derived(/^https?:\/\/\S+$/.test(f.url.trim()));
  const ok = $derived(
    idOk && urlOk && (!isReg || ((!method?.cloud || f.auth_cloud) && (f.auth_method !== 'token' || f.auth_env.trim()))),
  );
  const list = (s) => s.split(',').map((x) => x.trim()).filter(Boolean).join(',');

  async function save() {
    if (!isReg) {
      const input = { channel: f.id, description: f.description, url: f.url.trim() };
      if (store) await act(`Maven の置き場 ${f.id} の変更`, 'channel.update', input, { inDialog: true });
      else {
        if (!input.description) delete input.description;
        await act(`Maven の置き場 ${f.id} の追加`, 'channel.create', input, { inDialog: true });
      }
      return;
    }
    const input = {
      registry: f.id,
      description: f.description,
      url: f.url.trim(),
      token_hosts: list(f.token_hosts),
      blob_hosts: list(f.blob_hosts),
      auth_method: f.auth_method,
      auth_cloud: method?.cloud ? f.auth_cloud : '',
      auth_role: f.auth_method === 'ecr' ? f.auth_role : '',
      auth_region: f.auth_method === 'ecr' ? f.auth_region : '',
      auth_env: f.auth_method === 'token' ? f.auth_env : '',
      auth_user: f.auth_method === 'token' ? f.auth_user : '',
    };
    if (store) await act(`レジストリ ${f.id} の変更`, 'registry.update', input, { inDialog: true });
    else {
      for (const [k, v] of Object.entries(input)) if (v === '') delete input[k];
      await act(`レジストリ ${f.id} の追加`, 'registry.create', input, { inDialog: true });
    }
  }
</script>

<Modal
  bind:open
  title={store ? `${isReg ? 'レジストリ' : 'Maven の置き場'} ${store.id}` : isReg ? 'コンテナレジストリを追加' : 'Maven の置き場を追加'}
  confirmLabel={store ? '保存する' : '追加する'}
  canConfirm={ok}
  onconfirm={save}>
  <p class="small muted">
    {isReg
      ? '系列から出るイメージのタグを読み（観測）、提案で作ったイメージを送る（反映）先です。'
      : '系列から出る Maven の成果物の版を、maven-metadata.xml から読む先です。'}
  </p>
  {#if !store}
    <label class="field">ID（英小文字・数字・-・_）
      <input bind:value={f.id} placeholder={isReg ? 'dockerhub' : 'central'} autocomplete="off" />
    </label>
  {/if}
  <label class="field">URL
    <input bind:value={f.url} class="mono" placeholder={isReg ? 'https://registry-1.docker.io' : 'https://repo1.maven.org/maven2/'} />
    {#if isReg}
      <span class="small muted">
        ECR は https://&lt;アカウント&gt;.dkr.ecr.&lt;リージョン&gt;.amazonaws.com、GHCR は https://ghcr.io。
        <button type="button" class="ghost small" onclick={dockerHub}>Docker Hub の値を入れる</button>
      </span>
    {/if}
  </label>
  <label class="field">説明（省略可）
    <input bind:value={f.description} />
  </label>
  {#if isReg}
    <label class="field">トークンサービスのホスト（レジストリと別のときだけ。カンマ区切り）
      <input bind:value={f.token_hosts} class="mono" placeholder="auth.docker.io" />
    </label>
    <label class="field">blob のリダイレクト先（CDN。カンマ区切り）
      <input bind:value={f.blob_hosts} class="mono" placeholder="*.docker.com" />
    </label>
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
    {#if f.auth_method === 'ecr'}
      <label class="field">リージョン（省略時はクラウドの region）
        <input bind:value={f.auth_region} class="mono" placeholder="ap-northeast-1" />
      </label>
      <label class="field">引き受ける IAM ロール（省略可）
        <input bind:value={f.auth_role} class="mono" />
      </label>
    {/if}
    {#if f.auth_method === 'token'}
      <label class="field">トークンを入れた環境変数の名前（値は設定に書きません）
        <input bind:value={f.auth_env} class="mono" placeholder="GHCR_TOKEN" />
      </label>
      <label class="field">ユーザー名（省略時は token）
        <input bind:value={f.auth_user} class="mono" />
      </label>
    {/if}
  {/if}
  <p class="small muted">
    {isReg ? 'registries' : 'channels'}/{f.id || '<ID>'}.toml を{store ? '書き換えます（コメントは残します）' : '作ります'}。{git
      ? '保存すると管理リポジトリにコミットします。'
      : '管理リポジトリが git ではないため、コミットはしません。'}
    {#if !store}保存したあと、系列の成果物の設定の「確かめる」で、{isReg ? 'タグ' : '版'}を読めるかを確かめられます。{/if}
  </p>
</Modal>

<style>
  .bad-text {
    color: var(--bad);
  }
</style>
