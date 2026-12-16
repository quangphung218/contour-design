// Text that does not fit, on every main screen (sweep-screens.mjs), at
// 1440, 1024 and 390 px wide, in English, Vietnamese and German (the
// longest words of the 18 languages), in Chromium and WebKit. Fails on
//   - a page that scrolls sideways (the root's scrollWidth past its
//     clientWidth);
//   - a box with text of its own, with an inline or inline-block child that
//     holds text (`<div><a>word</a></div>`), or a flex or grid box with a
//     child that holds text (`<button class="icon-btn"><span>…</span>`), whose
//     scrollWidth is past its clientWidth + 1: the text is cut or spills
//     out. Text cut on purpose (text-overflow: ellipsis on a block box), a
//     box that scrolls (overflow auto or scroll), screen-reader-only text
//     and hidden elements are left out. An ellipsis on a flex or grid box
//     is not left out: its text is a flex or grid item, cut mid-letter
//     with no "…" (#595; tests/ellipsis_boxes.rs bans it in one rule).
//     selfTest checks the rule on static pages.
//   - a project card whose kind label, folder path or "Instructions active"
//     is cut with no real "…" (#595). The sweep above sees such a label
//     only when the app cuts it, so the check narrows the card of a project
//     imported from a folder with a long path until each label is cut,
//     then wants the element whose own text it is to be a block box with
//     text-overflow: ellipsis (cardLabels).
// Design reviews 20/11-14/12 found 23 overflow and cut-text issues by hand;
// c4-depth.e2e.mjs compares the other languages with English, and only
// buttons, links, chips and rows.
//
// A finding the app keeps on purpose goes in ALLOW with its reason.
// Port: OD_E2E_PORT + 30 (or OD_E2E_CLIP_PORT). Run through ./run.sh.

import { chromium, webkit } from 'playwright';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { newContext, open, screens, seed, settled, startDaemon, until } from './sweep-screens.mjs';

const PORT = Number(process.env.OD_E2E_CLIP_PORT || Number(process.env.OD_E2E_PORT || 17461) + 30);
const OUT = new URL('./test-results/', import.meta.url).pathname;
const WIDTHS = [[1440, 900], [1024, 768], [390, 844]];
const LANGS = ['en', 'vi', 'de'];
const log = (...a) => console.log('[e2e:clip]', ...a);

// `screen|element` → why the app keeps it. At most 5 entries.
// The chat's resize handle (`.chat-resizer`, 8 px, no text) sits across the
// chat's right edge on purpose, so a drag can start on either side of it;
// the chat holds text in its children, so the flex rule measures it.
const resizer = 'the resize handle sits across the chat\'s edge on purpose; it holds no text';
const ALLOW = new Map([
  ['studio|section.chat "A landing page for a tea shopC"', resizer],
  ['studio|section.chat "A landing page for a tea shopK"', resizer],
  // The turn's Compare dialog is open over the same Studio.
  ['turn-compare|section.chat "A landing page for a tea shopC"', resizer],
  ['turn-compare|section.chat "A landing page for a tea shopK"', resizer],
]);

