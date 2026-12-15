// Keyboard focus on every main screen (sweep-screens.mjs), at 1440×900 and
// 390×844, light and dark, in Chromium and WebKit: Tab until focus comes
// back to where it started (at most 150 presses). Each element that takes
// focus must
//   (a) show it: its outline, box-shadow, border or background image (a
//       drawn line, as on the chat resizer), or those of its
//       ::before/::after, of the next sibling, or of an ancestor up to
//       three levels (:focus-within rings), differ from the same element
//       without focus;
//   (b) not be covered: the element under the middle of its box is itself
//       or inside it;
//   (c) be in the window once the browser has scrolled to it (24 px of it
//       at least, for a field taller than the window shows only in part).
// Design reviews 20/11-14/12 found 53 focus issues by hand, one fix round
// each; this walk finds the class in the pull request.
//
// A finding the app keeps on purpose goes in ALLOW with its reason.
// Port: OD_E2E_PORT + 29 (or OD_E2E_FOCUS_PORT). Run through ./run.sh.

import { chromium, webkit } from 'playwright';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { newContext, open, screens, seed, settled, startDaemon } from './sweep-screens.mjs';

const PORT = Number(process.env.OD_E2E_FOCUS_PORT || Number(process.env.OD_E2E_PORT || 17461) + 29);
const OUT = new URL('./test-results/', import.meta.url).pathname;
const MAX_TABS = 150;
const log = (...a) => console.log('[e2e:focus]', ...a);

// `screen|element|check` → why the app keeps it. At most 8 entries.
const ALLOW = new Map([
]);

// What the walk reads after each Tab, in the page: the focused element's
// name and the checks it fails. `base` holds every element's look without
// focus, taken before the walk (`window.__fwBase`).
function takeBase() {
  const look = (el, pseudo) => {
    const s = getComputedStyle(el, pseudo);
    return [
      s.outlineStyle === 'none' ? 'none' : `${s.outlineStyle} ${s.outlineWidth} ${s.outlineColor} ${s.outlineOffset}`,
      s.boxShadow,
      `${s.borderTopWidth} ${s.borderRightWidth} ${s.borderBottomWidth} ${s.borderLeftWidth}`,
      `${s.borderTopColor} ${s.borderRightColor} ${s.borderBottomColor} ${s.borderLeftColor}`,
      s.backgroundImage,
    ].join('|');
  };
  const base = new WeakMap();
  const add = (el) => {
    if (!base.has(el)) base.set(el, [look(el), look(el, '::before'), look(el, '::after')]);
  };
  for (const el of document.querySelectorAll('*')) add(el);
  // An element drawn after this (the Studio's next-step row, rebuilt when
  // the preview's lint lands late on a loaded machine) gets its look when
  // it is added: compared through its parents instead, a button with a ring
  // read as "no visible focus" (CI, 390 light chromium).
  window.__fwWatch?.disconnect();
  window.__fwWatch = new MutationObserver((records) => {
    for (const r of records) {
      for (const n of r.addedNodes) {
        if (n.nodeType !== 1) continue;
        add(n);
        for (const el of n.querySelectorAll('*')) add(el);
      }
    }
  });
  window.__fwWatch.observe(document.documentElement, { childList: true, subtree: true });
  window.__fwLook = look;
  window.__fwBase = base;
  window.__fwIds ??= new WeakMap();
  window.__fwNext ??= 1;
}

