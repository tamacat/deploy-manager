<script>
  // 系列の追加・変更（line.create / line.update）。ブランチはリポジトリを読んで選ぶ（source.test）。
  // 保存したら、その系列だけ状態を集めて、系列の画面を開く
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.js';
  import ProbeResult from './ProbeResult.svelte';
  import { act, call, go, notice } from '../lib/state.svelte.js';
  import { lineStatusLabel } from '../lib/inventory.js';

  /**
   * system: project.structure の systems の 1 件。line: 変更するときの系列（system.lines の 1 件）。追加のときは null。
   * base: 追加のときに、もとにする系列（設定と成果物を写す。成果物のタグの中の系列 ID は新しい ID に置き換える）
   */
  let { open = $bindable(false), system = null, line = null, base = null, git = true } = $props();

  const statuses = ['active', 'maintained', 'dev', 'eol'];
  const blank = () => ({
    id: '',
    source: system?.sources[0]?.id ?? '',
    branch: '',
    status: 'active',
    versions: '',
    release_tag: '',
    jdk: '',
    name: '',
    description: '',
    up_name: '',
    up_mode: 'path',
    up_path: '',
    up_file: '',
    up_key: '',
    up_source: '',
    up_source_tag: '',
    up_track: '',
  });
  // 設定済みの系列から入力を作る
  const fromLine = (l) => {
    const u = l.upstream?.[0] ?? {};
    return {
      ...blank(),
      id: l.id,
      source: l.repo,
      branch: l.branch_set ?? '',
      status: l.status ?? 'active',
      versions: l.versions ?? '',
      release_tag: l.release_tag ?? '',
      jdk: l.jdk ? String(l.jdk) : '',
      name: l.name ?? '',
      description: l.description ?? '',
      up_name: u.name ?? '',
      up_mode: u.file ? 'file' : 'path',
      up_path: u.path ?? '',
      up_file: u.file ?? '',
      up_key: u.key ?? '',
      up_source: u.source ?? '',
      up_source_tag: u.source_tag ?? '',
      up_track: u.track ?? '',
    };
  };
  let f = $state(blank());
  let probe = $state(null);
  let probing = $state(false);
  let collect = $state(true);
  // 写す成果物（ID → { on, tags }。tags が null の間は、もとのタグの系列 ID を置き換えたもの）
  let copySel = $state({});
  $effect(() => {
    if (!open || !system) return;
    probe = null;
    collect = true;
    copySel = base ? Object.fromEntries(base.artifacts.map((x) => [x.id, { on: true, tags: null }])) : {};
    // 写すときは ID・版の形・表示名を空にする（新しい系列で決める）
    f = line ? fromLine(line) : base ? { ...fromLine(base), id: '', versions: '', name: '' } : blank();
  });

  const creating = $derived(!line || line.implicit);
  // 上流が 2 つ以上ある系列は画面では扱わない
  const upstreamLocked = $derived((line?.upstream?.length ?? 0) > 1);
  const hadUpstream = $derived((line?.upstream?.length ?? 0) > 0);
  const upOk = $derived(
    !f.up_name.trim() ||
      (/^[a-z0-9_-]+$/.test(f.up_name.trim()) &&
        (f.up_mode === 'path' ? (f.up_path.match(/\{version\}/g) ?? []).length === 1 : f.up_file.trim() && f.up_key.trim())),
  );
  // 成果物のタグの中の系列 ID を置き換える（例: 5.0-latest → 6.0-latest）
  const renameTag = (t) => (base && f.id ? t.replaceAll(base.id, f.id) : t);
  const copyTags = (x) => (copySel[x.id]?.tags ?? (x.tags ?? []).map(renameTag).join(', ')).trim();

  const idOk = $derived(/^[a-z0-9][a-z0-9._-]*$/.test(f.id) && (line || !system?.lines.some((l) => !l.implicit && l.id === f.id)));
  const jdkOk = $derived(!f.jdk.trim() || /^\d+$/.test(f.jdk.trim()));
  const tagOk = $derived(!f.release_tag.trim() || (f.release_tag.match(/\{version\}/g) ?? []).length === 1);
  const ok = $derived(idOk && f.source && jdkOk && tagOk && upOk);

  // ブランチ名とタグから、版の形とリリースのタグの形の候補を出す（例: v1.7 → 1.7.*、v1.7.0 → v{version}）
  const suggest = $derived.by(() => {
    const out = {};
    const m = (f.branch || f.id).match(/(\d+\.\d+)/);
    if (m && !f.versions) out.versions = `${m[1]}.*`;
    const tag = probe?.latest_tags?.find((t) => /\d+\.\d+/.test(t));
    if (tag && !f.release_tag) {
      const pre = tag.match(/^(.*?)\d+\.\d+/)?.[1] ?? '';
      out.release_tag = `${pre}{version}`;
    }
    return out;
  });

  async function test() {
    probing = true;
    try {
      const input = { system: system.id, source: f.source };
      if (f.branch.trim()) input.branch = f.branch.trim();
      probe = await call('source.test', input);
    } catch (e) {
      probe = { error_message: e.message };
    } finally {
      probing = false;
    }
  }

  async function save() {
    const input = {
      system: system.id,
      line: f.id,
      source: f.source,
      branch: f.branch.trim(),
      status: f.status,
      versions: f.versions.trim(),
      release_tag: f.release_tag.trim(),
      jdk: f.jdk.trim(),
      name: f.name,
      description: f.description,
    };
    if (!upstreamLocked && (f.up_name.trim() || hadUpstream)) {
      const byPath = f.up_mode === 'path';
      Object.assign(input, {
        upstream_name: f.up_name.trim(),
        ...(f.up_name.trim()
          ? {
              upstream_path: byPath ? f.up_path.trim() : '',
              upstream_file: byPath ? '' : f.up_file.trim(),
              upstream_key: byPath ? '' : f.up_key.trim(),
              upstream_source: f.up_source.trim(),
              upstream_source_tag: f.up_source_tag.trim(),
              upstream_track: f.up_track.trim(),
            }
          : {}),
      });
    }
    if (!creating) await act(t('系列 {id} の変更', { id: f.id }), 'line.update', input, { inDialog: true });
    else {
      for (const [k, v] of Object.entries(input)) if (v === '') delete input[k];
      await act(t('系列 {id} の追加', { id: f.id }), 'line.create', input, { inDialog: true });
      if (base) {
        // もとにした系列の成果物のうち、選んだものを写す（1 つずつ。失敗したらそこで止めて知らせる）
        for (const x of base.artifacts.filter((x) => copySel[x.id]?.on)) {
          const a = { system: system.id, line: f.id, artifact: x.id, kind: x.kind };
          if (x.kind === 'maven') Object.assign(a, { channel: x.channel, coordinates: x.coordinates });
          else Object.assign(a, { registry: x.registry, repository: x.repository, ...(copyTags(x) ? { tags: copyTags(x) } : {}) });
          await act(t('成果物 {id} を写す', { id: x.id }), 'artifact.create', a);
        }
      }
    }
    if (collect) {
      const [app, id] = [system.id, f.id];
      notice('info', t('{target} の状態を集めています…', { target: `${app}/${id}` }));
      act(t('{target} の状態の収集', { target: `${app}/${id}` }), 'inventory.collect', { system: app, line: id })
        .then(() => go('line', { app, line: id }))
        .catch(() => {});
    }
  }
