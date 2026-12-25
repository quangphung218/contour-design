// The preview bridge's gesture lock in Chromium and WebKit, without the
// app: a host page and a frame that loads bridges/od-bridge.js with an
// edit key, counting the od:open-link messages the frame posts. WebKit
// (WKWebView, the macOS app) runs timers inside a native window.open,
// which the app e2e in Chromium does not see. No daemon, about 10 s.
// The press table itself runs first, in node (bridges/press.test.mjs).
// The accessibility check (`od:a11y-check`, #527) and the snapshot
// (#550, #551, #554) run here too, on both; so do Find's outline (#563) and
// the target-size rule against its pairwise reference and its time (#564).
// Usage: node bridge.e2e.mjs [bridge.js]   (OD_BRIDGE_ENGINES=chromium,webkit, OD_BRIDGE_CASES=NL,NB)
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { crc32, deflateSync } from 'node:zlib';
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

// Decks that show one slide at a time, moved by the keys they hear (#694):
// the arrows alone; every key, but none for 900 ms after a move; the arrows
// 300 ms late and round from the last slide to the first; the arrows, one
// slide 400 ms late. `counts` scrolls smoothly to a number of its own, which
// a scroll by the bridge does not change (#708). Each command is
// answered with its slide, and the deck is still there a second later.
const keyDecks = {
  arrows: "if (e.key === 'ArrowRight') show(at + 1); if (e.key === 'ArrowLeft') show(at - 1);",
  busy: `e.preventDefault(); if (window.busy) return;
    const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: 9 }[e.key];
    if (to === undefined) return; window.busy = true; setTimeout(() => { window.busy = false; }, 900); show(to);`,
  late: `const by = { ArrowRight: 1, ArrowLeft: 9 }[e.key];
    if (by) setTimeout(() => show((at + by) % 10), 300);`,
  uneven: `const by = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (by) setTimeout(() => show(at + by), at === 8 ? 400 : 0);`,
  counts: `if (e.key === 'ArrowRight') at = Math.min(9, at + 1);
    else if (e.key === 'ArrowLeft') at = Math.max(0, at - 1);
    else return;
    all[at].scrollIntoView({ behavior: 'smooth', block: 'center' });`,
};
const keyMoves = [['last', 9], ['first', 0], ['next', 1], ['last', 9], ['prev', 8], ['prev', 7]];

async function runDeckKeys(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const got = {};
    await Promise.all(Object.entries(keyDecks).map(async ([deck, keys]) => {
      const html = `<!doctype html><html><head><script data-od-key="K">${bridge}</script>
<style>body{margin:0}${deck === 'counts' ? '.slide{height:90vh;margin-bottom:32px}' : '.slide{display:none;height:100vh}.slide.active{display:block}'}</style></head>
<body>${'<section class="slide">s</section>'.repeat(10)}<script>
const all = [...document.querySelectorAll('.slide')];
let at = 0;
const show = (i) => { at = Math.max(0, Math.min(9, i)); all.forEach((s, k) => s.classList.toggle('active', k === at)); };
${deck === 'counts' ? '' : 'show(0);'}
document.addEventListener('keydown', (e) => { ${keys} });
</script></body></html>`;
      const page = await browser.newPage({ viewport: { width: 800, height: 450 } });
      await page.route('**/*', (route) => route.fulfill({ contentType: 'text/html', body: '<!doctype html><body style="margin:0"></body>' }));
      await page.goto('http://keys.test/host.html');
      got[deck] = await page.evaluate(async ([html, moves, deck]) => {
        const frame = document.createElement('iframe');
        const msgs = [];
        addEventListener('message', (e) => { if (e.source === frame.contentWindow) msgs.push(e.data); });
        const wait = (ms) => new Promise((r) => setTimeout(r, ms));
        const said = async (pred) => {
          for (let i = 0; i < 1000; i++) {
            const m = msgs.find(pred);
            if (m) return m;
            await wait(20);
          }
          return {};
        };
        frame.setAttribute('sandbox', 'allow-scripts');
        frame.style.cssText = 'border:0;width:800px;height:450px';
        frame.srcdoc = html;
        document.body.append(frame);
        await said((m) => m.type === 'od:deck-ready');
        const seen = [];
        for (const [i, [action]] of moves.entries()) {
          frame.contentWindow.postMessage({ type: 'od:slide', action, requestId: i + 1 }, '*');
          const { active } = await said((m) => m.type === 'od:slide-state' && m.requestId === i + 1);
          // The next command finds the busy deck still busy.
          if (deck !== 'busy') await wait(1000);
          msgs.length = 0;
          frame.contentWindow.postMessage({ type: 'od:slide-state-request' }, '*');
          seen.push([action, active, (await said((m) => m.type === 'od:slide-state')).active]);
        }
        return seen;
      }, [html, keyMoves, deck]);
    }));
    return got;
  } finally {
    await browser.close();
  }
}

// Whether a page is a deck, told by its size, when the frame has none as it
// loads (#654): 1 px tall (the compare dialog before it is measured) or not
// displayed (its Source tab). A deck is found once the frame has a size; a
// page is not one before nor after. A page looked at in full stays a page
// when the frame narrows to a phone. [frame at load, frame after, count
// that `od:deck-ready` says, null for no deck].
const sizedPages = {
  deck: `<style>body{margin:0}.slide{display:none;width:100vw;height:100vh}.slide.active{display:block}.slide div{height:400px}</style>
<section class="slide active"><div>One</div></section><section class="slide"><div>Two</div></section>`,
  landing: `<style>body{margin:0}header{min-height:100vh}main{height:1200px}.track{display:flex;overflow:hidden}.slide{flex:0 0 100%;height:260px}</style>
<header>Hero</header><div class="track"><div class="slide">A</div><div class="slide">B</div></div><main>Menu</main>`,
  cards: `<style>body{margin:0}.track{display:flex;overflow:hidden;height:100vh}.slide{flex:0 0 300px;height:90vh}</style>
<div class="track"><div class="slide">A</div><div class="slide">B</div></div>`,
};
const FULL = 'width:1280px;height:700px';
const sizeCases = [
  ['deck', 'width:1280px;height:1px', FULL, 2],
  ['landing', 'width:1280px;height:1px', FULL, null],
  ['deck', `${FULL};display:none`, FULL, 2],
  ['landing', `${FULL};display:none`, FULL, null],
  ['cards', FULL, 'width:390px;height:700px', null],
];

