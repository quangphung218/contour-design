// UI e2e, track W3 (spec 1.4 "Tạo design system"): on Home, "New design
// system…" sends a name and brief; the mock `claude` agent writes
// DESIGN.md and tokens.css; the new system appears in the picker next to
// the bundled ones (selected), is listed by the API as `user:tea-house`,
// and the strings exist in Vietnamese too. Every request leaving loopback
// is blocked and fails the test.
//
// Run through ./run.sh (builds the bundle and `od` first).

import { chromium, webkit } from 'playwright';
import { createRequire } from 'node:module';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, existsSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_DS_PORT || Number(process.env.OD_E2E_PORT || 17461) + 1);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const AXE = createRequire(import.meta.url).resolve('axe-core/axe.min.js');

async function until(fn, label, timeout = 15_000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (await fn()) return;
    await sleep(50);
  }
  throw new Error(`timed out: ${label}`);
}

// Critical and serious axe violations (WCAG 2.2 AA) on the page as it is now.
async function axe(page) {
  // Text still fading in reads as low contrast: let finite animations end.
  await page.evaluate(() =>
    Promise.all(
      document
        .getAnimations()
        .filter((a) => a.effect?.getComputedTiming().iterations !== Infinity)
        .map((a) => a.finished.catch(() => {})),
    ),
  );
  await page.addScriptTag({ path: AXE });
  const r = await page.evaluate(() =>
    window.axe.run(document, {
      runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] },
      iframes: false,
      resultTypes: ['violations'],
    }),
  );
  return r.violations
    .filter((v) => v.impact === 'critical' || v.impact === 'serious')
    .map((v) => `${v.id} (${v.impact}): ${v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' | ')}`);
}

