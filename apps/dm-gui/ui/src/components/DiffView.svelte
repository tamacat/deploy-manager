<script>
  import { t } from '../lib/i18n.js';
  // unified diff を行ごとに色分けして表示する（ファイルごとに折りたたみ）
  let { patch = '' } = $props();

  const files = $derived.by(() => {
    const out = [];
    let cur = null;
    let oldNo = 0;
    let newNo = 0;
    for (const line of patch.split('\n')) {
      if (line.startsWith('diff --git ')) {
        const m = line.match(/^diff --git a\/(.*) b\/(.*)$/);
        cur = { name: m ? m[2] : line.slice(11), lines: [], add: 0, del: 0 };
        out.push(cur);
        continue;
      }
      if (!cur) continue;
      if (line.startsWith('@@')) {
        const m = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/);
        if (m) {
          oldNo = Number(m[1]);
          newNo = Number(m[2]);
        }
        cur.lines.push({ kind: 'hunk', text: line });
      } else if (line.startsWith('+++') || line.startsWith('---') || /^(index|new file|deleted file|similarity|rename|old mode|new mode|Binary)/.test(line)) {
        if (line.startsWith('Binary')) cur.lines.push({ kind: 'meta', text: line });
      } else if (line.startsWith('+')) {
        cur.lines.push({ kind: 'add', text: line.slice(1), n: newNo++ });
        cur.add++;
      } else if (line.startsWith('-')) {
        cur.lines.push({ kind: 'del', text: line.slice(1), o: oldNo++ });
        cur.del++;
      } else if (line.startsWith('\\')) {
        cur.lines.push({ kind: 'meta', text: line });
      } else if (cur.lines.length) {
        cur.lines.push({ kind: 'ctx', text: line.slice(1), o: oldNo++, n: newNo++ });
      }
    }
    return out;
  });
</script>

{#if !files.length}
  <div class="empty">{t('差分はありません')}</div>
{:else}
  {#each files as f (f.name)}
    <details class="file" open>
      <summary>
        <span class="mono name">{f.name}</span>
        <span class="add">+{f.add}</span><span class="del">−{f.del}</span>
      </summary>
      <div class="scroll">
        <table class="code">
          <tbody>
            {#each f.lines as l, i (i)}
              <tr class={l.kind}>
                <td class="ln">{l.kind === 'add' || l.kind === 'hunk' || l.kind === 'meta' ? '' : (l.o ?? '')}</td>
                <td class="ln">{l.kind === 'del' || l.kind === 'hunk' || l.kind === 'meta' ? '' : (l.n ?? '')}</td>
                <td class="sign">{l.kind === 'add' ? '+' : l.kind === 'del' ? '−' : ''}</td>
                <td class="text">{l.text}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </details>
  {/each}
{/if}

<style>
  .file {
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: hidden;
    background: var(--surface);
  }
  .file + .file {
    margin-top: 12px;
  }
  summary {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 7px 12px;
    background: var(--surface-2);
    cursor: pointer;
    border-bottom: 1px solid var(--border);
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .add {
    color: var(--ok);
    font-weight: 600;
    font-size: 12.5px;
  }
  .del {
    color: var(--bad);
    font-weight: 600;
    font-size: 12.5px;
  }
  .scroll {
    overflow-x: auto;
  }
  table.code {
    font-family: var(--mono);
    font-size: 12.5px;
    line-height: 1.55;
    width: 100%;
    border-collapse: collapse;
  }
  table.code td {
    padding: 0 8px;
    border: 0;
    white-space: pre;
  }
  td.ln {
    width: 1%;
    min-width: 44px;
    text-align: right;
    color: var(--fg-3);
    user-select: none;
    border-right: 1px solid var(--border) !important;
  }
  td.sign {
    width: 1%;
    user-select: none;
    color: var(--fg-3);
  }
  td.text {
    user-select: text;
  }
  tr.add td {
    background: var(--add-bg);
  }
  tr.add td.text,
  tr.add td.sign {
    color: var(--add-fg);
  }
  tr.del td {
    background: var(--del-bg);
  }
  tr.del td.text,
  tr.del td.sign {
    color: var(--del-fg);
  }
  tr.hunk td {
    background: var(--hunk-bg);
    color: var(--fg-3);
    padding-top: 2px;
    padding-bottom: 2px;
  }
  tr.meta td {
    color: var(--fg-3);
    font-style: italic;
  }
</style>
