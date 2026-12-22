// UI e2e, device frames (port OD_E2E_PORT + 28, or OD_E2E_DEVICES_PORT),
// on Chromium and WebKit (the desktop app is WKWebView):
// - Phone and Tablet lay the page out at 390×844 and 820×1180, portrait,
//   `100vh` the frame's height, at every window size (#552), and the frame
//   is scaled to fit the pane both ways;
// - zoom goes above 100% while the frame still fits, and past the fit with
//   the stage scrolling; + is off only at the largest step and says so (#553);
// - Desktop lays the page out at 1280 px at least: a narrower stage shows
//   it scaled to fit, a wider one at its own width, never enlarged (#566);
// - no line under the stage says the render size or the scale (#658); the
//   device switch shows nowhere no page frame shows (code view); a deck
//   lays out at its 1920×1080 (#554, #566);
// - the side chat's button shows only with the chat column hidden, and
//   does not cover the frame (#554, #566);
// - the file column starts closed for 3 files or fewer and stays so when a
//   4th file comes; the user's choice is kept per project (#566);
// - a comment on Desktop scaled to fit lands on the element clicked (#566);
// - a comment draft on a Phone frame keeps its text and its place when the
//   frame's scale changes under it;
// - axe finds no critical or serious violation on the Studio;
// - at 900, 1000, 1024, 1100 and 1360 px a file tab shows its whole name while
//   the tab bar has room; a name is cut only with none left (#619: WebKit
//   kept the tab list one tab wide, `index.html` read "…tml"). A name of
//   12 characters or less is whole with no room left too, alone or among
//   other tabs, and so is the file's name on a turn card (#653). The bar
//   at 900 and 1000 px goes to test-results/devices-tabs-*.png.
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
const OUT = new URL('./test-results/', import.meta.url).pathname;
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
/** How many texts in the preview pane, outside the frame, say `W × H` (#658). */
const renderSizeLines = (page) => page.getByTestId('preview-pane').getByText(/\d{3,4} × \d{3,4}/).count();
/** The width in the Desktop button's name ("Desktop 1280"): the page's own. */
const saysWidth = async (page) => {
  const said = await page.getByRole('radiogroup', { name: 'Device' }).getByRole('radio', { name: /^Desktop/ }).getAttribute('aria-label');
  const { w } = await inner(page);
  return Math.abs(Number(said.replace('Desktop ', '')) - w) <= 1 || `"${said}" on a page ${w} px wide`;
};
/** The stage's content width: its padding and the side chat's gutter out. */
const contentWidth = (page) => page.locator('.preview-stage').evaluate((el) => {
  const cs = getComputedStyle(el);
  return el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
});
/** Opens the file column if it is closed. */
async function openFiles(page) {
  if (!(await page.getByTestId('files-panel').isVisible().catch(() => false))) await page.getByTestId('show-files').click();
  await page.getByTestId('files-panel').waitFor();
}
/** Hides the chat column (Collapse, in the chat's ⋯). */
async function collapseChat(page) {
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('collapse-chat').click();
  await page.locator('.studio.chat-collapsed').waitFor();
}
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

/** The Studio's file tabs as drawn: each part of a name that is cut or gone
 *  reads "…". `room` is the free width left in the tab bar after its last
 *  control: a tab may cut a long name only when it is 0 (#619). `rows` is
 *  how many rows the whole bar takes. */
const tabsDrawn = (page) => page.getByTestId('tabs').evaluate((bar) => {
  const cs = getComputedStyle(bar);
  const inner = bar.getBoundingClientRect().right - parseFloat(cs.paddingRight);
  const shown = [...bar.children].filter((c) => c.getBoundingClientRect().width > 0);
  // A spacer's width past its own minimum is room too.
  const spare = shown
    .filter((c) => c.classList.contains('spacer'))
    .reduce((n, c) => n + c.getBoundingClientRect().width - (parseFloat(getComputedStyle(c).minWidth) || 0), 0);
  const list = bar.querySelector('[data-testid="tab-list"]');
  const box = list.getBoundingClientRect();
  const mids = [...bar.parentElement.children].map((c) => c.getBoundingClientRect()).filter((r) => r.width > 0).map((r) => r.top + r.height / 2);
  return {
    rows: Math.max(...mids) - Math.min(...mids) > 16 ? 2 : 1,
    room: Math.round(inner - Math.max(...shown.map((c) => c.getBoundingClientRect().right)) + spare),
    list: Math.round(list.getBoundingClientRect().width),
    tabs: [...list.querySelectorAll('[data-testid="tab"]')].map((t) => {
      const label = t.querySelector('.tab-label');
      const shown = [...label.children]
        .map((p) => {
          if (!p.textContent) return '';
          if (p.getBoundingClientRect().width < 1 || p.scrollWidth > p.clientWidth + 1) return '…';
          return p.textContent;
        })
        .join('')
        .replace(/…+/g, '…');
      const r = t.getBoundingClientRect();
      return {
        name: label.textContent, shown, w: Math.round(r.width),
        active: t.classList.contains('active'), inList: r.left >= box.left - 1 && r.right <= box.right + 1,
      };
    }),
  };
});