// Tokens tab ▸ Export ▾ (#528) in `engine`: the menu passes axe and stays
// open while a running revision re-reads the kit; Copy puts the DTCG file
// on the clipboard (the clipboard item is made inside the click: WebKit
// refuses a write after an await); Download saves the Tailwind v4 theme.
async function tokensExport(engine, name, external) {
  const browser = await engine.launch({ headless: true });
  try {
    const context = await browser.newContext({ viewport: { width: 1360, height: 860 }, acceptDownloads: true });
    if (name === 'chromium') await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: BASE });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
        return route.continue();
      }
      external.push(url.href);
      return route.abort();
    });
    // The kit answers with a revision still running: the page reads it
    // again every few seconds, as it does while an agent revises.
    let kitReads = 0;
    await context.route('**/api/design-systems/airbnb/kit', async (route) => {
      try {
        const res = await route.fetch();
        const kit = await res.json();
        kitReads += 1;
        kit.revisions = [{ id: 'r-running', kind: 'agent', status: 'running', createdAt: 1, updatedAt: 1, files: [] }];
        await route.fulfill({ response: res, json: kit });
      } catch {
        // A poll still on its way as the browser closes.
      }
    });
    // Each clipboard write is noted, then made: Copy must call it inside
    // the click, before the token file it copies has come (#536 review).
    await context.addInitScript(() => {
      window.__clipboardWrites = 0;
      const clip = navigator.clipboard;
      if (!clip) return;
      for (const key of ['write', 'writeText']) {
        const real = clip[key] && clip[key].bind(clip);
        if (!real) continue;
        Object.defineProperty(clip, key, { configurable: true, value: (...args) => { window.__clipboardWrites += 1; return real(...args); } });
      }
    });
    const page = await context.newPage();
    page.on('pageerror', (e) => log(`${name} page error:`, e.message));
    await page.goto(`${BASE}/design-systems?id=airbnb`);
    await page.getByTestId('kit-tab-tokens').click();
    await page.getByTestId('kit-tokens').waitFor();
    const button = page.getByTestId('ds-tokens-export');
    await button.click();
    const menu = page.getByTestId('ds-tokens-menu');
    await menu.waitFor();
    const items = menu.getByRole('menuitem');
    assert.equal(await items.count(), 8, 'four formats, each to copy or download');
    for (const label of ['Design Tokens (tokens.json)', 'Tailwind v4 theme', 'Tailwind v3 preset', 'Figma variables']) {
      assert.equal(await menu.getByRole('group', { name: 'Copy' }).getByRole('menuitem', { name: label }).count(), 1, label);
      assert.equal(await menu.getByRole('group', { name: 'Download' }).getByRole('menuitem', { name: label }).count(), 1, label);
    }
    await until(() => page.evaluate(() => document.activeElement?.closest('[data-testid="ds-tokens-menu"]') != null), 'focus in the menu');
    const found = await axe(page);
    assert.deepEqual(found, [], `${name}: axe on the open Export menu`);
    // Two more reads of the kit: the menu and its focus stay.
    const reads = kitReads;
    await until(async () => kitReads >= reads + 2, 'the kit read again', 20_000);
    assert.ok(await menu.isVisible(), `${name}: the menu stays open over a kit read`);
    assert.ok(await page.evaluate(() => document.activeElement?.closest('[data-testid="ds-tokens-menu"]') != null), `${name}: focus stays in the menu`);
    // Arrow keys move through the items; Esc closes, focus back on the button.
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Escape');
    await menu.waitFor({ state: 'detached' });
    await until(async () => (await page.evaluate(() => document.activeElement?.dataset.testid)) === 'ds-tokens-export', `${name}: focus back on Export`);

    // Copy: the clipboard is written before the token file comes (held
    // here up to 5 s); the toast says so, and Chromium reads it back.
    let writtenBeforeFile = null;
    const dtcgFile = (url) => url.pathname === '/api/design-systems/airbnb/tokens' && url.searchParams.get('format') === 'dtcg';
    await page.route(dtcgFile, async (route) => {
      const end = Date.now() + 5000;
      let writes = 0;
      while (Date.now() < end && !(writes = await page.evaluate(() => window.__clipboardWrites))) await new Promise((r) => setTimeout(r, 50));
      writtenBeforeFile = writes > 0;
      await route.continue();
    });
    await button.click();
    await page.getByTestId('ds-tokens-copy-dtcg').click();
    await page.getByText('Copied Design Tokens (tokens.json)').waitFor();
    await page.unroute(dtcgFile);
    assert.equal(writtenBeforeFile, true, `${name}: the clipboard is written inside the click, before the file comes`);
    if (name === 'chromium') {
      const text = await page.evaluate(() => navigator.clipboard.readText());
      assert.equal(JSON.parse(text).color.accent.$value, '#ff385c');
    }
    // Download: the browser's download outside the app.
    await button.click();
    const download = page.waitForEvent('download');
    await page.getByTestId('ds-tokens-download-tailwind-v4').click();
    const file = await download;
    assert.equal(file.suggestedFilename(), 'tailwind.theme.css');
    const css = readFileSync(await file.path(), 'utf8');
    assert.ok(css.includes('  --color-primary: #ff385c;'), css);
    await page.getByText('Exported tailwind.theme.css').waitFor();
    await context.unrouteAll({ behavior: 'ignoreErrors' });
    return 'ok';
  } finally {
    await browser.close();
  }
}
const log = (...a) => console.log('[e2e:ds]', ...a);

async function waitHealthy() {
  for (let i = 0; i < 100; i++) {
    try {
      const r = await fetch(`${BASE}/api/health`);
      if (r.ok) return;
    } catch {}
    await sleep(100);
  }
  throw new Error('daemon did not become healthy');
}

const data = mkdtempSync(join(tmpdir(), 'od-e2e-ds-'));
mkdirSync(OUT, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true' },
});
let browser;
const results = {};

