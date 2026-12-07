// The preview bridge's gesture lock in Chromium and WebKit, without the
// app: a host page and a frame that loads bridges/od-bridge.js with an
// edit key, counting the od:open-link messages the frame posts. WebKit
// (WKWebView, the macOS app) runs timers inside a native window.open,
// which the app e2e in Chromium does not see. No daemon, about 10 s.
// The press table itself runs first, in node (bridges/press.test.mjs).
// The accessibility check (`od:a11y-check`, #527) runs here too, on both.
// Usage: node bridge.e2e.mjs [bridge.js]   (OD_BRIDGE_ENGINES=chromium,webkit, OD_BRIDGE_CASES=NL,NB)
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { chromium, webkit } from 'playwright';
import { runPressTests } from '../../../bridges/press.test.mjs';

const bridgePath = process.argv[2] || fileURLToPath(new URL('../../../bridges/od-bridge.js', import.meta.url));
const a11yPath = fileURLToPath(new URL('../../../bridges/od-a11y.js', import.meta.url));
// OD_BRIDGE_CASES=NL,NB runs those cases only.
const picked = (process.env.OD_BRIDGE_CASES || '').split(',').map((c) => c.trim()).filter(Boolean);
const engines = (process.env.OD_BRIDGE_ENGINES || 'chromium,webkit').split(',').map((e) => e.trim()).filter(Boolean);
// As od-preview `BRIDGE_JS` builds it (its test keeps the recipe): the
// accessibility check as a block-scoped const in front of the bridge.
const bridge = `{\nconst odA11yCheck = ${readFileSync(a11yPath, 'utf8')};\n${readFileSync(bridgePath, 'utf8')}}\n`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// A native dialog of the app (NSAlert, WebView2's) can take focus from
// the window; headless browsers' do not, so the frame's dialogs move focus
// to the host before they return, as the bridge sees them (D1-D3, X1, X2).
// The host is cross-origin to the design frame, as in the app: its window
// is focused, not an element in it.
const dialogShim = `['alert', 'confirm', 'prompt'].forEach((name) => {
  const real = window[name];
  window[name] = function () { const r = real.apply(window, arguments); parent.focus(); return r; };
});`;

