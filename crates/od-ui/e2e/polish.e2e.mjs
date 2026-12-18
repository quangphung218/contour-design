// UI e2e: the beta.7 design review fixes that need a real page to check.
// 1. A link to a Settings section opens at that section, from the quick
//    menu, from another page, as a fresh load or reload and from Home's
//    `/mcp` (a full load), and does not drop back
//    to the top while the sections above it finish loading; a link with
//    no section still opens Settings at its top.
// 2. The Settings nav marks the section in view (`aria-current`), one at
//    a time, and follows as the page scrolls. MCP servers save as they
//    change; a list that cannot be read keeps Add off until Try again.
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
  await page.getByTestId('quick-section-memory').click();
  await page.waitForURL('**/settings#settings-memory');
  await opensAt(page, 'memory', 'quick menu');
  // From the quick menu while Settings is open: only the hash changes.
  await page.getByTestId('quick-menu').click();
  await page.getByTestId('quick-section-execution').click();
  await opensAt(page, 'execution', 'quick menu on Settings');
  // MCP servers and media providers have a page of their own (one place
  // per job): the quick menu opens it, and so does an old link to their
  // Settings section, in place of the address (Back skips it).
  await page.getByTestId('quick-menu').click();
  await page.getByTestId('quick-section-mcp').click();
  await page.waitForURL('**/integrations');
  await page.getByTestId('mcp-servers').waitFor();
  await page.getByTestId('quick-menu').click();
  await page.getByTestId('quick-section-media').click();
  await page.waitForURL('**/media?tab=providers');
  await page.getByTestId('media-providers').waitFor();
  for (const [old, now, shown] of [['mcp', '/integrations', 'mcp-servers'], ['media', '/media?tab=providers', 'media-providers']]) {
    await page.goto(BASE + '/projects');
    await page.locator('h1').first().waitFor();
    await page.goto(BASE + `/settings#settings-${old}`);
    await page.waitForURL(`**${now}`);
    await page.getByTestId(shown).waitFor();
    await page.goBack();
    await page.waitForURL('**/projects');
  }
  await page.goto(BASE + '/settings');
  assert.equal(await page.getByTestId('settings-nav-mcp').getAttribute('href'), '/integrations');
  assert.equal(await page.getByTestId('settings-nav-media').getAttribute('href'), '/media?tab=providers');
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
  // Home's `/mcp` opens Integrations (`location.set_href`).
  await page.goto(BASE + '/');
  await page.getByTestId('brief').fill('/mcp');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/integrations');
  await page.getByTestId('mcp-servers').waitFor();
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
  // Settings that arrive late: the page opens short (it reads as its
  // bottom, the last section) and grows without a scroll.
  await page.goto(BASE + '/');
  await page.getByTestId('brief').waitFor();
  const slow = async (route) => {
    await sleep(1500);
    await route.continue().catch(() => {});
  };
  await page.route('**/api/**', slow);
  await page.evaluate(() => {
    const a = document.createElement('a');
    a.href = '/settings';
    document.body.append(a);
    a.click();
  });
  await page.waitForURL('**/settings');
  await page.getByTestId('settings-nav-execution').waitFor();
  await sleep(3000);
  await page.unroute('**/api/**', slow);
  assert.equal(await mainScroll(page), 0, 'late settings: still at the top');
  assert.deepEqual(await current(page), ['settings-nav-execution'], 'late settings: first section marked');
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

  log('2b. MCP servers save as they change');
  const servers = async () => (await api('/api/mcp/servers')).body.servers;
  const puts = [];
  page.on('request', (r) => { if (r.url().endsWith('/api/mcp/servers') && r.method() === 'PUT') puts.push(r.postDataJSON()); });
  // The list loads after the page shows: Add waits for it.
  await page.goto(BASE + '/integrations');
  await page.getByTestId('mcp-add').click();
  assert.equal(await page.getByTestId('mcp-save').count(), 0, 'no Save button');
  assert.equal(await page.locator('[data-testid="integrations"] h2', { hasText: /^MCP servers$/ }).count(), 0, 'no heading that repeats the tab');
  // A stdio server needs a command (the daemon refuses an empty one): it
  // waits for it, and says so, with nothing sent.
  await page.getByTestId('mcp-waiting').waitFor();
  assert.equal(puts.length, 0, 'nothing sent for a server without its command');
  await page.getByTestId('mcp-command').fill('mcp-echo');
  await page.getByTestId('mcp-command').press('Tab');
  await page.getByTestId('mcp-saved').waitFor();
  assert.equal(await page.getByTestId('mcp-error').count(), 0, 'no save error');
  assert.equal((await servers()).length, 1, 'the server saved');
  // A failed save says so and keeps what was typed.
  await page.route('**/api/mcp/servers', (route) => (route.request().method() === 'PUT' ? route.fulfill({ status: 500, contentType: 'application/json', body: '{"error":{"message":"disk full"}}' }) : route.continue()));
  await page.getByTestId('mcp-args').fill('--loud');
  await page.getByTestId('mcp-args').press('Tab');
  await page.getByTestId('mcp-error').waitFor();
  assert.equal(await page.getByTestId('mcp-args').inputValue(), '--loud', 'what was typed stays');
  assert.deepEqual((await servers())[0].args ?? [], [], 'nothing saved');
  await page.unroute('**/api/mcp/servers');
  // A save on its way does not set back a field typed in meanwhile.
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  await page.route('**/api/mcp/servers', async (route) => {
    if (route.request().method() === 'PUT') await held;
    await route.continue();
  });
  await page.getByTestId('mcp-args').fill('--loud\n-v');
  await page.getByTestId('mcp-args').press('Tab');
  // The first save, the refused one, and this one.
  await until(async () => puts.length >= 3, 'the save after the failed one is sent');
  await page.getByTestId('mcp-id').fill('echo-typed');
  release();
  await page.getByTestId('mcp-saved').waitFor();
  assert.equal(await page.getByTestId('mcp-id').inputValue(), 'echo-typed', 'the id typed during the save stays');
  await page.getByTestId('mcp-id').press('Tab');
  await page.unroute('**/api/mcp/servers');
  await until(async () => (await servers())[0]?.id === 'echo-typed', 'the id saved once left');
  assert.deepEqual((await servers())[0].args, ['--loud', '-v'], 'the args saved');
  // Remove saves too.
  await page.getByTestId('mcp-remove').click();
  await until(async () => (await servers()).length === 0, 'the removed server is gone');
  // A list that cannot be read is not an empty one: Add and the templates
  // stay off, so no save replaces the servers the user has (a save sends
  // the whole list). Try again reads it.
  const kept = { id: 'kept', transport: 'stdio', command: 'mcp-kept', enabled: true };
  assert.equal((await api('/api/mcp/servers', { method: 'PUT', body: JSON.stringify({ servers: [kept] }) })).status, 200);
  const refuseRead = (route) => (route.request().method() === 'GET'
    ? route.fulfill({ status: 500, contentType: 'application/json', body: '{"error":{"message":"busy"}}' })
    : route.fallback());
  await page.route('**/api/mcp/servers', refuseRead);
  puts.length = 0;
  await page.goto(BASE + '/integrations');
  await page.getByTestId('mcp-load-failed').getByText(/^Could not load the MCP servers: /).waitFor();
  const fetchAdd = page.locator('[data-testid="mcp-template"][data-template="fetch"]').getByTestId('mcp-template-add');
  await fetchAdd.waitFor();
  assert.equal(await page.getByTestId('mcp-add').isDisabled(), true, 'no Add over an unread list');
  assert.equal(await fetchAdd.isDisabled(), true, 'no template Add over an unread list');
  // A press that reaches the handlers all the same (the buttons turned
  // on by hand) adds nothing either.
  for (const add of [fetchAdd, page.getByTestId('mcp-add')]) {
    await add.evaluate((b) => { b.disabled = false; b.click(); });
  }
  assert.equal(await page.getByTestId('mcp-server').count(), 0, 'no row added over an unread list');
  assert.equal(await page.getByText('Added fetch.', { exact: true }).count(), 0, 'no "Added" for what was not added');
  assert.equal(puts.length, 0, 'nothing saved over an unread list');
  assert.deepEqual((await servers()).map((s) => s.id), ['kept'], 'the servers stay');
  await page.unroute('**/api/mcp/servers', refuseRead);
  await page.getByTestId('mcp-load-retry').click();
  await until(async () => (await page.getByTestId('mcp-id').inputValue()) === 'kept', 'Try again shows the list');
  assert.equal(await page.getByTestId('mcp-load-failed').count(), 0, 'the error goes once read');
  assert.equal(await fetchAdd.isDisabled(), false, 'Add once the list is read');
  // A save a click had sent would have landed before this read.
  assert.equal(puts.length, 0, 'nothing saved over the unread list');
  assert.deepEqual((await servers()).map((s) => s.id), ['kept'], 'the servers stayed');
  assert.equal((await api('/api/mcp/servers', { method: 'PUT', body: JSON.stringify({ servers: [] }) })).status, 200);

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
      // Home's recent row link too (projects exist by now, #567).
      await page.goto(BASE + '/');
      const all = page.getByTestId('recent-projects').locator('.section-head a');
      await all.waitFor();
      assert.ok((await all.boundingBox()).height >= 44, 'All projects link is a 44 px target');
      const fit = await page.evaluate(() => {
        const headRow = document.querySelector('[data-testid=recent-projects] .section-head');
        const h2 = headRow.querySelector('h2');
        const cs = getComputedStyle(h2);
        const lineHeight = parseFloat(cs.lineHeight) || parseFloat(cs.fontSize) * 1.3;
        const lines = Math.round(h2.getBoundingClientRect().height / lineHeight);
        const right = Math.max(...[...headRow.querySelectorAll('.btn')].map((b) => b.getBoundingClientRect().right));
        return { lines, right, edge: headRow.getBoundingClientRect().right };
      });
      assert.equal(fit.lines, 1, 'Continue where you left off on one line');
      assert.ok(fit.right <= fit.edge + 0.5, `All projects inside the head (${fit.right} > ${fit.edge})`);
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
