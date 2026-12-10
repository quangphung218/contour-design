// QA: create a project from Home (docs/qa/test-plan.md §2). Brief, output
// type, design system and template, and the mistakes people make: an empty
// brief, Vietnamese and emoji, a very long brief, pressing Enter twice, a
// phone-sized window.

import assert from 'node:assert/strict';
import { test, run, listProjects, until, overflowsX, waitTurn } from './lib.mjs';

/** Projects created since `before` (a list of ids). */
async function created(d, before) {
  return (await listProjects(d)).filter((p) => !before.includes(p.id));
}
const ids = async (d) => (await listProjects(d)).map((p) => p.id);
const projectOf = async (api, page) => (await api(`/api/projects/${page.url().split('/').pop()}`)).body.project;

async function home(newPage, d, opts) {
  const p = await newPage(opts);
  await p.page.goto(d.base + '/');
  await p.page.getByTestId('brief').waitFor();
  // The pickers fill in once the content lists arrive.
  await until(async () => (await p.page.locator('[data-testid="design-system"] option').count()) > 1, 'design systems');
  return p;
}

test('HOME-01', 'Typing a brief and pressing Enter opens the Studio and the agent builds the page', async ({ d, api, newPage }) => {
  const { page, runs } = await home(newPage, d);
  await page.getByTestId('brief').fill('A landing page for a bakery');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  await page.locator('.msg.user', { hasText: 'A landing page for a bakery' }).first().waitFor();
  await page.frameLocator('[data-testid="preview"]').locator('#title', { hasText: 'Mock page v1' }).waitFor();
  assert.equal(await waitTurn(page, 0), 'succeeded');
  assert.equal(runs[0].message, 'A landing page for a bakery');
  assert.match((await projectOf(api, page)).metadata.kind, /prototype/i);
});

test('HOME-02', 'An empty or blank brief does not create a project', async ({ d, newPage }) => {
  const before = await ids(d);
  const { page } = await home(newPage, d);
  await page.getByTestId('brief').click();
  await page.getByTestId('brief').press('Enter');
  await page.getByTestId('brief').fill('    ');
  await page.getByTestId('brief').press('Enter');
  assert.equal(await page.getByTestId('create').isDisabled(), true, 'Create is enabled on a blank brief');
  // Empty and left: the placeholder is no example to send (the carousel
  // that typed one was removed in beta.87).
  await page.getByTestId('brief').fill('');
  await page.getByTestId('home-title').click();
  assert.equal(await page.getByTestId('create').isDisabled(), true, 'Create is enabled on an empty brief left alone');
  await page.waitForTimeout(500); // nothing to wait for: give a wrong navigation the chance to happen
  assert.equal(new URL(page.url()).pathname, '/');
  assert.equal((await created(d, before)).length, 0);
});

test('HOME-03', 'A Vietnamese brief with emoji keeps every character in the message and the name', async ({ d, api, newPage }) => {
  const brief = 'Trang đặt bàn quán phở 🍜 – giờ mở cửa “7h–22h”';
  const { page, runs } = await home(newPage, d);
  await page.getByTestId('brief').fill(brief);
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  await page.locator('.msg.user', { hasText: brief }).first().waitFor();
  assert.equal(runs[0].message, brief);
  const name = (await projectOf(api, page)).name;
  assert.ok(brief.startsWith(name.replace(/…$/, '').trim()) || name.includes('phở'), `project name ${JSON.stringify(name)}`);
  assert.ok(!name.includes('�'), 'project name has a broken character');
  await page.frameLocator('[data-testid="preview"]').locator('p', { hasText: 'quán phở 🍜' }).waitFor();
});

test('HOME-04', 'A 5,000-character brief creates a project, keeps the whole message and fits the window', async ({ d, api, newPage }) => {
  const brief = 'Một trang giới thiệu sản phẩm trà. '.repeat(143).trim();
  assert.ok(brief.length >= 5000);
  const { page, runs } = await home(newPage, d);
  await page.getByTestId('brief').fill(brief);
  assert.equal(await overflowsX(page), false, 'Home scrolls sideways with a long brief');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  await until(() => runs.length > 0, 'first run');
  assert.equal(runs[0].message, brief);
  const name = (await projectOf(api, page)).name;
  assert.ok(name.length <= 120, `project name is ${name.length} characters long`);
  await waitTurn(page, 0);
  assert.equal(await overflowsX(page), false, 'Studio scrolls sideways with a long message');
});

