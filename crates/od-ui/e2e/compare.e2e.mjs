// UI e2e, version compare (#526): two versions of a page picked in the
// Versions panel (or one and the current one) open the compare view.
// Side by side scrolls both frames together, with no echo between them;
// on a deck both frames show the same slide, the slide buttons move both
// and `[`/`]` step through the slides that changed (from the dialog and
// from inside a frame). Overlay lays B over A (split or opacity); Source
// lists the lines added and removed with line numbers and folds unchanged
// runs. Esc closes, from the dialog or from inside a frame; arrows inside
// the dialog move no slide of the deck behind it. The slide buttons show
// too when the frames load before their box is measured, and when a
// frame's first deck messages are lost (#654); a frame that loads late, or
// whose report comes late, pulls neither back. Restore A from the
// compare view writes and answers as Restore in the list: the same
// version note, and the same refusal over a page that is not UTF-8.
// Chromium and WebKit (the desktop's WKWebView runs the frames' scripts);
// axe on the compare view in Chromium.
//
// Port: OD_E2E_PORT + 25 (or OD_E2E_COMPARE_PORT). Run through ./run.sh.

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { filesOpen } from './files-open.mjs';
import { toggleHistory } from './studio-bar.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_COMPARE_PORT || Number(process.env.OD_E2E_PORT || 17461) + 25);
const BASE = `http://127.0.0.1:${PORT}`;
const AXE = createRequire(import.meta.url).resolve('axe-core/axe.min.js');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:compare]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

/** Holds for `ms`: `fn` must stay truthy all along. */
async function stays(fn, label, ms = 600) {
  const start = Date.now();
  while (Date.now() - start < ms) {
    assert.ok(await fn(), label);
    await sleep(50);
  }
}

// `speaks`: the deck also reports its slide itself, on its first paint and
// at every step, as the framework's decks do.
const DECK = (two, four, speaks = false) => `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:40px system-ui}.slide{display:none;width:100vw;height:100vh;padding:40px;box-sizing:border-box}
.slide.active{display:block}.slide::after{content:'';display:block;height:400px}
</style></head><body>
<section class="slide active"><h1>One</h1></section>
<section class="slide"><h1>${two}</h1></section>
<section class="slide"><h1>Three</h1></section>
<section class="slide"><h1>${four}</h1></section>
<script>
var i = 0, s = [].slice.call(document.querySelectorAll('.slide'));
function show(n) { i = Math.max(0, Math.min(s.length - 1, n)); s.forEach(function (e, k) { e.classList.toggle('active', k === i); });${speaks ? " parent.postMessage({ type: 'od:slide-state', active: i, count: s.length }, '*');" : ''} }
addEventListener('keydown', function (e) {
  if (e.key === 'ArrowRight') show(i + 1);
  if (e.key === 'ArrowLeft') show(i - 1);
  if (e.key === 'Home') show(0);
  if (e.key === 'End') show(s.length - 1);
});
${speaks ? 'show(0);' : ''}
</script></body></html>`;

// A page five screens tall; B a line changed and a block more.
const LONG = (word, more) => `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:16px system-ui}p{height:200px;margin:0}
</style></head><body>
${Array.from({ length: 20 }, (_, i) => `<p>Row ${i + 1}${i === 9 ? ` ${word}` : ''}</p>`).join('\n')}${more ? '\n<p>Row more</p>' : ''}
</body></html>`;

