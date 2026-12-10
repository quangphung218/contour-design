// QA: export (docs/qa/test-plan.md §5). HTML and ZIP always; PDF and PPTX
// through the Chrome on this machine when there is one; what the user sees
// when Chrome is missing, when the project is empty, and with a project
// name that is not a safe file name.

import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { test, run, createProject, until, unzip } from './lib.mjs';

// 1×1 red PNG.
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==', 'base64');
const PAGE = '<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="css/site.css"></head>' +
  '<body><h1 id="title">Quán trà</h1><img id="logo" src="img/logo.png" alt="logo"></body></html>';
const DECK = `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0}.slide{width:1280px;height:720px;font:48px system-ui;padding:40px;box-sizing:border-box}
</style></head><body>
<section class="slide"><h1>Một</h1></section><section class="slide"><h1>Hai</h1></section><section class="slide"><h1>Ba</h1></section>
</body></html>`;
const CHROME = [
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/Applications/Chromium.app/Contents/MacOS/Chromium',
  '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
  '/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser',
].find(existsSync);

async function upload(d, id, path, buf) {
  const form = new FormData();
  const dir = path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '';
  if (dir) form.append('dir', dir);
  form.append('files', new Blob([buf]), path.split('/').pop());
  const r = await fetch(`${d.base}/api/projects/${id}/upload`, { method: 'POST', body: form });
  if (!r.ok) throw new Error(`upload ${path}: ${r.status} ${await r.text()}`);
}

async function studio(newPage, d, name, files, open = 'index.html') {
  const id = await createProject(d, name, files);
  const p = await newPage();
  await p.page.goto(`${d.base}/projects/${id}`);
  await p.page.locator('.file.active, [data-testid="file-row"]', { hasText: open }).first().waitFor();
  return { ...p, id };
}

/** Clicks Export ▸ `item` and returns the download, or the status text when none comes. */
// Formats folded under a group name in the Export menu.
const GROUP = { 'export-png': 'export-image', 'export-jpg': 'export-image', 'export-webp': 'export-image', 'export-pptx': 'export-powerpoint', 'export-pptx-editable': 'export-powerpoint' };

async function exportVia(page, item, timeout = 90_000) {
  await page.getByTestId('export').click();
  if (GROUP[item]) await page.getByTestId(GROUP[item]).click();
  const dl = page.waitForEvent('download', { timeout }).catch(() => null);
  await page.getByTestId(item).click();
  const status = page.getByTestId('export-status');
  await until(async () => {
    const t = (await status.textContent({ timeout: 200 })) || '';
    return t && !/Exporting/i.test(t);
  }, `${item} finished`, timeout);
  const text = (await status.textContent()).trim();
  const got = /failed|error|needs|Chrome/i.test(text) ? null : await dl;
  if (!got) return { text };
  const path = await got.path();
  return { text, name: got.suggestedFilename(), bytes: readFileSync(path) };
}

test('EXP-01', 'Export HTML gives one file that carries its CSS and images inside', async ({ d, newPage }) => {
  const id = await createProject(d, 'Quán trà', { 'index.html': PAGE, 'css/site.css': 'h1{color:rgb(1, 2, 3)}' });
  await upload(d, id, 'img/logo.png', PNG);
  const { page } = await newPage();
  await page.goto(`${d.base}/projects/${id}`);
  await page.frameLocator('[data-testid="preview"]').locator('#title').waitFor();
  const res = await exportVia(page, 'export-html');
  assert.ok(res.bytes, `no download: ${res.text}`);
  const html = res.bytes.toString('utf8');
  assert.match(res.name, /\.html$/);
  assert.ok(!/href="css\/site\.css"/.test(html), 'the stylesheet is still linked, not inlined');
  assert.ok(!/src="img\/logo\.png"/.test(html), 'the image is still a project path, not inlined');
  assert.match(html, /rgb\(1, 2, 3\)|data:text\/css/);
  assert.match(html, /data:image\/png;base64/);
  assert.match(html, /Quán trà/);
});