const NAME_WINDOWS = [[900, 600], [1000, 700], [1024, 768], [1100, 800], [1360, 860]];
/** The names a tab never cuts (`workspace::short_tab`). */
const isShort = (name) => [...name].length <= 12;

/** #653: with a turn's cards in the chat, at every window size a short name
 *  is whole on its card and in its tab, alone or beside another tab. */
async function shortNames(page, name, pid) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`${BASE}/projects/${pid}`);
  await page.getByTestId('tab').first().waitFor();
  await until(async () => (await page.locator('.turn-card .turn-card-file').count()) === 2, `${name}: two turn cards`);
  const cut = [];
  const atEachWindow = async (what, read) => {
    for (const [ww, wh] of NAME_WINDOWS) {
      await page.setViewportSize({ width: ww, height: wh });
      let last;
      await until(async () => (last = await read(ww)).ok || JSON.stringify(last), what, 3000)
        .catch(() => cut.push(`${ww}×${wh} ${what}: ${JSON.stringify(last)}`));
    }
    await page.setViewportSize({ width: 1440, height: 900 });
  };
  // ⋯ ends every card, also the one of a turn that wrote no file, which
  // has no Compare and no Undo (#656 review).
  await until(async () => (await page.locator('.turn-card').count()) === 3, `${name}: three turn cards`);
  await atEachWindow('⋯ at the end of its card', () => page.locator('.turn-card').evaluateAll((cards) => {
    const gaps = cards.map((card) => Math.round(card.getBoundingClientRect().right - card.querySelector('[data-testid="turn-more"]').getBoundingClientRect().right));
    const actions = cards.map((card) => card.querySelectorAll('[data-testid="compare-turn"]').length);
    return { ok: gaps.every((g) => g >= 0 && g <= 8) && actions.join() === '1,1,0', gaps, actions };
  }));
  await atEachWindow('turn cards', () => page.locator('.turn-card').evaluateAll((cards) => {
    const files = cards.filter((card) => card.querySelector('.turn-card-file')).map((card) => {
      const file = card.querySelector('.turn-card-file');
      const [f, line, c] = [file, file.closest('.turn-card-sub'), card].map((e) => e.getBoundingClientRect());
      return {
        name: file.textContent, w: file.clientWidth, needs: file.scrollWidth, high: Math.round(c.height),
        whole: file.scrollWidth <= file.clientWidth && f.right <= line.right + 0.5 && line.right <= c.right,
      };
    });
    return { ok: files.every((f) => f.whole && f.high <= 64), files };
  }));
  // The bar is one row from `oneRow` px, the file column closed (#566).
  const names = (oneRow) => async (ww) => {
    const bar = await tabsDrawn(page);
    return { ok: bar.tabs.every((t) => t.shown === t.name && (!t.active || t.inList)) && (ww < oneRow || bar.rows === 1), ...bar };
  };
  const show = async (file) => {
    await openFiles(page);
    await page.locator(`[data-testid="file-row"][data-path="${file}"]`).click();
    await page.locator('.tab.active', { hasText: file }).waitFor();
    await page.getByTestId('show-files').click();
    await page.getByTestId('files-panel').waitFor({ state: 'detached' });
  };
  // `contact.html` beside `index.html`, then alone in the bar.
  await show('contact.html');
  assert.equal(await page.getByTestId('tab').count(), 2, `${name}: two tabs`);
  await atEachWindow('two tabs', names(1024));
  await page.locator('.tab', { hasText: 'index.html' }).locator('.tab-close').click();
  await until(async () => (await page.getByTestId('tab').count()) === 1, `${name}: one tab`);
  await atEachWindow('contact.html alone', names(1024));
  // The widest letters: one row from 1100 px; at 1024 px Export may go to
  // the second row for the name.
  await show('homepage.htm');
  await page.locator('.tab', { hasText: 'contact.html' }).locator('.tab-close').click();
  await until(async () => (await page.getByTestId('tab').count()) === 1, `${name}: homepage.htm alone`);
  await atEachWindow('homepage.htm alone', names(1100));
  assert.deepEqual(cut, [], `${name}: short names cut`);
}

