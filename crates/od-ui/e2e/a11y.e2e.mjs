// Accessibility and narrow-window e2e against the real daemon and the mock
// `claude` CLI. axe-core (WCAG 2.2 AA) must find no critical or serious
// violation on Home, Projects, Studio and the library pages (design systems,
// plugins, media, templates) at 1440 light, 1440 dark and 390 px, and on
// Studio in German too (the file comes before the verb there). Then the
// layout and focus fixes from the design review: the tool panel is a sheet
// under the page at 1024, Studio switches Chat · Preview · Files at 390,
// onboarding and Projects stay inside 390, a transparent color shows a
// checker, no tooltip over an open popover, tooltips whole above every
// scroller (Chromium and WebKit), menus and panels take focus and give it
// back, the run line stays one live region.
//
// Port: OD_E2E_PORT + 10 (or OD_E2E_A11Y_PORT). Run through ./run.sh.
// OD_A11Y_SHOTS=<dir> also saves a screenshot of every screen checked, and
// OD_A11Y_REPORT=1 records failures in <dir>/a11y.json instead of stopping.

import { chromium, webkit } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createRequire } from 'node:module';
import assert from 'node:assert/strict';
import { toggleHistory } from './studio-bar.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_A11Y_PORT || Number(process.env.OD_E2E_PORT || 17461) + 10);
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = process.env.OD_A11Y_SHOTS;
const REPORT = Boolean(process.env.OD_A11Y_REPORT);
const AXE = createRequire(import.meta.url).resolve('axe-core/axe.min.js');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[a11y-e2e]', ...a);

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

// The preview's tools wait behind Edit ▾, zoom ▾ and ⋯ (designer audit
// 30/11): `openTool` opens the menu that holds `id` unless it is open,
// `pickTool` clicks it there, `toolAttr` reads it and closes the menu
// again (its scrim takes the clicks while it is open).
const TOOL_MENUS = {
  'inspect-mode': 'edit-menu', 'edit-mode': 'edit-menu', 'manual-edit-mode': 'edit-menu',
  'zoom-in': 'zoom-menu', 'zoom-out': 'zoom-menu', 'zoom-reset': 'zoom-menu',
};
async function openTool(scope, id) {
  const item = scope.getByTestId(id);
  if (!(await item.isVisible().catch(() => false))) await scope.getByTestId(TOOL_MENUS[id] || 'tool-more').click();
  await item.waitFor({ timeout: 3000 });
  return item;
}
async function pickTool(scope, id) {
  await (await openTool(scope, id)).click();
}
async function toolAttr(scope, id, attr) {
  try {
    const item = await openTool(scope, id);
    return attr === 'text' ? await item.textContent() : await item.getAttribute(attr);
  } finally {
    if (await scope.locator('.menu-scrim').count()) await scope.keyboard.press('Escape');
  }
}

const data = mkdtempSync(join(tmpdir(), 'od-a11y-e2e-'));
if (SHOTS) mkdirSync(SHOTS, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'ignore', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, OD_TRASH_DIR: `${data}-trash`, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const failures = [];
const report = { axe: {}, checks: {} };

// One named check: a failure stops the run, or is only recorded in report mode.
async function check(name, fn) {
  try {
    await fn();
    report.checks[name] = 'pass';
    log('ok', name);
  } catch (e) {
    const msg = e.message.split('\n')[0];
    report.checks[name] = `FAIL: ${msg}`;
    failures.push(`${name}: ${msg}`);
    log('FAIL', name, msg);
    if (!REPORT) throw e;
  }
}

async function shot(page, name) {
  if (SHOTS) await page.screenshot({ path: join(SHOTS, `${name}.png`) });
}

// Critical and serious axe violations on the page as it is now, and those of
// the rules in `also`; `every` keeps every violation, moderate and minor
// too. The preview and thumbnail frames hold the user's own pages, so they
// are left out.
async function axe(page, { every = false, also = [] } = {}) {
  // Text that is still fading in reads as low contrast: let the finite
  // animations end first (spinners loop forever and are left alone).
  await page.evaluate(() =>
    Promise.all(
      document
        .getAnimations()
        .filter((a) => a.effect?.getComputedTiming().iterations !== Infinity)
        .map((a) => a.finished.catch(() => {})),
    ),
  );
  await page.addScriptTag({ path: AXE });
  // heading-order is tagged best-practice in axe, not WCAG: a rule in
  // `also` runs on top of the WCAG tags, and `every` adds best-practice.
  const r = await page.evaluate(([every, also]) =>
    window.axe.run(document, {
      runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', ...(every ? ['best-practice'] : [])] },
      rules: Object.fromEntries(also.map((id) => [id, { enabled: true }])),
      iframes: false,
      resultTypes: ['violations'],
    }), [every, also],
  );
  return r.violations
    .filter((v) => every || v.impact === 'critical' || v.impact === 'serious' || also.includes(v.id))
    .map((v) => `${v.id} (${v.impact}): ${v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' | ')}`);
}

async function newPage(width, height, scheme, from = browser) {
  const context = await from.newContext({ viewport: { width, height }, colorScheme: scheme, deviceScaleFactor: 1 });
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol);
    return local ? route.continue() : route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', (e) => log('page error:', e.message));
  return page;
}

async function setLocale(locale) {
  const r = await fetch(`${BASE}/api/app-config`, {
    method: 'PUT',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ locale }),
  });
  assert.equal(r.status, 200, `set locale ${locale}`);
}

const preview = (page) => page.frameLocator('[data-testid="preview"]');
// The element under the middle of `locator`, as the user would click it.
// The box of `locator` once its opening animation is over.
const settledBox = async (locator) => {
  await locator.evaluate((el) => Promise.all(el.getAnimations().map((a) => a.finished)));
  return locator.boundingBox();
};
// Two boxes share no pixel.
const apart = (a, b) => a.x + a.width <= b.x + 0.5 || b.x + b.width <= a.x + 0.5 || a.y + a.height <= b.y + 0.5 || b.y + b.height <= a.y + 0.5;
const onTop = (locator) =>
  locator.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    return el === hit || el.contains(hit);
  });

// The app's one tooltip box (src/app/tooltip.rs): shown, and where it is
// once its fade is over.
const tipShown = (page) => page.getByTestId('tooltip').evaluate((t) => t.classList.contains('shown'));
const tipBox = (page) =>
  page.getByTestId('tooltip').evaluate(async (t) => {
    await Promise.all(t.getAnimations().map((a) => a.finished.catch(() => {})));
    const r = t.getBoundingClientRect();
    return {
      left: r.left, top: r.top, right: r.right, bottom: r.bottom, text: t.textContent,
      parent: t.parentElement.tagName, count: document.querySelectorAll('.tooltip').length, w: innerWidth, h: innerHeight,
    };
  });
const inWindow = (b) => b.left >= 0 && b.top >= 0 && b.right <= b.w && b.bottom <= b.h;