// In the page: what does not fit, as [element, px past its box].
function cutText() {
  const out = [];
  const root = document.documentElement;
  if (root.scrollWidth > root.clientWidth) out.push(['page scrolls sideways', root.scrollWidth - root.clientWidth]);
  const name = (e) => {
    const t = e.getAttribute('data-testid');
    const cls = [...e.classList].slice(0, 2).map((c) => `.${c}`).join('');
    const own = ([...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data).join(' ').trim() || e.textContent).trim().replace(/\s+/g, ' ').slice(0, 30);
    const up = e.parentElement?.closest('[data-testid]')?.getAttribute('data-testid');
    return `${e.tagName.toLowerCase()}${t ? `[data-testid=${t}]` : cls}${!t && up ? ` in [data-testid=${up}]` : ''} "${own}"`;
  };
  const skip = new Set(['INPUT', 'TEXTAREA', 'SELECT', 'OPTION', 'SCRIPT', 'STYLE', 'IFRAME', 'CANVAS', 'VIDEO', 'IMG']);
  for (const el of document.body.querySelectorAll('*')) {
    if (skip.has(el.tagName) || el.closest('svg')) continue;
    if (el.clientWidth === 0) continue; // inline (its box checks it), or not drawn
    if (el.closest('.sr-only, .visually-hidden')) continue;
    if (el.checkVisibility && !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const s = getComputedStyle(el);
    // Text in the box itself, in an inline child, or in any child of a flex
    // or grid box. An inline element has no clientWidth, and an inline-block
    // one or a flex or grid item grows to fit its text (min-width: auto) and
    // so never overflows itself: in each case the box around it is what
    // cuts its text or lets it spill out.
    const flow = /^(inline-)?(flex|grid)$/.test(s.display);
    const text = [...el.childNodes].some((n) => (n.nodeType === 3 && n.data.trim())
      || (n.nodeType === 1 && !skip.has(n.tagName) && n.textContent.trim()
        && (flow || getComputedStyle(n).display.startsWith('inline'))));
    if (!text) continue;
    // An ellipsis shows in a block box only (#595).
    if ((s.textOverflow === 'ellipsis' && !flow) || s.overflowX === 'auto' || s.overflowX === 'scroll') continue;
    const px = el.scrollWidth - el.clientWidth;
    if (px > 1) out.push([name(el), px]);
  }
  return out;
}

// In the page: the card of project `id`, made narrower 4 px at a time until
// each label is cut, as { label → what holds its text, and how it cuts }.
// A flex box draws no "…" for its own text, so the text must be in a child
// with its own ellipsis (`.kind-text`, `.truncate`).
function cardLabels(id) {
  const card = document.querySelector(`[data-testid="project-card"][data-project="${id}"]`);
  if (!card) return { card: 'not found' };
  const labels = { kind: '[data-testid="project-tag"]', path: '.project-path.mono', instructions: '[data-testid="instructions-active"]' };
  const out = {};
  for (const [label, sel] of Object.entries(labels)) {
    const box = card.querySelector(sel);
    const walk = document.createTreeWalker(box ?? card, NodeFilter.SHOW_TEXT, { acceptNode: (n) => (n.data.trim() ? 1 : 3) });
    const el = box && walk.nextNode()?.parentElement;
    if (!el) { out[label] = 'no text'; continue; }
    let w = card.getBoundingClientRect().width;
    while (el.scrollWidth <= el.clientWidth + 1 && w > 60) card.style.width = `${(w -= 4)}px`;
    const s = getComputedStyle(el);
    out[label] = {
      el: `${el.tagName.toLowerCase()}${[...el.classList].map((c) => `.${c}`).join('')}`,
      cardWidth: Math.round(w),
      cut: el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0,
      block: !/flex|grid|^inline$|contents/.test(s.display),
      ellipsis: s.textOverflow === 'ellipsis' && s.overflowX === 'hidden' && s.whiteSpace === 'nowrap',
    };
    card.style.width = '';
  }
  return out;
}

// The check itself, on static pages: each text that does not fit is found
// (the inline ones were missed before), and text cut on purpose is not.
async function selfTest(browser, engine) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    const word = 'Gestaltungsrichtlinienverwaltung';
    const cut = [
      `<div style="width:100px;overflow:hidden">${word}</div>`,
      `<div style="width:100px;overflow:hidden"><a href="#">${word}</a></div>`,
      `<button style="width:80px;overflow:hidden;white-space:nowrap"><span>${word}</span></button>`,
      `<div style="width:100px"><strong>${word}</strong></div>`,
      `<div style="width:100px"><span>a <code>${word}</code></span></div>`,
      `<div style="width:100px"><span style="display:inline-block">${word}</span></div>`,
      // A span in an `.icon-btn` (sidebar-toggle): a flex item that does not shrink.
      `<button style="display:inline-flex;justify-content:center;width:28px;height:28px;padding:0;border:0"><span>${word}</span></button>`,
      `<div style="display:flex;width:80px;gap:8px"><span>Prototype</span><span>just now</span></div>`,
      `<div style="display:grid;grid-template-columns:auto auto;width:80px"><span>Prototype</span><span>just now</span></div>`,
      // An ellipsis on a flex or grid box draws no "…" (#595: the card's
      // kind label, its folder path).
      `<div style="display:flex;width:60px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">${word}</div>`,
      `<span style="display:inline-flex;width:60px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis"><b>i</b>${word}</span>`,
      `<div style="display:grid;width:60px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis"><span>${word}</span></div>`,
    ];
    const kept = [
      `<div style="width:100px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">${word}</div>`,
      `<div style="width:100px;overflow-x:auto"><a href="#">${word}</a></div>`,
      `<div style="width:300px"><a href="#">short</a></div>`,
      `<div style="display:flex;width:100px"><span style="min-width:0;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">${word}</span></div>`,
      `<div style="display:flex;flex-wrap:wrap;width:100px;gap:8px"><span>Prototype</span><span>just now</span></div>`,
      // The fix: the flex box's text in its own block with the ellipsis.
      `<span style="display:inline-flex;width:60px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis"><b>i</b><span style="min-width:0;overflow:hidden;text-overflow:ellipsis">${word}</span></span>`,
    ];
    for (const [html, want] of [...cut.map((h) => [h, true]), ...kept.map((h) => [h, false])]) {
      await page.setContent(`<body style="margin:0;font:16px sans-serif">${html}</body>`);
      const got = (await page.evaluate(cutText)).length > 0;
      assert.equal(got, want, `${engine}: ${want ? 'missed' : 'found'} ${html}`);
    }
  } finally {
    await context.close();
  }
}

