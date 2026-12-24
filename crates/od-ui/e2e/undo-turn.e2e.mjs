// UI e2e of "Undo this turn" (#525), against the real daemon and the mock
// `claude` CLI: a turn that rewrites a page, adds a stylesheet and a binary
// image and deletes a note is undone byte for byte from the button under
// it, then redone; a file changed after the turn is left and listed with
// why. Compare picks any two points of the project's turns (#602). Every
// request leaving loopback is blocked and fails the test.
//
// Port: OD_E2E_PORT + 27 (or OD_E2E_UNDO_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_UNDO_PORT || Number(process.env.OD_E2E_PORT || 17461) + 27);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
const AXE = createRequire(import.meta.url).resolve('axe-core/axe.min.js');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:undo-turn]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

// axe on the open Compare dialog (names from visible text, #599), or on
// `within`.
async function axeOn(page, what, within = '[data-testid="turn-compare"]') {
  await page.addScriptTag({ path: AXE });
  const found = await page.evaluate((sel) => window.axe.run(document.querySelector(sel), {
    runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] },
    rules: { 'label-content-name-mismatch': { enabled: true } },
    iframes: false,
    resultTypes: ['violations'],
  }), within);
  const bad = found.violations
    .filter((v) => v.impact === 'critical' || v.impact === 'serious' || v.id === 'label-content-name-mismatch')
    .map((v) => `${v.id}: ${v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' | ')}`);
  assert.deepEqual(bad, [], `axe: ${what}`);
}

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
  // Turns sent here, with no reload (#620): the second one gets its run
  // after it joins the chat, and still has its number and its mark.
  await until(async () => (await assistant.nth(1).getByTestId('turn-number').textContent()) === 'Turn 2',
    'turn 2 numbered as it was sent');
  assert.equal(await assistant.nth(0).getByTestId('turn-number').textContent(), 'Turn 1');
  await assistant.nth(0).getByTestId('turn-mark').click();
  await assistant.nth(1).getByTestId('turn-mark').click();
  const sentBar = page.getByTestId('compare-marked');
  await sentBar.waitFor();
  assert.equal((await sentBar.locator('.compare-marked-text').textContent()).trim(), 'Compare turn 1 with turn 2');
  await sentBar.getByTestId('compare-marked-clear').click();
  await sentBar.waitFor({ state: 'detached' });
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

  // 4a. A focused button turned off while its work runs (Confirm, busy)
  // leaves focus in the dialog (`focus::KeepFocus`), not on <body>: Esc
  // still closes it, and the undo finishes.
  log('4a. focus stays in a dialog whose button turns off');
  let heldOne;
  const heldConfirm = new Promise((r) => { heldOne = r; });
  await page.route('**/api/runs/*/undo', (route) => heldOne(route));
  await turn.getByTestId('undo-turn').click();
  await dialog.waitFor();
  const confirmTurn = dialog.getByTestId('undo-turn-confirm');
  await confirmTurn.focus();
  await page.keyboard.press('Enter');
  const confirmRoute = await heldConfirm;
  await until(async () => confirmTurn.isDisabled(), 'Confirm off while it runs');
  // The browser drops focus from a disabled control at its next frame.
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.equal(await page.evaluate(() => !!document.activeElement?.closest('[data-testid=undo-turn-dialog]')), true,
    `focus in the dialog, not on ${await page.evaluate(() => document.activeElement?.tagName)}`);
  assert.equal(await page.evaluate(() => document.activeElement?.matches(':disabled')), false, 'not on the button turned off');
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'detached' });
  await confirmRoute.continue();
  await turn.getByTestId('redo-turn').waitFor();
  await page.unroute('**/api/runs/*/undo');
  assert.deepEqual(await raw('index.html'), v1);
  await turn.getByTestId('redo-turn').click();
  await dialog.waitFor();
  await dialog.getByTestId('undo-turn-confirm').click();
  await dialog.getByTestId('undo-turn-done').waitFor();
  await dialog.getByTestId('undo-turn-cancel').click();
  await dialog.waitFor({ state: 'detached' });
  assert.deepEqual(await raw('index.html'), v2);

  // 4b. Compare (#599): before and after side by side, read from the
  // checkpoint. Opening it writes nothing; Keep B on a done turn closes it
  // with no request that writes.
  log('4b. compare');
  const listing = (root) => {
    const out = [];
    const walk = (dir) => {
      for (const name of readdirSync(dir)) {
        const p = join(dir, name);
        const st = statSync(p);
        out.push(`${p}:${st.size}:${st.mtimeMs}`);
        if (st.isDirectory()) walk(p);
      }
    };
    walk(root);
    return out.sort();
  };
  const disk = () => [...listing(join(data, 'checkpoints')), ...listing(join(data, 'projects', project.id))];
  const writes = [];
  page.on('request', (r) => {
    // A turn's undo or redo, or a file write (the preview's edit keys are
    // the frame's own, not the project's).
    if (r.method() !== 'GET' && /\/api\/runs\/|\/files|\/raw\//.test(r.url())) writes.push(`${r.method()} ${r.url()}`);
  });
  const diskBefore = disk();
  await turn.getByTestId('compare-turn').click();
  const compare = page.getByTestId('turn-compare');
  await compare.waitFor();
  const frameText = (side) => page.frameLocator(`[data-testid=turn-compare-frame-${side}]`).locator('body').textContent();
  await until(async () => /Mock page v1/.test(await frameText('a')), 'frame A shows the page before');
  await until(async () => /turnfiles/.test(await frameText('b')), 'frame B shows the page after');
  assert.notEqual(await frameText('a'), await frameText('b'), 'A and B differ');
  const files = compare.getByTestId('turn-compare-files');
  await until(async () => (await files.locator('li').count()) === 4, 'four files listed');
  assert.equal(await files.locator('li[data-path="logo.png"] img').count(), 1, 'an added image has its after thumbnail');
  assert.equal(await compare.getByTestId('turn-compare-changed-since').count(), 0);
  await page.screenshot({ path: join(OUT, 'turn-compare-1280.png') });
  await axeOn(page, 'both sides');
  // Linked scrolling: frame A scrolled to its end takes frame B to its end.
  const inFrame = (side) => page.frameLocator(`[data-testid=turn-compare-frame-${side}]`).locator('body');
  for (const side of ['a', 'b']) await inFrame(side).evaluate((b) => { b.style.minHeight = '4000px'; });
  const scrolledTo = (side) => inFrame(side).evaluate(() => {
    const el = document.scrollingElement;
    return Math.round((100 * el.scrollTop) / Math.max(1, el.scrollHeight - el.clientHeight));
  });
  assert.equal(await scrolledTo('b'), 0);
  await inFrame('a').evaluate(() => window.scrollTo(0, document.scrollingElement.scrollHeight));
  await until(async () => (await scrolledTo('b')) === 100, 'frame B follows frame A to its end');
  await inFrame('b').evaluate(() => window.scrollTo(0, 0));
  await until(async () => (await scrolledTo('a')) === 0, 'frame A follows frame B back to the top');
  // 390 px: one frame and A/B to switch.
  await page.setViewportSize({ width: 390, height: 844 });
  await compare.getByTestId('turn-compare-show-a').waitFor({ state: 'visible' });
  const hidden = (side) => compare.locator(`.turn-compare-side[data-side=${side}]`).evaluate((e) => getComputedStyle(e).visibility === 'hidden');
  assert.equal(await hidden('a'), true);
  assert.equal(await hidden('b'), false);
  await compare.getByTestId('turn-compare-show-a').click();
  assert.equal(await hidden('a'), false);
  assert.equal(await hidden('b'), true);
  await page.screenshot({ path: join(OUT, 'turn-compare-390.png') });
  // Overlay at 390: both sides, B over A, and no A/B to switch.
  await compare.getByTestId('compare-tab-overlay').click();
  await until(async () => !(await hidden('a')) && !(await hidden('b')), 'both sides on Overlay at 390');
  assert.equal(await compare.getByTestId('turn-compare-show-a').count(), 0);
  // The heads split the width, so "Before" wraps to more lines than
  // "After"; the frames still lie on each other to the pixel.
  // Both measured at once: the fit follows A's box a frame after it resizes.
  const rects = () => compare.evaluate((d) => ['a', 'b'].map((s) => {
    const r = d.querySelector(`[data-testid=turn-compare-frame-${s}]`).getBoundingClientRect();
    return { top: r.top, height: r.height };
  }));
  const onEachOther = async () => {
    const [ra, rb] = await rects();
    return Math.abs(ra.top - rb.top) <= 1 && Math.abs(ra.height - rb.height) <= 1;
  };
  await until(onEachOther, 'frames A and B on each other at 390', 5_000)
    .catch(async (e) => { throw new Error(`${e.message}: ${JSON.stringify(await rects())}`); });
  log('overlay at 390:', JSON.stringify(await rects()));
  await page.screenshot({ path: join(OUT, 'turn-compare-390-overlay.png') });
  await compare.getByTestId('compare-tab-side').click();
  await compare.getByTestId('turn-compare-show-a').waitFor({ state: 'visible' });
  await page.setViewportSize({ width: 1024, height: 768 });
  assert.equal(await compare.getByTestId('turn-compare-show-a').isVisible(), false, 'two frames at 1024');
  // The test id is on the `.dialog` itself.
  assert.equal(await compare.evaluate((d) => d.classList.contains('dialog') && d.scrollWidth <= d.clientWidth), true, 'no sideways scroll');
  await page.screenshot({ path: join(OUT, 'turn-compare-1024.png') });
  await page.setViewportSize({ width: 1280, height: 800 });
  // v1.1: Version compare's frames, tabs and overlay (#526). Desktop lays
  // both pages out at 1280 px at least, drawn at one scale.
  const laidOut = (side) => inFrame(side).evaluate(() => window.innerWidth);
  const drawn = (side) => compare.getByTestId(`turn-compare-frame-${side}`).evaluate((f) => [Math.round(f.getBoundingClientRect().width), getComputedStyle(f).transform]);
  await until(async () => (await laidOut('a')) === 1280 && (await laidOut('b')) === 1280, 'both frames laid out at 1280');
  // Read after the resize to 1280 lands in both (a ResizeObserver).
  const sameDraw = async () => JSON.stringify(await drawn('a')) === JSON.stringify(await drawn('b'));
  await until(sameDraw, 'one size and scale');
  const fits = () => compare.locator('.turn-compare-side[data-side=a] .compare-box').evaluate((b) => {
    const f = b.querySelector('iframe');
    return [b.clientWidth, Math.round(f.getBoundingClientRect().width)];
  });
  await until(async () => { const [b, f] = await fits(); return Math.abs(b - f) <= 1; }, 'as wide as its box');
  assert.notEqual((await drawn('a'))[1], 'none', 'scaled down to its box');
  await compare.getByTestId('compare-tab-overlay').click();
  await until(async () => compare.locator('.compare-stage.overlaid').count().then((n) => n === 1), 'B over A');
  assert.match(await compare.getByTestId('turn-compare-frame-b').getAttribute('style'), /clip-path: inset\(0 0 0 50%\)/);
  await compare.getByTestId('compare-fade').click();
  assert.match(await compare.getByTestId('turn-compare-frame-b').getAttribute('style'), /opacity: 0.5/);
  await compare.getByTestId('compare-tab-source').click();
  const source = compare.getByTestId('compare-source');
  await source.waitFor();
  assert.ok((await source.getByTestId('diff-add').count()) > 0, 'the source diff shows the lines the turn added');
  assert.match(await source.getByTestId('diff-stats').textContent(), /added/);
  assert.equal(await compare.locator('.compare-box').first().isVisible(), false, 'no frames on the Source tab');
  assert.equal(await compare.getByTestId('turn-compare-keep-a').isVisible(), true, 'Keep stays on the Source tab');
  await page.screenshot({ path: join(OUT, 'turn-compare-source.png') });
  await compare.getByTestId('compare-tab-side').click();
  await compare.locator('.compare-box').first().waitFor({ state: 'visible' });
  // Each frame loads its page from the compare route (#602), never srcdoc.
  for (const side of ['a', 'b']) {
    const f = compare.getByTestId(`turn-compare-frame-${side}`);
    assert.match(await f.getAttribute('src'), /\/checkpoint\/(before|after)\//);
    assert.equal(await f.getAttribute('srcdoc'), null);
  }
  await compare.getByTestId('turn-compare-keep-b').click();
  await compare.waitFor({ state: 'detached' });
  assert.deepEqual(writes, [], 'Keep B on a done turn sends no write');
  assert.deepEqual(disk(), diskBefore, 'Compare wrote nothing in the project or the checkpoints');
  assert.deepEqual(await raw('index.html'), v2);
  // The Studio's Phone: both frames lay the page out at 390 px.
  const deviceRadio = (name) => page.getByRole('radiogroup', { name: 'Device' }).getByRole('radio', { name });
  await deviceRadio(/^Phone/).click();
  await turn.getByTestId('compare-turn').click();
  await compare.waitFor();
  await until(async () => (await laidOut('a')) === 390 && (await laidOut('b')) === 390, 'both frames laid out at 390 on Phone');
  await until(sameDraw, 'one size and scale on Phone');
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });
  await deviceRadio(/^Desktop/).click();

  // 4c. A keep closed before its answer (#599): the undo still finishes,
  // and the row turns to Redo, then Keep B through Compare redoes it.
  log('4c. a keep closed before its answer');
  let held;
  const heldUndo = new Promise((r) => { held = r; });
  await page.route('**/api/runs/*/undo', (route) => held(route));
  await turn.getByTestId('compare-turn').click();
  await compare.waitFor();
  await until(async () => (await files.locator('li').count()) === 4, 'four files listed');
  await compare.getByTestId('turn-compare-keep-a').click();
  const undoRoute = await heldUndo;
  // Keep is off while it runs; focus stays in the dialog, so Esc closes it.
  await until(async () => compare.getByTestId('turn-compare-keep-a').isDisabled(), 'Keep off while it runs');
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.equal(await page.evaluate(() => !!document.activeElement?.closest('[data-testid=turn-compare]')), true, 'focus in the dialog');
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });
  await undoRoute.continue();
  await turn.getByTestId('redo-turn').waitFor();
  await page.unroute('**/api/runs/*/undo');
  assert.deepEqual(await raw('index.html'), v1);
  await turn.getByTestId('compare-turn').click();
  await compare.waitFor();
  await until(async () => (await files.locator('li').count()) === 4, 'four files listed');
  await compare.getByTestId('turn-compare-keep-b').click();
  await compare.waitFor({ state: 'detached' });
  await turn.getByTestId('undo-turn').waitFor();
  assert.deepEqual(await raw('index.html'), v2);
  assert.deepEqual(await raw('logo.png'), logo);
  assert.equal(await raw('notes.md'), null);

  // 4d. A keep that leaves a file (its bytes went after Compare opened)
  // names it and stays open; one opened after turns that keep off.
  log('4d. a keep that leaves a file names it');
  const notesBlob = join(data, 'checkpoints', project.id, 'objects', createHash('sha256').update('# Notes\n').digest('hex'));
  await turn.getByTestId('compare-turn').click();
  await compare.waitFor();
  await until(async () => (await files.locator('li').count()) === 4, 'four files listed');
  assert.equal(await compare.getByTestId('turn-compare-keep-a').isDisabled(), false);
  writeFileSync(notesBlob, 'evil');
  await compare.getByTestId('turn-compare-keep-a').click();
  const left = compare.getByTestId('turn-compare-left');
  await left.waitFor();
  assert.deepEqual(await left.locator('li').evaluateAll((els) => els.map((e) => [e.dataset.path, e.querySelector('.muted').textContent.trim()])),
    [['notes.md', 'could not be restored']]);
  assert.deepEqual(await raw('index.html'), v1, 'the other files are kept');
  assert.equal(await raw('notes.md'), null);
  await page.screenshot({ path: join(OUT, 'turn-compare-left.png') });
  await until(async () => (await page.evaluate(() => document.activeElement?.dataset.testid)) === 'turn-compare-left', 'focus on the files left');
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });
  await turn.getByTestId('redo-turn').click();
  await dialog.waitFor();
  await dialog.getByTestId('undo-turn-confirm').click();
  await dialog.getByTestId('undo-turn-done').waitFor();
  await dialog.getByTestId('undo-turn-cancel').click();
  await dialog.waitFor({ state: 'detached' });
  assert.deepEqual(await raw('index.html'), v2);
  await turn.getByTestId('compare-turn').click();
  await compare.waitFor();
  await files.locator('li[data-path="notes.md"] [data-testid=turn-compare-file-missing]').waitFor();
  // The page shown has both sides: Keep A is off for the note alone.
  await until(async () => /Mock page v1/.test(await frameText('a')), 'frame A shows the page before');
  assert.equal(await compare.getByTestId('turn-compare-keep-a').isDisabled(), true);
  assert.equal(await compare.getByTestId('turn-compare-keep-b').isDisabled(), false);
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });
  writeFileSync(notesBlob, '# Notes\n');

  // 5. A file changed after the turn is left and named with why; the rest
  // is undone.
  log('5. a file changed since is left');
  await write('styles.css', 'body { color: red; }\n');
  // Compare marks it, and Keep A names it before any write; Cancel writes
  // nothing.
  await turn.getByTestId('compare-turn').click();
  await compare.waitFor();
  await compare.getByTestId('turn-compare-changed-since').waitFor();
  // Done: changed since what B left, so the label is on B.
  const badgeOn = (side) => compare.locator(`.turn-compare-side[data-side=${side}] [data-testid=turn-compare-changed-since]`).count();
  assert.equal(await badgeOn('b'), 1);
  assert.equal(await badgeOn('a'), 0);
  await files.locator('li[data-path="styles.css"] [data-testid=turn-compare-file-changed]').waitFor();
  writes.length = 0;
  await compare.getByTestId('turn-compare-keep-a').click();
  const confirm = compare.getByTestId('turn-compare-confirm');
  await confirm.waitFor();
  assert.deepEqual(await confirm.locator('li').allTextContents(), ['styles.css']);
  await page.screenshot({ path: join(OUT, 'turn-compare-changed-since.png') });
  await confirm.getByTestId('turn-compare-confirm-cancel').click();
  await confirm.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'turn-compare-keep-a', 'focus back on Keep');
  // Cancel from the Source tab: Keep is still there to take the focus.
  await compare.getByTestId('turn-compare-keep-a').click();
  await confirm.waitFor();
  await compare.getByTestId('compare-tab-source').click();
  await compare.getByTestId('compare-source').waitFor();
  await confirm.getByTestId('turn-compare-confirm-cancel').click();
  await confirm.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'turn-compare-keep-a', 'focus back on Keep on the Source tab');
  assert.deepEqual(writes, [], 'asking writes nothing');
  // Kept after the question: it left only the file named, so Compare
  // closes (the turn undone, the user's change kept). Redo puts it back.
  await compare.getByTestId('turn-compare-keep-a').click();
  await confirm.waitFor();
  await confirm.getByTestId('turn-compare-confirm-keep').click();
  await compare.waitFor({ state: 'detached', timeout: 10_000 });
  assert.equal((await raw('styles.css')).toString(), 'body { color: red; }\n', 'the user\'s change is kept by Keep');
  assert.deepEqual(await raw('index.html'), v1, 'Keep A undid the turn');
  await turn.getByTestId('redo-turn').click();
  await dialog.waitFor();
  await dialog.getByTestId('undo-turn-confirm').click();
  await dialog.getByTestId('undo-turn-done').waitFor();
  await dialog.getByTestId('undo-turn-cancel').click();
  await dialog.waitFor({ state: 'detached' });
  assert.deepEqual(await raw('index.html'), v2, 'redone');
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

  // 8. A saved blob changed on disk (#573): its side says it is not
  // available and cannot be kept; the other side and the list still show.
  log('8. a side whose blob is not available');
  const objects = join(data, 'checkpoints', project.id, 'objects');
  const v1Blob = join(objects, createHash('sha256').update(v1).digest('hex'));
  writeFileSync(v1Blob, 'evil');
  await assistant.last().getByTestId('compare-turn').click();
  await compare.waitFor();
  await compare.getByTestId('turn-compare-unavailable').waitFor();
  // Undone: changed since what A left (the files written in step 7), so
  // the label is on A.
  await compare.getByTestId('turn-compare-changed-since').waitFor();
  assert.equal(await badgeOn('a'), 1);
  assert.equal(await badgeOn('b'), 0);
  assert.equal(await compare.getByTestId('turn-compare-keep-a').isDisabled(), true);
  await until(async () => /Mock page/.test(await frameText('b')), 'frame B still shows');
  await until(async () => (await files.locator('li').count()) === 4, 'the list still shows');
  await page.screenshot({ path: join(OUT, 'turn-compare-unavailable.png') });
  await axeOn(page, 'a side not available');
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });

  // 9. In Vietnamese, at 1440 and 390.
  log('9. vi');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'vi' }),
  });
  await page.reload();
  await composer.waitFor({ timeout: 60_000 });
  for (const [width, height] of [[1440, 900], [390, 844]]) {
    await page.setViewportSize({ width, height });
    await assistant.last().getByTestId('compare-turn').click();
    await compare.waitFor();
    await until(async () => (await files.locator('li').count()) === 4, 'vi list');
    assert.match(await compare.textContent(), /Giữ bản này/);
    await page.screenshot({ path: join(OUT, `turn-compare-vi-${width}.png`) });
    await page.keyboard.press('Escape');
    await compare.waitFor({ state: 'detached' });
  }

  // 10. A turn that changes only the stylesheet the page loads (#602):
  // Compare opens on the page shown, and each side loads its own
  // `style.css` (red before, green after), with the compare script in.
  log('10. a turn of only styles');
  await page.setViewportSize({ width: 1280, height: 800 });
  await send('csspage please', 3);
  await send('cssonly please', 4);
  await assistant.last().getByTestId('compare-turn').click();
  await compare.waitFor();
  const frameIn = (side) => page.frameLocator(`[data-testid=turn-compare-frame-${side}]`);
  const background = (side) => frameIn(side).locator('body').evaluate((b) => getComputedStyle(b).backgroundColor);
  await until(async () => (await background('a')) === 'rgb(200, 0, 0)', 'A has the stylesheet before');
  await until(async () => (await background('b')) === 'rgb(0, 120, 0)', 'B has the stylesheet after');
  assert.equal(await compare.getByTestId('turn-compare-no-page').count(), 0);
  for (const side of ['a', 'b']) {
    assert.equal(await frameIn(side).locator('script[data-od-compare]').count(), 1, `compare script in ${side}`);
    assert.equal(await compare.getByTestId(`turn-compare-frame-${side}`).getAttribute('sandbox'), 'allow-scripts');
  }
  await page.screenshot({ path: join(OUT, 'turn-compare-styles.png') });
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });

  // 11. Another page picked in one opening: a turn that adds a deck and
  // rewrites the page. The slide bar of the deck goes with it (its slide
  // count is reset), and a diff of the page left that comes late never
  // shows on the page picked.
  log('11. another page picked');
  await send('deckpair please', 5);
  await assistant.last().getByTestId('compare-turn').click();
  await compare.waitFor();
  const pick = compare.getByTestId('turn-compare-page');
  await until(async () => (await pick.locator('option').count()) === 2, 'two pages to pick');
  const diffShown = compare.getByTestId('compare-source');
  // The diff of deck.html is held until index.html is picked and shown.
  let releaseDeck;
  const deckHeld = new Promise((r) => { releaseDeck = r; });
  let deckAsked = false;
  const isDeckDiff = (url) => url.pathname.endsWith('/checkpoint/diff') && url.searchParams.get('path') === 'deck.html';
  await page.route(isDeckDiff, async (route) => { deckAsked = true; await deckHeld; await route.continue(); });
  await compare.getByTestId('compare-tab-source').click();
  await pick.selectOption('index.html');
  await until(async () => /deckpair/.test(await diffShown.textContent()), 'the diff of index.html');
  await pick.selectOption('deck.html');
  await until(async () => deckAsked, 'the diff of deck.html asked');
  await pick.selectOption('index.html');
  await until(async () => /deckpair/.test(await diffShown.textContent()), 'the diff of index.html again');
  const deckDone = page.waitForEvent('requestfinished', (r) => isDeckDiff(new URL(r.url())));
  releaseDeck();
  await deckDone;
  // Two frames of the page: the late answer was handled by then.
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const shownSource = await diffShown.textContent();
  assert.ok(/deckpair/.test(shownSource) && !/Slide one/.test(shownSource), `the diff of index.html stays: ${shownSource.slice(0, 200)}`);
  await page.unroute(isDeckDiff);
  // The deck on its second slide, then the page: no slide bar for a page.
  await compare.getByTestId('compare-tab-side').click();
  await pick.selectOption('deck.html');
  const slideAt = compare.getByTestId('compare-slide');
  await until(async () => (await slideAt.textContent()) === '1 / 3', 'the deck in frame B');
  await compare.getByTestId('compare-next').click();
  await until(async () => (await slideAt.textContent()) === '2 / 3', 'the second slide');
  await pick.selectOption('index.html');
  await until(async () => /deckpair/.test(await frameText('b')), 'the page in frame B');
  assert.equal(await slideAt.count(), 0, 'no slide bar on a page');
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });

  // 12. Any two points (#602): A and B open on this turn's own two; A
  // picked as the first turn's end shows its page, the files listed are
  // those the two points differ by, the Source tab reads both points, and
  // Keep stays on both sides. A point that cannot be shown is listed, off,
  // with its reason, and never taken.
  log('12. two points of different turns');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'en' }),
  });
  await page.reload();
  await composer.waitFor({ timeout: 60_000 });
  await until(async () => (await assistant.count()) === 5, 'five turns after the reload');
  // Step 8 changed the saved bytes of the first turn's page.
  writeFileSync(v1Blob, v1);
  // The third turn's end, as if reading the project took too long.
  await page.route('**/checkpoint/points', async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    const third = body.points.filter((p) => p.side === 'after')[2];
    third.unavailable = 'slow';
    await route.fulfill({ response: res, json: body });
  });
  // This turn with a file whose saved bytes are gone: its own Keep A
  // (an undo) is off, a keep of another point is not.
  const isMarks = (url) => url.pathname.endsWith('/checkpoint') && url.searchParams.get('changed') === '1';
  await page.route(isMarks, async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.changes[0].missingBlob = true;
    await route.fulfill({ response: res, json: body });
  });
  await assistant.last().getByTestId('compare-turn').click();
  await compare.waitFor();
  const from = compare.getByTestId('turn-compare-from');
  const to = compare.getByTestId('turn-compare-to');
  const optionText = (select) => select.evaluate((s) => s.selectedOptions[0]?.textContent);
  await until(async () => (await from.locator('option').count()) > 3, 'the points listed');
  assert.equal(await optionText(from), 'Before this turn');
  assert.equal(await optionText(to), 'After this turn');
  const texts = await from.locator('option').allTextContents();
  assert.equal(texts[0], 'After this turn', `newest first: ${texts}`);
  assert.ok(texts.includes('After turn 1 · make the page'), `${texts}`);
  assert.equal(texts.at(-1), 'Contour keeps the last 20 turns.');
  await until(async () => /deckpair/.test(await frameText('b')), 'B is this turn\'s end');
  assert.equal(await compare.getByTestId('turn-compare-keep-b').isVisible(), true);
  await until(async () => compare.getByTestId('turn-compare-keep-a').isDisabled(), 'this turn\'s own Keep A off for want of bytes');
  // The point that cannot be shown: listed, off, one line why.
  const slowOption = from.locator('option', { hasText: 'Not saved: reading the project took longer than 5 s.' });
  assert.equal(await slowOption.count(), 1);
  assert.match(await slowOption.textContent(), /^After turn 3 · csspage please — /);
  assert.equal(await slowOption.getAttribute('aria-disabled'), 'true');
  assert.equal(await slowOption.isDisabled(), true);
  const slowId = await slowOption.getAttribute('value');
  const asked = [];
  const askCompare = (r) => { if (r.url().includes('/checkpoint/compare')) asked.push(r.url()); };
  page.on('request', askCompare);
  await from.evaluate((s, id) => { s.value = id; s.dispatchEvent(new Event('change', { bubbles: true })); }, slowId);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.equal(await optionText(from), 'Before this turn', 'a point off is not taken');
  assert.deepEqual(asked, [], 'and nothing is read for it');
  // A: the first turn's end.
  const firstEnd = await from.locator('option', { hasText: 'After turn 1 · make the page' }).getAttribute('value');
  await from.selectOption(firstEnd);
  await until(async () => { const a = await frameText('a'); return /Mock page v1/.test(a) && !/deckpair/.test(a); },
    'A shows the first turn\'s page');
  await until(async () => /deckpair/.test(await frameText('b')), 'B still this turn\'s end');
  assert.equal(asked.length, 1, `one compare read: ${asked}`);
  assert.match(await compare.getByTestId('turn-compare-frame-a').getAttribute('src'), /\/checkpoint\/at\//);
  await until(async () => (await files.locator('li[data-path="deck.html"]').count()) === 1, 'the files the points differ by');
  assert.equal(await files.locator('li[data-path="index.html"] .muted').first().textContent(), 'Modified');
  assert.equal(await compare.locator('h3', { hasText: 'Files that differ' }).count(), 1);
  for (const side of ['a', 'b']) {
    const keepSide = compare.getByTestId(`turn-compare-keep-${side}`);
    assert.equal(await keepSide.isVisible() && await keepSide.isEnabled(), true, `Keep ${side} of any point`);
  }
  assert.match(await compare.locator('.turn-compare-side[data-side=a] strong').textContent(), /^After turn 1/);
  await compare.getByTestId('compare-tab-source').click();
  await until(async () => /Mock page v1/.test(await diffShown.textContent()) && /deckpair/.test(await diffShown.textContent()),
    'the Source tab reads both points');
  await page.screenshot({ path: join(OUT, 'turn-compare-points.png') });
  await axeOn(page, 'two points');
  await compare.getByTestId('compare-tab-side').click();
  // Back to this turn's own pair: its Keep asks no plan of a point.
  await from.selectOption(await from.locator('option', { hasText: 'Before this turn' }).getAttribute('value'));
  await until(async () => (await compare.locator('.turn-compare-side[data-side=a] strong').textContent()) === 'Before',
    'this turn\'s own pair again');
  // 390 px, a long point name on A (8 words, as `point_label` makes them):
  // the A/B switch fits the dialog, B within it.
  const wide = page.viewportSize();
  await page.setViewportSize({ width: 390, height: 844 });
  const showB = compare.getByTestId('turn-compare-show-b');
  await showB.waitFor();
  await compare.getByTestId('turn-compare-show-a').locator('.turn-compare-switch-label')
    .evaluate((el) => { el.textContent = 'After turn 3 · one two three four five six seven eight…'; });
  const switchFits = await showB.evaluate((b) => {
    const r = b.getBoundingClientRect();
    const d = b.closest('[role=dialog]').getBoundingClientRect();
    return { b: [r.left, r.right], dialog: [d.left, d.right] };
  });
  log('switch at 390 with a long A:', JSON.stringify(switchFits));
  assert.ok(switchFits.b[1] <= switchFits.dialog[1] && switchFits.b[0] >= switchFits.dialog[0], `B within the dialog at 390: ${JSON.stringify(switchFits)}`);
  await page.screenshot({ path: join(OUT, 'turn-compare-switch-390-long.png') });
  await page.setViewportSize(wide);
  page.off('request', askCompare);
  await page.unroute('**/checkpoint/points');
  await page.unroute(isMarks);
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });

  // 13. Keep of any point (#602 PR 7b): A = the first turn's end, B = the
  // third's. Keep A reads its plan, names the files it leaves (if any),
  // then puts the project at the first turn's end as a new turn; the
  // preview and the files are read again. The keep's own Undo puts every
  // file back byte for byte. A keep refused while a run goes says to wait.
  log('13. keep a point of another turn');
  const projectFiles = async () => {
    const list = await (await fetch(`${BASE}/api/projects/${project.id}/files`)).json();
    const out = {};
    for (const f of list.files.filter((f) => f.type === 'file')) out[f.name] = (await raw(f.name)).toString('base64');
    return out;
  };
  // A file added by hand after the last turn: the keep leaves it.
  writeFileSync(join(data, 'projects', project.id, 'hand.txt'), 'by hand\n');
  const before13 = await projectFiles();
  await assistant.last().getByTestId('compare-turn').click();
  await compare.waitFor();
  await until(async () => (await from.locator('option').count()) > 3, 'the points listed again');
  const thirdEnd = await to.locator('option', { hasText: /^After turn 3 · csspage please$/ }).getAttribute('value');
  const ownAfter = await to.locator('option', { hasText: /^After this turn$/ }).getAttribute('value');
  const frameB = compare.getByTestId('turn-compare-frame-b');
  await from.selectOption(firstEnd);
  await until(async () => (await files.locator('li[data-path="deck.html"]').count()) === 1, 'the files A and this turn\'s end differ by');
  await until(async () => /deckpair/.test(await frameText('b')), 'B is this turn\'s end');
  // A late answer of a pair left never shows on the pair picked: the
  // files and frame B of B = the third turn's end are held until B is
  // this turn's end again, then come in.
  let releaseThird;
  const thirdHeld = new Promise((r) => { releaseThird = r; });
  const ofThird = (url) => (url.pathname.endsWith('/checkpoint/compare') && url.searchParams.get('to') === thirdEnd)
    || (url.pathname.endsWith('/checkpoint/file') && url.searchParams.get('point') === thirdEnd && !url.searchParams.has('raw'));
  const thirdAsked = [];
  await page.route(ofThird, async (route) => { thirdAsked.push(route.request().url()); await thirdHeld; await route.continue(); });
  await to.selectOption(thirdEnd);
  await until(async () => thirdAsked.some((u) => u.includes('/checkpoint/compare')) && thirdAsked.some((u) => u.includes('/checkpoint/file')),
    'the third turn\'s end asked');
  await to.selectOption(ownAfter);
  await until(async () => (await files.locator('li[data-path="deck.html"]').count()) === 1, 'the files of this turn\'s end again');
  await until(async () => /deckpair/.test(await frameText('b')), 'B is this turn\'s end again');
  const srcB = await frameB.getAttribute('src');
  let thirdIn = 0;
  const onThirdIn = (r) => { if (ofThird(new URL(r.url()))) thirdIn += 1; };
  page.on('requestfinished', onThirdIn);
  releaseThird();
  await until(async () => thirdIn === thirdAsked.length, 'the late answers in');
  page.off('requestfinished', onThirdIn);
  await page.unroute(ofThird);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.equal(await files.locator('li[data-path="deck.html"]').count(), 1, 'the files listed stay this pair\'s');
  assert.equal(await frameB.getAttribute('src'), srcB, 'frame B stays this turn\'s end');
  await to.selectOption(thirdEnd);
  await until(async () => /^After turn 3/.test(await compare.locator('.turn-compare-side[data-side=b] strong').textContent()),
    'B is the third turn\'s end');
  // A refused keep (a run going, as the daemon says it): one line to wait,
  // nothing written.
  const isKeepPost = (url) => /\/api\/runs\/[^/]+\/keep$/.test(url.pathname);
  await page.route(isKeepPost, (route) => route.fulfill({
    status: 409, json: { error: { code: 'TURN_NOT_UNDOABLE', message: 'running', params: { reason: 'running' } } },
  }));
  const keepA = compare.getByTestId('turn-compare-keep-a');
  const confirmPoint = compare.getByTestId('turn-compare-confirm');
  const keepNow = async () => {
    await keepA.click();
    // The file added by hand is named, with why, before any write.
    await confirmPoint.waitFor();
    assert.equal(await confirmPoint.locator('p').first().textContent(), 'Left as they are:');
    assert.deepEqual(await confirmPoint.locator('li').evaluateAll((els) => els.map((e) => [e.dataset.path, e.querySelector('.muted').textContent.trim()])),
      [['hand.txt', 'changed after this turn']]);
    await axeOn(page, 'the plan of a keep');
    await confirmPoint.getByTestId('turn-compare-confirm-keep').click();
  };
  await keepNow();
  await until(async () => (await compare.getByRole('alert').last().textContent()).trim() === 'Wait for the agent to finish.',
    'a refused keep says to wait');
  assert.deepEqual(await projectFiles(), before13, 'a refused keep writes nothing');
  await page.unroute(isKeepPost);
  // Keep is off from the plan's request on: a second press asks nothing.
  const isPlan = (url) => url.pathname.endsWith('/checkpoint/keep');
  let releasePlan;
  const planHeld = new Promise((r) => { releasePlan = r; });
  let plansAsked = 0;
  await page.route(isPlan, async (route) => { plansAsked += 1; await planHeld; await route.continue(); });
  await keepA.click();
  await until(async () => plansAsked === 1, 'the plan asked');
  assert.equal(await keepA.isDisabled(), true, 'Keep off while its plan is read');
  assert.equal(await compare.getByTestId('turn-compare-keep-b').isDisabled(), true, 'and the other Keep');
  await keepA.dispatchEvent('click');
  // A request of that press comes to the route before this one, sent after.
  let later = false;
  const isLater = (url) => url.pathname === '/api/health';
  await page.route(isLater, async (route) => { later = true; await route.continue(); });
  await page.evaluate(() => fetch('/api/health').then((r) => r.text()));
  assert.ok(later);
  await page.unroute(isLater);
  assert.equal(plansAsked, 1, 'one plan asked');
  releasePlan();
  await confirmPoint.waitFor();
  await page.unroute(isPlan);
  await confirmPoint.getByTestId('turn-compare-confirm-cancel').click();
  await confirmPoint.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'turn-compare-keep-a', 'focus back on Keep A');
  assert.deepEqual(await projectFiles(), before13, 'asking writes nothing');
  // A question of one pair is not another's: another A picked closes it,
  // A picked back does not bring it back, and nothing is written.
  const pairWrites = [];
  const onWrite = (r) => {
    if (r.method() === 'POST' && /\/api\/runs\/[^/]+\/(undo|redo|keep)$/.test(new URL(r.url()).pathname)) pairWrites.push(r.url());
  };
  page.on('request', onWrite);
  await keepA.click();
  await confirmPoint.waitFor();
  await from.selectOption(await from.locator('option', { hasText: /^Before this turn$/ }).getAttribute('value'));
  await confirmPoint.waitFor({ state: 'detached', timeout: 5_000 });
  await from.selectOption(firstEnd);
  await until(async () => /^After turn 1/.test(await compare.locator('.turn-compare-side[data-side=a] strong').textContent()),
    'A is the first turn\'s end again');
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.equal(await confirmPoint.count(), 0, 'the question does not come back');
  page.off('request', onWrite);
  assert.deepEqual(pairWrites, [], 'a question left by another pair writes nothing');
  assert.deepEqual(await projectFiles(), before13, 'nothing written');
  const planRes = page.waitForResponse((r) => r.url().includes('/checkpoint/keep?point='));
  const keepRes = page.waitForResponse((r) => r.request().method() === 'POST' && /\/keep\?point=/.test(r.url()));
  await keepNow();
  const plan = await (await planRes).json();
  assert.equal(plan.point, firstEnd, 'the plan is of A\'s point');
  const kept = await (await keepRes).json();
  assert.match(kept.runId, /^keep-/, 'a new turn');
  // Its row shows in the chat at once, with no reload (#602 PR 7a).
  assert.equal(kept.message?.runId, kept.runId, 'the answer carries the row');
  await until(async () => (await page.getByTestId('keep-msg').count()) === 1, 'the keep row shows');
  // It left only the file the user said to leave: done, the dialog closes.
  assert.deepEqual(kept.skipped, [{ path: 'hand.txt', reason: 'changed_since' }]);
  await compare.waitFor({ state: 'detached', timeout: 10_000 });
  await page.screenshot({ path: join(OUT, 'turn-compare-keep-point.png') });
  // The project is the first turn's end: every file the plan wrote.
  assert.deepEqual(await raw('index.html'), v1, 'the first turn\'s page');
  assert.ok(plan.writes.length > 0, 'the keep wrote files');
  for (const w of plan.writes) {
    const now = await raw(w.path);
    if (w.kind === 'deleted') {
      assert.equal(now, null, `${w.path} is not at the first turn's end`);
    } else {
      const point = await fetch(`${BASE}/api/runs/${firstEnd.split(':')[0]}/checkpoint/file?path=${encodeURIComponent(w.path)}&point=${encodeURIComponent(firstEnd)}&raw=1`);
      assert.ok(point.ok, `${w.path} at the point: ${point.status}`);
      assert.deepEqual(now, Buffer.from(await point.arrayBuffer()), `${w.path} as the first turn left it`);
    }
  }
  assert.deepEqual(plan.left, [{ path: 'hand.txt', reason: 'changed_since' }]);
  assert.equal((await raw('hand.txt')).toString(), 'by hand\n', 'the file added by hand is left');
  await until(async () => /Mock page v1/.test(await page.frameLocator('iframe[data-testid=preview]').locator('body').textContent()),
    'the preview shows the first turn\'s page');
  // The keep's own Undo: the project as it was before the keep.
  const undone = await fetch(`${BASE}/api/runs/${encodeURIComponent(kept.runId)}/undo`, json({}));
  assert.ok(undone.ok, `undo of the keep: ${undone.status}`);
  assert.deepEqual(await projectFiles(), before13, 'the undo puts back every file byte for byte');
  const openPair = async (a, b) => {
    await assistant.last().getByTestId('compare-turn').click();
    await compare.waitFor();
    await until(async () => (await from.locator('option').count()) > 3, 'the points listed');
    await from.selectOption(a);
    await to.selectOption(b);
    await until(async () => /^After turn 3/.test(await compare.locator('.turn-compare-side[data-side=b] strong').textContent()),
      'B is the third turn\'s end');
  };
  // A file changed between the question and the keep: only it is named,
  // under a line that the keep is done (the answer is the daemon's, one
  // file added to what it left; nothing is written).
  await openPair(firstEnd, thirdEnd);
  await page.route(isKeepPost, (route) => route.fulfill({
    json: { ...kept, message: undefined, skipped: [...kept.skipped, { path: 'late.css', reason: 'changed_since' }] },
  }));
  await keepNow();
  const leftBox = compare.getByTestId('turn-compare-left');
  await leftBox.waitFor();
  assert.equal(await leftBox.getByTestId('turn-compare-kept').textContent(), 'Kept this version as a new turn.');
  assert.deepEqual(await leftBox.locator('li').evaluateAll((els) => els.map((e) => e.dataset.path)), ['late.css']);
  await page.screenshot({ path: join(OUT, 'turn-compare-keep-point-late.png') });
  await page.unroute(isKeepPost);
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });
  // A plan that leaves nothing (no file by hand): Keep writes at once, with
  // no question, and the dialog closes; the project is the third turn's end.
  rmSync(join(data, 'projects', project.id, 'hand.txt'));
  await openPair(firstEnd, thirdEnd);
  const keepsAsked = [];
  const onKeepAsked = (r) => { if (/\/keep\?point=/.test(r.url())) keepsAsked.push(`${r.method()} ${new URL(r.url()).searchParams.get('point')}`); };
  page.on('request', onKeepAsked);
  const keepBRes = page.waitForResponse((r) => r.request().method() === 'POST' && /\/keep\?point=/.test(r.url()));
  await compare.getByTestId('turn-compare-keep-b').click();
  const keptB = await (await keepBRes).json();
  await compare.waitFor({ state: 'detached', timeout: 10_000 });
  page.off('request', onKeepAsked);
  assert.deepEqual(keepsAsked, [`GET ${thirdEnd}`, `POST ${thirdEnd}`], 'one plan, one keep');
  assert.deepEqual(keptB.skipped, []);
  const thirdPage = await fetch(`${BASE}/api/runs/${thirdEnd.split(':')[0]}/checkpoint/file?path=index.html&point=${encodeURIComponent(thirdEnd)}&raw=1`);
  assert.deepEqual(await raw('index.html'), Buffer.from(await thirdPage.arrayBuffer()), 'the third turn\'s page');
  const undoneB = await fetch(`${BASE}/api/runs/${encodeURIComponent(keptB.runId)}/undo`, json({}));
  assert.ok(undoneB.ok, `undo of the keep of B: ${undoneB.status}`);

  // 14. A keep of a point (#602 PR 7a) is one row in the chat: it names
  // the point by its turn's number and what it wrote and left, and its
  // Undo puts the project back as it was before the keep.
  log('14. a keep row');
  const conv = (await (await fetch(`${BASE}/api/projects/${project.id}/conversations`)).json()).conversations[0].id;
  const runs = (await (await fetch(`${BASE}/api/projects/${project.id}/conversations/${conv}/messages`)).json())
    .messages.filter((m) => m.role === 'assistant').map((m) => m.runId);
  const beforeKeep = await raw('index.html');
  const keptRow = await fetch(`${BASE}/api/runs/${runs.at(-1)}/keep?point=${runs[0]}:after&conversation=${conv}`, json({}));
  assert.equal(keptRow.status, 200, await keptRow.clone().text());
  assert.match((await raw('index.html')).toString(), /Mock page v1/);
  await page.reload();
  await composer.waitFor({ timeout: 60_000 });
  // Step 13's two keeps have their rows too.
  await until(async () => (await page.getByTestId('keep-msg').count()) === 3, 'every keep row');
  const keepRow = page.getByTestId('keep-msg').last();
  assert.equal(await assistant.count(), runs.length, 'the keep row is no agent turn');
  assert.equal(await keepRow.getByTestId('keep-text').textContent(), 'Kept the project as it was after turn 1');
  assert.match(await keepRow.getByTestId('keep-counts').textContent(), /^Files written: [1-9]\d*\. Left as they were: \d+\.$/);
  await page.screenshot({ path: join(OUT, 'keep-row.png') });
  await axeOn(page, 'a keep row', '[data-testid="keep-msg"]');
  await keepRow.getByTestId('undo-turn').click();
  await dialog.waitFor();
  await dialog.getByTestId('undo-turn-confirm').click();
  await dialog.getByTestId('undo-turn-done').waitFor();
  assert.deepEqual(await raw('index.html'), beforeKeep, 'the keep undone from its row');
  await dialog.getByTestId('undo-turn-cancel').click();
  await dialog.waitFor({ state: 'detached' });
  await keepRow.getByTestId('redo-turn').waitFor();

  // 15. Each finished turn is one card on one row (#620): its preview,
  // status and number, Compare, Undo or Redo and ⋯, none wrapped at
  // 1360 × 860 or 900 × 600. Two turns marked open Compare with A after
  // the earlier one and B after the later one.
  log('15. turn cards and two turns marked');
  const cards = page.locator('.turn-card');
  for (const [width, height] of [[1360, 860], [900, 600]]) {
    await page.setViewportSize({ width, height });
    await until(async () => (await cards.count()) === runs.length, `a card per turn at ${width}`);
    const rows = await cards.evaluateAll((els) => els.map((card) => {
      const box = card.getBoundingClientRect();
      const acts = [...card.querySelectorAll(':scope > .btn, :scope > .icon-btn, :scope > .menu-wrap')]
        .map((e) => e.getBoundingClientRect());
      return {
        acts: acts.length,
        compare: !!card.querySelector(':scope > [data-testid="compare-turn"]'),
        tops: new Set(acts.map((r) => Math.round(r.top + r.height / 2))).size,
        inside: acts.every((r) => r.right <= box.right + 0.5),
        high: Math.round(box.height),
      };
    }));
    for (const [i, r] of rows.entries()) {
      assert.equal(r.compare, true, `Compare on turn ${i + 1} at ${width}`);
      assert.ok(r.acts >= 3 && r.tops === 1 && r.inside, `turn ${i + 1} at ${width}: ${JSON.stringify(r)}`);
      assert.ok(r.high <= 64, `one row at ${width}: ${r.high} px`);
    }
    await page.screenshot({ path: join(OUT, `turn-cards-${width}.png`) });
  }
  // The preview of the page after the turn loads near the view, from the
  // compare route, with no script.
  const lastThumb = assistant.last().getByTestId('turn-thumb');
  await lastThumb.scrollIntoViewIfNeeded();
  await until(async () => (await lastThumb.getAttribute('data-shown')) === 'frame', 'the last turn\'s preview');
  const thumbFrame = lastThumb.locator('iframe');
  assert.match(await thumbFrame.getAttribute('src'), /\/checkpoint\/after\/[^?]+\/[a-z]+\.html$/);
  assert.equal(await thumbFrame.getAttribute('sandbox'), '');
  // A turn whose checkpoint cannot be read: a plain box.
  const isSideFile = (url) => url.pathname.endsWith('/checkpoint/file');
  await page.route(isSideFile, (route) => route.fulfill({ status: 500, json: { error: 'no' } }));
  await page.reload();
  await composer.waitFor({ timeout: 60_000 });
  await assistant.last().getByTestId('turn-thumb').scrollIntoViewIfNeeded();
  await until(async () => (await assistant.last().getByTestId('turn-thumb').getAttribute('data-shown')) === 'plain', 'a plain box');
  assert.equal(await assistant.last().getByTestId('turn-thumb').locator('iframe').count(), 0);
  await page.unroute(isSideFile);
  // An undone turn's card: dimmed, with Redo, and its words still read
  // (axe colour contrast, #620). Turn 1 read as undone.
  const isFirstCheckpoint = (url) => url.pathname === `/api/runs/${runs[0]}/checkpoint` && !url.search;
  await page.route(isFirstCheckpoint, async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.state = 'undone';
    body.undone = body.changes.map((c) => c.path);
    await route.fulfill({ response: res, json: body });
  });
  await page.reload();
  await composer.waitFor({ timeout: 60_000 });
  const undoneCard = assistant.first().locator('.turn-card');
  await undoneCard.getByTestId('redo-turn').waitFor();
  assert.equal(await undoneCard.getByTestId('compare-turn').isVisible(), true, 'Compare on an undone turn');
  assert.equal(await undoneCard.evaluate((e) => getComputedStyle(e).borderTopStyle), 'dashed');
  // axe leaves text under an ancestor's opacity as "incomplete": the
  // words' contrast is measured here, the opacity up to the card counted.
  const undoneContrast = () => undoneCard.evaluate((card) => {
    const rgb = (c) => (c.match(/[\d.]+/g) || []).map(Number);
    const lum = ([r, g, b]) => [r, g, b].map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; })
      .reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
    const bg = rgb(getComputedStyle(card).backgroundColor);
    const out = [];
    for (const el of card.querySelectorAll('.run-status strong, .turn-card-num, .turn-card-sub .subtle, .turn-card-file')) {
      if (!el.textContent.trim() || el.getBoundingClientRect().width < 2) continue;
      let alpha = rgb(getComputedStyle(el).color)[3] ?? 1;
      for (let e = el; e && e !== card; e = e.parentElement) alpha *= Number(getComputedStyle(e).opacity);
      const fg = rgb(getComputedStyle(el).color).slice(0, 3).map((v, i) => v * alpha + bg[i] * (1 - alpha));
      const [hi, lo] = [lum(fg), lum(bg)].sort((x, y) => y - x);
      out.push([el.className || el.tagName, Math.round(((hi + 0.05) / (lo + 0.05)) * 100) / 100]);
    }
    return out;
  });
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    const ratios = await undoneContrast();
    assert.ok(ratios.length >= 2 && ratios.every(([, r]) => r >= 4.5), `undone card words, ${scheme}: ${JSON.stringify(ratios)}`);
    await axeOn(page, `an undone turn card, ${scheme}`, '.turn-card:has([data-testid="redo-turn"])');
  }
  await page.emulateMedia({ colorScheme: 'light' });
  await page.unroute(isFirstCheckpoint);
  await page.reload();
  await composer.waitFor({ timeout: 60_000 });
  await until(async () => (await cards.count()) === runs.length, 'the cards after the reload');
  // ⋯ by keyboard: Enter opens it on its first item, Esc closes it and
  // gives focus back.
  const more = assistant.last().getByTestId('turn-more');
  await more.focus();
  await page.keyboard.press('Enter');
  const moreMenu = page.getByTestId('turn-more-menu');
  await moreMenu.waitFor();
  await until(() => page.evaluate(() => !!document.activeElement?.closest('[data-testid="turn-more-menu"]')), 'focus in the menu');
  await axeOn(page, 'a turn card with its menu', '.msg.assistant:has([data-testid="turn-more"][aria-expanded="true"])');
  await page.keyboard.press('Escape');
  await moreMenu.waitFor({ state: 'detached' });
  await until(() => page.evaluate(() => document.activeElement?.dataset.testid === 'turn-more'), 'focus back on ⋯');
  // Mark turn 3, then turn 1: the bar names them in chat order.
  const bar = page.getByTestId('compare-marked');
  await assistant.nth(2).getByTestId('turn-mark').click();
  assert.equal(await bar.count(), 0, 'no bar for one turn');
  assert.equal(await assistant.nth(2).getByTestId('turn-mark').getAttribute('aria-pressed'), 'true');
  await assistant.nth(0).getByTestId('turn-mark').focus();
  await page.keyboard.press('Enter');
  await bar.waitFor();
  assert.equal((await bar.locator('.compare-marked-text').textContent()).trim(), 'Compare turn 1 with turn 3');
  await axeOn(page, 'the bar of two turns marked', '[data-testid="compare-marked"]');
  await page.screenshot({ path: join(OUT, 'turn-cards-marked.png') });
  await bar.getByTestId('compare-marked-open').click();
  await compare.waitFor();
  // B is the dialog's own turn (turn 3): "After this turn".
  await until(async () => (await from.inputValue()) === `${runs[0]}:after` && (await to.inputValue()) === `${runs[2]}:after`,
    'Compare opens on the two turns marked');
  assert.match(await optionText(from), /^After turn 1/);
  assert.equal(await optionText(to), 'After this turn');
  await until(async () => /Mock page v1/.test(await frameText('a')), 'A is the page after turn 1');
  await page.keyboard.press('Escape');
  await compare.waitFor({ state: 'detached' });
  // Clear: the bar goes, and the marks with it.
  await bar.getByTestId('compare-marked-clear').click();
  await bar.waitFor({ state: 'detached' });
  assert.equal(await page.locator('[data-testid="turn-mark"][aria-pressed="true"]').count(), 0);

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
