// Records the README demo (docs/images/demo.gif): a brief typed on Home
// becomes a project, the agent streams its plan and reply, the preview
// fills in, a comment pinned on the headline goes with the next turn and
// the agent applies it, and the page is exported as HTML. Then it takes the
// README screenshots of the same project next to the GIF: home.png,
// studio.png and studio-dark.png (1440x900). Real daemon and UI; the agent
// is the scripted stand-in in e2e/demo-agent, so every recording is the
// same. Nothing leaves loopback. Needs ffmpeg.
//
// Usage: `make demo-gif`, or after run.sh built the bundle and `od`:
//   OD_E2E_BIN=… OD_UI_DIST=../dist OD_RESOURCE_ROOT=../../../content \
//   node demo.mjs [out.gif]

import { chromium } from 'playwright';
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const AGENT = new URL('./demo-agent', import.meta.url).pathname;
const OUT = resolve(process.argv[2] || new URL('../../../docs/images/demo.gif', import.meta.url).pathname);
const PORT = Number(process.env.OD_E2E_PORT || 17491);
const BASE = `http://127.0.0.1:${PORT}`;
const SIZE = { width: 1280, height: 800 };
const SHOT = { width: 1440, height: 900 };
const IMAGES = dirname(OUT);
assert.ok(BIN, 'OD_E2E_BIN is required');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(fn, label, timeout = 20_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const data = mkdtempSync(join(tmpdir(), 'od-demo-'));
const videos = mkdtempSync(join(tmpdir(), 'od-demo-video-'));
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'ignore', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${AGENT}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const offline = (context) => context.route('**/*', (route) => {
  const url = new URL(route.request().url());
  const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol);
  return local ? route.continue() : route.abort();
});

try {
  await until(async () => (await fetch(`${BASE}/api/health`)).ok, 'daemon');
  browser = await chromium.launch({ headless: true });

  // Onboarding off camera: pick the agent once, settings stay in the daemon.
  const setup = await browser.newContext({ viewport: SIZE });
  await offline(setup);
  const first = await setup.newPage();
  await first.goto(BASE + '/onboarding');
  await first.locator('[data-agent="claude"]').waitFor();
  await first.getByTestId('onboarding-continue').click();
  await first.waitForURL(BASE + '/');
  await setup.close();

  const context = await browser.newContext({ viewport: SIZE, colorScheme: 'light', recordVideo: { dir: videos, size: SIZE }, acceptDownloads: true });
  await offline(context);
  const page = await context.newPage();
  await page.goto(BASE + '/');
  await until(async () => (await page.locator('[data-testid="design-system"] option').count()) > 1, 'design systems');
  await until(async () => (await page.locator('.template-card iframe').count()) >= 4, 'template thumbnails');
  await sleep(1000);

  // 1. A brief on Home becomes a project; the agent writes the page.
  const brief = page.getByTestId('brief');
  await brief.click();
  await brief.pressSequentially('Landing page for a tea shop, warm colours', { delay: 45 });
  await sleep(500);
  await brief.press('Enter');
  await page.waitForURL('**/projects/*');
  const projectUrl = page.url();
  const assistant = page.getByTestId('assistant-msg');
  await until(async () => (await assistant.first().getAttribute('data-state')) === 'succeeded', 'the first turn');
  const frame = page.frameLocator('[data-testid="preview"]');
  await frame.locator('h1').waitFor();
  await sleep(1500);

  // 2. A comment pinned on the headline goes with the next turn.
  await page.getByTestId('comment-mode').click();
  await sleep(400);
  await frame.locator('h1').click();
  const note = page.getByTestId('comment-note');
  await note.waitFor();
  await note.pressSequentially('Make the headline leaf green', { delay: 40 });
  await sleep(400);
  await page.getByTestId('comment-add').click();
  await page.getByTestId('comment-chip').waitFor();
  await sleep(700);
  await page.getByTestId('comment-chips-send').click();
  await until(async () => (await assistant.count()) === 2 && (await assistant.nth(1).getAttribute('data-state')) === 'succeeded', 'the comment turn');
  await until(async () => (await frame.locator('h1').evaluate((h) => getComputedStyle(h).color)) === 'rgb(47, 107, 58)', 'the green headline');
  await sleep(1500);

  // 3. Export the page as one HTML file.
  await page.getByTestId('export').click();
  await page.getByTestId('export-menu').waitFor();
  await sleep(800);
  await Promise.all([page.waitForEvent('download'), page.getByTestId('export-html').click()]);
  await page.getByTestId('export-status').waitFor();
  // Off the toolbar, so no tooltip stays in the last frames.
  await page.mouse.move(SIZE.width - 120, SIZE.height - 200);
  await sleep(1600);
  await context.close();

  const [video] = readdirSync(videos).filter((f) => f.endsWith('.webm'));
  assert.ok(video, 'a recording');
  // Two-pass palette keeps the GIF small and the UI colours clean. The
  // README budget is 4 MB: a bigger GIF is made again smaller, with fewer
  // colours, then slower.
  const MAX_BYTES = 4_000_000;
  for (const [width, fps, colours] of [[1024, 10, 128], [960, 10, 128], [960, 10, 96], [960, 8, 96]]) {
    execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-ss', '0.4', '-i', join(videos, video),
      '-vf', `fps=${fps},scale=${width}:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=${colours}:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle`,
      OUT]);
    if (statSync(OUT).size <= MAX_BYTES) break;
  }
  assert.ok(statSync(OUT).size <= MAX_BYTES, `demo.gif is ${statSync(OUT).size} bytes, over the 4 MB budget`);
  console.log('[demo] wrote', OUT, `${(statSync(OUT).size / 1e6).toFixed(2)} MB`);

  // README screenshots of the same project at 1440x900: Home, and the
  // Studio in light and dark.
  for (const scheme of ['light', 'dark']) {
    const shots = await browser.newContext({ viewport: SHOT, colorScheme: scheme });
    await offline(shots);
    const p = await shots.newPage();
    if (scheme === 'light') {
      await p.goto(BASE + '/');
      await until(async () => (await p.locator('[data-testid="design-system"] option').count()) > 1, 'design systems');
      await p.locator('.project-card iframe').first().waitFor();
      await sleep(1500);
      await p.screenshot({ path: join(IMAGES, 'home.png') });
    }
    await p.goto(projectUrl);
    await p.getByTestId('assistant-msg').nth(1).waitFor();
    await p.frameLocator('[data-testid="preview"]').locator('h1').waitFor();
    await sleep(1500);
    const name = scheme === 'light' ? 'studio.png' : 'studio-dark.png';
    await p.screenshot({ path: join(IMAGES, name) });
    await shots.close();
  }
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  rmSync(data, { recursive: true, force: true });
  rmSync(videos, { recursive: true, force: true });
}
