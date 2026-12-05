<script>
  // 系列の追加・変更（line.create / line.update）。ブランチはリポジトリを読んで選ぶ（source.test）。
  // 保存したら、その系列だけ状態を集めて、系列の画面を開く
  import Modal from './Modal.svelte';
  import ProbeResult from './ProbeResult.svelte';
  import { act, call, go, notice } from '../lib/state.svelte.js';
  import { lineStatusLabel } from '../lib/inventory.js';

  /** system: project.structure の systems の 1 件。line: 変更するときの系列（system.lines の 1 件）。追加のときは null */
  let { open = $bindable(false), system = null, line = null, git = true } = $props();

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
  });
  let f = $state(blank());
  let probe = $state(null);
  let probing = $state(false);
  let collect = $state(true);
  $effect(() => {
    if (!open || !system) return;
    probe = null;
    collect = true;
    f = line
      ? {
          ...blank(),
          id: line.id,
          source: line.repo,
          branch: line.branch_set ?? '',
          status: line.status ?? 'active',
          versions: line.versions ?? '',
          release_tag: line.release_tag ?? '',
          jdk: line.jdk ? String(line.jdk) : '',
          name: line.name ?? '',
          description: line.description ?? '',
        }
      : blank();
  });

  const idOk = $derived(/^[a-z0-9][a-z0-9._-]*$/.test(f.id) && (line || !system?.lines.some((l) => !l.implicit && l.id === f.id)));
  const jdkOk = $derived(!f.jdk.trim() || /^\d+$/.test(f.jdk.trim()));
  const tagOk = $derived(!f.release_tag.trim() || (f.release_tag.match(/\{version\}/g) ?? []).length === 1);
  const ok = $derived(idOk && f.source && jdkOk && tagOk);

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
    if (line && !line.implicit) await act(`系列 ${f.id} の変更`, 'line.update', input, { inDialog: true });
    else {
      for (const [k, v] of Object.entries(input)) if (v === '') delete input[k];
      await act(`系列 ${f.id} の追加`, 'line.create', input, { inDialog: true });
    }
    if (collect) {
      const [app, id] = [system.id, f.id];
      notice('info', `${app}/${id} の状態を集めています…`);
      act(`${app}/${id} の状態の収集`, 'inventory.collect', { system: app, line: id })
        .then(() => go('line', { app, line: id }))
        .catch(() => {});
    }
  }
</script>

{#if system}
  <Modal
    bind:open
    title={line && !line.implicit ? `系列 ${line.id}` : `${system.name ?? system.id} に系列を追加`}
    confirmLabel={line && !line.implicit ? '保存する' : '追加する'}
    canConfirm={ok}
    onconfirm={save}>
    <p class="small muted">系列は版の系統（リポジトリ × ブランチ）です。状態の観測と更新の提案の単位になり、成果物（Maven・イメージ）をここに付けます。</p>
    {#if system.lines.some((l) => l.implicit)}
      <p class="small warn-text">今はリポジトリごとの暗黙の系列（{system.lines.map((l) => l.id).join(', ')}）を使っています。系列を書くと、書いた系列だけを使います。</p>
    {/if}
    {#if !line || line.implicit}
      <label class="field">ID（例: 1.7、main。英小文字・数字・.-_）
        <input bind:value={f.id} placeholder="1.7" autocomplete="off" />
        {#if f.id && !idOk}<span class="small bad-text">使えない ID か、既にある系列です</span>{/if}
      </label>
    {/if}
    <label class="field">ソース管理のリポジトリ
      <select bind:value={f.source}>
        {#each system.sources as r (r.id)}<option value={r.id}>{r.id}（{r.remotes.map((m) => m.path).join(', ')}）</option>{/each}
      </select>
    </label>
    <label class="field">ブランチ（空でリポジトリの既定のブランチ）
      <input bind:value={f.branch} class="mono" list="line-branches" placeholder={probe?.default_branch ?? ''} />
      <datalist id="line-branches">
        {#each probe?.branch_names ?? [] as b (b)}<option value={b}></option>{/each}
      </datalist>
    </label>
    <div class="row">
      <button type="button" onclick={test} disabled={probing || !f.source}>{probing ? '確かめています…' : 'ブランチとタグを読む'}</button>
      <span class="small muted">git ls-remote で読みます（読むだけ）。読めたブランチを候補に出します</span>
    </div>
    {#if probe?.error_message}
      <div class="bad-text small selectable">{probe.error_message}</div>
    {:else if probe}
      <ProbeResult r={probe} />
    {/if}
    <label class="field">状態
      <select bind:value={f.status}>
        {#each statuses as s (s)}<option value={s}>{lineStatusLabel[s] ?? s}（{s}）</option>{/each}
      </select>
    </label>
    <label class="field">版の形（この系列の版。* を使えます。例: 1.7.*）
      <input bind:value={f.versions} class="mono" />
      {#if suggest.versions}<span class="small muted">候補: <button type="button" class="ghost small mono" onclick={() => (f.versions = suggest.versions)}>{suggest.versions}</button></span>{/if}
    </label>
    <label class="field">リリースの git タグの形（{'{version}'} を 1 つ。タグを打たない系列は空）
      <input bind:value={f.release_tag} class="mono" placeholder={'v{version}'} />
      {#if !tagOk}<span class="small bad-text">{'{version}'} を 1 つだけ含めてください</span>{/if}
      {#if suggest.release_tag}<span class="small muted">候補（読めたタグから）: <button type="button" class="ghost small mono" onclick={() => (f.release_tag = suggest.release_tag)}>{suggest.release_tag}</button></span>{/if}
    </label>
    <label class="field">ビルドに使う JDK（メジャー版。空でリポジトリの設定）
      <input bind:value={f.jdk} class="mono" placeholder="25" />
      {#if !jdkOk}<span class="small bad-text">数で指定してください</span>{/if}
    </label>
    <details>
      <summary class="small">表示名・説明</summary>
      <label class="field">表示名<input bind:value={f.name} /></label>
      <label class="field">説明<input bind:value={f.description} /></label>
    </details>
    <label class="check small"><input type="checkbox" bind:checked={collect} /> 保存したら、この系列の状態を集めて開く（git の fetch と、成果物の置き場の読み取り）</label>
    <p class="small muted">
      system.toml の [[line]] を{line && !line.implicit ? '書き換えます（コメントは残します）' : '足します'}。{git ? '保存すると管理リポジトリにコミットします。' : '管理リポジトリが git ではないため、コミットはしません。'}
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
</style>