const apart = (a, b) => a.x + a.width <= b.x + 0.5 || b.x + b.width <= a.x + 0.5 || a.y + a.height <= b.y + 0.5 || b.y + b.height <= a.y + 0.5;

/** Three turns of the mock agent in project `pid` (one file, several, none),
 *  then short-named pages and
 *  enough files for a count of two digits on the Files button. */
async function seedTurns(pid) {
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await (await browser.newContext({ viewport: { width: 1440, height: 900 } })).newPage();
    await page.goto(`${BASE}/projects/${pid}`);
    const composer = page.getByTestId('composer');
    await composer.waitFor({ timeout: 60_000 });
    const turns = page.getByTestId('assistant-msg');
    for (const [i, text] of ['make the page', 'turnfiles please', 'artifact-lint'].entries()) {
      await composer.fill(text);
      await composer.press('Enter');
      await until(async () => (await turns.count()) === i + 1 && (await turns.last().getAttribute('data-state')) === 'succeeded', `turn ${i + 1} done`, 30_000);
    }
  } finally {
    await browser.close();
  }
  for (const file of ['contact.html', 'homepage.htm', ...Array.from({ length: 8 }, (_, i) => `part-${i}.css`)]) {
    const r = await fetch(`${BASE}/api/projects/${pid}/files`, json({ name: file, content: file.endsWith('.css') ? '/* x */' : `<h1>${file}</h1>`, overwrite: true }));
    assert.ok(r.ok, `write ${file}: ${r.status}`);
  }
}