async function runDeckSize(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const page = await browser.newPage({ viewport: { width: 1400, height: 800 } });
    await page.route('**/*', (route) => route.fulfill({ contentType: 'text/html', body: '<!doctype html><body style="margin:0"></body>' }));
    await page.goto('http://size.test/host.html');
    const got = [];
    for (const [doc, before, after] of sizeCases) {
      const html = `<!doctype html><html><head><script data-od-key="K">${bridge}</script></head><body>${sizedPages[doc]}</body></html>`;
      got.push(await page.evaluate(async ([html, before, after]) => {
        const wait = (ms) => new Promise((r) => setTimeout(r, ms));
        const frame = document.createElement('iframe');
        const decks = [];
        const heard = (e) => { if (e.source === frame.contentWindow && e.data.type === 'od:deck-ready') decks.push(e.data.count); };
        addEventListener('message', heard);
        frame.setAttribute('sandbox', 'allow-scripts');
        frame.style.cssText = `border:0;${before}`;
        const loaded = new Promise((r) => { frame.onload = r; });
        frame.srcdoc = html;
        document.body.append(frame);
        await loaded;
        await wait(300);
        const atLoad = decks.length;
        frame.style.cssText = `border:0;${after}`;
        for (let i = 0; i < 20 && decks.length === 0; i++) await wait(50);
        removeEventListener('message', heard);
        frame.remove();
        return { atLoad, decks };
      }, [html, before, after]));
    }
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

// #563: Find's outline. The host sends `od:mark` with the match: an
// element that does not hold it is not outlined (the selectors here are
// the ones the source counted before the parser moved an element), one
// that does is; a mark with no text (an accessibility finding) is as
// before. `od:inspect` with the match answers missing the same way.
const markPage = `<!doctype html><html><head><script data-od-key="K">${bridge}</script>
<style>body{margin:0;font:16px sans-serif}</style></head><body><section><h2 class="plan">Pro plan</h2>
<p class="lead"><div>New</div></p>
<div>49 USD per month</div><p>Cancel any time.</p></section>
<table><tbody><tr><td>a</td></tr><div>Moved</div></tbody></table><div>Price 49</div>
<p><a href="#a">One <a href="#b">Two</a> more</a></p></body></html>`;
const SECTION = 'html > body:nth-of-type(1) > section:nth-of-type(1)';
// [selector, text, the element outlined (its own selector) or null]
const markCases = [
  [`${SECTION} > div:nth-of-type(1)`, '49 USD per month', null],
  [`${SECTION} > div:nth-of-type(2)`, '49 USD per month', `${SECTION} > div:nth-of-type(2)`],
  [`${SECTION} > div:nth-of-type(1)`, 'new', `${SECTION} > div:nth-of-type(1)`],
  // A match in a start tag: a class name.
  [`${SECTION} > h2:nth-of-type(1)`, 'class="plan"', `${SECTION} > h2:nth-of-type(1)`],
  ['html > body:nth-of-type(1) > div:nth-of-type(1)', 'Price 49', null],
  ['html > body:nth-of-type(1) > p:nth-of-type(1) > a:nth-of-type(1)', 'more', null],
  ['html > body:nth-of-type(1) > p:nth-of-type(1) > a:nth-of-type(2)', 'Two', 'html > body:nth-of-type(1) > p:nth-of-type(1) > a:nth-of-type(2)'],
  [`${SECTION} > div:nth-of-type(1)`, undefined, `${SECTION} > div:nth-of-type(1)`],
];

async function runMark(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const context = await browser.newContext({ viewport: { width: 800, height: 450 } });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.hostname !== 'mark.test') return route.abort();
      if (url.pathname === '/page.html') return route.fulfill({ contentType: 'text/html', body: markPage });
      return route.fulfill({ contentType: 'text/html', body: `<!doctype html><body style="margin:0"><iframe id="f" sandbox="allow-scripts" style="border:0;width:800px;height:450px" src="http://mark.test/page.html"></iframe>
<script>window.msgs = []; addEventListener('message', (e) => { if (e.data && e.data.type) window.msgs.push(e.data); });
window.send = (m) => document.getElementById('f').contentWindow.postMessage(m, '*');</script></body>` });
    });
    const page = await context.newPage();
    await page.goto('http://mark.test/host.html');
    await page.waitForFunction(() => window.msgs.some((m) => m.type === 'od:ready'), null, { timeout: 10000 });
    const frame = page.frames().find((f) => f.url().endsWith('/page.html'));
    const got = [];
    for (const [selector, text] of markCases) {
      await page.evaluate(([selector, text]) => window.send({ type: 'od:mark', selector, scroll: true, text }), [selector, text]);
      // The page reads its messages in order: the answer to this one says
      // it drew the outline. Read before, that is the outline of the case
      // before this one.
      const since = await page.evaluate(() => window.msgs.length);
      await page.evaluate(([selector, text]) => window.send({ type: 'od:inspect', selector, text }), [selector, text]);
      const res = await page.waitForFunction((since) => window.msgs.slice(since).find((m) => m.type === 'od:inspect-result'), since, { timeout: 5000 }).then((h) => h.jsonValue());
      // What the outline covers: the element whose box it is.
      const outlined = await frame.waitForFunction((cases) => {
        const box = [...document.querySelectorAll('[data-od-bridge-ui]')].find((e) => e.style.zIndex === '2147483646');
        if (!box) return false;
        if (box.style.display === 'none') return { none: true };
        const b = box.getBoundingClientRect();
        const hit = cases.find((sel) => {
          const el = sel && document.querySelector(sel);
          const r = el && el.getBoundingClientRect();
          return r && Math.abs(r.left - b.left) < 1 && Math.abs(r.top - b.top) < 1 && Math.abs(r.width - b.width) < 1 && Math.abs(r.height - b.height) < 1;
        });
        return { none: false, hit: hit || 'another box' };
      }, markCases.map((c) => c[2]).filter(Boolean), { timeout: 5000 }).then((h) => h.jsonValue());
      got.push({ outlined: outlined.none ? null : outlined.hit, missing: !!res.missing });
    }
    return got;
  } finally {
    await browser.close();
  }
}

