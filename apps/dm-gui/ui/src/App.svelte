<script>
  import { onMount } from 'svelte';
  import { onNotify, run, session } from './lib/api.js';
  import { dismiss, go, refresh, ui } from './lib/state.svelte.js';
  import Overview from './views/Overview.svelte';
  import Findings from './views/Findings.svelte';
  import Changes from './views/Changes.svelte';
  import ChangeDetail from './views/ChangeDetail.svelte';
  import EnvDiff from './views/EnvDiff.svelte';
  import History from './views/History.svelte';
  import Auth from './views/Auth.svelte';
  import Inventory from './views/Inventory.svelte';
  import LineDetail from './views/LineDetail.svelte';
  import Checks from './views/Checks.svelte';
  import Timeline from './views/Timeline.svelte';
  import Structure from './views/Structure.svelte';
  import ProjectCreate from './components/ProjectCreate.svelte';
  import ProjectRegister from './components/ProjectRegister.svelte';
  import SettingsDialog from './components/SettingsDialog.svelte';
  import { t } from './lib/i18n.js';
  import { applyPrefs } from './lib/prefs.svelte.js';

  // 設定（管理の枠組み）を先に、観測（状態の把握）、更新（スキャン・変更・反映）の順に並べる
  const NAV = [
    {
      group: () => t('設定'),
      items: [
        { id: 'structure', label: () => t('構成'), icon: 'M4 4h6v6H4zM14 4h6v6h-6zM9 14h6v6H9zM7 10v2h10v-2M12 12v2' },
      ],
    },
    {
      group: () => t('観測'),
      items: [
        { id: 'inventory', label: () => t('状態'), icon: 'M3 5h18M3 12h18M3 19h18M7 3v4M7 10v4M7 17v4', also: ['line'] },
        { id: 'checks', label: () => t('検査'), icon: 'M9 12l2 2 4-4M12 3l8 4v5c0 5-3.5 8-8 9-4.5-1-8-4-8-9V7z' },
        { id: 'timeline', label: () => t('変化'), icon: 'M3 12h4l3-8 4 16 3-8h4' },
      ],
    },
    {
      group: () => t('更新'),
      items: [
        { id: 'overview', label: () => t('スキャン'), icon: 'M3 3h7v7H3zM14 3h7v4h-7zM14 10h7v11h-7zM3 13h7v8H3z' },
        { id: 'findings', label: () => 'Finding', icon: 'M12 3l9 16H3zM12 10v4M12 17h.01' },
        { id: 'changes', label: () => t('変更'), icon: 'M6 3v12M18 9v12M6 15a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM18 3a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM6 9c0 4 12 2 12 6', also: ['change'] },
        { id: 'diff', label: () => t('環境差分'), icon: 'M4 6h7M4 12h7M4 18h7M15 6h5M15 12h5M15 18h5' },
      ],
    },
    {
      group: () => t('その他'),
      items: [
        { id: 'history', label: () => t('git と監査'), icon: 'M12 7v5l3 2M3 12a9 9 0 1 0 3-6.7L3 8M3 3v5h5' },
        { id: 'auth', label: () => t('認証'), icon: 'M7 11V7a5 5 0 0 1 10 0v4M5 11h14v10H5z' },
      ],
    },
  ];

  let startError = $state(null);
  let creating = $state(false);
  let registering = $state(false);
  let settings = $state(false);

  // 表示の設定（テーマ・言語・文字サイズ）を当てる
  $effect(() => applyPrefs());

  onMount(() => {
    let unlisten;
    (async () => {
      try {
        ui.session = await session();
        ui.projects = await run('project.list');
        ui.project = ui.projects[0]?.id ?? null;
      } catch (e) {
        startError = e.message;
      }
      unlisten = await onNotify((m) => ui.messages.push({ at: new Date(), text: m }));
    })();
    return () => unlisten?.();
  });

  const current = $derived(ui.projects.find((p) => p.id === ui.project));
</script>