async function run(engine, name, pid, turnsPid) {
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

    // --- #619: with room in the tab bar, a tab shows its whole name, down
    // to the narrowest window. WebKit read the list's `flex-basis: content`
    // as its width, one tab's room: `index.html` read "…tml" at 1000 px.
    // #653: a short name is whole with no room too ("…x.html" at 1000 px).
    await page.getByTestId('tab').first().waitFor();
    const cut = [];
    for (const [ww, wh] of NAME_WINDOWS) {
      await page.setViewportSize({ width: ww, height: wh });
      let bar;
      const whole = await until(async () => {
        bar = await tabsDrawn(page);
        return (bar.tabs.length > 0 && bar.tabs.every((t) => t.shown === t.name)) || JSON.stringify(bar);
      }, 'whole names', 3000).then(() => true, () => false);
      log(name, `${ww}×${wh}`, JSON.stringify(bar));
      if (ww <= 1000) await page.getByTestId('tabs').screenshot({ path: `${OUT}devices-tabs-${name}-${ww}.png` });
      // A long name may be cut, only with no room left in the bar.
      if (!whole && bar.room > 1) cut.push(`${ww}×${wh}: a name cut with ${bar.room} px free ${JSON.stringify(bar)}`);
      for (const t of bar.tabs) if (isShort(t.name) && t.shown !== t.name) cut.push(`${ww}×${wh}: ${t.name} reads ${t.shown}`);
      if (!bar.tabs.some((t) => t.name === 'index.html')) cut.push(`${ww}×${wh}: no index.html tab ${JSON.stringify(bar)}`);
    }
    assert.deepEqual(cut, [], `${name}: tabs cut with room in the bar`);
    await page.setViewportSize({ width: 1440, height: 900 });

    // --- #566: 2 files, the file column closed; Files says how many.
    if (name === 'chromium') {
      await until(async () => /Files\s*2/.test(await page.getByTestId('show-files').innerText()) || (await page.getByTestId('show-files').innerText()), `${name}: Files 2`);
      assert.equal(await page.getByTestId('files-panel').count(), 0, `${name}: file column open for 2 files`);
      assert.equal(await page.getByTestId('show-files').getAttribute('aria-pressed'), 'false');
      // Files written while the Studio is open (as an agent's turn): the
      // count follows, the column stays closed.
      for (const f of ['a.css', 'b.js']) {
        const r = await fetch(`${BASE}/api/projects/${pid}/files`, json({ name: f, content: '/* x */', overwrite: true }));
        assert.ok(r.ok, `write ${f}`);
      }
      await until(async () => /Files\s*4/.test(await page.getByTestId('show-files').innerText()) || (await page.getByTestId('show-files').innerText()), `${name}: Files 4`);
      await sleep(300);
      assert.equal(await page.getByTestId('files-panel').count(), 0, `${name}: the column opened by itself`);
      // The user's choice is kept for the project.
      await page.getByTestId('show-files').click();
      await page.getByTestId('files-panel').waitFor();
      await page.reload();
      await page.getByTestId('files-panel').waitFor();
      await page.getByTestId('show-files').click();
      await page.getByTestId('files-panel').waitFor({ state: 'detached' });
      await page.reload();
      await page.getByTestId('preview').waitFor();
      await sleep(500);
      assert.equal(await page.getByTestId('files-panel').count(), 0, `${name}: closed by the user, open after a reload`);
      await until(async () => (await inner(page)).vh > 0, 'the page in the frame');
    }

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
        await settled(page, w, `${dev} to settle`);
        assert.equal(await scrolls(page), false, `${name} ${ww}×${wh} ${dev}: the fitted frame overflows the stage`);
        assert.ok(Math.abs((await zoomLabel(page)) - (await drawn(page, w))) <= 1, `${name} ${ww}×${wh} ${dev}: the label is not the size drawn`);
        assert.equal(await renderSizeLines(page), 0, `${name} ${ww}×${wh} ${dev}: a render size line (#658)`);
      }
      // Desktop: 1280 wide at least.
      await device(page, 'Desktop');
      await until(async () => {
        const s = await inner(page);
        return s.w >= 1280 || `${s.w}×${s.h}`;
      }, `${name} ${ww}×${wh} Desktop: at least 1280 wide`);
      assert.equal(await renderSizeLines(page), 0, `${name} ${ww}×${wh}: a render size line (#658)`);
    }

    // --- #566: at 1360 × 860 with the chat open, Desktop lays out at 1280
    // and is scaled to fit; the zoom and the device button say so.
    await page.setViewportSize({ width: 1360, height: 860 });
    await device(page, 'Desktop');
    await until(async () => (await inner(page)).w === 1280 || JSON.stringify(await inner(page)), `${name}: Desktop at 1280`);
    {
      await settled(page, 1280, 'Desktop to settle');
      const stage = await contentWidth(page);
      assert.ok(stage < 1280, `${name}: the stage is ${stage} px wide`);
      const z = await zoomLabel(page);
      assert.ok(z < 100 && Math.abs(z - Math.floor((stage / 1280) * 100)) <= 2, `${name}: Desktop drawn at ${z}% in a ${stage} px stage`);
      assert.equal(await scrolls(page), false, `${name}: Desktop fitted overflows the stage`);
      const desk = page.getByRole('radiogroup', { name: 'Device' }).getByRole('radio', { name: 'Desktop 1280' });
      assert.equal(await desk.getAttribute('aria-checked'), 'true');
    }
    // A wide stage (the chat hidden): the stage's own width, at 100%.
    await page.setViewportSize({ width: 1920, height: 1000 });
    await collapseChat(page);
    await until(async () => {
      const stage = await contentWidth(page);
      const s = await inner(page);
      return (stage >= 1280 && Math.abs(s.w - stage) <= 1 && (await zoomLabel(page)) === 100) || `${s.w} in ${stage}, ${await zoomLabel(page)}%`;
    }, `${name}: Desktop on a wide stage is the stage's width at 100%`);
    await until(() => saysWidth(page), `${name}: the Desktop button says a wide stage's width`);

    // --- #566: the chat hidden, the side chat's button shows; #554: it is
    // not over the frame, Desktop or Tablet.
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
    // The chat shown again: no button over the page; its ⋯ opens the side chat.
    await page.getByTestId('show-chat').click();
    await page.getByTestId('side-chat-fab').waitFor({ state: 'detached' });
    await page.getByTestId('conversation-menu').click();
    await page.getByTestId('side-chat-open').click();
    await page.getByTestId('side-chat').waitFor();
    await until(() => page.evaluate(() => document.activeElement?.dataset.testid === 'side-composer'), `${name}: opened from ⋯, focus in the side composer`);
    await page.keyboard.press('Escape');
    await page.getByTestId('side-chat').waitFor({ state: 'detached' });
    await until(() => page.getByTestId('conversation-menu').evaluate((b) => b === document.activeElement), `${name}: focus back on the chat's ⋯`);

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

    // --- #554: no device switch where no page frame shows;
    // a deck's own size, not 1280 (#566).
    await page.getByTestId('view-code').click();
    await until(async () => (await page.getByRole('radiogroup', { name: 'Device' }).count()) === 0, `${name}: no device switch in the code view`);
    await page.getByTestId('view-preview').click();
    await page.getByRole('radiogroup', { name: 'Device' }).waitFor();
    assert.deepEqual(await axe(page), [], `${name}: axe on the Studio`);
    await device(page, 'Desktop');
    await page.setViewportSize({ width: 1360, height: 860 });
    await openFiles(page);
    await page.locator('[data-testid="file-row"][data-path="deck.html"]').click();
    await until(async () => (await page.getByTestId('deck-counter').textContent()) === '1 / 2', `${name}: deck ready`);
    await until(async () => { const s = await inner(page); return (s.w === 1920 && s.h === 1080) || `${s.w}×${s.h}`; }, `${name}: the deck's size`);
    await until(() => saysWidth(page), `${name}: the Desktop button says the deck's width`);
    assert.equal(await renderSizeLines(page), 0, `${name}: a render size line on a deck (#658)`);
    {
      // Scaled once, to the stage: the slide box fills its width or height.
      const [box, stage] = [await page.locator('.frame-zoom').boundingBox(), await page.locator('.preview-stage').boundingBox()];
      assert.ok(box.width >= stage.width - 100 || box.height >= stage.height - 100, `${name}: the deck shrunk twice (${box.width}×${box.height} in ${stage.width}×${stage.height})`);
    }
    await page.locator('[data-testid="file-row"][data-path="index.html"]').click();
    await until(async () => (await inner(page)).vh > 0, 'the page again');
    await page.getByTestId('show-files').click();
    await page.getByTestId('files-panel').waitFor({ state: 'detached' });

    // --- #566: a comment on Desktop scaled to fit lands on the element.
    await device(page, 'Desktop');
    await until(async () => (await inner(page)).w === 1280 || JSON.stringify(await inner(page)), `${name}: Desktop at 1280 again`);
    assert.ok((await zoomLabel(page)) < 100);
    await page.getByTestId('comment-mode').click();
    {
      const title = page.frameLocator('[data-testid="preview"]').locator('#title');
      await title.click();
      await page.getByTestId('comment-note').waitFor();
      // The note box keeps its own size on the page drawn smaller (#566
      // review: 6 px text at 1024): drawn at its CSS width, text ≥ 12 px,
      // buttons ≥ 24 px.
      const box = await page.getByTestId('comment-draft').evaluate((d) => {
        const r = d.getBoundingClientRect();
        const scale = r.width / d.offsetWidth;
        const note = d.querySelector('[data-testid=comment-note]');
        return {
          scale,
          text: parseFloat(getComputedStyle(note).fontSize) * scale,
          buttons: [...d.querySelectorAll('button')].filter((b) => b.offsetParent).map((b) => Math.round(b.getBoundingClientRect().height)),
        };
      });
      assert.ok(Math.abs(box.scale - 1) < 0.02, `${name}: the note box is drawn at ${box.scale.toFixed(2)} of its size`);
      assert.ok(box.text >= 12, `${name}: the note's text is ${box.text.toFixed(1)} px`);
      assert.ok(box.buttons.every((h) => h >= 24), `${name}: note box buttons ${box.buttons} px high`);
      const [draft, heading] = [await page.getByTestId('comment-draft').boundingBox(), await title.boundingBox()];
      assert.ok(draft.y >= heading.y - 4 && draft.y <= heading.y + heading.height + 160,
        `${name}: the draft is off its element on Desktop scaled (draft ${JSON.stringify(draft)}, title ${JSON.stringify(heading)})`);
      await page.getByTestId('comment-cancel').click();
      await page.getByTestId('comment-note').waitFor({ state: 'detached' });
    }
    await page.getByTestId('comment-mode').click();

    // --- #566 review: many tabs scroll in their list, never past the pane;
    // "+" and Files stay in it; at 1024 the bar is one row, Export on it.
    {
      const names = Array.from({ length: 8 }, (_, i) => `tab-${i}-a-rather-long-page-name.html`);
      for (const f of names) {
        const r = await fetch(`${BASE}/api/projects/${pid}/files`, json({ name: f, content: `<h1>${f}</h1>`, overwrite: true }));
        assert.ok(r.ok, `write ${f}`);
      }
      await openFiles(page);
      for (const f of names) {
        await page.locator(`[data-testid="file-row"][data-path="${f}"]`).click();
        await page.locator('.tab.active', { hasText: f.slice(0, 6) }).waitFor();
      }
      await page.getByTestId('show-files').click();
      await page.getByTestId('files-panel').waitFor({ state: 'detached' });
      const bar = () => page.evaluate(() => {
        const r = (s) => document.querySelector(s)?.getBoundingClientRect();
        const list = r('.preview-top .tab-list');
        const active = r('.preview-top .tab-list .tab.active');
        return {
          pane: r('[data-testid=preview-pane]').right,
          tabs: r('.preview-top > .tabs').right,
          add: r('[data-testid=tab-launcher]').right,
          files: r('[data-testid=show-files]').right,
          active: active.left >= list.left - 1 && active.right <= list.right + 1,
          tabsTop: r('.preview-top > .tabs').top,
          export: r('[data-testid=export]'),
        };
      });
      for (const [w, h] of [[1440, 900], [1100, 800], [1024, 768]]) {
        await page.setViewportSize({ width: w, height: h });
        await until(async () => {
          const b = await bar();
          // The list scrolls to the tab opened (clicked at 1440); a window
          // made narrower later does not scroll it again (as on main).
          return (b.tabs <= b.pane + 1 && b.add <= b.pane + 1 && b.files <= b.pane + 1 && (b.active || w !== 1440)) || JSON.stringify(b);
        }, `${name}: ten tabs inside the pane at ${w}`);
        if (w === 1024) {
          const b = await bar();
          assert.ok(Math.abs(b.export.top - b.tabsTop) < 16, `${name}: Export left the first row at 1024 (${JSON.stringify(b)})`);
          assert.ok(b.export.right <= b.pane + 1, `${name}: Export past the pane at 1024`);
        }
      }
      // History of a narrow pane is in the tool ⋯ (#566 review).
      await page.getByTestId('tool-more').click();
      await page.getByTestId('tool-history').click();
      await page.getByTestId('versions').waitFor();
      await page.getByTestId('tool-more').click();
      await page.getByTestId('tool-history').click();
      await page.getByTestId('versions').waitFor({ state: 'detached' });
      await page.locator('.tab', { hasText: 'index.html' }).locator('.tab-name').click();
      await until(async () => (await inner(page)).vh > 0, 'the page again');
      // A wide pane hides that History: the arrow keys pass over it, they
      // do not stop on it (focus::menu_keys).
      await page.setViewportSize({ width: 1440, height: 900 });
      await until(async () => (await page.getByTestId('history').isVisible()) || 'History on the bar', `${name}: History back on the bar`);
      await page.getByTestId('tool-more').focus();
      await page.keyboard.press('Enter');
      await page.getByTestId('tool-more-panel').waitFor();
      const shown = await page.getByTestId('tool-more-panel').evaluate((p) => [...p.querySelectorAll('button.menu-item, select')].filter((e) => e.offsetParent && !e.disabled).length);
      await until(() => page.getByTestId('tool-more-panel').evaluate((p) => p.contains(document.activeElement)), `${name}: focus in the tool ⋯`);
      const seen = new Set();
      for (let i = 0; i < shown; i++) {
        await page.keyboard.press('ArrowDown');
        const at = await page.evaluate(() => {
          const e = document.activeElement;
          return e.offsetParent ? (e.dataset.testid || e.textContent.trim()) : null;
        });
        assert.ok(at, `${name}: an arrow key put the focus on a hidden item`);
        seen.add(at);
      }
      assert.equal(seen.size, shown, `${name}: the arrow keys reached ${[...seen]} of ${shown} items`);
      await page.keyboard.press('Escape');
      await page.getByTestId('tool-more-panel').waitFor({ state: 'detached' });
    }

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

    await shortNames(page, name, turnsPid);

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
  // #653: a project with three finished turns: one file, several, none.
  const turnsPid = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Turns' }))).json()).project.id;
  await seedTurns(turnsPid);
  for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) await run(engine, name, pid, turnsPid);
} finally {
  daemon.kill('SIGTERM');
  await new Promise((r) => (daemon.exitCode !== null ? r() : daemon.once('exit', r)));
  rmSync(data, { recursive: true, force: true });
}