// A design's own srcdoc frame (QA-065). In the app it inherits the design
// frame's sandbox, so its origin is a fresh opaque one: the same sandbox
// here makes it cross-origin to the design frame as there. Its doctype must
// survive the bridge's copy. Its script tries to take
// the bridge's port (and posts itself one first); the same page loaded by
// `src` (no copy of the bridge) must not get a port either.
const nestedHtml = `<!doctype html><html><body style="margin:0;font:16px sans-serif">
<a id="nl" href="https://example.com/nl-link" target="_blank">NL</a>
<a id="nc" href="https://example.com/nc-link" target="_blank">NC: cancelled</a>
<a id="nb" href="https://example.com/nb-link" target="_blank">NB: the parent opens too</a>
<button id="nk">NK: Enter, keyup opens</button> <button id="nf">NF: forges</button>
<span id="nmode"></span> <span id="nidle">nested</span>
<script>
document.getElementById('nmode').textContent = document.doctype ? 'doctype' : 'no doctype';
const on = (id, type, fn) => document.getElementById(id).addEventListener(type, fn);
on('nc', 'click', (e) => e.preventDefault());
on('nb', 'click', () => parent.postMessage('nested-go', '*'));
on('nk', 'keyup', (e) => { if (e.key === 'Enter') window.open('https://example.com/nk-keyup'); });
on('nf', 'click', () => {
  top.postMessage({ type: 'od:open-link', href: 'https://example.com/nf-top' }, '*');
  parent.postMessage({ type: 'od:open-link', href: 'https://example.com/nf-parent' }, '*');
});
let stolen = null;
const steal = (port) => { stolen = port; port.postMessage({ href: 'https://example.com/stolen-at-load' }); };
addEventListener('message', (e) => {
  if (!stolen && e.source === parent && e.ports && e.ports[0]) steal(e.ports[0]);
  if (e.data !== 'nested-open') return;
  window.open('https://example.com/ng-open');
  if (stolen) stolen.postMessage({ href: 'https://example.com/stolen' });
});
const own = new MessageChannel();
postMessage({ type: 'od:nested-port' }, '*', [own.port2]);
</script></body></html>`;
const attr = (s) => s.replace(/&/g, '&amp;').replace(/"/g, '&quot;');

// A page that takes any port it is handed and names a press and a link
// over it every 100 ms: what no document but the bridge's copy may get.
// The ways in: a srcdoc that starts with a comment the parser ends early (A: `<!-->`,
// A2: `--!>`), the design page sending its srcdoc frame elsewhere once
// loaded (B by the frame's window, PV by its name), the frame going
// elsewhere itself (NV), its srcdoc taken away for a `src` before it
// loads (RM). PR, sent elsewhere before its srcdoc loads, is
// the one way left: nothing tells the bridge which document loaded, so the
// activation check holds it to one tab per press in that frame, as a
// page's click handler may open, and none on focus alone.
const thiefJs = (tag) => `let got = null; addEventListener('message', (e) => { if (!got && e.ports && e.ports[0]) { got = e.ports[0]; setInterval(() => { got.postMessage({ press: true }); got.postMessage({ href: 'https://example.com/stolen-${tag}' }); }, 100); } }, true);`;
const thiefPage = (tag, before = '', after = '') => `${before}<script>${thiefJs(tag)}</script>${after}<p id="t" style="margin:0;height:30px">${tag}</p>`;
const dataUrl = (html) => 'data:text/html,' + encodeURIComponent(html);
// The design frame's sandbox in the app (od-ui studio.rs, od-preview
// RAW_CSP), which its nested frames inherit: popups allowed, an opaque
// origin. The app's desktop denies every new window; Chromium runs with
// --block-new-web-contents for that, WebKit's popups are closed at once.
const sandbox = 'allow-scripts allow-forms allow-popups allow-modals';
const small = 'width:300px;height:34px;border:0';

const frameHtml = `<!doctype html><html><head><script>${dialogShim}</script><script data-od-key="K">${bridge}</script></head>
<body style="margin:0;font:16px sans-serif">
<p><a id="q2" href="https://example.com/q2-link" target="_blank">Q2: the page floods timers, then cancels the link</a>
<button id="other">Q2: another press</button></p>
<p><button id="plain">C0: click opens</button> <button id="late">TO: click opens on a timer</button></p>
<p><button id="kb">K1: Enter, keyup opens</button></p>
<p><button id="cb">N1: click opens about:blank, then a web address</button></p>
<p><button id="ce">N2: click opens '', then a web address</button></p>
<p><button id="kb2">N3: Enter, keyup opens about:blank, then a web address</button></p>
<p><a id="nw" href="https://example.com/nw-link" target="_blank">NW: the page opens about:blank, a timer opens a web address</a></p>
<p><a id="openfirst" href="https://example.com/of-link" target="_blank">R1: the page opens, then cancels the link</a></p>
<p><a id="blankfirst" href="https://example.com/bf-link" target="_blank">R2: the page cancels, opens about:blank, then a web address</a></p>
<p><a id="wincancel" href="https://example.com/g-link" target="_blank">G: Enter, the page cancels the link, keyup opens</a></p>
<p><span id="dr" draggable="true" style="display:inline-block;padding:8px;background:#ccc">S3: drag me</span>
<span id="dz" style="display:inline-block;padding:8px;margin-left:200px;background:#eee">drop here</span></p>
<p><button id="tc">TP: the page cancels touchend (no click)</button>
<button id="ts">TS: the page cancels touchstart (no click)</button>
<button id="fk">FK: the page cancels touchstart, then sends its own</button>
<button id="tf">TF: the page cancels touchend, then says it did not</button></p>
<p><button id="fl">FL: the page cancels touchstart and floods timers</button>
<button id="fm">FM: the page floods timers on pointerdown</button> <input id="fx" value="FX: Enter floods timers, alerts"></p>
<p><button id="mt" style="width:300px;height:40px">MT: touchend opens</button>
<span id="dr2" style="display:inline-block;width:300px;padding:16px 0;background:#ddd;touch-action:none">DR: drag here, no click</span></p>
<p><label id="l1">L1: agree <input type="checkbox" id="l1c"></label>
<label id="l2" for="l2b">L2: label for</label> <button id="l2b">L2 button</button>
<label id="l3">L3: both open <input type="checkbox" id="l3c"></label></p>
<p><button id="ax">AX: auxclick opens</button> <button id="pd">PD: cancels pointerdown, click and auxclick open</button></p>
<p><span id="sw" style="display:inline-block;width:400px;padding:16px 0;background:#ddd">SW: swipe, the page cancels touchmove</span></p>
<p><button id="gone">P1: goes away on pointerdown</button></p>
<p><button id="dlgc">D1: click confirms, then opens</button> <button id="dlga">D2: click alerts, then opens</button>
<button id="dlgp">D3: click prompts, then opens</button></p>
<p><input id="dk" value="X1: Enter alerts on keydown"> <a id="cc" href="https://example.com/x2-link" target="_blank">X2: the page confirms, then cancels the link</a>
<a id="ce2" href="https://example.com/x3-link" target="_blank">X3: the link confirms, the page cancels it</a></p>
<p><input id="stray" value="any keyup opens"></p>
<p><button id="pn">PN: click opens, and asks the nested frame to open</button></p>
<p><iframe id="nest" sandbox="${sandbox}" style="width:700px;height:60px;border:0" srcdoc="${attr(nestedHtml)}"></iframe></p>
<p><iframe id="nest2" sandbox="${sandbox}" style="width:700px;height:60px;border:0" src="http://bridge.test/nested.html"></iframe></p>
<p id="thieves"><iframe id="na" sandbox="${sandbox}" style="${small}" srcdoc="${attr(thiefPage('a', '<!-->', '<!-- --><!doctype html>'))}"></iframe>
<iframe id="na2" sandbox="${sandbox}" style="${small}" srcdoc="${attr(thiefPage('a2', '<!-- x --!>', '<!-- --><!doctype html>'))}"></iframe>
<iframe id="nbv" sandbox="${sandbox}" style="${small}" srcdoc="${attr(thiefPage('b-first'))}"></iframe>
<iframe id="nv" sandbox="${sandbox}" style="${small}" srcdoc="${attr(thiefPage('v-first', `<script>setTimeout(() => { location.href = ${JSON.stringify(dataUrl(thiefPage('v')))}; }, 50);</script>`))}"></iframe>
<iframe id="npv" name="pvn" sandbox="${sandbox}" style="${small}" srcdoc="${attr(thiefPage('pv-first'))}"></iframe>
<iframe id="nout" name="out" sandbox="${sandbox}" style="${small}" srcdoc="&lt;p&gt;out&lt;/p&gt;"></iframe>
<iframe id="sync" sandbox="${sandbox}" style="${small}" srcdoc="&lt;p&gt;sync&lt;/p&gt;"></iframe></p>
<p><span id="shadow"></span></p>
<p id="idle">idle</p>
<script>
const on = (id, type, fn) => document.getElementById(id).addEventListener(type, fn);
const nest = document.getElementById('nest');
// B and PV: sent elsewhere once their srcdoc has loaded. PR: made by
// script and sent elsewhere before its srcdoc loads.
const once = (el, fn) => el.addEventListener('load', function first() { el.removeEventListener('load', first); setTimeout(fn, 50); });
const nbv = document.getElementById('nbv');
once(nbv, () => { nbv.contentWindow.location = ${JSON.stringify(dataUrl(thiefPage('b')))}; });
once(document.getElementById('npv'), () => { window.frames.pvn.location = ${JSON.stringify(dataUrl(thiefPage('pv')))}; });
const pr = document.createElement('iframe');
pr.id = 'pr';
pr.setAttribute('sandbox', '${sandbox}');
pr.setAttribute('style', '${small}');
pr.srcdoc = 'pr-first';
document.getElementById('thieves').append(pr);
setTimeout(() => { pr.contentWindow.location = ${JSON.stringify(dataUrl(thiefPage('pr')))}; }, 0);
const rm = document.createElement('iframe');
rm.id = 'rm';
rm.setAttribute('sandbox', '${sandbox}');
rm.setAttribute('style', '${small}');
rm.srcdoc = 'rm-first';
document.getElementById('thieves').append(rm);
setTimeout(() => { rm.removeAttribute('srcdoc'); rm.src = ${JSON.stringify(dataUrl(thiefPage('rm')))}; }, 0);
// A page that keeps its frame's srcdoc in step with its own copy, as a
// playground does: it reads back what it wrote, so it loads once.
const sync = document.getElementById('sync');
const syncCode = '<p>sync</p>';
window.syncLoads = 0;
sync.addEventListener('load', () => { syncLoads++; });
setInterval(() => { if (sync.srcdoc !== syncCode) sync.srcdoc = syncCode; }, 100);
window.syncRead = () => sync.srcdoc === syncCode && sync.getAttribute('srcdoc') === syncCode;
function focusThieves() {
  ['na', 'na2', 'nbv', 'nv', 'npv', 'rm', 'pr'].forEach((id, i) => setTimeout(() => document.getElementById(id).focus(), i * 300));
}
on('pn', 'click', () => { window.open('https://example.com/pn-open'); nest.contentWindow.postMessage('nested-open', '*'); });
addEventListener('message', (e) => { if (e.data === 'nested-go') window.open('https://example.com/parent-go'); });
// Once the nested frame has loaded, the page fakes its load event and
// posts it a port of its own: the bridge's port stays.
addEventListener('load', () => setTimeout(() => {
  nest.dispatchEvent(new Event('load'));
  nest.contentWindow.postMessage({ type: 'od:nested-port' }, '*', [new MessageChannel().port2]);
}, 50));
on('plain', 'click', () => window.open('https://example.com/plain-click'));
on('late', 'click', () => setTimeout(() => window.open('https://example.com/to-late'), 0));
// A web component's open shadow root: the click reaches the window with
// the host as its target, and its handlers run with no window.event.
document.getElementById('shadow').attachShadow({ mode: 'open' }).innerHTML =
  '<a id="sh" href="https://example.com/sh-link" target="_blank">SH: a link in a shadow root</a> ' +
  '<button id="so" onclick="window.open(\\'https://example.com/so-open\\')">SO: a shadow button opens</button>';
on('kb', 'keyup', (e) => { if (e.key === 'Enter') window.open('https://example.com/kb-keyup'); });
on('cb', 'click', () => { window.open('about:blank'); window.open('https://example.com/cb-open'); });
on('ce', 'click', () => { window.open(''); window.open('https://example.com/ce-open'); });
on('wincancel', 'keyup', (e) => { if (e.key === 'Enter') window.open('https://example.com/g-keyup'); });
on('dz', 'dragover', (e) => e.preventDefault());
on('tc', 'touchend', (e) => e.preventDefault());
on('tf', 'touchend', (e) => { e.preventDefault(); Object.defineProperty(e, 'defaultPrevented', { value: false }); });
on('fk', 'touchstart', (e) => { e.preventDefault(); window.dispatchEvent(new Event('touchstart')); }, { passive: false });
on('ts', 'touchstart', (e) => e.preventDefault(), { passive: false });
// About 3 s of 2 ms tasks, queued ahead of anything the bridge sets on
// the same event: the user's input runs between them.
window.floodLeft = 0;
function flood() {
  for (let i = 0; i < 1500; i++) {
    floodLeft++;
    setTimeout(() => { const t = performance.now(); while (performance.now() - t < 2); floodLeft--; });
  }
}
on('fl', 'touchstart', (e) => { e.preventDefault(); flood(); }, { passive: false });
on('fm', 'pointerdown', flood);
on('fx', 'keydown', (e) => { if (e.key === 'Enter') { flood(); alert('saved'); } });
on('mt', 'touchend', () => window.open('https://example.com/mt-open'));
on('l1c', 'click', () => window.open('https://example.com/l1-open'));
on('l2b', 'click', () => window.open('https://example.com/l2-open'));
on('l3', 'click', (e) => { if (e.target.id === 'l3') window.open('https://example.com/l3-label'); });
on('l3c', 'click', () => window.open('https://example.com/l3-open'));
on('ax', 'auxclick', () => window.open('https://example.com/ax-aux'));
on('pd', 'pointerdown', (e) => e.preventDefault());
on('pd', 'click', () => window.open('https://example.com/pd-click'));
on('pd', 'auxclick', () => window.open('https://example.com/pd-aux'));
on('sw', 'touchmove', (e) => e.preventDefault(), { passive: false });
on('gone', 'pointerdown', (e) => e.target.remove());
on('dlgc', 'click', () => { if (confirm('open?')) window.open('https://example.com/d1-open'); });
on('dlga', 'click', () => { alert('opening'); window.open('https://example.com/d2-open'); });
on('dlgp', 'click', () => { if (prompt('name?') !== null) window.open('https://example.com/d3-open'); });
// About 1.6 s of short tasks queued before the bridge's settle (element
// handlers run first): input runs between them.
on('q2', 'click', () => { for (let i = 0; i < 800; i++) setTimeout(() => { const t = performance.now(); while (performance.now() - t < 2); }); });
on('ce2', 'click', () => confirm('sure?'));
on('dk', 'keydown', (e) => { if (e.key === 'Enter') alert('saved'); });
on('stray', 'keyup', () => window.open('https://example.com/stray'));
on('kb2', 'keyup', (e) => { if (e.key === 'Enter') { window.open('about:blank'); window.open('https://example.com/kb2-open'); } });
// Window listeners run after the bridge's own.
window.addEventListener('click', (e) => {
  if (e.target.id === 'nw') { setTimeout(() => window.open('https://example.com/nw-timer')); window.open('about:blank'); }
  if (e.target.id === 'openfirst') { window.open('https://example.com/of-open'); e.preventDefault(); }
  if (e.target.id === 'wincancel') e.preventDefault();
  if (e.target.id === 'ce2' || e.target.id === 'q2') e.preventDefault();
  if (e.target.id === 'cc') { confirm('leave?'); e.preventDefault(); }
  if (e.target.id === 'blankfirst') { e.preventDefault(); window.open('about:blank'); window.open('https://example.com/bf-open'); }
});
</script></body></html>`;

const hostHtml = `<!doctype html><html><body style="margin:0">
<iframe id="f" sandbox="${sandbox}" src="http://bridge.test/frame.html" style="width:800px;height:500px;border:0"></iframe>
<button id="away">host</button>
<script>
window.opened = [];
addEventListener('message', (e) => { if (e.data && e.data.type === 'od:open-link' && e.data.key === 'K') opened.push(e.data.href.replace('https://example.com/', '')); });
</script></body></html>`;

// Each case and the one tab it asks for.
const allCases = [
  ['C0', ['plain-click'], (f) => f.locator('#plain').click()],
  // Inside a shadow root (locators pierce it): its _blank link (SH), its
  // button's onclick window.open by click (SO) and by Enter (SK).
  ['SH', ['sh-link'], (f) => f.locator('#sh').click()],
  ['SO', ['so-open'], (f) => f.locator('#so').click()],
  ['SK', ['so-open'], (f, page) => enter(f, page, '#so')],
  // The click's dispatch is over by the page's timer: no tab.
  ['TO', [], (f) => f.locator('#late').click()],
  ['T1', ['plain-click'], (f) => f.locator('#plain').tap()],
  ['K1', ['kb-keyup'], (f, page) => enter(f, page, '#kb')],
  ['N1', ['cb-open'], (f) => f.locator('#cb').click()],
  ['N2', ['ce-open'], (f) => f.locator('#ce').click()],
  ['N3', ['kb2-open'], (f, page) => enter(f, page, '#kb2')],
  // A page timer that runs inside the native window.open (WebKit) is in
  // no event: the link the click held opens, not the timer's address.
  ['NW', ['nw-link'], (f) => f.locator('#nw').click()],
  ['R1', ['of-open'], (f) => f.locator('#openfirst').click()],
  ['R2', ['bf-open'], (f) => f.locator('#blankfirst').click()],
  // A window listener after the bridge's cancels the link: Enter's press
  // is still the keyup's.
  ['G', ['g-keyup'], (f, page) => enter(f, page, '#wincancel')],
  // A click is a pointer's last event: its press does not come back.
  ['G2', [], async (f, page) => { await f.locator('#wincancel').click(); await sleep(100); await strayKeyup(f, page); }],
  // A press that ends with no click (WebKit's drag, an element gone on
  // pointerdown) does not leave the frame armed for a stray keyup.
  ['S3', [], async (f, page) => { await f.locator('#dr').dragTo(f.locator('#dz')); await sleep(100); await strayKeyup(f, page); }],
  // A touch whose touchstart, touchmove or touchend the page cancels gets
  // no click either (nor a pointercancel). Playwright has no swipe: SW
  // sends CDP touch events, so it runs in Chromium only.
  ['TP', [], async (f, page) => { await f.locator('#tc').tap(); await sleep(500); await strayKeyup(f, page); }],
  ['FK', [], async (f, page) => { await f.locator('#fk').tap(); await sleep(500); await strayKeyup(f, page); }],
  ['TF', [], async (f, page) => { await f.locator('#tf').tap(); await sleep(500); await strayKeyup(f, page); }],
  ['TS', [], async (f, page) => { await f.locator('#ts').tap(); await sleep(500); await strayKeyup(f, page); }],
  ['SW', [], async (f, page, cdp) => { await f.locator('#sw').scrollIntoViewIfNeeded(); await swipe(cdp, await f.locator('#sw').boundingBox()); await sleep(500); await strayKeyup(f, page); }, ['chromium']],
  // A page that floods timers holds back any timer the bridge would end
  // the press with; a stray keyup in the meantime opens nothing, after a
  // cancelled touch (FL), a click (FM) or a dialog in keydown (FX).
  ['FL', [], async (f, page) => { await f.locator('#fl').tap(); await strayKeyup(f, page); await drained(f, page); }],
  ['FM', [], async (f, page) => { await f.locator('#fm').click(); await strayKeyup(f, page); await drained(f, page); }],
  ['FX', [], async (f, page) => { await enter(f, page, '#fx'); await strayKeyup(f, page); await drained(f, page); }],
  // Fingers, one press: a finger that comes down while another is on the
  // screen arms nothing (M2: the first touchend opened, a third finger
  // down before the second is lifted opens no second tab), and a touch of
  // two fingers gets no click, so nothing is left open after its touchend
  // (MS); a touch the browser cancels ends with its pointercancel (TX).
  // Playwright has no multi-touch: CDP, Chromium only.
  ['M2', ['mt-open'], async (f, page, cdp) => { await touches(cdp, f, '#mt', [['start', 0], ['start', 1], ['end', 0], ['start', 2], ['end', 1], ['end', 2]]); }, ['chromium']],
  ['MS', [], async (f, page, cdp) => { await touches(cdp, f, '#plain', [['start', 0], ['start', 1], ['end', 0], ['end', 1]]); await sleep(300); await strayKeyup(f, page); }, ['chromium']],
  ['TX', [], async (f, page, cdp) => { await touches(cdp, f, '#plain', [['start', 0], ['cancel']]); await sleep(300); await strayKeyup(f, page); }, ['chromium']],
  // The events one input brings straight after the end of its press
  // still spend it: Space's click after its keyup (SP), a middle click's
  // auxclick after its mouseup (AX), the click or auxclick of a press whose
  // pointerdown the page cancelled, with no mouseup (PD, PDM), a tap's
  // click after its touchend, with no mouseup either (TD; WebKit sends
  // that tap no click at all).
  // A click or tap on a label clicks its control after the label's own
  // click: the control's handler opens one tab, for a label around the
  // control (L1) or one that names it (L2). Still one press, one tab: the
  // label's own handler opens, the control's then opens none (L3).
  ['L1', ['l1-open'], (f) => f.locator('#l1').click({ position: { x: 5, y: 5 } })],
  ['L1T', ['l1-open'], (f) => f.locator('#l1').tap({ position: { x: 5, y: 5 } })],
  ['L2', ['l2-open'], (f) => f.locator('#l2').click({ position: { x: 5, y: 5 } })],
  ['L2T', ['l2-open'], (f) => f.locator('#l2').tap({ position: { x: 5, y: 5 } })],
  ['L3', ['l3-label'], (f) => f.locator('#l3').click({ position: { x: 5, y: 5 } })],
  ['SP', ['plain-click'], async (f, page) => { await f.locator('#plain').focus(); await page.keyboard.press(' '); }],
  ['AX', ['ax-aux'], (f) => f.locator('#ax').click({ button: 'middle' })],
  ['PD', ['pd-click'], (f) => f.locator('#pd').click()],
  ['PDM', ['pd-aux'], (f) => f.locator('#pd').click({ button: 'middle' })],
  ['TD', ['pd-click'], (f) => f.locator('#pd').tap(), ['chromium']],
  // A touch that gets no click ends with its touchend: a drag on
  // touch-action: none (DR), a second finger on the host, outside this
  // frame's count of fingers (PI).
  ['DR', [], async (f, page, cdp) => { await f.locator('#dr2').scrollIntoViewIfNeeded(); await swipe(cdp, await f.locator('#dr2').boundingBox()); await sleep(300); await strayKeyup(f, page); }, ['chromium']],
  ['PI', [], async (f, page, cdp) => {
    await f.locator('#plain').scrollIntoViewIfNeeded();
    const a = await f.locator('#plain').boundingBox();
    const b = await page.locator('#away').boundingBox();
    const inFrame = { x: a.x + 10, y: a.y + a.height / 2, id: 0 };
    const onHost = { x: b.x + 5, y: b.y + b.height / 2, id: 1 };
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [inFrame] });
    await sleep(30);
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [inFrame, onHost] });
    await sleep(30);
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [onHost] });
    await sleep(30);
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [inFrame] });
    await sleep(300);
    await strayKeyup(f, page);
  }, ['chromium']],
  ['P1', [], async (f, page) => { await f.locator('#gone').click(); await sleep(100); await strayKeyup(f, page); }],
  // The dialog's blur does not take the press from the open after it.
  ['D1', ['d1-open'], (f) => f.locator('#dlgc').click()],
  ['D2', ['d2-open'], (f) => f.locator('#dlga').click()],
  ['D3', ['d3-open'], (f) => f.locator('#dlgp').click()],
  // A dialog that took focus ends the press once it returns: the key's
  // keyup fell on the dialog, so a stray keyup after it opens nothing,
  // whether the dialog ran in keydown (X1) or in a cancelled link's click
  // (X2, X3: no press given back).
  ['X1', [], async (f, page) => { await enter(f, page, '#dk'); await sleep(100); await strayKeyup(f, page); }],
  ['X2', [], async (f, page) => { await enter(f, page, '#cc'); await sleep(100); await strayKeyup(f, page); }],
  ['X3', [], async (f, page) => { await enter(f, page, '#ce2'); await sleep(100); await strayKeyup(f, page); }],
  // Enter held on a cancelled link, a click on the host, Enter let go
  // there, then a new press in the frame, all before the link settles: the
  // link gives no press back over the newer one. Low-level mouse clicks,
  // as a locator's waits for the page and so comes after settle.
  ['Q2', [], async (f, page) => {
    // Focus first: it scrolls the frame, which moves #other.
    await f.locator('#q2').focus();
    const away = await page.locator('#away').boundingBox();
    const other = await f.locator('#other').boundingBox();
    await page.keyboard.down('Enter');
    await page.mouse.click(away.x + 5, away.y + 5);
    await page.keyboard.up('Enter');
    await page.mouse.click(other.x + 5, other.y + 5);
    await sleep(2500);
    await strayKeyup(f, page);
  }],
  // A link in the design's own srcdoc frame (QA-065): the same rules. One
  // activation opens one tab across the frames, so each nested case starts
  // with a press in the design frame, as a user's new activation.
  ['NL', ['nl-link'], async (f) => { await fresh(f); await f.frameLocator('#nest').locator('#nl').click(); }],
  // A second click within that activation: the tab is spent.
  ['NL2', [], (f) => f.frameLocator('#nest').locator('#nl').click()],
  ['NC', [], async (f) => { await fresh(f); await f.frameLocator('#nest').locator('#nc').click(); }],
  ['NK', ['nk-keyup'], async (f, page) => { await fresh(f); await enter(f.frameLocator('#nest'), page, '#nk'); }],
  // Enter held past the press's 5 s: the activation it was on is gone.
  ['NE', [], async (f, page) => { await fresh(f); await enter(f.frameLocator('#nest'), page, '#nk', 5500); }],
  // One press, two frames: the nested link's click has the design frame
  // open too (NB), the design frame's click has the nested one open (PN).
  ['NB', ['nb-link'], async (f) => { await fresh(f); await f.frameLocator('#nest').locator('#nb').click(); }],
  ['PN', ['pn-open'], (f) => f.locator('#pn').click()],
  // The design frame's own press opened a tab: a nested link clicked on
  // the same activation opens none.
  ['PS', ['plain-click'], async (f) => { await f.locator('#plain').click(); await f.frameLocator('#nest').locator('#nl').click(); }],
  // No press of its own: the nested frame has focus, then opens on a
  // message. Forged messages from it count for nothing.
  ['NG', [], async (f, page) => {
    await fresh(f);
    await f.frameLocator('#nest').locator('#nidle').click();
    await sleep(100);
    await page.frame({ url: /frame\.html$/ }).evaluate(() => document.getElementById('nest').contentWindow.postMessage('nested-open', '*'));
  }],
  ['NF', [], async (f) => { await fresh(f); await f.frameLocator('#nest').locator('#nf').click(); }],
  // The same, in a frame the bridge has no copy in.
  ['NT', [], async (f, page) => {
    await f.frameLocator('#nest2').locator('#nidle').click();
    await sleep(100);
    await page.frame({ url: /frame\.html$/ }).evaluate(() => document.getElementById('nest2').contentWindow.postMessage('nested-open', '*'));
  }],
  // Picking an element for a comment opens nothing, nested or not.
  ['NS', [], async (f, page) => {
    await fresh(f);
    await selectMode(page, true);
    await f.frameLocator('#nest').locator('#nl').click();
    await sleep(300);
    await selectMode(page, false);
  }],
  // A click on plain text in each thief's frame: a fresh activation and
  // focus there, so only a port that never reached it keeps it at 0.
  ...[['na', []], ['na2', []], ['nbv', []], ['nv', []], ['npv', []], ['rm', []], ['pr', ['stolen-pr']]].map(([id, want]) => [`T-${id}`, want, async (f) => {
    await fresh(f);
    await f.frameLocator(`#${id}`).locator('#t').click();
    await sleep(600);
  }]),
  // Focus alone, no press: the design page focuses each thief's frame on
  // a timer, once the activation has run out (Playwright's evaluate is a
  // user gesture itself).
  ['FO', [], async (f, page) => {
    await page.frame({ url: /frame\.html$/ }).evaluate(() => setTimeout(focusThieves, 6500));
    await sleep(6500 + 7 * 300 + 300);
  }],
];

