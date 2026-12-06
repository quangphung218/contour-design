/*
 * Contour compare script (#526). Injected by od-preview right after the
 * bridge into a version's frame in the Versions compare view: reports the
 * page's scroll (`od:scroll`, as fractions of what can scroll) and takes
 * the other frame's (`od:scroll-to`), and passes `[` and `]` up to the host
 * (`od:compare-key`), since keys pressed in the frame never reach it.
 *
 * Must stay free of the closing script tag sequence: it is inlined in HTML.
 */
(function () {
  'use strict';
  var host = window.parent && window.parent !== window ? window.parent : null;
  if (!host || window.__odCompare) return;
  try {
    Object.defineProperty(window, '__odCompare', { value: true });
  } catch (_) {
    return;
  }

  function scroller() {
    return document.scrollingElement || document.documentElement;
  }

  function fraction(at, size, view) {
    var room = size - view;
    return room > 0 ? Math.min(1, Math.max(0, at / room)) : 0;
  }

  // Where a scroll the host asked for landed: the scroll event it fires is
  // not reported back, or the two frames would drive each other round.
  var placed = null;
  var queued = false;

  function report() {
    queued = false;
    var el = scroller();
    var x = el.scrollLeft;
    var y = el.scrollTop;
    if (placed && Math.abs(placed.x - x) <= 1 && Math.abs(placed.y - y) <= 1) return;
    placed = null;
    try {
      host.postMessage({
        type: 'od:scroll',
        x: fraction(x, el.scrollWidth, el.clientWidth),
        y: fraction(y, el.scrollHeight, el.clientHeight)
      }, '*');
    } catch (_) {}
  }

  window.addEventListener('scroll', function () {
    if (queued) return;
    queued = true;
    requestAnimationFrame(report);
  }, { passive: true });

  window.addEventListener('message', function (e) {
    if (e.source !== host) return;
    var data = e.data;
    if (!data || data.type !== 'od:scroll-to') return;
    var el = scroller();
    var x = Number(data.x) || 0;
    var y = Number(data.y) || 0;
    el.scrollLeft = x * Math.max(0, el.scrollWidth - el.clientWidth);
    el.scrollTop = y * Math.max(0, el.scrollHeight - el.clientHeight);
    placed = { x: el.scrollLeft, y: el.scrollTop };
  });

  window.addEventListener('keydown', function (e) {
    if (e.key !== '[' && e.key !== ']') return;
    if (e.ctrlKey || e.metaKey || e.altKey || e.isComposing) return;
    var t = e.target;
    if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName || ''))) return;
    try {
      host.postMessage({ type: 'od:compare-key', key: e.key }, '*');
    } catch (_) {}
  });
})();