// #696: a preview is no change. Whatever message comes next reads the page as
// it was, not a colour on its way back in a transition of the page; the
// `style` attribute is the same to the letter, and the element stays where it
// was in the window though its size moves it.
const previewStyle = 'color: rgb(1, 2, 3);  letter-spacing: 0';
const previewPage = `<!doctype html><html><head><script data-od-key="K">${bridge}</script>
<style>html{overflow-anchor:none}body{margin:0;font:20px/1.2 sans-serif}#a{transition:color .3s}
.top{height:300px}.mid{height:900px;display:flex;align-items:center}h2{font-size:20px;margin:0}</style></head><body>
<p id="a" style="${previewStyle}">Words</p><div class="top"></div>
<div class="mid"><h2 id="b">A long heading that takes more lines as it gets larger, so that its box is higher</h2></div></body></html>`;

async function runPreview(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const context = await browser.newContext({ viewport: { width: 800, height: 450 }, reducedMotion: 'reduce' });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.hostname !== 'preview.test') return route.abort();
      if (url.pathname === '/page.html') return route.fulfill({ contentType: 'text/html', body: previewPage });
      return route.fulfill({ contentType: 'text/html', body: `<!doctype html><body style="margin:0"><iframe id="f" sandbox="allow-scripts" style="border:0;width:800px;height:450px" src="http://preview.test/page.html"></iframe>
<script>window.msgs = []; addEventListener('message', (e) => { if (e.data && e.data.type) window.msgs.push(e.data); });
window.send = (m) => document.getElementById('f').contentWindow.postMessage(m, '*');</script></body>` });
    });
    const page = await context.newPage();
    await page.goto('http://preview.test/host.html');
    await page.waitForFunction(() => window.msgs.some((m) => m.type === 'od:ready'), null, { timeout: 10000 });
    const frame = page.frames().find((f) => f.url().endsWith('/page.html'));
    const A = 'html > body:nth-of-type(1) > p:nth-of-type(1)';
    const B = 'html > body:nth-of-type(1) > div:nth-of-type(2) > h2:nth-of-type(1)';
    const send = (m) => page.evaluate((m) => window.send(m), m);
    // Sends `m`; the answer about the element.
    const told = async (m) => {
      const since = await page.evaluate(() => window.msgs.length);
      await send(m);
      return page.waitForFunction((since) => window.msgs.slice(since).find((m) => m.type === 'od:inspect-result'), since, { timeout: 5000 }).then((h) => h.jsonValue());
    };
    const show = async (selector, id, prop, value, want = value) => {
      await send({ type: 'od:preview-set', selector, styles: [{ prop, value }] });
      await frame.waitForFunction(([id, prop, want]) => getComputedStyle(document.getElementById(id)).getPropertyValue(prop) === want, [id, prop, want], { timeout: 5000 });
      // Longer than the transition of the page.
      await new Promise((r) => { setTimeout(r, 350); });
    };
    const attribute = () => frame.evaluate(() => document.getElementById('a').getAttribute('style'));
    const got = {};
    await show(A, 'a', 'color', 'rgb(200, 0, 0)');
    got.read = (await told({ type: 'od:inspect', selector: A })).styles.color;
    got.attribute = await attribute();
    await show(A, 'a', 'color', 'rgb(200, 0, 0)');
    got.before = (await told({ type: 'od:inspect-set', selector: A, prop: 'color', value: 'rgb(0, 200, 0)' })).before.color;
    await send({ type: 'od:inspect-reset', selector: A });
    // In a window scrolled so that the heading is in it.
    const top = () => frame.evaluate(() => [Math.round(document.getElementById('b').getBoundingClientRect().top), Math.round(window.scrollY)]);
    await frame.evaluate(() => window.scrollTo(0, 500));
    const at = await top();
    await show(B, 'b', 'font-size', '64px');
    got.kept = (await top())[0] - at[0];
    await send({ type: 'od:preview-clear' });
    await frame.waitForFunction(() => getComputedStyle(document.getElementById('b')).fontSize === '20px', null, { timeout: 5000 });
    got.back = (await top()).map((n, i) => n - at[i]);
    return got;
  } finally {
    await browser.close();
  }
}

// The colours and the sizes of a page whose style sheets are on their way
// (#696): told after a second as they are, and once more with the last sheet,
// also one that fails. A link that no browser loads delays nothing.
const latePage = (never) => `<!doctype html><html><head><script data-od-key="K">${bridge}</script>
<link rel="stylesheet" href="off.css" disabled>${never}
<link rel="stylesheet" href="good.css"><link rel="stylesheet" href="gone.css"></head><body>
<p id="a">Words</p><img src="slow.png" alt=""></body></html>`;

