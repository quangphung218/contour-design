// UI e2e, the messages' bell: the sidebar has no Messages link in its
// Automate group; a bell beside search shows the unread count once a run
// ends (a dot on the rail), its popup lists the latest messages with the
// page's read and archive state, a message opens its project, Mark all
// read clears the count, Esc and a press outside close it and focus goes
// back to the bell, View all opens the page. A hidden window reads nothing
// for it. Light and dark screenshots (OD_INBOX_SHOTS=<dir>, before the
// checks, so a build without the bell still gives its "before" pictures).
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
  const bakery = await mk('Bakery');
  // A run in `p` to its end.
  const runTo = async (p, message) => {
    const { runId } = await (await fetch(`${BASE}/api/runs`, json({ agentId: 'claude', projectId: p.project.id, conversationId: p.conversationId, message }))).json();
    await until(async () => (await (await fetch(`${BASE}/api/runs/${runId}`)).json()).run.status !== 'running', `run ${message}`, 30_000);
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
  const focused = () => page.evaluate(() => document.activeElement?.dataset?.testid ?? document.activeElement?.tagName);
  // A picture once the popup's opening animation is over.
  const settle = () => page.evaluate(() => Promise.all(document.getAnimations().filter((a) => a.effect?.getComputedTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {}))));
  const bell = page.getByTestId('bell');
  const badge = page.getByTestId('bell-badge');
  const pop = page.getByTestId('bell-pop');

  // 0. A run ends while Home is open; pictures first (light, dark).
  await page.goto(`${BASE}/`);
  await page.getByTestId('brief').waitFor();
  await sleep(500);
  await runTo(tea, 'Matcha landing page');
  await until(async () => (await badge.count()) > 0, 'the badge').catch(() => {});
  if (SHOTS) {
    for (const scheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: scheme });
      await sleep(300);
      await page.screenshot({ path: join(SHOTS, `home-${scheme}.png`) });
      if (await bell.count()) {
        await bell.click();
        await pop.waitFor();
        await settle();
        await page.screenshot({ path: join(SHOTS, `bell-open-${scheme}.png`) });
        await page.keyboard.press('Escape');
        await pop.waitFor({ state: 'detached' });
      }
    }
    await page.emulateMedia({ colorScheme: 'light' });
  }

  // 1. No Messages link in the sidebar's groups; the bell has the count.
  assert.equal(await page.locator('.sidebar a[href="/inbox"]').count(), 0, 'a Messages link left in the sidebar');
  const automate = await page.locator('nav.sidenav .nav-group').nth(2).evaluate((g) => [...g.querySelectorAll('a')].map((a) => a.getAttribute('href')));
  assert.deepEqual(automate, ['/automations', '/integrations']);
  await badge.waitFor();
  assert.equal(await badge.innerText(), '1');
  assert.equal(await bell.getAttribute('aria-label'), 'Messages, 1 unread');
  assert.ok(await page.locator('.sidebar-search [data-testid=open-palette] + .bell [data-testid=bell]').count(), 'the bell beside search');

  // 2. The popup: the message, focus on it; Esc closes it and nothing under
  // it, focus back on the bell.
  await bell.click();
  await pop.waitFor();
  await until(async () => (await focused()) === 'bell-open', 'focus on the first message');
  assert.equal(await page.getByTestId('bell-item').count(), 1);
  assert.match(await page.getByTestId('bell-item').innerText(), /Matcha landing page[\s\S]*in Tea shop/);
  await page.evaluate(() => {
    window.__escBelow = 0;
    window.addEventListener('keydown', (e) => { if (e.key === 'Escape') window.__escBelow += 1; });
  });
  await page.keyboard.press('Escape');
  await pop.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => window.__escBelow), 0, 'Esc closed the popup only');
  await until(async () => (await focused()) === 'bell', 'focus back on the bell');
  // Esc with the focus on a button of the popup, not the first message.
  await bell.click();
  await until(async () => (await focused()) === 'bell-open', 'popup open');
  await page.keyboard.press('ArrowDown');
  assert.equal(await focused(), 'bell-archive', 'the arrows go through the popup');
  await page.keyboard.press('Escape');
  await pop.waitFor({ state: 'detached' });
  await until(async () => (await focused()) === 'bell', 'focus back on the bell from a button');
  // The keyboard opens it; a palette opened over it takes the first Esc.
  await page.keyboard.press('Enter');
  await until(async () => (await focused()) === 'bell-open', 'Enter opens the popup');
  await page.keyboard.press('Control+k');
  await page.getByTestId('command-palette').waitFor();
  await until(async () => !(await focused())?.startsWith('bell'), 'focus in the palette');
  await page.keyboard.press('Escape');
  await page.getByTestId('command-palette').waitFor({ state: 'detached' });
  assert.ok(await pop.isVisible(), 'Esc closed the palette and left the popup under it');
  await page.keyboard.press('Escape');
  await pop.waitFor({ state: 'detached' });
  // A press outside closes it.
  await bell.click();
  await pop.waitFor();
  await page.mouse.click(900, 400);
  await pop.waitFor({ state: 'detached' });

  // 3. A message opens its project and closes the popup; it is read.
  await bell.click();
  await page.getByTestId('bell-open').first().click();
  await page.waitForURL(`${BASE}/projects/${tea.project.id}`);
  await pop.waitFor({ state: 'detached' });
  await until(async () => (await badge.count()) === 0, 'the opened message is read');
  assert.equal(await bell.getAttribute('aria-label'), 'Messages');

  // 4. Two more runs: the count follows; Mark all read clears it.
  await page.goto(`${BASE}/projects`);
  await bell.waitFor();
  await runTo(bakery, 'Sourdough menu');
  await runTo(tea, 'Price list');
  await until(async () => (await badge.count()) > 0 && (await badge.innerText()) === '2', 'two unread');
  assert.equal(await bell.getAttribute('aria-label'), 'Messages, 2 unread');
  await bell.click();
  await pop.waitFor();
  assert.equal(await page.getByTestId('bell-item').count(), 3);
  assert.equal(await page.locator('[data-testid=bell-item].unread').count(), 2);
  await page.getByTestId('bell-mark-all').click();
  await until(async () => (await badge.count()) === 0, 'Mark all read clears the count');
  assert.equal(await page.locator('[data-testid=bell-item].unread').count(), 0);
  assert.ok(await pop.isVisible(), 'Mark all read keeps the popup open');

  // 5. Archive one: it leaves the popup, the focus stays inside it, and the
  // page lists it under Archived (one state for both).
  // The last row, from the keyboard: its button leaves the page (an
  // earlier row's buttons are kept for the row after it).
  await page.getByTestId('bell-archive').last().focus();
  assert.equal(await focused(), 'bell-archive');
  await page.keyboard.press('Enter');
  await until(async () => (await page.getByTestId('bell-item').count()) === 2, 'archived');
  assert.ok(await page.evaluate(() => !!document.activeElement?.closest('[data-testid=bell-pop]')), 'focus left the popup');

  // 6. View all opens the page; the page shows the same messages.
  await page.getByTestId('bell-view-all').click();
  await page.waitForURL(`${BASE}/inbox`);
  await pop.waitFor({ state: 'detached' });
  await until(async () => (await page.getByTestId('inbox-item').count()) === 2, 'the page lists the active ones');
  await page.getByTestId('inbox-archived-tab').click();
  await until(async () => (await page.getByTestId('inbox-item').count()) === 1, 'the archived one on the page');
  // A run that ends while the page is open counts on both; the page's Mark
  // all read clears the bell.
  await runTo(bakery, 'Opening hours');
  await until(async () => (await badge.count()) > 0, 'the bell counts it');
  await page.getByTestId('inbox-unread').waitFor();
  await page.getByTestId('inbox-mark-all').click();
  await until(async () => (await badge.count()) === 0, 'the page cleared the bell');

  // 7. The rail: a dot, the count still in the name.
  await runTo(tea, 'Footer links');
  await page.goto(`${BASE}/`);
  await badge.waitFor();
  const isRail = async () => (await page.locator('.sidebar').getAttribute('class')).includes('rail');
  await page.keyboard.press('Control+b');
  await until(isRail, 'rail');
  const dot = await badge.evaluate((b) => { const r = b.getBoundingClientRect(); return [Math.round(r.width), Math.round(r.height)]; });
  assert.deepEqual(dot, [8, 8], 'a dot on the rail');
  assert.equal(await bell.getAttribute('aria-label'), 'Messages, 1 unread');
  await bell.click();
  await pop.waitFor();
  await settle();
  const railBox = await pop.boundingBox();
  assert.ok(railBox.x >= 0 && railBox.x + railBox.width <= 1280, `popup in the window on the rail: ${JSON.stringify(railBox)}`);
  if (SHOTS) { await settle(); await page.screenshot({ path: join(SHOTS, 'bell-rail-light.png') }); }
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+b');
  await until(async () => !(await isRail()), 'rail off');

  // 8. A phone-wide window: the popup stays inside it, nothing scrolls sideways.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`${BASE}/`);
  await bell.waitFor();
  await bell.click();
  await pop.waitFor();
  await settle();
  const narrow = await page.evaluate(() => {
    const r = document.querySelector('[data-testid=bell-pop]').getBoundingClientRect();
    return { left: r.left, right: r.right, bottom: r.bottom, scroll: document.documentElement.scrollWidth };
  });
  assert.ok(narrow.left >= 0 && narrow.right <= 390 && narrow.bottom <= 844 && narrow.scroll <= 390, `popup inside 390: ${JSON.stringify(narrow)}`);
  if (SHOTS) { await settle(); await page.screenshot({ path: join(SHOTS, 'bell-390-light.png') }); }
  await page.keyboard.press('Escape');
  await page.setViewportSize({ width: 1280, height: 800 });

  // 9. Hidden: the bell reads nothing (the run watcher's own pace, #389).
  await page.goto(`${BASE}/`);
  await bell.waitFor();
  await sleep(500);
  await page.evaluate(() => window.__hide(true));
  await sleep(200);
  const hiddenAt = { runs: count('/api/runs'), projects: count('/api/projects') };
  await sleep(4_500);
  const whileHidden = { runs: count('/api/runs') - hiddenAt.runs, projects: count('/api/projects') - hiddenAt.projects };
  assert.deepEqual(whileHidden, { runs: 0, projects: 0 }, 'reads while hidden');
  await page.evaluate(() => window.__hide(false));
  // Shown: polls go on, project names are not read on every poll.
  const shownAt = count('/api/projects');
  await sleep(7_000);
  assert.ok(count('/api/projects') - shownAt <= 1, `project names read on every poll: ${count('/api/projects') - shownAt}`);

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
