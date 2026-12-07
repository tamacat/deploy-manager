<script>
  // システムのソース管理へのリポジトリの連携（source.create / source.update）。保存の前に「確かめる」で読めるか見る
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.js';
  import ProbeResult from './ProbeResult.svelte';
  import { act, call } from '../lib/state.svelte.js';

  /**
   * system: システム ID。source: 変更するときのリポジトリ（project.structure の sources の 1 件）。追加のときは null。
   * forges: 接続の一覧（connections.forges）
   */
  let { open = $bindable(false), system, source = null, forges = [], git = true } = $props();

  const pathHint = {
    github: 'tamacat/tamacat-httpd',
    'azure-devops': 'project/_git/repo',
    codecommit: 'repo-name',
    gitlab: 'group/repo',
    bitbucket: 'workspace/repo',
    gitea: 'owner/repo',
    generic: 'repo.git',
  };

  const blank = () => ({ id: '', forge: forges[0]?.id ?? '', path: '', url: '', branch: '', updater: '', jdk: '', exclude: '', goTarget: '', goTags: '', goPackages: '' });
  let f = $state(blank());
  let probe = $state(null);
  let probing = $state(false);
  $effect(() => {
    if (!open) return;
    probe = null;
    if (source) {
      const m = source.remotes.find((x) => x.primary) ?? source.remotes[0] ?? {};
      f = {
        id: source.id,
        forge: m.forge ?? '',
        path: m.path ?? '',
        url: m.url_set ?? '',
        branch: source.branch ?? '',
        updater: source.updater ?? '',
        jdk: source.update?.jdk ? String(source.update.jdk) : '',
        exclude: (source.scan_exclude ?? []).join('\n'),
        goTarget: [source.go_target ?? []].flat().join(', '),
        goTags: (source.go_tags ?? []).join(', '),
        goPackages: (source.go_packages ?? []).join('\n'),
      };
    } else f = blank();
  });

  const forge = $derived(forges.find((x) => x.id === f.forge));
  const idOk = $derived(/^[a-z0-9][a-z0-9_-]*$/.test(f.id));
  const listItems = (s) => s.split(/[\n,]/).map((x) => x.trim()).filter(Boolean);
  const goTargetOk = $derived(listItems(f.goTarget).every((x) => /^[a-z0-9]+\/[a-z0-9]+$/.test(x)));
  const goTagsOk = $derived(listItems(f.goTags).every((x) => /^[A-Za-z0-9_.-]+$/.test(x)));
  const ok = $derived(idOk && f.forge && f.path.trim() && goTargetOk && goTagsOk && (!f.updater || !f.jdk.trim() || /^\d+$/.test(f.jdk.trim())));
  // 確かめた値と今の値が違えば、結果は古い
  const stale = $derived(probe && (probe.forge !== f.forge || probe.path !== f.path.trim().replace(/^\/+|\/+$/g, '')));

  async function test() {
    probing = true;
    try {
      const input = { forge: f.forge, path: f.path };
      if (f.url.trim()) input.url = f.url.trim();
      if (f.branch.trim()) input.branch = f.branch.trim();
      probe = await call('source.test', input);
    } catch (e) {
      probe = { error_message: e.message };
    } finally {
      probing = false;
    }
  }

  async function save() {
    const input = { system, source: f.id, forge: f.forge, path: f.path, url: f.url, branch: f.branch, updater: f.updater, jdk: f.updater ? f.jdk : '', scan_exclude: f.exclude, go_target: f.goTarget, go_tags: f.goTags, go_packages: f.goPackages };
    if (source) await act(t('ソース {id} の変更', { id: f.id }), 'source.update', input, { inDialog: true });
    else {
      if (!input.url) delete input.url;
      if (!input.branch) delete input.branch;
      if (!input.updater) delete input.updater;
      if (!input.jdk) delete input.jdk;
      if (!input.scan_exclude.trim()) delete input.scan_exclude;
      if (!input.go_target.trim()) delete input.go_target;
      if (!input.go_tags.trim()) delete input.go_tags;
      if (!input.go_packages.trim()) delete input.go_packages;
      await act(t('ソース {id} の連携', { id: f.id }), 'source.create', input, { inDialog: true });
    }
  }
</script>