async function runLateSheets(name) {
  const browser = await { chromium, webkit }[name].launch();
  const got = {};
  try {
    for (const order of [['good', 'gone'], ['gone', 'good'], []]) {
      const context = await browser.newContext({ viewport: { width: 800, height: 450 } });
      const go = {};
      const gate = Object.fromEntries(['good', 'gone', 'slow'].map((k) => [k, new Promise((r) => { go[k] = r; })]));
      if (!order.length) Object.values(go).forEach((f) => f());
      await context.route('**/*', async (route) => {
        const url = new URL(route.request().url());
        if (url.hostname !== 'preview.test') return route.abort();
        const file = url.pathname.match(/^\/(good|gone|slow)\./)?.[1];
        // Not the bridge's own read, with CORS: there is one after the page's.
        if (file) await gate[file];
        if (file === 'good') return route.fulfill({ contentType: 'text/css', headers: { 'access-control-allow-origin': '*' }, body: 'p{color:#0a5a8a}' });
        if (file) return route.fulfill({ status: 404, body: '' });
        if (url.pathname === '/page.html') return route.fulfill({ contentType: 'text/html', body: latePage(order.length ? '' : '<link rel="stylesheet" type="text/less" href="look.less">') });
        return route.fulfill({ contentType: 'text/html', body: `<!doctype html><body style="margin:0"><iframe id="f" sandbox="allow-scripts" style="border:0;width:800px;height:450px" src="http://preview.test/page.html"></iframe>
<script>window.told = []; window.ready = false; addEventListener('message', (e) => { const m = e.data || {}; if (m.type === 'od:ready') window.ready = true; if (m.type === 'od:page-colors') window.told.push(m.colors.some((c) => c.value === '#0a5a8a')); });
window.ask = () => document.getElementById('f').contentWindow.postMessage({ type: 'od:page-colors-request', selector: 'html > body:nth-of-type(1) > p:nth-of-type(1)' }, '*');</script></body>` });
      });
      const page = await context.newPage();
      await page.goto('http://preview.test/host.html', { waitUntil: 'commit' });
      await page.waitForFunction(() => window.ready, null, { timeout: 10000 });
      if (order.length) {
        await page.evaluate(() => window.ask());
        for (const [i, file] of order.entries()) {
          await page.waitForFunction(() => window.told.length === 1, null, { timeout: 5000 });
          if (i) await new Promise((r) => { setTimeout(r, 200); });
          go[file]();
        }
        await page.waitForFunction(() => window.told.length === 2, null, { timeout: 5000 }).catch(() => {});
        got[order.join()] = await page.evaluate(() => window.told);
        go.slow();
      } else {
        const frame = page.frames().find((f) => f.url().endsWith('/page.html'));
        await frame.waitForFunction(() => document.readyState === 'complete', null, { timeout: 5000 });
        // In the page itself: a slow computer makes both late.
        got.loaded = await page.evaluate(() => new Promise((done) => {
          setTimeout(() => done('late'), 800);
          addEventListener('message', (e) => { if (e.data?.type === 'od:page-colors') done('at once'); });
          window.ask();
        }));
      }
      await context.close();
    }
    return got;
  } finally {
    await browser.close();
  }
}

// #564: the target-size rule on a 24 px grid against the pairwise check it
// replaced (`pairwiseSpacedApart`, the rule's code before #564, kept here
// as the reference), on random pages: hundreds of targets laid over and
// next to each other, on cell edges and above the scrolled view (negative
// boxes), links in running text, labelled fields, controls at the
// browser's size, a box over many cells. Then its time on long pages.
const a11ySource = readFileSync(a11yPath, 'utf8');
const pairwiseSpacedApart = `function (t, targets) {
  var MIN_TARGET = 24;
  function distanceTo(x, y, r) {
    var dx = Math.max(r.left - x, 0, x - r.right);
    var dy = Math.max(r.top - y, 0, y - r.bottom);
    return Math.sqrt(dx * dx + dy * dy);
  }
  function small(r) {
    return r.width < MIN_TARGET || r.height < MIN_TARGET;
  }
  var x = t.r.left + t.r.width / 2;
  var y = t.r.top + t.r.height / 2;
  for (var i = 0; i < targets.length; i++) {
    var o = targets[i];
    if (o === t) continue;
    if (distanceTo(x, y, o.r) < MIN_TARGET / 2) return false;
    if (small(o.r)) {
      var dx = o.r.left + o.r.width / 2 - x;
      var dy = o.r.top + o.r.height / 2 - y;
      if (Math.sqrt(dx * dx + dy * dy) < MIN_TARGET) return false;
    }
  }
  return true;
}`;

function randomTargetsPage(seed) {
  let n = seed >>> 0;
  const rnd = () => ((n = (Math.imul(n, 1664525) + 1013904223) >>> 0) / 2 ** 32);
  const pick = (list) => list[Math.floor(rnd() * list.length)];
  const parts = [];
  const count = 250 + Math.floor(rnd() * 150);
  for (let i = 0; i < count; i++) {
    // Mostly on whole and half cells, so boxes meet cell edges.
    const at = (max) => (rnd() < 0.4 ? Math.floor(rnd() * (max / 12)) * 12 : rnd() * max);
    const x = at(760);
    const y = at(1200);
    const w = pick([8, 12, 16, 20, 23.5, 24, 30, 44, rnd() * 50 + 4]);
    const h = pick([8, 12, 16, 20, 23.5, 24, 30, 44, rnd() * 50 + 4]);
    const style = `position:absolute;left:${x}px;top:${y}px;width:${w}px;height:${h}px;padding:0;margin:0;border:0;box-sizing:border-box`;
    switch (pick(['a', 'a', 'button', 'button', 'role', 'check', 'labelled', 'for', 'native', 'select', 'hidden'])) {
      case 'a': parts.push(`<a href="#${i}" style="${style};display:block">L${i}</a>`); break;
      case 'button': parts.push(`<button style="${style}">B</button>`); break;
      case 'role': parts.push(`<div role="button" tabindex="0" style="${style}">R</div>`); break;
      case 'check': parts.push(`<input type="checkbox" aria-label="c${i}" style="${style}">`); break;
      case 'for': parts.push(`<input type="checkbox" id="f${i}" style="${style}"><label for="f${i}" style="position:absolute;left:0;top:1300px">F</label>`); break;
      case 'labelled': parts.push(`<label style="position:absolute;left:${x}px;top:${y}px"><input type="checkbox">L</label>`); break;
      // At the browser's own size: no author size.
      case 'native': parts.push(`<input type="radio" name="r${i}" aria-label="r" style="position:absolute;left:${x}px;top:${y}px">`); break;
      case 'select': parts.push(`<select aria-label="s" style="${style}"><option>S</option></select>`); break;
      default: parts.push(`<button aria-hidden="true" style="${style}">H</button>`);
    }
  }
  // Links in running text, and one box over many cells.
  parts.push('<p style="position:absolute;left:0;top:1250px;width:700px">Read <a href="#t1">the terms</a> and <a href="#t2">the policy</a>, or <a href="#t3">x</a>.</p>');
  parts.push(`<a href="#big" style="position:absolute;left:${Math.floor(rnd() * 100)}px;top:${Math.floor(rnd() * 600)}px;width:600px;height:300px;display:block"></a>`);
  return `<!doctype html><html lang="en"><head><style>body{margin:0;font:16px sans-serif;height:1600px;position:relative}</style></head><body>${parts.join('')}</body></html>`;
}