test('HOME-05', 'Pressing Enter twice quickly creates only one project', async ({ d, newPage }) => {
  const before = await ids(d);
  const { page } = await home(newPage, d);
  await page.getByTestId('brief').fill('Double enter test');
  await page.getByTestId('brief').focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  await page.waitForURL('**/projects/*');
  await page.waitForLoadState('networkidle');
  const made = await created(d, before);
  assert.equal(made.length, 1, `created ${made.length} projects: ${made.map((p) => p.name).join(', ')}`);
});

test('HOME-06', 'Choosing Slide deck with no template creates a deck project with no skill', async ({ d, api, newPage }) => {
  const { page, runs } = await home(newPage, d);
  await page.getByTestId('chip').filter({ hasText: 'Slide deck' }).click();
  await page.getByTestId('brief').fill('Quarterly review deck');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  const p = await projectOf(api, page);
  assert.match(p.metadata.kind, /deck|slide/i);
  // As the original's Home (`activeSkill?.id ?? null`): no template picked,
  // no skill sent; the daemon decides.
  assert.equal(p.skillId ?? null, null, `deck project got skill ${p.skillId}`);
  await until(() => runs.length > 0, 'first run');
  assert.equal(runs[0].skillId ?? null, null, `first run got skill ${runs[0].skillId}`);
});

test('HOME-07', 'The chosen design system is used by the new project and its first run', async ({ d, api, newPage }) => {
  const { page, runs } = await home(newPage, d);
  const opt = page.locator('[data-testid="design-system"] option').nth(2);
  const dsId = await opt.getAttribute('value');
  // The pickers sit in Start from's panel (#567).
  await page.getByTestId('start-from').click();
  await page.getByTestId('design-system').selectOption(dsId);
  await page.getByTestId('brief').fill('Pricing page');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  assert.equal((await projectOf(api, page)).designSystemId, dsId);
  await until(() => runs.length > 0, 'first run');
  assert.ok(!runs[0].designSystemId || runs[0].designSystemId === dsId, `run used ${runs[0].designSystemId}`);
});

test('HOME-08', 'The chosen template becomes the skill of the new project', async ({ d, api, newPage }) => {
  const { page } = await home(newPage, d);
  await until(async () => (await page.locator('[data-testid="template"] option').count()) > 1, 'templates');
  const tpl = await page.locator('[data-testid="template"] option').nth(1).getAttribute('value');
  await page.getByTestId('start-from').click();
  await page.getByTestId('template').selectOption(tpl);
  await page.getByTestId('brief').fill('Use the template');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  assert.equal((await projectOf(api, page)).skillId, tpl);
});

test('HOME-09', 'Choosing Motion creates a video project', async ({ d, api, newPage }) => {
  const { page } = await home(newPage, d);
  await page.getByTestId('chip').filter({ hasText: 'Motion' }).click();
  await page.getByTestId('brief').fill('A ten second logo reveal');
  await page.getByTestId('brief').press('Enter');
  await page.waitForURL('**/projects/*');
  assert.match((await projectOf(api, page)).metadata.kind, /video|motion|hyperframe/i);
});

test('HOME-10', 'Shift+Enter adds a new line and stays on Home', async ({ d, newPage }) => {
  const before = await ids(d);
  const { page } = await home(newPage, d);
  const brief = page.getByTestId('brief');
  await brief.fill('Line one');
  await brief.press('Shift+Enter');
  await brief.pressSequentially('Line two');
  assert.equal(await brief.inputValue(), 'Line one\nLine two');
  assert.equal(new URL(page.url()).pathname, '/');
  assert.equal((await created(d, before)).length, 0);
});

test('HOME-11', 'On a phone-sized window Home has no sideways scroll and Create is reachable', async ({ d, newPage }) => {
  const { page } = await home(newPage, d, { viewport: { width: 390, height: 844 } });
  assert.equal(await overflowsX(page), false, 'Home scrolls sideways at 390 px');
  await page.getByTestId('brief').fill('Phone test');
  await page.getByTestId('create').scrollIntoViewIfNeeded();
  const box = await page.getByTestId('create').boundingBox();
  assert.ok(box && box.x >= 0 && box.x + box.width <= 390, `Create is outside the screen: ${JSON.stringify(box)}`);
});