</script>

{#if system}
  <Modal
    bind:open
    title={!creating ? t('系列 {line}', { line: line.id }) : base ? t('系列 {id} をもとに追加', { id: base.id }) : t('{name} に系列を追加', { name: system.name ?? system.id })}
    confirmLabel={!creating ? t('保存する') : t('追加する')}
    canConfirm={ok}
    onconfirm={save}>
    <p class="small muted">{t('系列は版の系統（リポジトリ × ブランチ）です。状態の観測と更新の提案の単位になり、成果物（Maven・イメージ）をここに付けます。')}</p>
    {#if system.lines.some((l) => l.implicit)}
      <p class="small warn-text">{t('今はリポジトリごとの暗黙の系列（{list}）を使っています。系列を書くと、書いた系列だけを使います。', { list: system.lines.map((l) => l.id).join(', ') })}</p>
    {/if}
    {#if creating}
      <label class="field">{t('ID（例: 1.7、main。英小文字・数字・.-_）')}
        <input bind:value={f.id} placeholder="1.7" autocomplete="off" />
        {#if f.id && !idOk}<span class="small bad-text">{t('使えない ID か、既にある系列です')}</span>{/if}
      </label>
    {/if}
    <label class="field">{t('ソース管理のリポジトリ')}
      <select bind:value={f.source}>
        {#each system.sources as r (r.id)}<option value={r.id}>{t('{name}（{id}）', { name: r.id, id: r.remotes.map((m) => m.path).join(', ') })}</option>{/each}
      </select>
    </label>
    <label class="field">{t('ブランチ（空でリポジトリの既定のブランチ）')}
      <input bind:value={f.branch} class="mono" list="line-branches" placeholder={probe?.default_branch ?? ''} />
      <datalist id="line-branches">
        {#each probe?.branch_names ?? [] as b (b)}<option value={b}></option>{/each}
      </datalist>
    </label>
    <div class="row">
      <button type="button" onclick={test} disabled={probing || !f.source}>{probing ? t('確かめています…') : t('ブランチとタグを読む')}</button>
      <span class="small muted">{t('git ls-remote で読みます（読むだけ）。読めたブランチを候補に出します')}</span>
    </div>
    {#if probe?.error_message}
      <div class="bad-text small selectable">{probe.error_message}</div>
    {:else if probe}
      <ProbeResult r={probe} />
    {/if}
    <label class="field">{t('状態')}
      <select bind:value={f.status}>
        {#each statuses as s (s)}<option value={s}>{t('{name}（{id}）', { name: lineStatusLabel[s] ?? s, id: s })}</option>{/each}
      </select>
    </label>
    <label class="field">{t('版の形（この系列の版。* を使えます。例: 1.7.*）')}
      <input bind:value={f.versions} class="mono" />
      {#if suggest.versions}<span class="small muted">{t('候補:')} <button type="button" class="ghost small mono" onclick={() => (f.versions = suggest.versions)}>{suggest.versions}</button></span>{/if}
    </label>
    <label class="field">{t('リリースの git タグの形（{version} を 1 つ。タグを打たない系列は空）')}
      <input bind:value={f.release_tag} class="mono" placeholder={'v{version}'} />
      {#if !tagOk}<span class="small bad-text">{t('{version} を 1 つだけ含めてください')}</span>{/if}
      {#if suggest.release_tag}<span class="small muted">{t('候補（読めたタグから）:')} <button type="button" class="ghost small mono" onclick={() => (f.release_tag = suggest.release_tag)}>{suggest.release_tag}</button></span>{/if}
    </label>
    <label class="field">{t('ビルドに使う JDK（メジャー版。更新の提案で使います。空ならソースの設定）')}
      <input bind:value={f.jdk} class="mono" inputmode="numeric" placeholder={t('例: 21（空ならソースの設定）')} />
      {#if !jdkOk}<span class="small bad-text">{t('数で指定してください')}</span>{/if}
    </label>
    <fieldset class="group">
      <legend class="small">{t('上流の版（取り込んでいる別のソフトウェア。例: Zabbix 本体）')}</legend>
      {#if upstreamLocked}
        <div class="small muted">{t('上流が {n} つあるため、画面では変えられません（system.toml で書きます）', { n: line.upstream.length })}</div>
      {:else}
        <label class="field">{t('名前（タグの形で {upstream.<名前>} として使えます。空で上流なし）')}
          <input bind:value={f.up_name} class="mono" placeholder="zabbix" />
        </label>
        {#if f.up_name.trim()}
          <div class="row small">
            <label class="check"><input type="radio" bind:group={f.up_mode} value="path" /> {t('版を名前に含むパスから読む')}</label>
            <label class="check"><input type="radio" bind:group={f.up_mode} value="file" /> {t('ファイルの KEY=VALUE から読む')}</label>
          </div>
          {#if f.up_mode === 'path'}
            <label class="field">{t('パスの形（{version} を 1 つ）')}
              <input bind:value={f.up_path} class="mono" placeholder={'sources/zabbix-{version}'} />
            </label>
          {:else}
            <label class="field">{t('ファイル')}<input bind:value={f.up_file} class="mono" placeholder="VERSION" /></label>
            <label class="field">KEY<input bind:value={f.up_key} class="mono" placeholder="ZABBIX_VERSION" /></label>
          {/if}
          <label class="field">{t('上流の git リポジトリ（新しい版をタグから探す。省略可）')}
            <input bind:value={f.up_source} class="mono" placeholder="https://github.com/zabbix/zabbix.git" />
          </label>
          {#if f.up_source.trim()}
            <label class="field">{t('上流のタグの形（省略時 {version}）')}<input bind:value={f.up_source_tag} class="mono" /></label>
            <label class="field">{t('追う版の範囲（省略時は今の版の先頭 2 つの数字）')}<input bind:value={f.up_track} class="mono" placeholder="7.0.*" /></label>
          {/if}
          {#if !upOk}<span class="small bad-text">{t('名前は英小文字・数字・-・_。パスの形には {version} を 1 つ、ファイルなら KEY も入れてください')}</span>{/if}
        {/if}
      {/if}
    </fieldset>
    {#if base && creating && base.artifacts.length}
      <fieldset class="group">
        <legend class="small">{t('写す成果物（タグの中の {from} は {to} に置き換えます。タグは直せます）', { from: base.id, to: f.id || t('新しい ID') })}</legend>
        {#each base.artifacts.filter((x) => copySel[x.id]) as x (x.id)}
          <div class="row small">
            <label class="check"><input type="checkbox" bind:checked={copySel[x.id].on} /> <b class="mono">{x.id}</b></label>
            {#if x.kind === 'image'}
              <input
                class="mono grow"
                value={copyTags(x)}
                disabled={!copySel[x.id].on}
                oninput={(e) => (copySel[x.id].tags = e.currentTarget.value)}
              />
            {:else}
              <span class="muted mono">{x.coordinates}</span>
            {/if}
          </div>
        {/each}
      </fieldset>
    {/if}
    <details>
      <summary class="small">{t('表示名・説明')}</summary>
      <label class="field">{t('表示名')}<input bind:value={f.name} /></label>
      <label class="field">{t('説明')}<input bind:value={f.description} /></label>
    </details>
    <label class="check small"><input type="checkbox" bind:checked={collect} /> {t('保存したら、この系列の状態を集めて開く（git の fetch と、成果物の置き場の読み取り）')}</label>
    <p class="small muted">
      {!creating ? t('{file} の {table} を書き換えます（コメントは残します）。', { file: 'system.toml', table: '[[line]]' }) : t('{file} に {table} を足します。', { file: 'system.toml', table: '[[line]]' })}{git ? t('保存すると管理リポジトリにコミットします。') : t('管理リポジトリが git ではないため、コミットはしません。')}
    </p>
  </Modal>
{/if}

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
  .grow {
    flex: 1;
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