// 8,000 cards of the issue (16,000 targets), 16,000 links in one
// paragraph (one parent's text for every link), and 16,000 fields (their
// labels and their size at the browser's, read once).
const longPages = {
  cards: `<!doctype html><html lang="en"><body>${'<div><h3>Item</h3><p>Text</p><a href="#">Go</a><button>Buy</button></div>'.repeat(8000)}</body></html>`,
  flat: `<!doctype html><html lang="en"><body><p>${Array.from({ length: 16000 }, (_, i) => `<a href="#${i}">${i}</a>`).join(' and ')}</p></body></html>`,
  // 16,000 fields at the browser's size, half of them labelled.
  fields: `<!doctype html><html lang="en"><body>${'<div><label>Qty <input type="number"></label><input aria-label="x"></div>'.repeat(8000)}</body></html>`,
};

async function runTargetGrid(name) {
  const browser = await { chromium, webkit }[name].launch();
  try {
    const page = await browser.newPage({ viewport: { width: 800, height: 600 } });
    const run = (opts) => page.evaluate((expr) => (0, eval)(expr), `(${a11ySource})(${opts})`);
    const seeds = [];
    for (let seed = 1; seed <= 12; seed++) {
      await page.setContent(randomTargetsPage(seed));
      // Scrolled: the top targets have negative boxes.
      await page.evaluate(() => window.scrollTo(0, 300));
      const grid = (await run('{ maxPerRule: 1e6 }')).findings;
      const pairwise = (await run(`{ maxPerRule: 1e6, spacedApart: ${pairwiseSpacedApart} }`)).findings;
      const capped = (await run('{}')).findings;
      const cappedPairwise = (await run(`{ spacedApart: ${pairwiseSpacedApart} }`)).findings;
      const small = grid.filter((f) => f.id === 'target-size').length;
      seeds.push({ seed, small, same: JSON.stringify(grid) === JSON.stringify(pairwise), sameCapped: JSON.stringify(capped) === JSON.stringify(cappedPairwise), capped: capped.filter((f) => f.id === 'target-size').length, more: capped.filter((f) => f.more).map((f) => f.id) });
    }
    // A field with a label is left out; its twin with none, as crowded, is
    // not. Controls at the browser's size, alike but for a size attribute
    // or their text, each with a link right under it (too close for the
    // spacing exception), are each measured as their own.
    await page.setContent(`<!doctype html><html lang="en"><body style="margin:0">
<input type="checkbox" id="a" style="position:absolute;left:0;top:0;width:16px;height:16px;margin:0"><button style="position:absolute;left:16px;top:0;width:40px;height:40px">X</button>
<input type="checkbox" aria-label="b" style="position:absolute;left:0;top:100px;width:16px;height:16px;margin:0"><button style="position:absolute;left:16px;top:100px;width:40px;height:40px">Y</button>
<label for="a" style="position:absolute;left:0;top:300px">A</label>
<div style="position:absolute;left:0;top:400px;display:flex;flex-direction:column;align-items:flex-start"><input size="5" aria-label="s5"><a href="#" style="display:block;width:300px;height:30px">next</a><input size="30" aria-label="s30"><a href="#" style="display:block;width:300px;height:30px">next</a><button>Go</button><a href="#" style="display:block;width:300px;height:30px">next</a><button>Buy it now</button><a href="#" style="display:block;width:300px;height:30px">next</a><select aria-label="o1"><option>S</option></select><a href="#" style="display:block;width:300px;height:30px">next</a><select aria-label="o2"><option>Small</option><option>Extra large</option></select><a href="#" style="display:block;width:300px;height:30px">next</a></div></body></html>`);
    const labelled = (await run('{}')).findings.filter((f) => f.id === 'target-size').map((f) => f.snippet);
    const times = {};
    for (const [kind, html] of Object.entries(longPages)) {
      await page.setContent(html);
      times[kind] = await page.evaluate((expr) => {
        const t0 = performance.now();
        const res = (0, eval)(expr);
        return { ms: Math.round(performance.now() - t0), targets: res.findings.filter((f) => f.id === 'target-size').length };
      }, `(${a11ySource})({})`);
    }
    return { seeds, labelled, times };
  } finally {
    await browser.close();
  }
}