const daemon = await startDaemon(PORT, 'clip');
const results = { checks: 0, ms: 0 };
const findings = new Map(); // `screen|element` → [variants]
const labels = []; // project card labels with no real "…"
const cards = {}; // `engine lang` → what cardLabels measured
const folderRoot = mkdtempSync(join(tmpdir(), 'od-e2e-clip-folder-'));
const folder = join(folderRoot, 'a-folder-whose-name-is-far-too-long-for-any-card', 'and-a-second-one-just-as-long-as-the-first');
const browsers = [];
try {
  const started = Date.now();
  const chrome = await chromium.launch({ headless: true });
  browsers.push(chrome);
  const project = await seed(daemon.base, chrome);
  const list = screens(project);
  // A project imported from a folder with a long path, with instructions:
  // its card has all three labels cardLabels checks.
  mkdirSync(folder, { recursive: true });
  const json = { 'content-type': 'application/json' };
  const made = await fetch(`${daemon.base}/api/import/folder`, { method: 'POST', headers: json, body: JSON.stringify({ baseDir: folder }) });
  assert.ok(made.ok, `import folder: ${made.status} ${await made.clone().text()}`);
  const imported = (await made.json()).project.id;
  const patched = await fetch(`${daemon.base}/api/projects/${imported}`, { method: 'PATCH', headers: json, body: JSON.stringify({ customInstructions: 'Always use green.' }) });
  assert.ok(patched.ok, `project instructions: ${patched.status}`);
  for (const [engine, launcher] of [['chromium', chromium], ['webkit', webkit]]) {
    const browser = engine === 'chromium' ? chrome : await launcher.launch({ headless: true });
    if (browser !== chrome) browsers.push(browser);
    await selfTest(browser, engine);
    for (const lang of LANGS) {
      const context = await newContext(browser, { width: WIDTHS[0][0], height: WIDTHS[0][1], lang });
      const page = await context.newPage();
      page.on('pageerror', (e) => log(engine, lang, 'page error:', e.message));
      for (const [i, screen] of list.entries()) {
        await page.setViewportSize({ width: WIDTHS[0][0], height: WIDTHS[0][1] });
        await open(page, daemon.base, screen, i === 0);
        if (i === 0) await until(async () => (await page.locator('html').getAttribute('lang')) === lang, `lang=${lang}`);
        if (screen[0] === 'projects') {
          const measured = await page.evaluate(cardLabels, imported);
          cards[`${engine} ${lang}`] = measured;
          for (const [label, got] of Object.entries(measured)) {
            if (!(got.cut && got.block && got.ellipsis)) labels.push(`${label} ${lang} ${engine}: ${JSON.stringify(got)}`);
          }
        }
        for (const [width, height] of WIDTHS) {
          await page.setViewportSize({ width, height });
          await settled(page);
          results.checks++;
          for (const [element, px] of await page.evaluate(cutText)) {
            const k = `${screen[0]}|${element}`;
            if (!findings.has(k)) findings.set(k, []);
            findings.get(k).push(`${width} ${lang} ${engine} +${Math.round(px)}px`);
          }
        }
      }
      await context.close();
    }
    log(`${engine}: ${Math.round((Date.now() - started) / 1000)}s so far`);
  }
  results.ms = Date.now() - started;
  const allowed = [...findings.keys()].filter((k) => ALLOW.has(k));
  const unused = [...ALLOW.keys()].filter((k) => !findings.has(k));
  const problems = [...findings].filter(([k]) => !ALLOW.has(k)).map(([k, v]) => `${k.replace('|', ' · ')} (${v.join(', ')})`);
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, 'clip-sweep.json'), JSON.stringify({ ...results, allowed, problems, cards }, null, 2));
  log(`${results.checks} checks, ${Math.round(results.ms / 1000)}s; ${allowed.length} allowed`);
  assert.deepEqual(labels, [], `card labels cut with no "…":\n${labels.join('\n')}`);
  assert.deepEqual(problems, [], `text that does not fit:\n${problems.join('\n')}`);
  assert.deepEqual(unused, [], 'ALLOW entries that no longer match: remove them');
  log('PASS');
} catch (e) {
  log('FAIL', e.stack || e);
  process.exitCode = 1;
} finally {
  for (const b of browsers) await b.close().catch(() => {});
  await daemon.stop();
  rmSync(folderRoot, { recursive: true, force: true });
}
