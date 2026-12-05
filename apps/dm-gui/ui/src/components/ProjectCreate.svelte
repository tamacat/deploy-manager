<script>
  // 新しいプロジェクト（管理リポジトリ）を作る。project.init を呼び、作ったプロジェクトの構成の画面を開く
  import Modal from './Modal.svelte';
  import { run } from '../lib/api.js';
  import { go, notice, ui } from '../lib/state.svelte.js';

  let { open = $bindable(false) } = $props();

  const blank = () => ({ id: '', name: '', path: '', useEnvs: true, envs: 'dev, test, stage, prod' });
  let f = $state(blank());
  $effect(() => {
    if (open) f = blank();
  });

  const idOk = $derived(/^[a-z0-9][a-z0-9_-]*$/.test(f.id));
  const envList = $derived(
    f.envs
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean),
  );

  async function create() {
    const input = { id: f.id, path: f.path.trim() || f.id, environments: f.useEnvs ? envList.join(',') : 'none' };
    if (f.name.trim()) input.name = f.name.trim();
    const v = await run('project.init', input);
    ui.projects = await run('project.list');
    ui.project = f.id;
    go('structure');
    const m = v.management ?? {};
    notice(
      m.commit ? 'ok' : 'info',
      m.commit
        ? `プロジェクト ${f.id} を作りました（${v.path}。git にして最初のコミットまで行いました）`
        : `プロジェクト ${f.id} を作りました（${v.path}）。最初のコミットはできませんでした: ${m.error ?? 'git ではありません'}`,
      m.commit ? 6000 : 0,
    );
  }
</script>

<Modal bind:open title="新しいプロジェクト" confirmLabel="作成する" canConfirm={idOk && (!f.useEnvs || envList.length > 0)} onconfirm={create}>
  <p class="small muted">
    プロジェクトは管理の単位で、管理リポジトリ 1 つに当たります。設定・変更の記録・承認・台帳をここに置き、git で共有します。
  </p>
  <label class="field">ID（英小文字・数字・-・_）
    <input bind:value={f.id} placeholder="billing" autocomplete="off" />
    {#if f.id && !idOk}<span class="bad-text small">使えない文字が含まれています</span>{/if}
  </label>
  <label class="field">表示名（省略可）
    <input bind:value={f.name} placeholder="請求システム" />
  </label>
  <label class="field">置き場所（管理リポジトリを作るディレクトリ。空のディレクトリか、まだ無い場所）
    <input bind:value={f.path} placeholder={f.id || 'billing'} class="mono" />
    <span class="small muted">相対パスはワークスペース（{ui.session?.workspace ?? 'workspace.toml'}）のディレクトリから</span>
  </label>
  <label class="check">
    <input type="checkbox" bind:checked={f.useEnvs} />
    環境（dev → prod など）へ反映する
  </label>
  {#if f.useEnvs}
    <label class="field">環境（昇格の順にカンマ区切り。最後を本番とします）
      <input bind:value={f.envs} class="mono" />
    </label>
  {:else}
    <p class="small muted">環境を使わないプロジェクト（OSS の配布物など）は、ソース管理だけで状態の観測と更新の提案に使います。</p>
  {/if}
</Modal>

<style>
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
  }
  .bad-text {
    color: var(--bad);
  }
</style>