// #654, both off until a step turns them on. `__lateBox`: the compare box
// is measured only that many ms after its frames could load (a slow
// machine), so they load 1 px tall. `__loseFirst`: a compare frame's
// first `od:deck-ready` and first `od:slide-state` never reach the app.
// `__lateA`: frame A's slide reports reach it that many ms late.
const faults = () => {
  if (window.top !== window) return;
  const Real = window.ResizeObserver;
  window.ResizeObserver = class extends Real {
    constructor(cb) {
      super((entries, obs) => {
        const late = window.__lateBox && entries.some((e) => e.target.matches('.compare-box'));
        if (late) setTimeout(() => cb(entries, obs), window.__lateBox);
        else cb(entries, obs);
      });
    }
  };
  // Registered before the app's own listener, so it can keep a message from it.
  window.__lost = [];
  window.addEventListener('message', (e) => {
    const type = e.data && e.data.type;
    if (window.__lateA && type === 'od:slide-state' && !e.late
      && document.querySelector('[data-testid="compare-frame-a"]')?.contentWindow === e.source) {
      e.stopImmediatePropagation();
      window.__heldA = e.data.active;
      const again = new MessageEvent('message', { data: e.data, source: e.source });
      again.late = true;
      setTimeout(() => window.dispatchEvent(again), window.__lateA);
      return;
    }
    if (!window.__loseFirst || (type !== 'od:deck-ready' && type !== 'od:slide-state')) return;
    const frame = [...document.querySelectorAll('.compare-frame')].find((f) => f.contentWindow === e.source);
    if (!frame || window.__lost.filter((t) => t === frame.dataset.testid + type).length > 0) return;
    window.__lost.push(frame.dataset.testid + type);
    e.stopImmediatePropagation();
  });
};

