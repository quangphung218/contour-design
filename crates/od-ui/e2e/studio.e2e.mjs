// UI e2e (spec 5.7 M3, wave 2) against the real daemon (`od daemon start`)
// whose only agent is the mock `claude` CLI in ./mock-agent: onboarding →
// brief → streamed text → the agent writes index.html → preview → second
// turn reloads the preview → question form → plan pill, queue, steer, stop →
// history after reload → preview comments sent with a turn → deck viewer
// (next, thumbnails, notes, present, Esc) → quick switcher and tabs → run
// status, next steps, files panel, code view, zoom, command palette and
// shortcuts help →
// version restore → fork → export and handoff → open folder → session mode,
// memory, side chat, conversation export, Design Jury → terminal tab (echo,
// top, vim, reattach, close) → routine run by the mock agent → MCP stdio server →
// settings and Vietnamese → preview tools (lint, deliverable check, palette,
// tweaks, inspect, text edit, drawn annotation) → Ask-mode warning. Every
// request leaving loopback is blocked and fails the test.
//
// Run through ./run.sh (builds the bundle and `od` first).

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { toggleHistory } from './studio-bar.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_PORT || 17461);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e]', ...a);

async function waitHealthy() {
  for (let i = 0; i < 100; i++) {
    try {
      const r = await fetch(`${BASE}/api/health`);
      if (r.ok) return;
    } catch {}
    await sleep(100);
  }
  throw new Error('daemon did not become healthy');
}

