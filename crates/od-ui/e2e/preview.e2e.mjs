// UI e2e, track C1-preview (port OD_E2E_PORT + 6, or OD_E2E_PREVIEW_PORT):
// the first turn writing a page, syntax colors in the code view, manual
// edit (layers, content, style, attributes, HTML, image upload, delete,
// undo/redo and the guard that refuses an undo over a newer change), the
// Comments tab (list, images on a comment, anchor moved and lost, resolve,
// images sent with the next message), the reload guard against a page that
// names its own edit-key ids, the web-fonts notice (QA-110), and the
// workspace recovery tip while the daemon is down, the bridge snapshot
// through the daemon (#550), and what is on a slide of a deck while the
// deck loads (deck-pins.mjs, Chromium and WebKit). Every request leaving loopback is blocked and fails
// the test. Light and dark screenshots of the new screens go to
// OD_E2E_SHOTS (default test-results/c1).
//
// Run through ./run.sh (builds the bundle and `od` first).

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { deckPins } from './deck-pins.mjs';
import { filesOpen } from './files-open.mjs';
import { toggleHistory } from './studio-bar.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_PREVIEW_PORT || Number(process.env.OD_E2E_PORT || 17461) + 6);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
const SHOTS = process.env.OD_E2E_SHOTS || join(OUT, 'c1');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:preview]', ...a);

async function healthy() {
  try {
    return (await fetch(`${BASE}/api/health`)).ok;
  } catch {
    return false;
  }
}

/** Polls `fn` every 30 ms until truthy. */
async function until(fn, label, timeout = 10_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(30);
  }
  throw new Error(`timed out waiting for ${label}`);
}

// Some of the preview's tools wait behind zoom ▾ and ⋯ (designer audit
// 30/11): `openTool` opens the menu that holds `id` unless it is open,
// `pickTool` clicks it there, `toolAttr` reads it and closes the menu
// again (its scrim takes the clicks while it is open).
const TOOL_MENUS = {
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

/** `view` of the edit strip's "All properties": `layers`, `attributes`,
 * `html`, or `props` (the 14 properties). */
async function openView(panel, view) {
  const page = panel.page();
  const all = page.getByTestId('manual-all');
  if ((await all.getAttribute('aria-expanded')) !== 'true') await all.click();
  const on = page.locator('[data-testid="manual-all-panel"] [aria-pressed="true"]');
  if (view === 'props') {
    if (await on.count()) await on.click();
  } else if ((await page.getByTestId(`manual-view-${view}`).getAttribute('aria-pressed')) !== 'true') {
    await page.getByTestId(`manual-view-${view}`).click();
  }
}
/** Saves every change of the edit strip. */
async function saveEdit(panel) {
  await panel.page().getByTestId('manual-save').click();
}
/** The layers of the page. */
async function openLayers(panel) {
  await openView(panel, 'layers');
  await panel.getByTestId('manual-layers').waitFor();
}

/** `fn` holds for `ms`: what must not happen after an answer lands. */
async function stays(fn, label, ms = 1500) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (!(await fn().catch(() => false))) throw new Error(`${label}: it changed`);
    await sleep(50);
  }
}

const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
// 1×1 PNG.
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const PAGE = `<!doctype html><html><head><meta charset="utf-8"><title>Tea</title>
<style>body { font: 18px system-ui; margin: 24px; } .lead { color: #2f6b3a; }</style></head><body>
<h1>Hello tea</h1>
<section data-od-id="hero"><p class="lead">Fresh leaves daily.</p><p>Open at nine.</p></section>
<a href="/menu">See the menu</a>
<img src="logo.png" alt="Logo" width="40" height="40">
<script>const greet = 'hi'; // tiny script
</script>
</body></html>`;
const H1 = 'html > body:nth-of-type(1) > h1:nth-of-type(1)';
const HERO = '[data-od-id="hero"]';
const LEAD = '[data-od-id="hero"] > p:nth-of-type(1)';
const LINK = 'html > body:nth-of-type(1) > a:nth-of-type(1)';
const IMG = 'html > body:nth-of-type(1) > img:nth-of-type(1)';

const data = mkdtempSync(join(tmpdir(), 'od-e2e-preview-'));
mkdirSync(OUT, { recursive: true });
mkdirSync(SHOTS, { recursive: true });
const startDaemon = () => spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let daemon = startDaemon();
let browser;
const results = {};

