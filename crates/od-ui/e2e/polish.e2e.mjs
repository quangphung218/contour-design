// UI e2e: the beta.7 design review fixes that need a real page to check.
// 1. A link to a Settings section opens at that section, from the quick
//    menu, from another page, as a fresh load or reload and from Home's
//    `/mcp` (a full load), and does not drop back
//    to the top while the sections above it finish loading; a link with
//    no section still opens Settings at its top.
// 2. The Settings nav marks the section in view (`aria-current`), one at
//    a time, and follows as the page scrolls. MCP Save is enabled (and
//    primary) only with a change to save.
// 3. When a run ends, the chat scrolls down so the Next chips under the
//    reply show above the composer, in a short window and at 390 px. A
//    reply with a Plan shows no "Updated plan" rows.
// 4. At 390 px the Export chip under the reply opens the Export menu on
//    the Preview pane, and the preview head is one row, its edit and zoom
//    tools behind More; the rail and the head are 44 px touch targets.
// Port: OD_E2E_PORT + 14 (or OD_E2E_POLISH_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_POLISH_PORT || Number(process.env.OD_E2E_PORT || 17461) + 14);
const BASE = `http://127.0.0.1:${PORT}`;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:polish]', ...a);

async function until(fn, label, timeout = 20_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const api = async (path, opts = {}) => {
  const r = await fetch(BASE + path, {
    ...opts,
    headers: opts.body ? { 'content-type': 'application/json' } : undefined,
  });
  return { status: r.status, body: await r.json().catch(() => null) };
};

// Where an element's top sits inside `<main>`, the scroll container.
const topInMain = (page, selector) =>
  page.evaluate((sel) => {
    const main = document.getElementById('main').getBoundingClientRect();
    const el = document.querySelector(sel);
    return el ? el.getBoundingClientRect().top - main.top : null;
  }, selector);
const mainScroll = (page) => page.evaluate(() => document.getElementById('main').scrollTop);
const current = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll('.settings-nav-link[aria-current]')].map((a) => a.dataset.testid),
  );

// The section `id` sits near the top of `<main>`.
async function opensAt(page, id, label) {
  await until(async () => {
    const top = await topInMain(page, `#settings-${id}`);
    return top !== null && top >= -2 && top < 120;
  }, `${label}: #settings-${id} at the top`);
  // Still there once the sections above it have loaded.
  await sleep(1500);
  const top = await topInMain(page, `#settings-${id}`);
  assert.ok(top >= -2 && top < 120, `${label}: #settings-${id} stays at the top (${top}px)`);
}