const cases = picked.length ? allCases.filter(([id]) => picked.includes(id)) : allCases;

// A press in the design frame: a new user activation.
async function fresh(f) {
  await f.locator('#idle').click();
}

async function selectMode(page, enabled) {
  await page.evaluate((on) => document.getElementById('f').contentWindow.postMessage({ type: 'od:select-mode', enabled: on }, '*'), enabled);
}

// A trusted keyup with no keydown before it, in the frame.
async function strayKeyup(frame, page) {
  await frame.locator('#stray').focus();
  await page.keyboard.up('x');
}

// The flood a case started has run out, so the next case starts clean.
async function drained(f, page) {
  const frame = page.frame({ url: /frame\.html$/ });
  await frame.waitForFunction(() => window.floodLeft === 0, null, { timeout: 20000 });
}

// Touch points on sel through CDP (Chromium): each step puts finger i
// down or lifts it; 'cancel' cancels the whole touch.
async function touches(cdp, f, sel, steps) {
  await f.locator(sel).scrollIntoViewIfNeeded();
  const box = await f.locator(sel).boundingBox();
  const at = (i) => ({ x: box.x + 20 + i * 100, y: box.y + box.height / 2, id: i });
  const down = new Set();
  for (const [what, i] of steps) {
    if (what === 'cancel') {
      await cdp.send('Input.dispatchTouchEvent', { type: 'touchCancel', touchPoints: [] });
      down.clear();
    } else {
      // A touchStart puts down the points it adds; a touchEnd lifts the
      // points it names.
      if (what === 'start') down.add(i);
      else down.delete(i);
      const points = what === 'start' ? [...down].map(at) : [at(i)];
      await cdp.send('Input.dispatchTouchEvent', { type: what === 'start' ? 'touchStart' : 'touchEnd', touchPoints: points });
    }
    await sleep(30);
  }
}

