<script>
  import Badge from '../components/Badge.svelte';
  import Loader from '../components/Loader.svelte';
  import { time } from '../lib/format.js';
  import { act, call, ui } from '../lib/state.svelte.js';

  let busy = $state('');

  const load = () => call('auth.status');

  async function login(cloud) {
    busy = cloud;
    try {
      await act(`${cloud} へのサインイン`, 'auth.login', { cloud });
    } catch {
      /* 通知済み */
    } finally {
      busy = '';
    }
  }

  async function logout(cloud) {
    busy = cloud;
    try {
      await act(`${cloud} のサインアウト`, 'auth.logout', { cloud });
    } catch {
      /* 通知済み */
    } finally {
      busy = '';
    }
  }

  const methodLabel = {
    entra: 'Entra ID',
    sigv4: 'AWS（SigV4）',
    token: 'トークン（環境変数）',
    pat: 'PAT（環境変数）',
    'git-credential': 'git の資格情報',
    ssh: 'SSH',
  };
</script>

<div class="stack">
  <header>
    <h1>認証</h1>
    <p class="muted small m0">
      サインインはデバイス認可で行います。表示されるコードを、ブラウザで開いた認証ページに入力してください。トークンはこの PC の state ディレクトリに保存します。
    </p>
  </header>

  <Loader {load} deps={[ui.project, ui.tick]}>
    {#snippet children(d)}
      <section class="card">
        <header><h2>クラウド</h2></header>
        <div class="flush">
          {#if d.clouds.length}
            <table>
              <thead><tr><th>クラウド</th><th>種類</th><th>状態</th><th></th></tr></thead>
              <tbody>
                {#each d.clouds as c (c.cloud)}
                  <tr>
                    <td class="mono">{c.cloud}</td>
                    <td>{c.kind === 'aws' ? 'AWS IAM Identity Center' : c.kind === 'azure' ? 'Entra ID' : c.kind}</td>
                    <td>
                      {#if c.status.error}
                        <Badge tone="warn">設定が必要</Badge>
                        <div class="small selectable err">{c.status.error}</div>
                      {:else if c.status.logged_in}
                        <Badge tone="ok">サインイン済み</Badge>
                        {#if c.status.expires_at}<span class="small muted">期限 {time(c.status.expires_at)}</span>{/if}
                      {:else}
                        <Badge>未サインイン</Badge>
                      {/if}
                    </td>
                    <td class="num">
                      {#if !c.status.error}
                        <div class="row" style="justify-content:flex-end">
                          {#if c.status.logged_in}
                            <button class="small" disabled={!!busy} onclick={() => logout(c.cloud)}>サインアウト</button>
                          {/if}
                          <button class="small primary" disabled={!!busy} onclick={() => login(c.cloud)}>
                            {busy === c.cloud ? 'コードの入力を待っています…' : 'サインイン'}
                          </button>
                        </div>
                      {/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <div class="empty">clouds/ にクラウドの定義はありません</div>
          {/if}
        </div>
      </section>

      <section class="card">
        <header><h2>git ホスティング</h2></header>
        <div class="flush">
          <table>
            <thead><tr><th>forge</th><th>種類</th><th>認証方式</th><th>クラウド</th><th>PR</th><th>資格情報ヘルパー</th></tr></thead>
            <tbody>
              {#each d.forges as f (f.forge)}
                <tr>
                  <td class="mono">{f.forge}</td>
                  <td>{f.kind}</td>
                  <td>{methodLabel[f.method] ?? f.method}</td>
                  <td class="mono small">{f.cloud ?? '—'}</td>
                  <td>{#if f.pull_requests}<Badge tone="ok">対応</Badge>{:else}<span class="muted">—</span>{/if}</td>
                  <td>{#if f.git_helper}<Badge tone="info" title="push のときに dm が短期の資格情報を作って git に渡す">dm</Badge>{:else}<span class="muted small">ユーザーの git 設定</span>{/if}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </section>
    {/snippet}
  </Loader>
</div>

<style>
  .m0 {
    margin: 4px 0 0;
  }
  .err {
    margin-top: 4px;
    color: var(--fg-2);
    max-width: 560px;
  }
</style>
