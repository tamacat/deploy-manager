<script>
  // 既にある管理リポジトリ（ほかの人が作って clone したものなど）を登録する。project.register を呼び、構成の画面を開く
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.js';
  import { run } from '../lib/api.js';
  import { go, notice, ui } from '../lib/state.svelte.js';

  let { open = $bindable(false) } = $props();

  let path = $state('');
  $effect(() => {
    if (open) path = '';
  });

  async function register() {
    const v = await run('project.register', { path: path.trim() });
    ui.projects = await run('project.list');
    ui.project = v.project;
    go('structure');
    const m = v.management ?? {};
    const where = m.origin ? t('{path}。リモート {origin}', { path: v.path, origin: m.origin }) : v.path;
    notice(
      v.errors ? 'info' : 'ok',
      v.errors
        ? t('プロジェクト {id} を登録しました（{where}）。検証のエラーが {n} 件あります', { id: v.project, where, n: v.errors })
        : t('プロジェクト {id} を登録しました（{where}）', { id: v.project, where }),
      v.errors ? 0 : 6000,
    );
  }
</script>

<Modal bind:open title={t('既にある管理リポジトリを登録')} confirmLabel={t('登録する')} canConfirm={!!path.trim()} onconfirm={register}>
  <p class="small muted">
    {t('ほかの人が作った管理リポジトリを使うときは、先に git で clone してから、その場所を登録します。プロジェクト ID は project.toml から読みます。')}
  </p>
  <label class="field">{t('管理リポジトリの場所（project.toml のあるディレクトリ）')}
    <input bind:value={path} placeholder="C:/work/dm/billing-mgmt" class="mono" />
    <span class="small muted">{t('相対パスはワークスペース（{path}）のディレクトリから', { path: ui.session?.workspace ?? 'workspace.toml' })}</span>
  </label>
  <p class="small muted">{t('読むのは手元のファイルと git だけで、リモートには接続しません。登録すると workspace.toml の末尾に足します。')}</p>
</Modal>
