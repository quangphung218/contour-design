// UI e2e, the Edit button (#666), port OD_E2E_PORT + 33 (or
// OD_E2E_EDIT_PORT), on Chromium and WebKit (the desktop app is WKWebView):
// - one button, no menu: a click picks an element at once and the strip under
//   the page shows its four controls, "All properties" closed; a double-click
//   on a text types in it, in a link and a button too, and neither opens nor
//   runs anything;
// - each kind has its controls, an icon is picked whole, and a cell of a table
//   with no <tbody> in the source is written;
// - one Save writes every change, or none; it waits while the AI works; a
//   value the page does not follow says so, and "Change it" writes
//   !important; a value that covers a rule for phones says so;
// - two texts in a row, an agent's write, another file, the mode turned off
//   and a comment started while typing: every text reaches its own file, once;
// - what is typed for an element stays when another is picked, and never
//   goes to the element that took its place; an answer that comes late lands
//   on the element it was for;
// - styles tried on two elements stay over a text edit, its Undo and a file
//   switch, and are written in one step;
// - new HTML and a delete take the styles tried on, in, around and beside the
//   element along, by the names the elements have then, over Save, Undo and
//   Redo; one whose element went is dropped, and that is said;
// - a text typed in an element stays, also with HTML typed for it before;
// - "Show chat" covers no part of the strip, whatever its height;
// - the keyboard does it all, and Esc goes back one step at a time;
// - the mode off, the page works as before;
// - a text a script of the page makes says so at the first click and is not
//   typed in; one typed before that was known is kept, with no Try again
//   (#692); the 14 properties have plain names (#696);
// - whatever a script does to the page (puts in, copies, sorts, takes out,
//   wraps, rewrites), the element written is the one pressed, or none and the
//   panel says so (#704, #705); a request to the AI tells equal texts apart
//   (#707);
// - the swatch shows the colour of the page, however it is written (#709);
// - the strip has one height, with and without an element; at 900×600 all four
//   controls show with no scroll and no text of them is cut (vi, en), light
//   and dark; nor beside "Not changed" in the languages with the longest words;
// - a colour is three clicks: the element, a colour of the page, Save; on a
//   page and on a deck, with colour variables, in a file too, and without; at
//   most seven are shown, the rest is behind "+"; a gradient that a colour took
//   the place of comes back whole; "before" puts one control back, and Save
//   counts one less;
// - Save and Undo do what they were pressed for, whatever shows by the time the
//   page has answered; one that writes nothing says so.
//
// Run through ./run.sh. OD_EDIT_ONLY=name,name runs those cases alone; a name
// that no case has fails. OD_E2E_PART=K/N (./run.sh, a shard on CI) runs every
// Nth case, starting with the Kth.

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_EDIT_PORT || Number(process.env.OD_E2E_PORT || 17461) + 33);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
const ONLY = process.env.OD_EDIT_ONLY;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');
mkdirSync(OUT, { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:edit]', ...a);
const json = (body, method = 'POST') => ({ method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 10_000) {
  const start = Date.now();
  let last;
  while (Date.now() - start < timeout) {
    last = await fn().catch((e) => e.message);
    if (last === true) return;
    await sleep(40);
  }
  throw new Error(`timed out waiting for ${label} (last: ${JSON.stringify(last)})`);
}

const PAGE = `<!doctype html><html><head><meta charset="utf-8"><title>Tea</title><style>
body{font:18px system-ui;margin:24px;background:#fff;color:#111}button,a{font:inherit}button{padding:8px 16px}
.card{padding:12px;border:1px solid #ccc}
</style></head><body>
<h1 id="title">Tea house</h1>
<p>First words.</p>
<p>Second words.</p>
<p>Third words.</p>
<p><a id="link" href="gone.html">Read the menu</a></p>
<p><button id="buy">Buy tea</button></p>
<div class="card"><h2>Green tea</h2><p class="leaf">Fresh leaf.</p></div>
<img id="pic" src="logo.png" alt="Logo" width="40" height="40">
<script>
window.__seen = [];
['pointerdown', 'mousedown', 'click', 'dblclick', 'keydown'].forEach(function (type) {
  window.addEventListener(type, function (e) { window.__seen.push(type); }, true);
});
document.getElementById('buy').onclick = function () { window.__seen.push('bought'); };
</script></body></html>`;
const OTHER = '<!doctype html><html><body><h1 id="other">Other page</h1></body></html>';
const DECK = `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:40px system-ui}.slide{display:none;width:100vw;height:100vh}.slide.active{display:block}
</style></head><body>
<section class="slide active"><h1>Slide one</h1></section><section class="slide"><h1>Slide two</h1></section>
</body></html>`;
/** Cards a script makes (#692) beside texts of the source: two alike, one a
 * script changes, one that says what a made one says; and a page made whole
 * by a script a moment later, as React does. */
const MADE = `<!doctype html><html><head><meta charset="utf-8"><style>
body{font:18px system-ui;margin:24px;background:#fff;color:#111}h3,p{margin:6px 0}
</style></head><body>
<h1 id="shop">Shop</h1>
<p class="price">10 USD</p><p class="price">10 USD</p>
<p id="changed">Old words</p>
<h3 id="same">Lotus</h3>
<div id="m"></div><div id="root"></div>
<script>
document.getElementById('m').innerHTML = ['Lotus', 'Jasmine'].map(function (x) {
  return '<div class="card"><h3>' + x + '</h3><p class="made">10 USD</p><img class="shot" width="30" height="20" alt=""></div>';
}).join('');
document.getElementById('changed').textContent = 'New words';
setTimeout(function () {
  var b = document.createElement('button');
  b.id = 'add';
  b.textContent = 'Add';
  document.getElementById('root').appendChild(b);
}, 50);
</script></body></html>`;
/** Three cards alike but for their name, and a script that changes the page. */
const SHELF = (script, head = '') => `<!doctype html><html><head><meta charset="utf-8">${head}<style>
body{font:18px system-ui;margin:16px;background:#fff;color:#111}#list{display:flex;flex-wrap:wrap;gap:8px}
.card{width:150px;padding:8px;border:1px solid #ccc}h3{margin:4px 0}img{display:block;background:#ddd}
</style></head><body><h1 id="shop">Shop</h1><div id="list">
${[1, 2, 3].map((n) => `<div class="card" id="c${n}"><h3>Tea ${n}</h3><button>Buy</button><img src="cup.png" alt="Cup" width="40" height="30"></div>`).join('\n')}
</div><script>var list = document.getElementById('list');${script}</script></body></html>`;
/** What scripts do to a page. `gone`: what cannot be written by hand. */
const SCRIPTS = {
  none: { js: '' },
  before: { js: `list.insertAdjacentHTML('afterbegin', '<div class="card"><h3>New</h3><button>Buy</button><img src="cup.png" alt="Cup" width="40" height="30"></div>');` },
  copy: { js: `var a = list.firstElementChild.cloneNode(true), z = list.lastElementChild.cloneNode(true);
[a, z].forEach(function (c) { c.removeAttribute('id'); c.classList.add('copy'); }); list.append(a); list.prepend(z);` },
  order: { js: '[].slice.call(list.children).reverse().forEach(function (c) { list.append(c); });' },
  remove: { js: 'list.firstElementChild.remove();' },
  wrap: { js: `[].slice.call(list.children).forEach(function (c) { var w = document.createElement('div'); w.className = 'wrap'; c.replaceWith(w); w.append(c); });` },
  text: { js: `list.querySelectorAll('button').forEach(function (b) { b.textContent = 'Mua'; });`, gone: ['text'] },
  tag: { js: `list.querySelectorAll('button').forEach(function (b) { var a = document.createElement('a'); a.className = 'btn'; a.textContent = b.textContent; b.replaceWith(a); });
list.querySelectorAll('img').forEach(function (i) { var c = document.createElement('canvas'); c.width = 40; c.height = 30; i.replaceWith(c); });`, gone: ['text', 'style', 'image'], button: '.btn', image: 'canvas' },
  // Inside it: what is pressed is the script's.
  inside: { js: `list.querySelectorAll('button').forEach(function (b) { b.innerHTML = '<span>Buy</span>'; });`, gone: ['text', 'style'], button: 'button span' },
  rebuild: { js: 'list.innerHTML = list.innerHTML;', gone: ['text', 'style', 'image'] },
};
/** Cards alike but for their number: a price and a link in each. */
const cards = (...list) => `<!doctype html><html><head><meta charset="utf-8"><style>body{font:18px system-ui;margin:24px;background:#fff}section{padding:12px}</style></head><body>
${list.map((n) => `<section class="c${n}"><h2>Card ${n}</h2><p><a href="card${n}.html">Learn more</a></p><p class="price">10 USD</p></section>`).join('\n')}
</body></html>`;
/** Links or images alike but for their address, next to each other. */
const row = (one, list) => `<!doctype html><html><head><meta charset="utf-8"><style>body{font:18px system-ui;margin:24px;background:#fff}a{margin:8px}img{width:60px;height:40px;margin:8px;background:#ddd}</style></head><body>
<h1>Row</h1><p>${list.map(one).join('')}</p>
</body></html>`;
const link = (n) => `<a href="${n}.html">Learn more</a>`;
const image = (n) => `<img src="${n}.png">`;
/** A landing page: its colours are variables, one a gradient's, and some that
 * are no colour. */
const LANDING = `<!doctype html><html><head><meta charset="utf-8"><style>
:root{--size:12px;--hsl:222 47% 11%;--text:currentColor;--ink:#101820;--sea:#0a5a8a;--gold:#c08a1e;--sand:#f4ead8}
body{font:18px system-ui;margin:0;background:#fff;color:var(--ink)}section{padding:20px 32px}
#hero{background:var(--sand)}#hero h1{color:var(--ink)}#cta{color:#fff;background:var(--sea);padding:8px 16px;display:inline-block}
.rule{border-top:3px solid var(--gold);color:hsl(var(--hsl))}
</style></head><body>
<section id="hero"><h1 id="title">Tea house</h1><p>Words of it.</p><a id="cta" href="buy.html">Order now</a></section>
<section id="plain"><h2 id="part">Our tea</h2><p class="rule">Fresh leaf.</p></section>
</body></html>`;
/** The same colours with no variable, as an old page has them, and a deck. */
const OLD = LANDING.replace(/:root\{[^}]*\}/, '').replaceAll('var(--ink)', '#101820').replaceAll('var(--sea)', '#0a5a8a')
  .replaceAll('var(--gold)', '#c08a1e').replaceAll('var(--sand)', '#f4ead8').replace('hsl(var(--hsl))', '#0f172a');
const SLIDES = `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:40px system-ui}.slide{display:none;box-sizing:border-box;padding:60px;width:100vw;height:100vh;background:#fdf6e3;color:#073642}.slide.active{display:block}
h2{color:#268bd2}.slide+.slide{background:#200020;color:#ff00aa}
</style></head><body>
<section class="slide active" id="one"><h1 id="title">Slide one</h1><h2>Part</h2></section>
<section class="slide" id="two"><h1>Slide two</h1>${'<p>Pink words</p>'.repeat(9)}</section>
</body></html>`;
/** Forty colours that all look different, the first the most used. */
const FORTY = Array.from({ length: 40 }, (_, i) => `#${[(i % 4) * 80, (Math.floor(i / 4) % 4) * 80, Math.floor(i / 16) * 100].map((n) => n.toString(16).padStart(2, '0')).join('')}`);
/** One element of each kind, and the four controls it has (#696). */
const KINDS = `<!doctype html><html><head><meta charset="utf-8"><style>
body{font:18px system-ui;margin:24px;background:#fff;color:#111}#sec{padding:28px 40px 60px;background:#eef}
.card{padding:12px;border:1px solid #ccc;width:200px}td{padding:6px;border:1px solid #ccc}#pic,#film{width:120px;height:60px;background:#ddd}
#list{padding:20px}#field{width:160px;height:30px}
</style></head><body>
<h1 id="head">Tea house</h1><p id="para">Words.</p><p>Go to <a id="link" href="a.html">the menu</a></p>
<button id="buy">Buy</button> <a id="cta" class="btn" role="button" href="buy.html" style="display:inline-block;padding:8px 16px;background:#063;color:#fff">Order</a>
<img id="pic" src="logo.png" alt="Logo">
<svg id="icon" width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="4"><g><path id="path" d="M4 4h16v16H4z" fill="currentColor"/></g></svg>
<svg id="fixed" width="32" height="32" viewBox="0 0 24 24"><rect id="rect" width="24" height="24" fill="#c00"/></svg>
<video id="film"></video>
<ul id="list"><li id="item">One</li></ul>
<table id="table"><tr id="row"><td id="cell">10 USD</td><td>Two</td></tr></table>
<div class="card" id="card"><h3>Card</h3><p>In it.</p></div><div class="card"><h3>Card</h3><p>In it.</p></div>
<input id="field" value="Type">
<section id="sec"><h2>Part</h2></section>
</body></html>`;
/** The second goes; one comes right before it; it changes places with the next. */
const MOVES = [[1, 3, 4], [1, 9, 2, 3, 4], [1, 3, 2, 4]];
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');

const data = mkdtempSync(join(tmpdir(), 'od-e2e-edit-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
const config = (patch) => fetch(`${BASE}/api/app-config`, json(patch, 'PUT'));

/** The panel's read of the element picked, which says whether the source has
 * it. A double-click sends one more, to note where the text typed is, and a
 * busy app may send that one first. */
const panelRead = (request) => !request.postDataJSON().placeOnly;

/** A new project open in the Studio, and what the cases do with it. */
async function studio(browser, { width = 1440, height = 900, colorScheme = 'light' } = {}) {
  const { project } = await (await fetch(`${BASE}/api/projects`, json({ name: 'Edit' }))).json();
  const base = `${BASE}/api/projects/${project.id}`;
  for (const [name, content] of [['other.html', OTHER], ['deck.html', DECK], ['index.html', PAGE]]) {
    assert.ok((await fetch(`${base}/files`, json({ name, content, overwrite: true }))).ok, `write ${name}`);
  }
  const context = await browser.newContext({ viewport: { width, height }, colorScheme, reducedMotion: 'reduce' });
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    const local = url.hostname === '127.0.0.1' || ['data:', 'blob:', 'about:'].includes(url.protocol);
    return local ? route.fallback() : route.abort();
  });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const writes = [];
  page.on('request', (r) => { if (/\/source-edits$/.test(r.url())) writes.push(r.postDataJSON()); });
  // What the app has done about the last change of a file (`settled`):
  // `agent`, the last one the app hears of from the file watcher alone;
  // `late`, how often it was told once `settled` was over.
  const at = { changed: 0, agent: 0, told: 0, asked: 0, claimed: 0, settled: 0, late: 0 };
  let shown = '';
  // Each load that has its key: the answers can come in another order.
  const keyed = new Set();
  // An agent's write is known from the watcher alone. The app's own is not:
  // on a busy macOS the watcher was silent for 10 s, and is not waited for.
  const heard = () => at.told > at.agent && (at.told > at.changed || Date.now() - at.changed > 3000);
  page.on('request', (r) => {
    const url = new URL(r.url());
    if (/\/(source-edits|restore)$/.test(url.pathname)) at.changed = Date.now();
    // The app reads the list of files when it is told of a change.
    if (r.method() === 'GET' && url.pathname.endsWith(`/${project.id}/files`)) {
      at.told = Date.now();
      if (at.settled > at.changed) at.late += 1;
    }
    if (url.searchParams.get('key')?.startsWith('load-')) [shown, at.asked] = [url.searchParams.get('key'), Date.now()];
  });
  page.on('response', (r) => {
    const claim = r.url().match(/\/edit-keys\/([^/?]+)$/);
    if (claim) {
      keyed.add(claim[1]);
      at.claimed = Date.now();
    }
  });
  await page.goto(`${BASE}/projects/${project.id}`);
  const frame = page.frameLocator('[data-testid="preview"]');
  const id = (t) => page.getByTestId(t);
  const s = {
    page, frame, id, errors, writes, base, context, at,
    file: (name = 'index.html') => readFileSync(join(data, 'projects', project.id, name), 'utf8'),
    /** As an agent's own Write. */
    write: (name, content) => {
      at.changed = at.agent = Date.now();
      writeFileSync(join(data, 'projects', project.id, name), content);
    },
    /** The app was told of the last change of a file. */
    told: () => until(async () => (heard() && Date.now() - at.told > 250) || JSON.stringify(at), 'the app told of the change'),
    /** The page shown loaded again after the last change of its file and has
     * its key, and no other load follows: a press now is not taken away
     * with the page. The app is told of its own write too, and loads the
     * page once more, up to 700 ms later if the page was just pressed. */
    settled: async () => {
      await until(async () => (heard() && at.asked > at.changed && keyed.has(shown) && Date.now() - at.claimed > 400
        && Date.now() - at.told > (at.asked > at.told ? 400 : 1200)) || JSON.stringify({ ...at, shown, keyed: keyed.has(shown) }), 'the page loaded again after the change');
      at.settled = Date.now();
    },
    has: (needle, name = 'index.html') => until(async () => s.file(name).includes(needle) || s.file(name).slice(200), `${name} to hold ${needle}`),
    seen: () => frame.locator('body').evaluate(() => window.__seen),
    focus: () => page.evaluate(() => document.activeElement?.dataset?.testid ?? document.activeElement?.tagName),
    open: async (name) => {
      await id('files-panel').or(id('show-files')).first().waitFor();
      if (!(await id('files-panel').isVisible())) await id('show-files').click();
      await page.locator(`[data-testid="file-row"][data-path="${name}"]`).click();
    },
    edit: async () => {
      await id('edit-mode').click();
      await id('manual-edit-panel').waitFor();
    },
    picked: (tag) => id('manual-element').and(page.locator(`[data-tag="${tag}"]`)).waitFor(),
    /** Clicks an element and waits until the strip is that element's. The tag
     * is not enough: the one picked before may have the same. A name that is
     * a place in the source may read otherwise in the page: 1 s at most. */
    pick: async (selector, tag) => {
      await frame.locator(selector).click();
      await s.picked(tag);
      const start = Date.now();
      while (Date.now() - start < 1000) {
        const name = await id('manual-element').getAttribute('data-selector', { timeout: 1000 }).catch(() => null);
        const its = await frame.locator(selector).evaluate((e, n) => {
          try { return (e.closest('svg') ?? e).matches(n); } catch { return false; }
        }, name, { timeout: 1000 }).catch(() => false);
        if (its) break;
        await sleep(20);
      }
    },
    typing: (selector) => frame.locator(`${selector}[contenteditable]`).waitFor(),
    retype: async (selector) => {
      await frame.locator(selector).dblclick();
      await s.typing(selector);
    },
    /** "All properties" open, or closed. */
    all: async (open = true) => {
      if (((await id('manual-all').getAttribute('aria-expanded')) === 'true') !== open) await id('manual-all').click();
      await id('manual-all-panel').waitFor({ state: open ? 'attached' : 'detached' });
    },
    /** `layers`, `attributes` or `html` in "All properties"; `props`: the
     * 14 properties. */
    view: async (name) => {
      await s.all();
      const on = page.locator('[data-testid="manual-all-panel"] [aria-pressed="true"]');
      if (name === 'props') {
        if (await on.count()) await on.click();
      } else if ((await id(`manual-view-${name}`).getAttribute('aria-pressed')) !== 'true') {
        await id(`manual-view-${name}`).click();
      }
    },
    /** The field of a style property: in the strip, else in "All properties". */
    field: async (prop) => {
      await id('manual-controls').waitFor({ state: 'attached' });
      const own = id('manual-controls').locator(`input[data-testid="manual-style-${prop}"]`);
      if (await own.isVisible()) return own;
      await s.view('props');
      return id(`manual-prop-${prop}`);
    },
    ruler: (prop) => id(`manual-ruler-${prop}`),
    /** The size that a ruler says, beside its name. */
    size: async (prop) => (await id(`manual-size-${prop}`).innerText()).replace('\u00a0', ' '),
    /** The ruler of `prop` to `px`, by the keyboard. */
    slide: async (prop, px) => {
      await s.ruler(prop).locator('.ruler-mark').first().waitFor();
      await s.ruler(prop).focus();
      await page.keyboard.press('Home');
      const low = Number(await s.ruler(prop).getAttribute('aria-valuemin'));
      await until(async () => Number(await s.ruler(prop).getAttribute('aria-valuenow')) === low, `the ruler of ${prop} at its start`);
      for (let at = low; at < px; at++) await page.keyboard.press('Shift+ArrowRight');
      // Its first mark may be a part of a pixel off (13.33 px, a button).
      await until(async () => Math.abs(Number(await s.ruler(prop).getAttribute('aria-valuenow')) - px) < 1, `the ruler of ${prop} at ${px}`);
    },
    /** Presses the ruler of `prop` and drags to `value`, then lets go unless
     * `hold`. */
    drag: async (prop, value, hold = false) => {
      await s.ruler(prop).locator('.ruler-mark').first().waitFor();
      const track = await s.ruler(prop).locator('.ruler-track').boundingBox();
      const marks = await s.marks(prop);
      const i = Math.max(1, marks.findIndex((m) => m >= value));
      const part = (value - marks[i - 1]) / (marks[i] - marks[i - 1]);
      const x = track.x + track.width * (i - 1 + part) / (marks.length - 1);
      const from = await s.ruler(prop).locator('.ruler-handle, .ruler-dot').first().boundingBox();
      await page.mouse.move(from.x + from.width / 2, track.y + 12);
      await page.mouse.down();
      await page.mouse.move(x, track.y + 12, { steps: 6 });
      if (!hold) await page.mouse.up();
    },
    marks: (prop) => s.ruler(prop).locator('.ruler-mark').evaluateAll((l) => l.map((m) => Number(m.dataset.value))),
    /** The style attribute of `selector` in the page. */
    inline: (selector) => frame.locator(selector).getAttribute('style'),
    style: async (prop, value) => {
      if (/^padding-(top|bottom)$/.test(prop)) return s.slide(prop, parseInt(value, 10));
      const opened = (await id('manual-all').getAttribute('aria-expanded')) === 'true';
      const field = await s.field(prop);
      await field.fill(value);
      await field.press('Enter');
      if (!opened) await s.all(false);
    },
    /** The swatches of the colour `prop` in the strip, by their names; the
     * colour that the element has, checked. */
    colors: (prop) => id(`manual-colors-${prop}`).getByRole('radio').evaluateAll((l) => l.map((r) => r.getAttribute('aria-label'))),
    checked: (prop) => id(`manual-colors-${prop}`).locator('[role=radio][aria-checked=true]').evaluateAll((l) => l.map((r) => r.getAttribute('aria-label')).join()),
    swatch: (prop, name) => id(`manual-colors-${prop}`).getByRole('radio', { name, exact: true }),
    /** The code field of a colour, behind its "+". */
    code: async (prop) => {
      if (!(await id(`manual-style-${prop}`).isVisible())) await id(`manual-more-${prop}`).click();
      // Open, it takes the focus: typed before that, a key goes elsewhere.
      await until(() => page.evaluate(() => !!document.activeElement.closest('[data-testid="manual-colors-pop"]')), 'the focus in the colours');
      return id(`manual-style-${prop}`);
    },
    /** The list of files closed: room for seven colours in each control. */
    wide: async () => {
      if (await id('files-panel').isVisible()) await id('show-files').click();
      await id('files-panel').waitFor({ state: 'hidden' });
    },
    /** `page` in place of the file shown, loaded. */
    show: async (page, name = 'index.html') => {
      s.write(name, page);
      if (name !== 'index.html') await s.open(name);
      const says = page.match(/<h1[^>]*>([^<]+)</)[1];
      await frame.locator('h1', { hasText: says }).first().waitFor();
      await until(async () => (await frame.locator('style').first().textContent()) === page.match(/<style>([^]*?)<\/style>/)[1], 'the new page');
      await s.settled();
    },
    /** The number in Save. */
    changes: async () => Number(await id('manual-save').getAttribute('data-count')),
    /** As the page shows it. A reload may take the frame away while it is
     * read: then it is read in the frame that comes. */
    css: async (selector, prop) => {
      let value;
      await until(async () => {
        value = await frame.locator(selector).evaluate((e, p) => getComputedStyle(e).getPropertyValue(p), prop)
          .catch((e) => { if (/Frame was detached/.test(e.message)) return null; throw e; });
        return value !== null;
      }, `the ${prop} of ${selector}`);
      return value;
    },
    /** A picture of the project in the strip. */
    picture: (path) => id('manual-picture').and(page.locator(`[data-path="${path}"]`)),
    /** Pictures put in the project, the first the newest. */
    addPictures: (...paths) => {
      for (const [i, path] of paths.entries()) {
        const to = join(data, 'projects', project.id, path);
        mkdirSync(dirname(to), { recursive: true });
        writeFileSync(to, PNG);
        const at = Date.now() / 1000 - 60 - i * 10;
        utimesSync(to, at, at);
      }
    },
    versions: async () => (await (await fetch(`${base}/files/index.html/versions`)).json()).versions,
    /** `retype`, once the host read where the element is in the source: an
     * agent writes later than some milliseconds after a double-click. */
    retypeMarked: async (selector) => {
      const read = page.waitForResponse((r) => /\/source-element$/.test(r.url()) && !panelRead(r.request()), { timeout: 2000 }).catch(() => {});
      await s.retype(selector);
      await read;
    },
    /** The app busy for a moment: `texts` ([selector, text]) typed in the
     * page and `button` pressed meanwhile (`then`: just before the press).
     * Raw presses: a locator would wait for the app to be free. */
    busyWhile: async (texts, button, then = () => {}) => {
      const middle = (b) => [b.x + Math.min(20, b.width / 2), b.y + b.height / 2];
      const at = [];
      for (const [selector] of texts) {
        await frame.locator(selector).hover(); // at rest: Edit just turned on moves the page
        at.push(middle(await frame.locator(selector).boundingBox()));
      }
      const to = middle(await button.boundingBox());
      const busy = page.evaluate(() => { const end = performance.now() + 500; while (performance.now() < end); });
      for (const [i, [, text]] of texts.entries()) {
        await page.mouse.dblclick(...at[i]);
        await page.keyboard.type(text);
      }
      then();
      await page.mouse.click(...to);
      await busy;
    },
    /** Whether `testid` is really on screen, uncovered. */
    seenOnScreen: (testid) => id(testid).evaluate((el) => {
      const r = el.getBoundingClientRect();
      const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return !!top && (el.contains(top) || top.contains(el));
    }),
    /** The page of `list`, shown. */
    cards: async (...list) => {
      s.write('index.html', cards(...list));
      const want = list.map((n) => `Card ${n}`).join();
      await until(async () => (await frame.locator('h2').allInnerTexts()).join() === want, `the cards ${want}`);
      await s.settled();
    },
    /** The row of `list`, shown. */
    row: async (one, list) => {
      const html = row(one, list);
      s.write('index.html', html);
      const parts = (h) => h.match(/(?:href|src)="[^"]+"/g).join();
      await until(async () => parts((await frame.locator('p').innerHTML()).replaceAll('&amp;', '&')) === parts(html), `the row ${list}`);
      await s.settled();
      return html;
    },
    /** Holds the next request `match`es (and is `one` of) until `release`. */
    hold: async (match, one = () => true) => {
      let release;
      let sent = false;
      const gate = new Promise((r) => { release = r; });
      await page.route(match, async (route) => {
        if (sent || !one(route.request())) return route.fallback();
        sent = true;
        await gate;
        return route.fallback();
      });
      return { release, sent: () => until(async () => sent, `a request to ${match}`) };
    },
  };
  await s.open('index.html');
  await frame.locator('#title').waitFor();
  // The app may still be told of the files just made, and load it again.
  await s.settled();
  return s;
}

/** A card with a long text and an image in it, and what types HTML for it:
 * `htmlover`, `htmlflight`. */
const overTools = (s) => {
  const LONG = 'We pick our green tea by hand in the early morning and dry it slowly over a low fire for two days.';
  const card = `<div class="card"><h2>Green tea</h2><p class="long">${LONG}</p><img src="logo.png" width="60" height="40" alt="Cup"><p class="leaf">Fresh leaf.</p></div>`;
  const big = card.replace('"card"', '"card big"');
  const typeHtml = async (selector, tag, html, at) => {
    await s.frame.locator(selector).click(at ? { position: at } : {});
    await s.picked(tag);
    await until(async () => !(await s.id('manual-all').isDisabled()), 'the element read');
    await s.view('html');
    await until(async () => (await s.id('manual-html').inputValue()).startsWith(`<${tag}`), 'its HTML shown');
    await s.id('manual-html').fill(html);
    await s.all(false);
  };
  const typeCard = () => typeHtml('main .card', 'div', big, { x: 4, y: 4 });
  const retext = async (selector, text) => {
    await s.retype(selector);
    await s.page.keyboard.press('ControlOrMeta+a');
    await s.page.keyboard.type(text);
    await s.page.keyboard.press('Enter');
    await s.has(text);
  };
  const save = async () => {
    const answer = s.page.waitForResponse((r) => /\/source-edits$/.test(r.url()));
    await s.id('manual-save').click();
    return (await answer).status();
  };
  const removeImage = async () => {
    await s.pick('main img', 'img');
    await s.id('manual-delete').click();
    await until(async () => !/<main>.*<img.*<\/main>/.test(s.file()) || s.file(), 'the image deleted');
  };
  const twinPage = (twin) => PAGE.replace(/<div class="card">.*<\/div>/, `<main>${card}</main>${twin ? `\n<aside>${card}</aside>` : ''}`);
  return { LONG, card, big, twinPage, typeHtml, typeCard, retext, save, removeImage };
};

const CASES = {
  /** The swatch shows the colour of the page, however it is written (#709). */
  async swatch(s) {
    s.write('index.html', s.file().replace('.card{', ':root{--brand:#0a7d3b}#title{transition:color 3s,background-color 3s}.card{'));
    await until(async () => (await s.css('#title', 'transition-duration')).includes('3s'), 'the new page');
    await s.edit();
    await s.pick('#title', 'h1');
    await s.view('props');
    for (const prop of ['color', 'background-color']) {
      const field = s.id(`manual-prop-${prop}`);
      const swatch = s.id(`manual-prop-${prop}-picker`);
      const shows = (typed, want) => until(async () => {
        const clear = /\btransparent\b/.test(await swatch.getAttribute('class'));
        const now = clear ? 'transparent' : await swatch.inputValue();
        return now === want || now;
      }, `${prop}: ${typed} shown as ${want}`);
      for (const [typed, want] of [
        ['#fc0', '#ffcc00'], ['#0000ff', '#0000ff'], ['#0f08', '#00ff00'], ['#12345680', '#123456'],
        ['red', '#ff0000'], ['rgb(0, 128, 0)', '#008000'], ['hsl(240 100% 50%)', '#0000ff'],
        ['transparent', 'transparent'], ['var(--brand)', '#0a7d3b'], ['oklch(1 0 0)', '#ffffff'],
        ['oklch(0 0 0)', '#000000'], ['color(srgb 1 0.8 0)', '#ffcc00'],
        // Not a colour: the page stays as it was, and so does the swatch.
        ['no-such-colour', '#ffcc00'],
      ]) {
        await field.fill(typed);
        await field.press('Enter');
        await shows(typed, want);
        assert.equal(await field.inputValue(), typed, 'the field keeps what was typed');
      }
      // The picker goes on from there, and Reset takes the first colour back.
      await swatch.fill('#336699');
      await shows('the picker', '#336699');
      await s.id(`manual-style-reset-${prop}`).click();
      await shows('Reset', prop === 'color' ? '#111111' : 'transparent');
    }
  },

  /** A heading's colour and a section's background, three clicks each and
   * nothing typed or scrolled: a page with variables, one without, a deck. */
  async colours(s) {
    const three = async (selector, tag, prop, name, want, file = 'index.html') => {
      let clicks = 0;
      const press = async (l) => {
        clicks += 1;
        const b = await l.boundingBox();
        const view = s.page.viewportSize();
        assert.ok(b.x >= 0 && b.y >= 0 && b.x + b.width <= view.width && b.y + b.height <= view.height, `${name}: out of view`);
        await l.click();
      };
      if (selector === '#title') await s.pick(selector, tag);
      else {
        // The section itself, beside what is in it.
        await s.frame.locator(selector).click({ position: { x: 6, y: 6 } });
        await s.picked(tag);
      }
      clicks += 1;
      await s.swatch(prop, name).waitFor();
      await press(s.swatch(prop, name));
      await until(async () => (await s.changes()) === 1, `${name}: one change`);
      assert.equal(await s.checked(prop), name);
      await press(s.id('manual-save'));
      await s.has(want, file);
      assert.equal(clicks, 3);
      await s.settled();
    };
    await s.show(LANDING);
    await s.wide();
    await s.edit();
    await three('#title', 'h1', 'color', 'sea', '<h1 id="title" style="color: var(--sea)">');
    // The most used first, and no variable that is no colour.
    const list = await s.colors('color');
    assert.deepEqual(list.slice(0, 4).sort(), ['gold', 'ink', 'sand', 'sea'], list.join());
    assert.ok(list.length <= 7 && !list.includes('hsl') && !list.includes('text'), list.join());
    await three('#plain', 'section', 'background-color', 'gold', '<section id="plain" style="background-color: var(--gold)">');
    assert.equal((await s.colors('background-color'))[0], 'None');
    await s.show(OLD);
    await s.pick('#title', 'h1');
    await s.swatch('color', '#0a5a8a').waitFor();
    for (const one of ['#101820', '#c08a1e', '#f4ead8', '#ffffff']) assert.ok((await s.colors('color')).includes(one), `${one} in ${await s.colors('color')}`);
    await three('#title', 'h1', 'color', '#0a5a8a', '<h1 id="title" style="color: #0a5a8a">');
    await three('#plain', 'section', 'background-color', '#c08a1e', '<section id="plain" style="background-color: #c08a1e">');
    // The open slide's colours before those of a hidden one, used more.
    await s.show(SLIDES, 'deck.html');
    await three('#title', 'h1', 'color', '#268bd2', '<h1 id="title" style="color: #268bd2">', 'deck.html');
    assert.deepEqual((await s.colors('color')).slice(0, 3).sort(), ['#073642', '#268bd2', '#fdf6e3']);
    await three('#one', 'section', 'background-color', '#268bd2', 'style="background-color: #268bd2"', 'deck.html');
    assert.equal(s.writes.length, 6);
  },

  /** Forty colours: seven, and the others behind "+"; a colour code there. */
  async morecolours(s) {
    const page = `<!doctype html><html><head><meta charset="utf-8"><style>body{font:14px system-ui;margin:16px;background:#fff}p{margin:0;display:inline-block;padding:2px}</style></head><body>
<h1 id="title" style="color:${FORTY[30]}">Forty</h1><div>${FORTY.map((c, i) => `<p style="color:${c}">Words</p>`.repeat(i < 9 ? 3 : 1)).join('')}</div></body></html>`;
    await s.show(page);
    await s.wide();
    await s.edit();
    await s.pick('#title', 'h1');
    await until(async () => (await s.colors('color')).length === 7 || s.colors('color'), 'seven colours');
    const first = await s.colors('color');
    // The one it has, although hardly used.
    assert.equal(first[0], FORTY[30]);
    assert.equal(await s.checked('color'), FORTY[30]);
    const plus = s.id('manual-more-color');
    const pop = s.id('manual-colors-pop');
    await plus.click();
    const others = await pop.getByRole('radio').evaluateAll((l) => l.map((r) => r.getAttribute('aria-label')));
    assert.deepEqual([...first, ...others].sort(), [...FORTY, '#ffffff'].sort(), 'all the colours of the page, once');
    // Esc closes it alone; the focus goes back to "+".
    await until(async () => (await s.focus()) === 'manual-other-color', 'the focus in the colours');
    await s.page.keyboard.press('Escape');
    await pop.waitFor({ state: 'detached' });
    await until(async () => s.page.evaluate(() => document.activeElement.getAttribute('aria-haspopup') === 'dialog'), 'the focus on "+"');
    await s.picked('h1');
    // One of them: in the last place, and the others stay in theirs.
    await plus.click();
    await pop.getByRole('radio', { name: others[5], exact: true }).click();
    await pop.waitFor({ state: 'detached' });
    await until(async () => (await s.checked('color')) === others[5] || s.checked('color'), 'the colour checked');
    assert.deepEqual(await s.colors('color'), [...first.slice(0, 6), others[5]]);
    // Tab goes on to the next control: it closes, and keeps the focus there.
    await plus.click();
    await until(async () => s.page.evaluate(() => !!document.activeElement.closest('[role=dialog]')), 'the focus in the colours again');
    assert.equal(await pop.getByTestId('manual-more-color').count(), 0, 'two of one name');
    await s.id('manual-style-color').focus();
    await s.page.keyboard.press('Tab');
    await pop.waitFor({ state: 'detached' });
    assert.ok(await s.page.evaluate(() => !!document.activeElement.closest('.strip-control') && !document.activeElement.closest('.strip-colors')), 'the focus went on');
    // A press in the page closes it.
    await plus.click();
    await pop.waitFor();
    await s.frame.locator('#title').click();
    await pop.waitFor({ state: 'detached' });
    // A code, by hand: Enter tries it.
    const code = await s.code('color');
    assert.equal(await code.inputValue(), others[5]);
    await code.fill('#12345680');
    await code.press('Enter');
    await pop.waitFor({ state: 'detached' });
    await until(async () => (await s.checked('color')) === '#12345680' || s.checked('color'), 'a colour with alpha');
    // The app checks the swatch at once, the page follows.
    await until(async () => /^rgba\(18, 52, 86, 0\.50?2?\)$/.test(await s.css('#title', 'color')) || s.css('#title', 'color'), 'its alpha on the page');
    // No colour: said, and the page as it was.
    await (await s.code('color')).fill('no-such-colour');
    await s.page.keyboard.press('Enter');
    await s.id('manual-not-changed').waitFor();
    assert.match(await s.css('#title', 'color'), /^rgba\(18, 52, 86, 0\.50?2?\)$/);
    await s.page.keyboard.press('Escape');
    // Typed, and Save pressed at once.
    await (await s.code('color')).fill('#0000ff');
    await s.id('manual-save').click();
    await s.has('<h1 id="title" style="color:#0000ff">'.replace('color:#', 'color: #'));
  },

  /** A gradient or a picture behind an element: a colour takes its place, and
   * "before" puts it back as it was, on the page and in the source. */
  async gradient(s) {
    const grad = 'linear-gradient(90deg, var(--sea), #ffffff)';
    const page = LANDING.replace('<section id="hero">', `<section id="hero" style="background: ${grad}">`)
      .replace('<section id="plain">', '<section id="plain" style="background: linear-gradient(red, blue) !important">')
      .replace('</style>', '#cta{background-image:linear-gradient(red,blue)!important}</style>');
    await s.show(page);
    await s.edit();
    const pick = async (selector) => {
      await s.frame.locator(selector).click({ position: { x: 6, y: 6 } });
      await s.id(`manual-image-background-color`).waitFor();
    };
    const image = () => s.css('#hero', 'background-image');
    const had = await image();
    await pick('#hero');
    assert.equal(await s.checked('background-color'), 'The present background');
    assert.ok((await s.colors('background-color')).length <= 7);
    await s.swatch('background-color', 'gold').click();
    await until(async () => (await image()) === 'none', 'the gradient gone');
    assert.equal(await s.css('#hero', 'background-color'), 'rgb(192, 138, 30)');
    assert.equal(await s.changes(), 1, 'one change, not two');
    await until(async () => (await s.checked('background-color')) === 'gold', 'the colour checked');
    // "before", then another change saved: the source keeps its gradient.
    const before = s.id('manual-before');
    await before.click();
    await until(async () => (await image()) === had || image(), 'the gradient back');
    assert.equal(await s.changes(), 0);
    await before.waitFor({ state: 'detached' });
    await s.style('padding-top', '33px');
    await s.id('manual-save').click();
    await s.has(`<section id="hero" style="background: ${grad}; padding-top: 33px">`);
    await s.settled();
    // Saved with a colour, and undone.
    await pick('#hero');
    await s.swatch('background-color', 'gold').click();
    await s.id('manual-save').click();
    await s.has('background-image: none');
    await s.settled();
    assert.equal(await image(), 'none', 'the file shows the colour');
    await s.id('manual-undo').click();
    await s.has(`<section id="hero" style="background: ${grad}; padding-top: 33px">`);
    await s.settled();
    // The gradient's own swatch puts it back too; so does "All properties".
    await pick('#hero');
    await s.swatch('background-color', 'gold').click();
    await until(async () => (await image()) === 'none', 'the gradient gone again');
    await s.id('manual-image-background-color').click();
    await until(async () => (await image()) === had && (await s.changes()) === 0, 'back by its swatch');
    await s.view('props');
    await s.id('manual-prop-background-color').fill('#00ff00');
    await s.id('manual-prop-background-color').press('Enter');
    await until(async () => (await image()) === 'none', 'a colour typed shows');
    await s.id('manual-style-reset-background-color').click();
    await until(async () => (await image()) === had && (await s.changes()) === 0, 'back by the property');
    await s.all(false);
    // With `!important` in the style attribute: the file shows the colour.
    await pick('#plain');
    await s.swatch('background-color', 'sand').click();
    await until(async () => (await s.css('#plain', 'background-image')) === 'none', 'the important gradient gone');
    await s.id('manual-save').click();
    await s.has('background-image: none !important');
    await s.settled();
    assert.deepEqual([await s.css('#plain', 'background-image'), await s.css('#plain', 'background-color')], ['none', 'rgb(244, 234, 216)']);
    // The style sheet keeps it with `!important`: nothing to see, no change.
    await s.pick('#cta', 'a');
    await s.swatch('background-color', 'gold').click();
    await s.id('manual-not-changed').waitFor();
    assert.equal(await s.changes(), 0, 'half a background counted');
    assert.equal(await before.count(), 0);
    await s.id('manual-change-it').click();
    await until(async () => (await s.css('#cta', 'background-image')) === 'none' && (await s.changes()) === 1, 'changed all the same');
    await until(async () => (await before.count()) === 1, 'before shown');
    await before.click();
    await until(async () => (await s.css('#cta', 'background-image')) !== 'none' && (await s.changes()) === 0, 'the gradient of the style sheet back');
    // The same typed in "All properties".
    await s.view('props');
    await s.id('manual-prop-background-color').fill('#00ff00');
    await s.id('manual-prop-background-color').press('Enter');
    await s.page.locator('.strip-prop').getByTestId('manual-change-it').click();
    await until(async () => (await s.css('#cta', 'background-image')) === 'none' && (await s.changes()) === 1, 'changed from "All properties"');
    assert.equal(await s.css('#cta', 'background-color'), 'rgb(0, 255, 0)');
  },

  /** The colour of a `:hover` is not the one that the element has: its swatch
   * is a change. */
  async hover(s) {
    await s.show(LANDING.replace('Fresh leaf.', '<a id="leaf" href="leaf.html">Fresh leaf.</a>')
      .replace('</style>', '#cta:hover{background:var(--gold)}#leaf{color:var(--ink)}#leaf:hover{color:var(--gold)}</style>'));
    await s.edit();
    const gold = 'rgb(192, 138, 30)';
    for (const [selector, prop, name, had] of [['#cta', 'background-color', 'sea', 'rgb(10, 90, 138)'], ['#leaf', 'color', 'ink', 'rgb(16, 24, 32)']]) {
      await s.pick(selector, 'a');
      // At once: the page may not have told yet that the pointer left it.
      await s.swatch(prop, 'gold').click();
      await until(async () => (await s.css(selector, prop)) === gold || s.css(selector, prop), `${selector}: the colour of its :hover`);
      assert.equal(await s.changes(), 1);
      await s.id('manual-before').click();
      await until(async () => (await s.css(selector, prop)) === had && (await s.changes()) === 0, `${selector}: back`);
      // The pointer out of the page, nothing tried: the colour it really has.
      await s.pick('#title', 'h1');
      await s.pick(selector, 'a');
      await until(async () => (await s.checked(prop)) === 'gold' || s.checked(prop), `${selector}: hovered`);
      await s.page.locator('.strip-kind').hover();
      await until(async () => (await s.checked(prop)) === name || s.checked(prop), `${selector}: its own colour`);
      // Chosen by the keyboard, the pointer still on the element.
      await s.pick('#title', 'h1');
      await s.pick(selector, 'a');
      await until(async () => (await s.checked(prop)) === 'gold' || s.checked(prop), `${selector}: hovered again`);
      await s.swatch(prop, 'sand').focus();
      await s.page.keyboard.press('Enter');
      await until(async () => (await s.css(selector, prop)) === 'rgb(244, 234, 216)', `${selector}: by the keyboard`);
      await s.page.locator('.strip-kind').hover();
      const reads = s.page.waitForRequest(/source-element/, { timeout: 700 }).then(() => 'read', () => 'none');
      assert.equal(await reads, 'none', 'the source read again as the pointer left');
      await s.swatch(prop, name).click();
      await until(async () => (await s.css(selector, prop)) === had && (await s.changes()) === 0, `${selector}: its own colour is no change`);
    }
    await s.swatch('color', 'gold').click();
    await s.id('manual-save').click();
    await s.has('<a id="leaf" href="leaf.html" style="color: var(--gold)">');
    await s.settled();
    // One that takes its time: read when it is over, not on the way.
    await s.show(LANDING.replace('</style>', '#cta{transition:background-color .4s}#cta:hover{background:var(--gold)}</style>').replace('Tea house', 'Slow tea'));
    await s.frame.locator('#cta').hover();
    await until(async () => (await s.css('#cta', 'background-color')) === gold, 'the :hover over');
    await s.pick('#cta', 'a');
    await until(async () => (await s.checked('background-color')) === 'gold', 'hovered slowly');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await s.checked('background-color')) === 'sea' || s.checked('background-color'), 'its own colour, slowly');
  },

  /** "Hard to read" where the dark background is that of the page, whose box
   * ends above the text; where a layer is that no press lands on; and with
   * text that is seen through. */
  async canvas(s) {
    const page = (css, more = '') => `<!doctype html><html><head><meta charset="utf-8"><style>
html,body{height:100%;margin:0}body{font:18px system-ui;background:#0b0f19;color:#fff}section{height:70vh;padding:20px;position:relative}${css}
</style></head><body><section><h1 id="title">Night</h1></section><section></section><section></section><section id="far"><h2 id="deep">Deep words</h2><p>So it goes.</p>${more}</section></body></html>`;
    const hard = s.id('manual-hard-to-read');
    // Its answer is there: the colour of the text is checked.
    const look = async (selector, tag, color) => {
      await s.pick('#title', 'h1');
      await s.pick(selector, tag);
      await until(async () => (await s.checked('color')) === color || s.checked('color'), `${selector}: ${color}`);
    };
    await s.show(page(''));
    await s.edit();
    await look('#deep', 'h2', '#ffffff');
    assert.equal(await hard.count(), 0, 'white on the dark page');
    await s.swatch('color', '#0b0f19').click();
    await hard.waitFor();
    await s.id('manual-discard').click();
    await until(async () => (await s.changes()) === 0, 'discarded');
    // A slide out of the flow: the body has no height at all.
    await s.show(page('html,body{height:auto}section{position:absolute;inset:0;height:auto;display:none}#far{display:block}')
      .replace('<h2 id="deep">Deep words</h2>', '<h1 id="title">Slide</h1><h2 id="deep">Deep words</h2>').replace('<h1 id="title">Night</h1>', ''));
    await look('#deep', 'h2', '#ffffff');
    assert.equal(await hard.count(), 0, 'white on a slide of the dark page');
    await s.show(page('#far{opacity:.99}').replace('Night', 'Night two'));
    await look('#deep', 'h2', '#ffffff');
    assert.equal(await hard.count(), 0, 'text a little seen through');
    // Black text over a picture that no press lands on: not known.
    await s.show(page('body{background:#fff;color:#000}#veil{position:absolute;inset:0;pointer-events:none;background:#eee}#deep,#far p{position:relative}#deep{color:#ddd}', '<i id="veil"></i>').replace('Night', 'Night three'));
    await look('#deep', 'h2', '#dddddd');
    assert.equal(await hard.count(), 0, 'a layer that no press lands on');
    // Over a dark box that is half seen through: not known, so nothing said.
    await s.show(page('body{background:#fff;color:#000}#veil{position:absolute;inset:0;background:#000;opacity:.5}#deep,#far p{position:relative}#deep{color:#222}').replace('<h2 id="deep">', '<i id="veil"></i><h2 id="deep">').replace('Night', 'Night three b'));
    await look('#deep', 'h2', '#222222');
    assert.equal(await hard.count(), 0, 'a box half seen through');
    // Dark text, hardly to be seen: said, though its colour is black.
    await s.show(page('body{background:#fff;color:#000}#deep{opacity:.3}').replace('Night', 'Night four'));
    await look('#deep', 'h2', '#000000');
    await hard.waitFor();
    await s.show(page('body{background:url("sky.png") #fff}').replace('Night', 'Night five'));
    await look('#deep', 'h2', '#ffffff');
    assert.equal(await hard.count(), 0, 'a picture behind the page');
  },

  /** A choice rested on shows on the page, and nowhere else: no change, no
   * request, the strip as it was. It goes with the pointer. */
  async rest(s) {
    await s.show(LANDING);
    await s.wide();
    await s.edit();
    await s.pick('#title', 'h1');
    await s.swatch('color', 'sea').waitFor();
    const [ink, sea, gold] = ['rgb(16, 24, 32)', 'rgb(10, 90, 138)', 'rgb(192, 138, 30)'];
    const color = () => s.css('#title', 'color');
    await s.page.evaluate(() => {
      window.__read = [];
      window.addEventListener('message', (e) => { if (/^od:(page-|inspect)/.test(e.data?.type)) window.__read.push(e.data.type); });
    });
    await s.frame.locator('#title').evaluate((el) => {
      window.__styled = 0;
      new MutationObserver((l) => { window.__styled += l.length; }).observe(el, { attributes: true, attributeFilter: ['style'] });
    });
    const styled = () => s.frame.locator('body').evaluate(() => window.__styled);
    await s.page.locator('.strip-kind').hover();
    await sleep(300); // the read as the pointer left the page
    const asked = [];
    s.page.on('request', (q) => { if (/\/api\/(?!runs$)/.test(q.url())) asked.push(q.url()); }); // but the poll of runs
    await s.page.evaluate(() => { window.__read = []; });
    const strip = await s.id('tool-panel').boundingBox();
    const same = async (label) => {
      assert.equal(await s.changes(), 0, `${label}: a change`);
      assert.equal(await s.id('manual-save').isVisible(), false, `${label}: Save shows`);
      assert.equal(await s.id('manual-before').count(), 0, `${label}: before shows`);
      assert.equal(await s.checked('color'), 'ink', `${label}: chosen`);
      assert.deepEqual(await s.id('tool-panel').boundingBox(), strip, `${label}: the strip moved`);
    };
    // Over all of them, 20 ms each: nothing on the page.
    await s.id('manual-colors-color').evaluate(async (group) => {
      for (const swatch of group.querySelectorAll('[role=radio]')) {
        swatch.dispatchEvent(new MouseEvent('mouseenter'));
        swatch.dispatchEvent(new MouseEvent('mousemove', { bubbles: true }));
        await new Promise((r) => { setTimeout(r, 20); });
        swatch.dispatchEvent(new MouseEvent('mouseleave'));
      }
      await new Promise((r) => { setTimeout(r, 200); });
    });
    assert.equal(await styled(), 0, 'a colour passed over showed');
    await s.swatch('color', 'sea').hover();
    await until(async () => (await color()) === sea, 'sea rested on');
    await same('rested on');
    await s.swatch('color', 'gold').hover();
    await until(async () => (await color()) === gold, 'then gold');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await color()) === ink, 'back');
    assert.equal(await s.inline('#title'), null, 'a style left on the page');
    await same('left');
    // By the keyboard: the arrows show, Esc goes back, Enter chooses.
    await s.swatch('color', 'ink').focus();
    const names = await s.colors('color');
    await s.page.keyboard.press('ArrowRight');
    const next = names[(names.indexOf('ink') + 1) % names.length];
    await until(async () => (await s.page.evaluate(() => document.activeElement.getAttribute('aria-label'))) === next, 'the focus on the next');
    await until(async () => (await color()) !== ink, 'the next one shown');
    await same('by the keyboard');
    await s.page.keyboard.press('Escape');
    await until(async () => (await color()) === ink, 'back by Esc');
    await until(async () => (await s.page.evaluate(() => document.activeElement.getAttribute('aria-label'))) === 'ink', 'the focus on its own');
    await s.picked('h1');
    // Not while the pointer stays: Esc a second time leaves the element.
    assert.deepEqual(asked, [], 'a request for a preview');
    assert.deepEqual(await s.page.evaluate(() => window.__read), [], 'the page was read for a preview');
    // Shown by the keyboard, and the pointer passes over another one.
    await s.swatch('color', 'ink').focus();
    await s.page.keyboard.press('ArrowRight');
    await until(async () => (await color()) !== ink, 'by the keyboard');
    await s.swatch('color', 'gold').hover();
    await until(async () => (await color()) === gold, 'the pointer goes first');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await color()) === ink, 'none of both');
    // The focus goes elsewhere, or its menu with it.
    await s.swatch('color', 'ink').focus();
    await s.page.keyboard.press('ArrowRight');
    await until(async () => (await color()) !== ink, 'by the keyboard again');
    await s.page.keyboard.press('Tab');
    await until(async () => (await color()) === ink, 'none as the focus went');
    await s.id('manual-style-font-family').click();
    await until(() => s.page.evaluate(() => document.activeElement.dataset.testid === 'manual-font'), 'the focus in the fonts');
    const had = await s.css('#title', 'font-family');
    await s.page.keyboard.press('ArrowDown');
    await until(async () => (await s.css('#title', 'font-family')) !== had, 'a font by the keyboard');
    await s.page.locator('.strip-kind').click();
    await s.id('manual-fonts-pop').waitFor({ state: 'detached' });
    await until(async () => (await s.css('#title', 'font-family')) === had, 'its font as the menu closed');
    // Its own colour pressed is no change.
    await s.swatch('color', 'ink').click();
    await sleep(200);
    await same('its own pressed');
    assert.equal(await s.inline('#title'), null, 'its own colour is set');
    // A choice that comes under a pointer nobody moves does not show.
    await s.swatch('color', 'sea').evaluate((b) => b.dispatchEvent(new MouseEvent('mouseenter')));
    await sleep(250);
    assert.equal(await color(), ink, 'shown with no move');
    await s.swatch('color', 'sea').evaluate((b) => b.dispatchEvent(new MouseEvent('mouseleave')));
    // The focus in the page, as it is after a pick: Esc takes the preview only.
    await s.frame.locator('#title').click();
    await s.swatch('color', 'sea').hover();
    await until(async () => (await color()) === sea, 'sea, the focus in the page');
    await s.page.keyboard.press('Escape');
    await until(async () => (await color()) === ink, 'back by Esc in the page');
    await s.picked('h1');
    await s.page.locator('.strip-kind').hover();
    // Alignment, and a font with its weight.
    await s.id('manual-align-right').hover();
    await until(async () => (await s.css('#title', 'text-align')) === 'right', 'to the right');
    const font = s.id('manual-style-font-family');
    const own = await s.css('#title', 'font-family');
    await font.click();
    await until(async () => (await s.css('#title', 'text-align')) !== 'right', 'the side back');
    const pop = s.id('manual-fonts-pop');
    await until(() => s.page.evaluate(() => document.activeElement.dataset.testid === 'manual-font' && document.activeElement.getAttribute('aria-checked') === 'true'), 'the focus on its font');
    const fonts = await pop.getByTestId('manual-font').allInnerTexts();
    assert.deepEqual(fonts, [...new Set(fonts)], 'a font is there twice');
    await pop.getByRole('radio', { name: 'Georgia' }).hover();
    await until(async () => (await s.css('#title', 'font-family')) === 'Georgia, serif', 'Georgia');
    // Esc: the preview first, then the menu, then the element.
    await s.page.keyboard.press('Escape');
    await until(async () => (await s.css('#title', 'font-family')) === own, 'its own font');
    assert.ok(await pop.isVisible(), 'the menu closed with the preview');
    await s.page.keyboard.press('Escape');
    await pop.waitFor({ state: 'detached' });
    await s.picked('h1');
    await until(async () => (await s.focus()) === 'manual-style-font-family', 'the focus on the button');
    await font.click();
    await pop.getByRole('radio', { name: 'Regular' }).hover();
    await until(async () => (await s.css('#title', 'font-weight')) === '400', 'a weight');
    await same('fonts');
    await pop.getByRole('radio', { name: 'Georgia' }).click();
    await pop.waitFor({ state: 'detached' });
    await until(async () => (await s.changes()) === 1 && (await s.css('#title', 'font-family')) === 'Georgia, serif', 'Georgia chosen');
    assert.equal(await s.css('#title', 'font-weight'), '700', 'the weight stayed');
    await s.page.locator('[data-control=Font]').getByTestId('manual-before').click();
    await until(async () => (await s.changes()) === 0 && (await s.css('#title', 'font-family')) === own, 'its font again');
    await until(async () => (await s.focus()) === 'manual-style-font-family', 'the focus on the font');
    await font.click();
    await pop.getByRole('radio', { name: 'Georgia' }).click();
    await until(async () => (await s.changes()) === 1, 'Georgia again');
    // Over a colour tried: back to that one.
    await s.swatch('color', 'gold').click();
    await until(async () => (await s.changes()) === 2, 'gold');
    await s.swatch('color', 'sea').hover();
    await until(async () => (await color()) === sea, 'sea over gold');
    assert.equal(await s.checked('color'), 'gold');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await color()) === gold, 'gold again');
    // The button that puts it back, pressed with a preview on.
    await s.swatch('color', 'ink').focus();
    await s.page.keyboard.press('Enter');
    await until(async () => (await color()) === ink && (await s.changes()) === 1, 'its own colour is no change');
    await s.id('manual-save').click();
    await s.has('<h1 id="title" style="font-family: Georgia, serif">');
    await s.settled();
    // A background whose gradient has a variable: as it was, to the letter.
    const grad = 'background: linear-gradient(90deg, var(--sea), #ffffff)';
    await s.show(LANDING.replace('<section id="hero">', `<section id="hero" style="${grad}">`).replace('Tea house', 'Tea hall'));
    await s.frame.locator('#hero').click({ position: { x: 6, y: 6 } });
    await s.picked('section');
    await s.swatch('background-color', 'gold').hover();
    await until(async () => (await s.css('#hero', 'background-image')) === 'none' && (await s.css('#hero', 'background-color')) === gold, 'gold behind');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await s.inline('#hero')) === grad || s.inline('#hero'), 'the gradient back');
    // The gradient itself, once a colour took its place.
    await s.swatch('background-color', 'gold').click();
    await until(async () => (await s.changes()) === 1, 'gold chosen');
    await s.id('manual-image-background-color').hover();
    await until(async () => (await s.css('#hero', 'background-image')).includes('gradient'), 'the gradient shown');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await s.css('#hero', 'background-image')) === 'none', 'gold again behind');
    assert.equal(await s.changes(), 1);
  },

  /** Pages that fight a preview: a transition of their own, `!important`, a
   * script that draws the element again, a deck with its keys. */
  async fights(s) {
    const page = LANDING.replace('</style>', '#title{transition:color .3s,background-color .3s}#part{color:rgb(9, 9, 9)!important}</style>')
      .replace('</body>', '<div id="box"><p class="again" style="margin: 0">Drawn again</p></div></body>');
    await s.show(page);
    await s.wide();
    await s.edit();
    const [ink, sea] = ['rgb(16, 24, 32)', 'rgb(10, 90, 138)'];
    // "before" is the colour of the page, not one on its way.
    await s.pick('#title', 'h1');
    await s.page.locator('.strip-kind').hover();
    await s.swatch('color', 'sea').hover();
    await until(async () => (await s.css('#title', 'color')) === sea, 'sea');
    await sleep(350); // the transition of the page would be over
    await s.swatch('color', 'sea').click();
    await until(async () => (await s.changes()) === 1, 'sea chosen');
    const before = s.page.locator('[data-control=TextColor]').getByTestId('manual-before');
    await before.click();
    await until(async () => (await s.changes()) === 0, 'put back');
    await until(async () => (await s.css('#title', 'color')) === ink || s.css('#title', 'color'), 'the colour it had');
    await until(async () => (await s.checked('color')) === 'ink' || s.checked('color'), 'ink is the one it has');
    // One that was made to win shows so too.
    await s.pick('#part', 'h2');
    await s.swatch('color', 'sea').click();
    await s.id('manual-change-it').click();
    await until(async () => (await s.css('#part', 'color')) === sea, 'made to win');
    await s.swatch('color', 'gold').hover();
    await until(async () => (await s.css('#part', 'color')) === 'rgb(192, 138, 30)', 'gold over !important');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await s.css('#part', 'color')) === sea, 'sea again');
    await s.id('manual-discard').click();
    // A script makes the element again, with the preview in its HTML.
    await s.pick('.again', 'p');
    await s.swatch('color', 'sea').hover();
    await until(async () => (await s.css('.again', 'color')) === sea, 'sea on it');
    await s.frame.locator('#box').evaluate((box) => { box.innerHTML = box.innerHTML; });
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await s.inline('.again')) === 'margin: 0' || s.inline('.again'), 'the preview gone from the new one');
    assert.equal(await s.changes(), 0);
    assert.equal(s.file(), page);
    // The keys of the strip do not turn the slide.
    await s.show(SLIDES, 'deck.html');
    await s.frame.locator('#title').click();
    await s.picked('h1');
    await s.frame.locator('body').evaluate(() => {
      window.__turned = 0;
      new MutationObserver(() => { window.__turned += 1; }).observe(document.querySelector('.slide'), { attributes: true, attributeFilter: ['class'] });
    });
    const turned = () => s.frame.locator('body').evaluate(() => window.__turned);
    await s.swatch('color', '#268bd2').focus();
    for (const key of ['ArrowRight', 'ArrowDown', 'ArrowLeft', 'Space', 'Home', 'End']) await s.page.keyboard.press(key);
    await s.ruler('font-size').focus();
    for (const key of ['ArrowRight', 'ArrowDown', 'Home', 'End', 'Space', 'PageDown']) await s.page.keyboard.press(key);
    await s.id('manual-style-font-family').focus();
    for (const key of ['ArrowRight', 'ArrowDown']) await s.page.keyboard.press(key);
    await sleep(300);
    assert.equal(await turned(), 0, 'a key of the strip turned the slide');
    // The app takes a key for the slides: one that no control has a use for.
    await s.page.evaluate(() => window.addEventListener('keydown', (e) => { window.__taken = e.defaultPrevented; }));
    const taken = async (l) => { await l.focus(); await s.page.keyboard.press('PageDown'); return s.page.evaluate(() => window.__taken); };
    for (const l of [s.swatch('color', '#268bd2'), s.ruler('font-size'), s.id('manual-style-font-family')]) assert.equal(await taken(l), false, 'a key of the strip went to the slides');
    assert.equal(await taken(s.id('show-files')), true, 'a key outside the strip');
    // Elsewhere they do, so the count above counts.
    await until(async () => (await turned()) > 0, 'a slide turned');
    await s.page.keyboard.press('PageUp');
    await s.picked('h1');
    // The colour shown goes from the row, which got narrower: its preview too.
    const many = `<!doctype html><html><head><meta charset="utf-8"><style>body{font:16px system-ui;background:#fff}#title{color:${FORTY[30]}}</style></head><body>
<h1 id="title">Forty</h1>${FORTY.map((c) => `<p style="color:${c}">Words</p>`).join('')}</body></html>`;
    await s.open('index.html');
    await s.show(many);
    await s.pick('#title', 'h1');
    await s.swatch('color', FORTY[30]).focus();
    const [had, wide] = [await s.css('#title', 'color'), (await s.colors('color')).length];
    await s.page.keyboard.press('End');
    await until(async () => (await s.css('#title', 'color')) !== had, 'the last one of the row');
    await s.page.setViewportSize({ width: 900, height: 600 });
    await until(async () => (await s.colors('color')).length < wide, 'a shorter row');
    await until(async () => (await s.css('#title', 'color')) === had, 'none as its swatch went');
  },

  /** Whatever comes while a preview shows, it is in no Save, no Undo and not
   * in the source, and the page has it no more. */
  async during(s) {
    await s.wide();
    await s.edit();
    for (const by of ['pointer', 'keys']) await duringOne(s, by);
  },

  /** Slow previews of one property stop, until the page loads again. With
   * reduced motion there is no transition, else a short one of a colour. */
  async slow(s) {
    const page = LANDING.replace('</body>', `<script>
const own = Element.prototype.getBoundingClientRect;
Element.prototype.getBoundingClientRect = function () {
  const end = performance.now() + (window.__slow || 0);
  while (performance.now() < end);
  return own.call(this);
};
</script></body>`);
    await s.show(page);
    await s.wide();
    await s.edit();
    const color = () => s.css('#title', 'color');
    const away = async () => {
      await s.page.locator('.strip-kind').hover();
      await until(async () => (await color()) === 'rgb(16, 24, 32)', 'back');
    };
    const slow = (ms) => s.frame.locator('body').evaluate((_, n) => { window.__slow = n; }, ms);
    await s.pick('#title', 'h1');
    await s.swatch('color', 'sea').waitFor();
    await away();
    await slow(60);
    await s.swatch('color', 'sea').hover();
    await until(async () => (await color()) === 'rgb(10, 90, 138)', 'the first slow one');
    await away();
    // One that is not breaks the row.
    await slow(0);
    await s.swatch('color', 'gold').hover();
    await until(async () => (await color()) === 'rgb(192, 138, 30)', 'a quick one');
    await away();
    await slow(60);
    for (const [name, rgb] of [['sea', 'rgb(10, 90, 138)'], ['gold', 'rgb(192, 138, 30)']]) {
      await s.swatch('color', name).hover();
      await until(async () => (await color()) === rgb, `${name}, slow`);
      await away();
    }
    await slow(0);
    await s.swatch('color', 'sea').hover();
    await sleep(300);
    assert.equal(await color(), 'rgb(16, 24, 32)', 'a third one');
    // Another property still shows, and a press still chooses.
    await s.id('manual-align-right').hover();
    await until(async () => (await s.css('#title', 'text-align')) === 'right', 'another property');
    await s.swatch('color', 'sea').click();
    await until(async () => (await color()) === 'rgb(10, 90, 138)' && (await s.changes()) === 1, 'chosen all the same');
    await s.id('manual-save').click();
    await s.has('color: var(--sea)');
    await s.settled();
    await s.pick('#part', 'h2');
    await s.swatch('color', 'gold').hover();
    await until(async () => (await s.css('#part', 'color')) === 'rgb(192, 138, 30)', 'again in the page loaded anew');
    assert.equal(await s.css('#part', 'transition-property'), 'none', 'a transition with reduced motion');
    await s.page.emulateMedia({ reducedMotion: 'no-preference' });
    await s.swatch('color', 'sand').hover();
    await until(async () => (await s.css('#part', 'transition-property')) === 'color' && (await s.css('#part', 'color')) === 'rgb(244, 234, 216)', 'a transition');
    assert.equal(await s.css('#part', 'transition-duration'), '0.12s');
    await s.page.locator('.strip-kind').hover();
    await until(async () => (await s.inline('#part')) === null, 'nothing left');
  },

  /** The rulers: the marks of the page, a drag that stops at them, the keys,
   * and what a screen reader hears. */
  async rulers(s) {
    const page = KINDS.replace('</style>', '#four{padding:20px 32px 12px 20px;border-radius:50%;background:#eef;width:200px}#head{font-size:38px}h3{font-size:22px}#mid{min-height:120vh;display:flex;align-items:center;background:#fafafa}#tall{font-size:24px;margin:0}</style>')
      .replace('</body>', '<div id="four"><i>four</i></div><section id="mid"><h2 id="tall">A long heading that wraps into more lines as it gets larger, so that its box is higher</h2></section></body>');
    await s.show(page);
    await s.wide();
    await s.edit();
    await s.pick('#head', 'h1');
    const size = s.ruler('font-size');
    await size.locator('.ruler-mark').first().waitFor();
    assert.equal(await size.getAttribute('role'), 'slider');
    assert.equal(await size.getAttribute('aria-label'), 'Text size');
    assert.equal(await size.getAttribute('aria-valuetext'), '38\u00a0px');
    const marks = await s.marks('font-size');
    const own = await size.locator('.ruler-mark.ruler-used').evaluateAll((l) => l.map((m) => m.dataset.value));
    for (const one of ['18', '38']) assert.ok(own.includes(one), `${one} of the page: ${own}`);
    assert.ok(marks.at(-1) === 80 && !own.includes('80'), marks.join());
    // A drag: the page follows, nothing is changed until it is let go. It
    // stops at a mark near it.
    const [a, b] = [marks.indexOf(18), marks.indexOf(18) + 1];
    await s.drag('font-size', marks[b] - (marks[b] - marks[a]) * 0.12, true);
    await until(async () => (await s.css('#head', 'font-size')) === `${marks[b]}px` || s.css('#head', 'font-size'), 'at the mark');
    assert.equal(await s.size('font-size'), `${marks[b]} px`);
    assert.equal(await s.changes(), 0, 'a change before it is let go');
    await s.page.mouse.up();
    await until(async () => (await s.changes()) === 1 && (await s.css('#head', 'font-size')) === `${marks[b]}px`, 'let go');
    assert.equal(await s.page.locator('[data-control=TextSize]').getByTestId('manual-before').innerText(), '38');
    // Over the page, which is a frame: it goes on; Esc takes it back.
    await s.drag('font-size', 50, true);
    const track = await size.boundingBox();
    await s.page.mouse.move(track.x + track.width + 200, track.y - 200, { steps: 4 });
    await until(async () => (await s.css('#head', 'font-size')) === '80px', 'over the page, at the end');
    await s.page.keyboard.press('Escape');
    await until(async () => (await s.css('#head', 'font-size')) === `${marks[b]}px`, 'back by Esc');
    await s.page.mouse.move(track.x + 20, track.y + 5);
    await s.page.mouse.up();
    await sleep(200);
    assert.deepEqual([await s.css('#head', 'font-size'), await s.changes()], [`${marks[b]}px`, 1], 'changed after Esc');
    // The AI writes the page while a size is dragged: letting go sets nothing.
    await s.id('manual-discard').click();
    await until(async () => (await s.css('#head', 'font-size')) === '38px', 'discarded');
    await s.drag('font-size', 50, true);
    await until(async () => (await s.css('#head', 'font-size')) !== '38px', 'dragged');
    s.write('index.html', page.replace('10 USD', '12 USD'));
    await s.frame.getByText('12 USD').waitFor();
    await s.settled();
    await s.page.mouse.up();
    await sleep(200);
    assert.deepEqual([await s.css('#head', 'font-size'), await s.changes()], ['38px', 0], 'set on the page loaded anew');
    await s.slide('font-size', marks[b]);
    await until(async () => (await s.changes()) === 1, 'a size again');
    // The keys: from mark to mark, by one pixel, and to the ends.
    await size.focus();
    const key = async (name, want) => {
      await s.page.keyboard.press(name);
      await until(async () => (await s.css('#head', 'font-size')) === `${want}px` || s.css('#head', 'font-size'), name);
    };
    await key('ArrowRight', marks[b + 1]);
    await key('ArrowLeft', marks[b]);
    await key('Shift+ArrowRight', marks[b] + 1);
    await key('ArrowLeft', marks[b]);
    await key('End', 80);
    await key('Home', marks[0]);
    assert.equal(await s.changes(), 1);
    assert.deepEqual(await s.marks('font-size'), marks, 'the marks moved');
    await s.id('manual-discard').click();
    // Four sides that are not equal: circles, and one drag for all of them.
    await s.frame.locator('#four').click({ position: { x: 100, y: 3 } });
    await s.picked('div');
    const pad = s.ruler('padding');
    await pad.locator('.ruler-dot').first().waitFor();
    assert.equal(await pad.locator('.ruler-dot').count(), 3);
    const [dot, label] = [await pad.locator('.ruler-dot').first().boundingBox(), await pad.locator('.ruler-label').first().boundingBox()];
    assert.ok(dot.y + dot.height <= label.y + 1, `a circle on the sizes ${JSON.stringify([dot, label])}`);
    assert.equal(await pad.getAttribute('aria-valuetext'), 'Mixed: 12, 20, 32');
    assert.equal(await s.size('padding'), 'Mixed');
    assert.equal(await s.size('border-radius'), '50%');
    await s.drag('padding', 24);
    await until(async () => (await s.css('#four', 'padding')) === '24px' || s.css('#four', 'padding'), 'all four sides');
    assert.equal(await s.changes(), 1);
    await s.page.locator('[data-control=InnerSpace]').getByTestId('manual-before').click();
    await until(async () => (await s.css('#four', 'padding')) === '20px 32px 12px 20px' && (await s.changes()) === 0, 'the four sides back');
    await until(async () => (await s.focus()) === 'manual-ruler-padding' || s.focus(), 'the focus on the ruler');
    await s.slide('border-radius', 8);
    await until(async () => (await s.css('#four', 'border-radius')) === '8px', 'corners from 50%');
    await s.id('manual-discard').click();
    // An icon: both its sides.
    await s.frame.locator('#icon').click();
    await s.picked('svg');
    await s.slide('width', 40);
    await until(async () => (await s.css('#icon', 'width')) === '40px' && (await s.css('#icon', 'height')) === '40px', 'both sides');
    await s.id('manual-discard').click();
    // The element keeps its place in the window as its size changes.
    await s.pick('#tall', 'h2');
    const top = () => s.frame.locator('#tall').evaluate((el) => el.getBoundingClientRect().top);
    const at = await top();
    await s.drag('font-size', 80, true);
    await until(async () => (await s.css('#tall', 'font-size')) === '80px', 'larger');
    assert.ok(Math.abs((await top()) - at) <= 1, `the heading moved from ${at} to ${await top()}`);
    await s.page.keyboard.press('Escape');
    await until(async () => (await s.css('#tall', 'font-size')) === '24px', 'small again');
    assert.ok(Math.abs((await top()) - at) <= 1, `back at ${await top()}, not ${at}`);
    await s.page.mouse.up();
    await s.drag('font-size', 80);
    await until(async () => (await s.changes()) === 1, 'chosen');
    assert.ok(Math.abs((await top()) - at) <= 1, `chosen, at ${await top()}, not ${at}`);
    await s.id('manual-save').click();
    await s.has('<h2 id="tall" style="font-size: 80px">');
  },

  /** The colour in use pressed right after a pick in the list of layers, with
   * the pointer never in the page: no change (#724). */
  async calm(s) {
    await s.show(LANDING);
    await s.wide();
    await s.edit();
    await s.view('layers');
    await s.page.locator('[data-testid="manual-layer"]', { hasText: 'Our tea' }).last().click();
    await s.picked('h2');
    await s.all(false);
    await s.swatch('color', 'ink').waitFor();
    await s.swatch('color', 'ink').click();
    await sleep(200);
    assert.equal(await s.changes(), 0, 'the colour in use counts');
    await s.swatch('color', 'sea').click();
    await until(async () => (await s.changes()) === 1, 'another one is a change');
  },

  /** An element that a scroll does not move: its size changed does not scroll
   * the page behind it (#724). Nor a deck with a picture that sticks out. */
  async still(s) {
    const page = LANDING.replace('</style>', '#tall{height:2400px}#buy{position:fixed;left:30px;bottom:24px;font-size:20px;margin:0}#bar{position:sticky;top:0;height:80px;display:flex;align-items:center;background:#fff}#name{font-size:20px;margin:0}</style>')
      .replace('</body>', '<nav id="bar"><p id="name">Tea house and all of its rooms</p></nav><div id="tall"></div><p id="buy">Buy it</p></body>');
    await s.show(page);
    await s.wide();
    await s.edit();
    const y = () => s.frame.locator('body').evaluate(() => Math.round(window.scrollY));
    for (const selector of ['#buy', '#name']) {
      await s.frame.locator('body').evaluate(() => window.scrollTo(0, 900));
      await s.pick(selector, 'p');
      await s.drag('font-size', 60, true);
      await until(async () => parseFloat(await s.css(selector, 'font-size')) > 40, 'larger');
      assert.equal(await y(), 900, `${selector}: the page scrolled in a drag`);
      await s.page.mouse.up();
      await until(async () => (await s.changes()) === 1, 'chosen');
      assert.equal(await y(), 900, `${selector}: the page scrolled`);
      await s.id('manual-discard').click();
      await until(async () => (await s.changes()) === 0, 'discarded');
    }
    const deck = SLIDES.replace('</style>', 'body{overflow:hidden;height:100vh}.slide.active{display:flex;flex-direction:column;justify-content:center}#title{font-size:90px;margin:0}#art{position:absolute;top:60vh;left:20px;width:80px;height:120vh;background:#ccc}</style>')
      .replace('<h2>Part</h2>', '<h2>Part</h2><i id="art"></i>');
    await s.show(deck, 'deck.html');
    await s.pick('#title', 'h1');
    await s.drag('font-size', 40, true);
    await until(async () => parseFloat(await s.css('#title', 'font-size')) < 60, 'smaller');
    assert.equal(await y(), 0, 'the slide moved');
    await s.page.mouse.up();
    await until(async () => (await s.changes()) === 1, 'chosen on the slide');
    assert.equal(await y(), 0, 'the slide moved once it was let go');
  },

  /** The font menu by the keyboard: Enter twice keeps the font; the one in use
   * is no change (#724). */
  async fontkeys(s) {
    await s.show(LANDING.replace('</style>', '#title{font-family:Georgia,serif}</style>'));
    await s.edit();
    for (const [selector, tag] of [['#title', 'h1'], ['.rule', 'p']]) {
      await s.pick(selector, tag);
      const font = s.id('manual-style-font-family');
      const was = await font.getAttribute('data-value');
      for (let i = 0; i < 3; i++) {
        await font.focus();
        await s.page.keyboard.press('Enter');
        await s.page.keyboard.press('Enter');
        await sleep(100);
        if (await s.id('manual-fonts-pop').isVisible()) await s.page.keyboard.press('Escape');
        await s.id('manual-fonts-pop').waitFor({ state: 'detached' });
        assert.equal(await font.getAttribute('data-value'), was, 'another font');
        assert.equal(await s.changes(), 0, 'the font in use counts');
      }
      await font.click();
      await s.page.locator('[data-testid=manual-font][aria-checked=true]').click();
      await s.id('manual-fonts-pop').waitFor({ state: 'detached' });
      assert.equal(await s.changes(), 0, 'the font in use pressed counts');
    }
  },

  /** A menu of the strip does not cover the text that it changes, at 900×600
   * too and wherever the text is (#724). Closed, all is where it was. */
  async clear(s) {
    const texts = Array.from({ length: 9 }, (_, i) => `<h2 id="t${i}">Our tea ${i}</h2>`).join('');
    await s.show(LANDING.replace('</style>', 'h2{margin:0;padding:12px 0}#pin{position:fixed;right:40px;bottom:10px}</style>').replace('</body>', `<section>${texts}</section><p id="pin">Open now</p></body>`));
    await s.edit();
    for (const [width, height] of [[900, 600], [1360, 860]]) {
      await s.page.setViewportSize({ width, height });
      const seen = async (selector) => {
        const frame = await s.id('preview').boundingBox();
        const t = await s.frame.locator(selector).evaluate((el) => {
          const r = document.createRange();
          r.selectNodeContents(el);
          const b = r.getBoundingClientRect();
          return { x: b.x, y: b.y, width: b.width, height: b.height, all: innerWidth };
        });
        const zoom = frame.width / t.all; // a small window shows the page smaller
        return { left: frame.x + t.x * zoom, right: frame.x + (t.x + t.width) * zoom, top: frame.y + t.y * zoom, bottom: frame.y + (t.y + t.height) * zoom };
      };
      for (const selector of ['#title', '#t0', '#t4', '#t8', '#pin']) {
        await s.pick(selector, selector === '#title' ? 'h1' : selector === '#pin' ? 'p' : 'h2');
        for (const [button, menu] of [['manual-style-font-family', 'manual-fonts-pop'], ['manual-more-color', 'manual-colors-pop']]) {
          await s.id(button).waitFor();
          const was = JSON.stringify(await seen(selector));
          await s.id(button).click();
          await s.id(menu).waitFor();
          const apart = async () => {
            const [t, m] = [await seen(selector), await s.id(menu).boundingBox()];
            return t.right <= m.x || t.left >= m.x + m.width || t.bottom <= m.y || JSON.stringify([t, m]);
          };
          await until(async () => (await apart()) === true || apart(), `${width}: ${menu} over ${selector}`);
          const stage = await s.page.locator('.preview-stage').boundingBox();
          assert.ok((await seen(selector)).top >= stage.y, `${width}: ${selector} above the view`);
          await s.page.keyboard.press('Escape');
          await s.id(menu).waitFor({ state: 'detached' });
          await until(async () => JSON.stringify(await seen(selector)) === was, 'where it was');
        }
      }
    }
  },

  /** The handle of a ruler: pressed and let go it changes nothing; the band goes
   * from what the page has now, after a Save too (#724). */
  async handle(s) {
    await s.show(LANDING.replace('</style>', '#title{font-size:46px}</style>'));
    await s.wide();
    await s.edit();
    await s.pick('#title', 'h1');
    const ruler = s.ruler('font-size');
    await ruler.locator('.ruler-mark').first().waitFor();
    const middle = async () => {
      const b = await ruler.locator('.ruler-handle').boundingBox();
      return [b.x + b.width / 2, b.y + b.height / 2];
    };
    for (const off of [-4, -2, 0, 2, 4]) {
      const [x, y] = await middle();
      await s.page.mouse.move(x + off, y);
      await s.page.mouse.down();
      await s.page.mouse.move(x + off + 1, y);
      await sleep(60);
      await s.page.mouse.up();
      await sleep(60);
      assert.deepEqual([await s.css('#title', 'font-size'), await s.changes()], ['46px', 0], `pressed ${off} px from its middle`);
    }
    // With Shift a pixel of the pointer is one of the size.
    const [x, y] = await middle();
    await s.page.mouse.move(x + 3, y);
    await s.page.mouse.down();
    await s.page.keyboard.down('Shift');
    await s.page.mouse.move(x + 10, y, { steps: 3 });
    await s.page.mouse.up();
    await s.page.keyboard.up('Shift');
    await until(async () => (await s.css('#title', 'font-size')) === '53px' || s.css('#title', 'font-size'), 'seven pixels more');
    await s.id('manual-save').click();
    await s.has('font-size: 53px');
    await s.settled();
    await s.slide('font-size', 60);
    // All of it read at once, and until it holds: on CI the band was at the start
    // of the ruler for a moment, and right in the picture taken next.
    await until(async () => {
      const now = await ruler.evaluate((r) => {
        const [track, band] = ['.ruler-track', '.ruler-band'].map((c) => r.querySelector(c)?.getBoundingClientRect());
        const marks = [...r.querySelectorAll('.ruler-mark')].map((m) => Number(m.dataset.value));
        const i = marks.findIndex((m) => m >= 53);
        const want = track.x + track.width * (i - 1 + (53 - marks[i - 1]) / (marks[i] - marks[i - 1])) / (marks.length - 1);
        return { from: band?.x, want, track: track.x, size: r.getAttribute('aria-valuenow'), marks: marks.join() };
      });
      return Math.abs(now.from - now.want) < 2 || JSON.stringify(now);
    }, 'the band to start at 53 px', 5000);
  },

  /** A style sheet later than the app waits: once it is there, the colours and
   * the sizes are those of the page, with nothing left of before (#724). */
  async latecss(s) {
    const css = LANDING.match(/<style>([^]*?)<\/style>/)[1].replace('color:var(--ink)}section', 'color:#223344}section')
      .replace('#hero h1{color:var(--ink)', '#hero h1{font-size:62px;color:#0a5a8a');
    // By a script: one in the HTML holds back what Chromium draws or tells.
    const page = LANDING.replace(/<style>[^]*?<\/style>/, '<style>i{}</style>')
      .replace('</body>', "<script>const l = document.createElement('link'); l.rel = 'stylesheet'; l.href = 'look.css'; document.body.append(l);</script></body>");
    s.write('look.css', css);
    let release;
    const gate = new Promise((r) => { release = r; });
    await s.context.route(/look\.css/, async (route) => {
      await gate;
      await route.fallback();
    });
    await s.edit();
    s.write('index.html', page);
    await s.settled();
    await s.pick('#title', 'h1');
    await until(async () => (await s.colors('color')).includes('#000000') || s.colors('color'), 'the colours with no style sheet');
    await s.ruler('font-size').locator('.ruler-mark').first().waitFor();
    release();
    await until(async () => (await s.css('#title', 'color')) === 'rgb(10, 90, 138)', 'the style sheet');
    await until(async () => (await s.checked('color')) === 'sea' || s.colors('color'), 'its colour chosen');
    assert.ok(!(await s.colors('color')).includes('#000000'), `black stays: ${await s.colors('color')}`);
    await until(async () => (await s.marks('font-size')).includes(62) || s.marks('font-size'), 'the marks of the page');
    assert.equal(await s.size('font-size'), '62 px');
  },

  /** What the strip calls an element and the boxes around it: by their heading,
   * their label or their number, as text; two beside the name at most. */
  async names(s) {
    const page = `<!doctype html><html><head><meta charset="utf-8"><style>
body{font:18px system-ui;margin:0;background:#fff}section{padding:20px 40px}.card{padding:16px;border:1px solid #ccc;margin:8px 0}header,footer,nav{padding:12px}.in{padding:10px;background:#f6f6f6}
</style></head><body>
<header><p id="brand">Tea house</p></header><nav aria-label="Main"><p id="go">Menu</p></nav>
<section id="first"><div class="full"><h1 id="title">Tea &lt;img src=x onerror=&quot;window.top.__bad=1;window.__bad=1&quot;&gt; house</h1><div class="in"><div class="card" id="green"><h3>Green</h3><div class="in"><p id="leaf">Fresh leaf.</p></div></div><div class="card"><h3>Black</h3></div></div></div></section>
<section id="second"><p id="alone">No heading here.</p></section>
<section id="third" data-od-label="Prices"><p id="cost">10 USD</p></section>
<footer><p id="end">Hanoi</p></footer></body></html>`;
    s.write('index.html', page);
    await s.frame.locator('#leaf').waitFor();
    await s.settled();
    await s.wide();
    await s.edit();
    const own = async () => (await s.id('manual-element').innerText()).trim();
    const shown = () => s.id('manual-parent').evaluateAll((l) => l.map((b) => b.title));
    const both = async (selector, tag, name, around) => {
      await s.pick(selector, tag);
      await until(async () => (await own()) === name || own(), name);
      await until(async () => String(await shown()) === String(around) || shown(), `around ${selector}: ${around}`);
    };
    const first = 'Section: Tea <img src=x onerror="window.top.__bad=1;window.__bad=1"> house';
    await both('#leaf', 'p', 'Paragraph', ['Card: Green', first]);
    assert.deepEqual(await s.page.locator('.strip-in').evaluateAll((l) => l.filter((e) => e.offsetWidth).map((e) => `${e.textContent} ${e.nextElementSibling.title}`)), ['in Card: Green', `in ${first}`]);
    assert.equal(await s.page.locator('.edit-strip img').count(), 0, 'the heading came in as HTML');
    assert.equal(await s.page.evaluate(() => window.__bad), undefined);
    await s.id('manual-parents').click();
    // `.full` is as large as the inside of its section, not as the section.
    assert.deepEqual(await s.id('manual-other-parent').evaluateAll((l) => l.filter((b) => b.offsetParent).map((b) => b.textContent)), ['Box', 'Box', 'Box']);
    assert.equal(await s.id('manual-parents').getAttribute('aria-label'), 'Other boxes around it');
    await s.page.keyboard.press('Escape');
    await both('#alone', 'p', 'Paragraph', ['Section 2']);
    await both('#cost', 'p', 'Paragraph', ['Section: Prices']);
    await both('#brand', 'p', 'Paragraph', ['Page header']);
    await both('#go', 'p', 'Paragraph', ['Navigation']);
    await both('#end', 'p', 'Paragraph', ['Page footer']);
    // The box itself: its own name.
    await s.frame.locator('#second').click({ position: { x: 4, y: 4 } });
    await s.picked('section');
    await until(async () => (await own()) === 'Section 2' || own(), 'the section itself');
    assert.equal(await s.id('manual-parent').count(), 0);
    // As large as the element in it: left out, but not one with a name.
    s.write('index.html', page.replace('</style>', '#first,.full{padding:0}</style>'));
    await s.settled();
    await s.pick('#leaf', 'p');
    await until(async () => String(await shown()) === String(['Card: Green', first]) || shown(), 'the section stays');
    await s.id('manual-parents').click();
    assert.equal(await s.id('manual-other-parent').evaluateAll((l) => l.filter((b) => b.offsetParent).length), 2, 'a box as large as its section');
    await s.page.keyboard.press('Escape');
    // A slide by its number.
    s.write('deck.html', SLIDES.replace('<h2>Part</h2>', '<h2 id="part">Part</h2>'));
    await s.open('deck.html');
    await s.frame.locator('#part').waitFor();
    await s.settled();
    await both('#part', 'h2', 'Heading', ['Slide 1']);
  },

  /** The boxes around the element picked: outlined under the pointer, picked by
   * a click or Alt+Up; Alt+Down goes back. Nothing moves, nothing is lost. */
  async parents(s) {
    const inner = '<div class="card" id="green"><h3>Green</h3><p id="leaf">Fresh leaf.</p></div>';
    const style = '.card{padding:16px;border:1px solid #ccc;width:300px}';
    await s.show(LANDING.replace('</style>', `${style}#plain{min-height:1500px}</style>`).replace('</section>\n</body>', `${inner}</section>\n</body>`));
    await s.wide();
    await s.edit();
    await s.frame.locator('body').evaluate(() => window.scrollTo(0, 60));
    await s.pick('#leaf', 'p');
    const y = await s.frame.locator('body').evaluate(() => window.scrollY);
    const outline = () => s.frame.locator('html').evaluate(() => {
      const blue = [...document.querySelectorAll('[data-od-bridge-ui]')].find((e) => /37, 99, 235/.test(e.style.borderColor || e.style.border));
      if (!blue || blue.style.display === 'none') return null;
      const [r, on] = [blue.getBoundingClientRect(), [...document.querySelectorAll('[id]')]];
      return on.find((e) => { const b = e.getBoundingClientRect(); return ['left', 'top', 'width', 'height'].every((k) => Math.abs(b[k] - r[k]) < 1); })?.id ?? 'another';
    });
    const parent = (name) => s.page.getByTestId('manual-parent').and(s.page.locator(`[title="${name}"]`));
    await parent('Section: Our tea').hover();
    await until(async () => (await outline()) === 'plain' || outline(), 'the section outlined');
    await parent('Card: Green').hover();
    await until(async () => (await outline()) === 'green' || outline(), 'the card outlined');
    await s.id('manual-redo').hover({ force: true });
    await until(async () => (await outline()) === null || outline(), 'no outline');
    // Another element with a change that is not saved: it stays.
    await s.slide('font-size', 30);
    await until(async () => (await s.changes()) === 1, 'a change');
    const same = async (tag, name) => {
      await s.picked(tag);
      await until(async () => (await s.id('manual-element').getAttribute('title')) === name || s.id('manual-element').getAttribute('title'), name);
      assert.equal(await s.frame.locator('body').evaluate(() => window.scrollY), y, 'the page scrolled');
      await until(async () => (await outline()) === null || outline(), `an outline left at ${name}`);
      assert.deepEqual([await s.changes(), await s.css('#leaf', 'font-size')], [1, '30px'], 'the change went');
    };
    await parent('Card: Green').click();
    await same('div', 'Card: Green');
    await until(async () => (await s.focus()) === 'tool-panel', 'the focus in the strip');
    await s.page.keyboard.press('Alt+ArrowUp');
    await same('section', 'Section: Our tea');
    await s.page.keyboard.press('Alt+ArrowUp'); // nothing around it
    await s.page.keyboard.press('Alt+ArrowDown');
    await same('div', 'Card: Green');
    await s.page.keyboard.press('Alt+ArrowDown');
    await same('p', 'Paragraph');
    await s.page.keyboard.press('Alt+ArrowDown'); // no way further
    await same('p', 'Paragraph');
    // Twice at once, before the page told of the first.
    await s.page.evaluate(() => {
      for (let i = 0; i < 2; i++) window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', altKey: true, bubbles: true }));
    });
    await same('section', 'Section: Our tea');
    // From a control of the strip: the arrow keys of a group are not meant.
    await s.id('manual-colors-background-color').locator('[tabindex="0"]').focus();
    await s.page.keyboard.press('Alt+ArrowDown');
    await same('div', 'Card: Green');
    // The save writes the change of the element left.
    await s.id('manual-save').click();
    await s.has('<p id="leaf" style="font-size: 30px">');
    await s.settled();
    // A deck, with the keys pressed in the page: it stays on its slide.
    const deck = SLIDES.replace('</style>', `${style}</style>`).replace('<h2>Part</h2>', inner)
      .replace('</body>', '<script>window.__keys=[];const go=(d)=>{const l=[...document.querySelectorAll(".slide")];const i=l.findIndex((x)=>x.classList.contains("active"));l[i].classList.remove("active");l[Math.max(0,Math.min(l.length-1,i+d))].classList.add("active")};for(const t of ["keydown","keyup"])addEventListener(t,(e)=>{window.__keys.push(e.key);if(t==="keydown"&&e.key==="ArrowDown")go(1);if(t==="keydown"&&e.key==="ArrowUp")go(-1)},true)</script></body>');
    await s.show(deck, 'deck.html');
    await s.pick('#leaf', 'p');
    await until(async () => (await s.id('manual-parent').count()) === 2, 'its boxes');
    for (const [key, tag] of [['ArrowUp', 'div'], ['ArrowUp', 'section'], ['ArrowDown', 'div'], ['ArrowDown', 'p']]) {
      await s.page.keyboard.press(`Alt+${key}`);
      await s.picked(tag);
      assert.equal(await s.frame.locator('.slide.active').getAttribute('id'), 'one', `Alt+${key} moved the deck`);
    }
    assert.ok(!(await s.frame.locator('body').evaluate(() => window.__keys)).some((k) => /Arrow/.test(k)), 'the deck saw the keys');
  },

  /** The menu of the other boxes, by a mouse: a press on one picks it. WebKit
   * on a Mac gives a button no focus then, and the menu closed under it. */
  async parentmenu(s) {
    const inner = '<div class="card" id="green"><div class="in" id="in"><h3>Green</h3><p id="leaf">Fresh leaf.</p></div></div>';
    await s.show(LANDING.replace('</style>', '.card{padding:16px;border:1px solid #ccc;width:300px}.in{padding:9px}</style>').replace('</section>\n</body>', `${inner}</section>\n</body>`));
    await s.edit();
    for (const [width, height, files] of [[900, 600, true], [900, 600, false], [1360, 860, false]]) {
      const at = `${width}x${height}${files ? ' beside the files' : ''}`;
      await s.page.setViewportSize({ width, height });
      if (!files) await s.wide();
      await s.pick('#leaf', 'p');
      await s.id('manual-parents').waitFor();
      if (files) {
        // The button lies on the word there: it is read under the pointer too.
        await s.id('manual-parents').hover();
        const over = await s.page.locator('.strip-kind .strip-word').evaluate((e) => {
          const [kind, button] = [getComputedStyle(e.closest('.strip-kind')), e.closest('.strip-name').querySelector('.strip-parents')];
          return [kind.zIndex, getComputedStyle(button).zIndex, kind.pointerEvents];
        });
        assert.deepEqual(over, ['1', 'auto', 'none'], `${at}: the word is under the button`);
        await s.page.screenshot({ path: `${OUT}edit-parents-hover-${s.page.context().browser().browserType().name()}.png` });
      }
      await s.id('manual-parents').click();
      const item = s.page.locator('[data-testid="manual-other-parent"]:visible').last();
      const [selector, b] = [await item.getAttribute('data-selector'), await item.boundingBox()];
      await s.page.mouse.move(b.x + 20, b.y + b.height / 2, { steps: 3 });
      await s.page.mouse.down();
      await sleep(90);
      await s.page.mouse.up();
      await until(async () => (await s.id('manual-element').getAttribute('data-selector')) === selector || s.id('manual-element').getAttribute('data-selector'), `${at}: ${selector} picked`);
      assert.equal(await s.id('manual-parents-menu').count(), 0, `${at}: the menu stays`);
    }
    // By the keyboard, where the first entries of the menu are hidden.
    await s.pick('#leaf', 'p');
    await s.id('manual-parents').focus();
    await s.page.keyboard.press('Enter');
    const items = s.page.locator('[data-testid="manual-other-parent"]:visible');
    await until(() => items.first().evaluate((e) => e === document.activeElement || document.activeElement.dataset.testid), 'the focus on the first entry');
    const to = await items.nth(1 % (await items.count())).getAttribute('data-selector');
    await s.page.keyboard.press('ArrowDown');
    await s.page.keyboard.press('Enter');
    await until(async () => (await s.id('manual-element').getAttribute('data-selector')) === to || s.id('manual-element').getAttribute('data-selector'), `${to} picked by the keyboard`);
  },

  /** The tasks of #696 in as many clicks as it says, with nothing typed or
   * scrolled: a page and a deck. */
  async clicks(s) {
    const card = '<div class="card" id="tea"><h3>Green</h3></div><div class="card"><h3>Black</h3></div>';
    const landing = LANDING.replace('</style>', '.card{width:200px;padding:12px;border-radius:4px;background:#f4ead8}</style>').replace('</section>\n</body>', `${card}</section>\n</body>`);
    const deck = SLIDES.replace('</style>', '.card{width:400px;padding:12px;border-radius:4px;background:#ffffff}p{font-size:30px}</style>').replace('<h2>Part</h2>', `<h2>Part</h2><p class="rule">Fresh leaf.</p>${card}`);
    for (const [name, page, colour, back] of [['index.html', landing, 'sea', 'gold'], ['deck.html', deck, '#268bd2', '#268bd2']]) {
      await s.show(page, name);
      if (name === 'index.html') { await s.wide(); await s.edit(); }
      let clicks = 0;
      const press = async (x, y) => {
        const view = s.page.viewportSize();
        assert.ok(x > 0 && y > 0 && x < view.width && y < view.height, 'out of view');
        clicks += 1;
        await s.page.mouse.click(x, y);
      };
      const on = async (l) => { const b = await l.boundingBox(); await press(b.x + b.width / 2, b.y + b.height / 2); };
      const element = async (selector, tag, at) => {
        clicks += 1;
        await s.frame.locator(selector).click(at);
        await s.picked(tag);
      };
      const mark = async (prop, which) => {
        await s.ruler(prop).locator('.ruler-mark').first().waitFor();
        const m = s.ruler(prop).locator('.ruler-mark').nth(which);
        const px = await m.getAttribute('data-value');
        await on(m);
        return px;
      };
      const saved = async (want, needle) => {
        await until(async () => (await s.changes()) > 0, 'a change');
        await on(s.id('manual-save'));
        await s.has(needle, name);
        assert.equal(clicks, want, needle);
        clicks = 0;
        await s.settled();
      };
      await element('#title', 'h1');
      await s.swatch('color', colour).waitFor();
      await on(s.swatch('color', colour));
      await saved(3, 'id="title" style="color: ');
      await element('.rule', 'p');
      const px = await mark('font-size', (await s.marks('font-size')).length - 2);
      assert.ok(Number(px) > 30, px);
      await saved(3, `class="rule" style="font-size: ${px}px"`);
      const section = name === 'index.html' ? '#plain' : '#one';
      await element(section, 'section', { position: { x: 6, y: 6 } });
      await s.swatch('background-color', back).waitFor();
      await on(s.swatch('background-color', back));
      await saved(3, 'background-color: ');
      await element('#tea', 'div', { position: { x: 90, y: 2 } }); // a slide is drawn smaller
      const pad = await mark('padding', 4);
      const round = await mark('border-radius', 3);
      await saved(4, `id="tea" style="border-radius: ${round}px; padding: ${pad}px"`);
    }
  },

  /** Another picture in three clicks, on a landing page and a deck: no typing,
   * no scroll, no dialog. It is the one that shows, in the preview and after
   * Save, whatever else the page names for that place. */
  async pictures(s) {
    s.addPictures('logo.png', 'assets/ảnh trà 1.png', 'mug.png');
    const img = '<picture><source srcset="big.webp" sizes="100vw"><img id="pic" src="logo.png" srcset="logo.png 1x, big.png 2x" sizes="100vw" alt="Logo" width="90" height="60"></picture><p id="after">After it.</p>';
    const landing = LANDING.replace('</section>\n</body>', `${img}</section>\n</body>`);
    const deck = SLIDES.replace('<h2>Part</h2>', img);
    await s.wide();
    await s.edit();
    const now = () => s.frame.locator('#pic').evaluate((e) => ({ src: e.getAttribute('src'), shows: decodeURIComponent(new URL(e.currentSrc).pathname.split('/').pop()), width: e.naturalWidth, others: document.querySelectorAll('[srcset]').length }));
    for (const [name, page, path, url] of [
      ['index.html', landing, 'assets/ảnh trà 1.png', `assets/${encodeURIComponent('ảnh trà 1.png')}`],
      ['deck.html', deck, 'mug.png', 'mug.png'],
    ]) {
      await s.show(page, name);
      await s.wide();
      const strip = () => s.id('manual-edit-panel').evaluate((e) => e.getBoundingClientRect().height);
      const place = () => s.frame.locator('#pic').evaluate((e) => e.getBoundingClientRect().top);
      await s.frame.locator('#pic').click(); // 1
      await s.picked('img');
      await s.picture('logo.png').and(s.page.locator('[aria-checked="true"]')).waitFor();
      const [high, top, before, wrote] = [await strip(), await place(), s.file(name), s.writes.length];
      const button = await s.picture(path).boundingBox();
      const row = await s.id('manual-pictures').boundingBox();
      assert.ok(button.x + button.width <= row.x + row.width, `${path} is out of the row`);
      // The pointer rests on it: it shows, and is no change.
      await s.picture(path).hover();
      await until(async () => (await now()).src === url || now(), 'the preview');
      await until(async () => (await now()).width === 1 || now(), 'the picture shows');
      assert.deepEqual(await now(), { src: url, shows: path.split('/').pop(), width: 1, others: 0 }, 'another one of the page shows');
      assert.deepEqual([await strip(), await place(), await s.changes(), s.writes.length], [high, top, 0, wrote], 'a preview changed something');
      await s.id('tool-close').hover();
      await until(async () => (await now()).others === 2 || now(), 'the page back');
      assert.equal((await now()).src, 'logo.png');
      await s.picture(path).click(); // 2
      await until(async () => (await s.changes()) === 1 || s.changes(), 'one change');
      await s.id('tool-close').hover();
      await sleep(150);
      assert.equal((await now()).src, url, 'the one chosen went with the preview');
      assert.equal(s.file(name), before, 'written before Save');
      await s.id('manual-save').click(); // 3
      const want = page.replace('<source srcset="big.webp" sizes="100vw">', '<source>')
        .replace('src="logo.png" srcset="logo.png 1x, big.png 2x" sizes="100vw"', `src="${url}"`);
      await until(async () => s.file(name) === want || s.file(name), 'the source');
      assert.equal((await now()).src, url, 'the old one shows until the page loads again');
      await s.settled();
      await until(async () => (await now()).width === 1 || now(), 'it shows after Save');
      assert.equal((await now()).shows, path.split('/').pop());
      // Undo gives all of it back.
      await s.id('manual-undo').click();
      await until(async () => s.file(name) === page || s.file(name), 'the source of before');
      await s.settled();
      await until(async () => (await now()).others === 2 || now(), 'the page of before');
      assert.equal((await now()).src, 'logo.png');
    }
  },

  /** Another picture, then the one of the page again: no change, however the
   * source writes its name, and its `srcset` stays. */
  async pictureagain(s) {
    s.addPictures('ảnh trà.png', 'logo.png', 'mug.png');
    await s.show(LANDING);
    await s.wide();
    await s.edit();
    let n = 0;
    for (const [src, path] of [['ảnh trà.png', 'ảnh trà.png'], ['./logo.png', 'logo.png'], ['logo.png?v=1', 'logo.png'], ['logo.png', 'logo.png']]) {
      const img = `<picture><source srcset="big.webp"><img id="pic" src="${src}" srcset="${encodeURI(src)} 1x, big.png 2x" alt="Tea" width="90" height="60"></picture>`;
      await s.show(LANDING.replace('Tea house', `Tea house ${n += 1}`).replace('</section>\n</body>', `${img}</section>\n</body>`));
      const [before, wrote] = [s.file(), s.writes.length];
      await s.pick('#pic', 'img');
      const now = () => s.frame.locator('#pic').evaluate((e) => `${e.getAttribute('src')} ${document.querySelectorAll('[srcset]').length}`);
      const own = s.picture(path);
      await own.and(s.page.locator('[aria-checked="true"]')).waitFor();
      await s.picture('mug.png').click();
      await until(async () => (await s.changes()) === 1 || s.changes(), `${src}: one change`);
      await until(async () => (await now()) === 'mug.png 0' || now(), `${src}: the other one`);
      // Under the pointer it shows as the page has it.
      await own.hover();
      await until(async () => (await now()) === `${src} 2` || now(), `${src}: the preview of its own`);
      await s.id('tool-close').hover();
      await until(async () => (await now()) === 'mug.png 0' || now(), `${src}: the other one again`);
      await own.click();
      await until(async () => (await s.changes()) === 0 || s.changes(), `${src}: no change`);
      await until(async () => (await now()) === `${src} 2` || now(), `${src}: its own again`);
      assert.ok(await s.id('manual-save').isDisabled(), `${src}: Save`);
      // A change beside it writes that one alone.
      await s.id('manual-alt').fill('Green tea');
      await until(async () => (await s.changes()) === 1 || s.changes(), `${src}: the description`);
      await s.id('manual-save').click();
      await until(async () => s.file() === before.replace('alt="Tea"', 'alt="Green tea"') || s.file(), `${src}: the source`);
      assert.equal(s.writes.length, wrote + 1);
      await s.settled();
    }
  },

  /** By the keyboard, and what puts a picture not chosen, or not saved, away:
   * it never stays on another element, in another file or after Edit. */
  async pictureleft(s) {
    s.addPictures('logo.png', 'mug.png', 'cup.png');
    const page = (h = 'Tea house') => LANDING.replace('Tea house', h).replace('</section>\n</body>', '<img id="pic" src="logo.png" alt="Logo" width="90" height="60"><img id="two" src="cup.png" alt="Cup" width="90" height="60"></section>\n</body>');
    await s.show(page());
    await s.wide();
    await s.edit();
    const srcs = () => s.frame.locator('#pic').evaluate(() => [...document.querySelectorAll('img')].map((e) => e.getAttribute('src')).join());
    const shows = (want, why) => until(async () => (await srcs()) === want || srcs(), why);
    await s.pick('#pic', 'img');
    await s.picture('logo.png').and(s.page.locator('[aria-checked="true"]')).focus();
    await s.page.keyboard.press('ArrowRight');
    await shows('mug.png,cup.png', 'the arrow keys show it');
    assert.equal(await s.changes(), 0);
    await s.page.keyboard.press('Escape');
    await shows('logo.png,cup.png', 'Esc puts it back');
    await s.picked('img');
    // The focus is on the one in use again.
    await s.page.keyboard.press('ArrowRight');
    await shows('mug.png,cup.png', 'the arrow keys again');
    await s.page.keyboard.press('ArrowRight');
    await shows('cup.png,cup.png', 'the next one');
    await s.page.keyboard.press('Enter');
    await until(async () => (await s.changes()) === 1 || s.changes(), 'Enter chooses');
    // Another element: the first keeps its change, a preview goes on its own.
    await s.pick('#two', 'img');
    await shows('cup.png,cup.png', 'the one chosen stays');
    await s.picture('mug.png').hover();
    await shows('cup.png,mug.png', 'a preview on the second');
    await s.pick('#title', 'h1');
    await shows('cup.png,cup.png', 'no preview left on it');
    // An agent writes the page while one shows: the change stays, no preview.
    await s.pick('#two', 'img');
    await s.picture('mug.png').hover();
    await shows('cup.png,mug.png', 'a preview again');
    s.write('index.html', page('Tea garden'));
    await s.frame.locator('h1', { hasText: 'Tea garden' }).waitFor();
    await s.settled();
    await shows('cup.png,cup.png', 'the change over an agent\'s write');
    assert.equal(await s.changes(), 1);
    // Another file and back; edit mode off and on.
    await s.pick('#two', 'img');
    await s.picture('mug.png').hover();
    await shows('cup.png,mug.png', 'one more preview');
    await s.open('other.html');
    await s.frame.locator('#pic').waitFor({ state: 'detached' });
    await s.open('index.html');
    await s.wide();
    await shows('cup.png,cup.png', 'back in the file');
    await s.settled();
    await s.id('tool-close').click();
    await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    await shows('logo.png,cup.png', 'out of Edit the page shows what it has');
    assert.ok(s.file().includes('src="logo.png"'), 'written');
    await s.edit();
    await shows('cup.png,cup.png', 'the change is still there');
    await s.pick('#title', 'h1');
    await s.id('manual-save').click();
    await s.has('<img id="pic" src="cup.png"');
    await s.settled();
    // Discard puts the page back.
    await s.pick('#pic', 'img');
    await s.picture('mug.png').click();
    await shows('mug.png,cup.png', 'chosen');
    await s.id('manual-discard').click();
    await shows('cup.png,cup.png', 'Discard');
    assert.equal(await s.changes(), 0);
    // "before" of the control, and the one in use pressed: no change.
    await s.picture('mug.png').click();
    await shows('mug.png,cup.png', 'chosen again');
    await s.page.locator('[data-control="Picture"]').getByTestId('manual-before').click();
    await shows('cup.png,cup.png', 'before');
    await s.picture('cup.png').click();
    await sleep(200);
    assert.equal(await s.changes(), 0, 'the one in use counts');
    assert.equal(await srcs(), 'cup.png,cup.png');
    // A Mac may write the letters of a file name otherwise than the page.
    const name = 'ảnh trà.png';
    s.addPictures(name.normalize('NFD'));
    await s.show(page('Tea shop').replace('src="logo.png"', `src="${name.normalize('NFC')}"`));
    await s.pick('#pic', 'img');
    await s.picture(name.normalize('NFD')).and(s.page.locator('[aria-checked="true"]')).waitFor();
  },

  /** A picture chosen for a card and not saved, and an agent that writes
   * another card before it: the page shows it on no other card. Then one
   * whose element is still told, after a script drew the page again. */
  async picturemoved(s) {
    s.addPictures('cup.png', 'mug.png');
    const card = (n) => `<div class="card"><p>Tea ${n}</p><picture><source srcset="big${n}.webp"><img src="cup.png" alt="Cup" width="90" height="40"></picture></div>`;
    const page = (list, after = '') => `<!doctype html><html><head><style>.card{padding:6px}</style></head><body><h1 id="title">Cards ${list.join('')}</h1><main>${list.map(card).join('')}</main>${after}</body></html>`;
    await s.show(page([1, 2, 3]));
    await s.wide();
    await s.edit();
    const seen = () => s.frame.locator('main').evaluate((m) => [...m.children].map((c) => `${c.querySelector('p').textContent.at(-1)}:${c.querySelector('img').getAttribute('src')}:${c.querySelector('source').hasAttribute('srcset')}`).join());
    const shows = (want, why) => until(async () => (await seen()) === want || seen(), why);
    await s.pick('main > :nth-child(2) img', 'img');
    await s.picture('mug.png').click();
    await shows('1:cup.png:true,2:mug.png:false,3:cup.png:true', 'on the second card');
    await s.pick('#title', 'h1');
    // Not next to it: the text of the page changed, and it is still that card.
    s.write('index.html', page([1, 2, 3], '<p>Hanoi</p>'));
    await s.frame.locator('p', { hasText: 'Hanoi' }).waitFor();
    await s.settled();
    await shows('1:cup.png:true,2:mug.png:false,3:cup.png:true', 'on it over a change below it');
    // Two before it and one after: its place is another card's.
    s.write('index.html', page([4, 1, 2, 3, 5], '<p>Hue</p>'));
    await s.frame.locator('p', { hasText: 'Hue' }).waitFor();
    await s.settled();
    await sleep(300);
    await shows('4:cup.png:true,1:cup.png:true,2:cup.png:true,3:cup.png:true,5:cup.png:true', 'on none');
    assert.equal(await s.changes(), 1, 'the change is not lost with no word of it');
    assert.ok(!s.file().includes('mug.png'));
    // While a script draws the cards again, one shown on a card is no other's.
    await s.show(page([6, 7], '<script>window.draw=()=>{const m=document.querySelector("main");m.innerHTML=m.innerHTML};draw()</script>').replace(/(Tea 7.*?alt="Cup)"/, '$1 7"'));
    if (await s.changes()) await s.id('manual-discard').click();
    await s.pick('main > :nth-child(2) img', 'img');
    await s.picture('mug.png').hover();
    await shows('6:cup.png:true,7:mug.png:false', 'a preview on a card a script drew');
    await s.id('tool-close').hover();
    await shows('6:cup.png:true,7:cup.png:true', 'and back');
    await s.picture('mug.png').click();
    // The picture is the app's, not the script's: it is still that element.
    await s.pick('#title', 'h1');
    await s.pick('main > :nth-child(2) img', 'img');
    await s.id('manual-pictures').waitFor();
    assert.equal(await s.changes(), 1);
    await s.id('manual-save').click();
    await s.has('<p>Tea 7</p><picture><source><img src="mug.png" alt="Cup 7"');
    assert.ok(s.file().includes('<source srcset="big6.webp"><img src="cup.png"'), 'the first card');
  },

  /** No picture, one, and 200 with names of all kinds, for a page in a folder:
   * all can be had, and those out of view are not loaded. */
  async picturelist(s) {
    const page = (src = 'none.png') => LANDING.replace('</section>\n</body>', `<img id="pic" src="${src}" alt="Logo" width="90" height="60"></section>\n</body>`);
    await s.show(page());
    await s.wide();
    await s.edit();
    await s.pick('#pic', 'img');
    await s.id('manual-upload').waitFor();
    assert.equal(await s.id('manual-picture').count(), 0);
    const starts = await s.page.locator('[data-control="Picture"]').evaluate((c) => [c.querySelector('[data-testid="manual-upload"]'), c.querySelector('.strip-control-name')].map((e) => Math.round(e.getBoundingClientRect().left)));
    assert.equal(starts[0], starts[1], 'with no picture, "Other" is not at the start');
    s.addPictures('assets/ấm trà số 1 (đen) 50%.png');
    await s.id('manual-picture').waitFor();
    assert.equal(await s.id('manual-picture').getAttribute('tabindex'), '0', 'Tab goes past it');
    assert.equal(await s.id('manual-picture').getAttribute('aria-label'), 'ấm trà số 1 (đen) 50%.png');
    // In a folder: the way to the picture is from the page.
    const asked = new Set();
    s.page.on('request', (r) => { if (/\/pic\/n\d+\.png/.test(r.url())) asked.add(r.url()); });
    s.addPictures(...Array.from({ length: 198 }, (_, i) => `pic/n${i}.png`));
    s.addPictures('pages/y.png'); // its folder too
    s.write('pages/x.html', page('../pic/n120.png?v=1').replace('Tea house', 'In a folder'));
    await s.id('show-files').click();
    await s.page.locator('[data-testid="folder-row"][data-path="pages"]').click();
    await s.open('pages/x.html');
    await s.frame.locator('h1', { hasText: 'In a folder' }).waitFor();
    await s.settled();
    await s.wide();
    await s.pick('#pic', 'img');
    await until(async () => (await s.id('manual-picture').count()) === 200 || s.id('manual-picture').count(), 'all of them');
    assert.equal(await s.id('manual-picture').first().getAttribute('data-path'), 'pic/n120.png', 'the one in use is not the first');
    await until(async () => (await s.id('manual-picture').first().locator('img').evaluate((e) => e.naturalWidth)) === 1, 'the first is drawn');
    await sleep(400);
    assert.ok(asked.size < 40, `${asked.size} pictures loaded`);
    // The keys reach those out of view too, and one uploaded comes into view.
    await s.id('manual-picture').first().focus();
    await s.page.keyboard.press('End');
    await until(async () => (await s.id('manual-picture').last().locator('img').evaluate((e) => e.naturalWidth).catch(() => 0)) === 1, 'the last is drawn');
    await s.page.keyboard.press('Escape');
    await s.id('manual-image-input').setInputFiles({ name: 'mark.svg', mimeType: 'image/svg+xml', buffer: Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>') });
    await s.has('mark.svg"', 'pages/x.html');
    const own = s.picture('assets/mark.svg').and(s.page.locator('[aria-checked="true"]'));
    await own.waitFor();
    await until(async () => {
      const [at, row] = [await own.boundingBox(), await s.id('manual-pictures').boundingBox()];
      return (at.x >= row.x - 1 && at.x < row.x + row.width - 8) || JSON.stringify([at, row]);
    }, 'the one uploaded in view');
    await s.settled();
    const last = s.picture('assets/ấm trà số 1 (đen) 50%.png');
    await last.click();
    const url = `../assets/${encodeURIComponent('ấm trà số 1 (đen) 50%.png').replaceAll('(', '%28').replaceAll(')', '%29')}`;
    await until(async () => (await s.frame.locator('#pic').evaluate((e) => `${e.getAttribute('src')} ${e.naturalWidth}`)) === `${url} 1` || s.frame.locator('#pic').getAttribute('src'), 'it shows');
    await s.id('manual-save').click();
    await s.has(`src="${url}"`, 'pages/x.html');
    await s.settled();
    await until(async () => (await s.frame.locator('#pic').evaluate((e) => e.naturalWidth)) === 1, 'it shows after Save');
  },

  /** The variables are in a file, late: the colour in use is there meanwhile,
   * and the answer is for the element picked now. */
  async colourfile(s) {
    const css = LANDING.match(/<style>([^]*?)<\/style>/)[1].replace('#hero{', '#hero{--sea:#aa0000;');
    const page = LANDING.replace(/<style>[^]*?<\/style>/, '<link rel="stylesheet" href="look.css"><style>i{}</style>');
    s.write('look.css', css);
    let gate = new Promise(() => {});
    let release = () => {};
    let fail = false;
    let read = 0;
    let own; // holds the file for the page itself
    // The bridge's own read of the file: the one with CORS.
    await s.context.route(/look\.css/, async (route) => {
      if (!('origin' in route.request().headers())) {
        await own;
        return route.fallback();
      }
      read += 1;
      if (fail) return route.abort();
      await gate;
      return route.fallback();
    });
    gate = new Promise((r) => { release = r; });
    await s.show(page);
    await s.edit();
    await s.pick('#title', 'h1');
    await until(async () => (await s.checked('color')) === '#101820' || s.colors('color'), 'the colour in use, before the file');
    await until(async () => read > 0, 'the file asked for');
    // It would move away from under a press when the others come.
    assert.equal(await s.id('manual-more-color').isVisible(), false, '"+" before the colours');
    // The other section has another value for --sea.
    await s.pick('#part', 'h2');
    release();
    await s.swatch('color', 'sea').waitFor();
    const paint = (name) => s.swatch('color', name).locator('.strip-paint').evaluate((e) => getComputedStyle(e).backgroundColor);
    assert.equal(await paint('sea'), 'rgb(10, 90, 138)', 'the value of the element picked before');
    await s.pick('#title', 'h1');
    await until(async () => (await paint('sea')) === 'rgb(170, 0, 0)' || paint('sea'), 'its own value in the first section');
    await s.swatch('color', 'sea').click();
    await s.id('manual-save').click();
    await s.has('<h1 id="title" style="color: var(--sea)">');
    await s.settled();
    // Later than the app waits: the colours painted, then their names.
    gate = new Promise((r) => { release = r; });
    await s.show(page.replace('Tea house', 'Tea shop'));
    await s.pick('#title', 'h1');
    await until(async () => (await s.colors('color')).includes('#c08a1e') || s.colors('color'), 'the colours painted');
    const painted = await s.colors('color');
    release();
    await s.swatch('color', 'gold').waitFor();
    assert.equal((await s.colors('color')).indexOf('gold'), painted.indexOf('#c08a1e'), 'gold moved');
    // The file comes to the page itself after the app asked: what the page
    // painted without it is no answer, for the colours nor for the ruler.
    const [names, marks] = [await s.colors('color'), await s.marks('font-size')];
    let came = () => {};
    own = new Promise((r) => { came = r; });
    const asked = s.page.waitForRequest((q) => /look\.css/.test(q.url()));
    s.write('index.html', page.replace('Tea house', 'Tea garden'));
    await asked;
    await s.frame.locator('h1', { hasText: 'Tea garden' }).waitFor({ state: 'attached' });
    await sleep(300);
    came();
    own = null;
    await s.settled();
    await s.pick('#title', 'h1');
    await until(async () => String(await s.colors('color')) === String(names) || s.colors('color'), 'the names again');
    assert.deepEqual(await s.marks('font-size'), marks, 'the marks of a page with no style');
    // No answer at all: the colours painted.
    fail = true;
    await s.show(page.replace('Tea house', 'Tea room'));
    await s.pick('#title', 'h1');
    await until(async () => (await s.colors('color')).includes('#aa0000') || s.colors('color'), 'the colours in use');
    assert.equal(await s.checked('color'), '#101820');
  },

  /** "before": one control goes back, Save counts one less, whatever came
   * between. */
  async before(s) {
    const page = LANDING.replace('</style>', '#part{color:rgb(1 2 3 / .5)}.rule{background:currentColor}#hard{color:#eee;background:#fff}</style>')
      .replace('</section>\n</body>', '<p id="hard">Pale words</p></section>\n</body>');
    await s.show(page);
    await s.edit();
    const before = (control) => s.page.locator(`[data-control="${control}"]`).getByTestId('manual-before');
    await s.pick('#cta', 'a');
    await s.swatch('color', 'gold').click();
    await s.id('manual-href').fill('other.html');
    await s.id('manual-href').press('Tab');
    await until(async () => (await s.changes()) === 2 || s.changes(), 'two changes');
    await before('Opens').click();
    await until(async () => (await s.changes()) === 1 || s.changes(), 'the address back');
    assert.equal(await s.id('manual-href').inputValue(), 'buy.html');
    await s.style('letter-spacing', '2px');
    await until(async () => (await s.changes()) === 2, 'two again');
    // By the keyboard: the focus stays at the control.
    await before('TextColor').focus();
    await s.page.keyboard.press('Enter');
    await until(async () => (await s.changes()) === 1, 'the colour back');
    await until(async () => s.page.evaluate(() => document.activeElement.getAttribute('aria-checked') === 'true' && !!document.activeElement.closest('[data-control=TextColor]')), 'the focus on its colour');
    await until(async () => (await s.css('#cta', 'color')) === 'rgb(255, 255, 255)', 'the colour back on the page');
    await s.id('manual-save').click();
    await s.has('href="buy.html" style="letter-spacing: 2px"');
    await s.settled();
    // A size: what it was, in its words.
    await s.pick('#title', 'h1');
    await s.style('font-size', '44px');
    await until(async () => (await before('TextSize').innerText()) === '36', 'the size before');
    await s.style('font-size', '50px');
    await until(async () => (await s.css('#title', 'font-size')) === '50px', 'changed again');
    await sleep(100); // its answer
    assert.equal(await before('TextSize').innerText(), '36', 'the first size, not the last');
    await s.swatch('color', 'sea').click();
    // The AI writes the page: the page of now is what it goes back to.
    s.write('index.html', s.file().replace('#hero h1{color:var(--ink)}', '#hero h1{color:var(--gold)}').replace('Words of it.', 'Other words.'));
    await s.frame.locator('p', { hasText: 'Other words.' }).waitFor();
    await s.settled();
    await until(async () => (await s.css('#title', 'color')) === 'rgb(10, 90, 138)', 'still tried');
    await before('TextColor').click();
    await until(async () => (await s.css('#title', 'color')) === 'rgb(192, 138, 30)' || s.css('#title', 'color'), 'back to what the AI wrote');
    assert.equal(await s.changes(), 1);
    // Another file and back: it still knows.
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.open('index.html');
    await s.frame.locator('#title').waitFor();
    await s.settled();
    await s.pick('#title', 'h1');
    await until(async () => (await s.css('#title', 'font-size')) === '50px', 'the size still tried');
    await before('TextSize').click();
    await until(async () => (await s.css('#title', 'font-size')) === '36px' && (await s.changes()) === 0, 'the size back');
    // A colour that the page is seen through, and one of another property.
    await s.pick('#part', 'h2');
    await until(async () => (await s.checked('color')) === '#01020380' || s.checked('color'), 'a colour with alpha');
    await s.swatch('color', 'sea').click();
    await s.page.evaluate(() => {
      const held = [];
      const raf = window.requestAnimationFrame;
      window.requestAnimationFrame = (f) => held.push(f);
      window.lateFrame = () => { window.requestAnimationFrame = raf; held.forEach((f) => f(performance.now())); };
    });
    await before('TextColor').click();
    await until(async () => (await s.css('#part', 'color')) === 'rgba(1, 2, 3, 0.5)', 'its alpha back');
    // Arrows go through the colours, and Enter chooses. On a slow computer the
    // frame in which the app gives the focus back comes between the two keys.
    await s.swatch('color', '#01020380').focus();
    const names = await s.colors('color');
    await s.page.keyboard.press('ArrowRight');
    const next = names[(names.indexOf('#01020380') + 1) % names.length];
    assert.equal(await s.checked('color'), '#01020380', 'an arrow key chose');
    await s.page.evaluate(() => window.lateFrame());
    await s.page.keyboard.press('Enter');
    await until(async () => (await s.checked('color')) === next || s.checked('color'), 'the next colour');
    await before('TextColor').click();
    await until(async () => (await s.changes()) === 0, 'and back');
    // Hard to read, until it is not.
    await s.pick('#hard', 'p');
    await s.id('manual-hard-to-read').waitFor();
    await s.swatch('color', 'ink').click();
    await s.id('manual-hard-to-read').waitFor({ state: 'detached' });
    // The nearest of the page's colours is its swatch: they look the same.
    await s.pick('.rule', 'p');
    await until(async () => (await s.checked('color')) === 'ink' || s.checked('color'), 'the colour of .rule');
    // A background: the texts on it, but not one with its own.
    await s.frame.locator('#plain').click({ position: { x: 6, y: 6 } });
    await s.picked('section');
    await s.swatch('background-color', 'sand').waitFor();
    assert.equal(await s.id('manual-hard-to-read').count(), 0, 'the texts are readable');
    await s.swatch('background-color', 'ink').click();
    await s.page.locator('[data-control=Background]').getByTestId('manual-hard-to-read').waitFor();
    await before('Background').click();
    await s.id('manual-hard-to-read').waitFor({ state: 'detached' });
    // A colour that follows the text.
    await s.pick('#cta', 'a');
    await (await s.code('background-color')).fill('currentColor');
    await s.page.keyboard.press('Enter');
    await until(async () => (await s.css('#cta', 'background-color')) === 'rgb(255, 255, 255)', 'the colour of its text');
    await s.id('manual-hard-to-read').waitFor();
    await until(async () => (await s.checked('background-color')) === '#ffffff' || s.checked('background-color'), 'its swatch');
    await before('Background').click();
    await until(async () => (await s.css('#cta', 'background-color')) === 'rgb(10, 90, 138)', 'the background back');
    await s.id('manual-hard-to-read').waitFor({ state: 'detached' });
    assert.equal(await s.changes(), 1, 'the pale words');
  },

  /** The project's design system names the colours, and adds its own; a page
   * that asks for a picture behind it does not make the app load it. */
  async designcolours(s) {
    const id = 'airbnb';
    const kit = await (await fetch(`${BASE}/api/design-systems/${id}/kit`)).json();
    const named = kit.palette.find((c) => c.name !== c.hex);
    assert.ok(named, 'a colour with a name');
    const name = `${named.name}, ${kit.summary.title}`;
    await s.show(OLD.replaceAll('#0a5a8a', named.hex).replace('</style>', '#plain{background:#fff url("behind.png")}</style>'));
    await s.wide();
    const asked = [];
    s.page.on('request', (r) => { if (r.url().includes('behind.png') && r.frame() === s.page.mainFrame()) asked.push(r.url()); });
    await s.edit();
    await s.pick('#part', 'h2');
    await s.swatch('color', named.hex.toLowerCase()).click();
    assert.equal(await s.id('manual-color-name').count(), 0, 'a name with no design system');
    await s.id('composer-design-system').selectOption(id);
    // The strip is open meanwhile: its colours get their names.
    await s.id('manual-color-name').getByText(name, { exact: true }).waitFor();
    await until(async () => (await s.checked('color')) === named.name || s.checked('color'), 'the swatch named');
    await s.id('manual-save').click();
    await s.has(`<h2 id="part" style="color: ${named.hex.toLowerCase()}">`);
    await s.settled();
    // A picture: an icon stands for it.
    await s.frame.locator('#plain').click({ position: { x: 6, y: 6 } });
    const present = s.id('manual-image-background-color');
    await present.waitFor();
    assert.equal(await present.getAttribute('aria-checked'), 'true');
    assert.equal(await present.locator('.ico').count(), 1, 'an icon for the picture');
    assert.deepEqual(asked, [], 'the app loaded the picture of the page');
  },

  /** The page is read once for a pick, not for each style tried, and no more
   * than 2,000 of its elements. */
  /** A swatch stays where it was first drawn: the app draws the row once it
   * knows how many have room. Else a press on one lands on its neighbour. */
  async swatchplace(s) {
    await s.show(LANDING.replace('</style>', '#part{color:rgb(1 2 3 / .5)}#hard{color:#eee;background:#fff}</style>')
      .replace('</section>\n</body>', '<p id="hard">Pale words</p></section>\n</body>'));
    await s.edit();
    // The width of the row is told late, as on a busy machine.
    await s.page.evaluate(() => {
      const Own = window.ResizeObserver;
      const held = [];
      window.__told = 0;
      window.addEventListener('message', (e) => { if (e.data?.type === 'od:page-colors') window.__told += 1; });
      window.ResizeObserver = class extends Own {
        constructor(tell) { super((...sizes) => (held.open ? tell(...sizes) : held.push(() => tell(...sizes)))); }
      };
      window.__measure = () => { held.open = true; held.splice(0).forEach((tell) => tell()); };
    });
    await s.pick('#hard', 'p');
    await until(() => s.page.evaluate(() => window.__told > 0), 'the colours of the page');
    const place = s.swatch('color', 'ink').boundingBox();
    const frames = () => s.page.evaluate(() => new Promise((r) => { requestAnimationFrame(() => requestAnimationFrame(r)); }));
    await frames();
    await s.page.evaluate(() => window.__measure());
    const at = await place;
    await frames();
    const row = await s.colors('color');
    assert.ok(row.length < 7 && !row.includes('#01020380'), `room for all seven, so nothing could move: ${row}`);
    await s.page.mouse.click(at.x + at.width / 2, at.y + at.height / 2);
    await until(async () => (await s.checked('color')) === 'ink' || s.checked('color'), 'the swatch pressed');
    await s.id('manual-hard-to-read').waitFor({ state: 'detached' });
    assert.equal(await s.css('#hard', 'color'), 'rgb(16, 24, 32)');
  },
  async colourread(s) {
    const many = Array.from({ length: 2600 }, (_, i) => `<i style="color:${i < 1500 ? '#00aa00' : i === 2500 ? '#ff00aa' : '#0000aa'}">a</i>`).join('');
    await s.page.evaluate(() => {
      window.__read = 0;
      window.addEventListener('message', (e) => { if (e.data?.type === 'od:page-colors') window.__read += 1; });
    });
    const read = () => s.page.evaluate(() => window.__read);
    await s.show(`<!doctype html><html><head><style>body{font:9px system-ui;color:#111}</style></head><body><h1 id="title">Many</h1><h2 id="part">Part</h2><div>${many}</div></body></html>`);
    await s.wide();
    await s.edit();
    await s.pick('#title', 'h1');
    await s.swatch('color', '#0000aa').waitFor();
    assert.ok(!(await s.colors('color')).includes('#ff00aa'), 'a colour of the 2,500th element');
    assert.equal(await read(), 1);
    await s.swatch('color', '#0000aa').click();
    await until(async () => (await s.css('#title', 'color')) === 'rgb(0, 0, 170)', 'the colour');
    await s.style('font-size', '20px');
    await s.id('manual-before').first().click();
    await until(async () => (await s.changes()) === 1, 'one back');
    assert.equal(await read(), 1, 'read again for a style');
    await s.frame.locator('#title').click();
    await sleep(300);
    assert.equal(await read(), 1, 'read again for the same element');
    await s.pick('#part', 'h2');
    await until(async () => (await read()) === 2 || read(), 'read for the next element');
  },

  /** Elements a script made or changes: "before" where a style can be tried. */
  async madebefore(s) {
    await s.show(MADE);
    await s.edit();
    await s.pick('#changed', 'p');
    await s.id('manual-colors-color').waitFor();
    const had = await s.css('#changed', 'color');
    await (await s.code('color')).fill('#0a5a8a');
    await s.page.keyboard.press('Enter');
    await until(async () => (await s.css('#changed', 'color')) === 'rgb(10, 90, 138)', 'the colour tried');
    // The script writes the text again: the same element.
    await s.frame.locator('#changed').evaluate((e) => { e.textContent = 'Newer words'; });
    await s.id('manual-before').click();
    await until(async () => (await s.css('#changed', 'color')) === had && (await s.changes()) === 0, 'back');
    assert.ok(!(await s.frame.locator('#changed').getAttribute('style')), 'a style left on the page');
    // One that the source does not have: no colours to choose, as no style.
    const read = s.page.waitForResponse((r) => /\/source-element$/.test(r.url()) && panelRead(r.request()));
    await s.frame.locator('.card:nth-of-type(1) h3').click();
    await read;
    // #changed has that line too: wait until the strip has left it.
    await s.id('manual-element').waitFor({ state: 'detached' });
    await s.id('manual-not-in-source').waitFor();
    assert.equal(await s.page.locator('.strip-swatch, .strip-before').count(), 0);
    assert.equal(s.file(), MADE);
  },

  /** One click: picked at once, its controls there, the rest closed. */
  async click(s) {
    await s.edit();
    assert.equal(await s.id('edit-mode').getAttribute('aria-pressed'), 'true');
    assert.equal(await s.page.locator('[role="menu"]').count(), 0, 'no menu');
    // The page tells the host in the click itself: no wait for a second one.
    const from = Date.now();
    await s.frame.locator('#link').click();
    await s.picked('a');
    const took = Date.now() - from;
    log(`  picked and read from the source in ${took} ms`);
    assert.equal(await s.id('manual-control').count(), 4, 'its four controls');
    assert.equal(await s.id('manual-all').getAttribute('aria-expanded'), 'false', 'the rest closed');
    assert.equal(await s.id('manual-layers').count(), 0, 'the layers closed');
    await s.view('layers');
    assert.ok((await s.id('manual-layer').count()) > 5);
    // The link stayed closed, and the page saw nothing.
    await s.frame.locator('#title').waitFor();
    assert.deepEqual(await s.seen(), []);
  },

  /** Double-click: the text of a link and of a button, spaces and all. */
  async text(s) {
    await s.edit();
    await s.retype('#link');
    await s.page.keyboard.type('See our tea list');
    await s.page.keyboard.press('Enter');
    await s.has('>See our tea list</a>');
    await s.frame.locator('#link', { hasText: 'See our tea list' }).waitFor();
    await s.retype('#buy');
    await s.page.keyboard.type('Buy two teas');
    assert.equal(await s.frame.locator('#buy').innerText(), 'Buy two teas', 'spaces in a button');
    assert.deepEqual(await s.seen(), [], 'the page saw a press or a key');
    // A press elsewhere saves too.
    await s.frame.locator('.card').click({ position: { x: 4, y: 4 } });
    await s.has('>Buy two teas</button>');
    // And one in the app, beside the page.
    await s.frame.locator('#buy', { hasText: 'Buy two teas' }).waitFor();
    await s.settled();
    await s.retype('#buy');
    await s.page.keyboard.type('Buy three teas');
    await s.id('composer').click();
    await s.has('>Buy three teas</button>');
    // A picture or a box has no text of its own: no typing.
    await s.frame.locator('#pic').dblclick();
    await s.picked('img');
    // The project has no picture: its row is hidden, and "Other" is there.
    await s.id('manual-upload').waitFor();
    assert.equal(await s.frame.locator('[contenteditable]').count(), 0, 'typing in a picture');
    assert.equal(s.writes.length, 3);
  },

  /** Texts one after the other, and Undo right after typing. */
  async texts(s) {
    await s.edit();
    await s.retype('#title');
    await s.page.keyboard.type('Tea room');
    await s.frame.locator('.leaf').dblclick();
    await s.typing('.leaf');
    await s.page.keyboard.type('Dry leaf.');
    await s.id('manual-undo').click();
    await s.has('>Tea room</h1>');
    await until(async () => s.file().includes('>Fresh leaf.</p>') && s.writes.length === 2, 'the last text undone');
    await until(async () => (await s.frame.locator('.leaf').innerText()) === 'Fresh leaf.', 'the page follows');
    await s.id('manual-redo').click();
    await s.has('>Dry leaf.</p>');
    await until(async () => !(await s.id('manual-undo').isDisabled()), 'the redo done');
    await s.id('manual-undo').click();
    await s.has('>Fresh leaf.</p>');
    await until(async () => !(await s.id('manual-undo').isDisabled()), 'the undo done');
    await s.id('manual-undo').click();
    await s.has('>Tea house</h1>');
    assert.equal(await s.id('manual-error').count(), 0);
  },

  /** An agent writes the file while a text is typed in it. */
  async agent(s) {
    await s.edit();
    await s.retype('#title');
    await s.page.keyboard.type('My tea');
    s.write('index.html', PAGE.replace('Third words.', 'Words of the agent.'));
    await sleep(900); // the watcher's answer (200 ms) must have come
    assert.equal(await s.frame.locator('#title').innerText(), 'My tea', 'the typed text went');
    await s.page.keyboard.type(' room');
    await s.page.keyboard.press('Escape');
    await s.has('>My tea room</h1>');
    await s.has('Words of the agent.');
    await s.frame.locator('p', { hasText: 'Words of the agent.' }).waitFor();
    assert.equal(s.writes.length, 1, 'written once');
    // Between two clicks: a write must not take the text from under them.
    const box = await s.frame.locator('.leaf').boundingBox();
    await s.frame.locator('body').evaluate(() => { window.__clicked = true; });
    await s.page.mouse.move(box.x + 20, box.y + 8);
    await s.page.mouse.down({ clickCount: 1 });
    await s.page.mouse.up({ clickCount: 1 });
    // After the first click: however late the watcher tells, it is between
    // the clicks or after them.
    s.write('index.html', s.file().replace('Words of the agent.', 'More of the agent.'));
    await sleep(250);
    await s.page.mouse.down({ clickCount: 2 });
    await s.page.mouse.up({ clickCount: 2 });
    await s.typing('.leaf');
    assert.ok(await s.frame.locator('body').evaluate(() => window.__clicked), 'the page loaded again between the clicks');
    await s.page.keyboard.type('Leaf typed');
    await s.page.keyboard.press('Enter');
    await s.has('>Leaf typed</p>');
    await s.has('More of the agent.');
    // The frame shows a text no longer in the source: said, and kept.
    await s.frame.locator('p', { hasText: 'More of the agent.' }).waitFor();
    await s.settled();
    await s.retype('#title');
    await s.page.keyboard.type('Mine');
    s.write('index.html', s.file().replace('My tea room', 'The agent has it'));
    await s.page.keyboard.press('Enter');
    await s.id('text-edit-failed').getByText('Mine').waitFor();
    assert.ok(s.file().includes('The agent has it'), "the agent's text was overwritten");
    await s.id('text-edit-discard').click();
    await s.frame.locator('#title', { hasText: 'The agent has it' }).waitFor();
    // Four cards alike: the agent adds one above the price being typed.
    // (review 2) Then one above and one less below: the count is the same.
    for (const [sel, list] of [['.c2 .price', [0, 1, 2, 3, 4]], ['.c2 a', [0, 1, 2, 3, 4]], ['.c2 .price', [0, 1, 2, 3]]]) {
      await s.cards(1, 2, 3, 4);
      const sent = s.writes.length;
      await s.retypeMarked(sel);
      await s.page.keyboard.type('30');
      s.write('index.html', cards(...list));
      await sleep(500); // the watcher told
      await s.page.keyboard.type(' USD');
      await s.page.keyboard.press('Enter');
      await until(async () => s.writes.length > sent, 'the text sent');
      await s.id('text-edit-failed').getByText('30 USD').waitFor();
      for (const id of ['text-edit-failed', 'text-edit-retry', 'text-edit-discard']) assert.ok(await s.seenOnScreen(id), `${id} is out of view`);
      assert.equal(await s.frame.locator(sel).innerText(), '30 USD', 'the typed text went');
      assert.equal(s.file(), cards(...list), `${sel}, ${list}: written to another card`);
      // Try again is still for that card.
      const tried = s.writes.length;
      await s.id('text-edit-retry').click();
      await until(async () => s.writes.length > tried, 'tried again');
      await sleep(300);
      await s.id('text-edit-failed').getByText('30 USD').waitFor();
      assert.equal(s.file(), cards(...list), `${sel}, ${list}: Try again wrote to another card`);
      await s.id('text-edit-discard').click();
      await s.frame.locator('.c0').waitFor();
      await s.frame.locator('.c2 .price', { hasText: '10 USD' }).waitFor();
    }
    // Links next to each other (review 3): all before the second stays.
    for (const list of MOVES) {
      await s.row(link, [1, 2, 3, 4]);
      const sent = s.writes.length;
      await s.retypeMarked('a[href="2.html"]');
      await s.page.keyboard.type('Read');
      const html = row(link, list);
      s.write('index.html', html);
      await sleep(500); // the watcher told
      await s.page.keyboard.type(' B');
      await s.page.keyboard.press('Enter');
      await until(async () => s.writes.length > sent, 'the text sent');
      await s.id('text-edit-failed').getByText('Read B').waitFor();
      for (const id of ['text-edit-failed', 'text-edit-retry', 'text-edit-discard']) assert.ok(await s.seenOnScreen(id), `${id} is out of view`);
      assert.equal(s.file(), html, `links ${list}: written to another link`);
      await s.id('text-edit-discard').click();
      await until(async () => (await s.frame.locator('a').count()) === list.length, 'the links of the agent');
    }
    // A card added below moves nothing: the text goes to its card.
    await s.cards(1, 2, 3, 4);
    await s.retypeMarked('.c2 .price');
    await s.page.keyboard.type('30');
    s.write('index.html', cards(1, 2, 3, 4, 5));
    await sleep(500);
    await s.page.keyboard.type(' USD');
    await s.page.keyboard.press('Enter');
    await s.has('30 USD');
    assert.equal(s.file(), cards(1, 2, 3, 4, 5).replace('card2.html">Learn more</a></p><p class="price">10', 'card2.html">Learn more</a></p><p class="price">30'));
  },

  /** A style tried is its own card's, whatever moves the cards (review 2). */
  async moved(s) {
    const color = 'rgb(1, 2, 3)';
    const onCard2 = (list) => cards(...list).replace('card2.html">Learn more</a></p><p class="price"', `card2.html">Learn more</a></p><p class="price" style="color: ${color}"`);
    const tryIt = async () => {
      await s.cards(1, 2, 3, 4);
      if (!(await s.id('manual-edit-panel').count())) await s.edit();
      await s.pick('.c2 .price', 'p');
      await s.style('color', color);
      await until(async () => (await s.css('.c2 .price', 'color')) === color, 'tried');
    };
    /** Nothing shows it, says it is there to apply, or writes it. */
    const gone = async (label) => {
      await s.page.getByText(/unsaved style change\(s\) dropped/).first().waitFor();
      assert.notEqual(await s.css('.c3 .price', 'color'), color, `${label}: shown on the third card`);
      await s.pick('.c3 .price', 'p');
      assert.ok(await s.id('manual-save').isDisabled(), `${label}: something to apply`);
      assert.ok(!s.file().includes(color), `${label}: written`);
    };
    // A: another file, the agent takes the first card out, and back.
    await tryIt();
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    s.write('index.html', cards(2, 3, 4));
    await sleep(400);
    await s.open('index.html');
    await s.frame.locator('.c3').waitFor();
    await gone('A');
    // B: the first card deleted in the panel: the app knows where the second
    // one is then.
    await tryIt();
    await s.frame.locator('.c1').click({ position: { x: 5, y: 5 } });
    await s.picked('section');
    await s.id('manual-delete').click();
    await until(async () => !s.file().includes('Card 1'), 'the first card deleted');
    await s.frame.locator('.c1').waitFor({ state: 'detached' });
    await s.settled();
    await until(async () => (await s.css('.c2 .price', 'color')) === color, 'B: went with its card');
    assert.notEqual(await s.css('.c3 .price', 'color'), color, 'B: shown on the third card');
    await s.id('manual-save').click();
    await until(async () => s.file().replace('\n\n', '\n') === onCard2([2, 3, 4]) || s.file(), 'B: written to its card');
    await s.settled();
    // The first card deleted, and a text typed before the page loads again:
    // the page still shows the card, its path names the next one. The page
    // loads 0.7 s after the click, so a slow machine types in the new page:
    // then the text is in the second card. Anywhere else is the bug.
    await s.cards(1, 2, 3, 4);
    await s.frame.locator('.c1').click({ position: { x: 5, y: 5 } });
    await s.picked('section');
    await s.id('manual-delete').click();
    await until(async () => !s.file().includes('Card 1'), 'the first card deleted');
    const left = s.file();
    await s.retype('.c2 .price');
    await s.page.keyboard.type('30 USD');
    await s.page.keyboard.press('Enter');
    const refused = s.id('text-edit-failed').getByText('30 USD');
    await until(async () => (await refused.isVisible()) || s.file().includes('30 USD'), 'the text refused or written');
    if (await refused.isVisible()) {
      assert.equal(s.file(), left, 'refused, and written');
      await s.id('text-edit-discard').click();
    } else {
      assert.equal(s.file(), left.replace('10 USD', '30 USD'), 'written to another card');
    }
    await s.frame.locator('.c1').waitFor({ state: 'detached' });
    // Images next to each other (review 3): no text to tell them by.
    for (const list of MOVES) {
      await s.row(image, [1, 2, 3, 4]);
      await s.pick('img[src="2.png"]', 'img');
      await s.style('opacity', '0.5');
      await until(async () => (await s.css('img[src="2.png"]', 'opacity')) === '0.5', 'tried on the image');
      const html = row(image, list);
      s.write('index.html', html);
      await until(async () => (await s.frame.locator('img').count()) === list.length && (await s.frame.locator('img').nth(1).getAttribute('src')) === `${list[1]}.png`, 'the images of the agent');
      await s.page.getByText(/unsaved style change\(s\) dropped/).first().waitFor();
      await sleep(400);
      for (const n of list) assert.equal(await s.css(`img[src="${n}.png"]`, 'opacity'), '1', `images ${list}: shown on ${n}`);
      await s.pick(`img[src="${list[1]}.png"]`, 'img');
      assert.ok(await s.id('manual-save').isDisabled(), `images ${list}: something to apply`);
      assert.equal(s.file(), html, `images ${list}: written`);
    }
    // A card added below: the style stays, and goes to its card.
    await tryIt();
    s.write('index.html', cards(1, 2, 3, 4, 5));
    await s.frame.locator('.c5').waitFor();
    await until(async () => (await s.css('.c2 .price', 'color')) === color, 'put back on its card');
    await s.pick('.c2 .price', 'p');
    await s.id('manual-save').click();
    await until(async () => s.file() === onCard2([1, 2, 3, 4, 5]) || s.file(), 'written to its card');
  },

  /** Two writes of the app itself, one before and one after a style tried,
   * before the page loads again; then both undone (review 3). Then the
   * style tried after two steps, or between them: both undone, both redone. */
  async ownwrites(s) {
    const color = 'rgb(1, 2, 3)';
    await s.cards(1, 2, 3, 4);
    await s.edit();
    await s.pick('.c2 .price', 'p');
    await s.style('color', color);
    const kept = async (label) => {
      await s.settled();
      await until(async () => (await s.css('.c2 .price', 'color')) === color || s.css('.c2 .price', 'color'), `${label}: the color`);
      assert.equal(await s.page.getByText(/unsaved style change\(s\) dropped/).count(), 0, `${label}: dropped`);
    };
    await until(async () => (await s.css('.c2 .price', 'color')) === color, 'tried');
    await s.retype('.c2 h2');
    await s.page.keyboard.type('Second');
    await s.retype('.c3 h2');
    await s.page.keyboard.type('Third');
    await s.page.keyboard.press('Enter');
    await s.has('Second');
    await s.has('Third');
    await kept('two texts');
    await s.page.route(/\/edit-keys\//, async (route) => { await sleep(2500); await route.fallback().catch(() => {}); });
    await s.id('manual-undo').click();
    await s.has('Card 3');
    await until(async () => !(await s.id('manual-undo').isDisabled()), 'the first undo done');
    await s.id('manual-undo').click();
    await until(async () => s.file() === cards(1, 2, 3, 4) || s.file(), 'both undone');
    await sleep(2500);
    await kept('two undos');
    await s.page.unroute(/\/edit-keys\//);
    await s.pick('.c2 .price', 'p');
    await s.id('manual-save').click();
    await until(async () => s.file() === cards(1, 2, 3, 4).replace('card2.html">Learn more</a></p><p class="price"', `card2.html">Learn more</a></p><p class="price" style="color: ${color}"`) || s.file(), 'written to its card');
    // Tried after the steps, or between them: no step, or one, knew of it.
    const title = (n, text) => [`.c${n} h2`, text];
    const price = (n, text) => [`.c${n} .price`, text];
    const tryPrice = async (label) => {
      await s.pick('.c2 .price', 'p');
      await s.style('color', color);
      await until(async () => (await s.css('.c2 .price', 'color')) === color, `${label}: tried`);
    };
    for (const [label, steps, after, wait, late] of [
      ['after titles', [title(2, 'Second'), title(3, 'Third')], 2, 0],
      ['after titles, slow', [title(2, 'Second'), title(3, 'Third')], 2, 2500],
      ['between titles, slow', [title(2, 'Second'), title(3, 'Third')], 1, 2500],
      ['after prices, slow', [price(2, '12 USD'), price(3, '15 USD')], 2, 2500],
      ['after styles around it, slow', [['.c1 h2', '.c3 h2'], title(3, 'Third')], 2, 2500],
      // The page loads again before the daemon's answer comes.
      ['after prices, late', [price(2, '12 USD'), price(3, '15 USD')], 2, 0, 1500],
    ]) {
      await s.cards(1, 2, 3, 4);
      const pages = [s.file()];
      for (const [n, [sel, what]] of steps.entries()) {
        if (n === after) await tryPrice(label);
        if (what.startsWith('.')) {
          for (const one of [sel, what]) {
            await s.pick(one, 'h2');
            await s.style('font-size', '40px');
          }
          await s.id('manual-save').click();
          await until(async () => s.file().split('font-size: 40px').length === 3 || s.file(), `${label}: two styles written`);
        } else {
          await s.retype(sel);
          await s.page.keyboard.type(what);
          await s.page.keyboard.press('Enter');
          await s.has(`>${what}<`);
        }
        pages.push(s.file());
        await s.settled();
      }
      if (after === steps.length) await tryPrice(label);
      if (wait) await s.page.route(/\/edit-keys\//, async (route) => { await sleep(wait); await route.fallback().catch(() => {}); });
      if (late) await s.page.route(/\/restore$/, async (route) => { const response = await route.fetch(); await sleep(late); await route.fulfill({ response }); });
      for (const [button, to] of [['manual-undo', [1, 0]], ['manual-redo', [1, 2]]]) {
        for (const n of to) {
          await until(async () => !(await s.id(button).isDisabled()), `${label}: ${button} ready`);
          await s.id(button).click();
          await until(async () => s.file() === pages[n] || s.file(), `${label}: ${button} to ${n}`);
        }
        await sleep(wait);
        await kept(`${label}: ${button} twice`);
      }
      if (wait) await s.page.unroute(/\/edit-keys\//);
      if (late) await s.page.unroute(/\/restore$/);
      await s.pick('.c2 .price', 'p');
      await s.id('manual-save').click();
      const styled = pages[2].replace(/(card2\.html">Learn more<\/a><\/p><p class="price")/, `$1 style="color: ${color}"`);
      assert.ok(styled.includes(color), 'the second card found');
      await until(async () => s.file() === styled || s.file(), `${label}: written to its card`);
      await s.settled();
    }
    // The first card deleted, the style tried on the one now first: undone,
    // the path names the first card again, and the style is on the second.
    await s.cards(1, 2, 3, 4);
    await s.frame.locator('.c1').click({ position: { x: 5, y: 5 } });
    await s.picked('section');
    await s.id('manual-delete').click();
    await s.frame.locator('.c1').waitFor({ state: 'detached' });
    await s.settled();
    await tryPrice('a card deleted');
    await s.id('manual-undo').click();
    await s.frame.locator('.c1').waitFor();
    await kept('the delete undone');
    assert.notEqual(await s.css('.c1 .price', 'color'), color, 'shown on the first card');
    assert.equal(s.file(), cards(1, 2, 3, 4), 'the deleted card back, nothing else');
  },

  /** An Undo while the page takes longer to load than the Undo waits. */
  async slowundo(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(10, 125, 59)');
    await s.pick('.card', 'div');
    await s.style('padding', '30px');
    for (const [sel, text] of [['.leaf', 'New leaf'], ['#title', 'New title']]) {
      await s.retype(sel);
      await s.page.keyboard.type(text);
      await s.page.keyboard.press('Enter');
      await s.has(`>${text}</`);
      await s.frame.locator(sel, { hasText: text }).waitFor();
      await s.settled();
    }
    await s.page.route(/\/edit-keys\//, async (route) => { await sleep(2500); await route.fallback().catch(() => {}); });
    await s.id('manual-undo').click();
    await s.has('>Tea house</h1>');
    await until(async () => !(await s.id('manual-undo').isDisabled()), 'the first undo done');
    await s.id('manual-undo').click();
    await s.has('>Fresh leaf.</p>');
    await until(async () => (await s.css('#title', 'color')) === 'rgb(10, 125, 59)' || s.css('#title', 'color'), 'the color after a slow Undo');
    await until(async () => (await s.css('.card', 'padding-top')) === '30px' || s.css('.card', 'padding-top'), 'the padding after a slow Undo');
    assert.equal(await s.page.getByText(/unsaved style change\(s\) dropped/).count(), 0, 'a style was dropped');
    await s.page.unroute(/\/edit-keys\//);
  },

  /** Another file, the mode off, a comment started: the text is saved, once. */
  async leaving(s) {
    await s.edit();
    await s.retype('#title');
    await s.page.keyboard.type('Before the switch');
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.has('>Before the switch</h1>');
    await s.told();
    assert.equal(s.file('other.html'), OTHER);
    await s.open('index.html');
    await s.frame.locator('#title', { hasText: 'Before the switch' }).waitFor();
    await s.settled();
    await s.retype('#title');
    await s.page.keyboard.type('Before leaving');
    await s.id('edit-mode').click();
    await s.has('>Before leaving</h1>');
    await s.frame.locator('#title', { hasText: 'Before leaving' }).waitFor();
    await s.settled();
    await s.edit();
    await s.retype('#title');
    await s.page.keyboard.type('Before a comment');
    await s.id('comment-mode').click();
    await s.has('>Before a comment</h1>');
    await sleep(500);
    assert.equal(s.writes.length, 3, 'each written once');
    assert.equal(await s.id('text-edit-failed').count(), 0);
  },

  /** The app busy while a text is typed and left: the press that leaves it
   * is handled before the bridge's messages (Chromium runs a press first),
   * and the text is written all the same, once. */
  async unheard(s) {
    const row = (name) => s.page.locator(`[data-testid="file-row"][data-path="${name}"]`);
    const ways = [['the mode off', s.id('edit-mode')], ['a comment', s.id('comment-mode')],
      ['the code', s.id('view-code').first()], ['another file', row('other.html')], ['Home', s.page.locator('a[href="/"]').first()]];
    let n = 0;
    for (const [way, button] of ways) {
      const text = `Left by ${way}`;
      if (!(await s.id('manual-edit-panel').count())) await s.edit();
      await s.busyWhile([['#title', text]], button);
      await s.has(`>${text}</h1>`);
      n += 1;
      if (way === 'Home') break;
      if (way === 'the code') await s.id('view-preview').first().click();
      if (way === 'another file') {
        await s.frame.locator('#other').waitFor();
        await s.told();
        await s.open('index.html');
      }
      await s.frame.locator('#title', { hasText: text }).waitFor();
      await s.settled();
    }
    await sleep(500);
    assert.equal(s.writes.length, n, 'each written once');
    assert.equal(s.file('other.html'), OTHER);
  },

  /** The same, two texts: each in its element, in the order typed. */
  async unheardtwo(s) {
    await s.edit();
    await s.busyWhile([['.leaf', 'Dry leaf'], ['#title', 'Tea room']], s.page.locator('[data-testid="file-row"][data-path="other.html"]'));
    await s.has('>Tea room</h1>');
    await sleep(500);
    assert.equal(s.file(), PAGE.replace('Fresh leaf.', 'Dry leaf').replace('Tea house', 'Tea room'));
    assert.deepEqual(s.writes.map((w) => w.edits[0].text), ['Dry leaf', 'Tea room']);
  },

  /** The same, the load's edit key not here yet. */
  async unheardearly(s) {
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.edit();
    const key = await s.hold(/\/edit-keys\//);
    await s.open('index.html');
    await key.sent();
    await s.busyWhile([['#title', 'Typed early']], s.page.locator('[data-testid="file-row"][data-path="other.html"]'));
    await s.frame.locator('#other').waitFor();
    await sleep(300);
    key.release();
    await s.has('>Typed early</h1>');
    await sleep(500);
    assert.equal(s.writes.length, 1, 'written once');
    assert.equal(s.file('other.html'), OTHER);
  },

  /** The same, Undo pressed: it takes back the text just typed, not the
   * step before it. */
  async unheardundo(s) {
    await s.edit();
    await s.retype('#title');
    await s.page.keyboard.type('First');
    await s.page.keyboard.press('Enter');
    await s.has('>First</h1>');
    await s.settled();
    // Picked before: the panel does not move Undo then.
    await s.pick('.leaf', 'p');
    await s.id('manual-undo').scrollIntoViewIfNeeded();
    const undone = s.page.waitForResponse(/\/restore$/);
    await s.busyWhile([['.leaf', 'Dry leaf']], s.id('manual-undo'));
    await undone;
    assert.equal(s.writes.length, 2, 'the text written first');
    await s.settled();
    assert.equal(s.file(), PAGE.replace('Tea house', 'First'));
    assert.equal(await s.id('text-edit-failed').count(), 0);
  },

  /** The same, an agent wrote the text meanwhile: refused, and kept. */
  async unheardrefused(s) {
    await s.edit();
    const theirs = PAGE.replace('Tea house', 'The agent has it');
    await s.busyWhile([['#title', 'Mine']], s.page.locator('[data-testid="file-row"][data-path="other.html"]'), () => s.write('index.html', theirs));
    await s.frame.locator('#other').waitFor();
    await s.open('index.html');
    await s.id('text-edit-failed').getByText('Mine').waitFor();
    assert.equal(s.file(), theirs, "the agent's text was overwritten");
  },

  /** What is typed for an element is that element's. */
  async drafts(s) {
    const field = s.id('manual-attributes');
    const second = '{"title":"Second typed"}';
    await s.edit();
    await s.pick('p:text-is("Second words.")', 'p');
    await s.view('attributes');
    await field.fill(second);
    await s.pick('#title', 'h1');
    await s.view('attributes');
    await until(async () => /"id": *"title"/.test(await field.inputValue()), 'the title its own attributes');
    assert.equal(await s.changes(), 1, 'the change typed for the other counts');
    await s.all(false);
    // Esc, the mode off and on, another file: still there.
    await s.page.keyboard.press('Escape');
    await s.id('edit-hint').waitFor();
    assert.equal(await s.changes(), 1, 'counted with nothing picked');
    await s.pick('p:text-is("Second words.")', 'p');
    await until(async () => (await field.inputValue()) === second, 'back with its element');
    await s.id('edit-mode').click();
    await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.open('index.html');
    await s.frame.locator('#title').waitFor();
    await s.edit();
    await until(async () => (await field.inputValue()) === second, 'back with its file');
    // "First" goes, deleted here: the third is where the second was. The
    // change typed for the second goes with the second.
    await s.pick('p:text-is("First words.")', 'p');
    await s.id('manual-delete').click();
    await until(async () => !s.file().includes('First words.'), 'the first deleted');
    await s.frame.locator('p:text-is("First words.")').waitFor({ state: 'detached' });
    await s.settled();
    await s.pick('p:text-is("Third words.")', 'p');
    await until(async () => !(await field.inputValue()).includes('Second typed'), 'the third its own');
    assert.equal(await s.id('manual-doubt').count(), 0, 'asked about its own delete');
    assert.equal(await s.changes(), 1);
    await s.pick('p:text-is("Second words.")', 'p');
    await until(async () => (await field.inputValue()) === second, 'the change went with the second');
    // An agent puts one before it: that one is where the second was, and the
    // app cannot tell. It asks.
    s.write('index.html', s.file().replace('<p>Second words.</p>', '<p>New words.</p>\n<p>Second words.</p>'));
    await s.pick('p:text-is("New words.")', 'p');
    await s.id('manual-doubt').waitFor();
    assert.ok(await s.id('manual-save').isDisabled(), 'Save waits for the answer');
    await s.id('manual-doubt-discard').click();
    await until(async () => !(await field.inputValue()).includes('Second typed'), 'the new one its own');
    assert.equal(await s.changes(), 0);
    assert.ok(s.file().includes('Second words.') && s.file().includes('Third words.'));
  },

  /** Elements that read the same: a change is its own element's (review 1). */
  async twins(s) {
    const card = (n) => `<section class="c${n}"><h2>Card ${n}</h2><p><a href="card${n}.html">Learn more</a></p><p>10 USD</p></section>`;
    s.write('index.html', `<!doctype html><html><head><style>section{padding:12px}</style></head><body>\n${[1, 2, 3, 4].map(card).join('\n')}\n</body></html>`);
    await s.frame.locator('.c4 a').waitFor();
    await sleep(500);
    await s.edit();
    await s.pick('.c2 a', 'a');
    await s.id('manual-href').fill('typed-for-2.html');
    await s.pick('.c2 p:last-child', 'p');
    await s.view('attributes');
    await s.id('manual-attributes').fill('{"class":"typed-for-2"}');
    // An agent takes the first card out: the third is where the second was.
    s.write('index.html', s.file().replace(`${card(1)}\n`, ''));
    await s.frame.locator('.c1').waitFor({ state: 'detached' });
    await s.settled();
    await s.pick('.c3 a', 'a');
    await s.id('manual-doubt').waitFor();
    await s.pick('.c3 p:last-child', 'p');
    await s.id('manual-doubt').waitFor();
    // Retyped in the page: the question stays.
    await s.retype('.c3 p:last-child');
    await s.page.keyboard.type('30 USD');
    await s.page.keyboard.press('Enter');
    await s.has('30 USD');
    await s.frame.locator('.c3 p:last-child', { hasText: '30 USD' }).waitFor();
    await s.settled();
    await s.id('manual-doubt').waitFor();
    // Save finds the other change's element at no place it knows: nothing is
    // written, that one is named, and goes alone.
    await s.id('manual-save').click();
    await s.id('manual-error').waitFor();
    assert.ok(!s.file().includes('typed-for-2'), 'written to the third card');
    await s.id('manual-other-discard').click();
    await until(async () => (await s.changes()) === 1 || s.changes(), 'only the one asked about');
    await s.id('manual-doubt').waitFor();
    const sent = s.writes.length;
    for (const view of ['props', 'attributes', 'html']) {
      await s.view(view);
      assert.ok(await s.id('manual-save').isDisabled(), `${view}: Save waits for the answer`);
    }
    await s.all(false);
    assert.equal(s.writes.length, sent);
    assert.ok(!s.file().includes('class="typed-for-2"'), 'written to the third card');
    await s.id('manual-doubt-discard').click();
    await s.id('manual-doubt').waitFor({ state: 'detached' });
    await s.pick('.c3 a', 'a');
    assert.equal(await s.id('manual-href').inputValue(), 'card3.html');
    // The app's own writes do not make it another element.
    await s.pick('.c4 a', 'a');
    await s.view('attributes');
    await s.id('manual-attributes').fill('{"href":"card4.html","class":"kept"}');
    await s.all(false);
    await s.id('manual-href').fill('new4.html');
    await s.id('manual-save').click();
    await s.has('new4.html');
    await s.settled();
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-save').click();
    await s.has('color: rgb(1, 2, 3)');
    await s.settled();
    assert.equal(await s.id('manual-doubt').count(), 0, 'asked about its own writes');
    await s.view('attributes');
    assert.match(await s.id('manual-attributes').inputValue(), /kept/);
  },

  /** A text typed before the load's edit key came, then another file. */
  async early(s) {
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.edit();
    const key = await s.hold(/\/edit-keys\//);
    await s.open('index.html');
    await key.sent();
    await s.retype('#title');
    await s.page.keyboard.type('Typed early');
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await sleep(300);
    key.release();
    await s.has('>Typed early</h1>');
    await sleep(500);
    assert.equal(s.writes.length, 1, 'written once');
    assert.equal(s.file('other.html'), OTHER);
  },

  /** Apply pressed right after a value typed; the outlines; the mode off. */
  async tried(s) {
    await s.edit();
    await s.pick('.card', 'div');
    const apply = s.id('manual-save');
    await apply.scrollIntoViewIfNeeded();
    await s.view('props');
    await s.id('manual-prop-padding').fill('30px');
    await apply.scrollIntoViewIfNeeded();
    const at = await apply.boundingBox();
    await s.page.mouse.move(at.x + at.width / 2, at.y + at.height / 2);
    await s.page.mouse.down();
    await sleep(90);
    await s.page.mouse.up();
    await s.has('padding: 30px');
    await until(async () => (await s.changes()) === 0, 'nothing left to write');
    await s.settled();
    // The outlines follow the element.
    await s.pick('#title', 'h1');
    await s.style('font-size', '60px');
    await until(() => s.frame.locator('#title').evaluate((el) => {
      const r = el.getBoundingClientRect();
      const boxes = [...document.querySelectorAll('[data-od-bridge-ui]')].filter((b) => b.style.display === 'block').map((b) => b.getBoundingClientRect());
      return (boxes.length > 0 && boxes.every((b) => Math.abs(b.height - r.height) < 1.5 && Math.abs(b.top - r.top) < 1.5)) || JSON.stringify([r.height, ...boxes.map((b) => b.height)]);
    }), 'the outlines around the larger title');
    // The mode off: the page still shows the style, and a line says so.
    await s.id('edit-mode').click();
    await s.id('styles-unsaved').waitFor();
    assert.equal(await s.css('#title', 'font-size'), '60px');
    await s.id('styles-unsaved-edit').click();
    await s.id('manual-edit-panel').waitFor();
    assert.equal(await s.id('styles-unsaved').count(), 0);
    await s.id('edit-mode').click();
    await s.id('styles-unsaved-reset').click();
    await s.id('styles-unsaved').waitFor({ state: 'detached' });
    await until(async () => (await s.css('#title', 'font-size')) !== '60px', 'the size put back');
  },

  /** A selection dragged out of the text typed in picks nothing. */
  async dragout(s) {
    await s.edit();
    await s.retype('.leaf');
    await s.picked('p');
    const leaf = await s.frame.locator('.leaf').boundingBox();
    const card = await s.frame.locator('.card').boundingBox();
    await s.page.mouse.move(leaf.x + 30, leaf.y + leaf.height / 2);
    await s.page.mouse.down();
    await s.page.mouse.move(card.x + 60, card.y + card.height - 3, { steps: 6 });
    await s.page.mouse.up();
    await sleep(300);
    await s.picked('p');
    await s.typing('.leaf');
    await s.page.keyboard.press('Escape');
    await s.frame.locator('#title').click();
    await s.picked('h1');
  },

  /** Save by the keyboard: the focus stays in the panel. */
  async focused(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    await s.view('html');
    // Save takes the focus in the very step it comes on: with reduced motion
    // it was hidden for one more frame, and Enter went into the field.
    await s.page.emulateMedia({ reducedMotion: 'reduce' });
    const took = s.id('manual-save').evaluate((save) => new Promise((done) => {
      new MutationObserver((_, all) => {
        if (save.disabled || save.parentElement.classList.contains('unseen')) return;
        all.disconnect();
        const before = document.activeElement;
        save.focus();
        done(document.activeElement === save);
        before.focus();
      }).observe(save.parentElement, { attributes: true, subtree: true });
    }));
    await sleep(100);
    await s.id('manual-html').fill('<h1 id="title">By keyboard</h1>');
    assert.ok(await took, 'Save is on but takes no focus');
    await until(async () => s.id('manual-save').isEnabled(), 'Save on');
    await s.id('manual-save').focus();
    await s.page.keyboard.press('Enter');
    await s.has('>By keyboard</h1>');
    await sleep(1200);
    assert.equal(await s.focus(), 'manual-all');
    await s.all(false);
    await s.style('color', 'rgb(1, 2, 3)');
    await until(async () => s.id('manual-save').isEnabled(), 'Save on');
    await s.id('manual-save').focus();
    await s.page.keyboard.press('Enter');
    await s.has('rgb(1, 2, 3)');
    await sleep(1200);
    // Nothing left to save: its button is off.
    assert.equal(await s.focus(), 'manual-all');
    await s.id('manual-undo').focus();
    await s.page.keyboard.press('Enter');
    await until(async () => !s.file().includes('rgb(1, 2, 3)'), 'undone');
    await sleep(1200);
    assert.equal(await s.focus(), 'manual-undo');
  },

  /** The read after a write lands while the Undo pressed next is on its way:
   * the focus is still Undo's once that is done. */
  async refocused(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    await s.view('html');
    await s.id('manual-html').fill('<h1 id="title">First</h1>');
    await s.id('manual-save').click();
    await s.has('>First</h1>');
    await s.settled();
    await s.id('manual-html').fill('<h1 id="title">Second</h1>');
    // Every read from here on: a newer one makes the ones before it stale.
    let land;
    const lands = new Promise((r) => { land = r; });
    let asked = 0;
    const reads = /\/source-element$/;
    await s.page.route(reads, async (route) => { asked += 1; await lands; await route.fallback(); });
    await s.id('manual-save').click();
    await s.has('>Second</h1>');
    await s.frame.locator('#title', { hasText: 'Second' }).waitFor();
    await s.settled();
    assert.ok(asked > 0, 'read again after the write');
    await until(async () => !(await s.id('manual-undo').isDisabled()), 'the write done');
    const undo = await s.hold(/\/restore$/);
    await s.id('manual-undo').focus();
    await s.page.keyboard.press('Enter');
    await undo.sent();
    const all = asked;
    let answers = 0;
    s.page.on('response', (r) => { if (reads.test(r.url())) answers += 1; });
    land();
    await until(async () => answers >= all, 'the reads answered');
    await sleep(200); // the frame the focus would go in
    undo.release();
    await s.has('>First</h1>');
    await sleep(1200);
    assert.equal(await s.focus(), 'manual-undo');
  },

  /** The panel is drawn again between the press and the release of a button
   * at its end: the button stays under the pointer, and does its work. The
   * pointer moves nothing, the keyboard shows where the focus went. */
  async steady(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    for (const text of ['First', 'Second']) {
      await s.retype('#title');
      await s.page.keyboard.type(text);
      await s.page.keyboard.press('Enter');
      await s.has(`>${text}</h1>`);
      await s.settled();
    }
    const [undo, redo, apply] = ['manual-undo', 'manual-redo', 'manual-save'].map(s.id);
    // A button shrinks around its middle while it is pressed.
    const middle = async (button) => { const b = await button.boundingBox(); return [b.x + b.width / 2, b.y + b.height / 2]; };
    const still = async (button, at, label) => {
      const now = await middle(button);
      assert.ok(now.every((n, i) => Math.abs(n - at[i]) < 2), `${label}: from ${at} to ${now}`);
    };
    const ready = (button) => until(async () => !(await button.isDisabled()), `${button} on`);
    const reads = /\/source-element$/;
    /** `step` pressed, which leaves `text`; then `button` pressed, the reads
     * asked for since drawn, and `button` released, the pointer in place. */
    const across = async (step, text, button) => {
      let land;
      let asked = 0;
      const lands = new Promise((r) => { land = r; });
      // The panel's reads of the page that comes, not one asked before.
      const read = (request) => panelRead(request) && request.postDataJSON().expectText === text;
      await s.page.route(reads, async (route) => {
        if (read(route.request())) { asked += 1; await lands; }
        await route.fallback();
      });
      await step.click();
      await s.has(`>${text}</h1>`);
      await s.settled();
      await until(async () => asked > 0, 'read again');
      await ready(button);
      await button.scrollIntoViewIfNeeded();
      const at = await middle(button);
      await s.page.mouse.move(...at);
      await s.page.mouse.down();
      const all = asked;
      let answers = 0;
      const count = (r) => { if (reads.test(r.url()) && read(r.request())) answers += 1; };
      s.page.on('response', count);
      land();
      await until(async () => answers >= all, 'the reads answered');
      await sleep(200); // drawn by then
      await still(button, at, 'the button moved from under the pointer');
      await s.page.mouse.up();
      s.page.off('response', count);
      await s.page.unroute(reads);
    };
    // "All properties" scrolls; Save, Undo and Redo are above it.
    await s.view('props');
    await s.id('manual-prop-opacity').scrollIntoViewIfNeeded();
    const at = await middle(apply);
    await across(undo, 'First', undo);
    await s.has('>Tea house</h1>');
    // Nothing is left to undo: the focus goes elsewhere, the panel stays.
    await s.settled();
    await ready(redo);
    await sleep(200);
    await still(apply, at, 'the panel scrolled after the last Undo');
    await s.style('color', 'rgb(1, 2, 3)');
    await across(redo, 'First', apply);
    await s.has('color: rgb(1, 2, 3)');
    // A value typed and Undo pressed at once: the field loses the focus to
    // the press, the style is tried, and Undo stays under the pointer.
    await until(async () => (await s.changes()) === 0, 'written');
    await s.settled();
    await s.view('props');
    await s.id('manual-prop-font-size').fill('41px');
    const pressed = await middle(undo);
    await s.page.mouse.move(...pressed);
    await s.page.mouse.down();
    await until(async () => (await s.changes()) > 0, 'a change to save');
    await still(undo, pressed, 'Undo moved as a style was tried');
    await s.page.mouse.up();
    await until(async () => !s.file().includes('color: rgb(1, 2, 3)'), 'the style undone');
    await s.settled();
    await s.id('manual-discard').click();
    // By the keyboard: the button that takes the focus is in view.
    await apply.scrollIntoViewIfNeeded();
    await undo.focus();
    await s.page.keyboard.press('Enter');
    await s.has('>Tea house</h1>');
    await s.settled();
    await ready(redo);
    await sleep(200);
    assert.equal(await s.focus(), 'manual-all');
    assert.ok(await s.seenOnScreen('manual-all'), 'the focus out of view');
  },

  /** A text typed again before its write is done, or after it failed: the
   * page and the source differ, and no script did that (#705). */
  async retyped(s) {
    await s.edit();
    const said = s.id('manual-not-in-source');
    const type = async (text) => {
      await s.retype('#title');
      await s.page.keyboard.type(text);
      await s.page.keyboard.press('Enter');
    };
    const panel = () => s.page.waitForResponse((r) => /\/source-element$/.test(r.url()) && panelRead(r.request()));
    // The write answers late, and then: done, or refused with a 500.
    for (const [status, words] of [[200, ['One', 'Two']], [500, ['Three', 'Four']]]) {
      const from = s.file();
      let go;
      const gate = new Promise((r) => { go = r; });
      let first = true;
      await s.page.route(/\/source-edits$/, async (route) => {
        if (!first) return route.fallback();
        first = false;
        await gate;
        return status === 200 ? route.fallback() : route.fulfill({ status, contentType: 'application/json', body: '{}' });
      });
      await type(words[0]);
      await until(async () => !first, 'the first write on its way');
      const read = panel();
      await s.retype('#title');
      // The panel read the page's text, which the file does not have yet.
      await read;
      await s.page.keyboard.type(words[1]);
      await sleep(300);
      assert.equal(await s.frame.locator('#title').innerText(), words[1], `${status}: the second text went`);
      go();
      await s.page.keyboard.press('Enter');
      await s.has(`>${words[1]}</h1>`);
      await s.settled();
      assert.equal(await said.count(), 0, `${status}: said a script changed it`);
      assert.equal(await s.id('text-edit-failed').count(), 0, `${status}: written after all`);
      assert.notEqual(s.file(), from);
      await s.page.unroute(/\/source-edits$/);
    }
    // At once, many times, nothing held.
    for (let i = 0; i < 8; i += 1) {
      await type(`Again ${i}`);
      await type(`And again ${i}`);
      await s.has(`>And again ${i}</h1>`);
    }
    await s.settled();
    // A write that failed: picked and typed in again.
    const before = s.file();
    let fail = true;
    await s.page.route(/\/source-edits$/, (route) => (fail ? route.fulfill({ status: 500, contentType: 'application/json', body: '{}' }) : route.fallback()));
    await type('Not written');
    await s.id('text-edit-failed').getByText('Not written').waitFor();
    const again = panel();
    await s.frame.locator('#title').click();
    await again;
    await s.id('manual-colors-color').waitFor();
    assert.equal(await said.count(), 0, 'failed: said a script changed it');
    assert.equal(s.file(), before);
    fail = false;
    await type('Written now');
    await s.has('>Written now</h1>');
    await s.id('text-edit-failed').waitFor({ state: 'detached' });
  },

  /** An Undo that finds no step, as the text it waited for was refused: the
   * focus is still in the panel. */
  async nostep(s) {
    await s.edit();
    let refuse;
    const refused = new Promise((r) => { refuse = r; });
    let sent = false;
    await s.page.route(/\/source-edits$/, async (route) => {
      sent = true;
      await refused;
      await route.fulfill({ status: 500, contentType: 'application/json', body: '{}' });
    });
    await s.retype('#title');
    await s.picked('h1'); // read: its controls are there
    await s.page.keyboard.type('Not written');
    await s.page.keyboard.press('Enter');
    await until(async () => sent, 'the text sent');
    await s.id('manual-undo').focus();
    await s.page.keyboard.press('Enter');
    refuse();
    await s.id('text-edit-failed').waitFor();
    await until(async () => (await s.focus()) === 'manual-all' || s.focus(), 'the focus on "All properties"');
    assert.equal(s.file(), PAGE);
  },

  /** An image uploaded by the keyboard: its button is off meanwhile, and
   * the focus goes back once that ended. */
  async uploadfocus(s) {
    await s.edit();
    const button = s.id('manual-upload');
    const reply = (status) => (route) => route.fulfill({ status, contentType: 'application/json', body: '{}' });
    for (const [way, to] of [['failed', 'manual-upload'], ['written', 'manual-upload'], ['the image gone', 'manual-all']]) {
      await s.pick('#pic', 'img');
      if (way === 'failed') await s.page.route(/\/upload$/, reply(500));
      const upload = await s.hold(/\/upload$/);
      await button.focus();
      await s.id('manual-image-input').setInputFiles({ name: 'new.png', mimeType: 'image/png', buffer: PNG });
      await upload.sent();
      await until(() => button.isDisabled(), 'uploading');
      if (way === 'the image gone') {
        s.write('index.html', PAGE.replace(/<img [^>]*>/, ''));
        await button.waitFor({ state: 'detached' });
      }
      await sleep(200); // the browser takes the focus from a button that is off
      upload.release();
      if (way === 'written') await until(async () => /src="[^"]*new[^"]*\.png"/.test(s.file()) || s.file(), 'the image written');
      await until(async () => (await s.focus()) === to || s.focus(), `${way}: the focus on ${to}`);
      await s.page.unroute(/\/upload$/);
      if (way === 'written') await s.settled();
    }
  },

  /** A page left while a text is typed in it: the write says where its
   * element was when the typing began, and which source the page showed. */
  async leftplace(s) {
    // Left while the app is busy: what the page sends as it goes comes after
    // the press (Chromium), so the app writes from what it was told before.
    const leave = () => s.busyWhile([], s.page.locator('[data-testid="file-row"][data-path="other.html"]'));
    await s.edit();
    const read = s.page.waitForResponse((r) => /\/source-element$/.test(r.url()) && !panelRead(r.request()));
    await s.retype('#title');
    const { place } = await (await read).json();
    assert.ok(place, 'read when the typing began');
    await s.page.keyboard.type('Before the agent');
    // An agent changes the rest of the file: the page typed in stays.
    s.write('index.html', PAGE.replace('Fresh leaf.', 'New leaf.'));
    await sleep(500);
    await leave();
    await s.frame.locator('#other').waitFor();
    await until(async () => s.writes.length === 1, 'the text sent');
    assert.deepEqual(s.writes[0].edits[0].expectPlace, place, 'the place it had');
    // The app's own write before: the page shows what that left.
    await s.open('index.html');
    await s.frame.locator('.leaf', { hasText: 'New leaf.' }).waitFor();
    await s.settled();
    const first = s.page.waitForResponse(/\/source-edits$/);
    await s.retype('.leaf');
    await s.page.keyboard.type('Dry leaf');
    await s.retype('#link');
    await s.page.keyboard.type('Our menu');
    const { tag, tagBefore } = await (await first).json();
    assert.notEqual(tag, tagBefore);
    await leave();
    await s.has('>Our menu</a>');
    assert.equal(s.writes.at(-1).page, tag, 'the source the page showed');
  },

  /** An upload and a delete that answer once another element is picked. */
  async late(s) {
    await s.edit();
    await s.pick('#pic', 'img');
    const upload = await s.hold(/\/upload$/);
    await s.id('manual-image-input').setInputFiles({ name: 'new.png', mimeType: 'image/png', buffer: PNG });
    await upload.sent();
    await s.pick('#title', 'h1');
    upload.release();
    await until(async () => (await s.changes()) === 1, 'the picture kept for its element');
    await sleep(400);
    assert.equal(s.writes.length, 0, 'written to another element');
    await s.pick('#pic', 'img');
    assert.equal(await s.id('manual-pictures').getAttribute('data-src'), 'assets/new.png');
    await s.id('manual-save').click();
    await s.has('src="assets/new.png"');
    await s.frame.locator('#pic[src="assets/new.png"]').waitFor({ state: 'attached' });
    await s.pick('#link', 'a');
    const del = await s.hold(/\/source-edits$/);
    await s.id('manual-delete').click();
    await del.sent();
    await s.pick('#title', 'h1');
    del.release();
    await until(async () => !s.file().includes('id="link"'), 'the link deleted');
    await sleep(400);
    await s.picked('h1');
  },

  /** Styles tried on two elements: kept, then written in one step. */
  async styles(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(10, 125, 59)');
    await s.pick('.card', 'div');
    await s.style('padding', '30px');
    const both = async (label) => {
      await until(async () => (await s.css('#title', 'color')) === 'rgb(10, 125, 59)' || s.css('#title', 'color'), `${label}: the color`);
      await until(async () => (await s.css('.card', 'padding-top')) === '30px' || s.css('.card', 'padding-top'), `${label}: the padding`);
    };
    await both('tried');
    // A text inside the card, and the title's own; then both undone.
    for (const [sel, text] of [['.leaf', 'New leaf'], ['#title', 'New title']]) {
      await s.retype(sel);
      await s.page.keyboard.type(text);
      await s.page.keyboard.press('Enter');
      await s.has(`>${text}</`);
      await s.frame.locator(sel, { hasText: text }).waitFor();
      await s.settled();
      await both(`after ${text}`);
    }
    // The second Undo comes while the page of the first still loads.
    let loaded;
    let loading = 0;
    const load = new Promise((r) => { loaded = r; });
    await s.page.route(/\/edit-keys\//, async (route) => { loading += 1; await load; await route.fallback(); });
    await s.id('manual-undo').click();
    await s.has('>Tea house</h1>');
    await until(async () => loading > 0, 'the page loading again');
    await until(async () => !(await s.id('manual-undo').isDisabled()), 'the undo done');
    await s.id('manual-undo').click();
    await sleep(300);
    loaded();
    await s.has('>Fresh leaf.</p>');
    await s.settled();
    await both('after Undo');
    // Another file and back; leaving asks.
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.open('index.html');
    await both('after another file');
    await s.page.getByRole('link', { name: /Projects|Dự án/ }).first().click();
    await s.id('leave-stay').click();
    await s.all();
    await s.id('style-extract').click();
    await s.id('style-css').getByText('padding: 30px;').waitFor();
    const before = (await s.versions()).length;
    await s.id('manual-save').click();
    await until(async () => /<h1[^>]*style="color: rgb\(10, 125, 59\)/.test(s.file()) && /class="card" style="padding: 30px/.test(s.file()), 'both written');
    assert.equal((await s.versions()).length, before + 1, 'one version');
    await until(async () => (await s.changes()) === 0, 'nothing left to write');
    await s.id('manual-undo').click();
    await until(async () => !s.file().includes('padding: 30px') && !s.file().includes('rgb(10, 125, 59)'), 'one Undo takes both');
    await s.settled();
    assert.notEqual(await s.css('.card', 'padding-top'), '30px', 'the page follows the Undo');
    // Reset all puts back what was tried on every element, and writes nothing.
    const written = (await s.versions()).length;
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.pick('.card', 'div');
    await s.style('padding', '40px');
    await s.id('manual-discard').click();
    await until(async () => (await s.css('#title', 'color')) === 'rgb(17, 17, 17)' && (await s.css('.card', 'padding-top')) === '12px', 'both put back');
    await until(async () => (await s.changes()) === 0, 'nothing left after Reset all');
    assert.equal((await s.versions()).length, written, 'Reset all wrote a version');
  },

  /** By the keyboard alone; Esc one step at a time. */
  async keys(s) {
    await s.id('edit-mode').focus();
    await s.page.keyboard.press('Enter');
    await s.id('manual-edit-panel').waitFor();
    // With nothing picked, "All properties" opens on the layers.
    await s.id('manual-all').focus();
    await s.page.keyboard.press('Enter');
    const title = s.id('manual-layer').filter({ hasText: 'Tea house' }).first();
    await title.focus();
    await s.page.keyboard.press('Enter');
    await s.picked('h1');
    await s.page.keyboard.press('Enter');
    await s.typing('#title');
    await s.page.keyboard.type('By keys');
    await s.page.keyboard.press('Escape');
    await s.has('>By keys</h1>');
    await s.picked('h1');
    await s.frame.locator('#title', { hasText: 'By keys' }).waitFor();
    // In the page: Tab to the link, Enter picks it, Enter types in it.
    await s.settled();
    await s.frame.locator('#link').focus();
    await s.page.keyboard.press('Enter');
    await s.picked('a');
    await s.page.keyboard.press('Enter');
    await s.typing('#link');
    await s.page.keyboard.type('Keys too');
    await s.page.keyboard.press('Enter');
    await s.has('>Keys too</a>');
    await s.frame.locator('#link', { hasText: 'Keys too' }).waitFor();
    await s.settled();
    // Esc in a field: the panel; then "All properties" closed; then no
    // element; then out, to the button.
    await s.id('manual-href').focus();
    await s.page.keyboard.press('Escape');
    await until(async () => (await s.focus()) === 'tool-panel', 'the focus on the panel');
    await s.page.keyboard.press('Escape');
    await s.id('manual-all-panel').waitFor({ state: 'detached' });
    await s.picked('a');
    await s.page.keyboard.press('Escape');
    await s.id('edit-hint').waitFor();
    await until(async () => (await s.focus()) === 'tool-panel', 'the focus still on the panel');
    await s.page.keyboard.press('Escape');
    await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    await until(async () => (await s.focus()) === 'edit-mode', 'the focus on the Edit button');
    // The same from the page.
    await s.edit();
    await s.pick('#title', 'h1');
    await s.page.keyboard.press('Escape');
    await s.id('edit-hint').waitFor();
    await s.page.keyboard.press('Escape');
    await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    await until(async () => (await s.focus()) === 'edit-mode', 'the focus on the Edit button');
    // The mode off: the page's own again.
    await s.frame.locator('#buy').click();
    assert.ok((await s.seen()).includes('bought'), 'the button runs');
    await s.frame.locator('#title').dblclick();
    assert.equal(await s.frame.locator('[contenteditable]').count(), 0);
  },

  /** Presenting: Esc leaves that first, the mode stays. */
  async present(s) {
    await s.open('deck.html');
    await s.frame.locator('h1', { hasText: 'Slide one' }).waitFor();
    await s.edit();
    await s.pick('.slide.active h1', 'h1');
    await s.id('deck-present').click();
    await s.page.locator('.preview.presenting').waitFor();
    await s.frame.locator('.slide.active h1').click();
    await s.page.keyboard.press('Escape');
    await s.page.locator('.preview.presenting').waitFor({ state: 'detached' });
    await s.picked('h1');
  },
};

// Every element of HTML that can stand in a body, and of SVG.
const HTML_TAGS = 'a abbr acronym address article aside audio b bdi bdo big blockquote button canvas center cite code data datalist del details dfn dialog dir div dl dt dd em embed fieldset figcaption figure font footer form h1 h2 h3 h4 h5 h6 header hgroup hr i img input ins kbd label legend li main map mark marquee menu meter nav nobr object ol output p picture pre progress q rp rt ruby s samp search section select slot small span strike strong sub summary sup textarea time tt u ul var video wbr x-tea'.split(' ');
const SVG_TAGS = 'a circle ellipse foreignObject g image line path polygon polyline rect svg switch text use'.split(' ');
const VOID = /^(embed|hr|img|input|wbr)$/;
// Those a press does not read as themselves, as before the marks: a box around
// what is drawn, a cell for its table, one with nothing to press.
const TAGS_OTHER = {
  't-audio': ['not drawn'], 't-embed': ['not drawn'], 't-wbr': ['not drawn'], 't-svg-use': ['not drawn'],
  // A part of an icon is not picked, the icon is (#696).
  ...Object.fromEntries('circle ellipse image line path polygon polyline rect text'.split(' ').map((t) => [`t-svg-${t}`, [`in-${t}`]])),
  't-svg-a': ['in-a'], 't-svg-g': ['in-g'], 't-svg-svg': ['in-svg'], 't-svg-switch': ['in-switch'],
  't-svg-foreignObject': ['in-foreignObject', 't-svg-foreignObject'],
  't-table': ['t-th'], 't-thead': ['t-th'], 't-tr': ['t-th'], 't-tbody': ['t-td'], 't-tfoot': ['td'],
};
function tagsPage() {
  const ids = [];
  const at = (name) => { ids.push(`t-${name}`); return `id="t-${name}" class="t"`; };
  const html = HTML_TAGS.map((t) => (VOID.test(t) ? `<${t} ${at(t)}>` : `<${t} ${at(t)}>${t}</${t}>`));
  const shape = 'x="0" y="0" width="200" height="20" cx="40" cy="10" r="10" rx="9" ry="9" d="M0 0H200V20H0z" points="0,0 200,0 200,20 0,20" x1="0" y1="10" x2="200" y2="10" stroke="red" stroke-width="16" href="#none"';
  const svg = SVG_TAGS.map((t) => {
    const inner = /^(a|g|svg|switch)$/.test(t) ? '<rect width="200" height="20" pointer-events="none"></rect>' : t === 'text' || t === 'foreignObject' ? 'Words' : '';
    return `<svg id="in-${t}" class="t"><${t} ${at(`svg-${t}`)} ${t === 'text' ? 'x="0" y="16"' : shape}>${inner}</${t}></svg>`;
  });
  const table = `<table ${at('table')}><caption ${at('caption')}>c</caption><thead ${at('thead')}><tr ${at('tr')}><th ${at('th')}>h</th></tr></thead><tbody ${at('tbody')}><tr><td ${at('td')}>d</td></tr></tbody><tfoot ${at('tfoot')}><tr><td>f</td></tr></tfoot></table>`;
  const css = '.t{display:block;width:200px;height:20px;min-height:20px;margin:4px;padding:0;overflow:hidden;position:static}table.t,table .t{display:revert;height:auto}svg .t{margin:0;pointer-events:all}';
  return { ids, page: `<!doctype html><html><head><style>${css}</style></head><body>\n<h1 id="home" style="position:fixed;top:0;right:0;margin:0">Home</h1>\n${html.join('\n')}\n${table}\n${svg.join('\n')}\n</body></html>` };
}

Object.assign(CASES, {
  /** Whatever a script does (#704, #705): the text, the style and the image
   * written are those of the card pressed, or nothing is; then Undo. */
  async scripts(s) {
    s.addPictures('mug.png');
    await s.edit();
    const said = s.id('manual-not-in-source');
    for (const [kind, { js, gone = [], button = 'button', image: img = 'img' }] of Object.entries(SCRIPTS)) {
      const page = SHELF(js);
      s.write('index.html', page);
      await s.settled();
      // The second card of the source, wherever the page has it now.
      const card = (what) => s.frame.locator('.card:not(.copy)', { hasText: 'Tea 2' }).locator(what);
      const second = (from, to) => page.replace(/(id="c2">.*)/, (row) => row.replace(from, to));
      const wrote = (want, what) => until(async () => s.file() === want || s.file().match(/<div id="list">[^]*?<\/div><script>/)[0], `${kind}: ${what}`);
      const refused = async (what) => {
        await said.waitFor();
        assert.equal(s.file(), page, `${kind}: ${what} written`);
        return 'refused, Ask the AI';
      };
      const undo = async (what) => {
        await s.settled();
        await s.id('manual-undo').click();
        await wrote(page, `${what} undone`);
        await s.settled();
      };
      const out = {};
      // Text.
      if (gone.includes('text')) {
        await card(button).click();
        out.text = await refused('the text');
        await card(button).dblclick();
        await sleep(250);
        assert.equal(await s.frame.locator('[contenteditable]').count(), 0, `${kind}: typed in`);
      } else {
        await card(button).dblclick();
        await s.frame.locator('button[contenteditable]').waitFor();
        await s.page.keyboard.type('Order');
        await s.page.keyboard.press('Enter');
        await wrote(second('>Buy<', '>Order<'), 'the text of the second card');
        await undo('the text');
        out.text = 'right, Undo';
      }
      // Style.
      await card(button).click();
      if (gone.includes('style')) {
        out.style = await refused('the style');
        assert.equal(await s.id('manual-element').count(), 0, `${kind}: fields`);
      } else {
        await s.picked('button');
        await s.style('color', 'rgb(1, 2, 3)');
        await until(async () => (await card(button).evaluate((e) => getComputedStyle(e).color)) === 'rgb(1, 2, 3)', `${kind}: the style tried on the card pressed`);
        await s.id('manual-save').click();
        await wrote(second('<button>', '<button style="color: rgb(1, 2, 3)">'), 'the style of the second card');
        await undo('the style');
        out.style = 'right, Undo';
      }
      // Image.
      await card(img).click();
      if (gone.includes('image')) {
        out.image = await refused('the image');
      } else {
        await s.picked('img');
        await s.picture('mug.png').click();
        await s.id('manual-save').click();
        await wrote(second('cup.png', 'mug.png'), 'the image of the second card');
        await undo('the image');
        out.image = 'right, Undo';
      }
      if (kind === 'copy') {
        // The copy of card 3 stands where the source has card 1.
        for (const what of ['button', 'img']) {
          await s.frame.locator('.copy').first().locator(what).click();
          await refused(`the ${what} of a copy`);
          assert.equal(await s.id('manual-element').count(), 0, 'fields for a copy');
        }
        out.copy = 'refused, Ask the AI';
      }
      if (kind === 'rebuild') {
        // A name alone of its kind can be no other.
        await card('h3').dblclick();
        await s.frame.locator('h3[contenteditable]').waitFor();
        await s.page.keyboard.type('Oolong');
        await s.page.keyboard.press('Enter');
        await wrote(second('>Tea 2<', '>Oolong<'), 'the name of the second card');
        out.alone = 'right';
      }
      log(`  ${kind}: ${JSON.stringify(out)}`);
    }
  },

  /** The marks on the source are off before any script of the page looks,
   * however it runs, and a copy it makes is a copy. */
  async unmarked(s) {
    const look = (name) => `;(window.__saw = window.__saw || []).push('${name}' + document.querySelectorAll('[data-od-n],[data-od-marks]').length);`;
    s.write('late.js', look('defer'));
    const page = SHELF(`${look('inline')}
document.write('<div class="card"><h3>Written</h3></div>');
var t = document.getElementById('row').content.firstElementChild.cloneNode(true); list.prepend(t);`,
    `<script>${look('head')}
customElements.define('x-tea', class extends HTMLElement { connectedCallback() { ${look('element')} } });
document.addEventListener('readystatechange', function () { ${look('ready')} });
document.addEventListener('DOMContentLoaded', function () { ${look('loaded')} var c = list.children[1].cloneNode(true); c.id = 'late'; list.prepend(c); });
</script><script src="late.js" defer></script><script type="module">${look('module')}</script>`)
      .replace('<h1', '<template id="row"><div class="card row"><h3>Tea 0</h3><button>Buy</button></div></template><x-tea><b>One</b></x-tea><p><b>Bold</p><i id="after">After</i> and on</b><h1');
    s.write('index.html', page);
    await s.frame.locator('#late').waitFor();
    await s.settled();
    const saw = await s.frame.locator('body').evaluate(() => window.__saw);
    // An element the page defines runs as the parser makes it: it can see its
    // own number, and no other.
    assert.ok(saw.includes('element1') || saw.includes('element0'), `element: ${saw}`);
    for (const name of ['head', 'inline', 'ready', 'loaded', 'defer', 'module']) {
      assert.ok(saw.includes(`${name}0`), `${name} saw a mark, or did not run: ${saw}`);
    }
    assert.ok(saw.every((x) => /[a-z]0$|^element1$/.test(x)), `a mark was seen: ${saw}`);
    assert.equal(await s.frame.locator('[data-od-n]').count(), 0, 'a mark is left');
    await s.edit();
    for (const [made, tag] of [['#late', 'button'], ['.row', 'button']]) {
      await s.frame.locator(`${made} ${tag}`).click();
      await s.id('manual-not-in-source').waitFor();
      await s.pick('#shop', 'h1');
    }
    await s.retype('#c1 button');
    await s.page.keyboard.type('First');
    await s.page.keyboard.press('Enter');
    await s.has('<h3>Tea 1</h3><button>First</button>');
    const first = page.replace('<h3>Tea 1</h3><button>Buy<', '<h3>Tea 1</h3><button>First<');
    assert.equal(s.file(), first);
    // The parser puts a second `<b>` around what follows a tag left open.
    await s.settled();
    const twice = s.frame.locator('b:has(#after)');
    const { width, height } = await twice.boundingBox();
    await twice.click({ position: { x: width - 4, y: height / 2 } });
    await s.id('manual-not-in-source').waitFor();
    await s.retype('#after');
    await s.page.keyboard.type('Then');
    await s.page.keyboard.press('Enter');
    await until(async () => s.file() === first.replace('>After<', '>Then<') || s.file(), 'the text in a tag that the parser made twice');
  },

  /** A page with no script, where the browser ends a tag that the source
   * leaves open: the element pressed is the one written. */
  async unclosed(s) {
    await s.edit();
    const said = s.id('manual-not-in-source');
    const show = async (body) => {
      const page = `<!doctype html><html><body>\n${body}\n</body></html>`;
      s.write('index.html', page);
      await s.frame.locator('#y').waitFor();
      await s.settled();
      return page;
    };
    const wrote = (want, what) => until(async () => s.file() === want || s.file(), what);
    // The browser ends the `<p>` at the `<div>`, also with two alike.
    for (const [x, y] of [['Badge', 'Card'], ['Buy', 'Buy']]) {
      const page = await show(`<h4 id="n">${x} ${y}</h4><p id="p">Lead <div id="x">${x}</div></p><div id="y">${y}</div>`);
      await s.frame.locator('#n', { hasText: `${x} ${y}` }).waitFor();
      await s.pick('#x', 'div');
      await s.style('color', 'rgb(1, 2, 3)');
      await until(async () => (await s.css('#x', 'color')) === 'rgb(1, 2, 3)', 'tried on the one pressed');
      await s.id('manual-save').click();
      const styled = page.replace('<div id="x">', '<div id="x" style="color: rgb(1, 2, 3)">');
      await wrote(styled, `${x}: the style of the one pressed`);
      await s.settled();
      await s.retype('#x');
      await s.page.keyboard.type('New');
      await s.page.keyboard.press('Enter');
      const typed = styled.replace(`>${x}</div></p>`, '>New</div></p>');
      await wrote(typed, `${x}: the text of the one pressed`);
      await s.settled();
      // The source has the `<div>` in this one, and the page does not: its
      // start tag is written, and what is in it is left.
      await s.pick('#p', 'p');
      await said.waitFor();
      assert.ok(await s.id('manual-delete').isDisabled(), 'Delete would take more than the page shows');
      await s.view('html');
      assert.ok(await s.id('manual-save').isDisabled(), 'the HTML would');
      await s.style('color', 'rgb(4, 5, 6)');
      await s.id('manual-save').click();
      await wrote(typed.replace('<p id="p">', '<p id="p" style="color: rgb(4, 5, 6)">'), `${x}: the style of the paragraph`);
      await s.settled();
    }
    const list = await show('<p>Lead <ul id="x"><li>one</li><li>1</li></ul></p><p>Next</p><ul id="y"><li>two</li><li>2</li></ul>');
    await s.frame.locator('#x li').first().click();
    await s.picked('li');
    await until(async () => !(await s.id('manual-delete').isDisabled()), 'Delete');
    await s.id('manual-delete').click();
    await wrote(list.replace('<li>one</li>', ''), 'the item pressed is taken out');
    await s.settled();
    // The browser makes the `<tbody>`.
    const table = await show('<table id="y"><tr><td>Tea</td><td>10</td></tr><tr><td>Cake</td><td>10</td></tr></table>');
    await s.retype('#y tr:nth-child(2) td:nth-child(2)');
    await s.page.keyboard.type('20');
    await s.page.keyboard.press('Enter');
    await wrote(table.replace('Cake</td><td>10', 'Cake</td><td>20'), 'the cell pressed');
  },

  /** An element that a script put where one of the source was (#704): it is
   * the source's only with the same start tag, in it too. Else nothing is
   * written: an image has no text that tells it from another. */
  async replaced(s) {
    await s.edit();
    const said = s.id('manual-not-in-source');
    const PAGES = {
      slideshow: ['<div id="stage"><img src="tea.png" width="90" height="60"></div>', `stage.innerHTML = '<img src="cake.png" width="90" height="60">'`, '#stage img'],
      advert: ['<div id="stage"><img src="logo.png" alt="Logo" width="90" height="60"></div>', "stage.firstChild.remove(); var i = new Image(90, 60); i.src = 'ad.png'; stage.append(i)", '#stage img'],
      link: ['<p id="stage"><a href="tea.html">Read more</a></p>', `stage.innerHTML = '<a href="cake.html">Read more</a>'`, '#stage a'],
      box: ['<div id="stage"><div><img src="logo.png" width="90" height="60"></div></div>', `stage.innerHTML = '<div style="padding:9px"><img src="ad.png" width="90" height="60"></div>'; stage.firstChild.removeAttribute('style'); stage.style.padding = '9px'; document.head.insertAdjacentHTML('beforeend', '<style>#stage div{padding:9px}</style>')`, '#stage div'],
      fewer: ['<div id="stage"><p style="padding:9px"><img src="logo.png" width="90" height="60"><img src="seal.png" width="90" height="60"></p></div>', `stage.innerHTML = '<p style="padding:9px"><img src="logo.png" width="90" height="60"></p>'`, '#stage p'],
      copy: ['<div id="stage"><p>Lotus</p></div>', 'stage.prepend(stage.firstChild.cloneNode(true))', '#stage p >> nth=0'],
      frame: ['<div id="stage"><input value="Tea"></div>', `stage.innerHTML = '<input value="Cake">'`, '#stage input'],
    };
    for (const [kind, [body, js, made]] of Object.entries(PAGES)) {
      const page = `<!doctype html><html><head></head><body><h1 id="${kind}">Shop</h1>${body}<script>${js}</script></body></html>`;
      s.write('index.html', page);
      await s.frame.locator(`#${kind}`).waitFor();
      await s.settled();
      await s.pick('h1', 'h1');
      await s.frame.locator(made).click({ position: { x: 3, y: 3 } });
      await said.waitFor();
      assert.equal(await s.id('manual-element').count(), 0, `${kind}: fields of another element`);
      assert.ok(await s.id('manual-delete').isDisabled(), `${kind}: Delete`);
      await s.frame.locator(made).dblclick({ position: { x: 3, y: 3 } });
      await sleep(250);
      assert.equal(await s.frame.locator('[contenteditable]').count(), 0, `${kind}: typed in`);
      assert.equal(s.file(), page, `${kind}: written`);
    }
    // Put there once the image of the source was picked: nothing is tried
    // on the new one.
    const page = `<!doctype html><html><body><h1 id="later">Shop</h1><div id="stage"><img src="tea.png" width="90" height="60"></div>
<script>window.go = function () { stage.innerHTML = '<img src="cake.png" width="90" height="60">'; };</script></body></html>`;
    s.write('index.html', page);
    await s.frame.locator('#later').waitFor();
    await s.settled();
    await s.pick('#stage img', 'img');
    await s.frame.locator('body').evaluate(() => window.go());
    await s.style('opacity', '0.5');
    await sleep(250);
    assert.equal(await s.css('#stage img', 'opacity'), '1', 'tried on an element not picked');
    assert.equal(s.writes.length, 0, 'nothing sent');
    // One of three alike, then drawn again in another order: which one it is
    // now cannot be told.
    const three = `<!doctype html><html><body><h1 id="three">Shop</h1><div id="stage">${['Sen', 'Oolong', 'Green'].map((n) => `<div><h3>${n}</h3><button>Buy</button></div>`).join('')}</div>
<script>window.go = function () { stage.innerHTML = [2, 0, 1].map(function (i) { return stage.children[i].outerHTML; }).join(''); };</script></body></html>`;
    s.write('index.html', three);
    await s.frame.locator('#three').waitFor();
    await s.settled();
    await s.pick('#stage button >> nth=1', 'button');
    await s.frame.locator('body').evaluate(() => window.go());
    await s.style('opacity', '0.5');
    await sleep(250);
    const faded = await s.frame.locator('#stage button').evaluateAll((all) => all.filter((b) => getComputedStyle(b).opacity !== '1').length);
    assert.equal(faded, 0, 'tried on one of three alike');
  },

  /** A list with names of its own (`data-od-id`), an image and a link that a
   * script draws again as they were: every edit goes to its element. */
  async redrawn(s) {
    s.addPictures('mug.png');
    const page = (js) => `<!doctype html><html><head><style>button{user-select:none}</style></head><body><h1>Shop</h1><div id="l">
<p><button data-od-id="b1">Buy</button></p>
<p><button data-od-id="b2">Buy</button></p>
<p><button data-od-id="b3">Buy</button></p>
<img src="tea.png" alt="Tea" width="90" height="60"><a class="more" href="tea.html">More</a>
</div><script>window.again = function () { l.innerHTML = l.innerHTML; }; ${js}; l.dataset.done = '1';</script></body></html>`;
    await s.edit();
    const said = s.id('manual-not-in-source');
    // The box moved down by what a script put before it; one more of the same
    // reading that an agent then adds.
    const bar = "document.body.prepend(document.createElement('div')); var o = document.getElementById('box'); o.innerHTML = o.innerHTML; o.dataset.done = '1'";
    const moved = (more) => `<!doctype html><html><body><div><p>First</p></div><div id="box"><p>Lotus</p></div>${more}<script>${bar}</script></body></html>`;
    s.write('index.html', moved(''));
    await s.frame.locator('#box[data-done]').waitFor();
    await s.settled();
    await s.pick('#box p', 'p');
    await s.style('color', 'rgb(1, 2, 3)');
    await until(async () => (await s.css('#box p', 'color')) === 'rgb(1, 2, 3)', 'tried in the box that moved');
    s.write('index.html', moved('<div id="more"><p>Lotus</p></div>'));
    await s.frame.locator('#more').waitFor();
    await s.settled();
    assert.equal(await s.css('#box p', 'color'), 'rgb(0, 0, 0)', 'put back on one of two alike');
    assert.equal(await s.css('#more p', 'color'), 'rgb(0, 0, 0)', 'put on the other');
    s.write('index.html', moved(''));
    await s.frame.locator('#more').waitFor({ state: 'detached' });
    await s.settled();
    assert.equal(await s.changes(), 0, 'the style is kept for nothing');
    const ORDER = "var p = l.querySelectorAll('p'); l.innerHTML = [1, 2, 0].map(function (i) { return p[i].outerHTML; }).join('')";
    for (const [kind, js] of [['in place', 'again()'], ['in another order', ORDER]]) {
      const from = page(js);
      s.write('index.html', from);
      await s.frame.locator('#l[data-done]').waitFor();
      await s.settled();
      const b2 = '[data-od-id="b2"]';
      const wrote = (want, what) => until(async () => s.file() === want || s.file(), `${kind}: ${what}`);
      const undone = async (what) => {
        await s.settled();
        await s.id('manual-undo').click();
        await wrote(from, `${what} undone`);
        await s.settled();
      };
      const now = (a, b) => { assert.ok(from.includes(a)); return from.replace(a, b); };
      await s.retype(b2);
      await s.page.keyboard.type('Order');
      await s.page.keyboard.press('Enter');
      await wrote(now('"b2">Buy', '"b2">Order'), 'the text');
      await undone('the text');
      await s.pick(b2, 'button');
      await s.style('color', 'rgb(1, 2, 3)');
      await until(async () => (await s.css(b2, 'color')) === 'rgb(1, 2, 3)', `${kind}: tried on the one pressed`);
      // Drawn again from the page's HTML, with the style tried in it.
      await s.frame.locator('body').evaluate(() => window.again());
      await s.pick('h1', 'h1');
      await s.pick(b2, 'button');
      assert.equal(await said.count(), 0, `${kind}: the style tried made it another element`);
      await s.id('manual-save').click();
      await wrote(now('data-od-id="b2"', 'data-od-id="b2" style="color: rgb(1, 2, 3)"'), 'the style');
      await undone('the style');
      await s.pick(b2, 'button');
      await s.view('attributes');
      await s.id('manual-attributes').fill('{"data-od-id":"b2","title":"Now"}');
      await s.id('manual-save').click();
      await wrote(now('data-od-id="b2"', 'data-od-id="b2" title="Now"'), 'the attribute');
      await undone('the attribute');
      await s.pick(b2, 'button');
      await until(async () => !(await s.id('manual-delete').isDisabled()), `${kind}: Delete`);
      await s.id('manual-delete').click();
      await wrote(now('<button data-od-id="b2">Buy</button>', ''), 'the removal');
      await undone('the removal');
      if (js === ORDER) continue;
      await s.pick('#l img', 'img');
      await s.picture('mug.png').click();
      await s.id('manual-save').click();
      await wrote(now('tea.png', 'mug.png'), 'the image');
      await undone('the image');
      await s.pick('.more', 'a');
      await s.id('manual-href').fill('mug.html');
      await s.id('manual-save').click();
      await wrote(now('tea.html', 'mug.html'), 'the link');
      await undone('the link');
    }
    // Drawn again between two changes, one element has two selectors: the app
    // must take them for one. By its path, and by a `data-od-id` with twins.
    const twice = (title) => `<!doctype html><html><head><style>#l p, #l a { display: block; padding: 6px; }</style></head><body><h1>${title}</h1><div id="l">
<p>Lotus</p><p data-od-id="t1">Tea</p><p data-od-id="t2">Tea</p><a href="tea.html">More</a><a data-od-id="a2" href="tea.html">More</a>
</div><script>window.again = function (more) { l.innerHTML = l.innerHTML + more; };</script></body></html>`;
    const again = (more = '') => s.frame.locator('body').evaluate((_, html) => window.again(html), more);
    let title = 0;
    const fresh = async () => {
      const from = twice(`Shop ${++title}`);
      s.write('index.html', from);
      await s.frame.locator('h1', { hasText: `Shop ${title}` }).waitFor();
      await s.settled();
      return from;
    };
    const count = () => s.changes();
    const [RED, BLUE] = ['rgb(200, 0, 0)', 'rgb(0, 0, 200)'];
    const tried = async (el, colour) => {
      await s.style('color', colour);
      await until(async () => (await s.css(el, 'color')) === colour || s.css(el, 'color'), `${el}: ${colour} tried`);
    };
    for (const el of ['#l p:first-child', '[data-od-id="t2"]']) {
      // Red once drawn again, blue on the page that loaded after that.
      await fresh();
      await again();
      await s.pick(el, 'p');
      await tried(el, RED);
      let from = await fresh();
      await until(async () => (await s.css(el, 'color')) === RED || s.css(el, 'color'), `${el}: red put back`);
      await s.pick('h1', 'h1');
      await s.pick(el, 'p');
      await tried(el, BLUE);
      await s.id('manual-save').click();
      const blue = from.replace(el[0] === '#' ? '<p>Lotus' : '<p data-od-id="t2">', (m) => m.replace(/(<p[^>]*)>/, `$1 style="color: ${BLUE}">`));
      await until(async () => s.file() === blue || s.file(), `${el}: the colour shown is the one written`);
      // Two colours, the page drawn again between them: Reset all takes both.
      // It is pressed again at once: no other element was picked meanwhile.
      // With a copy on the page, only its new selector finds the first one.
      await fresh();
      await s.pick(el, 'p');
      const own = await s.css(el, 'color');
      await tried(el, RED);
      await again(el[0] === '#' ? '<p>Lotus</p>' : '');
      // The strip looks the same: the read that follows tells the app has it.
      const read = s.page.waitForResponse((r) => /\/source-element$/.test(r.url()));
      await s.frame.locator(el).click({ position: { x: 40, y: 8 } });
      await read;
      await tried(el, BLUE);
      assert.equal(await count(), 1);
      await s.id('manual-discard').click();
      await until(async () => (await s.css(el, 'color')) === own || s.css(el, 'color'), `${el}: as it was`);
      assert.equal(await count(), 0, `${el}: a style is left`);
    }
    for (const el of ['#l a:nth-of-type(1)', '[data-od-id="a2"]']) {
      // An address typed stays in its field, and goes to its link.
      const from = await fresh();
      await s.pick('h1', 'h1');
      await s.pick(el, 'a');
      await s.id('manual-href').fill('mug.html');
      await again();
      await s.frame.locator(el).click();
      await s.settled();
      assert.equal(await s.id('manual-href').inputValue(), 'mug.html', `${el}: what was typed went`);
      assert.equal(await s.id('manual-doubt').count(), 0, `${el}: taken for another element`);
      await s.id('manual-save').click();
      const at = from.indexOf(el[0] === '#' ? '<a href' : '<a data-od-id');
      const linked = from.slice(0, at) + from.slice(at).replace('tea.html', 'mug.html');
      await until(async () => s.file() === linked || s.file(), `${el}: the address`);
    }
    // Two cards of the source with one name (`data-od-id`): what is in the one
    // is not in the other. A change of the second must not take the first's.
    const cards = (first = '<p>Lotus', second = '<p>Rose') => `<!doctype html><html><head><style>#l p { padding: 6px; }</style></head><body><h1>Cards ${title}</h1><div id="l">
<div class="c" data-od-id="card">${first}</p></div><div class="c" data-od-id="card">${second}</p></div>
</div><script>l.innerHTML = l.innerHTML; l.dataset.done = '1';</script></body></html>`;
    const [LOTUS, ROSE] = ['#l .c:nth-child(1) p', '#l .c:nth-child(2) p'];
    const both = async () => {
      title += 1;
      s.write('index.html', cards());
      await s.frame.locator('h1', { hasText: `Cards ${title}` }).waitFor();
      await s.frame.locator('#l[data-done]').waitFor();
      await s.settled();
    };
    const wrote = (want, what) => until(async () => s.file() === want || s.file(), `two of one name: ${what}`);
    await both();
    await s.pick(LOTUS, 'p');
    await tried(LOTUS, RED);
    await s.pick(ROSE, 'p');
    await tried(ROSE, BLUE);
    assert.equal(await s.changes(), 2, 'one for each card');
    await s.id('manual-save').click();
    await wrote(cards(`<p style="color: ${RED}">Lotus`, `<p style="color: ${BLUE}">Rose`), 'both colours');
    // A text that could not be written stays, whatever comes of the other.
    let fail = true;
    const edits = /\/source-edits$/;
    await s.page.route(edits, (route) => (fail ? route.fulfill({ status: 500, contentType: 'application/json', body: '{}' }) : route.fallback()));
    const type = async (el, text) => {
      await s.retype(el);
      await s.page.keyboard.type(text);
      await s.page.keyboard.press('Enter');
    };
    const failed = (text) => s.id('text-edit-failed').filter({ hasText: text }).waitFor();
    for (const second of ['fails too', 'is written']) {
      await both();
      fail = true;
      await type(LOTUS, 'One');
      await failed('One');
      fail = second === 'fails too';
      await type(ROSE, 'Two');
      // Only the last text not written has a line of its own.
      if (!fail) {
        await wrote(cards(undefined, '<p>Two'), 'the second alone');
        await s.settled();
      }
      await failed(fail ? 'Two' : 'One');
      fail = false;
      await s.id('text-edit-retry').click();
      await wrote(cards('<p>One', '<p>Two'), `the first, when the second ${second}`);
      await s.settled();
    }
    await s.page.unroute(edits);
    // No mark of a script's element in what the panel shows of its path.
    await fresh();
    await again();
    await s.pick('#l p:first-child', 'p');
    assert.match(await s.id('manual-element').getAttribute('data-selector'), /p:nth-of-type\(1\)$/);
  },

  /** With no script, a press on each element reads the one it read before
   * the source was marked (#704). */
  async tags(s) {
    const { page, ids } = tagsPage();
    s.write('index.html', page);
    await s.frame.locator('#t-a').waitFor();
    await s.settled();
    await s.edit();
    const out = {};
    for (const id of ids) {
      const el = s.frame.locator(`#${id}`);
      const box = await el.boundingBox().catch(() => null);
      if (!box || box.width < 2 || box.height < 2) { out[id] = 'not drawn'; continue; }
      await el.evaluate((e) => e.scrollIntoView({ block: 'center' }));
      const at = await el.boundingBox();
      // Two presses at one place are a double-click.
      const home = await s.frame.locator('#home').boundingBox();
      await s.page.mouse.click(home.x + 5, home.y + 5);
      await until(async () => (await s.id('manual-element').getAttribute('data-tag').catch(() => null)) === 'h1', 'the neutral element');
      const answer = s.page.waitForResponse((r) => /\/source-element$/.test(r.url()) && panelRead(r.request())
        && !r.request().postDataJSON().selector.endsWith('> h1:nth-of-type(1)'), { timeout: 1500 }).catch(() => null);
      await s.page.mouse.click(at.x + (id.startsWith('t-svg') ? at.width / 2 : Math.min(8, at.width / 2)), at.y + at.height / 2);
      const r = await answer;
      const got = r && (await r.json());
      out[id] = !r ? 'no answer' : r.ok() ? got.attributes.find((a) => a.name === 'id')?.value ?? got.tag : got.code;
    }
    const wrong = Object.entries(out).filter(([id, got]) => !(TAGS_OTHER[id] ?? [id]).includes(got));
    assert.deepEqual(Object.fromEntries(wrong), {}, 'read as another element, or refused');
  },

  /** A page whose script makes its elements again a moment later, as a page
   * drawn from a `fetch` does: what reads like no other is still edited. */
  async rebuiltlate(s) {
    const long = 'Green tea from the hills, picked by hand. '.repeat(6).trim();
    const page = `<!doctype html><html><body><h1 id="shop">Shop</h1><div id="box"><h2>Lotus</h2><p>${long}</p></div>
<script>setTimeout(function () { box.innerHTML = box.innerHTML; box.dataset.done = 'made again'; }, 2500);</script></body></html>`;
    const done = () => s.frame.locator('#box[data-done]').waitFor();
    const colour = () => s.frame.locator('#box').evaluate((b) => `${getComputedStyle(b.querySelector('p')).color} ${b.dataset.done || 'as loaded'}`);
    // The page there now goes, and the next one is there.
    const old = () => s.frame.locator('body').evaluate(() => { window.__old = true; });
    const loaded = () => until(() => s.frame.locator('#box').evaluate(() => !window.__old), 'the page loaded again');
    s.write('index.html', page);
    await done();
    await s.settled();
    await s.edit();
    // Typed in the page.
    await old();
    await s.retype('#box h2');
    await s.page.keyboard.type('Jasmine');
    await s.page.keyboard.press('Enter');
    const typed = page.replace('Lotus', 'Jasmine');
    await until(async () => s.file() === typed || s.file(), 'the heading made again');
    await loaded();
    await done();
    await s.settled();
    // Picked once made again, a long text too: its style is there on the
    // source's own paragraph, as the page loads again.
    await s.pick('#box p', 'p');
    await s.style('color', 'rgb(1, 2, 3)');
    await old();
    const agent = typed.replace('Shop', 'Our shop');
    s.write('index.html', agent);
    await loaded();
    await until(async () => (await colour()) === 'rgb(1, 2, 3) as loaded' || colour(), 'the style on the page that loaded again');
    await done();
    await s.settled();
    assert.equal(await s.changes(), 1, 'the style tried was dropped');
    await old();
    await s.id('manual-save').click();
    const styled = agent.replace('<p>Green', '<p style="color: rgb(1, 2, 3)">Green');
    await until(async () => s.file() === styled || s.file(), 'the style of the paragraph made again');
    // Picked before the script makes it again: still its element after.
    await loaded();
    await s.frame.locator('#box h2').click();
    await s.picked('h2');
    assert.equal(await s.frame.locator('#box[data-done]').count(), 0, 'picked too late to tell');
    await done();
    await s.style('color', 'rgb(4, 5, 6)');
    await until(async () => (await s.css('#box h2', 'color')) === 'rgb(4, 5, 6)' || s.css('#box h2', 'color'), 'the style on the heading made again');
    await s.id('manual-save').click();
    const both = styled.replace('<h2>', '<h2 style="color: rgb(4, 5, 6)">');
    await until(async () => s.file() === both || s.file(), 'the style of the heading');
  },

  /** A page that doubles its content (`innerHTML +=`), as a strip that runs
   * in a loop does. Which of several alike is pressed cannot be proved: none
   * is written. One that reads like no other in the source is. */
  async doubled(s) {
    const page = `<!doctype html><html><body><h1>Shop</h1><div id="track"><h3>Lotus</h3><button>Buy</button><h3>Jasmine</h3><button>Buy</button></div>
<script>track.innerHTML += track.innerHTML;</script></body></html>`;
    s.write('index.html', page);
    await s.frame.locator('#track button').nth(3).waitFor();
    await s.settled();
    await s.edit();
    const said = s.id('manual-not-in-source');
    for (const n of [0, 1, 2, 3]) {
      await s.frame.locator('#track button').nth(n).click();
      await said.waitFor();
      await s.id('manual-ask-ai').click();
      await until(async () => (await s.id('composer').inputValue()).startsWith(`4 elements on the page read the same. I mean number ${n + 1}`) || s.id('composer').inputValue(), `button ${n + 1} in the request`);
      await s.id('composer').fill('');
      await s.frame.locator('#track button').nth(n).dblclick();
      await sleep(250);
      assert.equal(await s.frame.locator('[contenteditable]').count(), 0, `button ${n + 1}: typed in`);
      await s.frame.locator('h1').click();
      await said.waitFor({ state: 'detached' });
    }
    await s.frame.locator('#track h3').nth(2).click(); // the copy of Lotus
    await said.waitFor();
    assert.equal(s.file(), page, 'a copy was written');
    await s.frame.locator('#track h3').nth(1).dblclick();
    await s.frame.locator('h3[contenteditable]').waitFor();
    await s.page.keyboard.type('Rose');
    await s.page.keyboard.press('Enter');
    const typed = page.replace('Jasmine', 'Rose');
    await until(async () => s.file() === typed || s.file(), 'the text that is alone in the source');
    await s.settled();
    await s.frame.locator('#track h3').nth(1).click();
    await s.picked('h3');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-save').click();
    const styled = typed.replace('<h3>Rose', '<h3 style="color: rgb(1, 2, 3)">Rose');
    await until(async () => s.file() === styled || s.file(), 'its style');
  },

  /** Edit mode on again with a change kept in the panel: the outline and
   * Enter are of its element, not of the one at its place in the page. */
  async reentered(s) {
    s.write('index.html', SHELF(SCRIPTS.copy.js));
    await s.frame.locator('.copy').first().waitFor();
    await s.settled();
    await s.edit();
    const button = s.frame.locator('.card:not(.copy)', { hasText: 'Tea 1' }).locator('button');
    await button.click();
    await s.picked('button');
    await s.view('attributes');
    await s.id('manual-attributes').fill('{"class":"kept"}');
    await s.id('edit-mode').click();
    await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    await s.id('edit-mode').click();
    await s.picked('button');
    await until(() => button.evaluate((el) => {
      const r = el.getBoundingClientRect();
      const boxes = [...document.querySelectorAll('[data-od-bridge-ui]')].filter((b) => b.style.display === 'block').map((b) => b.getBoundingClientRect());
      return (boxes.length > 0 && boxes.every((b) => Math.abs(b.left - r.left) < 4 && Math.abs(b.top - r.top) < 4)) || JSON.stringify([r, ...boxes]);
    }), 'the outline on the button of card 1');
  },

  /** Two equal texts (#707): the request says which one. */
  async which(s) {
    s.write('index.html', `<h1>Shop</h1><div id=m></div><p id=flat></p><script>m.innerHTML=['Sen','Nhài'].map(x=>'<div class=c><h3>'+x+'</h3><button>Mua</button><img width=30 height=20 alt=""></div>').join('');
flat.innerHTML='<b>Same</b> <b>Same</b> <i>One</i>'</script>`);
    await s.frame.locator('.c').first().waitFor();
    await s.settled();
    await s.edit();
    const asked = async (selector, nth = 0) => {
      await s.frame.locator(selector).nth(nth).click();
      await s.id('manual-not-in-source').waitFor();
      // The answer about the one before is there until this one's.
      await sleep(400);
      await s.id('manual-ask-ai').click();
      await until(async () => (await s.id('composer').inputValue()).length > 0, 'a request');
      const text = (await s.id('composer').inputValue()).trim();
      await s.id('composer').fill('');
      return text;
    };
    const buy = 'In index.html, change the text “Mua” to:';
    assert.equal(await asked('button', 0), `2 elements on the page read the same. I mean number 1, near “Sen”. ${buy}`);
    assert.equal(await asked('button', 1), `2 elements on the page read the same. I mean number 2, near “Nhài”. ${buy}`);
    assert.equal(await asked('b', 1), '2 elements on the page read the same. I mean number 2. In index.html, change the text “Same” to:', 'nothing is near one of them alone');
    assert.equal(await asked('i'), 'In index.html, change the text “One” to:');
    assert.match(await asked('img', 1), /^2 elements on the page read the same\. I mean number 2, near “Nhài”\. In index\.html, change this element \(<img> html > [^:]*(:nth-of-type\(\d\)[^:]*)+\):$/);
  },
});

Object.assign(CASES, {
  /** Each kind: its name, its four controls, and an icon picked whole. */
  async kinds(s) {
    s.write('index.html', KINDS);
    await s.frame.locator('#sec').waitFor();
    await s.settled();
    await s.edit();
    const text = 'TextColor,TextSize,Font,Align';
    const box = 'Background,InnerSpace,Corners,Align';
    const near = { position: { x: 3, y: 3 } };
    for (const [id, name, controls, at] of [
      ['head', 'Heading', text], ['para', 'Paragraph', text], ['item', 'List item', text],
      ['link', 'Link', 'TextColor,TextSize,Font,Opens'],
      ['buy', 'Button', 'Background,TextColor,Corners,InnerSpace'],
      ['cta', 'Button', 'Background,TextColor,Corners,Opens'],
      ['pic', 'Picture', 'Picture,Corners,Width,Description'],
      ['path', 'Icon', 'IconColor,IconSize'], ['rect', 'Icon', 'IconSize'],
      ['film', 'Video', 'Width,Corners'], ['list', 'List', box, near],
      ['cell', 'Table cell', 'Background,TextColor,InnerSpace,Align'],
      ['card', 'Card', box, near],
      ['field', 'Element', 'Background,TextColor,InnerSpace,Corners'],
      ['sec', 'Section', 'Background,SpaceAbove,SpaceBelow,Align', near],
    ]) {
      await s.frame.locator(`#${id}`).click(at);
      const seen = async () => `${await s.page.locator('.strip-kind .strip-word').innerText()}: ${(await s.id('manual-control').evaluateAll((l) => l.map((c) => c.dataset.control))).join()}`;
      await until(async () => (await seen()) === `${name}: ${controls}` || seen(), `the controls of #${id}`);
    }
    // The whole icon, not the path pressed: its colour and size are written
    // on the svg.
    await s.pick('#path', 'svg');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.slide('width', 48);
    await until(async () => (await s.css('#icon', 'height')) === '48px' || s.css('#icon', 'height'), 'as high as it is wide');
    await s.id('manual-save').click();
    await until(async () => /<svg id="icon"[^>]*style="color: rgb\(1, 2, 3\); height: 48px; width: 48px"[^>]*><g><path id="path" d=/.test(s.file()) || s.file().match(/<svg id="icon".*/)[0], 'the svg written');
  },

  /** A cell of a table whose source has no tbody: the browser adds one. */
  async cell(s) {
    s.write('index.html', KINDS);
    await s.frame.locator('#cell').waitFor();
    await s.settled();
    await s.edit();
    await s.pick('#cell', 'td');
    await s.style('background-color', '#ffeeaa');
    await s.id('manual-save').click();
    const written = KINDS.replace('<td id="cell">', '<td id="cell" style="background-color: #ffeeaa">');
    await until(async () => s.file() === written || s.file().match(/<table.*/)[0], 'the cell written');
    await s.settled();
    await s.retype('#cell');
    await s.page.keyboard.type('12 USD');
    await s.page.keyboard.press('Enter');
    await s.has('>12 USD</td><td>Two');
  },

  /** The space above and below a section, one without the other; four that
   * are not equal. */
  async spaces(s) {
    s.write('index.html', KINDS);
    await s.frame.locator('#sec').waitFor();
    await s.settled();
    await s.edit();
    const near = { position: { x: 3, y: 3 } };
    await s.frame.locator('#sec').click(near);
    await s.picked('section');
    const [above, below] = ['padding-top', 'padding-bottom'].map((p) => s.ruler(p));
    assert.deepEqual([await s.size('padding-top'), await s.size('padding-bottom')], ['28 px', '60 px']);
    await s.slide('padding-bottom', 72);
    await until(async () => (await s.css('#sec', 'padding-bottom')) === '72px', 'the space below');
    assert.deepEqual([await s.css('#sec', 'padding-top'), await s.size('padding-top')], ['28px', '28 px'], 'the space above moved');
    // By single steps.
    await above.press('Shift+ArrowUp');
    await until(async () => (await s.css('#sec', 'padding-top')) === '29px', 'one step up');
    for (let i = 0; i < 10; i++) await above.press('Shift+ArrowDown');
    await until(async () => (await s.css('#sec', 'padding-top')) === '19px', 'ten steps down');
    assert.equal(await below.getAttribute('aria-valuetext'), '72\u00a0px');
    assert.equal(await s.changes(), 2, 'one for each space');
    await s.id('manual-save').click();
    await s.has('<section id="sec" style="padding-bottom: 72px; padding-top: 19px">');
    await s.settled();
    // The four sides are not equal: said, and set at once.
    await s.view('props');
    assert.equal(await s.id('manual-prop-padding').inputValue(), '19px 40px 72px');
    await s.id('manual-prop-padding').fill('10px');
    await s.id('manual-prop-padding').press('Enter');
    await until(async () => (await s.size('padding-top')) === '10 px' || s.size('padding-top'), 'the controls follow all sides');
    await s.id('manual-save').click();
    await s.has('<section id="sec" style="padding: 10px">');
  },

  /** A value the page does not follow, as its own has `!important`: said,
   * not counted, and changed all the same if asked. */
  async strong(s) {
    const page = PAGE.replace('.card{', '#title{color:rgb(9, 9, 9)!important}.card{');
    s.write('index.html', page);
    await until(async () => (await s.css('#title', 'color')) === 'rgb(9, 9, 9)', 'the new page');
    await s.settled();
    await s.edit();
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-not-changed').waitFor();
    assert.equal(await s.changes(), 0, 'counted as a change');
    assert.ok(await s.id('manual-save').isDisabled());
    assert.equal(await s.css('#title', 'color'), 'rgb(9, 9, 9)');
    // Save pressed at once, before the page said that it does not follow.
    await s.style('font-size', '50px');
    await (await s.code('color')).fill('rgb(4, 5, 6)');
    await s.id('manual-save').click();
    await s.has('<h1 id="title" style="font-size: 50px">');
    await s.settled();
    assert.ok(!s.file().includes('rgb(4, 5, 6)'), 'a style with no effect was written');
    // Another element picked: it goes, as nothing shows it.
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-change-it').click();
    await until(async () => (await s.page.evaluate(() => !!document.activeElement.closest('[data-control=TextColor]'))) || s.focus(), 'the focus stays at the control');
    await until(async () => (await s.css('#title', 'color')) === 'rgb(1, 2, 3)', 'changed all the same');
    await s.id('manual-not-changed').waitFor({ state: 'detached' });
    assert.equal(await s.changes(), 1);
    assert.equal(await (await s.code('color')).inputValue(), 'rgb(1, 2, 3)', 'the field shows how it is written');
    await s.page.keyboard.press('Escape');
    // Changed again: still over the page's own.
    await s.style('color', 'rgb(7, 8, 9)');
    await until(async () => (await s.css('#title', 'color')) === 'rgb(7, 8, 9)', 'changed again');
    await s.id('manual-save').click();
    await s.has('color: rgb(7, 8, 9) !important');
    await until(async () => (await s.css('#title', 'color')) === 'rgb(7, 8, 9)', 'the page saved');
    // One property back to what it was: the focus stays on its field.
    await s.settled();
    await s.view('props');
    await s.id('manual-prop-letter-spacing').fill('3px');
    await s.id('manual-prop-letter-spacing').press('Enter');
    await s.id('manual-style-reset-letter-spacing').click();
    await until(async () => (await s.focus()) === 'manual-prop-letter-spacing' || s.focus(), 'the focus stays at the property');
    assert.equal(await s.changes(), 0);
  },

  /** Save pressed while the page loads again, and another file shown before
   * the page said whether it follows the style: the file of the press is
   * written, whatever shows by then. */
  async saveleft(s) {
    await s.edit();
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.settled();
    await s.pick('#other', 'h1');
    // The same change of the element with the same path: not to be mistaken
    // for the one of the press.
    await s.style('color', 'rgb(1, 2, 3)');
    await until(async () => (await s.changes()) === 1, 'a change of the other file');
    const other = s.file('other.html');
    await s.open('index.html');
    await s.frame.locator('#title').waitFor();
    await s.settled();
    await s.pick('#title', 'h1');
    // The page loads again and has no key yet: it answers nothing.
    const key = await s.hold(/\/edit-keys\//);
    s.write('index.html', s.file().replace('First words.', 'Their words.'));
    await key.sent();
    await s.style('color', 'rgb(1, 2, 3)');
    const from = s.writes.length;
    await s.id('manual-save').click();
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.has('<h1 id="title" style="color: rgb(1, 2, 3)">');
    key.release();
    await until(async () => (await s.changes()) === 1 || s.changes(), 'the change of the other file');
    await sleep(500);
    assert.equal(s.file('other.html'), other, 'a file was written whose Save was not pressed');
    assert.deepEqual(s.writes.slice(from).map((w) => w.file), ['index.html']);
    await s.open('index.html');
    await s.frame.locator('#title').waitFor();
    await s.settled();
    await until(async () => (await s.changes()) === 0 || s.changes(), 'the change saved is no change');
  },

  /** A Save is written, and the page is read again before the app hears that
   * it was: what is typed meanwhile is a change like any other. */
  async readfirst(s) {
    await s.edit();
    await s.pick('.leaf', 'p');
    await s.style('font-size', '30px');
    let answer;
    const answered = new Promise((r) => { answer = r; });
    await s.page.route(/\/source-edits$/, async (route) => {
      const response = await route.fetch();
      await answered;
      await route.fulfill({ response });
    }, { times: 1 });
    await s.view('attributes');
    const read = s.page.waitForResponse(async (r) => /\/source-element$/.test(r.url()) && panelRead(r.request()) && (await r.text()).includes('font-size'));
    await s.id('manual-save').click();
    await s.has('<p class="leaf" style="font-size: 30px">');
    await s.id('manual-attributes').fill('{"class":"leaf big","style":"font-size: 30px"}');
    await read;
    await sleep(100);
    answer();
    await until(async () => (await s.changes()) === 1 || s.changes(), 'the attributes typed are a change');
    await s.id('manual-save').click({ timeout: 5000 });
    await s.has('class="leaf big"');
    assert.equal(await s.id('manual-doubt').count(), 0, 'its own write taken for another\'s');
    // Another file is not the one written: it waits for nothing, with a style
    // tried on it before and new HTML on its way to the first one.
    await s.settled();
    await s.open('other.html');
    await s.pick('#other', 'h1');
    await s.style('color', 'rgb(4, 5, 6)');
    await until(async () => (await s.css('#other', 'color')) === 'rgb(4, 5, 6)', 'a style on the other file');
    await s.open('index.html');
    await s.frame.locator('#title').waitFor();
    await s.settled();
    await s.pick('#title', 'h1');
    await s.view('html');
    let late;
    const gate = new Promise((r) => { late = r; });
    await s.page.route(/\/source-edits$/, async (route) => {
      const response = await route.fetch();
      await gate;
      await route.fulfill({ response });
    }, { times: 1 });
    await s.id('manual-html').fill('<h1 id="title">Tea shop</h1>');
    await s.id('manual-save').click();
    await s.has('Tea shop');
    await s.open('other.html');
    await until(async () => (await s.css('#other', 'color')) === 'rgb(4, 5, 6)', 'its style back');
    await s.pick('#other', 'h1');
    assert.ok(await s.id('manual-save').isDisabled(), 'the first write still on its way');
    late();
    await until(async () => s.id('manual-save').isEnabled(), 'Save on again');
  },

  /** Another element picked while Save waits for the page: what is written
   * is what there was at the press, on the elements it was for. A page that
   * says nothing holds a Save for a moment only, and a style that it does not
   * follow is not written, and that is said. */
  async savepress(s) {
    s.write('index.html', PAGE.replace('.card{', '.leaf{color:rgb(9, 9, 9)!important}.card{'));
    await until(async () => (await s.css('.leaf', 'color')) === 'rgb(9, 9, 9)', 'the new page');
    await s.settled();
    await s.edit();
    await s.view('layers');
    const layer = (text) => s.page.getByTestId('manual-layer').filter({ hasText: text }).first();
    /** The page loads again, and has no key until the gate opens. */
    const loading = async (from, to) => {
      const key = await s.hold(/\/edit-keys\//);
      s.write('index.html', s.file().replace(from, to));
      await key.sent();
      return key;
    };
    await s.pick('#link', 'a');
    let key = await loading('First words.', 'Their words.');
    await s.id('manual-href').fill('menu.html');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.view('layers');
    await s.id('manual-save').click();
    await layer('Second words.').click();
    key.release();
    await s.has('<a id="link" href="menu.html" style="color: rgb(1, 2, 3)">');
    await until(async () => (await s.changes()) === 0 || s.changes(), 'all of it saved');
    assert.ok(s.file().includes('<p>Second words.</p>'), 'the element picked since was written');
    await s.settled();
    // The page never says: 3 s at most.
    await s.pick('#title', 'h1');
    key = await loading('Third words.', 'Last words.');
    await s.style('color', 'rgb(4, 5, 6)');
    const start = Date.now();
    await s.id('manual-save').click();
    await s.has('<h1 id="title" style="color: rgb(4, 5, 6)">');
    assert.ok(Date.now() - start < 6000, `${Date.now() - start} ms`);
    key.release();
    await s.settled();
    // Nothing of a Save is written: said, with the element, as it is not the
    // one picked any more.
    await s.pick('.leaf', 'p');
    const file = () => s.file();
    key = await loading('Their words.', 'Some words.');
    const before = file();
    await s.style('color', 'rgb(7, 8, 9)');
    await s.view('layers');
    await s.id('manual-save').click();
    await layer('Second words.').click();
    key.release();
    await s.id('manual-error').getByText('The page keeps the old value').waitFor();
    assert.equal(await s.id('manual-other').innerText(), '<p>');
    assert.equal(file(), before, 'a style with no effect was written');
    await s.id('manual-other').click();
    await s.all(false);
    await s.id('manual-change-it').click();
    await s.id('manual-error').waitFor({ state: 'detached' });
    await s.id('manual-save').click();
    await s.has('<p class="leaf" style="color: rgb(7, 8, 9) !important">');
  },

  /** Undo pressed, and another file shown before the step went: no other
   * file changes, and the press that did nothing says so. */
  async undoleft(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-save').click();
    await s.has('rgb(1, 2, 3)');
    await s.settled();
    await s.style('font-size', '50px');
    const [mine, other] = [s.file().replace('First words.', 'Their words.'), s.file('other.html')];
    const key = await s.hold(/\/edit-keys\//);
    s.write('index.html', mine);
    await key.sent();
    await s.id('manual-undo').click();
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.id('notice').getByText('index.html').waitFor();
    key.release();
    await s.settled();
    assert.deepEqual([s.file(), s.file('other.html')], [mine, other]);
    await s.pick('#other', 'h1');
    await s.style('color', 'rgb(4, 5, 6)');
    await until(async () => s.id('manual-save').isEnabled(), 'Save on again');
  },

  /** New HTML with another text, and a style on the same element: the HTML is
   * written, and the style stays a change, also where the page loads again
   * before the app hears of the write. */
  async htmlstyle(s) {
    await s.edit();
    for (const [late, text] of [[false, 'Tea shop'], [true, 'Tea room']]) {
      await s.pick('#title', 'h1');
      await s.view('html');
      await s.id('manual-html').fill(`<h1 id="title">${text}<script>1</script></h1>`);
      await s.all(false);
      const color = late ? 'rgb(4, 5, 6)' : 'rgb(1, 2, 3)';
      await s.style('color', color);
      assert.equal(await s.changes(), 2, text);
      let answer = () => {};
      if (late) {
        const answered = new Promise((r) => { answer = r; });
        await s.page.route(/\/source-edits$/, async (route) => {
          const response = await route.fetch();
          await answered;
          await route.fulfill({ response });
        }, { times: 1 });
      }
      const key = s.page.waitForResponse(/\/edit-keys\//);
      await s.id('manual-save').click();
      await s.has(`<h1 id="title">${text}<script>1</script></h1>`);
      if (late) {
        await key;
        await sleep(400);
        answer();
      }
      await s.frame.locator('#title', { hasText: text }).waitFor();
      await s.settled();
      await until(async () => (await s.changes()) === 1 || s.changes(), `${text}: the style is still a change`);
      await until(async () => (await s.css('#title', 'color')) === color, `${text}: the style on the page`);
      assert.equal(await s.id('tool-status').count(), 0, `${text}: a change dropped`);
      await s.id('manual-save').click();
      await s.has(`<h1 id="title" style="color: ${color}">${text}`);
      await s.settled();
      s.write('index.html', PAGE);
      await s.frame.locator('#title', { hasText: 'Tea house' }).waitFor();
      await s.settled();
    }
  },

  /** A style tried on an element, on one in it, on one around it or on one
   * beside it, and new HTML saved: the style goes with its element, by the
   * name that one has then, over the Save, its Undo and its Redo. Only where
   * the element went is it dropped, and that is said. */
  async htmlkeeps(s) {
    const color = 'rgb(1, 2, 3)';
    const card = (inner) => `<div class="card">${inner}</div>`;
    const [green, leaf] = ['<h2>Green tea</h2>', '<p class="leaf">Fresh leaf.</p>'];
    // What has the style, its tag, what is typed over, its tag and its HTML
    // then; the element that has the style after it, or none.
    const cases = {
      'its text, class and a child': ['#title', 'h1', '#title', 'h1', '<h1 id="title" class="big">Tea <b>shop</b></h1>', '#title'],
      'its tag': ['#title', 'h1', '#title', 'h1', '<h2 id="title">Tea house</h2>', 'h2#title'],
      'the text of one in it': ['.card h2', 'h2', '.card', 'div', card(`<h2>Black tea</h2>${leaf}`), '.card h2'],
      'the tag around it, and one more before it': ['.leaf', 'p', '.card', 'div', `<section class="card"><p>New</p>${green}${leaf}</section>`, 'section .leaf'],
      'the text and tag of one in it': ['.card', 'div', '.card h2', 'h2', '<h3>Black tea</h3>', '.card'],
      'the tag of one beside it': ['body > p:nth-of-type(2)', 'p', 'body > p:nth-of-type(1)', 'p', '<div id="first">First words.</div>', '#first + p'],
      'one in it gone, and one like it at the end': ['.card h2', 'h2', '.card', 'div', card(`${leaf}<h2>Black tea</h2>`), null],
    };
    const start = async () => {
      s.write('index.html', PAGE);
      await s.settled();
    };
    await s.edit();
    for (const [what, [styled, tag, typed, typedTag, html, after]] of Object.entries(cases)) {
      const press = async (selector, name) => {
        await s.frame.locator(selector).first().click(selector === '.card' ? { position: { x: 4, y: 4 } } : {});
        await s.picked(name);
        await sleep(150);
      };
      // One in it, or it: the Save leaves the style out. Any other one goes
      // with the Save, so there it is tried after it.
      const inside = await s.frame.locator(styled).first().evaluate((e, out) => e.closest(out) !== null, typed);
      if (inside) {
        await press(styled, tag);
        await s.style('color', color);
      }
      await press(typed, typedTag);
      await s.view('html');
      await s.id('manual-html').fill(html);
      await s.all(false);
      const colored = () => s.frame.locator('body *').evaluateAll((all) => all.filter((e) => e.style.color).map((e) => e.outerHTML));
      const kept = async (step, selector) => {
        await s.settled();
        await until(async () => (await s.changes()) === 1 || s.changes(), `${what}, ${step}: the style is still a change`);
        await until(async () => (await s.css(selector, 'color')) === color || s.css(selector, 'color'), `${what}, ${step}: the style on its element`);
        assert.equal((await colored()).length, 1, `${what}, ${step}: ${await colored()}`);
        assert.equal(await s.id('tool-status').count(), 0, `${what}, ${step}: a change dropped`);
      };
      await s.id('manual-save').click();
      await s.has(html);
      if (after) {
        if (!inside) {
          await s.settled();
          await s.frame.locator(after).first().click(after === '.card' ? { position: { x: 4, y: 4 } } : {});
          await sleep(150);
          await s.style('color', color);
        }
        await kept('Save', after);
        await s.id('manual-undo').click();
        await until(async () => s.file() === PAGE, `${what}: undone`);
        await kept('Undo', styled);
        await s.id('manual-redo').click();
        await s.has(html);
        await kept('Redo', after);
        // The strip takes it for a change of that element, and Save writes it there.
        await s.frame.locator(after).first().click(after === '.card' ? { position: { x: 4, y: 4 } } : {});
        await until(async () => (await (await s.field('color')).inputValue()) === color || (await s.field('color')).inputValue(), `${what}: the field of its element`);
        await s.all(false);
        await s.id('manual-save').click();
        await until(async () => (await s.changes()) === 0 || s.changes(), `${what}: saved`);
        await s.settled();
        assert.equal(await s.frame.locator(after).first().getAttribute('style'), `color: ${color}`, what);
        assert.equal(s.file().split(' style=').length, 2, `${what}: ${s.file()}`);
      } else {
        await s.settled();
        await s.id('tool-status').waitFor();
        assert.equal(await s.changes(), 0, what);
        assert.deepEqual(await colored(), [], `${what}: the style on another element`);
      }
      await start();
    }
    // One above it goes and comes back, and one in it.
    for (const [styled, tag, gone, after] of [
      ['body > p:nth-of-type(3)', 'p', 'body > p:nth-of-type(1)', 'body > p:nth-of-type(2)'],
      ['.card', 'div', '.leaf', '.card'],
    ]) {
      await s.frame.locator(styled).click(tag === 'div' ? { position: { x: 4, y: 4 } } : {});
      await s.picked(tag);
      await s.style('color', color);
      await s.pick(gone, 'p');
      await s.id('manual-delete').click();
      await until(async () => s.file() !== PAGE, 'deleted');
      for (const [step, at] of [['Delete', after], ['Undo', styled]]) {
        if (step === 'Undo') {
          await s.id('manual-undo').click();
          await until(async () => s.file() === PAGE, 'the delete undone');
        }
        await s.settled();
        await until(async () => (await s.css(at, 'color')) === color || s.css(at, 'color'), `${step} of ${gone}: the style on its element`);
        assert.equal(await s.changes(), 1, `${step} of ${gone}`);
      }
      await s.id('manual-discard').click();
      await until(async () => (await s.changes()) === 0, 'discarded');
    }
    // Named by its own `data-od-id`, its name does not say that it is in the
    // card: it is not written under the new HTML, where it would be lost.
    s.write('index.html', PAGE.replace(green, '<h2 data-od-id="green">Green tea</h2>'));
    await s.settled();
    await s.pick('.card h2', 'h2');
    await s.style('color', color);
    await s.frame.locator('.card').click({ position: { x: 4, y: 4 } });
    await s.picked('div');
    await s.view('html');
    await s.id('manual-html').fill(card(`<h2 data-od-id="green">Black tea</h2>${leaf}`));
    await s.id('manual-save').click();
    await s.has('Black tea');
    await s.settled();
    await until(async () => (await s.changes()) === 1 || s.changes(), 'a style under the new HTML is still a change');
    await s.id('manual-save').click();
    await s.has(`<h2 data-od-id="green" style="color: ${color}">Black tea</h2>`);
  },

  /** Several changes at once and in a row: each goes by the names of then. */
  async htmlnames(s) {
    const color = 'rgb(1, 2, 3)';
    const typeHtml = async (selector, tag, html) => {
      await s.pick(selector, tag);
      await s.view('html');
      await s.id('manual-html').fill(html);
      await s.all(false);
    };
    const kept = async (selector, step, n = 1) => {
      await s.settled();
      await until(async () => (await s.changes()) === n || s.changes(), `${step}: the changes left`);
      await until(async () => (await s.css(selector, 'color')) === color || s.css(selector, 'color'), `${step}: the style on ${selector}`);
      assert.equal(await s.id('tool-status').count(), 0, `${step}: a change dropped`);
    };
    const history = async (button, done) => {
      await s.id(button).click();
      await until(async () => done(s.file()) || s.file(), button);
    };
    await s.edit();
    // One Save: another tag, a style after it that is written, and a style on
    // that element, left out and kept.
    await s.pick('body > p:nth-of-type(2)', 'p');
    await s.style('color', 'rgb(9, 9, 9)');
    await s.pick('body > p:nth-of-type(1)', 'p');
    await s.style('color', color);
    await typeHtml('body > p:nth-of-type(1)', 'p', '<h2>First words.</h2>');
    await s.id('manual-save').click();
    await s.has('<h2>First words.</h2>');
    await s.has('<p style="color: rgb(9, 9, 9)">Second words.</p>');
    await kept('body > h2', 'one Save');
    const first = s.file();
    // A second step that names the same element otherwise, both undone. The
    // style is tried after them: a Save would write it.
    await s.id('manual-discard').click();
    await until(async () => (await s.changes()) === 0, 'discarded');
    await typeHtml('#title', 'h1', '<h2 id="title">Tea house</h2>');
    await s.id('manual-save').click();
    await s.has('<h2 id="title">Tea house</h2>');
    await s.settled();
    await s.pick('body > h2:nth-of-type(2)', 'h2');
    await s.style('color', color);
    await kept('body > h2:nth-of-type(2)', 'a second step');
    const second = s.file();
    await history('manual-undo', (f) => f === first);
    await kept('body > h2', 'one undone');
    await history('manual-undo', (f) => f === PAGE);
    await kept('body > p:nth-of-type(1)', 'both undone');
    await history('manual-redo', (f) => f === first);
    await history('manual-redo', (f) => f === second);
    await kept('body > h2:nth-of-type(2)', 'both redone');
    await s.id('manual-discard').click();
    s.write('index.html', PAGE);
    await s.settled();
    // An address typed for an element, and one above it gets another tag: it
    // is written on the next Save.
    await s.pick('body > p:nth-of-type(3)', 'p');
    await s.view('attributes');
    await s.id('manual-attributes').fill('{"title":"Third"}');
    await s.all(false);
    await typeHtml('body > p:nth-of-type(1)', 'p', '<div>First words.</div>');
    await s.pick('body > p:nth-of-type(2)', 'p');
    await s.id('manual-save').click();
    await s.has('<div>First words.</div>');
    await s.has('<p title="Third">Third words.</p>');
    await s.settled();
    // The element picked goes by its name of now.
    await until(async () => (await s.id('manual-read-error').count()) === 0, 'the picked element is read');
    await s.style('color', color);
    await s.id('manual-save').click();
    await s.has(`<p style="color: ${color}">Second words.</p>`);
    s.write('index.html', PAGE);
    await s.settled();
    // A delete whose answer comes after the page has loaded again.
    await s.pick('body > p:nth-of-type(3)', 'p');
    await s.style('color', color);
    await s.pick('body > p:nth-of-type(1)', 'p');
    let release = () => {};
    let answered = () => {};
    const done = new Promise((r) => { answered = r; });
    await s.page.route(/\/source-edits$/, async (route) => {
      const response = await route.fetch();
      answered();
      await new Promise((r) => { release = r; });
      await route.fulfill({ response });
    }, { times: 1 });
    await s.id('manual-delete').click();
    await done;
    await s.frame.locator('p', { hasText: 'First words.' }).waitFor({ state: 'detached' });
    await sleep(400);
    release();
    await kept('body > p:nth-of-type(2)', 'a late answer');
  },

  /** The page loads and the element is read after a Save wrote it, before the
   * answer of that Save comes: nothing is left to save, and the fields show
   * what the file has. */
  async savedread(s) {
    await s.edit();
    await s.pick('#link', 'a');
    await s.view('attributes');
    const field = s.id('manual-attributes');
    const typed = { ...JSON.parse(await field.inputValue()), title: 'Menu' };
    await field.fill(JSON.stringify(typed));
    await s.all(false);
    await s.id('manual-href').fill('menu.html');
    let release;
    const gate = new Promise((r) => { release = r; });
    await s.page.route(/\/source-edits$/, async (route) => {
      const response = await route.fetch();
      await gate;
      await route.fulfill({ response });
    });
    const read = s.page.waitForResponse(async (r) => /\/source-element$/.test(r.url()) && panelRead(r.request()) && /menu\.html/.test(await r.text()));
    await s.id('manual-save').click();
    await read;
    await sleep(300);
    release();
    await s.id('manual-saved').waitFor({ timeout: 5000 }).catch(async () => { throw new Error(`${await s.changes()} left to save`); });
    await s.settled();
    assert.equal(await s.changes(), 0);
    // Changed again, the JSON holds the link that was written.
    await s.view('attributes');
    const now = JSON.parse(await field.inputValue());
    assert.equal(now.href, 'menu.html');
    await field.fill(JSON.stringify({ ...now, title: 'Our menu' }));
    await s.id('manual-save').click();
    await s.has('title="Our menu"');
    await s.has('href="menu.html"');
  },

  /** A text typed, a link and a size changed on one element while the page has
   * no key yet, and Save pressed: all of it is written, and nothing fails. */
  async typedload(s) {
    await s.edit();
    await s.pick('#link', 'a');
    const key = await s.hold(/\/edit-keys\//);
    s.write('index.html', s.file().replace('First words.', 'Their words.'));
    await key.sent();
    await s.frame.locator('p', { hasText: 'Their words.' }).waitFor();
    await s.id('manual-href').fill('menu.html');
    await s.style('font-size', '30px');
    await s.retype('#link');
    await s.page.keyboard.type('See the menu');
    await s.id('manual-save').click();
    await sleep(300);
    key.release();
    await s.has('>See the menu</a>');
    await s.has('<a id="link" href="menu.html" style="font-size: 30px">See the menu</a>');
    await until(async () => (await s.changes()) === 0 || s.changes(), 'all of it saved');
    assert.equal(await s.id('manual-error').count(), 0, 'Save said that it failed');
  },

  /** HTML typed for an element, then a text typed in that element in the page:
   * the HTML holds the text of before, so Save writes it neither before the
   * page answers nor after, nor when it is pressed again: the text stays. */
  async htmltext(s) {
    await s.edit();
    const typeHtml = async (selector, tag, html, at) => {
      await s.frame.locator(selector).click(at ? { position: at } : {});
      await s.picked(tag);
      await s.view('html');
      await s.id('manual-html').fill(html);
      await s.all(false);
    };
    // Pressed twice: the second time all that was written is known.
    const refused = async (label, text) => {
      for (const press of ['Save', 'Save again']) {
        const answer = s.page.waitForResponse((r) => /\/source-edits$/.test(r.url()) && (r.request().postData() ?? '').includes('outerHtml'));
        await s.id('manual-save').click();
        if (press === 'Save') await label.meanwhile?.();
        assert.equal((await answer).status(), 409, `${label.name}, ${press}: the HTML was written`);
        await s.id('manual-error').waitFor();
        await sleep(200);
        assert.ok(s.file().includes(text), `${label.name}, ${press}: the text typed went: ${s.file()}`);
        assert.ok(!s.file().includes('class="big"'), `${label.name}, ${press}`);
        assert.ok((await s.changes()) >= 1, `${label.name}, ${press}: the HTML is still a change`);
      }
      await s.id('manual-discard').click();
      await until(async () => (await s.changes()) === 0, 'discarded');
      s.write('index.html', PAGE);
      await s.settled();
      await s.frame.locator('#title', { hasText: 'Tea house' }).waitFor();
    };
    const html = '<h1 id="title" class="big">Tea house</h1>';
    // Save pressed while the text is typed: whichever of the two is written
    // first, the text is there after both.
    await typeHtml('#title', 'h1', html);
    await s.retype('#title');
    await s.page.keyboard.type('Coffee house');
    await s.id('manual-save').click();
    await s.has('Coffee house</h1>');
    await s.settled();
    assert.ok(s.file().includes('Coffee house</h1>'), `at once: the text typed went: ${s.file()}`);
    if ((await s.changes()) > 0) await s.id('manual-discard').click();
    s.write('index.html', PAGE);
    await s.settled();
    // The element is still picked, or another one is.
    for (const other of [false, true]) {
      await typeHtml('#title', 'h1', html);
      await s.retype('#title');
      await s.page.keyboard.type('Coffee house');
      await s.page.keyboard.press('Enter');
      await s.has('Coffee house</h1>');
      if (other) await s.pick('#link', 'a');
      await refused({ name: other ? 'another picked' : 'still picked' }, '<h1 id="title">Coffee house</h1>');
    }
    // In one inside it, with and without an id of the one around.
    await typeHtml('.card', 'div', '<div class="card" title="x"><h2>Green tea</h2><p class="big">Fresh leaf.</p></div>', { x: 4, y: 4 });
    await s.retype('.card h2');
    await s.page.keyboard.type('Black tea');
    await s.page.keyboard.press('Enter');
    await s.has('Black tea</h2>');
    await s.pick('#link', 'a');
    await refused({ name: 'one inside it' }, '<h2>Black tea</h2>');
    // The page has no key yet, and Save waits to hear of a style: the text is
    // written first, then the Save comes to its turn.
    await typeHtml('#title', 'h1', html);
    await s.pick('#link', 'a');
    const key = await s.hold(/\/edit-keys\//);
    s.write('index.html', PAGE.replace('First words.', 'Their words.'));
    await key.sent();
    await s.frame.locator('p', { hasText: 'Their words.' }).waitFor();
    await s.style('color', 'rgb(1, 2, 3)');
    await s.retype('#title');
    await s.page.keyboard.type('Coffee house');
    const meanwhile = async () => { await sleep(300); key.release(); };
    await refused({ name: 'the page loads', meanwhile }, '<h1 id="title">Coffee house</h1>');
    // HTML typed after the text holds it, and is written.
    await s.retype('#title');
    await s.page.keyboard.type('Coffee house');
    await s.page.keyboard.press('Enter');
    await s.has('Coffee house</h1>');
    await s.settled();
    await s.frame.locator('#title').click();
    await s.picked('h1');
    await s.view('html');
    await until(async () => (await s.id('manual-html').inputValue()).includes('Coffee house') || s.id('manual-html').inputValue(), 'the HTML of now');
    await s.id('manual-html').fill('<h1 id="title" class="big">Coffee house</h1>');
    await s.id('manual-save').click();
    await s.has('<h1 id="title" class="big">Coffee house</h1>');
  },

  /** HTML typed for an element, then anything in it changed: words added at
   * the end of a long text, an image, other HTML in it, by the user or by an
   * agent. The HTML holds what was there before, so Save does not write it.
   * Alone, or with another card that reads the same (#721). */
  async htmlover(s) {
    const { LONG, card, big, twinPage, typeHtml, typeCard, retext, save, removeImage } = overTools(s);
    const upload = async () => {
      await s.pick('main img', 'img');
      await s.id('manual-image-input').setInputFiles({ name: 'new.png', mimeType: 'image/png', buffer: PNG });
      await until(async () => /<main>.*src="[^"]*new[^"]*\.png"/.test(s.file()) || s.file(), 'the image written');
    };
    let first = true;
    for (const twin of [false, true]) {
      const page = twinPage(twin);
      for (const [name, change] of [
        ['words added to a long text', async () => {
          await typeHtml('main .long', 'p', `<p class="long big">${LONG}</p>`);
          await retext('main .long', `${LONG} Come and taste it.`);
        }],
        ['words added to the last text of it', async () => {
          await typeCard();
          await retext('main .leaf', 'Fresh leaf. Picked today.');
        }],
        ['its image deleted', async () => { await typeCard(); await removeImage(); }],
        ['its image uploaded', async () => { await typeCard(); await upload(); }],
        ['HTML of an image, and that image uploaded', async () => {
          await typeHtml('main img', 'img', '<img src="logo.png" width="60" height="40" alt="Cup" class="big">');
          await upload();
        }],
        ['HTML of one in it saved', async () => {
          await typeHtml('main h2', 'h2', '<h2 title="tip">Green tea</h2>');
          await typeHtml('main .card', 'div', card.replace('<h2>', '<h2 class="new">'), { x: 4, y: 4 });
          assert.equal(await save(), 200);
          await s.has('<h2 class="new">Green tea</h2>');
        }],
        ['an image put there by an agent', async () => {
          await typeCard();
          await s.pick('#link', 'a');
          s.write('index.html', s.file().replace('logo.png', 'agent.png'));
          await s.frame.locator('main img[src="agent.png"]').waitFor({ state: 'attached' });
        }],
      ]) {
        const label = `${name}, ${twin ? 'two alike' : 'one'}`;
        s.write('index.html', page);
        await until(async () => (await s.frame.locator('main .card').count()) === 1 && (await s.frame.locator('aside').count()) === (twin ? 1 : 0), `${label}: the page`);
        await s.settled();
        if (first) await s.edit();
        first = false;
        await change();
        await s.settled();
        const left = s.file();
        assert.notEqual(left, page, label);
        for (const press of ['Save', 'Save again']) {
          assert.equal(await save(), 409, `${label}, ${press}: the HTML was written: ${s.file()}`);
          await s.id('manual-error').waitFor();
          assert.equal(await s.id('manual-retry').count(), 0, `${label}, ${press}: Try again, which is refused again`);
          assert.equal(s.file(), left, `${label}, ${press}`);
          assert.equal(await s.changes(), 1, `${label}, ${press}: the HTML is still a change`);
        }
        await s.id('manual-discard').click();
        await until(async () => (await s.changes()) === 0, `${label}: discarded`);
      }
      // Undone, the source is what the HTML was made from: Save writes it.
      s.write('index.html', page);
      await s.frame.locator('main img[src="logo.png"]').waitFor({ state: 'attached' });
      await s.settled();
      await typeCard();
      await removeImage();
      await s.settled();
      await s.id('manual-undo').click();
      await until(async () => s.file() === page || s.file(), 'the delete undone');
      await s.settled();
      assert.equal(await save(), 200, `undone, twin=${twin}: refused`);
      await until(async () => s.file() === page.replace(card, big) || s.file(), 'the HTML written');
      await s.settled();
    }
  },

  /** HTML typed on while a Save of it is on its way, another element picked,
   * and the card changed once that is saved: the HTML holds what was there
   * before that change, so the next Save does not write it. With no change
   * it does. Alone, or with another card that reads the same (#721). */
  async htmlflight(s) {
    const { card, twinPage, typeHtml, retext, save, removeImage } = overTools(s);
    const one = card.replace('<h2>', '<h2 title="one">');
    const two = card.replace('<h2>', '<h2 title="one two">');
    const wrong = [];
    let first = true;
    for (const twin of [false, true]) {
      for (const [name, change] of [
        ['its image deleted', removeImage],
        ['words added to it', () => retext('main .leaf', 'Fresh leaf. Picked today.')],
        ['nothing', null],
      ]) {
        const label = `${name}, ${twin ? 'two alike' : 'one'}`;
        s.write('index.html', twinPage(twin));
        await until(async () => (await s.frame.locator('main h2:not([title])').count()) === 1 && (await s.frame.locator('main img').count()) === 1 && (await s.frame.locator('aside').count()) === (twin ? 1 : 0), `${label}: the page`);
        await s.settled();
        if (first) await s.edit();
        first = false;
        await typeHtml('main .card', 'div', one, { x: 4, y: 4 });
        const saving = await s.hold(/\/source-edits$/);
        await s.id('manual-save').click();
        await saving.sent();
        await s.view('html');
        await s.id('manual-html').fill(two);
        await s.all(false);
        await s.pick('main img', 'img');
        saving.release();
        await s.has('<h2 title="one">');
        await s.settled();
        assert.equal(await s.changes(), 1, `${label}: the HTML typed on is a change`);
        if (change) await change();
        await s.settled();
        const left = s.file();
        const status = await save();
        if (!change) {
          assert.equal(status, 200, `${label}: refused`);
          await until(async () => s.file() === twinPage(twin).replace(card, two) || s.file(), `${label}: written`);
          await s.settled();
          continue;
        }
        if (status !== 409 || s.file() !== left) {
          wrong.push(`${label}: ${status}`);
          await s.settled();
          continue;
        }
        await s.id('manual-error').waitFor();
        assert.equal(await s.id('manual-retry').count(), 0, `${label}: Try again, which is refused again`);
        assert.equal(await s.changes(), 1, `${label}: the HTML is still a change`);
        await s.id('manual-discard').click();
        await until(async () => (await s.changes()) === 0, `${label}: discarded`);
      }
    }
    // The new HTML has the id of the card twice, so the answer does not tell
    // where the card is. The HTML typed on is still made from that Save: not
    // from the page that the agent wrote back, nor from the one with no image.
    const name = 'an id that is there twice';
    const [plain, twice] = ['<h2>', '<h2 data-od-id="x">'].map((h2) => card.replace('class="card"', 'class="card" data-od-id="x"').replace('<h2>', h2));
    const page = twinPage(false).replace(card, plain);
    s.write('index.html', page);
    await s.frame.locator('main div[data-od-id=x]').waitFor();
    await s.settled();
    await typeHtml('main .card', 'div', twice, { x: 4, y: 4 });
    const saving = await s.hold(/\/source-edits$/);
    await s.id('manual-save').click();
    await saving.sent();
    await s.view('html');
    await s.id('manual-html').fill(twice.replace('<h2 ', '<h2 title="two" '));
    await s.all(false);
    await s.pick('main img', 'img');
    saving.release();
    await s.has('<h2 data-od-id="x">');
    await s.settled();
    s.write('index.html', page);
    await until(async () => (await s.frame.locator('main h2:not([data-od-id])').count()) === 1, `${name}: the agent's page`);
    await s.settled();
    await removeImage();
    await s.settled();
    const left = s.file();
    const status = await save();
    if (status !== 409 || s.file() !== left) wrong.push(`${name}: ${status}`);
    assert.deepEqual(wrong, [], 'written over a change made after the HTML');
  },

  /** A Save of HTML is on its way while a colour is previewed or a ruler is
   * dragged, for the element or for one in it: the HTML typed on is kept and
   * written, and what only showed is in no write. */
  async previewflight(s) {
    const { card, twinPage, typeHtml, save } = overTools(s);
    const page = twinPage(false).replace('</style>', ':root{--sea:#0a5a8a}</style>');
    const start = page.replace('<main>', '<main class="m">').replace('class="m"', 'class="m" style="color: var(--sea)"');
    const [one, two] = ['one', 'one two'].map((title) => card.replace('<h2>', `<h2 title="${title}">`));
    let first = true;
    for (const how of ['a colour', 'the keys', 'a drag', 'a drag let go']) {
      s.write('index.html', start);
      await until(async () => (await s.frame.locator('main h2:not([title]):not([style])').count()) === 1, `${how}: the page`);
      await s.settled();
      if (first) { await s.wide(); await s.edit(); }
      first = false;
      const wrote = s.writes.length;
      await typeHtml('main .card', 'div', one, { x: 4, y: 4 });
      const saving = await s.hold(/\/source-edits$/);
      await s.id('manual-save').click();
      await saving.sent();
      await s.view('html');
      await s.id('manual-html').fill(two);
      await s.all(false);
      await s.pick('main h2', 'h2');
      const had = [await s.css('main h2', 'color'), await s.css('main h2', 'font-size')];
      const now = async () => [await s.css('main h2', 'color'), await s.css('main h2', 'font-size')];
      await until(async () => (await s.colors('color')).length > 1, `${how}: the colours of the page`);
      const other = (await s.colors('color')).find((n) => n !== 'sea');
      if (how === 'a colour') {
        await s.swatch('color', other).hover();
      } else if (how === 'the keys') {
        await s.swatch('color', 'sea').focus();
        await s.page.keyboard.press('ArrowRight');
      } else {
        await s.drag('font-size', 60, how === 'a drag');
      }
      await until(async () => String(await now()) !== String(had), `${how}: shown`);
      const kept = how === 'a drag let go' ? 2 : 1;
      await until(async () => (await s.changes()) === kept, `${how}: the changes before the answer`);
      saving.release();
      await s.has('<h2 title="one">');
      await s.settled();
      if (how === 'a drag') await s.page.mouse.up();
      await s.page.locator('.strip-kind').hover();
      if (how !== 'a drag let go') await until(async () => String(await now()) === String(had) || now(), `${how}: gone with the page`);
      assert.equal(s.file(), start.replace(card, one), `${how}: the Save on its way wrote more`);
      assert.equal(await s.changes(), kept, `${how}: the HTML typed on is lost`);
      assert.equal(await save(), 200, `${how}: refused`);
      await s.has('<h2 title="one two"');
      await s.settled();
      if (await s.changes()) {
        assert.equal(await save(), 200, `${how}: the size refused`);
        await until(async () => (await s.changes()) === 0, `${how}: all written`);
        await s.settled();
      }
      const size = s.file().match(/<h2 title="one two"(?: style="font-size: (\d+)px")?>/);
      assert.ok(size && Boolean(size[1]) === (kept === 2), `${how}: ${s.file().match(/<h2[^>]*>/)[0]}`);
      assert.equal(s.file().replace(/ style="font-size: \d+px"/, ''), start.replace(card, two), `${how}: the file`);
      assert.ok(!JSON.stringify(s.writes.slice(wrote)).includes('"color"'), `${how}: a colour written`);
    }
  },

  /** The chat hidden: "Show chat" is on no part of the strip, nor on the bar
   * above the page. Out of the mode it is in its corner. */
  async showchat(s) {
    const box = (locator) => locator.boundingBox();
    const button = s.id('show-chat');
    await s.id('conversation-menu').click();
    await s.id('collapse-chat').click();
    await button.waitFor();
    const corner = async (label) => {
      const [b, pane] = [await box(button), await box(s.id('preview-pane'))];
      assert.deepEqual([b.x - pane.x, pane.y + pane.height - b.y - b.height].map(Math.round), [12, 12], `${label}: out of its corner`);
    };
    const clear = async (label) => {
      await sleep(80);
      const b = await box(button);
      for (const part of ['.edit-strip', '.preview-top']) {
        const p = await box(s.page.locator(part));
        assert.ok(b.y + b.height <= p.y || b.y >= p.y + p.height, `${label}: ${JSON.stringify(b)} on ${part} ${JSON.stringify(p)}`);
      }
      const top = await button.evaluate((e) => {
        const r = e.getBoundingClientRect();
        return e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      });
      assert.ok(top, `${label}: covered`);
    };
    for (const [width, height, strip] of [[1360, 860, 134], [900, 600, 199]]) {
      await s.page.setViewportSize({ width, height });
      const size = `${width}×${height}`;
      await corner(size);
      await s.edit();
      await clear(`${size}, nothing picked`);
      await s.pick('#title', 'h1');
      const main = await box(s.page.locator('.edit-strip'));
      assert.ok(Math.abs(main.height - strip) <= 2, `${size}: the strip is ${main.height} px high`);
      await clear(size);
      await s.all();
      await clear(`${size}, all properties`);
      // Lines on top of it, as many as show at once.
      for (const open of [true, false]) {
        await s.all(open);
        for (let n = 1; n <= 3; n += 1) {
          await s.page.locator('.edit-strip').evaluate((strip) => {
            const lines = strip.querySelector('.strip-lines') ?? strip.insertAdjacentElement('afterbegin', Object.assign(document.createElement('div'), { className: 'strip-lines' }));
            lines.append(Object.assign(document.createElement('div'), { className: 'strip-line test-line', textContent: 'A line' }));
          });
          await clear(`${size}, ${open ? 'all properties, ' : ''}${n} lines`);
        }
        await s.page.screenshot({ path: `${OUT}edit-show-chat-${s.page.context().browser().browserType().name()}-${width}-${open ? 'all' : 'strip'}.png` });
        await s.page.locator('.test-line').evaluateAll((all) => all.forEach((e) => e.remove()));
      }
      await s.id('edit-mode').click();
      await s.id('manual-edit-panel').waitFor({ state: 'detached' });
      await corner(`${size}, the mode off`);
    }
    // The notes of a deck are under the strip.
    await s.open('deck.html');
    await s.id('deck-notes').click();
    await s.id('speaker-notes').waitFor();
    await s.settled();
    for (const [width, height] of [[1360, 860], [900, 600]]) {
      await s.page.setViewportSize({ width, height });
      await s.edit();
      const [strip, notes] = [await box(s.page.locator('.edit-strip')), await box(s.id('speaker-notes'))];
      assert.ok(notes.y >= strip.y + strip.height - 1, `the notes are at ${notes.y}`);
      await clear(`notes, ${width}`);
      await s.id('edit-mode').click();
      await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    }
    await s.id('deck-notes').click();
    await s.open('index.html');
    await s.frame.locator('#title').waitFor();
    await s.settled();
    // The chat over the preview: the strip is not at the bottom, and the
    // button stays where it is.
    await s.page.setViewportSize({ width: 700, height: 800 });
    const place = await box(button);
    await s.edit();
    await clear('700×800');
    assert.deepEqual(await box(button), place, '700×800: the button moved');
    // A terminal takes the place of the page and its strip.
    await s.page.setViewportSize({ width: 1360, height: 860 });
    await clear('wide again');
    await s.id('tab-launcher').click();
    await s.id('new-terminal').click();
    await s.id('terminal-tab').waitFor();
    await s.page.locator('.edit-strip').waitFor({ state: 'hidden' });
    await corner('a terminal');
    await s.open('index.html');
    await s.page.locator('.edit-strip').waitFor();
    await clear('the page again');
    // A notice of WebKit as the terminal goes, on the app of before too.
    s.errors.splice(0, s.errors.length, ...s.errors.filter((e) => !e.startsWith('ResizeObserver loop')));
    await button.click();
    await s.id('conversation-menu').waitFor();
    assert.equal(await button.count(), 0);
  },

  /** Inner space, one side after it, then Inner space back: Discard leaves
   * nothing of them on the page. A width the page works out is shown short. */
  async sides(s) {
    s.write('index.html', PAGE.replace('.card{padding:12px;', '#sec{padding:28px 40px 60px;width:33.3333%}.card{padding:12px;').replace('<p>First words.</p>', '<section id="sec"><h2>Part</h2></section>'));
    const paddings = () => s.frame.locator('#sec').evaluate((e) => getComputedStyle(e).padding);
    await until(async () => (await paddings()) === '28px 40px 60px', 'the new page');
    await s.settled();
    await s.edit();
    await s.frame.locator('#sec').click({ position: { x: 4, y: 4 } });
    await s.picked('section');
    await s.style('padding', '20px');
    await until(async () => (await paddings()) === '20px', 'Inner space');
    await s.style('padding-bottom', '9px');
    await until(async () => (await paddings()) === '20px 20px 9px', 'Space below');
    await s.view('props');
    assert.match(await s.id('manual-prop-width').inputValue(), /^\d+\.\d{1,2}px$/, 'the width shown');
    await s.id('manual-style-reset-padding').click();
    await until(async () => (await paddings()) === '28px 40px 9px' || paddings(), 'Space below stays');
    await s.id('manual-discard').click();
    await until(async () => (await paddings()) === '28px 40px 60px' || paddings(), 'all back');
    assert.equal(await s.changes(), 0);
  },

  /** "Mobile too": the page sets the property for a small screen, in the
   * page or in a stylesheet of the project. */
  async mobile(s) {
    s.write('style.css', '@media (max-width: 600px){#title{font-size:20px}}');
    s.write('index.html', PAGE.replace('<style>', '<link rel="stylesheet" href="style.css"><style>@media screen and (max-width:480px){.leaf{color:red}}@media print{#buy{color:red}}'));
    await s.frame.locator('link[href*="style.css"]').waitFor({ state: 'attached' });
    await s.settled();
    await s.edit();
    const said = s.id('manual-mobile-too');
    await s.pick('.leaf', 'p');
    assert.equal(await said.count(), 0, 'said before a change');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.page.locator('[data-control="TextColor"]').getByTestId('manual-mobile-too').waitFor();
    await s.style('font-size', '30px');
    await sleep(200);
    assert.equal(await said.count(), 1, 'said of a size with no rule');
    await s.pick('#buy', 'button');
    await s.style('color', 'rgb(1, 2, 3)');
    await sleep(200);
    assert.equal(await said.count(), 0, 'a rule for paper');
    await s.pick('#title', 'h1');
    await s.style('font-size', '40px');
    await s.page.locator('[data-control="TextSize"]').getByTestId('manual-mobile-too').waitFor();
  },

  /** The AI changes the page: the changes stay, and Save waits. No line on
   * top of the strip moves Save. */
  async ai(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    const save = s.id('manual-save');
    await s.style('color', 'rgb(1, 2, 3)');
    const at = await save.boundingBox();
    await s.id('composer').fill('slow please');
    await s.id('composer').press('Enter');
    await s.id('manual-ai-works').waitFor();
    await s.page.getByText('step1', { exact: false }).first().waitFor();
    await until(async () => save.isDisabled(), 'Save waits');
    assert.deepEqual(await save.boundingBox(), at, 'Save moved');
    assert.equal(s.writes.length, 0);
    assert.equal(await s.changes(), 1, 'the change went');
    await s.id('stop').click();
    await s.id('manual-ai-works').waitFor({ state: 'detached' });
    await until(async () => save.isEnabled(), 'Save on again');
    await save.click();
    await s.has('style="color: rgb(1, 2, 3)"');
  },

  /** One Save of all kinds of changes; one Undo takes them all. One that is
   * refused is named, and can go alone. */
  async batch(s) {
    await s.edit();
    await s.pick('#link', 'a');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-href').fill('menu.html');
    await s.view('attributes');
    await s.all(false);
    await s.pick('#pic', 'img');
    await s.id('manual-alt').fill('Our logo');
    // Attributes with a style of their own, and a style tried over them.
    await s.pick('.leaf', 'p');
    await s.view('attributes');
    await s.id('manual-attributes').fill('{"class":"leaf","style":"margin: 1px; opacity: 0.5"}');
    await s.all(false);
    await s.style('color', 'rgb(4, 5, 6)');
    assert.equal(await s.changes(), 5);
    const from = (await s.versions()).length;
    await s.id('manual-save').click();
    await s.has('<a id="link" href="menu.html" style="color: rgb(1, 2, 3)">');
    await s.has('alt="Our logo"');
    await s.has('<p class="leaf" style="margin: 1px; opacity: 0.5; color: rgb(4, 5, 6)">');
    assert.equal((await s.versions()).length, from + 1, 'one version');
    await until(async () => (await s.changes()) === 0, 'nothing left');
    await s.id('manual-saved').waitFor();
    await s.settled();
    await s.id('manual-undo').click();
    await until(async () => s.file() === PAGE, 'one Undo takes all');
    await s.settled();
    // The HTML of the card and a style of what is in it: the HTML first, the
    // style is kept.
    await s.pick('.leaf', 'p');
    await s.style('color', 'rgb(4, 5, 6)');
    await s.frame.locator('.card').click({ position: { x: 4, y: 4 } });
    await s.picked('div');
    await s.view('html');
    await s.id('manual-html').fill('<div class="card"><h2>Black tea</h2><p class="leaf">Fresh leaf.</p></div>');
    await s.pick('#title', 'h1');
    await s.all(false);
    await s.style('font-size', '50px');
    assert.equal(await s.changes(), 3);
    await s.id('manual-save').click();
    await s.has('<h2>Black tea</h2><p class="leaf">Fresh leaf.</p>');
    await s.has('<h1 id="title" style="font-size: 50px">');
    await until(async () => (await s.changes()) === 1 || s.changes(), 'the style in the card is kept');
    await s.settled();
    await s.id('manual-save').click();
    await s.has('<p class="leaf" style="color: rgb(4, 5, 6)">');
    await s.settled();
    // An agent changes one of two elements with a change: nothing is
    // written, that one is named, and the other is saved without it.
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(1, 1, 1)');
    await s.pick('#link', 'a');
    await s.id('manual-href').fill('mine.html');
    const mine = s.file().replace('Read the menu', 'Their menu');
    s.write('index.html', mine);
    await s.id('manual-save').click();
    await s.id('manual-error').waitFor();
    assert.equal(s.file(), mine, 'written in part');
    await until(async () => (await s.id('manual-other').innerText()) === '<a>' || s.id('manual-other').innerText(), 'the element refused named');
    await s.settled();
    await s.id('manual-other-discard').click();
    await until(async () => (await s.changes()) === 1 || s.changes(), 'the other change kept');
    await s.id('manual-save').click();
    await s.has('rgb(1, 1, 1)');
    assert.ok(s.file().includes('href="gone.html">Their menu'), 'the change let go was written');
  },

  /** Two cards of one name, only the second with a `<b>`, drawn again by a
   * script: the text typed in the `<b>` is undone while its page still
   * loads, and the style tried on the card stays (#716, review). */
  async quickdup(s) {
    const card = (inner) => `<div class="c" data-od-id="card">${inner}</div>`;
    const page = `<!doctype html><html><head><meta charset="utf-8"><style>p,b{display:block;padding:8px;margin:0}.c{border:1px solid #ccc;padding:14px;margin:6px}</style></head><body>
<h1>Shop</h1><div id="l">${card('<p>Lotus</p>')}${card('<p>Rose</p><b>Sale</b>')}</div>
<script>l.innerHTML=l.innerHTML;l.dataset.done=1</script></body></html>`;
    s.write('index.html', page);
    await s.frame.locator('#l[data-done]').waitFor();
    await s.settled();
    await s.edit();
    const second = s.frame.locator('.c').nth(1);
    const colour = () => second.evaluate((e) => getComputedStyle(e).color).catch((e) => e.message);
    await second.click({ position: { x: 5, y: 5 } });
    await s.picked('div');
    await s.style('color', 'rgb(0, 0, 200)');
    await until(async () => (await colour()) === 'rgb(0, 0, 200)', 'the style tried');
    const load = await s.hold(/[?&]key=load-/);
    await s.retype('b');
    await s.page.keyboard.type('Off');
    await s.page.keyboard.press('Enter');
    await s.has('<b>Off');
    await load.sent();
    await until(async () => !(await s.id('manual-undo').isDisabled()), 'Undo on');
    await s.id('manual-undo').click();
    await until(async () => s.file() === page, 'undone');
    load.release();
    await s.settled();
    await s.frame.locator('#l[data-done]').waitFor();
    await until(async () => (await colour()) === 'rgb(0, 0, 200)' || colour(), 'the style of the second card');
    assert.equal(await s.changes(), 1, 'the style was dropped');
    assert.notEqual(await s.css('.c >> nth=0', 'color'), 'rgb(0, 0, 200)', 'on the first card');
  },

  /** An icon a script makes, with text in it: not changed by hand, a
   * double-click too. */
  async madeicon(s) {
    s.write('index.html', `<!doctype html><html><body><h1>Shop</h1><svg id="own" width="80" height="30"><text id="t" x="4" y="20">Tea</text></svg><div id="m"></div>
<script>m.innerHTML = '<svg id="made" width="120" height="40"><text id="u" x="4" y="20">Made</text><foreignObject x="50" y="0" width="70" height="40"><p id="fo" xmlns="http://www.w3.org/1999/xhtml">In</p></foreignObject></svg>';</script></body></html>`);
    await s.frame.locator('#made').waitFor();
    await s.settled();
    await s.edit();
    const said = s.id('manual-not-in-source');
    for (const id of ['u', 'fo']) {
      await s.frame.locator(`#${id}`).click();
      await said.waitFor();
      await s.frame.locator(`#${id}`).dblclick();
      await sleep(250);
      assert.equal(await s.frame.locator('[contenteditable]').count(), 0, `#${id} typed in`);
      await s.pick('h1', 'h1');
      await said.waitFor({ state: 'detached' });
    }
    // The page's own: picked whole, and its text is typed in no more.
    await s.pick('#t', 'svg');
    assert.equal(await said.count(), 0);
  },
});

/** What may go wrong around it: the page moves while the source is read, the
 * file changes, another text failed too, the chat is not on screen. */
async function madeAtTheEdges(s, at, said, say) {
  const reads = /\/source-element$/;
  const load = async (title) => {
    await s.pick('#shop', 'h1');
    s.write('index.html', MADE.replace('Shop', title));
    await s.frame.locator('#shop', { hasText: title }).waitFor();
    await s.frame.locator('#add').waitFor();
    await s.settled();
  };
  // Another element is at the path for a moment when the answer comes: it is
  // not taken for the one asked about.
  await load('Moving');
  await s.frame.locator('body').evaluate((b) => b.insertAdjacentHTML('beforeend', '<h3 id="extra">Extra</h3>'));
  const read = await s.hold(reads);
  await s.frame.locator('#extra').click();
  await read.sent();
  await s.frame.locator('body').evaluate((b) => b.insertAdjacentHTML('afterbegin', '<h3 id="first">First</h3>'));
  read.release();
  await said.waitFor();
  await sleep(200);
  await s.frame.locator('#first').evaluate((e) => e.remove());
  await s.retype('#same');
  await s.page.keyboard.press('Escape');
  // An agent takes out the element being typed in before the source was
  // read: the file changed, so it is said as before, with Try again.
  await load('Agent');
  let release;
  const gate = new Promise((r) => { release = r; });
  await s.page.route(reads, async (route) => { await gate; await route.fallback(); });
  await s.retype('#same');
  await s.page.keyboard.type('Mine');
  s.write('index.html', MADE.replace('Shop', 'Agent').replace('<h3 id="same">Lotus</h3>', ''));
  await sleep(500); // the watcher told
  release();
  await s.page.keyboard.press('Enter');
  await s.id('text-edit-failed').getByText('Mine').waitFor();
  assert.equal(await s.id('text-edit-retry').count(), 1, `${at}: no Try again`);
  assert.equal(await s.id('text-edit-ask-ai').count(), 0, `${at}: taken for a text of the script`);
  await s.page.unroute(reads);
  await s.id('text-edit-discard').click();
  await s.frame.locator('#same').waitFor({ state: 'detached' });
  // Two texts not written, one that Try again can write.
  await load('Two');
  await s.page.route(/\/source-edits$/, (route) => route.abort(), { times: 1 });
  await s.retype('#shop');
  await s.page.keyboard.type('Two shops');
  await s.page.keyboard.press('Enter');
  await s.id('text-edit-retry').waitFor();
  const late = await s.hold(reads, panelRead);
  await s.frame.locator('.card:nth-of-type(1) h3').dblclick();
  await s.typing('.card:nth-of-type(1) h3');
  await s.page.keyboard.type('Rose');
  late.release();
  await said.waitFor();
  await sleep(300);
  // Known by now: nothing is sent, as another element may take its path.
  let sent = 0;
  const count = (r) => { if (/\/source-edits$/.test(r.url())) sent += 1; };
  s.page.on('request', count);
  await s.page.keyboard.press('Enter');
  await s.id('text-edit-ask-ai').waitFor();
  assert.equal(sent, 0, `${at}: a write was sent for it`);
  await s.id('text-edit-retry').click();
  await s.has('>Two shops</h1>');
  await s.id('text-edit-retry').waitFor({ state: 'detached' });
  await s.id('text-edit-failed').getByText('Rose').waitFor();
  await s.id('text-edit-discard').click();
  await s.id('text-edit-failed').waitFor({ state: 'detached' });
  await s.frame.locator('.card:nth-of-type(1) h3', { hasText: 'Lotus' }).waitFor();
  await sleep(400);
  // Typed before the page's key came, and the file left: the same.
  await s.open('other.html');
  await s.frame.locator('#other').waitFor();
  sent = 0;
  const key = await s.hold(/\/edit-keys\//);
  await s.open('index.html');
  await key.sent();
  await s.retype('.card:nth-of-type(1) h3');
  await s.page.keyboard.type('Early');
  await s.open('other.html');
  await s.frame.locator('#other').waitFor();
  await sleep(300);
  key.release();
  await sleep(500);
  await s.open('index.html');
  await s.frame.locator('#add').waitFor();
  await s.id('text-edit-failed').getByText('Early').waitFor();
  assert.equal(await s.id('text-edit-ask-ai').count(), 1, `${at}: early, no way on`);
  assert.equal(sent, 0, `${at}: early, a write was sent for it`);
  s.page.off('request', count);
  await s.id('text-edit-discard').click();
  await s.id('text-edit-failed').waitFor({ state: 'detached' });
  await s.settled();
  // The chat folded, or behind the preview: asking shows it.
  const asks = async (label) => {
    await s.frame.locator('.card:nth-of-type(1) h3').click();
    await said.waitFor();
    assert.ok(!(await s.id('composer').isVisible()), `${at} ${label}: the chat is on screen`);
    await s.id('manual-ask-ai').click();
    await until(async () => (await s.focus()) === 'composer', `${at} ${label}: the focus on the composer`);
    assert.equal((await s.id('composer').inputValue()).trim(), `${say.which} ${say.to}`, `${at} ${label}`);
    await s.id('composer').fill('');
  };
  await s.id('conversation-menu').click();
  await s.id('collapse-chat').click();
  await s.id('show-chat').waitFor();
  await asks('folded');
  await s.page.setViewportSize({ width: 440, height: 800 });
  await s.id('pane-preview').click();
  await asks('phone');
}

/** A text of the source that a script changes (#705), and what is near. */
async function counted(browser, name) {
  const s = await studio(browser);
  await config({ locale: 'vi' });
  try {
    const page = `<!doctype html><html><head><meta charset="utf-8"><style>body{font:18px system-ui;margin:24px;background:#fff}h2{min-height:30px}</style></head><body>
<h1 id="shop">Shop</h1><p id="count">0</p><p id="load">Đang tải…</p><h2 id="empty"></h2><h3 id="title">Welcome</h3><p><a id="more" href="a.html">More</a></p>
<ul id="list"><li>Trà xanh</li><li>Trà đen</li></ul><div id="m"></div>
<script>count.textContent='1.250';load.textContent='Mở cửa 8:00';empty.textContent='Ưu đãi tháng này';title.textContent='Xin chào';more.textContent='Xem thêm';
list.insertAdjacentHTML('afterbegin','<li id="new">Trà mới</li>');m.innerHTML='<h3>Sen</h3>';</script></body></html>`;
    s.write('index.html', page);
    await s.page.reload(); // in the language
    await s.open('index.html');
    await s.frame.locator('#new').waitFor();
    await s.settled();
    await s.edit();
    const said = s.id('manual-not-in-source');
    const words = 'Chữ này không sửa tay được.';
    const composer = async (want) => {
      await s.id('manual-ask-ai').click();
      await until(async () => (await s.id('composer').inputValue()).trim() === want || s.id('composer').inputValue(), 'the request');
      await s.id('composer').fill('');
    };
    for (const [id, text, tag] of [['count', '1.250', 'p'], ['load', 'Mở cửa 8:00', 'p'], ['empty', 'Ưu đãi tháng này', 'h2'], ['title', 'Xin chào', 'h3'], ['more', 'Xem thêm', 'a']]) {
      // Read: the one before may have the same tag, and the same words said.
      const read = s.page.waitForResponse((r) => /\/source-element$/.test(r.url()) && panelRead(r.request()));
      await s.pick(`#${id}`, tag);
      await read;
      await said.getByText(words, { exact: true }).waitFor();
      await s.id('manual-colors-color').waitFor();
      assert.equal(await s.id('manual-read-error').count(), 0, `${id}: an error`);
      assert.equal(await s.id('manual-href').count(), id === 'more' ? 1 : 0, id);
      await s.frame.locator(`#${id}`).dblclick();
      await sleep(250);
      assert.equal(await s.frame.locator('[contenteditable]').count(), 0, `${id}: typed in`);
      await said.waitFor();
      await composer(`Trong index.html, đổi chữ “${text}” thành:`);
    }
    await s.pick('#count', 'p');
    await s.page.screenshot({ path: `${OUT}edit-text-by-script-${name}.png` });
    // One a script put first in a list, and the source's own after it.
    await s.frame.locator('#new').click();
    await said.waitFor();
    await until(async () => (await s.id('manual-element').count()) === 0, 'no fields for a made one');
    await s.retype('#list li:nth-child(2)');
    await s.page.keyboard.type('Trà xanh Thái');
    await s.page.keyboard.press('Enter');
    const typed = page.replace('Trà xanh', 'Trà xanh Thái');
    await until(async () => s.file() === typed || s.file(), 'the item of the source');
    await s.settled();
    // Its style: tried, kept over a reload, written.
    await s.pick('#count', 'p');
    await s.style('color', 'rgb(1, 2, 3)');
    const moved = typed.replace('Shop', 'Our shop');
    s.write('index.html', moved);
    await s.frame.locator('#shop', { hasText: 'Our shop' }).waitFor();
    await s.settled();
    await until(async () => (await s.css('#count', 'color')) === 'rgb(1, 2, 3)', 'the style tried kept over a reload');
    // Not onto another element that an agent puts in its place.
    s.write('index.html', moved.replace('<p id="count">0</p>', '<p id="count">0</p>'.replace('0', '7')));
    await until(async () => (await s.css('#count', 'color')) !== 'rgb(1, 2, 3)', 'the style tried on another element');
    await s.settled();
    await s.pick('#count', 'p');
    await s.style('color', 'rgb(4, 5, 6)');
    await s.id('manual-save').click();
    await s.has('<p id="count" style="color: rgb(4, 5, 6)">7</p>');
    await s.settled();
    // A counter that gets to the text of the source: typed in from then on.
    const counts = (to) => `<!doctype html><html><body><p id="n">1250</p><script>n.textContent = '7'; window.go = function () { n.textContent = '1250'; };</script></body></html>`.replace('1250</p>', `${to}</p>`);
    s.write('other.html', counts('1250'));
    await s.open('other.html');
    await s.frame.locator('#n', { hasText: '7' }).waitFor();
    await s.settled();
    await s.pick('#n', 'p');
    await said.waitFor();
    await s.frame.locator('body').evaluate(() => window.go());
    await s.frame.locator('#n').click();
    await said.waitFor({ state: 'detached' });
    await s.retype('#n');
    await s.page.keyboard.type('1300');
    await s.page.keyboard.press('Enter');
    await until(async () => s.file('other.html') === counts('1300') || s.file('other.html'), 'the text of a counter that ended');
    await s.open('index.html');
    await s.frame.locator('#new').waitFor();
    await s.settled();
    // Typed before the source was read: kept, nothing to try again.
    const read = await s.hold(/\/source-element$/, panelRead);
    await s.retype('#title');
    await s.page.keyboard.type('Chào bạn');
    await read.sent();
    read.release();
    await said.waitFor();
    const before = s.file();
    await s.page.keyboard.press('Enter');
    const failed = s.id('text-edit-failed');
    await failed.waitFor();
    assert.equal((await failed.locator('.grow').innerText()).trim(), `${words} Chào bạn`);
    assert.equal(await s.id('text-edit-retry').count(), 0, 'Try again cannot help');
    assert.equal(s.file(), before);
    await s.id('text-edit-ask-ai').click();
    await until(async () => (await s.id('composer').inputValue()).trim() === 'Trong index.html, đổi chữ “Xin chào” thành “Chào bạn”.' || s.id('composer').inputValue(), 'the text typed in the request');
    await s.id('composer').fill('');
    await s.settled();
    // Only a script has it, and the file changes while it is typed.
    let release;
    const gate = new Promise((r) => { release = r; });
    await s.page.route(/\/source-element$/, async (route) => { await gate; await route.fallback(); });
    await s.retype('#m h3');
    await s.page.keyboard.type('Nhài');
    s.write('index.html', s.file().replace('Our shop', 'Shop 2'));
    await sleep(500); // the watcher told
    release();
    await s.page.keyboard.press('Enter');
    await failed.getByText(words).waitFor();
    assert.equal(await s.id('text-edit-retry').count(), 0, 'Try again for a text of the script');
    await s.page.unroute(/\/source-element$/);
    await s.id('text-edit-discard').click();
    await failed.waitFor({ state: 'detached' });
    assert.deepEqual(s.errors, [], 'page errors');
    log(`${name} counted ok`);
  } finally {
    await config({ locale: 'en' });
    await s.context.close();
  }
}

/** A text the page's script makes (#692), in the language of the app. */
async function made(browser, name) {
  const SAY = {
    vi: { text: 'Chữ này không sửa tay được.', element: 'Phần tử này không sửa tay được.', ask: 'Nhờ AI sửa', which: 'Trên trang có 2 phần tử giống nhau. Ý tôi là cái thứ 2, gần “10 USD”.', to: 'Trong index.html, đổi chữ “Lotus” thành:', typed: 'Trong index.html, đổi chữ “Jasmine” thành “Rose tea”.' },
    en: { text: 'This text cannot be edited by hand.', element: 'This element cannot be edited by hand.', ask: 'Ask the AI', which: '2 elements on the page read the same. I mean number 2, near “10 USD”.', to: 'In index.html, change the text “Lotus” to:', typed: 'In index.html, change the text “Jasmine” to “Rose tea”.' },
  };
  for (const locale of ['vi', 'en']) {
    await config({ locale });
    const say = SAY[locale];
    const s = await studio(browser);
    const at = `${name} ${locale}`;
    const typing = () => s.frame.locator('[contenteditable]').count();
    const said = s.id('manual-not-in-source');
    const lotus = '.card:nth-of-type(1) h3';
    const jasmine = '.card:nth-of-type(2) h3';
    /** Picked, and said why no hand edit. */
    const refused = async (selector, words) => {
      // The one before may say the same words: this one's answer first.
      const read = s.page.waitForResponse((r) => /\/source-element$/.test(r.url()) && panelRead(r.request()));
      await s.frame.locator(selector).click();
      await read;
      await said.getByText(words, { exact: true }).waitFor();
      assert.equal(await s.id('manual-element').count(), 0, `${at}: ${selector} has fields`);
      assert.ok(await s.id('manual-delete').isDisabled(), `${at}: ${selector} can be deleted`);
      await until(() => s.seenOnScreen('manual-ask-ai'), `${at}: the button in view`);
    };
    s.write('index.html', MADE);
    await s.frame.locator('#add').waitFor();
    await s.settled();
    await s.edit();
    // One click: said at once, with nothing of the daemon's English.
    await refused(lotus, say.text);
    assert.equal((await said.innerText()).replace(/\s+/g, ' ').trim(), `${say.text} ${say.ask}`, at);
    await s.page.screenshot({ path: `${OUT}edit-not-in-source-${name}-${locale}.png` });
    // Neither a double-click, Enter, nor a layer types in it. The source is
    // asked again at each click: its answer waits here, as it would close
    // what should not have opened.
    let answer;
    const answered = new Promise((r) => { answer = r; });
    const again = /\/source-element$/;
    await s.page.route(again, async (route) => { await answered; await route.fallback(); });
    const shut = async (how) => {
      await sleep(300);
      assert.equal(await typing(), 0, `${at}: ${how} types in a text of the script`);
    };
    await s.frame.locator(lotus).dblclick();
    await shut('a double-click');
    await s.page.keyboard.press('Enter');
    await shut('Enter');
    await s.view('layers');
    await s.page.locator('[data-testid="manual-layer"].selected').dblclick();
    await shut('a layer');
    answer();
    await s.view('layers');
    await said.getByText(say.text, { exact: true }).waitFor();
    await s.page.unroute(again);
    await refused('#add', say.text);
    await refused('.card:nth-of-type(2) .shot', say.element);
    // The next element has its controls, as ever.
    await s.all(false);
    await s.pick('#shop', 'h1');
    assert.equal(await s.id('manual-control').count(), 4, `${at}: its controls`);
    // Asked: in the composer, after what is there, and nothing is sent.
    await s.id('composer').fill('First this.');
    await refused(lotus, say.text);
    await s.id('manual-ask-ai').click();
    await until(async () => (await s.id('composer').inputValue()).trimEnd() === `First this.\n${say.which} ${say.to}` || s.id('composer').inputValue(), `${at}: the request in the composer`);
    await until(async () => (await s.focus()) === 'composer', `${at}: the focus on the composer`);
    await s.id('composer').fill('');
    // Known too late: closed while nothing is typed.
    let read = await s.hold(/\/source-element$/, panelRead);
    await s.frame.locator(jasmine).dblclick();
    await s.typing(jasmine);
    read.release();
    await until(async () => (await typing()) === 0, `${at}: closed once known`);
    await said.getByText(say.text, { exact: true }).waitFor();
    // Something typed: the typing goes on, and the text is kept. In a page
    // loaded again, which was not told of this text yet.
    await s.pick('#shop', 'h1');
    s.write('index.html', MADE.replace('Shop', 'Our shop'));
    await s.frame.locator('#shop', { hasText: 'Our shop' }).waitFor();
    await s.frame.locator('#add').waitFor();
    await s.settled();
    read = await s.hold(/\/source-element$/, panelRead);
    await s.frame.locator(jasmine).dblclick();
    await s.typing(jasmine);
    await s.page.keyboard.type('Rose');
    read.release();
    await said.getByText(say.text, { exact: true }).waitFor();
    await sleep(200);
    await s.page.keyboard.type(' tea');
    assert.equal(await s.frame.locator(jasmine).innerText(), 'Rose tea', `${at}: the typing was cut`);
    const before = s.file();
    await s.page.keyboard.press('Enter');
    const failed = s.id('text-edit-failed');
    await failed.waitFor();
    assert.equal((await failed.locator('.grow').innerText()).trim(), `${say.text} Rose tea`, at);
    assert.equal(await s.id('text-edit-retry').count(), 0, `${at}: Try again cannot help`);
    assert.equal(s.file(), before, `${at}: the file changed`);
    for (const id of ['text-edit-ask-ai', 'text-edit-discard']) assert.ok(await s.seenOnScreen(id), `${at}: ${id} is out of view`);
    await s.id('text-edit-ask-ai').click();
    await until(async () => (await s.id('composer').inputValue()).trim() === say.typed || s.id('composer').inputValue(), `${at}: the text typed in the composer`);
    await failed.waitFor({ state: 'detached' });
    await s.frame.locator(jasmine, { hasText: 'Jasmine' }).waitFor();
    await s.id('composer').fill('');
    // Of the source: typed in at once, also beside others alike.
    await s.settled();
    await s.retype('.price:nth-of-type(2)');
    await s.page.keyboard.type('12 USD');
    await s.page.keyboard.press('Enter');
    await s.has('<p class="price">10 USD</p><p class="price">12 USD</p>');
    await s.frame.locator('.price:nth-of-type(2)', { hasText: '12 USD' }).waitFor();
    await sleep(900);
    await s.retype('#same');
    await s.page.keyboard.type('White lotus');
    await s.page.keyboard.press('Enter');
    await s.has('<h3 id="same">White lotus</h3>');
    await s.frame.locator('#same', { hasText: 'White lotus' }).waitFor();
    await sleep(900);
    // A text of the source that a script changes: said too, with the fields
    // of its style (case `counted`).
    await s.pick('#changed', 'p');
    await said.getByText(say.text, { exact: true }).waitFor();
    // Plain names, in the language, each beside its CSS name.
    await s.pick('#shop', 'h1');
    await s.view('props');
    const names = await s.page.locator('.strip-prop .strip-prop-name').evaluateAll((l) => l.map((e) => [...e.children].map((c) => c.textContent)));
    await s.all(false);
    assert.equal(names.length, 14, at);
    assert.deepEqual([names[0], names[7], names[11]], locale === 'vi'
      ? [['Màu chữ', 'color'], ['Giãn chữ', 'letter-spacing'], ['Bo góc', 'border-radius']]
      : [['Text colour', 'color'], ['Letter spacing', 'letter-spacing'], ['Corners', 'border-radius']]);
    assert.deepEqual(names.filter(([text, css]) => text === css), [], `${at}: a CSS name shown`);
    if (locale === 'en') await madeAtTheEdges(s, at, said, say);
    assert.deepEqual(s.errors, [], `${at}: page errors`);
    log(`${at} made ok`);
    await s.context.close();
  }
  await config({ locale: 'en' });
}

/** Text cut or spilling out in the edit panel, the hint and the button. */
const cut = (page, where = '[data-testid="tool-panel"], [data-testid="edit-hint"], [data-testid="edit-mode"]') => page.evaluate((where) => {
  const out = [];
  for (const root of document.querySelectorAll(where)) {
    for (const el of [root, ...root.querySelectorAll('*')]) {
      if (/^(INPUT|TEXTAREA|SVG|PATH)$/i.test(el.tagName) || el.closest('svg') || !el.textContent.trim() || !el.clientWidth) continue;
      const s = getComputedStyle(el);
      // A size is wider than its mark; `squeezed` looks at those.
      if (el.closest('.ruler') || el.matches('.visually-hidden')) continue;
      // Clipped: for a screen reader alone.
      if (/auto|scroll/.test(s.overflowX) || s.textOverflow === 'ellipsis' || s.clipPath !== 'none') continue;
      if (el.scrollWidth - el.clientWidth > 1) out.push(`${el.tagName}.${el.className} "${el.textContent.trim().slice(0, 30)}" +${el.scrollWidth - el.clientWidth}`);
    }
  }
  return out;
}, where);

/** Small windows: the page keeps its size, and a text not written is said
 * where it is seen (`waitFor` takes one scrolled out of view as visible). */
async function small(browser, name) {
  for (const [width, height] of [[1280, 720], [900, 600]]) {
    const at = `${name} ${width}x${height}`;
    const s = await studio(browser, { width, height });
    const widths = async () => (await s.page.locator('.preview-stage').boundingBox()).width;
    if (width === 1280) {
      if (await s.id('files-panel').isVisible()) await s.id('show-files').click();
      await sleep(400);
      const before = await widths();
      await s.edit();
      assert.ok(Math.abs((await widths()) - before) < 2, `${at}: the page shrank from ${before} to ${await widths()}`);
    } else {
      await s.edit();
    }
    // History opens with it, at its own width, clear of the panel (over
    // it in a preview up to 760 px wide).
    if (await s.id('history').isVisible()) await s.id('history').click();
    else {
      await s.id('tool-more').click();
      await s.id('tool-history').click();
    }
    await s.id('versions').waitFor();
    await sleep(400);
    const [history, panel] = [await s.id('versions').boundingBox(), await s.id('tool-panel').boundingBox()];
    assert.ok(history.width > 250 && (width < 1280 || history.y + history.height <= panel.y + 1), `${at}: History ${JSON.stringify(history)}, panel ${JSON.stringify(panel)}`);
    await s.page.keyboard.press('Escape');
    if (await s.id('versions').count()) await s.id('versions').getByRole('button').first().click();
    await s.id('versions').waitFor({ state: 'detached' });
    if (!(await s.id('manual-edit-panel').count())) await s.edit();
    await s.retype('#title');
    await s.page.keyboard.type('Mine');
    s.write('index.html', s.file().replace('Tea house', 'The agent has it'));
    await s.page.keyboard.press('Enter');
    const seen = (id) => s.id(id).evaluate((el) => {
      const r = el.getBoundingClientRect();
      const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return !!top && (el.contains(top) || top.contains(el));
    });
    for (const id of ['text-edit-failed', 'text-edit-retry', 'text-edit-discard']) {
      await s.id(id).waitFor();
      assert.ok(await seen(id), `${at}: ${id} is out of view`);
    }
    await s.page.screenshot({ path: `${OUT}edit-failed-text-${name}-${width}.png` });
    // The line takes none of the buttons away; in a narrow strip Delete is at
    // the end of "All properties".
    for (const id of ['manual-undo', 'manual-redo', 'manual-all', 'tool-close']) {
      assert.ok(await seen(id), `${at}: ${id} is out of view`);
    }
    if (!(await s.id('manual-delete').isVisible())) await s.all();
    await until(async () => (await seen('manual-delete')) || seen('manual-delete-narrow'), `${at}: Delete in view`, 5000);
    await s.all(false);
    // Undo of a step is refused beside a text that failed again: the reason
    // comes on top of the strip.
    await s.id('text-edit-discard').click();
    await s.id('text-edit-failed').waitFor({ state: 'detached' });
    await s.frame.locator('#title', { hasText: 'The agent has it' }).waitFor();
    await s.settled();
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-save').click();
    await until(async () => s.file().includes('rgb(1, 2, 3)'), `${at}: the step`);
    await s.settled();
    await s.retype('#title');
    await s.page.keyboard.type('Mine');
    s.write('index.html', s.file().replace('The agent has it', 'The agent again'));
    await s.page.keyboard.press('Enter');
    await s.id('text-edit-failed').waitFor();
    await s.id('manual-undo').scrollIntoViewIfNeeded();
    await s.page.route(/\/restore$/, (route) => route.fulfill({ status: 500, json: { error: { code: 'INTERNAL', message: 'refused' } } }));
    await s.id('manual-undo').click();
    await s.id('manual-error').waitFor();
    await until(() => seen('manual-error'), `${at}: manual-error in view`, 5000);
    await s.page.screenshot({ path: `${OUT}edit-refused-undo-${name}-${width}.png` });
    const room = (await s.id('manual-edit-panel').boundingBox()).height;
    assert.ok(room >= 91, `${at}: ${room} px left for the controls`);
    await s.context.close();
  }
}

/** The strip: as high as the design says, with and without an element, in a
 * wide and a narrow preview; its controls need no scroll, and the page stays
 * in view with "All properties" open. */
async function strip(browser, name) {
  for (const [width, height, want] of [[1360, 860, 134], [900, 600, 199]]) {
    const at = `${name} ${width}x${height}`;
    const s = await studio(browser, { width, height });
    const high = async () => (await s.id('tool-panel').boundingBox()).height;
    const is = async (h, label) => { const now = await high(); assert.ok(Math.abs(now - h) < 1.5, `${at}: ${now} px ${label}, not ${h}`); };
    if (width > 1000 && await s.id('files-panel').isVisible()) await s.id('show-files').click();
    await s.edit();
    await is(want, 'with no element');
    await s.pick('#title', 'h1');
    await is(want, 'with an element');
    const strip = await s.id('tool-panel').boundingBox();
    const controls = await s.id('manual-control').evaluateAll((l) => l.map((c) => { const r = c.getBoundingClientRect(); return { top: r.top, bottom: r.bottom, over: c.scrollHeight - c.clientHeight }; }));
    assert.equal(controls.length, 4, at);
    for (const c of controls) assert.ok(c.top >= strip.y && c.bottom <= height && c.over <= 1, `${at}: a control needs a scroll ${JSON.stringify([c, strip])}`);
    // Each field is on screen, with nothing over it.
    for (const id of ['manual-more-color', 'manual-ruler-font-size', 'manual-style-font-family', 'manual-align-right']) {
      assert.ok(await s.seenOnScreen(id), `${at}: ${id} is out of view`);
    }
    const save = async () => { const b = await s.id('manual-save').boundingBox(); return [b.x, b.y, b.width]; };
    const undo = await s.id('manual-undo').boundingBox();
    await s.style('color', 'rgb(1, 2, 3)');
    await until(async () => (await s.changes()) === 1, 'a change');
    await is(want, 'with a change');
    assert.deepEqual(await s.id('manual-undo').boundingBox(), undo, `${at}: Undo moved as a change came`);
    const saveAt = await save();
    // A text not written: one line more, on top; Save stays where it is.
    s.write('index.html', PAGE.replace('Fresh leaf.', 'Theirs.'));
    await s.frame.locator('.leaf', { hasText: 'Theirs.' }).waitFor();
    await s.settled();
    await s.page.route(/\/source-edits$/, (route) => route.fulfill({ status: 500, contentType: 'application/json', body: '{}' }));
    await s.id('manual-save').click();
    await s.id('manual-error').waitFor();
    await is(want + 34, 'with a line');
    assert.deepEqual(await save(), saveAt, `${at}: Save moved as a line came`);
    await s.page.unroute(/\/source-edits$/);
    await s.id('manual-retry').click();
    await s.has('rgb(1, 2, 3)');
    await s.id('manual-error').waitFor({ state: 'detached' });
    await is(want, 'once saved');
    await s.settled();
    // A text typed in the page: a line in the strip, as high as ever.
    await s.retype('#title');
    await s.id('edit-typing').waitFor();
    await is(want, 'while a text is typed');
    await s.id('edit-typing-done').click();
    await s.id('edit-typing').waitFor({ state: 'detached' });
    await s.all();
    const stage = await s.page.locator('.preview-stage').boundingBox();
    const title = await s.frame.locator('#title').boundingBox();
    assert.ok(stage.height >= 100 && title.y >= stage.y - 1 && title.y + title.height <= stage.y + stage.height + 1, `${at}: the page is out of view: ${JSON.stringify([stage, title])}`);
    assert.deepEqual(await s.page.locator('.strip-prop').count(), 14, `${at}: the properties`);
    await s.id('manual-prop-height').scrollIntoViewIfNeeded();
    assert.ok(await s.seenOnScreen('manual-prop-height'), `${at}: the last property`);
    if (width < 1000) assert.equal((await s.id('manual-delete-narrow').innerText()).trim(), 'Delete', `${at}: Delete has no words`);
    // "All properties" open, a text that a script made: why it has no
    // properties, and the button, also while a text is typed.
    s.write('index.html', MADE);
    await s.frame.locator('#add').waitFor();
    await s.settled();
    const read = s.page.waitForResponse((r) => /\/source-element$/.test(r.url()) && panelRead(r.request()));
    await s.frame.locator('.card:nth-of-type(1) h3').click();
    await read;
    const why = s.id(width < 1000 ? 'manual-all-not-in-source' : 'manual-not-in-source');
    await why.getByText('This text cannot be edited by hand.', { exact: true }).waitFor();
    assert.ok(await s.seenOnScreen(width < 1000 ? 'manual-all-ask-ai' : 'manual-ask-ai'), `${at}: the button in view`);
    assert.equal(await s.page.locator('.strip-all-scroll').getByText('Click a text').count(), 0, `${at}: asks for a click`);
    await s.page.screenshot({ path: `${OUT}edit-made-all-${name}-${width}.png` });
    await s.all(false);
    // The chat folded: its button is clear of the lines on the strip, a Save
    // refused and the AI at work.
    await s.pick('#shop', 'h1');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.page.route(/\/source-edits$/, (route) => route.fulfill({ status: 500, contentType: 'application/json', body: '{}' }));
    await s.id('manual-save').click();
    await s.id('manual-error').waitFor();
    await s.id('composer').fill('slow please');
    await s.id('composer').press('Enter');
    await s.id('manual-ai-works').waitFor();
    await s.id('conversation-menu').click();
    await s.id('collapse-chat').click();
    await s.page.locator('.side-fab').waitFor();
    await sleep(400);
    const [fab, retry] = await Promise.all([s.page.locator('.side-fab').boundingBox(), s.id('manual-retry').boundingBox()]);
    assert.ok(fab.y + fab.height <= retry.y, `${at}: the chat's button is over Try again ${JSON.stringify([fab, retry])}`);
    assert.ok(await s.seenOnScreen('manual-retry'), `${at}: Try again is covered`);
    await s.page.screenshot({ path: `${OUT}edit-two-lines-${name}-${width}.png` });
    assert.deepEqual(s.errors, [], `${at}: page errors`);
    await s.context.close();
  }
}

/** `CASES.during`, with the preview shown by the pointer or by the keys. */
async function duringOne(s, by) {
  const wrote = s.writes.length;
  await s.open('index.html');
  await s.show(LANDING);
  if (!(await s.id('tool-panel').isVisible())) await s.id('edit-mode').click();
  const [ink, sea] = ['rgb(16, 24, 32)', 'rgb(10, 90, 138)'];
  const color = () => s.css('#title', 'color');
  const press = (testid) => s.id(testid).evaluate((b) => b.click()); // the pointer stays on the colour
  const shows = async () => {
    if (by === 'pointer') {
      await s.swatch('color', 'sea').hover();
    } else {
      // From the one before it, as the arrows go.
      await s.swatch('color', 'sea').waitFor();
      const names = await s.colors('color');
      await s.swatch('color', names[names.indexOf('sea') - 1]).focus();
      await s.page.keyboard.press('ArrowRight');
    }
    await until(async () => (await color()) === sea, `sea shown by the ${by}`);
  };
  // The pointer, or the focus, goes from it.
  const leave = async () => {
    if (by === 'keys') await s.id('tool-panel').focus();
    await s.page.locator('.strip-kind').hover();
  };
  const none = async (label, want = ink) => {
    await until(async () => (await color()) === want || color(), `${label}: the preview gone`);
    assert.ok(!/var\(--sea\)"/.test(s.file()) && !JSON.stringify(s.writes).includes('--sea'), `${label}: written`);
  };
  await s.pick('#title', 'h1');
  await s.slide('font-size', 20);
  await until(async () => (await s.changes()) === 1, 'a change to save');
  await shows();
  assert.equal(await s.changes(), 1);
  await press('manual-save');
  await s.has('<h1 id="title" style="font-size: 20px">');
  await none('Save');
  await s.settled();
  await leave();
  await shows();
  await press('manual-undo');
  await until(async () => s.file() === LANDING, 'undone');
  await none('Undo');
  await s.settled();
  await leave();
  await shows();
  await press('manual-redo');
  await s.has('font-size: 20px');
  await none('Redo');
  await s.settled();
  // Another element, by its layer; the first has nothing of it.
  await leave();
  await shows();
  await s.frame.locator('#part').click();
  await s.picked('h2');
  await none('another element');
  assert.equal(await s.css('#part', 'color'), ink);
  // Another file, and back.
  await s.pick('#title', 'h1');
  await shows();
  if (!(await s.id('files-panel').isVisible())) await s.id('show-files').evaluate((b) => b.click());
  await s.page.locator('[data-testid="file-row"][data-path="other.html"]').evaluate((b) => b.click());
  await s.frame.locator('#other').waitFor();
  assert.equal(await s.changes(), 0);
  await s.open('index.html');
  await s.frame.locator('#title').waitFor();
  await s.settled();
  await none('another file');
  // The AI writes the page, and the page loads again.
  await s.pick('#title', 'h1');
  await shows();
  s.write('index.html', s.file().replace('Words of it.', 'Other words.'));
  await s.frame.locator('p', { hasText: 'Other words.' }).waitFor();
  await s.settled();
  await none('the AI');
  assert.equal(await s.changes(), 0);
  // Discard, a window nobody sees, and out of the mode.
  await leave();
  await s.style('letter-spacing', '2px');
  await shows();
  await press('manual-discard');
  await none('Discard');
  assert.equal(await s.changes(), 0);
  await leave();
  await shows();
  await s.page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'hidden' });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await none('hidden');
  await s.page.evaluate(() => {
    delete document.hidden;
    delete document.visibilityState;
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await leave();
  await shows();
  // A palette opened over it has its own Esc.
  await s.page.keyboard.press('ControlOrMeta+k');
  await s.page.getByRole('dialog').first().waitFor();
  await s.page.keyboard.press('Escape');
  await s.page.getByRole('dialog').first().waitFor({ state: 'detached' });
  await s.picked('h1');
  await leave();
  await shows();
  // A script of the page sets a style of its own meanwhile: it stays.
  await s.frame.locator('#title').evaluate((el) => { el.style.outline = '1px solid red'; });
  await leave();
  await none('a script');
  assert.match(await s.inline('#title'), /^font-size: 20px; outline: (1px solid red|red solid 1px);$/);
  await shows();
  await press('tool-close');
  await s.id('tool-panel').waitFor({ state: 'detached' });
  await none('out of the mode');
  assert.equal(s.writes.length - wrote, 1);
}

/** What of the strip is not whole: the kind of the element, the name of a
 * control or a button cut, spilling out of its control, or under another. */
const squeezed = async (page) => {
  // A ruler that was hidden has its marks once its width is known again.
  await until(() => page.evaluate(() => [...document.querySelectorAll('.ruler')].every((r) => !r.offsetWidth || r.querySelector('.ruler-label'))), 'the marks of each ruler');
  return page.evaluate(squeezedNow);
};
const squeezedNow = () => {
  const out = [];
  const shown = (el) => { const r = el.getBoundingClientRect(); return r.width > 1 && r.height > 1 && getComputedStyle(el).visibility !== 'hidden'; };
  const say = (el, what) => out.push(`${el.className || el.tagName} "${el.textContent.trim().slice(0, 30)}" ${what}`);
  const words = (el) => { const r = document.createRange(); r.selectNodeContents(el); return r; };
  for (const el of document.querySelectorAll('.strip-kind .strip-word, .strip-in, .strip-other-words, .strip-control-name, .strip-size, .strip-force, .strip-label > .strip-note')) {
    if (!shown(el)) continue;
    if (el.matches('.warn')) continue; // its words are for a screen reader where there is no room
    if (el.matches('.strip-mobile') && shown(el.querySelector('.ico'))) continue; // so are these, when its icon shows
    const [text, box] = [words(el).getBoundingClientRect(), el.getBoundingClientRect()];
    const lines = new Set([...words(el).getClientRects()].map((r) => Math.round(r.top))).size;
    if (text.right - box.right > 1 || box.left - text.left > 1 || lines > 2) say(el, `cut: ${Math.round(text.width)} px in ${Math.round(box.width)}, ${lines} lines`);
  }
  // The sizes of a ruler: apart from each other, and inside its control.
  for (const ruler of document.querySelectorAll('.ruler')) {
    const around = ruler.closest('.strip-control').getBoundingClientRect();
    const labels = [...ruler.querySelectorAll('.ruler-label')].map((l) => [l, l.getBoundingClientRect()]);
    if (ruler.offsetWidth && labels.length < 2) say(ruler, 'has no marks');
    if (!ruler.offsetWidth) continue;
    labels.forEach(([l, r], i) => {
      if (r.left < around.left || r.right > around.right || r.bottom > around.bottom + 1) say(l, 'out of its control');
      if (i && r.left - labels[i - 1][1].right < 2) say(l, `${Math.round(r.left - labels[i - 1][1].right)} px from the one before`);
    });
  }
  for (const row of document.querySelectorAll('.strip-head, .strip-label')) {
    const around = row.getBoundingClientRect();
    const items = [...row.querySelectorAll('.strip-kind, .strip-control-name, .strip-size, .strip-note, button')].filter(shown);
    items.forEach((el, i) => {
      const r = el.getBoundingClientRect();
      if (r.right - around.right > 1 || around.left - r.left > 1 || r.bottom - around.bottom > 1 || around.top - r.top > 1) say(el, `out of its row by ${Math.round(r.right - around.right)}`);
      // In a tiny strip the button of the boxes around lies on the word.
      if (items[i + 1]?.matches('[data-testid="manual-parents"]') && getComputedStyle(items[i + 1].querySelector('.ico')).visibility === 'hidden') return;
      const next = items[i + 1]?.getBoundingClientRect();
      if (next && r.right - next.left > 1 && next.right - r.left > 1) say(el, `over the next by ${Math.round(r.right - next.left)}`);
    });
  }
  return out;
};

/** The strip in the languages with the longest words, in the smallest window
 * and beside the open files, with "Not changed" and "Mobile too" shown. */
async function tight(browser, name) {
  const page = PAGE.replace('.card{', '#title,#order{color:rgb(9, 9, 9)!important}#order{background:#123;padding:9px;display:inline-block}@media (max-width:600px){#title{font-size:20px}#order{border-radius:3px}}.card{')
    .replace('<p>First words.</p>', '<p><a id="order" href="b.html">Order</a></p>');
  for (const locale of (process.env.OD_EDIT_LOCALES || 'de,fr,ru,hu,vi').split(',')) {
    await config({ locale });
    for (const [width, height] of [[900, 600], [1360, 860]]) {
      const s = await studio(browser, { width, height });
      const at = `${name} ${locale} ${width}x${height}`;
      s.write('index.html', page);
      await s.frame.locator('#order').waitFor();
      await s.settled();
      if (!(await s.id('files-panel').isVisible())) await s.id('show-files').click();
      await s.edit();
      const wrong = [];
      for (const [selector, tag, prop, value] of [['#title', 'h1', 'font-size', '41px'], ['#order', 'a', 'border-radius', '5px']]) {
        await s.pick(selector, tag);
        wrong.push(...(await squeezed(s.page)).map((w) => `${selector}: ${w}`));
        await s.style(prop, value);
        await s.id('manual-mobile-too').waitFor();
        await s.style('color', 'rgb(1, 2, 3)');
        await s.id('manual-change-it').waitFor();
        wrong.push(...(await squeezed(s.page)).map((w) => `${selector}, not changed: ${w}`));
        await s.page.screenshot({ path: `${OUT}edit-tight-${name}-${locale}-${width}-${tag}.png` });
        // Colours that change, one hard to read, and what they were.
        await s.id('manual-change-it').click();
        await (await s.code('color')).fill(selector === '#title' ? '#eeeeee' : '#112244');
        await s.page.keyboard.press('Enter');
        await s.id('manual-hard-to-read').waitFor();
        await s.page.locator('[data-control=TextColor]').getByTestId('manual-before').waitFor();
        wrong.push(...(await squeezed(s.page)).map((w) => `${selector}, before: ${w}`));
        assert.deepEqual(await cut(s.page), [], `${at}: text cut`);
        await s.id('manual-more-color').click();
        const pop = await s.id('manual-colors-pop').boundingBox();
        assert.ok(pop.x >= 0 && pop.y >= 0 && pop.x + pop.width <= width && pop.y + pop.height <= height, `${at}: the colours run out of the window ${JSON.stringify(pop)}`);
        assert.ok(await s.seenOnScreen('manual-style-color'), `${at}: the code field is covered`);
        assert.deepEqual(await cut(s.page, '[data-testid="manual-colors-pop"]'), [], `${at}, the colours: text cut`);
        const high = (await s.id('tool-panel').boundingBox()).height;
        assert.ok([134, 199].some((h) => Math.abs(h - high) < 1.5), `${at}: ${high} px high`);
        await s.page.screenshot({ path: `${OUT}edit-tight-colours-${name}-${locale}-${width}-${tag}.png` });
        await s.page.keyboard.press('Escape');
      }
      assert.deepEqual(wrong, [], `${at}: not whole`);
      assert.deepEqual(await cut(s.page), [], `${at}: text cut`);
      await s.context.close();
    }
  }
  await config({ locale: 'en' });
}

/** The names at the start of the strip, long ones, with Save and Discard beside
 * them, and the pictures: in the languages with the longest words. */
async function heads(browser, name) {
  const wrong = [];
  const long = 'Fresh green tea from the hills of the north, picked by hand in the early morning';
  const page = `<!doctype html><html><head><style>body{font:18px system-ui;margin:0}section{padding:20px 40px}.card{padding:16px;border:1px solid #ccc}.in{padding:9px}</style></head><body>
<section id="part"><h1 id="title">${long}</h1><div class="card" id="card"><h3>${long}</h3><div class="in"><p id="leaf">Leaf.</p><img id="pic" src="logo.png" alt="Logo" width="60" height="40"></div></div></section></body></html>`;
  // de, ru and hu fit as well: OD_EDIT_LOCALES measures them.
  for (const [locale, colorScheme] of (process.env.OD_EDIT_LOCALES || 'fr,vi,en').split(',').map((l) => [l, l === 'en' ? 'dark' : 'light'])) {
    await config({ locale });
    for (const [width, height, files] of [[1360, 860, false], [900, 600, false], [900, 600, true]]) {
      const s = await studio(browser, { width, height, colorScheme });
      const at = `${name} ${locale} ${width}x${height}${files ? ' beside the files' : ''}`;
      s.addPictures('logo.png', 'a.png', 'b.png', 'c.png', 'd.png', 'e.png', 'f.png');
      s.write('index.html', page);
      await s.frame.locator('#leaf').waitFor();
      await s.settled();
      if (!files) await s.wide();
      await s.edit();
      for (const [selector, tag, press] of [['#leaf', 'p'], ['#pic', 'img'], ['#card', 'div', { position: { x: 3, y: 3 } }], ['#part', 'section', { position: { x: 3, y: 3 } }]]) {
        await s.frame.locator(selector).click(press);
        await s.picked(tag);
        await s.id('manual-controls').waitFor();
        await until(async () => (await s.id('manual-parent').count()) > 0 || tag === 'section', 'its boxes');
        const look = async (state) => {
          wrong.push(...[...await squeezed(s.page), ...await cut(s.page)].map((w) => `${at} ${selector}, ${state}: ${w}`));
          const high = Math.round((await s.id('tool-panel').boundingBox()).height);
          if (high !== (width === 900 ? 199 : 134)) wrong.push(`${at} ${selector}, ${state}: ${high} px high`);
          await s.page.screenshot({ path: `${OUT}edit-names-${name}-${locale}-${colorScheme}-${width}${files ? '-files' : ''}-${tag}-${state}.png` });
        };
        await look('as it is');
        // Cut on the screen, whole for the pointer and a screen reader.
        const full = await s.page.locator('.strip-kind, .strip-parent').evaluateAll((l) => l.filter((e) => e.offsetWidth).map((e) => [e.title, e.textContent]));
        for (const [title, text] of full) assert.equal(title, text, `${at}: a name cut with no way to read it`);
        if (!files) assert.ok(full.some(([title]) => title.endsWith(long)), `${at}: ${JSON.stringify(full)}`);
        if (files && selector === '#leaf') {
          // No room for them in the row: each is in the menu.
          await s.id('manual-parents').click();
          const menu = await s.id('manual-other-parent').evaluateAll((l) => l.filter((e) => e.offsetWidth).map((e) => e.title));
          assert.deepEqual(menu.filter((t) => t.endsWith(long)).length, 2, `${at}: ${menu}`);
          assert.deepEqual(await cut(s.page, '[data-testid="manual-parents-menu"]'), [], `${at}: its menu`);
          await s.page.keyboard.press('Escape');
        }
        if (tag !== 'img') {
          await s.id('manual-more-background-color').or(s.id('manual-more-color')).first().waitFor();
          await s.style('letter-spacing', '1px');
          await until(async () => (await s.changes()) > 0, 'a change');
          await look('changed');
        }
      }
      await s.context.close();
    }
  }
  assert.deepEqual(wrong, [], 'not whole');
  await config({ locale: 'en' });
}

/** No button of the header lies under another one, in any language and at any
 * width: a press on "All 3" or on the other boxes ran Undo. */
async function headpress(browser, name) {
  const all = ['en', ...readdirSync(new URL('../locales/', import.meta.url)).map((f) => f.replace('.txt', ''))];
  const s = await studio(browser, { width: 1440, height: 860 });
  s.write('index.html', cardsPage(['padding: 8px', 'padding: 16px', 'padding: 24px'], { inner: (i) => `<h3>Tea ${i + 1}${i === 1 ? ' for a slow weekend with old friends' : ''}</h3><div style="padding: 9px"><p id="leaf${i}">Fresh leaf.</p></div>` })
    .replace('<div id="row">', '<section><h2>Menu du jour</h2><div id="row">').replace('</div>\n<section', '</div></section>\n<section'));
  await s.frame.locator('#leaf1').waitFor();
  await s.settled();
  const wrong = [];
  for (const locale of process.env.OD_EDIT_LOCALES?.split(',') ?? (name === 'webkit' ? ['fr', 'ru', 'vi'] : all)) {
    await config({ locale });
    await s.page.reload();
    await s.frame.locator('#leaf1').waitFor();
    await s.edit();
    for (const [what, pick] of [['a card', () => pickCard(s, 1)], ['a text in it', () => s.pick('#leaf1', 'p')]]) {
      await pick();
      await s.id('manual-parents').waitFor({ state: 'attached' });
      if (!s.writes.length) {
        await s.slide('padding', 20);
        await s.id('manual-save').click();
        await s.has('padding: 20px');
        await s.settled();
        await until(async () => !(await s.id('manual-undo').isDisabled()), 'Undo');
      }
      for (const files of [true, false]) {
        if ((await s.id('files-panel').isVisible()) !== files) await s.id('show-files').click();
        await s.id('files-panel').waitFor({ state: files ? 'visible' : 'hidden' });
        for (let width = 1000; width <= 1440; width += 40) {
          await s.page.setViewportSize({ width, height: 860 });
          const read = () => s.page.evaluate(async () => {
            for (let i = 0; i < 2; i += 1) await new Promise((r) => requestAnimationFrame(r));
            const head = document.querySelector('.strip-head');
            const shown = [...head.querySelectorAll('button')].filter((b) => b.offsetWidth && getComputedStyle(b).visibility !== 'hidden');
            const word = head.querySelector('.strip-kind > .strip-word');
            return [
              ...shown.map((b) => {
                const r = b.getBoundingClientRect();
                const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
                return b.contains(hit) ? '' : `"${b.getAttribute('aria-label') || b.textContent}" is under "${hit?.closest('button')?.getAttribute('aria-label') ?? hit?.className}"`;
              }),
              shown.length < 5 ? `${shown.length} buttons` : '',
              head.scrollWidth > head.clientWidth ? 'the row is too wide' : '',
              word.scrollWidth > word.clientWidth ? `"${word.textContent}" is cut` : '',
              ...[...head.querySelectorAll('.strip-parent')].filter((b) => b.offsetWidth && b.offsetWidth < 44 && b.scrollWidth > b.clientWidth).map((b) => `"${b.textContent}" has ${b.offsetWidth} px`),
            ].filter(Boolean);
          });
          // On a busy machine the panes take their new width some frames later.
          let under = await read();
          for (let i = 0; under.length && i < 10; i += 1) {
            await s.page.waitForTimeout(100);
            under = await read();
          }
          wrong.push(...under.map((u) => `${name} ${locale} ${width}${files ? ' beside the files' : ''}, ${what}: ${u}`));
        }
        if (['fr', 'vi'].includes(locale) && !files) {
          for (const width of [1200, 1280, 1360]) {
            await s.page.setViewportSize({ width, height: 860 });
            await s.page.screenshot({ path: `${OUT}edit-headpress-${name}-${locale}-${width}-${what === 'a card' ? 'card' : 'text'}.png` });
          }
        }
      }
    }
  }
  assert.deepEqual(s.errors, [], 'page errors');
  await s.context.close();
  await config({ locale: 'en' });
  assert.deepEqual(wrong, [], 'a press lands on another button');
}

/** The panel at the default and the smallest window, in both languages. */
async function looks(browser, name) {
  await tight(browser, name);
  for (const [locale, colorScheme] of [['vi', 'light'], ['en', 'dark']]) {
    await config({ locale });
    for (const [size, width, height] of [['default', 1440, 900], ['smallest', 900, 600]]) {
      const s = await studio(browser, { width, height, colorScheme });
      const at = `${name} ${locale} ${colorScheme} ${size}`;
      await s.edit();
      await s.pick('#title', 'h1');
      const [stage, panel] = await Promise.all([s.page.locator('.preview-stage').boundingBox(), s.id('tool-panel').boundingBox()]);
      const apart = panel.y >= stage.y + stage.height - 1 || panel.x >= stage.x + stage.width - 1;
      assert.ok(apart, `${at}: the panel ${JSON.stringify(panel)} covers the page ${JSON.stringify(stage)}`);
      assert.ok(panel.y + panel.height <= height + 1 && panel.x + panel.width <= width + 1, `${at}: the panel runs out of the window`);
      const title = await s.frame.locator('#title').boundingBox();
      assert.ok(title.y >= stage.y - 1 && title.y + title.height <= stage.y + stage.height + 1, `${at}: the picked element is not in view`);
      await s.page.screenshot({ path: `${OUT}edit-${name}-${locale}-${colorScheme}-${size}.png` });
      await s.style('color', 'rgb(10, 125, 59)');
      await until(async () => (await s.changes()) > 0, 'a change to save');
      await s.pick('#link', 'a');
      assert.deepEqual(await cut(s.page), [], `${at}, the strip: text cut`);
      for (const view of ['props', 'attributes', 'html', 'layers']) {
        await s.view(view);
        assert.deepEqual(await cut(s.page), [], `${at}, ${view}: text cut`);
        if (view === 'props') await s.page.screenshot({ path: `${OUT}edit-all-${name}-${locale}-${colorScheme}-${size}.png` });
      }
      await s.all(false);
      await s.retype('#link');
      await s.id('edit-typing').waitFor();
      assert.deepEqual(await cut(s.page), [], `${at}, typing: text cut`);
      await s.page.screenshot({ path: `${OUT}edit-typing-${name}-${locale}-${colorScheme}-${size}.png` });
      assert.deepEqual(s.errors, [], `${at}: page errors`);
      await s.context.close();
    }
  }
  await config({ locale: 'en' });
}

/** Cards beside each other (#696, part 5). `styles`: the `style` of each;
 * `more`: other attributes of each. */
const cardsPage = (styles, { more = '', css = '', inner = (i) => `<h3>Tea ${i + 1}</h3><p>Fresh leaf ${i + 1}.</p>`, end = '' } = {}) => `<!doctype html><html><head><meta charset="utf-8"><style>
body{font:18px system-ui;margin:24px;background:#eef}.card{box-sizing:border-box;width:240px;padding:12px;background:#ffffff;border:1px solid #ccc}h3,p{margin:0}#sec{padding:28px 40px 60px;background:#dde}${css}
</style></head><body>
<h1>Shop</h1><div id="row">
${styles.map((style, i) => `<div class="card"${more}${style ? ` style="${style}"` : ''}>${inner(i)}</div>`).join('\n')}
</div>
<section id="sec"><h2>Part</h2><p>In it.</p></section>${end}
</body></html>`;
/** On the space of the card, not on its title, at any zoom. */
const EDGE = { position: { x: 1.5, y: 1.5 } };
/** Picks the card `at`, and waits for "This card / All". */
const pickCard = async (s, at, of = 3) => {
  await s.frame.locator('.card').nth(at).click(EDGE);
  await s.picked('div');
  await until(async () => (await s.frame.locator('.card').nth(at).evaluate((e, n) => { try { return e.matches(n); } catch { return false; } }, await s.id('manual-element').getAttribute('data-selector'))) || s.id('manual-element').getAttribute('data-selector'), `the card ${at} picked`);
  if (of) await s.page.locator(`[data-testid="manual-cards"][data-count="${of}"]`).waitFor();
};
const cardsHave = async (s, prop, want) => until(async () => {
  const now = await s.frame.locator('.card').evaluateAll((l, p) => l.map((e) => getComputedStyle(e).getPropertyValue(p)), prop).catch((e) => [e.message]);
  return JSON.stringify(now) === JSON.stringify(want) || JSON.stringify(now);
}, `${prop} of the cards: ${want}`);
const dashed = (s) => s.frame.locator('body').evaluate(() => [...document.querySelectorAll('[data-od-bridge-ui]')].filter((b) => b.style.display === 'block' && b.style.borderStyle === 'dashed').length);
const allCards = async (s, of = 3) => {
  await s.id('manual-cards-all').click();
  await until(async () => (await dashed(s)) === of - 1 || dashed(s), 'the other cards outlined');
};
/** The edits of the last Save. */
const lastEdits = (s) => s.writes.at(-1).edits;
/** The handles of the space on the page, by side. */
const spaceParts = (s) => s.frame.locator('body').evaluate(() => Object.fromEntries(['top', 'bottom'].map((side) => {
  const handle = document.querySelector(`[data-od-space=${side}]`);
  if (!handle || handle.style.display === 'none') return [side, null];
  const [label, band] = [handle.previousElementSibling, handle.previousElementSibling.previousElementSibling];
  const r = (e) => { const b = e.getBoundingClientRect(); return { x: b.x, y: b.y, width: b.width, height: b.height }; };
  return [side, { handle: r(handle), band: r(band), label: label.textContent, changing: band.dataset.odChanging }];
})));

Object.assign(CASES, {
  /** Three cards with other spaces: "Mixed", one change for all, "before"
   * gives each its own back; one Save, one Undo. A preview is in none of
   * them. */
  async cards(s) {
    const page = cardsPage(['padding: 8px', 'padding: 16px', 'padding: 24px']);
    await s.show(page.replace('<h1>Shop', '<h1>Tea shop'));
    const source = s.file();
    await s.edit();
    await s.pick('h1', 'h1');
    assert.equal(await s.id('manual-cards').count(), 0, 'a title has no cards');
    await pickCard(s, 1);
    // Beside the open files in few words, else in full.
    assert.deepEqual(await s.id('manual-cards').getByRole('radio').allInnerTexts(), ['One', 'All 3']);
    await s.wide();
    await until(async () => (await s.id('manual-cards').getByRole('radio').allInnerTexts()).join() === 'This card,All 3', 'the words in full');
    assert.equal(await s.size('padding'), '16 px');
    assert.equal(await dashed(s), 0);
    await allCards(s);
    await until(async () => (await s.size('padding')) === 'Mixed' || s.size('padding'), '"Mixed"');
    assert.equal(await s.ruler('padding').getAttribute('aria-valuetext'), 'Mixed: 8, 16, 24');
    assert.equal(await s.ruler('padding').locator('.ruler-dot').count(), 3, 'a dot for each');
    assert.equal(await s.ruler('padding').locator('.ruler-handle').count(), 0);
    assert.equal(await s.changes(), 0, 'the choice alone is no change');
    // Shown on all three while it is dragged, and nowhere else.
    await s.drag('padding', 32, true);
    await cardsHave(s, 'padding-left', ['32px', '32px', '32px']);
    assert.equal(await s.changes(), 0, 'a preview counted');
    assert.ok(await s.id('manual-undo').isDisabled(), 'a preview in Undo');
    assert.equal(s.file(), source, 'a preview in the source');
    await s.page.keyboard.press('Escape');
    await cardsHave(s, 'padding-left', ['8px', '16px', '24px']);
    await s.page.mouse.up();
    assert.equal(await s.changes(), 0);
    await s.drag('padding', 32);
    await cardsHave(s, 'padding-left', ['32px', '32px', '32px']);
    await until(async () => (await s.changes()) === 1 || s.changes(), 'one change for the three');
    assert.equal(await s.size('padding'), '32 px');
    assert.deepEqual(s.errors, []);
    await s.page.locator('[data-control=InnerSpace]').getByTestId('manual-before').click();
    await cardsHave(s, 'padding-left', ['8px', '16px', '24px']);
    assert.equal(await s.changes(), 0);
    assert.equal(await s.size('padding'), 'Mixed');
    await s.slide('padding', 20);
    await cardsHave(s, 'padding-left', ['20px', '20px', '20px']);
    const before = s.writes.length;
    await s.id('manual-save').click();
    await s.has(source.replace(/padding: (8|16|24)px/g, 'padding: 20px'));
    assert.equal(s.writes.length, before + 1, 'one write');
    assert.equal(lastEdits(s).length, 3);
    for (const e of lastEdits(s)) assert.ok(e.expectPlace, `no place sent: ${JSON.stringify(e)}`);
    await s.settled();
    // "All" stays, and one Undo takes all three back.
    assert.equal(await s.id('manual-cards-all').getAttribute('aria-checked'), 'true');
    await s.id('manual-undo').click();
    await until(async () => s.file() === source || s.file(), 'one Undo for the three');
    await cardsHave(s, 'padding-left', ['8px', '16px', '24px']);
    // Another element: "This card" again.
    await s.pick('h1', 'h1');
    assert.equal(await dashed(s), 0, 'outlines left');
    await pickCard(s, 0);
    assert.equal(await s.id('manual-cards-one').getAttribute('aria-checked'), 'true');
  },

  /** "This card" and "All" with changes that are not saved: none is lost; by
   * the keyboard; the way of Tab. */
  async cardswitch(s) {
    await s.show(cardsPage(['', '', '']).replace('<h1>Shop', '<h1>Switch'));
    const source = s.file();
    await s.edit();
    await pickCard(s, 1);
    await s.slide('padding', 16);
    await cardsHave(s, 'padding-left', ['12px', '16px', '12px']);
    await allCards(s);
    await cardsHave(s, 'padding-left', ['12px', '16px', '12px']);
    assert.equal(await s.size('padding'), 'Mixed');
    await s.slide('border-radius', 8);
    await cardsHave(s, 'border-top-left-radius', ['8px', '8px', '8px']);
    await until(async () => (await s.changes()) === 2 || s.changes(), 'the space of one, the corners of three');
    await s.id('manual-cards-all').focus();
    await s.page.keyboard.press('ArrowLeft');
    await until(async () => (await s.focus()) === 'manual-cards-one' || s.focus(), 'the focus goes along');
    assert.equal(await s.id('manual-cards-one').getAttribute('aria-checked'), 'true');
    await cardsHave(s, 'border-top-left-radius', ['8px', '8px', '8px']);
    assert.equal(await s.changes(), 2, 'a change lost by the switch');
    assert.equal(await s.size('padding'), '16 px');
    // One of the three goes its own way: a change more.
    await s.slide('border-radius', 12);
    await cardsHave(s, 'border-top-left-radius', ['8px', '12px', '8px']);
    await until(async () => (await s.changes()) === 3 || s.changes(), 'three changes');
    // Tab: the cards, Undo (nothing to undo), "All properties", Delete …
    await s.id('manual-cards-one').focus();
    const way = [];
    for (let i = 0; i < 6; i++) {
      await s.page.keyboard.press('Tab');
      way.push(await s.focus());
    }
    if (s.page.context().browser().browserType().name() === 'chromium') {
      assert.deepEqual(way.slice(0, 5), ['manual-all', 'manual-delete', 'manual-discard', 'manual-save', 'tool-close']);
    }
    await s.id('manual-save').click();
    const styled = (style) => `<div class="card" style="${style}">`;
    await until(async () => (s.file().match(/<div class="card" style="[^"]*">/g) ?? []).join() === [styled('border-radius: 8px'), styled('border-radius: 12px; padding: 16px'), styled('border-radius: 8px')].join() || s.file(), 'each its own');
    await s.settled();
    await s.id('manual-undo').click();
    await until(async () => s.file() === source || s.file(), 'one Undo');
    // Discard takes all of them.
    await s.settled();
    await allCards(s);
    await s.slide('padding', 20);
    await cardsHave(s, 'padding-left', ['20px', '20px', '20px']);
    await s.id('manual-discard').click();
    await cardsHave(s, 'padding-left', ['12px', '12px', '12px']);
    assert.equal(await s.changes(), 0);
    assert.equal(s.file(), source);
  },

  /** Cards that read the same, that share a `data-od-id`, and that a script
   * drew again: each gets its own. One that a script made is not counted. */
  async cardstwins(s) {
    const inner = () => '<h3>Tea</h3>';
    let title = 0;
    for (const [what, options] of [
      ['alike', { inner }],
      ['one name', { inner, more: ' data-od-id="card"' }],
      ['drawn again', { end: '<script>row.innerHTML = row.innerHTML; row.dataset.done = 1</script>' }],
      ['one name, drawn again', { more: ' data-od-id="card"', end: '<script>row.innerHTML = row.innerHTML; row.dataset.done = 1</script>' }],
      ['one made', { end: '<script>row.insertAdjacentHTML("beforeend", \'<div class="card"><h3>New</h3></div>\')</script>' }],
    ]) {
      title += 1;
      await s.show(cardsPage(['', '', ''], options).replace('<h1>Shop', `<h1>Page ${title}`));
      const source = s.file();
      if (title === 1) await s.edit();
      await pickCard(s, 2);
      await allCards(s);
      await s.slide('padding', 20);
      const more = what === 'one made' ? ['12px'] : [];
      await cardsHave(s, 'padding-left', ['20px', '20px', '20px', ...more]);
      await until(async () => (await s.changes()) === 1 || s.changes(), `${what}: one change`);
      await s.id('manual-save').click();
      const more2 = options.more ?? '';
      const want = source.split('\n').map((l) => (l.startsWith(`<div class="card"${more2}>`) ? l.replace(`<div class="card"${more2}>`, `<div class="card"${more2} style="padding: 20px">`) : l)).join('\n');
      await until(async () => s.file() === want || s.file(), `${what}: written to each`);
      for (const e of lastEdits(s)) assert.ok(e.expectPlace, `${what}: no place sent`);
      await s.settled();
      // One of them alone.
      await s.id('manual-cards-one').click();
      await s.slide('padding', 24);
      await s.id('manual-save').click();
      const lines = want.split('\n');
      const last = lines.findLastIndex((l) => l.startsWith('<div class="card"'));
      lines[last] = lines[last].replace('20px', '24px');
      await until(async () => s.file() === lines.join('\n') || s.file(), `${what}: the third alone`);
      await s.settled();
    }
  },

  /** An agent changes, or takes out, one of the three before Save: said, and
   * the others are written. A Save that comes before the app knows is
   * refused whole. */
  async cardsagent(s) {
    const source = cardsPage(['', '', '']).replace('<h1>Shop', '<h1>Agent');
    await s.show(source);
    await s.edit();
    await pickCard(s, 0);
    await allCards(s);
    await s.slide('padding', 20);
    await cardsHave(s, 'padding-left', ['20px', '20px', '20px']);
    const theirs = source.replace('Fresh leaf 2.', 'Black leaf 2.');
    s.write('index.html', theirs);
    await s.frame.locator('.card', { hasText: 'Black leaf 2.' }).waitFor();
    await s.settled();
    await cardsHave(s, 'padding-left', ['20px', '12px', '20px']);
    await s.id('tool-status').filter({ hasText: '1' }).waitFor();
    assert.equal(await s.changes(), 1);
    await until(async () => (await s.size('padding')) === 'Mixed' || s.size('padding'), 'they differ now');
    await s.id('manual-save').click();
    const pad = (page, ...at) => { let i = 0; return page.replace(/<div class="card">/g, (m) => (at.includes(i++) ? '<div class="card" style="padding: 20px">' : m)); };
    await until(async () => s.file() === pad(theirs, 0, 2) || s.file(), 'the two that are still the same');
    await s.settled();
    // The second goes while all are chosen.
    s.write('index.html', source);
    await s.frame.locator('.card', { hasText: 'Fresh leaf 2.' }).waitFor();
    await s.settled();
    await s.page.locator('[data-testid="manual-cards"][data-count="3"]').waitFor();
    await s.slide('padding', 20);
    await cardsHave(s, 'padding-left', ['20px', '20px', '20px']);
    const gone = source.replace(/<div class="card"><h3>Tea 2.*\n/, '');
    s.write('index.html', gone);
    await until(async () => (await s.frame.locator('.card').count()) === 2, 'two cards');
    await s.settled();
    await s.page.locator('[data-testid="manual-cards"][data-count="2"]').waitFor();
    // The third is called as the second was, and nothing proves which it is.
    await cardsHave(s, 'padding-left', ['20px', '12px']);
    await s.id('tool-status').filter({ hasText: '1' }).waitFor();
    await s.id('manual-save').click();
    await until(async () => s.file() === pad(gone, 0) || s.file(), 'the first alone');
    await s.settled();
    // The app does not know yet: nothing is written, and it says so.
    s.write('index.html', source);
    await s.frame.locator('.card', { hasText: 'Fresh leaf 2.' }).waitFor();
    await s.settled();
    await s.page.locator('[data-testid="manual-cards"][data-count="3"]').waitFor();
    await s.slide('padding', 20);
    await cardsHave(s, 'padding-left', ['20px', '20px', '20px']);
    let after;
    await s.page.route(/\/source-edits$/, async (route) => {
      after = theirs;
      s.write('index.html', theirs);
      await route.fallback();
    }, { times: 1 });
    await s.id('manual-save').click();
    await until(async () => !!after, 'the agent was first');
    await s.id('manual-error').or(s.id('tool-status')).first().waitFor();
    assert.equal(s.file(), theirs, 'something was written');
    assert.equal(await s.id('manual-saved').count(), 0, '"Saved" was said');
  },

  /** The card picked is deleted, and one taken out by a script, while "All" is
   * chosen: what was tried on the others stays theirs. */
  async cardsgone(s) {
    const source = cardsPage(['', '', '']).replace('<h1>Shop', '<h1>Gone');
    await s.show(source);
    await s.edit();
    await pickCard(s, 1);
    await allCards(s);
    await s.slide('padding', 20);
    await cardsHave(s, 'padding-left', ['20px', '20px', '20px']);
    await s.id('manual-delete').click();
    await until(async () => (await s.frame.locator('.card').count()) === 2, 'the card gone');
    await s.settled();
    await cardsHave(s, 'padding-left', ['20px', '20px']);
    await until(async () => (await s.changes()) === 1 || s.changes(), 'the two others');
    await s.id('manual-save').click();
    const gone = source.replace(/<div class="card"><h3>Tea 2.*\n/, '');
    await until(async () => s.file().replace('\n\n', '\n') === gone.replaceAll('<div class="card">', '<div class="card" style="padding: 20px">') || s.file(), 'written to the two');
    await s.settled();
    await pickCard(s, 0, 2);
    // The page is read once more when the pointer has left it. After the card
    // is gone, that read alone takes "All" away, and nothing is left to say.
    const rested = s.page.evaluate(() => new Promise((done) => {
      const hear = (e) => {
        if (e.data?.type !== 'od:inspect-result' || !e.data.rest) return;
        removeEventListener('message', hear, true);
        done();
      };
      addEventListener('message', hear, true);
    }));
    await allCards(s, 2);
    await rested;
    // By a script, with no load: said at the next change.
    await s.frame.locator('body').evaluate(() => document.querySelectorAll('.card')[1].remove());
    await s.slide('padding', 24);
    await until(async () => (await s.css('.card', 'padding-left')) === '24px', 'the one left');
    await s.id('tool-status').waitFor();
    const now = s.file();
    await s.id('manual-save').click();
    await until(async () => s.file() === now.replace('padding: 20px', 'padding: 24px') || s.file(), 'the first alone');
  },

  /** Colours that differ: "Mixed", no swatch checked, a dot at each; one with
   * a gradient, one with `!important`. */
  async cardcolours(s) {
    const page = cardsPage(['background: #ffffff', 'background: #ffcc00', 'background: linear-gradient(red, blue)']).replace('<h1>Shop', '<h1>Colours');
    await s.show(page);
    await s.edit();
    await s.wide();
    await pickCard(s, 0);
    const bg = 'background-color';
    await s.id(`manual-colors-${bg}`).locator('[role=radio][aria-checked=true]').waitFor();
    await allCards(s);
    await s.id(`manual-mixed-${bg}`).getByText('Mixed', { exact: true }).waitFor();
    assert.equal(await s.checked(bg), '', 'a swatch checked');
    const dots = () => s.id(`manual-colors-${bg}`).locator('.in-use').count();
    assert.equal(await dots(), 3, 'white, yellow and the gradient');
    // Resting on one shows it on all; none keeps its gradient over it.
    const pick = s.id(`manual-colors-${bg}`).locator('[data-testid="manual-color-background-color"].in-use').first();
    const box = await pick.boundingBox();
    await s.page.mouse.move(box.x + 6, box.y + 6);
    await s.page.mouse.move(box.x + 9, box.y + 9);
    await cardsHave(s, 'background-image', ['none', 'none', 'none']);
    assert.equal(await s.changes(), 0, 'a preview counted');
    await s.page.mouse.move(5, 5);
    await until(async () => (await s.css('.card >> nth=2', 'background-image')).startsWith('linear') , 'the gradient back');
    await pick.click();
    await cardsHave(s, 'background-image', ['none', 'none', 'none']);
    await until(async () => (await s.changes()) === 1 || s.changes(), 'one change');
    assert.equal(await dots(), 0, 'dots left');
    assert.notEqual(await s.checked(bg), '');
    await s.page.locator('[data-control=Background]').getByTestId('manual-before').click();
    await cardsHave(s, bg, ['rgb(255, 255, 255)', 'rgb(255, 204, 0)', 'rgba(0, 0, 0, 0)']);
    assert.ok((await s.css('.card >> nth=2', 'background-image')).startsWith('linear'), 'the gradient lost');
    assert.equal(await s.changes(), 0);
    assert.equal(s.file(), page);
    // One that keeps its own: said, and forced on that one alone.
    await s.show(cardsPage(['', '', ''], { css: '.card:nth-child(2){padding:12px!important}' }).replace('<h1>Shop', '<h1>Strong'));
    await pickCard(s, 0);
    await allCards(s);
    await s.slide('padding', 13).catch(() => {});
    await s.id('manual-not-changed').waitFor();
    await s.id('manual-change-it').click();
    await s.id('manual-not-changed').waitFor({ state: 'detached' });
    await until(async () => new Set(await s.frame.locator('.card').evaluateAll((l) => l.map((e) => getComputedStyle(e).paddingLeft))).size === 1, 'all three follow');
    await s.id('manual-save').click();
    await until(async () => (s.file().match(/style="padding: [\d.]+px"/g)?.length === 2 && s.file().match(/style="padding: [\d.]+px !important"/g)?.length === 1) || s.file(), 'forced where it is needed');
  },

  /** The space above and below a section by the handles on the page. */
  async handles(s) {
    // 72 px is a size of this page, so it is a mark of the ruler.
    const source = cardsPage(['', '', ''], { end: '<footer style="padding: 72px 0">Foot</footer>' }).replace('<h1>Shop', '<h1>Handles');
    await s.show(source);
    await s.edit();
    await s.frame.locator('#sec').click(EDGE);
    await s.picked('section');
    await until(async () => !!(await spaceParts(s)).bottom, 'the handles');
    await s.ruler('padding-bottom').locator('.ruler-mark').first().waitFor();
    let parts = await spaceParts(s);
    assert.deepEqual([parts.top.label, parts.bottom.label], ['above 28', 'below 60']);
    assert.deepEqual([parts.top.band.height, parts.bottom.band.height].map(Math.round), [28, 60]);
    assert.deepEqual([parts.top.changing, parts.bottom.changing], ['false', 'false']);
    const drag = async (side, by, { up = true, shift = false } = {}) => {
      const at = s.frame.locator(`[data-od-space=${side}]`);
      const b = await at.boundingBox();
      // `by` is in pixels of the page, which is shown smaller.
      by *= b.width / (await at.evaluate((e) => e.getBoundingClientRect().width));
      const [x, y] = [b.x + b.width / 2, b.y + b.height / 2];
      await s.page.mouse.move(x, y);
      if (shift) await s.page.keyboard.down('Shift');
      await s.page.mouse.down();
      for (let i = 1; i <= 6; i++) await s.page.mouse.move(x, y + (by * i) / 6);
      if (up) await s.page.mouse.up();
      if (shift) await s.page.keyboard.up('Shift');
    };
    // While it is dragged it is a preview; Esc takes it back.
    await drag('bottom', 11, { up: false });
    await until(async () => (await s.css('#sec', 'padding-bottom')) === '72px' || s.css('#sec', 'padding-bottom'), 'the space below shown');
    parts = await spaceParts(s);
    assert.deepEqual([parts.top.changing, parts.bottom.changing], ['false', 'true'], 'the band that changes');
    assert.equal(await s.size('padding-bottom'), '72 px', 'the strip says it too');
    assert.equal(await s.changes(), 0, 'a preview counted');
    await s.page.keyboard.press('Escape');
    await until(async () => (await s.css('#sec', 'padding-bottom')) === '60px', 'Esc');
    await s.page.mouse.move(300, 200);
    await s.page.mouse.up();
    await s.picked('section');
    assert.equal(await s.changes(), 0, 'let go after Esc');
    // With Shift it does not stop at the mark near to it.
    await drag('bottom', 15, { up: false, shift: true });
    await until(async () => { const px = parseFloat(await s.css('#sec', 'padding-bottom')); return (px > 72 && px < 78) || px; }, 'a size between the marks');
    await s.page.keyboard.press('Escape');
    await s.page.mouse.up();
    await until(async () => (await s.css('#sec', 'padding-bottom')) === '60px', 'Esc again');
    await drag('bottom', 11);
    await until(async () => (await s.css('#sec', 'padding-bottom')) === '72px' || s.css('#sec', 'padding-bottom'), 'the space below');
    assert.equal(await s.css('#sec', 'padding-top'), '28px', 'the space above moved');
    await until(async () => (await s.changes()) === 1 || s.changes(), 'one change');
    parts = await spaceParts(s);
    assert.deepEqual([parts.top.label, parts.bottom.label], ['above 28', 'below 72']);
    assert.equal(parts.bottom.changing, 'true', 'the one changed last is darker');
    // A press alone changes nothing, and picks nothing.
    await drag('top', 0);
    await s.picked('section');
    assert.equal(await s.changes(), 1);
    await s.id('manual-save').click();
    await s.has('<section id="sec" style="padding-bottom: 72px">');
    await s.settled();
    // Not in the source, nor in a picture of the page; gone with the mode.
    assert.ok(!/data-od|above|below/.test(s.file()), s.file());
    assert.equal(await s.frame.locator('[data-od-space]:not([data-od-bridge-ui], [data-od-bridge-ui] *)').count(), 0, 'a handle that a picture of the page would hold');
    await until(async () => !!(await spaceParts(s)).top, 'the handles after a load');
    // It stops at the marks of the ruler: near to one, on it.
    const marks = await s.marks('padding-top');
    const mark = marks.find((m) => m > 40);
    await drag('top', mark - 28 + 2);
    await until(async () => (await s.css('#sec', 'padding-top')) === `${mark}px` || s.css('#sec', 'padding-top'), 'the mark near to it');
    assert.equal(await s.css('#sec', 'padding-bottom'), '72px');
    await s.pick('h1', 'h1');
    await until(async () => { const p = await spaceParts(s); return !p.top && !p.bottom; }, 'gone with the section');
    await s.frame.locator('#sec').click(EDGE);
    await s.picked('section');
    await until(async () => !!(await spaceParts(s)).top, 'back with it');
    await s.id('tool-close').click();
    await until(async () => { const p = await spaceParts(s); return !p.top && !p.bottom; }, 'gone with Edit');
    assert.equal(await dashed(s), 0);
  },
});

/** The header with the cards in the languages with the longest words, both
 * windows, and the pictures of the report. */
async function cardlooks(browser, name) {
  const wrong = [];
  const long = 'Fresh green tea from the hills of the north, picked by hand in the early morning';
  const inner = (i) => `<h3>${i === 1 ? long : `Tea ${i + 1}`}</h3><p>Fresh leaf.</p>`;
  const page = cardsPage(['background: #ffffff; padding: 8px', 'background: #ffcc00; padding: 16px', 'padding: 24px'], { inner }).replace('<div id="row">', '<section id="row" style="padding: 10px"><h2>The teas of this winter and of the spring</h2><div style="padding: 9px">').replace('</div>\n<section', '</div></section>\n<section');
  const shots = [['en', 'light'], ['en', 'dark'], ['vi', 'light'], ['vi', 'dark']];
  const plain = ['de', 'fr', 'ru', 'hu'].map((l) => [l, 'light']);
  const asked = process.env.OD_EDIT_LOCALES?.split(',');
  for (const [locale, colorScheme] of [...plain, ...shots].filter(([l]) => !asked || asked.includes(l))) {
    await config({ locale });
    for (const [width, height, want, files] of [[1360, 860, 134, true], [900, 600, 199, false], [900, 600, 199, true]]) {
      const s = await studio(browser, { width, height, colorScheme });
      const at = `${name} ${locale} ${colorScheme} ${width}x${height}${files ? ' beside the files' : ''}`;
      s.write('index.html', page);
      await s.frame.locator('.card').first().waitFor();
      await s.settled();
      if (!files) await s.wide();
      await s.edit();
      const whole = async (what) => {
        // The header takes its narrow form in the frame after the cards come.
        await s.page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
        wrong.push(...[...await squeezed(s.page), ...await cut(s.page)].map((w) => `${at}, ${what}: ${w}`));
        const high = (await s.id('tool-panel').boundingBox()).height;
        if (Math.round(high) !== want) wrong.push(`${at}, ${what}: ${high} px high`);
        const head = await s.page.locator('.strip-head').evaluate((h) => [h.scrollWidth - h.clientWidth, h.scrollHeight - h.clientHeight]);
        if (head.some((o) => o > 0)) wrong.push(`${at}, ${what}: the header overflows ${head}`);
        const [cards, undo] = await Promise.all(['manual-cards', 'manual-undo'].map((i) => s.id(i).boundingBox()));
        if (cards.x + cards.width > undo.x + 1) wrong.push(`${at}, ${what}: the cards are under Undo`);
      };
      const shot = (what) => s.page.screenshot({ path: `${OUT}edit-cards-${what}-${name}-${locale}-${colorScheme}-${width}${files ? '-files' : ''}.png` });
      await pickCard(s, 1);
      await whole('this card');
      await allCards(s);
      await s.id('manual-mixed-background-color').waitFor({ state: 'attached' });
      await whole('mixed');
      await shot('mixed');
      await s.slide('padding', 20);
      await until(async () => (await s.changes()) === 1, 'a change');
      await whole('changed');
      await shot('changed');
      await s.frame.locator('#sec').click(EDGE);
      await s.picked('section');
      await until(async () => !!(await spaceParts(s)).bottom, 'the handles');
      await s.slide('padding-bottom', 72);
      await until(async () => (await s.css('#sec', 'padding-bottom')) === '72px', 'the space below');
      await shot('handles');
      assert.deepEqual(s.errors, [], `${at}: page errors`);
      await s.context.close();
    }
  }
  assert.deepEqual(wrong, [], 'not whole');
  await config({ locale: 'en' });
}

/** The cases that open their own studio, one engine after the other. The two
 * longest, `looks` and `cardlooks`, are in different halves (OD_E2E_PART). */
const ALONE = { small, strip, counted, cardlooks, looks, made, heads, headpress };
/** `OD_EDIT_ONLY`: the cases to run, by name; none asked for, all of them. */
const only = ONLY?.split(',').map((n) => n.trim()).filter(Boolean) ?? [];
const [part, parts] = (process.env.OD_E2E_PART || '1/1').split('/').map(Number);
assert.ok(part >= 1 && part <= parts, `OD_E2E_PART is K/N, not ${process.env.OD_E2E_PART}`);
const mine = [CASES, ALONE].flatMap((cases) => Object.keys(cases).filter((_, i) => i % parts === part - 1));
const wanted = (label) => (only.length ? only : mine).includes(label);

const failed = [];
try {
  // A name mistyped would run nothing, and pass.
  assert.deepEqual(only.filter((n) => !(n in CASES) && !(n in ALONE)), [], 'OD_EDIT_ONLY names cases that there are not');
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon healthy', 30_000);
  await config({ onboardingCompleted: true, agentId: 'claude', locale: 'en' });
  // The engines side by side: each case has a project of its own.
  await Promise.all([[chromium, 'chromium'], [webkit, 'webkit']].map(async ([engine, name]) => {
    const browser = await engine.launch();
    try {
      for (const [label, run] of Object.entries(CASES)) {
        if (!wanted(label)) continue;
        const start = Date.now();
        let s;
        try {
          s = await studio(browser);
          await run(s);
          assert.deepEqual(s.errors, [], 'page errors');
          log(`${name} ${label} ok ${Date.now() - start} ms${s.at.late ? `, told of a change ${s.at.late} times after a wait for it` : ''}`);
        } catch (e) {
          failed.push(`${name} ${label}: ${e.stack}`);
          log(`${name} ${label} FAILED`, e.message, `at ${Date.now()}`, JSON.stringify(s?.at), s?.errors.length ? `page errors: ${s.errors.join(' | ').slice(0, 2000)}` : '');
          await s?.page.screenshot({ path: `${OUT}edit-failed-${name}-${label}.png` }).catch(() => {});
        } finally {
          await s?.context.close();
        }
      }
    } finally {
      await browser.close();
    }
  }));
  // On their own: some set the language of the app.
  for (const [label, run] of Object.entries(ALONE)) {
    if (!wanted(label)) continue;
    for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) {
      const browser = await engine.launch();
      const start = Date.now();
      await run(browser, name).then(() => log(`${name} ${label} ok ${Date.now() - start} ms`), (e) => failed.push(`${name} ${label}: ${e.stack}`)).finally(() => browser.close());
    }
  }
  await config({ locale: 'en' });
} finally {
  daemon.kill('SIGTERM');
  await new Promise((r) => (daemon.exitCode !== null ? r() : daemon.once('exit', r)));
  rmSync(data, { recursive: true, force: true });
}
// The run again on CI (run.sh) takes these cases alone: all of them take longer
// than the job has left.
if (failed.length && process.env.OD_E2E_AGAIN) {
  writeFileSync(process.env.OD_E2E_AGAIN, `OD_EDIT_ONLY=${[...new Set(failed.map((f) => f.split(/[ :]/)[1]))].join(',')}`);
}
assert.deepEqual(failed, [], failed.join('\n\n'));
log('PASS');
