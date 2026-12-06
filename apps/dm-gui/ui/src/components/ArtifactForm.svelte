<script>
  // 系列から出る成果物の追加・変更（artifact.create / artifact.update）。保存の前に置き場を読んで、版・タグを確かめる
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.js';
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
              const list = f.tags.split(',').map((s) => s.trim()).filter(Boolean);
              return list.length === 1 && list[0] === '{version}' ? '' : list.join(',');
            })(),
          };
    if (artifact) await act(t('成果物 {id} の変更', { id: f.id }), 'artifact.update', { ...base, ...fields }, { inDialog: true });
    else {
      if (!fields.tags) delete fields.tags;
      await act(t('成果物 {id} の追加', { id: f.id }), 'artifact.create', { ...base, kind: f.kind, ...fields }, { inDialog: true });
    }
  }
</script>

{#if system && line}
  <Modal
    bind:open
    title={artifact ? t('系列 {line} の成果物 {id}', { line: line.id, id: artifact.id }) : t('系列 {line} に成果物を追加', { line: line.id })}
    confirmLabel={artifact ? t('保存する') : t('追加する')}
    canConfirm={ok}
    onconfirm={save}>
    <p class="small muted">{t('CI がこの系列から出す成果物です。置き場の版・タグを読み、リリース（git のタグ）と紐づけて検査します。')}</p>
    {#if !artifact}
      <label class="field">{t('種類')}
        <select bind:value={f.kind}>
          <option value="maven">{t('Maven の成果物')}</option>
          <option value="image">{t('コンテナイメージ')}</option>
        </select>
      </label>
      <label class="field">{t('ID（系列の中で一意。例: jar、image）')}
        <input bind:value={f.id} autocomplete="off" />
        {#if f.id && !idOk}<span class="small bad-text">{t('使えない ID か、既にある成果物です')}</span>{/if}
      </label>
    {:else}
      <div class="small">{t('種類: {kind}（種類は変えられません）', { kind: f.kind === 'maven' ? t('Maven の成果物') : t('コンテナイメージ') })}</div>
    {/if}
    {#if f.kind === 'maven'}
      {#if channels.length}
        <label class="field">{t('Maven の置き場')}
          <select bind:value={f.channel}>
            {#each channels as c (c.id)}<option value={c.id}>{t('{name}（{id}）', { name: c.id, id: c.url })}</option>{/each}
          </select>
        </label>
      {:else}
        <p class="small bad-text">{t('Maven の置き場がありません。先に「接続」のタブで追加してください。')}</p>
      {/if}
      <label class="field">{t('座標（groupId:artifactId）')}
        <input bind:value={f.coordinates} class="mono" placeholder="org.tamacat:tamacat-httpd" />
      </label>
    {:else}
      {#if registries.length}
        <label class="field">{t('レジストリ')}
          <select bind:value={f.registry}>
            {#each registries as r (r.id)}<option value={r.id}>{t('{name}（{id}）', { name: r.id, id: r.url })}</option>{/each}
          </select>
        </label>
      {:else}
        <p class="small bad-text">{t('レジストリがありません。先に「接続」のタブで追加してください。')}</p>
      {/if}
      <label class="field">{t('レジストリ上のリポジトリ名')}
        <input bind:value={f.repository} class="mono" placeholder="tamacat/tamacat-httpd" />
      </label>
      <label class="field">{t('タグの形（カンマ区切り。{version}・{date} を使えます。1.7・latest のような固定のタグは動くタグとして扱います）')}
        <input bind:value={f.tags} class="mono" />
      </label>
    {/if}
    <div class="row">
      <button type="button" onclick={test} disabled={probing || !ok}>{probing ? t('確かめています…') : t('確かめる')}</button>
      <span class="small muted">{f.kind === 'maven' ? t('{file} の版を読みます（読むだけ）', { file: 'maven-metadata.xml' }) : t('レジストリのタグの一覧を読みます（読むだけ）')}</span>
    </div>
    {#if probe}<StoreProbe r={probe} versions={line?.versions ?? ''} />{/if}
    <p class="small muted">
      {artifact ? t('{file} の系列 {line} の {table} を書き換えます（コメントは残します）。', { file: 'system.toml', line: line.id, table: '[[line.artifact]]' }) : t('{file} の系列 {line} に {table} を足します。', { file: 'system.toml', line: line.id, table: '[[line.artifact]]' })}{git ? t('保存すると管理リポジトリにコミットします。') : t('管理リポジトリが git ではないため、コミットはしません。')}
    </p>
  </Modal>
{/if}

<style>
  .bad-text {
    color: var(--bad);
  }
</style>