test('EXP-02', 'Export ZIP holds every file of the project, Vietnamese names included', async ({ d, newPage }) => {
  const files = { 'index.html': PAGE, 'css/site.css': 'h1{}', 'tài-liệu/giới-thiệu.md': '# Giới thiệu' };
  const { page } = await studio(newPage, d, 'Zip me', files);
  const res = await exportVia(page, 'export-zip');
  assert.ok(res.bytes, `no download: ${res.text}`);
  assert.match(res.name, /\.zip$/);
  const entries = await unzip(res.bytes);
  const names = Object.keys(entries).filter((n) => !n.endsWith('/'));
  for (const f of Object.keys(files)) {
    const hit = names.find((n) => n === f || n.endsWith('/' + f) || n.normalize('NFC') === f.normalize('NFC'));
    assert.ok(hit, `zip is missing ${f} (has ${names.join(', ')})`);
  }
  const md = Object.entries(entries).find(([n]) => n.normalize('NFC').endsWith('giới-thiệu.md'));
  assert.equal(md[1].toString('utf8'), '# Giới thiệu');
});

test('EXP-03', 'Export PDF with no usable Chrome tells the user Chrome is needed', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'No chrome', { 'index.html': PAGE });
  const res = await exportVia(page, 'export-pdf', 30_000);
  assert.ok(!res.bytes, 'a PDF downloaded without Chrome');
  assert.match(res.text, /chrome/i, 'the error does not say Chrome is the problem');
}, { daemon: { env: { OD_CHROME_PATH: '/nonexistent/chrome' } } });

test('EXP-04', 'Export PDF of a page gives a real PDF', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'Pdf page', { 'index.html': PAGE });
  const res = await exportVia(page, 'export-pdf');
  assert.ok(res.bytes, `no download: ${res.text}`);
  assert.match(res.name, /\.pdf$/);
  assert.equal(res.bytes.subarray(0, 5).toString(), '%PDF-');
}, { skip: CHROME ? undefined : 'no Chrome, Edge or Chromium on this machine', timeout: 150_000 });

test('EXP-05', 'Export PPTX of a three-slide deck gives three slides', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'Deck export', { 'deck.html': DECK }, 'deck.html');
  const res = await exportVia(page, 'export-pptx');
  assert.ok(res.bytes, `no download: ${res.text}`);
  assert.match(res.name, /\.pptx$/);
  const slides = Object.keys(await unzip(res.bytes)).filter((n) => /^ppt\/slides\/slide\d+\.xml$/.test(n));
  assert.equal(slides.length, 3, `pptx has ${slides.length} slides`);
}, { skip: CHROME ? undefined : 'no Chrome, Edge or Chromium on this machine', timeout: 150_000 });

test('EXP-07', 'An empty project offers no page exports and its ZIP is still a valid file', async ({ d, newPage }) => {
  const id = await createProject(d, 'Empty export');
  const { page } = await newPage();
  await page.goto(`${d.base}/projects/${id}`);
  await page.getByTestId('preview-empty').waitFor();
  await page.getByTestId('export').click();
  for (const item of ['export-html', 'export-pdf', 'export-image', 'export-powerpoint', 'export-mp4']) {
    assert.equal(await page.getByTestId(item).count(), 0, `${item} offered with no file`);
  }
  await page.locator('.menu-scrim').click();
  const res = await exportVia(page, 'export-zip');
  if (res.bytes) await unzip(res.bytes);
  else assert.match(res.text, /empty|no files|nothing/i);
});

test('EXP-08', 'A project named with Vietnamese letters and a slash exports under a safe file name', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'Bản/thảo: v1', { 'index.html': PAGE });
  const res = await exportVia(page, 'export-zip');
  assert.ok(res.bytes, `no download: ${res.text}`);
  assert.ok(!res.name.includes('/') && !res.name.includes(':'), `file name ${res.name}`);
  assert.match(res.name.normalize('NFC'), /Bản/);
});

