// UI e2e of API-key turns (#659, #660, #663), against the real daemon and a
// stub provider in this script. The page an answer holds never shows as text
// in the chat: while it streams, once it is written, and after a reload. A
// page changed by hand is what the next request holds. An answer cut at the
// output limit is a failed turn that says why, in English and Vietnamese,
// and Retry sends it again. An Ask turn saves no file: a page in its answer
// is offered as not saved, and the next request holds it until it is saved.
// An empty or refused answer (#689) is a failed turn too, also on the card on
// Home. A provider that fails (#706) is told in the language of the UI with
// what to do, live and after a reload, and never with the key. Every request leaving loopback is blocked and fails the test.
//
// Port: OD_E2E_PORT + 31 (or OD_E2E_BYOK_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const PORT = Number(process.env.OD_E2E_BYOK_PORT || Number(process.env.OD_E2E_PORT || 17461) + 31);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:byok]', ...a);
const json = (body, method = 'POST') => ({ method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

async function until(fn, label, timeout = 30_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if ((await fn().catch(() => false)) === true) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

// The provider: each request takes the next answer. An answer is the parts
// it streams; `hold` waits for the test to say go on.
const answers = [];
const prompts = [];
const provider = createServer((req, res) => {
  let body = '';
  req.on('data', (c) => { body += c; });
  req.on('end', async () => {
    prompts.push(JSON.parse(body).messages[1].content);
    const answer = answers.shift();
    if (answer.status) {
      res.writeHead(answer.status, { 'content-type': 'text/plain' });
      res.end(answer.body);
      return;
    }
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    const say = (o) => res.write(`data: ${JSON.stringify(o)}\n\n`);
    for (const part of answer.parts) {
      if (typeof part === 'string') say({ choices: [{ delta: { content: part } }] });
      else if (part.cut) {
        await part.cut();
        return void res.socket.destroy();
      }
      else await part.hold;
    }
    say({ choices: [{ delta: {}, finish_reason: answer.finish }] });
    res.end('data: [DONE]\n\n');
  });
});
await new Promise((r) => provider.listen(0, '127.0.0.1', r));

const gate = () => {
  let open;
  const hold = new Promise((r) => { open = r; });
  return { hold, open };
};
const HEAD = '<artifact identifier="index" type="text/html" title="Page">';
const html = (title) => `<!doctype html><html><body><h1>${title}</h1><p>secret-markup</p></body></html>`;

mkdirSync(OUT, { recursive: true });
const data = mkdtempSync(join(tmpdir(), 'od-e2e-byok-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: '/usr/bin:/bin', OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
let page;
try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon health');
  const config = (body) => fetch(`${BASE}/api/app-config`, json(body, 'PUT'));
  const saved = await config({
    onboardingCompleted: true, agentId: 'byok', locale: 'en',
    byok: { protocol: 'openai', apiKey: 'sk-e2e', baseUrl: `http://127.0.0.1:${provider.address().port}/v1`, model: 'm' },
  });
  assert.equal(saved.status, 200);
  const { project } = await (await fetch(`${BASE}/api/projects`, json({ name: 'Key Shop' }))).json();
  const raw = async (name = 'index.html') => (await fetch(`${BASE}/api/projects/${project.id}/raw/${name}`)).text();

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const external = [];
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.continue();
    }
    external.push(url.href);
    return route.abort();
  });
  const pageErrors = [];
  page = await context.newPage();
  page.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 800));
  });
  const composer = page.getByTestId('composer');
  const assistant = page.getByTestId('assistant-msg');
  const open = async () => {
    await page.goto(`${BASE}/projects/${project.id}`);
    await composer.waitFor({ timeout: 60_000 });
  };
  const send = async (text) => {
    await composer.fill(text);
    await composer.press('Enter');
  };
  const state = (n, want) => until(async () => (await assistant.count()) === n
    && (await assistant.last().getAttribute('data-state')) === want, `turn ${n} ${want}`);
  const noMarkup = async (when) => {
    const text = await assistant.allInnerTexts();
    assert.doesNotMatch(text.join('\n'), /artifact|secret-markup|doctype|<h1/i, `page text in the chat ${when}`);
  };
  await open();

  log('1. the page is hidden while it streams, when done, and after a reload');
  const mid = gate();
  answers.push({ parts: ['Here is the page.\n\n', HEAD, html('One').slice(0, 60), mid, html('One').slice(60), '</artifact>\n\nAsk for changes.'], finish: 'stop' });
  await send('make a page');
  const status = page.getByTestId('run-state').last();
  await until(async () => /Writing index\.html/.test(await status.innerText()), 'the status line names the page being written');
  await until(async () => (await assistant.last().innerText()).includes('Here is the page.'), 'the words before the page');
  await noMarkup('while it streams');
  mid.open();
  await state(1, 'succeeded');
  assert.match(await assistant.last().innerText(), /Ask for changes\./);
  await noMarkup('when the turn is done');
  assert.equal(await raw(), html('One'));
  await open();
  await state(1, 'succeeded');
  assert.match(await assistant.last().innerText(), /Here is the page\.[\s\S]*Ask for changes\./);
  await noMarkup('after a reload');

  log('2. a page changed by hand is what the next request holds');
  const byHand = html('Edited by hand');
  const put = await fetch(`${BASE}/api/projects/${project.id}/files`, json({ name: 'index.html', content: byHand, overwrite: true }));
  assert.ok(put.ok);
  answers.push({ parts: [HEAD, html('Two'), '</artifact>'], finish: 'stop' });
  await send('add a footer');
  await state(2, 'succeeded');
  assert.equal(prompts[1].split(byHand).length, 2, 'the page is in the request once');
  assert.ok(!prompts[1].includes('<h1>One</h1>'), 'not the version of the turn before');
  assert.equal(await raw(), html('Two'));

  log('3. an answer cut at the output limit fails, says why, and is retried');
  answers.push({ parts: ['Working on it.\n\n', HEAD, html('Three').slice(0, 60)], finish: 'length' });
  await send('make it longer');
  await state(3, 'failed');
  assert.match(await assistant.last().innerText(), /cut at the model's output limit, so no file was written/);
  await noMarkup('of a cut answer');
  const unsaved = assistant.last().getByTestId('unsaved-file');
  assert.match(await unsaved.locator('summary').innerText(), /Not saved: index\.html/);
  await unsaved.locator('summary').click();
  assert.match(await unsaved.locator('pre').innerText(), /<h1>Three/, 'the part that came can be read');
  assert.equal(await assistant.nth(1).getByTestId('unsaved-file').count(), 0, 'a page written is not offered');
  assert.equal(await raw(), html('Two'), 'the page stays');
  await config({ locale: 'vi' });
  await open();
  await state(3, 'failed');
  await until(async () => (await assistant.last().innerText()).includes('bị cắt vì chạm giới hạn output của model'), 'the cause in Vietnamese after a reload');
  assert.equal(await assistant.last().locator('.msg-error').count(), 1);
  await noMarkup('of a cut answer after a reload');
  answers.push({ parts: [HEAD, html('Three'), '</artifact>'], finish: 'stop' });
  await page.getByRole('button', { name: 'Thử lại', exact: true }).last().click();
  await until(async () => (await raw()) === html('Three'), 'the retry writes the page');
  assert.ok(prompts[3].includes('make it longer'));
  assert.equal(prompts[3].split(html('Two')).length, 2, 'the page is in the retry once');
  assert.ok(!prompts[3].includes('<h1>Three'), 'not the part that was cut');

  log('4. a page too large to send is not replaced, and named in Vietnamese');
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'succeeded', 'the retry done');
  const turns = await assistant.count();
  const big = `<!doctype html><p>${'x'.repeat(200_001)}</p>`;
  assert.ok((await fetch(`${BASE}/api/projects/${project.id}/files`, json({ name: 'index.html', content: big, overwrite: true }))).ok);
  await send('đổi màu nền');
  await state(turns + 1, 'failed');
  const errors = assistant.last().locator('.msg-error');
  for (const when of ['live', 'after a reload']) {
    await until(async () => (await errors.count()) === 1
      && (await errors.innerText()).includes('index.html quá lớn để gửi cho model'), `the cause ${when}`);
    assert.match(await errors.innerText(), /đặt tên khác có đuôi file cho trang đó, ví dụ contact\.html/, `the advice ${when}`);
    if (when === 'live') { await open(); await state(turns + 1, 'failed'); }
  }
  assert.equal(await raw(), big, 'the page stays');
  assert.equal(prompts.length, 4, 'the provider was not asked');
  // The advice, followed with just the name it shows, makes the new page.
  answers.push({ parts: [HEAD.replace('identifier="index"', 'identifier="contact"'), html('Contact'), '</artifact>'], finish: 'stop' });
  await send('contact.html');
  await state(turns + 2, 'succeeded');
  assert.equal(await raw('contact.html'), html('Contact'), 'the new page is made');
  assert.equal(await raw(), big, 'the large page stays');

  log('5. a page in the answer of an Ask turn is not saved, and the chat says so');
  assert.ok((await fetch(`${BASE}/api/projects/${project.id}/files`, json({ name: 'index.html', content: html('Kept'), overwrite: true }))).ok);
  await config({ locale: 'en' });
  await open();
  const mode = page.getByTestId('session-mode');
  await page.getByTestId('mode-picker').click();
  await mode.locator('[data-mode="chat"]').click();
  await mode.locator('[role="menu"]').waitFor({ state: 'detached' });
  const before = await assistant.count();
  answers.push({ parts: ['It is a shop page.\n\n', HEAD, html('Asked'), '</artifact>'], finish: 'stop' });
  await send('what is this page?');
  for (const when of ['live', 'after a reload']) {
    await state(before + 1, 'succeeded');
    await noMarkup(`of an Ask turn ${when}`);
    assert.match(await assistant.last().innerText(), /It is a shop page\./, `the answer ${when}`);
    assert.match(await assistant.last().getByTestId('unsaved-file').locator('summary').innerText(), /Not saved: index\.html/, `the notice ${when}`);
    if (when === 'live') await open();
  }
  assert.equal(await raw(), html('Kept'), 'the page stays');

  log('6. the page of the Ask turn is in the next requests until it is saved');
  await page.getByTestId('mode-picker').click();
  await mode.locator('[data-mode="design"]').click();
  await mode.locator('[role="menu"]').waitFor({ state: 'detached' });
  answers.push({ parts: [HEAD, html('Asked'), '</artifact>'], finish: 'stop' });
  await send('save the page you showed me');
  await state(before + 2, 'succeeded');
  assert.equal(prompts.at(-1).split(html('Asked')).length, 2, 'the request holds it once');
  assert.equal(await raw(), html('Asked'));
  const later = html('Edited after');
  assert.ok((await fetch(`${BASE}/api/projects/${project.id}/files`, json({ name: 'index.html', content: later, overwrite: true }))).ok);
  answers.push({ parts: [HEAD, html('Last'), '</artifact>'], finish: 'stop' });
  await send('darker');
  await state(before + 3, 'succeeded');
  assert.ok(prompts.at(-1).includes(later) && !prompts.at(-1).includes(html('Asked')), 'saved: not sent again');

  log('7. an empty or refused answer fails, says why, and is retried');
  const card = async (want) => {
    await page.goto(`${BASE}/`);
    const chip = page.getByTestId('recent-projects').locator(`[data-project="${project.id}"]`).getByTestId('project-status');
    await until(async () => (await chip.getAttribute('data-status')) === want, `the card on Home says ${want}`);
    await open();
  };
  let last = before + 3;
  for (const [parts, finish, cause] of [
    [[], 'stop', /The model sent an empty answer, so no file was written/],
    [[], 'content_filter', /The provider refused the request, so no file was written/],
    [['I can start.\n\n', HEAD, html('Refused'), '</artifact>'], 'content_filter', /The provider refused the request, so no file was written/],
  ]) {
    answers.push({ parts, finish });
    await send('Add a booking button');
    last += 1;
    for (const when of ['live', 'after a reload']) {
      await state(last, 'failed');
      await until(async () => cause.test(await assistant.last().innerText()), `the cause ${when}`);
      assert.equal(await assistant.last().locator('.msg-error').count(), 1, `one cause ${when}`);
      if (parts.length) assert.match(await assistant.last().innerText(), /I can start\./, `the words that came ${when}`);
      await noMarkup(`of a refused answer ${when}`);
      await page.getByRole('button', { name: 'Retry', exact: true }).last().waitFor();
      if (when === 'live') await card('failed');
    }
    assert.equal(await raw(), html('Last'), 'the page stays');
  }
  const asked = prompts.length;
  answers.push({ parts: [HEAD, html('Booked'), '</artifact>'], finish: 'stop' });
  await page.getByRole('button', { name: 'Retry', exact: true }).last().click();
  await until(async () => (await raw()) === html('Booked'), 'the retry writes the page');
  assert.equal(prompts.length, asked + 1);
  assert.ok(prompts.at(-1).includes('Add a booking button'));
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'succeeded', 'the retry done');
  await card('succeeded');

  log('8. a text file is in the request, and a file that is not is named with why');
  await until(async () => (await assistant.last().getAttribute('data-state')) === 'succeeded', 'the chat after the reload');
  const turn = (await assistant.count()) + 1;
  const upload = (name, type, body) => page.getByTestId('file-input').setInputFiles({ name, mimeType: type, buffer: Buffer.from(body) });
  const chip = (name) => page.getByTestId('attachment-chip').filter({ hasText: name });
  await upload('noi-dung.txt', 'text/plain', 'Giá: 50.000 đồng');
  await chip('noi-dung.txt').waitFor();
  await upload('logo.png', 'image/png', Buffer.from('iVBORw0KGgo=', 'base64'));
  await chip('logo.png').waitFor();
  const wait = gate();
  answers.push({ parts: [wait, HEAD, html('With text'), '</artifact>'], finish: 'stop' });
  await send('put the text of the attached file on the page');
  const notice = assistant.last().getByTestId('files-not-sent');
  await state(turn, 'running');
  await until(async () => /Not sent to the model: \S*logo\.png\. Contour sends only UTF-8 text/.test(await notice.innerText()), 'the notice before the answer');
  await assistant.last().screenshot({ path: join(OUT, 'byok-files-not-sent.png') });
  wait.open();
  await state(turn, 'succeeded');
  assert.match(prompts.at(-1), /noi-dung\.txt`, to read only\nBEGIN PAGE \w+\nGiá: 50\.000 đồng\nEND PAGE/);
  await config({ locale: 'vi' });
  await open();
  await until(async () => /Chưa gửi cho model: \S*logo\.png\./.test(await notice.innerText()), 'the notice after a reload, in Vietnamese');
  assert.equal(await notice.count(), 1);
  assert.equal(await assistant.last().locator('.msg-error').count(), 0, 'no error');

  log('9. a provider that fails is told in the language of the UI, never with the key');
  const key = 'sk-e2e-secret-key';
  const own = `http://127.0.0.1:${provider.address().port}/v1`;
  let now = await assistant.count();
  for (const [name, answers_, base, vi, en] of [
    // Nothing listens on port 9. The detail is the address, without its path.
    ['no server', [], 'http://127.0.0.1:9/v1', /Contour không kết nối được với provider\. Kiểm tra mạng và địa chỉ trong Cài đặt\. Chi tiết: http:\/\/127\.0\.0\.1:9(?!\/)/, /Contour cannot reach the provider\. Check the network, and the address in Settings\. Details: http/],
    ['cut', [{ parts: ['I can start.', { cut: () => until(async () => (await assistant.last().innerText()).includes('I can start.'), 'the first words') }] }], own, /Mất kết nối với provider khi câu trả lời chưa xong/, /The connection to the provider stopped before the answer was complete/],
    ['wrong key', [{ status: 401, body: `{"error":{"message":"Incorrect API key: ${key}"}}` }], own, /Provider từ chối API key\. Kiểm tra key trong Cài đặt\. Chi tiết: HTTP 401: Incorrect API key: \*\*\*/, /The provider rejected the API key\. Check the key in Settings\./],
    // Gemini answers a wrong key with HTTP 400 and a list.
    ['wrong Gemini key', [{ status: 400, body: '[{"error":{"code":400,"message":"Please pass a valid API key","status":"INVALID_ARGUMENT"}}]' }], own, /Provider từ chối API key\. Kiểm tra key trong Cài đặt\. Chi tiết: HTTP 400: Please pass a valid API key/, /The provider rejected the API key\./],
    ['no credit', [{ status: 400, body: '{"type":"error","error":{"type":"billing_error","message":"Your credit balance is too low"}}' }], own, /Tài khoản của API key này đã hết tiền\. .* Chi tiết: HTTP 400: Your credit balance is too low/, /The account of this API key has no credit left\./],
    ['too many', Array(2).fill({ status: 429, body: '{"error":{"message":"Slow down"}}' }), own, /Provider tạm thời không nhận thêm yêu cầu .* Chi tiết: HTTP 429: Slow down/, /The provider takes no more requests from this API key now/],
    ['bad gateway', Array(2).fill({ status: 502, body: '<html>bad gateway</html>' }), own, /Provider đang gặp lỗi\. .* Chi tiết: HTTP 502: <html>bad gateway<\/html>/, /The provider has an error on its side/],
  ]) {
    answers.length = 0;
    answers.push(...answers_);
    await config({ locale: 'vi', byok: { protocol: 'openai', apiKey: key, baseUrl: base, model: 'm' } });
    await open();
    await send('Add a booking button');
    now += 1;
    for (const [when, says] of [['live', vi], ['after a reload', vi], ['in English', en]]) {
      if (when === 'in English') await config({ locale: 'en' });
      if (when !== 'live') await open();
      await state(now, 'failed');
      const error = assistant.last().locator('.msg-error');
      await until(async () => says.test(await error.innerText()), `${name} ${when}`)
        .catch(async (e) => { throw new Error(`${e.message}: ${await assistant.last().innerText()}`); });
      assert.equal(await error.count(), 1, `${name}: one cause ${when}`);
      assert.ok(!(await assistant.last().innerText()).includes(key), `${name}: the key ${when}`);
      if (when === 'live') await assistant.last().screenshot({ path: join(OUT, `byok-provider-${name.replaceAll(' ', '-')}.png`) });
    }
    assert.equal(await raw(), html('With text'), 'the page stays');
  }

  assert.deepEqual(external, [], 'nothing leaves loopback');
  assert.deepEqual(pageErrors, []);
  log('ok');
} catch (e) {
  await page?.screenshot({ path: join(OUT, 'byok-failed.png') }).catch(() => {});
  throw e;
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  provider.close();
  provider.closeAllConnections();
  await new Promise((r) => { if (daemon.exitCode !== null) r(); else daemon.once('exit', r); });
  rmSync(data, { recursive: true, force: true });
}
