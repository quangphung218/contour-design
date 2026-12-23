// What focus-walk.e2e.mjs and clip-sweep.e2e.mjs share: the daemon with the
// mock agent, the fixtures (a project with a finished turn, a media item),
// the list of screens, and the way from one screen to the next.
//
// A page loads the app once and reaches every other screen through the
// router: a load compiles the whole debug WASM (c4-depth.e2e.mjs), which
// would be most of a sweep's time if each screen were a load.

import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export async function until(fn, label, timeout = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await fn().catch(() => false)) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

// Starts `od daemon` on `port` with an empty data folder; `stop()` ends it
// and removes the folder.
export async function startDaemon(port, name) {
  const BIN = process.env.OD_E2E_BIN;
  const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
  assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
  assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');
  const base = `http://127.0.0.1:${port}`;
  const data = mkdtempSync(join(tmpdir(), `od-e2e-${name}-`));
  const daemon = spawn(BIN, ['daemon', 'start', '--port', String(port)], {
    stdio: ['ignore', 'ignore', 'inherit'],
    env: { ...process.env, OD_DATA_DIR: data, OD_TRASH_DIR: `${data}-trash`, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
  });
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(`${base}/api/health`)).ok) break;
    } catch {}
    if (i === 150) throw new Error('daemon did not become healthy');
    await sleep(100);
  }
  const stop = async () => {
    daemon.kill('SIGTERM');
    await sleep(300);
    rmSync(data, { recursive: true, force: true });
    rmSync(`${data}-trash`, { recursive: true, force: true });
  };
  return { base, stop };
}

// A context that reaches loopback only, with every animation and
// transition at its end state at once and instant scrolling: a sweep reads
// styles and boxes right after a key or a resize, never mid-way.
export async function newContext(browser, { width, height, scheme = 'light', lang } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, colorScheme: scheme, reducedMotion: 'reduce', deviceScaleFactor: 1 });
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol);
    return local ? route.continue() : route.abort();
  });
  await context.addInitScript((lang) => {
    if (lang) {
      Object.defineProperty(Navigator.prototype, 'language', { get: () => lang });
      Object.defineProperty(Navigator.prototype, 'languages', { get: () => [lang] });
    }
    const css = '*, *::before, *::after { transition-duration: 0s !important; transition-delay: 0s !important;'
      + ' animation-duration: 0s !important; animation-delay: 0s !important; scroll-behavior: auto !important; }';
    const add = () => document.head.append(Object.assign(document.createElement('style'), { textContent: css }));
    if (document.head) add();
    else document.addEventListener('DOMContentLoaded', add, { once: true });
  }, lang ?? null);
  return context;
}

// Onboarding done, the browser's language (no saved one), a project with a
// finished turn (index.html with #title, and a chat to Tab through), and a
// media item. Returns the project's path.
export async function seed(base, browser) {
  const put = (patch) => fetch(`${base}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(patch) });
  assert.equal((await put({ onboardingCompleted: true, agentId: 'claude', locale: null })).status, 200);
  const context = await newContext(browser, { width: 1440, height: 900, lang: 'en' });
  try {
    const page = await context.newPage();
    await page.goto(base + '/');
    await page.getByTestId('brief').fill('A landing page for a tea shop');
    await page.getByTestId('brief').press('Enter');
    await page.waitForURL('**/projects/*');
    await until(async () => (await page.getByTestId('assistant-msg').first().getAttribute('data-state')) === 'succeeded', 'first turn', 30_000);
    const project = new URL(page.url()).pathname;
    const form = new FormData();
    const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
    form.append('file', new Blob([png], { type: 'image/png' }), 'mood.png');
    assert.ok((await fetch(`${base}/api/library/upload`, { method: 'POST', body: form })).ok, 'media upload');
    return project;
  } finally {
    await context.close();
  }
}

// Every main screen: [name, path, ready(page)]. `ready` waits for what the
// screen is made of, at any width. A dialog is a screen of its own path:
// `ready` opens it, and the next screen's route closes it.
export function screens(project) {
  const testId = (id) => (p) => p.getByTestId(id).first().waitFor();
  return [
    ['home', '/', async (p) => {
      await p.getByTestId('brief').waitFor();
      await p.getByTestId('home-template').first().waitFor();
    }],
    ['projects', '/projects', (p) => p.locator('.project-card, .project-row').first().waitFor()],
    ['studio', project, async (p) => {
      await p.getByTestId('composer').waitFor();
      await p.getByTestId('assistant-msg').first().waitFor();
      if (!(await p.getByTestId('studio-switch').isVisible())) {
        await p.frameLocator('[data-testid="preview"]').locator('#title').waitFor();
      }
    }],
    // Edit mode with an element picked (#666): the panel's Style tab.
    ['studio-edit', project, async (p) => {
      if (await p.getByTestId('studio-switch').isVisible()) return;
      const title = p.frameLocator('[data-testid="preview"]').locator('#title');
      await title.waitFor();
      if (!(await p.getByTestId('manual-edit-panel').isVisible())) await p.getByTestId('edit-mode').click();
      await until(async () => {
        if (await p.getByTestId('manual-element').count()) return true;
        await title.click();
        return false;
      }, 'the title picked');
    }],
    // The Compare dialog of the seeded turn (#599), open over the Studio.
    ['turn-compare', project, async (p) => {
      await p.getByTestId('assistant-msg').first().waitFor();
      if (!(await p.getByTestId('turn-compare').isVisible())) await p.getByTestId('compare-turn').first().click();
      await p.getByTestId('turn-compare').waitFor();
      await p.frameLocator('[data-testid="turn-compare-frame-b"]').locator('#title').waitFor();
    }],
    ['design-systems', '/design-systems?id=airbnb', testId('kit-palette')],
    ['plugins', '/plugins', testId('plugin-row')],
    ['media', '/media', testId('media-card')],
    ['templates', '/templates', testId('tpl-card')],
    ['settings', '/settings', testId('save-settings')],
    ['onboarding', '/onboarding', (p) => p.locator('[data-agent="claude"]').waitFor()],
  ];
}

// Loads the app on its first screen; the next ones go through the router.
export async function open(page, base, [, path, ready], first) {
  if (first) {
    await page.goto(base + path);
  } else {
    await page.evaluate((to) => {
      const a = Object.assign(document.createElement('a'), { href: to });
      document.body.append(a);
      a.click();
      a.remove();
    }, path);
    await until(async () => (await page.evaluate(() => location.pathname + location.search)) === path, `route ${path}`);
  }
  await ready(page);
  await settled(page);
}

// Waits until the layout stops changing: two frames in a row with the same
// size of every box (fonts, lazy thumbnails and a resize land over a few
// frames), at most 3 s.
export async function settled(page) {
  await page.evaluate(async () => {
    const frame = () => new Promise((r) => requestAnimationFrame(() => r()));
    const shape = () => {
      const el = document.documentElement;
      let n = 0;
      for (const e of document.body.querySelectorAll('*')) n += e.clientWidth * 3 + e.clientHeight;
      return `${el.scrollWidth}x${el.scrollHeight}:${n}`;
    };
    await document.fonts?.ready;
    const end = performance.now() + 3000;
    let last = shape();
    while (performance.now() < end) {
      await frame();
      await frame();
      const now = shape();
      if (now === last) return;
      last = now;
    }
  });
}