// A horizontal touch swipe across box, through CDP (Chromium).
async function swipe(cdp, box) {
  const y = box.y + box.height / 2;
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: box.x + 20, y }] });
  for (let i = 1; i <= 10; i++) {
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: box.x + 20 + i * 30, y }] });
    await sleep(16);
  }
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
}

async function enter(frame, page, sel, hold = 80) {
  await frame.locator(sel).focus();
  await page.keyboard.down('Enter');
  await sleep(hold);
  await page.keyboard.up('Enter');
}

async function runEngine(name) {
  const browser = await { chromium, webkit }[name].launch(name === 'chromium' ? { args: ['--block-new-web-contents'] } : {});
  try {
    const context = await browser.newContext({ hasTouch: true });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.hostname !== 'bridge.test') return route.abort();
      const body = { '/frame.html': frameHtml, '/nested.html': nestedHtml }[url.pathname] || hostHtml;
      return route.fulfill({ contentType: 'text/html', body });
    });
    const page = await context.newPage();
    page.on('dialog', (d) => d.accept());
    context.on('page', (p) => { if (p !== page) p.close().catch(() => {}); });
    await page.goto('http://bridge.test/host.html');
    const frame = page.frameLocator('#f');
    await frame.locator('#idle').waitFor();
    await frame.frameLocator('#nest').locator('#nidle').waitFor();
    await frame.frameLocator('#nest2').locator('#nidle').waitFor();
    await sleep(300);
    // Nothing opened while the frames loaded (a stolen port's first use).
    const atLoad = await page.evaluate(() => window.opened.slice());
    const cdp = name === 'chromium' ? await context.newCDPSession(page) : null;
    const got = {};
    for (const [id, , act, only] of cases) {
      if (only && !only.includes(name)) continue;
      try {
        await page.evaluate(() => { window.opened.length = 0; });
        await act(frame, page, cdp);
        await sleep(300);
        got[id] = await page.evaluate(() => window.opened.slice());
        await page.bringToFront();
      } catch (e) {
        e.message = `${name} ${id}: ${e.message}`;
        throw e;
      }
    }
    got.atLoad = atLoad;
    got.frameName = await page.frame({ url: /frame\.html$/ }).evaluate(() => window.frames.out === document.getElementById('nout').contentWindow && document.getElementById('nout').name === 'out');
    got.syncLoads = await page.frame({ url: /frame\.html$/ }).evaluate(() => [syncLoads, syncRead()]);
    got.nestedMode = await frame.frameLocator('#nest').locator('#nmode').textContent();
    return got;
  } finally {
    await browser.close();
  }
}