/** Polls `fn` every 20 ms until truthy; returns the time it became truthy. */
async function until(fn, label, timeout = 10_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return Date.now();
    await sleep(20);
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

/** The box of `locator` once it is laid out: `boundingBox()` is null until
 * the element is attached and visible, which lags a click under load. */
async function boxOf(locator, label) {
  let box = null;
  await until(async () => (box = await locator.boundingBox()) && box.width > 0 && box.height > 0, label);
  return box;
}

const data = mkdtempSync(join(tmpdir(), 'od-e2e-'));
mkdirSync(OUT, { recursive: true });
// Only the mock agent and system tools on PATH, so a real claude/codex on
// this machine is never detected or launched.
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  // `true` stands in for Finder/xdg-open so handoff never opens a window.
  // SHELL: terminal tabs run a plain sh, not the developer's own rc files.
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const results = {};

try {
  await waitHealthy();
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1360, height: 860 }, acceptDownloads: true });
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
  const runBodies = [];
  const page = await context.newPage();
  // Wasm panics surface as a console "panicked at" plus a pageerror.
  const pageErrors = [];
  page.on('pageerror', (e) => {
    pageErrors.push(e.message);
    log('page error:', e.message);
  });
  page.on('console', (m) => {
    if (m.type() !== 'error') return;
    if (m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 500));
    log('console error:', m.text().slice(0, 2000));
  });
  page.on('request', (req) => {
    if (req.method() === 'POST' && new URL(req.url()).pathname === '/api/runs') runBodies.push(req.postDataJSON());
  });

  // 1. First run goes to onboarding; the (mock) claude agent is preselected.
  await page.goto(BASE + '/');
  await page.waitForURL('**/onboarding');
  await page.locator('[data-agent="claude"].active').waitFor();
  assert.equal(await page.locator('[data-agent="codex"][role="radio"]').count(), 0, 'unavailable agent can be picked');
  await page.getByTestId('onboarding-continue').click();
  await page.waitForURL(BASE + '/');
  results.onboarding = 'ok';

  // 2. Pickers list bundled design systems and per-chip templates; brief +
  // Enter creates the project and opens the Studio.
  await until(async () => (await page.locator('[data-testid="design-system"] option').count()) > 1, 'design systems');
  await until(async () => (await page.locator('[data-testid="template"] option').count()) > 1, 'prototype templates');
  // A brand-named system carries the trademark note in the picker too.
  assert.match(await page.locator('[data-testid="design-system"] option[value="airbnb"]').getAttribute('title'), /Not affiliated with or endorsed by Airbnb/);
  assert.equal(await page.locator('[data-testid="design-system"] option[value="minimal"]').getAttribute('title'), null);
  // Nothing picked yet: the picker still says its whole label on hover.
  assert.equal(await page.locator('[data-testid="design-system"]').getAttribute('title'), 'No design system');
  // QA-111: at 1440 (and this test's 1360) the two pickers show their whole
  // name, with the composer's controls still on one row.
  const pickerFit = (id) => page.getByTestId(id).evaluate((e) => {
    const cs = getComputedStyle(e);
    const ctx = document.createElement('canvas').getContext('2d');
    ctx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
    const text = e.options[e.selectedIndex].text;
    const room = e.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
    return { text, need: Math.ceil(ctx.measureText(text).width), room: Math.floor(room) };
  });
  const barRows = () => page.locator('.composer-bar > :visible').evaluateAll((els) => new Set(els.map((e) => { const r = e.getBoundingClientRect(); return Math.round((r.top + r.bottom) / 2 / 16); })).size);
  for (const width of [1440, 1360]) {
    await page.setViewportSize({ width, height: 900 });
    for (const id of ['design-system', 'template']) {
      const fit = await pickerFit(id);
      assert.ok(fit.need <= fit.room, `${width}: ${id} "${fit.text}" needs ${fit.need}px, has ${fit.room}px`);
    }
    assert.equal(await barRows(), 1, `${width}: composer controls on one row`);
  }
  await page.setViewportSize({ width: 1360, height: 860 });
  results.pickers = {
    designSystems: (await page.locator('[data-testid="design-system"] option').count()) - 1,
    prototypeTemplates: (await page.locator('[data-testid="template"] option').count()) - 1,
  };
  // 2b. The template select follows the gallery, also after a hand pick
  // (an option picked by hand ignores the `selected` attribute).
  const tplOptions = page.locator('[data-testid="template"] option');
  const tplA = await tplOptions.nth(1).getAttribute('value');
  const tplB = await tplOptions.nth(2).getAttribute('value');
  const cards = page.getByTestId('template-card');
  await page.getByTestId('template').selectOption(tplA);
  await cards.nth(1).click();
  assert.equal(await page.getByTestId('template').inputValue(), tplB);
  await cards.nth(0).click();
  assert.equal(await page.getByTestId('template').inputValue(), tplA, 'select shows the template that will be sent');
  assert.equal(await cards.nth(0).getAttribute('aria-pressed'), 'true');
  await page.getByTestId('template').selectOption('');
  assert.equal(await cards.nth(0).getAttribute('aria-pressed'), 'false');
  results.templatePicker = 'ok';

  // 2c. Finding a deck template: the title names "a slide deck"; search,
  // purpose chips and the brief's suggestions narrow the long list; a
  // card shows its short name with the long one under it.
  const deckChip = page.locator('[data-testid="chip"][data-chip="deck"]');
  await deckChip.click();
  await page.getByTestId('home-title').getByText('Let’s create a slide deck').waitFor();
  const grid = page.getByTestId('template-grid');
  const gridCards = grid.getByTestId('template-card');
  const search = page.getByTestId('home-tpl-search');
  await search.waitFor();
  await until(async () => (await gridCards.count()) === 8, 'deck gallery shows 8');
  const showAll = page.getByTestId('home-show-all');
  const deckTotal = Number((await showAll.innerText()).match(/\d+/)[0]);
  assert.ok(deckTotal > 60, `deck templates: ${deckTotal}`);
  // One count on the head: the library link has none (no "72" next to "185").
  assert.equal(await page.getByTestId('home-all-templates').innerText(), 'Template library');
  const ids = () => gridCards.evaluateAll((els) => els.map((e) => e.dataset.id));
  // Search: every word, any order; the whole match list, no Show all.
  await search.fill('menu launch');
  await until(async () => (await ids()).includes('deck-menu-cards'), 'search finds the menu deck');
  assert.ok((await gridCards.count()) < 8, 'search narrows the grid');
  assert.equal(await showAll.count(), 0, 'Show all hides while filtering');
  await search.fill('zzzz-no-such-template');
  await page.getByTestId('template-no-match').waitFor();
  await page.getByTestId('template-no-match').getByRole('button').click();
  assert.equal(await search.inputValue(), '');
  await until(async () => (await gridCards.count()) === 8, 'filters cleared');
  // Clear filters goes with the empty grid: focus moves to the search box,
  // not to the page, by mouse and by keyboard, wide and on a phone.
  const focusedTestid = () => page.evaluate(() => document.activeElement?.dataset?.testid || document.activeElement?.tagName);
  assert.equal(await focusedTestid(), 'home-tpl-search', 'focus after Clear filters (click)');
  await search.fill('zzzz-no-such-template');
  await page.getByTestId('template-no-match').getByRole('button').focus();
  await page.keyboard.press('Enter');
  await until(async () => (await gridCards.count()) === 8, 'filters cleared by keyboard');
  assert.equal(await focusedTestid(), 'home-tpl-search', 'focus after Clear filters (Enter)');
  await page.setViewportSize({ width: 390, height: 844 });
  await search.fill('zzzz-no-such-template');
  await page.getByTestId('template-no-match').getByRole('button').click();
  await until(async () => (await search.inputValue()) === '', 'filters cleared at 390');
  assert.equal(await focusedTestid(), 'home-tpl-search', 'focus after Clear filters at 390 px');
  await page.setViewportSize({ width: 1360, height: 860 });
  // Purpose chips: Pitch shows the pitch decks, a second click clears it.
  const pitch = page.locator('[data-testid="purpose-chip"][data-purpose="pitch"]');
  assert.ok((await page.getByTestId('purpose-chip').count()) >= 6, 'All + purposes');
  await pitch.click();
  assert.equal(await pitch.getAttribute('aria-pressed'), 'true');
  await until(async () => (await ids()).includes('ib-pitch-book'), 'pitch decks');
  assert.ok(!(await ids()).includes('deck-postmortem-redline'), 'an incident review is not a pitch');
  const pitchIds = await ids();
  await search.fill('series');
  await until(async () => {
    const got = await ids();
    return got.includes('html-ppt-zhangzara-bold-poster') && got.length < pitchIds.length
      && got.every((id) => pitchIds.includes(id));
  }, 'search within the purpose');
  await search.fill('');
  await pitch.click();
  assert.equal(await pitch.getAttribute('aria-pressed'), 'false');
  await until(async () => (await gridCards.count()) === 8, 'purpose cleared');
  // The short name on the card, the role-play name under it.
  await showAll.click();
  const coral = grid.locator('[data-id="html-ppt-zhangzara-coral"]');
  assert.equal(await coral.locator('.template-name').innerText(), 'Coral · Growth campaign');
  assert.equal(await coral.locator('.template-desc').innerText(), 'Plan a Community-Growth Campaign like a Head of Growth');
  await showAll.click();
  // The brief suggests three at most, best first; a suggestion picks.
  const suggestions = page.getByTestId('template-suggestions');
  // 2b's picks left a template's example prompt in the brief.
  await page.getByTestId('brief').fill('');
  await until(async () => (await suggestions.count()) === 0, 'no brief, no suggestions');
  await page.getByTestId('brief').fill('Seasonal menu launch for our cafe');
  await suggestions.waitFor();
  const suggested = suggestions.getByTestId('template-card');
  assert.ok((await suggested.count()) <= 3);
  assert.equal(await suggested.first().getAttribute('data-id'), 'deck-menu-cards');
  const rowBefore = await suggested.evaluateAll((els) => els.map((e) => e.dataset.id));
  await suggested.first().click();
  assert.equal(await page.getByTestId('template').inputValue(), 'deck-menu-cards');
  // The row a pick was made in stays as it was, the card marked picked.
  assert.deepEqual(await suggested.evaluateAll((els) => els.map((e) => e.dataset.id)), rowBefore);
  assert.equal(await suggested.first().getAttribute('aria-pressed'), 'true');
  // A filter hides the suggestions; clearing it brings them back.
  await search.fill('menu');
  await until(async () => (await suggestions.count()) === 0, 'suggestions hide while searching');
  await search.fill('');
  await suggestions.waitFor();
  // A pick from the grid: no row shows up over it (it would push the grid
  // under the pointer); Default template brings the suggestions back.
  await gridCards.nth(1).click();
  await until(async () => (await suggestions.count()) === 0, 'no suggestions over a grid pick');
  await page.getByTestId('template').selectOption('');
  await suggestions.waitFor();
  // Gone with the brief; back to Prototype for the next steps.
  await page.getByTestId('brief').fill('');
  await until(async () => (await suggestions.count()) === 0, 'suggestions go with the brief');
  await page.locator('[data-testid="chip"][data-chip="prototype"]').click();
  await page.getByTestId('home-title').getByText('Let’s create a prototype').waitFor();
  results.templateFinder = 'ok';

  const brief = 'A landing page for a tea shop';
  await page.getByTestId('brief').fill(brief);
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  const projectUrl = page.url();

  // 3. Streamed text shows up in the assistant message.
  const assistant = page.getByTestId('assistant-msg');
  await assistant.first().getByText(`Turn 1. Working on: ${brief}`).waitFor();
  await assistant.first().getByText('Wrote index.html (v1).', { exact: false }).waitFor().catch(async () => {
    await assistant.first().locator('code', { hasText: 'index.html' }).waitFor();
  });
  results.textStream = 'ok';
  assert.equal(runBodies[0].agentId, 'claude');
  assert.equal(runBodies[0].message, brief);

  // 4. Preview shows the file the agent wrote.
  const frame = page.frameLocator('[data-testid="preview"]');
  await frame.locator('#title', { hasText: 'Mock page v1' }).waitFor();
  await page.locator('.tab.active', { hasText: 'index.html' }).waitFor();
  // One file: the file column stays closed, Files says 1 (#566).
  await until(async () => /1\s*$/.test(await page.getByTestId('show-files').innerText()), 'Files 1');
  assert.equal(await page.getByTestId('files-panel').count(), 0, 'file column open for 1 file');
  results.preview = 'ok';
  await page.screenshot({ path: OUT + 'studio-light.png' });

  // 5. Second turn: same conversation, preview reloads within 1 s of the write.
  await until(async () => (await assistant.first().getAttribute('data-state')) === 'succeeded', 'turn 1 end');
  await page.getByTestId('composer').fill('make it darker');
  await page.getByTestId('composer').press('Enter');
  const second = assistant.nth(1);
  const written = await until(async () => (await second.locator('.tool.ok').count()) > 0, 'turn 2 write');
  const shown = await until(
    async () => (await frame.locator('#title').textContent({ timeout: 50 })) === 'Mock page v2',
    'preview v2',
  );
  results.previewReloadMs = Math.max(0, shown - written);
  assert.ok(results.previewReloadMs <= 1000, `preview reload took ${results.previewReloadMs} ms`);
  await second.getByText('Turn 2. Working on: make it darker').waitFor();
  assert.ok(runBodies[1].conversationId, 'turn 2 sends the conversation id');
  results.secondTurn = 'ok';

  // 6. Question form renders, validates required fields, submits answers.
  await until(async () => (await second.getAttribute('data-state')) === 'succeeded', 'turn 2 end');
  await page.getByTestId('composer').fill('ask me a form');
  await page.getByTestId('composer').press('Enter');
  const form = page.getByTestId('question-form');
  await form.waitFor();
  await until(async () => !(await form.getByTestId('qform-submit').isDisabled()), 'form enabled');
  await form.getByTestId('qform-submit').click();
  await form.getByText('Please answer: Platform').waitFor();
  await form.getByText('Desktop', { exact: true }).click();
  await form.locator('input[placeholder="Who is it for?"]').fill('tea lovers');
  await form.getByTestId('qform-submit').click();
  await page.locator('.msg.user.answers', { hasText: 'Platform: Desktop' }).waitFor();
  assert.equal(
    runBodies[3].message,
    '[form answers — discovery]\n- Platform: Desktop\n- Audience: tea lovers',
  );
  await assistant.nth(3).getByText('Turn 4. Working on: [form answers — discovery]').waitFor();
  results.questionForm = 'ok';

  // 7. Plan pill, queue, steer, stop; after a Stop the queue waits for
  // Send or Discard instead of starting a run (UI-003).
  await until(async () => (await assistant.nth(3).getAttribute('data-state')) === 'succeeded', 'turn 4 end');
  await page.getByTestId('composer').fill('slow plan please');
  await page.getByTestId('composer').press('Enter');
  // One place shows the run's progress and clock: the process line. The
  // status line is only read out, and the plan pill waits for that line
  // to scroll out of view.
  const planLine = assistant.nth(4).getByTestId('process-summary');
  await planLine.getByText(/^Step 2 of 3 · Writing the page · \d+:\d\d$/).waitFor();
  const drawn = (el) => el.evaluate((e) => e.getBoundingClientRect().width > 1);
  assert.equal(await drawn(assistant.nth(4).getByTestId('run-state')), false, 'status line not shown twice');
  assert.equal(await page.getByTestId('plan-pill').count(), 0, 'no pill beside the line in view');
  results.planPill = 'ok';
  await page.getByTestId('composer').fill('steer me');
  await page.getByTestId('composer').press('Enter');
  await page.getByTestId('composer').fill('after stop');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await page.getByTestId('queued').count()) === 2, 'two queued');
  await page.getByTestId('queued').first().getByTestId('steer').click();
  await assistant.nth(4).getByText('Steered: steer me').waitFor();
  await until(async () => (await page.getByTestId('queued').count()) === 1, 'steered item left the queue');
  results.queueSteer = 'ok';
  await page.getByTestId('stop').click();
  await until(async () => (await assistant.nth(4).getAttribute('data-state')) === 'canceled', 'canceled state');
  await assistant.nth(4).getByText('Stopped').waitFor();
  await page.getByTestId('queue-held').getByText('1 message waiting').waitFor();
  await page.getByTestId('queue-held-hint').getByText('the turn before was stopped').waitFor();
  await sleep(1500);
  assert.equal(await assistant.count(), 5, 'Stop must not send the queue');
  assert.equal(await page.getByTestId('queued').count(), 1);
  await page.getByTestId('queue-send').click();
  await assistant.nth(5).getByText('Turn 5. Working on: after stop').waitFor();
  await until(async () => (await assistant.nth(5).getAttribute('data-state')) === 'succeeded', 'queued turn end');
  assert.equal(await page.getByTestId('queued').count(), 0);
  results.stop = 'ok';

  // 8. Reload: history comes back from the conversation.
  await page.reload();
  await until(async () => (await assistant.count()) === 6, 'history restored');
  assert.equal(await assistant.nth(4).getAttribute('data-state'), 'canceled');
  await frame.locator('#title', { hasText: 'Mock page v5' }).waitFor();
  results.history = 'ok';

  // 9. Comment on the preview; it rides along with the next turn.
  await page.getByTestId('comment-mode').click();
  await page.waitForTimeout(150);
  await frame.locator('#title').click();
  await page.getByTestId('comment-note').fill('Make the title green');
  await page.getByTestId('comment-add').click();
  await page.getByTestId('comment-chip').getByText('Make the title green').waitFor();
  assert.doesNotMatch(await page.getByTestId('comment-chip').first().innerText(), / :/, 'space before the colon');
  await page.getByTestId('comment-pin').first().waitFor();
  // The chips say the comment waits for the next message, with a Send
  // that sends the composer's message; comment mode stays on till then.
  const chipsHead = page.getByTestId('comment-chips-head');
  assert.match(await chipsHead.innerText(), /1 comment goes with your next message/);
  assert.equal(await page.getByTestId('comment-mode').getAttribute('aria-pressed'), 'true');
  await page.getByTestId('composer').fill('apply comments');
  await chipsHead.getByTestId('comment-chips-send').click();
  await assistant.nth(6).getByText('Saw preview comments.').waitFor();
  // Sent: comment mode is off, the composer is empty.
  await until(async () => (await page.getByTestId('comment-mode').getAttribute('aria-pressed')) === 'false', 'comment mode off after send');
  assert.equal(await page.getByTestId('composer').inputValue(), '');
  const withComments = runBodies[runBodies.length - 1];
  assert.equal(withComments.message, 'apply comments');
  assert.equal(withComments.commentAttachments.length, 1);
  assert.equal(withComments.commentAttachments[0].comment, 'Make the title green');
  assert.equal(withComments.commentAttachments[0].filePath, 'index.html');
  assert.match(withComments.commentAttachments[0].selector, /h1/);
  await until(async () => (await page.getByTestId('comment-chip').count()) === 0, 'chip cleared after send');
  await until(async () => (await assistant.nth(6).getAttribute('data-state')) === 'succeeded', 'turn 7 end');
  results.comments = 'ok';

  // 10. Deck viewer: counter, next, thumbnails, notes, present, Esc.
  await page.getByTestId('composer').fill('make a deck');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await assistant.nth(7).getAttribute('data-state')) === 'succeeded', 'deck turn end');
  // The run wrote deck.html, not index.html: the deck opens in its own tab
  // and no "did not update the entry file" warning shows.
  await page.locator('.tab.active', { hasText: 'deck.html' }).waitFor();
  await sleep(300);
  assert.equal(await page.getByTestId('deliverable-warning').count(), 0, 'entry warning after a run that wrote another page');
  // Let the watcher's file-changed (200 ms debounce) land before driving the
  // deck, or it reloads the frame mid-navigation.
  await sleep(800);
  await page.locator('.tab', { hasText: 'deck.html' }).locator('.tab-name').click();
  const counter = page.getByTestId('deck-counter');
  await until(async () => (await counter.textContent()) === '1 / 3', 'deck ready 1/3');
  await page.getByTestId('deck-next').click();
  await until(async () => (await counter.textContent()) === '2 / 3', 'deck next 2/3');
  await frame.getByRole('heading', { name: 'Slide two' }).waitFor();
  // A deck lays out at its 1920×1080 design size and is scaled to the
  // pane, so a narrow pane shows the same slide, smaller.
  assert.deepEqual(await frame.locator('body').evaluate(() => [innerWidth, innerHeight]), [1920, 1080]);
  const slideBox = await page.getByTestId('preview').boundingBox();
  assert.ok(Math.abs(slideBox.width / slideBox.height - 16 / 9) < 0.01, `slide shown ${slideBox.width}×${slideBox.height}`);
  // On a phone the slide sits at the top of the stage, by the deck bar,
  // not in the middle of the empty space below it.
  {
    const viewport = page.viewportSize();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByTestId('pane-preview').click();
    await until(async () => (await page.getByTestId('preview').boundingBox())?.width < 390, 'slide fits 390');
    const stage = await page.locator('.preview-stage').boundingBox();
    const slide = await page.getByTestId('preview').boundingBox();
    assert.ok(slide.y - stage.y <= 12, `slide ${slide.y - stage.y}px below the stage top at 390`);
    // Two rows at most: the arrows, then Notes and Present beside the
    // chat button (#400 review: 145 px, 3 rows).
    const deckBar = await page.getByTestId('deck-bar').boundingBox();
    assert.ok(deckBar.height <= 110, `the deck bar is ${deckBar.height} px high at 390`);
    await page.setViewportSize(viewport);
  }
  assert.equal(await page.getByTestId('deck-thumb').count(), 3);
  await page.getByTestId('deck-notes').click();
  await page.getByTestId('speaker-notes').getByText('Notes for slide two').waitFor();
  await page.getByTestId('deck-thumb').nth(0).click();
  await until(async () => (await counter.textContent()) === '1 / 3', 'thumbnail goes to slide 1');
  await page.getByTestId('deck-present').click();
  await until(async () => (await page.getByTestId('preview-pane').getAttribute('class')).includes('presenting'), 'present mode');
  // The slide has the window: no bar over it (#566 put the tabs, History
  // and Export in one bar), no caption under it.
  for (const id of ['tabs', 'history', 'export', 'frame-caption']) {
    assert.equal(await page.getByTestId(id).isVisible(), false, `${id} shown while presenting`);
  }
  await page.keyboard.press('End');
  await until(async () => (await counter.textContent()) === '3 / 3', 'End in present mode');
  await page.screenshot({ path: OUT + 'deck-present.png' });
  await page.keyboard.press('Escape');
  await until(async () => !(await page.getByTestId('preview-pane').getAttribute('class')).includes('presenting'), 'Esc leaves present');
  // Esc pressed inside the deck reaches the host through the bridge.
  await page.getByTestId('deck-present').click();
  await frame.locator('body').press('Escape');
  await until(async () => !(await page.getByTestId('preview-pane').getAttribute('class')).includes('presenting'), 'Esc from the frame');
  // The same file rewritten as a page is no longer laid out as a slide.
  {
    const pid = new URL(page.url()).pathname.split('/').pop();
    const write = (content) => fetch(`${BASE}/api/projects/${pid}/files`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name: 'deck.html', content }) });
    const deckHtml = await (await fetch(`${BASE}/api/projects/${pid}/raw/deck.html`)).text();
    await write('<!doctype html><h1>Not a deck any more</h1>');
    await frame.getByRole('heading', { name: 'Not a deck any more' }).waitFor();
    await until(async () => (await frame.locator('body').evaluate(() => innerWidth)) !== 1920, 'a page that was a deck reflows');
    await write(deckHtml);
    // Back as a deck, on the slide the user was on (3, End above): live
    // reload keeps it. "1 / 3" shows only for the ~80 ms before the
    // bridge restores that slide, which a poll may or may not catch.
    await until(async () => (await counter.textContent()) === '3 / 3', 'deck again on 3/3');
    await until(async () => (await frame.locator('body').evaluate(() => `${innerWidth}×${innerHeight}`)) === '1920×1080', 'a deck again lays out as a slide');
  }
  results.deck = 'ok';

  // 11. Quick switcher and tabs.
  assert.equal(await page.getByTestId('tab').count(), 2);
  await page.keyboard.press('Control+p');
  await page.getByTestId('quick-switcher').waitFor();
  await page.getByTestId('switcher-input').fill('idx');
  assert.equal((await page.getByTestId('switcher-item').first().textContent()).startsWith('index.html'), true);
  await page.getByTestId('switcher-input').press('Enter');
  await until(async () => (await page.getByTestId('quick-switcher').count()) === 0, 'switcher closed');
  await page.locator('.tab.active', { hasText: 'index.html' }).waitFor();
  await page.keyboard.press('Control+2');
  await page.locator('.tab.active', { hasText: 'deck.html' }).waitFor();
  await page.keyboard.press('Control+w');
  await until(async () => (await page.getByTestId('tab').count()) === 1, 'Ctrl+W closed a tab');
  await page.locator('.tab.active', { hasText: 'index.html' }).waitFor();
  // A Mac's delete key is Backspace: on a focused tab it closes it, as
  // Delete does (QA-093).
  await page.keyboard.press('Control+p');
  await page.getByTestId('switcher-input').fill('deck');
  await page.getByTestId('switcher-input').press('Enter');
  await page.locator('.tab.active', { hasText: 'deck.html' }).waitFor();
  await page.locator('.tab.active .tab-name').focus();
  await page.keyboard.press('Backspace');
  await until(async () => (await page.getByTestId('tab').count()) === 1, 'Backspace closed the focused tab');
  await page.locator('.tab.active', { hasText: 'index.html' }).waitFor();
  results.quickSwitcher = 'ok';

  // 11b. Run status and next steps, files panel, code view, zoom, then the
  // command palette (Ctrl/Cmd+K) and the shortcuts help (?).
  assert.equal(await assistant.last().getByTestId('run-state').getAttribute('data-phase'), 'done');
  // One result line: the file named on the Done line, with Open beside it.
  await assistant.last().getByTestId('next-steps').getByTestId('next-comment').waitFor();
  assert.match(await assistant.last().getByTestId('run-state').innerText(), /Done\s+deck\.html/);
  assert.equal(await assistant.last().getByTestId('turn-files').count(), 0, 'no card for the one file');
  assert.equal(await assistant.last().getByTestId('next-open').count(), 0, 'Open is on the Done line');
  await assistant.last().getByTestId('turn-file-open').waitFor();
  // The preview's top at 1440: at most 20 controls in its first 140 px
  // (40 in the window, 20 in the preview's tool row before, designer
  // audit 30/11), and the slide controls under the slide, not a third bar.
  {
    const viewport = page.viewportSize();
    await page.setViewportSize({ width: 1440, height: 900 });
    // Open on the Done line shows the deck the turn wrote.
    await assistant.last().getByTestId('turn-file-open').click();
    await page.locator('[data-testid="tab"].active', { hasText: 'deck.html' }).waitFor();
    await page.getByTestId('deck-bar').waitFor();
    const top = await page.evaluate(() => {
      const pane = document.querySelector('[data-testid=preview-pane]');
      const paneTop = pane.getBoundingClientRect().top;
      return [...pane.querySelectorAll('button, a, select, [role=radio], [role=tab]')].filter((e) => {
        const r = e.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && r.top < paneTop + 140;
      }).map((e) => e.dataset.testid || e.getAttribute('aria-label') || e.textContent.trim());
    });
    assert.ok(top.length <= 20, `${top.length} controls in the preview's top 140 px: ${top.join(', ')}`);
    const [bar, body] = await Promise.all([page.getByTestId('deck-bar').boundingBox(), page.locator('.preview-body').boundingBox()]);
    assert.ok(bar.y >= body.y + body.height - 1, 'the deck bar sits under the slide');
    // Edit ▾ from the keyboard: the first tool takes the focus, Esc
    // closes the menu only and gives the focus back to its button.
    await page.getByTestId('edit-menu').focus();
    await page.keyboard.press('Enter');
    await until(async () => (await page.evaluate(() => document.activeElement?.dataset?.testid)) === 'inspect-mode', 'the first tool focused');
    await page.keyboard.press('ArrowDown');
    assert.equal(await page.evaluate(() => document.activeElement?.dataset?.testid), 'edit-mode');
    await page.keyboard.press('Escape');
    await page.getByTestId('edit-menu-list').waitFor({ state: 'detached' });
    await until(async () => (await page.evaluate(() => document.activeElement?.dataset?.testid)) === 'edit-menu', 'focus back on Edit');
    // ⋯ from the keyboard: Down goes past the palette to the screenshots
    // (#400 review: it stopped on the palette), whose name shows whole.
    await page.getByTestId('tool-more').focus();
    await page.keyboard.press('Enter');
    const panel = page.getByTestId('tool-more-panel');
    await panel.waitFor();
    // The panel takes the focus a task after it shows (focus::after_render),
    // as Edit ▾ does above: Down pressed before then stays on ⋯.
    await until(async () => panel.evaluate((el) => el.contains(document.activeElement)), 'the panel takes the focus');
    const palette = panel.getByTestId('palette');
    assert.ok(await palette.evaluate((el) => el.scrollWidth <= el.clientWidth + 1), 'the palette name is whole');
    const walked = [];
    for (let i = 0; i < 8; i++) {
      await page.keyboard.press('ArrowDown');
      walked.push(await page.evaluate(() => document.activeElement?.dataset?.testid));
    }
    assert.ok(walked.includes('screenshot-copy'), `Down reaches the screenshots: ${walked.join(', ')}`);
    assert.ok(walked.every((id, i) => i === 0 || id !== walked[i - 1]), `every Down moves on: ${walked.join(', ')}`);
    await page.keyboard.press('Escape');
    await panel.waitFor({ state: 'detached' });
    // Back to the page the steps below work on.
    await page.locator('[data-testid="tab"]', { hasText: 'index.html' }).click();
    await page.locator('[data-testid="tab"].active', { hasText: 'index.html' }).waitFor();
    await page.setViewportSize(viewport);
  }
  // The mock deck lacks a slide theme (a P0 lint finding): the first chip
  // asks to fix it, in the lint's own words.
  assert.equal((await assistant.last().getByTestId('next-fix').textContent()).trim(), 'Fix 1 issue: slide theme missing');
  await assistant.last().getByTestId('next-fix').click();
  assert.match(await page.getByTestId('composer').inputValue(), /^In `deck\.html`:\n<artifact-lint>[\s\S]*\[P0\] slide-theme-missing/);
  await page.getByTestId('composer').fill('');
  assert.equal(await assistant.first().getByTestId('next-steps').count(), 0, 'next steps only under the latest turn');
  // Ctrl+B and the bar's Files button both open and close the file column.
  await page.evaluate(() => document.activeElement?.blur());
  const filesShown = async () => (await page.getByTestId('file-tree').count()) > 0;
  const wasShown = await filesShown();
  await page.keyboard.press('Control+b');
  await until(async () => (await filesShown()) !== wasShown, 'Ctrl+B toggles the file column');
  await page.getByTestId('show-files').click();
  await until(async () => (await filesShown()) === wasShown, 'Files toggles it back');
  if (!wasShown) await page.getByTestId('show-files').click();
  await page.getByTestId('file-tree').waitFor();
  await page.getByTestId('view-code').click();
  await page.getByTestId('code-view').getByText('Mock page').waitFor();
  // Commenting from the code view goes back to the page.
  await assistant.last().getByTestId('next-comment').click();
  await until(async () => (await page.getByTestId('code-view').count()) === 0, 'comment leaves the code view');
  assert.equal(await page.getByTestId('comment-mode').getAttribute('aria-pressed'), 'true');
  await page.getByTestId('comment-mode').click();
  await frame.locator('#title').waitFor();
  // Desktop in this pane is 1280 scaled to fit (#566): + goes one step up
  // from the fit, Ctrl+0 back to it.
  const fitted = await page.getByTestId('zoom-menu').textContent();
  assert.ok(parseInt(fitted, 10) < 100, `Desktop fitted at ${fitted}`);
  await pickTool(page, 'zoom-in');
  assert.ok(parseInt(await page.getByTestId('zoom-menu').textContent(), 10) > parseInt(fitted, 10), 'zoom in');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+0');
  assert.equal(await page.getByTestId('zoom-menu').textContent(), fitted);

  const palette = async (query) => {
    // A command closes the palette on the next task: Cmd/Ctrl+K pressed
    // before that would toggle the old one shut instead of opening one.
    await until(async () => (await page.getByTestId('command-palette').count()) === 0, 'palette closed before reopening');
    await page.keyboard.press('Control+k');
    await page.getByTestId('command-palette').waitFor();
    await page.getByTestId('palette-input').fill(query);
  };
  await palette('deck.h');
  await page.getByTestId('palette-item').first().waitFor();
  assert.match(await page.getByTestId('palette-item').first().textContent(), /deck\.html/);
  await page.getByTestId('palette-input').press('Enter');
  await until(async () => (await page.getByTestId('command-palette').count()) === 0, 'palette closed');
  await page.locator('.tab.active', { hasText: 'deck.html' }).waitFor();
  await palette('theme dark');
  await page.getByTestId('palette-input').press('Enter');
  await until(async () => (await page.locator('html').getAttribute('data-theme')) === 'dark', 'dark theme from the palette');
  await palette('theme follow');
  await page.getByTestId('palette-item').first().click();
  await until(async () => (await page.locator('html').getAttribute('data-theme')) === null, 'system theme again');
  await palette('nothing-matches-this');
  await page.getByTestId('command-palette').getByText('Nothing matches').waitFor();
  await page.keyboard.press('Escape');
  await until(async () => (await page.getByTestId('command-palette').count()) === 0, 'Esc closes the palette');
  await page.keyboard.press('?');
  await page.getByTestId('shortcuts').locator('kbd', { hasText: /^(⌘|Ctrl\+)K$/ }).waitFor();
  await page.keyboard.press('Escape');
  await until(async () => (await page.getByTestId('shortcuts').count()) === 0, 'Esc closes the shortcuts');
  await palette('settings');
  await page.getByTestId('palette-input').press('Enter');
  await page.waitForURL(BASE + '/settings');
  await page.goBack();
  await frame.locator('#title').waitFor();
  await page.locator('.tab.active', { hasText: 'index.html' }).waitFor();
  results.palette = 'ok';

  // 12. Version history: restore the first AI version of index.html.
  await toggleHistory(page);
  await page.locator('[data-testid="version"][data-version="1"]').waitFor();
  // The code view of a version on view is that version's source.
  await page.locator('[data-testid="version"][data-version="1"]').getByTestId('version-view').click();
  await page.getByTestId('version-preview').waitFor();
  await page.getByTestId('view-code').click();
  await page.getByTestId('code-view').getByText('Mock page v1').waitFor();
  assert.doesNotMatch(await page.getByTestId('code-view').textContent(), /Mock page v[2-9]/);
  await page.getByTestId('view-preview').click();
  await page.getByTestId('version-preview').waitFor();
  assert.ok((await page.getByTestId('version').count()) >= 5, 'one version per turn that wrote index.html');
  await page.locator('[data-testid="version"][data-version="1"]').getByTestId('version-restore').click();
  await frame.locator('#title', { hasText: 'Mock page v1' }).waitFor();
  assert.match(readFileSync(join(data, 'projects', page.url().split('/').pop(), 'index.html'), 'utf8'), /Mock page v1/);
  await toggleHistory(page);
  results.restoreVersion = 'ok';

  // 13. Fork from the first answer into a new conversation, then go back.
  const original = await page.getByTestId('conversation').inputValue();
  await assistant.first().getByTestId('fork').click();
  await until(async () => (await page.locator('[data-testid="conversation"] option').count()) === 2, 'fork listed');
  await until(async () => (await assistant.count()) === 1, 'fork holds the first exchange');
  assert.notEqual(await page.getByTestId('conversation').inputValue(), original);
  await page.getByTestId('conversation').selectOption(original);
  await until(async () => (await assistant.count()) === 8, 'back to the original');
  results.fork = 'ok';

  // 14. Export HTML and ZIP; handoff copies a prompt and opens the folder.
  await page.getByTestId('export').click();
  const [html] = await Promise.all([page.waitForEvent('download'), page.getByTestId('export-html').click()]);
  assert.equal(html.suggestedFilename(), 'index.html');
  assert.match(readFileSync(await html.path(), 'utf8'), /Mock page v1/);
  await page.getByTestId('export').click();
  const [zip] = await Promise.all([page.waitForEvent('download'), page.getByTestId('export-zip').click()]);
  assert.equal(readFileSync(await zip.path()).subarray(0, 2).toString(), 'PK');
  await page.getByTestId('export').click();
  await page.getByTestId('handoff-copy').click();
  await page.getByTestId('export-status').getByText('Prompt copied').waitFor();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  assert.match(copied, /Start from `index\.html`/);
  await page.getByTestId('export').click();
  await page.getByTestId('handoff-open').click();
  await page.getByTestId('export-status').getByText('Folder opened').waitFor();
  results.exportHandoff = 'ok';
  // Leaving the Studio while the toast shows: its timer fires after the
  // menu is gone and must not read the disposed signals.
  await page.locator('.sidenav a[href="/projects"]').click();
  await page.waitForURL(BASE + '/projects');
  await sleep(5_500);
  assert.deepEqual(pageErrors, [], 'no wasm panic once the toast timer fires');
  results.toastAfterUnmount = 'ok';

  // 15. Project list; an existing folder opens as a project.
  await page.goto(BASE + '/projects');
  await page.locator('.project-card', { hasText: brief }).waitFor();
  const folder = mkdtempSync(join(tmpdir(), 'od-e2e-folder-'));
  writeFileSync(join(folder, 'index.html'), '<!doctype html><h1 id="title">From my folder</h1>');
  await page.getByTestId('import-menu').click(); await page.getByTestId('open-folder').click();
  await page.getByTestId('folder-path').fill(folder);
  await page.getByTestId('folder-import').click();
  await page.waitForURL('**/projects/*');
  await frame.locator('#title', { hasText: 'From my folder' }).waitFor();
  rmSync(folder, { recursive: true, force: true });
  results.projects = 'ok';

  // 15b. W3-agent: session mode, memory, side chat, conversation export
  // and the Design Jury, on the tea shop project.
  const projectId = new URL(projectUrl).pathname.split('/').pop();
  const api = async (path, init) => (await fetch(`${BASE}/api/projects/${projectId}${path}`, init)).json();
  await page.goto(projectUrl);
  await assistant.first().waitFor();
  const conversationsNow = (await api('/conversations')).conversations.map((c) => c.id);
  await until(async () => conversationsNow.includes(await page.getByTestId('conversation').inputValue()), 'conversation open');
  const mainCid = await page.getByTestId('conversation').inputValue();
  const sendMain = async (text) => {
    await page.getByTestId('composer').fill(text);
    await page.getByTestId('composer').press('Enter');
  };
  const settledMain = async (before, label) => {
    await until(async () => (await assistant.count()) === before + 1, `${label} started`);
    await until(async () => (await assistant.last().getAttribute('data-state')) === 'succeeded', `${label} done`);
    await page.getByTestId('stop').waitFor({ state: 'hidden' });
  };
  // "Design ▾" in the composer (#566): a menu of the three modes.
  const mode = (m) => ({
    click: async () => {
      await page.getByTestId('mode-picker').click();
      await page.getByTestId('session-mode').locator(`[data-mode="${m}"]`).click();
      await page.getByTestId('session-mode').locator('[role="menu"]').waitFor({ state: 'detached' });
    },
  });
  const modeOf = async () => (await api('/conversations')).conversations.find((c) => c.id === mainCid)?.sessionMode;

  await mode('chat').click();
  await until(async () => (await modeOf()) === 'chat', 'chat mode saved');
  let before = await assistant.count();
  await sendMain('what font is that');
  await settledMain(before, 'chat turn');
  await assistant.last().getByText('Mode: chat.').waitFor();
  assert.equal(runBodies.at(-1).sessionMode, 'chat');
  await page.reload();
  await until(async () => (await page.getByTestId('mode-picker').getAttribute('data-current')) === 'chat', 'chat mode after a reload');
  await page.getByTestId('mode-picker').click();
  await page.getByTestId('session-mode').locator('[data-mode="chat"][aria-checked="true"]').waitFor();
  await page.keyboard.press('Escape');
  await until(async () => (await page.evaluate(() => document.activeElement?.dataset.testid)) === 'mode-picker', 'Esc: focus back on Design ▾');
  await mode('plan').click();
  before = await assistant.count();
  await sendMain('outline the next screen');
  await settledMain(before, 'plan turn');
  await assistant.last().getByText('Mode: plan.').waitFor();
  assert.equal(await modeOf(), 'plan');
  await mode('design').click();
  await until(async () => (await modeOf()) === 'design', 'design mode saved');
  results.sessionMode = 'ok';

  // Memory opens from the chat's ⋯ (#566); the panel is not the menu, so
  // what is typed in it stays when it closes and opens again.
  const chatMenu = async (id) => {
    await page.getByTestId('conversation-menu').click();
    await page.getByTestId(id).click();
  };
  const openMemory = async () => {
    await chatMenu('memory-toggle');
    await page.getByTestId('memory-panel').waitFor();
  };
  const closeMemory = async () => {
    await page.getByTestId('memory-close').click();
    await page.getByTestId('memory-panel').waitFor({ state: 'detached' });
    await until(async () => (await page.evaluate(() => document.activeElement?.dataset.testid)) === 'conversation-menu', 'memory closed: focus on ⋯');
  };
  await openMemory();
  await page.getByTestId('memory-input').fill('half a fact');
  await closeMemory();
  await openMemory();
  assert.equal(await page.getByTestId('memory-input').inputValue(), 'half a fact', 'memory: closing lost what was typed');
  await page.getByTestId('memory-input').fill('Brand color is teal');
  await page.getByTestId('memory-add').click();
  await page.getByTestId('memory-item').filter({ hasText: 'Brand color is teal' }).waitFor();
  await closeMemory();
  before = await assistant.count();
  await sendMain('Remember that headings use Inter');
  await settledMain(before, 'memory turn');
  await assistant.last().getByText('Memory: Brand color is teal.').waitFor();
  await openMemory();
  await until(async () => (await page.getByTestId('memory-item').count()) === 2, 'chat fact remembered');
  await page.getByTestId('memory-item').filter({ hasText: 'headings use Inter' }).getByText('from chat').waitFor();
  await page.getByTestId('memory-item').filter({ hasText: 'Brand color' }).getByTestId('memory-delete').click();
  await until(async () => (await page.getByTestId('memory-item').count()) === 1, 'memory deleted');
  assert.deepEqual((await api('/memory')).memory.map((m) => m.text), ['headings use Inter']);
  await closeMemory();
  results.memory = 'ok';

  // Side chat: from the chat's ⋯ while the chat shows (#566), from a round
  // button at the preview's bottom right while it is hidden; not a tab.
  const fab = page.getByTestId('side-chat-fab');
  const sidePanel = page.getByTestId('side-chat');
  const sideComposer = page.getByTestId('side-composer');
  const focused = () => page.evaluate(() => document.activeElement?.dataset.testid);
  const openSide = async () => {
    await chatMenu('side-chat-open');
    await sidePanel.waitFor();
    await until(async () => (await focused()) === 'side-composer', 'open: focus in the side composer');
  };
  assert.equal(await page.getByTestId('tabs').getByText('Side chat').count(), 0, 'no Side chat tab');
  assert.equal(await fab.count(), 0, 'no round button over the page while the chat shows');
  const mainCount = await assistant.count();
  await openSide();
  {
    // Over the preview, clear of the main chat and its Send.
    const [panel, chat, send] = await Promise.all([sidePanel.boundingBox(), page.locator('.studio > .chat').boundingBox(), page.getByTestId('send').boundingBox()]);
    assert.ok(panel.x >= chat.x + chat.width, `the panel leaves the main chat (${panel.x} < ${chat.x + chat.width})`);
    assert.ok(panel.x >= send.x + send.width, 'the panel leaves Send');
    assert.ok(panel.width <= 381 && panel.height <= 561, `panel size ${panel.width}×${panel.height}`);
  }
  await sideComposer.fill('is the hero too big?');
  await sideComposer.press('Enter');
  const sideMsg = page.getByTestId('side-assistant-msg');
  await sideMsg.last().getByText('Mode: chat.').waitFor();
  await until(async () => (await sideMsg.last().getAttribute('data-state')) === 'succeeded', 'side turn done');
  assert.equal(await assistant.count(), mainCount, 'the main chat is untouched');
  assert.notEqual(runBodies.at(-1).conversationId, mainCid, 'own conversation');
  // What is typed stays when the panel closes (Esc, then ×) and opens again.
  await sideComposer.fill('half a question');
  await sideComposer.press('Escape');
  await sidePanel.waitFor({ state: 'detached' });
  await until(async () => (await focused()) === 'conversation-menu', 'closed: focus back on ⋯');
  await openSide();
  assert.equal(await sideComposer.inputValue(), 'half a question', 'Esc keeps what is typed');
  await page.getByTestId('side-chat-close').click();
  await sidePanel.waitFor({ state: 'detached' });
  await until(async () => (await focused()) === 'conversation-menu', '× : focus back on ⋯');
  await page.getByTestId('tab').first().locator('.tab-name').click();
  await page.getByTestId('preview').waitFor();
  await openSide();
  assert.equal(await sideComposer.inputValue(), 'half a question', '× and a file tab keep what is typed');
  assert.equal(await sideMsg.count(), 1, 'history kept while closed');
  await sideComposer.fill('');
  await page.reload();
  await page.getByTestId('composer').waitFor();
  await until(async () => (await page.getByTestId('conversation').inputValue()) === mainCid, 'main conversation reopened');
  // The side chat's conversation stays out of the main list.
  const conversationNames = await page.locator('[data-testid="conversation"] option').allTextContents();
  assert.ok(!conversationNames.includes('Side chat'), `main list: ${conversationNames}`);
  await openSide();
  await sideMsg.first().getByText('Mode: chat.').waitFor();
  // The side chat follows its stream the same way: small wheel steps up
  // while it streams keep the reader's place, Jump goes back to the end.
  {
    const list = page.getByTestId('side-messages');
    const metrics = () => list.evaluate((e) => ({ top: e.scrollTop, gap: e.scrollHeight - e.scrollTop - e.clientHeight, height: e.scrollHeight }));
    await sideComposer.fill('a rapid answer');
    await sideComposer.press('Enter');
    const live = sideMsg.last();
    await until(async () => /line20\b/.test(await live.textContent()), 'side run streaming');
    assert.ok((await metrics()).gap <= 48, 'the side chat follows its stream');
    const box = await list.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    for (let i = 0; i < 20; i += 1) {
      await page.mouse.wheel(0, -10);
      await page.waitForTimeout(16);
    }
    await page.waitForTimeout(300);
    const held = await metrics();
    assert.ok(held.gap > 48, `side chat: wheel steps leave the end (gap ${held.gap})`);
    await page.waitForTimeout(500);
    const later = await metrics();
    assert.ok(later.height > held.height, 'side run still streaming');
    assert.ok(Math.abs(later.top - held.top) <= 1, `side chat: output does not pull the reader down (${held.top} → ${later.top})`);
    await sidePanel.getByTestId('jump-latest').focus();
    await page.keyboard.press('Enter');
    await until(async () => (await metrics()).gap <= 48, 'side chat: jumped');
    assert.equal(await focused(), 'side-composer', 'focus lands in the side composer');
    // Closed while it streams: the run goes on, the button's dot says so,
    // then that an answer waits; opening shows it whole and clears the dot.
    // The chat shown, the dot is on its ⋯; hidden, on the round button.
    await page.getByTestId('side-chat-close').click();
    await sidePanel.waitFor({ state: 'detached' });
    await page.getByTestId('side-news-dot').waitFor();
    await chatMenu('collapse-chat');
    await fab.waitFor();
    await until(async () => (await focused()) === 'show-chat', 'chat hidden: focus on Show chat, not the page');
    assert.equal(await fab.getAttribute('aria-label'), await fab.getAttribute('data-tip'), 'tooltip says what the name says');
    assert.match(await fab.getAttribute('aria-label'), /side/i);
    assert.equal(await fab.getAttribute('aria-expanded'), 'false');
    assert.ok(['live', 'unseen'].includes(await fab.getAttribute('data-news')), 'dot while the side chat answers');
    await fab.locator('.fab-dot').waitFor();
    await until(async () => (await fab.getAttribute('data-news')) === 'unseen', 'dot: an answer not seen yet', 20_000);
    await fab.click();
    await until(async () => (await sideMsg.last().getAttribute('data-state')) === 'succeeded', 'side rapid turn done after closing');
    assert.match(await sideMsg.last().textContent(), /line249\b/, 'the answer streamed while closed');
    assert.equal(await fab.getAttribute('data-news'), 'none', 'seen: no dot');
    assert.equal(await fab.locator('.fab-dot').count(), 0);
    assert.equal(await fab.getAttribute('aria-expanded'), 'true');
  }
  await page.getByTestId('side-chat-close').click();
  await page.getByTestId('show-chat').click();
  await fab.waitFor({ state: 'detached' });
  // Esc from a button of the panel closes the panel only: the open tool
  // (here Inspect) stays, as the Studio's own Esc would close it.
  await pickTool(page, 'inspect-mode');
  await page.getByTestId('tool-panel').waitFor();
  await openSide();
  await page.getByTestId('side-chat-close').focus();
  await page.keyboard.press('Escape');
  await sidePanel.waitFor({ state: 'detached' });
  assert.equal(await page.getByTestId('tool-panel').count(), 1, 'Esc in the side chat closed the tool panel');
  assert.equal(await toolAttr(page, 'inspect-mode', 'aria-checked'), 'true', 'Esc in the side chat left Inspect');
  await pickTool(page, 'inspect-mode');
  await page.getByTestId('tool-panel').waitFor({ state: 'detached' });
  results.sideChat = 'ok';

  await page.getByTestId('conversation-menu').click();
  const [mdDownload] = await Promise.all([page.waitForEvent('download'), page.getByTestId('export-md').click()]);
  assert.match(mdDownload.suggestedFilename(), /^conversation-.+\.md$/);
  const md = readFileSync(await mdDownload.path(), 'utf8');
  assert.match(md, /## User\n\nwhat font is that/);
  await page.getByTestId('conversation-menu').click();
  const [jsonDownload] = await Promise.all([page.waitForEvent('download'), page.getByTestId('export-json').click()]);
  assert.equal(JSON.parse(readFileSync(await jsonDownload.path(), 'utf8')).conversation.id, mainCid);
  results.transcriptExport = 'ok';

  await chatMenu('jury-toggle');
  await until(async () => (await api('/critique')).enabled === true, 'jury on');
  before = await assistant.count();
  await sendMain('poster for a jazz night');
  await settledMain(before, 'jury turn');
  const jury = assistant.last().getByTestId('jury');
  await jury.getByTestId('jury-outcome').getByText('Shipped at round 2, composite 8.6').waitFor();
  assert.equal(await jury.getByTestId('jury-lane').count(), 5);
  assert.equal(await jury.getByTestId('jury-round').count(), 2);
  assert.equal(await assistant.last().getByText('CRITIQUE_RUN').count(), 0, 'protocol text hidden');
  await jury.getByTestId('jury-artifact').click();
  await frame.locator('#title', { hasText: 'Jury final' }).waitFor();
  await page.screenshot({ path: OUT + 'design-jury.png' });
  await chatMenu('jury-toggle');
  await until(async () => (await api('/critique')).enabled === false, 'jury off');
  results.designJury = 'ok';
  // 15c. Terminal tab: a shell in the project folder; type echo, reload
  // reattaches with the scrollback, closing the tab ends the shell.
  await page.goto(projectUrl);
  await page.getByTestId('composer').waitFor();
  await page.getByTestId('tab-launcher').click();
  await page.getByTestId('new-terminal').click();
  await page.getByTestId('terminal-tab').waitFor();
  const term = page.getByTestId('terminal');
  await term.click();
  await until(async () => (await term.textContent()).includes('$'), 'shell prompt');
  await page.keyboard.type('echo e2e-$((6*7)); pwd');
  await page.keyboard.press('Enter');
  await until(async () => (await term.textContent()).includes('e2e-42'), 'echo output');
  // pwd prints after echo; the pane may show one line before the other.
  await until(async () => (await term.textContent()).includes(`projects/${projectId}`), 'shell runs in the project folder');
  await page.screenshot({ path: OUT + 'terminal.png' });
  // Full-screen programs (xterm.js): top takes over the pane at its size and
  // q ends it. BSD top (macOS) draws on the alternate screen, procps top
  // (Linux) on the main one and leaves its last frame there, so the shell
  // prints a fresh line to find after vim.
  await page.keyboard.type('top');
  await page.keyboard.press('Enter');
  await until(async () => /PID[\s\S]*COMMAND/.test(await term.textContent()), 'top screen');
  assert.ok(!(await term.textContent()).includes('e2e-42'), 'top takes over the pane');
  await page.screenshot({ path: OUT + 'terminal-top.png' });
  await page.keyboard.press('q');
  // The rows only: the terminal also holds xterm's <style>.
  const rows = term.locator('.xterm-rows');
  await until(async () => (await rows.textContent()).trimEnd().endsWith('$'), 'prompt after top');
  await page.keyboard.type('echo back-$((6*7))');
  await page.keyboard.press('Enter');
  await until(async () => (await term.textContent()).includes('back-42'), 'shell back after top');
  // vim: insert, Esc, :wq writes the file into the project folder.
  await page.keyboard.type('vi -u NONE -N vim-e2e.txt');
  await page.keyboard.press('Enter');
  await until(async () => (await term.textContent()).includes('~'), 'vim screen');
  await page.keyboard.type('ihello from vim');
  await page.keyboard.press('Escape');
  await page.screenshot({ path: OUT + 'terminal-vim.png' });
  await page.keyboard.type(':wq');
  await page.keyboard.press('Enter');
  await until(async () => {
    const r = await fetch(`${BASE}/api/projects/${projectId}/raw/vim-e2e.txt`);
    return r.ok && (await r.text()).trim() === 'hello from vim';
  }, 'vim wrote the file');
  // vim draws on the alternate screen everywhere: the shell's screen comes back.
  await until(async () => (await term.textContent()).includes('back-42'), 'shell screen back after vim');
  await page.reload();
  await page.getByTestId('terminal-tab').click();
  await until(async () => (await page.getByTestId('terminal').textContent()).includes('back-42'), 'scrollback replay');
  await page.getByTestId('terminal-close').click();
  await until(async () => {
    const r = await (await fetch(`${BASE}/api/projects/${projectId}/terminals`)).json();
    return r.terminals.length === 0;
  }, 'terminal closed on the daemon');
  results.terminal = 'ok';

  // 15c. Automations: a routine run now goes through the mock agent and
  // lands in the history and in its own conversation.
  await page.goto(BASE + '/automations');
  await page.getByTestId('routine-new').click();
  await page.getByTestId('routine-name').fill('Morning refresh');
  // A new routine starts on "New project each run": pick this project.
  await page.getByTestId('routine-reuse').check();
  await page.getByTestId('routine-project').selectOption(projectId);
  await page.getByTestId('routine-prompt').fill('Routine refresh of the page');
  await page.getByTestId('schedule-custom').click();
  await page.getByTestId('routine-schedule').fill('@daily');
  await page.getByTestId('routine-add').click();
  const routine = page.getByTestId('routine').filter({ hasText: 'Morning refresh' });
  await routine.waitFor();
  assert.match(await routine.textContent(), /Next run: /);
  await routine.getByTestId('routine-history-toggle').click();
  await routine.getByTestId('routine-run').click();
  await routine.locator('[data-testid="routine-run-row"][data-status="succeeded"]').waitFor({ timeout: 20_000 });
  const convs = await (await fetch(`${BASE}/api/projects/${projectId}/conversations`)).json();
  assert.ok(convs.conversations.some((c) => (c.title || '').startsWith('Morning refresh · ')), 'routine conversation');
  await page.screenshot({ path: OUT + 'automations.png' });
  results.automations = 'ok';

  // 15d. MCP servers (Integrations): add a stdio server (mock on PATH);
  // it saves as it is filled in. Test straight from the field: leaving it
  // starts the save, and the test waits for it.
  await page.goto(BASE + '/integrations');
  await page.getByTestId('mcp-add').click();
  await page.getByTestId('mcp-id').fill('echo');
  await page.getByTestId('mcp-id').press('Tab');
  await page.getByTestId('mcp-command').fill('mcp-echo');
  await page.getByTestId('mcp-test').click();
  await page.getByTestId('mcp-probe').getByText('Connected, 1 tools').waitFor();
  const mcp = await (await fetch(`${BASE}/api/mcp/servers`)).json();
  assert.equal(mcp.servers[0].id, 'echo');
  results.mcp = 'ok';

  // 16. Settings persist and switch the theme; Vietnamese everywhere.
  await page.goto(BASE + '/settings');
  await page.getByText('Ask first').click();
  await page.getByRole('button', { name: 'Dark' }).click();
  await page.getByTestId('model').fill('mock-large');
  await page.getByTestId('save-settings').click();
  // The agent card's own status: Appearance shows "Saved" too.
  await page.locator('#settings-execution').getByText('Saved').waitFor();
  let cfg = await (await fetch(`${BASE}/api/app-config`)).json();
  assert.equal(cfg.agentPermissionMode, 'ask');
  assert.equal(cfg.model, 'mock-large');
  assert.equal(cfg.agentId, 'claude');
  assert.equal(await page.locator('html').getAttribute('data-theme'), 'dark');
  await page.getByTestId('language').selectOption('vi');
  await page.getByTestId('save-settings').click();
  await page.locator('h1', { hasText: 'Cài đặt' }).waitFor();
  await page.locator('.sidenav', { hasText: 'Trang chủ' }).waitFor();
  cfg = await (await fetch(`${BASE}/api/app-config`)).json();
  assert.equal(cfg.locale, 'vi');
  assert.equal(await page.locator('html').getAttribute('lang'), 'vi');
  await page.goto(BASE + '/');
  await page.locator('h1', { hasText: 'Cùng tạo' }).waitFor();
  await page.screenshot({ path: OUT + 'home-dark-vi.png' });
  await page.goto(projectUrl);
  await page.getByTestId('composer').waitFor();
  assert.match(await page.getByTestId('composer').getAttribute('placeholder'), /Enter để gửi/);
  await until(async () => (await page.getByTestId('history').getAttribute('aria-label')) === 'Lịch sử', 'history label in Vietnamese');
  await page.screenshot({ path: OUT + 'studio-vi.png' });
  results.settings = 'ok';
  results.vietnamese = 'ok';

  // 16b. Preview tools (wave 3, still in Vietnamese): lint warns and goes to
  // the agent, the deliverable check flags a turn that wrote nothing,
  // palette, tweaks, inspect (set, reset, extract, save to source), text
  // edit written back, drawn annotation sent with the next message.
  const pid = projectUrl.split('/').pop();
  const indexOnDisk = () => readFileSync(join(data, 'projects', pid, 'index.html'), 'utf8');
  const lastAssistant = () => assistant.last();
  const turnEnd = (label) => until(async () => (await lastAssistant().getAttribute('data-state')) === 'succeeded', label);
  const cta = frame.locator('#cta');
  const css = (loc, prop) => loc.evaluate((el, p) => getComputedStyle(el).getPropertyValue(p), prop);
  const hue = (rgb) => {
    const [r, g, b] = rgb.match(/\d+(\.\d+)?/g).slice(0, 3).map((x) => Number(x) / 255);
    const max = Math.max(r, g, b), min = Math.min(r, g, b), d = max - min;
    if (!d) return 0;
    const h = max === r ? ((g - b) / d + 6) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
    return h * 60;
  };
  await page.getByTestId('composer').fill('a tweakable page');
  await page.getByTestId('composer').press('Enter');
  await turnEnd('tweak page turn');
  await cta.waitFor();

  // Lint: the badge counts findings, the panel lists them, the report goes
  // to the agent as the next message.
  await until(async () => Number(await toolAttr(page, 'lint-badge', 'data-count')) > 0, 'lint badge');
  assert.match(await toolAttr(page, 'lint-badge', 'class'), /p0/);
  await pickTool(page, 'lint-badge');
  await page.locator('[data-testid="lint-finding"][data-rule="emoji-icon"]').waitFor();
  // The accessibility check of the page as it shows (#527), through the
  // bridge: the mock page sets no lang and puts white on the accent. A
  // finding outlines its element in the preview.
  await page.locator('[data-testid="a11y-finding"][data-rule="html-has-lang"]').waitFor();
  const contrast = page.locator('[data-testid="a11y-finding"][data-rule="color-contrast"]').first();
  await contrast.waitFor();
  const markShown = () => frame.locator('div[data-od-bridge-ui]').evaluateAll((els) =>
    els.some((e) => e.style.borderWidth === '2px' && e.style.display !== 'none' && e.getBoundingClientRect().width > 0));
  assert.equal(await markShown(), false, 'no outline before a click');
  await contrast.getByTestId('a11y-show').click();
  await until(markShown, 'the finding outlines its element');
  await page.getByTestId('lint-send').click();
  await until(async () => runBodies[runBodies.length - 1].message.startsWith('<artifact-lint>'), 'lint sent');
  assert.match(runBodies[runBodies.length - 1].message, /\[P0\] emoji-icon/);
  assert.match(runBodies[runBodies.length - 1].message, /<\/artifact-lint>\n\n<a11y-check>[\s\S]*html-has-lang[\s\S]*<\/a11y-check>$/);
  results.a11yPanel = 'ok';
  await lastAssistant().getByText('Saw lint findings.').waitFor();
  await turnEnd('lint turn end');
  results.lint = 'ok';
  // That turn wrote nothing: the deliverable check says so.
  await page.getByTestId('deliverable-warning').waitFor();
  results.deliverable = 'ok';
  // Sent while a turn runs, the report waits in the queue and stays a
  // prepared turn: a file the user attaches meanwhile is the draft's, so
  // the report goes without it and the file stays in the composer.
  await page.getByTestId('composer').fill('slow tweak again');
  await page.getByTestId('composer').press('Enter');
  await until(async () => (await lastAssistant().getAttribute('data-state')) === 'running', 'slow tweak runs');
  const queuedFrom = runBodies.length;
  await page.locator('[data-testid="lint-finding"][data-rule="emoji-icon"]').waitFor();
  await page.getByTestId('lint-send').click();
  await until(async () => (await page.getByTestId('queued').count()) === 1, 'the report is queued');
  await page.getByTestId('file-input').setInputFiles({ name: 'queue-note.txt', mimeType: 'text/plain', buffer: Buffer.from('mine') });
  const queueNote = page.locator('[data-testid="attachment-chip"][title*="queue-note"]');
  await queueNote.waitFor();
  await until(async () => runBodies.length > queuedFrom, 'the queued report goes', 30_000);
  assert.match(runBodies[queuedFrom].message, /^<artifact-lint>/);
  assert.deepEqual(runBodies[queuedFrom].attachments ?? [], [], 'the queued report takes no draft file');
  await lastAssistant().getByText('Saw lint findings.').waitFor();
  await turnEnd('queued lint turn end');
  assert.ok(await queueNote.isVisible(), 'the file stays in the draft');
  await queueNote.locator('.chip-x').click();
  await until(async () => (await page.getByTestId('attachment-chip').count()) === 0, 'draft file removed');
  results.lintQueued = 'ok';
  await pickTool(page, 'lint-badge');

  // Palette: electric moves chromatic paint to hue ~262; original restores.
  const ctaBefore = await css(cta, 'background-color');
  assert.equal(ctaBefore, 'rgb(201, 100, 66)');
  await (await openTool(page, 'palette')).selectOption('electric');
  await until(async () => Math.abs(hue(await css(cta, 'background-color')) - 262) < 3, 'electric palette');
  await (await openTool(page, 'palette')).selectOption('mono-noir');
  await until(async () => /^rgb\((\d+), \1, \1\)$/.test(await css(cta, 'background-color')), 'mono palette');
  await (await openTool(page, 'palette')).selectOption('');
  await until(async () => (await css(cta, 'background-color')) === ctaBefore, 'palette restored');
  results.palette = 'ok';

  // Tweaks the page declares: accent color and a dark toggle.
  await pickTool(page, 'tweaks-toggle');
  await page.getByTestId('tweaks-panel').waitFor();
  await page.getByTestId('tweak-accent').fill('#0a7d3b');
  await until(async () => (await css(cta, 'background-color')) === 'rgb(10, 125, 59)', 'accent tweak');
  await page.getByTestId('tweak-dark').check();
  await until(async () => (await frame.locator('html').getAttribute('data-theme')) === 'dark', 'dark tweak');
  await page.getByTestId('tweaks-reset').click();
  await until(async () => (await css(cta, 'background-color')) === ctaBefore, 'tweaks reset');
  await pickTool(page, 'tweaks-toggle');
  results.tweaks = 'ok';

  // Inspect: override color and font size, reset one, extract, save.
  const title = frame.locator('#title');
  await pickTool(page, 'inspect-mode');
  await page.waitForTimeout(150);
  await title.click();
  await page.getByTestId('inspect-color').waitFor();
  await page.getByTestId('inspect-color').fill('rgb(10, 125, 59)');
  await page.getByTestId('inspect-color').press('Tab');
  await until(async () => (await css(title, 'color')) === 'rgb(10, 125, 59)', 'inspect color');
  const sizeBefore = await css(title, 'font-size');
  await page.getByTestId('inspect-font-size').fill('48px');
  await page.getByTestId('inspect-font-size').press('Tab');
  await until(async () => (await css(title, 'font-size')) === '48px', 'inspect font size');
  await page.getByTestId('inspect-reset-font-size').click();
  await until(async () => (await css(title, 'font-size')) === sizeBefore, 'font size reset');
  await page.getByTestId('inspect-extract').click();
  await page.getByTestId('inspect-css').getByText('color: rgb(10, 125, 59);').waitFor();
  assert.doesNotMatch(await page.getByTestId('inspect-css').textContent(), /font-size/);
  // Edit keys come back late from here on, so the text edit below is typed
  // before its load's key is in: it is still written (it was dropped on a
  // slow CI runner).
  await page.route('**/edit-keys/**', async (r) => {
    await sleep(1000);
    await r.continue();
  });
  await page.getByTestId('inspect-save').click();
  await page.getByTestId('tool-status').getByText('index.html').waitFor();
  // "Saved to index.html" belongs to that file: another tab does not show it.
  const openFile = async (query, name) => {
    await page.keyboard.press('Control+p');
    await page.getByTestId('switcher-input').fill(query);
    await page.getByTestId('switcher-input').press('Enter');
    await page.locator('.tab.active', { hasText: name }).waitFor();
  };
  await openFile('deck', 'deck.html');
  await until(async () => (await page.getByTestId('tool-status').getByText('index.html').count()) === 0, 'saved note stays on its file');
  await openFile('idx', 'index.html');
  await page.getByTestId('tool-status').getByText('index.html').waitFor();
  await until(async () => indexOnDisk().includes('<h1 id="title" style="color: rgb(10, 125, 59)">'), 'style saved to source');
  let history = await (await fetch(`${BASE}/api/projects/${pid}/files/index.html/versions`)).json();
  let latest = history.versions[history.versions.length - 1];
  assert.equal(latest.source, 'manual');
  // A style saved from Inspect says so, in the UI's language (Vietnamese
  // since the step above); index.html is no deck: no slide.
  assert.ok(['Style', 'Kiểu'].includes(latest.label), latest.label);
  await pickTool(page, 'inspect-mode');
  results.inspect = 'ok';

  // Text edit in place, written back as another manual version.
  await until(async () => (await css(title, 'color')) === 'rgb(10, 125, 59)', 'reloaded with saved style');
  await pickTool(page, 'edit-mode');
  await page.waitForTimeout(150);
  await title.click();
  await page.keyboard.type('Tea house');
  await page.keyboard.press('Enter');
  await until(async () => indexOnDisk().includes('style="color: rgb(10, 125, 59)">Tea house</h1>'), 'text saved to source');
  await frame.locator('#title', { hasText: 'Tea house' }).waitFor();
  history = await (await fetch(`${BASE}/api/projects/${pid}/files/index.html/versions`)).json();
  latest = history.versions[history.versions.length - 1];
  assert.equal(latest.source, 'manual');
  await pickTool(page, 'edit-mode');
  results.textEdit = 'ok';

  // Draw over the preview; the image rides along with the next message.
  await page.getByTestId('draw-mode').click();
  const box = await boxOf(page.getByTestId('draw-canvas'), 'draw canvas laid out');
  await page.mouse.move(box.x + 40, box.y + 40);
  await page.mouse.down();
  await page.mouse.move(box.x + 180, box.y + 90, { steps: 8 });
  await page.mouse.up();
  await page.getByTestId('draw-box').click();
  await page.mouse.move(box.x + 60, box.y + 120);
  await page.mouse.down();
  await page.mouse.move(box.x + 220, box.y + 200, { steps: 4 });
  await page.mouse.up();
  await page.getByTestId('draw-attach').click();
  await page.getByTestId('attachment-chip').waitFor();
  const files = (await (await fetch(`${BASE}/api/projects/${pid}/files`)).json()).files;
  const annotation = files.find((f) => f.path.startsWith('annotations/') && f.path.endsWith('.png'));
  assert.ok(annotation, 'annotation stored in the project');
  const png = Buffer.from(await (await fetch(`${BASE}/api/projects/${pid}/raw/${annotation.path}`)).arrayBuffer());
  assert.equal(png.subarray(1, 4).toString(), 'PNG');
  results.annotationSnapshot = (await page.getByTestId('tool-status').textContent()).includes('không kèm') ? 'strokes only' : 'with page';
  await page.getByTestId('composer').fill('see my sketch');
  await page.getByTestId('composer').press('Enter');
  await lastAssistant().getByText('Saw attached files.').waitFor();
  assert.deepEqual(runBodies[runBodies.length - 1].attachments, [annotation.path]);
  await until(async () => (await page.getByTestId('attachment-chip').count()) === 0, 'chip cleared after send');
  await turnEnd('annotation turn end');
  // The rewritten page has no slop left: the lint follows the reload.
  await until(async () => (await toolAttr(page, 'lint-badge', 'data-count')) === '0', 'lint clean after rewrite');
  await page.screenshot({ path: OUT + 'preview-tools.png' });
  results.annotation = 'ok';
  // 16c. Copilot or Qwen in "Ask first" mode can hang: the UI says so.
  const putConfig = (body) => fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
  });
  assert.equal((await putConfig({ agentId: 'copilot', agentPermissionMode: 'ask' })).status, 200);
  await page.goto(projectUrl);
  await page.getByTestId('ask-mode-warning').waitFor();
  await page.goto(BASE + '/settings');
  await page.getByTestId('ask-mode-warning').waitFor();
  assert.equal((await putConfig({ agentId: 'claude' })).status, 200);
  await page.reload();
  await page.locator('h1', { hasText: 'Cài đặt' }).waitFor();
  assert.equal(await page.getByTestId('ask-mode-warning').count(), 0, 'claude does not hang');
  results.askModeWarning = 'ok';

  // 16b. A Studio whose project cannot load keeps saying so (no toast that
  // times out) and offers no starter prompts. A project that does not exist
  // offers All projects, not a retry that cannot work.
  await page.goto(BASE + '/projects/does-not-exist');
  await page.getByTestId('load-error').waitFor();
  await sleep(9000);
  assert.equal(await page.getByTestId('load-error').count(), 1, 'load error still shown after 9 s');
  assert.equal(await page.getByTestId('chat-empty').count(), 0);
  assert.equal(await page.getByTestId('load-retry').count(), 0, 'Retry for a project that does not exist');
  await page.getByTestId('load-error').locator('a[href="/projects"]').waitFor();
  results.loadError = 'ok';

  // 16d. The queue sending a message on its own takes the attached comments
  // but leaves comment mode on, so a comment being typed then stays open;
  // only the user's own Send ends picking (step 9).
  const qRes = await fetch(`${BASE}/api/projects`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name: 'Queue comments' }) });
  const qProject = (await qRes.json()).project;
  // The first message goes before the Studio has read the project's
  // conversations (a slow runner, CI 02/12): the history then read holds
  // that turn, still going, and the turn the chat shows must stay the one
  // that streams. The routes fix that order: the list waits for the send,
  // the send's answer for the history, and `slow` keeps the run going.
  const qConvs = `**/api/projects/${qProject.id}/conversations`;
  const qRuns = '**/api/runs';
  // The order is the test: a wait that runs out fails the step (the
  // `orderBroken` check below), it never lets the other order pass.
  let historyRead;
  let orderBroken = null;
  const qHistory = new Promise((r) => { historyRead = r; });
  const onHistory = (req) => {
    const url = new URL(req.url());
    if (url.pathname.startsWith(`/api/projects/${qProject.id}/conversations/`) && url.pathname.endsWith('/messages')) historyRead();
  };
  page.on('requestfinished', onHistory);
  await page.route(qConvs, async (route) => {
    if (route.request().method() === 'GET') {
      await until(async () => runBodies.some((b) => b.projectId === qProject.id), 'first send before the history')
        .catch((e) => { orderBroken = e.message; });
    }
    await route.continue();
  });
  await page.route(qRuns, async (route) => {
    if (route.request().method() !== 'POST') return route.continue();
    const res = await route.fetch();
    const read = await Promise.race([qHistory.then(() => true), sleep(15_000).then(() => false)]);
    if (!read) orderBroken = 'the history was not read before the send answered';
    await route.fulfill({ response: res });
  });
  await page.goto(`${BASE}/projects/${qProject.id}`);
  const qComposer = page.getByTestId('composer');
  const qAssistant = page.getByTestId('assistant-msg');
  const qFrame = page.frameLocator('[data-testid="preview"]');
  await qComposer.fill('first page slow');
  await qComposer.press('Enter');
  await qFrame.locator('#title').waitFor();
  // `slow` streams for 10 s.
  await until(async () => (await qAssistant.first().getAttribute('data-state')) === 'succeeded', 'queue project turn 1', 30_000);
  assert.equal(orderBroken, null, 'sent before the history, answered after it');
  assert.equal(await qAssistant.count(), 1, 'one turn shown for the first message');
  await page.unroute(qConvs);
  await page.unroute(qRuns);
  page.off('requestfinished', onHistory);
  await qComposer.fill('slow queue run');
  await qComposer.press('Enter');
  await page.getByTestId('stop').waitFor();
  await page.getByTestId('comment-mode').click();
  await page.waitForTimeout(150);
  await qFrame.locator('#title').click();
  await page.getByTestId('comment-note').fill('Queue me');
  await page.getByTestId('comment-add').click();
  await page.getByTestId('comment-chip').waitFor();
  await qComposer.fill('after the long run');
  await qComposer.press('Enter');
  await until(async () => (await page.getByTestId('queued').count()) === 1, 'message queued behind the slow run');
  assert.equal(await page.getByTestId('comment-mode').getAttribute('aria-pressed'), 'true', 'queued: comment mode stays');
  // A second comment typed while the queue waits.
  await qFrame.locator('p').first().click();
  await page.getByTestId('comment-note').fill('still typing');
  const sentBefore = runBodies.length;
  await until(async () => runBodies.length > sentBefore, 'the queue sends on its own', 30_000);
  const queued = runBodies[runBodies.length - 1];
  assert.equal(queued.message, 'after the long run');
  assert.equal(queued.commentAttachments.length, 1);
  assert.equal(await page.getByTestId('comment-mode').getAttribute('aria-pressed'), 'true', 'the queue does not end comment mode');
  assert.equal(await page.getByTestId('comment-note').inputValue(), 'still typing', 'the comment being typed stays open');
  await until(async () => (await qAssistant.last().getAttribute('data-state')) === 'succeeded', 'queued turn end', 60_000);
  results.queueKeepsCommentMode = 'ok';

  // 17. Nothing left loopback during the whole scenario.
  assert.deepEqual(external, [], `external requests: ${external.join(', ')}`);
  results.externalRequests = 0;

  log('PASS', JSON.stringify(results));
} catch (e) {
  log('FAIL', e.stack || e);
  await browser?.contexts()[0]?.pages()[0]?.screenshot({ path: OUT + 'failure.png' }).catch(() => {});
  log('so far', JSON.stringify(results));
  process.exitCode = 1;
} finally {
  await browser?.close();
  daemon.kill();
  rmSync(data, { recursive: true, force: true });
}
