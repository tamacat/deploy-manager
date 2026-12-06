<script>
  // 環境の追加・変更（env.create / env.update）。並びは環境のタブの ↑↓ で変える
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.js';
  import { act } from '../lib/state.svelte.js';

  /**
   * env: 変更するときの環境（project.structure の environments の 1 件）。追加のときは null。
   * envs: 今の環境の一覧（追加の位置を選ぶため）。roles: 割り当てのあるロールの名前（候補）
   */
  let { open = $bindable(false), env = null, envs = [], roles = [], git = true } = $props();

  const sources = [
    { id: 'signed-commit', get label() { return t('署名付きの承認記録（{command}）', { command: 'dm change approve' }); } },
    { id: 'forge-pr', get label() { return t('git ホスティングのレビュー用 PR の承認'); } },
  ];
  const blank = () => ({
    id: '',
    name: '',
    description: '',
    production: false,
    approvals: 0,
    publish_roles: '',
    approval_sources: ['signed-commit'],
    allow_unsigned_approvals: false,
    before: '',
  });
  let f = $state(blank());
  $effect(() => {
    if (!open) return;
    f = env
      ? {
          ...blank(),
          id: env.id,
          name: env.name ?? '',
          description: env.description ?? '',
          production: env.production,
          approvals: env.approvals,
          publish_roles: env.publish_roles.join(', '),
          approval_sources: env.approval_sources?.length ? [...env.approval_sources] : ['signed-commit'],
          allow_unsigned_approvals: env.allow_unsigned_approvals ?? false,
        }
      : blank();
  });

  const idOk = $derived(/^[a-z0-9][a-z0-9_-]*$/.test(f.id) && (env || !envs.some((e) => e.id === f.id)));
  const ok = $derived(idOk && Number.isInteger(f.approvals) && f.approvals >= 0 && f.approvals <= 10 && f.approval_sources.length > 0);
  const toggleSource = (id, on) =>
    (f.approval_sources = sources.map((s) => s.id).filter((s) => (s === id ? on : f.approval_sources.includes(s))));

  async function save() {
    const input = {
      env: f.id,
      name: f.name,
      description: f.description,
      production: f.production,
      approvals: f.approvals,
      publish_roles: f.publish_roles.split(',').map((s) => s.trim()).filter(Boolean).join(','),
      // 既定（署名付きの承認記録だけ）なら書かない
      approval_sources: f.approval_sources.length === 1 && f.approval_sources[0] === 'signed-commit' ? '' : f.approval_sources.join(','),
      allow_unsigned_approvals: f.allow_unsigned_approvals,
    };
    if (env) await act(t('環境 {id} の変更', { id: f.id }), 'env.update', input, { inDialog: true });
    else {
      for (const k of ['name', 'description', 'publish_roles', 'approval_sources']) if (!input[k]) delete input[k];
      if (f.before) input.before = f.before;
      await act(t('環境 {id} の追加', { id: f.id }), 'env.create', input, { inDialog: true });
    }
  }
</script>

<Modal bind:open title={env ? t('環境 {id}', { id: env.id }) : t('環境を追加')} confirmLabel={env ? t('保存する') : t('追加する')} canConfirm={ok} onconfirm={save}>
  <p class="small muted">{t('変更は環境の順に昇格して反映します。環境ごとに、反映の前に必要な承認と、反映できるロールを決めます。')}</p>
  {#if !env}
    <label class="field">{t('ID（英小文字・数字・-・_。例: dev・stage・prod）')}
      <input bind:value={f.id} placeholder="stage" autocomplete="off" />
      {#if f.id && !idOk}<span class="small bad-text">{t('使えない ID か、既にある環境です')}</span>{/if}
    </label>
    {#if envs.length}
      <label class="field">{t('位置（昇格の順）')}
        <select bind:value={f.before}>
          <option value="">{t('最後（{id} の後）', { id: envs.at(-1).id })}</option>
          {#each envs as e (e.id)}<option value={e.id}>{t('{id} の前', { id: e.id })}</option>{/each}
        </select>
      </label>
    {/if}
  {/if}
  <label class="field">{t('表示名（省略可）')}
    <input bind:value={f.name} />
  </label>
  <label class="field">{t('説明（省略可）')}
    <input bind:value={f.description} />
  </label>
  <label class="check"><input type="checkbox" bind:checked={f.production} /> {t('本番環境（承認なしの反映を注意として出します）')}</label>
  <label class="field">{t('反映の前に必要な人の承認の数')}
    <input type="number" min="0" max="10" bind:value={f.approvals} class="num-input" />
    {#if f.production && !f.approvals}<span class="small warn-text">{t('本番環境で承認が 0 だと、人の承認なしで反映できます')}</span>{/if}
  </label>
  <fieldset class="group">
    <legend class="small">{t('承認として数えるもの')}</legend>
    {#each sources as s (s.id)}
      <label class="check"><input type="checkbox" checked={f.approval_sources.includes(s.id)} onchange={(ev) => toggleSource(s.id, ev.currentTarget.checked)} /> {s.label}</label>
    {/each}
    {#if f.approval_sources.includes('signed-commit')}
      <label class="check small"><input type="checkbox" bind:checked={f.allow_unsigned_approvals} /> {t('署名の無い承認記録も数える（試しに使うとき）')}</label>
    {/if}
  </fieldset>
  <label class="field">{t('この環境へ反映できるロール（カンマ区切り。空で制限なし）')}
    <input bind:value={f.publish_roles} class="mono" list="env-roles" placeholder="publisher-prod" />
    <datalist id="env-roles">
      {#each roles as r (r)}<option value={r}></option>{/each}
    </datalist>
    <span class="small muted">{roles.length ? t('ロールは {file} で人に割り当てます（割り当てのあるロール: {roles}）', { file: 'roles.toml', roles: roles.join(', ') }) : t('ロールは {file} で人に割り当てます（まだ割り当てはありません）', { file: 'roles.toml' })}</span>
  </label>
  <p class="small muted">
    {env ? t('{path} を書き換えます（コメントは残します）。', { path: `envs/${f.id}.toml` }) : t('{path} を作り、{file} の environments に足します。', { path: `envs/${f.id || '<ID>'}.toml`, file: 'project.toml' })}{git ? t('保存すると管理リポジトリにコミットします。') : t('管理リポジトリが git ではないため、コミットはしません。')}
  </p>
</Modal>

<style>
  .bad-text {
    color: var(--bad);
  }
  .warn-text {
    color: var(--warn);
  }
  .check {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .group {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 10px 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .num-input {
    width: 6em;
  }
</style>