const scratch = mkdtempSync(join(tmpdir(), 'od-e2e-polish-'));
const data = join(scratch, 'data');
const home = join(scratch, 'home');
mkdirSync(home, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, HOME: home, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;

try {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${BASE}/api/health`)).ok) break;
    } catch {}
    await sleep(100);
  }
  await api('/api/app-config', { method: 'PUT', body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude' }) });
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol);
    return local ? route.continue() : route.abort();
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));

  log('1. links to a Settings section');
  // From the quick menu, on Home.
  await page.goto(BASE + '/');
  await page.getByTestId('brief').waitFor();
  await page.getByTestId('quick-menu').click();
  await page.getByTestId('quick-section-mcp').click();
  await page.waitForURL('**/settings#settings-mcp');
  await opensAt(page, 'mcp', 'quick menu');
  // From the quick menu while Settings is open: only the hash changes.
  await page.getByTestId('quick-menu').click();
  await page.getByTestId('quick-section-memory').click();
  await opensAt(page, 'memory', 'quick menu on Settings');
  // A link from another page, through the router.
  await page.goto(BASE + '/projects');
  await page.locator('h1').first().waitFor();
  await page.evaluate(() => {
    const a = document.createElement('a');
    a.href = '/settings#settings-about';
    document.body.append(a);
    a.click();
  });
  await page.waitForURL('**/settings#settings-about');
  await opensAt(page, 'about', 'in-app link');
  // A fresh load: from another path, so the browser loads the page anew
  // (from /settings#… a goto that only changes the hash stays in the page).
  await page.goto(BASE + '/projects');
  await page.locator('h1').first().waitFor();
  await page.goto(BASE + '/settings#settings-notifications');
  await opensAt(page, 'notifications', 'fresh load');
  await page.reload();
  await opensAt(page, 'notifications', 'reload');
  // Home's `/mcp` loads Settings anew (`location.set_href`).
  await page.goto(BASE + '/');
  await page.getByTestId('brief').fill('/mcp');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/settings#settings-mcp');
  await opensAt(page, 'mcp', 'Home /mcp');
  // No section: Settings opens at its top, not where the last page was.
  await page.goto(BASE + '/');
  await page.getByTestId('brief').waitFor();
  await page.evaluate(() => {
    const a = document.createElement('a');
    a.href = '/settings';
    document.body.append(a);
    a.click();
  });
  await page.waitForURL('**/settings');
  await page.getByTestId('settings-nav-execution').waitFor();
  await sleep(800);
  assert.equal(await mainScroll(page), 0, 'plain /settings opens at the top');

  log('2. the nav marks the section in view');
  assert.deepEqual(await current(page), ['settings-nav-execution'], 'first section marked at the top');
  assert.equal(await page.getByTestId('settings-nav-execution').getAttribute('aria-current'), 'location');
  await page.getByTestId('settings-nav-memory').click();
  await opensAt(page, 'memory', 'nav link');
  await until(async () => (await current(page)).join() === 'settings-nav-memory', 'memory marked after its link');
  // Scrolling by hand moves the mark.
  await page.evaluate(() => {
    const main = document.getElementById('main');
    const el = document.getElementById('settings-appearance');
    main.scrollBy(0, el.getBoundingClientRect().top - main.getBoundingClientRect().top);
  });
  await until(async () => (await current(page)).join() === 'settings-nav-appearance', 'appearance marked after scrolling');
  // The bottom of the page marks the last section.
  await page.evaluate(() => {
    const main = document.getElementById('main');
    main.scrollTop = main.scrollHeight;
  });
  await until(async () => (await current(page)).join() === 'settings-nav-about', 'about marked at the bottom');

  log('2b. MCP Save only with a change');
  // The list loads after the page shows: an Add before it lands is undone.
  const listed = page.waitForResponse((r) => r.url().endsWith('/api/mcp/servers') && r.request().method() === 'GET');
  await page.goto(BASE + '/integrations');
  const save = page.getByTestId('mcp-save');
  await save.waitFor();
  await listed;
  assert.equal(await save.isDisabled(), true, 'Save disabled with nothing to save');
  assert.equal(await save.evaluate((b) => b.classList.contains('primary')), false, 'Save not primary');
  await page.getByTestId('mcp-add').click();
  await until(async () => !(await save.isDisabled()), 'Save enabled after Add');
  assert.equal(await save.evaluate((b) => b.classList.contains('primary')), true, 'Save primary after Add');
  // A stdio server needs a command: the daemon refuses an empty one (400)
  // and Save stays on. Save is also off while the request is in flight, so
  // "off" alone does not prove the save landed: wait for "Saved".
  await page.getByTestId('mcp-command').fill('mcp-echo');
  await page.getByTestId('mcp-command').press('Tab');
  await save.click();
  await page.locator('.row.end > .ok-text').waitFor();
  assert.equal(await page.getByTestId('mcp-error').count(), 0, 'no save error');
  assert.equal(await save.isDisabled(), true, 'Save disabled again once saved');
  assert.equal(await save.evaluate((b) => b.classList.contains('primary')), false, 'Save not primary once saved');
  assert.equal((await api('/api/mcp/servers')).body.servers.length, 1, 'the server saved');

  log('3. the chat shows the Next chips when a run ends');
  // OD_E2E_CPU_THROTTLE=4 slows the page's CPU 4× (Chromium), as a loaded
  // CI runner does: frames come late, so output can land between the box
  // growing at a run's end and its clamp's scroll event (the CI flake).
  const throttle = Number(process.env.OD_E2E_CPU_THROTTLE || 1);
  const cdp = throttle > 1 ? await context.newCDPSession(page) : null;
  await cdp?.send('Emulation.setCPUThrottlingRate', { rate: throttle });
  for (const [width, height] of [[1440, 640], [390, 844]]) {
    await page.setViewportSize({ width, height });
    const r = await api('/api/projects', { method: 'POST', body: JSON.stringify({ name: `Scroll ${width}` }) });
    assert.equal(r.status, 200);
    await page.goto(`${BASE}/projects/${r.body.project.id}`);
    const composer = page.getByTestId('composer');
    await composer.waitFor();
    // The list's scroll events and size changes, for the failure message:
    // a flake on CI (chips out of view at 390 px) did not show locally.
    await page.evaluate(() => {
      const list = document.querySelector('[data-testid=messages]');
      const t0 = performance.now();
      window.__scrollLog = [];
      const rec = (what) => {
        window.__scrollLog.push(`${Math.round(performance.now() - t0)}ms ${what} top=${list.scrollTop} ch=${list.clientHeight} sh=${list.scrollHeight}`);
        if (window.__scrollLog.length > 40) window.__scrollLog.shift();
      };
      list.addEventListener('scroll', () => rec('scroll'), { passive: true });
      new ResizeObserver(() => rec('resize')).observe(list);
      new MutationObserver(() => rec('mutation')).observe(list, { childList: true, subtree: true });
    });
    const assistant = page.getByTestId('assistant-msg');
    // Two turns with a plan: the conversation is taller than the chat.
    for (let turn = 1; turn <= 2; turn++) {
      await composer.fill(`plan a tea shop page, turn ${turn}`);
      await composer.press('Enter');
      await until(
        async () => (await assistant.count()) === turn && (await assistant.nth(turn - 1).getAttribute('data-state')) === 'succeeded',
        `turn ${turn} end at ${width}px`,
        // A loaded machine (load 20) took over 20 s for a mock turn.
        60_000,
      );
    }
    // The plan updates show in the Plan list, not as tool rows (#6).
    assert.ok((await assistant.last().locator('.plan').count()) > 0, 'the reply has a Plan list');
    assert.equal(await assistant.last().locator('.tool-name', { hasText: 'Updated plan' }).count(), 0, 'no "Updated plan" rows');
    const steps = assistant.last().getByTestId('next-steps');
    await steps.waitFor();
    await sleep(300);
    const fit = await page.evaluate(() => {
      const list = document.querySelector('[data-testid=messages]');
      const chips = document.querySelector('[data-testid=next-steps]').getBoundingClientRect();
      const box = list.getBoundingClientRect();
      return {
        overflow: list.scrollHeight > list.clientHeight,
        chipsBottom: chips.bottom,
        listBottom: box.bottom,
        // "Jump to latest" shows when the list stopped following.
        state: {
          top: list.scrollTop,
          ch: list.clientHeight,
          sh: list.scrollHeight,
          jump: !!document.querySelector('[data-testid=jump-latest]'),
          chips: document.querySelectorAll('[data-testid=next-steps]').length,
        },
        events: window.__scrollLog,
      };
    });
    assert.ok(fit.overflow, `the chat scrolls at ${width}px`);
    assert.ok(
      fit.chipsBottom <= fit.listBottom + 1,
      `Next chips in view at ${width}px (${fit.chipsBottom} > ${fit.listBottom}) ${JSON.stringify(fit.state)}\n${fit.events.join('\n')}`,
    );
    // The CI flake, made certain: at a run's end the panel under the list
    // goes (the box grows 37 px, the browser lowers scroll_top to fit)
    // and the chips land before that clamp's scroll event. That is no
    // move up by the reader: the list still follows to the end.
    const list = page.getByTestId('messages');
    await list.evaluate(async (el) => {
      const frame = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      el.style.maxHeight = `${el.clientHeight - 37}px`;
      el.scrollTop = el.scrollHeight;
      await frame();
    });
    const after = await list.evaluate(async (el) => {
      el.style.maxHeight = '';
      void el.scrollTop; // layout now: the clamp, its scroll event to come
      const late = document.createElement('div');
      late.style.height = '260px';
      el.querySelector('[data-testid=next-steps]').after(late);
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      const gap = el.scrollHeight - el.scrollTop - el.clientHeight;
      late.remove();
      return { gap, jump: !!document.querySelector('[data-testid=jump-latest]') };
    });
    assert.ok(after.gap <= 1, `the list follows output after it grew at ${width}px ${JSON.stringify(after)}`);
    if (width === 390) {
      log('4. 390 px: Export from the chat, a one-row preview head');
      // The small actions under the turn are full touch targets too.
      const heights = await steps.getByTestId('next-chips').locator('button').evaluateAll((els) => els.map((e) => [e.dataset.testid, e.getBoundingClientRect().height]));
      assert.ok(heights.length >= 2, JSON.stringify(heights));
      for (const [id, h] of heights) assert.ok(h >= 44, `${id} is ${h} px high at 390 px`);
      await steps.getByTestId('next-more').click();
      await steps.getByTestId('next-export').click();
      await page.getByTestId('export-menu').waitFor();
      await page.keyboard.press('Escape');
      await until(async () => (await page.getByTestId('export-menu').count()) === 0, 'export menu closed');
      const head = page.getByTestId('preview-toolbar');
      assert.ok((await head.boundingBox()).height < 70, 'preview head is one row');
      assert.equal(await page.getByTestId('tool-bar').isVisible(), false, 'edit tools folded');
      const more = head.getByTestId('preview-more');
      const before = await more.boundingBox();
      await more.click();
      await page.getByTestId('tool-bar').waitFor();
      const after = await more.boundingBox();
      assert.deepEqual([after.x, after.y], [before.x, before.y], 'More stays put when it opens the tools');
      // Every tool shows, none cut off past the head's right edge.
      const cut = await page.evaluate(() => {
        const edge = document.querySelector('[data-testid=preview-toolbar]').getBoundingClientRect().right;
        return [...document.querySelector('[data-testid=tool-bar]').children]
          .map((e) => ({ e, r: e.getBoundingClientRect() }))
          .filter(({ r }) => r.width > 0 && r.right > edge + 0.5)
          .map(({ e, r }) => `${e.getAttribute('aria-label') || e.dataset.testid || e.className} ${Math.round(r.right)} > ${Math.round(edge)}`);
      });
      assert.deepEqual(cut, [], 'tools past the right edge');
      assert.equal(await head.getByTestId('preview-more').getAttribute('aria-expanded'), 'true');
      // Every control in the rail and the preview head is a 44 px target.
      const small = await page.evaluate(() =>
        [...document.querySelectorAll('.sidebar :is(a, button), [data-testid=preview-toolbar] :is(button, .seg)')]
          .map((e) => ({ e, b: e.getBoundingClientRect() }))
          .filter(({ b }) => b.width > 0 && (b.width < 44 || b.height < 44))
          .map(({ e, b }) => `${e.getAttribute('aria-label') || e.textContent.trim()} ${Math.round(b.width)}×${Math.round(b.height)}`),
      );
      assert.deepEqual(small, [], 'touch targets under 44 px');
      // Home's gallery links too. Projects exist by now, so Home opens on
      // Designs: the gallery is one tab over.
      await page.goto(BASE + '/');
      await page.getByTestId('home-tab-templates').click();
      const all = page.getByTestId('home-all-templates');
      await all.waitFor();
      assert.ok((await all.boundingBox()).height >= 44, 'All templates link is a 44 px target');
      const fit = await page.evaluate(() => {
        const headRow = document.querySelector('[data-testid=home-all-templates]').closest('.section-head');
        const h2 = headRow.querySelector('h2');
        const cs = getComputedStyle(h2);
        const lineHeight = parseFloat(cs.lineHeight) || parseFloat(cs.fontSize) * 1.3;
        const lines = Math.round(h2.getBoundingClientRect().height / lineHeight);
        const right = Math.max(...[...headRow.querySelectorAll('.btn')].map((b) => b.getBoundingClientRect().right));
        return { lines, right, edge: headRow.getBoundingClientRect().right };
      });
      assert.equal(fit.lines, 1, 'Start from a template on one line');
      assert.ok(fit.right <= fit.edge + 0.5, `gallery links inside the head (${fit.right} > ${fit.edge})`);
    }
  }

  assert.deepEqual(pageErrors, [], 'no page errors');
  log('ok');
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(scratch, { recursive: true, force: true });
}