<div class="layout">
  <aside class="sidebar">
    <div class="brand">
      <svg viewBox="0 0 24 24" aria-hidden="true"><rect width="24" height="24" rx="5" fill="#1e3a5f" /><rect x="4.8" y="14" width="3.8" height="4.7" fill="#fff" /><rect x="10.1" y="10.1" width="3.8" height="8.6" fill="#fff" /><rect x="15.4" y="6.2" width="3.8" height="12.5" fill="#5ec4a0" /></svg>
      <span>deploy-manager</span>
    </div>

    <label class="project">
      <span>{t('プロジェクト')}</span>
      <select bind:value={ui.project} onchange={() => go('structure')} disabled={!ui.projects.length}>
        {#each ui.projects as p (p.id)}
          <option value={p.id}>{p.name ? t('{name}（{id}）', { name: p.name, id: p.id }) : p.id}</option>
        {/each}
      </select>
    </label>
    <button type="button" class="new-project" onclick={() => (creating = true)} disabled={!ui.session}>{t('＋ 新しいプロジェクト')}</button>
    <button type="button" class="new-project" onclick={() => (registering = true)} disabled={!ui.session}>{t('＋ 既にある管理リポジトリを登録')}</button>

    <nav>
      {#each NAV as g, gi (gi)}
        <div class="group">{g.group()}</div>
        {#each g.items as n (n.id)}
          <button
            type="button"
            class:active={ui.view === n.id || n.also?.includes(ui.view)}
            aria-current={ui.view === n.id ? 'page' : undefined}
            onclick={() => go(n.id)}>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d={n.icon} /></svg>
            {n.label()}
          </button>
        {/each}
      {/each}
    </nav>

    <div class="who">
      {#if ui.session}
        <div title={t('操作主体（監査ログに記録）')}>👤 {ui.session.actor.id}</div>
        <div class="ws" title={ui.session.workspace}>{ui.session.workspace}</div>
        {#if ui.session.bridge}<div class="dev">{t('開発用ブリッジ')}</div>{/if}
      {/if}
      <button type="button" class="settings" onclick={() => (settings = true)}>⚙ {t('表示の設定')}</button>
    </div>
  </aside>

  <main>
    {#if startError}
      <div class="start-error card">
        <div class="body">
          <h2>{t('ワークスペースを読み込めません')}</h2>
          <p class="selectable">{startError}</p>
          <p class="muted small">{t('`dm-gui --workspace <workspace.toml>` または環境変数 DM_WORKSPACE で指定してください。')}</p>
        </div>
      </div>
    {:else if !ui.projects.length && ui.session}
      <div class="start-error card">
        <div class="body">
          <h2>{t('プロジェクトがありません')}</h2>
          <p class="muted">{t('はじめにプロジェクト（管理リポジトリ）を作るか、ほかの人が作って clone した管理リポジトリを登録します。')}</p>
          <div class="row">
            <button type="button" class="primary" onclick={() => (creating = true)}>{t('新しいプロジェクトを作る')}</button>
            <button type="button" onclick={() => (registering = true)}>{t('既にある管理リポジトリを登録')}</button>
          </div>
        </div>
      </div>
    {:else if ui.project}
      {#key ui.project}
        <div class="page">
          {#if ui.view === 'structure'}<Structure />
          {:else if ui.view === 'inventory'}<Inventory />
          {:else if ui.view === 'line'}<LineDetail app={ui.line.app} line={ui.line.line} />
          {:else if ui.view === 'checks'}<Checks />
          {:else if ui.view === 'timeline'}<Timeline />
          {:else if ui.view === 'overview'}<Overview project={current} />
          {:else if ui.view === 'findings'}<Findings />
          {:else if ui.view === 'changes'}<Changes />
          {:else if ui.view === 'change'}<ChangeDetail app={ui.change.app} id={ui.change.change} />
          {:else if ui.view === 'diff'}<EnvDiff />
          {:else if ui.view === 'history'}<History />
          {:else if ui.view === 'auth'}<Auth />
          {/if}
        </div>
      {/key}
    {/if}
  </main>
</div>

{#if ui.messages.length}
  <section class="messages card" aria-live="polite">
    <header>
      <h3>{t('操作からのお知らせ')}</h3>
      <button class="ghost small" onclick={() => (ui.messages = [])}>{t('閉じる')}</button>
    </header>
    <div class="body">
      {#each ui.messages as m, i (i)}
        <p class="selectable">{m.text}</p>
      {/each}
    </div>
  </section>
{/if}

<div class="notices" aria-live="polite">
  {#each ui.notices as n (n.id)}
    <div class="notice {n.tone}" role={n.tone === 'bad' ? 'alert' : 'status'}>
      <span class="selectable">{n.text}</span>
      <button class="ghost small" aria-label={t('閉じる')} onclick={() => dismiss(n.id)}>×</button>
    </div>
  {/each}
</div>

<ProjectCreate bind:open={creating} />
<ProjectRegister bind:open={registering} />
<SettingsDialog bind:open={settings} />

<svelte:window onkeydown={(e) => e.key === 'F5' && (e.preventDefault(), refresh())} />

<style>
  .layout {
    display: grid;
    grid-template-columns: 220px 1fr;
    height: 100%;
  }
  .sidebar {
    background: var(--sidebar);
    color: var(--sidebar-fg);
    display: flex;
    flex-direction: column;
    padding: 14px 10px;
    gap: 18px;
    overflow-y: auto;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 2px 6px;
    font-weight: 700;
    color: #fff;
    letter-spacing: 0.01em;
  }
  .brand svg {
    width: 24px;
    height: 24px;
  }
  .project {
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding: 0 6px;
    font-size: 11.5px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: color-mix(in srgb, var(--sidebar-fg) 75%, transparent);
  }
  .project select {
    text-transform: none;
    letter-spacing: 0;
    font-size: 13.5px;
    background: color-mix(in srgb, #fff 8%, transparent);
    color: #fff;
    border-color: color-mix(in srgb, #fff 18%, transparent);
  }
  .new-project {
    margin: -4px 6px 0;
    padding: 3px 6px;
    font-size: 12px;
    text-align: left;
    background: transparent;
    border: 0;
    color: color-mix(in srgb, var(--sidebar-fg) 80%, transparent);
  }
  .new-project:hover:not(:disabled) {
    color: #fff;
    background: color-mix(in srgb, #fff 8%, transparent);
  }
  .project select option {
    color: initial;
  }
  nav {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  nav .group {
    margin: 10px 10px 4px;
    font-size: 11px;
    letter-spacing: 0.05em;
    color: color-mix(in srgb, var(--sidebar-fg) 60%, transparent);
  }
  nav .group:first-child {
    margin-top: 0;
  }
  nav button {
    display: flex;
    align-items: center;
    gap: 10px;
    border: 0;
    background: transparent;
    color: var(--sidebar-fg);
    padding: 7px 10px;
    text-align: left;
    font-weight: 550;
  }
  nav button:hover:not(:disabled) {
    background: color-mix(in srgb, #fff 7%, transparent);
    color: #fff;
  }
  nav button.active {
    background: var(--sidebar-active);
    color: #fff;
  }
  nav svg {
    width: 17px;
    height: 17px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.8;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .who {
    margin-top: auto;
    padding: 8px 6px 0;
    border-top: 1px solid color-mix(in srgb, #fff 10%, transparent);
    font-size: 12px;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .ws {
    font-family: var(--mono);
    font-size: 11px;
    opacity: 0.7;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    direction: rtl;
    text-align: left;
  }
  .dev {
    color: #f0c36b;
  }
  .settings {
    margin-top: 6px;
    padding: 4px 6px;
    font-size: 12px;
    text-align: left;
    background: transparent;
    border: 0;
    color: var(--sidebar-fg);
  }
  .settings:hover:not(:disabled) {
    color: #fff;
    background: color-mix(in srgb, #fff 8%, transparent);
  }
  main {
    overflow: auto;
    min-width: 0;
  }
  .page {
    padding: 22px 26px 40px;
    max-width: 1400px;
  }
  .start-error {
    margin: 40px auto;
    max-width: 620px;
  }
  .start-error p {
    margin: 10px 0 0;
  }
  .notices {
    position: fixed;
    right: 16px;
    bottom: 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 50;
    max-width: min(480px, calc(100vw - 32px));
  }
  .notice {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 10px 8px 10px 14px;
    border-radius: 8px;
    box-shadow: 0 6px 24px rgb(0 0 0 / 18%);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 4px solid var(--info);
    white-space: pre-wrap;
  }
  .notice.ok {
    border-left-color: var(--ok);
  }
  .notice.bad {
    border-left-color: var(--bad);
  }
  .notice span {
    flex: 1;
  }
  .messages {
    position: fixed;
    right: 16px;
    top: 16px;
    width: min(460px, calc(100vw - 32px));
    z-index: 40;
    border-left: 4px solid var(--accent);
  }
  .messages p {
    margin: 0 0 8px;
    white-space: pre-wrap;
    font-family: var(--mono);
    font-size: 13px;
  }
</style>