// #550, #551, #554: the snapshot (Screenshot: Copy, Send to chat, Save as
// PNG) holds what the frame shows. The frame is served as the daemon serves
// it: RAW_CSP (no connect-src), the app's sandbox (an opaque origin), its
// images with `Access-Control-Allow-Origin: *` for `Origin: null`
// (od-server raw.rs `frame_may_read`). Pixels are read from the PNG.
const PIC = solidPng(8, 8, [0, 0, 255]);
const snapHead = `<!doctype html><html><head><script data-od-key="K">${bridge}</script>`;
const snapPages = {
  // Pictures the SVG image cannot load, pseudo-elements from a <link>
  // stylesheet (not loaded either), CSS counters and ::first-letter from a
  // <style>, a canvas WebKit decodes late, and form state.
  '/content.html': `${snapHead}<link rel="stylesheet" href="style.css">
<style>ol{counter-reset:n;margin:0;padding:0;list-style:none} li::before{counter-increment:n;content:counter(n);color:#c00}
.cap::first-letter{color:#c00}
.dbl::before{content:"";display:inline-block;width:40px;height:40px;background:#c00}
@keyframes fade{from{opacity:0}to{opacity:1}} .fade{animation:fade .01s forwards}</style></head>
<body style="margin:0;background:#fff">
<img src="pic.png" alt="" style="position:absolute;left:10px;top:10px;width:40px;height:40px">
<div style="position:absolute;left:60px;top:10px;width:40px;height:40px;background:url(pic.png) 0 0/40px 40px"></div>
<canvas id="c" width="40" height="40" style="position:absolute;left:110px;top:10px"></canvas>
<span class="badge" style="position:absolute;left:160px;top:10px;line-height:0"></span>
<span class="star" style="position:absolute;left:210px;top:10px;font:40px/40px monospace"></span>
<ol style="position:absolute;left:260px;top:10px;font:bold 40px/40px monospace"><li></li></ol>
<p class="cap" style="position:absolute;left:310px;top:10px;margin:0;font:bold 40px/40px monospace">Mm</p>
<canvas id="n" width="760" height="400" style="position:absolute;left:10px;top:60px;width:380px;height:200px"></canvas>
<div class="fade" style="position:absolute;left:10px;top:270px;width:20px;height:20px;background:#0a0"></div>
<span class="dbl" style="position:absolute;left:350px;top:10px;line-height:0;white-space:nowrap"></span>
<picture><source srcset="pic.png"><img src="none.png" alt="" style="position:absolute;left:40px;top:270px;width:20px;height:20px"></picture>
<input id="cb" type="checkbox"> <textarea id="ta">default</textarea>
<select id="sel"><option>one</option><option>two</option></select>
<script>
const g = document.getElementById('c').getContext('2d');
(function f() { g.fillStyle = '#0a0'; g.fillRect(0, 0, 40, 40); requestAnimationFrame(f); })();
const n = document.getElementById('n').getContext('2d');
const im = n.createImageData(760, 400);
for (let i = 0; i < im.data.length; i++) im.data[i] = i % 4 === 3 ? 255 : Math.random() * 255;
n.putImageData(im, 0, 0); n.fillStyle = '#0a0'; n.fillRect(300, 150, 160, 100);
document.getElementById('cb').checked = true;
document.getElementById('ta').value = 'typed here';
document.getElementById('sel').value = 'two';
</script></body></html>`,
  '/style.css': `.badge::before{content:"";display:inline-block;width:40px;height:40px;background:#c00}
.star::before{content:"\\2588";color:#c00}`,
  // Scrolled 1000 px: a fixed header, a sticky nav, a sticky footer, a
  // fixed button, the page's dark background.
  '/scroll.html': `${snapHead}</head><body style="margin:0;background:#111">
<header style="position:fixed;top:0;left:0;right:0;height:30px;background:#f00"></header>
<main><div style="height:200px"></div><nav style="position:sticky;top:30px;height:30px;background:#0f0"></nav>
<div style="height:3000px"></div><footer style="position:sticky;bottom:0;height:30px;background:#00f"></footer></main>
<div style="height:500px"></div>
<div style="position:fixed;right:0;bottom:100px;width:30px;height:30px;background:#ff0"></div>
</body></html>`,
  // The canvas background under a short page and in the body's margin.
  '/short.html': `${snapHead}</head><body style="background:#111"><p style="color:#eee;margin:0">short</p></body></html>`,
  // Boxes scrolled inside the page: a block with a sticky head, a flex row.
  '/inner.html': `${snapHead}</head><body style="margin:0;background:#fff">
<div id="col" style="position:absolute;left:0;top:0;width:200px;height:200px;overflow:auto">
<div style="position:sticky;top:0;height:20px;background:#0ff"></div><div style="height:600px"></div>
<div style="height:50px;background:#f0f"></div><div style="height:2000px"></div></div>
<div id="row" style="position:absolute;left:220px;top:0;width:150px;height:60px;display:flex;gap:10px;overflow-x:auto">
<div style="flex:none;width:100px;background:#f00"></div><div style="flex:none;width:100px;background:#0f0"></div>
<div style="flex:none;width:100px;background:#00f"></div><div style="flex:none;width:100px;background:#ff0"></div></div>
<script>document.getElementById('col').scrollTop = 600; document.getElementById('row').scrollLeft = 220;</script>
</body></html>`,
  // An image that answers in 5 s, and one that answers at once.
  '/slow.html': `${snapHead}</head><body style="margin:0">
<img src="slow.png" alt="" style="position:absolute;left:10px;top:10px;width:40px;height:40px">
<img src="pic.png" alt="" style="position:absolute;left:60px;top:10px;width:40px;height:40px"></body></html>`,
  // A 1 CSS px line: device pixels 20 and 21 at DPR 2, edges not blurred.
  '/sharp.html': `${snapHead}</head><body style="margin:0;background:#fff">
<div style="position:absolute;left:10px;top:0;width:1px;height:100px;background:#000"></div></body></html>`,
};
const snapHost = `<!doctype html><html><body style="margin:0">
<iframe id="f" sandbox="${sandbox}" style="border:0;width:400px;height:300px"></iframe>
<script>
window.__msgs = [];
const f = document.getElementById('f');
addEventListener('message', (e) => { if (e.source === f.contentWindow) __msgs.push(e.data); });
window.__open = (p) => new Promise((r) => { f.onload = () => r(true); f.src = 'http://design.test' + p; });
window.__shot = (opts) => new Promise((resolve, reject) => {
  const id = 'r' + Math.random();
  const t0 = Date.now();
  f.contentWindow.postMessage(Object.assign({ type: 'od:snapshot', requestId: id, format: 'png' }, opts), '*');
  (function tick() {
    const m = __msgs.find((m) => m && m.type === 'od:snapshot-result' && m.requestId === id);
    if (m) return resolve(Object.assign({ ms: Date.now() - t0 }, m));
    if (Date.now() - t0 > 10000) return reject(new Error('no od:snapshot-result in 10 s'));
    setTimeout(tick, 20);
  })();
});
// Colours (#rgb, 4 bits each) at CSS points of a PNG; '~x,y,w,h,#rgb'
// keys say whether any pixel in that CSS box has that colour.
window.__px = async (url, pts) => {
  const img = new Image();
  img.src = url;
  await img.decode();
  const c = document.createElement('canvas');
  c.width = img.naturalWidth;
  c.height = img.naturalHeight;
  const g = c.getContext('2d');
  g.drawImage(img, 0, 0);
  const s = img.naturalWidth / f.clientWidth;
  const hex = (d, i) => '#' + [d[i], d[i + 1], d[i + 2]].map((v) => (v >> 4).toString(16)).join('');
  const out = { w: img.naturalWidth, h: img.naturalHeight };
  for (const [k, x, y, w, h, want] of pts) {
    if (!want) { out[k] = hex(g.getImageData(Math.floor(x * s), Math.floor(y * s), 1, 1).data, 0); continue; }
    const d = g.getImageData(Math.floor(x * s), Math.floor(y * s), Math.ceil(w * s), Math.ceil(h * s)).data;
    out[k] = false;
    for (let i = 0; i < d.length; i += 4) if (hex(d, i) === want) { out[k] = true; break; }
  }
  return out;
};
// Device pixels of a row, red channel.
window.__row = async (url, y, xs) => {
  const img = new Image();
  img.src = url;
  await img.decode();
  const c = document.createElement('canvas');
  c.width = img.naturalWidth;
  c.height = img.naturalHeight;
  const g = c.getContext('2d');
  g.drawImage(img, 0, 0);
  return xs.map((x) => g.getImageData(x, y, 1, 1).data[0]);
};
</script></body></html>`;

