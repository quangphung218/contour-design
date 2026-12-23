// UI e2e, details found on beta.83 (#445 #446 #447 #448 #452), Vietnamese UI:
// 1. A Markdown table in a chat reply has borders, keeps words whole and
//    scrolls in its own box; a quote has a bar (#445).
// 2. At the desktop window's narrowest (900x600) the Studio stays side by
//    side, the message list well over 200 px tall (#446).
// 3. Fourteen tabs sharing a long start and end each show the part that
//    differs, and the bar fades where tabs are off its edge (#452).
// 4. Home's design-system picker shows its whole Vietnamese default name
//    at 1360 and 1440, the controls on one row; Settings' Model field and
//    Reasoning select line up and the efforts read in Vietnamese (#452).
// 5. Search sets accents and case aside: ⌘K, Projects, /api/search and
//    Templates (#448).
// 6. Home's placeholder is one sentence that never changes: no timer
//    restyles the page (#447; the typed carousel was removed in beta.87).
// Port: OD_E2E_PORT + 24 (or OD_E2E_DETAILS_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { filesOpen } from './files-open.mjs';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_DETAILS_PORT || Number(process.env.OD_E2E_PORT || 17461) + 24);
const BASE = `http://127.0.0.1:${PORT}`;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:details]', ...a);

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
const put = (path, body) => api(path, { method: 'PUT', body: JSON.stringify(body) });
const post = (path, body) => api(path, { method: 'POST', body: JSON.stringify(body) });