try {
  await until(healthy, 'daemon healthy');
  await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }) });
  const created = await (await fetch(`${BASE}/api/projects`, json({ name: 'Tea page' }))).json();
  const pid = created.project.id;
  const write = (name, content, encoding) => fetch(`${BASE}/api/projects/${pid}/files`, json({ name, content, overwrite: true, ...(encoding ? { encoding } : {}) }));
  const fileText = async (path) => (await fetch(`${BASE}/api/projects/${pid}/raw/${path}`)).text();
  const api = async (path) => (await fetch(`${BASE}/api/projects/${pid}${path}`)).json();

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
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
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 500));
  });
  const runBodies = [];
  page.on('request', (req) => {
    if (req.method() === 'POST' && new URL(req.url()).pathname === '/api/runs') runBodies.push(req.postDataJSON());
  });
  const shot = async (name) => {
    for (const scheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: scheme });
      await sleep(200);
      await page.screenshot({ path: join(SHOTS, `${name}-${scheme}.png`) });
    }
    await page.emulateMedia({ colorScheme: 'light' });
  };
  const assistant = page.getByTestId('assistant-msg');
  const frame = page.frameLocator('iframe[data-testid="preview"]');

  // 0. QA-101: a page just opened shows the Lint button with its own
  // check's result, with no turn and no Reload preview; so does the page
  // switched to next.
  {
    const lp = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Lint shown' }))).json()).project.id;
    const put = (name, content) => fetch(`${BASE}/api/projects/${lp}/files`, json({ name, content, overwrite: true }));
    await put('index.html', '<!doctype html><html lang="en"><head><title>One</title></head><body><h1 id="one">One</h1></body></html>');
    await put('b.html', '<!doctype html><html lang="en"><head><title>Two</title></head><body><h3 id="two">🚀 Fast</h3></body></html>');
    await page.goto(`${BASE}/projects/${lp}`);
    await frame.locator('#one').waitFor();
    const badge = (attr) => toolAttr(page, 'lint-badge', attr);
    await until(async () => (await badge('data-count')) === '0', 'the Lint button of the page just opened');
    await page.locator('[data-testid="file-row"][data-path="b.html"]').click();
    await frame.locator('#two').waitFor();
    await until(async () => Number(await badge('data-count')) > 0, 'the Lint button of the page switched to');
    assert.match(await badge('class'), /p0/, 'b.html\'s emoji icon, not index.html\'s clean result');
    assert.equal(await page.getByTestId('tool-more-dot').count(), 1, 'the findings show as a dot on ⋯');
    results.lintOnOpen = 'shown on opening and on switching, no turn';
  }

  // 0c. #535 review: in a deck whose slides all render (a strip), the
  // accessibility check lists slide 2's finding; pressing it takes the deck
  // there and the list stays, the focus on that finding (a check again
  // replaced the list and left the focus on BODY). An arrow to another
  // slide checks again.
  {
    const ap = (await (await fetch(`${BASE}/api/projects`, json({ name: 'A11y strip' }))).json()).project.id;
    await fetch(`${BASE}/api/projects/${ap}/files`, json({ name: 'index.html', overwrite: true, content: `<!doctype html><html lang="en"><head><title>Strip</title>
<style>html,body{margin:0;overflow:hidden}#deck{display:flex;width:300vw;height:100vh}.slide{width:100vw;height:100vh;flex:none;background:#222;color:#fff}</style></head>
<body><div id="deck"><section class="slide"><h1 id="s1">One</h1></section><section class="slide"><h1>Two</h1><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" width="40" height="40"></section><section class="slide"><h1>Three</h1></section></div></body></html>` }));
    await page.goto(`${BASE}/projects/${ap}`);
    await frame.locator('#s1').waitFor();
    const counter = page.getByTestId('deck-counter');
    await until(async () => (await counter.textContent()) === '1 / 3', 'the strip deck on slide 1');
    await pickTool(page, 'lint-badge');
    const finding = page.locator('[data-testid="a11y-finding"][data-rule="image-alt"]');
    await finding.waitFor();
    await finding.evaluate((e) => { e.__listed = true; });
    await finding.getByTestId('a11y-show').focus();
    await page.keyboard.press('Enter');
    await until(async () => (await counter.textContent()) === '2 / 3', 'the finding takes the deck to slide 2');
    const kept = () => finding.evaluate((e) => e.__listed === true && document.activeElement === e.querySelector('[data-testid="a11y-show"]')).catch(() => false);
    await stays(kept, 'the list and the focused finding stay on slide 2');
    await page.getByTestId('deck-next').click();
    await until(async () => (await counter.textContent()) === '3 / 3', 'the deck on slide 3');
    await until(async () => (await finding.evaluate((e) => e.__listed !== true).catch(() => false)), 'another slide checks again');
    await pickTool(page, 'lint-badge');
    results.a11yStripFocus = 'a finding on another slide keeps the list and its focus; an arrow checks again';
  }

  // 0b. QA-110: a page that links web fonts says, above the preview, that
  // the preview, PDF and PNG use a substitute font; a page without them,
  // the code view and a rewrite that drops the fonts say nothing.
  {
    const fp = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Web fonts' }))).json()).project.id;
    const put = (name, content) => fetch(`${BASE}/api/projects/${fp}/files`, json({ name, content, overwrite: true }));
    const fontsPage = (title, link) => `<!doctype html><html lang="en"><head><title>${title}</title>${link}
<style>h1 { font-family: 'Instrument Serif', Georgia, serif; }</style></head><body><h1 id="${title}">${title}</h1></body></html>`;
    const google = '<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Instrument+Serif&display=swap">';
    await put('index.html', fontsPage('fonts', google));
    await put('plain.html', fontsPage('plain', ''));
    const notice = page.getByTestId('fonts-blocked');
    const fileRow = (path) => page.locator(`[data-testid="file-row"][data-path="${path}"]`);
    await page.goto(`${BASE}/projects/${fp}`);
    await frame.locator('#fonts').waitFor();
    await notice.waitFor();
    assert.match(await notice.textContent(), /preview, PDF and PNG use a substitute font/);
    assert.equal(await notice.getAttribute('role'), 'status');
    await shot('fonts-blocked');
    await fileRow('plain.html').click();
    await frame.locator('#plain').waitFor();
    await until(async () => (await notice.count()) === 0, 'no notice on a page without web fonts');
    await stays(async () => (await notice.count()) === 0, 'plain page stays without the notice');
    await fileRow('index.html').click();
    await frame.locator('#fonts').waitFor();
    await notice.waitFor();
    await page.getByTestId('view-code').click();
    await until(async () => (await notice.count()) === 0, 'no notice over the code view');
    await page.getByTestId('view-preview').click();
    await notice.waitFor();
    // The agent rewrites the page without the link: the reload drops it.
    await put('index.html', fontsPage('fonts', '').replace('<h1 id="fonts">fonts', '<h1 id="fonts">fonts v2'));
    await frame.locator('#fonts', { hasText: 'fonts v2' }).waitFor();
    await until(async () => (await notice.count()) === 0, 'notice gone after the fonts are dropped');
    await stays(async () => (await notice.count()) === 0, 'rewritten page stays without the notice');
    results.webFonts = 'notice on the page that links them, not on others, the code view or a rewrite without them';
  }

  // 0d. #550, #551: the bridge's snapshot through the real daemon. The
  // frame (opaque origin, no connect-src) reads a relative image and a CSS
  // background back through the preview scope's CORS, and the page's
  // background fills the viewport under short content.
  {
    const sp = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Snapshot' }))).json()).project.id;
    const put = (name, content, encoding) => fetch(`${BASE}/api/projects/${sp}/files`, json({ name, content, overwrite: true, ...(encoding ? { encoding } : {}) }));
    // 8×8 PNG, #0000ff.
    await put('pic.png', 'iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEElEQVR4nGNgYPiPAw0pCQCpcD/BFMrqcwAAAABJRU5ErkJggg==', 'base64');
    await put('index.html', `<!doctype html><html lang="en"><head><title>Snap</title></head><body style="margin:0;background:#111">
<img id="pic" src="pic.png" alt="" style="position:absolute;left:10px;top:10px;width:40px;height:40px">
<div style="position:absolute;left:60px;top:10px;width:40px;height:40px;background:url(pic.png) 0 0/40px 40px"></div></body></html>`);
    await page.goto(`${BASE}/projects/${sp}`);
    await frame.locator('#pic').waitFor();
    await until(() => frame.locator('#pic').evaluate((i) => i.complete && i.naturalWidth > 0), 'the image shown in the frame');
    const px = await page.evaluate(() => new Promise((resolve, reject) => {
      const f = document.querySelector('iframe[data-testid="preview"]');
      const id = 'e2e-snap';
      const done = setTimeout(() => reject(new Error('no od:snapshot-result in 6 s')), 6000);
      addEventListener('message', async function on(e) {
        if (e.source !== f.contentWindow || !e.data || e.data.type !== 'od:snapshot-result' || e.data.requestId !== id) return;
        removeEventListener('message', on);
        clearTimeout(done);
        if (!e.data.dataUrl || e.data.format !== 'png') return reject(new Error(JSON.stringify(e.data).slice(0, 300)));
        const img = new Image();
        img.src = e.data.dataUrl;
        await img.decode();
        const c = document.createElement('canvas');
        c.width = img.naturalWidth;
        c.height = img.naturalHeight;
        const g = c.getContext('2d');
        g.drawImage(img, 0, 0);
        const s = img.naturalWidth / e.data.width;
        const at = (x, y) => '#' + [...g.getImageData(x * s, y * s, 1, 1).data.slice(0, 3)].map((v) => (v >> 4).toString(16)).join('');
        resolve({ img: at(30, 30), bg: at(80, 30), below: at(20, e.data.height - 5) });
      });
      f.contentWindow.postMessage({ type: 'od:snapshot', requestId: id, format: 'png' }, '*');
    }));
    assert.deepEqual(px, { img: '#00f', bg: '#00f', below: '#111' }, 'snapshot through the daemon');
    results.snapshot = 'a relative image and a CSS background read back through the daemon; the page background fills the frame';
  }

  // 1. A new project's first run writes a page (the later steps build on
  // this turn).
  await page.goto(`${BASE}/projects/${pid}`);
  await page.getByTestId('composer').waitFor();
  await page.getByTestId('composer').fill('a tea page');
  await page.getByTestId('composer').press('Enter');
  await frame.locator('#title', { hasText: 'Mock page v1' }).waitFor();
  await until(async () => (await assistant.first().getAttribute('data-state')) === 'succeeded', 'turn 1 end');
  results.firstTurn = 'the first run writes a page';

  // 2. Code view colors HTML (with its style and script), CSS, JS and Markdown.
  await write('page.html', PAGE);
  await write('logo.png', PNG.toString('base64'), 'base64');
  await write('site.css', '@media (max-width: 600px) {\n  a:hover { color: #fff; margin: 0 4px }\n}\n');
  await write('app.js', 'export const total = 42; // sum\nfunction go() { return "ok"; }\n');
  await write('notes.md', '# Notes\n\n- item with `code` and **bold**\n');
  const row = (path) => page.locator(`[data-testid="file-row"][data-path="${path}"]`);
  await row('page.html').click();
  await frame.locator('h1', { hasText: 'Hello tea' }).waitFor();
  await page.getByTestId('view-code').click();
  const code = page.getByTestId('code-view');
  await code.locator('.tok-tag', { hasText: 'section' }).first().waitFor();
  assert.ok(await code.locator('.tok-attr', { hasText: 'data-od-id' }).count() > 0, 'attribute colored');
  assert.ok(await code.locator('.tok-prop', { hasText: 'font' }).count() > 0, 'embedded CSS colored');
  assert.ok(await code.locator('.tok-keyword', { hasText: 'const' }).count() > 0, 'embedded JS colored');
  assert.ok(await code.locator('.tok-comment').count() > 0, 'comment colored');
  assert.equal(await code.locator('.code-line').count(), PAGE.split('\n').length, 'one row per source line');
  await shot('code-view');
  for (const [path, cls, text] of [['site.css', 'tok-keyword', '@media'], ['app.js', 'tok-keyword', 'function'], ['notes.md', 'tok-heading', '# Notes']]) {
    await row(path).click();
    if (!(await code.count())) await page.getByTestId('view-code').click();
    await code.locator(`.${cls}`, { hasText: text }).first().waitFor();
  }
  results.codeColors = 'html+css+js, css, js, md';

  // 3. Manual edit: layers, then each tab writes the source as a version.
  await row('page.html').click();
  await page.getByTestId('view-preview').click();
  await frame.locator('h1', { hasText: 'Hello tea' }).waitFor();
  await pickTool(page, 'edit-mode');
  const panel = page.getByTestId('tool-panel');
  const layer = (selector) => panel.locator(`[data-testid="manual-layer"][title="${selector.replace(/"/g, '\\"')}"]`);
  const pickLayer = async (selector) => {
    await openLayers(panel);
    await layer(selector).click();
  };
  await openLayers(panel);
  await layer(H1).waitFor();
  assert.equal(await layer(LEAD).getAttribute('data-kind'), 'text');
  assert.equal(await layer(IMG).getAttribute('data-kind'), 'image');
  assert.equal(await panel.locator('[data-testid="manual-layer"]', { hasText: 'tiny script' }).count(), 0, 'scripts are not layers');
  const element = panel.getByTestId('manual-element');
  const waitSource = async (needle, label, present = true) => until(async () => (await fileText('page.html')).includes(needle) === present, label);

  // The HTML of an element picked by a click in the preview.
  await frame.locator('h1').click();
  await element.and(page.locator('[data-tag="h1"]')).waitFor();
  await openView(panel, 'html');
  await panel.getByTestId('manual-html').fill('<h1>Hi there</h1>');
  await saveEdit(panel);
  await waitSource('<h1>Hi there</h1>', 'text written');
  await frame.locator('h1', { hasText: 'Hi there' }).waitFor();
  await shot('manual-edit-content');

  // Undo and redo walk the versions back and forth.
  await page.getByTestId('manual-undo').click();
  await waitSource('<h1>Hello tea</h1>', 'undone');
  await page.getByTestId('manual-redo').click();
  await waitSource('<h1>Hi there</h1>', 'redone');
  results.manualUndo = 'undo, redo';

  // Link: its address.
  await pickLayer(LINK);
  await element.and(page.locator('[data-tag="a"]')).waitFor();
  await panel.getByTestId('manual-href').fill('/menu.html');
  await saveEdit(panel);
  await waitSource('<a href="/menu.html">', 'link written');
  await frame.locator('a[href="/menu.html"]').waitFor();

  // Style: one property, written inline.
  await pickLayer(LEAD);
  await element.and(page.locator('[data-tag="p"]')).waitFor();
  await panel.locator('.ruler-mark').first().waitFor();
  await panel.getByTestId('manual-ruler-font-size').press('Home');
  await saveEdit(panel);
  await waitSource('<p class="lead" style="font-size: 12px">Fresh leaves daily.</p>', 'style written');

  // Attributes: the JSON, edited.
  await openView(panel, 'attributes');
  await until(async () => (await panel.getByTestId('manual-attributes').inputValue()).includes('"class": "lead"'), 'attributes read');
  await panel.getByTestId('manual-attributes').fill('{"class": "lead big", "title": "Fresh", "style": "font-size: 12px"}');
  await saveEdit(panel);
  await waitSource('class="lead big"', 'attributes written');
  assert.ok((await fileText('page.html')).includes('title="Fresh"'));
  await shot('manual-edit-attributes');
  // After an apply the field follows the source again: undo shows the
  // attributes from before, redo brings the edit back.
  const attrs = panel.getByTestId('manual-attributes');
  await page.getByTestId('manual-undo').click();
  await waitSource('<p class="lead" style="font-size: 12px">Fresh leaves daily.</p>', 'attributes undone');
  await until(async () => {
    const v = await attrs.inputValue();
    return v.includes('"class": "lead"') && !v.includes('lead big');
  }, 'attributes field after undo');
  await page.getByTestId('manual-redo').click();
  await waitSource('class="lead big"', 'attributes redone');
  await until(async () => (await attrs.inputValue()).includes('"class": "lead big"'), 'attributes field after redo');
  results.manualAttrsUndo = 'field follows undo and redo';

  // Html: the section's source HTML replaced; its data-od-id stays.
  await pickLayer(HERO);
  await element.and(page.locator('[data-tag="section"]')).waitFor();
  await openView(panel, 'html');
  await until(async () => (await panel.getByTestId('manual-html').inputValue()).startsWith('<section data-od-id="hero">'), 'html read');
  await panel.getByTestId('manual-html').fill('<div class="hero"><p>Brewed fresh.</p></div>');
  await saveEdit(panel);
  await waitSource('<div class="hero" data-od-id="hero"><p>Brewed fresh.</p></div>', 'html written');
  await shot('manual-edit-html');
  await panel.getByTestId('manual-html').fill('<p>a</p><p>b</p>');
  await saveEdit(panel);
  await page.getByTestId('manual-error').getByText('exactly one element', { exact: false }).waitFor();

  // Image: upload a new one; its src is the stored file, relative to the page.
  await pickLayer(IMG);
  await element.and(page.locator('[data-tag="img"]')).waitFor();
  // The refused HTML is kept with its element until it is let go.
  const count = () => page.getByTestId('manual-save').getAttribute('data-count');
  assert.equal(await count(), '1');
  await saveEdit(panel);
  await page.getByTestId('manual-other').getByText('<div>').waitFor();
  await page.getByTestId('manual-other-discard').click();
  await page.getByTestId('manual-error').waitFor({ state: 'detached' });
  assert.equal(await count(), '0');
  await panel.getByTestId('manual-image-input').setInputFiles({ name: 'new-logo.png', mimeType: 'image/png', buffer: PNG });
  await waitSource('src="assets/new-logo.png"', 'image swapped');
  assert.ok((await api('/files')).files.some((f) => f.path === 'assets/new-logo.png'), 'uploaded file stored');
  results.manualTabs = 'content, link, style, attributes, html, image upload';

  // Delete an element.
  await pickLayer('[data-od-id="hero"] > p:nth-of-type(1)');
  await element.and(page.locator('[data-tag="p"]')).waitFor();
  await page.getByTestId('manual-delete').click();
  await waitSource('Brewed fresh.', 'element deleted', false);
  await frame.locator('h1', { hasText: 'Hi there' }).waitFor();

  // A change from elsewhere: undo is refused, nothing is overwritten.
  const now = await fileText('page.html');
  await write('page.html', now.replace('Hi there', 'Changed by the agent'));
  await frame.locator('h1', { hasText: 'Changed by the agent' }).waitFor();
  await page.getByTestId('manual-undo').click();
  await page.getByTestId('manual-error').getByText('file changed since', { exact: false }).waitFor();
  assert.ok((await fileText('page.html')).includes('Changed by the agent'), 'the newer change stays');
  const versions = (await api('/files/page.html/versions')).versions;
  // Each manual version says what it changed (no deck: no slide).
  const labelled = versions.filter((v) => v.source === 'manual' && ['Text', 'Content', 'Style', 'Attributes', 'HTML', 'Delete element'].includes(v.label) || /^Image → /.test(v.label));
  assert.ok(labelled.length >= 7, `manual versions: ${versions.map((v) => v.label)}`);
  results.manualDelete = 'deleted; undo over a newer change refused (409)';
  await pickTool(page, 'edit-mode');

  // 4. Comments tab: a comment with an image, its anchor moving then lost.
  await page.getByTestId('comment-mode').click();
  await sleep(150);
  await frame.locator('h1').click();
  await page.getByTestId('comment-note').fill('Make the title bigger');
  await page.getByTestId('comment-image-input').setInputFiles({ name: 'ref.png', mimeType: 'image/png', buffer: PNG });
  await page.getByTestId('draft-image').waitFor();
  // The agent rewrites the file commented on: the frame reloads, the draft
  // stays with its note and image (QA-095).
  await frame.locator('body').evaluate(() => { window.__beforeRewrite = true; });
  await write('page.html', (await fileText('page.html')) + '\n<!-- rewritten by the agent -->\n');
  await until(async () => (await frame.locator('body').evaluate(() => !window.__beforeRewrite).catch(() => false)), 'the frame reloaded');
  await frame.locator('h1').waitFor();
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'Make the title bigger', 'the note kept over a reload');
  assert.equal(await page.getByTestId('draft-image').count(), 1, 'the image kept over a reload');
  await page.getByTestId('comment-add').click();
  await page.getByTestId('comment-pin').first().waitFor();
  await pickTool(page, 'comments-tab');
  const item = page.getByTestId('comment-item').first();
  await item.waitFor();
  await item.getByText('Make the title bigger').waitFor();
  await item.getByTestId('comment-image').waitFor();
  assert.equal(await item.getAttribute('data-status'), 'attached');
  await until(async () => (await item.getAttribute('data-anchor')) === 'anchored', 'anchored');
  assert.equal(await toolAttr(page, 'comments-count', 'text'), '1');
  // The page hears every outline request from here on.
  await frame.locator('body').evaluate(() => {
    window.__odMarks = [];
    window.addEventListener('message', (e) => {
      if (e.data && e.data.type === 'od:mark') window.__odMarks.push(e.data.scroll);
    });
  });
  const scrolls = () => frame.locator('body').evaluate(() => window.__odMarks.filter(Boolean).length);
  await item.locator('.comment-item-main').click();
  await item.and(page.locator('.selected')).waitFor();
  await until(async () => (await scrolls()) === 1, 'the pick scrolls to the element');
  await sleep(500);
  // Picking the same comment again scrolls back to it (the page may have moved).
  await item.locator('.comment-item-main').click();
  await until(async () => (await scrolls()) === 2, 'reselect scrolls back to the element');
  await shot('comments-tab');
  // The text of the element changes: the anchor may have moved.
  await write('page.html', (await fileText('page.html')).replace('Changed by the agent', 'Rewritten title'));
  await frame.locator('h1', { hasText: 'Rewritten title' }).waitFor();
  await item.getByTestId('anchor-stale').waitFor();
  // Sending: the comment's image goes with the message.
  await page.getByTestId('comment-mode').click();
  await page.getByTestId('composer').fill('apply comments');
  await page.getByTestId('composer').press('Enter');
  await assistant.nth(1).getByText('Saw preview comments.').waitFor();
  const sent = runBodies[runBodies.length - 1];
  assert.deepEqual(sent.commentAttachments[0].images, ['comments/ref.png']);
  assert.ok(sent.attachments.includes('comments/ref.png'), `attachments: ${sent.attachments}`);
  await until(async () => (await assistant.nth(1).getAttribute('data-state')) === 'succeeded', 'turn 2 end');
  // The run applied it: it is resolved now. Reopen it from Resolved.
  await page.getByTestId('comments-empty').waitFor();
  await page.getByTestId('comments-filter-resolved').click();
  const done = page.getByTestId('comment-item').first();
  await done.waitFor();
  assert.equal(await done.getAttribute('data-status'), 'resolved');
  await done.getByTestId('comment-resolve').click();
  await page.getByTestId('comments-empty').waitFor();
  await page.getByTestId('comments-filter-open').click();
  await item.waitFor();
  assert.equal(await item.getAttribute('data-status'), 'open');
  // The element goes: the anchor is lost.
  await write('page.html', (await fileText('page.html')).replace(/<h1>[^<]*<\/h1>/, ''));
  await item.getByTestId('anchor-lost').waitFor();
  await shot('comments-anchor-lost');
  // A resolve or a removal the daemon refuses says why, and the list shows
  // what is stored again (#442: it kept the change shown, and the comment
  // came back unannounced at the next load).
  const refuseComment = (route) => ['PATCH', 'DELETE'].includes(route.request().method())
    ? route.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ error: { code: 'CONFLICT', message: 'busy' } }) })
    : route.fallback();
  await page.route('**/conversations/*/comments/*', refuseComment);
  await item.getByTestId('comment-resolve').click();
  await page.getByTestId('notice').getByText(/^Could not save the comment/).waitFor();
  await until(async () => (await item.getAttribute('data-status')) === 'open', 'the refused resolve shows open again');
  await item.getByTestId('comment-remove').click();
  await page.getByTestId('notice').getByText(/^Could not delete/).waitFor();
  await item.waitFor();
  assert.equal(await item.getAttribute('data-status'), 'open', 'the refused removal shows the comment again');
  await page.unroute('**/conversations/*/comments/*', refuseComment);
  // Resolve from the open list.
  await item.getByTestId('comment-resolve').click();
  await page.getByTestId('comments-empty').waitFor();
  results.commentsTab = 'list, image, anchored, reselect scrolls, stale, lost, resolve and reopen, image sent with the message';
  // 4a. Drafts stay with their file: a comment (note, image, element) and
  // a Manual edit change not applied come back when the file shows again,
  // after Ctrl+Tab away and back; leaving the Studio asks about them and
  // names the file.
  const commentPosts = [];
  page.on('request', (req) => {
    if (req.method() === 'POST' && /\/conversations\/[^/]+\/comments$/.test(new URL(req.url()).pathname)) commentPosts.push(req.postDataJSON());
  });
  const DRAFT = '<!doctype html><html><body><p id="pick" style="font-size:24px">Pick me</p><p id="next">Next one</p></body></html>';
  const OTHER = '<!doctype html><html><body><p id="other">Other page</p></body></html>';
  await write('draft.html', DRAFT);
  await write('other.html', OTHER);
  await row('other.html').click();
  await frame.locator('#other').waitFor();
  await row('draft.html').click();
  await frame.locator('#pick').waitFor();
  // Away and back by the keyboard: the next tab, then the one before.
  const away = async () => {
    await page.keyboard.press('Control+Tab');
    await until(async () => !(await frame.locator('#pick').count()), 'another file shows');
  };
  const back = async () => {
    await page.keyboard.press('Control+Shift+Tab');
    await frame.locator('#pick, #next').first().waitFor();
  };
  // On disk: `GET files` leaves out the images of comments not sent.
  const projectDir = join(data, 'projects', pid);
  const files = async () => readdirSync(projectDir, { recursive: true, withFileTypes: true })
    .filter((e) => e.isFile())
    .map((e) => join(e.parentPath, e.name).slice(projectDir.length + 1));
  await page.getByTestId('comment-mode').click();
  await until(async () => {
    await frame.locator('#pick').click({ timeout: 2000 });
    return (await page.getByTestId('comment-draft').count()) === 1;
  }, 'a draft on draft.html');
  await page.getByTestId('comment-note').fill('On draft.html only');
  await page.getByTestId('comment-image-input').setInputFiles({ name: 'kept.png', mimeType: 'image/png', buffer: PNG });
  await page.getByTestId('draft-image').waitFor();
  await page.getByTestId('comment-note').focus();
  await away();
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  await back();
  await page.getByTestId('comment-draft').waitFor();
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'On draft.html only', 'the note came back');
  assert.equal(await page.getByTestId('draft-image').count(), 1, 'the image came back');
  assert.equal(await page.getByTestId('comment-reselect').count(), 0, 'its element is still there');
  // Leaving the Studio from another file asks, and names draft.html.
  await away();
  await page.getByRole('link', { name: 'Projects' }).first().click();
  const leaveDialog = page.getByTestId('leave-dialog');
  await leaveDialog.waitFor();
  assert.deepEqual(await leaveDialog.getByTestId('leave-files').locator('li').allTextContents(), ['draft.html']);
  await leaveDialog.getByTestId('leave-stay').click();
  await leaveDialog.waitFor({ state: 'detached' });
  // Stay closes the question inside its own click: nothing around the
  // button may listen for that click too (`tests/nested_listeners.rs`).
  await page.evaluate(() => 0);
  assert.deepEqual(pageErrors, [], 'Stay closes the question with no page error');
  // Its element goes while another file shows: the note and image wait
  // for an element picked again.
  await write('draft.html', DRAFT.replace(/<p id="pick"[^<]*<\/p>/, ''));
  await back();
  await frame.locator('#next').waitFor();
  await page.getByTestId('comment-reselect').waitFor();
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'On draft.html only');
  assert.ok(await page.getByTestId('comment-add').isDisabled(), 'no comment on an element gone');
  // Picked again as soon as the reloaded page takes the click: right after
  // the reload its comment mode may not be listening yet (as for the
  // first pick above).
  await until(async () => {
    await frame.locator('#next').click({ timeout: 2000 });
    return (await page.getByTestId('comment-reselect').count()) === 0;
  }, 'the element picked again');
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'On draft.html only', 'kept over the new pick');
  await page.getByTestId('comment-add').click();
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  await until(async () => commentPosts.length === 1, 'the comment sent');
  assert.equal(commentPosts[0].filePath, 'draft.html');
  assert.equal(commentPosts[0].note, 'On draft.html only');
  assert.ok(commentPosts[0].selector.includes('next') || commentPosts[0].text === 'Next one', `on the element picked again: ${JSON.stringify(commentPosts[0])}`);
  assert.equal(commentPosts[0].attachments.length, 1, 'with its image');
  // An image attached, then Cancel: the uploaded file goes too.
  await frame.locator('#next').click();
  await page.getByTestId('comment-draft').waitFor();
  await page.getByTestId('comment-image-input').setInputFiles({ name: 'dropped.png', mimeType: 'image/png', buffer: PNG });
  await page.getByTestId('draft-image').waitFor();
  const dropped = (await files()).find((f) => f.startsWith('comments/dropped'));
  assert.ok(dropped, 'the image uploaded');
  await page.getByTestId('comment-cancel').click();
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  await until(async () => !(await files()).includes(dropped), 'the cancelled image deleted');
  assert.ok((await files()).some((f) => f.startsWith('comments/kept')), 'the sent comment keeps its image');
  await page.getByTestId('comment-mode').click();
  results.commentDrafts = 'kept over Ctrl+Tab with image, leave asks naming the file, element gone then picked again, Cancel deletes the image';

  // Manual edit: a change typed, not applied, comes back with its file and
  // is applied there only.
  await write('draft.html', DRAFT);
  await frame.locator('#pick').waitFor();
  await pickTool(page, 'edit-mode');
  await frame.locator('#pick').click();
  await element.and(page.locator('[data-tag="p"]')).waitFor();
  await openView(panel, 'html');
  const typed = '<p id="pick" style="font-size:24px">Typed not applied</p>';
  await panel.getByTestId('manual-html').fill(typed);
  await away();
  await until(async () => (await panel.getByTestId('manual-html').count()) === 0
    || (await panel.getByTestId('manual-html').inputValue()) !== typed, 'other.html shows none of it');
  await back();
  await frame.locator('#pick').waitFor();
  await until(async () => (await panel.getByTestId('manual-html').inputValue()) === typed, 'the change came back');
  await saveEdit(panel);
  await until(async () => (await fileText('draft.html')).includes(typed), 'applied to draft.html');
  assert.equal(await fileText('other.html'), OTHER, 'other.html untouched');
  // A request held until the test lets it go (`release`); `hit` once sent.
  const held = async (match) => {
    let release;
    let seen;
    let passed;
    let first = true;
    const gate = new Promise((r) => { release = r; });
    const sent = new Promise((r) => { seen = r; });
    const through = new Promise((r) => { passed = r; });
    const hit = Promise.race([sent, sleep(10_000).then(() => { throw new Error(`no request matched ${match}`); })]);
    hit.catch(() => {});
    // The first request only; others go on.
    const handler = async (route) => {
      if (!first) return route.fallback();
      first = false;
      seen();
      await gate;
      await route.fallback();
      passed();
    };
    // On the context, as the route that blocks the network: the later one
    // runs first, and falls back to it.
    await context.route(match, handler);
    return { hit, release: async () => { release(); await through; await context.unroute(match, handler); } };
  };
  // An undo of draft.html that answers once other.html shows does not
  // reload other.html's frame.
  const restore = await held(/\/versions\/[^/]+\/restore$/);
  await page.getByTestId('manual-undo').click();
  await restore.hit;
  await row('other.html').click();
  await frame.locator('#other').waitFor();
  await frame.locator('body').evaluate(() => { window.__sameFrame = true; });
  await restore.release();
  await until(async () => !(await fileText('draft.html')).includes('Typed not applied'), 'the undo written to draft.html');
  await stays(() => frame.locator('body').evaluate(() => window.__sameFrame === true), 'other.html reloaded by the undo of draft.html');
  // A delete on draft.html that answers once other.html shows leaves
  // other.html's pick and its (empty) undo history alone.
  await row('draft.html').click();
  await frame.locator('#pick').click();
  await element.and(page.locator('[data-tag="p"]')).waitFor();
  const edit = await held(/\/source-edits$/);
  await page.getByTestId('manual-delete').click();
  await edit.hit;
  await row('other.html').click();
  await frame.locator('#other').click();
  await element.and(page.locator('[data-tag="p"]')).waitFor();
  await edit.release();
  await until(async () => !(await fileText('draft.html')).includes('id="pick"'), 'the delete written to draft.html');
  await stays(async () => (await element.count()) === 1, "other.html's pick cleared by draft.html's delete");
  assert.ok(await page.getByTestId('manual-undo').isDisabled(), "other.html offers to undo draft.html's delete");
  results.manualLate = 'an undo and a delete answering after a switch leave the file shown alone';
  await pickTool(page, 'edit-mode');

  // Comments on a deck: sent with the slide they were picked on, the box
  // shown over that slide only; within the deck and across decks.
  const DECK = (name) => `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:40px system-ui}.slide{display:none;width:100vw;height:100vh;padding:40px;box-sizing:border-box}
.slide.active{display:block}
</style></head><body>
<section class="slide active"><h1>${name} one</h1></section>
<section class="slide"><h1>${name} two</h1></section>
<section class="slide"><h1>${name} three</h1></section>
<script>
var i = 0, s = [].slice.call(document.querySelectorAll('.slide'));
function show(n) { i = Math.max(0, Math.min(s.length - 1, n)); s.forEach(function (e, k) { e.classList.toggle('active', k === i); }); }
addEventListener('keydown', function (e) {
  if (e.key === 'ArrowRight') show(i + 1);
  if (e.key === 'ArrowLeft') show(i - 1);
  if (e.key === 'Home') show(0);
  if (e.key === 'End') show(s.length - 1);
});
</script></body></html>`;
  await write('deck-a.html', DECK('A'));
  await write('deck-b.html', DECK('B'));
  const counter = page.getByTestId('deck-counter');
  const onSlide = async (heading, at) => {
    await until(async () => (await counter.textContent()) === at, `deck at ${at}`).catch(async (e) => {
      throw new Error(`${e.message}; counter ${await counter.count()} "${await counter.first().textContent({ timeout: 500 }).catch(() => '-')}", active tab ${await page.locator('.tab.active').first().textContent({ timeout: 500 }).catch(() => '-')}, shown ${await frame.locator('.slide.active h1').textContent({ timeout: 500 }).catch(() => '-')}, comment mode ${await page.getByTestId('comment-mode').getAttribute('aria-pressed').catch(() => '-')}`);
    });
    await frame.getByRole('heading', { name: heading }).waitFor();
  };
  await row('deck-b.html').click();
  await onSlide('B one', '1 / 3');
  await row('deck-a.html').click();
  await onSlide('A one', '1 / 3');
  await page.getByTestId('deck-next').click();
  await onSlide('A two', '2 / 3');
  await page.getByTestId('comment-mode').click();
  const pickTwo = async () => until(async () => {
    await frame.getByRole('heading', { name: 'A two' }).click({ timeout: 2000 });
    return (await page.getByTestId('comment-draft').count()) === 1;
  }, 'a draft on slide 2');
  await pickTwo();
  await page.getByTestId('comment-note').fill('On slide two');
  await page.getByTestId('deck-prev').click();
  await onSlide('A one', '1 / 3');
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  await page.getByTestId('deck-next').click();
  await onSlide('A two', '2 / 3');
  await page.getByTestId('comment-draft').waitFor();
  let posted = commentPosts.length;
  await page.getByTestId('comment-add').click();
  await until(async () => commentPosts.length === posted + 1, 'the slide 2 comment sent');
  assert.equal(commentPosts.at(-1).slideIndex, 1, 'within the deck: slide 2');
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  // Across decks: deck-a opens again on slide 1, the draft waits for 2.
  await pickTwo();
  await page.getByTestId('comment-note').fill('Across decks');
  await row('deck-b.html').click();
  await onSlide('B one', '1 / 3');
  // deck-b's slide is the one remembered now: deck-a opens on slide 1.
  await page.getByTestId('deck-next').click();
  await onSlide('B two', '2 / 3');
  await page.getByTestId('deck-prev').click();
  await onSlide('B one', '1 / 3');
  await row('deck-a.html').click();
  await onSlide('A one', '1 / 3');
  assert.equal(await page.getByTestId('comment-draft').count(), 0, 'the slide 2 draft over slide 1');
  await page.getByTestId('deck-next').click();
  await onSlide('A two', '2 / 3');
  await page.getByTestId('comment-draft').waitFor();
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'Across decks');
  // The agent rewrites the deck while the user types on slide 2: the reload
  // goes through slide 0, the box must not be built again (focus, IME).
  // Typed with the keyboard: `fill` focuses the box itself.
  await page.getByTestId('comment-note').click();
  await page.keyboard.press('End');
  await page.keyboard.type(' typed');
  await frame.locator('body').evaluate(() => { window.__beforeDeckRewrite = true; });
  await write('deck-a.html', DECK('A') + '\n<!-- rewritten by the agent -->\n');
  await until(async () => (await frame.locator('body').evaluate(() => !window.__beforeDeckRewrite).catch(() => false)), 'the deck reloaded');
  await onSlide('A two', '2 / 3');
  await page.keyboard.type(' on');
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'Across decks typed on', 'typing goes on over a deck reload on slide 2');
  posted = commentPosts.length;
  await page.getByTestId('comment-add').click();
  await until(async () => commentPosts.length === posted + 1, 'the comment across decks sent');
  assert.equal(commentPosts.at(-1).slideIndex, 1, 'across decks: slide 2');
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  results.deckDrafts = 'sent with the slide picked on; the box hides over another slide, within a deck and across decks; typing goes on over a reload on slide 2';

  // An element picked over slide 1 while a comment waits on slide 2: the
  // note does not move to it unseen; the box says where the draft is.
  const elsewhere = page.getByTestId('comment-elsewhere');
  await pickTwo();
  await page.getByTestId('comment-note').click();
  await page.keyboard.type('Hidden on two');
  await page.getByTestId('deck-prev').click();
  await onSlide('A one', '1 / 3');
  const pickOne = async () => until(async () => {
    await frame.getByRole('heading', { name: 'A one' }).click({ timeout: 2000 });
    return (await elsewhere.count()) === 1;
  }, 'the box over slide 1 says the draft is on slide 2');
  await pickOne();
  assert.equal(await page.getByTestId('comment-draft').count(), 0, 'the slide 2 draft over slide 1');
  assert.match(await elsewhere.textContent(), /slide 2/);
  await page.getByTestId('comment-elsewhere-go').click();
  await onSlide('A two', '2 / 3');
  await elsewhere.waitFor({ state: 'detached' });
  await page.getByTestId('comment-draft').waitFor();
  assert.match(await page.getByTestId('comment-draft').textContent(), /A two/, 'still on its element');
  await page.getByTestId('comment-note').click();
  await page.keyboard.press('End');
  await page.keyboard.type(' still');
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'Hidden on two still');
  // Go let the pick on slide 1 go: back there, no box says so again.
  await page.getByTestId('deck-prev').click();
  await onSlide('A one', '1 / 3');
  await stays(async () => (await elsewhere.count()) === 0, 'the pick let go by Go asks again on slide 1');
  // Given up for the element picked on slide 1: a new draft there, empty.
  await pickOne();
  // Over slide 3 neither the draft (slide 2) nor the pick (slide 1) shows.
  await page.getByTestId('deck-next').click();
  await onSlide('A two', '2 / 3');
  await page.getByTestId('deck-next').click();
  await onSlide('A three', '3 / 3');
  await stays(async () => (await elsewhere.count()) === 0 && (await page.getByTestId('comment-draft').count()) === 0, 'a box over slide 3');
  await page.getByTestId('deck-prev').click();
  await onSlide('A two', '2 / 3');
  await page.getByTestId('deck-prev').click();
  await onSlide('A one', '1 / 3');
  await elsewhere.waitFor();
  await page.getByTestId('comment-elsewhere-discard').click();
  await page.getByTestId('comment-draft').waitFor();
  assert.match(await page.getByTestId('comment-draft').textContent(), /A one/, 'on the element picked');
  assert.equal(await page.getByTestId('comment-note').inputValue(), '', 'the slide 2 note given up');
  await page.getByTestId('deck-next').click();
  await onSlide('A two', '2 / 3');
  assert.equal(await page.getByTestId('comment-draft').count(), 0, 'nothing left on slide 2');
  await page.getByTestId('deck-prev').click();
  await onSlide('A one', '1 / 3');
  await page.getByTestId('comment-note').click();
  await page.keyboard.type('On one');
  posted = commentPosts.length;
  await page.getByTestId('comment-add').click();
  await until(async () => commentPosts.length === posted + 1, 'the slide 1 comment sent');
  assert.deepEqual([commentPosts.at(-1).note, commentPosts.at(-1).slideIndex], ['On one', 0]);
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  results.deckPickElsewhere = 'a pick over another slide keeps the hidden draft, says where it is, goes back to it or gives it up';

  // A comment being sent: Cancel and Escape do not drop it or its image,
  // and the box shown again after a switch does not send it twice.
  await row('other.html').click();
  await frame.locator('#other').waitFor();
  await until(async () => {
    await frame.locator('#other').click({ timeout: 2000 });
    return (await page.getByTestId('comment-draft').count()) === 1;
  }, 'a draft on other.html');
  await page.getByTestId('comment-note').fill('Sent once');
  await page.getByTestId('comment-image-input').setInputFiles({ name: 'sending.png', mimeType: 'image/png', buffer: PNG });
  await page.getByTestId('draft-image').waitFor();
  const sendingImage = (await files()).find((f) => f.startsWith('comments/sending'));
  const post = await held(/\/conversations\/[^/]+\/comments$/);
  posted = commentPosts.length;
  await page.getByTestId('comment-add').click();
  await post.hit;
  assert.ok(await page.getByTestId('comment-cancel').isDisabled(), 'Cancel while it is sent');
  await page.getByTestId('comment-note').press('Escape');
  assert.equal(await page.getByTestId('comment-draft').count(), 1, 'Escape dropped a comment being sent');
  await row('deck-b.html').click();
  await onSlide('B one', '1 / 3');
  await row('other.html').click();
  await frame.locator('#other').waitFor();
  await page.getByTestId('comment-draft').waitFor();
  assert.ok(await page.getByTestId('comment-add').isDisabled(), 'Add again while it is sent');
  // Words typed while it is sent are not dropped when it lands.
  await page.getByTestId('comment-note').click();
  await page.keyboard.press('End');
  await page.keyboard.type(', and more');
  await post.release();
  await until(async () => commentPosts.length === posted + 1, 'the comment sent');
  await until(async () => !(await page.getByTestId('comment-add').isDisabled()), 'the draft is not sent any more');
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'Sent once, and more', 'words typed while it was sent');
  assert.equal(commentPosts.at(-1).note, 'Sent once', 'sent as it was');
  assert.equal(await page.getByTestId('draft-image').count(), 0, 'the image went with the comment');
  await page.getByTestId('comment-cancel').click();
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  assert.equal(commentPosts.length, posted + 1, 'sent once');
  assert.ok((await files()).includes(sendingImage), 'the image of the comment sent is kept');

  // An image still uploading: Add (and Enter) wait for it, so it is not
  // left out of the comment and its file orphaned.
  const pickOther = async () => until(async () => {
    await frame.locator('#other').click({ timeout: 2000 });
    return (await page.getByTestId('comment-draft').count()) === 1;
  }, 'a draft on other.html again');
  // Cancelled while it uploads, then picked again: the image is not the
  // new draft's, and its file goes.
  await pickOther();
  const upCancelled = await held(/\/upload$/);
  await page.getByTestId('comment-image-input').setInputFiles({ name: 'dropped.png', mimeType: 'image/png', buffer: PNG });
  await upCancelled.hit;
  await page.getByTestId('comment-cancel').click();
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  await pickOther();
  await upCancelled.release();
  await until(async () => !(await files()).some((f) => f.startsWith('comments/dropped')), 'the image of the draft cancelled deleted');
  await stays(async () => (await page.getByTestId('draft-image').count()) === 0, 'the image of the draft cancelled in the new one');
  assert.equal(await page.getByTestId('comment-uploading').count(), 0, 'the new draft waits for the image of the cancelled one');
  await page.getByTestId('comment-note').click();
  await page.keyboard.type('With a late image');
  const up = await held(/\/upload$/);
  await page.getByTestId('comment-image-input').setInputFiles({ name: 'late.png', mimeType: 'image/png', buffer: PNG });
  await up.hit;
  await page.getByTestId('comment-uploading').waitFor();
  assert.ok(await page.getByTestId('comment-add').isDisabled(), 'Add while the image uploads');
  posted = commentPosts.length;
  await page.getByTestId('comment-note').press('Enter');
  // Away and back: the box built again still waits for the image.
  await row('deck-b.html').click();
  await onSlide('B one', '1 / 3');
  await row('other.html').click();
  await frame.locator('#other').waitFor();
  await page.getByTestId('comment-draft').waitFor();
  assert.ok(await page.getByTestId('comment-add').isDisabled(), 'Add while the image uploads, box shown again');
  assert.equal(commentPosts.length, posted, 'Enter sent it without the image');
  await up.release();
  await page.getByTestId('draft-image').waitFor();
  await page.getByTestId('comment-uploading').waitFor({ state: 'detached' });
  const lateImage = (await files()).find((f) => f.startsWith('comments/late'));
  assert.ok(lateImage, 'the image uploaded');
  await page.getByTestId('comment-add').click();
  await until(async () => commentPosts.length === posted + 1, 'the comment with the late image sent');
  assert.deepEqual(commentPosts.at(-1).attachments.map((a) => a.path ?? a), [lateImage], 'sent with its image');
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  await page.getByTestId('comment-mode').click();
  results.commentSending = 'Cancel off, Escape kept, no second send after a switch, image kept; Add waits for an image uploading';

  // A deck keeps the slide shown over a manual save: an image uploaded
  // (the edit panel), a text typed in place and a version restored
  // each write the file and reload the preview; it stays on slide 4. The
  // deck speaks the deck protocol itself, as the agent's deck framework
  // (DECK_FRAMEWORK_DIRECTIVE.md) does: its script posts slide 0 as it
  // runs, before the bridge says `od:deck-ready`.
  const DECK5 = `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:40px system-ui}.slide{display:none;width:100vw;height:100vh;padding:40px;box-sizing:border-box}
.slide.active{display:block}
</style></head><body>
${[1, 2, 3, 4, 5].map((n) => `<section class="slide${n === 1 ? ' active' : ''}"><h1>Five ${n}</h1>${n === 4 ? '<img src="logo.png" alt="Logo" width="80" height="80">' : ''}<p class="page-n">0${n} / 05</p></section>`).join('\n')}
<script>
var i = 0, s = [].slice.call(document.querySelectorAll('.slide'));
function paint() {
  s.forEach(function (e, k) { e.classList.toggle('active', k === i); });
  parent.postMessage({ type: 'od:slide-state', protocolVersion: 1, active: i, count: s.length }, '*');
}
function show(n) { i = Math.max(0, Math.min(s.length - 1, n)); paint(); }
addEventListener('message', function (e) {
  var d = e.data;
  if (d && d.type === 'od:slide' && d.action === 'go') show(d.index);
});
addEventListener('keydown', function (e) {
  if (e.target && e.target.isContentEditable) return;
  if (e.key === 'ArrowRight') show(i + 1);
  if (e.key === 'ArrowLeft') show(i - 1);
  if (e.key === 'Home') show(0);
  if (e.key === 'End') show(s.length - 1);
});
parent.postMessage({ type: 'od:deck-ready', protocolVersion: 1, capabilities: ['absolute-navigation', 'state-events'] }, '*');
paint();
</script></body></html>`;
  await write('five.html', DECK5);
  await row('five.html').click();
  await onSlide('Five 1', '1 / 5');
  await page.getByTestId('deck-thumb').nth(3).click();
  await onSlide('Five 4', '4 / 5');
  const reloaded = async (label) => {
    await until(async () => (await frame.locator('body').evaluate(() => !window.__beforeSave).catch(() => false)), `${label}: the deck reloaded`);
  };
  // The counter's text at every frame from the save on: a "1 / 5" shown for
  // 10-25 ms during a reload is too short for polling to catch.
  const watchCounter = () => page.evaluate(() => {
    const run = (window.__counterRun || 0) + 1;
    window.__counterRun = run;
    window.__counterLog = [];
    let last;
    const tick = () => {
      if (window.__counterRun !== run) return;
      const text = document.querySelector('[data-testid=deck-counter]')?.textContent ?? 'ABSENT';
      if (text !== last) window.__counterLog.push(`${Math.round(performance.now())}:${text}`);
      last = text;
      requestAnimationFrame(tick);
    };
    tick();
    // A reload over within one frame: the counter gone between two ticks.
    const gone = new MutationObserver(() => {
      if (window.__counterRun !== run) return gone.disconnect();
      if (last !== 'ABSENT' && !document.querySelector('[data-testid=deck-counter]')) {
        last = 'ABSENT';
        window.__counterLog.push(`${Math.round(performance.now())}:ABSENT`);
      }
    });
    gone.observe(document.body, { childList: true, subtree: true });
  });
  const keeps = async (label) => {
    await onSlide('Five 4', '4 / 5');
    // A late reload (the watcher's, after the save's own) must not move it either.
    await stays(async () => (await counter.textContent()) === '4 / 5', `${label}: still on slide 4`);
    await frame.getByRole('heading', { name: 'Five 4' }).waitFor();
    const seen = await page.evaluate(() => { window.__counterRun += 1; return window.__counterLog; });
    assert.ok(seen.some((e) => e.endsWith(':ABSENT')), `${label}: the counter watched over a reload: ${seen}`);
    assert.deepEqual(seen.filter((e) => !/:(4 \/ 5|ABSENT)$/.test(e)), [], `${label}: no other slide shown on the way: ${seen}`);
  };
  // Upload an image in Manual edit.
  await pickTool(page, 'edit-mode');
  await frame.locator('.slide.active img').click();
  await element.and(page.locator('[data-tag="img"]')).waitFor();
  await frame.locator('body').evaluate(() => { window.__beforeSave = true; });
  await watchCounter();
  await panel.getByTestId('manual-image-input').setInputFiles({ name: 'slide-four.png', mimeType: 'image/png', buffer: PNG });
  await until(async () => (await fileText('five.html')).includes('src="assets/slide-four.png"'), 'deck image swapped');
  await reloaded('upload');
  await keeps('upload');
  await pickTool(page, 'edit-mode');
  // A text typed in place.
  await pickTool(page, 'edit-mode');
  await frame.locator('body').evaluate(() => { window.__beforeSave = true; });
  await watchCounter();
  await frame.getByRole('heading', { name: 'Five 4' }).dblclick();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.type('Five 4 edited');
  await page.keyboard.press('Enter');
  await until(async () => (await fileText('five.html')).includes('Five 4 edited'), 'deck text saved');
  await reloaded('text edit');
  await keeps('text edit');
  await pickTool(page, 'edit-mode');
  // Restore the first version (the deck as written).
  await toggleHistory(page);
  await page.locator('[data-testid="version"][data-version="1"]').waitFor();
  await frame.locator('body').evaluate(() => { window.__beforeSave = true; });
  await watchCounter();
  await page.locator('[data-testid="version"][data-version="1"]').getByTestId('version-restore').click();
  await until(async () => !(await fileText('five.html')).includes('Five 4 edited'), 'deck restored');
  await reloaded('restore');
  await keeps('restore');
  await toggleHistory(page);
  // The presenter opens on the slide shown too, not on the deck's first paint.
  const presenting = page.waitForEvent('popup');
  await page.getByTestId('deck-present-menu').click();
  await page.getByTestId('present-presenter').click();
  const presenter = await presenting;
  const pCounter = presenter.getByTestId('presenter-counter');
  await until(async () => (await pCounter.textContent()) === '4 / 5', 'presenter on slide 4');
  await stays(async () => (await pCounter.textContent()) === '4 / 5', 'presenter still on slide 4');
  await presenter.close();
  await page.keyboard.press('Escape');
  await until(async () => !(await page.getByTestId('preview-pane').getAttribute('class')).includes('presenting'), 'the Studio leaves presenting');
  results.deckKeepsSlide = 'image upload, text edit, restore: still on slide 4; the presenter opens on it';

  // History says what each manual version changed and on which slide; a
  // restore names the version it came from, and the banner the version the
  // restore wrote.
  await toggleHistory(page);
  const versionNotes = page.getByTestId('version-note');
  await until(async () => (await versionNotes.allTextContents()).includes('Restore v1'), 'the restore names v1');
  const noteTexts = await versionNotes.allTextContents();
  assert.ok(noteTexts.includes('Image → slide-four.png · slide 4'), `the image version: ${noteTexts}`);
  assert.ok(noteTexts.includes('Text · slide 4'), `the text version: ${noteTexts}`);
  const newest = page.getByTestId('version').first();
  assert.equal(await newest.getByTestId('version-note').textContent(), 'Restore v1');
  const newestN = await newest.getAttribute('data-version');
  await until(async () => (await page.getByTestId('tool-status').textContent()).includes(`Saved to five.html as v${newestN}`), `the banner names v${newestN}`);
  await toggleHistory(page);
  results.versionLabels = `image and text versions name the change and slide; restore says "Restore v1", banner v${newestN}`;

  // Slides move without the agent: slide 4 dragged onto place 2 is one
  // manual version "Move slide 4 → 2", the preview shows it at place 2, and
  // the page numbers it still reads ("04 / 05") are pointed out, not changed.
  const deckOrder = async () => [...(await fileText('five.html')).matchAll(/<h1>(Five \d)<\/h1>/g)].map((m) => m[1]);
  const orderIs = (want, label) => until(async () => JSON.stringify(await deckOrder()) === JSON.stringify(want), label);
  const versionCount = async () => (await api('/files/five.html/versions')).versions.length;
  const deckThumbs = page.getByTestId('deck-thumb');
  const movable = () => until(async () => (await deckThumbs.nth(0).getAttribute('draggable')) === 'true', 'the slides can be moved');
  await orderIs(['Five 1', 'Five 2', 'Five 3', 'Five 4', 'Five 5'], 'the deck as written');
  await onSlide('Five 4', '4 / 5');
  await movable();
  const versionsBefore = await versionCount();
  const runsBefore = runBodies.length;
  await deckThumbs.nth(3).dragTo(deckThumbs.nth(1));
  await orderIs(['Five 1', 'Five 4', 'Five 2', 'Five 3', 'Five 5'], 'slide 4 moved to place 2');
  await onSlide('Five 4', '2 / 5');
  await stays(async () => (await counter.textContent()) === '2 / 5', 'still on the slide moved');
  assert.equal(await versionCount(), versionsBefore + 1, 'one version for the move');
  // A warning beside "Saved to …" (an info line), not an error toast.
  await page.getByTestId('tool-status').filter({ hasText: 'Page numbers inside the slides may now be wrong.' }).waitFor();
  assert.equal(await page.getByTestId('notice').count(), 0, 'no error toast for the warning');
  assert.ok((await fileText('five.html')).includes('<h1>Five 4</h1><img src="logo.png" alt="Logo" width="80" height="80"><p class="page-n">04 / 05</p>'), 'the numbers left as they were');
  await toggleHistory(page);
  await until(async () => (await page.getByTestId('version').first().getByTestId('version-note').textContent().catch(() => '')) === 'Move slide 4 → 2', 'History: Move slide 4 → 2');
  await toggleHistory(page);
  // The menu, by keyboard: Shift+F10 on a thumbnail opens it on its first
  // item; Esc closes it and gives the focus back; Move up moves the slide.
  await movable();
  await deckThumbs.nth(4).focus();
  await page.keyboard.press('Shift+F10');
  const thumbMenu = page.getByTestId('thumb-menu');
  await thumbMenu.waitFor();
  // Beside the thumbnail, as wide as its items: not across the window.
  const menuBox = await thumbMenu.boundingBox();
  assert.ok(menuBox.width < 320, `the menu is ${menuBox.width} px wide`);
  assert.ok(await page.getByTestId('thumb-move-down').isDisabled(), 'the last slide has no place below');
  await until(async () => (await page.evaluate(() => document.activeElement?.dataset.testid)) === 'thumb-move-up', 'the menu takes the focus');
  await page.keyboard.press('Escape');
  await thumbMenu.waitFor({ state: 'detached' });
  await until(async () => deckThumbs.nth(4).evaluate((el) => el === document.activeElement), 'the focus back on the thumbnail');
  await page.keyboard.press('Shift+F10');
  await thumbMenu.waitFor();
  await until(async () => (await page.evaluate(() => document.activeElement?.dataset.testid)) === 'thumb-move-up', 'the menu takes the focus again');
  await page.keyboard.press('Enter');
  await orderIs(['Five 1', 'Five 4', 'Five 2', 'Five 5', 'Five 3'], 'slide 5 moved up');
  await onSlide('Five 5', '4 / 5');
  // The focus comes back to the thumbnail moved, at its new place, and
  // stays there over the reloads; its menu opens again from the keyboard.
  const thumbFocused = (n) => deckThumbs.nth(n).evaluate((el) => el === document.activeElement).catch(() => false);
  await until(() => thumbFocused(3), 'the focus on the thumbnail moved');
  await stays(() => thumbFocused(3), 'the focus stays on the thumbnail moved');
  await page.keyboard.press('Shift+F10');
  await thumbMenu.waitFor();
  await until(async () => (await page.evaluate(() => document.activeElement?.dataset.testid)) === 'thumb-move-up', 'the menu opens again');
  // Arrow keys go from item to item.
  await page.keyboard.press('ArrowDown');
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'thumb-move-down', 'ArrowDown: Move down');
  await page.keyboard.press('ArrowUp');
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'thumb-move-up', 'ArrowUp: Move up');
  await page.keyboard.press('Escape');
  await thumbMenu.waitFor({ state: 'detached' });
  // A right click opens it too.
  await movable();
  await deckThumbs.nth(0).click({ button: 'right' });
  await thumbMenu.waitFor();
  assert.ok(await page.getByTestId('thumb-move-up').isDisabled(), 'the first slide has no place above');
  await page.getByTestId('thumb-move-down').click();
  await orderIs(['Five 4', 'Five 1', 'Five 2', 'Five 5', 'Five 3'], 'slide 1 moved down');
  await onSlide('Five 1', '2 / 5');
  assert.equal(runBodies.length, runsBefore, 'no agent turn for a move');
  results.deckReorder = 'drag 4 → 2: order 1-4-2-3-5, one version "Move slide 4 → 2", on slide 2, numbers flagged; menu by Shift+F10, Esc, right click; no agent';

  // A draft keeps the page it was picked on: picked on slide 2 of a page
  // where slide "Six 4" stands second, then that page's version before is
  // restored. The element at its place reads the same ("Acme", on every
  // slide), so the box still shows; sent, the daemon puts the comment on
  // "Six 4" where it is now (place 4), not on what is second now.
  const SIX = (order) => DECK5
    .replace(/<section[\s\S]*<\/section>\n/, `${order.map((n) => `<section class="slide"><h1>Six ${n}</h1><p class="foot">Acme</p></section>`).join('\n')}\n`);
  const sixOrder = async () => [...(await fileText('six.html')).matchAll(/<h1>(Six \d)<\/h1>/g)].map((m) => m[1]);
  const sixIs = (want, label) => until(async () => JSON.stringify(await sixOrder()) === JSON.stringify(want), label);
  const recordVersion = (name) => fetch(`${BASE}/api/projects/${pid}/files/${name}/versions`, json({ source: 'ai' }));
  await write('six.html', SIX([1, 2, 3, 4, 5]));
  await recordVersion('six.html');
  const sixVersions = async () => (await api('/files/six.html/versions')).versions;
  const firstSix = (await sixVersions()).at(-1).version;
  await write('six.html', SIX([1, 4, 2, 3, 5]));
  await recordVersion('six.html');
  await row('six.html').click();
  await onSlide('Six 1', '1 / 5');
  await page.getByTestId('deck-next').click();
  await onSlide('Six 4', '2 / 5');
  const shownTag = (await api('/slides/six.html')).tag;
  await page.getByTestId('comment-mode').click();
  await until(async () => {
    await frame.locator('.slide.active .foot').click({ timeout: 2000 });
    return (await page.getByTestId('comment-draft').count()) === 1;
  }, 'a draft on the footer of Six 4');
  await page.getByTestId('comment-note').fill('Footer of six 4');
  await toggleHistory(page);
  await page.locator(`[data-testid="version"][data-version="${firstSix}"]`).getByTestId('version-restore').click();
  await sixIs(['Six 1', 'Six 2', 'Six 3', 'Six 4', 'Six 5'], 'the page before restored');
  await toggleHistory(page);
  await onSlide('Six 2', '2 / 5');
  await page.getByTestId('comment-draft').waitFor();
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'Footer of six 4', 'the draft kept over the restore');
  posted = commentPosts.length;
  const made = page.waitForResponse((r) => r.request().method() === 'POST' && /\/conversations\/[^/]+\/comments$/.test(new URL(r.url()).pathname));
  await page.getByTestId('comment-add').click();
  const madeComment = (await (await made).json()).comment;
  assert.equal(commentPosts.at(-1).pageTag, shownTag, 'sent with the page it was picked on');
  assert.equal(madeComment.slideIndex, 3, `on Six 4, now at place 4: ${JSON.stringify(madeComment)}`);
  assert.match(madeComment.selector, /section:nth-of-type\(4\)/, 'its selector on Six 4');
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  results.deckDraftPage = 'a draft picked on Six 4 (place 2), the page before restored, sent: lands on place 4';

  // The agent writes the page itself (no daemon route) with Six 4 first:
  // the pin goes to Six 4 while the turn still goes, not when it ends.
  const pin = page.getByTestId('comment-pin').and(page.locator('[title="Footer of six 4"]'));
  await page.getByTestId('deck-next').click();
  await page.getByTestId('deck-next').click();
  await onSlide('Six 4', '4 / 5');
  await pin.waitFor();
  // Kept out of the turn (open): one sent with it applies, with no pin.
  await pickTool(page, 'comments-tab');
  const sixItem = page.getByTestId('comment-item').filter({ hasText: 'Footer of six 4' });
  await sixItem.getByTestId('comment-send-toggle').click();
  await until(async () => (await sixItem.getAttribute('data-status')) === 'open', 'the comment kept out of the turn');
  await pickTool(page, 'comments-tab');
  await pin.waitFor();
  await write('reorder-next.html', SIX([4, 1, 2, 3, 5]));
  if (await page.getByTestId('comment-mode').getAttribute('aria-pressed') === 'true') await page.getByTestId('comment-mode').click();
  await page.getByTestId('composer').fill('reorder:six.html');
  await page.getByTestId('composer').press('Enter');
  await sixIs(['Six 4', 'Six 1', 'Six 2', 'Six 3', 'Six 5'], 'the agent moved Six 4 first');
  await page.getByText('Reordered six.html.').waitFor();
  await page.getByTestId('deck-thumb').nth(0).click();
  await onSlide('Six 4', '1 / 5');
  await until(() => pin.isVisible(), 'the pin on Six 4, first now, while the turn goes');
  assert.equal(await page.getByText('Reorder turn over.').count(), 0, 'the turn still goes');
  await write('reorder-go', 'go');
  await page.getByText('Reorder turn over.').waitFor();
  await page.getByTestId('deck-thumb').nth(3).click();
  await onSlide('Six 3', '4 / 5');
  await stays(async () => (await pin.count()) === 0, 'no pin on Six 3 once the turn ended');
  results.deckPinFollowsAgent = 'the agent writes Six 4 first itself: its pin on slide 1 before the turn ends';
  // The same over loads held on their way, in the desktop's engine too.
  results.deckPins = await deckPins({ browser, BASE, prepare: (c) => c.addInitScript(filesOpen) });
  const wk = await webkit.launch();
  try {
    await deckPins({ browser: wk, BASE, prepare: (c) => c.addInitScript(filesOpen) });
  } finally {
    await wk.close();
  }
  results.deckPins += ' (Chromium and WebKit)';

  // A draft picked on a page, that page's version before restored, then a
  // slide moved: the move reads the page on disk, where the draft's place
  // (slide 2, its footer) is the footer of another slide. It is not sent
  // with the move, and keeps its page: sent, it still lands on Six 4.
  const sevenOrder = async () => [...(await fileText('seven.html')).matchAll(/<h1>(Six \d)<\/h1>/g)].map((m) => m[1]);
  await write('seven.html', SIX([1, 2, 3, 4, 5]));
  await recordVersion('seven.html');
  const firstSeven = (await api('/files/seven.html/versions')).versions.at(-1).version;
  await write('seven.html', SIX([1, 4, 2, 3, 5]));
  await recordVersion('seven.html');
  await row('seven.html').click();
  await onSlide('Six 1', '1 / 5');
  await page.getByTestId('deck-next').click();
  await onSlide('Six 4', '2 / 5');
  const sevenTag = (await api('/slides/seven.html')).tag;
  if (await page.getByTestId('comment-mode').getAttribute('aria-pressed') !== 'true') await page.getByTestId('comment-mode').click();
  await until(async () => {
    await frame.locator('.slide.active .foot').click({ timeout: 2000 });
    return (await page.getByTestId('comment-draft').count()) === 1;
  }, 'a draft on the footer of Six 4');
  await page.getByTestId('comment-note').fill('Footer of seven 4');
  await toggleHistory(page);
  await page.locator(`[data-testid="version"][data-version="${firstSeven}"]`).getByTestId('version-restore').click();
  await until(async () => JSON.stringify(await sevenOrder()) === JSON.stringify(['Six 1', 'Six 2', 'Six 3', 'Six 4', 'Six 5']), 'the page before restored');
  await toggleHistory(page);
  await onSlide('Six 2', '2 / 5');
  await page.getByTestId('comment-draft').waitFor();
  await movable();
  await deckThumbs.nth(0).focus();
  await page.keyboard.press('Shift+F10');
  await page.getByTestId('thumb-menu').waitFor();
  const sevenMove = page.waitForResponse((r) => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith('/slides/move'));
  await page.getByTestId('thumb-move-down').click();
  const sevenMoved = await sevenMove;
  assert.equal(sevenMoved.status(), 200, 'the move landed');
  assert.deepEqual(sevenMoved.request().postDataJSON().anchors ?? [], [], 'the draft of the page before not moved with the slides');
  await until(async () => JSON.stringify(await sevenOrder()) === JSON.stringify(['Six 2', 'Six 1', 'Six 3', 'Six 4', 'Six 5']), 'slide 1 moved down');
  await onSlide('Six 1', '2 / 5');
  await page.getByTestId('comment-draft').waitFor();
  const sevenMade = page.waitForResponse((r) => r.request().method() === 'POST' && /\/conversations\/[^/]+\/comments$/.test(new URL(r.url()).pathname));
  await page.getByTestId('comment-add').click();
  const sevenComment = (await (await sevenMade).json()).comment;
  assert.equal(commentPosts.at(-1).pageTag, sevenTag, 'sent with the page it was picked on');
  assert.equal(sevenComment.slideIndex, 3, `on Six 4, now at place 4: ${JSON.stringify(sevenComment)}`);
  assert.match(sevenComment.selector, /section:nth-of-type\(4\)/, 'its selector on Six 4');
  await page.getByTestId('comment-draft').waitFor({ state: 'detached' });
  await page.getByTestId('comment-mode').click();
  results.deckDraftPageMove = 'a draft picked on Six 4 (place 2), the page before restored, slide 1 moved down, sent: lands on Six 4 (place 4)';
  // The page written meanwhile (an agent's write) reads the comments
  // again; that read answers after a Detach, with the comment still
  // attached: it must not put it back (it would go with the next message).
  await pickTool(page, 'comments-tab');
  const sevenItem = page.getByTestId('comment-item').filter({ hasText: 'Footer of seven 4' });
  await until(async () => (await sevenItem.getAttribute('data-status')) === 'attached', 'sent with the next message');
  // Each read reaches the daemon now; its answer reaches the page later.
  let holding = true;
  const heldReads = [];
  const holdRead = (route) => {
    if (route.request().method() !== 'GET' || !holding) return route.fallback();
    heldReads.push(route.fetch().then((response) => () => route.fulfill({ response })));
  };
  const answerReads = async () => { for (const held of heldReads.splice(0)) await (await held)(); };
  await page.route('**/conversations/*/comments', holdRead);
  // The same bytes again: the watcher tells the page, the slides stay.
  await write('seven.html', await fileText('seven.html'));
  await until(async () => heldReads.length > 0, 'the comments read again after the write');
  // The Detach waits on its way to the daemon, so the read answers first.
  let sendPatch;
  const patchHeld = new Promise((resolve) => { sendPatch = resolve; });
  const holdPatch = async (route) => {
    if (route.request().method() !== 'PATCH') return route.fallback();
    await patchHeld;
    return route.fallback();
  };
  await page.route('**/conversations/*/comments/*', holdPatch);
  const detached = page.waitForResponse((r) => r.request().method() === 'PATCH' && /\/comments\/[^/]+$/.test(new URL(r.url()).pathname));
  await sevenItem.getByTestId('comment-send-toggle').click();
  await until(async () => (await sevenItem.getAttribute('data-status')) === 'open', 'kept out at once');
  await answerReads();
  await stays(async () => (await sevenItem.getAttribute('data-status')) === 'open', 'a read from before the change does not attach it again');
  sendPatch();
  assert.equal((await detached).status(), 200, 'kept out, as stored');
  holding = false;
  await answerReads();
  await until(async () => (await sevenItem.getAttribute('data-status')) === 'open', 'the comment kept out of the turn');
  await stays(async () => (await sevenItem.getAttribute('data-status')) === 'open', 'the list read after the change keeps it out');
  await answerReads();
  await page.unroute('**/conversations/*/comments/*', holdPatch);
  await page.unroute('**/conversations/*/comments', holdRead);
  results.commentReadAcrossChange = 'a read the page write set off answers after Detach: the comment stays out of the turn';
  // The Detach that landed ended its write: a change the daemon makes
  // after it (a status set from outside, then the page written) shows.
  const sevenUrl = `${(await sevenMade).url()}/${encodeURIComponent(sevenComment.id)}`;
  const outside = await fetch(sevenUrl, { method: 'PATCH', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ status: 'attached' }) });
  assert.equal(outside.status, 200, 'set from outside');
  await write('seven.html', await fileText('seven.html'));
  await until(async () => (await sevenItem.getAttribute('data-status')) === 'attached', 'a change after the Detach shows');
  results.commentReadAcrossChange += '; a change after it shows';
  await pickTool(page, 'comments-tab');

  // The Comments tab again, as the steps below expect it.
  await pickTool(page, 'comments-tab');
  results.manualDrafts = 'kept over Ctrl+Tab, applied to its own file';

  // 4b. Reload guard: a page that loads itself under a fresh edit-key id
  // each time gets no key for it (only the host's loads do), so its loads
  // chain and the bridge stops it.
  await write('mint.html', `<!doctype html><html><body><p>again</p><script>
location.search = '?bridge=1&key=minted-' + Date.now() + '-' + Math.random().toString(36).slice(2);
</script></body></html>`);
  await row('mint.html').click();
  await frame.getByText('Preview stopped: the page kept reloading itself.').waitFor({ timeout: 15_000 });
  results.mintedKeyLoop = 'stopped';

  // 4c. QA-054: in the desktop app a `target="_blank"` web link in the
  // design opens in the system browser. The shell refuses the frame's own
  // navigation, so the bridge tells the host, which asks the shell
  // (`open_link`). Only a real click the page left alone, and only web
  // links. The shell's IPC is a stub here; a context of its own blocks the
  // popups Chromium opens without counting them as the design's requests.
  await write('links.html', `<!doctype html><html><body style="font:18px system-ui">
<p><a id="out" href="https://example.com/p1" target="_blank" rel="noopener">Out</a></p>
<p><a id="kept" href="https://example.com/kept" target="_blank">Kept by the page</a></p>
<p><a id="same" href="https://example.com/same">Same frame</a></p>
<p><a id="mail" href="mailto:a@example.com" target="_blank">Mail</a></p>
<p><a id="late" href="https://example.com/late" target="_blank">Cancelled on window</a></p>
<p><a id="plain" href="https://example.com/plain">Plain web link</a></p>
<p><button id="wo" type="button">window.open on click</button></p>
<p><button id="wo20" type="button">20 window.open on click</button></p>
<p><input id="keys" aria-label="keys"></p>
<p><button id="gesture" type="button">window.open on pointerup, mouseup and click</button></p>
<p><button id="enter" type="button">window.open on keydown and keyup</button></p>
<p><button id="pick" type="button">window.open on pointerup and mouseup</button></p>
<p><a id="both" href="https://example.com/both-link" target="_blank">_blank link with window.open on pointerup</a></p>
<p><button id="nonweb" type="button">about:blank and mailto on pointerup, a web address on click</button></p>
<p id="idle">Opens nothing</p>
<p><input id="quiet" aria-label="opens nothing"></p>
<p><input id="letgo" aria-label="window.open on keyup"></p>
<p><button id="kup" type="button">window.open on keyup</button></p>
<p><a id="track" href="https://example.com/track-link" target="_blank">_blank link the page opens itself</a></p>
<p><a id="openfirst" href="https://example.com/of-link" target="_blank">_blank link the page opens itself, then cancels</a></p>
<p><button id="blankthen" type="button">window.open of about:blank, then a web address, on click</button></p>
<p><input id="tabback" aria-label="window.open on keyup, last in the page"></p>
<script>
document.getElementById('wo').addEventListener('click', () => window.open('https://example.com/w-click'));
// A held key opens one tab, not one per repeat.
let k = 0;
document.getElementById('keys').addEventListener('keydown', () => window.open('https://example.com/key-' + k++));
// One real click opens one tab, however many window.open it runs.
// One press opens one tab, however many of its events open one.
for (const t of ['pointerup', 'mouseup', 'click']) document.getElementById('gesture').addEventListener(t, () => window.open('https://example.com/g-' + t));
for (const t of ['keydown', 'keyup']) document.getElementById('enter').addEventListener(t, () => window.open('https://example.com/e-' + t));
for (const t of ['pointerup', 'mouseup']) document.getElementById('pick').addEventListener(t, () => window.open('https://example.com/pick-' + t));
document.getElementById('both').addEventListener('pointerup', () => window.open('https://example.com/both-open'));
document.getElementById('nonweb').addEventListener('pointerup', () => { window.open('about:blank'); window.open('mailto:a@example.com'); });
document.getElementById('nonweb').addEventListener('click', () => window.open('https://example.com/nonweb-click'));
document.getElementById('letgo').addEventListener('keyup', () => window.open('https://example.com/letgo'));
document.getElementById('kup').addEventListener('keyup', () => window.open('https://example.com/kup'));
// Added after the bridge's own window listener: cancels the link and opens
// it itself, as an outbound-link tracker does.
window.addEventListener('click', (e) => { if (e.target.id === 'track') { e.preventDefault(); window.open('https://example.com/track-redirect'); } });
window.addEventListener('click', (e) => { if (e.target.id === 'openfirst') { window.open('https://example.com/of-open'); e.preventDefault(); } });
document.getElementById('blankthen').addEventListener('click', () => { window.open('about:blank'); window.open('https://example.com/blankthen'); });
document.getElementById('tabback').addEventListener('keyup', () => window.open('https://example.com/tabback'));
document.getElementById('wo20').addEventListener('click', () => { for (let i = 0; i < 20; i++) window.open('https://example.com/many-' + i); });
// Added after the bridge's own window listener: runs after it.
window.addEventListener('click', (e) => { if (e.target.id === 'late') e.preventDefault(); });
document.getElementById('kept').addEventListener('click', (e) => e.preventDefault());
document.getElementById('same').addEventListener('click', (e) => e.preventDefault());
document.getElementById('mail').addEventListener('click', (e) => e.preventDefault());
</script></body></html>`);
  const deskContext = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await deskContext.addInitScript(filesOpen);
  await deskContext.route('**/*', (route) => {
    const url = new URL(route.request().url());
    return url.hostname === '127.0.0.1' || ['data:', 'blob:', 'about:'].includes(url.protocol) ? route.continue() : route.abort();
  });
  const desk = await deskContext.newPage();
  desk.on('popup', (p) => p.close().catch(() => {}));
  deskContext.on('page', (p) => { if (p !== desk) p.close().catch(() => {}); });
  await desk.addInitScript(() => {
    if (window.top !== window) return;
    window.__shellCalls = [];
    // The close guard's words: `set_unsaved true`, `close_answer go`.
    window.__closeCalls = [];
    window.__TAURI_INTERNALS__ = {
      invoke: async (cmd, args = {}) => {
        window.__shellCalls.push(args && args.url ? `${cmd} ${args.url}` : cmd);
        if (cmd === 'set_unsaved') window.__closeCalls.push(`${cmd} ${args.unsaved}`);
        if (cmd === 'close_answer') window.__closeCalls.push(`${cmd} ${args.answer}`);
        return null;
      },
    };
  });
  // QA-061: popups no one asked for, on load and every 200 ms after, with
  // a made-up "user's click" in window.event (it is replaceable).
  await write('popups.html', `<!doctype html><html><body><p id="ready">Popups</p><script>
const fake = () => { window.event = { isTrusted: true, type: 'click' }; };
let n = 0;
fake();
window.open('https://example.com/w-load');
const loop = setInterval(() => { fake(); window.open('https://example.com/loop-' + ++n); if (n >= 8) { clearInterval(loop); window.__done = true; } }, 200);
</script></body></html>`);
  await desk.goto(`${BASE}/projects/${pid}`);
  await desk.locator('[data-testid="file-row"][data-path="popups.html"]').click();
  const popups = desk.frameLocator('iframe[data-testid="preview"]').locator('body');
  await popups.locator('#ready').waitFor();
  // The page's own timer, not a time picked here: wait for its last open.
  await until(() => popups.evaluate(() => window.__done === true), 'the popups.html loop ran to its end');
  const unasked = () => desk.evaluate(() => window.__shellCalls.filter((c) => c.startsWith('open_link')));
  await stays(async () => (await unasked()).length === 0, 'a window.open with no click asks nothing', 400);
  await desk.locator('[data-testid="file-row"][data-path="links.html"]').click();
  const deskFrame = desk.frameLocator('iframe[data-testid="preview"]');
  await deskFrame.locator('#out').waitFor();
  const opened = () => desk.evaluate(() => window.__shellCalls.filter((c) => c.startsWith('open_link')));
  // The host takes the frame's edit key right after the load; a click
  // before that is not trusted, so click until one is.
  await until(async () => {
    await deskFrame.locator('#out').click();
    return (await opened()).length > 0;
  }, 'a _blank web link goes to the shell', 15_000);
  await deskFrame.locator('#kept').click();
  await deskFrame.locator('#same').click();
  await deskFrame.locator('#mail').click();
  await deskFrame.locator('#late').click();
  const onlyOut = async () => (await opened()).every((c) => c === 'open_link https://example.com/p1');
  await stays(onlyOut, 'a page-cancelled, same-frame or mailto link asks nothing', 400);
  // A click a page script makes is not the user's.
  const realClicks = (await opened()).length;
  const noMore = async () => (await opened()).length === realClicks;
  await deskFrame.locator('#out').evaluate((a) => a.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true })));
  await stays(noMore, 'a synthetic click asks nothing', 400);
  // Nor does a message the page posts itself, without the frame's key or
  // with a made-up one.
  await deskFrame.locator('body').evaluate(() => {
    parent.postMessage({ type: 'od:open-link', href: 'https://example.com/forged' }, '*');
    parent.postMessage({ type: 'od:open-link', key: 'made-up', href: 'https://example.com/forged' }, '*');
  });
  await stays(noMore, 'a page-made od:open-link asks nothing', 400);
  assert.ok((await opened()).every((c) => c === 'open_link https://example.com/p1'), `opened: ${await opened()}`);
  // QA-061: the window opens nothing itself, so a design's `window.open`
  // reaches the shell only through the bridge, and only in a real click.
  const asked = async (url) => (await opened()).includes(`open_link ${url}`);
  await deskFrame.locator('#wo').click();
  await until(() => asked('https://example.com/w-click'), 'window.open in a click handler asks the shell');
  await deskFrame.locator('#wo').evaluate((b) => b.click());
  await deskFrame.locator('#wo20').click();
  await until(() => asked('https://example.com/many-0'), 'the first window.open of a click asks the shell');
  /** Holds while the shell was asked for exactly `want` of the URLs `match`. */
  const only = (match, want, label) => stays(async () => {
    const got = (await opened()).filter((c) => match.test(c));
    return JSON.stringify(got) === JSON.stringify(want);
  }, label, 300);
  await only(/^open_link https:\/\/example\.com\/many-/, ['open_link https://example.com/many-0'], 'one click asks for one tab');
  await deskFrame.locator('#keys').focus();
  await desk.keyboard.down('a');
  await desk.keyboard.down('a');
  await desk.keyboard.down('a');
  await desk.keyboard.up('a');
  await until(() => asked('https://example.com/key-0'), 'a key in a keydown handler asks the shell');
  await only(/^open_link https:\/\/example\.com\/key-/, ['open_link https://example.com/key-0'], 'a held key asks for one tab');
  // One press of a mouse button or a key asks for one tab, though the
  // page opens one in each of its events, each a different URL.
  await deskFrame.locator('#gesture').click();
  await until(() => asked('https://example.com/g-pointerup'), 'window.open in a pointerup handler asks the shell');
  await deskFrame.locator('#enter').focus();
  await desk.keyboard.press('Enter');
  await until(() => asked('https://example.com/e-keydown'), 'window.open in a keydown handler asks the shell');
  await only(/^open_link https:\/\/example\.com\/[ge]-/, ['open_link https://example.com/g-pointerup', 'open_link https://example.com/e-keydown'], 'one press asks for one tab');
  // A `_blank` link spends the same press: the page's window.open in its
  // pointerup and the link's own click ask for one tab, not two.
  await deskFrame.locator('#both').click();
  await until(() => asked('https://example.com/both-open'), 'window.open in a _blank link\'s pointerup asks the shell');
  await only(/^open_link https:\/\/example\.com\/both-/, ['open_link https://example.com/both-open'], 'a _blank link and a window.open in one press ask for one tab');
  // Only a web address spends the press: about:blank and mailto in its
  // pointerup leave it to the window.open of its click.
  await deskFrame.locator('#nonweb').click();
  await until(() => asked('https://example.com/nonweb-click'), 'a window.open of a non-web address leaves the press to the next one');
  // A press ends with its click or key-up: a key pressed on the host and
  // let go in the frame opens nothing, after a click or a key press in the
  // frame that opened nothing.
  const letGo = async (after) => {
    await sleep(150);
    await desk.locator('[data-testid="file-row"][data-path="links.html"]').focus();
    assert.ok(await desk.evaluate(() => document.activeElement && document.activeElement.tagName !== 'IFRAME'), 'the host has the focus');
    await desk.keyboard.down('Shift');
    await deskFrame.locator('#letgo').evaluate((el) => el.focus());
    await desk.keyboard.up('Shift');
    await stays(async () => !(await asked('https://example.com/letgo')), `a key let go in the frame after ${after} opens nothing`, 300);
  };
  await deskFrame.locator('#idle').click();
  await letGo('a click');
  await deskFrame.locator('#quiet').focus();
  await desk.keyboard.press('Shift');
  await letGo('a key');
  // Enter's own click comes before its keyup, and does not end the press:
  // a window.open in keyup asks the shell.
  await deskFrame.locator('#kup').focus();
  await desk.keyboard.down('Enter');
  await sleep(80);
  await desk.keyboard.up('Enter');
  await until(() => asked('https://example.com/kup'), 'window.open in the keyup of Enter asks the shell');
  // A page that cancels a _blank link and opens it itself, in a window
  // listener after the bridge's, asks for its own tab, not the link's.
  await deskFrame.locator('#track').click();
  await until(() => asked('https://example.com/track-redirect'), 'window.open of a page that cancels a _blank link asks the shell');
  await only(/^open_link https:\/\/example\.com\/track-/, ['open_link https://example.com/track-redirect'], 'a cancelled _blank link and the page\'s window.open ask for one tab');
  // The same when the page opens first and cancels after.
  await deskFrame.locator('#openfirst').click();
  await until(() => asked('https://example.com/of-open'), 'window.open of a page that opens, then cancels a _blank link asks the shell');
  await only(/^open_link https:\/\/example\.com\/of-/, ['open_link https://example.com/of-open'], 'a _blank link the page opens, then cancels asks for one tab');
  // about:blank first leaves the press to the web address after it.
  await deskFrame.locator('#blankthen').click();
  await until(() => asked('https://example.com/blankthen'), 'a window.open after one of about:blank in the same click asks the shell');
  // Tab out of the frame (its keyup falls on the host), then Shift+Tab
  // back: the keyup in the frame opens nothing.
  await deskFrame.locator('#tabback').focus();
  await desk.keyboard.press('Tab');
  await until(() => desk.evaluate(() => document.activeElement && document.activeElement.tagName !== 'IFRAME'), 'Tab leaves the frame');
  await desk.keyboard.press('Shift+Tab');
  await until(() => deskFrame.locator('#tabback').evaluate((el) => document.activeElement === el), 'Shift+Tab comes back to the frame');
  await stays(async () => !(await asked('https://example.com/tabback')), 'a keyup after Tab out and back opens nothing', 300);
  // QA-063: ⌘ / Ctrl-click on a web link, `_blank` or not, opens it.
  const mod = process.platform === 'darwin' ? 'Meta' : 'Control';
  const outs = (await opened()).filter((c) => c === 'open_link https://example.com/p1').length;
  await deskFrame.locator('#out').click({ modifiers: [mod] });
  await deskFrame.locator('#plain').click({ modifiers: [mod] });
  await until(() => asked('https://example.com/plain'), 'a modified click on a web link asks the shell');
  assert.equal((await opened()).filter((c) => c === 'open_link https://example.com/p1').length, outs + 1, 'a modified click on a _blank link asks once');
  assert.equal((await opened()).filter((c) => c === 'open_link https://example.com/w-click').length, 1, 'a script click on the button asks nothing');
  // The app's own "Open in new tab" asks the shell too, not window.open.
  await desk.locator('[data-testid="file-row"][data-path="links.html"]').hover();
  await desk.locator('.file-row', { has: desk.locator('[data-testid="file-row"][data-path="links.html"]') }).getByTestId('row-menu').click();
  await desk.getByTestId('row-new-tab').click();
  await until(() => asked(`${BASE}/api/projects/${pid}/raw/links.html`), `"Open in new tab" asks the shell: ${await opened()}`);
  // Picking an element for a comment opens nothing the page asks for.
  await desk.getByTestId('comment-mode').click();
  // The frame is in comment mode once hovering #pick outlines it.
  await until(async () => {
    await deskFrame.locator('#pick').hover();
    return deskFrame.locator('[data-od-bridge-ui]').evaluateAll((els) => els.some((e) => e.style.display !== 'none'));
  }, 'comment mode reaches the frame');
  await deskFrame.locator('#pick').click();
  await desk.getByTestId('comment-draft').waitFor();
  await stays(async () => (await opened()).every((c) => !c.includes('/pick-')), 'a click in comment mode asks nothing', 300);
  await desk.getByTestId('comment-mode').click();
  // QA-068: the preview's reload lifts the dialogs the user blocked, as
  // opening another design does.
  const gateResets = () => desk.evaluate(() => window.__shellCalls.filter((c) => c === 'reset_dialog_gate').length);
  const resetsBefore = await gateResets();
  // Reload is in the preview bar's tool ⋯ (#566).
  await desk.getByTestId('tool-more').click();
  await desk.getByTestId('reload-preview').click();
  await until(async () => (await gateResets()) > resetsBefore, 'the preview reload resets the dialog gate');
  // QA-067: the shell opened the app again after a design hung it: the
  // Studio says so and shows no frame until Run again.
  // QA-071: it says why, from the shell's `why`.
  await desk.goto(`${BASE}/projects/${pid}?preview=stopped&why=hung`);
  await desk.getByTestId('preview-stopped').waitFor();
  assert.match(await desk.getByTestId('preview-stopped').innerText(), /stopped responding/, 'a busy page is not said to open dialogs');
  await desk.locator('[data-testid="file-row"][data-path="links.html"]').click();
  await sleep(500);
  assert.equal(await desk.locator('iframe[data-testid="preview"]').count(), 0, 'a stopped preview loads no frame');
  const resetsStopped = await gateResets();
  await desk.getByTestId('preview-run-again').click();
  await desk.frameLocator('iframe[data-testid="preview"]').locator('#out').waitFor();
  const searchAfter = await desk.evaluate(() => location.search);
  assert.ok(!searchAfter.includes('preview=stopped') && !searchAfter.includes('why='), 'Run again drops the mark and its reason from the address');
  assert.ok((await gateResets()) > resetsStopped, 'Run again resets the dialog gate');
  results.dialogGate = 'the preview reload resets the dialog gate; ?preview=stopped&why=hung shows the notice with its reason and no frame until Run again, which drops the mark and resets the gate';
  // View ▸ Reload (⌘R) goes through the page: it answers the shell, and
  // asks first when a manual edit is not applied.
  const menuReload = () => desk.evaluate(() => window.dispatchEvent(new CustomEvent('od:menu', { detail: 'reload' })));
  await write('reload.html', '<!doctype html><html><body><h1>Reload me</h1><p>Text.</p></body></html>');
  await desk.locator('[data-testid="file-row"][data-path="reload.html"]').click();
  const deskPage = desk.frameLocator('iframe[data-testid="preview"]');
  await deskPage.locator('h1').waitFor();
  await pickTool(desk, 'edit-mode');
  await until(async () => {
    await deskPage.locator('h1').click();
    await desk.getByTestId('manual-element').waitFor({ timeout: 2000 });
    await openView(desk.getByTestId('tool-panel'), 'html');
    return (await desk.getByTestId('manual-html').count()) > 0;
  }, 'the manual edit picks the heading', 15_000);
  // The panel settles after the pick; type once the field keeps it.
  await until(async () => {
    await desk.getByTestId('manual-html').fill('Not applied yet');
    await sleep(500);
    return (await desk.getByTestId('manual-html').inputValue()) === 'Not applied yet';
  }, 'the manual edit keeps the typed text', 15_000);
  await desk.evaluate(() => { window.__beforeReload = true; });
  await menuReload();
  await desk.getByTestId('leave-stay').waitFor();
  assert.ok((await desk.evaluate(() => window.__shellCalls)).includes('reload_ack'), 'the page answers Reload');
  await desk.getByTestId('leave-stay').click();
  await stays(() => desk.evaluate(() => window.__beforeReload === true), 'Cancel keeps the page');
  assert.equal(await desk.getByTestId('manual-html').inputValue(), 'Not applied yet', 'Cancel keeps the edit');
  await menuReload();
  await desk.getByTestId('leave-go').click();
  await until(() => desk.evaluate(() => window.__beforeReload !== true).catch(() => false), 'Leave reloads the page');
  await desk.getByTestId('preview-pane').waitFor();
  await desk.evaluate(() => { window.__beforeReload = true; });
  await menuReload();
  await until(() => desk.evaluate(() => window.__beforeReload !== true).catch(() => false), 'with nothing unsaved, Reload reloads at once');
  results.menuReload = 'View ▸ Reload answers the shell (reload_ack); with a manual edit not applied it asks (Cancel keeps the edit, Leave reloads); with nothing unsaved it reloads';
  // Closing the window (Windows, Linux) or quitting (macOS ⌘Q, the
  // menu, the Dock): the shell knows whether work would be lost
  // (`set_unsaved`), and asks the page (`od:menu` `close` / `quit`), which
  // answers `go`, or `asking` then the user's choice.
  const closeCalls = () => desk.evaluate(() => window.__closeCalls);
  const lastUnsaved = async () => (await closeCalls()).filter((c) => c.startsWith('set_unsaved')).at(-1);
  const answers = async () => (await closeCalls()).filter((c) => c.startsWith('close_answer'));
  const menu = (detail) => desk.evaluate((d) => window.dispatchEvent(new CustomEvent('od:menu', { detail: d })), detail);
  await desk.locator('[data-testid="file-row"][data-path="reload.html"]').click();
  await deskPage.locator('h1').waitFor();
  await until(async () => (await lastUnsaved()) === 'set_unsaved false', 'the page tells the shell it holds nothing');
  // Nothing unsaved: `go` at once, no question.
  await menu('close');
  await until(async () => (await answers()).at(-1) === 'close_answer go', 'with nothing unsaved the close goes at once');
  assert.equal(await desk.getByTestId('leave-dialog').count(), 0, 'no question with nothing unsaved');
  // A manual edit typed: the shell is told, a quit asks.
  await pickTool(desk, 'edit-mode');
  await until(async () => {
    await deskPage.locator('h1').click();
    await desk.getByTestId('manual-element').waitFor({ timeout: 2000 });
    await openView(desk.getByTestId('tool-panel'), 'html');
    return (await desk.getByTestId('manual-html').count()) > 0;
  }, 'the manual edit picks the heading again', 15_000);
  await until(async () => {
    await desk.getByTestId('manual-html').fill('Typed before quitting');
    await sleep(500);
    return (await desk.getByTestId('manual-html').inputValue()) === 'Typed before quitting';
  }, 'the manual edit keeps the text typed before quitting', 15_000);
  await until(async () => (await lastUnsaved()) === 'set_unsaved true', 'the page tells the shell it holds work not saved');
  const before = (await answers()).length;
  await menu('quit');
  await desk.getByTestId('leave-dialog').waitFor();
  assert.match(await desk.getByTestId('leave-files').innerText(), /reload\.html/, 'the question names the file');
  assert.deepEqual((await answers()).slice(before), ['close_answer asking'], 'the page says it asks, so the shell waits');
  await desk.getByTestId('leave-stay').click();
  await until(async () => (await answers()).at(-1) === 'close_answer stay', 'Cancel tells the shell to stay');
  assert.equal(await desk.getByTestId('manual-html').inputValue(), 'Typed before quitting', 'Cancel keeps the edit');
  assert.equal(await desk.getByTestId('leave-dialog').count(), 0, 'Cancel closes the question');
  // Close the window: Leave tells the shell to go.
  await menu('close');
  await desk.getByTestId('leave-go').click();
  await until(async () => (await answers()).at(-1) === 'close_answer go', 'Leave tells the shell to close');
  assert.deepEqual((await answers()).slice(before), ['close_answer asking', 'close_answer stay', 'close_answer asking', 'close_answer go']);
  // A fresh page (the stub's Leave closes nothing): it tells the shell
  // again. Work in any file counts, a comment too, and an image still
  // uploading for it with nothing typed.
  await desk.reload();
  await until(async () => (await lastUnsaved()) === 'set_unsaved false', 'the page loaded again tells the shell it holds nothing');
  await desk.locator('[data-testid="file-row"][data-path="reload.html"]').click();
  await deskPage.locator('h1').waitFor();
  await desk.getByTestId('comment-mode').click();
  await until(async () => {
    await deskPage.locator('h1').click({ timeout: 2000 });
    return (await desk.getByTestId('comment-note').count()) === 1;
  }, 'a comment draft on reload.html');
  await stays(async () => (await lastUnsaved()) === 'set_unsaved false', 'an element picked, nothing more, is no work', 500);
  let releaseUpload;
  const uploadGate = new Promise((r) => { releaseUpload = r; });
  let uploadHit;
  const uploadSeen = new Promise((r) => { uploadHit = r; });
  await desk.route(/\/upload$/, async (route) => { uploadHit(); await uploadGate; await route.continue(); });
  await desk.getByTestId('comment-image-input').setInputFiles({ name: 'quit.png', mimeType: 'image/png', buffer: PNG });
  await uploadSeen;
  await until(async () => (await lastUnsaved()) === 'set_unsaved true', 'an image on its way is work not saved');
  await menu('quit');
  await desk.getByTestId('leave-dialog').waitFor();
  assert.equal((await desk.getByTestId('leave-files').innerText()).trim(), 'reload.html', 'the image uploading for reload.html');
  await desk.getByTestId('leave-stay').click();
  releaseUpload();
  await desk.getByTestId('draft-image').waitFor();
  await desk.unroute(/\/upload$/);
  // A comment typed, then another file shown: the question names the
  // draft's file, not the one shown.
  await desk.getByTestId('comment-note').fill('A comment not sent');
  await desk.locator('[data-testid="file-row"][data-path="links.html"]').click();
  await deskPage.locator('#out').waitFor();
  await menu('quit');
  await desk.getByTestId('leave-dialog').waitFor();
  assert.equal((await desk.getByTestId('leave-files').innerText()).trim(), 'reload.html', 'the draft\'s file, not the one shown');
  await desk.getByTestId('leave-stay').click();
  assert.equal(await lastUnsaved(), 'set_unsaved true');
  // Agents running (QA-114): the shell counts them (its in-process
  // daemon's runs, any project) and asks with `quit:N` / `close:N`. One
  // dialog says so beside the drafts.
  const quitAgents = async () => (await desk.getByTestId('quit-agents').innerText()).trim();
  let quitAsked = (await answers()).length;
  await menu('quit:2');
  await desk.getByTestId('leave-dialog').waitFor();
  assert.equal(await quitAgents(), '2 agents are still running. Quitting stops them; files they already wrote are kept.');
  assert.equal((await desk.getByTestId('leave-files').innerText()).trim(), 'reload.html', 'the drafts in the same dialog');
  // No "Leave…?" question beside the agents: the button names both.
  assert.equal((await desk.getByTestId('leave-drafts').innerText()).trim(), 'These files have a comment not sent or an edit not applied. They are dropped.');
  assert.equal((await desk.getByTestId('leave-go').innerText()).trim(), 'Quit, stop agents and drop drafts');
  assert.match(await desk.getByTestId('leave-dialog').innerText(), /Quit Contour\?/);
  // ⌘Q again while it asks: the same one dialog says `asking` again (the
  // shell's timer then waits), never `go`.
  await menu('quit:2');
  await until(async () => (await answers()).length === quitAsked + 2, 'the second quit is answered');
  assert.equal(await desk.getByTestId('leave-dialog').count(), 1, 'one dialog, not two');
  assert.deepEqual((await answers()).slice(quitAsked), ['close_answer asking', 'close_answer asking']);
  // Cancel keeps everything: the agents run on, the draft stays.
  await desk.getByTestId('leave-stay').click();
  await until(async () => (await answers()).at(-1) === 'close_answer stay', 'Cancel tells the shell to stay');
  assert.equal(await desk.getByTestId('leave-dialog').count(), 0, 'Cancel closes the question');
  assert.equal(await lastUnsaved(), 'set_unsaved true', 'the draft is kept');
  // File ▸ Open Folder: the shell imported the folder and asks the page to
  // open its project (`open-project:<id>`), through the leave guard.
  await desk.evaluate(() => { window.__beforeOpen = true; });
  await menu(`open-project:${pid}`);
  await desk.getByTestId('leave-dialog').waitFor();
  assert.equal((await desk.getByTestId('leave-files').innerText()).trim(), 'reload.html');
  await desk.getByTestId('leave-stay').click();
  await stays(() => desk.evaluate(() => window.__beforeOpen === true), 'Cancel keeps the page');
  await desk.locator('[data-testid="file-row"][data-path="reload.html"]').click();
  await desk.getByTestId('comment-note').waitFor();
  assert.equal(await desk.getByTestId('comment-note').inputValue(), 'A comment not sent', 'Cancel keeps the comment');
  await menu(`open-project:${pid}`);
  await desk.getByTestId('leave-go').click();
  await until(() => desk.evaluate(() => window.__beforeOpen !== true).catch(() => false), 'Leave opens the project');
  assert.ok(desk.url().includes(`/projects/${pid}`), "the project opened");
  await until(async () => (await lastUnsaved()) === 'set_unsaved false', 'the page opened tells the shell it holds nothing');
  // Nothing unsaved: it opens at once.
  await desk.evaluate(() => { window.__beforeOpen = true; });
  await menu(`open-project:${pid}`);
  await until(() => desk.evaluate(() => window.__beforeOpen !== true).catch(() => false), 'with nothing unsaved the project opens at once');
  // Agents running, nothing unsaved: still quitAsked, with no drafts listed
  // (QA-114); Quit and stop agents goes.
  await until(async () => (await lastUnsaved()) === 'set_unsaved false', 'the page opened holds nothing');
  quitAsked = (await answers()).length;
  await menu('quit:1');
  await desk.getByTestId('leave-dialog').waitFor();
  assert.equal(await quitAgents(), '1 agent is still running. Quitting stops it; files it already wrote are kept.');
  assert.equal(await desk.getByTestId('leave-files').count(), 0, 'no drafts to list');
  assert.equal((await desk.getByTestId('leave-go').innerText()).trim(), 'Quit and stop agents');
  await desk.getByTestId('leave-stay').click();
  await until(async () => (await answers()).at(-1) === 'close_answer stay', 'Cancel keeps the agent running');
  await menu('close:1');
  await desk.getByTestId('leave-go').click();
  await until(async () => (await answers()).at(-1) === 'close_answer go', 'Quit and stop agents tells the shell to close');
  assert.deepEqual((await answers()).slice(quitAsked), ['close_answer asking', 'close_answer stay', 'close_answer asking', 'close_answer go']);
  // Nothing running, nothing unsaved: `go` at once, as before.
  quitAsked = (await answers()).length;
  await menu('quit');
  await until(async () => (await answers()).length === quitAsked + 1, 'the quit is answered');
  assert.deepEqual((await answers()).slice(quitAsked), ['close_answer go']);
  assert.equal(await desk.getByTestId('leave-dialog').count(), 0, 'no question with nothing to lose');
  results.quitAgents = 'od:menu quit:N / close:N (agents running, QA-114) asks in the one leave dialog: "N agents are still running…", the drafts listed beside with "Quit, stop agents and drop drafts" (no Leave question), "Quit and stop agents" with agents only; a second quit while it asks keeps one dialog and answers asking again; Cancel answers stay and keeps the draft; with nothing unsaved it still asks, no files listed; plain quit with nothing goes at once';
  results.openFolder = 'File ▸ Open Folder (od:menu open-project:<id>) asks with work not saved (Cancel keeps it, Leave opens the project) and opens at once with none';
  results.menuClose = 'the page tells the desktop shell whether it holds work not saved (set_unsaved), again once loaded again; od:menu close / quit answers go at once with nothing unsaved, else asks with the leave dialog naming the file (asking, then stay on Cancel with the edit kept, go on Leave); a comment draft and an image uploading with nothing typed count, named by their file while another shows';
  await deskContext.close();
  results.blankLinks = 'a real click on a _blank web link (also with ⌘/Ctrl) or a window.open in a click asks the shell; page-cancelled (also on window, after the bridge), same-frame, mailto, synthetic clicks, a window.open with no click (also with a made-up window.event), a second window.open in the same click, in another event of the same press (pointerup/mouseup/click, keydown/keyup, the click of a _blank link) or in a comment-mode pick, a key let go in the frame after its press began on the host, and unkeyed messages do not; a window.open of a non-web address leaves the press to the next one; a window.open in the keyup of Enter, of a page that cancels a _blank link in a window listener (before or after it opens), or after one of about:blank in the same click, asks once; a keyup after Tab out of the frame and back opens nothing; "Open in new tab" asks the shell';

  // 4d. Comments on a page taller than the preview (QA-057 … QA-060).
  await write('tall.html', `<!doctype html><html><body style="margin:0;font:18px system-ui">
<section id="s1" style="height:2000px;padding:16px"><h2>Mục 1 — Tiêu đề có dấu</h2><p>Đoạn văn 1.</p><a href="#">Link ngắn gọn</a></section>
<section id="s2" style="height:2000px;padding:16px"><h2>Mục 2</h2><p>Đoạn văn 2.</p></section>
</body></html>`);
  await row('tall.html').click();
  await frame.locator('#s2').waitFor();
  await page.getByTestId('comment-mode').click();
  await sleep(150);
  await frame.locator('#s1').click({ position: { x: 300, y: 300 } });
  const draft = page.getByTestId('comment-draft');
  await draft.waitFor();
  // QA-060: the label keeps the blocks apart and cuts at a word.
  const label = await draft.locator('span.muted').first().textContent();
  assert.match(label, /^<section> Mục 1 — Tiêu đề có dấu Đoạn văn 1\./, `label: ${label}`);
  assert.doesNotMatch(label, /Link ng$/, `label cut mid-word: ${label}`);
  // QA-057: the box stays inside the preview for an element taller than it.
  const tallFrame = await page.getByTestId('preview').boundingBox();
  const addBox = await page.getByTestId('comment-add').boundingBox();
  assert.ok(addBox.y + addBox.height <= tallFrame.y + tallFrame.height, `Add comment below the preview: ${addBox.y + addBox.height} > ${tallFrame.y + tallFrame.height}`);
  await page.getByTestId('comment-note').fill('Tall one');
  await page.getByTestId('comment-add').click();
  await page.getByTestId('comment-pin').first().waitFor();
  // QA-059: the pin of a comment scrolled out of view does not sit on top
  // of what is shown there.
  await frame.locator('#s2').evaluate((el) => el.scrollIntoView({ block: 'start' }));
  await until(async () => !(await page.getByTestId('comment-pin').first().isVisible()), 'the pin of a comment scrolled away hides');
  // QA-058: picking a comment on an element taller than the preview shows
  // its top, not its middle.
  await page.getByTestId('comment-mode').click();
  const tallItem = page.getByTestId('comment-item').filter({ hasText: 'Tall one' });
  await tallItem.locator('.comment-item-main').click();
  await until(async () => {
    const top = await frame.locator('#s1').evaluate((el) => el.getBoundingClientRect().top);
    return Math.abs(top) < 2;
  }, 'the pick aligns a tall element to its top');
  await page.getByTestId('comment-pin').first().waitFor();
  await tallItem.getByTestId('comment-resolve').click();
  results.tallComments = 'label spaced and cut at a word, box inside the preview, off-screen pin hidden, tall pick shows the top';

  // 5. Recovery tip: the daemon goes away, the Studio says it is
  // reconnecting and keeps what it shows; back up, the tip goes.
  // A crash, not a shutdown: a graceful stop waits on the open streams.
  const turnsShown = await assistant.count();
  daemon.kill('SIGKILL');
  await until(async () => !(await healthy()), 'daemon down');
  const tip = page.getByTestId('workspace-recovery-tip');
  await tip.waitFor({ timeout: 15_000 });
  assert.equal(await assistant.count(), turnsShown, 'the Studio keeps its content');
  await shot('workspace-recovery-tip');
  // UI-009: one banner over the whole Studio, seen whichever pane shows.
  const oneTip = async (where) => {
    assert.equal(await tip.count(), 1, `one banner (${where})`);
    assert.ok(await tip.isVisible(), `banner seen (${where})`);
  };
  await oneTip('chat and preview');
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('collapse-chat').click();
  await page.getByTestId('show-chat').waitFor();
  await oneTip('chat folded');
  await shot('recovery-tip-chat-folded');
  await page.getByTestId('show-chat').click();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByTestId('pane-preview').click();
  await oneTip('phone, Preview tab');
  await shot('recovery-tip-phone-preview');
  await page.getByTestId('pane-chat').click();
  await page.setViewportSize({ width: 1440, height: 900 });
  daemon = startDaemon();
  await until(healthy, 'daemon back');
  await until(async () => (await page.getByTestId('workspace-recovery-tip').count()) === 0, 'tip gone', 20_000);
  results.recoveryTip = 'shown while down, gone on reconnect';

  // 5b. Contour quits mid-run (QA-114, was UI-008): the turn says it was
  // stopped by the quit, not that the connection was lost. A message sent
  // while it is down gets one line in plain words (no "TypeError", no
  // "daemon"), Retry only, and Retry turns on once Contour is back.
  await page.getByTestId('composer').fill('slow please');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'running', 'slow run going');
  await page.getByTestId('composer').fill('queued while cut');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await page.getByTestId('queued').count()) === 1, 'one queued');
  daemon.kill('SIGTERM');
  const cutOff = assistant.last();
  await until(async () => (await cutOff.getAttribute('data-state')) === 'canceled', 'the turn stopped by the quit ends canceled', 15_000);
  const quitLine = cutOff.getByTestId('run-state');
  await quitLine.getByText('Contour was quit while this turn ran').waitFor();
  assert.equal(await quitLine.getAttribute('data-phase'), 'stopped');
  // The whole line shows in the chat column, "Files it already wrote are
  // kept" included: it wraps, not cut by an ellipsis.
  const quitHint = await quitLine.locator('.muted').evaluate((el) => ({
    scroll: el.scrollWidth, client: el.clientWidth, chat: el.closest('[data-testid="assistant-msg"]').clientWidth, text: el.textContent,
  }));
  assert.ok(quitHint.scroll <= quitHint.client, `the quit line is cut: ${JSON.stringify(quitHint)}`);
  assert.ok(quitHint.chat < 480, `a chat column as narrow as the default: ${quitHint.chat}`);
  assert.match(quitHint.text, /Files it already wrote are kept\.$/);
  assert.equal(await cutOff.getByText('Lost the connection').count(), 0, 'not told as a lost connection');
  assert.equal(await cutOff.locator('.msg-error').count(), 0, 'one message: the status line');
  // The queue waits: the turn before was stopped.
  await page.getByTestId('queue-held-hint').getByText('the turn before was stopped').waitFor();
  await until(async () => !(await healthy()), 'daemon down', 20_000);
  await page.getByTestId('composer').fill('hello?');
  await page.getByTestId('composer').press('Enter');
  const lost = assistant.last();
  await until(async () => (await lost.getAttribute('data-state')) === 'failed', 'send while down fails');
  const said = await lost.innerText();
  assert.ok(!/TypeError|daemon/i.test(said), said);
  assert.equal(await lost.locator('.msg-error').count(), 0, 'one message: the status line');
  await lost.getByText('Check that the app is still running').waitFor();
  assert.equal(await lost.getByText('this turn was cut off').count(), 0, 'it never ran');
  assert.equal(await lost.getByTestId('run-log').count(), 0, 'no agent output for a turn that never ran');
  assert.equal(await lost.getByTestId('next-settings').count(), 0, 'Settings would not help');
  await page.getByTestId('workspace-recovery-tip').waitFor({ timeout: 15_000 });
  const retry = lost.getByTestId('next-retry');
  assert.ok(await retry.isDisabled(), 'Retry waits for Contour');
  assert.equal(await retry.getAttribute('title'), 'Waiting for the connection to Contour');
  assert.ok(Number(await retry.evaluate((b) => getComputedStyle(b).opacity)) < 1, 'Retry looks off');
  await shot('daemon-lost-send');
  daemon = startDaemon();
  await until(healthy, 'daemon back');
  await until(async () => await lost.getByTestId('next-retry').isEnabled(), 'Retry on once back', 20_000);
  results.daemonLost = 'turn stopped by the quit reads Stopped with the quit line (not Lost the connection), one plain line for a send while down, Retry on reconnect';

  // 5c. A message sent past a held queue runs, and the queue still says
  // it waits (not "Sent when the current turn ends"), during that run and
  // after it: it goes only on Send.
  await page.getByTestId('composer').fill('slow past the queue');
  await page.getByTestId('composer').press('Enter');
  const past = assistant.last();
  await until(async () => (await past.getAttribute('data-state')) === 'running', 'run past the queue going', 15_000);
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  await until(async () => (await past.getAttribute('data-state')) === 'succeeded', 'run past the queue ends', 30_000);
  const turns = await assistant.count();
  await sleep(1500);
  assert.equal(await assistant.count(), turns, 'the held queue did not go on its own');
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  // A reload keeps the held queue and why it waits.
  await page.reload();
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  await page.getByTestId('queue-held-hint').getByText('the turn before was stopped').waitFor();
  assert.equal(await page.getByTestId('queued').getByText('queued while cut').count(), 1);
  await page.getByTestId('queue-discard').click();
  await until(async () => (await page.getByTestId('queued').count()) === 0, 'queue discarded');
  await page.reload();
  await assistant.first().waitFor();
  await sleep(500);
  assert.equal(await page.getByTestId('queued').count(), 0, 'a discarded queue stays gone');
  results.heldQueue = 'still waiting during and after a run sent past it, kept across a reload';

  // 5d. A held queue belongs to its conversation, and only Send sends it.
  await page.getByTestId('composer').fill('slow owner run');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'running', 'owner run going', 15_000);
  await page.getByTestId('composer').fill('stay in A');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await page.getByTestId('queued').count()) === 1, 'queued in A');
  await page.getByTestId('stop').click();
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  // A message sent past it that the server refuses does not send it.
  // Only the next POST is failed: `{ times: 1 }` would also count the app's
  // `GET /api/runs` poll (every 3 s), which then used it up and let the
  // send through for real (a CI flake under OD_E2E_JOBS=3).
  const failNextRunPost = async (fail) => {
    let used = false;
    const handler = async (route) => {
      if (used || route.request().method() !== 'POST') return route.fallback();
      used = true;
      await fail(route);
      await page.unroute(`${BASE}/api/runs`, handler);
    };
    await page.route(`${BASE}/api/runs`, handler);
  };
  await failNextRunPost((route) => route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: { code: 'INTERNAL', message: 'boom' } }) }));
  await page.getByTestId('composer').fill('refused past the queue');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'failed', 'refused send fails');
  const afterRefused = await assistant.count();
  await sleep(1500);
  assert.equal(await assistant.count(), afterRefused, 'a refused send did not send the held queue');
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  // One sent past it that cannot reach Contour keeps why it waits.
  await failNextRunPost((route) => route.abort());
  await page.getByTestId('composer').fill('unreachable past the queue');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await assistant.count()) === afterRefused + 1
    && (await assistant.last().getAttribute('data-state')) === 'failed', 'unreachable send fails');
  await page.getByTestId('queue-held-hint').getByText('the turn before was stopped').waitFor();
  assert.equal(await page.getByTestId('queue-held-hint').getByText('connection to Contour was lost').count(), 0, 'still held for the Stop');
  // Another conversation does not get it; back in A it waits again.
  const convA = await page.getByTestId('conversation').inputValue();
  await page.getByTestId('new-conversation').click();
  await until(async () => (await page.getByTestId('conversation').inputValue()) !== convA, 'conversation B open');
  const convB = await page.getByTestId('conversation').inputValue();
  await sleep(500);
  assert.equal(await page.getByTestId('queued').count(), 0, 'the held queue stays in A');
  await page.getByTestId('conversation').selectOption(convA);
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  assert.equal(await page.getByTestId('queued').getByText('stay in A').count(), 1);
  // Discard is for good: not back after a reload, nor in B.
  await page.getByTestId('queue-discard').click();
  await until(async () => (await page.getByTestId('queued').count()) === 0, 'A queue discarded');
  await page.reload();
  await page.getByTestId('conversation').waitFor();
  if ((await page.getByTestId('conversation').inputValue()) !== convA) {
    await page.getByTestId('conversation').selectOption(convA);
  }
  await assistant.first().waitFor();
  await sleep(500);
  assert.equal(await page.getByTestId('queued').count(), 0, 'a discarded queue stays gone in A');
  await page.getByTestId('conversation').selectOption(convB);
  await sleep(500);
  assert.equal(await page.getByTestId('queued').count(), 0, 'nothing in B either');
  results.heldQueueOwner = 'stays in its conversation, not sent by a refused send, discard is for good';

  // 5e. Deleting a conversation with a held queue deletes that queue too,
  // stored copy included.
  await page.getByTestId('composer').fill('slow run in B');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'running', 'run in B going', 15_000);
  await page.getByTestId('composer').fill('held in B');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await page.getByTestId('queued').count()) === 1, 'queued in B');
  await page.getByTestId('stop').click();
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  const heldKeys = () => page.evaluate((cid) => Object.keys(localStorage)
    .filter((k) => k.startsWith('od:chat-composer:held-queue:') && k.endsWith(`:${cid}`)), convB);
  await until(async () => (await heldKeys()).length === 1, 'B\'s held queue stored');
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('delete-conversation').click();
  await page.getByTestId('confirm-delete-conversation').click();
  await until(async () => (await page.getByTestId('conversation').inputValue()) !== convB, 'B deleted');
  await sleep(500);
  assert.deepEqual(await heldKeys(), [], 'the deleted conversation\'s held queue is not left in localStorage');
  assert.equal(await page.getByTestId('queued').count(), 0, 'nor on screen');
  results.heldQueueDeleted = 'goes with its conversation';

  // 6. Vietnamese strings of the new screens.
  await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'vi' }) });
  await page.reload();
  await row('page.html').click();
  await pickTool(page, 'edit-mode');
  await page.getByTestId('edit-hint').getByText('Bấm vào chữ, ảnh hoặc khung trên trang.').waitFor();
  assert.match(await toolAttr(page, 'comments-tab', 'text'), /^Mọi bình luận/);
  await shot('manual-edit-vi');
  results.vi = 'ok';

  // 7. Narrow windows: at 1024 the toolbar's last button stays inside the
  // preview head; rail links keep a name; on a phone-wide window Home hides
  // its examples, and at desktop width no example chip is cut.
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.reload();
  await frame.locator('body').waitFor();
  await sleep(400);
  const edges = await page.evaluate(() => {
    const head = document.querySelector('[data-testid="preview-toolbar"]');
    const last = [...head.children].filter((e) => e.offsetParent).at(-1);
    return [last.getBoundingClientRect().right, head.getBoundingClientRect().right];
  });
  assert.ok(edges[0] <= edges[1], `toolbar button cut at 1024: ${edges}`);
  assert.ok(await page.getByTestId('zoom-menu').isVisible(), 'zoom level and its menu stay at 1024');
  assert.equal(await page.locator('.sidebar a.nav-link:not([aria-label])').count(), 0, 'rail links have a name');
  // Neither the rail (#422) nor the file tab bar (#423) moves sideways: a
  // trackpad swipe over the bar's empty part, then a scroll set by script.
  const head = await page.locator('.preview-top > .tabs').boundingBox();
  await page.mouse.move(head.x + head.width - 80, head.y + head.height / 2);
  await page.mouse.wheel(120, 0);
  await sleep(150);
  const moved = await page.evaluate(() =>
    ['.sidenav', '.preview-top > .tabs'].map((sel) => {
      const el = document.querySelector(sel);
      const swiped = el.scrollLeft;
      el.scrollLeft = 40;
      return [sel, swiped, el.scrollLeft];
    }),
  );
  for (const [sel, swiped, set] of moved) assert.ok(swiped === 0 && set === 0, `${sel} scrolls sideways: ${swiped}, ${set}`);
  await shot('toolbar-1024');
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(BASE + '/');
  await page.getByTestId('brief').waitFor();
  // Template cards: two in a row on a phone, four on a wide window, whole.
  const homeCards = async (width, inRow) => {
    await page.setViewportSize({ width, height: 900 });
    await page.getByTestId('home-template').first().waitFor();
    const got = await page.evaluate(() => {
      const box = document.querySelector('.home-template-grid').getBoundingClientRect();
      const cards = [...document.querySelectorAll('.home-template-grid .template-card')].map((c) => c.getBoundingClientRect());
      return { inRow: cards.filter((r) => r.top === cards[0].top).length, cut: cards.filter((r) => r.right > box.right + 1 || r.width < 120).length };
    });
    assert.deepEqual(got, { inRow, cut: 0 }, `template cards at ${width} px`);
  };
  await homeCards(390, 2);
  await homeCards(1440, 4);
  const quick = page.getByTestId('quick-menu');
  // The sidebar opens from its rail once the window is wide again: on its
  // own frame, after the cards show (the CSS answers the width first).
  await until(async () => (await quick.innerText()).includes(await quick.getAttribute('aria-label')), 'open sidebar: the quick menu name contains its visible text');
  results.narrow = 'ok';

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(' | ')}`);
  assert.deepEqual(external, [], `external requests: ${external.join(', ')}`);
  results.externalRequests = 0;
  writeFileSync(join(OUT, 'preview.json'), JSON.stringify(results, null, 2));
  log('PASS', JSON.stringify(results));
} catch (e) {
  log('FAIL', e.stack || e);
  const pages = browser?.contexts()[0]?.pages() ?? [];
  for (const [i, p] of pages.entries()) {
    await p.screenshot({ path: join(OUT, i === 0 ? 'preview-failure.png' : `preview-failure-${i}.png`) }).catch(() => {});
  }
  process.exitCode = 1;
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
