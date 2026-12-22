// UI e2e, track B2-manage: onboarding with the agent test and BYOK; the
// Projects page (a status chip on every card, brief covers, filter chips
// with counts, sort with "Last opened", grid and list views, search over
// projects and conversations, multi-select delete from ⋯ ▸ Select…, Import
// ▾, new-project panel, Claude Design ZIP import, project instructions); Settings (agent test, advanced env, API provider with
// test and model list, global rules, memory, notifications, project
// locations, media providers, about with diagnostics and reset
// onboarding); Automations (template, new project each run, weekly preset
// with time zone, edit, run now, history, delete); Integrations (MCP
// forwarding note, catalog, install snippets and Cursor install, use
// everywhere); message center; the full rail; Home's recent filter. Then
// light and dark screenshots of the new screens.
//
// The BYOK provider is a fake on loopback; HOME is a temp folder so the
// install writes nowhere real. Every request leaving loopback is blocked
// and fails the test. Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, readFileSync, existsSync, realpathSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_MANAGE_PORT || Number(process.env.OD_E2E_PORT || 17461) + 3);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/manage/', import.meta.url).pathname;
const SHOTS = process.env.OD_SHOTS_OUT || join(OUT, 'shots');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:manage]', ...a);

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(40);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const api = async (path, opts = {}) => {
  const r = await fetch(BASE + path, {
    ...opts,
    headers: opts.body ? { 'content-type': 'application/json', ...(opts.headers || {}) } : opts.headers,
  });
  const text = await r.text();
  try {
    return { status: r.status, body: JSON.parse(text) };
  } catch {
    return { status: r.status, body: text };
  }
};
const post = (path, body) => api(path, { method: 'POST', body: JSON.stringify(body) });

// A stored (uncompressed) zip, enough for the importer.
const crcTable = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
const crc32 = (buf) => {
  let c = 0xffffffff;
  for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
};
function zip(files) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const [name, text] of Object.entries(files)) {
    const data = Buffer.from(text);
    const nameBuf = Buffer.from(name);
    const crc = crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18); local.writeUInt32LE(data.length, 22); local.writeUInt16LE(nameBuf.length, 26);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0); central.writeUInt16LE(20, 4); central.writeUInt16LE(20, 6);
    central.writeUInt32LE(crc, 16); central.writeUInt32LE(data.length, 20); central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBuf.length, 28); central.writeUInt32LE(offset, 42);
    locals.push(local, nameBuf, data);
    centrals.push(central, nameBuf);
    offset += 30 + nameBuf.length + data.length;
  }
  const cd = Buffer.concat(centrals);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(Object.keys(files).length, 8);
  end.writeUInt16LE(Object.keys(files).length, 10); end.writeUInt32LE(cd.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, cd, end]);
}

// Fake OpenAI-compatible provider on loopback; Azure deployments too
// (key in `api-key`).
const providerSeen = [];
const provider = createServer((req, res) => {
  let body = '';
  req.on('data', (c) => (body += c));
  req.on('end', () => {
    providerSeen.push(`${req.method} ${req.url} ${req.headers.authorization || ''}${req.headers['api-key'] ? `api-key ${req.headers['api-key']}` : ''}`);
    const ok = req.headers.authorization === 'Bearer sk-e2e-good' || req.headers['api-key'] === 'az-e2e-good';
    res.setHeader('content-type', 'application/json');
    if (!ok) {
      res.statusCode = 401;
      return res.end(JSON.stringify({ error: { message: 'bad key' } }));
    }
    if (req.url.endsWith('/models')) return res.end(JSON.stringify({ data: [{ id: 'fake-small' }, { id: 'fake-large' }] }));
    res.end(JSON.stringify({ choices: [{ message: { content: 'ok' } }] }));
  });
});
await new Promise((r) => provider.listen(0, '127.0.0.1', r));
const PROVIDER = `http://127.0.0.1:${provider.address().port}/v1`;

