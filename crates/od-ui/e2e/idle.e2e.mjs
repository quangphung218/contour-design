// UI e2e, a window nobody looks at (#389): hidden, the app stops its polls
// (Automations, the run watcher while no run is on), the Home typewriter,
// and after a while turns the Studio's live design into its still page;
// shown again, each reads at once and the design is live again. Sounds
// share one AudioContext, closed after the last note. The window's
// visibility is played by the page (`document.hidden` and
// `visibilitychange`); time by Playwright's clock.
//
// Port: OD_E2E_PORT + 20 (or OD_E2E_IDLE_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_IDLE_PORT || Number(process.env.OD_E2E_PORT || 17461) + 20);
const BASE = `http://127.0.0.1:${PORT}`;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:idle]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

// The preview's tools wait behind Edit ▾, zoom ▾ and ⋯ (designer audit
// 30/11): `openTool` opens the menu that holds `id` unless it is open,
// `pickTool` clicks it there, `toolAttr` reads it and closes the menu
// again (its scrim takes the clicks while it is open).
const TOOL_MENUS = {
  'inspect-mode': 'edit-menu', 'edit-mode': 'edit-menu', 'manual-edit-mode': 'edit-menu',
  'zoom-in': 'zoom-menu', 'zoom-out': 'zoom-menu', 'zoom-reset': 'zoom-menu',
};
async function openTool(scope, id) {
  const item = scope.getByTestId(id);
  if (!(await item.isVisible().catch(() => false))) await scope.getByTestId(TOOL_MENUS[id] || 'tool-more').click();
  await item.waitFor({ timeout: 3000 });
  return item;
}
async function pickTool(scope, id) {
  await (await openTool(scope, id)).click();
}
async function toolAttr(scope, id, attr) {
  try {
    const item = await openTool(scope, id);
    return attr === 'text' ? await item.textContent() : await item.getAttribute(attr);
  } finally {
    if (await scope.locator('.menu-scrim').count()) await scope.keyboard.press('Escape');
  }
}

// Before the app: the window's visibility in the page's hands, and every
// AudioContext counted, made and closed.
const initScript = () => {
  let hidden = false;
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => (hidden ? 'hidden' : 'visible') });
  window.__hide = (h) => { hidden = h; document.dispatchEvent(new Event('visibilitychange')); return true; };
  window.__audio = { made: 0, closed: 0 };
  const Real = window.AudioContext;
  if (Real) {
    window.AudioContext = class extends Real {
      constructor(...a) { super(...a); window.__audio.made++; }
      close() { window.__audio.closed++; return super.close(); }
    };
  }
};

