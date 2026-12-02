// UI e2e, track C4-depth: every language of the original app picked in
// Settings (strings load, `lang`/`dir` follow, no layout overflow on the
// main screens). Light and dark screenshots of the new screens. Every
// request leaving loopback is blocked and fails the test. (Crystallize and
// GenUI surfaces, once steps 3 to 6 here, were removed: decision #15.)
//
// Port: OD_E2E_PORT + 9 (or OD_E2E_C4_PORT). Run through ./run.sh.

import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const BIN = process.env.OD_E2E_BIN;
const MOCK_AGENTS = process.env.OD_MOCK_AGENTS;
const PORT = Number(process.env.OD_E2E_C4_PORT || Number(process.env.OD_E2E_PORT || 17461) + 9);
const BASE = `http://127.0.0.1:${PORT}`;
const OUT = new URL('./test-results/', import.meta.url).pathname;
const SHOTS = process.env.OD_E2E_SHOTS || join(OUT, 'c4');
assert.ok(BIN, 'OD_E2E_BIN must point at the built `od` binary');
assert.ok(MOCK_AGENTS, 'OD_MOCK_AGENTS must point at the mock agent folder');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log('[e2e:c4]', ...a);
const json = (body) => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
const config = (patch) => fetch(`${BASE}/api/app-config`, { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(patch) });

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
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${label}`);
}

// The languages beyond en/vi, with a word their Home link must read.
const LOCALES = ['id', 'de', 'zh-CN', 'zh-TW', 'pt-BR', 'es-ES', 'ru', 'fa', 'ar', 'ja', 'ko', 'pl', 'hu', 'fr', 'uk', 'tr', 'th', 'it'];
const SCREENS = (pid) => ['/', '/projects', `/projects/${pid}`, '/templates', '/design-systems', '/skills', '/plugins',
  '/media', '/automations', '/integrations', '/settings', '/onboarding'];
const homeLabel = (tag) => {
  if (tag === 'en') return 'Home';
  const text = readFileSync(new URL(`../locales/${tag}.txt`, import.meta.url), 'utf8');
  return text.split('\n').find((l) => l.startsWith('NavHome = ')).slice('NavHome = '.length);
};

const data = mkdtempSync(join(tmpdir(), 'od-e2e-c4-'));
mkdirSync(OUT, { recursive: true });
mkdirSync(SHOTS, { recursive: true });
const daemon = spawn(BIN, ['daemon', 'start', '--port', String(PORT)], {
  stdio: ['ignore', 'inherit', 'inherit'],
  env: { ...process.env, OD_DATA_DIR: data, PATH: `${MOCK_AGENTS}:/usr/bin:/bin`, OD_OPEN_COMMAND: '/usr/bin/true', SHELL: '/bin/sh' },
});
let browser;
const results = {};

try {
  await waitHealthy();
  await config({ onboardingCompleted: true, agentId: 'claude', locale: 'en' });
  const created = await (await fetch(`${BASE}/api/projects`, json({ name: 'Tea Shop' }))).json();
  const pid = created.project.id;

  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const external = [];
  const loopbackOnly = (ctx) => ctx.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || ['data:', 'blob:', 'about:'].includes(url.protocol)) {
      return route.continue();
    }
    external.push(url.href);
    return route.abort();
  });
  await loopbackOnly(context);
  const pageErrors = [];
  const watch = (p) => {
    p.on('pageerror', (e) => { pageErrors.push(e.message); log('page error:', e.message); });
    p.on('console', (m) => {
      if (m.type() === 'error' && m.text().includes('panicked at')) pageErrors.push(m.text().slice(0, 500));
      if (m.type() === 'warning' && m.text().includes('unknown keys')) pageErrors.push(m.text().slice(0, 300));
    });
    return p;
  };
  const page = watch(await context.newPage());
  const shot = async (name) => {
    for (const scheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: scheme });
      await sleep(150);
      await page.screenshot({ path: join(SHOTS, `${name}-${scheme}.png`) });
    }
    await page.emulateMedia({ colorScheme: 'light' });
  };
  // Nothing wider than the window, and no button whose label spills out.
  // Findings are keyed by element position, so the ones English has too
  // (icon-only buttons, the collapsed rail) can be told apart.
  const overflow = (p = page) => p.evaluate(() => {
    const out = [];
    const all = [...document.querySelectorAll('*')];
    const key = (el) => `${el.tagName}.${el.className}@${all.indexOf(el)}`;
    // Whether the element's own content (text, icons; not tooltips drawn
    // by pseudo-elements) reaches past its box.
    // How far (px) it reaches out; 0 when it fits.
    const spills = (el) => {
      const range = document.createRange();
      range.selectNodeContents(el);
      const c = range.getBoundingClientRect();
      const r = el.getBoundingClientRect();
      // Text clipped on purpose (ellipsis, hidden overflow) inside it fits.
      const clipped = [el, ...el.querySelectorAll('*')].some((n) => {
        const cs = getComputedStyle(n);
        return cs.textOverflow === 'ellipsis' || cs.overflowX === 'hidden' || cs.overflowX === 'clip';
      });
      const byRange = c.width > 0 && !clipped ? Math.max(c.right - r.right, r.left - c.left, 0) : 0;
      // A hidden `data-tip` tooltip widens scrollWidth; elsewhere it is exact.
      const byScroll = el.hasAttribute('data-tip') ? 0 : Math.max(el.scrollWidth - el.clientWidth, 0);
      const px = Math.max(byRange, byScroll);
      return px > 2 ? px : 0;
    };
    const pageOver = document.documentElement.scrollWidth - innerWidth;
    if (pageOver > 1) out.push(['page', `page ${document.documentElement.scrollWidth}px`, pageOver]);
    for (const el of document.querySelectorAll('.btn, .nav-link, .seg, .chip')) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || getComputedStyle(el).textOverflow === 'ellipsis') continue;
      const px = spills(el);
      if (px) out.push([key(el), `${el.className}: ${el.textContent.trim().slice(0, 40)}`, px]);
    }
    // Neighbours in a row must not overlap (a label squeezed under a
    // select draws over it).
    for (const row of document.querySelectorAll('.row')) {
      const kids = [...row.children]
        .filter((k) => getComputedStyle(k).position !== 'absolute' && getComputedStyle(k).position !== 'fixed')
        .map((k) => [k, k.getBoundingClientRect()])
        .filter(([, r]) => r.width > 0 && r.height > 0);
      for (const [k] of kids) {
        const st = getComputedStyle(k);
        const px = st.overflowX === 'visible' && st.textOverflow !== 'ellipsis' ? spills(k) : 0;
        if (px) {
          out.push([key(k), `spills: "${k.textContent.trim().slice(0, 30)}"`, px]);
        }
      }
      for (let i = 0; i < kids.length; i++) {
        for (let j = i + 1; j < kids.length; j++) {
          const [a, ra] = kids[i];
          const [b, rb] = kids[j];
          const w = Math.min(ra.right, rb.right) - Math.max(ra.left, rb.left);
          const h = Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top);
          if (w > 2 && h > 2) out.push([`${key(a)}+${key(b)}`, `overlap: "${a.textContent.trim().slice(0, 30)}" / "${b.textContent.trim().slice(0, 30)}"`, w]);
        }
      }
    }
    return out;
  });
  const homeLink = (p = page) => p.locator('.nav-link[href="/"]');

  // 1. Settings ▸ Language lists all 20; picking German loads its strings.
  await page.goto(`${BASE}/settings`);
  const picker = page.getByTestId('language');
  await picker.waitFor();
  assert.equal(await picker.locator('option').count(), 20);
  await picker.selectOption('de');
  await page.getByTestId('save-settings').click();
  await until(async () => (await page.locator('html').getAttribute('lang')) === 'de', 'lang=de');
  await until(async () => (await homeLink().textContent()).includes(homeLabel('de')), 'German Home link');
  assert.equal((await (await fetch(`${BASE}/api/app-config`)).json()).locale, 'de');
  await page.locator('#settings-language').scrollIntoViewIfNeeded();
  await shot('settings-language-de');
  results.picker = 'ok';

  // 2. Every language: strings arrive, direction follows, nothing overflows
  //    on any main screen. The saved choice is cleared, so the app takes
  //    the browser's language (as for pt-BR below): each language gets a
  //    tab of its own whose navigator.language is its tag, and
  //    OD_E2E_C4_TABS (default 4) of them run at once after English, the
  //    baseline. A tab loads the app once and reaches the next screens
  //    through the router: a load compiles the whole debug WASM (400 MB;
  //    the route above turns the HTTP cache off), which was the bulk of
  //    this loop's time when every screen was a load, and with four loads
  //    at once one tab stayed blank for 30 s, so two load at a time. A tab
  //    is closed after its language: one tab's renderer does not give the
  //    memory of its loads back (on CI one tab grew from 0.6 GB to 7 GB
  //    over ~110 loads, and stalled).
  const screens = SCREENS(pid);
  const tabs = Math.max(1, Number(process.env.OD_E2E_C4_TABS) || 4);
  let loading = 0;
  // Every screen in `tag`: its overflow findings by path.
  const visit = async (tag) => {
    let p;
    try {
      const found = {};
      for (const [i, path] of screens.entries()) {
        if (i === 0) {
          p = watch(await context.newPage());
          await p.addInitScript((lang) => {
            Object.defineProperty(Navigator.prototype, 'language', { get: () => lang });
            Object.defineProperty(Navigator.prototype, 'languages', { get: () => [lang] });
          }, tag);
          while (loading >= 2) await sleep(50);
          loading++;
          try {
            await p.goto(`${BASE}${path}`);
            const langIs = async () => (await p.locator('html').getAttribute('lang')) === tag;
            try {
              await until(langIs, `lang=${tag} on ${path}`, 30_000);
            } catch (e) {
              // Once in ~20 local runs, short of memory, the browser cut the
              // WASM download ("Response body loading was aborted") and the
              // page stayed blank: load it once more.
              log(`${tag} ${path}: ${e.message}; loading it again`);
              const cut = pageErrors.findIndex((m) => m.startsWith('WebAssembly compilation aborted: Network error'));
              if (cut >= 0) pageErrors.splice(cut, 1);
              await p.reload();
              await until(langIs, `lang=${tag} on ${path}`, 30_000);
            }
          } finally {
            loading--;
          }
        } else {
          await p.evaluate((to) => {
            const a = Object.assign(document.createElement('a'), { href: to });
            document.body.append(a);
            a.click();
            a.remove();
          }, path);
          await until(async () => (await p.evaluate(() => location.pathname)) === path, `${tag} route ${path}`);
          await until(async () => (await p.locator('html').getAttribute('lang')) === tag, `lang=${tag} on ${path}`);
        }
        await until(async () => (await homeLink(p).textContent()).includes(homeLabel(tag)), `${tag} Home link on ${path}`);
        const dir = await p.locator('html').getAttribute('dir');
        assert.equal(dir, ['ar', 'fa'].includes(tag) ? 'rtl' : 'ltr', `${tag} dir`);
        await sleep(150);
        found[path] = await overflow(p);
      }
      return found;
    } catch (e) {
      await p?.screenshot({ path: join(OUT, `c4-failure-${tag}.png`) }).catch(() => {});
      throw e;
    } finally {
      await p?.close();
    }
  };
  await config({ locale: null });
  const loopStart = Date.now();
  const baseline = {};
  for (const [path, found] of Object.entries(await visit('en'))) {
    baseline[path] = new Map(found.map(([k, , px]) => [k, px]));
  }
  const byTag = {};
  const queue = [...LOCALES];
  const worker = async () => {
    for (let tag = queue.shift(); tag !== undefined; tag = queue.shift()) {
      byTag[tag] = [];
      for (const [path, found] of Object.entries(await visit(tag))) {
        for (const [k, what, px] of found) {
          if (px > (baseline[path].get(k) ?? 0) + 4) byTag[tag].push(`${tag} ${path}: ${what} (${Math.round(px)}px)`);
        }
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(tabs, LOCALES.length) }, worker));
  log(`${LOCALES.length + 1} languages × ${screens.length} screens, ${tabs} tabs: ${Math.round((Date.now() - loopStart) / 1000)}s`);
  const problems = LOCALES.flatMap((tag) => byTag[tag]);
  assert.deepEqual(problems, [], `layout overflow:\n${problems.join('\n')}`);
  await config({ locale: 'ar' });
  await page.goto(`${BASE}/`);
  await until(async () => (await page.locator('html').getAttribute('dir')) === 'rtl', 'rtl');
  await shot('home-ar');
  await config({ locale: 'ja' });
  await page.goto(`${BASE}/automations`);
  await until(async () => (await homeLink().textContent()).includes(homeLabel('ja')), 'ja');
  await shot('automations-ja');
  // A browser in Brazilian Portuguese with no saved choice gets pt-BR.
  await config({ locale: null });
  const pt = await browser.newContext({ viewport: { width: 1440, height: 900 }, locale: 'pt-PT' });
  await loopbackOnly(pt);
  const ptPage = await pt.newPage();
  await ptPage.goto(`${BASE}/`);
  await until(async () => (await ptPage.locator('html').getAttribute('lang')) === 'pt-BR', 'pt-BR from browser');
  await pt.close();
  await config({ locale: 'en' });
  results.locales = LOCALES.length;

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(' | ')}`);
  assert.deepEqual(external, [], `external requests: ${external.join(', ')}`);
  results.externalRequests = 0;
  writeFileSync(join(OUT, 'c4-depth.json'), JSON.stringify(results, null, 2));
  log('PASS', JSON.stringify(results));
} catch (e) {
  log('FAIL', e.stack || e);
  const pages = browser?.contexts().flatMap((c) => c.pages()) ?? [];
  for (const [i, p] of pages.entries()) {
    await p.screenshot({ path: join(OUT, i === 0 ? 'c4-failure.png' : `c4-failure-${i}.png`) }).catch(() => {});
  }
  process.exitCode = 1;
} finally {
  await browser?.close();
  daemon.kill('SIGTERM');
  await sleep(300);
  rmSync(data, { recursive: true, force: true });
}
