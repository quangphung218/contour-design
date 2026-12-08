// UI e2e, device frames (port OD_E2E_PORT + 28, or OD_E2E_DEVICES_PORT),
// on Chromium and WebKit (the desktop app is WKWebView):
// - Phone and Tablet lay the page out at 390×844 and 820×1180, portrait,
//   `100vh` the frame's height, at every window size (#552), and the frame
//   is scaled to fit the pane both ways;
// - zoom goes above 100% while the frame still fits, and past the fit with
//   the stage scrolling; + is off only at the largest step and says so (#553);
// - the size the page lays out at shows beside the device buttons, and not
//   where no page frame shows (code view); a deck shows its 1920×1080 (#554);
// - the side chat's button does not cover the frame (#554);
// - a comment draft on a Phone frame keeps its text and its place when the
//   frame's scale changes under it;
// - axe finds no critical or serious violation on the Studio with the size.
//
// Run through ./run.sh (builds the bundle and `od` first).

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_DEVICES_PORT || Number(process.env.OD_E2E_PORT || 17461) + 28);
const BASE = `http://127.0.0.1:${PORT}`;
const AXE = createRequire(import.meta.url).resolve('axe-core/axe.min.js');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:devices]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

/** Polls `fn` until it returns `true`; the last other value goes in the error. */
async function until(fn, label, timeout = 10_000) {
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

// A page that fills one screen (`100vh`) and has its own button fixed at
// its bottom right, as a chat button or a "Next" call to action.
const PAGE = `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:16px system-ui}#hero{height:100vh;background:#eef}#title{margin:0;padding:16px}
#corner{position:fixed;right:0;bottom:0}
</style></head><body><div id="hero"><h1 id="title">Device page</h1></div><button id="corner">Next</button></body></html>`;
const DECK = `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:40px system-ui}.slide{display:none;width:100vw;height:100vh}.slide.active{display:block}
</style></head><body>
<section class="slide active"><h1>Slide one</h1></section><section class="slide"><h1>Slide two</h1></section>
</body></html>`;

const DEVICES = { Phone: [390, 844], Tablet: [820, 1180] };
const WINDOWS = [[1280, 720], [1360, 860], [1440, 900], [1920, 1200]];

const data = mkdtempSync(join(tmpdir(), 'od-e2e-devices-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});

/** What the page in the preview frame sees. */
async function inner(page) {
  const handle = await page.getByTestId('preview').elementHandle({ timeout: 2000 });
  const frame = await handle.contentFrame();
  return frame.evaluate(() => ({
    w: innerWidth,
    h: innerHeight,
    vh: document.getElementById('hero')?.getBoundingClientRect().height,
    portrait: matchMedia('(orientation: portrait)').matches,
  }));
}

const device = (page, name) => page.getByRole('radiogroup', { name: 'Device' }).getByRole('radio', { name }).click();
const sizeText = (page) => page.getByTestId('device-size').innerText();
const zoomLabel = async (page) => parseInt(await page.getByTestId('zoom-menu').innerText(), 10);
/** The drawn width of the frame in % of the device's width. */
const drawn = async (page, w) => Math.round(((await page.locator('.frame-zoom').boundingBox()).width / w) * 100);
const scrolls = (page) => page.locator('.preview-stage').evaluate((el) => el.scrollHeight > el.clientHeight + 1 || el.scrollWidth > el.clientWidth + 1);

/** Opens the zoom menu (if closed) and returns the item `id`. */
async function zoomItem(page, id) {
  const item = page.getByTestId(id);
  if (!(await item.isVisible().catch(() => false))) await page.getByTestId('zoom-menu').click();
  await item.waitFor({ timeout: 3000 });
  return item;
}
async function closeZoom(page) {
  if (await page.locator('.menu-scrim').count()) await page.keyboard.press('Escape');
}

/** Two equal reads 100 ms apart: the frame's width is animated. */
async function settled(page, w, label) {
  let last = -1;
  let now;
  await until(async () => {
    await sleep(100);
    now = await drawn(page, w);
    const same = now === last;
    last = now;
    return same || `${now}%`;
  }, label);
  return now;
}

async function axe(page) {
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
    .map((v) => `${v.id}: ${v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' | ')}`);
}

const apart = (a, b) => a.x + a.width <= b.x + 0.5 || b.x + b.width <= a.x + 0.5 || a.y + a.height <= b.y + 0.5 || b.y + b.height <= a.y + 0.5;

async function run(engine, name, pid) {
  const browser = await engine.launch({ headless: true });
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    page.on('console', (m) => {
      if (m.type() === 'error' && m.text().includes('panicked at')) errors.push(m.text().slice(0, 500));
    });
    await page.goto(`${BASE}/projects/${pid}`);
    await page.getByTestId('preview').waitFor();
    await until(async () => (await inner(page)).vh > 0, 'the page in the frame');

    // --- #552: the device's size, portrait, at every window size; the
    // frame fits the pane both ways at the default zoom.
    for (const [ww, wh] of WINDOWS) {
      await page.setViewportSize({ width: ww, height: wh });
      for (const [dev, [w, h]] of Object.entries(DEVICES)) {
        await device(page, dev);
        await until(async () => {
          const s = await inner(page);
          return (s.w === w && s.h === h && Math.round(s.vh) === h && s.portrait) || JSON.stringify(s);
        }, `${name} ${ww}×${wh} ${dev}: the page at ${w}×${h}, portrait, 100vh = ${h}`);
        assert.equal(await sizeText(page), `${w}×${h}`, `${name} ${ww}×${wh} ${dev}: size readout`);
        await settled(page, w, `${dev} to settle`);
        assert.equal(await scrolls(page), false, `${name} ${ww}×${wh} ${dev}: the fitted frame overflows the stage`);
        assert.ok(Math.abs((await zoomLabel(page)) - (await drawn(page, w))) <= 1, `${name} ${ww}×${wh} ${dev}: the label is not the size drawn`);
      }
      // Desktop: the pane's own size, as the page sees it.
      await device(page, 'Desktop');
      await until(async () => {
        const s = await inner(page);
        const [w, h] = (await sizeText(page)).split('×').map(Number);
        return (Math.abs(w - s.w) <= 1 && Math.abs(h - s.h) <= 1) || `${w}×${h} vs ${s.w}×${s.h}`;
      }, `${name} ${ww}×${wh} Desktop: the readout is the page's size`);
    }

    // --- #554: the side chat's button is not over the frame, Desktop or Tablet.
    for (const [ww, wh] of [[1280, 720], [1440, 900]]) {
      await page.setViewportSize({ width: ww, height: wh });
      for (const dev of ['Desktop', 'Tablet']) {
        await device(page, dev);
        await until(async () => {
          const [fab, frame] = [await page.getByTestId('side-chat-fab').boundingBox(), await page.locator('.frame-zoom').boundingBox()];
          return apart(fab, frame) || `fab ${JSON.stringify(fab)} frame ${JSON.stringify(frame)}`;
        }, `${name} ${ww}×${wh} ${dev}: the side chat button clear of the frame`);
      }
    }
    // A wide preview: History is a column beside the stage, and the button
    // moves beside it, still off the frame.
    await page.setViewportSize({ width: 1920, height: 1000 });
    for (const dev of ['Desktop', 'Tablet']) {
      await device(page, dev);
      await page.getByTestId('history').click();
      await page.getByTestId('versions').waitFor();
      await until(async () => {
        const [fab, frame] = [await page.getByTestId('side-chat-fab').boundingBox(), await page.locator('.frame-zoom').boundingBox()];
        return apart(fab, frame) || `fab ${JSON.stringify(fab)} frame ${JSON.stringify(frame)}`;
      }, `${name} 1920×1000 ${dev} with History: the side chat button clear of the frame`);
      await page.getByTestId('history').click();
      await page.getByTestId('versions').waitFor({ state: 'detached' });
    }

    // --- #553: room left: + goes above 100% without the stage scrolling.
    await page.setViewportSize({ width: 1920, height: 1600 });
    await device(page, 'Phone');
    await settled(page, 390, 'Phone in a tall pane');
    assert.equal(await zoomLabel(page), 100);
    let plus = await zoomItem(page, 'zoom-in');
    assert.equal(await plus.isEnabled(), true, `${name}: + is off on a Phone with room left`);
    assert.equal((await plus.innerText()).trim(), 'Zoom in');
    await plus.click();
    await until(async () => (await zoomLabel(page)) === 125 || `${await zoomLabel(page)}%`, `${name}: Phone at 125%`);
    assert.ok(Math.abs((await settled(page, 390, 'Phone at 125%')) - 125) <= 1, `${name}: Phone not drawn at 125%`);
    assert.equal(await scrolls(page), false, `${name}: Phone at 125% scrolls though it fits`);
    // On to the largest step, past the fit: the stage scrolls; + is off and says why.
    for (let i = 0; i < 6 && (await plus.isEnabled()); i++) {
      await plus.click();
      await sleep(50);
    }
    assert.equal(await zoomLabel(page), 200, `${name}: + stopped below 200%`);
    assert.equal(await plus.isEnabled(), false);
    assert.equal((await plus.innerText()).trim(), 'Largest zoom', `${name}: + off at 200% does not say why`);
    await until(() => scrolls(page), `${name}: Phone at 200% scrolls`);
    // Another device starts fitted (at the zoom chosen before the Phone
    // went past its fit, 150%, lowered to the Tablet's fit), not at 200%.
    await closeZoom(page);
    await device(page, 'Tablet');
    const tablet = await settled(page, 820, 'Tablet after a Phone at 200%');
    assert.ok(tablet <= 150 && !(await scrolls(page)), `${name}: Tablet after a Phone at 200% is drawn at ${tablet}%, or scrolls`);
    assert.equal(await zoomLabel(page), tablet);
    await device(page, 'Phone');
    await (await zoomItem(page, 'zoom-reset')).click();
    await closeZoom(page);

    // A short pane: the Phone fits below 100%; + goes past the fit, the
    // stage scrolls, − comes back to the fit.
    await page.setViewportSize({ width: 1440, height: 900 });
    const fit = await settled(page, 390, 'Phone fitted');
    assert.ok(fit < 100, `${name}: Phone drawn at ${fit}% in a 900 px window`);
    plus = await zoomItem(page, 'zoom-in');
    assert.equal(await plus.isEnabled(), true, `${name}: + is off at the fit (${fit}%)`);
    await plus.click();
    await until(async () => (await zoomLabel(page)) === 100 || `${await zoomLabel(page)}%`, `${name}: Phone at 100% past the fit`);
    await until(() => scrolls(page), `${name}: past the fit the stage scrolls`);
    await (await zoomItem(page, 'zoom-out')).click();
    await until(async () => (await zoomLabel(page)) <= fit || `${await zoomLabel(page)}%`, `${name}: − back to the fit`);
    await until(async () => !(await scrolls(page)), `${name}: back at the fit, no scrolling`);
    // ⌘0 does what Reset does: from past the fit, back to the fit.
    await plus.click();
    await until(() => scrolls(page), `${name}: past the fit again`);
    await closeZoom(page);
    await page.evaluate(() => document.activeElement?.blur());
    await page.keyboard.press('ControlOrMeta+0');
    await until(async () => (await zoomLabel(page)) <= fit || `${await zoomLabel(page)}%`, `${name}: ⌘0 back to the fit`);
    await until(async () => !(await scrolls(page)), `${name}: after ⌘0, no scrolling`);
    await (await zoomItem(page, 'zoom-reset')).click();
    await closeZoom(page);

    // --- #554: no readout where no page frame shows; a deck's own size.
    await page.getByTestId('view-code').click();
    await until(async () => (await page.getByTestId('device-size').count()) === 0, `${name}: no size in the code view`);
    await page.getByTestId('view-preview').click();
    await page.getByTestId('device-size').waitFor();
    assert.deepEqual(await axe(page), [], `${name}: axe on the Studio with the size readout`);
    await device(page, 'Desktop');
    await page.locator('[data-testid="file-row"][data-path="deck.html"]').click();
    await until(async () => (await page.getByTestId('deck-counter').textContent()) === '1 / 2', `${name}: deck ready`);
    await until(async () => (await sizeText(page)) === '1920×1080' || (await sizeText(page)), `${name}: the deck's size`);
    await page.locator('[data-testid="file-row"][data-path="index.html"]').click();
    await until(async () => (await inner(page)).vh > 0, 'the page again');

    // --- A comment draft on a Phone keeps its text and its place when the
    // frame's scale changes (a hint bar, a smaller window).
    await device(page, 'Phone');
    await page.getByTestId('comment-mode').click();
    await settled(page, 390, 'Phone with the comment hint');
    const title = page.frameLocator('[data-testid="preview"]').locator('#title');
    await title.click();
    await page.getByTestId('comment-note').fill('Bigger title');
    const before = await zoomLabel(page);
    await page.setViewportSize({ width: 1440, height: 760 });
    await until(async () => (await zoomLabel(page)) < before || `${await zoomLabel(page)}%`, `${name}: the frame scaled down`);
    await settled(page, 390, 'Phone in a shorter window');
    assert.equal(await page.getByTestId('comment-note').inputValue(), 'Bigger title', `${name}: the note lost its text`);
    const [draft, heading] = [await page.getByTestId('comment-draft').boundingBox(), await title.boundingBox()];
    assert.ok(draft.y >= heading.y - 4 && draft.y <= heading.y + heading.height + 160,
      `${name}: the draft moved off its element (draft ${JSON.stringify(draft)}, title ${JSON.stringify(heading)})`);

    assert.deepEqual(errors, [], `${name}: page errors`);
    log(name, 'ok');
  } finally {
    await browser.close();
  }
}

try {
  await until(healthy, 'daemon healthy', 30_000);
  await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }) });
  const pid = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Devices' }))).json()).project.id;
  for (const [file, content] of [['deck.html', DECK], ['index.html', PAGE]]) {
    const r = await fetch(`${BASE}/api/projects/${pid}/files`, json({ name: file, content, overwrite: true }));
    assert.ok(r.ok, `write ${file}: ${r.status}`);
  }
  for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) await run(engine, name, pid);
} finally {
  daemon.kill('SIGTERM');
  await new Promise((r) => (daemon.exitCode !== null ? r() : daemon.once('exit', r)));
  rmSync(data, { recursive: true, force: true });
}
