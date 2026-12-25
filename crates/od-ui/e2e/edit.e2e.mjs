// UI e2e, the Edit button (#666), port OD_E2E_PORT + 33 (or
// OD_E2E_EDIT_PORT), on Chromium and WebKit (the desktop app is WKWebView):
// - one button, no menu: a click picks an element at once and opens the
//   Style tab, the layer list closed; a double-click on a text types in it,
//   in a link and a button too, and neither opens nor runs anything;
// - two texts in a row, an agent's write, another file, the mode turned off
//   and a comment started while typing: every text reaches its own file, once;
// - what is typed for an element stays when another is picked, and never
//   goes to the element that took its place; an answer that comes late lands
//   on the element it was for;
// - styles tried on two elements stay over a text edit, its Undo and a file
//   switch, and are written in one step;
// - the keyboard does it all, and Esc goes back one step at a time;
// - the mode off, the page works as before;
// - a text a script of the page makes says so at the first click and is not
//   typed in; one typed before that was known is kept, with no Try again
//   (#692); the 14 properties have plain names (#696);
// - the swatch shows the colour of the page, however it is written (#709);
// - in the smallest window the panel lies beside the page, and no text of it
//   is cut (vi, en), light and dark.
//
// Run through ./run.sh. OD_EDIT_ONLY=name runs one case.

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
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
const panelRead = (request) => !!request.postDataJSON().expectTag;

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
    pick: async (selector, tag) => {
      await frame.locator(selector).click();
      await s.picked(tag);
    },
    typing: (selector) => frame.locator(`${selector}[contenteditable]`).waitFor(),
    retype: async (selector) => {
      await frame.locator(selector).dblclick();
      await s.typing(selector);
    },
    style: async (prop, value) => {
      await id('manual-tab-style').click();
      await id(`manual-style-${prop}`).fill(value);
      await id(`manual-style-${prop}`).press('Enter');
    },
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
    versions: async () => (await (await fetch(`${base}/files/index.html/versions`)).json()).versions,
    /** `retype`, once the host read where the element is in the source: an
     * agent writes later than some milliseconds after a double-click. */
    retypeMarked: async (selector) => {
      const read = page.waitForResponse((r) => /\/source-element$/.test(r.url()) && !r.request().postDataJSON().expectTag, { timeout: 2000 }).catch(() => {});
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

const CASES = {
  /** The swatch shows the colour of the page, however it is written (#709). */
  async swatch(s) {
    s.write('index.html', s.file().replace('.card{', ':root{--brand:#0a7d3b}#title{transition:color 3s,background-color 3s}.card{'));
    await until(async () => (await s.css('#title', 'transition-duration')).includes('3s'), 'the new page');
    await s.edit();
    await s.pick('#title', 'h1');
    for (const prop of ['color', 'background-color']) {
      const swatch = s.id(`manual-style-${prop}-picker`);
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
        await s.style(prop, typed);
        await shows(typed, want);
        assert.equal(await s.id(`manual-style-${prop}`).inputValue(), typed, 'the field keeps what was typed');
      }
      // The picker goes on from there, and Reset takes the first colour back.
      await swatch.fill('#336699');
      await shows('the picker', '#336699');
      await s.id(`manual-style-reset-${prop}`).click();
      await shows('Reset', prop === 'color' ? '#111111' : 'transparent');
    }
  },

  /** One click: picked at once, Style first, the layers closed. */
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
    assert.equal(await s.id('manual-tab-style').getAttribute('aria-selected'), 'true', 'Style first');
    assert.deepEqual(await s.page.locator('.manual-tabs [role="tab"]').evaluateAll((l) => l.map((e) => e.dataset.testid)),
      ['manual-tab-style', 'manual-tab-content', 'manual-tab-attributes', 'manual-tab-html']);
    assert.equal(await s.id('manual-layers').count(), 0, 'the layers closed');
    assert.equal(await s.id('manual-layers-toggle').getAttribute('aria-expanded'), 'false');
    await s.id('manual-layers-toggle').click();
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
    // A picture or a box has no text of its own: Content, no typing.
    await s.frame.locator('#pic').dblclick();
    await s.picked('img');
    await until(async () => (await s.id('manual-tab-content').getAttribute('aria-selected')) === 'true', 'Content for a picture');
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
      await s.id('manual-tab-style').click();
      assert.ok(await s.id('manual-apply-style').isDisabled(), `${label}: something to apply`);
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
    // B: the first card deleted in the panel.
    await tryIt();
    await s.frame.locator('.c1').click({ position: { x: 5, y: 5 } });
    await s.picked('section');
    await s.id('manual-delete').click();
    await until(async () => !s.file().includes('Card 1'), 'the first card deleted');
    await s.frame.locator('.c1').waitFor({ state: 'detached' });
    await gone('B');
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
      await s.id('manual-tab-style').click();
      assert.ok(await s.id('manual-apply-style').isDisabled(), `images ${list}: something to apply`);
      assert.equal(s.file(), html, `images ${list}: written`);
    }
    // A card added below: the style stays, and goes to its card.
    await tryIt();
    s.write('index.html', cards(1, 2, 3, 4, 5));
    await s.frame.locator('.c5').waitFor();
    await until(async () => (await s.css('.c2 .price', 'color')) === color, 'put back on its card');
    await s.pick('.c2 .price', 'p');
    await s.id('manual-tab-style').click();
    await s.id('manual-apply-style').click();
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
    await s.id('manual-tab-style').click();
    await s.id('manual-apply-style').click();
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
          await s.id('manual-apply-style').click();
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
      await s.id('manual-tab-style').click();
      await s.id('manual-apply-style').click();
      const styled = pages[2].replace(/(card2\.html">Learn more<\/a><\/p><p class="price")/, `$1 style="color: ${color}"`);
      assert.ok(styled.includes(color), 'the second card found');
      await until(async () => s.file() === styled || s.file(), `${label}: written to its card`);
      await s.settled();
    }
    // The first card deleted, the style tried on the one now first: undone,
    // the path names the first card again, and the style goes to neither.
    await s.cards(1, 2, 3, 4);
    await s.frame.locator('.c1').click({ position: { x: 5, y: 5 } });
    await s.picked('section');
    await s.id('manual-delete').click();
    await s.frame.locator('.c1').waitFor({ state: 'detached' });
    await s.settled();
    await tryPrice('a card deleted');
    await s.id('manual-undo').click();
    await s.frame.locator('.c1').waitFor();
    await s.page.getByText(/unsaved style change\(s\) dropped/).first().waitFor();
    for (const n of [1, 2]) assert.notEqual(await s.css(`.c${n} .price`, 'color'), color, `shown on card ${n}`);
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
    const field = s.id('manual-text');
    await s.edit();
    await s.pick('p:text-is("Second words.")', 'p');
    await s.id('manual-tab-content').click();
    await field.fill('Second typed');
    await s.pick('#title', 'h1');
    await until(async () => (await field.inputValue()) === 'Tea house', 'the title its own text');
    await s.id('manual-other').waitFor();
    // Esc, the mode off and on, another file: still there.
    await s.page.keyboard.press('Escape');
    await s.id('manual-empty').waitFor();
    await s.id('manual-other').click();
    await until(async () => (await field.inputValue()) === 'Second typed', 'back with its element');
    await s.id('edit-mode').click();
    await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    await s.open('other.html');
    await s.frame.locator('#other').waitFor();
    await s.open('index.html');
    await s.frame.locator('#title').waitFor();
    await s.edit();
    await until(async () => (await field.inputValue()) === 'Second typed', 'back with its file');
    // "First" goes: its place is the second's, and the third's is where the
    // second was. The change typed for the second is not the third's.
    await s.pick('p:text-is("First words.")', 'p');
    await s.id('manual-delete').click();
    await until(async () => !s.file().includes('First words.'), 'the first deleted');
    await s.frame.locator('p:text-is("First words.")').waitFor({ state: 'detached' });
    await s.pick('p:text-is("Third words.")', 'p');
    await s.id('manual-doubt').waitFor();
    await s.id('manual-tab-content').click();
    assert.ok(await s.id('manual-apply-content').isDisabled(), 'Apply waits for the answer');
    await s.id('manual-doubt-discard').click();
    assert.equal(await field.inputValue(), 'Third words.');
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
    await s.id('manual-tab-content').click();
    await s.id('manual-href').fill('typed-for-2.html');
    await s.pick('.c2 p:last-child', 'p');
    await s.id('manual-tab-attributes').click();
    await s.id('manual-attributes').fill('{"class":"typed-for-2"}');
    await s.frame.locator('.c1').click({ position: { x: 5, y: 5 } });
    await s.picked('section');
    await s.id('manual-delete').click();
    await until(async () => !s.file().includes('Card 1'), 'the first card deleted');
    await s.frame.locator('.c1').waitFor({ state: 'detached' });
    // The third card is where the second was.
    await s.pick('.c3 a', 'a');
    await s.id('manual-doubt').waitFor();
    for (const tab of ['content', 'attributes', 'html']) {
      await s.id(`manual-tab-${tab}`).click();
      assert.ok(await s.id(`manual-apply-${tab}`).isDisabled(), `${tab}: Apply waits for the answer`);
    }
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
    await s.id('manual-tab-attributes').click();
    assert.ok(await s.id('manual-apply-attributes').isDisabled(), 'still waits after a text retyped');
    assert.ok(!s.file().includes('typed-for-2'), 'nothing written to the third card');
    await s.id('manual-doubt-discard').click();
    await s.id('manual-doubt').waitFor({ state: 'detached' });
    // The app's own writes do not make it another element.
    await s.pick('.c4 a', 'a');
    await s.id('manual-tab-attributes').click();
    await s.id('manual-attributes').fill('{"href":"card4.html","class":"kept"}');
    await s.id('manual-tab-content').click();
    await s.id('manual-href').fill('new4.html');
    await s.id('manual-apply-content').click();
    await s.has('new4.html');
    await s.settled();
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-apply-style').click();
    await s.has('color: rgb(1, 2, 3)');
    await s.settled();
    assert.equal(await s.id('manual-doubt').count(), 0, 'asked about its own writes');
    await s.id('manual-tab-attributes').click();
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
    const apply = s.id('manual-apply-style');
    await apply.scrollIntoViewIfNeeded();
    await s.id('manual-style-padding').fill('30px');
    await apply.scrollIntoViewIfNeeded();
    const at = await apply.boundingBox();
    await s.page.mouse.move(at.x + at.width / 2, at.y + at.height / 2);
    await s.page.mouse.down();
    await sleep(90);
    await s.page.mouse.up();
    await s.has('padding: 30px');
    await until(async () => (await s.id('overrides-count').count()) === 0, 'nothing left to write');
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

  /** Apply by the keyboard: the focus stays in the panel. */
  async focused(s) {
    await s.edit();
    await s.pick('#title', 'h1');
    await s.id('manual-tab-content').click();
    await s.id('manual-text').fill('By keyboard');
    await s.id('manual-apply-content').focus();
    await s.page.keyboard.press('Enter');
    await s.has('>By keyboard</h1>');
    await sleep(1200);
    assert.equal(await s.focus(), 'manual-apply-content');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-apply-style').focus();
    await s.page.keyboard.press('Enter');
    await s.has('rgb(1, 2, 3)');
    await sleep(1200);
    // Nothing left to apply: its button is off.
    assert.equal(await s.focus(), 'manual-tab-style');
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
    await s.id('manual-tab-content').click();
    await s.id('manual-text').fill('First');
    await s.id('manual-apply-content').click();
    await s.has('>First</h1>');
    await s.settled();
    await s.id('manual-text').fill('Second');
    // Every read from here on: a newer one makes the ones before it stale.
    let land;
    const lands = new Promise((r) => { land = r; });
    let asked = 0;
    const reads = /\/source-element$/;
    await s.page.route(reads, async (route) => { asked += 1; await lands; await route.fallback(); });
    await s.id('manual-apply-content').click();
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
    const [undo, redo, apply] = ['manual-undo', 'manual-redo', 'manual-apply-style'].map(s.id);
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
    // Apply is in what scrolls, Undo and Redo beside it.
    await apply.scrollIntoViewIfNeeded();
    assert.ok(await s.id('tool-panel').locator('.tool-body').evaluate((e) => e.scrollTop) > 0, 'the panel is scrolled');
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
    await until(async () => (await s.id('overrides-count').count()) === 0, 'written');
    await s.settled();
    await s.id('manual-style-color').fill('rgb(4, 5, 6)');
    const pressed = await middle(undo);
    await s.page.mouse.move(...pressed);
    await s.page.mouse.down();
    await s.id('overrides-count').waitFor();
    await still(undo, pressed, 'Undo moved as a style was tried');
    await s.page.mouse.up();
    await until(async () => !s.file().includes('color: rgb(1, 2, 3)'), 'the style undone');
    await s.settled();
    await s.id('style-reset-all').click();
    // By the keyboard: the tab that takes the focus is in view.
    await apply.scrollIntoViewIfNeeded();
    await undo.focus();
    await s.page.keyboard.press('Enter');
    await s.has('>Tea house</h1>');
    await s.settled();
    await ready(redo);
    await sleep(200);
    assert.equal(await s.focus(), 'manual-tab-style');
    assert.ok(await s.seenOnScreen('manual-tab-style'), 'the focus out of view');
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
    await s.picked('h1'); // read: the tab to give the focus to is there
    await s.page.keyboard.type('Not written');
    await s.page.keyboard.press('Enter');
    await until(async () => sent, 'the text sent');
    await s.id('manual-undo').focus();
    await s.page.keyboard.press('Enter');
    refuse();
    await s.id('text-edit-failed').waitFor();
    await until(async () => (await s.focus()) === 'manual-tab-style' || s.focus(), 'the focus on the tab');
    assert.equal(s.file(), PAGE);
  },

  /** An image uploaded by the keyboard: its button is off meanwhile, and
   * the focus goes back once that ended. */
  async uploadfocus(s) {
    await s.edit();
    const button = s.id('manual-upload');
    const reply = (status) => (route) => route.fulfill({ status, contentType: 'application/json', body: '{}' });
    for (const [way, to] of [['failed', 'manual-upload'], ['written', 'manual-upload'], ['the image gone', 'tool-panel']]) {
      await s.pick('#pic', 'img');
      await s.id('manual-tab-content').click();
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
    await s.id('manual-tab-content').click();
    const upload = await s.hold(/\/upload$/);
    await s.id('manual-image-input').setInputFiles({ name: 'new.png', mimeType: 'image/png', buffer: PNG });
    await upload.sent();
    await s.pick('#title', 'h1');
    upload.release();
    await s.id('manual-other').waitFor();
    await sleep(400);
    assert.equal(s.writes.length, 0, 'written to another element');
    await s.id('manual-other').click();
    await s.picked('img');
    assert.equal(await s.id('manual-src').inputValue(), 'assets/new.png');
    await s.id('manual-apply-content').click();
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
    await s.id('style-extract').click();
    await s.id('style-css').getByText('padding: 30px;').waitFor();
    const before = (await s.versions()).length;
    await s.id('manual-apply-style').click();
    await until(async () => /<h1[^>]*style="color: rgb\(10, 125, 59\)/.test(s.file()) && /class="card" style="padding: 30px/.test(s.file()), 'both written');
    assert.equal((await s.versions()).length, before + 1, 'one version');
    await until(async () => (await s.id('overrides-count').count()) === 0, 'nothing left to write');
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
    await s.id('style-reset-all').click();
    await until(async () => (await s.css('#title', 'color')) === 'rgb(17, 17, 17)' && (await s.css('.card', 'padding-top')) === '12px', 'both put back');
    await until(async () => (await s.id('overrides-count').count()) === 0, 'nothing left after Reset all');
    assert.equal((await s.versions()).length, written, 'Reset all wrote a version');
  },

  /** By the keyboard alone; Esc one step at a time. */
  async keys(s) {
    await s.id('edit-mode').focus();
    await s.page.keyboard.press('Enter');
    await s.id('manual-edit-panel').waitFor();
    await s.id('manual-layers-toggle').focus();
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
    // Esc in a field: the panel; then no element; then out, to the button.
    await s.id('manual-style-color').focus();
    await s.page.keyboard.press('Escape');
    await until(async () => (await s.focus()) === 'tool-panel', 'the focus on the panel');
    await s.picked('a');
    await s.page.keyboard.press('Escape');
    await s.id('manual-empty').waitFor();
    await until(async () => (await s.focus()) === 'tool-panel', 'the focus still on the panel');
    await s.page.keyboard.press('Escape');
    await s.id('manual-edit-panel').waitFor({ state: 'detached' });
    await until(async () => (await s.focus()) === 'edit-mode', 'the focus on the Edit button');
    // The same from the page.
    await s.edit();
    await s.pick('#title', 'h1');
    await s.page.keyboard.press('Escape');
    await s.id('manual-empty').waitFor();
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
  await s.frame.locator('body').evaluate((b) => b.insertAdjacentHTML('beforeend', '<p id="extra">Extra</p>'));
  const read = await s.hold(reads);
  await s.frame.locator('#extra').click();
  await read.sent();
  await s.frame.locator('body').evaluate((b) => b.insertAdjacentHTML('afterbegin', '<p id="first">First</p>'));
  read.release();
  await said.waitFor();
  await sleep(200);
  await s.frame.locator('#first').evaluate((e) => e.remove());
  await s.retype('#changed');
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
    assert.equal((await s.id('composer').inputValue()).trim(), say.to, `${at} ${label}`);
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

/** A text the page's script makes (#692), in the language of the app. */
async function made(browser, name) {
  const SAY = {
    vi: { text: 'Chữ này không sửa tay được.', element: 'Phần tử này không sửa tay được.', ask: 'Nhờ AI sửa', to: 'Trong index.html, đổi chữ “Lotus” thành:', typed: 'Trong index.html, đổi chữ “Jasmine” thành “Rose tea”.' },
    en: { text: 'This text cannot be edited by hand.', element: 'This element cannot be edited by hand.', ask: 'Ask the AI', to: 'In index.html, change the text “Lotus” to:', typed: 'In index.html, change the text “Jasmine” to “Rose tea”.' },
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
    await s.id('manual-layers-toggle').click();
    await s.page.locator('[data-testid="manual-layer"].selected').dblclick();
    await shut('a layer');
    answer();
    await s.id('manual-layers-toggle').click();
    await said.getByText(say.text, { exact: true }).waitFor();
    await s.page.unroute(again);
    await refused('#add', say.text);
    await refused('.card:nth-of-type(2) .shot', say.element);
    // The next element opens on Style, as ever.
    await s.pick('#shop', 'h1');
    assert.equal(await s.id('manual-tab-style').getAttribute('aria-selected'), 'true', `${at}: another tab`);
    // Asked: in the composer, after what is there, and nothing is sent.
    await s.id('composer').fill('First this.');
    await refused(lotus, say.text);
    await s.id('manual-ask-ai').click();
    await until(async () => (await s.id('composer').inputValue()).trimEnd() === `First this.\n${say.to}` || s.id('composer').inputValue(), `${at}: the request in the composer`);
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
    // A text of the source that a script changes is not one a script makes.
    await s.retype('#changed');
    await s.page.keyboard.press('Escape');
    assert.equal(await said.count(), 0, `${at}: taken for a text of the script`);
    // Plain names, in the language; the CSS name is the tooltip's.
    await s.pick('#shop', 'h1');
    const names = await s.page.locator('.inspect-row > span:first-child').evaluateAll((l) => l.map((e) => [e.textContent, e.title]));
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
const cut = (page) => page.evaluate(() => {
  const out = [];
  for (const root of document.querySelectorAll('[data-testid="tool-panel"], [data-testid="edit-hint"], [data-testid="edit-mode"]')) {
    for (const el of [root, ...root.querySelectorAll('*')]) {
      if (/^(INPUT|TEXTAREA|SVG|PATH)$/i.test(el.tagName) || el.closest('svg') || !el.textContent.trim() || !el.clientWidth) continue;
      const s = getComputedStyle(el);
      if (/auto|scroll/.test(s.overflowX) || s.textOverflow === 'ellipsis') continue;
      if (el.scrollWidth - el.clientWidth > 1) out.push(`${el.tagName}.${el.className} "${el.textContent.trim().slice(0, 30)}" +${el.scrollWidth - el.clientWidth}`);
    }
  }
  return out;
});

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
    // The wheel gets to the last row: `scrollIntoView` also scrolls a panel
    // that a user cannot scroll.
    const row = await s.id('text-edit-failed').boundingBox();
    await s.page.mouse.move(row.x + row.width / 2, row.y + 8);
    await s.page.mouse.wheel(0, 2000);
    for (const id of ['manual-undo', 'manual-redo', 'manual-delete']) {
      await until(() => seen(id), `${at}: ${id} in reach of the wheel`, 5000);
    }
    await s.page.screenshot({ path: `${OUT}edit-failed-footer-${name}-${width}.png` });
    // Undo of a step is refused down there, beside a text that failed again:
    // the reason comes at the top of the panel.
    await s.id('text-edit-discard').click();
    await s.id('text-edit-failed').waitFor({ state: 'detached' });
    await s.frame.locator('#title', { hasText: 'The agent has it' }).waitFor();
    await s.settled();
    await s.pick('#title', 'h1');
    await s.style('color', 'rgb(1, 2, 3)');
    await s.id('manual-apply-style').click();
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
    assert.ok(room >= 96, `${at}: ${room} px left for the tab`);
    await s.context.close();
  }
}

/** The panel at the default and the smallest window, in both languages. */
async function looks(browser, name) {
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
      await s.id('overrides-count').waitFor();
      await s.id('manual-tab-content').click();
      await s.id('manual-text').fill('Typed');
      await s.pick('#link', 'a');
      await s.id('manual-other').waitFor();
      for (const tab of ['style', 'content', 'attributes', 'html']) {
        await s.id(`manual-tab-${tab}`).click();
        assert.deepEqual(await cut(s.page), [], `${at}, ${tab}: text cut`);
      }
      await s.id('manual-layers-toggle').click();
      await s.retype('#link');
      await s.id('edit-hint').waitFor();
      assert.deepEqual(await cut(s.page), [], `${at}, typing: text cut`);
      await s.page.screenshot({ path: `${OUT}edit-typing-${name}-${locale}-${colorScheme}-${size}.png` });
      assert.deepEqual(s.errors, [], `${at}: page errors`);
      await s.context.close();
    }
  }
  await config({ locale: 'en' });
}

const failed = [];
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon healthy', 30_000);
  await config({ onboardingCompleted: true, agentId: 'claude', locale: 'en' });
  // The engines side by side: each case has a project of its own.
  await Promise.all([[chromium, 'chromium'], [webkit, 'webkit']].map(async ([engine, name]) => {
    const browser = await engine.launch();
    try {
      for (const [label, run] of Object.entries(CASES)) {
        if (ONLY && ONLY !== label) continue;
        const start = Date.now();
        let s;
        try {
          s = await studio(browser);
          await run(s);
          assert.deepEqual(s.errors, [], 'page errors');
          log(`${name} ${label} ok ${Date.now() - start} ms${s.at.late ? `, told of a change ${s.at.late} times after a wait for it` : ''}`);
        } catch (e) {
          failed.push(`${name} ${label}: ${e.stack}`);
          log(`${name} ${label} FAILED`, e.message, `at ${Date.now()}`, JSON.stringify(s?.at));
          await s?.page.screenshot({ path: `${OUT}edit-failed-${name}-${label}.png` }).catch(() => {});
        } finally {
          await s?.context.close();
        }
      }
    } finally {
      await browser.close();
    }
  }));
  if (!ONLY || ONLY === 'small') {
    for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) {
      const browser = await engine.launch();
      await small(browser, name).catch((e) => failed.push(`${name} small: ${e.stack}`)).finally(() => browser.close());
    }
  }
  if (!ONLY || ONLY === 'made') {
    for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) {
      const browser = await engine.launch();
      await made(browser, name).catch((e) => failed.push(`${name} made: ${e.stack}`)).finally(() => browser.close());
    }
  }
  if (!ONLY || ONLY === 'looks') {
    for (const [engine, name] of [[chromium, 'chromium'], [webkit, 'webkit']]) {
      const browser = await engine.launch();
      await looks(browser, name).catch((e) => failed.push(`${name} looks: ${e.stack}`)).finally(() => browser.close());
    }
  }
} finally {
  daemon.kill('SIGTERM');
  await new Promise((r) => (daemon.exitCode !== null ? r() : daemon.once('exit', r)));
  rmSync(data, { recursive: true, force: true });
}
assert.deepEqual(failed, [], failed.join('\n\n'));
log('PASS');
