// UI e2e, track C3-runtimes: the added CLIs are detected and the retired
// ones are not; a config naming a retired agent (`kilo`, saved by beta.83)
// shows a notice in Settings and the composer and is not rewritten until
// another agent is picked; a chat turn through one of the added CLIs (a
// mock `qodercli` speaking Qoder's stream-json); Media ▸ Providers listing
// the kept providers, keeping every key on save (a retired provider's
// entry too), and saying when a new base URL drops one; research is gone.
// Then light and dark screenshots of the new screens.
//
// Port: OD_E2E_PORT + 8 (OD_E2E_C3_PORT overrides). Mock CLIs live in a
// temp folder; HOME is temp too.
// Every request leaving loopback is blocked and fails the test. Run
// through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_C3_PORT || Number(process.env.OD_E2E_PORT || 17461) + 8);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/c3/', import.meta.url).pathname;
const SHOTS = process.env.OD_C3_SHOTS_OUT || join(OUT, 'shots');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:c3]', ...a);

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
const put = (path, body) => api(path, { method: 'PUT', body: JSON.stringify(body) });

const scratch = mkdtempSync(join(tmpdir(), 'od-e2e-c3-'));
const data = join(scratch, 'data');
const home = join(scratch, 'home');
const mocks = join(scratch, 'mocks');
for (const d of [data, home, mocks]) mkdirSync(d, { recursive: true });
mkdirSync(OUT, { recursive: true });
mkdirSync(SHOTS, { recursive: true });

const mock = (name, body) => {
  writeFileSync(join(mocks, name), `#!/bin/sh\n${body}`);
  chmodSync(join(mocks, name), 0o755);
};
// `qodercli -p --output-format stream-json`: thinking, text, result.
mock('qodercli', `
case "$1" in --version) echo "qodercli 0.1.48"; exit 0;; esac
cat > /dev/null
echo '{"type":"system","subtype":"init","model":"performance","session_id":"q1"}'
echo '{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Hero first."}]}}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Qoder says hello from the mock."}]}}'
echo '{"type":"result","is_error":false,"duration_ms":10,"usage":{"input_tokens":3,"output_tokens":4}}'
`);
// What beta.83 left in the media settings: a Tavily key.
writeFileSync(join(data, 'media-config.json'), JSON.stringify({ providers: { tavily: { apiKey: 'tvly-old-1' } } }));

