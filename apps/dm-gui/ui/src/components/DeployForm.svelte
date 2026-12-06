<script>
  // システムの環境ごとのデプロイ管理（deploy.update）。反映先の git（ソースと同じリポジトリか、別のリポジトリか）、
  // 反映の方式（ブランチ・タグ・PR・ミラー）、反映するイメージ、出す系列。保存の前に「確かめる」で読めるか見る
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.js';
  import ProbeResult from './ProbeResult.svelte';
  import { act, call } from '../lib/state.svelte.js';

  /** system: project.structure の systems の 1 件。dp: その deployments の 1 件。forges: connections.forges */
  let { open = $bindable(false), system = null, dp = null, forges = [], git = true } = $props();

  const modes = [
    { id: 'branch', get label() { return t('ブランチへ push'); }, needs: 'branch' },
    { id: 'pull-request', get label() { return t('PR を作ってマージ'); }, needs: 'branch' },
    { id: 'tag', get label() { return t('タグを付ける'); }, needs: 'tag' },
    { id: 'mirror', get label() { return t('ブランチをそのまま写す（ミラー）'); }, needs: 'branch' },
  ];

  const blank = () => ({
    target: 'none',
    source: '',
    remote: '',
    forge: forges[0]?.id ?? '',
    path: '',
    url: '',
    mode: 'branch',
    branch: '',
    tag_pattern: '',
    image: '',
    image_tags: '',
    line: '',
    overlay: '',
    description: '',
  });
  let f = $state(blank());
  let probe = $state(null);
  let probing = $state(false);
  $effect(() => {
    if (!open || !system || !dp) return;
    probe = null;
    const g = dp.git ?? {};
    f = {
      ...blank(),
      target: g.source ? 'source' : g.forge ? 'repo' : dp.configured ? 'none' : system.sources.length ? 'source' : 'repo',
      source: g.source ?? system.sources[0]?.id ?? '',
      remote: g.remote ?? '',
      forge: g.forge ?? forges[0]?.id ?? '',
      path: g.path ?? '',
      url: g.url ?? '',
      mode: g.mode ?? 'branch',
      branch: g.branch ?? '',
      tag_pattern: g.tag_pattern ?? (system.id ? `${system.id}/{date}-{seq}` : ''),
      image: dp.image?.image ?? '',
      image_tags: dp.image?.tags?.join(', ') ?? '',
      line: dp.line ?? '',
      overlay: dp.overlay && dp.overlay !== dp.env ? dp.overlay : '',
      description: dp.description ?? '',
    };
  });

  const mode = $derived(modes.find((m) => m.id === f.mode));
  const srcRepo = $derived(system?.sources.find((r) => r.id === f.source));
  const gitOk = $derived(
    f.target === 'none' ||
      ((f.target === 'source' ? !!f.source : !!f.forge && !!f.path.trim()) &&
        (mode?.needs === 'tag' ? !!f.tag_pattern.trim() : !!f.branch.trim())),
  );
  const ok = $derived(gitOk && (f.target !== 'none' || f.image));
  const probeKey = $derived(JSON.stringify([f.target, f.source, f.forge, f.path.trim(), f.url.trim(), f.branch.trim()]));
  const stale = $derived(probe && probe.key !== probeKey);

  async function test() {
    probing = true;
    const key = probeKey;
    try {
      const input =
        f.target === 'source'
          ? { system: system.id, source: f.source }
          : { forge: f.forge, path: f.path, ...(f.url.trim() ? { url: f.url.trim() } : {}) };
      if (mode?.needs === 'branch' && f.branch.trim()) input.branch = f.branch.trim();
      probe = { ...(await call('source.test', input)), key };
    } catch (e) {
      probe = { error_message: e.message, key };
    } finally {
      probing = false;
    }
  }

  async function save() {
    const input = {
      system: system.id,
      env: dp.env,
      description: f.description,
      overlay: f.overlay,
      image: f.image,
      image_tags: f.image ? f.image_tags.split(',').map((s) => s.trim()).filter(Boolean).join(',') : '',
      target: f.target,
    };
    if (system.lines.length > 1 || f.line) input.line = f.line;
    if (f.target === 'source') Object.assign(input, { source: f.source, remote: f.remote });
    if (f.target === 'repo') Object.assign(input, { forge: f.forge, path: f.path, url: f.url });
    if (f.target !== 'none') {
      input.mode = f.mode;
      if (mode.needs === 'tag') input.tag_pattern = f.tag_pattern;
      else input.branch = f.branch;
    }
    await act(t('{system} の環境 {env} のデプロイ管理', { system: system.id, env: dp.env }), 'deploy.update', input, { inDialog: true });
  }
</script>

