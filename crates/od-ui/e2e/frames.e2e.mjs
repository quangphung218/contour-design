// UI e2e, frames near the view (port OD_E2E_PORT + 23, or
// OD_E2E_FRAMES_PORT): a deck's thumbnail rail and the Projects covers hold
// a live page only near what is shown (`lazy_frame::Near`). A thumbnail or
// cover loads within 200px of its scroll box, goes once it is more than two
// boxes away (its box keeps its size), and loads again on the way back, on
// its own slide and on the deck as written last. So at most the box and two
// boxes each side are live: the bounds below are worked out from the sizes
// in the page, not set by hand. Chromium and WebKit (the desktop app is
// WKWebView).
//
// Run through ./run.sh (builds the bundle and `od` first).
//
// Also (#694): the slide buttons, the thumbnails and Present get to both
// ends of a deck that has no Home and End keys.
//
// Also (#430): a design's own font (`@font-face`) and module script load in
// the preview frame, on Chromium and WebKit: the sandboxed frame has an
// opaque origin, so both are CORS loads with `Origin: null` (WebKit loads a
// font without CORS), and Chromium sends no `Referer` from it. They go
// through the preview scope of the `<base href>` the daemon puts in the
// page, which lets them in, with a design's `no-referrer` too. The same
// files read from a sandboxed frame that is not the app's are refused.
// Every page the frame shows carries that scope: one over 2 MiB (no
// bridge, the `<base>` alone) and a cover (`still=1`, `sandbox=""`).
// A link within such a page (`#s2`) stays in the page (#646).

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_FRAMES_PORT || Number(process.env.OD_E2E_PORT || 17461) + 23);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/frames/', import.meta.url).pathname;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:frames]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