function solidPng(w, h, [r, g, b]) {
  const chunk = (type, data) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type), data]);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(body));
    return Buffer.concat([len, body, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // RGB
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) raw.set([r, g, b], y * (w * 3 + 1) + 1 + x * 3);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}

async function runSnapshot(name) {
  const browser = await { chromium, webkit }[name].launch();
  const got = {};
  try {
    for (const dpr of [1, 2]) {
      const context = await browser.newContext({ deviceScaleFactor: dpr });
      await context.route('**/*', (route) => {
        const req = route.request();
        const url = new URL(req.url());
        if (url.hostname === 'snap.test') return route.fulfill({ contentType: 'text/html', body: snapHost });
        if (url.hostname !== 'design.test') return route.abort();
        const cors = req.headers().origin === 'null' ? { 'access-control-allow-origin': '*' } : {};
        if (url.pathname === '/pic.png') return route.fulfill({ contentType: 'image/png', body: PIC, headers: cors });
        if (url.pathname === '/slow.png') {
          return sleep(5000).then(() => route.fulfill({ contentType: 'image/png', body: PIC, headers: cors })).catch(() => {});
        }
        if (url.pathname === '/style.css') return route.fulfill({ contentType: 'text/css', body: snapPages['/style.css'], headers: cors });
        const body = snapPages[url.pathname];
        if (!body) return route.fulfill({ status: 404, body: '' });
        return route.fulfill({ contentType: 'text/html', body, headers: { 'content-security-policy': PREVIEW_CSP } });
      });
      const page = await context.newPage();
      await page.goto('http://snap.test/');
      const frame = () => page.frames().find((fr) => fr.url().startsWith('http://design.test'));
      const shot = async (path, pts, opts) => {
        await page.evaluate((p) => __open(p), path);
        await sleep(200);
        const s = await page.evaluate((o) => __shot(o), opts || {});
        if (s.error || s.rasterError) return { error: s.error || s.rasterError };
        const px = await page.evaluate(([u, p]) => __px(u, p), [s.dataUrl, pts]);
        return Object.assign(px, { scale: s.scale, width: s.width, height: s.height, ms: s.ms });
      };
      const at = `dpr${dpr}`;
      got[at] = {};
      got[at].content = await shot('/content.html', [
        ['img', 30, 30], ['bg', 80, 30], ['canvas', 130, 30], ['bigCanvas', 200, 160],
        ['linkBefore', 180, 30], ['linkText', 210, 10, 40, 40, '#c00'],
        ['counter', 260, 10, 40, 40, '#c00'], ['firstLetter', 310, 10, 30, 40, '#c00'], ['fade', 20, 280],
        ['pseudo', 370, 30], ['pseudoTwice', 395, 30], ['picture', 50, 280],
      ]);
      // Form state, read from the SVG.
      await page.evaluate(() => __open('/content.html'));
      const svg = await page.evaluate(() => __shot({ format: 'svg' }));
      const xml = decodeURIComponent(svg.dataUrl.split(',').slice(1).join(','));
      got[at].form = {
        checked: /<input[^>]*id="cb"[^>]*checked=""/.test(xml) || /<input[^>]*checked=""[^>]*id="cb"/.test(xml),
        textarea: /<textarea[^>]*>typed here<\/textarea>/.test(xml),
        selected: /<option[^>]*selected=""[^>]*>two<\/option>/.test(xml),
      };
      await page.evaluate(() => __open('/scroll.html'));
      await frame().evaluate(() => scrollTo(0, 1000));
      await sleep(100);
      const s = await page.evaluate(() => __shot({}));
      got[at].scroll = s.error || s.rasterError ? { error: s.error || s.rasterError } : await page.evaluate(([u]) => __px(u, [
        ['header', 200, 15], ['nav', 200, 45], ['middle', 200, 150], ['footer', 200, 285], ['fixedButton', 385, 185],
      ]), [s.dataUrl]);
      const fp = await page.evaluate(() => __shot({ fullPage: true }));
      got[at].fullPage = fp.error || fp.rasterError ? { error: fp.error || fp.rasterError }
        : Object.assign({ width: fp.width, height: fp.height }, await page.evaluate(([u]) => __px(u, [['header', 200, 15], ['nav', 200, 215]]), [fp.dataUrl]));
      got[at].short = await shot('/short.html', [['margin', 2, 2], ['below', 200, 280]]);
      got[at].inner = await shot('/inner.html', [['stickyHead', 100, 10], ['scrolledTo', 100, 45], ['row0', 270, 30], ['row1', 350, 30]]);
      if (dpr === 2) {
        await page.evaluate(() => __open('/sharp.html'));
        const sh = await page.evaluate(() => __shot({}));
        got[at].sharp = sh.error || sh.rasterError ? { error: sh.error || sh.rasterError } : await page.evaluate(([u]) => __row(u, 50, [19, 20, 21, 22]), [sh.dataUrl]);
      } else {
        got[at].slow = await shot('/slow.html', [['slow', 30, 30], ['fast', 80, 30]]);
      }
      await context.close();
    }
    return got;
  } finally {
    await browser.close();
  }
}