test('EXP-09', 'Esc closes the Export menu, as in the original app', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'Esc menu', { 'index.html': PAGE });
  await page.getByTestId('export').click();
  await page.getByTestId('export-menu').waitFor();
  await page.keyboard.press('Escape');
  await page.getByTestId('export-menu').waitFor({ state: 'hidden', timeout: 2000 });
});

test('EXP-12', 'The Export menu folds images and PowerPoint under one name each and lists only what the page exports to', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'Menu shape', { 'index.html': PAGE });
  await page.getByTestId('export').click();
  const menu = page.getByTestId('export-menu');
  await menu.waitFor();
  assert.equal(await page.getByTestId('export-png').count(), 0, 'image formats unfolded from the start');
  assert.equal(await menu.locator('[data-testid^="export-"]:disabled').count(), 0, 'greyed formats without a reason');
  // A plain page has no slides and no composition root: PowerPoint and MP4
  // would end in a 422 (QA-031).
  for (const id of ['export-md', 'export-powerpoint', 'export-mp4']) assert.equal(await page.getByTestId(id).count(), 0, `${id} for a page`);
  assert.doesNotMatch(await menu.innerText(), /HyperFrames/);
  const image = page.getByTestId('export-image');
  await image.click();
  assert.equal(await image.getAttribute('aria-expanded'), 'true');
  assert.deepEqual(
    await menu.locator('.menu-sub').evaluateAll((els) => els.map((e) => e.innerText.trim())),
    ['PNG', 'JPEG', 'WebP'],
  );
  // A deck folds the two PowerPoint kinds under one name.
  const deck = await studio(newPage, d, 'Menu shape deck', { 'deck.html': DECK }, 'deck.html');
  await deck.page.getByTestId('export').click();
  const deckMenu = deck.page.getByTestId('export-menu');
  await deckMenu.waitFor();
  await deck.page.getByTestId('export-powerpoint').click();
  assert.deepEqual(
    await deckMenu.locator('.menu-sub').evaluateAll((els) => els.map((e) => e.innerText.trim())),
    ['Slides as images', 'Editable text'],
  );
});

test('EXP-10', 'Esc that closes the Export menu leaves comment mode on', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'Esc comment', { 'index.html': PAGE });
  await page.frameLocator('[data-testid="preview"]').locator('#title').waitFor();
  const mode = page.getByTestId('comment-mode');
  await mode.click();
  await until(async () => (await mode.getAttribute('aria-pressed')) === 'true', 'comment mode on');
  await page.getByTestId('export').click();
  await page.getByTestId('export-menu').waitFor();
  await page.keyboard.press('Escape');
  await page.getByTestId('export-menu').waitFor({ state: 'hidden', timeout: 2000 });
  await page.waitForTimeout(200); // any other Esc handler runs in the same tick
  assert.equal(await mode.getAttribute('aria-pressed'), 'true', 'the Esc meant for the menu also turned comment mode off');
});

test('EXP-11', 'Esc that closes the Export menu does not stop a running Design Jury', async ({ d, api, newPage }) => {
  const { page, id } = await studio(newPage, d, 'Esc jury', { 'index.html': PAGE });
  await page.getByTestId('chat-empty').waitFor();
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('jury-toggle').click();
  await until(async () => (await api(`/api/projects/${id}/critique`)).body?.enabled === true, 'jury on');
  await page.getByTestId('composer').fill('qa-jury-slow poster');
  await page.getByTestId('composer').press('Enter');
  const jury = page.getByTestId('assistant-msg').first().getByTestId('jury');
  await jury.getByTestId('jury-interrupt').waitFor({ timeout: 15_000 });
  await until(async () => (await jury.getByTestId('jury-round').count()) >= 1, 'round 1 closed');
  try {
    await page.getByTestId('export').click();
    await page.getByTestId('export-menu').waitFor();
    await page.keyboard.press('Escape');
    await page.getByTestId('export-menu').waitFor({ state: 'hidden', timeout: 2000 });
    const stopped = await until(async () => (await jury.getAttribute('data-status')) !== 'running', 'jury stops', 2000)
      .then(() => true, () => false);
    assert.equal(stopped, false, `the Esc meant for the menu stopped the jury (status ${await jury.getAttribute('data-status')})`);
  } finally {
    // The mock thinks for a minute: end it either way.
    const stop = jury.getByTestId('jury-interrupt');
    if ((await stop.count()) && (await stop.isEnabled())) await stop.click();
  }
});