// Tooltips sit in one box above the app, so no scroller or clipped bar cuts
// them (#426): the tab bar (overflow: clip) and the sidebar's rail (its page
// list scrolls). Run on the Studio in Chromium and WebKit (the desktop's
// WKWebView).
async function tooltipChecks(page, engine) {
  const away = () => page.getByTestId('composer').hover();
  await check(`${engine}: a tab-bar tip is whole, below the clipped bar`, async () => {
    const btn = page.getByTestId('tab-launcher');
    await away();
    // In at its edge, then onto its icon: the tip neither hides nor waits again.
    await btn.hover({ position: { x: 2, y: 2 } });
    await until(() => tipShown(page), 'tab tip shown', 3000);
    await page.evaluate(() => {
      window.__tipHides = 0;
      const t = document.querySelector('.tooltip');
      new MutationObserver(() => {
        if (!t.classList.contains('shown')) window.__tipHides++;
      }).observe(t, { attributes: true, attributeFilter: ['class'] });
    });
    await btn.hover();
    await sleep(100);
    const tip = await tipBox(page);
    assert.equal(await page.evaluate(() => window.__tipHides), 0, 'moving onto the icon kept the tip');
    const b = await btn.boundingBox();
    const bar = await page.getByTestId('tabs').boundingBox();
    assert.equal(tip.text, await btn.getAttribute('aria-label'));
    assert.equal(tip.parent, 'BODY', 'one layer above the app');
    assert.equal(tip.count, 1, 'one tooltip box');
    assert.ok(tip.top >= b.y + b.height, `below the button: ${JSON.stringify(tip)}`);
    assert.ok(tip.bottom > bar.y + bar.height, `out of the clipped bar: ${JSON.stringify(tip)} bar ${JSON.stringify(bar)}`);
    assert.ok(inWindow(tip), `inside the window: ${JSON.stringify(tip)}`);
    if (engine === 'chromium') await shot(page, 'tooltip-tab-1440-light');
    await away();
    await until(async () => !(await tipShown(page)), 'tab tip gone when the pointer left', 3000);
  });
  await check(`${engine}: a rail link's tip is whole, right of the rail`, async () => {
    await away();
    // The Studio opens on the rail (Ctrl+B there shows or hides the files).
    const toggle = page.locator('.sidebar-toggle');
    const wasRail = (await page.locator('.sidebar.rail').count()) > 0;
    if (!wasRail) await toggle.click();
    await page.locator('.sidebar.rail').waitFor();
    try {
      const link = page.locator('.sidenav .nav-link').nth(1);
      await link.hover();
      await until(() => tipShown(page), 'rail tip shown', 3000);
      const tip = await tipBox(page);
      const l = await link.boundingBox();
      const rail = await page.locator('.sidebar').boundingBox();
      assert.equal(tip.text, await link.getAttribute('aria-label'));
      assert.ok(tip.left >= rail.x + rail.width, `right of the rail: ${JSON.stringify(tip)} rail ${JSON.stringify(rail)}`);
      assert.ok(tip.top < l.y + l.height && tip.bottom > l.y, `beside its link: ${JSON.stringify(tip)}`);
      assert.ok(inWindow(tip), `inside the window: ${JSON.stringify(tip)}`);
      if (engine === 'chromium') await shot(page, 'tooltip-rail-1440-light');
      // Another box scrolling (the chat following a run) leaves the tip;
      // its own list scrolling takes it away.
      await page.getByTestId('composer').evaluate((el) => el.dispatchEvent(new Event('scroll')));
      await sleep(100);
      assert.equal(await tipShown(page), true, 'a scroll elsewhere keeps the tip');
      await page.locator('.sidenav').evaluate((el) => el.dispatchEvent(new Event('scroll')));
      await until(async () => !(await tipShown(page)), 'tip gone when its list scrolled', 3000);
      // Esc takes it away too.
      await away();
      await link.hover();
      await until(() => tipShown(page), 'rail tip shown again', 3000);
      await page.keyboard.press('Escape');
      await until(async () => !(await tipShown(page)), 'tip gone on Esc', 3000);
      // Moving on within the link (onto its icon) does not bring it back.
      await link.locator('svg').first().hover();
      await link.hover({ position: { x: 3, y: 3 } });
      await sleep(600);
      assert.equal(await tipShown(page), false, 'no tip again within the link after Esc');
      // The next link: its own text; leaving hides it.
      const next = page.locator('.sidenav .nav-link').nth(2);
      await next.hover();
      await until(() => tipShown(page), 'next link tip', 3000);
      assert.equal((await tipBox(page)).text, await next.getAttribute('aria-label'));
      await away();
      await until(async () => !(await tipShown(page)), 'rail tip gone when the pointer left', 3000);
    } finally {
      if (!wasRail) await toggle.click();
    }
  });
  // The tip of a disabled button says why it is off (ds_page Default,
  // onboarding Continue): a disabled button still gets the pointer's events.
  await check(`${engine}: a disabled button shows its tip`, async () => {
    const btn = page.getByTestId('history');
    await away();
    await btn.evaluate((b) => { b.disabled = true; });
    try {
      await btn.hover({ force: true });
      await until(() => tipShown(page), 'tip of a disabled button', 3000);
      assert.equal((await tipBox(page)).text, await btn.getAttribute('aria-label'));
    } finally {
      await btn.evaluate((b) => { b.disabled = false; });
      await away();
    }
  });
  // At the preview's bottom right: below would leave the window, so above.
  await check(`${engine}: the side chat button's tip stays inside the window`, async () => {
    // The button shows with the chat column hidden (#566).
    await page.getByTestId('conversation-menu').click();
    await page.getByTestId('collapse-chat').click();
    const fab = page.getByTestId('side-chat-fab');
    await fab.hover();
    await until(() => tipShown(page), 'side chat tip', 3000);
    const tip = await tipBox(page);
    const f = await fab.boundingBox();
    assert.ok(inWindow(tip), `inside the window: ${JSON.stringify(tip)}`);
    assert.ok(tip.bottom <= f.y, `above the button: ${JSON.stringify(tip)} fab ${JSON.stringify(f)}`);
    // `away` points at the composer: the chat shown again first.
    await page.getByTestId('show-chat').click();
    await fab.waitFor({ state: 'detached' });
    await away();
    await until(async () => !(await tipShown(page)), 'side chat tip gone', 3000);
  });
  if (engine !== 'chromium') return;
  // WebKit on macOS skips buttons on Tab unless the system says otherwise:
  // the keyboard case runs in Chromium.
  await check(`${engine}: a keyboard focus shows its tip at once and keeps it`, async () => {
    const btn = page.getByTestId('history');
    await away();
    await btn.focus();
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Tab');
    await until(() => btn.evaluate((b) => b === document.activeElement), 'focus back on Reload', 3000);
    await until(() => tipShown(page), 'focus tip at once', 300);
    assert.equal((await tipBox(page)).text, await btn.getAttribute('aria-label'));
    // The pointer moving elsewhere leaves a focus tip.
    await page.mouse.move(5, 450);
    await sleep(100);
    assert.equal(await tipShown(page), true, 'the focus tip stays while the pointer moves');
    await page.keyboard.press('Escape');
    await until(async () => !(await tipShown(page)), 'focus tip gone on Esc', 3000);
    await btn.evaluate((b) => b.blur());
  });
}