test('HOME-12', 'While design systems load, the kept pick shows its name or a loading word, not a raw id', async ({ d, newPage }) => {
  const { page } = await home(newPage, d);
  const select = page.getByTestId('design-system');
  await until(async () => (await select.locator('option').count()) > 2, 'design systems');
  const pick = await select.locator('option').evaluateAll((os) =>
    os.map((o) => ({ id: o.value, name: o.textContent.trim() })).find((o) => o.id && o.name !== o.id));
  assert.ok(pick, 'no design system whose name differs from its id');
  await page.getByTestId('start-from').click();
  await select.selectOption(pick.id);
  let release;
  const held = new Promise((r) => { release = r; });
  await page.route(/\/api\/design-systems(\?|$)/, async (route) => {
    await held;
    await route.continue().catch(() => {});
  });
  await page.reload();
  await page.getByTestId('brief').waitFor();
  const none = await select.locator('option').first().textContent();
  const shown = await until(async () => {
    const t = await select.evaluate((s) => s.selectedOptions[0]?.textContent.trim());
    return t && t !== none.trim() && t;
  }, 'the kept pick shows', 3000).catch(() => '');
  release();
  assert.notEqual(shown, pick.id, `while the list loads the picker shows the raw id "${pick.id}"`);
  await until(async () => (await select.inputValue()) === pick.id, 'the pick is kept once loaded');
});

test('HOME-13', 'An address no page answers says "Page not found" and leads back to Home', async ({ d, newPage }) => {
  const { page } = await newPage();
  await page.goto(d.base + '/nope/page');
  assert.equal(await page.getByRole('heading', { level: 1 }).innerText(), 'Page not found');
  await page.getByTestId('go-home').click();
  await page.waitForURL(d.base + '/');
  await page.getByTestId('brief').waitFor();
});

test('HOME-14', 'Home has one composer with two rows of controls; starting points live in "+"', async ({ d, newPage }) => {
  const { page } = await newPage({ viewport: { width: 1440, height: 900 } });
  await page.goto(d.base + '/');
  await page.getByTestId('brief').waitFor();
  assert.equal(await page.getByTestId('recommended').count(), 0, '"Recommended… Start creating" next to the composer');
  assert.equal(await page.locator('.composer-foot button:visible').count(), 0, 'buttons under the composer');
  // #567: the type tabs on top, + · Start from · Create under the brief.
  for (const sel of ['.kind-tabs > :visible', '.composer-bar > :visible']) {
    const rows = await page.locator(sel).evaluateAll((els) => new Set(els.map((e) => { const r = e.getBoundingClientRect(); return Math.round((r.top + r.bottom) / 2 / 16); })).size);
    assert.equal(rows, 1, `${sel} on ${rows} rows`);
  }
  // The pickers say their full name on hover.
  assert.equal(await page.getByTestId('template').getAttribute('title'), 'Default template');
  // On a phone, the panel's pickers show their names whole.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByTestId('start-from').click();
  for (const id of ['design-system-shown', 'template-shown']) {
    const cut = await page.getByTestId(id).evaluate((e) => e.scrollWidth > e.clientWidth);
    assert.equal(cut, false, `${id} cut on a phone`);
  }
  await page.keyboard.press('Escape');
  await page.setViewportSize({ width: 1440, height: 900 });
  for (const id of ['ds-new', 'action-create-plugin', 'action-from-folder']) assert.equal(await page.getByTestId(id).count(), 0, `${id} outside "+"`);
  await page.getByTestId('plus-menu').click();
  for (const id of ['ds-new', 'action-create-plugin', 'action-from-folder']) await page.getByTestId(id).waitFor();
  // The two folder items say what each does and do not share an icon.
  const folder = page.getByTestId('action-from-folder');
  const workdir = page.getByTestId('working-dir-pick');
  assert.equal((await folder.innerText()).trim(), 'Open a folder as a project');
  assert.equal((await workdir.innerText()).trim(), 'Let the agent read a folder');
  const svg = (l) => l.locator('svg').first().evaluate((e) => e.innerHTML);
  assert.notEqual(await svg(folder), await svg(workdir), 'same icon on both folder items');
  // The dialog is the full one from the Design systems page.
  await page.getByTestId('ds-new').click();
  await page.getByTestId('ds-create').waitFor();
  await page.getByTestId('dsc-source-website').waitFor();
});

