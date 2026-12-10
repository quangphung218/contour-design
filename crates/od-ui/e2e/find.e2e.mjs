// UI e2e, Find in project (#529). Cmd/Ctrl+Shift+F opens the panel in the
// files' column; "ngan hang" finds "Ngân hàng" in every file, grouped by
// file with the line. A row opens the code at its line; the eye outlines
// the element in the preview (and closes the Comments tool first). A file
// written while the panel is open shows up, and the focus stays on the row
// it was on. A bad regex says so. Esc closes the panel only (comment mode
// stays), and the focus goes back where it was, the composer's text kept.
// axe finds nothing critical or serious with the panel open. A match the
// source cannot place in the DOM (the parser moved an element, #563) has
// no eye.
//
// Port: OD_E2E_PORT + 26 (or OD_E2E_FIND_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { filesOpen } from './files-open.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_FIND_PORT || Number(process.env.OD_E2E_PORT || 17461) + 26);
const BASE = `http://127.0.0.1:${PORT}`;
const AXE = createRequire(import.meta.url).resolve('axe-core/axe.min.js');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:find]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  let last;
  while (Date.now() - start < timeout) {
    try {
      if (await fn()) return;
    } catch (e) {
      last = e;
    }
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}${last ? `: ${last.message}` : ''}`);
}

const data = mkdtempSync(join(tmpdir(), 'od-e2e-find-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon health');
  await fetch(`${BASE}/api/app-config`, {
    method: 'PUT', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ onboardingCompleted: true, agentId: 'claude', locale: 'en' }),
  });
  const pid = (await (await fetch(`${BASE}/api/projects`, json({ name: 'Bank' }))).json()).project.id;
  const write = async (name, content) => {
    const r = await fetch(`${BASE}/api/projects/${pid}/files`, json({ name, content, overwrite: true }));
    assert.equal(r.status, 200, `write ${name}`);
  };
  await write('index.html', '<!doctype html><html><body>\n<h1>Ngân hàng ABC</h1>\n<p>Lorem</p>\n</body></html>');
  // Tall enough that line 122 is below the code view's fold.
  const filler = Array.from({ length: 120 }, (_, i) => `<p>Row ${i}</p>`).join('\n');
  await write('pages/about.html', `<body>\n${filler}\n<p data-od-id="intro">Ngan hang so 1</p>\n</body>`);
  await write('styles.css', '/* NGÂN HÀNG */\nbody{}');

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(filesOpen);
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol);
    return local ? route.continue() : route.abort();
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 800));
  });
  const frame = page.frameLocator('iframe[data-testid="preview"]');
  const panel = page.getByTestId('find-panel');
  const groups = page.getByTestId('find-group');
  const paths = () => groups.evaluateAll((gs) => gs.map((g) => g.dataset.path));

  await page.goto(`${BASE}/projects/${pid}`);
  await frame.locator('h1', { hasText: 'Ngân hàng ABC' }).waitFor();
  const composer = page.getByTestId('composer');
  await composer.fill('a draft kept');
  await page.getByTestId('comment-mode').click();
  await until(async () => (await page.getByTestId('comment-mode').getAttribute('aria-pressed')) === 'true', 'comment mode on');

  // 1. The shortcut opens the panel from the composer, focus in its field.
  await composer.focus();
  await page.keyboard.press('ControlOrMeta+Shift+F');
  await panel.waitFor();
  await until(() => page.getByTestId('find-input').evaluate((el) => el === document.activeElement), 'focus in the field');
  await page.keyboard.type('ngan hang');
  await until(async () => (await groups.count()) === 3, 'three files found');
  assert.deepEqual(await paths(), ['index.html', 'pages/about.html', 'styles.css']);
  const indexRow = groups.nth(0).getByTestId('find-open');
  assert.equal(await indexRow.getAttribute('data-line'), '2');
  assert.equal(await groups.nth(0).locator('mark').innerText(), 'Ngân hàng');
  await page.getByTestId('find-summary').filter({ hasText: 'Matches: 3 · Files: 3' }).waitFor();
  assert.equal(await groups.nth(2).getByTestId('find-show').count(), 0, 'a stylesheet has no eye');

  // 2. axe with results shown.
  await page.addScriptTag({ path: AXE });
  const violations = await page.evaluate(async () => {
    const r = await window.axe.run(document.querySelector('[data-testid=find-panel]'), {
      runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] },
      iframes: false,
      resultTypes: ['violations'],
    });
    return r.violations
      .filter((v) => v.impact === 'critical' || v.impact === 'serious' || v.id === 'label-content-name-mismatch')
      .map((v) => `${v.id}: ${v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' | ')}`);
  });
  assert.deepEqual(violations, [], 'axe on the Find panel');

  // 3. Esc from an option closes the panel alone; comment mode stays, the
  // focus goes back to the composer and its text is there.
  await page.getByTestId('find-case').focus();
  await page.keyboard.press('Escape');
  await until(async () => (await panel.count()) === 0, 'panel closed');
  assert.equal(await page.getByTestId('comment-mode').getAttribute('aria-pressed'), 'true', 'Esc left comment mode on');
  await until(() => composer.evaluate((el) => el === document.activeElement), 'focus back in the composer');
  assert.equal(await composer.inputValue(), 'a draft kept');

  // 4. Open again: the search is still there. A row opens the code at its
  // line, scrolled to it.
  await page.keyboard.press('ControlOrMeta+Shift+F');
  await until(async () => (await groups.count()) === 3, 'results again');
  await groups.nth(1).getByTestId('find-open').click();
  const hit = page.locator('.code-view .code-line.hit');
  await hit.waitFor();
  assert.equal(await hit.getAttribute('data-line'), '122');
  assert.ok((await hit.innerText()).includes('Ngan hang so 1'));
  assert.ok(await hit.evaluate((el) => el.offsetTop > el.closest('.code-view').clientHeight), 'the line starts out of view');
  await until(() => hit.evaluate((el) => {
    const box = el.closest('.code-view').getBoundingClientRect();
    const r = el.getBoundingClientRect();
    return r.top >= box.top && r.bottom <= box.bottom;
  }), 'the line scrolled into view');

  // 5. Show in preview: from the code, index.html's heading; then, with the
  // Comments tool on, another file's element: the tool closes, that page
  // is shown and the element outlined.
  await groups.nth(0).getByTestId('find-show').click();
  await frame.locator('h1', { hasText: 'Ngân hàng ABC' }).waitFor();
  // The bridge's outline: a box of its own UI drawn over the element, the
  // element in view.
  const outlined = (sel) => frame.locator(sel).evaluate((el) => {
    const b = el.getBoundingClientRect();
    if (b.top < 0 || b.bottom > window.innerHeight) return false;
    return [...document.querySelectorAll('[data-od-bridge-ui]')].some((box) => {
      if (box.style.display === 'none' || !box.style.border.startsWith('2px')) return false;
      const a = box.getBoundingClientRect();
      return Math.abs(a.top - b.top) < 4 && Math.abs(a.left - b.left) < 4;
    });
  });
  await until(() => outlined('h1'), 'the heading outlined').catch(async (e) => {
    const boxes = await frame.locator('body').evaluate(() => [...document.querySelectorAll('[data-od-bridge-ui]')].map((b) => b.style.cssText));
    throw new Error(`${e.message}; boxes ${JSON.stringify(boxes)}`);
  });
  // The Comments tool (in ⋯) owns the outline of its selected comment.
  const commentsTool = async () => {
    const item = page.getByTestId('comments-tab');
    if (!(await item.isVisible().catch(() => false))) await page.getByTestId('tool-more').click();
    await item.waitFor({ timeout: 3000 });
    return item;
  };
  const commentsOn = async () => {
    try {
      return (await (await commentsTool()).getAttribute('aria-pressed')) === 'true';
    } finally {
      if (await page.locator('.menu-scrim').count()) await page.keyboard.press('Escape');
    }
  };
  await (await commentsTool()).click();
  await until(commentsOn, 'the Comments tool on');
  await until(async () => (await panel.count()) === 1, 'Find still open beside it');
  await groups.nth(1).getByTestId('find-show').click();
  await until(async () => !(await commentsOn()), 'the Comments tool closed');
  await frame.locator('[data-od-id="intro"]').waitFor();
  await until(() => outlined('[data-od-id="intro"]'), 'the element outlined in view');

  // 6. A file written while the panel is open shows up; the row in focus
  // keeps its node and the focus.
  const kept = groups.nth(1).getByTestId('find-open');
  await kept.focus();
  await kept.evaluate((el) => { el.dataset.keep = '1'; });
  await write('notes.md', 'Ngân hàng mới');
  await until(async () => (await groups.count()) === 4, 'the new file found');
  assert.deepEqual(await paths(), ['index.html', 'notes.md', 'pages/about.html', 'styles.css']);
  assert.ok(await page.evaluate(() => document.activeElement?.dataset.keep === '1'), 'the focus stayed on its row');

  // 7. A bad regex says so, then a good one finds.
  await page.getByTestId('find-regex').click();
  await page.getByTestId('find-input').fill('(ngan');
  await page.getByTestId('find-error').waitFor();
  assert.match(await page.getByTestId('find-error').innerText(), /regular expression/i);
  await page.getByTestId('find-input').fill('h[aà]ng\\s+ABC');
  await until(async () => (await groups.count()) === 1, 'the regex finds');
  assert.deepEqual(await paths(), ['index.html']);

  // 8. The row opened stays marked only while the panel is open, and the
  // code is scrolled to it once: a read again of the file keeps the place.
  await page.getByTestId('find-regex').click();
  await page.getByTestId('find-input').fill('ngan hang so');
  await until(async () => JSON.stringify(await paths()) === '["pages/about.html"]', 'about.html alone');
  await groups.nth(0).getByTestId('find-open').click();
  await until(async () => (await hit.getAttribute('data-line')) === '122', 'line 122 marked');
  const codeView = page.locator('.code-view');
  await until(() => hit.evaluate((el) => el.getBoundingClientRect().top >= el.closest('.code-view').getBoundingClientRect().top), 'scrolled to it');
  await codeView.evaluate((el) => { el.scrollTop = 0; });
  await write('pages/about.html', `<body data-v="2">\n${filler}\n<p data-od-id="intro">Ngan hang so 1</p>\n</body>`);
  await page.locator('.code-view .code-line[data-line="1"]', { hasText: 'data-v="2"' }).waitFor();
  await sleep(300);
  assert.equal(await codeView.evaluate((el) => el.scrollTop), 0, 'a read again scrolled back to the row');
  await page.getByTestId('find-close').click();
  await until(async () => (await panel.count()) === 0, 'panel closed');
  await until(async () => (await page.locator('.code-view .code-line.hit').count()) === 0, 'no line marked once closed');

  // 9. A line past the 4,000 the code view draws: the lines around it are
  // drawn, numbered as in the file, and the note says which.
  const far = Array.from({ length: 5_000 }, (_, i) => (i === 4_499 ? 'Ngân hàng far away' : `line ${i + 1}`)).join('\n');
  await write('long.txt', far);
  await page.keyboard.press('ControlOrMeta+Shift+F');
  await page.getByTestId('find-input').fill('far away');
  await until(async () => JSON.stringify(await paths()) === '["long.txt"]', 'long.txt found');
  assert.equal(await groups.nth(0).getByTestId('find-open').getAttribute('data-line'), '4500');
  await groups.nth(0).getByTestId('find-open').click();
  await until(async () => (await hit.getAttribute('data-line').catch(() => null)) === '4500', 'line 4500 drawn and marked');
  assert.ok((await hit.innerText()).includes('far away'));
  assert.equal(await page.getByTestId('code-cut').innerText(), 'Showing lines 1001–5000 of 5000.');
  await until(() => hit.evaluate((el) => {
    const box = el.closest('.code-view').getBoundingClientRect();
    const r = el.getBoundingClientRect();
    return r.top >= box.top && r.bottom <= box.bottom;
  }), 'line 4500 in view');
  await page.getByTestId('find-close').click();
  await until(async () => (await panel.count()) === 0, 'panel closed');

  // 10. A shortcut pressed while a files panel dialog is open does not
  // take its panel away (review of #534): the text typed stays.
  await page.getByTestId('files-new').click();
  await page.getByTestId('files-paste').click();
  const fileDialog = page.getByTestId('file-dialog');
  await fileDialog.waitFor();
  await page.getByTestId('file-dialog-text').fill('PASTED TEXT kept');
  for (const keys of ['ControlOrMeta+Shift+F', 'ControlOrMeta+b']) {
    await page.getByTestId('file-dialog-text').focus();
    await page.keyboard.press(keys);
    await sleep(300);
    assert.equal(await panel.count(), 0, `${keys} opened Find over the dialog`);
    assert.equal(await fileDialog.count(), 1, `${keys} took the dialog away`);
    assert.equal(await page.getByTestId('file-dialog-text').inputValue(), 'PASTED TEXT kept', `${keys} lost the text`);
  }
  await page.keyboard.press('Escape');
  await until(async () => (await fileDialog.count()) === 0, 'dialog closed');
  await page.keyboard.press('ControlOrMeta+Shift+F');
  await panel.waitFor();

  // 11. #563: a page whose parser moves an element (a div in a p). The
  // source no longer says which element of the DOM holds a match after
  // it: no eye, rather than an outline on the "New" badge. A match before
  // the move still has one, and it outlines its heading.
  await write('pricing.html', '<!doctype html><html><body><section><h2>Pro plan</h2>\n<p class="lead"><div>New</div></p>\n<div>49 USD per month</div><p>Cancel any time.</p></section></body></html>');
  await page.getByTestId('find-input').fill('49 USD per month');
  await until(async () => JSON.stringify(await paths()) === '["pricing.html"]', 'pricing.html found');
  assert.equal(await groups.nth(0).getByTestId('find-show').count(), 0, 'no eye on a match the source cannot place');
  await page.getByTestId('find-input').fill('Pro plan');
  await until(async () => JSON.stringify(await paths()) === '["pricing.html"]', 'the heading found');
  await groups.nth(0).getByTestId('find-show').click();
  await frame.locator('h2', { hasText: 'Pro plan' }).waitFor();
  await until(() => outlined('h2'), 'the heading outlined');

  // 12. #569: a hit row shows its match. With 40 characters kept before
  // it, the row of a 300 px panel ended in the style attribute.
  await page.locator('.workspace').evaluate((el) => { el.style.gridTemplateColumns = 'minmax(0, 1fr) 300px'; });
  await write('price.html', '<!doctype html><html><body>\n<div class="price" style="font-size:28px;margin-top:8px;padding:0 24px;color:#1d1d1f">49 USD per month</div>\n</body></html>');
  await page.getByTestId('find-input').fill('49 USD per month');
  await until(async () => (await paths()).includes('price.html'), 'price.html found');
  const priceRow = page.locator('[data-testid="find-group"][data-path="price.html"] .find-text');
  const inView = await priceRow.evaluate((text) => {
    const t = text.getBoundingClientRect();
    const m = text.querySelector('mark').getBoundingClientRect();
    return { text: [t.left, t.right], mark: [m.left, m.right], panel: text.closest('[data-testid=find-panel]').getBoundingClientRect().width };
  });
  log('price row', JSON.stringify(inView));
  assert.ok(Math.abs(inView.panel - 300) < 2, `panel ${inView.panel} px`);
  assert.ok(inView.mark[0] >= inView.text[0] && inView.mark[1] <= inView.text[1], `the match is in the row: ${JSON.stringify(inView)}`);
  await page.locator('.workspace').evaluate((el) => { el.style.gridTemplateColumns = ''; });

  // 13. Find's pick with Manual edit on (review of #570): an element that
  // holds the match is picked; when the source named another element (the
  // answer made to name one here), none is picked, and no "no longer on
  // the page" shows.
  await write('found.html', '<!doctype html><html><body><h2>Team plan</h2><p>Billed every year.</p></body></html>');
  const manualPanel = page.getByTestId('manual-edit-panel');
  if (!(await page.getByTestId('manual-edit-mode').isVisible().catch(() => false))) await page.getByTestId('edit-menu').click();
  await page.getByTestId('manual-edit-mode').click();
  await manualPanel.waitFor();
  await until(async () => (await panel.count()) === 1, 'Find still open beside Manual edit');
  await page.getByTestId('find-input').fill('Billed every year');
  await until(async () => JSON.stringify(await paths()) === '["found.html"]', 'found.html found');
  await groups.nth(0).getByTestId('find-show').click();
  await until(async () => (await manualPanel.getByTestId('manual-element').getAttribute('data-tag').catch(() => null)) === 'p', 'the p picked');
  const h2 = 'html > body:nth-of-type(1) > h2:nth-of-type(1)';
  const searchUrl = (url) => /\/api\/projects\/[^/]+\/search$/.test(url.pathname);
  await page.route(searchUrl, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    for (const hit of body.hits || []) if (hit.selector) hit.selector = h2;
    await route.fulfill({ response, json: body });
  });
  await page.getByTestId('find-input').fill('Billed every');
  // A shorter query on the same line: the row marks the new match (its
  // line, column and preview are the same).
  await until(async () => (await groups.nth(0).locator('mark').innerText()) === 'Billed every', 'the row marks the new match');
  await groups.nth(0).getByTestId('find-show').click();
  await until(async () => (await manualPanel.getByTestId('manual-empty').count()) === 1, 'no element picked').catch(async (e) => {
    throw new Error(`${e.message}; panel: ${await manualPanel.innerText()}`);
  });
  assert.equal(await manualPanel.getByTestId('manual-read-error').count(), 0, 'no "no longer on the page"');
  await page.unroute(searchUrl);

  assert.deepEqual(pageErrors, [], 'page errors');
  log('PASS');
} catch (e) {
  console.error('[e2e:find] FAIL');
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
