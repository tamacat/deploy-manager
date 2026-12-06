<script>
  // 非同期の読み込みを 1 か所で扱う（読み込み中・エラー・結果）
  import { untrack } from 'svelte';
  import { t } from '../lib/i18n.js';

  let { load, deps = [], children } = $props();
  let state = $state({ loading: true, error: null, data: null });
  let seq = 0;

  $effect(() => {
    // 依存（deps の各要素）が変わったら読み直す。state は依存にしない
    for (const d of deps) void d;
    untrack(() => {
      const id = ++seq;
      state.loading = true;
      load()
        .then((data) => {
          if (id === seq) state = { loading: false, error: null, data };
        })
        .catch((e) => {
          if (id === seq) state = { loading: false, error: e, data: null };
        });
    });
  });
</script>

{#if state.error}
  <div class="error" role="alert">
    <strong>{t('読み込めませんでした')}</strong>
    <div class="selectable">{state.error.message}</div>
  </div>
{:else if state.loading && state.data === null}
  <div class="loading" aria-busy="true"><span class="spinner"></span>{t('読み込み中…')}</div>
{:else}
  {@render children(state.data)}
{/if}

<style>
  .loading {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 24px 16px;
    color: var(--fg-3);
  }
  .spinner {
    width: 14px;
    height: 14px;
    border: 2px solid var(--border-strong);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .error {
    margin: 12px 16px;
    padding: 10px 12px;
    border-radius: 6px;
    background: var(--bad-bg);
    color: var(--bad);
    white-space: pre-wrap;
  }
</style>