test('HOME-15', 'On a phone, "+" ▸ From folder gives a path field wide enough to read', async ({ d, newPage }) => {
  const { page } = await newPage({ viewport: { width: 390, height: 844 } });
  await page.goto(d.base + '/');
  await page.getByTestId('plus-menu').click();
  await page.getByTestId('action-from-folder').click();
  const field = page.getByTestId('from-folder-path');
  await field.waitFor();
  const w = (await field.boundingBox()).width;
  assert.ok(w >= 200, `path field only ${Math.round(w)} px wide`);
});

test('HOME-16', 'A file that could not be uploaded after the user left Home is said on the page they went to', async ({ d, newPage }) => {
  const before = await ids(d);
  const { page } = await home(newPage, d);
  // The upload answers 500 only once the user is elsewhere.
  let left = false;
  let failed = 0;
  await page.route(/\/api\/projects\/[^/]+\/upload$/, async (route) => {
    await until(async () => left, 'the user left Home');
    failed++;
    await route.fulfill({
      status: 500,
      contentType: 'application/json',
      body: JSON.stringify({ error: { code: 'INTERNAL_ERROR', message: 'database is locked' } }),
    });
  });
  await page.getByTestId('file-input').setInputFiles({ name: 'brief-notes.txt', mimeType: 'text/plain', buffer: Buffer.from('notes') });
  await page.getByTestId('upload-chip').waitFor();
  await page.getByTestId('brief').fill('A page from my notes');
  await page.getByTestId('brief').press('Enter');
  await until(async () => (await created(d, before)).length === 1, 'the project is created');
  await page.getByRole('link', { name: 'Projects' }).first().click();
  await page.waitForURL(/\/projects$/);
  left = true;
  const notice = page.getByTestId('shell-notice');
  await notice.waitFor({ timeout: 10_000 });
  assert.equal(failed, 1);
  const said = (await notice.innerText()).replace(/\s+/g, ' ');
  assert.match(said, /brief-notes\.txt/, said);
  assert.doesNotMatch(said, /HTTP\s*\d{3}|daemon|INTERNAL_ERROR/i, said);
  assert.match(page.url(), /\/projects$/, 'the Studio opened after the user went elsewhere');
});

test('HOME-17', 'A file removed from the tray while the brief uploads is not attached to the first message', async ({ d, newPage }) => {
  const { page, runs } = await home(newPage, d);
  // The second file's upload waits until its card is removed.
  let removed = false;
  await page.route(/\/api\/projects\/[^/]+\/upload$/, async (route) => {
    if ((route.request().postData() || '').includes('drop-me.txt')) {
      await until(async () => removed, 'the card was removed');
    }
    await route.continue();
  });
  await page.getByTestId('file-input').setInputFiles([
    { name: 'keep-me.txt', mimeType: 'text/plain', buffer: Buffer.from('keep') },
    { name: 'drop-me.txt', mimeType: 'text/plain', buffer: Buffer.from('drop') },
  ]);
  await until(async () => (await page.getByTestId('upload-chip').count()) === 2, 'two files staged');
  await page.getByTestId('brief').fill('A page from two notes');
  await page.getByTestId('brief').press('Enter');
  const drop = page.getByTestId('upload-chip').filter({ hasText: 'drop-me.txt' });
  await until(async () => (await drop.getAttribute('data-state')) === 'uploading', 'the second file uploads');
  await drop.getByRole('button', { name: 'Remove drop-me.txt' }).click();
  removed = true;
  await until(() => runs.length > 0, 'the first message is sent', 20_000);
  const sent = JSON.stringify(runs[0].attachments || []);
  assert.match(sent, /keep-me\.txt/, sent);
  assert.doesNotMatch(sent, /drop-me\.txt/, `a removed file went with the brief: ${sent}`);
});

await run('home');