try {
  await waitHealthy();
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1360, height: 860 } });
  const external = [];
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.continue();
    }
    external.push(url.href);
    return route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', (e) => log('page error:', e.message));
  const generateBodies = [];
  page.on('request', (req) => {
    if (req.method() === 'POST' && new URL(req.url()).pathname === '/api/design-systems/generate') generateBodies.push(req.postDataJSON());
  });

  await page.goto(BASE + '/');
  await page.waitForURL('**/onboarding');
  await page.getByTestId('onboarding-continue').click();
  await page.waitForURL(BASE + '/');

  const options = page.locator('[data-testid="design-system"] option');
  for (let i = 0; i < 100 && (await options.count()) <= 1; i++) await sleep(50);
  const bundled = (await options.count()) - 1;
  assert.ok(bundled > 100, `bundled design systems listed (${bundled})`);

  // 1. "+" ▸ New design system opens the same dialog as the Design systems
  // page (every source); fill name + brief, generate.
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('ds-new').click();
  await page.getByTestId('ds-create').waitFor();
  assert.equal(await page.getByTestId('dsc-source-website').count(), 1, 'Home offers only Describe');
  assert.equal(await page.getByTestId('dsc-create').isDisabled(), true, 'empty form cannot submit');
  await page.getByTestId('dsc-name').fill('Tea House');
  await page.getByTestId('dsc-brief').fill('A calm tea house: cream paper, leaf green, serif headlines.');
  await page.getByTestId('dsc-create').click();
  await page.getByTestId('ds-status').filter({ hasText: 'Created design system Tea House.' }).waitFor({ timeout: 20_000 });
  assert.equal(generateBodies.length, 1);
  assert.equal(generateBodies[0].agentId, 'claude');
  results.generate = 'ok';

  // 2. The picker lists it next to the bundled ones and selects it (the
  // list reloads after the status line shows).
  for (let i = 0; i < 100 && (await options.count()) - 1 <= bundled; i++) await sleep(50);
  assert.equal((await options.count()) - 1, bundled + 1);
  assert.equal(await page.getByTestId('design-system').inputValue(), 'user:tea-house');
  const label = await page.locator('[data-testid="design-system"] option[value="user:tea-house"]').textContent();
  assert.equal(label, 'Tea House · Custom');
  // The "created" line is about Tea House: another pick retires it (the
  // pickers sit in Start from's panel, #567).
  await page.getByTestId('start-from').click();
  await page.getByTestId('design-system').selectOption('');
  await page.getByTestId('ds-status').waitFor({ state: 'detached' });
  await page.getByTestId('design-system').selectOption('user:tea-house');
  const api = await (await fetch(`${BASE}/api/design-systems`)).json();
  const mine = api.designSystems.find((s) => s.id === 'user:tea-house');
  assert.equal(mine.source, 'user');
  assert.ok(existsSync(join(data, 'design-systems', 'tea-house', 'DESIGN.md')), 'package saved in the user folder');
  results.picker = { bundled, total: bundled + 1 };

  // 3. A brief using it creates a project bound to the new system.
  await page.getByTestId('brief').fill('A menu page');
  const created = page.waitForResponse((r) => r.url().endsWith('/api/projects') && r.request().method() === 'POST');
  await page.getByTestId('create').click();
  const project = await (await created).json();
  assert.equal(project.project.designSystemId, 'user:tea-house');
  results.project = 'ok';

  // 3b. Tokens tab ▸ Export ▾, in Chromium and in WebKit (the desktop
  // app's engine).
  results.tokensExport = {
    chromium: await tokensExport(chromium, 'chromium', external),
    webkit: await tokensExport(webkit, 'webkit', external),
  };

  // 4. Vietnamese strings.
  await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'vi' }) });
  await page.goto(BASE + '/');
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('ds-new').filter({ hasText: 'Tạo design system…' }).waitFor();
  await page.getByTestId('ds-new').click();
  assert.equal(await page.getByTestId('dsc-name').getAttribute('placeholder'), 'Tên, ví dụ Tea House');
  results.vi = 'ok';

  await page.screenshot({ path: join(OUT, 'design-system.png') });
  assert.deepEqual(external, [], 'no request left loopback');
  results.externalRequests = external.length;
  log(JSON.stringify(results));
  writeFileSync(join(OUT, 'design-system.json'), JSON.stringify(results, null, 2));
  log('PASS');
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
