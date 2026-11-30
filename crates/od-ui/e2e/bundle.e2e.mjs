// UI e2e, what a first load downloads (perf audit 30/11), in Chromium and
// WebKit: the wasm once (trunk's preload of it made WebKit download it a
// second time; `Trunk.toml` drops the preload), and no xterm.js until a
// terminal opens; then xterm.js and its fit addon once, for every
// terminal after. Playwright's WebKit, not the desktop app's WKWebView.
//
// Port: OD_E2E_PORT + 22 (or OD_E2E_BUNDLE_PORT). Run through ./run.sh.

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_BUNDLE_PORT || Number(process.env.OD_E2E_PORT || 17461) + 22);
const BASE = `http://127.0.0.1:${PORT}`;
const engines = (process.env.OD_BRIDGE_ENGINES || 'chromium,webkit').split(',').map((e) => e.trim()).filter(Boolean);
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:bundle]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const data = mkdtempSync(join(tmpdir(), 'od-e2e-bundle-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const results = {};
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon health');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }),
  });
  for (const name of engines) {
    // A project of its own: the terminals of the engine before stay open.
    const { project } = await (await fetch(`${BASE}/api/projects`, json({ name: `Bundle ${name}` }))).json();
    browser = await { chromium, webkit }[name].launch({ headless: true });
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    page.on('console', (m) => {
      if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 800));
    });
    // Downloads that reached the network (`requestfinished`), by file.
    const got = {};
    page.on('requestfinished', (req) => {
      const file = new URL(req.url()).pathname.split('/').pop();
      const key = file.endsWith('_bg.wasm') ? 'wasm' : /^xterm.*\.js$/.test(file) ? 'xterm' : /^addon-fit.*\.js$/.test(file) ? 'fit' : null;
      if (key) got[key] = (got[key] || 0) + 1;
    });

    // 1. A first load: the wasm once, no terminal code.
    await page.goto(`${BASE}/projects/${project.id}`);
    await page.getByTestId('composer').waitFor({ timeout: 60_000 });
    await sleep(1_000);
    assert.deepEqual({ ...got }, { wasm: 1 }, `${name}: first load downloads the wasm once, no xterm.js`);

    // 2. A terminal: xterm.js and its addon, once; a shell answers.
    await page.getByTestId('tab-launcher').click();
    await page.getByTestId('new-terminal').click();
    const term = page.getByTestId('terminal');
    await until(async () => (await term.textContent()).includes('$'), `${name}: shell prompt`, 30_000);
    await term.click();
    await page.keyboard.type('echo bundle-$((6*7))');
    await page.keyboard.press('Enter');
    await until(async () => (await term.textContent()).includes('bundle-42'), `${name}: echo output`);
    assert.deepEqual({ ...got }, { wasm: 1, xterm: 1, fit: 1 }, `${name}: a terminal loads xterm.js once`);

    // 3. A second terminal: nothing downloaded again.
    await page.getByTestId('tab-launcher').click();
    await page.getByTestId('new-terminal').click();
    await until(async () => (await page.getByTestId('terminal-tab').count()) === 2, `${name}: second terminal tab`);
    await until(async () => (await page.getByTestId('terminal').textContent()).includes('$'), `${name}: second prompt`, 30_000);
    assert.deepEqual({ ...got }, { wasm: 1, xterm: 1, fit: 1 }, `${name}: the second terminal downloads nothing`);
    assert.deepEqual(pageErrors, [], `${name}: page errors`);
    results[name] = got;
    await browser.close();
    browser = null;
  }
  log(JSON.stringify(results));
  log('PASS');
} catch (e) {
  console.error('[e2e:bundle] FAIL');
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