/** Polls `fn` until it returns `true`; the last other value goes in the error. */
async function until(fn, label, timeout = 20_000) {
  const start = Date.now();
  let last;
  while (Date.now() - start < timeout) {
    last = await fn().catch((e) => e.message);
    if (last === true) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label} (last: ${JSON.stringify(last)})`);
}

async function healthy() {
  try {
    return (await fetch(`${BASE}/api/health`)).ok;
  } catch {
    return false;
  }
}

// The margins of `lazy_frame.rs`: loads within NEAR px, goes past FAR boxes.
const NEAR = 200;
const FAR = 2;

const SLIDES = 40;
// A deck that moves only by its own keys, as the agent's decks do: a thumb
// shows its slide only once the bridge in it drove it there.
// `ends: false` leaves out Home and End, as many bundled templates do (#694).
const DECK = (tag, { slides = SLIDES, ends = true } = {}) => `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:80px system-ui}.slide{display:none;width:100vw;height:100vh;padding:60px;box-sizing:border-box}
.slide.active{display:block}
</style></head><body>
${Array.from({ length: slides }, (_, k) => `<section class="slide${k ? '' : ' active'}"><h1>${tag} ${k + 1}</h1></section>`).join('\n')}
<script>
var i = 0, s = [].slice.call(document.querySelectorAll('.slide'));
function show(n) { i = Math.max(0, Math.min(s.length - 1, n)); s.forEach(function (e, k) { e.classList.toggle('active', k === i); }); }
addEventListener('keydown', function (e) {
  if (e.key === 'ArrowRight') show(i + 1);
  if (e.key === 'ArrowLeft') show(i - 1);
  ${ends ? "if (e.key === 'Home') show(0); if (e.key === 'End') show(s.length - 1);" : ''}
});
</script></body></html>`;
const PROJECTS = 150;
const COVER = (n) => `<!doctype html><html><head><meta charset="utf-8"></head><body><h1>Cover ${n}</h1></body></html>`;

const data = mkdtempSync(join(tmpdir(), 'od-e2e-frames-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
const results = {};

/** What a deck copy shows: the heading of its active slide, or null. */
async function shown(locator) {
  const handle = await locator.elementHandle({ timeout: 500 }).catch(() => null);
  const frame = handle && (await handle.contentFrame());
  if (!frame) return null;
  return frame.evaluate(() => document.querySelector('.slide.active h1')?.textContent ?? null);
}

/**
 * How many items a scroll box holds live at most: the box and FAR boxes
 * each side, in rows of `pitch` px, `columns` a row (+ a row cut at each
 * end); and when it opens, the box and NEAR px below it.
 */
function bounds(height, pitch, columns) {
  return {
    open: (Math.ceil((height + NEAR) / pitch) + 1) * columns,
    any: (Math.ceil(((1 + 2 * FAR) * height) / pitch) + 2) * columns,
  };
}

async function run(engine, name, deck) {
  const browser = await engine.launch({ headless: true });
  let page;
  // Every console error or warning, for the report of a step that fails.
  const said = [];
  // Requests still open when a step fails: on the Linux runner WebKit's
  // Studio showed no files with no failed request (beta.80 release).
  const open = new Map();
  try {
    // No `context.route`: these pages fetch nothing from outside (the raw
    // pages' CSP allows no network), and on the Linux runner WebKit's
    // intercepted requests left the Studio with no file list (#404 CI).
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    page = await context.newPage();
    page.on('console', (m) => {
      if (['error', 'warning'].includes(m.type())) said.push(`${m.type()}: ${m.text().slice(0, 300)}`);
    });
    page.on('requestfailed', (r) => said.push(`failed: ${r.method()} ${r.url()} ${r.failure()?.errorText ?? ''}`));
    page.on('request', (r) => { if (r.url().startsWith(BASE)) open.set(r, `${r.method()} ${r.url().replace(BASE, '')} @${Date.now() % 100000}`); });
    page.on('requestfinished', (r) => open.delete(r));
    page.on('requestfailed', (r) => open.delete(r));
    page.on('response', (r) => {
      if (r.status() >= 400 && r.url().includes('/api/')) said.push(`${r.status()}: ${r.request().method()} ${r.url()}`);
    });
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    page.on('console', (m) => {
      if (m.type() === 'error' && m.text().includes('panicked at')) errors.push(m.text().slice(0, 500));
    });

    // --- Deck: 40 thumbnails, the ones near the rail's view live.
    await deck.write(DECK('A'));
    await page.goto(`${BASE}/projects/${deck.id}`);
    const rail = page.getByTestId('thumb-rail');
    const thumbs = page.getByTestId('deck-thumb');
    await until(async () => (await thumbs.count()) === SLIDES || `${await thumbs.count()} thumbs`, `${SLIDES} thumbnails`);
    const live = () => page.locator('iframe[data-thumb]').count();
    const copy = (i) => page.locator(`iframe[data-thumb="${i}"]`);
    const onSlide = (i, text) => until(async () => (await shown(copy(i))) === text || `${await shown(copy(i))}`, `thumb ${i + 1} on "${text}"`);
    await onSlide(0, 'A 1');
    await onSlide(2, 'A 3');
    const box = await thumbs.nth(0).boundingBox();
    const pitch = (await thumbs.nth(1).boundingBox()).y - box.y;
    const railHeight = await rail.evaluate((r) => r.clientHeight);
    const deckBound = bounds(railHeight, pitch, 1);
    const atOpen = await live();
    log(name, `rail ${railHeight}px, pitch ${pitch}px, bounds`, deckBound, 'live at open', atOpen);
    assert.ok(atOpen <= deckBound.open, `${name}: ${atOpen} thumbnails live when the deck opens, more than ${deckBound.open}`);
    assert.equal(await copy(SLIDES - 1).count(), 0, `${name}: the last thumbnail is not loaded at the top`);

    // A rail down: the first thumbs are near enough to stay.
    await rail.evaluate((r, h) => { r.scrollTop = h; }, railHeight);
    const below = Math.min(SLIDES - 1, Math.ceil((2 * railHeight) / pitch) - 1);
    await onSlide(below, `A ${below + 1}`);
    assert.equal(await copy(0).count(), 1, `${name}: a thumbnail one rail away stays`);

    // Down to the bottom: the last ones load on their slides, the first ones
    // go and leave their box as it was.
    let most = 0;
    const toBottom = async () => {
      for (let y = 0; y <= SLIDES * pitch; y += railHeight / 3) {
        await rail.evaluate((r, top) => { r.scrollTop = top; }, y);
        await sleep(60);
        most = Math.max(most, await live());
      }
    };
    await toBottom();
    await onSlide(SLIDES - 1, `A ${SLIDES}`);
    await until(async () => (await copy(0).count()) === 0, 'the first thumbnail goes, far from the view');
    const emptied = await thumbs.nth(0).boundingBox();
    assert.deepEqual([emptied.width, emptied.height], [box.width, box.height], `${name}: an emptied thumbnail keeps its size`);
    // Back up, nothing written: they load again, each on its slide.
    for (let y = SLIDES * pitch; y >= 0; y -= railHeight / 3) {
      await rail.evaluate((r, top) => { r.scrollTop = top; }, y);
      await sleep(60);
      most = Math.max(most, await live());
    }
    await onSlide(0, 'A 1');
    await onSlide(2, 'A 3');
    assert.ok(most <= deckBound.any, `${name}: ${most} thumbnails live while scrolling, more than ${deckBound.any}`);

    // The deck written again with the rail at the bottom: the rail is built
    // again at its top, on the deck as written now.
    await toBottom();
    await until(async () => (await copy(0).count()) === 0, 'the first thumbnail goes again');
    const before = await copy(SLIDES - 1).getAttribute('src');
    await deck.write(DECK('B'));
    await onSlide(0, 'B 1');
    await onSlide(2, 'B 3');
    assert.equal(await rail.evaluate((r) => r.scrollTop), 0, `${name}: the rail built again at its top`);
    const after = await copy(0).getAttribute('src');
    assert.notEqual(after.match(/v=\d+/)?.[0], before.match(/v=\d+/)?.[0], `${name}: the thumbnails load the new deck (${before} → ${after})`);
    assert.ok((await live()) <= deckBound.open, `${name}: ${await live()} live after the rail is built again`);
    // Written while they are live: they follow too.
    await deck.write(DECK('C'));
    await onSlide(0, 'C 1');
    await onSlide(1, 'C 2');

    // A phone-wide window hides the rail: no copy at all; wide again, the
    // first ones load (the observers fire again after `display: none`).
    await page.setViewportSize({ width: 420, height: 900 });
    await until(async () => (await live()) === 0 || `${await live()} live`, 'no thumbnail live while the rail is hidden');
    await page.setViewportSize({ width: 1440, height: 900 });
    await onSlide(0, 'C 1');

    // Still a working rail: a click goes to its slide.
    await thumbs.nth(1).click();
    await until(async () => (await page.getByTestId('deck-counter').textContent()) === `2 / ${SLIDES}`, 'the thumbnail goes to slide 2');
    results[`${name} deck`] = `${atOpen} of ${SLIDES} live at open (bound ${deckBound.open}), ≤ ${most} scrolling (bound ${deckBound.any}); emptied box keeps its size; back on their slides, on the deck written since; none while the rail is hidden`;

    // A deck with the arrow keys alone (#694): each control gets to the last
    // slide and the first, and the last thumbnail shows the last slide.
    await deck.write(DECK('D', { slides: 10, ends: false }));
    await until(async () => (await thumbs.count()) === 10 || `${await thumbs.count()} thumbs`, '10 thumbnails');
    const main = page.getByTestId('preview');
    const at = (n) => until(async () => {
      const said = await page.getByTestId('deck-counter').textContent();
      const slide = await shown(main);
      return (said === `${n} / 10` && slide === `D ${n}`) || `counter ${said}, slide ${slide}`;
    }, `the deck on slide ${n}`);
    // The slide shown before (2) is kept over the write.
    await at(2);
    await page.getByTestId('deck-last').click();
    await at(10);
    await page.getByTestId('deck-first').click();
    await at(1);
    await rail.evaluate((r) => { r.scrollTop = r.scrollHeight; });
    await onSlide(9, 'D 10');
    await thumbs.nth(9).click();
    await at(10);
    await page.getByTestId('deck-prev').click();
    await at(9);
    await page.getByTestId('deck-next').click();
    await at(10);
    await page.getByTestId('deck-prev').click();
    await at(9);
    await page.getByTestId('deck-present-menu').click();
    await page.getByTestId('present-fullscreen').click();
    const presenting = async () => (await page.getByTestId('preview-pane').getAttribute('class')).includes('presenting');
    await until(presenting, 'present fullscreen');
    await page.keyboard.press('ArrowRight');
    await at(10);
    await page.keyboard.press('Home');
    await at(1);
    await page.keyboard.press('End');
    await at(10);
    await page.keyboard.press('Escape');
    await until(async () => !(await presenting()), 'Esc leaves the presentation');
    results[`${name} arrow-key deck`] = 'Last, First, Next, the last thumbnail and Present get to both ends';

    // --- Projects: covers load near the view and go far from it.
    await page.goto(`${BASE}/projects`);
    const cards = page.getByTestId('project-card');
    await until(async () => (await cards.count()) >= PROJECTS || `${await cards.count()} cards`, `${PROJECTS} project cards`);
    const covers = () => page.locator('iframe.cover-frame').count();
    const firstCover = cards.first().locator('iframe.cover-frame');
    await until(async () => (await firstCover.count()) === 1, 'the first card has its cover');
    const scroller = page.locator('.main');
    const sizes = await cards.evaluateAll((els) => {
      const tops = [...new Set(els.map((e) => Math.round(e.getBoundingClientRect().top)))].sort((a, b) => a - b);
      const columns = els.filter((e) => Math.round(e.getBoundingClientRect().top) === tops[0]).length;
      return { pitch: tops[1] - tops[0], columns, cardHeight: els[0].getBoundingClientRect().height };
    });
    const height = await scroller.evaluate((m) => m.clientHeight);
    const projectBound = bounds(height, sizes.pitch, sizes.columns);
    log(name, `projects: box ${height}px`, sizes, 'bounds', projectBound);
    // Else the bound says nothing: every cover could be live.
    assert.ok(projectBound.any < PROJECTS, `${name}: ${PROJECTS} projects are too few to tell (bound ${projectBound.any})`);
    const atTop = await covers();
    assert.ok(atTop <= projectBound.open, `${name}: ${atTop} covers live at the top, more than ${projectBound.open}`);
    let peak = atTop;
    const full = await scroller.evaluate((m) => m.scrollHeight);
    for (let y = 0; y <= full; y += height / 2) {
      await scroller.evaluate((m, top) => { m.scrollTop = top; }, y);
      await sleep(60);
      peak = Math.max(peak, await covers());
    }
    await until(async () => (await firstCover.count()) === 0, 'the first cover goes at the bottom');
    const cardEmptied = await cards.first().boundingBox();
    assert.equal(cardEmptied.height, sizes.cardHeight, `${name}: a card keeps its height without its cover`);
    for (let y = full; y >= 0; y -= height / 2) {
      await scroller.evaluate((m, top) => { m.scrollTop = top; }, y);
      await sleep(60);
      peak = Math.max(peak, await covers());
    }
    await scroller.evaluate((m) => { m.scrollTop = 0; });
    await until(async () => (await firstCover.count()) === 1, 'the first cover loads again at the top');
    // A still page runs no script: read its markup.
    const coverHtml = async () => {
      const frame = await (await firstCover.elementHandle()).contentFrame();
      return frame ? frame.content() : '';
    };
    await until(async () => /<h1>D 1<\/h1>/.test(await coverHtml()) || 'not yet', 'the first cover shows its page');
    assert.ok(peak <= projectBound.any, `${name}: ${peak} covers live while scrolling ${PROJECTS} projects, more than ${projectBound.any}`);
    results[`${name} projects`] = `${atTop} live at the top (bound ${projectBound.open}), ≤ ${peak} of ${PROJECTS} scrolling (bound ${projectBound.any}); the first goes at the bottom, its card keeps its height, and loads again at the top`;

    assert.deepEqual(errors, [], `${name}: page errors`);
  } catch (e) {
    // What the page showed when a step failed (CI uploads test-results).
    if (page) {
      mkdirSync(OUT, { recursive: true });
      await page.screenshot({ path: join(OUT, `${name}-failed.png`) }).catch(() => {});
      const state = await page
        .evaluate(() => ({
          url: location.href,
          counter: document.querySelector('[data-testid=deck-counter]')?.textContent ?? null,
          preview: document.querySelector('iframe[data-testid=preview]')?.getAttribute('src') ?? null,
          thumbs: document.querySelectorAll('[data-testid=deck-thumb]').length,
          hidden: document.hidden,
          text: document.body?.innerText.slice(0, 400) ?? null,
        }))
        .catch((err) => ({ unreadable: err.message }));
      log(name, 'failed; page:', JSON.stringify(state));
      log(name, 'console:', JSON.stringify(said.slice(-20)));
      log(name, 'open requests:', JSON.stringify([...open.values()]));
      // Is the daemon stuck, or only this browser's requests? Ask both.
      const probe = async (how, go) => {
        const t = Date.now();
        const got = await go().catch((err) => err.name ?? String(err));
        log(name, `${how}: ${got} in ${Date.now() - t} ms`);
      };
      await probe('daemon from node', () => fetch(`${BASE}/api/projects/${deck.id}`, { signal: AbortSignal.timeout(5000) }).then((r) => r.status));
      await probe('daemon from the page', () =>
        page.evaluate((u) => fetch(u, { signal: AbortSignal.timeout(5000) }).then((r) => r.status).catch((e) => e.name), `/api/projects/${deck.id}`),
      );
    }
    throw e;
  } finally {
    await browser.close();
  }
}

// --- A design's font and module script in the preview frame (#430).
const FONT = readFileSync(new URL('../vendor/fonts/Geist-Variable.woff2', import.meta.url)).toString('base64');
const ASSET_PAGE = (meta) => `<!doctype html><html><head><meta charset="utf-8">${meta}
<style>@font-face { font-family: Brand; src: url(font.woff2) format('woff2'); } h1 { font-family: Brand, serif; }</style>
<script type="module" src="mod.js"></script></head><body><h1 id="h">Tea</h1></body></html>`;
// Over the bridge's 2 MiB (`MAX_INJECT_BYTES`): served without the bridge.
const BIG_PAGE = ASSET_PAGE('').replace('</body>', `<!-- ${'x'.repeat(2 * 1024 * 1024)} --></body>`);
// The Studio's preview frame (`studio.rs`), in a page of the app's origin.
const FRAME_SANDBOX = 'allow-scripts allow-forms allow-popups allow-modals';

/** What a frame got: its font loaded, its module ran. */
const frameState = () =>
  document.fonts
    .load('16px Brand')
    .then((faces) => faces.length > 0 && document.fonts.check('16px Brand'), () => false)
    .then((font) => ({ font, mod: document.body.dataset.mod ?? null }));

/**
 * Another site on loopback (another port): `/host` holds a sandboxed frame
 * that loads the project's font and module from the daemon, and a module
 * of its own (`/own.js`, CORS allowed) that shows the frame runs.
 */
function otherSite(project) {
  const raw = `${BASE}/api/projects/${project}/raw`;
  const frame = `<!doctype html><html><head><style>@font-face { font-family: Brand; src: url(${raw}/font.woff2) format('woff2'); }</style>
