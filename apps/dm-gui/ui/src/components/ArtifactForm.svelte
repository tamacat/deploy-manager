<script>
  // 系列から出る成果物の追加・変更（artifact.create / artifact.update）。保存の前に置き場を読んで、版・タグを確かめる
  import Modal from './Modal.svelte';
  import StoreProbe from './StoreProbe.svelte';
  import { act, call } from '../lib/state.svelte.js';

  /**
   * system: systems の 1 件。line: その lines の 1 件。artifact: 変更するときの成果物（line.artifacts の 1 件）。
   * registries / channels: connections の置き場
   */
  let { open = $bindable(false), system = null, line = null, artifact = null, registries = [], channels = [], git = true } = $props();

  const blank = () => ({
    id: '',
    kind: channels.length || !registries.length ? 'maven' : 'image',
    channel: channels[0]?.id ?? '',
    coordinates: '',
    registry: registries[0]?.id ?? '',
    repository: '',
    tags: '{version}',
  });
  // ID の候補（jar・image）。系列の中ですでに使っていれば空にする
  const suggestId = (kind) => {
    const c = kind === 'maven' ? 'jar' : 'image';
    return (line?.artifacts ?? []).some((x) => x.id === c) ? '' : c;
  };
  const lastKind = () =>
    line?.artifacts?.at(-1)?.kind ?? (system?.lines ?? []).flatMap((l) => l.artifacts ?? []).at(-1)?.kind;
  let f = $state(blank());
  let probe = $state(null);
  let probing = $state(false);
  $effect(() => {
    if (!open || !line) return;
    probe = null;
    f = artifact
      ? {
          ...blank(),
          id: artifact.id,
          kind: artifact.kind,
          channel: artifact.channel ?? '',
          coordinates: artifact.coordinates ?? '',
          registry: artifact.registry ?? '',
          repository: artifact.repository ?? '',
          tags: (artifact.tags?.length ? artifact.tags : ['{version}']).join(', '),
        }
      : (() => {
          // 追加のとき: 種類は、この系列（なければこのシステム）で最後に足した成果物にそろえる
          const kind = lastKind() ?? blank().kind;
          return { ...blank(), kind, id: suggestId(kind) };
        })();
  });
  $effect(() => {
    // 種類を変えたら ID の候補もそろえる（追加のときだけ）
    if (!artifact && (f.id === 'jar' || f.id === 'image')) f.id = suggestId(f.kind);
  });

  const idOk = $derived(/^[a-z0-9][a-z0-9_-]*$/.test(f.id) && (artifact || !line?.artifacts.some((x) => x.id === f.id)));
  const ok = $derived(
    idOk &&
      (f.kind === 'maven'
        ? f.channel && /^[\w.-]+:[\w.-]+$/.test(f.coordinates.trim())
        : f.registry && /^[a-z0-9._-]+(\/[a-z0-9._-]+)*$/.test(f.repository.trim())),
  );

  async function test() {
    probing = true;
    try {
      probe =
        f.kind === 'maven'
          ? await call('channel.test', { channel: f.channel, coordinates: f.coordinates.trim() })
          : await call('registry.test', { registry: f.registry, repository: f.repository.trim() });
    } catch (e) {
      probe = { message: e.message };
    } finally {
      probing = false;
    }
  }

  async function save() {
    const base = { system: system.id, line: line.id, artifact: f.id };
    const fields =
      f.kind === 'maven'
        ? { channel: f.channel, coordinates: f.coordinates.trim() }
        : {
            registry: f.registry,
            repository: f.repository.trim(),
            // 既定（{version} だけ）なら書かない
            tags: (() => {
              const t = f.tags.split(',').map((s) => s.trim()).filter(Boolean);
              return t.length === 1 && t[0] === '{version}' ? '' : t.join(',');
            })(),
          };
    if (artifact) await act(`成果物 ${f.id} の変更`, 'artifact.update', { ...base, ...fields }, { inDialog: true });
    else {
      if (!fields.tags) delete fields.tags;
      await act(`成果物 ${f.id} の追加`, 'artifact.create', { ...base, kind: f.kind, ...fields }, { inDialog: true });
    }
  }
</script>

{#if system && line}
  <Modal
    bind:open
    title={artifact ? `系列 ${line.id} の成果物 ${artifact.id}` : `系列 ${line.id} に成果物を追加`}
    confirmLabel={artifact ? '保存する' : '追加する'}
    canConfirm={ok}
    onconfirm={save}>
    <p class="small muted">CI がこの系列から出す成果物です。置き場の版・タグを読み、リリース（git のタグ）と紐づけて検査します。</p>
    {#if !artifact}
      <label class="field">種類
        <select bind:value={f.kind}>
          <option value="maven">Maven の成果物</option>
          <option value="image">コンテナイメージ</option>
        </select>
      </label>
      <label class="field">ID（系列の中で一意。例: jar、image）
        <input bind:value={f.id} autocomplete="off" />
        {#if f.id && !idOk}<span class="small bad-text">使えない ID か、既にある成果物です</span>{/if}
      </label>
    {:else}
      <div class="small">種類: {f.kind === 'maven' ? 'Maven の成果物' : 'コンテナイメージ'}（種類は変えられません）</div>
    {/if}
    {#if f.kind === 'maven'}
      {#if channels.length}
        <label class="field">Maven の置き場
          <select bind:value={f.channel}>
            {#each channels as c (c.id)}<option value={c.id}>{c.id}（{c.url}）</option>{/each}
          </select>
        </label>
      {:else}
        <p class="small bad-text">Maven の置き場がありません。先に「接続」のタブで追加してください。</p>
      {/if}
      <label class="field">座標（groupId:artifactId）
        <input bind:value={f.coordinates} class="mono" placeholder="org.tamacat:tamacat-httpd" />
      </label>
    {:else}
      {#if registries.length}
        <label class="field">レジストリ
          <select bind:value={f.registry}>
            {#each registries as r (r.id)}<option value={r.id}>{r.id}（{r.url}）</option>{/each}
          </select>
        </label>
      {:else}
        <p class="small bad-text">レジストリがありません。先に「接続」のタブで追加してください。</p>
      {/if}
      <label class="field">レジストリ上のリポジトリ名
        <input bind:value={f.repository} class="mono" placeholder="tamacat/tamacat-httpd" />
      </label>
      <label class="field">タグの形（カンマ区切り。{'{version}'}・{'{date}'} を使えます。1.7・latest のような固定のタグは動くタグとして扱います）
        <input bind:value={f.tags} class="mono" />
      </label>
    {/if}
    <div class="row">
      <button type="button" onclick={test} disabled={probing || !ok}>{probing ? '確かめています…' : '確かめる'}</button>
      <span class="small muted">{f.kind === 'maven' ? 'maven-metadata.xml の版' : 'レジストリのタグの一覧'}を読みます（読むだけ）</span>
    </div>
    {#if probe}<StoreProbe r={probe} versions={line?.versions ?? ''} />{/if}
    <p class="small muted">
      system.toml の系列 {line.id} の [[line.artifact]] を{artifact ? '書き換えます（コメントは残します）' : '足します'}。{git ? '保存すると管理リポジトリにコミットします。' : '管理リポジトリが git ではないため、コミットはしません。'}
    </p>
  </Modal>
{/if}

<style>
  .bad-text {
    color: var(--bad);
  }
</style>