const scratch = mkdtempSync(join(tmpdir(), 'od-e2e-details-'));
const data = join(scratch, 'data');
const home = join(scratch, 'home');
mkdirSync(home, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, HOME: home, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;

const TABLE = [
  'Phương án so sánh:',
  '',
  '| Phương án | Khoảng cách | Màu chính | Ưu điểm | Nhược điểm | Chi phí | Thời gian |',
  '|---|---|---|---|---|---|---|',
  '| Phương án một | Khoảng cách rộng | #2b6e57 | Dễ đọc trên điện thoại | Tốn thêm chiều cao | Thấp | Hai tuần |',
  '| Phương án hai | Khoảng cách hẹp | #1d4ed8 | Gọn gàng | Khó bấm | Trung bình | Ba tuần |',
  '',
  '> Ghi chú: chọn phương án một nếu khách dùng điện thoại nhiều.',
].join('\n');

try {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${BASE}/api/health`)).ok) break;
    } catch {}
    await sleep(100);
  }
  await put('/api/app-config', { onboardingCompleted: true, agentId: 'claude', locale: 'vi' });
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1360, height: 860 } });
  await context.addInitScript(filesOpen);
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol);
    return local ? route.continue() : route.abort();
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));

  const made = await post('/api/projects', { name: 'Thiết kế trang chủ ngân hàng' });
  assert.equal(made.status, 200, JSON.stringify(made.body));
  const pid = made.body.project.id;
  const cid = made.body.conversationId;
  assert.ok(cid, JSON.stringify(made.body));

  log('1. a table and a quote in a chat reply');
  await put(`/api/projects/${pid}/conversations/${cid}/messages/u1`, { role: 'user', content: 'So sánh hai phương án' });
  await put(`/api/projects/${pid}/conversations/${cid}/messages/a1`, { role: 'assistant', content: TABLE });
  await page.goto(`${BASE}/projects/${pid}`);
  const table = page.locator('[data-testid="assistant-msg"] .md table');
  await table.waitFor();
  const shape = await table.evaluate((t) => {
    const td = t.querySelector('td');
    const cs = getComputedStyle(td);
    const list = document.querySelector('[data-testid=messages]');
    // A word broken across lines shows as a cell narrower than its longest word.
    const ctx = document.createElement('canvas').getContext('2d');
    const broken = [...t.querySelectorAll('th, td')].filter((c) => {
      const s = getComputedStyle(c);
      ctx.font = `${s.fontWeight} ${s.fontSize} ${s.fontFamily}`;
      const room = c.clientWidth - parseFloat(s.paddingLeft) - parseFloat(s.paddingRight);
      return c.textContent.split(/\s+/).some((w) => ctx.measureText(w).width > room + 1);
    }).map((c) => c.textContent);
    const quote = getComputedStyle(t.closest('.md').querySelector('blockquote'));
    return {
      border: cs.borderTopWidth, padding: cs.paddingLeft, broken,
      scrolls: t.scrollWidth > t.clientWidth, overflowX: getComputedStyle(t).overflowX,
      listSideways: list.scrollWidth > list.clientWidth,
      bar: quote.borderLeftWidth,
    };
  });
  assert.notEqual(shape.border, '0px', `cells have borders ${JSON.stringify(shape)}`);
  assert.notEqual(shape.padding, '0px', 'cells have padding');
  assert.deepEqual(shape.broken, [], 'cells broken inside a word');
  assert.ok(shape.scrolls && shape.overflowX === 'auto', `the wide table scrolls in its box ${JSON.stringify(shape)}`);
  assert.equal(shape.listSideways, false, 'the chat column does not scroll sideways');
  assert.notEqual(shape.bar, '0px', 'the quote has a bar');

  log('2. the narrowest desktop window (900x600)');
  await page.setViewportSize({ width: 900, height: 600 });
  await until(async () => (await page.getByTestId('messages').boundingBox())?.height > 200, 'the message list over 200 px');
  const sides = await page.evaluate(() => {
    const chat = document.querySelector('[data-testid=messages]').getBoundingClientRect();
    const preview = document.querySelector('[data-testid=preview-pane]').getBoundingClientRect();
    return { chatH: chat.height, chatRight: chat.right, previewLeft: preview.left, previewH: preview.height };
  });
  assert.ok(sides.chatRight <= sides.previewLeft + 1, `chat and preview side by side ${JSON.stringify(sides)}`);
  assert.ok(sides.previewH > 300, `preview ${sides.previewH}px tall`);

  // The pick shows in a span over which the select lies unseen: the name
  // whole, or cut with an ellipsis (WKWebView cuts a select's own text
  // mid-letter, #452).
  const pickerShown = (id) => page.getByTestId(`${id}-shown`).evaluate((span, id) => {
    const cs = getComputedStyle(span);
    const select = document.querySelector(`[data-testid="${id}"]`);
    const s = select.getBoundingClientRect();
    const r = span.getBoundingClientRect();
    return {
      text: span.textContent,
      option: select.options[select.selectedIndex].text,
      whole: span.scrollWidth <= span.clientWidth,
      ellipsis: cs.textOverflow === 'ellipsis' && cs.overflow === 'hidden' && cs.whiteSpace === 'nowrap',
      unseen: getComputedStyle(select).opacity === '0',
      covers: s.left <= r.left + 1 && s.right >= r.right - 1 && s.top <= r.top + 1 && s.bottom >= r.bottom - 1,
    };
  }, id);
  log('3. fourteen tabs with a long shared start and end');
  await page.setViewportSize({ width: 1360, height: 860 });
  const names = Array.from({ length: 14 }, (_, i) => `trang-con-so-${i + 1}-voi-ten-file-kha-dai.html`);
  for (const name of names) {
    const r = await post(`/api/projects/${pid}/files`, { name, content: `<h1>${name}</h1>` });
    assert.ok(r.status < 300, `${name}: ${r.status}`);
  }
  await page.reload();
  for (const name of names) {
    const row = page.locator(`[data-testid="file-row"][data-path="${name}"]`);
    await row.waitFor();
    await row.click();
  }
  await until(async () => (await page.getByTestId('tab').count()) >= 14, '14 tabs');
  const tabs = await page.getByTestId('tab').evaluateAll((els) => els.map((t) => {
    const keep = t.querySelector('.tab-keep');
    return {
      name: t.querySelector('.tab-label').textContent,
      keep: keep ? keep.textContent : '',
      keepWhole: keep ? keep.scrollWidth <= keep.clientWidth + 1 && keep.getBoundingClientRect().width > 0 : false,
    };
  }));
  const shown = tabs.filter((t) => names.includes(t.name));
  assert.equal(shown.length, 14, `the label text is the whole name ${JSON.stringify(tabs)}`);
  assert.equal(new Set(shown.map((t) => t.keep)).size, 14, `each tab shows its own part ${JSON.stringify(shown)}`);
  assert.ok(shown.every((t) => t.keepWhole), `the part that differs is not cut ${JSON.stringify(shown)}`);
  const list = page.getByTestId('tab-list');
  await list.evaluate((el) => { el.scrollLeft = 0; el.dispatchEvent(new Event('scroll')); });
  await until(async () => /more-right/.test(await list.getAttribute('class')), 'a fade where tabs are off the right edge');
  await list.evaluate((el) => { el.scrollLeft = el.scrollWidth; el.dispatchEvent(new Event('scroll')); });
  await until(async () => {
    const c = await list.getAttribute('class');
    return /more-left/.test(c) && !/more-right/.test(c);
  }, 'the fade moves to the left edge');
  // A tab too narrow for the part that differs and the end: the end gives
  // way with an ellipsis at its start, then the part that differs; no
  // letter is cut in half (#595: "long.html" showed as "long.l").
  const narrow = await page.getByTestId('tab').first().evaluate(async (t) => {
    t.style.minWidth = '0'; t.style.width = '84px'; t.style.flex = 'none';
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const part = (c) => {
      const e = t.querySelector(c);
      const cs = getComputedStyle(e);
      return { w: e.clientWidth, cut: e.scrollWidth > e.clientWidth + 1, ellipsis: cs.textOverflow === 'ellipsis' && cs.overflow === 'hidden', dir: cs.direction };
    };
    const label = t.querySelector('.tab-label');
    const out = { label: label.scrollWidth - label.clientWidth, head: part('.tab-head'), keep: part('.tab-keep'), mid: part('.tab-mid'), end: part('.tab-end') };
    t.style.minWidth = ''; t.style.width = ''; t.style.flex = '';
    return out;
  });
  assert.ok(narrow.label <= 1, `a narrow tab's label cuts no letter ${JSON.stringify(narrow)}`);
  assert.equal(narrow.head.w + narrow.mid.w, 0, `the shared parts give way first ${JSON.stringify(narrow)}`);
  assert.ok(['keep', 'end'].every((k) => !narrow[k].cut || narrow[k].ellipsis), `a cut part ends with "…" ${JSON.stringify(narrow)}`);
  assert.ok(narrow.end.cut && narrow.end.dir === 'rtl', `the end is cut at its start ${JSON.stringify(narrow)}`);
  assert.ok(!narrow.keep.cut && narrow.keep.w > 0, `the part that differs gives way last ${JSON.stringify(narrow)}`);
  // The composer's design system picker: its pick in a span with an
  // ellipsis, the select over it (#595, as Home's since #452).
  await page.getByTestId('composer-design-system').waitFor({ state: 'attached' });
  const composerDs = await pickerShown('composer-design-system');
  assert.equal(composerDs.text, composerDs.option, `the composer picker shows its pick ${JSON.stringify(composerDs)}`);
  assert.ok(composerDs.ellipsis && composerDs.unseen && composerDs.covers, `the composer select lies over its name ${JSON.stringify(composerDs)}`);
  // At 900 px with the longest name picked, the name stays at most 150 px
  // and Send keeps to its row; the name is cut, whole in the select's title
  // (#595 made it 200 px: Send went to a row of its own, the chat lost 34 px).
  await page.setViewportSize({ width: 900, height: 600 });
  await until(async () => (await page.getByTestId('composer-design-system').isEnabled()), 'composer design systems loaded');
  const before = await page.getByTestId('composer-design-system').inputValue();
  const longest = await page.getByTestId('composer-design-system').evaluate((s) => {
    const o = [...s.options].filter((o) => o.value).sort((a, b) => b.text.length - a.text.length)[0];
    return { value: o.value, text: o.text };
  });
  await page.getByTestId('composer-design-system').selectOption(longest.value);
  await until(async () => (await page.getByTestId('composer-design-system-shown').textContent()) === longest.text, 'the composer shows the long pick');
  const longPick = await page.getByTestId('composer-design-system').evaluate((select) => {
    const pill = select.closest('.ds-switch').getBoundingClientRect();
    const send = document.querySelector('[data-testid=send]').getBoundingClientRect();
    const span = select.parentElement.querySelector('.picker-shown');
    return {
      shown: span.getBoundingClientRect().width,
      pill: pill.width,
      sameRow: send.top < pill.bottom && send.bottom > pill.top,
      cut: span.scrollWidth > span.clientWidth,
      title: select.title,
    };
  });
  assert.ok(longPick.shown <= 150, `the composer picker's name at most 150 px ${JSON.stringify(longPick)}`);
  assert.ok(longPick.sameRow, `Send on the picker's row at 900 px ${JSON.stringify(longPick)}`);
  assert.ok(longPick.cut && longPick.title === longest.text, `a long name is cut and whole in the title ${JSON.stringify({ ...longPick, longest })}`);
  await page.getByTestId('composer-design-system').selectOption(before);
  await until(async () => (await page.getByTestId('composer-design-system-shown').textContent()) === composerDs.option, 'the composer pick back');
  await page.setViewportSize({ width: 1360, height: 860 });

  log('4. Vietnamese labels: the design-system picker, Settings Model and Reasoning');
  await page.goto(BASE + '/');
  const barRows = () => page.locator('.composer-bar > :visible').evaluateAll((els) => new Set(els.map((e) => { const r = e.getBoundingClientRect(); return Math.round((r.top + r.bottom) / 2 / 16); })).size);
  await page.getByTestId('design-system').waitFor({ state: 'attached' });
  await until(async () => (await page.getByTestId('design-system').isEnabled()), 'design systems loaded');
  // The pickers sit in Start from's panel (#567).
  await page.getByTestId('start-from').click();
  for (const width of [1440, 1360]) {
    await page.setViewportSize({ width, height: 860 });
    for (const id of ['design-system', 'template']) {
      const shown = await pickerShown(id);
      assert.equal(shown.text, shown.option, `${width}: ${id} shows its pick ${JSON.stringify(shown)}`);
      assert.ok(shown.whole || shown.ellipsis, `${width}: ${id} whole or with an ellipsis ${JSON.stringify(shown)}`);
      assert.ok(shown.unseen && shown.covers, `${width}: the ${id} select lies over its name ${JSON.stringify(shown)}`);
    }
    assert.equal(await barRows(), 1, `${width}: composer controls on one row`);
  }
  // Picking still works, and the name follows.
  const second = await page.locator('[data-testid="design-system"] option').nth(1).textContent();
  await page.getByTestId('design-system').selectOption({ index: 1 });
  await until(async () => (await page.getByTestId('design-system-shown').textContent()) === second, 'the shown name follows the pick');
  await page.getByTestId('design-system').selectOption({ index: 0 });
  await page.setViewportSize({ width: 1360, height: 860 });
  await page.goto(BASE + '/settings');
  const reasoning = page.getByTestId('reasoning');
  await reasoning.waitFor();
  const row = await page.evaluate(() => {
    const model = document.querySelector('[data-testid=model]').getBoundingClientRect();
    const select = document.querySelector('[data-testid=reasoning]');
    return {
      modelTop: model.top, selectTop: select.getBoundingClientRect().top,
      options: [...select.options].map((o) => [o.value, o.text]),
    };
  });
  assert.ok(Math.abs(row.modelTop - row.selectTop) <= 1, `Model and Reasoning tops ${row.modelTop} vs ${row.selectTop}`);
  const labels = Object.fromEntries(row.options);
  assert.equal(labels.default, 'Mặc định', JSON.stringify(row.options));
  assert.equal(labels.medium, 'Trung bình', JSON.stringify(row.options));
  assert.equal(labels.high, 'Cao', JSON.stringify(row.options));

  log('5. search without accents and in upper case');
  const hits = async (q) => (await api(`/api/search?q=${encodeURIComponent(q)}`)).body.hits.filter((h) => h.kind === 'project').length;
  for (const q of ['ngân hàng', 'ngan hang', 'NGÂN HÀNG']) assert.equal(await hits(q), 1, `/api/search ${q}`);
  // ⌘K: a command and the project, typed without accents.
  await page.goto(BASE + '/projects');
  await page.getByTestId('project-card').first().waitFor();
  const palette = async (q) => {
    await page.keyboard.press('ControlOrMeta+k');
    const input = page.getByTestId('palette-input');
    await input.waitFor();
    await input.fill(q);
    await sleep(100);
    const items = await page.getByTestId('palette-item').allTextContents();
    await page.keyboard.press('Escape');
    await until(async () => (await page.getByTestId('palette-input').count()) === 0, 'palette closed');
    return items;
  };
  for (const [q, want] of [['cai dat', 'Cài đặt'], ['ngan hang', 'ngân hàng'], ['NGÂN HÀNG', 'ngân hàng']]) {
    const items = await palette(q);
    assert.ok(items.some((t) => t.includes(want)), `⌘K "${q}" lists "${want}": ${JSON.stringify(items)}`);
  }
  // Projects: the cards and the search hits.
  for (const q of ['ngan hang', 'NGÂN HÀNG']) {
    await page.getByTestId('project-search').fill(q);
    await page.locator('[data-testid="project-card"]', { hasText: 'ngân hàng' }).waitFor();
    await page.locator('[data-testid="search-hit"][data-kind="project"]').first().waitFor();
  }
  await page.getByTestId('project-search').fill('');
  // Templates: a purpose chip's label, with and without accents.
  await page.goto(BASE + '/templates');
  await page.getByTestId('tpl-card').first().waitFor();
  const count = async (q) => {
    await page.getByTestId('tpl-search').fill(q);
    await sleep(150);
    return page.getByTestId('tpl-card').count();
  };
  const accented = await count('báo cáo');
  assert.ok(accented > 0, '"báo cáo" finds the report templates');
  assert.equal(await count('bao cao'), accented, '"bao cao" finds the same');
  await page.getByTestId('tpl-search').fill('');

  log('6. Home: one placeholder, never typed');
  await page.goto(BASE + '/');
  const brief = page.getByTestId('brief');
  await brief.waitFor();
  const placeholder = () => brief.getAttribute('placeholder');
  const still = await placeholder();
  assert.equal(still, 'Mô tả một trang web, một màn hình app hay một deck…');
  // Longer than a typed example used to take to change (42 ms a step).
  await sleep(1500);
  assert.equal(await placeholder(), still, 'the placeholder changed on its own');
  await page.getByTestId('chip-more').click();
  await page.locator('[data-testid="chip-option"][data-chip="web-clone"]').click();
  assert.equal(await placeholder(), still, 'the placeholder follows the chip');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await sleep(500);
  assert.equal(await placeholder(), still, 'focus brought typing back');

  assert.deepEqual(pageErrors, [], 'no page errors');
  log('ok');
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(scratch, { recursive: true, force: true });
}
