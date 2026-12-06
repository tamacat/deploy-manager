<script>
  // 表示の設定（テーマ・言語・文字サイズ・タイムゾーン）。変えるとすぐに画面に当たり、この端末に保存する
  import { t } from '../lib/i18n.js';
  import {
    FONT_SCALES,
    THEMES,
    applyPrefs,
    availableTimeZones,
    isValidTimeZone,
    prefs,
    savePrefs,
    systemTimeZone,
  } from '../lib/prefs.svelte.js';

  let { open = $bindable(false) } = $props();
  let dialog = $state();

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  const themeLabel = {
    system: () => t('OS の設定に合わせる'),
    light: () => t('ライト'),
    dark: () => t('ダーク'),
    contrast: () => t('ハイコントラスト'),
  };

  function changed() {
    savePrefs();
    applyPrefs();
  }

  const zones = availableTimeZones();
  let zoneInput = $state(prefs.timeZone === 'system' ? '' : prefs.timeZone);
  const zoneInvalid = $derived(zoneInput.trim() !== '' && !isValidTimeZone(zoneInput.trim()));

  function setZoneMode(mode) {
    if (mode === 'system') prefs.timeZone = 'system';
    else {
      const tz = zoneInput.trim() || systemTimeZone();
      zoneInput = tz;
      prefs.timeZone = tz;
    }
    changed();
  }
  function applyZone() {
    const tz = zoneInput.trim();
    if (tz && isValidTimeZone(tz)) {
      prefs.timeZone = tz;
      changed();
    }
  }
</script>

<dialog bind:this={dialog} onclose={() => (open = false)}>
  <div class="box">
    <h2>{t('表示の設定')}</h2>
    <p class="small muted">{t('この端末の表示の好みとして保存します（管理リポジトリには書きません）。')}</p>

    <fieldset>
      <legend>{t('テーマ')}</legend>
      <div class="themes">
        {#each THEMES as th (th)}
          <label class="theme" class:on={prefs.theme === th}>
            <input type="radio" name="theme" value={th} bind:group={prefs.theme} onchange={changed} />
            <span class="swatch {th}" aria-hidden="true"><span></span><span></span><span></span></span>
            {themeLabel[th]()}
          </label>
        {/each}
      </div>
    </fieldset>

    <label class="field">{t('言語')}
      <select bind:value={prefs.locale} onchange={changed}>
        <option value="ja">日本語</option><!-- i18n-ignore -->
        <option value="en">English</option>
      </select>
      <span class="small muted">{t('画面の文言と、ツールが返すメッセージ（エラー・指摘など）の言語です。')}</span>
    </label>

    <label class="field">{t('文字サイズ')}
      <select bind:value={prefs.fontScale} onchange={changed}>
        {#each FONT_SCALES as s (s)}<option value={s}>{Math.round(s * 100)}%</option>{/each}
      </select>
    </label>

    <fieldset>
      <legend>{t('タイムゾーン')}</legend>
      <label class="row small">
        <input type="radio" name="tz" checked={prefs.timeZone === 'system'} onchange={() => setZoneMode('system')} />
        {t('OS の設定（{zone}）', { zone: systemTimeZone() })}
      </label>
      <label class="row small">
        <input type="radio" name="tz" checked={prefs.timeZone !== 'system'} onchange={() => setZoneMode('custom')} />
        {t('指定する')}
        <input
          list="dm-zones"
          class="mono"
          bind:value={zoneInput}
          onchange={applyZone}
          disabled={prefs.timeZone === 'system'}
          placeholder="Asia/Tokyo"
          aria-invalid={zoneInvalid} />
      </label>
      <datalist id="dm-zones">{#each zones as z (z)}<option value={z}></option>{/each}</datalist>
      {#if zoneInvalid}<span class="small bad-text">{t('知らないタイムゾーンです')}</span>{/if}
      <span class="small muted">{t('画面の日時をこのタイムゾーンで出します。')}</span>
    </fieldset>

    <div class="actions">
      <button type="button" class="primary" onclick={() => (open = false)}>{t('閉じる')}</button>
    </div>
  </div>
</dialog>

<style>
  dialog {
    width: min(520px, calc(100vw - 32px));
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
  .box {
    padding: 20px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .box > p {
    margin: -8px 0 0;
  }
  fieldset {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 8px 12px 12px;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  legend {
    padding: 0 4px;
    font-size: 12.5px;
    color: var(--fg-2);
  }
  .themes {
    display: grid;
    grid-template-columns: repeat(2, 1fr);
    gap: 6px;
  }
  .theme {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border: 1px solid var(--border);
    border-radius: 6px;
    cursor: pointer;
  }
  .theme.on {
    border-color: var(--accent);
    background: var(--accent-bg);
  }
  .theme input {
    margin: 0;
  }
  .swatch {
    display: inline-flex;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    overflow: hidden;
  }
  .swatch span {
    width: 10px;
    height: 18px;
  }
  .swatch.light span:nth-child(1),
  .swatch.system span:nth-child(1) {
    background: #16263d;
  }
  .swatch.light span:nth-child(2),
  .swatch.system span:nth-child(2) {
    background: #f6f7f9;
  }
  .swatch.light span:nth-child(3) {
    background: #1f5fae;
  }
  .swatch.system span:nth-child(3) {
    background: #181d26;
  }
  .swatch.dark span:nth-child(1) {
    background: #0c1119;
  }
  .swatch.dark span:nth-child(2) {
    background: #181d26;
  }
  .swatch.dark span:nth-child(3) {
    background: #5d9be6;
  }
  .swatch.contrast span:nth-child(1) {
    background: #000;
  }
  .swatch.contrast span:nth-child(2) {
    background: #fff;
  }
  .swatch.contrast span:nth-child(3) {
    background: #ffd166;
  }
  .bad-text {
    color: var(--bad);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
  }
</style>