const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: {
    ...process.env,
    OD_DATA_DIR: data,
    HOME: home,
    PATH: `${mocks}:${MOCK_AGENTS}:/usr/bin:/bin`,
    OD_OPEN_COMMAND: '/usr/bin/true',
    SHELL: '/bin/sh',
  },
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
  await put('/api/app-config', { onboardingCompleted: true, agentId: 'claude' });
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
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

  // 1. The added agents are detected; the retired ones are not listed.
  const agents = (await api('/api/agents')).body.agents;
  for (const id of ['aider', 'amp', 'pi', 'qoder', 'antigravity']) {
    assert.ok(agents.some((a) => a.id === id), `${id} listed`);
  }
  for (const id of ['kilo', 'hermes', 'vibe', 'deepseek-harness']) {
    assert.ok(!agents.some((a) => a.id === id), `${id} not listed`);
  }
  assert.equal(agents.find((a) => a.id === 'qoder').available, true);
  results.detection = 'ok';

  // 2. A config naming a retired agent: Settings says so by name and
  // saves nothing on its own; picking another agent saves it.
  await put('/api/app-config', { agentId: 'kilo' });
  const configPuts = [];
  page.on('request', (r) => {
    if (r.method() === 'PUT' && new URL(r.url()).pathname === '/api/app-config') configPuts.push(r.url());
  });
  await page.goto(BASE + '/settings');
  const notice = page.getByTestId('agent-retired');
  await notice.waitFor();
  assert.match(await notice.textContent(), /Kilo is no longer supported/);
  await page.locator('[data-agent="qoder"]').waitFor();
  await page.waitForLoadState('networkidle');
  assert.deepEqual(configPuts, [], 'opening Settings saves nothing');
  assert.equal((await api('/api/app-config')).body.agentId, 'kilo');
  await page.screenshot({ path: OUT + 'agent-retired.png' });
  await page.locator('[data-agent="qoder"]').click();
  await page.getByTestId('save-settings').click();
  await until(async () => (await api('/api/app-config')).body.agentId === 'qoder', 'agent saved');
  await notice.waitFor({ state: 'detached' });
  results.retiredInSettings = 'ok';

  // 3. The composer's picker shows the retired agent by name, with the
  // notice, until another one is chosen there.
  await put('/api/app-config', { agentId: 'kilo' });
  const proj = (await post('/api/projects', { name: 'Qoder chat' })).body;
  await page.goto(BASE + `/projects/${proj.project.id}`);
  await page.getByTestId('chat-empty').waitFor();
  await page.waitForLoadState('networkidle');
  await until(async () => /Kilo/.test(await page.getByTestId('model-picker').textContent()), 'the picker names Kilo');
  await page.getByTestId('model-picker').click();
  await page.getByTestId('model-popover').getByTestId('agent-retired').waitFor();
  await page.getByTestId('model-agent').selectOption('qoder');
  await until(async () => (await api('/api/app-config')).body.agentId === 'qoder', 'picked in the composer');
  await page.keyboard.press('Escape');
  results.retiredInComposer = 'ok';

  // 4. A chat turn through Qoder: thinking and text reach the transcript.
  await page.getByTestId('composer').fill('Say hello');
  await page.getByTestId('composer').press('Enter');
  const assistant = page.getByTestId('assistant-msg');
  await assistant.first().getByText('Qoder says hello from the mock.').waitFor({ timeout: 20_000 });
  await until(async () => (await assistant.first().getAttribute('data-state')) === 'succeeded', 'qoder turn end');
  await page.reload();
  await page.getByTestId('assistant-msg').first().getByText('Qoder says hello from the mock.').waitFor();
  results.qoderChat = 'ok';

  // 4b. A routine saved with a retired agent (the list answer says `kilo`):
  // the edit form says so, and Save moves it to the chosen agent (qoder).
  const made = await post('/api/routines', { name: 'Nightly', projectId: proj.project.id, agentId: 'claude',
    prompt: 'Refresh the page', schedule: '0 3 * * *' });
  assert.equal(made.status, 201, JSON.stringify(made.body));
  await page.route('**/api/routines', async (route) => {
    if (route.request().method() !== 'GET') return route.continue();
    const res = await route.fetch();
    const body = await res.json();
    for (const r of body.routines) r.agentId = 'kilo';
    return route.fulfill({ response: res, json: body });
  });
  const patches = [];
  page.on('request', (r) => {
    if (r.method() === 'PATCH' && new URL(r.url()).pathname.startsWith('/api/routines/')) patches.push(r.postDataJSON());
  });
  await page.goto(BASE + '/automations');
  await page.getByTestId('routine').filter({ hasText: 'Nightly' }).getByTestId('routine-edit').click();
  const routineNotice = page.getByTestId('routine-form').getByTestId('agent-retired');
  await routineNotice.waitFor();
  assert.match(await routineNotice.textContent(), /Kilo is no longer supported/);
  await page.getByTestId('routine-add').click();
  await until(async () => patches.length === 1, 'the routine saved');
  assert.equal(patches[0].agentId, 'qoder', JSON.stringify(patches[0]));
  await page.unroute('**/api/routines');
  results.retiredRoutine = 'ok';

  // 5. Media ▸ Providers (their one place; Settings links there): the kept
  // providers have a card, the retired ones none; a save keeps the keys of
  // the others, and a model is set and cleared there too.
  await page.goto(BASE + '/media?tab=providers');
  const providers = page.locator('[data-testid^="provider-key-"]:not([data-testid^="provider-key-dropped"])');
  await providers.first().waitFor();
  const ids = await providers.evaluateAll((els) => els.map((e) => e.dataset.testid.replace('provider-key-', '')));
  assert.deepEqual(ids, ['openai', 'fal', 'elevenlabs', 'minimax']);
  await page.getByTestId('provider-key-fal').fill('fal-e2e-1234');
  await page.getByTestId('provider-key-minimax').fill('mm-e2e-5678');
  await page.getByTestId('provider-model-minimax').fill('speech-02-hd');
  await page.getByTestId('providers-save').click();
  await page.getByTestId('provider-configured-fal').waitFor();
  await page.getByTestId('providers-save').click();
  await page.getByTestId('providers-saved').waitFor();
  let cfg = (await api('/api/media/config')).body.providers;
  assert.equal(cfg.minimax.apiKeyTail, '5678', 'a second save keeps the stored key');
  assert.equal(cfg.minimax.model, 'speech-02-hd', 'the model saved');
  assert.equal(cfg.fal.configured, true);
  assert.equal(cfg.tavily, undefined, 'a retired provider is not shown');
  results.mediaProviders = 'ok';
  // QA-069: a new base URL with the key left empty drops the saved key;
  // the card and the save message say so, not a plain "Saved", and the
  // next save has nothing more to report.
  await page.getByTestId('provider-url-minimax').fill('http://127.0.0.1:9/v1');
  await page.getByTestId('providers-save').click();
  await page.getByTestId('provider-key-dropped-minimax').waitFor();
  assert.match(await page.getByTestId('providers-key-dropped').textContent(), /MiniMax/);
  assert.equal((await api('/api/media/config')).body.providers.minimax.configured, false, 'the daemon dropped the key');
  await page.getByTestId('providers-save').click();
  await until(async () => (await page.getByTestId('providers-key-dropped').count()) === 0, 'plain Saved');
  assert.equal(await page.getByTestId('provider-key-dropped-minimax').count(), 0, 'notice gone once nothing was dropped');
  // Clear takes its URL and model away, and keeps the others.
  await page.getByTestId('provider-clear-minimax').click();
  await until(async () => (await api('/api/media/config')).body.providers.minimax?.model !== 'speech-02-hd', 'minimax cleared');
  cfg = (await api('/api/media/config')).body.providers;
  assert.equal(cfg.fal.configured, true, 'Clear keeps the other providers');
  await until(async () => (await page.getByTestId('provider-model-minimax').inputValue()) === '', 'the model field emptied');
  const file = JSON.parse(readFileSync(join(data, 'media-config.json'), 'utf8'));
  assert.equal(file.providers.tavily.apiKey, 'tvly-old-1', 'the retired entry stays in the file');
  results.settingsKeyDropped = 'ok';

  // 6. Research left with Tavily.
  assert.equal((await post('/api/research/search', { query: 'what is matcha' })).status, 404);
  results.research = 'gone';

  // 7. Light and dark screenshots: the notice, media providers.
  await put('/api/app-config', { agentId: 'kilo' });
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
    await shot('agent-retired', async (p) => {
      await p.goto(BASE + '/settings');
      await p.getByTestId('agent-retired').scrollIntoViewIfNeeded();
    });
    await shot('media-page-providers', async (p) => {
      await p.goto(BASE + '/media');
      await p.getByTestId('media-tab-providers').click();
      await p.locator('[data-testid="provider-minimax"]').scrollIntoViewIfNeeded();
    });
    await ctx.close();
  }
  results.screenshots = SHOTS;

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(' | ')}`);
  assert.deepEqual(external, [], `external requests: ${external.join(', ')}`);
  results.externalRequests = 0;
  log('PASS', JSON.stringify(results));
} catch (e) {
  log('FAIL', e.stack || e);
  await browser?.contexts()[0]?.pages()[0]?.screenshot({ path: OUT + 'failure.png' }).catch(() => {});
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  daemon.kill('SIGTERM');
  await new Promise((r) => daemon.once('exit', r)).catch(() => {});
  if (existsSync(scratch)) rmSync(scratch, { recursive: true, force: true });
}