async function inspectFocus() {
  const el = document.activeElement;
  if (!el || el === document.body || el === document.documentElement) return { id: 0 };
  if (!window.__fwIds.has(el)) window.__fwIds.set(el, window.__fwNext++);
  const id = window.__fwIds.get(el);
  const name = (e) => {
    const t = e.getAttribute('data-testid');
    const label = (e.getAttribute('aria-label') || e.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 30);
    const cls = [...e.classList].slice(0, 2).map((c) => `.${c}`).join('');
    return `${e.tagName.toLowerCase()}${t ? `[data-testid=${t}]` : cls}${label ? ` "${label}"` : ''}`;
  };
  // A frame holds the user's own page (preview, thumbnails): not the app's.
  if (el.tagName === 'IFRAME') return { id, name: name(el), frame: true };
  const look = window.__fwLook;
  const base = window.__fwBase;
  // Which box shows the focus: the element, or one that draws its ring.
  const near = [el, el.nextElementSibling, el.parentElement, el.parentElement?.parentElement, el.parentElement?.parentElement?.parentElement].filter(Boolean);
  // With no look of its own (the observer missed it), its parents say
  // nothing about it: counted as unknown, never compared through them.
  if (!base.has(el)) return { id, name: name(el), fails: [], unknown: true };
  let ring = null;
  for (const n of near) {
    const before = base.get(n);
    if (!before) continue;
    const now = [look(n), look(n, '::before'), look(n, '::after')];
    if (now.some((v, i) => v !== before[i])) {
      ring = n;
      break;
    }
  }
  const fails = [];
  if (!ring) fails.push('no visible focus');
  // An input hidden under its own drawn box (a card's checkbox) is seen
  // through the box that draws its ring.
  const r = el.getBoundingClientRect();
  const s = getComputedStyle(el);
  const hidden = r.width <= 1 || r.height <= 1 || s.opacity === '0';
  const target = hidden && ring && ring !== el ? ring : el;
  // The part of the box inside the window must show (24 px each way, or
  // all of a smaller box), and its middle must not be covered: WebKit
  // scrolls a tall field only until part of it shows, so the middle of the
  // whole box can be below the window.
  const place = () => {
    const b = target.getBoundingClientRect();
    if (b.width < 1 || b.height < 1) return 'no box';
    const left = Math.max(b.left, 0);
    const top = Math.max(b.top, 0);
    const right = Math.min(b.right, innerWidth);
    const bottom = Math.min(b.bottom, innerHeight);
    if (right - left < Math.min(b.width, 24) || bottom - top < Math.min(b.height, 24)) {
      return `outside the window (${Math.round(b.left)},${Math.round(b.top)} ${Math.round(b.width)}×${Math.round(b.height)})`;
    }
    const hit = document.elementFromPoint((left + right) / 2, (top + bottom) / 2);
    if (hit && hit !== target && !target.contains(hit) && !(hidden && hit === el)) return `covered by ${name(hit)}`;
    return null;
  };
  // WebKit scrolls to the focused element on a later frame: a place that
  // fails is read again on each of the next 20 frames (waiting after every
  // Tab tripled the walk's time).
  let wrong = place();
  for (let i = 0; wrong && i < 20; i++) {
    await new Promise((f) => requestAnimationFrame(f));
    wrong = place();
  }
  if (wrong) fails.push(wrong);
  return { id, name: name(el), fails };
}

// The key that moves focus to the next control. WebKit on macOS skips
// buttons on Tab unless the system's keyboard setting says otherwise
// (a11y.e2e.mjs); Option+Tab reaches every control there, as in Safari.
async function tabKey(browser) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    for (const key of ['Tab', 'Alt+Tab']) {
      await page.setContent('<a href="#a">a</a><button>b</button>');
      await page.keyboard.press(key);
      await page.keyboard.press(key);
      if ((await page.evaluate(() => document.activeElement?.tagName)) === 'BUTTON') return key;
    }
  } finally {
    await context.close();
  }
  throw new Error('neither Tab nor Option+Tab reaches a button');
}

// One walk on the screen as it is: the findings, and how many elements took focus.
async function walk(page, key) {
  await page.evaluate(() => document.activeElement?.blur?.());
  await page.mouse.move(0, 0);
  await page.evaluate(takeBase);
  const seen = new Set();
  const found = [];
  const unknown = [];
  let first = 0;
  let empty = 0;
  let capped = true;
  for (let i = 0; i < MAX_TABS; i++) {
    await page.keyboard.press(key);
    const f = await page.evaluate(inspectFocus);
    if (!f.id) {
      // Past the last control focus leaves the page once; never twice.
      if (++empty > 2) {
        capped = false;
        break;
      }
      continue;
    }
    if (f.id === first) {
      capped = false;
      break;
    }
    first ||= f.id;
    if (seen.has(f.id)) continue;
    seen.add(f.id);
    if (f.unknown) unknown.push(f.name);
    for (const fail of f.fails ?? []) found.push([f.name, fail]);
  }
  await page.evaluate(() => window.__fwWatch?.disconnect());
  return { found, count: seen.size, unknown, capped };
}