{#if system && dp}
  <Modal
    bind:open
    title={t('{system} の環境 {env} のデプロイ管理', { system: system.name ?? system.id, env: dp.env })}
    confirmLabel={dp.configured ? t('保存する') : t('設定する')}
    canConfirm={ok}
    onconfirm={save}>
    <p class="small muted">{t('承認のあと、この環境へ何を反映するかです。git の反映先（ブランチ・タグ・PR）と、コンテナイメージのタグのどちらか、または両方を決めます。')}</p>

    <fieldset class="group">
      <legend class="small">{t('git の反映先')}</legend>
      <label class="check"><input type="radio" bind:group={f.target} value="source" disabled={!system.sources.length} /> {t('ソースと同じリポジトリ')}{#if !system.sources.length}<span class="small muted">{t('（ソース管理のリポジトリがありません）')}</span>{/if}</label>
      <label class="check"><input type="radio" bind:group={f.target} value="repo" disabled={!forges.length} /> {t('別のリポジトリ（CD 用のリポジトリなど）')}</label>
      <label class="check"><input type="radio" bind:group={f.target} value="none" /> {t('git へは反映しない（イメージだけ）')}</label>
    </fieldset>

    {#if f.target === 'source'}
      <label class="field">{t('ソース管理のリポジトリ')}
        <select bind:value={f.source}>
          {#each system.sources as r (r.id)}<option value={r.id}>{t('{name}（{id}）', { name: r.id, id: r.remotes.map((m) => m.path).join(', ') })}</option>{/each}
        </select>
      </label>
      {#if srcRepo && srcRepo.remotes.length > 1}
        <label class="field">{t('リモート')}
          <select bind:value={f.remote}>
            <option value="">{t('主のリモート')}</option>
            {#each srcRepo.remotes as m (m.name)}<option value={m.name}>{t('{name}（{id}）', { name: m.name, id: `${m.forge}: ${m.path}` })}</option>{/each}
          </select>
        </label>
      {/if}
    {:else if f.target === 'repo'}
      <label class="field">{t('git ホスティングとの接続')}
        <select bind:value={f.forge}>
          {#each forges as x (x.id)}<option value={x.id}>{t('{name}（{id}）', { name: x.id, id: x.kind })}{x.description ? ` ${x.description}` : ''}</option>{/each}
        </select>
      </label>
      <label class="field">{t('ホスティング内のパス')}
        <input bind:value={f.path} class="mono" />
      </label>
      <label class="field">{t('push に使う URL（省略可）')}
        <input bind:value={f.url} class="mono" />
      </label>
    {/if}

    {#if f.target !== 'none'}
      <label class="field">{t('反映の方式')}
        <select bind:value={f.mode}>
          {#each modes as m (m.id)}<option value={m.id}>{m.label}</option>{/each}
        </select>
      </label>
      {#if mode?.needs === 'tag'}
        <label class="field">{t('タグ名の形（{date}・{seq}・{env} などを使えます）')}
          <input bind:value={f.tag_pattern} class="mono" />
        </label>
      {:else}
        <label class="field">{f.mode === 'pull-request' ? t('PR の向き先のブランチ') : t('反映先のブランチ')}
          <input bind:value={f.branch} class="mono" list="deploy-branches" placeholder={`release/${dp.env}`} />
          <datalist id="deploy-branches">
            {#each probe?.branch_names ?? [] as b (b)}<option value={b}></option>{/each}
          </datalist>
        </label>
      {/if}
      <div class="row">
        <button type="button" onclick={test} disabled={probing || (f.target === 'repo' ? !f.forge || !f.path.trim() : !f.source)}>{probing ? t('確かめています…') : t('確かめる')}</button>
        <span class="small muted">{t('git ls-remote で反映先を読み、ブランチがあるかを見ます（読むだけ）')}</span>
      </div>
      {#if probe?.error_message}
        <div class="bad-text small selectable">{probe.error_message}</div>
      {:else if probe}
        {#if stale}<div class="small muted">{t('入力が変わりました。もう一度確かめてください。')}</div>{/if}
        <ProbeResult r={probe} />
      {/if}
    {/if}

    <label class="field">{t('反映するイメージ')}
      <select bind:value={f.image} disabled={!system.images.length}>
        <option value="">{t('なし')}</option>
        {#each system.images as im (im.id)}<option value={im.id}>{im.id}</option>{/each}
      </select>
      {#if !system.images.length}<span class="small muted">{t('システムにイメージ（{table}）がありません', { table: '[[image]]' })}</span>{/if}
    </label>
    {#if f.image}
      <label class="field">{t('付けるタグの形（カンマ区切り。空で環境名）')}
        <input bind:value={f.image_tags} class="mono" placeholder={'{env}'} />
      </label>
    {/if}
    {#if system.lines.length > 1}
      <label class="field">{t('この環境へ出す系列')}
        <select bind:value={f.line}>
          <option value="">{t('（選んでください）')}</option>
          {#each system.lines as l (l.id)}<option value={l.id}>{t('{name}（{id}）', { name: l.id, id: l.branch })}</option>{/each}
        </select>
      </label>
    {/if}
    <details>
      <summary class="small">{t('そのほか')}</summary>
      <label class="field">{t('設定の overlay（空で環境名 {env}）', { env: dp.env })}
        <input bind:value={f.overlay} class="mono" />
      </label>
      <label class="field">{t('説明')}
        <input bind:value={f.description} />
      </label>
    </details>
    {#if f.target === 'none' && !f.image}<div class="small bad-text">{t('git の反映先かイメージのどちらかを決めてください')}</div>{/if}
    <p class="small muted">
      {dp.configured ? t('{path} を書き換えます（コメントは残します）。', { path: `systems/${system.id}/deploy/${dp.env}.toml` }) : t('{path} を作ります。', { path: `systems/${system.id}/deploy/${dp.env}.toml` })}{git ? t('保存すると管理リポジトリにコミットします。') : t('管理リポジトリが git ではないため、コミットはしません。')}
    </p>
  </Modal>
{/if}

<style>
  .bad-text {
    color: var(--bad);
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
</style>
