// UI e2e, no message center (decision #10): the sidebar has no bell and no
// Messages link; an old `/inbox` link opens Projects in its place (Back
// leaves it). A run's result shows where it happens instead: a failed
// automation run (a project reused, and one made for the run) puts Failed
// on its project's card, and its routine's last run on Automations shows
// Failed with its error. The message center's old localStorage keys go at
// start-up. A hidden window reads no runs (#389). Light and dark
// screenshots of the sidebar (OD_INBOX_SHOTS=<dir>, before the checks).
//
// Port: OD_E2E_PORT + 21 (or OD_E2E_INBOX_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_INBOX_PORT || Number(process.env.OD_E2E_PORT || 17461) + 21);
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = process.env.OD_INBOX_SHOTS;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:inbox]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

// The window's visibility in the page's hands (as idle.e2e.mjs).
const initScript = () => {
  let hidden = false;
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => (hidden ? 'hidden' : 'visible') });
  window.__hide = (h) => { hidden = h; document.dispatchEvent(new Event('visibilitychange')); return true; };
};

const data = mkdtempSync(join(tmpdir(), 'od-e2e-inbox-'));
if (SHOTS) mkdirSync(SHOTS, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon health');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }),
  });
  const mk = async (name) => (await fetch(`${BASE}/api/projects`, json({ name, metadata: { kind: 'prototype' } }))).json();
  const tea = await mk('Tea shop');
  // A routine run now, to its end; the mock CLI crashes on `crash`.
  const routineRun = async (body) => {
    const made = await fetch(`${BASE}/api/routines`, json({ agentId: 'claude', schedule: '0 9 * * *', ...body }));
    assert.equal(made.status, 201, `routine ${body.name}`);
    const { routine } = await made.json();
    assert.equal((await fetch(`${BASE}/api/routines/${routine.id}/run`, json({}))).status, 202);
    let last;
    await until(async () => {
      last = (await (await fetch(`${BASE}/api/routines/${routine.id}/runs`)).json()).runs[0];
      return last && last.status !== 'running';
    }, `routine ${body.name} ends`, 30_000);
    assert.equal(last.status, 'failed', `routine ${body.name}: ${JSON.stringify(last)}`);
    return { id: routine.id, project: last.projectId };
  };

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.continue();
    }
    return route.abort();
  });
  await context.addInitScript(initScript);
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 800));
  });
  const asked = {};
  page.on('request', (req) => {
    if (req.method() !== 'GET') return;
    const path = new URL(req.url()).pathname;
    asked[path] = (asked[path] || 0) + 1;
  });
  const count = (path) => asked[path] || 0;
  const isRail = async () => (await page.locator('.sidebar').getAttribute('class')).includes('rail');

  // 0. Pictures first: the sidebar open and on the rail, light and dark,
  // and a phone-wide window.
  await page.goto(`${BASE}/`);
  await page.getByTestId('brief').waitFor();
  if (SHOTS) {
    for (const scheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: scheme });
      await sleep(300);
      await page.screenshot({ path: join(SHOTS, `home-${scheme}.png`) });
      await page.keyboard.press('Control+b');
      await until(isRail, 'rail');
      await sleep(300);
      await page.screenshot({ path: join(SHOTS, `rail-${scheme}.png`) });
      await page.keyboard.press('Control+b');
      await until(async () => !(await isRail()), 'rail off');
    }
    await page.emulateMedia({ colorScheme: 'light' });
    await page.setViewportSize({ width: 390, height: 844 });
    await sleep(300);
    await page.screenshot({ path: join(SHOTS, 'home-390-light.png') });
    await page.setViewportSize({ width: 1280, height: 800 });
  }

  // 1. No bell, no Messages link; search has its row to itself.
  assert.equal(await page.getByTestId('bell').count(), 0, 'a bell left in the sidebar');
  assert.equal(await page.locator('.sidebar a[href="/inbox"]').count(), 0, 'a Messages link left in the sidebar');
  const automate = await page.locator('nav.sidenav .nav-group').nth(2).evaluate((g) => [...g.querySelectorAll('a')].map((a) => a.getAttribute('href')));
  assert.deepEqual(automate, ['/automations', '/integrations']);
  const row = await page.evaluate(() => {
    const r = document.querySelector('.sidebar-search').getBoundingClientRect();
    const s = document.querySelector('[data-testid=open-palette]').getBoundingClientRect();
    return { children: document.querySelector('.sidebar-search').children.length, row: Math.round(r.width), search: Math.round(s.width) };
  });
  assert.equal(row.children, 1, 'search alone on its row');
  assert.equal(row.search, row.row, `search fills its row: ${JSON.stringify(row)}`);
  await page.keyboard.press('Control+b');
  await until(isRail, 'rail');
  const rail = await page.evaluate(() => {
    const side = document.querySelector('.sidebar').getBoundingClientRect();
    const s = document.querySelector('[data-testid=open-palette]').getBoundingClientRect();
    return { left: s.left - side.left, right: side.right - s.right };
  });
  assert.ok(Math.abs(rail.left - rail.right) <= 1, `search centred on the rail: ${JSON.stringify(rail)}`);
  await page.keyboard.press('Control+b');
  await until(async () => !(await isRail()), 'rail off');

  // 2. An old /inbox link opens Projects, in its place: Back leaves it.
  await page.goto(`${BASE}/inbox`);
  await page.waitForURL(`${BASE}/projects`);
  await page.getByTestId('project-card').first().waitFor();
  await page.goBack();
  await page.waitForURL(`${BASE}/`);
  await page.getByTestId('brief').waitFor();

  // 3. The message center's state goes at start-up.
  await page.evaluate(() => { localStorage.setItem('od.inbox.read', 'a,b'); localStorage.setItem('od.inbox.archived', 'c'); });
  await page.reload();
  await page.getByTestId('brief').waitFor();
  await until(async () => page.evaluate(() => localStorage.getItem('od.inbox.read') === null && localStorage.getItem('od.inbox.archived') === null), 'old keys removed');

  // 4. Failed automation runs: in a project reused and in one made for the
  // run. Each card shows Failed.
  const reused = await routineRun({ name: 'Nightly menu', projectId: tea.project.id, prompt: 'crash the menu page' });
  assert.equal(reused.project, tea.project.id);
  const fresh = await routineRun({ name: 'Fresh landing', targetMode: 'create_each_run', prompt: 'crash a landing page' });
  assert.notEqual(fresh.project, tea.project.id);
  await page.goto(`${BASE}/projects`);
  for (const id of [tea.project.id, fresh.project]) {
    const card = page.locator(`[data-testid="project-card"][data-project="${id}"]`);
    await card.waitFor();
    await until(async () => (await card.getByTestId('project-status').getAttribute('data-status')) === 'failed', `Failed on card ${id}`);
    assert.equal(await card.getByTestId('project-status').innerText(), 'Failed');
  }

  // 5. Automations: each routine's last run says Failed and why, without
  // opening its history.
  await page.goto(`${BASE}/automations`);
  for (const id of [reused.id, fresh.id]) {
    const last = page.locator(`[data-routine="${id}"] [data-testid="routine-last"]`);
    await last.waitFor();
    assert.equal(await last.getAttribute('data-status'), 'failed');
    const error = last.getByTestId('routine-last-error');
    await error.waitFor();
    assert.ok((await error.innerText()).replace('·', '').trim().length > 0, 'the error has words');
    assert.ok(await page.locator(`[data-routine="${id}"] [data-testid="routine-history"]`).evaluate((h) => h.classList.contains('collapsed')), 'history still closed');
  }

  // 6. Hidden: no run is read (the run watcher's own pace, #389).
  await page.goto(`${BASE}/`);
  await page.getByTestId('brief').waitFor();
  await sleep(500);
  await page.evaluate(() => window.__hide(true));
  await sleep(200);
  const hiddenAt = count('/api/runs');
  await sleep(4_500);
  assert.equal(count('/api/runs') - hiddenAt, 0, 'runs read while hidden');
  await page.evaluate(() => window.__hide(false));
  await until(async () => count('/api/runs') > hiddenAt, 'shown: polls again');

  assert.deepEqual(pageErrors, [], 'page errors');
  log('PASS');
} catch (e) {
  console.error('[e2e:inbox] FAIL');
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