test('EXP-13', 'Every format the Export menu offers for a plain page gives a file', async ({ d, newPage }) => {
  const { page } = await studio(newPage, d, 'Plain page', { 'index.html': PAGE });
  await page.getByTestId('export').click();
  for (const g of ['export-image', 'export-powerpoint']) if (await page.getByTestId(g).count()) await page.getByTestId(g).click();
  const offered = [];
  for (const item of ['export-pptx', 'export-pptx-editable', 'export-mp4']) if (await page.getByTestId(item).count()) offered.push(item);
  await page.keyboard.press('Escape');
  const refused = [];
  for (const item of offered) {
    const res = await exportVia(page, item);
    if (!res.bytes) refused.push(`${item}: ${res.text}`);
    await page.keyboard.press('Escape');
  }
  assert.equal(refused.length, 0, `offered, then refused: ${refused.join(' | ')}`);
}, { skip: CHROME ? undefined : 'no Chrome, Edge or Chromium on this machine', timeout: 200_000 });

test('EXP-14', 'Back in the Studio during an MP4 export, the export still shows, so a second press does not render it again', async ({ d, api, newPage }) => {
  const r = await api('/api/design-templates/motion-lower-third/remix', { method: 'POST', body: { name: 'Film left mid-export' } });
  assert.equal(r.status, 200, JSON.stringify(r.body));
  const id = r.body.project?.id || r.body.projectId || r.body.id;
  const { page } = await newPage();
  let renders = 0;
  page.on('request', (req) => { if (req.method() === 'POST' && /\/export\/mp4$/.test(req.url())) renders += 1; });
  const downloads = [];
  page.on('download', (dl) => downloads.push(dl.suggestedFilename()));
  await page.goto(`${d.base}/projects/${id}`);
  await page.locator('.file.active, [data-testid="file-row"]', { hasText: 'index.html' }).first().waitFor();
  await page.getByTestId('export').click();
  await page.getByTestId('export-mp4').click();
  await until(async () => /mp4/i.test(await page.getByTestId('export-status').innerText({ timeout: 200 })), 'export started');
  await page.locator('nav a[href="/projects"]').first().click();
  await page.waitForURL((u) => u.pathname === '/projects');
  await page.goBack();
  await page.getByTestId('export').waitFor();
  // The render takes ~30 s: well within it, the Studio should say it is still exporting.
  const shown = await until(async () => /mp4/i.test(await page.getByTestId('export-status').innerText({ timeout: 200 })), 'export still shown', 5_000).catch(() => false);
  assert.ok(shown, 'the running MP4 export is no longer shown after coming back');
  // MP4 again joins the running export: one render, and its result shows here.
  await page.getByTestId('export').click();
  await page.getByTestId('export-mp4').click();
  await until(async () => /exported|failed/i.test(await page.getByTestId('export-status').innerText({ timeout: 200 })), 'the export ends', 60_000);
  assert.equal(renders, 1, 'MP4 pressed again while it ran rendered it again');
  const status = await page.getByTestId('export-status').innerText();
  assert.match(status, /exported/i, `the joined export did not succeed: ${status}`);
  await until(() => downloads.length >= 1, 'the MP4 download', 10_000);
  await page.waitForLoadState('networkidle').catch(() => {});
  assert.equal(downloads.filter((n) => n.endsWith('.mp4')).length, 1, `downloads: ${downloads.join(', ')}`);
}, { skip: CHROME ? undefined : 'no Chrome, Edge or Chromium on this machine', timeout: 90_000 });

