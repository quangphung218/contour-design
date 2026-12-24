// UI e2e, track B4 (Studio files, preview, export, shortcuts): the files
// panel (folders, upload by button and drop, row menu, rename, move, copy
// path, download, selection ZIP and delete, by-kind view, search,
// breadcrumb), Markdown editor with auto-save, sketches with undo, PDF and
// Office viewers, screenshots (clipboard, chat, PNG), speaker notes edited
// and saved, present fullscreen (a slide button's tip shows over it) / new tab /
// presenter window in sync,
// export (Markdown, save as template, handoff options), keyboard
// shortcuts, focus workspace, Vietnamese strings, and light and dark
// screenshots. Every request leaving loopback is blocked and fails the
// test.
//
// Run through ./run.sh (builds the bundle and `od` first).

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { crc32 } from 'node:zlib';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { filesOpen } from './files-open.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_FILES_PORT || Number(process.env.OD_E2E_PORT || 17461) + 5);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
// Light and dark screenshots of the new screens (also copied to a run folder).
const SHOTS = process.env.OD_E2E_SHOTS || join(OUT, 'b4');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:files]', ...a);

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

const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
const DECK = `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:40px system-ui}.slide{display:none;width:100vw;height:100vh;padding:40px;box-sizing:border-box}
.slide.active{display:block}.notes{display:none}
</style></head><body>
<section class="slide active"><h1>Slide one</h1><aside class="notes">Notes for slide one</aside></section>
<section class="slide"><h1>Slide two</h1></section>
<section class="slide"><h1>Slide three</h1></section>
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
// 1×1 PNG.
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

/** A ZIP of `files` ({name: text}), stored (no compression). */
function zip(files) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const [name, text] of Object.entries(files)) {
    const nameBuf = Buffer.from(name);
    const body = Buffer.from(text);
    const crc = crc32(body) >>> 0;
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(body.length, 18); local.writeUInt32LE(body.length, 22); local.writeUInt16LE(nameBuf.length, 26);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0); central.writeUInt16LE(20, 4); central.writeUInt16LE(20, 6);
    central.writeUInt32LE(crc, 16); central.writeUInt32LE(body.length, 20); central.writeUInt32LE(body.length, 24);
    central.writeUInt16LE(nameBuf.length, 28); central.writeUInt32LE(offset, 42);
    locals.push(local, nameBuf, body);
    centrals.push(central, nameBuf);
    offset += 30 + nameBuf.length + body.length;
  }
  const dir = Buffer.concat(centrals);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(centrals.length / 2, 8); end.writeUInt16LE(centrals.length / 2, 10);
  end.writeUInt32LE(dir.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, dir, end]);
}

const data = mkdtempSync(join(tmpdir(), 'od-e2e-files-'));
// Deletes go to the Trash (#449): here a folder, never the user's Trash.
const trash = mkdtempSync(join(tmpdir(), 'od-e2e-files-trash-'));
mkdirSync(OUT, { recursive: true });
mkdirSync(SHOTS, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, OD_TRASH_DIR: trash, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const results = {};

try {
  await waitHealthy();
  await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }) });
  const created = await (await fetch(`${BASE}/api/projects`, json({ name: 'Tea Shop' }))).json();
  const pid = created.project.id;
  const write = (name, content, encoding) => fetch(`${BASE}/api/projects/${pid}/files`, json({ name, content, ...(encoding ? { encoding } : {}) }));
  await write('index.html', '<!doctype html><html><body><h1 id="title">Tea house</h1><p>Fresh leaves.</p></body></html>');
  await write('deck.html', DECK);
  await write('docs/brief.md', '# Brief\n\nA calm page.\n');
  await write('assets/logo.png', PNG, 'base64');
  await write('report.pdf', '%PDF-1.4\n%%EOF\n');
  await write('slides.pptx', 'not really a deck');
  await write('pitch.pptx', zip({
    'ppt/slides/slide1.xml': '<p:sld><a:p><a:r><a:t>Hello tea</a:t></a:r></a:p></p:sld>',
    'ppt/slides/slide2.xml': '<p:sld><a:p><a:r><a:t>Prices &amp; hours</a:t></a:r></a:p></p:sld>',
  }).toString('base64'), 'base64');
  await write('sales.json', JSON.stringify({ total: 1 }));
  // A folder with what the files list skips: a hidden file, an ignored
  // tree, an empty folder. Moving it must keep all of them.
  await write('site/page.html', '<p>site</p>');
  const projectDir = join(data, 'projects', pid);
  writeFileSync(join(projectDir, 'site/.notes'), 'hidden');
  mkdirSync(join(projectDir, 'site/dist'), { recursive: true });
  writeFileSync(join(projectDir, 'site/dist/app.js'), 'go()');
  mkdirSync(join(projectDir, 'site/empty'), { recursive: true });
  const api = async (path) => (await fetch(`${BASE}/api/projects/${pid}${path}`)).json();
  const fileText = async (path) => (await fetch(`${BASE}/api/projects/${pid}/raw/${path}`)).text();
  const paths = async () => (await api('/files')).files.map((f) => f.path).sort();

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
  await context.addInitScript(filesOpen);
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: BASE });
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
  const toast = page.getByTestId('files-toast');
  const row = (path) => page.locator(`[data-testid="file-row"][data-path="${path}"]`);
  const folder = (path) => page.locator(`[data-testid="folder-row"][data-path="${path}"]`);
  const rowMenu = async (path, item) => {
    await row(path).hover();
    await page.locator('.file-row', { has: row(path) }).getByTestId('row-menu').click();
    await page.getByTestId(item).click();
  };
  const dialog = page.getByTestId('file-dialog');
  const shot = async (name) => {
    for (const scheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: scheme });
      await sleep(150);
      await page.screenshot({ path: join(SHOTS, `${name}-${scheme}.png`) });
    }
    await page.emulateMedia({ colorScheme: 'light' });
  };

  await page.goto(`${BASE}/projects/${pid}`);
  await page.getByTestId('file-tree').waitFor();
  const frame = page.frameLocator('iframe[data-testid="preview"]');
  await frame.locator('#title').waitFor();

  // 1. Folders show closed with a count; a click opens one.
  await folder('docs').waitFor();
  assert.equal(await row('docs/brief.md').count(), 0, 'closed folder hides its files');
  assert.equal(await folder('assets').locator('.file-count').textContent(), '1');
  await folder('docs').click();
  await row('docs/brief.md').waitFor();
  results.tree = 'ok';

  // 2. Upload by button, then by dropping a file on the panel.
  await page.getByTestId('upload-input').setInputFiles({ name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('hello notes') });
  await toast.filter({ hasText: 'Uploaded 1 file' }).waitFor();
  await row('notes.txt').waitFor();
  const dt = await page.evaluateHandle(() => {
    const d = new DataTransfer();
    d.items.add(new File(['dropped!'], 'dropped.txt', { type: 'text/plain' }));
    return d;
  });
  await page.getByTestId('files-panel').dispatchEvent('dragover', { dataTransfer: dt });
  await page.getByTestId('files-drop').waitFor();
  await page.getByTestId('files-panel').dispatchEvent('drop', { dataTransfer: dt });
  await row('dropped.txt').waitFor();
  assert.equal(await fileText('dropped.txt'), 'dropped!');
  assert.equal(await page.getByTestId('files-drop').count(), 0, 'drop hint gone');
  results.upload = 'button and drop';

  // 3. New folder, then rename, move, copy path, download, new tab.
  await page.getByTestId('files-new').click();
  await page.getByTestId('files-new-folder').click();
  await page.getByTestId('file-dialog-name').fill('refs');
  await page.getByTestId('file-dialog-confirm').click();
  await folder('refs').waitFor();
  assert.deepEqual((await api('/folders')).folders, ['assets', 'docs', 'refs', 'site', 'site/empty']);
  await rowMenu('notes.txt', 'row-rename');
  await page.getByTestId('file-dialog-name').fill('notes-2.txt');
  await page.getByTestId('file-dialog-confirm').click();
  await row('notes-2.txt').waitFor();
  await rowMenu('notes-2.txt', 'row-move');
  await page.getByTestId('file-dialog-dest').selectOption('refs');
  await page.getByTestId('file-dialog-confirm').click();
  await toast.filter({ hasText: 'Moved 1 file(s) to refs' }).waitFor();
  assert.ok((await paths()).includes('refs/notes-2.txt'));
  await row('refs/notes-2.txt').waitFor();
  await rowMenu('refs/notes-2.txt', 'row-copy-path');
  await toast.filter({ hasText: 'Copied refs/notes-2.txt' }).waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), 'refs/notes-2.txt');
  await rowMenu('refs/notes-2.txt', 'row-copy-full-path');
  await until(async () => (await page.evaluate(() => navigator.clipboard.readText())).endsWith(`/projects/${pid}/refs/notes-2.txt`), 'full path copied');
  let download = page.waitForEvent('download');
  await rowMenu('refs/notes-2.txt', 'row-download');
  assert.equal((await download).suggestedFilename(), 'notes-2.txt');
  let popup = page.waitForEvent('popup');
  await rowMenu('refs/notes-2.txt', 'row-new-tab');
  const tab = await popup;
  assert.match(tab.url(), /\/raw\/refs\/notes-2\.txt$/);
  await tab.close();
  results.rowMenu = 'rename, move, copy path, full path, download, new tab';

  // 4. Paste as a text file; selection: ZIP, then delete with a confirm.
  await page.getByTestId('files-new').click();
  await page.getByTestId('files-paste').click();
  await page.getByTestId('file-dialog-name').fill('pasted.txt');
  await page.getByTestId('file-dialog-text').fill('pasted words');
  await page.getByTestId('file-dialog-confirm').click();
  await row('pasted.txt').waitFor();
  assert.equal(await fileText('pasted.txt'), 'pasted words');
  for (const p of ['pasted.txt', 'dropped.txt']) {
    await row(p).hover();
    await page.locator('.file-row', { has: row(p) }).getByTestId('file-check').check();
  }
  await page.getByTestId('files-selection').filter({ hasText: '2 selected' }).waitFor();
  download = page.waitForEvent('download');
  await page.getByTestId('selection-zip').click();
  assert.equal((await download).suggestedFilename(), 'Tea Shop.zip');
  await page.getByTestId('selection-delete').click();
  await dialog.getByText('Move 2 file(s) to the Trash?').waitFor();
  assert.equal((await page.getByTestId('file-dialog-confirm').textContent()).trim(), 'Move to Trash');
  await page.getByTestId('file-dialog-confirm').click();
  await until(async () => !(await paths()).includes('pasted.txt') && !(await paths()).includes('dropped.txt'), 'selection deleted');
  await until(async () => (await page.getByTestId('files-selection').count()) === 0, 'selection cleared');
  await toast.filter({ hasText: 'Moved 2 item(s) to the Trash' }).waitFor();
  const trashed = () => readdirSync(trash).flatMap((slot) => readdirSync(join(trash, slot))).sort();
  assert.deepEqual(trashed(), ['dropped.txt', 'pasted.txt'], 'both in the Trash');
  results.selection = 'zip and delete to the Trash';

  // No Trash here (#449): the first file went, the second is refused with
  // nothing changed. The dialog asks before the rest goes for good, and
  // only then sends `?permanent=true`.
  await write('keep-a.txt', 'a');
  await write('keep-b.txt', 'b');
  await write('keep-c.txt', 'c');
  await row('keep-c.txt').waitFor();
  const sent = [];
  await page.route(`**/api/projects/${pid}/files/keep-*`, (route) => {
    const url = new URL(route.request().url());
    if (route.request().method() !== 'DELETE') return route.fallback();
    sent.push(url.pathname.split('/').pop() + url.search);
    if (url.pathname.endsWith('keep-b.txt') && !url.search) {
      return route.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ error: { code: 'TRASH_UNAVAILABLE', message: 'the trash is not available here; nothing was deleted' } }) });
    }
    return route.fallback();
  });
  for (const p of ['keep-a.txt', 'keep-b.txt', 'keep-c.txt']) {
    await row(p).hover();
    await page.locator('.file-row', { has: row(p) }).getByTestId('file-check').check();
  }
  await page.getByTestId('selection-delete').click();
  await page.getByTestId('file-dialog-confirm').click();
  await dialog.getByText('The Trash is not available here. Delete 2 item(s) permanently? This cannot be undone.').waitFor();
  assert.deepEqual(sent, ['keep-a.txt', 'keep-b.txt'], 'stops at the one the Trash refused');
  assert.ok((await paths()).includes('keep-b.txt') && (await paths()).includes('keep-c.txt'), 'nothing more deleted before the answer');
  assert.equal((await page.getByTestId('file-dialog-confirm').textContent()).trim(), 'Delete permanently');
  await page.getByTestId('file-dialog-confirm').click();
  await until(async () => !(await paths()).some((p) => p.startsWith('keep-')), 'the rest deleted for good');
  assert.deepEqual(sent.slice(2), ['keep-b.txt?permanent=true', 'keep-c.txt?permanent=true']);
  assert.ok(!trashed().includes('keep-b.txt') && trashed().includes('keep-a.txt'));
  await page.unroute(`**/api/projects/${pid}/files/keep-*`);
  results.noTrash = 'asks, then deletes the rest for good';

  // 5. Search, by-kind view with a filter, breadcrumb into a folder.
  await page.getByTestId('files-search').fill('logo');
  await row('assets/logo.png').waitFor();
  assert.equal(await page.locator('[data-testid="file-row"]').count(), 1);
  await page.getByTestId('files-search').fill('');
  await page.getByTestId('files-view-kind').click();
  await until(async () => (await page.getByTestId('kind-group').count()) >= 3, 'kind groups');
  await shot('files-by-kind');
  await page.getByTestId('kind-filter').getByText('Images').click();
  await until(async () => (await page.getByTestId('kind-group').count()) === 1, 'filtered to images');
  await page.getByTestId('kind-filter').getByText('Images').click();
  await page.getByTestId('files-view-tree').click();
  await folder('refs').dblclick();
  await page.getByTestId('files-crumbs').waitFor();
  await row('refs/notes-2.txt').waitFor();
  assert.equal(await row('index.html').count(), 0, 'scoped to the folder');
  await page.getByTestId('files-crumbs').getByText('Project').click();
  await row('index.html').waitFor();
  results.views = 'search, kind filter, breadcrumb';

  // 6. Folder move keeps every file in it, then folder delete, both
  // through the folder menu.
  await folder('site').hover();
  await page.locator('.file-row', { has: folder('site') }).getByTestId('row-menu').click();
  await page.getByTestId('row-move-folder').click();
  await page.getByTestId('file-dialog-dest').selectOption('refs');
  await page.getByTestId('file-dialog-confirm').click();
  await toast.filter({ hasText: 'Moved 1 file(s) to refs' }).waitFor();
  assert.ok(!existsSync(join(projectDir, 'site')), 'old folder gone');
  assert.equal(readFileSync(join(projectDir, 'refs/site/page.html'), 'utf8'), '<p>site</p>');
  assert.equal(readFileSync(join(projectDir, 'refs/site/.notes'), 'utf8'), 'hidden');
  assert.equal(readFileSync(join(projectDir, 'refs/site/dist/app.js'), 'utf8'), 'go()');
  assert.ok(statSync(join(projectDir, 'refs/site/empty')).isDirectory(), 'empty folder kept');
  results.folderMove = 'hidden, ignored and empty kept';
  await folder('refs').hover();
  await page.locator('.file-row', { has: folder('refs') }).getByTestId('row-menu').click();
  await page.getByTestId('row-delete-folder').click();
  await dialog.getByText('Move the folder refs and everything in it to the Trash?').waitFor();
  await page.getByTestId('file-dialog-confirm').click();
  await until(async () => !(await api('/folders')).folders.includes('refs'), 'folder deleted');
  await toast.filter({ hasText: 'Moved folder refs to the Trash' }).waitFor();
  assert.ok(trashed().includes('refs'), 'the folder in the Trash');
  results.folderDelete = 'ok';

  // 7. Markdown: split view, auto-save, preview; New document (Ctrl+T).
  await row('docs/brief.md').click();
  await page.getByTestId('markdown-view').waitFor();
  await page.getByTestId('md-mode-split').click();
  await page.getByTestId('md-editor').fill('# Brief v2\n\n- calm\n- warm\n');
  await page.getByTestId('md-status').filter({ hasText: 'Auto-saved' }).waitFor();
  assert.equal(await fileText('docs/brief.md'), '# Brief v2\n\n- calm\n- warm\n');
  await page.getByTestId('md-preview').locator('h1', { hasText: 'Brief v2' }).waitFor();
  await shot('markdown-split');
  await page.getByTestId('md-mode-preview').click();
  assert.equal(await page.getByTestId('md-editor').count(), 0);
  await page.evaluate(() => document.activeElement?.blur());
  await page.keyboard.press('Control+t');
  await page.getByTestId('tab-launcher-menu').waitFor();
  await page.getByTestId('launch-new-document').click();
  await page.getByTestId('file-dialog-name').fill('Launch plan');
  await page.getByTestId('file-dialog-confirm').click();
  await page.locator('.tab.active', { hasText: 'Launch-plan.md' }).waitFor();
  await page.getByTestId('md-preview').locator('h2', { hasText: 'Goal' }).waitFor();
  assert.match(await fileText('Launch-plan.md'), /^# Launch plan\n\n## Goal/);
  results.markdown = 'split, auto-save, preview, new document';

  // 8. Sketch: draw, auto-save, undo (Ctrl+Z), text, send to chat.
  await page.getByTestId('files-new').click();
  await page.getByTestId('files-new-sketch').click();
  await page.getByTestId('sketch-view').waitFor();
  const canvas = page.getByTestId('draw-canvas');
  await canvas.waitFor();
  let b = await canvas.boundingBox();
  await page.mouse.move(b.x + 50, b.y + 50);
  await page.mouse.down();
  await page.mouse.move(b.x + 200, b.y + 120, { steps: 6 });
  await page.mouse.up();
  const sketchFile = 'sketches/sketch.sketch.json';
  await until(async () => JSON.parse(await fileText(sketchFile)).strokes.length === 1, 'sketch saved');
  await page.evaluate(() => document.activeElement?.blur());
  await page.keyboard.press('Control+z');
  await until(async () => JSON.parse(await fileText(sketchFile)).strokes.length === 0, 'undo saved');
  await page.keyboard.press('Control+Shift+z');
  await until(async () => JSON.parse(await fileText(sketchFile)).strokes.length === 1, 'redo saved');
  await page.getByTestId('draw-text').click();
  // Two labels typed with the keyboard, no click into the field: each new
  // field must take the focus (the `autofocus` attribute works once a
  // page, QA-094).
  for (const [label, y] of [['Hero', 220], ['Footer', 260]]) {
    await page.mouse.click(b.x + 100, b.y + y);
    await until(async () => page.evaluate(() => document.activeElement?.dataset.testid === 'draw-text-input'), `${label} field focused`);
    await page.keyboard.type(label);
    await page.keyboard.press('Enter');
    await until(async () => JSON.parse(await fileText(sketchFile)).strokes.some((s) => s.text === label), `${label} mark saved`);
  }
  await shot('sketch');
  await page.getByTestId('sketch-to-chat').click();
  await page.getByTestId('attachment-chip').waitFor();
  // The chip shows before the panel refetches its list; the PNG's row then
  // lands above the rows below and pushes them down, so a click on one of
  // them right away hits the row above it (CI: pitch.pptx for report.pdf).
  await page.locator('[data-testid="file-row"][data-path^="sketches/sketch-"][data-path$=".png"]').waitFor();
  assert.ok((await paths()).some((p) => p.startsWith('sketches/sketch-') && p.endsWith('.png')), 'sketch PNG stored');
  results.sketch = 'draw, undo, redo, text, to chat';

  // 8b. Two writers (#438): an editor's save from a copy older than the
  // file is refused and asks (Reload / Save anyway); one made as the
  // editor goes keeps its text beside the file. Never written over.
  {
    const NOTES = '# Notes\n\nline one\n';
    const B_TEXT = '# Notes\n\nline one\n\nWINDOW-B important paragraph\n';
    await write('notes.md', NOTES);
    const putTo = (p) => (u, r) => r.method() === 'PUT' && decodeURIComponent(new URL(u).pathname).endsWith(`/content/${p}`);
    // Holds this page's next save of `p` until `release()`: the other
    // writer lands meanwhile, whatever the runner's speed.
    const holdSave = async (pg, p) => {
      let release;
      const gate = new Promise((r) => { release = r; });
      let held = false;
      let heldUrl;
      let passed;
      const through = new Promise((r) => { passed = r; });
      const handler = async (route) => {
        if (held || !putTo(p)(route.request().url(), route.request())) return route.fallback();
        held = true;
        heldUrl = route.request().url();
        await gate;
        // Straight on (loopback): the context's handler is not asked again.
        await route.continue();
        passed();
      };
      await pg.route('**/content/**', handler);
      return {
        reached: () => until(async () => held, `save of ${p} sent`),
        url: () => heldUrl,
        // Lets it through, then stops holding (after: an unroute while a
        // route waits handles it twice).
        release: async () => { release(); await through; await pg.unroute('**/content/**', handler); },
      };
    };
    const putAnyway = (p, body) => fetch(`${BASE}/api/projects/${pid}/content/${p.split('/').map(encodeURIComponent).join('/')}`, { method: 'PUT', headers: { 'if-match': '*' }, body });

    await row('notes.md').waitFor();
    await row('notes.md').click();
    await page.getByTestId('md-mode-editor').click();
    const editorA = page.getByTestId('md-editor');
    await until(async () => (await editorA.inputValue()) === NOTES, 'A opened notes.md');
    const pageB = await context.newPage();
    pageB.on('pageerror', (e) => { pageErrors.push(e.message); log('page B error:', e.message); });
    await pageB.goto(`${BASE}/projects/${pid}`);
    await pageB.locator('[data-testid="file-row"][data-path="notes.md"]').click();
    await pageB.getByTestId('md-mode-editor').click();
    const editorB = pageB.getByTestId('md-editor');
    await until(async () => (await editorB.inputValue()) === NOTES, 'B opened notes.md');

    // A types; its save waits while B's goes first, from the same copy.
    let hold = await holdSave(page, 'notes.md');
    await editorA.fill(`${NOTES} WINDOW-A`);
    await editorA.blur();
    await hold.reached();
    await editorB.fill(B_TEXT);
    await editorB.blur();
    await pageB.getByTestId('md-status').filter({ hasText: 'Auto-saved' }).waitFor();
    await hold.release();
    await page.getByTestId('md-save-changed').waitFor();
    assert.equal(await fileText('notes.md'), B_TEXT, "B's paragraph stays");
    assert.equal(await editorA.inputValue(), `${NOTES} WINDOW-A`, "A's typing stays on screen");
    assert.notEqual((await page.getByTestId('md-status').textContent()).trim(), 'Auto-saved', 'never says saved');
    // Reload: B's copy, A's typing dropped; the next save goes over it.
    await page.getByTestId('md-save-reload').click();
    await until(async () => (await editorA.inputValue()) === B_TEXT, 'A reloaded');
    assert.equal(await page.getByTestId('md-save-changed').count(), 0);
    await editorA.fill(`${B_TEXT}A after reload\n`);
    await editorA.blur();
    await until(async () => (await fileText('notes.md')) === `${B_TEXT}A after reload\n`, 'saved over the copy reloaded');
    await pageB.close();

    // The agent writes while A types: Save anyway writes A's text.
    hold = await holdSave(page, 'notes.md');
    await editorA.fill('A wins\n');
    await editorA.blur();
    await hold.reached();
    assert.equal((await putAnyway('notes.md', 'agent text\n')).status, 200);
    await hold.release();
    await page.getByTestId('md-save-changed').waitFor();
    assert.equal(await fileText('notes.md'), 'agent text\n');
    await page.getByTestId('md-save-anyway').click();
    await until(async () => (await fileText('notes.md')) === 'A wins\n', 'Save anyway wrote');
    await page.getByTestId('md-save-changed').waitFor({ state: 'detached' });

    // The agent writes while A types, and A leaves before the conflict can
    // show: A's text is kept beside the file, the agent's stays.
    hold = await holdSave(page, 'notes.md');
    await editorA.fill('A typed then left\n');
    await editorA.blur();
    await hold.reached();
    assert.equal((await putAnyway('notes.md', 'agent again\n')).status, 200);
    await row('docs/brief.md').click();
    await page.getByTestId('markdown-view').waitFor();
    await hold.release();
    await until(async () => (await paths()).includes('notes (unsaved copy).md'), 'unsaved copy kept');
    assert.equal(await fileText('notes%20(unsaved%20copy).md'), 'A typed then left\n');
    assert.equal(await fileText('notes.md'), 'agent again\n');
    await page.getByTestId('notice').filter({ hasText: 'notes (unsaved copy).md' }).waitFor();

    // A leaves before its typing was saved: no blur (a script's click
    // moves no focus), no timer yet. The save the leaving makes asks for a
    // copy itself: refused, nothing would send it again.
    await write('leave.md', 'first\n');
    await row('leave.md').waitFor();
    await row('leave.md').click();
    await page.getByTestId('md-mode-editor').click();
    await until(async () => (await editorA.inputValue()) === 'first\n', 'A opened leave.md');
    hold = await holdSave(page, 'leave.md');
    await editorA.fill('A left at once\n');
    await row('docs/brief.md').evaluate((el) => el.click());
    await hold.reached();
    assert.ok(hold.url().includes('onConflict=copy'), `the save made as A left asks for a copy: ${hold.url()}`);
    assert.equal((await putAnyway('leave.md', 'agent on leave\n')).status, 200);
    await page.getByTestId('markdown-view').waitFor();
    await hold.release();
    await until(async () => (await paths()).includes('leave (unsaved copy).md'), 'copy kept on leaving');
    assert.equal(await fileText('leave%20(unsaved%20copy).md'), 'A left at once\n');
    assert.equal(await fileText('leave.md'), 'agent on leave\n');
    results.twoWriters = 'conflict, reload, save anyway, kept copy (late and on leaving)';

    // Sketch: a write from outside shows while nothing is drawn; drawn
    // over a newer copy, the save asks.
    const sk = 'sketches/sketch.sketch.json';
    await row(sk).click();
    await page.getByTestId('sketch-view').waitFor();
    const before = JSON.parse(await fileText(sk));
    let sketchPuts = 0;
    const countPuts = (r) => { if (putTo(sk)(r.url(), r)) sketchPuts += 1; };
    page.on('request', countPuts);
    const outside = { ...before, strokes: [...before.strokes, { pen: 'box', color: '#ef4444', points: [[10, 10], [60, 60]] }] };
    assert.equal((await putAnyway(sk, JSON.stringify(outside, null, 2))).status, 200);
    await sleep(1500); // past the autosave delay: a reload must not save
    assert.equal(sketchPuts, 0, 'a reload is no change to save');
    page.off('request', countPuts);
    const box = await page.getByTestId('draw-canvas').boundingBox();
    await page.getByTestId('draw-pen').click();
    const stroke = async (y) => {
      await page.mouse.move(box.x + 40, box.y + y);
      await page.mouse.down();
      await page.mouse.move(box.x + 160, box.y + y + 30, { steps: 5 });
      await page.mouse.up();
    };
    await stroke(300);
    await until(async () => JSON.parse(await fileText(sk)).strokes.length === outside.strokes.length + 1, 'drawn over the copy reloaded');
    hold = await holdSave(page, sk);
    await stroke(360);
    await hold.reached();
    assert.equal((await putAnyway(sk, JSON.stringify(before))).status, 200);
    await hold.release();
    await page.getByTestId('sketch-save-changed').waitFor();
    assert.deepEqual(JSON.parse(await fileText(sk)), before, 'the newer copy stays');
    await page.getByTestId('sketch-save-reload').click();
    await page.getByTestId('sketch-save-changed').waitFor({ state: 'detached' });
    results.sketchWriters = 'reload from outside, conflict, reload';
  }

  // 9. PDF shows inline; Office files offer download and new tab.
  await row('report.pdf').click();
  await page.getByTestId('doc-frame').waitFor();
  await row('slides.pptx').click();
  await page.getByTestId('doc-unavailable').waitFor();
  download = page.waitForEvent('download');
  await page.getByTestId('doc-download').click();
  assert.equal((await download).suggestedFilename(), 'slides.pptx');
  await row('pitch.pptx').click();
  await page.getByTestId('office-text').getByText('Prices & hours').waitFor();
  await page.getByTestId('office-text').getByText('Slide 2').waitFor();
  results.docViewer = 'pdf inline, office text, office download';

  // 10. Screenshot of the page: clipboard, chat, PNG.
  await row('index.html').click();
  await frame.locator('#title').waitFor();
  await pickTool(page, 'screenshot-copy');
  await toast.filter({ hasText: 'Screenshot copied' }).waitFor();
  const clipTypes = await page.evaluate(async () => (await navigator.clipboard.read()).flatMap((i) => i.types));
  assert.ok(clipTypes.includes('image/png'), `clipboard holds an image: ${clipTypes}`);
  await pickTool(page, 'screenshot-chat');
  await toast.filter({ hasText: 'Screenshot goes with the next message' }).waitFor();
  // Its folder row lands above deck.html, clicked below (see the sketch).
  await folder('screenshots').waitFor();
  const shotFile = (await paths()).find((p) => p.startsWith('screenshots/') && p.endsWith('.png'));
  assert.ok(shotFile, 'screenshot stored');
  const shotPng = Buffer.from(await (await fetch(`${BASE}/api/projects/${pid}/raw/${shotFile}`)).arrayBuffer());
  assert.equal(shotPng.subarray(1, 4).toString(), 'PNG');
  assert.equal(await page.getByTestId('attachment-chip').count(), 2, 'sketch and screenshot attached');
  download = page.waitForEvent('download');
  await pickTool(page, 'screenshot-save');
  assert.equal((await download).suggestedFilename(), 'index.png');
  results.screenshot = 'clipboard, chat, png';

  // 11. Speaker notes: edit and save into the deck; present modes.
  await row('deck.html').click();
  const counter = page.getByTestId('deck-counter');
  await until(async () => (await counter.textContent()) === '1 / 3', 'deck ready');
  await page.getByTestId('deck-next').click();
  await until(async () => (await counter.textContent()) === '2 / 3', 'slide 2');
  await page.getByTestId('deck-notes').click();
  await page.getByTestId('notes-edit').click();
  await page.getByTestId('notes-input').fill('Pause here & smile');
  // The agent rewrites the deck meanwhile: the preview reloads (the deck
  // gone for a moment, then back on slide 2), the note typed stays (QA-095).
  await frame.locator('body').evaluate(() => { window.__beforeRewrite = true; });
  await fetch(`${BASE}/api/projects/${pid}/files`, json({ name: 'deck.html', content: (await fileText('deck.html')) + '\n<!-- agent -->\n', overwrite: true }));
  await until(async () => (await frame.locator('body').evaluate(() => !window.__beforeRewrite).catch(() => false)), 'the deck reloaded');
  await until(async () => (await counter.textContent()) === '2 / 3', 'back on slide 2');
  assert.equal(await page.getByTestId('notes-input').inputValue(), 'Pause here & smile', 'the note typed kept over a reload');
  await page.getByTestId('notes-save').click();
  await page.getByTestId('notes-text').filter({ hasText: 'Pause here & smile' }).waitFor();
  assert.match(await fileText('deck.html'), /<aside class="notes">Pause here &amp; smile<\/aside><\/section>/);
  const deckHistory = await api('/files/deck.html/versions');
  assert.equal(deckHistory.versions[deckHistory.versions.length - 1].label, 'Notes · slide 2');
  // The save reloads the preview (file-changed); the slide stays.
  await sleep(1200);
  await until(async () => (await counter.textContent()) === '2 / 3', 'reload keeps the slide');
  // A note being edited goes when another file shows: back on the deck,
  // the same slide shows no editor (QA-095 keeps it over a reload only).
  await page.getByTestId('notes-edit').click();
  await page.getByTestId('notes-input').fill('Not saved');
  await row('index.html').click();
  await page.locator('.tab.active', { hasText: 'index.html' }).waitFor();
  await page.getByTestId('speaker-notes').waitFor({ state: 'detached' });
  await row('deck.html').click();
  await until(async () => (await counter.textContent()) === '2 / 3', 'deck back on slide 2');
  await page.getByTestId('notes-text').filter({ hasText: 'Pause here & smile' }).waitFor();
  assert.equal(await page.getByTestId('notes-input').count(), 0, 'no editor left over from before');
  results.speakerNotes = 'edited and saved';

  await page.getByTestId('deck-present-menu').click();
  await page.getByTestId('present-fullscreen').click();
  await until(async () => (await page.getByTestId('preview-pane').getAttribute('class')).includes('presenting'), 'present fullscreen');
  // The browser draws only the fullscreen element over the page (the top
  // layer): a slide button's tip shows inside it, not in `body` under it.
  // Out of fullscreen, it is back in `body`.
  const tipHost = () =>
    page.evaluate(() => {
      const tip = document.querySelector('[data-testid=tooltip]');
      const full = document.fullscreenElement;
      return {
        shown: !!tip && tip.classList.contains('shown'),
        full: full?.dataset.testid ?? null,
        inFull: !!full && full.contains(tip),
        inBody: tip?.parentElement === document.body,
      };
    });
  // `until` here takes any truthy value: each check gives a boolean.
  await until(async () => (await tipHost()).full === 'preview-pane', 'the pane is fullscreen');
  await page.getByTestId('deck-next').hover();
  await until(async () => {
    const h = await tipHost();
    return h.shown && h.inFull;
  }, 'a slide button tip shows in the fullscreen pane');
  await page.mouse.move(5, 5);
  await page.keyboard.press('Escape');
  await until(async () => !(await page.getByTestId('preview-pane').getAttribute('class')).includes('presenting'), 'Esc leaves');
  // A browser leaves fullscreen on Esc by itself; headless Chromium does not.
  await page.evaluate(() => document.fullscreenElement && document.exitFullscreen());
  await until(async () => (await tipHost()).full === null, 'fullscreen left');
  await page.getByTestId('deck-next').hover();
  await until(async () => {
    const h = await tipHost();
    return h.shown && h.inBody;
  }, 'out of fullscreen the tip is back in body');
  await page.mouse.move(5, 5);
  popup = page.waitForEvent('popup');
  await page.getByTestId('deck-present-menu').click();
  await page.getByTestId('present-new-tab').click();
  const deckTab = await popup;
  assert.match(deckTab.url(), /\/raw\/deck\.html$/);
  await deckTab.close();
  popup = page.waitForEvent('popup');
  await page.getByTestId('deck-present-menu').click();
  await page.getByTestId('present-presenter').click();
  const presenter = await popup;
  await presenter.getByTestId('presenter').waitFor();
  const pCounter = presenter.getByTestId('presenter-counter');
  presenter.on('pageerror', (e) => pageErrors.push(e.message));
  await until(async () => (await pCounter.textContent()) === '2 / 3', 'presenter starts on the shown slide');
  await presenter.getByTestId('presenter-notes').getByText('Pause here & smile').waitFor();
  await presenter.getByTestId('presenter-next').click();
  await until(async () => (await pCounter.textContent()) === '3 / 3', 'presenter next');
  await until(async () => (await counter.textContent()) === '3 / 3', 'Studio follows the presenter');
  await presenter.getByTestId('presenter-end').waitFor();
  await presenter.screenshot({ path: join(SHOTS, 'presenter-light.png') });
  await presenter.emulateMedia({ colorScheme: 'dark' });
  await sleep(150);
  await presenter.screenshot({ path: join(SHOTS, 'presenter-dark.png') });
  await presenter.keyboard.press('r');
  await until(async () => (await pCounter.textContent()) === '1 / 3', 'R resets the presenter');
  await until(async () => (await counter.textContent()) === '1 / 3', 'Studio follows the reset');
  await presenter.close();
  await page.keyboard.press('Escape');
  await page.getByTestId('deck-next').click();
  await until(async () => (await counter.textContent()) === '2 / 3', 'slide 2 again');
  await page.evaluate(() => document.activeElement?.blur());
  await page.keyboard.press('r');
  await until(async () => (await counter.textContent()) === '1 / 3', 'R goes back to the first slide');
  results.present = 'fullscreen, new tab, presenter in sync, R';

  // 12. Export: Markdown file, this file's actions, save as template,
  // handoff with options.
  await page.locator('.tab', { hasText: 'Launch-plan.md' }).locator('.tab-name').click();
  await page.getByTestId('export').click();
  download = page.waitForEvent('download');
  await page.getByTestId('export-md').click();
  assert.equal((await download).suggestedFilename(), 'Launch-plan.md');
  assert.equal(await page.getByTestId('export-menu').count(), 0, 'menu closed');
  await page.getByTestId('export').click();
  await page.getByTestId('export-md').waitFor();
  assert.equal(await page.getByTestId('export-pdf').count(), 0, 'PDF offered for a Markdown file');
  assert.equal(await page.getByTestId('save-template').isDisabled(), true, 'template needs a page');
  // Esc closes the menu (QA-004).
  await page.keyboard.press('Escape');
  await page.getByTestId('export-menu').waitFor({ state: 'hidden' });
  await page.locator('.tab', { hasText: 'index.html' }).locator('.tab-name').click();
  await frame.locator('#title').waitFor();
  await page.getByTestId('export').click();
  popup = page.waitForEvent('popup');
  await page.getByTestId('file-new-tab').click();
  await (await popup).close();
  // The save-as-template dialog: a named modal over the page whose name
  // field holds the focus; Esc, ×, Cancel and the backdrop each close it
  // and save nothing.
  const templateDialog = page.getByTestId('template-dialog');
  const openTemplate = async () => {
    await page.getByTestId('export').click();
    await page.getByTestId('save-template').click();
    await templateDialog.waitFor();
  };
  await openTemplate();
  assert.equal(await templateDialog.getAttribute('aria-modal'), 'true');
  assert.equal(await page.getByRole('dialog', { name: 'Save as template' }).count(), 1, 'the dialog is named by its title');
  await until(() => page.evaluate(() => document.activeElement?.dataset.testid === 'template-name'), 'name field focused');
  // The name is picked whole: typing replaces it.
  await until(() => page.evaluate(() => {
    const el = document.activeElement;
    return el.value.length > 0 && el.selectionStart === 0 && el.selectionEnd === el.value.length;
  }), 'name selected');
  await page.keyboard.type('Not saved');
  assert.equal(await page.getByTestId('template-name').inputValue(), 'Not saved');
  await page.keyboard.press('Escape');
  await templateDialog.waitFor({ state: 'detached' });
  // Esc with the focus on a button closes it too; Tab stays inside.
  await openTemplate();
  await templateDialog.getByRole('button', { name: 'Cancel' }).focus();
  for (let i = 0; i < 4; i++) await page.keyboard.press('Tab');
  assert.ok(await templateDialog.evaluate((d) => d.contains(document.activeElement)), 'Tab goes round the dialog');
  await templateDialog.getByRole('button', { name: 'Cancel' }).focus();
  await page.keyboard.press('Escape');
  await templateDialog.waitFor({ state: 'detached' });
  for (const close of [
    () => templateDialog.getByRole('button', { name: 'Close' }).click(),
    () => templateDialog.getByRole('button', { name: 'Cancel' }).click(),
    () => page.locator('.modal-backdrop').click({ position: { x: 5, y: 5 } }),
  ]) {
    await openTemplate();
    await close();
    await templateDialog.waitFor({ state: 'detached' });
  }
  assert.ok(
    !JSON.stringify(await (await fetch(`${BASE}/api/design-templates`)).json()).includes('not-saved'),
    'a closed dialog saves nothing',
  );
  await openTemplate();
  await page.getByTestId('template-name').fill(' ');
  assert.equal(await page.getByTestId('template-save').isDisabled(), true, 'Save needs a name');
  await page.getByTestId('template-name').fill('Tea Landing');
  await page.getByTestId('template-description').fill('Calm tea page');
  await page.getByTestId('template-save').click();
  await page.getByTestId('export-status').filter({ hasText: 'Tea Landing' }).waitFor();
  const templates = await (await fetch(`${BASE}/api/design-templates`)).json();
  assert.ok(JSON.stringify(templates).includes('my-tea-landing'), 'template listed');
  await page.getByTestId('export').click();
  await page.getByTestId('handoff-options').click();
  await page.getByTestId('handoff-framework').selectOption('react');
  await until(async () => (await page.getByTestId('handoff-prompt').inputValue()).includes('Build it with React.'), 'prompt names React');
  await shot('handoff-dialog');
  await page.getByTestId('handoff-go').click();
  await page.getByTestId('terminal-tab').waitFor();
  assert.match(await page.evaluate(() => navigator.clipboard.readText()), /Build it with React\./);
  results.export = 'markdown, file actions, template, handoff options';

  // 12b. Image as JPEG and editable PPTX go through the local Chrome when
  // there is one; without it the export says so (decisions.md #2).
  const tryExport = async (testid, file) => {
    await page.locator('.tab', { hasText: file }).locator('.tab-name').click();
    await page.getByTestId('export').click();
    if (testid !== 'export-html') await page.getByTestId(testid.startsWith('export-pptx') ? 'export-powerpoint' : 'export-image').click();
    const dl = page.waitForEvent('download', { timeout: 60_000 }).catch(() => null);
    await page.getByTestId(testid).click();
    const status = page.getByTestId('export-status');
    await until(async () => /Exported|Saved|Đã|failed|Chrome/i.test(await status.textContent()) && !/Exporting/.test(await status.textContent()), `${testid} done`, 60_000);
    const text = await status.textContent();
    const got = await Promise.race([dl, sleep(500).then(() => null)]);
    return got ? `download ${got.suggestedFilename()}` : `message: ${text.trim().slice(0, 80)}`;
  };
  results.exportJpeg = await tryExport('export-jpg', 'index.html');
  results.exportWebp = await tryExport('export-webp', 'index.html');
  // A long page's image says in the toast that it was scaled to fit (#450):
  // the daemon's x-od-page-fit header, the answer held to one we write.
  await page.route('**/export/image', (route) => route.fulfill({
    status: 200,
    headers: {
      'content-type': 'image/png',
      'content-disposition': 'attachment; filename="index.png"',
      'x-od-page-fit': 'page=30379; scale=66',
      'x-od-late-content': '1',
    },
    body: Buffer.from('89504e470d0a1a0a', 'hex'),
  }));
  results.exportLongPng = await tryExport('export-png', 'index.html');
  await page.unroute('**/export/image');
  await until(
    async () => /page is 30,379 px tall: image scaled to 66% to fit/.test(await page.getByTestId('export-status').textContent()),
    'the toast names the scale',
  );
  // It says too that the page was still adding content (#691), beside the
  // scale; a PDF, which has no note of its own, as well.
  const mayMiss = async (file, what) => until(
    async () => {
      const text = await page.getByTestId('export-status').textContent();
      return text.includes(file) && /still adding content: some of it may be missing/.test(text);
    },
    what,
  );
  await mayMiss('index.png', 'the toast of a PNG says that content may be missing');
  await page.route('**/export/pdf', (route) => route.fulfill({
    status: 200,
    headers: {
      'content-type': 'application/pdf',
      'content-disposition': 'attachment; filename="index.pdf"',
      'x-od-late-content': '1',
    },
    body: Buffer.from('%PDF-1.4'),
  }));
  await page.getByTestId('export').click();
  await page.getByTestId('export-pdf').click();
  await mayMiss('index.pdf', 'the toast of a PDF says that content may be missing');
  await page.unroute('**/export/pdf');
  // An HTML export names the project files its scripts load, which the file
  // does not hold (#661); a page without such a script exports with no note.
  const pageBefore = await fileText('index.html');
  assert.match(await tryExport('export-html', 'index.html'), /^download index\.html/);
  assert.doesNotMatch(await page.getByTestId('export-status').textContent(), /not in this HTML file/);
  await write('img/menu.png', '<svg/>');
  await write('index.html', `<!doctype html><h1 id="title">Tea house</h1><div id="menu"></div><script>menu.innerHTML = '<img src="img/menu.png">'</script>`);
  assert.match(await tryExport('export-html', 'index.html'), /^download index\.html/);
  await until(
    async () => /files that are not in this HTML file: img\/menu\.png\. Export ZIP/.test(await page.getByTestId('export-status').textContent()),
    'the toast names the file missing',
  );
  await fetch(`${BASE}/api/projects/${pid}/files/img%2Fmenu.png`, { method: 'DELETE' });
  results.exportHtmlMissing = 'named';
  // A picture the project does not have (#693): the file is made all the
  // same, and the toast names the picture, with no advice to export a ZIP.
  await write('index.html', '<!doctype html><h1 id="title">Tea shop</h1><img src="img/tea.png">');
  assert.match(await tryExport('export-html', 'index.html'), /^download index\.html/);
  await until(
    async () => /files that are not in the project: img\/tea\.png/.test(await page.getByTestId('export-status').textContent()),
    'the toast names the picture that is not there',
  );
  assert.doesNotMatch(await page.getByTestId('export-status').textContent(), /ZIP/);
  // An image says it beside what it says of its size.
  await page.route('**/export/image', (route) => route.fulfill({
    status: 200,
    headers: {
      'content-type': 'image/png',
      'content-disposition': 'attachment; filename="index.png"',
      'x-od-page-fit': 'page=30379; scale=66',
      'x-od-absent-files': 'total=1; files=img/tea.png',
    },
    body: Buffer.from('89504e470d0a1a0a', 'hex'),
  }));
  await tryExport('export-png', 'index.html');
  await page.unroute('**/export/image');
  await until(
    async () => /scaled to 66% to fit.*not in the project: img\/tea\.png/.test(await page.getByTestId('export-status').textContent()),
    'the toast of an image names the picture too',
  );
  await write('index.html', pageBefore);
  results.exportAbsent = 'named';
  results.exportPptxEditable = await tryExport('export-pptx-editable', 'deck.html');
  results.exportPptxImages = await tryExport('export-pptx', 'deck.html');
  assert.ok(/download index\.webp|Chrome/.test(results.exportWebp), results.exportWebp);
  assert.ok(/download index\.jpg|Chrome/.test(results.exportJpeg), results.exportJpeg);
  // The two PowerPoint kinds are told apart by name.
  assert.ok(/download deck-editable\.pptx|Chrome/.test(results.exportPptxEditable), results.exportPptxEditable);
  assert.ok(/download deck-images\.pptx|Chrome/.test(results.exportPptxImages), results.exportPptxImages);

  // 12c. Finalize: the label follows DESIGN.md; the agent is asked for it.
  await page.locator('.tab', { hasText: 'index.html' }).locator('.tab-name').click();
  await page.getByTestId('export').click();
  assert.match(await page.getByTestId('finalize').textContent(), /^Finalize design package/);
  const runReq = page.waitForRequest((r) => r.method() === 'POST' && new URL(r.url()).pathname === '/api/runs');
  await page.getByTestId('finalize').click();
  assert.match((await runReq).postDataJSON().message, /^Finalize the design package: write DESIGN\.md/);
  await until(async () => (await page.getByTestId('assistant-msg').last().getAttribute('data-state')) === 'succeeded', 'finalize turn end', 20_000);
  await until(async () => (await (await fetch(`${BASE}/api/projects/${pid}/files`)).json()).files.length > 0, 'files after run');
  await sleep(500);
  await write('DESIGN.md', '# Spec');
  await page.getByTestId('export').click();
  await until(async () => /^Re-finalize DESIGN\.md$/.test((await page.getByTestId('finalize').textContent()).trim()), 'Re-finalize');
  await page.locator('.menu-scrim').click();
  await sleep(50);
  await write('index.html', '<!doctype html><html><body><h1 id="title">Tea house</h1><p>Newer.</p></body></html>');
  await page.getByTestId('export').click();
  await until(async () => /older than the pages/.test(await page.getByTestId('finalize').textContent()), 'stale spec');
  await page.locator('.menu-scrim').click();
  results.finalize = 'prompt sent, labels follow DESIGN.md';

  // 12d. A design system made from this project, then used by it.
  await page.getByTestId('project-menu').click();
  await page.getByTestId('project-ds').click();
  await page.getByTestId('brand-progress').waitFor();
  await page.getByTestId('brand-ready').waitFor({ timeout: 30_000 });
  await shot('brand-ready');
  await page.getByTestId('brand-use').click();
  await toast.filter({ hasText: 'now uses the new design system' }).waitFor();
  const proj = (await (await fetch(`${BASE}/api/projects/${pid}`)).json()).project;
  assert.match(proj.designSystemId, /^user:/);
  assert.equal(await page.getByTestId('brand-ready').count(), 0);
  results.designSystemFromProject = proj.designSystemId;

  // 13. Shortcuts: tabs by Ctrl+PageUp/Down and Ctrl+Alt+arrows, continue
  // in CLI, comment by Ctrl+Enter, draw undo, focus workspace, settings,
  // sidebar.
  await page.locator('.tab', { hasText: 'index.html' }).locator('.tab-name').click();
  await frame.locator('#title').waitFor();
  await page.evaluate(() => document.activeElement?.blur());
  const activeTab = async () => (await page.locator('.tab.active').first().textContent()).trim();
  const before = await activeTab();
  await page.keyboard.press('Control+PageDown');
  await until(async () => (await activeTab()) !== before, 'Ctrl+PageDown');
  await page.keyboard.press('Control+PageUp');
  await until(async () => (await activeTab()) === before, 'Ctrl+PageUp');
  await page.keyboard.press('Control+Alt+ArrowRight');
  await until(async () => (await activeTab()) !== before, 'Ctrl+Alt+Right');
  await page.keyboard.press('Control+Alt+ArrowLeft');
  await until(async () => (await activeTab()) === before, 'Ctrl+Alt+Left');
  await page.evaluate(() => navigator.clipboard.writeText(''));
  await page.keyboard.press('Control+Shift+K');
  await toast.filter({ hasText: 'Prompt copied' }).waitFor();
  assert.match(await page.evaluate(() => navigator.clipboard.readText()), /Implement the design "Tea Shop"/);
  await frame.locator('#title').waitFor();
  await page.getByTestId('comment-mode').click();
  await frame.locator('#title').click();
  await page.getByTestId('comment-note').fill('Bigger title');
  await page.getByTestId('comment-note').press('Control+Enter');
  await page.getByTestId('comment-chip').waitFor();
  await page.getByTestId('comment-mode').click();
  await page.getByTestId('draw-mode').click();
  // The canvas mounts after the click: wait for its box (null until laid out).
  await until(async () => (b = await page.getByTestId('draw-canvas').boundingBox()) && b.width > 0, 'draw canvas laid out');
  await page.mouse.move(b.x + 30, b.y + 30);
  await page.mouse.down();
  await page.mouse.move(b.x + 120, b.y + 80, { steps: 4 });
  await page.mouse.up();
  assert.equal(await page.getByTestId('draw-attach').isDisabled(), false);
  await page.keyboard.press('Control+z');
  await until(async () => page.getByTestId('draw-attach').isDisabled(), 'undo empties the drawing');
  await page.getByTestId('draw-redo').click();
  await until(async () => !(await page.getByTestId('draw-attach').isDisabled()), 'redo');
  await page.getByTestId('draw-mode').click();
  await page.getByTestId('focus-workspace').click();
  await until(async () => (await page.locator('.studio > .chat').isHidden()), 'chat hidden');
  await shot('focus-workspace');
  await page.getByTestId('focus-workspace').click();
  await page.locator('.studio > .chat').waitFor();
  await page.goto(`${BASE}/projects`);
  await page.locator('.sidebar').waitFor();
  const rail = async () => (await page.locator('.sidebar').getAttribute('class')).includes('rail');
  const wasRail = await rail();
  await page.keyboard.press('Control+b');
  await until(async () => (await rail()) !== wasRail, 'Ctrl+B toggles the sidebar');
  await page.keyboard.press('Control+b');
  await page.keyboard.press('Control+,');
  await page.waitForURL(`${BASE}/settings`);
  await page.keyboard.press('?');
  await page.getByTestId('shortcuts').getByText('Continue in CLI').waitFor();
  await page.keyboard.press('Escape');
  results.shortcuts = 'tabs, continue in CLI, comment, undo, focus, sidebar, settings';

  // 14. Vietnamese strings; light and dark shots of the panel and menus.
  await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'vi' }) });
  await page.goto(`${BASE}/projects/${pid}`);
  await page.getByTestId('file-tree').waitFor();
  assert.equal(await page.getByTestId('files-search').getAttribute('placeholder'), 'Tìm file…');
  await row('index.html').hover();
  await page.locator('.file-row', { has: row('index.html') }).getByTestId('row-menu').click();
  await page.getByTestId('row-menu-list').getByText('Mở trong tab mới').waitFor();
  await shot('files-row-menu-vi');
  await page.locator('.menu-scrim').click();
  await page.getByTestId('files-new').click();
  await page.getByTestId('files-new-menu').getByText('Tài liệu mới').waitFor();
  await shot('files-new-menu-vi');
  await page.locator('.menu-scrim').click();
  results.vi = 'ok';

  // 15. A folder's ZIP, and a ZIP of a ticked folder, hold what the panel
  // does not list, and name what they leave out (#662).
  for (const name of ['kit/a.css', 'kit/vendor/lib.css', 'kit/node_modules/p/i.js']) {
    const res = await fetch(`${BASE}/api/projects/${pid}/files`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name, content: 'x' }) });
    assert.equal(res.status, 200, name);
  }
  const kit = page.locator('.file-row', { has: folder('kit') });
  await kit.waitFor();
  const saidNotInZip = () => page.getByTestId('notice').getByText('Không có trong ZIP: kit/node_modules', { exact: true });
  const zipOf = async (click) => {
    const [zip] = await Promise.all([page.waitForEvent('download'), click()]);
    await saidNotInZip().waitFor();
    await page.getByTestId('notice').getByRole('button').click();
    await until(async () => (await saidNotInZip().count()) === 0, 'the note closed');
    return readFileSync(await zip.path()).toString('latin1');
  };
  await kit.hover();
  await kit.getByTestId('row-menu').click();
  let packed = await zipOf(() => page.getByTestId('row-zip-folder').click());
  assert.ok(packed.includes('vendor/lib.css') && !packed.includes('p/i.js'), 'the ZIP of a folder');
  await kit.hover();
  await kit.getByTestId('file-check').check();
  packed = await zipOf(() => page.getByTestId('selection-zip').click());
  assert.ok(packed.includes('kit/vendor/lib.css') && !packed.includes('p/i.js'), 'the ZIP of a ticked folder');
  results.wholeZip = 'ok';

  // 16. Duplicate the project from the files panel: it says it is copying
  // and takes no second click meanwhile (#439); then the copy opens.
  let releaseCopy;
  const copyHeld = new Promise((r) => { releaseCopy = r; });
  let copyPosts = 0;
  await page.route('**/duplicate', async (route) => { copyPosts += 1; await copyHeld; await route.continue(); });
  await page.getByTestId('project-menu').click();
  await page.getByTestId('project-duplicate').click();
  await page.getByTestId('duplicate-progress').waitFor();
  await page.getByTestId('project-menu').click();
  assert.equal(await page.getByTestId('project-duplicate').isDisabled(), true, 'no second Duplicate while one runs');
  await page.keyboard.press('Escape');
  releaseCopy();
  await page.waitForURL((u) => u.pathname.startsWith('/projects/') && !u.pathname.endsWith(pid));
  await page.getByTestId('file-tree').waitFor();
  await row('index.html').waitFor();
  await page.unroute('**/duplicate');
  assert.equal(copyPosts, 1, 'one copy asked for');
  // The copy opened with a full load says once what it does not hold.
  const notInCopy = page.getByTestId('notice').getByText('Không có trong bản sao: kit/node_modules', { exact: true });
  await notInCopy.waitFor();
  const copied = await fetch(page.url().replace('/projects/', '/api/projects/') + '/raw/kit/vendor/lib.css');
  assert.equal(copied.status, 200, 'the copy holds kit/vendor/');
  await page.reload();
  await row('index.html').waitFor();
  assert.equal(await notInCopy.count(), 0, 'said once, not at each load');
  results.duplicate = 'ok';

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(' | ')}`);
  assert.deepEqual(external, [], `external requests: ${external.join(', ')}`);
  results.externalRequests = 0;
  writeFileSync(join(OUT, 'files.json'), JSON.stringify(results, null, 2));
  log('PASS', JSON.stringify(results));
} catch (e) {
  log('FAIL', e.stack || e);
  const pages = browser?.contexts()[0]?.pages() ?? [];
  for (const [i, p] of pages.entries()) {
    await p.screenshot({ path: join(OUT, i === 0 ? 'files-failure.png' : `files-failure-${i}.png`) }).catch(() => {});
  }
  process.exitCode = 1;
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
  rmSync(trash, { recursive: true, force: true });
}