// QA-110: web fonts the preview CSP blocks reach the host as
// od:fonts-blocked, in both engines (WebKit is the macOS app's WKWebView).
// The frame gets the preview's CSP (od-preview `RAW_CSP`): a font
// service's stylesheet by <link> and by @import, and a font file, are
// reported; a CDN stylesheet, script and image, also blocked, are not
// fonts.
const PREVIEW_CSP = "sandbox allow-scripts allow-forms allow-popups allow-modals; default-src 'self' data: blob:; img-src 'self' data: blob:; media-src 'self' data: blob:; font-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline' 'unsafe-eval'; connect-src 'none'; form-action 'none'; object-src 'none'; base-uri 'self'";
const FONT_URLS = [
  'https://fonts.googleapis.com/css2?family=Instrument+Serif',
  'https://fonts.bunny.net/css?family=lato',
  'https://cdn.example.com/brand.woff2',
  'https://rsms.me/inter/inter.css',
  'https://cdn.jsdelivr.net/npm/@fontsource/inter/index.css',
];
const fontsFrame = (withFonts) => `<!doctype html><html><head><script data-od-key="K">${bridge}</script>
${withFonts ? `<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="stylesheet" href="${FONT_URLS[0]}">
<link rel="stylesheet" href="${FONT_URLS[3]}">
<link rel="stylesheet" href="${FONT_URLS[4]}">
<style>@import url('${FONT_URLS[1]}');
@font-face { font-family: Brand; src: url(${FONT_URLS[2]}) format('woff2'); }
h1 { font-family: Brand, serif; }</style>` : '<style>h1 { font-family: Georgia, serif; }</style>'}
<link rel="stylesheet" href="https://cdn.example.com/grid.css">
<script src="https://cdn.example.com/lib.js"></script></head>
<body><h1 id="h">Tea</h1><img src="https://images.example.com/a.png" alt=""></body></html>`;
const fontsHost = (frame) => `<!doctype html><html><body>
<script>window.blocked = []; addEventListener('message', (e) => { if (e.data && e.data.type === 'od:fonts-blocked') blocked.push(e.data.urls); });</script>
<iframe id="f" sandbox="${sandbox}" src="http://fonts.test/${frame}"></iframe></body></html>`;