<Modal bind:open title={source ? t('ソース {id} の連携', { id: source.id }) : t('システム {id} のソース管理にリポジトリを連携', { id: system })} confirmLabel={source ? t('保存する') : t('連携する')} canConfirm={ok} onconfirm={save}>
  <p class="small muted">{t('ソースのある git リポジトリです。状態の観測・スキャン・更新の提案の対象になります。')}</p>
  {#if !source}
    <label class="field">{t('ID（システムの中での名前。英小文字・数字・-・_）')}
      <input bind:value={f.id} placeholder="api" autocomplete="off" />
    </label>
  {/if}
  {#if forges.length}
    <label class="field">{t('git ホスティングとの接続')}
      <select bind:value={f.forge}>
        {#each forges as x (x.id)}<option value={x.id}>{t('{name}（{id}）', { name: x.id, id: x.kind })}{x.description ? ` ${x.description}` : ''}</option>{/each}
      </select>
    </label>
  {:else}
    <p class="bad-text small">{t('git ホスティングとの接続がありません。先に「接続」のタブで追加してください。')}</p>
  {/if}
  <label class="field">{t('ホスティング内のパス')}
    <input bind:value={f.path} class="mono" placeholder={pathHint[forge?.kind] ?? ''} />
  </label>
  <label class="field">{t('clone に使う URL（省略可。SSH の URL などを使うとき）')}
    <input bind:value={f.url} class="mono" />
  </label>
  <label class="field">{t('既定のブランチ（省略時はリモートの既定のブランチ）')}
    <input bind:value={f.branch} class="mono" list="source-branches" placeholder={probe?.default_branch ?? ''} />
    <datalist id="source-branches">
      {#each probe?.branch_names ?? [] as b (b)}<option value={b}></option>{/each}
    </datalist>
    {#if probe?.default_branch && f.branch.trim() === probe.default_branch}
      <span class="small muted">
        {t('リモートの既定のブランチと同じです。空にしても今は同じ動きで、空ならリモートの既定が変わったときに追従します（書くと固定）。')}
        <button type="button" class="ghost small" onclick={() => (f.branch = '')}>{t('空にする')}</button>
      </span>
    {/if}
  </label>
  <label class="field">{t('更新アダプタ')}
    <select bind:value={f.updater}>
      <option value="">{t('なし（更新の提案をしない）')}</option>
      <option value="maven">{t('{name}（{id}）', { name: 'Maven', id: 'dependency-auto-update-tool' })}</option>
    </select>
  </label>
  {#if f.updater}
    <label class="field">{t('ビルドに使う JDK（メジャー版。例: 21。系列に JDK が無いときに使います。workspace.toml の [jdk] に場所が要ります）')}
      <input bind:value={f.jdk} class="mono" inputmode="numeric" placeholder="21" />
    </label>
    {#if f.jdk.trim() && !/^\d+$/.test(f.jdk.trim())}<span class="small bad-text">{t('数で入れてください（例: 21）')}</span>{/if}
  {/if}
  <label class="field">{t('スキャンから外すパス（1 行に 1 つ。リポジトリからの相対パスで、* を使えます。ディレクトリならその下すべて）')}
    <textarea rows="2" class="mono" bind:value={f.exclude} placeholder="sources/*/sass/icons"></textarea>
    <span class="small muted">{t('成果物に入らない道具の lock ファイル（上流のソースにある開発用の package-lock.json など）を外します。外したファイルはスキャンの結果に残ります。')}</span>
  </label>
  <label class="field">{t('Go のビルドの対象（GOOS/GOARCH。カンマで区切って複数書けます）')}
    <input class="mono" bind:value={f.goTarget} placeholder="linux/amd64, windows/amd64" />
  </label>
  {#if !goTargetOk}<span class="small bad-text">{t('GOOS/GOARCH の形で入れてください（例: linux/amd64）')}</span>{/if}
  <label class="field">{t('Go のビルドタグ（go build -tags に渡すもの。カンマで区切る）')}
    <input class="mono" bind:value={f.goTags} placeholder="openssl, pcre2" />
  </label>
  {#if !goTagsOk}<span class="small bad-text">{t('タグには英数字と _ . - だけが使えます')}</span>{/if}
  <label class="field">{t('Go のビルドする main パッケージ（1 行に 1 つ。go.mod からの相対パス）')}
    <textarea rows="2" class="mono" bind:value={f.goPackages} placeholder="./cmd/zabbix_agent2"></textarea>
    <span class="small muted">{t('workspace.toml に Go（[tools.go]）があれば、スキャンのときに go.mod の依存のうち、どれかの対象でバイナリに入るものを go list で確かめ、どの対象でも入らないものの Finding を成果物に入らない扱いにします。対象の既定は linux/amd64、main パッケージの既定はモジュールのすべてです。')}</span>
  </label>
  <div class="row">
    <button type="button" onclick={test} disabled={probing || !f.forge || !f.path.trim()}>{probing ? t('確かめています…') : t('確かめる')}</button>
    <span class="small muted">{t('git ls-remote でブランチとタグを、対応するホスティングでは API で PR を読みます（読むだけ）')}</span>
  </div>
  {#if probe?.error_message}
    <div class="bad-text small selectable">{probe.error_message}</div>
  {:else if probe}
    {#if stale}<div class="small muted">{t('入力が変わりました。もう一度確かめてください。')}</div>{/if}
    <ProbeResult r={probe} />
  {/if}
  <p class="small muted">
    {source ? t('{file} の {table} を書き換えます（コメントは残します）。', { file: 'system.toml', table: '[[source]]' }) : t('{file} に {table} を足します。', { file: 'system.toml', table: '[[source]]' })}{git ? t('保存すると管理リポジトリにコミットします。') : t('管理リポジトリが git ではないため、コミットはしません。')}
  </p>
</Modal>

<style>
  .bad-text {
    color: var(--bad);
  }
</style>
