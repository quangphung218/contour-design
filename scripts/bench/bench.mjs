// Timings of the main user paths against a real daemon, N runs each, median.
// From the perf plan of 01/12. Run it through scripts/bench/run.sh, which
// builds the release `od` and UI and sets the environment below.
// usage: node bench.mjs <od binary> <work dir> [part…]
//   parts: start seed home deck token export (default all)
// Writes <work dir>/results.json: every run of every metric, and `metrics`,
// the median of each in ms, which scripts/bench/compare.sh reads.
// Environment: N (runs, default 5), PORT (default 17611), OD_UI_DIST and
// OD_RESOURCE_ROOT (passed on to the daemon), BENCH_BIN (a folder with the
// mock `claude` and ffmpeg, the daemon's whole PATH with /usr/bin:/bin).
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { mkdirSync, readFileSync, writeFileSync, existsSync, rmSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '../..');
const [OD, WORK, ...partsArg] = process.argv.slice(2);
if (!OD || !WORK) { console.error('usage: node bench.mjs <od binary> <work dir> [part…]'); process.exit(2); }
const ALL = ['start', 'seed', 'home', 'deck', 'token', 'export'];
const parts = new Set(partsArg.length ? partsArg : ALL);
for (const p of parts) if (!ALL.includes(p)) { console.error(`unknown part ${p} (${ALL.join(' ')})`); process.exit(2); }
const N = Number(process.env.N || 5);
const PORT = Number(process.env.PORT || 17611);
const BASE = `http://127.0.0.1:${PORT}`;
const DATA = join(WORK, 'data');
const BIN = process.env.BENCH_BIN || join(WORK, 'bin');
const MOCK_LOG = join(WORK, 'mock.log');
const OUT = join(WORK, 'results.json');
// Always a new file: a metric this run could not take must be missing, not
// left from an earlier run in the same folder.
rmSync(OUT, { force: true });
const results = { metrics: {} };
const write = () => writeFileSync(OUT, JSON.stringify(results, null, 1));
const save = (k, v) => { results[k] = v; write(); console.log(k, JSON.stringify(v)); };
const metric = (name, ms) => { results.metrics[name] = ms; write(); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const med = (a) => { const s = [...a].sort((x, y) => x - y); return Math.round(s[Math.floor(s.length / 2)] * 10) / 10; };
const stat = (a) => ({ median: med(a), min: Math.min(...a), max: Math.max(...a), all: a });
const now = () => performance.now();
// Playwright from the e2e package (crates/od-ui/e2e: npm ci), loaded only
// by the parts that open a browser.
const playwright = () => createRequire(join(ROOT, 'crates/od-ui/e2e/package.json'))('playwright');

const env = () => ({
  ...process.env, OD_DATA_DIR: DATA, PATH: `${BIN}:/usr/bin:/bin`, SHELL: '/bin/sh',
  OD_OPEN_COMMAND: '/usr/bin/true', MOCK_LOG, RUST_LOG: 'warn',
});
let daemon = null;
async function start() {
  const t = now();
  daemon = spawn(OD, ['daemon', 'start', '--port', String(PORT)], { env: env(), stdio: ['ignore', 'ignore', 'inherit'] });
  let exited = null;
  daemon.on('exit', (code, sig) => { exited = `${code ?? sig}`; });
  daemon.on('error', (e) => { exited = e.message; });
  const end = Date.now() + 60000;
  for (;;) {
    if (exited !== null) throw new Error(`od daemon exited before /api/health answered (${exited})`);
    if (Date.now() > end) throw new Error('od daemon: no /api/health within 60 s');
    try { const r = await fetch(`${BASE}/api/health`); if (r.ok) break; } catch { /* not yet */ }
    await sleep(5);
  }
  return now() - t;
}
async function stop() {
  if (!daemon) return;
  const d = daemon; daemon = null;
  if (d.exitCode !== null || d.signalCode !== null) return;
  const gone = new Promise((r) => d.on('exit', r));
  d.kill('SIGTERM');
  await gone;
}
const j = async (method, path, body) => {
  const r = await fetch(BASE + path, {
    method, headers: { 'content-type': 'application/json', origin: BASE },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const t = await r.text();
  if (!r.ok) throw new Error(`${method} ${path} ${r.status} ${t.slice(0, 300)}`);
  try { return t ? JSON.parse(t) : null; } catch { return t; }
};

function deck(n) {
  const slides = Array.from({ length: n }, (_, k) => {
    const items = Array.from({ length: 6 }, (_, m) => `<li>Point ${m} of slide ${k}: ${'lorem ipsum '.repeat(6)}</li>`).join('');
    return `<section class="slide${k === 0 ? ' active' : ''}"><h1>Slide ${k + 1}</h1><h2>Subtitle ${k}</h2><ul>${items}</ul><aside class="notes">Notes ${k}</aside></section>`;
  }).join('\n');
  return `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:28px system-ui}.slide{display:none;width:100vw;height:100vh;padding:40px;box-sizing:border-box}
.slide.active{display:block}.notes{display:none}
</style></head><body>
${slides}
<script>
var i = 0, s = [].slice.call(document.querySelectorAll('.slide'));
function show(n) { i = Math.max(0, Math.min(s.length - 1, n)); s.forEach(function (e, k) { e.classList.toggle('active', k === i); }); }
addEventListener('keydown', function (e) { if (e.key === 'ArrowRight') show(i + 1); if (e.key === 'ArrowLeft') show(i - 1); });
</script></body></html>`;
}
function page(i) {
  const cards = Array.from({ length: 24 }, (_, k) => `<div class="card"><h3>Card ${k}</h3><p>Lorem ipsum ${i}-${k}.</p></div>`).join('');
  return `<!doctype html><html><head><meta charset="utf-8"><style>body{font:16px system-ui;margin:24px}.grid{display:grid;grid-template-columns:repeat(4,1fr);gap:12px}.card{padding:12px;border:1px solid #ddd}</style></head><body><h1>Project ${i}</h1><div class="grid">${cards}</div></body></html>`;
}

const IDS = join(WORK, 'ids.json');
const ids = () => JSON.parse(readFileSync(IDS, 'utf8'));

// ---------------------------------------------------------------- start
// Spawn of `od daemon start` until /api/health answers.
async function partStart(label) {
  const t = [];
  for (let i = 0; i < N; i++) { t.push(await start()); await stop(); }
  save(`daemonStartToHealth_${label}`, stat(t));
  metric(`daemon_start_${label}`, med(t));
}

// ---------------------------------------------------------------- seed
// 120 projects for Home, a 40-slide and a 10-slide deck, a motion page for
// MP4, a page to chat about.
async function partSeed() {
  await j('PUT', '/api/app-config', { agentId: 'claude', onboardingCompleted: true });
  for (let i = 0; i < 120; i++) {
    const r = await j('POST', '/api/projects', { name: `Perf project ${i}` });
    await j('POST', `/api/projects/${r.project.id}/files`, { name: 'index.html', content: page(i) });
  }
  const mk = async (name, files) => {
    const r = await j('POST', '/api/projects', { name });
    for (const [n, c] of Object.entries(files)) await j('POST', `/api/projects/${r.project.id}/files`, { name: n, content: c });
    return { id: r.project.id, conv: r.conversationId };
  };
  const out = {
    deck40: await mk('Deck 40', { 'index.html': deck(40) }),
    deck10: await mk('Deck 10', { 'index.html': deck(10) }),
    motion: await mk('Motion', { 'index.html': readFileSync(join(ROOT, 'content/design-templates/motion-kpi-counters/example.html'), 'utf8') }),
    chat: await mk('Chat', { 'index.html': page(999) }),
  };
  writeFileSync(IDS, JSON.stringify(out));
  save('seed', out);
}

// ---------------------------------------------------------------- home
// Home in a new browser context (cold) until its title shows, then reloaded (warm).
async function partHome() {
  const pw = playwright();
  for (const [name, engine] of [['chromium', pw.chromium], ['webkit', pw.webkit]]) {
    const browser = await engine.launch({ headless: true });
    const cold = [], warm = [];
    for (let i = 0; i < N; i++) {
      const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
      const p = await ctx.newPage();
      let t = now();
      await p.goto(BASE + '/', { waitUntil: 'commit' });
      await p.getByTestId('home-title').waitFor();
      cold.push(now() - t);
      t = now();
      await p.reload({ waitUntil: 'commit' });
      await p.getByTestId('home-title').waitFor();
      warm.push(now() - t);
      await ctx.close();
    }
    save(`home_${name}`, { cold: stat(cold), warm: stat(warm) });
    metric(`home_cold_${name}`, med(cold));
    await browser.close();
  }
}

// ---------------------------------------------------------------- deck
// From Home to the 40-slide deck until its preview frame shows slide 1.
async function partDeck() {
  const { deck40 } = ids();
  const pw = playwright();
  for (const [name, engine] of [['chromium', pw.chromium], ['webkit', pw.webkit]]) {
    const browser = await engine.launch({ headless: true });
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const p = await ctx.newPage();
    await p.goto(BASE + '/', { waitUntil: 'commit' });
    await p.getByTestId('home-title').waitFor();
    const preview = [], thumbs = [];
    for (let i = 0; i < N; i++) {
      await p.evaluate(() => { history.pushState(null, '', '/'); dispatchEvent(new PopStateEvent('popstate')); });
      await p.getByTestId('home-title').waitFor();
      const t = now();
      await p.evaluate((u) => { history.pushState(null, '', u); dispatchEvent(new PopStateEvent('popstate')); }, `/projects/${deck40.id}`);
      // Preview shown: the main preview frame has painted its first slide.
      const end = Date.now() + 60000; let got = false;
      while (Date.now() < end && !got) {
        for (const f of p.frames()) {
          if (f === p.mainFrame() || /thumb=/.test(f.url()) || !f.url().includes(deck40.id)) continue;
          try { if (await f.evaluate(() => !!document.querySelector('.slide.active h1'))) { got = true; break; } } catch { /* loading */ }
        }
        if (!got) await sleep(10);
      }
      if (!got) throw new Error(`deck40 (${name}): slide 1 not shown within 60 s`);
      preview.push(now() - t);
      try {
        await p.waitForFunction(() => document.querySelectorAll('[data-testid="deck-thumb"]').length >= 1, null, { timeout: 30000 });
        thumbs.push(now() - t);
      } catch { thumbs.push(-1); }
    }
    save(`deck40_${name}`, { previewShown: stat(preview), firstThumb: stat(thumbs) });
    metric(`deck40_slide1_${name}`, med(preview));
    await browser.close();
  }
}

// ---------------------------------------------------------------- token
// POST /api/runs until the mock agent's first text is on the run's SSE.
// The mock answers at once, so this is Contour's own share of the wait.
async function partToken() {
  const { chat } = ids();
  const total = [], spawnAt = [], afterOut = [];
  for (let i = 0; i < N + 1; i++) {
    const before = existsSync(MOCK_LOG) ? readFileSync(MOCK_LOG, 'utf8').trim().split('\n').length : 0;
    const wall0 = Date.now() / 1000; const t = now();
    const r = await j('POST', '/api/runs', { agentId: 'claude', projectId: chat.id, conversationId: chat.conv, message: `Turn ${i}: make the hero bolder` });
    const runId = r.runId || r.id || r.run?.id;
    const res = await fetch(`${BASE}/api/runs/${runId}/events`, { headers: { origin: BASE } });
    const rd = res.body.getReader(); let buf = ''; let first = -1;
    for (;;) {
      const { value, done } = await rd.read();
      if (done) break;
      buf += Buffer.from(value).toString();
      if (first < 0 && buf.includes('first')) { first = now() - t; }
      if (/"(succeeded|failed|canceled)"|event: ?end/.test(buf)) break;
    }
    rd.cancel().catch(() => {});
    for (let k = 0; k < 100; k++) { const s = await j('GET', `/api/runs/${runId}`); if (['succeeded', 'failed', 'canceled'].includes(s.status || s.run?.status)) break; await sleep(50); }
    if (first < 0) throw new Error(`run ${runId}: the mock agent's text never reached the SSE (is ${BIN}/claude there?)`);
    if (i === 0) continue; // the first run warms the session; drop it
    const lines = existsSync(MOCK_LOG) ? readFileSync(MOCK_LOG, 'utf8').trim().split('\n') : [];
    if (lines.length > before) {
      const [t0, , t2] = lines[lines.length - 1].split(' ').map(Number);
      spawnAt.push(Math.round((t0 - wall0) * 1000));
      afterOut.push(Math.round(first - (t2 - wall0) * 1000));
    }
    total.push(first);
  }
  save('firstToken', { postToFirstTokenOnSse: stat(total), postToAgentProcessStart: spawnAt.length ? stat(spawnAt) : null, agentStdoutToSse: afterOut.length ? stat(afterOut) : null });
  metric('first_token', med(total));
}

// ---------------------------------------------------------------- export
async function timeExport(id, kind, body) {
  const t = now();
  const r = await fetch(`${BASE}/api/projects/${id}/export/${kind}`, { method: 'POST', headers: { 'content-type': 'application/json', origin: BASE }, body: JSON.stringify(body) });
  const b = Buffer.from(await r.arrayBuffer());
  if (!r.ok) throw new Error(`${kind} ${r.status} ${b.toString().slice(0, 300)}`);
  return [now() - t, b.length, r.headers.get('x-od-mp4-reused')];
}
// Every MP4 the daemon kept: the downloads cache (mp4-cache/, #459) and the
// renders recorded in the project.
function dropFilms(dir) {
  if (!existsSync(dir)) return;
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) dropFilms(p);
    else if (e.name.endsWith('.mp4')) rmSync(p, { force: true });
  }
}
async function partExport() {
  const { deck10, deck40, motion } = ids();
  // PDF prints once; PPTX captures each slide, in up to four tabs (#524).
  for (const [kind, name, deck] of [['pdf', 'deck10', deck10], ['pptx', 'deck10', deck10], ['pptx', 'deck40', deck40]]) {
    const t = []; let size = 0;
    for (let i = 0; i < N; i++) { const [ms, n] = await timeExport(deck.id, kind, { fileName: 'index.html', deck: true }); t.push(ms); size = n; }
    save(`export_${kind}_${name}`, { ...stat(t), bytes: size });
    metric(`export_${kind}_${name}`, med(t));
  }
  // MP4, 8 s at 1080p30: first with nothing kept (captured and encoded),
  // then again from the same source (handed over from the cache).
  const first = []; let size = 0;
  for (let i = 0; i < N; i++) {
    dropFilms(DATA);
    const [ms, n, reused] = await timeExport(motion.id, 'mp4', { fileName: 'index.html' });
    if (reused) throw new Error(`MP4 first export came from a kept film (x-od-mp4-reused: ${reused})`);
    first.push(ms); size = n;
  }
  save('export_mp4_motion8s_1080p30_first', { ...stat(first), bytes: size });
  metric('export_mp4_first', med(first));
  const again = []; const how = [];
  for (let i = 0; i < N; i++) {
    const [ms, , reused] = await timeExport(motion.id, 'mp4', { fileName: 'index.html' });
    again.push(ms); how.push(reused);
  }
  save('export_mp4_motion8s_1080p30_again', { ...stat(again), reused: how });
  metric('export_mp4_again', med(again));
}

// ---------------------------------------------------------------- main
mkdirSync(DATA, { recursive: true });
try {
  if (parts.has('start')) await partStart('empty');
  await start();
  try {
    if (parts.has('seed')) await partSeed();
    if (parts.has('home')) await partHome();
    if (parts.has('deck')) await partDeck();
    if (parts.has('token')) await partToken();
    if (parts.has('export')) await partExport();
  } finally { await stop(); }
  if (parts.has('start')) await partStart('seeded');
} catch (e) {
  await stop();
  console.error(`bench: ${e.message}`);
  process.exit(1);
}