test('EXP-15', 'An MP4 export started, then the Studio left for good: the file still arrives, once', async ({ d, api, newPage }) => {
  const r = await api('/api/design-templates/motion-lower-third/remix', { method: 'POST', body: { name: 'Film left for good' } });
  assert.equal(r.status, 200, JSON.stringify(r.body));
  const id = r.body.project?.id || r.body.projectId || r.body.id;
  const { page } = await newPage();
  const downloads = [];
  page.on('download', (dl) => downloads.push(dl.suggestedFilename()));
  await page.goto(`${d.base}/projects/${id}`);
  await page.locator('.file.active, [data-testid="file-row"]', { hasText: 'index.html' }).first().waitFor();
  await page.getByTestId('export').click();
  await page.getByTestId('export-mp4').click();
  await until(async () => /mp4/i.test(await page.getByTestId('export-status').innerText({ timeout: 200 })), 'export started');
  await page.locator('nav a[href="/projects"]').first().click();
  await page.waitForURL((u) => u.pathname === '/projects');
  await until(() => downloads.some((n) => n.endsWith('.mp4')), 'the MP4 download on Projects', 70_000);
  await page.waitForLoadState('networkidle').catch(() => {});
  assert.equal(downloads.filter((n) => n.endsWith('.mp4')).length, 1, `downloads: ${downloads.join(', ')}`);
  assert.equal(new URL(page.url()).pathname, '/projects', 'the download pulled the user back to the Studio');
}, { skip: CHROME ? undefined : 'no Chrome, Edge or Chromium on this machine', timeout: 100_000 });

// A page whose script stops animation frames never settles, and the export
// once waited for it forever. The daemon's step limit is cut to 3 s here
// (`OD_RENDER_STEP_TIMEOUT_MS`; a minute in the product).
const FROZEN = '<!doctype html><html><head><meta charset="utf-8">' +
  '<script>window.requestAnimationFrame = function () { return 0; };</script></head>' +
  '<body><h1 id="title">Đứng hình</h1></body></html>';

test('EXP-16', 'Export PDF of a page that never settles fails in time with a reason, and works once the page is fixed', async ({ d, newPage }) => {
  const { page, id } = await studio(newPage, d, 'Frozen page', { 'index.html': FROZEN });
  const started = Date.now();
  const res = await exportVia(page, 'export-pdf', 60_000);
  assert.ok(!res.bytes, 'a PDF downloaded from a page that never settles');
  const ref = /\(Ref: ([0-9a-f]{8})\)$/.exec(res.text)?.[1];
  assert.ok(ref, `no request id in: ${res.text}`);
  assert.equal(
    res.text,
    `Export failed: render failed: the page gave no answer within 3 s while waiting for the page to load; try again, and if it fails again, a script on the page may be holding it up (Ref: ${ref})`,
  );
  assert.ok(Date.now() - started < 45_000, `the error took ${Date.now() - started} ms`);
  // The agent fixes the page: the same menu exports it.
  const fixed = await fetch(`${d.base}/api/projects/${id}/files`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ name: 'index.html', content: PAGE, overwrite: true }),
  });
  assert.ok(fixed.ok, `fixing the page: ${fixed.status}`);
  await page.keyboard.press('Escape');
  const again = await exportVia(page, 'export-pdf');
  assert.ok(again.bytes, `no download after the fix: ${again.text}`);
  assert.equal(again.bytes.subarray(0, 5).toString(), '%PDF-');
}, { skip: CHROME ? undefined : 'no Chrome, Edge or Chromium on this machine', timeout: 150_000, daemon: { env: { OD_RENDER_STEP_TIMEOUT_MS: '3000' } } });

await run('export');