const daemon = await startDaemon(PORT, 'focus');
// `unknown`: elements with no look to compare with (not checked);
// `capped`: walks that reached MAX_TABS before focus came back (the
// elements past it are not checked). Both are in focus-walk.json.
const results = { walks: 0, focused: 0, ms: 0, unknown: [], capped: [] };
const findings = new Map(); // `screen|element|check` → [variants]
const browsers = [];
try {
  const started = Date.now();
  const chrome = await chromium.launch({ headless: true });
  browsers.push(chrome);
  const project = await seed(daemon.base, chrome);
  const list = screens(project);
  for (const [engine, launcher] of [['chromium', chromium], ['webkit', webkit]]) {
    const browser = engine === 'chromium' ? chrome : await launcher.launch({ headless: true });
    if (browser !== chrome) browsers.push(browser);
    const key = await tabKey(browser);
    const context = await newContext(browser, { width: 1440, height: 900, lang: 'en' });
    const page = await context.newPage();
    page.on('pageerror', (e) => log(engine, 'page error:', e.message));
    let loaded = false;
    for (const [width, height] of [[1440, 900], [390, 844]]) {
      await page.setViewportSize({ width, height });
      for (const scheme of ['light', 'dark']) {
        await page.emulateMedia({ colorScheme: scheme });
        for (const screen of list) {
          await open(page, daemon.base, screen, !loaded);
          loaded = true;
          await settled(page);
          const { found, count, unknown, capped } = await walk(page, key);
          const variant = `${screen[0]} ${width} ${scheme} ${engine}`;
          assert.ok(count > 0, `${variant}: Tab reaches no control`);
          results.walks++;
          results.focused += count;
          for (const u of unknown) results.unknown.push(`${variant}: ${u}`);
          if (capped) results.capped.push(variant);
          for (const [element, check] of found) {
            const k = `${screen[0]}|${element}|${check}`;
            if (!findings.has(k)) findings.set(k, []);
            findings.get(k).push(`${width} ${scheme} ${engine}`);
          }
        }
      }
    }
    await context.close();
    log(`${engine}: ${key}, ${Math.round((Date.now() - started) / 1000)}s so far`);
  }
  results.ms = Date.now() - started;
  const allowed = [...findings.keys()].filter((k) => ALLOW.has(k));
  const unused = [...ALLOW.keys()].filter((k) => !findings.has(k));
  const problems = [...findings].filter(([k]) => !ALLOW.has(k)).map(([k, v]) => `${k.replaceAll('|', ' · ')} (${v.join(', ')})`);
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, 'focus-walk.json'), JSON.stringify({ ...results, allowed, problems }, null, 2));
  log(`${results.walks} walks, ${results.focused} focus stops, ${Math.round(results.ms / 1000)}s; ${allowed.length} allowed;`
    + ` ${results.unknown.length} unknown, ${results.capped.length} walks at ${MAX_TABS} Tabs`);
  for (const u of results.unknown) log('unknown (not checked):', u);
  for (const c of results.capped) log(`at ${MAX_TABS} Tabs (the rest not checked):`, c);
  assert.deepEqual(problems, [], `focus problems:\n${problems.join('\n')}`);
  assert.deepEqual(unused, [], 'ALLOW entries that no longer match: remove them');
  log('PASS');
} catch (e) {
  log('FAIL', e.stack || e);
  process.exitCode = 1;
} finally {
  for (const b of browsers) await b.close().catch(() => {});
  await daemon.stop();
}
