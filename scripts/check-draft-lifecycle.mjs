// Run with Node and a local Chromium installation. CHROME_BIN overrides the
// executable. Each frame gets its own React app and synthetic Tauri commands.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { build } from 'vite';

const chrome = process.env.CHROME_BIN || [
  '/usr/bin/google-chrome', '/usr/bin/chromium', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  join(process.env.ProgramFiles || '', 'Google/Chrome/Application/chrome.exe'),
  join(process.env['ProgramFiles(x86)'] || '', 'Microsoft/Edge/Application/msedge.exe'),
].find(existsSync);
if (!chrome) throw new Error('请通过 CHROME_BIN 指定 Chrome、Edge 或 Chromium 可执行文件。');

const result = await build({
  configFile: false,
  esbuild: { jsx: 'automatic' },
  logLevel: 'error',
  build: {
    target: 'esnext', write: false, cssCodeSplit: false,
    rollupOptions: { input: {
      outline: 'scripts/outline-layout.browser.mjs',
      draft: 'scripts/draft-lifecycle.browser.mjs',
      studio: 'scripts/studio.browser.mjs',
    } },
  },
});
const entries = new Map(result.output.filter(chunk => chunk.isEntry).map(chunk => ['/' + chunk.name, chunk.fileName]));
const pending = new Set(['/result', '/outline-result', '/studio-result']);
const scripts = new Map(result.output.filter(chunk => chunk.type === 'chunk').map(chunk => ['/' + chunk.fileName, chunk.code]));
const styles = result.output.filter(file => file.fileName.endsWith('.css')).map(file => file.source).join('\n');
const profile = await mkdtemp(join(tmpdir(), 'zhimeng-test-'));
let browser;
let timeout;
let server;
try {
  await new Promise((resolve, reject) => {
    timeout = setTimeout(() => reject(new Error('浏览器测试超时 ' + [...pending].join(', '))), 30_000);
    server = createServer((req, res) => {
      if (req.url === '/') {
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end('<!doctype html><style>body{display:flex}iframe{flex:none}</style>' +
          [...entries.keys()].map(path => '<iframe width="360" height="760" src="' + path + '"></iframe>').join(''));
      } else if (entries.has(req.url)) {
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end('<!doctype html><meta charset="utf-8"><style>' + styles + '</style><div id="root"></div><script type="module" src="/' + entries.get(req.url) + '"></script>');
      } else if (scripts.has(req.url)) {
        res.writeHead(200, { 'Content-Type': 'text/javascript' });
        res.end(scripts.get(req.url));
      } else if (req.method === 'POST' && pending.has(req.url)) {
        let message = '';
        req.setEncoding('utf8');
        req.on('data', chunk => { message += chunk; });
        req.on('end', () => {
          res.end();
          if (message !== 'ok') return reject(new Error(req.url + ' ' + message));
          pending.delete(req.url);
          if (!pending.size) resolve();
        });
      } else res.writeHead(404).end();
    });
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      browser = spawn(chrome, [
        '--headless', '--window-size=2800,840', '--disable-background-networking', '--disable-sync', '--no-first-run',
        '--user-data-dir=' + profile, 'http://127.0.0.1:' + server.address().port,
      ], { stdio: 'ignore', windowsHide: true });
      browser.on('error', reject);
      browser.on('exit', code => reject(new Error('浏览器提前退出 ' + code)));
    });
  });
  console.log('Draft, writing lifecycle, studio and outline checks passed in Chromium.');
} finally {
  clearTimeout(timeout);
  server?.close();
  if (browser?.pid && browser.exitCode === null)
    await new Promise(resolve => { browser.once('exit', resolve); browser.kill(); });
  await rm(profile, { force: true, recursive: true, maxRetries: 10 });
}