<script type="module" src="${raw}/mod.js"></script></head><body><h1 id="h">Out</h1><script type="module" src="/own.js"></script></body></html>`;
  const server = createServer((req, res) => {
    if (req.url === '/own.js') {
      res.writeHead(200, { 'content-type': 'text/javascript', 'access-control-allow-origin': '*' });
      return res.end("document.body.dataset.own = 'ran';");
    }
    res.writeHead(200, { 'content-type': 'text/html' });
    res.end(req.url === '/frame' ? frame : '<!doctype html><iframe id="o" sandbox="allow-scripts" src="/frame"></iframe>');
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve({ url: `http://127.0.0.1:${server.address().port}`, close: () => server.close() }));
  });
}

// --- A link within the page (#646): the `<base>` into the scope makes
// `#s2` resolve in the scope's folder; a click still stays in the page and
// scrolls there, with the bridge and without it (over 2 MiB). A page that
// cancels the click keeps it; one that only stops it on its way up
// (`stopPropagation`, `stopImmediatePropagation`, `cancelBubble`) does not
// keep the click from staying in the page.
const TOC_PAGE = `<!doctype html><html><head><meta charset="utf-8"><style>section{height:1500px}</style></head><body>
<nav><a id="to2" href="#s2">Two</a> <a id="stopped" href="#s3">Three</a> <a id="own" href="#s3">Own</a>
<a id="now" href="#s2">Two now</a> <a id="bubble" href="#s3">Three bubble</a></nav>
<section id="s1">1</section><section id="s2">2</section><section id="s3">3</section>
<script>
document.getElementById('stopped').addEventListener('click', (e) => e.stopPropagation());
document.getElementById('now').addEventListener('click', (e) => e.stopImmediatePropagation());
document.getElementById('bubble').addEventListener('click', (e) => { e.cancelBubble = true; });
document.getElementById('own').addEventListener('click', (e) => { e.preventDefault(); scrollTo(0, 100); document.body.dataset.own = 'yes'; });
</script></body></html>`;
const BIG_TOC_PAGE = TOC_PAGE.replace('</body>', `<!-- ${'x'.repeat(2 * 1024 * 1024)} --></body>`);

