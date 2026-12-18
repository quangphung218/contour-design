/*
 * Links within the page (`<a href="#s2">`) under the preview scope's
 * `<base href>` (od-preview `inject`). The base makes `#s2` resolve in the
 * scope's folder, not in the page: a click would leave the page for that
 * folder. This script makes such a click go to `#s2` of the page itself,
 * as it does in a browser, so the page scrolls there.
 *
 * It acts last: after every listener of the page, and only if the page
 * did not cancel the click (a page that scrolls by its own script cancels
 * it). A page listener that stops the click on its way up is seen too.
 * It sets nothing on the page: the link's `href` and the base stay as
 * they are, so the page's own scripts read them as written.
 *
 * Goes in with the base: in the bridge, and alone where the bridge does
 * not (a page over 2 MiB). Must stay free of the closing script tag
 * sequence: it is inlined in HTML.
 */
(function () {
  'use strict';
  if (window.__odAnchor) return;
  try {
    Object.defineProperty(window, '__odAnchor', { value: true });
  } catch (_) {
    return;
  }
  var proto = Event.prototype;
  var stop = proto.stopPropagation;
  var stopNow = proto.stopImmediatePropagation;
  var bubble = Object.getOwnPropertyDescriptor(proto, 'cancelBubble');

  // The link the click went to, also one in an (open) shadow root.
  function linkOf(e) {
    var path = e.composedPath ? e.composedPath() : [e.target];
    for (var i = 0; i < path.length; i++) {
      var n = path[i];
      if (n && n.nodeType === 1 && n.matches && n.matches('a[href], area[href]')) return n;
    }
    return null;
  }

  // Whether the document's base is the preview scope's (the first
  // `<base href>` sets it): a page's own base keeps its own meaning.
  function scoped() {
    var base = document.querySelector('base[href]');
    return !!base && base.hasAttribute('data-od-preview-base');
  }

  // `#…` of the page, if the click would follow `a` in this frame.
  function fragmentOf(e, a) {
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return null;
    if (a.hasAttribute('download')) return null;
    var target = (a.getAttribute('target') || '').trim().toLowerCase();
    if (target !== '' && target !== '_self') return null;
    var href = (a.getAttribute('href') || '').trim();
    return href.charAt(0) === '#' ? href : null;
  }

  window.addEventListener('click', function (e) {
    var a = linkOf(e);
    var href = a && fragmentOf(e, a);
    if (!href || !scoped()) return;
    var done = false;
    var go = function () {
      if (done) return;
      done = true;
      if (e.defaultPrevented) return;
      e.preventDefault();
      // The page's own URL, not the base: a move within the page (scroll,
      // `:target`, `hashchange`, a history entry), as without the base.
      location.assign(new URL(href, location.href).href);
    };
    // Added now, so it runs after the page's own window listeners.
    window.addEventListener('click', function last(ev) {
      window.removeEventListener('click', last);
      if (ev === e) go();
    });
    // Stopped on its way, the click never reaches that listener: decide
    // once the listener that stopped it is over (a later `preventDefault`
    // there still counts).
    var stopped = function () {
      if (!done) queueMicrotask(go);
    };
    try {
      Object.defineProperty(e, 'stopPropagation', {
        configurable: true,
        value: function () {
          stopped();
          return stop.call(this);
        }
      });
      Object.defineProperty(e, 'stopImmediatePropagation', {
        configurable: true,
        value: function () {
          stopped();
          return stopNow.call(this);
        }
      });
      if (bubble && bubble.set) {
        Object.defineProperty(e, 'cancelBubble', {
          configurable: true,
          get: function () {
            return bubble.get.call(this);
          },
          set: function (v) {
            if (v) stopped();
            bubble.set.call(this, v);
          }
        });
      }
    } catch (_) {}
  }, true);
})();