const data = mkdtempSync(join(tmpdir(), 'od-e2e-compare-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
const results = {};
let browser;
let current;
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon health');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }),
  });
  const pid = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Compare' }))).json()).project.id;
  const write = async (name, content) => {
    const r = await fetch(`${BASE}/api/projects/${pid}/files`, json({ name, content, overwrite: true }));
    assert.equal(r.status, 200, `write ${name}`);
  };
  const versions = async (name) => (await (await fetch(`${BASE}/api/projects/${pid}/files/${name}/versions`)).json()).versions;
  await write('long.html', LONG('apple', false));
  await write('long.html', LONG('pear', true));
  await write('deck.html', DECK('Two', 'Four'));
  await write('deck.html', DECK('Two changed', 'Four changed'));
  await write('speaks.html', DECK('Two', 'Four', true));
  await write('speaks.html', DECK('Two changed', 'Four changed', true));
  await write('page.html', '<!doctype html><h1 id="t">Page one</h1>');
  await write('page.html', '<!doctype html><h1 id="t">Page two</h1>');

  for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) {
    browser = await engine.launch({ headless: true });
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await context.addInitScript(filesOpen);
    await context.addInitScript(faults);
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
        return route.continue();
      }
      return route.abort();
    });
    const page = await context.newPage();
    current = page;
    const pageErrors = [];
    page.on('pageerror', (e) => { pageErrors.push(e.message); log(name, 'page error:', e.message); });
    page.on('console', (m) => {
      if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 800));
    });
    const row = (path) => page.locator(`[data-testid="file-row"][data-path="${path}"]`);
    const version = (n) => page.locator(`[data-testid="version"][data-version="${n}"]`);
    const dialog = page.getByTestId('compare');
    const frameA = page.frameLocator('[data-testid="compare-frame-a"]');
    const frameB = page.frameLocator('[data-testid="compare-frame-b"]');
    const open = async (file, picks) => {
      await row(file).click();
      if ((await page.getByTestId('versions').count()) === 0) await toggleHistory(page);
      await version(picks[0]).waitFor();
      for (const n of picks) await version(n).getByTestId('version-compare').check();
      await page.getByTestId('compare-open').click();
      await dialog.waitFor();
    };
    const closed = () => until(async () => (await dialog.count()) === 0, 'compare closed');

    await page.goto(`${BASE}/projects/${pid}`);

    // 1. Two picked: side by side, scrolled together, no echo.
    await open('long.html', [1, 2]);
    assert.match(await dialog.locator('h2').textContent(), /v1.*v2/);
    await frameA.locator('p', { hasText: 'Row 10 apple' }).waitFor();
    await frameB.locator('p', { hasText: 'Row 10 pear' }).waitFor();
    await page.evaluate(() => {
      window.__scrolls = 0;
      addEventListener('message', (e) => { if (e.data && e.data.type === 'od:scroll') window.__scrolls++; });
    });
    const top = (f) => f.locator('body').evaluate(() => (document.scrollingElement || document.documentElement).scrollTop);
    await frameA.locator('body').evaluate(() => { (document.scrollingElement || document.documentElement).scrollTop = 1500; });
    // B is taller by a row: the same fraction of what scrolls, not the same pixels.
    await until(async () => (await top(frameB)) > 1400, 'B follows A');
    const settled = await page.evaluate(() => window.__scrolls);
    await stays(async () => (await page.evaluate(() => window.__scrolls)) === settled, 'frames scroll each other back and forth');
    assert.equal(await top(frameA), 1500, 'A stays where the user put it');
    // And the other way.
    await frameB.locator('body').evaluate(() => { (document.scrollingElement || document.documentElement).scrollTop = 0; });
    await until(async () => (await top(frameA)) === 0, 'A follows B');
    results[`${name}.scroll`] = 'linked, no echo';

    // 2. Overlay: B over A, split then opacity.
    await page.getByTestId('compare-tab-overlay').click();
    const bStyle = () => page.getByTestId('compare-frame-b').getAttribute('style');
    await until(async () => /clip-path: inset\(0(px)? 0(px)? 0(px)? 50%\)/.test(await bStyle()), 'B split at half');
    await page.getByTestId('compare-amount').fill('20');
    await until(async () => /20%/.test(await bStyle()), 'split moved');
    await page.getByTestId('compare-fade').click();
    await until(async () => /opacity: 0\.2/.test(await bStyle()), 'B at 20% opacity');
    results[`${name}.overlay`] = 'split and opacity';

    // 3. Source: lines with their numbers, unchanged runs folded.
    await page.getByTestId('compare-tab-source').click();
    const src = page.getByTestId('compare-source');
    await src.waitFor();
    const del = src.getByTestId('diff-del');
    const add = src.getByTestId('diff-add');
    await del.first().waitFor();
    assert.equal(await del.count(), 1);
    assert.match(await del.first().textContent(), /Row 10 apple/);
    assert.equal(await add.count(), 2, 'the changed row and the row more');
    assert.match(await del.first().locator('td').first().textContent(), /^\d+$/);
    assert.ok((await src.getByTestId('diff-fold').count()) >= 1, 'an unchanged run folded');
    assert.match(await src.getByTestId('diff-stats').textContent(), /2 lines added, 1 removed/);
    results[`${name}.source`] = 'rows, numbers, folds';

    if (name === 'chromium') {
      for (const tab of ['source', 'overlay', 'side']) {
        await page.getByTestId(`compare-tab-${tab}`).click();
        await page.addScriptTag({ path: AXE });
        const found = await page.evaluate(() => window.axe.run(document.querySelector('[data-testid="compare"]'), {
          runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] },
          rules: { 'label-content-name-mismatch': { enabled: true } },
          iframes: false,
          resultTypes: ['violations'],
        }));
        const bad = found.violations
          .filter((v) => v.impact === 'critical' || v.impact === 'serious' || v.id === 'label-content-name-mismatch')
          .map((v) => `${v.id}: ${v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' | ')}`);
        assert.deepEqual(bad, [], `axe on the ${tab} tab`);
      }
      results.axe = 'no violation on the three tabs';
    }

    // 4. Esc from the dialog's controls, then from inside a frame.
    await page.getByTestId('compare-tab-side').focus();
    await page.keyboard.press('Escape');
    await closed();
    for (const n of [1, 2]) await version(n).getByTestId('version-compare').uncheck();
    await open('long.html', [1, 2]);
    await frameA.locator('p').first().click();
    await page.keyboard.press('Escape');
    await closed();
    results[`${name}.esc`] = 'from the dialog and from a frame';

    // 5. A deck, v1 with the current one: same slide in both, buttons and
    // `[`/`]` move both; arrows in the dialog leave the deck behind alone.
    await row('deck.html').click();
    await until(async () => (await page.getByTestId('deck-counter').textContent()) === '1 / 4', 'deck shown');
    await version(1).getByTestId('version-compare').check();
    assert.match(await page.getByTestId('compare-open').textContent(), /current/i);
    await page.getByTestId('compare-open').click();
    await dialog.waitFor();
    const shows = async (f, h) => (await f.locator('.slide.active h1').textContent()) === h;
    const both = (a, b, label) => until(async () => (await shows(frameA, a)) && (await shows(frameB, b)), label);
    const at = page.getByTestId('compare-slide');
    await until(async () => (await at.textContent()) === '1 / 4', 'compare on slide 1');
    await page.getByTestId('compare-next').click();
    await both('Two', 'Two changed', 'next moves both');
    await page.getByTestId('compare-prev').click();
    await both('One', 'One', 'prev moves both');
    // `[`/`]` need the diff's changed slides.
    await until(async () => await page.getByTestId('compare-next-change').isEnabled(), 'changed slides known');
    await page.getByTestId('compare-tab-side').focus();
    await page.keyboard.press(']');
    await both('Two', 'Two changed', '] to the first slide changed');
    await page.keyboard.press(']');
    await both('Four', 'Four changed', '] to the next slide changed');
    await page.keyboard.press('[');
    await both('Two', 'Two changed', '[ back');
    await frameB.locator('.slide.active h1').click();
    await page.keyboard.press(']');
    await both('Four', 'Four changed', '] from inside a frame');
    await page.getByTestId('compare-prev').focus();
    await page.keyboard.press('ArrowRight');
    await stays(async () => (await page.getByTestId('deck-counter').textContent()) === '1 / 4', 'an arrow in the dialog moved the deck behind it');
    await page.keyboard.press('Escape');
    await closed();
    results[`${name}.deck`] = 'linked slides, [ ], no arrows behind';

    // 5b. #654: the slide buttons show, and move both frames, when the
    // frames load before their box is measured, then when each frame's
    // first deck messages are lost.
    const deckAgain = async (label) => {
      await page.getByTestId('compare-open').click();
      await dialog.waitFor();
      await until(async () => (await at.textContent({ timeout: 500 })) === '1 / 4', `${label}: slide buttons`);
      await page.getByTestId('compare-next').click();
      await both('Two', 'Two changed', `${label}: next moves both`);
      await page.getByTestId('compare-tab-side').focus();
      await page.keyboard.press('Escape');
      await closed();
    };
    await page.evaluate(() => { window.__lateBox = 1500; });
    await deckAgain('box measured late');
    await page.evaluate(() => { window.__lateBox = 0; window.__loseFirst = true; });
    await deckAgain('first messages lost');
    const lost = await page.evaluate(() => { window.__loseFirst = false; return window.__lost; });
    assert.equal(lost.length, 4, `both frames lost both messages: ${lost}`);
    results[`${name}.deckLate`] = 'measured late, first messages lost';

    // 5c. A frame's word from before a move takes neither frame back: A's
    // reports half a second late, and B loading once A is two slides on.
    await page.getByTestId('compare-open').click();
    await dialog.waitFor();
    await until(async () => (await at.textContent()) === '1 / 4', 'late reports: slide buttons');
    await until(async () => await page.getByTestId('compare-next-change').isEnabled(), 'late reports: changed slides');
    await page.evaluate(() => { window.__lateA = 500; });
    await page.getByTestId('compare-tab-side').focus();
    await page.keyboard.press(']');
    await both('Two', 'Two changed', 'late reports: first ]');
    // A said it is on slide 2, and the app has not heard it yet.
    await until(async () => await page.evaluate(() => window.__heldA === 1), 'late reports: A reported');
    await page.keyboard.press(']');
    await both('Four', 'Four changed', 'late reports: second ]');
    await stays(async () => (await shows(frameA, 'Four')) && (await shows(frameB, 'Four changed')) && (await at.textContent()) === '4 / 4',
      'a late report took the frames back', 1200);
    await page.evaluate(() => { window.__lateA = 0; });
    // A slide the user moves in a frame still moves the other.
    await frameA.locator('.slide.active h1').click();
    await page.keyboard.press('ArrowLeft');
    await both('Three', 'Three', 'B follows a move made in A');
    await until(async () => (await at.textContent()) === '3 / 4', 'the buttons follow a move made in A');
    await page.keyboard.press('Escape');
    await closed();
    await version(1).getByTestId('version-compare').uncheck();
    for (const file of ['deck.html', 'speaks.html']) {
      let release;
      const held = new Promise((r) => { release = r; });
      const list = await versions(file);
      const newest = list.find((v) => v.current).id;
      const holdB = async (route) => { await held; await route.continue(); };
      const isB = (url) => url.pathname.endsWith(`/versions/${newest}`) && url.searchParams.has('compare');
      await page.route(isB, holdB);
      await row(file).click();
      await until(async () => (await page.getByTestId('deck-counter').textContent()) === '1 / 4', `${file} shown`);
      await version(1).getByTestId('version-compare').check();
      await page.getByTestId('compare-open').click();
      await dialog.waitFor();
      await until(async () => (await at.textContent()) === '1 / 4', `${file}: A alone`);
      await page.getByTestId('compare-next').click();
      await page.getByTestId('compare-next').click();
      await until(async () => shows(frameA, 'Three'), `${file}: A two slides on`);
      assert.equal(await page.getByTestId('compare-frame-b').count(), 0, 'B still held');
      release();
      await both('Three', 'Three', `${file}: B comes to A's slide`);
      await stays(async () => (await shows(frameA, 'Three')) && (await shows(frameB, 'Three')) && (await at.textContent()) === '3 / 4',
        `${file}: B loading late took A back`, 1200);
      await page.unroute(isB, holdB);
      await page.getByTestId('compare-tab-side').focus();
      await page.keyboard.press('Escape');
      await closed();
      await version(1).getByTestId('version-compare').uncheck();
    }
    results[`${name}.deckOrder`] = 'late report, late frame, a deck that speaks';

    if (name === 'chromium') {
      // 6. Restore A from the compare view: as Restore in the list.
      await open('page.html', [1]);
      const before = (await versions('page.html')).length;
      await page.getByTestId('compare-restore-a').click();
      await closed();
      const front = page.frameLocator('iframe[data-testid="preview"]');
      await front.locator('#t', { hasText: 'Page one' }).waitFor();
      await until(async () => (await versions('page.html')).length === before + 1, 'a restore version');
      const after = await versions('page.html');
      const restored = after[after.length - 1];
      assert.equal(restored.source, 'restore');
      assert.equal(restored.restoreFromVersionId, after[0].id);
      await version(restored.version).getByTestId('version-note').filter({ hasText: 'Restore v1' }).waitFor();
      // A page that is not UTF-8: the compare view's refusal is the list's.
      const latin1 = Buffer.from([0x3c, 0x70, 0x3e, 0xff, 0xfe, 0x0a]);
      writeFileSync(join(data, 'projects', pid, 'page.html'), latin1);
      for (const n of [1, 2]) await version(n).getByTestId('version-compare').check();
      await page.getByTestId('compare-open').click();
      await dialog.waitFor();
      await page.getByTestId('compare-restore-a').click();
      await closed();
      const notice = page.getByTestId('notice');
      await notice.waitFor();
      const fromCompare = await notice.textContent();
      assert.match(fromCompare, /Restore failed/);
      await notice.getByRole('button', { name: 'Close' }).click();
      await until(async () => (await notice.count()) === 0, 'notice closed');
      await version(1).getByTestId('version-restore').click();
      await notice.waitFor();
      assert.equal(await notice.textContent(), fromCompare);
      const onDisk = Buffer.from(await (await fetch(`${BASE}/api/projects/${pid}/raw/page.html`)).arrayBuffer());
      assert.ok(onDisk.equals(latin1), 'the page that is not UTF-8 is left as it was');
      results.restore = 'same note, same refusal';
    }

    assert.deepEqual(pageErrors, [], `${name}: page errors`);
    await browser.close();
    browser = undefined;
  }
  console.log(JSON.stringify(results, null, 2));
  log('PASS');
} catch (e) {
  console.error('[e2e:compare] FAIL', e);
  const shot = new URL('./test-results/compare-fail.png', import.meta.url).pathname;
  await current?.screenshot({ path: shot }).then(() => console.error('[e2e:compare] screenshot', shot)).catch(() => {});
  process.exitCode = 1;
} finally {
  if (browser) await browser.close().catch(() => {});
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