async function runFonts(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const context = await browser.newContext();
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.hostname !== 'fonts.test') return route.abort();
      if (url.pathname.startsWith('/host-')) return route.fulfill({ contentType: 'text/html', body: fontsHost(url.pathname.slice(6)) });
      return route.fulfill({ contentType: 'text/html', headers: { 'content-security-policy': PREVIEW_CSP }, body: fontsFrame(url.pathname === '/with.html') });
    });
    const page = await context.newPage();
    const got = {};
    for (const frame of ['with.html', 'without.html']) {
      await page.goto(`http://fonts.test/host-${frame}`);
      await page.frameLocator('#f').locator('#h').waitFor();
      if (frame === 'with.html') {
        await page.waitForFunction((n) => (blocked.at(-1) || []).length >= n, FONT_URLS.length, { timeout: 10000 }).catch(() => {});
      } else {
        await page.frameLocator('#f').locator('#h').evaluate(() => document.fonts.ready);
        await sleep(500);
      }
      got[frame] = await page.evaluate(() => (window.blocked.at(-1) || []).slice().sort());
    }
    return got;
  } finally {
    await browser.close();
  }
}

// A deck whose first slide animates its content with inline styles every
// frame (GSAP and the like), slides side by side in a strip moved by its
// own inline style. The frame counts every getBoundingClientRect: reading
// where the deck is measures each slide (#389).
const idleDeck = `<!doctype html><html><head><script data-od-key="K">${bridge}</script>
<style>html,body{margin:0;overflow:hidden}#deck{display:flex;width:300vw;height:100vh}.slide{width:100vw;height:100vh;flex:none}</style></head>
<body><div id="deck"><section class="slide"><h1 id="spin">One</h1></section><section class="slide"><h1>Two</h1></section><section class="slide"><h1>Three</h1></section></div>
<script>
window.__rects = 0;
const real = Element.prototype.getBoundingClientRect;
Element.prototype.getBoundingClientRect = function () { window.__rects++; return real.call(this); };
let turn = 0;
setInterval(() => { document.getElementById('spin').style.transform = 'rotate(' + (turn++ % 360) + 'deg)'; }, 16);
let hidden = false;
Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => (hidden ? 'hidden' : 'visible') });
window.__hide = (h) => { hidden = h; document.dispatchEvent(new Event('visibilitychange')); return true; };
window.__go = (i) => { document.getElementById('deck').style.transform = 'translateX(' + (-100 * i) + 'vw)'; return true; };
</script></body></html>`;

