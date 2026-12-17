// UI e2e of track B3-chat against the real daemon and the mock `claude`
// CLI: Home composer (title naming the chip, one placeholder, every output
// chip, media picker, examples, working directory, "+" menu, @ mentions,
// staged files) → the first turn carries them → Studio composer (attach by
// button, paste and drop, @ file, / commands, model picker, design system
// switch) → "Skills" under a turn and a warning for one gone, the
// project's own skill (kept across a reload mid-run), a Remix template not
// linked, a gone project skill named without `@` → turn
// actions (files from this turn, copy, continue remaining
// tasks, design toolbox, quote, reconnect) → conversation rename and delete → chat pane collapse
// and resize → linked folders and project references → Vietnamese.
// Screenshots (light and dark) go to $OD_SHOTS or test-results/. Every
// request leaving loopback is blocked and fails the test.
//
// Run through ./run.sh (builds the bundle and `od` first).

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_CHAT_PORT || Number(process.env.OD_E2E_PORT || 17461) + 4);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = process.env.OD_SHOTS || new URL('./test-results/', import.meta.url).pathname;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[chat-e2e]', ...a);

async function waitHealthy() {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${BASE}/api/health`)).ok) return;
    } catch {}
    await sleep(100);
  }
  throw new Error('daemon did not become healthy');
}

async function until(fn, label, timeout = 10_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(25);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const expectPoll = (fn, want, label) => until(async () => (await fn()) === want, label);

const api = async (path, init) => {
  const r = await fetch(BASE + path, init);
  return r.json();
};

const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
  'base64',
);

const data = mkdtempSync(join(tmpdir(), 'od-chat-e2e-'));
// A working folder outside the data dir, without a hidden segment.
const work = realpathSync(mkdtempSync(join(tmpdir(), 'odwork')));
mkdirSync(join(work, 'site'));
mkdirSync(OUT, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const results = {};

try {
  await waitHealthy();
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
  page.on('pageerror', (e) => pageErrors.push(`${e.message} (after ${Object.keys(results).pop()})`));
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 500));
  });
  const runBodies = [];
  const projectBodies = [];
  page.on('request', (req) => {
    const path = new URL(req.url()).pathname;
    if (req.method() === 'POST' && path === '/api/runs') runBodies.push(req.postDataJSON());
    if (req.method() === 'POST' && path === '/api/projects') projectBodies.push(req.postDataJSON());
  });
  const lastTurnDone = async (n) => {
    const a = page.getByTestId('assistant-msg');
    await until(async () => (await a.count()) >= n, `turn ${n}`);
    await until(async () => ['succeeded', 'failed', 'canceled'].includes(await a.nth(n - 1).getAttribute('data-state')), `turn ${n} end`, 15_000);
  };

  // 1. Onboarding with the mock claude.
  await page.goto(BASE + '/');
  await page.waitForURL('**/onboarding');
  await page.getByTestId('onboarding-continue').click();
  await page.waitForURL(BASE + '/');

  // 2. The title names the chip shown as picked (Prototype); the brief has
  // one placeholder (no typed carousel since beta.87).
  const title = page.getByTestId('home-title');
  await title.getByText('Let’s create a prototype').waitFor();
  const brief = page.getByTestId('brief');
  assert.equal(await brief.getAttribute('placeholder'), 'Describe a page, an app screen or a deck…');
  results.placeholder = 'ok';

  // 3. All 12 output chips; picking one pins the title, media chips show
  // their picker, examples follow the chip.
  assert.equal(await page.getByTestId('chip').count(), 4, 'four type tabs in the row');
  await page.getByTestId('chip-more').click();
  assert.equal(await page.getByTestId('chip-option').count(), 8);
  await page.locator('[data-testid="chip-option"][data-chip="video"]').click();
  await title.getByText('Let’s create a video').waitFor();
  await page.getByTestId('media-bar').waitFor();
  await page.getByTestId('media-aspect').selectOption('9:16');
  await page.getByTestId('media-duration').selectOption('8');
  await page.getByTestId('media-resolution').selectOption('4k');
  assert.ok((await page.locator('[data-testid="media-model"] option').count()) > 1, 'video models listed');
  await page.locator('[data-testid="chip"][data-chip="video"][aria-checked="true"]').waitFor();
  // A template picked for the type (Start from), when it has one.
  await page.getByTestId('start-from').click();
  const videoTpl = (await page.locator('[data-testid="template"] option').count()) > 1
    ? await page.locator('[data-testid="template"] option').nth(1).getAttribute('value')
    : '';
  if (videoTpl) await page.getByTestId('template').selectOption(videoTpl);
  await page.keyboard.press('Escape');
  const examples = page.getByTestId('example-prompt');
  assert.equal(await examples.count(), 3);
  // Each example card is whole and says its type.
  assert.equal((await examples.first().locator('.example-kind').innerText()).trim(), 'Video');
  await examples.first().click();
  // The example is the type's own: the type, its template and its media
  // options stay as picked (#567).
  assert.equal(await page.getByTestId('media-aspect').inputValue(), '9:16', 'an example reset the ratio');
  assert.equal(await page.getByTestId('template').inputValue(), videoTpl, 'an example dropped the template');
  assert.match(await brief.inputValue(), /product reveal/);
  // A second example goes under the first: nothing typed is lost.
  const firstExample = await brief.inputValue();
  await examples.nth(1).click();
  const both = await brief.inputValue();
  assert.ok(both.startsWith(`${firstExample}\n`) && both.length > firstExample.length + 1, both);
  // Audio: sound effects cap the duration at 30 s.
  await page.getByTestId('chip-more').click();
  await page.locator('[data-testid="chip-option"][data-chip="audio"]').click();
  await page.getByTestId('media-audio-kind').selectOption('sfx');
  const durations = await page.locator('[data-testid="media-duration"] option').allTextContents();
  assert.deepEqual(durations, ['5s', '10s', '15s', '30s']);
  // Image (a tab of its own, #567): model and style notes.
  await page.locator('[data-testid="chip"][data-chip="image"]').click();
  await page.getByTestId('media-model').selectOption('gpt-image-2');
  await page.getByTestId('media-notes').fill('soft light');
  await page.getByTestId('media-notes').press('Tab');
  await page.locator('[data-testid="chip"][data-chip="prototype"]').click();
  assert.equal(await page.getByTestId('media-bar').count(), 0, 'no media picker for prototypes');
  await page.getByTestId('chip-more').click();
  await page.locator('[data-testid="chip-option"][data-chip="video"]').click();
  await page.getByTestId('media-duration').selectOption('8');
  await page.getByTestId('media-aspect').selectOption('9:16');
  results.chips = 'ok';

  // 4. Working directory: typed path (no native dialog in a browser), then
  // offered again under recent folders.
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('working-dir-pick').click();
  await page.getByTestId('working-dir-path').fill(join(work, 'site'));
  await page.getByTestId('working-dir-use').click();
  await page.getByTestId('working-dir-chip').getByText('site').waitFor();
  // Saved after the chip shows: the list is read from the daemon first.
  await until(async () => (await api('/api/app-config')).recentLinkedDirs?.length > 0, 'recent folder saved');
  assert.deepEqual((await api('/api/app-config')).recentLinkedDirs, [join(work, 'site')]);
  await page.keyboard.press('Escape');
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('working-dir-recent').waitFor();
  await page.getByTestId('working-dir-pick').getByText('Change working directory').waitFor();
  await page.keyboard.press('Escape');
  results.workingDir = 'ok';

  // 4b. "+" ▸ "Create plugin" seeds the brief with the plugin authoring
  // plugin, under what the brief already held (an example picked above).
  const typed = await brief.inputValue();
  assert.ok(typed.trim().length > 0, 'the brief holds the example');
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('action-create-plugin').click();
  assert.equal(await page.getByTestId('action-create-plugin').count(), 0, 'the menu stays open');
  assert.equal(await brief.inputValue(), `${typed.trimEnd()}\n@od-plugin-authoring Create a plugin for: `);
  await page.locator('[data-testid="context-chip"][data-kind="plugin"]', { hasText: 'od-plugin-authoring' }).locator('.chip-x').click();
  assert.equal(await page.getByTestId('context-chip').count(), 0);
  results.createPlugin = 'ok';

  // 5. @ mention a skill from the palette (keyboard) and a plugin from "+".
  // A click elsewhere blurs the field; typing on at once must keep the list
  // it opens (the blur used to close it 150 ms later).
  await title.click();
  await brief.fill('');
  await brief.pressSequentially('@web');
  await page.waitForTimeout(400);
  assert.ok(await page.getByTestId('mention-palette').isVisible(), 'the @ list stays open after a blur');
  await brief.fill('');
  // Highlight a lower row with the pointer, then keep typing: the new
  // query's top row is what Enter picks, not the row under the pointer.
  await brief.pressSequentially('Clone it with @web');
  await page.getByTestId('mention-palette').waitFor();
  const third = page.locator('[data-testid="mention-item"]').nth(2);
  const thirdBox = await third.boundingBox();
  await page.mouse.move(thirdBox.x + thirdBox.width / 2, thirdBox.y + thirdBox.height / 2, { steps: 3 });
  await page.waitForFunction(
    () => document.querySelectorAll('[data-testid="mention-item"]')[2]?.getAttribute('aria-selected') === 'true',
  );
  await brief.pressSequentially('-cl');
  // Enter picks the highlighted row: wait until the list is ranked for the
  // whole query, or a fast run picks a row ranked for "@web".
  await page
    .locator('[data-testid="mention-item"]')
    .first()
    .filter({ hasText: 'web-clone' })
    .waitFor();
  await brief.press('Enter');
  await page.locator('[data-testid="context-chip"][data-kind="skill"]').getByText('web-clone').waitFor();
  assert.match(await brief.inputValue(), /@web-clone $/);
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('plus-plugin').click();
  await page.getByTestId('plus-search').fill('od-design-refine');
  await page.getByTestId('plus-item').first().click();
  await page.locator('[data-testid="context-chip"][data-kind="plugin"]').waitFor();
  results.homeMentions = 'ok';
  await page.evaluate(() => window.scrollTo(0, 0));
  await page.getByTestId('plus-menu').click();
  await sleep(400);
  await page.screenshot({ path: OUT + 'b3-home-light.png' });
  await page.keyboard.press('Escape');

  // 6. A file staged on Home goes up once the project exists.
  await page.getByTestId('file-input').setInputFiles({ name: 'ref.png', mimeType: 'image/png', buffer: PNG });
  await page.locator('[data-testid="upload-chip"][data-state="waiting"]').waitFor();
  await brief.press('End');
  await brief.pressSequentially(' for a tea brand');
  await page.getByTestId('create').click();
  await page.waitForURL('**/projects/*');
  const projectUrl = page.url();
  const projectId = projectUrl.split('/projects/')[1];
  const meta = projectBodies[0].metadata;
  assert.equal(meta.kind, 'video');
  assert.equal(meta.videoAspect, '9:16');
  assert.equal(meta.videoLength, 8);
  assert.deepEqual(meta.linkedDirs, [join(work, 'site')]);
  await lastTurnDone(1);
  const first = runBodies[0];
  assert.deepEqual(first.attachments, ['ref.png']);
  assert.deepEqual(first.skillIds, ['web-clone']);
  assert.equal(first.pluginId, 'od-design-refine');
  // The turn names the skill its agent got, picked with `@`.
  await page.getByTestId('assistant-msg').first()
    .locator('[data-testid="turn-skill"][data-id="web-clone"][data-source="mention"]').waitFor();
  await page.getByTestId('assistant-msg').first().getByText('Saw attached files.', { exact: false }).waitFor();
  const project = (await api(`/api/projects/${projectId}`)).project;
  assert.equal(project.metadata.pendingAttachments, undefined, 'staged files cleared once sent');
  results.homeToStudio = 'ok';

  // 7. Studio: attach by button, paste and drop; thumbnails; send.
  const composer = page.getByTestId('composer');
  const chooser = page.waitForEvent('filechooser');
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('attach-files').click();
  await (await chooser).setFiles({ name: 'button.png', mimeType: 'image/png', buffer: PNG });
  await page.locator('[data-testid="attachment-chip"]', { hasText: 'button.png' }).locator('img').waitFor();
  const b64 = PNG.toString('base64');
  await page.evaluate((b64) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const dt = new DataTransfer();
    dt.items.add(new File([bytes], 'pasted.png', { type: 'image/png' }));
    document.querySelector('[data-testid=composer]').dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
    const drop = new DataTransfer();
    drop.items.add(new File(['notes'], 'dropped.txt', { type: 'text/plain' }));
    const wrap = document.querySelector('.composer .mention-wrap');
    wrap.dispatchEvent(new DragEvent('dragover', { dataTransfer: drop, bubbles: true, cancelable: true }));
    wrap.dispatchEvent(new DragEvent('drop', { dataTransfer: drop, bubbles: true, cancelable: true }));
  }, b64);
  await page.locator('[data-testid="attachment-chip"]', { hasText: 'pasted.png' }).waitFor();
  await page.locator('[data-testid="attachment-chip"]', { hasText: 'dropped.txt' }).waitFor();
  // Preview of an attached image opens and closes with Esc, or a click.
  const thumb = page.locator('[data-testid="attachment-chip"]', { hasText: 'button.png' }).locator('.thumb');
  await thumb.click();
  await page.getByTestId('attachment-preview').waitFor();
  await page.keyboard.press('Escape');
  await page.getByTestId('attachment-preview').waitFor({ state: 'detached' });
  await thumb.click();
  await page.getByTestId('attachment-preview').click();
  await page.getByTestId('attachment-preview').waitFor({ state: 'detached' });
  await composer.fill('look at these');
  await composer.press('Enter');
  await lastTurnDone(2);
  assert.deepEqual([...runBodies[1].attachments].sort(), ['button.png', 'dropped.txt', 'pasted.png']);
  assert.equal(await page.getByTestId('attachment-chip').count(), 0, 'sent files leave the tray');
  const names = (await api(`/api/projects/${projectId}/files`)).files.map((f) => f.path);
  assert.ok(!names.includes('dropped-1.txt') && !names.includes('pasted-1.png'), `each file uploaded once: ${names}`);
  results.attach = 'ok';

  // 8. @ a project file attaches it.
  await composer.pressSequentially('see @index');
  await page.locator('[data-testid="mention-item"][data-kind="file"]').first().waitFor();
  await composer.press('Enter');
  await page.locator('[data-testid="attachment-chip"]', { hasText: 'index.html' }).waitFor();
  await page.locator('[data-testid="attachment-chip"]', { hasText: 'index.html' }).locator('.chip-x').click();
  await composer.fill('');
  results.mentionFile = 'ok';

  // 9. / commands: /search expands, /mcp opens the MCP settings.
  await composer.pressSequentially('/se');
  await page.locator('[data-testid="mention-item"][data-kind="command"]', { hasText: '/search' }).waitFor();
  // Keys typed before the next task stay where they were typed: the caret
  // used to move after a tick, so they ended up split (`/search endstea tr`
  // on a busy CI runner).
  await composer.evaluate(async (el) => {
    el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    for (let i = 0; i < 50; i++) await Promise.resolve();
    for (const ch of 'tea tr') {
      el.setRangeText(ch, el.selectionStart, el.selectionEnd, 'end');
      el.dispatchEvent(new InputEvent('input', { bubbles: true, data: ch, inputType: 'insertText' }));
    }
    await new Promise((r) => setTimeout(r, 50));
  });
  assert.equal(await composer.inputValue(), '/search tea tr');
  await composer.pressSequentially('ends');
  await composer.press('Enter');
  await lastTurnDone(3);
  assert.match(runBodies[2].message, /^Research this topic: tea trends/);
  assert.match(runBodies[2].message, /research\/tea-trends\.md/);
  results.slash = 'ok';

  // 10. Model picker: the choice is saved and sent with the next run.
  await page.getByTestId('model-picker').click();
  await page.getByTestId('model-select').selectOption('opus');
  await until(async () => (await api('/api/app-config')).agentModels?.claude?.model === 'opus', 'model saved');
  await page.getByTestId('model-picker').getByText('opus', { exact: false }).waitFor();
  await page.getByTestId('model-select').selectOption('__custom');
  await page.getByTestId('model-custom').fill('claude-sonnet-x');
  await page.getByTestId('model-custom').press('Enter');
  await until(async () => (await api('/api/app-config')).agentModels?.claude?.model === 'claude-sonnet-x', 'custom model saved');
  await page.keyboard.press('Escape');

  // 11. Design system switch in the composer.
  const dsValue = await page.locator('[data-testid="composer-design-system"] option').nth(1).getAttribute('value');
  // The composer sends the project the PATCH answer brings back, so wait
  // for the page to have it, not only for the daemon to have saved it (the
  // run went out with no design system on a busy CI runner).
  const patched = page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().endsWith(`/api/projects/${projectId}`));
  await page.getByTestId('composer-design-system').selectOption(dsValue);
  await (await patched).finished();
  await until(async () => (await api(`/api/projects/${projectId}`)).project.designSystemId === dsValue, 'design system saved');

  // 12. A plan left open: "Continue remaining tasks" sends the open items.
  await composer.fill('plan please');
  await composer.press('Enter');
  await lastTurnDone(4);
  assert.equal(runBodies[3].model, 'claude-sonnet-x');
  assert.equal(runBodies[3].designSystemId, dsValue);
  // The turn says Done, so only the button stays (no "not finished" line).
  await until(async () => (await page.getByTestId('continue-tasks').getAttribute('data-left')) === '2', 'continue tasks');
  assert.equal(await page.getByTestId('continue-tasks').getByText('left', { exact: false }).count(), 0);
  // The plan has steps left, so its process stays open beside the button.
  const planned = page.getByTestId('assistant-msg').nth(3);
  assert.equal(await planned.getByTestId('process').evaluate((d) => d.open), true, 'plan with work left stays open');
  await planned.locator('.plan li.todo').first().waitFor();
  results.modelAndDs = 'ok';
  await page.getByTestId('continue-remaining').click();
  await lastTurnDone(5);
  assert.match(runBodies[4].message, /^Continue the remaining unfinished tasks/);
  assert.match(runBodies[4].message, /1\. \[in_progress\] Writing the page\n2\. \[pending\] Check the result/);
  results.continueTasks = 'ok';

  // 13. Files from this turn: open and download; copy the message.
  const lastMsg = page.getByTestId('assistant-msg').last();
  const file = lastMsg.getByTestId('turn-file').first();
  assert.equal(await file.getAttribute('data-op'), 'write');
  await page.locator('[data-testid="tab"]', { hasText: 'index.html' }).locator('.tab-close').click().catch(() => {});
  await file.getByTestId('turn-file-open').click();
  await page.locator('[data-testid="tab"].active', { hasText: 'index.html' }).waitFor();
  // Download and Copy are in the card's ⋯ (#620).
  const download = page.waitForEvent('download');
  await lastMsg.getByTestId('turn-more').click();
  await page.getByTestId('turn-more-menu').getByTestId('turn-file-download').click();
  assert.equal((await download).suggestedFilename(), 'index.html');
  await lastMsg.getByTestId('turn-more').click();
  await page.getByTestId('turn-more-menu').getByTestId('copy-message').click();
  await until(async () => /^Turn \d+\./.test(await page.evaluate(() => navigator.clipboard.readText())), 'the turn copied');
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  assert.match(copied, /^Turn \d+\. Working on: Continue the remaining/);
  assert.ok(!copied.includes('tool_use'));
  results.turnActions = 'ok';

  // 13b. Design toolbox from "+" and from the next-step card: a request
  // plus a mention of the bundled skill that fits it.
  const clearContext = async () => {
    await composer.fill('');
    while ((await page.getByTestId('context-chip').count()) > 0) {
      await page.getByTestId('context-chip').first().locator('.chip-x').click();
    }
  };
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('plus-toolbox').click();
  await page.locator('[data-testid="toolbox-action"][data-action="motion"]').click();
  assert.match(await composer.inputValue(), /^@emilkowalski-motion Add entrance/);
  await page.locator('[data-testid="context-chip"][data-kind="skill"]', { hasText: 'emilkowalski-motion' }).waitFor();
  await clearContext();
  await page.getByTestId('assistant-msg').last().getByTestId('next-more').click();
  await page.locator('[data-testid="next-toolbox"][data-action="visual-polish"]').click();
  assert.match(await composer.inputValue(), /^@impeccable-design-polish Audit visual hierarchy/);
  await clearContext();
  // Something typed first: the action goes under it.
  await composer.fill('Keep the green');
  await page.getByTestId('assistant-msg').last().getByTestId('next-more').click();
  await page.locator('[data-testid="next-toolbox"][data-action="visual-polish"]').click();
  assert.match(await composer.inputValue(), /^Keep the green\n@impeccable-design-polish Audit visual hierarchy/);
  await clearContext();
  results.toolbox = 'ok';

  // 13c. Quote a selection from the transcript. The chip just closed made
  // the list taller: the scroll that clamps it, which hides the Quote
  // button as any scroll does, lands on the next frame.
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  await page.evaluate(() => {
    const p = [...document.querySelectorAll('[data-testid=assistant-msg] .md p')].pop();
    const range = document.createRange();
    range.selectNodeContents(p);
    const sel = getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
    p.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
  });
  await page.getByTestId('quote-selection').click();
  assert.match(await composer.inputValue(), /^> Wrote index\.html \(v5\)\.\n\n$/);
  await composer.fill('');
  results.quote = 'ok';
  await page.screenshot({ path: OUT + 'b3-studio-light.png' });

  // 13c2. Skills suggested from the prompt's words (bundled triggers):
  // nothing is staged until a chip is clicked, a dismissed one stays away
  // while the draft lasts, and a taken one goes out in `skillIds`.
  {
    const turns = await page.getByTestId('assistant-msg').count();
    const suggestion = (id) => page.locator(`[data-testid="skill-suggestion"][data-id="${id}"]`);
    const prompt = 'make an interactive chart with d3 for sales';
    await composer.fill('');
    await composer.pressSequentially(prompt);
    await page.getByTestId('skill-suggestion').first().waitFor();
    assert.equal(await page.getByTestId('skill-suggestion').first().getAttribute('data-id'), 'd3-visualization');
    assert.ok((await page.getByTestId('skill-suggestion').count()) <= 2, 'two chips at most');
    assert.equal(await page.getByTestId('context-chip').count(), 0, 'a suggestion stages nothing');
    assert.equal(await composer.inputValue(), prompt, 'a suggestion types nothing');
    // The name of the chip is its visible text.
    await page.getByRole('button', { name: 'Use skill: d3-visualization' }).waitFor();
    // A short prompt suggests nothing.
    await composer.fill('hello there');
    await expectPoll(() => page.getByTestId('skill-suggestion').count(), 0, 'no chips for "hello there"');
    // Dismissed: typing on (until another skill is offered, so the list
    // was worked out again) does not bring it back.
    await composer.fill(prompt);
    await suggestion('d3-visualization').waitFor();
    await suggestion('d3-visualization').getByTestId('skill-suggestion-dismiss').click();
    await suggestion('d3-visualization').waitFor({ state: 'detached' });
    await composer.press('End');
    await composer.pressSequentially(', then redesign existing project pages');
    await suggestion('redesign-existing-projects').waitFor();
    assert.equal(await suggestion('d3-visualization').count(), 0, 'a dismissed skill stays away');
    // A new draft offers it again; taking it mentions it like `@` does.
    await composer.fill('');
    await composer.pressSequentially(prompt);
    await suggestion('d3-visualization').waitFor();
    await page.screenshot({ path: OUT + 'skill-suggest-light.png' });
    await suggestion('d3-visualization').getByTestId('skill-suggestion-take').click();
    await page.locator('[data-testid="context-chip"][data-kind="skill"]', { hasText: 'd3-visualization' }).waitFor();
    assert.equal(await composer.inputValue(), `${prompt} @d3-visualization `);
    await suggestion('d3-visualization').waitFor({ state: 'detached' });
    await composer.press('Enter');
    await lastTurnDone(turns + 1);
    assert.deepEqual(runBodies.at(-1).skillIds, ['d3-visualization']);
    await expectPoll(() => page.getByTestId('skill-suggestion').count(), 0, 'chips gone with the sent draft');
    while ((await page.getByTestId('context-chip').count()) > 0) {
      await page.getByTestId('context-chip').first().locator('.chip-x').click();
    }
    results.skillSuggestions = 'ok';
  }

  // 13c3. "Skills: …" under a turn: the skill taken above, and a warning
  // for an `@` skill that is gone by the time the turn runs (the request
  // names one no skill has). The run still goes; both stay after a reload.
  {
    const turns = await page.getByTestId('assistant-msg').count();
    const taken = page.getByTestId('assistant-msg').nth(turns - 1);
    await taken.locator('[data-testid="turn-skill"][data-id="d3-visualization"]').waitFor();
    const gone = 'e2e-deleted-skill';
    const runs = '**/api/runs';
    await page.route(runs, async (route) => {
      const req = route.request();
      if (req.method() !== 'POST') return route.continue();
      const body = req.postDataJSON();
      await route.continue({ postData: JSON.stringify({ ...body, skillIds: [...(body.skillIds || []), gone] }) });
    });
    await composer.fill('one more pass');
    await composer.press('Enter');
    await lastTurnDone(turns + 1);
    await page.unroute(runs);
    const last = () => page.getByTestId('assistant-msg').nth(turns);
    assert.equal(await last().getAttribute('data-state'), 'succeeded', 'the run went without the skill');
    await last().locator(`[data-testid="turn-skill-missing"][data-id="${gone}"]`).waitFor();
    assert.match(await last().getByTestId('turn-skill-missing').textContent(), /@e2e-deleted-skill was not found; the agent did not get it/);
    assert.equal(await last().getByTestId('turn-skills').count(), 0, 'no "Skills" without one the agent got');
    await page.reload();
    await page.getByTestId('composer').waitFor();
    await page.getByTestId('assistant-msg').nth(turns).locator(`[data-testid="turn-skill-missing"][data-id="${gone}"]`).waitFor();
    await page.getByTestId('assistant-msg').nth(turns - 1).locator('[data-testid="turn-skill"][data-id="d3-visualization"]').waitFor();
    // A turn without a skill shows none.
    assert.equal(await page.getByTestId('assistant-msg').nth(1).locator('[data-testid="turn-skill"], [data-testid="turn-skill-missing"]').count(), 0);
    // The skill's name opens its page; back to the studio.
    await page.getByTestId('assistant-msg').nth(turns - 1).getByRole('button', { name: 'd3-visualization', exact: true }).click();
    await page.waitForURL('**/skills?skill=d3-visualization');
    await page.goBack();
    // The composer comes before the turns load: wait for all of them.
    await expectPoll(() => page.getByTestId('assistant-msg').count(), turns + 1, 'turns back after the skill page');
    results.turnSkills = 'ok';
  }

  // 13d. Stick to the bottom: scrolled up while a run streams, new output
  // keeps the reader's place and offers "Jump to latest", which goes back
  // and follows again; sending a message always goes to the end.
  {
    const size = page.viewportSize();
    await page.setViewportSize({ width: 1440, height: 600 });
    const list = page.getByTestId('messages');
    const metrics = () => list.evaluate((e) => ({ top: e.scrollTop, gap: e.scrollHeight - e.scrollTop - e.clientHeight, height: e.scrollHeight, client: e.clientHeight }));
    const turns = await page.getByTestId('assistant-msg').count();
    await composer.fill('a slow page');
    await composer.press('Enter');
    const live = page.getByTestId('assistant-msg').nth(turns);
    await until(async () => /step2 /.test(await live.textContent()), 'slow run streaming');
    assert.ok((await metrics()).gap <= 48, 'follows the stream at the end');
    // While it runs the button queues: icon beside the label, not the
    // queue panel's column layout.
    await composer.fill('next');
    const sendBtn = page.getByTestId('send');
    assert.equal(await sendBtn.evaluate((b) => b.classList.contains('queue')), false);
    assert.equal(await sendBtn.evaluate((b) => getComputedStyle(b).flexDirection), 'row');
    assert.ok((await sendBtn.boundingBox()).height <= 40, 'one-row Queue button');
    await composer.fill('');
    // The status line says what the run does in words, with a clock.
    const detail = live.locator('[data-testid="run-state"][data-phase="working"] .muted');
    const first = await detail.textContent();
    assert.match(first, /^(Waiting for the agent|Writing the reply)(?: · last: \S+)? · \d+:\d\d$/);
    const clock = (s) => s.split(' · ').pop();
    await until(async () => clock(await detail.textContent()) !== clock(first), 'the run clock ticks', 3000);
    // Output lands before the scroll's event, as a scrollbar drag or Home
    // mid-stream can see: the move up still counts.
    await list.evaluate((e) => {
      e.scrollTo(0, 0);
      e.append(document.createComment('output'));
      e.lastChild.remove();
    });
    await until(async () => (await metrics()).top === 0, 'scrolled up');
    const before = await metrics();
    // The streamed words wrap about every eight steps at this width, so a
    // fixed step may still sit on the line `before` already had (when the
    // run clock ticked late): wait for the list to grow instead.
    await until(async () => (await metrics()).height > before.height, `the list grew (from ${before.height})`);
    const after = await metrics();
    assert.equal(after.top, 0, 'new output does not pull the reader down');
    await page.getByTestId('jump-latest').waitFor();
    await page.screenshot({ path: OUT + 'chat-jump-latest.png' });
    await page.getByTestId('jump-latest').click();
    await until(async () => (await metrics()).gap <= 48, 'jumped to latest');
    assert.equal(await page.getByTestId('jump-latest').count(), 0, 'no button at the end');
    await until(async () => /step14 /.test(await live.textContent()), 'still streaming');
    assert.ok((await metrics()).gap <= 48, 'follows again after the jump');
    await lastTurnDone(turns + 1);
    // Done with no plan left: the process folds, its clock stays put and
    // the reply stays outside it, in view.
    const proc = live.getByTestId('process');
    await until(async () => (await proc.evaluate((d) => d.open)) === false, 'process folds once done');
    const worked = await live.getByTestId('process-summary').textContent();
    assert.match(worked, /^Worked for \d+:\d\d · 1 step$/);
    await sleep(1200);
    assert.equal(await live.getByTestId('process-summary').textContent(), worked, 'the clock is frozen');
    await live.getByText(/Wrote index\.html \(v\d+\)/).waitFor();
    await list.evaluate((e) => e.scrollTo(0, 0));
    await until(async () => (await metrics()).top === 0, 'scrolled up again');
    // The deliverable check answers after the turn rendered (CI, PR #206):
    // its warning under the list makes the list shorter, with nothing
    // changing inside it, and the end must stay in view.
    let releaseCheck;
    const checkHeld = new Promise((r) => (releaseCheck = r));
    const deliverable = '**/api/runs/*/deliverable';
    await page.route(deliverable, async (route) => {
      await checkHeld;
      await route.continue();
    });
    await composer.fill('back to the end');
    await composer.press('Enter');
    await lastTurnDone(turns + 2);
    // Turn files and next steps render a moment after the run ends.
    await until(async () => (await metrics()).gap <= 48, 'sending goes to the end');
    // Released once nothing in the list changed for a while: the list's
    // own changes (turn files read again) would scroll it to the end and
    // hide the bug.
    await list.evaluate((e) => {
      window.__listChanged = performance.now();
      new MutationObserver(() => (window.__listChanged = performance.now())).observe(e, { childList: true, subtree: true, characterData: true, attributes: true });
    });
    const listQuiet = (label) => until(() => list.evaluate(() => performance.now() - window.__listChanged > 600), `${label}: the list quiet`);
    await listQuiet('the deliverable check');
    const box = (await metrics()).client;
    releaseCheck();
    await page.getByTestId('deliverable-warning').waitFor();
    await until(async () => (await metrics()).client < box, 'the warning made the list shorter');
    await until(async () => (await metrics()).gap <= 48, 'a panel under the list coming keeps the end in view');
    await page.unroute(deliverable);
    // An image in the last turn loads after it joined the list: the turn
    // grows with nothing added to the list. At the end, it stays in view;
    // up the transcript, the reader stays put. (In a turn above the view,
    // the browser's scroll anchoring would keep the end in view anyway.)
    const last = page.getByTestId('assistant-msg').last();
    const held = [];
    await page.route('**/e2e-slow-*.svg', async (route) => {
      await new Promise((r) => held.push(r));
      await route.fulfill({ contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="240"/>' });
    });
    const addImage = (n) => last.evaluate((m, n) => {
      const img = document.createElement('img');
      img.src = `/e2e-slow-${n}.svg`;
      img.style.display = 'block';
      img.style.width = '40px';
      m.append(img);
    }, n);
    await addImage(1);
    await until(async () => held.length === 1, 'the image requested');
    await until(async () => (await metrics()).gap <= 48, 'at the end before the image loads');
    await listQuiet('the first image');
    const short = (await metrics()).height;
    held.shift()();
    await until(async () => (await metrics()).height >= short + 200, 'the image loaded');
    await until(async () => (await metrics()).gap <= 48, 'an image loading keeps the end in view');
    await list.evaluate((e) => e.scrollTo(0, 0));
    await until(async () => (await metrics()).top === 0, 'scrolled up for the image');
    await addImage(2);
    await until(async () => held.length === 1, 'the second image requested');
    const tall = (await metrics()).height;
    held.shift()();
    await until(async () => (await metrics()).height >= tall + 200, 'the second image loaded');
    // The resize observer reports in the frame that laid the image out
    // (after that frame's animation callbacks): two frames on, it has.
    await list.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    assert.equal((await metrics()).top, 0, 'an image loading does not pull the reader down');
    await page.unroute('**/e2e-slow-*.svg');
    await last.locator('img[src^="/e2e-slow-"]').evaluateAll((imgs) => imgs.forEach((i) => i.remove()));
    // An item gone from the list is no longer watched for its size: the
    // turns of a conversation left are not kept alive by the observer.
    await page.evaluate(() => {
      const watched = new Map();
      const P = ResizeObserver.prototype;
      const own = { observe: P.observe, unobserve: P.unobserve, disconnect: P.disconnect };
      window.__roRestore = () => Object.assign(P, own);
      window.__roWatches = (e) => [...watched.values()].some((s) => s.has(e));
      P.observe = function (e, o) {
        if (!watched.has(this)) watched.set(this, new Set());
        watched.get(this).add(e);
        return own.observe.call(this, e, o);
      };
      P.unobserve = function (e) {
        watched.get(this)?.delete(e);
        return own.unobserve.call(this, e);
      };
      P.disconnect = function () {
        watched.delete(this);
        return own.disconnect.call(this);
      };
    });
    const probeWatched = () => page.evaluate(() => window.__roWatches(window.__probe));
    await list.evaluate((e) => e.append((window.__probe = document.createElement('div'))));
    await until(probeWatched, 'an item added to the list is watched');
    await page.evaluate(() => window.__probe.remove());
    await until(async () => !(await probeWatched()), 'an item gone from the list is no longer watched');
    await page.evaluate(() => {
      window.__roRestore();
      delete window.__probe;
    });
    // The preview head does not name the file again: the tab above does.
    assert.equal(await page.locator('.preview-head .path-title').count(), 0, 'no file name in the preview head');
    await page.setViewportSize({ width: 1100, height: 760 });
    await page.screenshot({ path: OUT + 'chat-1100.png' });
    await page.setViewportSize(size);
    results.stickToBottom = 'ok';
  }

  // 13e. A trackpad moves a few px per event while tokens land every
  // 30 ms: small steps up still leave the end and stay put; a panel under
  // the list going, or a pinch, does not. A message the
  // queue sends on its own once the run ends does not pull the reader
  // down either; Jump pressed from the keyboard leaves focus in the
  // composer.
  {
    const size = page.viewportSize();
    await page.setViewportSize({ width: 1440, height: 600 });
    const list = page.getByTestId('messages');
    const metrics = () => list.evaluate((e) => ({ top: e.scrollTop, gap: e.scrollHeight - e.scrollTop - e.clientHeight, height: e.scrollHeight, client: e.clientHeight }));
    const turns = await page.getByTestId('assistant-msg').count();
    await composer.fill('a rapid page');
    await composer.press('Enter');
    const live = page.getByTestId('assistant-msg').nth(turns);
    await until(async () => /line20\b/.test(await live.textContent()), 'rapid run streaming');
    assert.ok((await metrics()).gap <= 48, 'follows the rapid stream');
    // At the end, the queue panel under the list going (its message
    // removed) makes the list taller; the browser clamps scrollTop, which
    // is not the reader scrolling up.
    await composer.fill('a dropped note');
    await composer.press('Enter');
    const queuedItem = page.getByTestId('queued');
    await queuedItem.waitFor();
    await page.waitForTimeout(300);
    await queuedItem.getByRole('button', { name: 'Delete' }).click();
    await queuedItem.waitFor({ state: 'detached' });
    await page.waitForTimeout(500);
    const dropped = await metrics();
    assert.ok(dropped.gap <= 48, `a panel under the list going keeps the follow (gap ${dropped.gap})`);
    assert.equal(await page.getByTestId('jump-latest').count(), 0, 'no Jump after the panel went');
    // A trackpad pinch is a wheel with ctrlKey: it scrolls nothing. Many
    // of them over 400 ms, so one lands between our scroll to the end and
    // the next token (a single one is undone by that scroll's event).
    await list.evaluate((e) => new Promise((done) => {
      const t = setInterval(() => e.dispatchEvent(new WheelEvent('wheel', { deltaY: -10, ctrlKey: true, bubbles: true })), 4);
      setTimeout(() => { clearInterval(t); done(); }, 400);
    }));
    await page.waitForTimeout(300);
    assert.ok((await metrics()).gap <= 48, 'a pinch keeps the follow');
    assert.equal(await page.getByTestId('jump-latest').count(), 0, 'no Jump after a pinch');
    const box = await list.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    for (let i = 0; i < 20; i += 1) {
      await page.mouse.wheel(0, -10);
      await page.waitForTimeout(16);
    }
    await page.waitForTimeout(300);
    const held = await metrics();
    assert.ok(held.gap > 48, `10 px wheel steps leave the end (gap ${held.gap})`);
    await page.waitForTimeout(500);
    const later = await metrics();
    assert.ok(later.height > held.height, `still streaming (${held.height} → ${later.height})`);
    assert.ok(Math.abs(later.top - held.top) <= 1, `new output does not pull the reader down (${held.top} → ${later.top})`);
    await page.getByTestId('jump-latest').waitFor();
    // Queued now, sent by the queue once this run ends.
    await composer.fill('a queued note');
    await composer.press('Enter');
    await lastTurnDone(turns + 2);
    await page.waitForTimeout(300);
    // The browser's scroll anchoring may shift `scrollTop` as the ended
    // turn re-renders; what counts is that the list stays away from the end.
    const queued = await metrics();
    console.log('[chat-e2e] queue sent', JSON.stringify({ held, queued }));
    assert.ok(queued.gap > 48, `the queue sending does not pull the reader down (gap ${queued.gap})`);
    assert.equal(await page.getByTestId('jump-latest').count(), 1, 'Jump still offered');
    await page.getByTestId('jump-latest').focus();
    await page.keyboard.press('Enter');
    await until(async () => (await metrics()).gap <= 48, 'jumped from the keyboard');
    assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'composer', 'focus lands in the composer');
    await page.setViewportSize(size);
    results.trackpadFollow = 'ok';
  }

  // 14. Reconnect after the run stream drops.
  // A non-200 answer makes the browser give up on the stream (a plain drop
  // is retried by EventSource on its own).
  await page.route('**/api/runs/*/events', (route) => route.fulfill({ status: 503, body: 'down' }));
  await composer.fill('hello again');
  await composer.press('Enter');
  await page.getByTestId('reconnect').waitFor();
  await page.unroute('**/api/runs/*/events');
  await sleep(500);
  await page.getByTestId('reconnect').click();
  await until(async () => (await page.getByTestId('assistant-msg').last().getAttribute('data-state')) === 'succeeded', 'reconnected turn');
  assert.equal(await page.getByTestId('reconnect').count(), 0);
  results.reconnect = 'ok';

  // 14b. The agent crashes mid-turn (stack trace on stderr, exit 1): the
  // turn says what went wrong in words, offers Retry, and shows the
  // agent's whole output on request.
  const turnsBefore = await page.getByTestId('assistant-msg').count();
  await composer.fill('a pricing page, then crash');
  await composer.press('Enter');
  await lastTurnDone(turnsBefore + 1);
  const crashed = page.getByTestId('assistant-msg').last();
  assert.equal(await crashed.getAttribute('data-state'), 'failed');
  const crashError = crashed.getByRole('alert');
  await crashError.getByText('Error: ENOSPC: no space left on device, write').waitFor();
  assert.equal(await crashError.count(), 1, 'one error message');
  assert.doesNotMatch(await crashError.textContent(), /at writeFileSync|Node\.js v/, 'a stack frame is not the message');
  const failedLine = crashed.locator('[data-testid="run-state"][data-phase="failed"] strong');
  assert.equal(await failedLine.evaluate((e) => e.getClientRects().length), 1, '"Failed" on one line');
  await crashed.getByTestId('next-retry').waitFor();
  // The output's summary shows it opens (a chevron that turns) and is a
  // full touch target on a phone.
  const logSummary = crashed.getByTestId('run-log').locator('summary');
  const chevron = logSummary.locator('.ico:last-child');
  assert.equal(await logSummary.locator('.ico').count(), 2, 'icon and chevron');
  assert.equal(await chevron.evaluate((e) => getComputedStyle(e).transform), 'none');
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 390, height: 844 });
  // (At 390 the chat may sit behind the preview tab: read the rule.)
  assert.equal(await logSummary.evaluate((e) => getComputedStyle(e).minHeight), '44px', 'agent output summary is 44 px tall at 390');
  await page.setViewportSize(viewport);
  await logSummary.click();
  await until(async () => (await chevron.evaluate((e) => getComputedStyle(e).transform)) !== 'none', 'chevron turns when open');
  await until(async () => /at writeFileSync \(node:fs:2306:26\)/.test(await crashed.getByTestId('run-log-text').textContent()), 'agent output shown');
  assert.match(await crashed.getByTestId('run-log-text').textContent(), /^node:fs:927\n[\s\S]*\nError: ENOSPC[\s\S]*\nNode\.js v26\.7\.0\n?$/);
  await page.screenshot({ path: OUT + 'chat-run-failed.png' });
  await crashed.getByTestId('next-retry').click();
  await lastTurnDone(turnsBefore + 2);
  assert.match(runBodies.at(-1).message, /a pricing page, then crash/);
  // Reopened with the run's log out of reach: the output says it could not
  // be loaded, not that the agent wrote nothing.
  await page.route('**/api/runs/*/events', (route) => route.fulfill({ status: 500, body: 'down' }));
  await page.reload();
  const reopened = page.getByTestId('assistant-msg').nth(turnsBefore);
  await page.getByTestId('assistant-msg').nth(turnsBefore + 1).waitFor();
  await reopened.getByTestId('run-log').locator('summary').click();
  await reopened.getByTestId('run-log-failed').waitFor();
  await page.unroute('**/api/runs/*/events');
  // Reopened: the failed turn still says what went wrong (the stored turn
  // keeps only the agent's events; the message comes from the run's log).
  await page.reload();
  await page.getByTestId('assistant-msg').nth(turnsBefore).getByRole('alert').getByText('Error: ENOSPC: no space left on device, write').waitFor();
  await page.screenshot({ path: OUT + 'chat-run-failed-reopened.png' });
  results.runFailed = 'ok';

  // 14c. Moves up the wheel does not show, seen before the scroll they
  // cause (a token landing first would undo it): a key, a finger on the
  // list. A wheel in a box inside the list (the failed turn's open log)
  // scrolls that box, not the list: the follow stays.
  {
    const size = page.viewportSize();
    await page.setViewportSize({ width: 1440, height: 600 });
    const list = page.getByTestId('messages');
    const gap = () => list.evaluate((e) => e.scrollHeight - e.scrollTop - e.clientHeight);
    const streams = async (label) => {
      const h = await list.evaluate((e) => e.scrollHeight);
      await until(async () => (await list.evaluate((e) => e.scrollHeight)) > h + 100, label);
    };
    // The failed turn's output, open again after the reloads above.
    const failed = page.getByTestId('assistant-msg').nth(turnsBefore);
    await failed.getByTestId('run-log').locator('summary').click();
    const log = failed.getByTestId('run-log-text');
    await until(async () => /Node\.js v/.test(await log.textContent()), 'agent output shown again');
    await log.evaluate((e) => { e.style.maxHeight = '60px'; e.scrollTop = 30; });
    assert.ok((await log.evaluate((e) => e.scrollTop)) > 0, 'the log can go up');
    const startRapid = async () => {
      const turns = await page.getByTestId('assistant-msg').count();
      await composer.fill('a rapid page');
      await composer.press('Enter');
      const live = page.getByTestId('assistant-msg').nth(turns);
      await until(async () => /line20\b/.test(await live.textContent()), 'rapid run streaming');
      assert.ok((await gap()) <= 48, 'follows the rapid stream');
      return turns;
    };
    let turns = await startRapid();
    await log.evaluate((e) => e.dispatchEvent(new WheelEvent('wheel', { deltaY: -10, bubbles: true })));
    await streams('streams after the wheel in the log');
    assert.ok((await gap()) <= 48, 'a wheel in the log keeps the follow');
    // A finger on the list holds it: output does not scroll under it, and
    // letting go at the end catches up.
    const touch = (type, y) => list.evaluate((e, [type, y]) => {
      const t = new Touch({ identifier: 1, target: e, clientX: 200, clientY: y });
      const touches = type === 'touchend' ? [] : [t];
      e.dispatchEvent(new TouchEvent(type, { touches, targetTouches: touches, changedTouches: [t], bubbles: true }));
    }, [type, y]);
    await touch('touchstart', 300);
    await streams('streams under the finger');
    assert.ok((await gap()) > 48, 'output does not scroll under a finger');
    await touch('touchend', 300);
    await until(async () => (await gap()) <= 48, 'letting go at the end catches up');
    // Let go right after the list scrolled, before its `scroll` event:
    // that is a move up, not the end to catch up with.
    await list.evaluate((e) => {
      const at = (type, y) => {
        const t = new Touch({ identifier: 1, target: e, clientX: 200, clientY: y });
        const touches = type === 'touchend' ? [] : [t];
        e.dispatchEvent(new TouchEvent(type, { touches, targetTouches: touches, changedTouches: [t], bubbles: true }));
      };
      at('touchstart', 300);
      e.scrollBy(0, -200);
      at('touchend', 300);
    });
    await streams('streams after letting go');
    assert.ok((await gap()) > 48, 'letting go after a drag keeps the place');
    await page.getByTestId('jump-latest').click();
    await until(async () => (await gap()) <= 48, 'jumped to latest');
    // The finger dragging the content down is a move up (the browser's
    // scroll done here, right after the event, as a drag does).
    await touch('touchstart', 300);
    await touch('touchmove', 340);
    await list.evaluate((e) => e.scrollBy(0, -200));
    await touch('touchend', 340);
    await streams('streams after the drag');
    assert.ok((await gap()) > 48, 'a drag down stops the follow');
    await page.getByTestId('jump-latest').click();
    await until(async () => (await gap()) <= 48, 'jumped to latest');
    await lastTurnDone(turns + 1);
    // Page Up with focus on the page, after a press in the list, then its
    // scroll.
    turns = await startRapid();
    await list.evaluate((e) => {
      const r = e.getBoundingClientRect();
      for (const type of ['pointerdown', 'pointerup']) {
        e.dispatchEvent(new PointerEvent(type, { pointerType: 'mouse', clientX: r.left + 20, clientY: r.top + 20, bubbles: true }));
      }
    });
    await page.evaluate(() => document.activeElement?.blur());
    await page.evaluate(() => document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'PageUp', bubbles: true, cancelable: true })));
    await list.evaluate((e) => e.scrollBy(0, -200));
    await streams('streams after Page Up');
    assert.ok((await gap()) > 48, 'Page Up stops the follow');
    await page.getByTestId('jump-latest').waitFor();
    await page.getByTestId('jump-latest').click();
    await lastTurnDone(turns + 1);
    await page.setViewportSize(size);
    results.keysAndTouch = 'ok';
  }

  // 15. Rename and delete conversations.
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('rename-conversation').click();
  // Opened twice and typed with the keyboard: the field must take the
  // focus each time (the `autofocus` attribute works once a page, QA-094).
  const focused = (id) => until(async () => page.evaluate((id) => document.activeElement?.dataset.testid === id, id), `${id} focused`);
  await focused('conversation-title');
  await page.keyboard.press('Escape');
  await page.getByTestId('rename-form').waitFor({ state: 'detached' });
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('rename-conversation').click();
  await focused('conversation-title');
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.type('Hero ideas');
  await page.keyboard.press('Enter');
  await until(async () => (await page.getByTestId('conversation').evaluate((e) => e.selectedOptions[0]?.textContent)) === 'Hero ideas', 'Hero ideas selected');
  await until(async () => (await api(`/api/projects/${projectId}/conversations`)).conversations.some((c) => c.title === 'Hero ideas'), 'title saved');
  await page.getByTestId('new-conversation').click();
  await until(async () => (await page.locator('[data-testid="conversation"] option').count()) === 2, 'second conversation');
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('delete-conversation').click();
  await page.getByTestId('delete-conversation-dialog').waitFor();
  await page.getByTestId('confirm-delete-conversation').click();
  await until(async () => (await page.locator('[data-testid="conversation"] option').count()) === 1, 'deleted');
  await until(async () => (await page.getByTestId('conversation').evaluate((e) => e.selectedOptions[0]?.textContent)) === 'Hero ideas', 'Hero ideas selected');
  await until(async () => (await page.getByTestId('assistant-msg').count()) > 0, 'remaining conversation shown');
  results.conversations = 'ok';

  // 16. Collapse (from the chat's ⋯, #566) and resize the chat pane.
  await page.getByTestId('conversation-menu').click();
  await page.getByTestId('collapse-chat').click();
  await page.getByTestId('show-chat').waitFor();
  assert.equal(await page.locator('.chat').isVisible(), false);
  await page.getByTestId('show-chat').click();
  await page.locator('.chat').waitFor();
  const before = (await page.locator('.chat').boundingBox()).width;
  await page.getByTestId('chat-resizer').focus();
  for (let i = 0; i < 3; i++) await page.keyboard.press('ArrowRight');
  await until(async () => Math.abs((await page.locator('.chat').boundingBox()).width - (before + 48)) < 2, 'keyboard resize');
  const box = await page.getByTestId('chat-resizer').boundingBox();
  await page.mouse.move(box.x + 4, box.y + 200);
  await page.mouse.down();
  await page.mouse.move(box.x + 4 + 2000, box.y + 200, { steps: 5 });
  await page.mouse.up();
  const wide = (await page.locator('.chat').boundingBox()).width;
  assert.ok(wide <= 1440 - 400, `workspace keeps 400 px (chat ${wide})`);
  const stored = await page.evaluate(() => localStorage.getItem('od.studio.chat-width'));
  assert.equal(Math.round(Number(stored)), Math.round(wide));
  await page.reload();
  await page.getByTestId('composer').waitFor();
  assert.ok(Math.abs((await page.locator('.chat').boundingBox()).width - wide) < 2, 'width kept after reload');
  await page.evaluate(() => localStorage.removeItem('od.studio.chat-width'));
  await page.reload();
  await page.getByTestId('composer').waitFor();
  results.chatPane = 'ok';

  // 17. Link local code and reference another project from "+".
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('link-local-code').click();
  await page.getByTestId('link-path').fill(work);
  await page.getByTestId('link-submit').click();
  await until(async () => (await api(`/api/projects/${projectId}`)).project.metadata.linkedDirs.includes(work), 'linked');
  await page.getByTestId('folder-dialog').waitFor({ state: 'detached' });
  await page.keyboard.press('Escape');
  const other = await api('/api/projects', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name: 'Brand kit' }) });
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('reference-project').click();
  await page.locator('[data-testid="reference-item"]', { hasText: 'Brand kit' }).click();
  await until(async () => /Brand kit/.test(await composer.inputValue()), 'reference text');
  await page.keyboard.press('Escape');
  assert.match(await composer.inputValue(), /Use the project “Brand kit” as a reference/);
  const dirs = (await api(`/api/projects/${projectId}`)).project.metadata.linkedDirs;
  assert.ok(dirs.some((d) => d.endsWith(`/projects/${other.project.id}`)), JSON.stringify(dirs));
  await page.getByTestId('plus-menu').click();
  assert.equal(await page.getByTestId('linked-dir').count(), 3);
  await page.getByTestId('unlink-dir').last().click();
  await until(async () => (await api(`/api/projects/${projectId}`)).project.metadata.linkedDirs.length === 2, 'unlinked');
  await page.keyboard.press('Escape');
  await composer.fill('');
  results.linkedFolders = 'ok';

  // 17b. "+" ▸ "From folder" on Home opens a project over an existing folder.
  await page.goto(BASE + '/');
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('action-from-folder').click();
  await focused('from-folder-path');
  await page.keyboard.press('Escape');
  await page.getByTestId('from-folder-form').waitFor({ state: 'detached' });
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('action-from-folder').click();
  await focused('from-folder-path');
  // Letter by letter: each one must land in the same, still focused field.
  await page.keyboard.type(join(work, 'site'));
  assert.equal(await page.getByTestId('from-folder-path').inputValue(), join(work, 'site'));
  await page.getByTestId('from-folder-open').click();
  await page.waitForURL((u) => u.pathname.startsWith('/projects/') && !u.pathname.endsWith(projectId));
  const imported = (await api(`/api/projects/${page.url().split('/projects/')[1]}`)).project;
  assert.equal(imported.metadata.baseDir, join(work, 'site'));
  results.fromFolder = 'ok';

  // 17c. Skills the user did not type. A project's own skill is marked
  // "(from project)" and stays on a turn reloaded while it still runs; a
  // Remix project's design template is named, not linked (it has no skill
  // page); a project skill that is gone is warned about without an `@`.
  {
    const project = async (body) => {
      const r = await api('/api/projects', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
      return r.project.id;
    };
    const first = () => page.getByTestId('assistant-msg').first();
    const sendIn = async (id, text) => {
      await page.goto(`${BASE}/projects/${id}`);
      await page.getByTestId('composer').fill(text);
      await page.getByTestId('composer').press('Enter');
    };

    await sendIn(await project({ name: 'Own skill', skillId: 'd3-visualization' }), 'a slow page');
    const own = '[data-testid="turn-skill"][data-id="d3-visualization"][data-source="project"][data-kind="skill"]';
    await first().locator(own).waitFor();
    assert.match(await first().locator(own).textContent(), /\(from project\)/);
    // A touch target as tall as the next-step actions on a phone.
    const wide = page.viewportSize();
    await page.setViewportSize({ width: 390, height: 844 });
    await expectPoll(async () => (await first().locator(own).locator('button').boundingBox()).height >= 44, true, 'skill name 44 px high at 390');
    await page.setViewportSize(wide);
    await until(async () => /step2 /.test(await first().textContent()), 'slow run streaming');
    await page.reload();
    await first().locator(own).waitFor();
    assert.equal(await first().getAttribute('data-state'), 'running', 'reloaded while the run goes on');
    await until(async () => /step3[0-9] /.test(await first().textContent()), 'the run streams again after the reload');
    await first().locator(own).waitFor();
    await lastTurnDone(1);

    const remix = await api('/api/design-templates/blog-post/remix', { method: 'POST' });
    await sendIn(remix.project.id, 'hello');
    await lastTurnDone(1);
    const template = first().locator('[data-testid="turn-skill"][data-id="blog-post"][data-kind="design_template"]');
    await template.waitFor();
    assert.equal(await template.locator('button').count(), 0, 'a design template is not a link to a skill page');

    await sendIn(await project({ name: 'Gone skill', skillId: 'e2e-gone-project-skill' }), 'hello');
    await lastTurnDone(1);
    const gone = first().locator('[data-testid="turn-skill-missing"][data-id="e2e-gone-project-skill"][data-source="project"]');
    await gone.waitFor();
    assert.equal((await gone.textContent()).trim(), 'Project skill e2e-gone-project-skill was not found; the agent did not get it');
    assert.equal(await first().getAttribute('data-state'), 'succeeded', 'the run went without it');

    results.unaskedSkills = 'ok';
  }

  // 17b. A file still being written is named in the chat and the empty
  // preview from the first bytes of its call (`tool_in_flight`): the mock
  // pauses 2 s right after the path, before any content or `tool_use`.
  {
    const r = await api('/api/projects', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name: 'In flight' }) });
    await page.goto(`${BASE}/projects/${r.project.id}`);
    await page.getByTestId('preview-empty').waitFor();
    await page.getByTestId('composer').fill('an inflight page');
    const sent = Date.now();
    await page.getByTestId('composer').press('Enter');
    const live = page.getByTestId('assistant-msg').first();
    const detail = live.locator('[data-testid="run-state"][data-phase="working"] .muted');
    const writing = page.getByTestId('preview-writing');
    await until(async () => /^Writing index\.html · \d+ B · \d+:\d\d$/.test((await detail.textContent().catch(() => '')) || ''), 'chat names the file in flight', 5000);
    const named = Date.now() - sent;
    assert.match(await writing.textContent(), /^Writing index\.html · \d+ B$/);
    // Named from the path alone: no tool row yet, the call is not whole.
    assert.equal(await live.locator('.tool-summary').count(), 0, 'no tool row before the call is whole');
    await page.screenshot({ path: OUT + 'chat-in-flight.png' });
    // Then it grows with the content, kilobyte by kilobyte.
    await until(async () => / · [2-9] KB · /.test(await detail.textContent()), 'the size grows', 8000);
    await lastTurnDone(1);
    assert.equal(await writing.count(), 0, 'gone once the page is there');
    assert.doesNotMatch(await live.textContent(), / KB/, 'no size left once the call is whole');
    results.inFlight = `named after ${named} ms`;
  }

  // 18. Dark screenshots of the new pieces, then Vietnamese strings.
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.getByTestId('plus-menu').click();
  await sleep(400); // pop-in animation
  await page.screenshot({ path: OUT + 'b3-studio-dark.png' });
  await page.keyboard.press('Escape');
  await page.goto(BASE + '/');
  await page.locator('[data-testid="chip"][data-chip="image"]').click();
  await page.getByTestId('brief').pressSequentially('@');
  await page.getByTestId('mention-palette').waitFor();
  await sleep(400);
  await page.screenshot({ path: OUT + 'b3-home-dark.png' });
  await page.emulateMedia({ colorScheme: 'light' });
  await page.getByTestId('brief').press('Escape');
  assert.equal((await fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ locale: 'vi' }) })).status, 200);
  await page.reload();
  await page.locator('[data-testid="plus-menu"][aria-label="Thêm ngữ cảnh"]').waitFor();
  await page.getByTestId('home-title').getByText('Cùng tạo', { exact: false }).waitFor();
  await page.goto(projectUrl);
  await page.locator('[data-testid="conversation-menu"][aria-label="Thao tác cuộc trò chuyện"]').waitFor();
  results.vietnamese = 'ok';

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(' | ')}`);
  assert.deepEqual(external, [], `external requests: ${external.join(', ')}`);
  results.externalRequests = 0;
  log('PASS', JSON.stringify(results));
} catch (e) {
  log('FAIL', e.stack || e);
  await browser?.contexts()[0]?.pages()[0]?.screenshot({ path: OUT + 'chat-failure.png' }).catch(() => {});
  log('so far', JSON.stringify(results));
  process.exitCode = 1;
} finally {
  await browser?.close();
  daemon.kill();
  rmSync(data, { recursive: true, force: true });
  rmSync(work, { recursive: true, force: true });
}