async function anchors(engine, name, project) {
  const browser = await engine.launch({ headless: true });
  try {
    const page = await (await browser.newContext()).newPage();
    await page.goto(`${BASE}/api/health`);
    for (const file of ['toc.html', 'bigtoc.html']) {
      await page.setContent(`<!doctype html><iframe id="f" sandbox="${FRAME_SANDBOX}" src="/api/projects/${project}/raw/${file}?bridge=1&v=1"></iframe>`);
      const frame = page.frameLocator('#f');
      await frame.locator('#to2').waitFor();
      const where = () =>
        frame.locator('body').evaluate(() => ({
          url: location.href,
          y: Math.round(scrollY),
          own: document.body.dataset.own ?? null,
          base: !!document.querySelector('base[data-od-preview-base]'),
          bridge: !!window.__odBridge,
          s2: Math.round(document.getElementById('s2').getBoundingClientRect().top),
          s3: Math.round(document.getElementById('s3').getBoundingClientRect().top),
        }));
      const start = await where();
      assert.ok(start.base, `${name} ${file}: the page has the scope's base`);
      assert.equal(start.bridge, file === 'toc.html', `${name} ${file}: bridge`);
      assert.match(start.url, /\/raw\/(big)?toc\.html\?bridge=1&v=1$/);
      const at = async (hash, id, label) => {
        let got;
        await until(async () => {
          got = await where().catch((e) => e.message);
          return (got.url === start.url + hash && got[id] === 0) || JSON.stringify(got);
        }, `${name} ${file}: ${label}`);
        return got;
      };
      await frame.locator('#to2').click();
      await at('#s2', 's2', '#s2 stays in the page and scrolls to its section');
      await frame.locator('#own').click();
      await until(async () => {
        const got = await where();
        return (got.own === 'yes' && got.y === 100 && got.url === start.url + '#s2') || JSON.stringify(got);
      }, `${name} ${file}: a click the page cancels stays the page's`);
      await frame.locator('#stopped').click();
      await at('#s3', 's3', 'a click the page stops on its way up stays in the page');
      await frame.locator('#now').click();
      await at('#s2', 's2', 'a click the page stops at once (stopImmediatePropagation) stays in the page');
      await frame.locator('#bubble').click();
      await at('#s3', 's3', 'a click the page stops by cancelBubble stays in the page');
      results[`${name} anchors ${file}`] = 'in the page; cancelled kept; stopped three ways, kept in the page';
    }
  } finally {
    await browser.close();
  }
}

