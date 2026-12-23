// UI e2e, Home's output types and template cards (#665):
// 1. Eight types: four tabs in the row, four in the menu, where Image,
//    Video and Audio say they need an API key until a provider has one.
//    Each makes the project it made before.
// 2. Cards: 12 for a user with no project, 4 otherwise (4 too when the
//    projects cannot be read). They follow the type; a card shows a
//    skeleton while its page loads and a sign when it has none; the
//    keyboard picks one and puts it back.
// 3. The sample brief goes with its template, whatever takes the template
//    away (a card, "Start from", ⌘K, another type, Create plugin), and both
//    are there again after Home was left. A brief typed stays, and so does
//    one pasted with no template picked, though it is a template's sample.
//    Enter after a card creates its project.
// 4. The types Home no longer has: ⌘K finds their templates by name, from
//    any page and on Home, and `/?template=<old key>` opens one. A project
//    of a Document, Wireframe or WebGL template is still of that type;
//    HyperFrames runs as Motion.
// 5. At 1360x860 the recent row is in the first view for every type; there
//    and at 900x600, in English and Vietnamese, no name is cut.
// Port: OD_E2E_PORT + 32 (or OD_E2E_HOME_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_HOME_PORT || Number(process.env.OD_E2E_PORT || 17461) + 32);
const BASE = `http://127.0.0.1:${PORT}`;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:home]', ...a);

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  let last;
  while (Date.now() - start < timeout) {
    last = await fn().catch((e) => String(e));
    if (last === true) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label} (last: ${JSON.stringify(last)})`);
}

const api = async (method, path, body) => {
  const r = await fetch(BASE + path, {
    method,
    headers: body ? { 'content-type': 'application/json' } : undefined,
    body: body && JSON.stringify(body),
  });
  assert.ok(r.ok, `${method} ${path}: ${r.status}`);
  return r.json();
};

const scratch = mkdtempSync(join(tmpdir(), 'od-e2e-home-'));
mkdirSync(join(scratch, 'home'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: join(scratch, 'data'), HOME: join(scratch, 'home'), PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon healthy');
  await api('PUT', '/api/app-config', { onboardingCompleted: true, agentId: 'claude', locale: 'en' });
  const { designTemplates } = await api('GET', '/api/design-templates');
  const tpl = (id) => designTemplates.find((t) => t.id === id) ?? assert.fail(`no template ${id}`);

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1360, height: 860 } });
  const external = [];
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.fallback();
    }
    external.push(url.href);
    return route.abort();
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });

  const cards = page.getByTestId('home-template');
  const card = (id) => page.locator(`[data-testid="home-template"][data-id="${id}"]`);
  const ids = () => cards.evaluateAll((l) => l.map((c) => c.dataset.id));
  const count = (n) => until(async () => (await cards.count()) === n || (await cards.count()), `${n} cards`);
  const brief = page.getByTestId('brief');
  const chip = () => page.locator('[data-testid="chip"][aria-checked="true"]').getAttribute('data-chip');
  const template = () => page.getByTestId('template').inputValue();
  const home = async (path = '/') => { await page.goto(BASE + path); await cards.first().waitFor(); };
  const blank = async (path = '/') => {
    await page.evaluate(() => localStorage.clear());
    await home(path);
  };
  const pickType = async (key) => {
    const tab = page.locator(`[data-testid="chip"][data-chip="${key}"]`);
    if (await tab.count()) return tab.click();
    await page.getByTestId('chip-more').click();
    return page.locator(`[data-testid="chip-option"][data-chip="${key}"]`).click();
  };
  const palette = async (query) => {
    await page.keyboard.press('ControlOrMeta+k');
    await page.getByTestId('palette-input').fill(query);
  };
  /** The project Create makes, its folder and chat left out. */
  const create = async (text) => {
    if (text) await brief.fill(text);
    await page.getByTestId('brief').press('Enter');
    await page.waitForURL('**/projects/*');
    const { project } = await api('GET', `/api/projects/${new URL(page.url()).pathname.split('/').pop()}`);
    const { kind, intent, fidelity, platform, videoModel } = project.metadata;
    return { skill: project.skillId, kind, intent, fidelity, platform, videoModel };
  };

  /** One rule, named in the log. */
  const check = async (name, fn) => { await fn(); log('  ok:', name); };
  const focused = () => page.evaluate(() => document.activeElement.dataset.id ?? document.activeElement.dataset.testid);
  const sample = (id) => tpl(id).examplePrompt;
  const pressed = (id, on) => page.locator(`[data-testid="home-template"][data-id="${id}"][aria-pressed="${on}"]`).waitFor();

  log('1. Eight types; a new user sees 12 cards');
  await home();
  await count(12);
  assert.equal(await page.getByTestId('recent-projects').count(), 0);
  assert.deepEqual(await page.getByTestId('chip').evaluateAll((l) => l.map((c) => c.dataset.chip)), ['prototype', 'deck', 'mobile-app', 'motion-design']);
  await page.getByTestId('chip-more').click();
  const options = page.getByTestId('chip-option');
  assert.deepEqual(await options.evaluateAll((l) => l.map((c) => c.dataset.chip)), ['web-clone', 'image', 'video', 'audio']);
  await until(async () => (await page.getByTestId('chip-needs-key').count()) === 3, 'the types with no key say so');
  assert.equal(await options.first().getByTestId('chip-needs-key').count(), 0, 'a website clone needs no key');
  await page.keyboard.press('Escape');
  await check('the key hints line up, on the type picked too', async () => {
    for (const key of ['image', 'video', 'audio']) {
      await pickType(key);
      await page.getByTestId('chip-more').click();
      await page.locator(`[data-testid="chip-option"][data-chip="${key}"][aria-checked="true"]`).waitFor();
      const lefts = await page.getByTestId('chip-needs-key').evaluateAll((l) => l.map((e) => Math.round(e.getBoundingClientRect().left)));
      assert.equal(lefts.length, 3);
      assert.equal(new Set(lefts).size, 1, `${key} picked: hints at ${lefts}`);
      await page.keyboard.press('Escape');
    }
  });
  await blank();

  log('2. Cards: loading, no picture, the type, the keyboard');
  // Every picture comes from the template's own page.
  await until(async () => (await page.locator('[data-testid="home-template"] .cover.skeleton').count()) === 0, 'all pictures loaded');
  assert.equal(await page.locator('[data-testid="home-template"] iframe').count(), 12);
  for (const id of await ids()) {
    const name = tpl(id).displayName?.en ?? tpl(id).name;
    await page.getByRole('button', { name, exact: true }).and(card(id)).waitFor();
  }
  // A picture still on its way, then come; and a template with none.
  let release;
  const held = new Promise((r) => { release = r; });
  await page.route('**/api/design-templates/saas-landing/example*', async (route) => { await held; await route.continue(); });
  await page.route('**/api/design-templates', async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.designTemplates.find((t) => t.id === 'dashboard').hasExample = false;
    await route.fulfill({ response: res, json: body });
  });
  await home();
  await card('landing-tea-subscription').locator('.cover:not(.skeleton) iframe').waitFor();
  await card('saas-landing').locator('.cover.skeleton').waitFor();
  assert.equal((await card('saas-landing').innerText()).trim(), 'SaaS landing page', 'named while its picture loads');
  release();
  await card('saas-landing').locator('.cover:not(.skeleton) iframe').waitFor();
  assert.ok(!(await ids()).slice(0, 4).includes('dashboard'));
  await card('dashboard').locator('.cover-glyph').waitFor();
  assert.equal(await card('dashboard').locator('iframe, .skeleton').count(), 0);
  await page.unroute('**/api/design-templates/saas-landing/example*');
  await page.unroute('**/api/design-templates');
  // The templates still on their way: four empty cards, said as busy.
  let send;
  const listed = new Promise((r) => { send = r; });
  await page.route('**/api/design-templates', async (route) => { await listed; await route.continue(); });
  await page.goto(BASE + '/');
  await until(async () => (await page.getByTestId('home-template-loading').count()) === 4, 'four empty cards');
  await page.locator('.home-template-grid[aria-busy="true"]').waitFor();
  send();
  await count(12);
  await page.locator('.home-template-grid[aria-busy="false"]').waitFor();
  await page.unroute('**/api/design-templates');

  const seen = new Set();
  for (const [key, n, mode] of [['deck', 12, 'deck'], ['mobile-app', 4, 'prototype'], ['motion-design', 12, 'video'], ['image', 1, 'image'], ['video', 1, 'video'], ['audio', 1, 'audio'], ['prototype', 12, 'prototype']]) {
    await pickType(key);
    await count(n);
    const now = await ids();
    assert.ok(now.every((id) => tpl(id).mode === mode), `${key}: ${now}`);
    assert.ok(now.every((id) => !seen.has(id)), `${key} repeats a card of another type`);
    now.forEach((id) => seen.add(id));
  }
  // A website clone starts from its address.
  await pickType('web-clone');
  await until(async () => (await page.getByTestId('home-templates').count()) === 0, 'no cards for a website clone');

  await blank();
  await page.getByTestId('home-all-templates').focus();
  await page.keyboard.press('Tab');
  assert.equal(await page.evaluate(() => document.activeElement.dataset.id), 'saas-landing', 'Tab goes on to the first card');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Enter');
  await pressed('landing-tea-subscription', true);
  assert.equal(await template(), 'landing-tea-subscription');
  assert.equal(await brief.inputValue(), sample('landing-tea-subscription'));
  await check('a card picked puts the focus in the brief; put back, it keeps it', async () => {
    assert.equal(await focused(), 'brief');
    await card('landing-tea-subscription').focus();
    await page.keyboard.press('Space');
    await pressed('landing-tea-subscription', false);
    assert.equal(await focused(), 'landing-tea-subscription');
  });
  assert.equal(await template(), '');
  assert.equal(await brief.inputValue(), '', 'the sample goes with its card');
  // A film brings its own ratio; putting it back leaves the options.
  await pickType('motion-design');
  await page.getByTestId('media-aspect').selectOption('1:1');
  const film = tpl('motion-app-feature-tour');
  assert.ok(film.film.height > film.film.width, 'a 9:16 film');
  await card(film.id).click();
  assert.equal(await page.getByTestId('media-aspect').inputValue(), '9:16');
  await card(film.id).click();
  assert.equal(await page.getByTestId('media-aspect').inputValue(), '9:16');

  log('3. The sample brief goes with its template');
  await blank();
  await card('landing-tea-subscription').click();
  await page.locator('a[href="/projects"]').first().click();
  await page.waitForURL('**/projects');
  await palette('riso');
  await page.getByTestId('palette-item').filter({ hasText: 'Risograph bike co-op landing' }).click();
  await page.waitForURL(BASE + '/');
  await until(async () => (await template()) === 'landing-riso-bike-coop', 'the palette pick');
  assert.equal(await brief.inputValue(), tpl('landing-riso-bike-coop').examplePrompt, 'the brief of the template picked before stayed');
  // "Start from" too: another template, then none.
  await page.getByTestId('start-from').click();
  await page.getByTestId('template').selectOption('landing-farm-box');
  assert.equal(await brief.inputValue(), tpl('landing-farm-box').examplePrompt);
  await page.getByTestId('template').selectOption('');
  assert.equal(await brief.inputValue(), '');
  await page.keyboard.press('Escape');
  // A brief typed is never replaced.
  await brief.fill('My own tea shop');
  await card('landing-riso-bike-coop').click();
  assert.equal(await brief.inputValue(), 'My own tea shop');
  await card('landing-riso-bike-coop').click();
  assert.equal(await brief.inputValue(), 'My own tea shop');

  // The key itself, not `brief.press`: that one moves the focus there.
  await check('Enter after a click on a card creates its project', async () => {
    await blank();
    await card('landing-tea-subscription').click();
    await pressed('landing-tea-subscription', true);
    await page.keyboard.press('Enter');
    await page.waitForURL('**/projects/*', { timeout: 8000 });
    const { project } = await api('GET', `/api/projects/${new URL(page.url()).pathname.split('/').pop()}`);
    assert.equal(project.skillId, 'landing-tea-subscription');
  });
  await check('another type takes the template and its sample away', async () => {
    await blank();
    for (const key of ['deck', 'image']) {
      await pickType('prototype');
      await card('landing-tea-subscription').click();
      assert.equal(await brief.inputValue(), sample('landing-tea-subscription'));
      await pickType(key);
      assert.equal(await template(), '');
      assert.equal(await brief.inputValue(), '', `${key}: the sample stayed`);
    }
    // Typed, and a sample the user changed: kept.
    for (const text of ['My own tea shop', `${sample('landing-tea-subscription')} In green.`]) {
      await pickType('prototype');
      await card('landing-tea-subscription').click();
      await brief.fill(text);
      await pickType('deck');
      assert.equal(await template(), '');
      assert.equal(await brief.inputValue(), text);
    }
  });
  await check('Home left and opened again has the template with its sample', async () => {
    // By the router, then by a load; a type its template alone would not
    // open under (a phone wireframe), and a film with its own ratio.
    for (const [type, id] of [['mobile-app', 'wireframe-mobile-flow'], ['motion-design', 'motion-app-feature-tour']]) {
      await blank();
      await pickType(type);
      await card(id).click();
      await page.locator('a[href="/projects"]').first().click();
      await page.waitForURL('**/projects');
      for (const back of [() => page.goBack(), () => page.reload()]) {
        await back();
        await pressed(id, true);
        assert.equal(await chip(), type);
        assert.equal(await template(), id);
        assert.equal(await brief.inputValue(), sample(id));
        if (type === 'motion-design') await until(async () => (await page.getByTestId('media-aspect').inputValue()) === '9:16', 'the ratio of the film');
      }
    }
    // Put back, or sent: the next Home is blank.
    await card('motion-app-feature-tour').click();
    await page.reload();
    await cards.first().waitFor();
    assert.equal(await brief.inputValue(), '');
    assert.equal(await template(), '');
    await card('landing-tea-subscription').click();
    await create();
    await home();
    assert.equal(await brief.inputValue(), '');
    assert.equal(await template(), '');
  });
  // "Copy prompt" on the Templates page gives the very text of a sample.
  // With no template picked it is what the user pasted.
  const pasted = sample('landing-tea-subscription');
  const paste = async () => { await blank(); await brief.fill(pasted); assert.equal(await template(), ''); };
  await check('a sample pasted stays: another type', async () => {
    await paste();
    for (const key of ['deck', 'image', 'prototype']) {
      await pickType(key);
      assert.equal(await brief.inputValue(), pasted, key);
    }
  });
  await check('a sample pasted stays: Home left and opened again', async () => {
    await paste();
    await page.locator('a[href="/projects"]').first().click();
    await page.waitForURL('**/projects');
    for (const back of [() => page.goBack(), () => page.reload(), () => home('/?skill=web-clone')]) {
      await back();
      // The cards are there: the list came, and with it what looks at the brief.
      await cards.first().waitFor();
      assert.equal(await brief.inputValue(), pasted);
    }
  });
  await check('a sample pasted stays: a card', async () => {
    await paste();
    const other = await cards.evaluateAll((l) => l.map((e) => e.dataset.id).find((id) => id !== 'landing-tea-subscription'));
    await card(other).click();
    await pressed(other, true);
    assert.equal(await brief.inputValue(), pasted);
    // Nor is it the sample of the card picked now.
    await card(other).click();
    await pressed(other, false);
    assert.equal(await brief.inputValue(), pasted);
  });
  await check('a sample pasted stays: "Start from"', async () => {
    await paste();
    await page.getByTestId('template').selectOption('docs-page', { force: true });
    await until(async () => (await template()) === 'docs-page', 'the template');
    assert.equal(await brief.inputValue(), pasted);
  });
  await check('a sample pasted stays: Create plugin', async () => {
    await paste();
    await page.getByTestId('plus-menu').click();
    await page.getByTestId('action-create-plugin').click();
    await until(async () => (await brief.inputValue()) !== pasted, 'the ask of the plugin');
    assert.ok((await brief.inputValue()).startsWith(pasted.trimEnd()));
  });
  await check('a skill to use takes the template kept and its sample away', async () => {
    await blank();
    await card('landing-tea-subscription').click();
    await home('/?skill=web-clone');
    await until(async () => (await brief.inputValue()) === '', 'the sample gone');
    assert.equal(await template(), '');
  });
  await check('templates that cannot be read take nothing away', async () => {
    await blank();
    await card('landing-tea-subscription').click();
    await page.route('**/api/design-templates', (route) => route.fulfill({ status: 500, json: { error: 'no' } }));
    for (const path of ['/', '/?skill=web-clone']) {
      const read = page.waitForResponse('**/api/design-templates');
      await page.goto(BASE + path);
      await (await read).finished();
      // No list: the skeletons of the cards go.
      await brief.waitFor();
      await page.getByTestId('home-template-loading').first().waitFor({ state: 'detached' });
      assert.equal(await brief.inputValue(), pasted);
    }
    await page.unroute('**/api/design-templates');
    await home('/');
    await pressed('landing-tea-subscription', true);
    assert.equal(await brief.inputValue(), pasted);
  });
  await check('Create before the templates came waits for them', async () => {
    await blank('/?template=docs-page');
    await until(async () => (await template()) === 'docs-page', 'the link');
    let come;
    const late = new Promise((r) => { come = r; });
    await page.route('**/api/design-templates', async (route) => { await late; await route.continue(); });
    await page.reload();
    await brief.waitFor();
    await brief.press('Enter');
    assert.equal(await page.getByTestId('create').isDisabled(), true);
    come();
    await until(async () => (await template()) === 'docs-page', 'the template is there again');
    await page.unroute('**/api/design-templates');
    const { kind, intent, skill } = await create();
    assert.deepEqual({ kind, intent, skill }, { kind: 'other', intent: 'document', skill: 'docs-page' });
  });
  await check('Create plugin takes the template and its sample away', async () => {
    await blank();
    await card('landing-tea-subscription').click();
    await page.getByTestId('plus-menu').click();
    await page.getByTestId('action-create-plugin').click();
    await until(async () => (await template()) === '', 'no template');
    assert.ok(!(await brief.inputValue()).includes(sample('landing-tea-subscription').trim()), 'the sample stayed');
    assert.notEqual(await brief.inputValue(), '');
    // Typed: the brief stays, the template goes all the same.
    await blank();
    await card('landing-tea-subscription').click();
    await brief.fill('My tea plugin');
    await page.getByTestId('plus-menu').click();
    await page.getByTestId('action-create-plugin').click();
    await until(async () => (await template()) === '', 'no template with a brief typed');
    assert.ok((await brief.inputValue()).startsWith('My tea plugin\n'));
  });

  log('4. The removed types: the palette, old links, the project made');
  const wireframe = { kind: 'prototype', intent: 'wireframe', fidelity: 'wireframe' };
  const document = { kind: 'other', intent: 'document' };
  const webgl = { kind: 'prototype', intent: 'webgl-experience' };
  const motion = { kind: 'video', intent: 'motion-design', videoModel: 'hyperframes-html' };
  const plain = (m) => Object.fromEntries(Object.entries(m).filter(([, v]) => v !== undefined && v !== null));
  for (const [query, type, want] of [
    ['wireframe', 'prototype', wireframe], ['document', 'prototype', document],
    ['webgl', 'prototype', webgl], ['hyperframes', 'motion-design', motion],
  ]) {
    // On Home: nothing mounts again, the pick still applies. Twice, as the
    // same address again would change nothing.
    await blank();
    for (let i = 0; i < 2; i++) {
      await palette(query);
      // Projects of that name come first.
      const items = page.getByTestId('palette-item').filter({ has: page.locator('.palette-group:text-is("Templates")') });
      await items.first().waitFor();
      await items.first().click();
      await until(async () => (await template()) !== '', `${query}: picked from the palette`);
      assert.equal(await chip(), type, query);
      await until(async () => new URL(page.url()).search === '', 'the address is plain again');
      if (i === 0) { await pickType('deck'); assert.equal(await template(), ''); }
    }
    const { skill, ...made } = plain(await create('A tea shop'));
    assert.deepEqual(made, want, `${query}: ${skill}`);
  }
  for (const [old, id, want] of [
    ['wireframe', 'wireframe-sketch', wireframe], ['document', 'docs-page', document],
    ['webgl-experience', 'webgl-experience', webgl], ['hyperframes', 'hyperframes', motion],
  ]) {
    await blank(`/?template=${old}`);
    await until(async () => (await template()) === id, `?template=${old}`);
    assert.deepEqual(plain(await create('A tea shop')), { skill: id, ...want }, old);
  }
  // From a card, and each type with no template, as before #665.
  await blank();
  await pickType('mobile-app');
  await card('wireframe-mobile-flow').click();
  assert.deepEqual(plain(await create('A tea app')), { skill: 'wireframe-mobile-flow', platform: 'mobile', ...wireframe });
  for (const [key, want] of [
    ['prototype', { kind: 'prototype' }],
    ['deck', { kind: 'deck' }],
    ['mobile-app', { skill: 'mobile-app', kind: 'prototype', intent: 'mobile-app', platform: 'mobile' }],
    ['motion-design', { skill: 'motion-design', ...motion }],
    ['web-clone', { skill: 'web-clone', kind: 'prototype', intent: 'web-clone', fidelity: 'high-fidelity' }],
    ['image', { skill: 'imagegen', kind: 'image' }],
    ['video', { kind: 'video' }],
    ['audio', { skill: 'speech', kind: 'audio' }],
  ]) {
    await blank();
    await pickType(key);
    const { videoModel, ...made } = plain(await create('A tea shop'));
    assert.deepEqual(key === 'motion-design' ? { videoModel, ...made } : made, want, key);
  }

  log('5. With projects: 4 cards, and the recent row in the first view');
  await blank();
  await page.getByTestId('recent-projects').waitFor();
  await count(4);
  // Not read: nothing says the user is new.
  await page.route('**/api/projects', (route) => route.fulfill({ status: 500, body: '{}' }));
  await home();
  await page.waitForLoadState('networkidle');
  await count(4);
  await page.unroute('**/api/projects');
  const cut = () => page.evaluate(() => [...document.querySelectorAll('.home-templates h2, .home-templates .btn, .home-template-grid .template-name, .kind-tab, .home-sub')]
    .filter((e) => e.scrollWidth > e.clientWidth + 1 || e.scrollHeight > e.clientHeight + 1 || e.getBoundingClientRect().right > innerWidth)
    .map((e) => e.textContent));
  for (const locale of ['en', 'vi']) {
    await api('PUT', '/api/app-config', { locale });
    for (const colorScheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme });
      for (const [width, height] of [[1360, 860], [900, 600]]) {
        await page.setViewportSize({ width, height });
        await blank();
        await page.getByText(locale === 'vi' ? 'Bắt đầu từ template' : 'Start from a template', { exact: true }).waitFor();
        await page.getByTestId('recent-projects').waitFor();
        for (const key of ['prototype', 'deck', 'mobile-app', 'motion-design', 'image', 'video', 'audio', 'web-clone']) {
          await pickType(key);
          await until(async () => (await chip()) === key, key);
          const where = `${locale} ${colorScheme} ${width}x${height} ${key}`;
          assert.deepEqual(await cut(), [], `${where}: text cut`);
          assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false, where);
          if (height === 860) {
            const bottom = await page.locator('[data-testid="recent-projects"] .project-card').first().evaluate((e) => e.getBoundingClientRect().bottom);
            // 8 px: the frame round the page.
            assert.ok(bottom <= height - 8, `${where}: the recent row ends at ${bottom}`);
          }
        }
      }
    }
  }

  assert.deepEqual(pageErrors, [], 'no page errors');
  assert.deepEqual(external, [], 'no request left loopback');
  log('ok');
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(scratch, { recursive: true, force: true });
}
