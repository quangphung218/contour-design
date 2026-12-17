// UI e2e, leaving screens through the router: the app loads once, then
// moves Studio ▸ Media ▸ Automations ▸ Studio ▸ Home ▸ … by link clicks
// (no page load in between), twice over, and ends on Home: once with
// time on each screen, once leaving each with its requests in flight. Then
// a message sent as the Studio is left is not back in its composer, and a
// button that opens a page (quick menu, Generate) leaves once its click
// is done, and a dialog's own Cancel, × and backdrop close it with no page
// error (New project, instructions, Link a code folder). New Design, New
// Conversation, Back and Forward work from their keys and from the desktop
// menu (`od:menu`), ask first over a comment not sent, and one press seen
// by both goes back once (#451). A screen's tasks
// and effects must stop when it is left: no page error and no
// `panicked at` in the console (a task reading a disposed signal panics
// in the debug bundle). Every request leaving loopback is blocked and
// fails the test.
//
// Port: OD_E2E_PORT + 18 (or OD_E2E_ROUTES_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { filesOpen } from './files-open.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_ROUTES_PORT || Number(process.env.OD_E2E_PORT || 17461) + 18);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:routes]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const data = mkdtempSync(join(tmpdir(), 'od-e2e-routes-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
let page;
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon health');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }),
  });
  const { project } = await (await fetch(`${BASE}/api/projects`, json({ name: 'Tea Shop' }))).json();
  const studio = `/projects/${project.id}`;

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await context.addInitScript(filesOpen);
  const external = [];
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.continue();
    }
    external.push(url.href);
    return route.abort();
  });
  // While `slow`, the daemon's answers reach the page late, so each screen
  // is left with its requests in flight (as on a busy machine): their
  // tasks resume after the screen is gone.
  let slow = 0;
  const pageErrors = [];
  page = await context.newPage();
  await page.route('**/api/**', async (route) => {
    if (!slow || route.request().method() !== 'GET') return route.fallback();
    const res = await route.fetch();
    await sleep(slow);
    await route.fulfill({ response: res }).catch(() => {});
  });
  page.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) {
      pageErrors.push(m.text().slice(0, 800));
      log('panic:', m.text().slice(0, 800));
    }
  });

  // Each screen with an element only it shows once it has loaded.
  const ready = {
    '/': '.nav-link[href="/"][aria-current="page"]',
    [studio]: '[data-testid="composer"], textarea',
    '/media': '.nav-link[href="/media"][aria-current="page"]',
    '/automations': '.nav-link[href="/automations"][aria-current="page"]',
    '/projects': '[data-testid="new-project"]',
  };
  const go = async (path) => {
    await page.evaluate((to) => {
      const a = Object.assign(document.createElement('a'), { href: to });
      document.body.append(a);
      a.click();
      a.remove();
    }, path);
    await until(async () => (await page.evaluate(() => location.pathname)) === path, `route ${path}`);
    await page.locator(ready[path]).first().waitFor({ timeout: 15_000 });
    // Let the screen's first fetches and timers land before leaving it,
    // or not (slow round).
    await sleep(slow ? 100 : 700);
    log('on', path, slow ? '(slow)' : '');
  };

  await page.goto(`${BASE}/`);
  await page.locator(ready['/']).waitFor({ timeout: 60_000 });
  for (const delay of [0, 800]) {
    slow = delay;
    for (const path of [studio, '/media', '/automations', studio, '/', '/automations', '/media', '/']) {
      await go(path);
    }
  }
  // Tasks of the left screens that were still in flight have settled.
  await sleep(2_500);
  slow = 0;
  await page.locator(ready['/']).waitFor();

  // A message sent just before the Studio is left, its run's answer held:
  // the run is made, and back on the Studio the composer is empty (its
  // stored draft was cleared although the Studio had gone), so the message
  // is not offered to send twice.
  let runsMade = 0;
  await page.route(`${BASE}/api/runs`, async (route) => {
    if (route.request().method() !== 'POST') return route.fallback();
    const res = await route.fetch();
    runsMade++;
    await sleep(800);
    await route.fulfill({ response: res }).catch(() => {});
  });
  await go(studio);
  const composer = page.getByTestId('composer');
  await composer.fill('Ship the hero section');
  await composer.press('Enter');
  await until(async () => runsMade === 1, 'the run reached the daemon');
  await go('/');
  await sleep(1_500);
  await go(studio);
  await sleep(500);
  assert.equal(await composer.inputValue(), '', 'the sent message is not back in the composer');
  assert.equal(runsMade, 1);

  // Same for a queued message steered into the running turn just before
  // the Studio is left: the daemon has it, so back on the Studio its
  // stored draft is gone and the composer does not offer it again.
  const assistant = page.getByTestId('assistant-msg');
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'succeeded', 'first run end');
  let steered = 0;
  await page.route(`${BASE}/api/runs/*/steer`, async (route) => {
    const res = await route.fetch();
    steered++;
    await sleep(800);
    await route.fulfill({ response: res }).catch(() => {});
  });
  await composer.fill('slow page please');
  await composer.press('Enter');
  await assistant.last().getByText('step1', { exact: false }).waitFor();
  await composer.fill('make it blue');
  await composer.press('Enter');
  const queued = page.getByTestId('queued').filter({ hasText: 'make it blue' });
  await queued.waitFor();
  await sleep(600); // a debounced draft save lands by now
  await queued.getByTestId('steer').click();
  await until(async () => steered === 1, 'the steer reached the daemon');
  await go('/');
  await sleep(1_500);
  await go(studio);
  await sleep(500); // a stored draft is put back right after the mount
  assert.equal(await composer.inputValue(), '', 'the steered message is not back in the composer');

  // Same for a message of a held queue (kept in localStorage), steered
  // into a run sent past it just before the Studio is left: back on the
  // Studio the held queue no longer has it, so Send does not send it twice.
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'succeeded', 'steered run end');
  await composer.fill('slow page please');
  await composer.press('Enter');
  await assistant.last().getByText('step1', { exact: false }).waitFor();
  await composer.fill('held for later');
  await composer.press('Enter');
  const held = page.getByTestId('queued').filter({ hasText: 'held for later' });
  await held.waitFor();
  await page.getByTestId('stop').click();
  await page.getByTestId('queue-held').waitFor();
  await until(async () => (await assistant.last().getAttribute('data-state')) !== 'running', 'stopped');
  await composer.fill('slow past the held queue');
  await composer.press('Enter');
  await assistant.last().getByText('step1', { exact: false }).waitFor();
  await held.getByTestId('steer').click();
  await until(async () => steered === 2, 'the held steer reached the daemon');
  await go('/');
  await sleep(1_500);
  await go(studio);
  await sleep(500); // the held queue is put back right after the mount
  assert.equal(await page.getByTestId('queued').count(), 0, 'the steered message is not back in the held queue');

  // A button that opens another page (not a link) leaves once its click is
  // done: leaving inside the click takes the screen away while the click
  // still passes through its listeners, and wasm throws "closure invoked
  // recursively or after being dropped" (#332, seen on CI only). A
  // listener on the window, added after the app's own, sees the address
  // the click ended on: still the page the click was made on.
  const here = () => page.evaluate(() => location.pathname + location.search + location.hash);
  const leavesAfterClick = async (click, opened, label) => {
    const from = await here();
    await page.evaluate(() => {
      window.__clickEnd = null;
      window.addEventListener('click', () => { window.__clickEnd = location.pathname + location.search + location.hash; }, { once: true });
    });
    await click();
    await until(async () => opened(await here()), `${label} opens its page`);
    assert.equal(await page.evaluate(() => window.__clickEnd), from, `${label}: the click ends on the page it was made on`);
    log(label, from, '→', await here());
  };
  // Quick menu ▸ Settings section, from the Studio.
  await go(studio);
  await page.getByTestId('quick-menu').click();
  await leavesAfterClick(() => page.getByTestId('quick-section-memory').click(), (u) => u === '/settings#settings-memory', 'quick menu section');
  await page.locator('#settings-memory').waitFor();
  // Templates ▸ an image prompt ▸ Generate opens Media with it.
  await page.goto(`${BASE}/templates?tab=image`);
  await page.getByTestId('prompt-card').first().waitFor({ timeout: 15_000 });
  await leavesAfterClick(() => page.getByTestId('prompt-generate').first().click(), (u) => u.startsWith('/media?template='), 'Generate');
  await page.getByTestId('media-generate').waitFor();

  // A dialog's own buttons close it inside their click. An element around
  // the button that listens for clicks too (the dialog that kept clicks
  // from the overlay, the overlay that closed on a click) went with the
  // dialog while the click still passed through it, and wasm threw
  // "closure invoked recursively or after being dropped". The overlay's
  // click now lands on a backdrop beside the dialog, as in `Modal`
  // (`tests/nested_listeners.rs`). The round trip after the dialog went
  // brings in any page error the click raised.
  const closesClean = async (open, testid, close, label) => {
    const before = pageErrors.length;
    await open();
    const dialog = page.getByTestId(testid);
    await dialog.waitFor();
    await close(dialog);
    await dialog.waitFor({ state: 'detached' });
    await page.evaluate(() => 0);
    assert.deepEqual(pageErrors.slice(before), [], `${label}: no page error`);
    log(label, 'closed');
  };
  const button = (name) => (d) => d.getByRole('button', { name, exact: true }).click();
  const backdrop = async () => {
    const box = await page.locator('.overlay .modal-backdrop').boundingBox();
    await page.mouse.click(box.x + 4, box.y + 4);
  };
  await go('/projects');
  const newProject = () => page.getByTestId('new-project').click();
  await closesClean(newProject, 'new-project-panel', button('Close'), 'New project ▸ ×');
  await closesClean(newProject, 'new-project-panel', backdrop, 'New project ▸ backdrop');
  const instructions = async () => {
    await page.getByTestId('project-card-menu').first().click();
    await page.getByTestId('project-instructions').first().click();
  };
  await closesClean(instructions, 'instructions-dialog', button('Cancel'), 'Instructions ▸ Cancel');
  await closesClean(instructions, 'instructions-dialog', button('Close'), 'Instructions ▸ ×');
  await go(studio);
  // The + menu stays open behind the dialog it opened.
  const linkFolder = async () => {
    if (!(await page.getByTestId('link-local-code').isVisible())) await page.getByTestId('plus-menu').click();
    await page.getByTestId('link-local-code').click();
  };
  await closesClean(linkFolder, 'folder-dialog', button('Cancel'), 'Link a code folder ▸ Cancel');
  await closesClean(linkFolder, 'folder-dialog', button('Close'), 'Link a code folder ▸ ×');
  await closesClean(linkFolder, 'folder-dialog', backdrop, 'Link a code folder ▸ backdrop');

  // #451: New Design, New Conversation, Back and Forward from their keys
  // and from the desktop menu (`od:menu`), through the leave guard.
  const conversations = async () => (await (await fetch(`${BASE}/api/projects/${project.id}/conversations`)).json()).conversations.length;
  const focusedId = (p) => p.evaluate(() => document.activeElement?.getAttribute('data-testid'));
  // In a browser: ⇧⌘N (Ctrl+Shift+N) a new conversation, ⌘N Home with the brief.
  await go(studio);
  const before = await conversations();
  await page.keyboard.press('ControlOrMeta+Shift+N');
  await until(async () => (await conversations()) === before + 1, 'a new conversation from its key');
  await page.keyboard.press('ControlOrMeta+N');
  await until(async () => (await page.evaluate(() => location.pathname)) === '/', 'Home from New Design');
  await until(async () => (await focusedId(page)) === 'brief', 'the brief focused');
  log('New Design and New Conversation keys');

  // The app on a Mac: the shell's IPC, its menu's `od:menu`.
  const app = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)',
  });
  await app.addInitScript(filesOpen);
  await app.addInitScript(() => {
    if (window.top !== window) return;
    window.__TAURI_INTERNALS__ = { invoke: async () => null };
  });
  const ap = await app.newPage();
  ap.on('pageerror', (e) => { pageErrors.push(e.message); log('page error (app):', e.message); });
  const menu = (detail) => ap.evaluate((d) => window.dispatchEvent(new CustomEvent('od:menu', { detail: d })), detail);
  const path = () => ap.evaluate(() => location.pathname);
  const at = (want, label) => until(async () => (await path()) === want, label);
  await ap.goto(BASE + '/');
  await ap.getByTestId('brief').waitFor();
  // File ▸ New Conversation outside a Studio: nothing, no error.
  await menu('new-conversation');
  // A comment not sent in the Studio: each way out asks first.
  const added = await fetch(`${BASE}/api/projects/${project.id}/files`, json({ name: 'page.html', content: '<!doctype html><html><body><h1>Page</h1></body></html>' }));
  assert.equal(added.status, 200);
  await ap.evaluate((to) => { const a = Object.assign(document.createElement('a'), { href: to }); document.body.append(a); a.click(); a.remove(); }, studio);
  await at(studio, 'the Studio');
  await ap.locator('[data-testid="file-row"][data-path="page.html"]').click();
  const frame = ap.frameLocator('[data-testid="preview"]');
  await frame.locator('h1', { hasText: 'Page' }).waitFor();
  const convs = await conversations();
  await menu('new-conversation');
  await until(async () => (await conversations()) === convs + 1, 'File ▸ New Conversation');
  await ap.getByTestId('comment-mode').click();
  await until(async () => {
    await frame.locator('h1').click({ timeout: 2000 });
    return (await ap.getByTestId('comment-note').count()) === 1;
  }, 'a comment draft');
  await ap.getByTestId('comment-note').fill('Not sent yet');
  const stays = async (how, label) => {
    await how();
    await ap.getByTestId('leave-dialog').waitFor();
    await ap.getByTestId('leave-stay').click();
    await ap.getByTestId('leave-dialog').waitFor({ state: 'detached' });
    assert.equal(await path(), studio, `${label}: still in the Studio`);
    assert.equal(await ap.getByTestId('comment-note').inputValue(), 'Not sent yet', `${label}: the draft kept`);
    log(label, 'asked, stayed');
  };
  await stays(() => menu('back'), 'View ▸ Back');
  // Back again within REPEAT_MS (300 ms, commands.rs) is the same press; a person is slower.
  await sleep(400);
  await stays(() => ap.keyboard.press('Meta+BracketLeft'), '⌘[');
  await stays(() => menu('new-design'), 'File ▸ New Design');
  // ⌘N, then Leave well after a second: Home still focuses the brief.
  await sleep(400); // New Design again, past REPEAT_MS
  await ap.keyboard.press('Meta+N');
  await ap.getByTestId('leave-dialog').waitFor();
  await sleep(1500); // the user reads the question
  await ap.getByTestId('leave-go').click();
  await at('/', 'Home after Leave');
  await until(async () => (await focusedId(ap)) === 'brief', 'the brief focused after the question');
  // One press the page and the menu both see goes back once: Home →
  // Projects, then ⌘[ and View ▸ Back together land on Home, and ⌘]
  // returns to Projects (from the Studio it would be Home).
  await ap.evaluate(() => { const a = Object.assign(document.createElement('a'), { href: '/projects' }); document.body.append(a); a.click(); a.remove(); });
  await at('/projects', 'Projects');
  await ap.getByTestId('new-project').waitFor();
  await ap.evaluate(() => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: '[', metaKey: true, bubbles: true, cancelable: true }));
    window.dispatchEvent(new CustomEvent('od:menu', { detail: 'back' }));
  });
  await at('/', 'one Back');
  await ap.keyboard.press('Meta+BracketRight');
  await at('/projects', 'Forward to Projects: the Back went once');
  // File ▸ New Design from another page.
  await menu('new-design');
  await at('/', 'File ▸ New Design');
  await until(async () => (await focusedId(ap)) === 'brief', 'the brief focused from the menu');
  // A refused File ▸ Import ZIP… in the user's words, not the daemon's code.
  await menu('import-failed:' + JSON.stringify({ code: 'NO_HTML_ENTRY', message: 'the archive has no HTML file to open', params: {} }));
  const notice = await ap.getByTestId('shell-notice').innerText();
  assert.match(notice, /Import failed: /, notice);
  assert.doesNotMatch(notice, /NO_HTML_ENTRY/, notice);
  await app.close();
  log('menu and keys of #451');

  assert.deepEqual(pageErrors, [], 'no page error or panic after leaving screens');
  assert.deepEqual(external, [], 'no request left loopback');
  log('PASS');
} catch (e) {
  await page?.screenshot({ path: join(OUT, 'routes-failure.png') }).catch(() => {});
  throw e;
} finally {
  await browser?.close().catch(() => {});
  if (daemon.exitCode === null) {
    const exited = new Promise((r) => daemon.once('exit', r));
    daemon.kill('SIGTERM');
    await exited.catch(() => {});
  }
  rmSync(data, { recursive: true, force: true });
}
