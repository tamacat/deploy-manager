import { defineConfig, loadEnv } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));

/**
 * 開発用のブリッジ（`npm run dev` のときだけ動く。ビルド結果には含まれない）。
 * ブラウザで画面を確かめるために、Tauri の代わりに `dm --json` を子プロセスで呼ぶ。
 * - DM_WORKSPACE: ワークスペース（必須）
 * - DM_BIN: dm の実行ファイル（既定: リポジトリの target/debug/dm）
 * - DM_ACTOR_ID: 操作主体の ID
 * 環境変数か、ui/.env.local（git では管理しない）に書く。
 * 操作主体は CLI と同じ（DM_ACTOR_ID またはログオン名）。localhost 以外からの要求は断る。
 */
function devBridge(env) {
  const bin =
    env.DM_BIN || path.resolve(here, '../../../target/debug', process.platform === 'win32' ? 'dm.exe' : 'dm');
  const workspace = env.DM_WORKSPACE;
  const actorId = env.DM_ACTOR_ID || process.env.USERNAME || process.env.USER || 'unknown';
  const local = (req) => /^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/.test(req.headers.host ?? '');

  const send = (res, status, body) => {
    res.statusCode = status;
    res.setHeader('content-type', 'application/json; charset=utf-8');
    res.end(JSON.stringify(body));
  };

  const args = (name, input) => {
    const [noun, ...verb] = name.split('.');
    const a = ['-w', workspace, '--json'];
    for (const [k, v] of Object.entries(input ?? {})) {
      if (v === undefined || v === null || v === '') continue;
      if (k === 'project') a.push('-p', String(v));
    }
    a.push(noun, verb.join('.'));
    for (const [k, v] of Object.entries(input ?? {})) {
      // 空文字は Tauri と同じく値として渡す（変更の操作で「消す」の意味になる）
      if (k === 'project' || v === undefined || v === null) continue;
      a.push(`--${k.replaceAll('_', '-')}=${v}`);
    }
    return a;
  };

  return {
    name: 'dm-dev-bridge',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use('/__dm/', (req, res) => {
        if (!local(req)) return send(res, 403, { error: { kind: 'denied', message: 'localhost からだけ使えます' } });
        if (!workspace || !existsSync(bin)) {
          return send(res, 500, {
            error: { kind: 'internal', message: `DM_WORKSPACE と dm（${bin}）が必要です（cargo build -p dm-cli）` },
          });
        }
        if (req.url === '/session') {
          return send(res, 200, {
            workspace,
            actor: { kind: 'human', id: actorId },
            version: 'dev',
            bridge: true,
          });
        }
        if (req.url !== '/run' || req.method !== 'POST') return send(res, 404, { error: { kind: 'not_found', message: req.url } });
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          let call;
          try {
            call = JSON.parse(body);
          } catch {
            return send(res, 400, { error: { kind: 'invalid', message: 'JSON ではありません' } });
          }
          if (typeof call?.name !== 'string' || !call.name.includes('.')) {
            return send(res, 400, { error: { kind: 'invalid', message: 'name（操作の名前）がありません' } });
          }
          if (call.name === 'git.credential') return send(res, 403, { error: { kind: 'denied', message: 'GUI からは使えません' } });
          const child = spawn(bin, args(call.name, call.input), {
            windowsHide: true,
            // 表示言語（画面の設定）。操作の説明・エラー・結果の文をこの言語で作る
            env: { ...process.env, DM_ACTOR_ID: actorId, DM_LANG: call.lang === 'en' ? 'en' : 'ja' },
          });
          let out = '';
          let err = '';
          child.stdout.on('data', (c) => (out += c));
          child.stderr.on('data', (c) => (err += c));
          child.on('close', (code) => {
            let v;
            try {
              v = JSON.parse(out);
            } catch {
              return send(res, 500, { error: { kind: 'internal', message: (err || out).trim() } });
            }
            send(res, code === 0 ? 200 : 400, v);
          });
        });
      });
    },
  };
}

export default defineConfig(({ mode }) => ({
  plugins: [svelte(), devBridge({ ...loadEnv(mode, here, 'DM_'), ...pick(process.env) })],
  clearScreen: false,
  server: { host: 'localhost', port: 5173, strictPort: true },
  build: { target: 'es2022', outDir: 'dist', emptyOutDir: true, sourcemap: false },
}));

function pick(e) {
  return Object.fromEntries(Object.entries(e).filter(([k]) => k.startsWith('DM_')));
}