const data = mkdtempSync(join(tmpdir(), 'od-e2e-manage-'));
const home = mkdtempSync(join(tmpdir(), 'od-e2e-home-'));
const locationDir = realpathSync(mkdtempSync(join(tmpdir(), 'odlocation-')));
mkdirSync(OUT, { recursive: true });
mkdirSync(SHOTS, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  // Deletes go to the Trash (#449): here a folder, never the user's Trash.
  env: { ...process.env, OD_DATA_DIR: data, OD_TRASH_DIR: join(home, 'trash'), HOME: home, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const results = {};

try {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${BASE}/api/health`)).ok) break;
    } catch {}
    await sleep(100);
  }
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: BASE });
  const external = [];
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.continue();
    }
    external.push(url.href);
    return route.abort();
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 500));
  });

  // 1. Onboarding: the picked agent is tested; Continue waits for it. The
  // API key tab tests and lists models of the fake provider.
  await page.goto(BASE + '/');
  await page.waitForURL('**/onboarding');
  await page.locator('[data-agent="claude"].active').waitFor();
  await page.locator('[data-testid="onboarding-test"] [data-ok="true"]').waitFor({ timeout: 20_000 });
  assert.match(await page.getByTestId('onboarding-test').textContent(), /Claude Code is ready/);
  await page.getByTestId('onboarding-byok').click();
  assert.equal(await page.getByTestId('onboarding-continue').isDisabled(), true, 'BYOK continue waits for a saved provider');
  // Azure OpenAI: the resource endpoint, a deployment and its api-version.
  await page.getByTestId('byok-preset').selectOption('azure');
  assert.equal(await page.getByTestId('byok-base-url').inputValue(), '');
  await page.getByTestId('byok-base-url').fill(PROVIDER.replace(/\/v1$/, ''));
  await page.getByTestId('byok-key').fill('az-e2e-good');
  await page.getByTestId('byok-model').fill('design');
  await page.getByTestId('byok-api-version').fill('2025-01-01-preview');
  await page.getByTestId('byok-test').click();
  await page.getByTestId('byok-test-result').getByText(/^Connected\.$/).waitFor();
  assert.equal(providerSeen.at(-1), 'POST /openai/deployments/design/chat/completions?api-version=2025-01-01-preview api-key az-e2e-good');
  // Saved with its version; an emptied field clears it on the next save.
  await page.getByTestId('byok-save').click();
  await until(async () => (await api('/api/app-config')).body.byok?.apiVersion === '2025-01-01-preview', 'azure version saved');
  await page.getByTestId('byok-api-version').fill('');
  await page.getByTestId('byok-save').click();
  await until(async () => (await api('/api/app-config')).body.byok?.apiVersion == null, 'azure version cleared');
  assert.equal((await api('/api/app-config')).body.byok.protocol, 'azure');
  // No endpoint, nothing to save (and the daemon refuses it too).
  await page.getByTestId('byok-base-url').fill('');
  assert.equal(await page.getByTestId('byok-save').isDisabled(), true);
  const noBase = await api('/api/app-config', { method: 'PUT', body: JSON.stringify({ byok: { protocol: 'azure', apiKey: 'k', baseUrl: null } }) });
  assert.equal(noBase.status, 400);
  await api('/api/app-config', { method: 'PUT', body: JSON.stringify({ byok: null, agentId: 'claude' }) });
  results.byokAzure = 'ok';
  await page.getByTestId('byok-preset').selectOption('openai');
  assert.equal(await page.getByTestId('byok-api-version').count(), 0);
  await page.getByTestId('byok-key').fill('');
  await page.getByTestId('byok-base-url').fill(PROVIDER);
  await page.getByTestId('byok-key').fill(' sk-e2e-bad\n');
  await page.getByText('Removed spaces and hidden characters').waitFor();
  await page.getByTestId('byok-test').click();
  await page.getByTestId('byok-test-result').getByText('Authentication failed').waitFor();
  await page.getByTestId('byok-key').fill('sk-e2e-good');
  await page.getByTestId('byok-test').click();
  await page.getByTestId('byok-test-result').getByText(/^Connected\.$/).waitFor();
  await page.getByTestId('byok-fetch-models').click();
  await page.getByTestId('byok-models-state').getByText('Fetched 2 models.').waitFor();
  await page.getByTestId('onboarding-local').click();
  await page.getByTestId('onboarding-continue').click();
  await page.waitForURL(BASE + '/');
  let cfg = (await api('/api/app-config')).body;
  assert.equal(cfg.agentId, 'claude');
  assert.equal(cfg.onboardingCompleted, true);
  results.onboarding = 'ok';

  // Fixtures: a prototype that asks a question form, a deck, a plain one.
  const mk = async (name, metadata) => (await post('/api/projects', { name, metadata })).body;
  const tea = await mk('Tea shop', { kind: 'prototype' });
  const deck = await mk('Pitch deck', { kind: 'deck' });
  const bakery = await mk('Bakery', { kind: 'prototype' });
  const run = (await post('/api/runs', { agentId: 'claude', projectId: tea.project.id, conversationId: tea.conversationId, message: 'Matcha landing, form please' })).body;
  await until(async () => (await api(`/api/runs/${run.runId}`)).body.run.status !== 'running', 'fixture run');
  await until(async () => (await api('/api/project-status')).body.statuses[tea.project.id].value === 'awaiting_input', 'awaiting input');

  // 2. Projects: status badge, tag, filter, sort, views, search.
  await page.goto(BASE + '/projects');
  const teaCard = page.locator(`[data-testid="project-card"][data-project="${tea.project.id}"]`);
  await teaCard.locator('[data-testid="project-status"][data-status="awaiting_input"]').waitFor();
  assert.equal(await teaCard.getByTestId('project-status').textContent(), 'Needs you');
  assert.equal(await page.locator(`[data-project="${deck.project.id}"] [data-testid="project-tag"]`).textContent(), 'Slide');
  await page.getByTestId('filter-slide').click();
  await until(async () => (await page.getByTestId('project-card').count()) === 1, 'type filter');
  await page.getByTestId('filter-all').click();
  await page.getByTestId('project-sort').selectOption('name-asc');
  await until(async () => (await page.getByTestId('project-card').first().getAttribute('data-project')) === bakery.project.id, 'sort by name');
  await page.screenshot({ path: OUT + 'projects-grid.png' });
  await page.getByTestId('view-list').click();
  await page.getByTestId('project-list').waitFor();
  await page.screenshot({ path: OUT + 'projects-list.png' });
  await page.reload();
  await page.getByTestId('project-list').waitFor();
  assert.equal(await page.getByTestId('view-list').getAttribute('aria-pressed'), 'true', 'view is remembered');
  // The board view was removed in beta.87: a browser that saved it opens
  // the grid, with no board button.
  await page.evaluate(() => localStorage.setItem('od.projects.view', 'board'));
  await page.reload();
  await page.getByTestId('project-grid').waitFor();
  assert.equal(await page.getByTestId('view-grid').getAttribute('aria-pressed'), 'true', 'a saved board view opens the grid');
  assert.equal(await page.getByTestId('view-board').count(), 0, 'no board view');
  await page.getByTestId('project-search').fill('matcha');
  await page.locator('[data-testid="search-hit"][data-kind="message"]', { hasText: 'Tea shop' }).waitFor();
  await page.getByTestId('project-search').fill('');
  results.projectsViews = 'ok';

  // #568: one status chip on every card, from /api/project-status; a
  // project that never ran says "Not started" and its cover shows its
  // brief and what it waits for.
  await until(async () => (await page.getByTestId('project-card').count()) === 3, 'three cards');
  for (const card of await page.getByTestId('project-card').all()) {
    assert.equal(await card.getByTestId('project-status').count(), 1, 'one chip per card');
  }
  const bakeryCard = page.locator(`[data-testid="project-card"][data-project="${bakery.project.id}"]`);
  assert.equal(await bakeryCard.getByTestId('project-status').textContent(), 'Not started');
  assert.equal(await bakeryCard.getByTestId('project-brief-cover').locator('.brief-text').textContent(), '\u201cBakery\u201d');
  assert.equal(await bakeryCard.getByTestId('project-brief-line').textContent(), 'Waiting for its first turn');
  // The brief waiting to be sent is the cover's words, not the name.
  const brief = 'A landing page for a neighbourhood bakery, with a weekly bread schedule, a map, opening hours and a short story about the family that runs it since 1962';
  const briefed = (await post('/api/projects', { name: 'Briefed', pendingPrompt: brief, metadata: { kind: 'prototype' } })).body;
  // Chips: counts of the whole list, 0 shown too; "Needs you" holds the
  // question; an empty chip says what it would hold and leads back.
  await page.reload();
  const count = async (id) => Number(await page.getByTestId(`filter-${id}`).getByTestId('filter-count').textContent());
  await until(async () => (await count('all')) === 4 && (await count('needs-you')) === 1 && (await count('not-started')) === 3 && (await count('running')) === 0, 'chip counts');
  const briefedCover = page.locator(`[data-project="${briefed.project.id}"] .brief-text`);
  assert.equal(await briefedCover.textContent(), `\u201c${brief}\u201d`);
  const clamp = await briefedCover.evaluate((el) => ({ clipped: el.scrollHeight > el.clientHeight, lines: Math.round(el.clientHeight / parseFloat(getComputedStyle(el).lineHeight)) }));
  assert.ok(clamp.clipped && clamp.lines <= 4, `a long brief is cut at four lines: ${JSON.stringify(clamp)}`);
  await page.getByTestId('filter-needs-you').click();
  await until(async () => (await page.getByTestId('project-card').count()) === 1, 'Needs you filter');
  assert.equal(await page.getByTestId('project-card').getAttribute('data-project'), tea.project.id);
  await page.getByTestId('filter-running').click();
  await page.getByTestId('projects-empty-filter').getByText('A project shows here while the agent works on it.').waitFor();
  await page.getByTestId('filter-show-all').click();
  await until(async () => (await page.getByTestId('project-card').count()) === 4, 'back to all');
  assert.equal(await page.getByTestId('filter-all').getAttribute('aria-checked'), 'true');

  // A rename being typed stays while the states change under a state
  // chip: the chip filters by the states read when it was picked.
  await page.getByTestId('filter-not-started').click();
  await until(async () => (await page.getByTestId('project-card').count()) === 3, 'Not started filter');
  const briefedCard = page.locator(`[data-testid="project-card"][data-project="${briefed.project.id}"]`);
  await briefedCard.getByTestId('project-card-menu').click();
  await briefedCard.getByTestId('project-rename-item').click();
  await briefedCard.getByTestId('project-rename').fill('Half typed');
  // The focus elsewhere: the open rename alone holds the chip's cards.
  await page.getByTestId('project-search').focus();
  // The chip follows the run with no reload: Running, then Done.
  await page.evaluate(() => { window.__noReload = true; });
  const slow = (await post('/api/runs', { agentId: 'claude', projectId: deck.project.id, conversationId: deck.conversationId, message: 'slow please' })).body;
  await until(async () => (await count('running')) === 1, 'the Running count follows the run', 20_000);
  const deckCard = page.locator(`[data-testid="project-card"][data-project="${deck.project.id}"]`);
  await deckCard.locator('[data-testid="project-status"][data-status="running"]').waitFor({ timeout: 20_000 });
  await until(async () => (await api(`/api/runs/${slow.runId}`)).body.run.status !== 'running', 'slow run ends', 30_000);
  await deckCard.locator('[data-testid="project-status"][data-chip="done"]').waitFor({ timeout: 20_000 });
  assert.equal(await deckCard.getByTestId('project-status').textContent(), 'Done');
  assert.equal(await page.evaluate(() => window.__noReload), true, 'no page reload');
  assert.equal(await briefedCard.getByTestId('project-rename').inputValue(), 'Half typed', 'the typed name stays');
  assert.equal(await page.getByTestId('project-card').count(), 3, 'the chip\'s cards wait while a rename is open');
  await briefedCard.getByTestId('project-rename').press('Escape');
  // Nothing held any more (the focus off the cards): the next poll brings
  // the chip's cards in line with its count, with no click on the chip
  // (issue-568 review: "Not started 2" over three cards, one of them Done).
  await until(() => briefedCard.getByTestId('project-card-menu').evaluate((el) => document.activeElement === el), 'the focus back on the card\'s ⋯');
  await page.getByTestId('project-search').focus();
  await until(async () => (await page.getByTestId('project-card').count()) === 2 && (await deckCard.count()) === 0, 'the Not started cards follow the poll', 20_000);
  assert.equal(await count('not-started'), 2);
  assert.equal(await page.evaluate(() => window.__noReload), true, 'no page reload');
  await page.getByTestId('filter-all').click();
  await deckCard.waitFor();
  // One failed read of the states keeps the chips as they were.
  let statusReads = 0;
  const failStatus = (route) => { statusReads += 1; return route.fulfill({ status: 500, body: 'down' }); };
  await page.route('**/api/project-status', failStatus);
  await until(async () => statusReads >= 1, 'a failed poll', 20_000);
  assert.equal(await deckCard.getByTestId('project-status').textContent(), 'Done', 'a failed read keeps the chip');
  assert.equal(await count('not-started'), 2, 'a failed read keeps the counts');
  await page.unroute('**/api/project-status', failStatus);

  // What a rebuild of the cards would drop holds a state chip's cards with
  // the focus off the cards (review of #645): a delete asked, a menu open,
  // the instructions open, select mode. A card deleted while it held lets
  // go. A stand-in for /api/project-status says whether Bakery is done, so
  // each poll can move it out of Not started or back in.
  let bakeryDone = false;
  const doneAt = Date.now();
  const fakeStatus = async (route) => {
    const res = await route.fetch();
    const json = await res.json();
    if (bakeryDone) json.statuses[bakery.project.id] = { value: 'succeeded', updatedAt: doneAt };
    return route.fulfill({ response: res, json });
  };
  const doomed = await mk('Doomed', { kind: 'prototype' });
  await page.route('**/api/project-status', fakeStatus);
  await page.reload();
  await page.getByTestId('filter-not-started').click();
  const chipCards = () => page.getByTestId('project-card').count();
  await until(async () => (await chipCards()) === 3, 'Bakery, Briefed and Doomed not started');
  const twoFrames = () => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const briefedMore = briefedCard.getByTestId('project-card-menu');
  const holdsTheChip = async (label, hold, release) => {
    const before = await chipCards();
    await hold();
    // A closed menu gives the focus back to ⋯ a frame later; then off the
    // cards, so the focus on a card does not hold the chip in their place.
    await twoFrames();
    await page.evaluate(() => document.activeElement?.blur());
    const onBody = () => page.evaluate(() => document.activeElement === document.body);
    assert.equal(await onBody(), true, `${label}: the focus off the cards`);
    bakeryDone = !bakeryDone;
    const want = bakeryDone ? before - 1 : before + 1;
    await until(async () => (await count('not-started')) === want, `${label}: the count follows the poll`, 20_000);
    await twoFrames();
    assert.equal(await chipCards(), before, `${label}: the chip's cards wait`);
    assert.equal(await onBody(), true, `${label}: the focus still off the cards at the poll`);
    await release();
    // A Cancel gives the focus back to ⋯ a frame later; then off the cards.
    await twoFrames();
    await page.getByTestId('project-search').focus();
    await until(async () => (await chipCards()) === want, `${label}: the cards follow the next poll`, 20_000);
  };
  await holdsTheChip('a delete asked', async () => {
    await briefedMore.click();
    await briefedCard.getByTestId('project-delete').click();
    await briefedCard.getByTestId('project-delete-question').waitFor();
  }, () => briefedCard.getByRole('button', { name: 'Cancel', exact: true }).click());
  await holdsTheChip('a menu open', async () => {
    await briefedMore.click();
    await briefedCard.getByTestId('project-card-menu-list').waitFor();
  }, async () => {
    await page.locator('.menu-scrim').click({ position: { x: 5, y: 5 } });
    await briefedCard.getByTestId('project-card-menu-list').waitFor({ state: 'detached' });
  });
  await holdsTheChip('the instructions open', async () => {
    await briefedMore.click();
    await briefedCard.getByTestId('project-instructions').click();
    await page.getByTestId('instructions-dialog').waitFor();
  }, async () => {
    await page.getByTestId('instructions-dialog').getByRole('button', { name: 'Cancel', exact: true }).click();
    await page.getByTestId('instructions-dialog').waitFor({ state: 'detached' });
  });
  await holdsTheChip('select mode', async () => {
    await briefedMore.click();
    await briefedCard.getByTestId('project-select-item').click();
    await page.getByTestId('selection-bar').waitFor();
  }, async () => {
    await page.getByTestId('selection-cancel').click();
    await page.getByTestId('selection-bar').waitFor({ state: 'detached' });
  });
  // Deleted from its own question, the card goes while it holds: it lets
  // go as it goes, and the next poll moves the chip's cards again.
  const doomedCard = page.locator(`[data-testid="project-card"][data-project="${doomed.project.id}"]`);
  await doomedCard.getByTestId('project-card-menu').click();
  await doomedCard.getByTestId('project-delete').click();
  await doomedCard.getByTestId('project-delete-confirm').click();
  await doomedCard.waitFor({ state: 'detached' });
  await page.getByTestId('project-search').focus();
  const leftCards = await chipCards();
  bakeryDone = !bakeryDone;
  await until(async () => (await chipCards()) === (bakeryDone ? leftCards - 1 : leftCards + 1), 'a card deleted while it held: the cards follow the poll', 20_000);
  bakeryDone = false;
  await page.unroute('**/api/project-status', fakeStatus);
  await page.getByTestId('filter-all').click();
  await until(async () => (await chipCards()) === 4, 'back to all four');

  // ⋯ ▸ Select… by keyboard: its box takes the focus, Shift+Tab reaches
  // the box of the card before (Tea shop is last by name), Space picks it, Esc leaves select mode on that card's ⋯.
  const isActive = (loc) => loc.evaluate((el) => document.activeElement === el);
  const teaMore = teaCard.getByTestId('project-card-menu');
  await teaMore.focus();
  await page.keyboard.press('Enter');
  await until(async () => (await page.evaluate(() => document.activeElement?.getAttribute('role'))) === 'menuitem', 'the menu takes the focus');
  for (let i = 0; i < 8 && (await page.evaluate(() => document.activeElement?.dataset.testid)) !== 'project-select-item'; i++) {
    await page.keyboard.press('ArrowDown');
  }
  await page.keyboard.press('Enter');
  const teaBox = teaCard.getByTestId('project-select');
  await until(() => isActive(teaBox), 'the box of the card takes the focus');
  assert.equal(await teaBox.isChecked(), true);
  await page.getByTestId('selection-bar').getByText('1 selected').waitFor();
  for (let i = 0; i < 12 && !(await page.evaluate(() => document.activeElement?.dataset.testid === 'project-select' && !document.activeElement.checked)); i++) {
    await page.keyboard.press('Shift+Tab');
  }
  await page.keyboard.press('Space');
  await page.getByTestId('selection-bar').getByText('2 selected').waitFor();
  // Esc in a rename box (or a dialog) is for it: select mode stays.
  await teaMore.click();
  await teaCard.getByTestId('project-rename-item').click();
  await teaCard.getByTestId('project-rename').press('Escape');
  await until(async () => (await teaCard.getByTestId('project-rename').count()) === 0, 'the rename box closes');
  await teaMore.click();
  await teaCard.getByTestId('project-instructions').click();
  await page.getByTestId('instructions-dialog').waitFor();
  await page.keyboard.press('Escape');
  await until(async () => (await page.getByTestId('instructions-dialog').count()) === 0, 'the dialog closes');
  await page.getByTestId('selection-bar').getByText('2 selected').waitFor();
  // A chip that hides a picked card drops it from the selection.
  await page.getByTestId('filter-needs-you').click();
  await page.getByTestId('selection-bar').getByText('1 selected').waitFor();
  await page.getByTestId('filter-all').click();
  await teaBox.focus();
  await page.keyboard.press('Escape');
  await until(async () => (await page.getByTestId('selection-bar').count()) === 0, 'Esc leaves select mode');
  await until(() => isActive(teaMore), 'the focus goes to the card\'s ⋯');
  // Left from the selection bar (Esc on its Delete, its Cancel), the focus
  // goes back to the ⋯ of the card that started select mode, not to BODY.
  const selectFrom = async () => {
    await teaMore.click();
    await teaCard.getByTestId('project-select-item').click();
    await page.getByTestId('selection-bar').getByText('1 selected').waitFor();
  };
  await selectFrom();
  await page.getByTestId('delete-selected').focus();
  await page.keyboard.press('Escape');
  await until(async () => (await page.getByTestId('selection-bar').count()) === 0, 'Esc on Delete selected leaves select mode');
  await until(() => isActive(teaMore), 'Esc from the bar: the focus on the ⋯ that started it');
  await selectFrom();
  await page.getByTestId('selection-cancel').focus();
  await page.keyboard.press('Enter');
  await until(async () => (await page.getByTestId('selection-bar').count()) === 0, 'Cancel leaves select mode');
  await until(() => isActive(teaMore), 'Cancel: the focus on the ⋯ that started it');
  // The question's Cancel gives the focus back to Delete selected.
  await selectFrom();
  await page.getByTestId('delete-selected').focus();
  await page.keyboard.press('Enter');
  await page.getByTestId('confirm-delete-selected').waitFor();
  await page.getByTestId('selection-bar').getByRole('button', { name: 'Cancel' }).press('Enter');
  await until(() => isActive(page.getByTestId('delete-selected')), 'the question\'s Cancel: the focus on Delete selected');
  await page.keyboard.press('Escape');
  await until(async () => (await page.getByTestId('selection-bar').count()) === 0, 'Esc leaves select mode at last');

  // Import ▾ holds Import ZIP and Open folder.
  await page.getByTestId('import-menu').click();
  await page.getByTestId('import-menu-list').getByTestId('import-zip').waitFor();
  assert.equal(await page.getByTestId('import-menu-list').getByTestId('open-folder').count(), 1);
  await page.keyboard.press('Escape');
  await until(async () => (await page.getByTestId('import-menu-list').count()) === 0, 'Import menu closes');
  await api(`/api/projects/${briefed.project.id}?permanent=true`, { method: 'DELETE' });
  results.statusChips = 'ok';

  // Multi-select delete.
  const extra1 = await mk('Throwaway one', { kind: 'prototype' });
  const extra2 = await mk('Throwaway two', { kind: 'prototype' });
  await page.reload();
  // Select mode starts from a card's ⋯ ▸ Select…, that card picked.
  await page.locator(`[data-project="${extra1.project.id}"] [data-testid="project-card-menu"]`).click();
  await page.locator(`[data-project="${extra1.project.id}"] [data-testid="project-select-item"]`).click();
  await page.locator(`[data-project="${extra2.project.id}"] [data-testid="project-select"]`).check();
  await page.getByTestId('selection-bar').getByText('2 selected').waitFor();
  await page.getByTestId('delete-selected').click();
  assert.equal((await page.getByTestId('confirm-delete-selected').textContent()).trim(), 'Move to Trash');
  await page.getByTestId('confirm-delete-selected').click();
  await page.getByTestId('projects-notice').getByText('2 project(s) moved to the Trash.').waitFor();
  const ids = (await api('/api/projects')).body.projects.map((p) => p.id);
  assert.ok(!ids.includes(extra1.project.id) && !ids.includes(extra2.project.id));
  const inTrash = readdirSync(join(home, 'trash')).flatMap((slot) => readdirSync(join(home, 'trash', slot)));
  assert.ok(inTrash.includes(extra1.project.id) && inTrash.includes(extra2.project.id), 'both folders in the Trash');
  // The card that started select mode went with them: the focus on the
  // search field.
  await until(() => isActive(page.getByTestId('project-search')), 'the starter deleted: the focus on the search field');
  // It stays and moves up a place as the cards are built again: the focus
  // on its own ⋯, not on the page or on another card's ⋯ (review of #645).
  const aardvark = await mk('Aardvark', { kind: 'prototype' });
  await page.reload();
  await teaMore.click();
  await teaCard.getByTestId('project-select-item').click();
  await page.locator(`[data-project="${aardvark.project.id}"] [data-testid="project-select"]`).check();
  await teaBox.uncheck();
  await page.getByTestId('selection-bar').getByText('1 selected').waitFor();
  await page.getByTestId('delete-selected').click();
  await page.getByTestId('confirm-delete-selected').click();
  await page.getByTestId('projects-notice').getByText('1 project(s) moved to the Trash.').waitFor();
  await page.locator(`[data-project="${aardvark.project.id}"]`).waitFor({ state: 'detached' });
  await until(() => isActive(teaMore), 'the starter stays: the focus on its ⋯');
  results.multiSelect = 'ok';

  // No Trash here (#449): a project the Trash refuses stays, still
  // selected, and the bar asks before it goes for good; the card asks
  // the same. Only the answer sends `?permanent=true`.
  const extra3 = await mk('Throwaway three', { kind: 'prototype' });
  const extra4 = await mk('Throwaway four', { kind: 'prototype' });
  const extra5 = await mk('Throwaway five', { kind: 'prototype' });
  const deletes = [];
  const refused = new Set([extra4.project.id, extra5.project.id]);
  const noTrash = (route) => {
    if (route.request().method() !== 'DELETE') return route.fallback();
    const url = new URL(route.request().url());
    const last = url.pathname.split('/').pop();
    deletes.push(last + url.search);
    if (refused.has(last) && !url.search) {
      return route.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ error: { code: 'TRASH_UNAVAILABLE', message: 'the trash is not available here; nothing was deleted' } }) });
    }
    return route.fallback();
  };
  await page.route('**/api/projects/*', noTrash);
  await page.reload();
  await page.locator(`[data-project="${extra3.project.id}"] [data-testid="project-card-menu"]`).click();
  await page.locator(`[data-project="${extra3.project.id}"] [data-testid="project-select-item"]`).click();
  await page.locator(`[data-project="${extra4.project.id}"] [data-testid="project-select"]`).check();
  await page.getByTestId('delete-selected').click();
  await page.getByTestId('confirm-delete-selected').click();
  await page.getByTestId('delete-for-good-text').getByText('The Trash is not available here. Delete 1 project(s) and their files permanently? This cannot be undone.').waitFor();
  const left = (await api('/api/projects')).body.projects.map((p) => p.id);
  assert.ok(!left.includes(extra3.project.id) && left.includes(extra4.project.id), 'only the one the Trash took went');
  await page.getByTestId('confirm-delete-for-good').click();
  await until(async () => !(await api('/api/projects')).body.projects.some((p) => p.id === extra4.project.id), 'deleted for good');
  // The two Trash deletes go out together, in either order; the permanent one comes after.
  assert.deepEqual([...deletes.slice(0, 2)].sort(), [extra3.project.id, extra4.project.id].sort());
  assert.deepEqual(deletes.slice(2), [`${extra4.project.id}?permanent=true`]);
  const card5 = page.locator(`[data-project="${extra5.project.id}"]`);
  await card5.getByTestId('project-card-menu').click();
  await card5.getByTestId('project-delete').click();
  await card5.getByTestId('project-delete-question').getByText('Move this project to the Trash? Its files go too.').waitFor();
  await card5.getByTestId('project-delete-confirm').click();
  await card5.getByTestId('project-delete-question').getByText('The Trash is not available here. Delete 1 project(s) and their files permanently? This cannot be undone.').waitFor();
  assert.ok((await api('/api/projects')).body.projects.some((p) => p.id === extra5.project.id), 'nothing deleted before the answer');
  await card5.getByTestId('project-delete-confirm').click();
  await until(async () => !(await api('/api/projects')).body.projects.some((p) => p.id === extra5.project.id), 'the card deleted it for good');
  assert.equal(deletes.at(-1), `${extra5.project.id}?permanent=true`);
  await page.unroute('**/api/projects/*', noTrash);
  results.noTrash = 'asks, then deletes for good';

  // Project instructions.
  await teaCard.getByTestId('project-card-menu').click();
  await teaCard.getByTestId('project-instructions').click();
  await page.getByTestId('instructions-text').fill('Always use green.');
  await page.getByTestId('instructions-save').click();
  await teaCard.getByTestId('instructions-active').waitFor();
  assert.equal((await api(`/api/projects/${tea.project.id}`)).body.project.customInstructions, 'Always use green.');
  results.instructions = 'ok';

  // The card's one menu, by keyboard only: shown without a hover (a touch
  // reaches it too), Enter opens it on its first item, the arrows move and
  // wrap, Esc closes it back on ⋯, and Rename takes the typing at once.
  // A project that never ran says so (#568).
  assert.equal(await page.locator(`[data-project="${bakery.project.id}"] [data-testid="project-status"]`).textContent(), 'Not started');
  // Sorted by name, so the rename below moves the card to the top.
  await page.getByTestId('project-sort').selectOption('name-asc');
  const more = teaCard.getByTestId('project-card-menu');
  await page.mouse.move(0, 0);
  assert.ok(await more.isVisible(), 'the menu button shows without a hover');
  const focused = () => page.evaluate(() => document.activeElement?.textContent?.trim());
  const onMore = () => more.evaluate((el) => document.activeElement === el);
  await more.focus();
  await page.keyboard.press('Enter');
  await until(async () => (await focused()) === 'Rename', 'the first item takes the focus');
  await page.keyboard.press('ArrowDown');
  assert.equal(await focused(), 'Project instructions');
  await page.keyboard.press('End');
  assert.equal(await focused(), 'Delete');
  await page.keyboard.press('ArrowDown');
  assert.equal(await focused(), 'Rename', 'the arrows wrap');
  await page.keyboard.press('Escape');
  await teaCard.getByTestId('project-card-menu-list').waitFor({ state: 'detached' });
  await until(onMore, 'Esc puts the focus back on ⋯');
  await page.keyboard.press('Enter');
  await until(async () => (await focused()) === 'Rename', 'the menu opens again');
  await page.keyboard.press('Enter');
  const box = teaCard.getByTestId('project-rename');
  await until(() => box.evaluate((el) => document.activeElement === el && el.selectionEnd - el.selectionStart === el.value.length), 'the Rename box takes the typing, the name selected');
  await page.keyboard.type('A tea house');
  // The save reloads the list, which builds the cards again.
  const listed = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/projects' && r.request().method() === 'GET');
  await page.keyboard.press('Enter');
  await listed;
  await until(async () => (await api(`/api/projects/${tea.project.id}`)).body.project.name === 'A tea house', 'renamed by keyboard');
  await until(async () => (await page.getByTestId('project-card').first().getAttribute('data-project')) === tea.project.id, 'the renamed card first');
  await until(onMore, 'the focus back on the renamed card\'s ⋯, now first');
  // Esc in the box keeps the name and gives the focus back too.
  await page.keyboard.press('Enter');
  await until(async () => (await focused()) === 'Rename', 'the menu opens on Rename');
  await page.keyboard.press('Enter');
  await box.waitFor();
  await until(() => box.evaluate((el) => document.activeElement === el), 'the Rename box has the focus again');
  await page.keyboard.type('Not this');
  await page.keyboard.press('Escape');
  await box.waitFor({ state: 'detached' });
  await until(onMore, 'the focus back on ⋯ after Esc');
  assert.equal(await teaCard.locator('.project-name').textContent(), 'A tea house');
  // Save, then the window hidden: its frames wait, and the reload builds
  // the cards again first. The frame that gives the focus back to ⋯ finds
  // its card gone and does nothing (it used to read the gone card's
  // NodeRef: a WASM panic).
  await teaMore.click();
  await teaCard.getByTestId('project-rename-item').click();
  await until(() => box.evaluate((el) => document.activeElement === el), 'the Rename box for a held frame');
  await page.evaluate(() => {
    window.__heldFrames = [];
    window.__rAF = window.requestAnimationFrame;
    window.requestAnimationFrame = (cb) => { window.__heldFrames.push(cb); return window.__heldFrames.length; };
  });
  await box.fill('A tea room');
  const relisted = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/projects' && r.request().method() === 'GET');
  await box.press('Enter');
  await relisted;
  // Built again: the new card's ⋯ takes the focus (`refocus`), with no frame.
  await until(onMore, 'the cards built again, the focus on the new ⋯');
  const heldFrames = await page.evaluate(() => {
    window.requestAnimationFrame = window.__rAF;
    const frames = window.__heldFrames;
    frames.forEach((cb) => cb(performance.now()));
    return frames.length;
  });
  assert.ok(heldFrames >= 1, 'the Save asked for a frame');
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.deepEqual(pageErrors.filter((e) => e.includes('panicked')), [], 'a late frame after the cards went panics nowhere');
  results.cardMenuKeys = 'ok';

  // Duplicate: the copy's card is told apart from the original's at a
  // glance (a long name is cut with "…"), opens with its Rename box, and
  // the copy keeps the page's six versions; the original is unchanged.
  const longName = 'Spring campaign landing page for the new matcha range';
  const long = await mk(longName, { kind: 'prototype' });
  const lid = long.project.id;
  for (let i = 1; i <= 6; i++) {
    assert.equal((await post(`/api/projects/${lid}/files`, { name: 'index.html', content: `<p>v${i}</p>` })).status, 200);
  }
  // Folders the files panel hides: the copy holds `vendor`, and names the
  // `node_modules` it leaves out (#662).
  for (const name of ['vendor/theme.css', 'node_modules/p/i.js']) {
    assert.equal((await post(`/api/projects/${lid}/files`, { name, content: 'x' })).status, 200);
  }
  const versionsOf = async (id) => (await api(`/api/projects/${id}/files/index.html/versions`)).body.versions;
  assert.equal((await versionsOf(lid)).length, 6);
  await page.reload();
  const longCard = page.locator(`[data-testid="project-card"][data-project="${lid}"]`);
  // While the daemon copies, the card says so, and a second Duplicate
  // makes no second copy (#439).
  let releaseCopy;
  const copyHeld = new Promise((r) => { releaseCopy = r; });
  let copyPosts = 0;
  await page.route('**/duplicate', async (route) => { copyPosts += 1; await copyHeld; await route.continue(); });
  await longCard.getByTestId('project-card-menu').click();
  await longCard.getByRole('menuitem', { name: 'Duplicate' }).click();
  await longCard.getByTestId('project-duplicating').waitFor();
  await longCard.getByTestId('project-card-menu').click();
  assert.equal(await longCard.getByRole('menuitem', { name: 'Duplicate' }).isDisabled(), true, 'no second Duplicate while one runs');
  await page.keyboard.press('Escape');
  await until(async () => (await longCard.getByRole('menuitem', { name: 'Duplicate' }).count()) === 0, 'the menu closed');
  releaseCopy();
  const copyCard = page.locator('[data-testid="project-card"][data-fresh]');
  await copyCard.waitFor();
  await page.unroute('**/duplicate');
  assert.equal(copyPosts, 1, 'one copy asked for');
  await until(async () => (await page.getByTestId('project-duplicating').count()) === 0, 'the busy note goes with the answer');
  const copyId = await copyCard.getAttribute('data-project');
  assert.notEqual(copyId, lid);
  await page.getByTestId('projects-notice').getByText('Not in the copy: node_modules', { exact: true }).waitFor();
  assert.equal((await api(`/api/projects/${copyId}/raw/vendor/theme.css`)).status, 200, 'the copy holds vendor/');
  assert.equal((await api(`/api/projects/${copyId}/raw/node_modules/p/i.js`)).status, 404);
  const renameBox = copyCard.getByTestId('project-rename');
  assert.equal(await renameBox.inputValue(), `Copy of ${longName}`);
  await until(() => renameBox.evaluate((el) => document.activeElement === el), 'the Rename box of the copy to have the focus');
  assert.equal(await page.locator('[data-testid="project-card"][data-fresh]').count(), 1, 'only the copy is marked');
  // Projects left while the daemon copies: the copy's Studio says what the
  // copy does not hold, once it opens.
  let releaseLate;
  const lateHeld = new Promise((r) => { releaseLate = r; });
  let lateId;
  const late = await page.context().newPage();
  await late.route('**/duplicate', async (route) => {
    const res = await route.fetch();
    lateId = (await res.json()).project.id;
    await lateHeld;
    await route.fulfill({ response: res });
  });
  await late.goto(BASE + '/projects');
  const lateCard = late.locator(`[data-testid="project-card"][data-project="${lid}"]`);
  await lateCard.getByTestId('project-card-menu').click();
  const answered = late.waitForResponse('**/duplicate');
  await lateCard.getByRole('menuitem', { name: 'Duplicate' }).click();
  await until(async () => Boolean(lateId), 'the late copy made');
  await late.locator('a[href="/"]').first().click();
  await late.waitForURL(BASE + '/');
  releaseLate();
  await answered;
  await until(() => late.evaluate((id) => sessionStorage.getItem(`od.copy-note.${id}`) !== null, lateId), 'the note kept');
  await late.goto(`${BASE}/projects/${lateId}`);
  await late.getByTestId('notice').getByText('Not in the copy: node_modules', { exact: true }).waitFor();
  await late.close();
  assert.equal((await api(`/api/projects/${lateId}`, { method: 'DELETE' })).status, 200);
  // A second copy is numbered: no two cards read alike.
  assert.equal((await post(`/api/projects/${lid}/duplicate`, {})).body.project.name, `Copy of ${longName} (2)`);
  // Typing replaces the selected name; Enter saves and the mark goes.
  await page.keyboard.type('Matcha landing B');
  await page.keyboard.press('Enter');
  await until(async () => (await api(`/api/projects/${copyId}`)).body.project.name === 'Matcha landing B', 'the copy renamed');
  await until(async () => (await page.locator('[data-fresh]').count()) === 0, 'the mark goes after the rename');
  const copied = await versionsOf(copyId);
  assert.deepEqual(copied.map((v) => v.version), [1, 2, 3, 4, 5, 6], 'the copy keeps every version');
  const restored = await post(`/api/projects/${copyId}/files/index.html/versions/${copied[0].id}/restore`, {});
  assert.equal(restored.status, 200, JSON.stringify(restored.body));
  assert.equal((await api(`/api/projects/${copyId}/files/index.html`)).body, '<p>v1</p>');
  assert.equal((await versionsOf(lid)).length, 6, 'the original keeps its six');
  assert.equal((await api(`/api/projects/${lid}/files/index.html`)).body, '<p>v6</p>');
  assert.equal((await api(`/api/projects/${lid}`)).body.project.name, longName);
  results.duplicate = 'ok';

  // Recently viewed: opening a Studio records it.
  await page.goto(BASE + `/projects/${bakery.project.id}`);
  await page.getByTestId('composer').waitFor();
  await page.goto(BASE + '/projects');
  await page.getByTestId('project-sort').selectOption('opened-desc');
  await until(async () => (await page.getByTestId('project-card').first().getAttribute('data-project')) === bakery.project.id, 'last opened first');
  await page.getByTestId('project-sort').selectOption('name-asc');
  results.recentlyViewed = 'ok';

  // New-project panel: a deck with speaker notes.
  await page.getByTestId('new-project').click();
  await page.getByTestId('new-project-panel').waitFor();
  await page.getByTestId('panel-tab-prototype').click();
  await page.getByTestId('panel-platform-mobile-ios').click();
  await page.getByTestId('panel-fidelity-wireframe').click();
  await page.screenshot({ path: OUT + 'new-project-panel.png' });
  await page.getByTestId('panel-tab-deck').click();
  await page.getByTestId('panel-speaker-notes').check();
  await page.getByTestId('panel-name').fill('Investor deck');
  await page.getByTestId('panel-create').click();
  await page.waitForURL('**/projects/*');
  const created = (await api(`/api/projects/${page.url().split('/').pop()}`)).body.project;
  assert.equal(created.name, 'Investor deck');
  assert.equal(created.metadata.kind, 'deck');
  assert.equal(created.metadata.speakerNotes, true);
  results.newProjectPanel = 'ok';

  // Claude Design ZIP import.
  await page.goto(BASE + '/projects');
  assert.equal(await page.getByTestId('import-zip-input').getAttribute('aria-label'), 'Import ZIP', 'the hidden ZIP input has a name (axe label)');
  await page.getByTestId('import-zip-input').setInputFiles({
    name: 'Cafe export.zip',
    mimeType: 'application/zip',
    buffer: zip({ 'Home.html': '<h1>Cafe</h1>', 'css/site.css': 'body{}' }),
  });
  await page.waitForURL('**/projects/*');
  const imported = (await api(`/api/projects/${page.url().split('/').pop()}`)).body.project;
  assert.equal(imported.name, 'Cafe export');
  assert.equal(imported.metadata.entryFile, 'Home.html');
  results.importZip = 'ok';

  // 3. Settings.
  await page.goto(BASE + '/settings');
  await page.getByTestId('agent-test').click();
  await page.locator('[data-testid="agent-test-result"] [data-ok="true"]').waitFor({ timeout: 20_000 });
  assert.deepEqual(
    await page.getByTestId('reasoning').locator('option').evaluateAll((os) => os.map((o) => o.value)),
    ['default', 'low', 'medium', 'high', 'xhigh', 'max'],
    'claude offers the efforts `claude --help` lists',
  );
  await page.getByTestId('advanced-env').locator('summary').click();
  await page.getByTestId('env-ANTHROPIC_BASE_URL').fill('http://127.0.0.1:9/proxy');
  await page.getByTestId('advanced-env-save').click();
  await until(async () => (await api('/api/agent-cli-env')).body.env?.claude?.ANTHROPIC_BASE_URL === 'http://127.0.0.1:9/proxy', 'cli env');
  await page.screenshot({ path: OUT + 'settings-models.png' });
  // #513: an agent-cli-env.json that cannot be read is said with the panel
  // folded, a Save is refused in the user's words, what is typed stays and
  // the file's bytes too.
  {
    const envFile = join(data, 'agent-cli-env.json');
    const good = readFileSync(envFile, 'utf8');
    const broken = good.replace(/\}\s*$/, ',}');
    writeFileSync(envFile, broken);
    await page.reload();
    const notice = page.getByTestId('agent-env-unreadable');
    await notice.waitFor();
    assert.equal(await page.getByTestId('advanced-env').getAttribute('open'), null, 'said with the panel folded');
    const message = (await notice.textContent()).trim();
    assert.match(message, /agent-cli-env\.json/);
    await page.getByTestId('advanced-env').locator('summary').click();
    await page.getByTestId('env-ANTHROPIC_BASE_URL').fill('http://127.0.0.1:9/other');
    await page.getByTestId('advanced-env-save').click();
    await page.locator('.advanced-env .error-text').waitFor();
    assert.equal((await page.locator('.advanced-env .error-text').textContent()).trim(), message, 'the refusal in the UI words, no daemon English');
    assert.equal(await page.getByTestId('env-ANTHROPIC_BASE_URL').inputValue(), 'http://127.0.0.1:9/other', 'what is typed stays');
    assert.equal(readFileSync(envFile, 'utf8'), broken, 'never written over');
    writeFileSync(envFile, good);
    await page.reload();
    await page.getByTestId('advanced-env').waitFor();
    assert.equal(await page.getByTestId('agent-env-unreadable').count(), 0, 'gone once the file reads');
  }
  await page.getByTestId('mode-api').click();
  await page.getByTestId('byok-preset').selectOption('deepseek');
  assert.equal(await page.getByTestId('byok-base-url').inputValue(), 'https://api.deepseek.com');
  await page.getByTestId('byok-base-url').fill(PROVIDER);
  await page.getByTestId('byok-key').fill('sk-e2e-good');
  await page.getByTestId('byok-model').fill('fake-large');
  await page.getByTestId('byok-save').click();
  await until(async () => (await api('/api/app-config')).body.agentId === 'byok', 'byok saved');
  cfg = (await api('/api/app-config')).body;
  assert.equal(cfg.byok.hasApiKey, true);
  assert.equal(cfg.byok.model, 'fake-large');
  assert.ok(!JSON.stringify(cfg).includes('sk-e2e-good'), 'the key never comes back');
  // The saved key works for the saved URL without being typed again.
  await page.reload();
  await page.getByTestId('byok-test').click();
  await page.getByTestId('byok-test-result').getByText(/Connected/).waitFor();
  await page.getByTestId('mode-local').click();
  await page.locator('[data-agent="claude"]').click();
  await page.getByTestId('save-settings').click();
  await until(async () => (await api('/api/app-config')).body.agentId === 'claude', 'back to claude');

  await page.getByTestId('global-rules').fill('Use tabs, never spaces.');
  await page.getByTestId('global-rules-save').click();
  await until(async () => (await api('/api/app-config')).body.customInstructions === 'Use tabs, never spaces.', 'global rules');
  await page.getByTestId('global-memory-kind').selectOption('rule');
  await page.getByTestId('global-memory-text').fill('The brand color is teal');
  await page.getByTestId('global-memory-add').click();
  await page.getByTestId('global-memory-item').getByText('The brand color is teal').waitFor();
  await page.getByTestId('notify-sound').uncheck();
  await until(async () => (await api('/api/app-config')).body.notifications?.soundEnabled === false, 'notification prefs');
  await page.getByTestId('location-path').fill(locationDir);
  await page.getByTestId('location-add').click();
  const loc = page.locator('[data-testid="location"]').nth(1);
  await loc.waitFor();
  await loc.getByTestId('location-default').click();
  await until(async () => (await api('/api/project-locations')).body.defaultId !== 'default', 'default location');
  await page.getByTestId('location-scan').click();
  await page.getByTestId('location-state').getByText('Scan complete').waitFor();
  const placed = (await post('/api/projects', { name: 'In location' })).body.project;
  assert.equal(placed.metadata.baseDir, join(locationDir, 'In location'));
  // Locations save apart from the settings form: after a reload (the app
  // config now holds the location), saving the form must not bring the
  // old default back.
  await page.reload();
  await loc.waitFor();
  await page.locator('[data-testid="location"]').first().getByTestId('location-default').click();
  await until(async () => (await api('/api/project-locations')).body.defaultId === 'default', 'default back');
  const formSaved = page.waitForResponse((r) => r.url().endsWith('/api/app-config') && r.request().method() === 'PUT');
  await page.getByTestId('save-settings').click();
  await formSaved;
  assert.equal((await api('/api/project-locations')).body.defaultId, 'default', 'form save kept the new default');
  // The same while the settings copy is still being read again after the
  // location change (a slow reply, or a second window): the form keeps
  // the old default, and the daemon keeps the one the locations route set.
  // The save goes after that read, never before its answer (QA-108).
  let slowRead = null;
  await page.route('**/api/app-config', async (route) => {
    if (route.request().method() !== 'GET') return route.continue();
    await new Promise((resolve) => { slowRead = resolve; });
    await route.continue();
  });
  await loc.getByTestId('location-default').click();
  await until(async () => (await api('/api/project-locations')).body.defaultId !== 'default', 'default moved');
  await until(async () => slowRead !== null, 'settings read again');
  const order = [];
  page.on('request', (r) => { if (r.url().endsWith('/api/app-config')) order.push(r.method()); });
  const oldCopySaved = page.waitForResponse((r) => r.url().endsWith('/api/app-config') && r.request().method() === 'PUT');
  const reread = page.waitForResponse((r) => r.url().endsWith('/api/app-config') && r.request().method() === 'GET');
  await page.getByTestId('save-settings').click();
  slowRead();
  await reread;
  await oldCopySaved;
  assert.deepEqual(order.filter((m) => m === 'PUT'), ['PUT'], `the save was sent once: ${order}`);
  await page.unroute('**/api/app-config');
  assert.notEqual((await api('/api/project-locations')).body.defaultId, 'default', 'a save with the old copy kept the new default');
  await page.locator('[data-testid="location"]').first().getByTestId('location-default').click();
  await until(async () => (await api('/api/project-locations')).body.defaultId === 'default', 'default back again');
  // Media providers and MCP servers have their own page: a line each here
  // (one place per job), and an old link to the section opens that page.
  const elsewhere = page.getByTestId('settings-elsewhere');
  assert.equal(await elsewhere.locator('a[href="/integrations"]').count(), 1, 'a link to Integrations');
  assert.equal(await elsewhere.locator('a[href="/media?tab=providers"]').count(), 1, 'a link to Media providers');
  assert.equal(await page.getByTestId('mcp-servers').count(), 0, 'no MCP editor in Settings');
  assert.equal(await page.locator('[data-testid="media-provider"]').count(), 0, 'no media providers in Settings');
  await page.getByTestId('about-version').waitFor();
  // About > Licenses: the attribution line and the shipped license files.
  assert.equal(await page.getByTestId('about-built-on').textContent(), 'Built on OpenDesign by nexu-io (Apache-2.0)');
  assert.ok((await page.getByTestId('about-credits').locator('li').count()) >= 13, 'credits listed');
  assert.ok((await page.getByTestId('about-credits').textContent()).includes('huashu-design'), 'huashu-design credited');
  for (const [file, text] of [['LICENSE', 'Apache License'], ['NOTICE', 'nexu-io'], ['THIRD-PARTY-LICENSES', 'Rust crates']]) {
    await page.locator(`[data-testid="license-file"][data-file="${file}"]`).click();
    const shown = page.locator(`[data-testid="license-text"][data-file="${file}"]`);
    await shown.waitFor();
    assert.ok((await shown.textContent()).includes(text), `${file} shows its text`);
  }
  await page.locator('[data-testid="license-file"][data-file="THIRD-PARTY-LICENSES"]').click();
  await page.getByTestId('license-text').waitFor({ state: 'detached' });
  const [download] = await Promise.all([page.waitForEvent('download'), page.getByTestId('export-diagnostics').click()]);
  assert.match(download.suggestedFilename(), /^contour-diagnostics-\d{8}-\d{6}\.zip$/);
  // Check setup: the daemon runs the checks of `od doctor`; one line per
  // check, and every line that is not ✓ says how to fix it. Chrome may
  // take a while to show its blank page (or be missing on this machine).
  await page.getByTestId('check-setup').click();
  const doctor = page.getByTestId('doctor-report');
  await doctor.waitFor({ timeout: 90_000 });
  assert.equal(await doctor.locator('li[data-check="daemon"]').getAttribute('data-status'), 'ok');
  for (const id of ['data-dir', 'agent', 'chrome', 'ffmpeg', 'disk']) {
    assert.equal(await doctor.locator(`li[data-check="${id}"]`).count(), 1, `${id} is checked`);
  }
  for (const li of await doctor.locator('li:not([data-status="ok"])').all()) {
    assert.equal(await li.locator('.muted').count(), 1, `no fix under: ${await li.textContent()}`);
  }
  assert.equal(await page.getByTestId('check-setup').isDisabled(), false, 'the button is back');
  await page.screenshot({ path: OUT + 'settings-about.png', fullPage: false });
  await page.getByTestId('reset-onboarding').click();
  await page.waitForURL('**/onboarding');
  await page.locator('[data-testid="onboarding-test"] [data-ok="true"]').waitFor({ timeout: 20_000 });
  await page.getByTestId('onboarding-continue').click();
  await page.waitForURL(BASE + '/');
  results.settings = 'ok';

  // 4. Automations. The list comes first: the form opens on New routine,
  // takes the focus, and gives it back to the button when it closes.
  await page.goto(BASE + '/automations');
  await page.getByTestId('routine-counts').waitFor();
  assert.equal(await page.getByTestId('routine-form').count(), 0, 'the form is closed at first');
  await page.getByTestId('routine-new').click();
  await page.getByTestId('routine-form').waitFor();
  await until(async () => page.getByTestId('routine-name').evaluate((el) => el === document.activeElement), 'the name takes the focus');
  await page.getByTestId('routine-cancel-edit').click();
  await until(async () => (await page.getByTestId('routine-form').count()) === 0, 'Cancel closes the form');
  assert.equal(await page.getByTestId('routine-new').evaluate((el) => el === document.activeElement), true, 'focus back on New routine');
  await page.getByTestId('routine-new').click();
  // The cron line is for Custom only; typed there, a line that reads as a
  // preset keeps the field (it must not go while typed in).
  assert.equal(await page.getByTestId('routine-schedule').count(), 0, 'no cron line for Daily');
  await page.getByTestId('schedule-custom').click();
  await page.getByTestId('routine-schedule').fill('0 9 * * *');
  await page.getByTestId('routine-schedule').press('End');
  assert.equal(await page.getByTestId('routine-schedule').count(), 1, 'the cron line stays while typed in');
  assert.match(await page.getByTestId('schedule-describe').textContent(), /09:00/);
  await page.getByTestId('routine-template').selectOption('release-notes');
  assert.equal(await page.getByTestId('routine-name').inputValue(), 'Weekly release notes');
  await page.getByTestId('routine-template-desc').waitFor();
  await page.getByTestId('routine-each-run').check();
  await page.getByTestId('schedule-weekly').click();
  await page.getByTestId('schedule-weekday-5').click();
  await page.getByTestId('schedule-time').fill('16:30');
  await page.getByTestId('schedule-timezone').selectOption('Asia/Tokyo');
  assert.equal(await page.getByTestId('routine-schedule').count(), 0, 'no cron line for Weekly');
  assert.match(await page.getByTestId('schedule-describe').textContent(), /Runs every Friday at 16:30 Tokyo/);
  await page.screenshot({ path: OUT + 'automations-form.png' });
  await page.getByTestId('routine-add').click();
  const routine = page.getByTestId('routine').filter({ hasText: 'Weekly release notes' });
  await routine.waitFor();
  await until(async () => (await page.getByTestId('routine-form').count()) === 0, 'a save closes the form');
  assert.equal((await api('/api/routines')).body.routines[0].schedule, 'CRON_TZ=Asia/Tokyo 30 16 * * 5');
  assert.match(await routine.getByTestId('routine-describe').textContent(), /Runs every Friday at 16:30 Tokyo/);
  assert.match(await routine.textContent(), /New project each run/);
  assert.equal(await routine.locator('.routine-schedule code').count(), 0, 'no cron code on the row');
  assert.match(await page.getByTestId('routine-counts').textContent(), /1 active · 0 paused/);
  await routine.getByTestId('routine-edit').click();
  await page.getByTestId('routine-name').fill('Friday notes');
  await page.getByTestId('schedule-hourly').click();
  await page.getByTestId('routine-add').click();
  const edited = page.getByTestId('routine').filter({ hasText: 'Friday notes' });
  await edited.waitFor();
  assert.match(await edited.getByTestId('routine-describe').textContent(), /Runs every hour at :30/);
  const before = (await api('/api/projects')).body.projects.length;
  // The history is closed at first and stays open over the 2 s refresh,
  // which builds the rows again.
  const history = edited.getByTestId('routine-history');
  assert.equal(await history.isVisible(), false, 'history closed at first');
  await edited.getByTestId('routine-history-toggle').click();
  await history.waitFor();
  // Three answers: the rows of the first two are built by then.
  for (let i = 0; i < 3; i++) {
    await page.waitForResponse((r) => r.url().endsWith('/api/routines') && r.request().method() === 'GET');
  }
  assert.equal(await history.isVisible(), true, 'history still open after the refreshes');
  await edited.getByTestId('routine-run').click();
  await edited.locator('[data-testid="routine-run-row"][data-status="succeeded"]').waitFor({ timeout: 20_000 });
  assert.equal((await api('/api/projects')).body.projects.length, before + 1, 'a project per run');
  const runRow = edited.locator('[data-testid="routine-run-row"][data-status="succeeded"]');
  const href = await runRow.locator('a').getAttribute('href');
  assert.ok((await api('/api/projects')).body.projects.some((p) => href === `/projects/${p.id}` && p.name.startsWith('Friday notes · ')), 'history links the run project');
  await page.screenshot({ path: OUT + 'automations.png' });
  // A delete the daemon refuses says so on the row, and the routine stays
  // (#442: the list used to reload as if it had gone).
  const refuseDelete = (route) => route.request().method() === 'DELETE'
    ? route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: { code: 'CONFLICT', message: 'busy' } }) })
    : route.fallback();
  await page.route('**/api/routines/*', refuseDelete);
  await edited.getByTestId('routine-delete').click();
  await edited.getByTestId('routine-delete-confirm').click();
  await edited.locator('.error-text', { hasText: 'Could not delete' }).waitFor();
  assert.equal((await api('/api/routines')).body.routines.length, 1, 'a refused delete keeps the routine');
  // The refusal is read out, and the focus goes back to the row's Delete,
  // not to the page, as the question goes.
  assert.equal(await edited.getByTestId('routine-row-error').getAttribute('role'), 'alert');
  await until(() => edited.getByTestId('routine-delete').evaluate((el) => document.activeElement === el), 'the focus back on Delete after a refusal');
  // Cancel by keyboard gives it back there too.
  await edited.getByTestId('routine-delete').press('Enter');
  await edited.getByRole('button', { name: 'Cancel' }).press('Enter');
  await until(() => edited.getByTestId('routine-delete').evaluate((el) => document.activeElement === el), 'the focus back on Delete after Cancel');
  await page.unroute('**/api/routines/*', refuseDelete);
  // A refusal that comes while the user types in another field leaves the
  // focus there (review of #645). The DELETE is held while the form's name
  // takes the typing; the list's poll is held too, so the row asked stays.
  await until(async () => (await edited.getByTestId('routine-row-error').count()) === 0, 'a poll built the row again');
  let releaseDelete;
  const deleteGate = new Promise((r) => { releaseDelete = r; });
  let releaseList;
  const listGate = new Promise((r) => { releaseList = r; });
  const holdDelete = async (route) => {
    if (route.request().method() !== 'DELETE') return route.fallback();
    await deleteGate;
    return route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: { code: 'CONFLICT', message: 'busy' } }) });
  };
  const holdList = async (route) => { await listGate; return route.fallback(); };
  await page.route('**/api/routines', holdList);
  await page.route('**/api/routines/*', holdDelete);
  await edited.getByTestId('routine-delete').click();
  await edited.getByTestId('routine-delete-confirm').click();
  await page.getByTestId('routine-new').click();
  const routineName = page.getByTestId('routine-name');
  await until(() => routineName.evaluate((el) => el === document.activeElement), 'the name takes the focus');
  await page.keyboard.type('Half');
  releaseDelete();
  await edited.getByTestId('routine-row-error').waitFor();
  await twoFrames();
  assert.equal(await routineName.evaluate((el) => el === document.activeElement), true, 'a late refusal leaves the focus in the field typed in');
  await page.keyboard.type(' typed');
  assert.equal(await routineName.inputValue(), 'Half typed', 'the typing goes on in the field');
  releaseList();
  await page.unroute('**/api/routines/*', holdDelete);
  await page.unroute('**/api/routines', holdList);
  await page.getByTestId('routine-cancel-edit').click();
  await until(async () => (await page.getByTestId('routine-form').count()) === 0, 'Cancel closes the form');
  await edited.getByTestId('routine-delete').click();
  await edited.getByTestId('routine-delete-confirm').click();
  await until(async () => (await api('/api/routines')).body.routines.length === 0, 'routine deleted');
  results.automations = 'ok';

  // 5. Integrations.
  await page.goto(BASE + '/integrations');
  await page.getByTestId('mcp-forwarded-to').getByText('Claude Code').waitFor();
  await page.locator('[data-testid="mcp-template"][data-template="fetch"]').getByTestId('mcp-template-add').click();
  await until(async () => (await api('/api/mcp/servers')).body.servers?.some((s) => s.id === 'fetch'), 'catalog add');
  await page.getByTestId('tab-agents').click();
  assert.match(await page.getByTestId('mcp-snippet').textContent(), /^claude mcp add-json --scope user contour '/);
  await page.getByTestId('mcp-client').selectOption('cursor');
  await page.getByTestId('mcp-deeplink').waitFor();
  // While the install runs, both buttons are locked and a busy line shows.
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  await page.route('**/api/mcp/install/**', async (route) => { await held; await route.continue(); });
  await page.getByTestId('mcp-install-run').click();
  await page.getByTestId('mcp-install-busy').waitFor();
  assert.equal(await page.getByTestId('mcp-install-run').isDisabled(), true);
  assert.equal(await page.getByTestId('mcp-uninstall-run').isDisabled(), true);
  release();
  await page.getByTestId('mcp-install-result').waitFor();
  await page.unroute('**/api/mcp/install/**');
  assert.equal(await page.getByTestId('mcp-install-busy').count(), 0);
  assert.equal(await page.getByTestId('mcp-install-run').isDisabled(), false);
  assert.match(await page.getByTestId('mcp-install-result').textContent(), /^Contour is now available in Cursor\. Restart it/);
  const cursorCfg = JSON.parse(readFileSync(join(home, '.cursor', 'mcp.json'), 'utf8'));
  assert.equal(cursorCfg.mcpServers.contour.args[0], 'mcp');
  await page.screenshot({ path: OUT + 'integrations-agents.png' });
  await page.getByTestId('tab-everywhere').click();
  await page.getByTestId('copy-agent-guide').click();
  assert.match(await page.evaluate(() => navigator.clipboard.readText()), /od daemon start/);
  // MCP sign-out the daemon refuses (a token file it cannot read): the row
  // still says signed in, and why (#442: it said signed out while the
  // token was still used).
  const signedIn = { id: 'linear', transport: 'http', url: 'http://127.0.0.1:9/mcp', auth: 'oauth', oauth: { connected: true } };
  const serversRoute = (route) => route.request().method() === 'GET'
    ? route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ servers: [signedIn] }) })
    : route.fallback();
  let signOuts = 0;
  const oauthRoute = (route) => {
    if (route.request().method() !== 'DELETE') return route.fallback();
    signOuts++;
    return route.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ error: { code: 'CONFLICT', message: 'the MCP token file cannot be read' } }) });
  };
  await page.route('**/api/mcp/servers', serversRoute);
  await page.route('**/api/mcp/servers/linear/oauth', oauthRoute);
  await page.goto(BASE + '/integrations');
  const mcpRow = page.getByTestId('mcp-server');
  await mcpRow.getByTestId('mcp-sign-out').click();
  await until(async () => signOuts === 1, 'the sign-out was sent');
  await mcpRow.getByTestId('mcp-probe').getByText(/^Could not sign out: /).waitFor();
  assert.equal(await mcpRow.getByText('Signed in', { exact: true }).count(), 1, 'a refused sign-out still says signed in');
  assert.equal(await mcpRow.getByTestId('mcp-connect').count(), 0, 'a refused sign-out offers no sign-in');
  await page.unroute('**/api/mcp/servers/linear/oauth', oauthRoute);
  await page.unroute('**/api/mcp/servers', serversRoute);
  results.integrations = 'ok';

  // 6. No message center (an old /inbox link opens Projects, inbox.e2e), rail, Home recent row.
  await page.goto(BASE + '/inbox');
  await page.waitForURL(BASE + '/projects');
  results.inbox = 'redirects';
  for (const [href, testid] of [['/design-systems', 'design-systems'], ['/skills', 'skills-page'], ['/plugins', 'plugins-page'], ['/integrations', 'integrations']]) {
    await page.locator(`.sidenav a[href="${href}"]`).click();
    await page.getByTestId(testid).waitFor();
  }
  await page.goto(BASE + '/design-systems');
  await until(async () => (await page.getByTestId('ds-row').count()) > 0, 'design systems listed');
  results.rail = 'ok';
  // Home's "Continue where you left off" (#567): newest first, six at most,
  // a state chip on every card. The states come after the list: they
  // change the chips, not the cards (a rebuilt card loads its cover again).
  let releaseStates;
  const statesHeld = new Promise((r) => { releaseStates = r; });
  await page.route('**/api/project-status', async (route) => { await statesHeld; await route.continue(); });
  const coverLoads = [];
  const onCover = (req) => { if (/\/api\/projects\/[^/]+\/raw\//.test(new URL(req.url()).pathname)) coverLoads.push(req.url()); };
  page.on('request', onCover);
  await page.goto(BASE + '/');
  const recentRow = page.getByTestId('recent-projects');
  await recentRow.locator('.project-card').first().waitFor();
  const all = (await api('/api/projects')).body.projects;
  const at = new Map(all.map((p) => [p.id, p.updatedAt]));
  const shownIds = await recentRow.locator('.project-card').evaluateAll((cards) => cards.map((c) => c.dataset.project));
  assert.equal(shownIds.length, Math.min(6, all.length), 'six at most');
  const times = shownIds.map((id) => at.get(id));
  assert.ok(times.every((t, i) => i === 0 || times[i - 1] >= t), `newest first: ${times}`);
  const notShown = all.filter((p) => !shownIds.includes(p.id)).map((p) => p.updatedAt);
  assert.ok(notShown.every((t) => t <= Math.min(...times)), 'the newest are the ones shown');
  assert.equal(await page.getByTestId('recent-type-filter').count(), 0, 'the type filter is the Projects page\'s');
  // Every card that has a page has asked for it; then the states come.
  const withPage = await recentRow.locator('.project-card iframe').count();
  assert.ok(withPage > 0, 'a card with a page cover');
  await until(async () => new Set(coverLoads.map((u) => u.split('/raw/')[0])).size >= withPage, 'covers asked for');
  const coversBefore = coverLoads.length;
  const states = (await api('/api/project-status')).body.statuses || {};
  const ran = shownIds.filter((id) => states[id]);
  assert.ok(ran.length > 0, 'a card whose project ran');
  const statesCame = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/project-status');
  releaseStates();
  await statesCame;
  await until(async () => (await recentRow.locator(`[data-project="${ran[0]}"] [data-testid="project-status"]`).getAttribute('data-status')) !== 'not_started', 'the states show');
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  page.off('request', onCover);
  await page.unroute('**/api/project-status');
  assert.deepEqual(coverLoads.slice(coversBefore), [], 'the states loaded the covers again');
  for (const card of await recentRow.locator('.project-card').all()) {
    const id = await card.getAttribute('data-project');
    const chip = card.getByTestId('project-status');
    assert.equal(await chip.count(), 1, `${id}: one state chip`);
    if (!states[id]) assert.equal(await chip.getAttribute('data-status'), 'not_started', `${id}: never ran`);
  }
  results.homeRecent = 'ok';

  // 7. Vietnamese strings on the new screens.
  await fetch(BASE + '/api/app-config', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'vi' }) });
  await page.goto(BASE + '/projects');
  await page.getByTestId('project-search').waitFor();
  assert.equal(await page.getByTestId('project-search').getAttribute('placeholder'), 'Tìm project, cuộc trò chuyện, tin nhắn…');
  await page.locator('[data-testid="project-status"][data-status="awaiting_input"]', { hasText: 'Chờ phản hồi' }).waitFor();
  // A refused ZIP import reads whole in Vietnamese, the limit kept: no
  // English reason after the Vietnamese prefix (#441).
  const tooMany = Object.fromEntries(Array.from({ length: 5001 }, (_, i) => [`p${i}.html`, '']));
  await page.getByTestId('import-zip-input').setInputFiles({ name: 'Quá nhiều.zip', mimeType: 'application/zip', buffer: zip(tooMany) });
  const importAlert = page.locator('.error-text[role="alert"]', { hasText: 'Import lỗi' });
  await importAlert.waitFor();
  assert.equal(await importAlert.innerText(), 'Import lỗi: File ZIP có hơn 5000 file.');
  await fetch(BASE + '/api/app-config', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'en' }) });
  results.vietnamese = 'ok';

  // 8. Light and dark screenshots of the new screens.
  for (const scheme of ['light', 'dark']) {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: scheme });
    await ctx.route('**/*', (route) => {
      const url = new URL(route.request().url());
      const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol);
      return local ? route.continue() : route.abort();
    });
    const p = await ctx.newPage();
    const shot = async (name, go) => {
      await go(p);
      await sleep(400);
      await p.screenshot({ path: join(SHOTS, `${name}-${scheme}.png`) });
    };
    await shot('projects-grid', async (p) => { await p.goto(BASE + '/projects'); await p.getByTestId('view-grid').click(); await p.getByTestId('project-card').first().waitFor(); });
    await shot('projects-list', async (p) => { await p.getByTestId('view-list').click(); await p.getByTestId('project-list').waitFor(); });
    await shot('projects-search', async (p) => { await p.getByTestId('view-grid').click(); await p.getByTestId('project-search').fill('tea'); await p.getByTestId('search-hits').waitFor(); });
    await shot('projects-select', async (p) => { await p.getByTestId('project-search').fill(''); await p.getByTestId('project-card-menu').first().click(); await p.getByTestId('project-select-item').first().click(); await p.getByTestId('selection-bar').waitFor(); });
    await shot('new-project-panel', async (p) => { await p.reload(); await p.getByTestId('new-project').click(); await p.getByTestId('new-project-panel').waitFor(); });
    await shot('new-project-media', async (p) => { await p.getByTestId('panel-tab-media').click(); await p.getByTestId('panel-surface-video').click(); });
    await shot('project-instructions', async (p) => { await p.keyboard.press('Escape'); await p.reload(); await p.getByTestId('project-card-menu').first().click(); await p.getByTestId('project-instructions').first().click(); await p.getByTestId('instructions-dialog').waitFor(); });
    await shot('settings', async (p) => { await p.goto(BASE + '/settings'); await p.getByTestId('agent-test').waitFor(); });
    await shot('settings-api', async (p) => { await p.getByTestId('mode-api').click(); await p.getByTestId('byok-form').waitFor(); });
    await shot('settings-notifications', async (p) => { await p.goto(BASE + '/settings#settings-notifications'); await p.getByTestId('notifications').scrollIntoViewIfNeeded(); });
    await shot('settings-locations', async (p) => { await p.getByTestId('locations').scrollIntoViewIfNeeded(); });
    await shot('settings-elsewhere', async (p) => { await p.getByTestId('settings-elsewhere').scrollIntoViewIfNeeded(); });
    await shot('settings-about', async (p) => { await p.getByTestId('about').scrollIntoViewIfNeeded(); });
    await shot('automations', async (p) => { await p.goto(BASE + '/automations'); await p.getByTestId('routine-counts').waitFor(); });
    await shot('automations-form', async (p) => { await p.getByTestId('routine-new').click(); await p.getByTestId('schedule-weekly').click(); });
    await shot('integrations', async (p) => { await p.goto(BASE + '/integrations'); await p.getByTestId('mcp-catalog').waitFor(); });
    await shot('integrations-agents', async (p) => { await p.getByTestId('tab-agents').click(); await p.getByTestId('mcp-snippet').waitFor(); });
    await shot('integrations-everywhere', async (p) => { await p.getByTestId('tab-everywhere').click(); await p.getByTestId('use-everywhere').waitFor(); });
    await shot('design-systems', async (p) => { await p.goto(BASE + '/design-systems'); await p.getByTestId('ds-row').first().waitFor(); });
    await shot('skills', async (p) => { await p.goto(BASE + '/skills'); await p.getByTestId('skills-page').waitFor(); });
    await shot('plugins', async (p) => { await p.goto(BASE + '/plugins'); await p.getByTestId('plugins-page').waitFor(); });
    await shot('home-recent', async (p) => { await p.goto(BASE + '/'); await p.getByTestId('recent-projects').scrollIntoViewIfNeeded(); });
    await fetch(BASE + '/api/app-config', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ onboardingCompleted: false }) });
    await shot('onboarding', async (p) => { await p.goto(BASE + '/onboarding'); await p.locator('[data-testid="onboarding-test"] [data-ok="true"]').waitFor({ timeout: 20_000 }); });
    await shot('onboarding-byok', async (p) => { await p.getByTestId('onboarding-byok').click(); await p.getByTestId('byok-form').waitFor(); });
    await fetch(BASE + '/api/app-config', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ onboardingCompleted: true }) });
    await ctx.close();
  }
  results.screenshots = SHOTS;

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(' | ')}`);
  assert.deepEqual(external, [], `external requests: ${external.join(', ')}`);
  assert.ok(providerSeen.length > 0, 'the fake provider was called');
  results.externalRequests = 0;
  log('PASS', JSON.stringify(results));
} catch (e) {
  log('FAIL', e.stack || e);
  await browser?.contexts()[0]?.pages()[0]?.screenshot({ path: OUT + 'failure.png' }).catch(() => {});
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  daemon.kill('SIGTERM');
  provider.close();
  await new Promise((r) => daemon.once('exit', r)).catch(() => {});
  for (const dir of [data, home, locationDir]) {
    if (existsSync(dir)) rmSync(dir, { recursive: true, force: true });
  }
}