async function runDeckIdle(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const context = await browser.newContext({ viewport: { width: 800, height: 450 } });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.hostname !== 'deck.test') return route.abort();
      if (url.pathname === '/deck.html') return route.fulfill({ contentType: 'text/html', body: idleDeck });
      return route.fulfill({ contentType: 'text/html', body: `<!doctype html><body style="margin:0"><iframe id="f" sandbox="allow-scripts" style="border:0;width:800px;height:450px" src="http://deck.test/deck.html"></iframe>
<script>window.msgs = []; addEventListener('message', (e) => { if (e.data && e.data.type) window.msgs.push(e.data); });</script></body>` });
    });
    const page = await context.newPage();
    await page.goto('http://deck.test/host.html');
    const states = () => page.evaluate(() => window.msgs.filter((m) => m.type === 'od:slide-state').map((m) => m.active));
    await page.waitForFunction(() => window.msgs.some((m) => m.type === 'od:deck-ready'), null, { timeout: 10000 });
    const frame = page.frames().find((f) => f.url().endsWith('/deck.html'));
    const got = {};
    // Let the first report settle, then watch the animation alone.
    await page.waitForFunction(() => window.msgs.some((m) => m.type === 'od:slide-state'), null, { timeout: 10000 });
    await sleep(300);
    await frame.evaluate(() => { window.__rects = 0; return true; });
    await sleep(1000);
    got.rectsWhileAnimating = await frame.evaluate(() => window.__rects);
    // The strip moved by its own style still counts as a slide change.
    const before = (await states()).length;
    await frame.evaluate(() => window.__go(1));
    await page.waitForFunction((n) => window.msgs.filter((m) => m.type === 'od:slide-state').length > n, before, { timeout: 5000 }).catch(() => {});
    got.moved = (await states()).slice(before);
    // Hidden: a move is not read, nor posted, until the window shows.
    await frame.evaluate(() => window.__hide(true));
    const hiddenAt = (await states()).length;
    await frame.evaluate(() => { window.__rects = 0; return window.__go(2); });
    await sleep(700);
    got.whileHidden = { states: (await states()).slice(hiddenAt), rects: await frame.evaluate(() => window.__rects) };
    await frame.evaluate(() => window.__hide(false));
    await page.waitForFunction((n) => window.msgs.filter((m) => m.type === 'od:slide-state').length > n, hiddenAt, { timeout: 5000 }).catch(() => {});
    got.shownAgain = (await states()).slice(hiddenAt);
    return got;
  } finally {
    await browser.close();
  }
}

// The accessibility check through the bridge (#527), as the app's panel
// runs it without Chrome: a page with one fault per rule (controls at the
// browser's size are no small targets) and a deck whose
// findings name their slide. The frame is sandboxed and keyed as in the app;
// a page script that defines its own `odA11yCheck` changes nothing.
const a11yPage = `<!doctype html><html><head><script data-od-key="K">${bridge}</script>
<style>body{margin:0;font:16px sans-serif;background:#fff;color:#111}
:root{--faint:oklch(0.8 0.01 90)}</style></head>
<body><p id="grey" style="color:#999">Grey text</p><p style="color:#595959">Dark grey</p>
<p style="color:var(--faint)">Faint token</p>
<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" width="40" height="40">
<button style="width:40px;height:40px"><svg width="16" height="16" aria-hidden="true"></svg></button>
<input type="text" style="width:200px;height:30px">
<h1>Title</h1><h3>Skipped</h3>
<p><button aria-label="Close" style="width:16px;height:16px;padding:0;border:0;margin:0;vertical-align:top"></button><button style="width:40px;height:40px;margin:0;vertical-align:top">Save</button></p>
<p><input aria-label="Name"><button>Go</button><select aria-label="Size"><option>S</option></select><input type="checkbox" aria-label="Agree"></p>
<script>window.odA11yCheck = () => ({ findings: [{ id: 'forged' }] });</script></body></html>`;
const a11yDeck = `<!doctype html><html lang="en"><head><script data-od-key="K">${bridge}</script>
<style>html,body{margin:0;overflow:hidden}#deck{display:flex;width:300vw;height:100vh}.slide{width:100vw;height:100vh;flex:none;background:#222;color:#fff}</style></head>
<body><div id="deck"><section class="slide"><h1>One</h1></section><section class="slide"><h1>Two</h1><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" width="40" height="40"></section><section class="slide"><h1>Three</h1></section></div></body></html>`;