async function assets(engine, name, project) {
  const browser = await engine.launch({ headless: true });
  const other = await otherSite(project);
  try {
    const page = await (await browser.newContext()).newPage();
    // What the daemon was sent for the frame's font and module.
    const sent = [];
    page.on('request', (r) => {
      if (/\/(font\.woff2|mod\.js)$/.test(r.url())) sent.push(`${r.url().replace(BASE, '').replace(/preview\/[0-9a-f]+/, 'preview/<scope>')} referer=${r.headers().referer ?? '-'}`);
    });
    await page.goto(`${BASE}/api/health`);
    for (const file of ['index.html', 'noref.html', 'big.html']) {
      sent.length = 0;
      await page.setContent(`<!doctype html><iframe id="f" sandbox="${FRAME_SANDBOX}" src="/api/projects/${project}/raw/${file}?bridge=1&v=1"></iframe>`);
      const frame = page.frameLocator('#f');
      await frame.locator('#h').waitFor();
      let got;
      await until(async () => {
        got = await frame.locator('body').evaluate(frameState);
        return (got.font && got.mod === 'ran') || JSON.stringify(got);
      }, `${name} ${file}: its font and module load`);
      log(name, file, 'sent', JSON.stringify(sent));
      results[`${name} assets ${file}`] = `font and module load; ${sent.join('; ')}`;
    }
    // A project cover (`lazy_frame::LazyFrame`): no script runs in it, its
    // font loads through the scope.
    sent.length = 0;
    await page.setContent(`<!doctype html><iframe id="c" sandbox="" src="/api/projects/${project}/raw/index.html?still=1"></iframe>`);
    const cover = page.frameLocator('#c');
    await cover.locator('#h').waitFor();
    let font;
    await until(async () => {
      font = await cover.locator('body').evaluate(() => document.fonts.check('16px Brand') && [...document.fonts].some((f) => f.family === 'Brand' && f.status === 'loaded'));
      return font || `font ${font}; sent ${JSON.stringify(sent)}`;
    }, `${name} cover: its font loads`);
    assert.ok(sent.every((s) => !s.includes('mod.js')), `${name} cover: a still page loads no script`);
    results[`${name} assets cover`] = `font loads; ${sent.join('; ')}`;
    // A sandboxed frame of another site (a page of `other`, with a Referer
    // of its own) is not let read the project's files: its module never
    // runs, and on Chromium (a CORS font load) its font does not load either.
    // Its own module, from its own site, runs: the frame itself works.
    await page.goto(`${other.url}/host`);
    await page.frameLocator('#o').locator('#h').waitFor();
    await until(async () => (await page.frameLocator('#o').locator('body').evaluate((b) => b.dataset.own ?? null)) === 'ran' || 'not yet', `${name}: the outside frame runs its own module`);
    await sleep(500);
    const out = await page.frameLocator('#o').locator('body').evaluate(frameState);
    assert.equal(out.mod, null, `${name}: a page that is not the app's ran the project's module`);
    if (name === 'chromium') assert.equal(out.font, false, `${name}: a page that is not the app's loaded the project's font`);
    results[`${name} assets outside`] = `module refused; font ${out.font ? 'loaded (no CORS for fonts on WebKit)' : 'refused'}`;
  } finally {
    other.close();
    await browser.close();
  }
}