const data = mkdtempSync(join(tmpdir(), 'od-e2e-idle-'));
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
  const { project } = await (await fetch(`${BASE}/api/projects`, json({ name: 'Idle' }))).json();
  await fetch(`${BASE}/api/projects/${project.id}/files`, json({
    name: 'index.html', overwrite: true,
    content: '<!doctype html><html><body><h1 id="hi">Hello</h1><script>setInterval(() => { document.getElementById("hi").style.opacity = String(Math.random()); }, 16);</script></body></html>',
  }));

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  // One handler for every request, so each is handled once: a second
  // route (page.route for the list) let a request reach both on CI
  // ("Route is already handled!"). `fakeRuns`, when set, answers the run list.
  let fakeRuns = null;
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (fakeRuns && url.pathname === '/api/runs' && route.request().method() === 'GET') {
      return route.fulfill(fakeRuns());
    }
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
  const hide = (h) => page.evaluate((h) => window.__hide(h), h);
  await page.clock.install();

  // 1. Automations (2 s) and the run watcher (3 s): nothing while hidden,
  // one read each at once when shown again.
  await page.goto(`${BASE}/automations`);
  await page.locator('.nav-link[href="/automations"][aria-current="page"]').waitFor();
  await until(async () => count('/api/routines') > 0 && count('/api/runs') > 0, 'first reads');
  await page.clock.fastForward(7_000);
  await until(async () => count('/api/routines') >= 3, 'polls while shown');
  await hide(true);
  await sleep(300);
  const hiddenAt = { routines: count('/api/routines'), runs: count('/api/runs') };
  for (let i = 0; i < 4; i++) {
    await page.clock.fastForward(5_000);
    await sleep(100);
  }
  results.whileHidden = { routines: count('/api/routines') - hiddenAt.routines, runs: count('/api/runs') - hiddenAt.runs };
  await hide(false);
  await until(async () => count('/api/routines') > hiddenAt.routines && count('/api/runs') > hiddenAt.runs, 'a read once shown');
  await sleep(300);
  results.shownAgain = { routines: count('/api/routines') - hiddenAt.routines, runs: count('/api/runs') - hiddenAt.runs };
  // Hidden 30 s with no run: the watcher still reads, slower.
  await hide(true);
  await sleep(200);
  const slowAt = count('/api/runs');
  await page.clock.fastForward(31_000);
  await until(async () => count('/api/runs') > slowAt, 'the run watcher every 30 s while hidden');
  await hide(false);

  // 1b. Hidden with a run going: the watcher still reads every 3 s, so the
  // run's desktop notification comes on time. The list answers one run
  // going (what a mock agent mid-turn gives, without its timing).
  let served = 0;
  const going = {
    id: 'e2e-going', status: 'running', agentId: 'claude', createdAt: Date.now(), lastEventId: 0,
  };
  fakeRuns = () => {
    served++;
    return { contentType: 'application/json', body: JSON.stringify({ runs: [going] }) };
  };
  // The pace is set as the window hides, from the poll before: the run
  // must be in the watcher's hands first.
  await until(async () => { await page.clock.runFor(3_000); return served >= 2; }, 'the run going read twice');
  await sleep(200);
  await hide(true);
  await sleep(200);
  const busyAt = count('/api/runs');
  await page.clock.runFor(20_000);
  await sleep(300);
  results.hiddenWithRun = count('/api/runs') - busyAt;
  await hide(false);
  fakeRuns = null;
  log('polls', JSON.stringify(results));

  // 2. Home: the brief's typewriter stops while hidden.
  await page.goto(`${BASE}/`);
  const brief = page.getByTestId('brief');
  await brief.waitFor();
  const placeholder = () => brief.getAttribute('placeholder');
  let before = await placeholder();
  await page.clock.fastForward(500);
  await until(async () => (await placeholder()) !== before, 'the typewriter types while shown');
  await hide(true);
  await sleep(100);
  before = await placeholder();
  await page.clock.fastForward(2_000);
  await sleep(200);
  results.typedWhileHidden = (await placeholder()) !== before;
  await hide(false);
  await page.clock.fastForward(500);
  await until(async () => (await placeholder()) !== before, 'the typewriter types again once shown');

  // 3. Sounds: five tests in a row, one context, closed after.
  await page.goto(`${BASE}/settings`);
  const test = page.getByTestId('notify-test');
  await test.waitFor();
  // The five at one instant (the clock paused): on a loaded machine real
  // clicks came more than a sound's length (650 ms) apart, so the first
  // context had closed before the next click.
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
  for (let i = 0; i < 5; i++) await test.click();
  results.audioAfterFive = await page.evaluate(() => ({ ...window.__audio }));
  await page.clock.fastForward(3_000);
  await until(async () => (await page.evaluate(() => window.__audio.made - window.__audio.closed)) === 0, 'the context closed after the last note');
  await test.click();
  results.audioAfterNext = await page.evaluate(() => ({ ...window.__audio }));
  await page.clock.resume();
  log('sounds', JSON.stringify(results.audioAfterFive), JSON.stringify(results.audioAfterNext));

  // 4. Studio: hidden 30 s, the design shows still; shown, live again.
  await page.goto(`${BASE}/projects/${project.id}`);
  const frame = page.getByTestId('preview');
  const src = () => frame.getAttribute('src');
  await until(async () => /bridge=1/.test((await src()) || ''), 'the live design');
  await hide(true);
  await page.clock.fastForward(20_000);
  await sleep(300);
  results.stillAfter20s = /still=1/.test((await src()) || '');
  await page.clock.fastForward(11_000);
  await until(async () => /still=1/.test((await src()) || ''), 'the still design after 30 s hidden').catch(() => {});
  results.stillAfter31s = /still=1/.test((await src()) || '');
  await hide(false);
  await until(async () => { const s = (await src()) || ''; return /bridge=1/.test(s) && !/still=1/.test(s); }, 'the live design once shown').catch(() => {});
  results.liveAgain = await src();

  // 5. Text being typed in the design when the window hides is saved, though
  // no focusout comes (screen locked) and the frame turns still.
  const hideAll = async (h) => {
    for (const f of page.frames()) await f.evaluate((h) => window.__hide && window.__hide(h), h).catch(() => {});
  };
  const onDisk = () => readFileSync(join(data, 'projects', project.id, 'index.html'), 'utf8');
  await pickTool(page, 'edit-mode');
  await sleep(150);
  await page.frameLocator('[data-testid="preview"]').locator('#hi').click();
  // A click selects the text: typing replaces it.
  await page.keyboard.type(' typed');
  await hideAll(true);
  await page.clock.fastForward(31_000);
  await until(async () => /still=1/.test((await src()) || ''), 'still while typing').catch(() => {});
  await hideAll(false);
  await until(async () => />\s*typed<\/h1>/.test(onDisk()), 'the typed text saved').catch(() => {});
  results.typedSaved = />\s*typed<\/h1>/.test(onDisk());
  await pickTool(page, 'edit-mode');

  log(JSON.stringify(results));
  assert.deepEqual(results.whileHidden, { routines: 0, runs: 0 }, 'polls went on while hidden');
  assert.deepEqual(results.shownAgain, { routines: 1, runs: 1 }, 'shown again: one read each');
  // 20 s at 3 s a poll: 6; at the idle 30 s: 0.
  assert.ok(results.hiddenWithRun >= 5, `hidden with a run going: ${results.hiddenWithRun} reads of /api/runs in 20 s, not every 3 s`);
  assert.equal(results.typedWhileHidden, false, 'the typewriter typed while hidden');
  assert.equal(results.audioAfterFive.made, 1, 'five sounds made more than one AudioContext');
  assert.deepEqual(results.audioAfterNext, { made: 2, closed: 1 }, 'the next sound opens one new context');
  assert.equal(results.stillAfter20s, false, 'a short time hidden keeps the live design');
  assert.equal(results.stillAfter31s, true, 'the design did not turn still while hidden');
  assert.match(results.liveAgain || '', /bridge=1/);
  assert.doesNotMatch(results.liveAgain || '', /still=1/);
  assert.equal(results.typedSaved, true, 'text typed in the design was lost when the window hid');
  assert.deepEqual(pageErrors, [], 'page errors');
  log('PASS');
} catch (e) {
  console.error('[e2e:idle] FAIL', JSON.stringify(results));
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