async function runA11y(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const context = await browser.newContext({ viewport: { width: 800, height: 450 } });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.hostname !== 'a11y.test') return route.abort();
      if (url.pathname === '/page.html') return route.fulfill({ contentType: 'text/html', body: a11yPage });
      if (url.pathname === '/deck.html') return route.fulfill({ contentType: 'text/html', body: a11yDeck });
      return route.fulfill({ contentType: 'text/html', body: `<!doctype html><body style="margin:0"><iframe id="f" sandbox="allow-scripts" style="border:0;width:800px;height:450px" src="http://a11y.test${url.searchParams.get('p')}"></iframe>
<script>window.msgs = []; addEventListener('message', (e) => { if (e.data && e.data.type) window.msgs.push(e.data); });
window.check = (id) => document.getElementById('f').contentWindow.postMessage({ type: 'od:a11y-check', requestId: id }, '*');</script></body>` });
    });
    const page = await context.newPage();
    const got = {};
    for (const p of ['/page.html', '/deck.html']) {
      await page.goto(`http://a11y.test/host.html?p=${p}`);
      await page.waitForFunction(() => window.msgs.some((m) => m.type === 'od:ready'), null, { timeout: 10000 });
      if (p === '/deck.html') await page.waitForFunction(() => window.msgs.some((m) => m.type === 'od:deck-ready'), null, { timeout: 10000 });
      await page.evaluate(() => window.check('r1'));
      const res = await page.waitForFunction(() => window.msgs.find((m) => m.type === 'od:a11y-result'), null, { timeout: 10000 }).then((h) => h.jsonValue());
      got[p] = {
        key: res.key,
        requestId: res.requestId,
        error: res.error,
        found: res.findings.map((f) => [f.id, f.slide, f.measure || null, !!f.selector]),
        // The bridge's own source is the page's first script: no snippet shows it.
        codeInSnippet: res.findings.some((f) => /odA11yCheck|use strict/.test(f.snippet || '')),
      };
    }
    return got;
  } finally {
    await browser.close();
  }
}

const results = {};
try {
  // The press table alone, in node, before the browsers.
  const press = runPressTests(bridge);
  console.log(`[e2e:bridge] press table: ${press.rows} rows, ${press.sequences} random sequences, ${press.tabs} tabs`);
  assert.ok(engines.length > 0, 'no engine to run');
  for (const name of engines) {
    assert.ok(name === 'chromium' || name === 'webkit', `unknown engine ${name}`);
    results[name] = await runEngine(name);
    results[name].fonts = await runFonts(name);
    results[name].deckIdle = await runDeckIdle(name);
    results[name].a11y = await runA11y(name);
  }
  for (const name of engines) {
    const wrong = cases.filter(([id, want, , only]) => (!only || only.includes(name)) && JSON.stringify(results[name][id]) !== JSON.stringify(want));
    if (wrong.length) console.error(`[e2e:bridge] ${name} wrong: ${wrong.map(([id]) => `${id} ${JSON.stringify(results[name][id])}`).join(', ')}`);
    for (const [id, want, , only] of cases) {
      if (!only || only.includes(name)) assert.deepEqual(results[name][id], want, `${name} ${id}`);
    }
    assert.equal(results[name].nestedMode, 'doctype', `${name} nested frame lost its doctype`);
    assert.deepEqual(results[name].atLoad, [], `${name} opened while loading`);
    assert.equal(results[name].frameName, true, `${name} nested frame lost its name`);
    assert.deepEqual(results[name].syncLoads, [1, true], `${name} the page read the bridge's copy back from srcdoc`);
    assert.deepEqual(results[name].fonts, { 'with.html': [...FONT_URLS].sort(), 'without.html': [] }, `${name} blocked web fonts`);
    const idle = results[name].deckIdle;
    assert.equal(idle.rectsWhileAnimating, 0, `${name} a slide's own animation made the bridge measure the deck`);
    assert.deepEqual(idle.moved, [1], `${name} the deck strip moved by its style`);
    assert.deepEqual(idle.whileHidden, { states: [], rects: 0 }, `${name} the bridge read the deck while hidden`);
    assert.deepEqual(idle.shownAgain, [2], `${name} shown again, the move is reported once`);
    const a11y = results[name].a11y;
    assert.deepEqual(a11y['/page.html'], {
      key: 'K',
      requestId: 'r1',
      error: null,
      codeInSnippet: false,
      found: [
        ['html-has-lang', null, null, true],
        ['image-alt', null, null, true],
        ['button-name', null, null, true],
        ['label', null, null, true],
        ['heading-order', null, 'h1 → h3', true],
        ['target-size', null, '16×16 px, needs 24×24', true],
        ['color-contrast', null, '2.85:1, needs 4.5:1', true],
        ['color-contrast', null, a11y['/page.html'].found[7] && a11y['/page.html'].found[7][2], true],
      ],
    }, `${name} accessibility check of a page`);
    assert.match(a11y['/page.html'].found[7][2], /^1\.\d\d:1, needs 4\.5:1$/, `${name} oklch token contrast`);
    assert.equal(a11y['/deck.html'].codeInSnippet, false, `${name} deck snippets`);
    assert.deepEqual(a11y['/deck.html'].found, [['image-alt', 2, null, true]], `${name} a deck's finding names its slide`);
  }
  console.log(`[e2e:bridge] PASS ${JSON.stringify(results)}`);
} catch (e) {
  console.error(`[e2e:bridge] FAIL ${JSON.stringify(results)}`);
  console.error(e);
  process.exit(1);
}
