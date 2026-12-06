<script>
  import { t } from '../lib/i18n.js';
  // 確認ダイアログ。confirm が Promise を返す間はボタンを無効にする
  let {
    open = $bindable(false),
    title,
    confirmLabel,
    tone = 'primary',
    canConfirm = true,
    onconfirm,
    children,
  } = $props();
  let dialog = $state();
  let busy = $state(false);
  let error = $state(null);

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) {
      error = null;
      dialog.showModal();
    } else if (!open && dialog.open) dialog.close();
  });

  // Enter で確定する（IME の変換の確定、textarea の改行、ボタン・選択の上の Enter は除く）
  function onkeydown(e) {
    if (e.key !== 'Enter' || e.isComposing || e.keyCode === 229 || e.shiftKey || e.ctrlKey || e.altKey || e.metaKey) return;
    const tag = e.target?.tagName;
    if (tag !== 'INPUT' || ['checkbox', 'radio', 'button', 'submit'].includes(e.target.type)) return;
    e.preventDefault();
    if (!busy && canConfirm && tone !== 'danger') confirm();
  }

  async function confirm() {
    busy = true;
    error = null;
    try {
      await onconfirm?.();
      open = false;
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }
</script>

<dialog bind:this={dialog} onclose={() => (open = false)} oncancel={(e) => busy && e.preventDefault()} {onkeydown}>
  <form method="dialog" onsubmit={(e) => e.preventDefault()}>
    <h2>{title}</h2>
    <div class="content">{@render children()}</div>
    {#if error}<div class="error selectable" role="alert">{error}</div>{/if}
    <div class="actions">
      <button type="button" disabled={busy} onclick={() => (open = false)}>{t('キャンセル')}</button>
      <button
        type="button"
        class={tone === 'danger' ? 'danger solid' : 'primary'}
        disabled={busy || !canConfirm}
        onclick={confirm}>{busy ? t('実行中…') : (confirmLabel ?? t('実行'))}</button>
    </div>
  </form>
</dialog>

<style>
  dialog {
    width: min(560px, calc(100vw - 32px));
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--surface);
    color: var(--fg);
    box-shadow: 0 12px 40px rgb(0 0 0 / 25%);
  }
  dialog::backdrop {
    background: rgb(10 15 25 / 45%);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 20px;
  }
  .content {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .error {
    padding: 8px 10px;
    border-radius: 6px;
    background: var(--bad-bg);
    color: var(--bad);
    white-space: pre-wrap;
  }
</style>
