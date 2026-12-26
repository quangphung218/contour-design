// The pins and the draft of a deck's comments over a load of the deck, for
// preview.e2e.mjs (Chromium and WebKit). The document of the frame is held
// on its way, so a load lasts as long as the check needs: what shows then
// does not depend on how fast the computer is.
//
// `watchLoads` counts, frame by frame, how long a pin of another slide
// shows over loads that are not held (a measure, not a check).

import assert from 'node:assert/strict';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(30);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const DECK = (slides, rev = 0) => `<!doctype html><html><head><meta charset="utf-8"><title>${rev}</title><style>
body{margin:0;font:40px system-ui}.slide{display:none;width:100vw;height:100vh;padding:40px;box-sizing:border-box}
.slide.active{display:block}
</style></head><body>
${slides.map((n, k) => `<section class="slide${k ? '' : ' active'}"><h1>Pin ${n}</h1><p class="foot">Foot ${n}</p></section>`).join('\n')}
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
const PAGE = '<!doctype html><html><head><meta charset="utf-8"></head><body><h1 id="plain">No deck now</h1><p>One text.</p></body></html>';
// Before the app: the window's visibility in the test's hands (idle.e2e.mjs),
// and while `__quick` is set, no wait for the still page (30 s,
// `STILL_AFTER`) nor for a load to say it is a deck (1 s,
// `DECK_READY_WITHIN_MS`).
const initScript = () => {
  if (window !== window.top) return;
  let hidden = false;
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => (hidden ? 'hidden' : 'visible') });
  window.__hide = (h) => { hidden = h; document.dispatchEvent(new Event('visibilitychange')); };
  const own = window.setTimeout;
  window.setTimeout = (fn, ms, ...rest) => own.call(window, fn, window.__quick && (ms === 30_000 || ms === 1000) ? 0 : ms, ...rest);
};
const FOOT = (n) => `html > body:nth-of-type(1) > section:nth-of-type(${n}) > p:nth-of-type(1)`;

/** A project with deck.html (comments on slides 3 and 4) open on slide 3,
 * and other.html, no deck: its comment has a slide (it was a deck once), so
 * its pin comes only once the app knows that it is none now. */
async function open(browser, BASE, prepare) {
  const pid = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Deck pins' }))).json()).project.id;
  const at = `${BASE}/api/projects/${pid}`;
  const write = async (name, content) => assert.ok((await fetch(`${at}/files`, json({ name, content, overwrite: true }))).ok, `${name} written`);
  await write('deck.html', DECK([1, 2, 3, 4, 5]));
  await write('other.html', PAGE.replace('id="plain"', 'id="other"'));
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(initScript);
  if (prepare) await prepare(context);
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(`${BASE}/projects/${pid}`);
  const frame = page.frameLocator('iframe[data-testid="preview"]');
  const row = (path) => page.locator(`[data-testid="file-row"][data-path="${path}"]`);
  const counter = page.getByTestId('deck-counter');
  const pin = (n) => page.getByTestId('comment-pin').and(page.locator(`[title="On ${n}"]`));
  const onSlide = async (n, place, count = 5) => {
    await until(async () => (await counter.textContent({ timeout: 500 })) === `${place} / ${count}`, `the deck at ${place} / ${count}`);
    await frame.getByRole('heading', { name: `Pin ${n}`, exact: true }).waitFor();
  };
  await row('deck.html').click();
  await onSlide(1, 1);
  const cid = (await (await fetch(`${at}/conversations`)).json()).conversations[0].id;
  for (const n of [3, 4]) {
    const made = await fetch(`${at}/conversations/${cid}/comments`, json({
      filePath: 'deck.html', selector: FOOT(n), text: `Foot ${n}`, note: `On ${n}`, slideIndex: n - 1, status: 'open',
      position: { x: 40, y: 200, width: 600, height: 50 },
    }));
    assert.ok(made.ok, `the comment on slide ${n}: ${made.status}`);
  }
  const made = await fetch(`${at}/conversations/${cid}/comments`, json({
    filePath: 'other.html', selector: '#other', text: 'No deck now', note: 'On other', slideIndex: 2, status: 'open',
    position: { x: 40, y: 200, width: 600, height: 50 },
  }));
  assert.ok(made.ok, `the comment on other.html: ${made.status}`);
  await page.reload();
  await row('deck.html').click();
  await onSlide(1, 1);
  await page.getByTestId('deck-thumb').nth(2).click();
  await onSlide(3, 3);
  await pin(3).waitFor();
  /** Holds the frame's document of `path` from now on. */
  const hold = async (path) => {
    const waiting = [];
    let held = true;
    const match = (url) => url.pathname.endsWith(`/raw/${path}`) && url.searchParams.has('key');
    const on = (route) => (held ? new Promise((go) => { waiting.push(go); }).then(() => route.fallback()) : route.fallback());
    await page.route(match, on);
    return {
      hit: () => until(async () => waiting.length > 0, `a load of ${path}`),
      release: async () => {
        held = false;
        for (const go of waiting.splice(0)) go();
        await page.unroute(match, on);
      },
    };
  };
  return { context, page, frame, row, pin, onSlide, write, hold, errors, counter };
}

/** `fn` holds for ten looks: the load is held, so none comes too late. */
async function holds(fn, label) {
  for (let i = 0; i < 10; i += 1) {
    assert.ok(await fn(), label);
    await sleep(30);
  }
}

/** The checks, in one engine. */
export async function deckPins({ browser, BASE, prepare }) {
  const s = await open(browser, BASE, prepare);
  const { page, frame, row, pin, onSlide, write, hold } = s;
  const only = (n, label) => holds(async () => (await pin(n).count()) === 1 && (await page.getByTestId('comment-pin').count()) === 1, label);
  // 1. Written again while slide 3 shows: its own pin stays, that of
  // slide 4 does not come.
  let load = await hold('deck.html');
  await write('deck.html', DECK([1, 2, 3, 4, 5], 1));
  await load.hit();
  await only(3, 'while the deck loads again, slide 3 has its own pin alone');
  await load.release();
  await onSlide(3, 3);
  await only(3, 'the deck loaded again: its own pin alone');

  // 2. A draft on slide 4 waits there: not over slide 3 during a load.
  await page.getByTestId('deck-next').click();
  await onSlide(4, 4);
  await page.getByTestId('comment-mode').click();
  await until(async () => {
    await frame.locator('.slide.active h1').click({ timeout: 2000 });
    return (await page.getByTestId('comment-draft').count()) === 1;
  }, 'a draft on slide 4');
  await page.getByTestId('comment-note').fill('Waits on 4');
  await page.getByTestId('deck-prev').click();
  await onSlide(3, 3);
  const drafts = page.getByTestId('comment-draft');
  await drafts.waitFor({ state: 'detached' });
  load = await hold('deck.html');
  await write('deck.html', DECK([1, 2, 3, 4, 5], 2));
  await load.hit();
  await holds(async () => (await drafts.count()) === 0, 'the draft of slide 4 is not over slide 3 while the deck loads');
  await load.release();
  await onSlide(3, 3);

  // 3. The slide of the draft goes (three left): the box shows on any
  // slide, and a load does not draw it again under the user's hands.
  await write('deck.html', DECK([1, 2, 3], 3));
  await onSlide(3, 3, 3);
  await drafts.waitFor();
  await page.getByTestId('comment-note').evaluate((e) => { e.__same = true; e.focus(); });
  load = await hold('deck.html');
  await write('deck.html', DECK([1, 2, 3], 4));
  await load.hit();
  const same = () => page.getByTestId('comment-note').evaluate((e) => e.__same === true && document.activeElement === e, null, { timeout: 500 }).catch(() => false);
  await holds(same, 'the draft of a slide that is gone stays while the deck loads');
  await load.release();
  await onSlide(3, 3, 3);
  await holds(same, 'and after it');
  await page.getByTestId('comment-mode').click();

  // 4. Another file, until the app knows it is no deck, and back: nobody
  // knows the slide until the deck loaded. Its pins wait, and so do the
  // draft of slide 4 and the box over slide 3 that says where it is.
  await write('deck.html', DECK([1, 2, 3, 4, 5], 5));
  await onSlide(3, 3);
  await page.getByTestId('comment-mode').click();
  const elsewhere = page.getByTestId('comment-elsewhere');
  await until(async () => {
    await frame.locator('.slide.active h1').click({ timeout: 2000 });
    return (await elsewhere.count()) === 1;
  }, 'the box over slide 3 says the draft is on slide 4');
  await row('other.html').click();
  await pin('other').waitFor();
  load = await hold('deck.html');
  await row('deck.html').click();
  await load.hit();
  await holds(async () => (await page.getByTestId('comment-pin').count()) === 0, 'back from another file: no pin before the slide is known');
  await holds(async () => (await drafts.count()) === 0, 'back from another file: no draft of slide 4 before the slide is known');
  await holds(async () => (await elsewhere.count()) === 0, 'back from another file: no box of a draft elsewhere before the slide is known');
  await load.release();
  await onSlide(3, 3);
  await only(3, 'back on slide 3: its own pin alone');
  await elsewhere.waitFor();

  // 5. Renamed with a draft on slide 3: still the deck on slide 3, so its
  // pin and its draft stay while it loads by its new name.
  await page.getByTestId('comment-elsewhere-discard').click();
  await drafts.waitFor();
  const rename = async (from, to) => {
    await row(from).hover();
    await page.locator('.file-row', { has: row(from) }).getByTestId('row-menu').click();
    await page.getByTestId('row-rename').click();
    await page.getByTestId('file-dialog-name').fill(to);
    await page.getByTestId('file-dialog-confirm').click();
  };
  load = await hold('talk.html');
  await rename('deck.html', 'talk.html');
  await load.hit();
  await pin(3).waitFor();
  await only(3, 'renamed: the pin of slide 3 stays while it loads');
  await holds(async () => (await drafts.count()) === 1, 'renamed: the draft of slide 3 stays while it loads');
  await load.release();
  await onSlide(3, 3);
  await rename('talk.html', 'deck.html');
  await row('deck.html').waitFor();
  await onSlide(3, 3);
  await page.getByTestId('comment-mode').click();

  // 6. Written while the window is hidden: the page shown then has no
  // scripts (`still=1`) and says nothing, which does not make it no deck.
  await page.evaluate(() => { window.__quick = true; window.__hide(true); });
  const src = () => page.getByTestId('preview').getAttribute('src');
  await until(async () => /still=1/.test(await src()), 'the still page of a hidden window');
  await write('deck.html', DECK([1, 2, 3, 4, 5], 6));
  await until(async () => /still=1/.test(await src()) && (await frame.locator('title').textContent({ timeout: 500 })) === '6', 'the still page written again');
  await sleep(300); // its `load`, and the wait after it (none now), are over
  load = await hold('deck.html');
  await page.evaluate(() => { window.__quick = false; window.__hide(false); });
  await load.hit();
  await only(3, 'shown again after a write while hidden: the pin of slide 3 alone');
  await load.release();
  await onSlide(3, 3);

  // 7. A project just opened: the same.
  load = await hold('deck.html');
  const read = page.waitForResponse((r) => /\/conversations\/[^/]+\/comments$/.test(new URL(r.url()).pathname));
  await page.reload();
  await row('deck.html').click();
  await load.hit();
  assert.equal((await (await read).json()).comments.length, 3, 'the comments are read');
  await holds(async () => (await page.getByTestId('comment-pin').count()) === 0, 'no pin before the deck says which slide shows');
  await load.release();
  await onSlide(1, 1);
  await page.getByTestId('deck-thumb').nth(2).click();
  await onSlide(3, 3);
  await only(3, 'slide 3 again: its own pin alone');

  // 8. The file is a page now, no deck: every comment shows (its element
  // gone or not), and stays over the next load.
  await write('deck.html', PAGE);
  await frame.locator('#plain').waitFor();
  await until(async () => (await page.getByTestId('comment-pin').count()) === 2, 'a page that is no deck any more shows both');
  load = await hold('deck.html');
  await write('deck.html', PAGE.replace('One', 'Two'));
  await load.hit();
  await holds(async () => (await page.getByTestId('comment-pin').count()) === 2, 'and keeps them while it loads');
  await load.release();
  assert.deepEqual(s.errors, [], 'page errors');
  await s.context.close();
  return 'over a load: the pins and the draft of the slide shown only, a draft of a lost slide kept, none before the slide is known';
}

/** For each of `times` loads: how long (ms, by animation frames) the pin of slide 4 showed over slide 3. */
export async function watchLoads({ browser, BASE, prepare, times }) {
  const s = await open(browser, BASE, prepare);
  const out = [];
  for (let n = 1; n <= times; n += 1) {
    await s.page.evaluate(() => {
      window.__log = { ms: 0, frames: 0, last: performance.now(), on: true };
      const look = () => {
        const l = window.__log;
        const now = performance.now();
        const el = document.querySelector('[data-testid="comment-pin"][title="On 4"]');
        const r = el && el.getBoundingClientRect();
        const seen = r && r.width > 0 && document.elementsFromPoint(r.x + r.width / 2, r.y + r.height / 2).includes(el);
        if (seen) { l.frames += 1; l.ms += now - l.last; }
        l.last = now;
        if (l.on) requestAnimationFrame(look);
      };
      requestAnimationFrame(look);
    });
    await s.write('deck.html', DECK([1, 2, 3, 4, 5], n));
    await until(() => s.frame.locator('title').evaluate((e, v) => e.textContent === String(v), n), `load ${n}`);
    await s.onSlide(3, 3);
    await sleep(600);
    const l = await s.page.evaluate(() => { window.__log.on = false; return window.__log; });
    out.push({ ms: Math.round(l.ms), frames: l.frames });
  }
  await s.context.close();
  return out;
}