function checkSnapshot(name, snap) {
  for (const [at, scale] of [['dpr1', 1], ['dpr2', 2]]) {
    const r = snap[at];
    const where = `${name} ${at}`;
    assert.deepEqual(
      { w: r.content.w, h: r.content.h, scale: r.content.scale, width: r.content.width, height: r.content.height },
      { w: 400 * scale, h: 300 * scale, scale, width: 400, height: 300 },
      `${where} PNG size follows devicePixelRatio (#554)`,
    );
    assert.deepEqual(
      [r.content.img, r.content.bg, r.content.canvas, r.content.bigCanvas, r.content.picture],
      ['#00f', '#00f', '#0a0', '#0a0', '#00f'],
      `${where} <img>, background-image, canvas, large canvas, <picture> (#550)`,
    );
    assert.deepEqual(
      [r.content.linkBefore, r.content.linkText, r.content.counter, r.content.firstLetter, r.content.fade],
      ['#c00', true, true, true, '#0a0'],
      `${where} ::before from a <link>, counter, ::first-letter, animation frame (#550)`,
    );
    assert.deepEqual([r.content.pseudo, r.content.pseudoTwice], ['#c00', '#fff'], `${where} a ::before from a <style> drawn once`);
    assert.deepEqual(r.form, { checked: true, textarea: true, selected: true }, `${where} form state`);
    assert.deepEqual(
      [r.scroll.header, r.scroll.nav, r.scroll.middle, r.scroll.footer, r.scroll.fixedButton],
      ['#f00', '#0f0', '#111', '#00f', '#ff0'],
      `${where} scrolled 1000 px: fixed header, sticky nav, background, sticky footer, fixed button (#551)`,
    );
    assert.equal(r.fullPage.width, 400, `${where} full page width`);
    assert.ok(r.fullPage.height > 3000, `${where} full page height ${r.fullPage.height}`);
    assert.deepEqual([r.fullPage.header, r.fullPage.nav], ['#f00', '#0f0'], `${where} full page from its top`);
    assert.deepEqual([r.short.margin, r.short.below], ['#111', '#111'], `${where} canvas background (#551)`);
    assert.deepEqual(
      [r.inner.stickyHead, r.inner.scrolledTo, r.inner.row0, r.inner.row1],
      ['#0ff', '#f0f', '#00f', '#ff0'],
      `${where} boxes scrolled inside the page`,
    );
  }
  const slow = snap.dpr1.slow;
  assert.ok(slow.ms < 3600, `${name} a slow image holds the snapshot ${slow.ms} ms; the host waits 4 s`);
  assert.equal(slow.fast, '#00f', `${name} the other images still in`);
  assert.deepEqual(snap.dpr2.sharp, [255, 0, 0, 255], `${name} DPR 2 draws vectors, not a scaled 1x bitmap`);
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
    results[name].deckKeys = await runDeckKeys(name);
    results[name].deckSize = await runDeckSize(name);
    results[name].a11y = await runA11y(name);
    results[name].mark = await runMark(name);
    results[name].preview = await runPreview(name);
    results[name].lateSheets = await runLateSheets(name);
    results[name].targetGrid = await runTargetGrid(name);
    results[name].snapshot = await runSnapshot(name);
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
    for (const deck of Object.keys(keyDecks)) {
      assert.deepEqual(results[name].deckKeys[deck], keyMoves.map(([action, at]) => [action, at, at]),
        `${name} ${deck} deck: [command, slide answered, slide a second later]`);
    }
    sizeCases.forEach(([doc, before, after, count], i) => {
      assert.deepEqual(results[name].deckSize[i], { atLoad: 0, decks: count === null ? [] : [count] },
        `${name} ${doc} loaded at ${before}, then ${after}`);
    });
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
    checkSnapshot(name, results[name].snapshot);
    assert.deepEqual(results[name].mark, markCases.map(([, , outlined]) => ({ outlined, missing: !outlined })), `${name} Find's outline holds the match`);
    const { kept, ...shown } = results[name].preview;
    assert.deepEqual(shown, { read: 'rgb(1, 2, 3)', attribute: previewStyle, before: '#010203', back: [0, 0] }, `${name} a preview is no change`);
    assert.ok(Math.abs(kept) <= 1, `${name} the element moved by ${kept} px as it was previewed`);
    assert.deepEqual(results[name].lateSheets, { 'good,gone': [false, true], 'gone,good': [false, true], loaded: 'at once' }, `${name} the colours of a page whose style sheets come late`);
    const grid = results[name].targetGrid;
    for (const s of grid.seeds) {
      assert.ok(s.same, `${name} seed ${s.seed}: the grid's findings are the pairwise check's (${s.small} small targets)`);
      assert.ok(s.sameCapped, `${name} seed ${s.seed}: the same 25 and the same "more"`);
    }
    assert.ok(grid.seeds.some((s) => s.small > 25 && s.more.includes('target-size')), `${name} some page stops at 25+`);
    assert.ok(grid.seeds.every((s) => s.capped === Math.min(s.small, 25)), `${name} 25 kept, no more`);
    assert.equal(grid.labelled.length, 1, `${name} only the unlabelled field: ${JSON.stringify(grid.labelled)}`);
    assert.match(grid.labelled[0], /aria-label="b"/, `${name} the unlabelled field`);
    console.log(`[e2e:bridge] ${name} long pages: ${JSON.stringify(grid.times)}`);
    // Budget: a long page's check in under a second on a laptop; CI
    // runners are slower (OD_A11Y_LONG_MS, default 3 s there).
    if (name === 'chromium') {
      const budget = Number(process.env.OD_A11Y_LONG_MS || (process.env.CI ? 3000 : 1000));
      for (const [kind, t] of Object.entries(grid.times)) assert.ok(t.ms < budget, `${name} ${kind} page: ${t.ms} ms, budget ${budget} ms`);
    }
  }
  console.log(`[e2e:bridge] PASS ${JSON.stringify(results)}`);
} catch (e) {
  console.error(`[e2e:bridge] FAIL ${JSON.stringify(results)}`);
  console.error(e);
  process.exit(1);
}