try {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${BASE}/api/health`)).ok) break;
    } catch {}
    await sleep(100);
  }
  browser = await chromium.launch({ headless: true });

  // Fixtures: one project with a finished turn, one media item.
  let page = await newPage(1440, 900, 'light');
  await page.goto(BASE + '/onboarding');
  await page.getByTestId('onboarding-continue').click();
  await page.waitForURL(BASE + '/');
  await page.getByTestId('brief').fill('A landing page for a tea shop');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  const projectUrl = page.url();
  await until(async () => (await page.getByTestId('assistant-msg').first().getAttribute('data-state')) === 'succeeded', 'first turn');
  // A second page, for a second tab.
  await fetch(`${BASE}/api/projects/${projectUrl.split('/').pop()}/files`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name: 'about.html', content: '<!doctype html><h1 id="title">About</h1>' }) });
  const form = new FormData();
  const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
  form.append('file', new Blob([png], { type: 'image/png' }), 'mood.png');
  await fetch(`${BASE}/api/library/upload`, { method: 'POST', body: form });
  // A second one: picking one card shows the select box on the other.
  const form2 = new FormData();
  form2.append('file', new Blob([png], { type: 'image/png' }), 'mood-2.png');
  await fetch(`${BASE}/api/library/upload`, { method: 'POST', body: form2 });
  await page.context().close();

  // At 390 the Studio opens on the chat; the preview is one switch away.
  const openStudio = async (p) => {
    await p.goto(projectUrl);
    await p.getByTestId('composer').waitFor();
    if (await p.getByTestId('studio-switch').isVisible()) await p.getByTestId('pane-preview').click();
    await preview(p).locator('#title').waitFor();
  };
  const screens = [
    ['home', async (p) => { await p.goto(BASE + '/'); await p.getByTestId('brief').waitFor(); await sleep(600); }],
    ['projects', async (p) => { await p.goto(BASE + '/projects'); await p.locator('.project-card, .project-row').first().waitFor(); }],
    ['studio', openStudio],
    ['design-systems', async (p) => { await p.goto(BASE + '/design-systems?id=airbnb'); await p.getByTestId('kit-palette').waitFor(); }],
    ['skills', async (p) => { await p.goto(BASE + '/skills'); await p.getByTestId('skill-row').first().waitFor(); }],
    ['plugins', async (p) => { await p.goto(BASE + '/plugins'); await p.getByTestId('plugin-row').first().waitFor(); }],
    ['media', async (p) => { await p.goto(BASE + '/media'); await p.getByTestId('media-card').first().waitFor(); }],
    ['templates', async (p) => { await p.goto(BASE + '/templates'); await p.getByTestId('tpl-card').first().waitFor(); await sleep(600); }],
  ];
  for (const [width, height, scheme] of [[1440, 900, 'light'], [1440, 900, 'dark'], [390, 844, 'light']]) {
    page = await newPage(width, height, scheme);
    for (const [name, open] of screens) {
      const key = `${name}-${width}-${scheme}`;
      await check(`axe ${key}`, async () => {
        await open(page);
        await shot(page, key);
        // heading-order is moderate, but a level skipped (h1 then h3 on a
        // card grid, #428) is a class of its own: no screen may have one.
        const found = await axe(page, { also: ['heading-order'] });
        report.axe[key] = found;
        assert.deepEqual(found, [], `${found.length} critical/serious or heading-order`);
        // WCAG 2.2 · 2.5.8: every icon button is a 24×24 target at least
        // (Close tab was 20, zoom and More 22).
        const small = await page.locator('.icon-btn, .tab-close').evaluateAll((l) => l
          .map((b) => [b.getAttribute('aria-label') || b.className, b.getBoundingClientRect()])
          .filter(([, r]) => r.width > 0 && r.height > 0 && (r.width < 23.5 || r.height < 23.5))
          .map(([n, r]) => `${n} ${Math.round(r.width)}×${Math.round(r.height)}`));
        assert.deepEqual(small, [], `icon buttons under 24×24 on ${key}`);
      });
    }
    await page.context().close();
  }

  // The Lint panel with the accessibility check's findings listed (#527):
  // the panel itself passes axe, in English and Vietnamese.
  for (const locale of ['en', 'vi']) {
    await setLocale(locale);
    page = await newPage(1440, 900, 'light');
    await check(`axe lint-panel-${locale}`, async () => {
      await openStudio(page);
      await until(async () => (await page.locator('html').getAttribute('lang')) === locale, `${locale} UI`);
      await page.getByTestId('tool-more').click();
      await page.getByTestId('lint-badge').click();
      await page.getByTestId('a11y-section').waitFor();
      await until(async () => (await page.getByTestId('a11y-checking').count()) === 0, 'accessibility check done');
      await shot(page, `lint-panel-${locale}`);
      const found = await axe(page, { also: ['heading-order'] });
      report.axe[`lint-panel-${locale}`] = found;
      assert.deepEqual(found, [], `${found.length} critical/serious or heading-order`);
    });
    await page.context().close();
  }
  await setLocale('en');

  // German puts the file before the verb (`{0} öffnen`), as ja, ko, tr and
  // hu do: a name built from "Open {0}" splits the shown "file badge" words
  // apart (label-content-name-mismatch, WCAG 2.5.3), which English hides.
  await setLocale('de');
  page = await newPage(1440, 900, 'light');
  await check('axe studio-1440-light-de', async () => {
    await openStudio(page);
    await until(async () => (await page.locator('html').getAttribute('lang')) === 'de', 'German UI');
    await page.getByTestId('turn-file-open').first().waitFor();
    await shot(page, 'studio-1440-light-de');
    const found = await axe(page);
    report.axe['studio-1440-light-de'] = found;
    assert.deepEqual(found, [], `${found.length} critical/serious`);
  });
  await page.context().close();

  // The sidebar's Settings button with its menu open, open and as a rail,
  // in English and Vietnamese: the button's name is its shown text.
  for (const locale of ['en', 'vi']) {
    await setLocale(locale);
    page = await newPage(1440, 900, 'light');
    for (const rail of [false, true]) {
      const key = `quick-menu-${rail ? 'rail' : 'open'}-${locale}`;
      await check(`axe ${key}`, async () => {
        await page.goto(BASE + '/');
        await until(async () => (await page.locator('html').getAttribute('lang')) === locale, `${locale} UI`);
        const isRail = async () => (await page.locator('.sidebar').getAttribute('class')).includes('rail');
        if ((await isRail()) !== rail) {
          await page.keyboard.press('Control+b');
          await until(async () => (await isRail()) === rail, 'sidebar state');
        }
        await page.getByTestId('quick-menu').click();
        await page.getByTestId('quick-menu-pop').waitFor();
        await shot(page, key);
        const found = await axe(page);
        report.axe[key] = found;
        assert.deepEqual(found, [], `${found.length} critical/serious`);
        await page.keyboard.press('Escape');
      });
    }
    await page.context().close();
  }
  await setLocale('en');

  // #427, #428: no axe violation at all, moderate and minor too, on the
  // command palette and the quick switcher open with results (a combobox
  // that names its list and the option it is on, a named listbox), on Media
  // ▸ Providers and on Templates ▸ Image and Video (card titles one level
  // under the page's h1).
  page = await newPage(1440, 900, 'light');
  const combobox = async (input, item) => {
    const controls = await input.getAttribute('aria-controls');
    assert.ok(controls, 'the combobox has aria-controls');
    const list = page.locator(`[id="${controls}"]`);
    assert.equal(await list.getAttribute('role'), 'listbox', 'aria-controls names the listbox');
    assert.ok(await list.getAttribute('aria-label'), 'the listbox has a name');
    assert.ok((await page.getByTestId(item).count()) > 1, 'results to move through');
    const active = () => input.getAttribute('aria-activedescendant');
    const on = async () => page.locator(`[id="${await active()}"]`);
    assert.equal(await (await on()).getAttribute('aria-selected'), 'true', 'the active option is the selected one');
    assert.equal(await (await on()).getAttribute('data-testid'), item);
    const first = await active();
    await input.press('ArrowDown');
    await until(async () => (await active()) !== first, 'aria-activedescendant follows ArrowDown');
    assert.equal(await (await on()).getAttribute('aria-selected'), 'true', 'ArrowDown moves the active option');
  };
  for (const [key, open] of [
    ['palette', async () => {
      await page.goto(BASE + '/');
      await page.getByTestId('brief').waitFor();
      await page.keyboard.press('ControlOrMeta+k');
      const input = page.getByTestId('palette-input');
      await input.fill('the');
      await page.getByTestId('palette-item').first().waitFor();
      await combobox(input, 'palette-item');
    }],
    // Nothing matches: the line saying so is beside the listbox, not a
    // non-option inside it, and no active option is named.
    ['palette-empty', async () => {
      const input = page.getByTestId('palette-input');
      await input.fill('zzzzqqq');
      await page.getByTestId('command-palette').getByText('Nothing matches').waitFor();
      await until(async () => (await input.getAttribute('aria-activedescendant')) === null, 'no active option without results');
      assert.equal(await input.getAttribute('aria-expanded'), 'false');
    }],
    ['switcher', async () => {
      await openStudio(page);
      await page.keyboard.press('ControlOrMeta+p');
      const input = page.getByTestId('switcher-input');
      await input.waitFor();
      assert.equal(await input.getAttribute('role'), 'combobox');
      await until(async () => (await page.getByTestId('switcher-item').count()) > 1, 'files listed');
      await combobox(input, 'switcher-item');
    }],
    ['switcher-empty', async () => {
      const input = page.getByTestId('switcher-input');
      await input.fill('zzzzqqq');
      await page.getByTestId('quick-switcher').getByText('No matching files').waitFor();
      assert.equal(await input.getAttribute('aria-activedescendant'), null);
    }],
    // The list shrinks under the active option (its file deleted while the
    // switcher is open): the input names no option that is not there.
    ['switcher-shrunk', async () => {
      const project = projectUrl.split('/').pop();
      const files = `${BASE}/api/projects/${project}/files`;
      for (const name of ['zz-one.html', 'zz-two.html']) {
        await fetch(files, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name, content: '<p>z</p>' }) });
      }
      const input = page.getByTestId('switcher-input');
      const items = page.getByTestId('switcher-item');
      await input.fill('zz-');
      await until(async () => (await items.count()) === 2, 'the two zz files listed');
      await input.press('ArrowUp');
      const last = await input.getAttribute('aria-activedescendant');
      const name = (await page.locator(`[id="${last}"]`).innerText()).trim();
      assert.match(name, /^zz-/, 'ArrowUp is on the last file');
      const gone = await fetch(`${files}/${name.split(/\s/)[0]}`, { method: 'DELETE' });
      assert.ok(gone.ok, `delete ${name}`);
      await until(async () => (await items.count()) === 1, 'the list shrinks');
      const now = await input.getAttribute('aria-activedescendant');
      assert.ok(now === null || (await page.locator(`[id="${now}"]`).count()) === 1, `aria-activedescendant ${now} names an option that is there`);
    }],
    ['media-providers', async () => {
      await page.goto(BASE + '/media?tab=providers');
      await page.getByTestId('provider-openai').waitFor();
    }],
    ['templates-image', async () => {
      await page.goto(BASE + '/templates?tab=image');
      await page.getByTestId('prompt-card').first().waitFor();
    }],
    ['templates-video', async () => {
      await page.goto(BASE + '/templates?tab=video');
      await page.getByTestId('prompt-card').first().waitFor();
    }],
  ]) {
    await check(`axe every rule ${key}`, async () => {
      await open();
      await shot(page, `every-${key}`);
      const found = await axe(page, { every: true });
      report.axe[`every-${key}`] = found;
      assert.deepEqual(found, [], `${found.length} violations`);
    });
  }
  await page.context().close();
  for (const name of ['zz-one.html', 'zz-two.html']) {
    await fetch(`${BASE}/api/projects/${projectUrl.split('/').pop()}/files/${name}`, { method: 'DELETE' }).catch(() => {});
  }

  // 1440: tooltip, focus, tab keys, live region, transparent swatch.
  page = await newPage(1440, 900, 'light');
  await openStudio(page);
  await check('run line is one live region from start to done', async () => {
    // Keep the first run line the next turn adds and the phase it had then:
    // a line rebuilt per phase would be a new node, and not be announced.
    await page.evaluate(() => {
      const seen = new MutationObserver(() => {
        const lines = document.querySelectorAll('[data-testid="run-state"]');
        const line = lines[lines.length - 1];
        if (lines.length > 1 && !window.__runLine) {
          window.__runLine = { el: line, phase: line.dataset.phase };
          seen.disconnect();
        }
      });
      seen.observe(document.body, { childList: true, subtree: true });
    });
    await page.getByTestId('composer').fill('make it warmer');
    await page.getByTestId('composer').press('Enter');
    await until(async () => (await page.getByTestId('assistant-msg').nth(1).getAttribute('data-state')) === 'succeeded', 'second turn');
    const line = await page.evaluate(() => {
      const r = window.__runLine;
      return r && { first: r.phase, live: r.el.getAttribute('aria-live'), connected: r.el.isConnected, now: r.el.dataset.phase };
    });
    assert.ok(line, 'no run line appeared');
    assert.ok(['starting', 'working'].includes(line.first), `first phase seen: ${line.first}`);
    assert.ok(line.connected, 'the run line was replaced, not updated');
    assert.equal(line.now, 'done', 'the run line kept its first phase');
    assert.equal(line.live, 'polite', 'the run line is not a live region');
  });
  await tooltipChecks(page, 'chromium');
  await check('no tooltip over the open model popover', async () => {
    const tooltip = page.getByTestId('tooltip');
    // Its tip shows on a rest; opening the popover takes it away.
    await page.getByTestId('model-picker').hover();
    await until(() => tipShown(page), 'model tip shown', 3000);
    await page.getByTestId('model-picker').click();
    await page.getByTestId('model-popover').waitFor();
    await until(async () => !(await tipShown(page)), 'no tip over the open popover', 3000);
    await sleep(500);
    await shot(page, 'model-popover-1440-light');
    assert.equal(await tipShown(page), false, 'the tip stays away while the popover is open');
    assert.equal(await tooltip.count(), 1);
    await page.getByTestId('model-picker').click();
  });
  await check('a menu takes focus and gives it back', async () => {
    await page.getByTestId('export').click();
    await until(() => page.getByTestId('export-menu').evaluate((m) => m.contains(document.activeElement)), 'focus in the export menu', 3000);
    await page.keyboard.press('Escape');
    await until(() => page.getByTestId('export').evaluate((b) => b === document.activeElement), 'focus back on Export', 3000);
  });
  // #548: every role=menu takes the WAI-ARIA menu keys. Opened from its
  // button by keyboard, the focus is on its first item; Down, End, Home and
  // Up move through the enabled items, wrapping; Esc closes it and the
  // focus is back on the button.
  const menuKeys = async (trigger, menu, p = page) => {
    await trigger.focus();
    await p.keyboard.press('Enter');
    await menu.waitFor();
    const at = () => menu.evaluate((m) => [...m.querySelectorAll('.menu-item')].filter((e) => !e.hasAttribute('disabled')).indexOf(document.activeElement));
    const n = await menu.evaluate((m) => [...m.querySelectorAll('.menu-item')].filter((e) => !e.hasAttribute('disabled')).length);
    assert.ok(n >= 2, `items to move through: ${n}`);
    await until(async () => (await at()) === 0, 'focus on the first item', 3000);
    await p.keyboard.press('ArrowDown');
    assert.equal(await at(), 1, 'ArrowDown');
    await p.keyboard.press('End');
    assert.equal(await at(), n - 1, 'End');
    await p.keyboard.press('ArrowDown');
    assert.equal(await at(), 0, 'ArrowDown wraps to the first');
    await p.keyboard.press('ArrowUp');
    assert.equal(await at(), n - 1, 'ArrowUp wraps to the last');
    await p.keyboard.press('Home');
    assert.equal(await at(), 0, 'Home');
    await p.keyboard.press('Escape');
    await menu.waitFor({ state: 'detached' });
    await until(() => trigger.evaluate((b) => b === document.activeElement), 'Esc gives the focus back to the button', 3000);
  };
  const menuOf = (testid) => page.getByTestId(testid).locator('xpath=..').locator('[role="menu"]');
  // A project of three files or less opens with the file column closed (#566).
  if ((await page.getByTestId('files-panel').count()) === 0) await page.getByTestId('show-files').click();
  await page.getByTestId('file-tree').waitFor();
  for (const [name, trigger, menu] of [
    ['Export', () => page.getByTestId('export'), () => page.getByTestId('export-menu')],
    ['composer +', () => page.getByTestId('plus-menu'), () => menuOf('plus-menu')],
    ['conversation', () => page.getByTestId('conversation-menu'), () => menuOf('conversation-menu')],
    ['session mode', () => page.getByTestId('mode-picker'), () => menuOf('mode-picker')],
    ['file row', () => page.getByTestId('row-menu').first(), () => page.getByTestId('row-menu-list')],
    ['tab launcher', () => page.getByTestId('tab-launcher'), () => page.getByTestId('tab-launcher-menu')],
  ]) {
    await check(`menu keys: ${name}`, () => menuKeys(trigger(), menu()));
  }
  await check('menu keys: Home chip More', async () => {
    const home = await newPage(1440, 900, 'light');
    await home.goto(BASE + '/');
    await home.getByTestId('brief').waitFor();
    await menuKeys(home.getByTestId('chip-more'), home.getByTestId('chip-menu'), home);
    await home.context().close();
  });
  // #567: the type tabs are one radio group the arrow keys move through;
  // "Start from" takes the focus when open, gives it back on Esc, and
  // takes no key while closed.
  await check('Home type tabs and Start from', async () => {
    const home = await newPage(1440, 900, 'light');
    await home.goto(BASE + '/');
    await home.getByTestId('brief').waitFor();
    const picked = () => home.locator('[data-testid="chip"][aria-checked="true"]').getAttribute('data-chip');
    assert.equal(await home.getByRole('radiogroup').count(), 1);
    await home.locator('[data-testid="chip"][data-chip="prototype"]').focus();
    await home.keyboard.press('ArrowRight');
    await until(async () => (await picked()) === 'deck', 'ArrowRight picks the next type', 3000);
    assert.equal(await home.evaluate(() => document.activeElement?.dataset.chip), 'deck');
    await home.keyboard.press('ArrowLeft');
    await until(async () => (await picked()) === 'prototype', 'ArrowLeft picks the one before', 3000);
    // Closed: Esc on its button goes on to the page.
    await home.evaluate(() => { window.__esc = 0; window.addEventListener('keydown', (e) => { if (e.key === 'Escape') window.__esc += 1; }); });
    const button = home.getByTestId('start-from');
    await button.focus();
    await home.keyboard.press('Escape');
    assert.equal(await home.evaluate(() => window.__esc), 1, 'a closed Start from took Esc');
    await home.evaluate(() => document.activeElement.blur());
    await home.keyboard.press('Escape');
    assert.equal(await home.evaluate(() => window.__esc), 2, 'a closed Start from took Esc on the page');
    // Open: the focus goes in; Esc closes it and only it.
    await button.focus();
    await home.keyboard.press('Enter');
    const panel = home.getByTestId('start-from-panel');
    await until(() => panel.evaluate((p) => !p.hidden && p.contains(document.activeElement)), 'focus in Start from', 3000);
    await home.keyboard.press('Escape');
    await panel.waitFor({ state: 'hidden' });
    await until(() => button.evaluate((b) => b === document.activeElement), 'focus back on Start from', 3000);
    assert.equal(await home.evaluate(() => window.__esc), 2, 'the Esc that closed it went on');
    await home.context().close();
  });
  // The "+" menu's lists: the one swapped in takes the focus (its search),
  // Home and End stay in the search, ArrowDown goes on to the items.
  await check('menu keys: composer + list keeps the focus', async () => {
    await page.getByTestId('plus-menu').focus();
    await page.keyboard.press('Enter');
    await until(() => menuOf('plus-menu').evaluate((m) => m.contains(document.activeElement)), 'focus in the + menu', 3000);
    await page.getByTestId('plus-skill').focus();
    await page.keyboard.press('Enter');
    const search = page.getByTestId('plus-search');
    await until(() => search.evaluate((s) => s === document.activeElement), 'the list opens on its search', 3000);
    await page.keyboard.type('ab');
    await page.keyboard.press('Home');
    assert.ok(await search.evaluate((s) => s === document.activeElement && s.selectionStart === 0), 'Home moves the caret');
    await page.keyboard.press('End');
    assert.ok(await search.evaluate((s) => s === document.activeElement && s.selectionStart === 2), 'End moves the caret');
    await page.keyboard.press('Escape');
    await menuOf('plus-menu').waitFor({ state: 'detached' });
    await until(() => page.getByTestId('plus-menu').evaluate((b) => b === document.activeElement), 'focus back on +', 3000);
  });

  // A dialog an item opens inside the "+" menu (Link local code) is the
  // top layer: the menu's arrows leave its keys alone (a field keeps its
  // caret keys), its Esc closes it alone and the focus goes back to the
  // item; the next Esc closes the menu.
  const folderFromMenu = async () => {
    await page.getByTestId('plus-menu').focus();
    await page.keyboard.press('Enter');
    const menu = menuOf('plus-menu');
    await until(() => menu.evaluate((m) => m.contains(document.activeElement)), 'focus in the + menu', 3000);
    await page.getByTestId('link-local-code').focus();
    await page.keyboard.press('Enter');
    const dialog = page.getByTestId('folder-dialog');
    await dialog.waitFor();
    await until(() => dialog.evaluate((d) => d.contains(document.activeElement)), 'focus in the folder dialog', 3000);
    return { menu, dialog };
  };
  const closeBoth = async (menu) => {
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await menu.waitFor({ state: 'detached' });
  };
  await check('menu keys: the arrows leave a dialog opened from the + menu alone', async () => {
    const { menu, dialog } = await folderFromMenu();
    await dialog.locator('input').first().focus();
    await page.evaluate(() => {
      window.__arrows = [];
      document.addEventListener('keydown', (e) => window.__arrows.push(e.defaultPrevented), { once: true });
    });
    await page.keyboard.press('ArrowDown');
    assert.ok(await dialog.evaluate((d) => d.contains(document.activeElement)), 'focus stays in the dialog');
    assert.deepEqual(await page.evaluate(() => window.__arrows), [false], 'ArrowDown keeps its default in the field');
    await closeBoth(menu);
  });
  await check('menu keys: Esc in a dialog opened from the + menu closes the dialog only', async () => {
    const { menu, dialog } = await folderFromMenu();
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    assert.ok(await menu.isVisible(), 'Esc in the dialog leaves the menu open');
    await until(() => page.getByTestId('link-local-code').evaluate((b) => b === document.activeElement), 'focus back on the item', 3000);
    await page.keyboard.press('Escape');
    await menu.waitFor({ state: 'detached' });
    await until(() => page.getByTestId('plus-menu').evaluate((b) => b === document.activeElement), 'focus back on +', 3000);
  });

  // #547: every aria-modal dialog keeps the focus: the page behind is
  // inert, Tab and Shift+Tab stay inside, Esc closes it and the focus goes
  // back to the control that opened it.
  const keepsFocus = async (opener, open, dialog) => {
    await opener.focus();
    await open();
    await dialog.waitFor();
    assert.equal(await dialog.getAttribute('aria-modal'), 'true', 'aria-modal');
    const inside = () => dialog.evaluate((d) => d.contains(document.activeElement));
    await until(inside, 'focus in the dialog', 3000);
    assert.ok(await page.evaluate(() => Boolean(document.querySelector('[data-testid="composer"]')?.closest('[inert]'))), 'the page behind is inert');
    for (const key of ['Tab', 'Tab', 'Tab', 'Shift+Tab', 'Shift+Tab', 'Shift+Tab']) {
      await page.keyboard.press(key);
      assert.ok(await inside(), `${key} stays in the dialog`);
    }
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    await until(() => opener.evaluate((b) => b === document.activeElement), 'Esc gives the focus back to the opener', 3000);
    assert.equal(await page.evaluate(() => document.querySelectorAll('[inert]').length), 0, 'nothing inert once closed');
  };
  await check('modal dialogs keep the focus: command palette', () =>
    keepsFocus(page.getByTestId('composer'), () => page.keyboard.press('ControlOrMeta+k'), page.getByTestId('command-palette')));
  await check('modal dialogs keep the focus: quick switcher', () =>
    keepsFocus(page.getByTestId('open-switcher'), () => page.keyboard.press('Enter'), page.getByTestId('quick-switcher')));
  // A dialog opened from what goes away with it (a menu item, the
  // palette's field): Esc gives the focus to what opened that.
  await check('modal dialogs keep the focus: Open file from the tab launcher', async () => {
    await page.getByTestId('tab-launcher').focus();
    await page.keyboard.press('Enter');
    await until(() => page.getByTestId('launch-open-file').evaluate((b) => b === document.activeElement), 'focus on Open file', 3000);
    await page.keyboard.press('Enter');
    await page.getByTestId('quick-switcher').waitFor();
    // A user reads the list before Esc; the focus is settled by then.
    await page.waitForTimeout(300);
    await page.keyboard.press('Escape');
    await page.getByTestId('quick-switcher').waitFor({ state: 'detached' });
    await until(() => page.getByTestId('tab-launcher').evaluate((b) => b === document.activeElement), 'focus back on the launcher', 3000);
  });
  // The same for every menu item that closes its menu and opens a
  // dialog: opened by keyboard, Esc gives the focus to the menu's button
  // (a file row's "…" too, which shows on hover only), not to the body.
  const dialogFromMenu = async (p, button, item, dialog) => {
    await button.focus();
    await p.keyboard.press('Enter');
    await until(() => item.evaluate((b) => b === document.activeElement || b.parentElement.contains(document.activeElement)), 'focus in the menu', 3000);
    await item.focus();
    await p.keyboard.press('Enter');
    await dialog.waitFor();
    await p.waitForTimeout(300);
    await p.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    await until(() => button.evaluate((b) => b === document.activeElement), 'Esc gives the focus back to the menu button', 3000)
      .catch(async (e) => {
        const at = await p.evaluate(() => document.activeElement?.outerHTML.slice(0, 80));
        throw new Error(`${e.message}; focus on ${at}`);
      });
  };
  await check('menu dialogs give the focus back: Rename from a file row', () =>
    dialogFromMenu(page, page.locator('.file-row:has([data-testid="file-row"][data-path="about.html"])').getByTestId('row-menu'),
      page.getByTestId('row-rename'), page.getByTestId('file-dialog')));
  await check('menu dialogs give the focus back: New document from a folder row', async () => {
    const files = `${BASE}/api/projects/${projectUrl.split('/').pop()}/files`;
    await fetch(files, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name: 'refs/note.html', content: '<p>n</p>' }) });
    const row = page.locator('.file-row:has([data-testid="folder-row"])').first();
    await row.waitFor();
    try {
      await dialogFromMenu(page, row.getByTestId('row-menu'),
        page.getByTestId('row-menu-list').getByRole('menuitem', { name: 'New document here' }), page.getByTestId('file-dialog'));
    } finally {
      await fetch(`${files}/refs/note.html`, { method: 'DELETE' }).catch(() => {});
    }
  });
  await check('menu dialogs give the focus back: Delete conversation', () =>
    dialogFromMenu(page, page.getByTestId('conversation-menu'), page.getByTestId('delete-conversation'), page.getByTestId('delete-conversation-dialog')));
  await check('menu dialogs give the focus back: New design system from Home +', async () => {
    const home = await newPage(1440, 900, 'light');
    await home.goto(BASE + '/');
    await home.getByTestId('brief').waitFor();
    await dialogFromMenu(home, home.getByTestId('plus-menu'), home.getByTestId('ds-new'), home.getByTestId('ds-create'));
    await home.context().close();
  });
  const paletteRun = async (words) => {
    await page.getByTestId('composer').focus();
    await page.keyboard.press('ControlOrMeta+k');
    await page.getByTestId('palette-input').fill(words);
    await page.getByTestId('palette-item').first().waitFor();
    await page.keyboard.press('Enter');
    await page.getByTestId('command-palette').waitFor({ state: 'detached' });
  };
  await check('modal dialogs keep the focus: Go to file from the palette', async () => {
    await page.getByTestId('composer').focus();
    await page.keyboard.press('ControlOrMeta+k');
    await page.getByTestId('palette-input').fill('Go to file');
    await page.getByTestId('palette-item').first().waitFor();
    await page.keyboard.press('Enter');
    await page.getByTestId('quick-switcher').waitFor();
    await page.getByTestId('command-palette').waitFor({ state: 'detached' });
    await page.keyboard.press('Escape');
    await page.getByTestId('quick-switcher').waitFor({ state: 'detached' });
    await until(() => page.getByTestId('composer').evaluate((c) => c === document.activeElement), 'focus back on the composer', 3000);
  });
  // A palette action runs on the page, not behind the palette's modal.
  await check('palette actions reach the page: files panel, Find', async () => {
    const shown = () => page.getByTestId('files-panel').isVisible();
    const before = await shown();
    await paletteRun('Show or hide files');
    await until(async () => (await shown()) !== before, 'the files panel toggled', 3000);
    await paletteRun('Show or hide files');
    await until(async () => (await shown()) === before, 'the files panel back', 3000);
    await paletteRun('Find in project');
    await until(() => page.getByTestId('find-input').evaluate((i) => i === document.activeElement), 'focus in Find', 3000);
    await page.keyboard.press('Escape');
    await page.getByTestId('find-input').waitFor({ state: 'detached' });
  });
  await check('modal dialogs keep the focus: attachment preview', async () => {
    const chooser = page.waitForEvent('filechooser');
    await page.getByTestId('plus-menu').click();
    await page.getByTestId('attach-files').click();
    await (await chooser).setFiles({ name: 'look.png', mimeType: 'image/png', buffer: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64') });
    const chip = page.locator('[data-testid="attachment-chip"]', { hasText: 'look.png' });
    await chip.locator('img').waitFor();
    await keepsFocus(chip.locator('.thumb'), () => page.keyboard.press('Enter'), page.getByTestId('attachment-preview'));
    await chip.locator('.chip-x').click();
    await chip.waitFor({ state: 'detached' });
    // The upload stays a project file: Media below counts its cards.
    const files = `${BASE}/api/projects/${projectUrl.split('/').pop()}/files`;
    const { files: list } = await (await fetch(files)).json();
    for (const f of list.filter((f) => f.path.endsWith('look.png'))) {
      assert.ok((await fetch(`${files}/${encodeURI(f.path)}`, { method: 'DELETE' })).ok, `delete ${f.path}`);
    }
  });
  await check('Left/Right move between tabs', async () => {
    await page.locator('.file', { hasText: 'about.html' }).click();
    await page.locator('.file', { hasText: 'index.html' }).click();
    const tabs = page.locator('[data-testid="tabs"] [role="tablist"] [role="tab"]');
    assert.ok((await tabs.count()) >= 2, 'two tabs');
    await tabs.first().focus();
    await page.keyboard.press('ArrowRight');
    assert.ok(await tabs.nth(1).evaluate((t) => t === document.activeElement));
  });
  await check('Inspect: panel takes focus, transparent shows a checker', async () => {
    await pickTool(page, 'inspect-mode');
    await page.getByTestId('tool-panel').waitFor();
    await until(() => page.getByTestId('tool-panel').evaluate((p) => p.contains(document.activeElement)), 'focus in the tool panel', 3000);
    await preview(page).locator('#title').click();
    const swatch = page.getByTestId('inspect-background-color-picker');
    await until(async () => /transparent/.test(await swatch.getAttribute('class')), 'checker swatch', 5000);
    await shot(page, 'inspect-1440-light');
    // The side chat button (the chat hidden, #566) moves beside the tool
    // panel, still on top.
    await page.getByTestId('conversation-menu').click();
    await page.getByTestId('collapse-chat').click();
    await page.getByTestId('side-chat-fab').waitFor();
    await sleep(400);
    const [fab, panel] = await Promise.all([page.getByTestId('side-chat-fab').boundingBox(), page.getByTestId('tool-panel').boundingBox()]);
    assert.ok(apart(fab, panel), `side chat button ${JSON.stringify(fab)} on the tool panel ${JSON.stringify(panel)}`);
    assert.ok(await onTop(page.getByTestId('side-chat-fab')), 'side chat button is covered');
  });
  await check('side chat button beside the preview panels', async () => {
    const fab = page.getByTestId('side-chat-fab');
    // A preview over 760 px: the tool panel is a column at its right.
    await page.setViewportSize({ width: 1920, height: 1000 });
    await until(async () => (await page.getByTestId('preview-pane').evaluate((e) => e.clientWidth)) > 800, 'a wide preview', 3000);
    let [panel, box] = [await settledBox(page.getByTestId('tool-panel')), await fab.boundingBox()];
    assert.ok(apart(box, panel), `side chat button ${JSON.stringify(box)} on the tool panel column ${JSON.stringify(panel)}`);
    assert.ok(await onTop(fab), 'side chat button is covered');
    // A narrow preview: History lies over its right side.
    await page.setViewportSize({ width: 1440, height: 900 });
    await pickTool(page, 'inspect-mode');
    await page.getByTestId('tool-panel').waitFor({ state: 'detached' });
    await toggleHistory(page);
    await page.getByTestId('versions').waitFor();
    [panel, box] = [await settledBox(page.getByTestId('versions')), await fab.boundingBox()];
    assert.ok(apart(box, panel), `side chat button ${JSON.stringify(box)} on History ${JSON.stringify(panel)}`);
    assert.ok(await onTop(fab), 'side chat button is covered');
    await toggleHistory(page);
    await page.getByTestId('show-chat').click();
  });
  await page.context().close();

  // 1024: the tool panel sits under the page, the title stays clickable.
  page = await newPage(1024, 768, 'light');
  await openStudio(page);
  await check('1024: Edit element panel leaves the page clickable', async () => {
    await pickTool(page, 'manual-edit-mode');
    await preview(page).locator('#title').click();
    await page.getByTestId('tool-panel').waitFor();
    await sleep(400);
    await shot(page, 'studio-edit-element-1024-light');
    const stage = await page.locator('.preview-stage').boundingBox();
    const panel = await page.getByTestId('tool-panel').boundingBox();
    const body = await page.locator('.preview-body').boundingBox();
    assert.ok(panel.y >= stage.y + stage.height - 1, `panel (top ${panel.y}) covers the page (bottom ${stage.y + stage.height})`);
    assert.ok(panel.height <= body.height * 0.45 + 1, `panel is ${Math.round((panel.height / body.height) * 100)}% high`);
    assert.ok(await onTop(page.getByTestId('preview')), 'preview frame is covered');
    // The side chat button (the chat hidden, #566) sits beside the panel,
    // not on it.
    await page.getByTestId('conversation-menu').click();
    await page.getByTestId('collapse-chat').click();
    await page.getByTestId('side-chat-fab').waitFor();
    const sheet = await settledBox(page.getByTestId('tool-panel'));
    const fab = await page.getByTestId('side-chat-fab').boundingBox();
    assert.ok(apart(fab, sheet), `side chat button ${JSON.stringify(fab)} on the sheet ${JSON.stringify(sheet)}`);
    assert.ok(await onTop(page.getByTestId('side-chat-fab')), 'side chat button is covered');
  });
  await page.context().close();

  // 600: chat over preview; the side chat opens as a sheet over the window.
  page = await newPage(600, 800, 'light');
  await openStudio(page);
  await check('600: no side chat button over the chat; its panel is a full sheet', async () => {
    // The chat shows: the side chat opens from its ⋯ (#566).
    assert.equal(await page.getByTestId('side-chat-fab').count(), 0, 'side chat button over the chat');
    await page.getByTestId('conversation-menu').click();
    await page.getByTestId('side-chat-open').click();
    const sheet = await settledBox(page.getByTestId('side-chat'));
    assert.deepEqual([sheet.x, sheet.y, sheet.width, sheet.height].map(Math.round), [0, 0, 600, 800], 'sheet over the whole window');
    assert.ok(await onTop(page.getByTestId('side-composer')), 'side composer is covered');
    assert.ok(await onTop(page.getByTestId('side-chat-close')), 'close is covered');
    await shot(page, 'studio-side-chat-600-light');
    await until(() => page.getByTestId('side-composer').evaluate((b) => b === document.activeElement), 'focus in the side composer', 3000);
    await page.keyboard.press('Escape');
    await page.getByTestId('side-chat').waitFor({ state: 'detached' });
    await until(() => page.getByTestId('conversation-menu').evaluate((b) => b === document.activeElement), 'focus back on the chat ⋯', 3000);
  });
  await page.context().close();

  // 390: onboarding and Projects stay inside; Studio switches panes.
  page = await newPage(390, 844, 'light');
  await check('390: onboarding agent cards fit the card', async () => {
    await page.goto(BASE + '/onboarding');
    await page.locator('.agent-card').first().waitFor();
    await sleep(600);
    await shot(page, 'onboarding-390-light');
    const card = await page.locator('.onboarding-card').boundingBox();
    for (const agent of await page.locator('.agent-card').all()) {
      const b = await agent.boundingBox();
      assert.ok(b.x + b.width <= card.x + card.width + 0.5, `agent card ends at ${b.x + b.width}, card at ${card.x + card.width}`);
    }
  });
  await check('390: New project is inside the window', async () => {
    await page.goto(BASE + '/projects');
    await page.locator('.project-card, .project-row').first().waitFor();
    await shot(page, 'projects-390-light');
    const b = await page.getByTestId('new-project').boundingBox();
    assert.ok(b.x >= 0 && b.x + b.width <= 390, `New project spans ${b.x}..${b.x + b.width}`);
    // The main action leads: not on a line under Import ▾.
    const imp = await page.getByTestId('import-menu').boundingBox();
    assert.ok(b.y <= imp.y + 1, `New project at y ${b.y}, below Import at y ${imp.y}`);
    // The filter chips wrap: nothing runs past the window (#568).
    const wide = await page.evaluate(() => document.documentElement.scrollWidth);
    assert.ok(wide <= 390, `Projects is ${wide} px wide`);
  });
  await check('390: Studio shows Chat, Preview and Files one at a time', async () => {
    await page.goto(projectUrl);
    await page.getByTestId('studio-switch').waitFor();
    await page.getByTestId('assistant-msg').first().waitFor();
    await shot(page, 'studio-chat-390-light');
    assert.ok(await onTop(page.getByTestId('composer')), 'composer is covered');
    assert.ok(!(await page.getByTestId('preview').isVisible()), 'preview shows with the chat');
    assert.ok(!(await page.getByTestId('collapse-chat').isVisible()), 'collapse chat shows, but the switch replaces it');
    assert.ok(!(await page.getByTestId('side-chat-fab').isVisible()), 'the side chat button shows over the chat');
    // A file opened from the chat shows the preview too.
    await page.getByTestId('turn-file-open').first().click();
    await until(async () => (await page.getByTestId('pane-preview').getAttribute('aria-checked')) === 'true', 'a file opened from the chat shows the preview');
    await preview(page).locator('#title').waitFor();
    await page.getByTestId('pane-files').click();
    await page.locator('.file', { hasText: 'index.html' }).waitFor();
    await sleep(400);
    await shot(page, 'studio-files-390-light');
    await page.locator('.file', { hasText: 'index.html' }).click();
    await until(async () => (await page.getByTestId('pane-preview').getAttribute('aria-checked')) === 'true', 'opening a file shows the preview');
    await preview(page).locator('#title').waitFor();
    await shot(page, 'studio-preview-390-light');
    assert.ok(await onTop(page.getByTestId('preview')), 'preview frame is covered');
    // The side chat: a sheet over the window from Preview, closed by ×.
    await page.getByTestId('side-chat-fab').click();
    const sheet = await settledBox(page.getByTestId('side-chat'));
    assert.deepEqual([sheet.x, sheet.y, sheet.width, sheet.height].map(Math.round), [0, 0, 390, 844], 'sheet over the whole window');
    // The sheet keeps the focus: Tab and Shift+Tab go round inside it, and
    // what is under it is inert.
    const inSheet = () => page.evaluate(() => !!document.activeElement?.closest('[data-testid="side-chat"]'));
    await until(inSheet, 'focus in the sheet on open', 3000);
    for (const key of ['Tab', 'Tab', 'Tab', 'Tab', 'Tab', 'Shift+Tab', 'Shift+Tab', 'Shift+Tab', 'Shift+Tab', 'Shift+Tab']) {
      await page.keyboard.press(key);
      assert.ok(await inSheet(), `${key} took the focus out of the sheet to ${await page.evaluate(() => document.activeElement?.outerHTML.slice(0, 80))}`);
    }
    // Empty, Send is off: the composer is the last control, × the first.
    await page.getByTestId('side-composer').focus();
    await page.keyboard.press('Tab');
    assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'side-chat-close', 'Tab after the last control goes round to ×');
    await page.keyboard.press('Shift+Tab');
    assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'side-composer', 'Shift+Tab before the first control goes round to the composer');
    const under = ['studio-switch', 'preview-pane', 'side-chat-fab'];
    for (const id of under) assert.ok(await page.getByTestId(id).evaluate((e) => !!e.closest('[inert]')), `${id} under the sheet is not inert`);
    await page.getByTestId('side-chat-close').click();
    await page.getByTestId('side-chat').waitFor({ state: 'detached' });
    assert.equal(await page.locator('[inert]').count(), 0, 'inert left after the sheet closed');
    await until(() => page.getByTestId('side-chat-fab').evaluate((b) => b === document.activeElement), 'focus back on the button', 3000);
    await preview(page).locator('#title').waitFor();
    // The switch is one Tab stop; the arrows move and pick (WAI-ARIA radio group).
    assert.deepEqual(
      await page.locator('[data-testid="studio-switch"] [role=radio]').evaluateAll((els) => els.map((e) => e.tabIndex)),
      [-1, 0, -1],
    );
    await page.getByTestId('pane-preview').focus();
    await page.keyboard.press('ArrowRight');
    await until(async () => (await page.getByTestId('pane-files').getAttribute('aria-checked')) === 'true', 'ArrowRight picks Files');
    assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'pane-files');
    await page.keyboard.press('ArrowLeft');
    await until(async () => (await page.getByTestId('pane-preview').getAttribute('aria-checked')) === 'true', 'ArrowLeft picks Preview');
  });
  await page.context().close();

  // The card select box (lib_ui::CardCheck): hidden until its card is
  // hovered or holds focus, shown on every card once one is picked; the
  // mouse and the keyboard pick as before; a 24 px target round a 20 px box.
  page = await newPage(1440, 900, 'light');
  await check('card select box', async () => {
    await page.goto(BASE + '/media');
    const cards = page.getByTestId('media-card');
    await until(async () => (await cards.count()) === 2, 'two media cards');
    const box = (i) => cards.nth(i).getByTestId('media-select');
    // Opacity once the fade is over.
    const shown = (i) => cards.nth(i).locator('.card-check').evaluate((el) => getComputedStyle(el).opacity);
    const rest = async () => {
      await page.mouse.move(1, 1);
      await page.evaluate(() => document.activeElement?.blur());
    };
    await rest();
    await until(async () => (await shown(0)) === '0' && (await shown(1)) === '0', 'boxes hidden with no hover and nothing picked');
    assert.equal(await page.getByTestId('media-selection').count(), 0);
    const target = await cards.nth(0).locator('.card-check').boundingBox();
    const drawn = await box(0).boundingBox();
    assert.deepEqual([target.width, target.height, drawn.width, drawn.height], [24, 24, 20, 20], 'target 24 px, box 20 px');
    await cards.nth(0).hover();
    await until(async () => (await shown(0)) === '1', 'box shown on hover');
    assert.equal(await shown(1), '0', 'hovering one card shows the box of another');
    // Keyboard: Tab from the thumbnail reaches the hidden box, which shows
    // with a focus ring; Space picks.
    await rest();
    await cards.nth(0).locator('.media-thumb').focus();
    await page.keyboard.press('Tab');
    assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'media-select', 'Tab reaches the box');
    await until(async () => (await shown(0)) === '1', 'box shown on focus');
    assert.notEqual(await box(0).evaluate((el) => getComputedStyle(el).outlineStyle), 'none', 'focus ring');
    await page.keyboard.press('Space');
    await page.getByTestId('media-selection').getByText('1 selected').waitFor();
    assert.ok(await box(0).isChecked());
    // Picking: every box shows, with no hover and no focus.
    await rest();
    await until(async () => (await shown(0)) === '1' && (await shown(1)) === '1', 'every box shown while one is picked');
    await shot(page, 'card-check-media-picking');
    // Mouse: a click picks the other, and unpicks both.
    await box(1).click();
    await page.getByTestId('media-selection').getByText('2 selected').waitFor();
    await box(1).click();
    await box(0).click();
    await page.getByTestId('media-selection').waitFor({ state: 'detached' });
    await rest();
    await until(async () => (await shown(0)) === '0' && (await shown(1)) === '0', 'boxes hidden again once nothing is picked');
    // Projects: the boxes come with select mode, so they all show.
    await page.goto(BASE + '/projects');
    // Select mode starts from a card's ⋯ ▸ Select…, that card picked.
    await page.getByTestId('project-card-menu').first().click();
    await page.getByTestId('project-select-item').first().click();
    const projectBox = page.getByTestId('project-select').first();
    await projectBox.waitFor();
    await rest();
    await until(async () => (await page.locator('[data-testid="project-card"] .card-check').first().evaluate((el) => getComputedStyle(el).opacity)) === '1', 'project boxes shown in select mode');
    await page.getByTestId('selection-bar').getByText('1 selected').waitFor();
    const found = await axe(page);
    assert.deepEqual(found, [], `${found.length} critical/serious on Projects in select mode`);
  });
  await page.context().close();

  // The tooltip in WebKit, the desktop's engine.
  {
    const wk = await webkit.launch();
    try {
      const p = await newPage(1440, 900, 'light', wk);
      await openStudio(p);
      await tooltipChecks(p, 'webkit');
    } finally {
      await wk.close();
    }
  }
} catch (e) {
  failures.push(e.message.split('\n')[0]);
  if (!REPORT) throw e;
} finally {
  if (SHOTS) writeFileSync(join(SHOTS, 'a11y.json'), JSON.stringify({ failures, ...report }, null, 2));
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
log(failures.length ? `${failures.length} failed` : 'all passed');
if (failures.length && !REPORT) process.exitCode = 1;
