// UI e2e of "Undo this turn" (#525), against the real daemon and the mock
// `claude` CLI: a turn that rewrites a page, adds a stylesheet and a binary
// image and deletes a note is undone byte for byte from the button under
// it, then redone; a file changed after the turn is left and listed with
// why. Every request leaving loopback is blocked and fails the test.
//
// Port: OD_E2E_PORT + 27 (or OD_E2E_UNDO_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_UNDO_PORT || Number(process.env.OD_E2E_PORT || 17461) + 27);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:undo-turn]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 30_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

mkdirSync(OUT, { recursive: true });
const data = mkdtempSync(join(tmpdir(), 'od-e2e-undo-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: {
    ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh',
    OD_TRASH_DIR: `${data}-trash`,
  },
});
let browser;
let page;
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon health');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }),
  });
  const { project } = await (await fetch(`${BASE}/api/projects`, json({ name: 'Undo Shop' }))).json();
  const raw = async (path) => {
    const r = await fetch(`${BASE}/api/projects/${project.id}/raw/${path}`);
    return r.ok ? Buffer.from(await r.arrayBuffer()) : null;
  };
  const write = async (name, content) => {
    const r = await fetch(`${BASE}/api/projects/${project.id}/files`, json({ name, content, overwrite: true }));
    assert.ok(r.ok, `write ${name}: ${r.status}`);
  };

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const external = [];
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.continue();
    }
    external.push(url.href);
    return route.abort();
  });
  const pageErrors = [];
  page = await context.newPage();
  page.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 800));
  });

  await page.goto(`${BASE}/projects/${project.id}`);
  const composer = page.getByTestId('composer');
  await composer.waitFor({ timeout: 60_000 });
  const assistant = page.getByTestId('assistant-msg');
  const send = async (text, turns) => {
    await composer.fill(text);
    await composer.press('Enter');
    await until(async () => (await assistant.count()) === turns
      && (await assistant.last().getAttribute('data-state')) === 'succeeded', `turn ${turns} done`);
  };

  // 1. A first turn writes the page; a note is added by hand after it.
  log('1. a page, then a note');
  await send('make the page', 1);
  const v1 = await raw('index.html');
  assert.match(v1.toString(), /Mock page v1/);
  await write('notes.md', '# Notes\n');

  // 2. A turn changes four files: the button under it lists them all.
  log('2. a turn of four changes');
  await send('turnfiles please', 2);
  const v2 = await raw('index.html');
  const logo = await raw('logo.png');
  assert.equal(logo[0], 0x89, 'the binary image is written');
  assert.equal(await raw('notes.md'), null, 'the note is gone');
  const turn = assistant.last();
  await turn.getByTestId('undo-turn').click();
  const dialog = page.getByTestId('undo-turn-dialog');
  await dialog.waitFor();
  const listed = async () => (await dialog.getByTestId('undo-turn-files').locator('li').evaluateAll(
    (els) => els.map((e) => [e.dataset.path, e.querySelector('.muted').textContent.trim()]),
  )).sort();
  assert.deepEqual(await listed(), [
    ['index.html', 'Modified'], ['logo.png', 'Added'], ['notes.md', 'Deleted'], ['styles.css', 'Added'],
  ]);
  await page.screenshot({ path: join(OUT, 'undo-turn-dialog.png') });

  // 3. Undo: every file is as it was before the turn, byte for byte.
  log('3. undo');
  await dialog.getByTestId('undo-turn-confirm').click();
  await dialog.getByTestId('undo-turn-done').waitFor();
  assert.equal(await dialog.getByTestId('undo-turn-skipped').count(), 0, 'nothing left');
  assert.deepEqual(await raw('index.html'), v1);
  assert.equal(await raw('styles.css'), null);
  assert.equal(await raw('logo.png'), null);
  assert.equal((await raw('notes.md'))?.toString(), '# Notes\n');
  await dialog.getByTestId('undo-turn-cancel').click();
  await dialog.waitFor({ state: 'detached' });

  // 4. Redo puts the turn back, the image byte for byte.
  log('4. redo');
  await turn.getByTestId('redo-turn').click();
  await dialog.waitFor();
  await dialog.getByTestId('undo-turn-confirm').click();
  await dialog.getByTestId('undo-turn-done').waitFor();
  assert.deepEqual(await raw('index.html'), v2);
  assert.deepEqual(await raw('logo.png'), logo);
  assert.equal(await raw('notes.md'), null);
  await dialog.getByTestId('undo-turn-cancel').click();
  await dialog.waitFor({ state: 'detached' });

  // 5. A file changed after the turn is left and named with why; the rest
  // is undone.
  log('5. a file changed since is left');
  await write('styles.css', 'body { color: red; }\n');
  await turn.getByTestId('undo-turn').click();
  await dialog.waitFor();
  await dialog.getByTestId('undo-turn-confirm').click();
  const skipped = dialog.getByTestId('undo-turn-skipped');
  await skipped.waitFor();
  assert.deepEqual(await skipped.locator('li').evaluateAll((els) => els.map((e) => [e.dataset.path, e.querySelector('.muted').textContent.trim()])),
    [['styles.css', 'changed after this turn']]);
  assert.equal((await raw('styles.css')).toString(), 'body { color: red; }\n', 'the user\'s change is kept');
  assert.deepEqual(await raw('index.html'), v1);
  assert.equal(await raw('logo.png'), null);
  await page.screenshot({ path: join(OUT, 'undo-turn-skipped.png') });
  await dialog.getByTestId('undo-turn-cancel').click();

  // 6. A reload shows the turn undone: Redo under it.
  log('6. reload');
  await page.reload();
  await composer.waitFor({ timeout: 60_000 });
  await assistant.last().getByTestId('redo-turn').waitFor();

  // 7. A Redo refused (every file it would put back changed since) says
  // it could not redo the turn, not undo (#596); nothing is written.
  log('7. a refused redo says redo');
  await write('index.html', '<p>later</p>\n');
  await write('logo.png', 'not an image\n');
  await write('notes.md', '# Later notes\n');
  await assistant.last().getByTestId('redo-turn').click();
  await dialog.waitFor();
  await dialog.getByTestId('undo-turn-confirm').click();
  const alert = dialog.getByRole('alert');
  await alert.waitFor();
  assert.equal((await alert.textContent()).trim(),
    'Could not redo the turn: These files changed after this turn, so nothing was put back.');
  assert.equal((await raw('index.html')).toString(), '<p>later</p>\n');
  assert.equal((await raw('notes.md')).toString(), '# Later notes\n');
  await page.screenshot({ path: join(OUT, 'undo-turn-redo-refused.png') });
  await dialog.getByTestId('undo-turn-cancel').click();
  await dialog.waitFor({ state: 'detached' });

  assert.deepEqual(pageErrors, [], 'no page error');
  assert.deepEqual(external, [], 'no request left loopback');
  log('ok');
} catch (e) {
  if (page) await page.screenshot({ path: join(OUT, 'undo-turn-failure.png') }).catch(() => {});
  throw e;
} finally {
  await browser?.close().catch(() => {});
  if (daemon.exitCode === null) {
    const exited = new Promise((r) => daemon.once('exit', r));
    daemon.kill('SIGTERM');
    await exited.catch(() => {});
  }
  rmSync(data, { recursive: true, force: true });
  rmSync(`${data}-trash`, { recursive: true, force: true });
}