try {
  await until(healthy, 'daemon healthy');
  await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }) });
  const make = async (name, html) => {
    const id = (await (await fetch(`${BASE}/api/projects`, json({ name }))).json()).project.id;
    const write = async (content) => {
      const r = await fetch(`${BASE}/api/projects/${id}/files`, json({ name: 'index.html', content, overwrite: true }));
      assert.ok(r.ok, `write: ${r.status}`);
    };
    await write(html);
    return { id, write };
  };
  const project = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Assets' }))).json()).project.id;
  for (const [file, content, encoding] of [
    ['index.html', ASSET_PAGE('')],
    ['noref.html', ASSET_PAGE('<meta name="referrer" content="no-referrer">')],
    ['big.html', BIG_PAGE],
    ['toc.html', TOC_PAGE],
    ['bigtoc.html', BIG_TOC_PAGE],
    ['mod.js', "document.body.dataset.mod = 'ran';"],
    ['font.woff2', FONT, 'base64'],
  ]) {
    const r = await fetch(`${BASE}/api/projects/${project}/files`, json({ name: file, content, encoding, overwrite: true }));
    assert.ok(r.ok, `write ${file}: ${r.status}`);
  }
  // Made first: the deck's card stays the first of Projects. No Studio
  // here (#407 is the Studio's): WebKit runs on every platform.
  for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) await assets(engine, name, project);
  for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) await anchors(engine, name, project);
  for (let n = 1; n < PROJECTS; n++) await make(`Cover ${n}`, COVER(n));
  // Made last: the deck's card is the first of Projects.
  const deck = await make('Deck', DECK('A'));
  // WebKit on Linux too: Playwright's WebKit there left this page's fetches
  // open for good in about half the runs while the UI's debug wasm carried
  // its 454 MB `name` section (#407); run.sh drops it (strip-wasm-names.mjs).
  const engines = [[chromium, 'chromium'], [webkit, 'webkit']];
  for (const [engine, name] of engines) await run(engine, name, deck);
  log('results', JSON.stringify(results, null, 2));
} finally {
  daemon.kill('SIGTERM');
  await new Promise((r) => (daemon.exitCode !== null ? r() : daemon.once('exit', r)));
  rmSync(data, { recursive: true, force: true });
}
