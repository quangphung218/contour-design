/*
 * Contour preview bridge (spec 4.1). Written from scratch; injected by
 * od-preview before any author script. Talks to the host frame with
 * window.postMessage; every message type starts with `od:` (see README.md).
 *
 * Must stay free of the closing script tag sequence: it is inlined in HTML.
 */
(function () {
  'use strict';
  // Edit key (od-preview `edit_key`): the daemon puts it on this tag; it is
  // taken and removed before any author script can read the DOM. Only
  // messages that carry it (text edits, inspect results) are trusted.
  var EDIT_KEY = null;
  // A copy of the bridge that the bridge put into a design's own `srcdoc`
  // frame (see "Nested srcdoc frames"), and this script's source, for the
  // copies it puts there.
  var NESTED = false;
  var SOURCE = '';
  // The page's elements carry their numbers in the source (od-preview
  // `source_marks`): see "Source elements".
  var MARKED = false;
  try {
    var own = document.currentScript;
    if (own && own.hasAttribute('data-od-key')) {
      EDIT_KEY = own.getAttribute('data-od-key');
      own.removeAttribute('data-od-key');
    }
    if (own) {
      NESTED = own.hasAttribute('data-od-nested');
      SOURCE = own.textContent || '';
      MARKED = !!EDIT_KEY && own.hasAttribute('data-od-marks');
      own.removeAttribute('data-od-marks');
    }
  } catch (_) {}
  // Whether this frame may name a link to open: the host's keyed frame, or
  // a nested copy, which names it to the bridge above it.
  var CAN_OPEN = !!EDIT_KEY || NESTED;
  if (window.__odBridge) return;
  try {
    Object.defineProperty(window, '__odBridge', { value: { version: 1 } });
  } catch (_) {
    return;
  }

  var PROTOCOL_VERSION = 1;
  var host = window.parent && window.parent !== window ? window.parent : null;
  // The accessibility check (`od-a11y.js`): od-preview's `BRIDGE_JS` puts it
  // in a block-scoped const in front of this script, out of the page's reach.
  var A11Y_CHECK = typeof odA11yCheck === 'function' ? odA11yCheck : null;

  // A nested copy tells its parent page nothing.
  function post(type, payload) {
    if (!host || NESTED) return;
    var msg = payload || {};
    msg.type = type;
    try {
      host.postMessage(msg, '*');
    } catch (_) {}
  }

  // A keyed message is built whole as one literal and posted straight to
  // the host: an assignment onto it would run any setter an author script
  // put on Object.prototype, handing that script the key.
  function postKeyed(msg) {
    if (!host) return;
    try {
      host.postMessage(msg, '*');
    } catch (_) {}
  }

  // ---------------------------------------------------------------------
  // Source elements (#704). The page's scripts move, copy, wrap and make
  // elements, so an element's place in the page is not its place in the
  // source. The daemon marks each start tag of the source with its number and
  // its place there. A path made of these names it to the daemon also where
  // the browser reads the page otherwise (a `<p>` ends at a `<div>`, #704).
  // The marks are read and taken off before any script of the page runs: the
  // parser lets a mutation observer run before each script, and the listener
  // below is the first of its event. From then on an element
  // is known by its node: `recOf` has those of the source, a copy or an
  // element a script made is not in it.
  // ---------------------------------------------------------------------
  var MARK = 'data-od-n';
  // Ends the path of an element a script made (od-preview `source_patch`).
  // Both match any element, so the path still finds it in the page.
  var MADE = ':not([data-od-made])';
  // One a script made again as an element of the source that is gone was.
  var REMADE = ':not([data-od-remade])';
  // Tags the daemon does not mark (od-preview `source_marks`).
  var UNMARKED = /^(SCRIPT|STYLE|TEMPLATE|NOSCRIPT|META|LINK|TITLE|BASE)$/;
  // Elements the parser makes where the source has no tag for them.
  var IMPLIED = /^(HEAD|BODY|TBODY|TR|COLGROUP)$/;
  var recOf = new WeakMap(); // element -> its record
  var rootRec = null;
  var bodyRec = null;
  var headRec = null;
  var byNumber = Object.create(null); // the records of the marks read so far
  var bySource = null; // path in the source -> element, made when asked for
  // Each `data-od-id` that two elements of the source have; read with it.
  var sharedIds = Object.create(null);

  // `el` is the next one of its tag in `parent`, as the page was loaded.
  // `up` and `step`: what it is in, in the source, and its step from there.
  // The parser's own (a `<tbody>` left out) have none.
  function addRec(el, parent, up, step) {
    var tag = el.tagName.toLowerCase();
    var nth = parent ? (parent.tags[tag] || 0) + 1 : 1;
    var rec = {
      el: el, parent: parent, up: up, step: step, tag: tag, nth: nth,
      id: el.getAttribute('data-od-id'), tags: Object.create(null), kids: Object.create(null),
      // Its start tag as loaded, and what the bridge put on it last.
      attrs: Object.create(null), ours: Object.create(null)
    };
    for (var i = 0; i < el.attributes.length; i++) rec.attrs[el.attributes[i].name] = el.attributes[i].value;
    if (parent) {
      parent.tags[tag] = nth;
      parent.kids[tag + ':' + nth] = rec;
      if (parent === rootRec && tag === 'body') bodyRec = rec;
      if (parent === rootRec && tag === 'head') headRec = rec;
      if (rec === bodyRec || rec === headRec) {
        rec.up = 'html';
        rec.step = tag + ':nth-of-type(' + nth + ')';
      }
    }
    recOf.set(el, rec);
    bySource = null;
    return rec;
  }

  // The record of the element of the source that `node` is, or is in.
  function recAround(node) {
    for (var p = node; p && p.nodeType === 1; p = p.parentNode) {
      var rec = recOf.get(p);
      if (rec) return rec;
      if (IMPLIED.test(p.tagName) && p.parentNode) {
        var above = recAround(p.parentNode);
        return above && addRec(p, above);
      }
    }
    return null;
  }

  function takeMarks(records) {
    var root = document.documentElement;
    if (!root) return;
    if (!rootRec) rootRec = addRec(root, null, null, 'html');
    // Its own tag comes after the bridge: the attributes are put on it then.
    if (!rootRec.tags.body) rootRec.id = root.getAttribute('data-od-id');
    var take = function (node, parent) {
      if (node.nodeType !== 1 || !node.hasAttribute(MARK)) return;
      var mark = node.getAttribute(MARK).split(' ');
      node.removeAttribute(MARK);
      var above = recAround(parent);
      // The parser's own copy of a tag left open (`<b>` over two paragraphs)
      // is in the source once.
      if (!above || byNumber[mark[0]] || mark.length !== 4) return;
      byNumber[mark[0]] = addRec(node, above, mark[1], mark[2] + ':nth-of-type(' + mark[3] + ')');
    };
    // In the order the parser put them in, and where it did.
    records.forEach(function (r) {
      for (var i = 0; i < r.addedNodes.length; i++) take(r.addedNodes[i], r.target);
    });
    var left = document.querySelectorAll('[' + MARK + ']');
    for (var k = 0; k < left.length; k++) take(left[k], left[k].parentNode);
    // Picked itself, with nothing of the source in it.
    var body = document.body;
    if (body && !rootRec.tags.body && body.parentNode === root) addRec(body, rootRec);
  }

  if (MARKED && typeof MutationObserver === 'function') {
    var marks = new MutationObserver(takeMarks);
    marks.observe(document, { childList: true, subtree: true });
    // Before the scripts that wait for the whole page: the last ones.
    document.addEventListener('readystatechange', function last() {
      takeMarks(marks.takeRecords());
      marks.disconnect();
      document.removeEventListener('readystatechange', last, true);
    }, true);
  } else {
    MARKED = false;
  }

  // `change` sets the attribute `name` of `el` for the bridge: a style tried,
  // the text being typed in. The element is still the same one to
  // `remadeOf`, and so is one that a script makes again from the page's HTML.
  function touch(el, name, change) {
    var rec = MARKED && rootRec ? recOf.get(el) || remadeOf(el) : null;
    change();
    if (rec) rec.ours[name] = el.getAttribute(name);
  }

  function later(fn, ms) {
    return setTimeout(fn, ms || 0);
  }

  // ---------------------------------------------------------------------
  // Guard: redirect / reload loops. window.name survives reloads of the same
  // browsing context, so each load counts a hop; loads less than GAP_MS apart
  // chain. Past MAX_HOPS the bridge stops the parser before any author script
  // runs, which breaks `location.reload()` and meta-refresh loops. A load
  // with an edit key is the host's: the daemon keys only a fresh id the host
  // page navigated to, not a reload of it nor an id the page made up. It
  // starts a new chain, so saving fast is not taken for a loop.
  // ---------------------------------------------------------------------
  var GUARD_PREFIX = '__odGuard=';
  var MAX_HOPS = 15;
  var GAP_MS = 1000;

  function readGuard() {
    try {
      var name = window.name;
      if (typeof name === 'string' && name.indexOf(GUARD_PREFIX) === 0) {
        var s = JSON.parse(name.slice(GUARD_PREFIX.length));
        if (s && typeof s.hops === 'number' && typeof s.last === 'number') return s;
      }
    } catch (_) {}
    return null;
  }

  function writeGuard(s) {
    if (NESTED) return;
    try {
      window.name = s ? GUARD_PREFIX + JSON.stringify(s) : '';
    } catch (_) {}
  }

  var loadedAt = Date.now();
  // A nested copy keeps no guard: `window.name` is the frame's own name
  // there (`<iframe name="out">`, `target="out"`).
  var prevGuard = NESTED ? null : readGuard();
  var chained = !EDIT_KEY && prevGuard && loadedAt - prevGuard.last <= GAP_MS;
  var hops = (chained ? prevGuard.hops : 0) + 1;
  if (hops > MAX_HOPS) {
    writeGuard(null);
    post('od:redirect-loop-blocked', { hops: hops });
    try {
      window.stop();
    } catch (_) {}
    try {
      document.documentElement.innerHTML =
        '<body style="font:14px system-ui;padding:24px;color:#555">' +
        'Preview stopped: the page kept reloading itself.</body>';
    } catch (_) {}
    return;
  }
  writeGuard({ hops: hops, last: loadedAt });
  // A page that stays loaded ends the chain.
  later(function () {
    var s = readGuard();
    if (s && s.last === loadedAt) writeGuard(null);
  }, GAP_MS + 50);

  // ---------------------------------------------------------------------
  // Web fonts the preview CSP blocked (QA-110). The preview loads nothing
  // from the network, so a linked web font shows as a substitute here and
  // in the PDF and PNG, while the exported HTML loads it: the host says
  // so. Counted: a blocked font file (`font-src`), or a blocked stylesheet
  // from a font service (`<link>` or `@import`). Other blocked files (a
  // CDN script, an image) are not fonts and are left out. Listening here,
  // before any author markup, catches the page's own `<head>` links.
  // ---------------------------------------------------------------------
  var FONT_HOST = /font|typekit|typography|^rsms\.me$/i;
  // A font package on a general CDN (jsDelivr, unpkg): `@fontsource/…`.
  var FONT_PATH = /\/@fontsource\//i;
  var MAX_BLOCKED_FONTS = 10;
  var blockedFonts = [];
  function blockedFont(e) {
    var url = String(e.blockedURI || '');
    if (!/^https?:/i.test(url)) return null;
    var directive = String(e.effectiveDirective || e.violatedDirective || '');
    if (directive.indexOf('font-src') === 0) return url;
    if (directive.indexOf('style-src') !== 0) return null;
    try {
      var u = new URL(url);
      return FONT_HOST.test(u.hostname) || FONT_PATH.test(u.pathname) ? url : null;
    } catch (_) {
      return null;
    }
  }
  try {
    document.addEventListener('securitypolicyviolation', function (e) {
      var url = blockedFont(e);
      if (!url || blockedFonts.indexOf(url) !== -1 || blockedFonts.length >= MAX_BLOCKED_FONTS) return;
      blockedFonts.push(url);
      post('od:fonts-blocked', { urls: blockedFonts.slice() });
    });
  } catch (_) {}

  // ---------------------------------------------------------------------
  // Guard: Web Storage shim. Opaque-origin sandboxes throw on access to
  // localStorage/sessionStorage; give the page an in-memory store instead.
  // ---------------------------------------------------------------------
  function memoryStorage() {
    var data = Object.create(null);
    var api = {
      getItem: function (k) {
        k = String(k);
        return k in data ? data[k] : null;
      },
      setItem: function (k, v) {
        data[String(k)] = String(v);
      },
      removeItem: function (k) {
        delete data[String(k)];
      },
      clear: function () {
        data = Object.create(null);
      },
      key: function (i) {
        var keys = Object.keys(data);
        return i >= 0 && i < keys.length ? keys[i] : null;
      }
    };
    Object.defineProperty(api, 'length', {
      get: function () {
        return Object.keys(data).length;
      }
    });
    return api;
  }

  ['localStorage', 'sessionStorage'].forEach(function (name) {
    var works = false;
    try {
      var s = window[name];
      works = !!s && typeof s.getItem === 'function';
      if (works) void s.length;
    } catch (_) {
      works = false;
    }
    if (works) return;
    try {
      Object.defineProperty(window, name, { configurable: true, value: memoryStorage() });
    } catch (_) {}
  });

  // ---------------------------------------------------------------------
  // Size: report content size so the host can fit the frame.
  // ---------------------------------------------------------------------
  var lastSize = '';
  var sizeTimer = 0;

  function measure() {
    var d = document.documentElement;
    var b = document.body;
    return {
      width: Math.max(d ? d.scrollWidth : 0, b ? b.scrollWidth : 0),
      height: Math.max(d ? d.scrollHeight : 0, b ? b.scrollHeight : 0)
    };
  }

  function queueSize() {
    if (sizeTimer) return;
    sizeTimer = later(function () {
      sizeTimer = 0;
      var s = measure();
      var key = s.width + 'x' + s.height;
      if (key === lastSize) return;
      lastSize = key;
      post('od:size', s);
    }, 50);
  }

  function watchSize() {
    queueSize();
    if (typeof ResizeObserver === 'function') {
      var ro = new ResizeObserver(queueSize);
      ro.observe(document.documentElement);
      if (document.body) ro.observe(document.body);
    }
    window.addEventListener('resize', queueSize);
  }

  // ---------------------------------------------------------------------
  // Deck: drive whatever deck the page ships (keyboard first, scroll as a
  // fallback) and report the slide that is actually showing.
  // ---------------------------------------------------------------------
  var SLIDE_SELECTOR = '[data-od-slide], .slide, .reveal .slides > section';
  // Slides named outright; a bare `.slide` must also look like a deck.
  var EXPLICIT_SLIDE_SELECTOR = '[data-od-slide], .reveal .slides > section';
  // A page's own carousel uses `.slide` too (UI-001): its slides are not
  // deck slides.
  var CAROUSEL_SELECTOR =
    '[aria-roledescription="carousel"], [aria-roledescription="slide"], .carousel, .swiper, .slider, .splide, .glide, .slick-slider, .embla, .flickity-slider';
  var ACTIVE_CLASSES = ['active', 'is-active', 'current', 'is-current', 'present'];
  var KEY_CODES = { ArrowRight: 39, ArrowLeft: 37, Home: 36, End: 35 };
  var STEP_TIMEOUT_MS = 700;
  // The same for an arrow in a deck that arrows are known to move, before it
  // is pressed again. A deck ignores keys for less than this after a move.
  var LATE_MS = 1000;
  // The shortest waits for an arrow, and for Home or End, where a key may be
  // pressed again before STEP_TIMEOUT_MS (`drive`). Home and End are short, so that a deck busy with its last
  // move is more likely to hear them next than the arrow.
  var ARROW_MS = 100;
  var EDGE_MS = 16;
  // A deck that hears keys is pressed again for this long: many ignore keys
  // while a slide comes in (900 ms in `html-ppt-zhangzara-broadside`).
  var BUSY_MS = 2000;
  // The longest walk of one command.
  var WALK_MS = 30000;
  // How long a page that was scrolled to a slide has to mark it as shown.
  var SCROLLED_MS = 200;
  // Arrow presses in a row that bring the target no closer (steps inside a
  // slide, or a deck that jumps over the target) before the bridge stops.
  var MAX_STUCK = 20;
  // The longest smooth scroll that is waited for (`waitRest`).
  var SCROLL_MS = 1500;
  // What this deck showed of itself: `hears`, a key moved it; by kind of
  // key (`arrow`, `edge`), `tried` in full and the longest time a move
  // took (`speed`); `noEdge`, Home and End had their time and did nothing;
  // `locks`, it ignored a key and heard the same key later; `still`, by kind
  // of key and `did.what`, a key did that alone in STEP_TIMEOUT_MS.
  var keyed = { hears: false, tried: {}, speed: {}, locks: false, still: {} };
  // When the deck last moved, or got a key that may keep it busy.
  var movedAt = 0;
  // A deck may keep its own slide number (`i++` on an arrow) and not see that
  // the page was scrolled (#708). `at`: the slide the bridge's keys left it
  // on, null when that is not known. A key of the user does not change it: most
  // move no deck (Shift, a copy), and after one that does, the arrows find the
  // way from the slide that shows. `counts`: it was seen to go on from its own number.
  var own = { at: null, counts: false };
  var driving = 0;
  // `od:slide` commands move the deck one after the other: `moving` is the
  // one doing so, `moves` those that wait, `owed` those to answer once the
  // deck holds still. Two at once would press keys against each other.
  var moving = null;
  var moves = [];
  var owed = [];
  var lastReported = -1;
  var deckAnnounced = false;
  // The last look for a deck came before the frame had a size.
  var deckUndecided = false;

  function inCarousel(el) {
    if (el.matches(EXPLICIT_SLIDE_SELECTOR)) return false;
    return el.closest(CAROUSEL_SELECTOR) !== null;
  }

  // Layout size, before transforms: a deck scaled to fit keeps its 1920px.
  function boxOf(el) {
    if (typeof el.offsetWidth === 'number') return { w: el.offsetWidth, h: el.offsetHeight };
    var r = el.getBoundingClientRect();
    return { w: r.width, h: r.height };
  }

  // The host has not given the frame a size yet (1 px tall, or not
  // displayed): nothing can be said of how its slides fill it.
  function unsized() {
    return window.innerWidth <= 1 || window.innerHeight <= 1;
  }

  // A deck fills the page: its slides (or the box holding them) are at least
  // half the page tall and half the viewport wide. A carousel strip inside a
  // long landing page is neither.
  function looksLikeDeck(list) {
    for (var i = 0; i < list.length; i++) {
      if (list[i].matches(EXPLICIT_SLIDE_SELECTOR)) return true;
    }
    deckUndecided = unsized();
    if (deckUndecided) return false;
    var vw = window.innerWidth;
    var vh = window.innerHeight;
    var d = document.documentElement;
    var page = Math.max(vh, d ? d.scrollHeight : 0);
    var wide = 0;
    var tall = 0;
    var top = Infinity;
    var bottom = -Infinity;
    for (var j = 0; j < list.length; j++) {
      var s = boxOf(list[j]);
      wide = Math.max(wide, s.w);
      tall = Math.max(tall, s.h);
      var parent = list[j].parentElement;
      if (parent && parent !== document.documentElement) tall = Math.max(tall, boxOf(parent).h);
      var r = list[j].getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        top = Math.min(top, r.top);
        bottom = Math.max(bottom, r.bottom);
      }
    }
    // Slides stacked down the page cover it together; a carousel's sit side
    // by side in one strip.
    tall = Math.max(tall, bottom - top);
    return wide >= vw * 0.5 && tall >= page * 0.5;
  }

  function slides() {
    var all = document.querySelectorAll(SLIDE_SELECTOR);
    var out = [];
    var copies = [];
    for (var i = 0; i < all.length; i++) {
      if (inCarousel(all[i])) continue;
      var nested = false;
      for (var p = all[i].parentElement; p; p = p.parentElement) {
        if (p.matches(SLIDE_SELECTOR)) {
          nested = true;
          break;
        }
      }
      if (nested) continue;
      // A copy in the deck's own overview (`html-ppt`'s runtime), not a
      // slide that has such a class itself.
      var box = all[i].parentElement;
      var copy = box && box.closest(EXPORT_SLIDE_CLONE_SELECTOR) && !all[i].matches(EXPLICIT_SLIDE_SELECTOR);
      (copy ? copies : out).push(all[i]);
    }
    // Every slide in such a box: that is the deck.
    return out.length ? out : copies;
  }

  function isMarked(el) {
    var aria = el.getAttribute('aria-current');
    if (aria && aria !== 'false') return true;
    var data = el.getAttribute('data-active');
    if (data !== null && data !== 'false') return true;
    for (var i = 0; i < ACTIVE_CLASSES.length; i++) {
      if (el.classList.contains(ACTIVE_CLASSES[i])) return true;
    }
    return false;
  }

  function markedIndex(list) {
    var hit = -1;
    for (var i = 0; i < list.length; i++) {
      if (!isMarked(list[i])) continue;
      if (hit !== -1) return -1;
      hit = i;
    }
    return hit;
  }

  function shown(el) {
    var cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden' && parseFloat(cs.opacity) > 0.05;
  }

  function geometricIndex(list) {
    var vw = window.innerWidth;
    var vh = window.innerHeight;
    var best = -1;
    var bestArea = 0;
    for (var i = 0; i < list.length; i++) {
      if (!shown(list[i])) continue;
      var r = list[i].getBoundingClientRect();
      var w = Math.min(r.right, vw) - Math.max(r.left, 0);
      var h = Math.min(r.bottom, vh) - Math.max(r.top, 0);
      var area = w > 0 && h > 0 ? w * h : 0;
      if (area > bestArea + 1) {
        best = i;
        bestArea = area;
      }
    }
    return best;
  }

  function activeIndex(list) {
    list = list || slides();
    if (!list.length) return -1;
    var marked = markedIndex(list);
    if (marked >= 0) return marked;
    var seen = geometricIndex(list);
    return seen < 0 ? 0 : seen;
  }

  // `requestId`: of the `od:slide` this answers, if it had one.
  function reportState(force, requestId) {
    if (!deckAnnounced) return;
    var list = slides();
    if (!list.length) return;
    var active = activeIndex(list);
    if (!force && active === lastReported) return;
    if (active !== lastReported) movedAt = Date.now();
    lastReported = active;
    post('od:slide-state', {
      protocolVersion: PROTOCOL_VERSION,
      active: active,
      count: list.length,
      requestId: requestId
    });
  }

  // Returns whether the page took the key (`preventDefault`).
  function pressKey(key) {
    var target = document.activeElement || document.body || document.documentElement;
    var ev = new KeyboardEvent('keydown', { key: key, code: key, bubbles: true, cancelable: true });
    try {
      Object.defineProperty(ev, 'keyCode', { get: function () { return KEY_CODES[key]; } });
      Object.defineProperty(ev, 'which', { get: function () { return KEY_CODES[key]; } });
    } catch (_) {}
    var taken = !target.dispatchEvent(ev);
    target.dispatchEvent(new KeyboardEvent('keyup', { key: key, code: key, bubbles: true }));
    return taken;
  }

  // Polls until `done(index)` says stop or the timeout passes. Timers, not
  // animation frames: hidden frames throttle rAF to nothing. `timeoutMs` may
  // be a function. The time is up once two looks in a row say so: after the
  // page was held up, this timer can come before one of the deck's that was
  // due in time.
  function waitFor(predicate, timeoutMs, then) {
    var start = Date.now();
    var up = false;
    (function tick() {
      var idx = activeIndex();
      var over = Date.now() - start > (typeof timeoutMs === 'function' ? timeoutMs() : timeoutMs);
      if (predicate(idx) || (over && up)) {
        then(idx);
        return;
      }
      up = over;
      later(tick, 16);
    })();
  }

  function waitStable(then) {
    var last = -2;
    var stable = 0;
    waitFor(function (idx) {
      stable = idx === last ? stable + 1 : 0;
      last = idx;
      return stable >= 4;
    }, 1500, then);
  }

  // Brings `el` to the top-left of its document by scrolling only that
  // document's own boxes. scrollIntoView would also scroll the host page
  // around the frame, e.g. the thumbnail rail to whichever thumb moved last.
  // Every box up to the viewport counts, `body` too: with `html` not
  // overflow-visible, `body` is a scroll box of its own. Jumps are instant
  // even under `scroll-behavior: smooth`, so the next read sees the slide.
  // `open`: only where the user can scroll, by box and by direction (many
  // pages that scroll down clip sideways).
  function scrollWithin(el, open) {
    var boxes = open ? /auto|scroll/ : /auto|scroll|hidden/;
    var viewport = document.scrollingElement || document.documentElement;
    for (var box = el.parentElement; box && box !== viewport && box !== document.documentElement; box = box.parentElement) {
      if (box.scrollHeight <= box.clientHeight && box.scrollWidth <= box.clientWidth) continue;
      var overflow = getComputedStyle(box);
      if (!boxes.test(overflow.overflowX + overflow.overflowY)) continue;
      var r = el.getBoundingClientRect();
      var b = box.getBoundingClientRect();
      var x = !open || boxes.test(overflow.overflowX);
      var y = !open || boxes.test(overflow.overflowY);
      box.scrollTo({
        left: box.scrollLeft + (x ? r.left - b.left - box.clientLeft : 0),
        top: box.scrollTop + (y ? r.top - b.top - box.clientTop : 0),
        behavior: 'instant'
      });
    }
    var rect = el.getBoundingClientRect();
    var free = function (side) {
      return !open || ![document.documentElement, document.body].some(function (root) {
        return root && /hidden|clip/.test(getComputedStyle(root)[side]);
      });
    };
    window.scrollBy({
      left: free('overflowX') ? rect.left : 0,
      top: free('overflowY') ? rect.top : 0,
      behavior: 'instant'
    });
  }

  // Presses `key` and waits for the slide to change, up to `limit(what)` ms.
  // `what` the page did so far: `silent` (nothing), `step` (a change inside
  // a slide), `mark` (a change of a slide's own element), `aside` (a change
  // elsewhere) or `scroll`. `then`
  // gets the slide now showing and what the press did: `step`, a change
  // inside a slide (a bullet that comes in); `aside`, a change elsewhere by
  // a page that took the key (its counter); `taken` (`preventDefault`);
  // `what`; and `ms`, how long it took. After a step a command that waits goes at once.
  function pressAndWait(key, limit, then) {
    var cur = activeIndex();
    var start = Date.now();
    var changed = false;
    var inSlide = false;
    var within = false;
    var scrolled = false;
    var watch = null;
    if (typeof MutationObserver === 'function') {
      watch = new MutationObserver(function (records) {
        changed = true;
        for (var i = 0; i < records.length; i++) {
          var el = records[i].target;
          if (el.nodeType !== 1) el = el.parentElement;
          var slide = el && el.closest(SLIDE_SELECTOR);
          if (!slide) continue;
          inSlide = true;
          within = within || slide !== el;
        }
      });
      watch.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    }
    var onScroll = function () {
      scrolled = true;
    };
    document.addEventListener('scroll', onScroll, { capture: true, passive: true });
    var taken = pressKey(key);
    // Only what the key's own handlers change, in them or in microtasks: a
    // page that animates changes on its own, frame by frame.
    if (watch) {
      later(function () {
        watch.disconnect();
      });
    }
    var what = function () {
      if (scrolled) return 'scroll';
      if (inSlide) return within ? 'step' : 'mark';
      return changed ? 'aside' : 'silent';
    };
    waitFor(function (idx) {
      return idx !== cur || (moves.length > 0 && inSlide);
    }, function () {
      return limit(what());
    }, function (idx) {
      document.removeEventListener('scroll', onScroll, true);
      then(idx, { step: inSlide, aside: changed && taken && !inSlide, taken: taken, what: what(), ms: Date.now() - start });
    });
  }

  // Waits until `el` holds still on the screen, or `over(index)`.
  function waitRest(el, over, then) {
    var still = 0;
    var last = null;
    waitFor(function (idx) {
      var r = el.getBoundingClientRect();
      var now = r.left + ' ' + r.top;
      still = now === last ? still + 1 : 0;
      last = now;
      return still >= 10 || over(idx);
    }, SCROLL_MS, then);
  }

  // Presses arrows, all in one go, until the deck's own number is `target`:
  // only the scroll of the last one is seen. One arrow away and one back
  // when the number is there already, and the page is not.
  function countTo(target, count) {
    var n = target - own.at;
    if (n === 0) {
      var up = target + 1 < count;
      pressKey(up ? 'ArrowRight' : 'ArrowLeft');
      pressKey(up ? 'ArrowLeft' : 'ArrowRight');
    }
    for (var i = Math.abs(n); i > 0; i--) pressKey(n > 0 ? 'ArrowRight' : 'ArrowLeft');
    own.at = target;
  }

  // Home or End, when it is the target or, on a deck that takes one key at
  // a time (`busy`), the shorter way there.
  function edgeKey(cur, target, count, busy) {
    var last = count - 1;
    if (target === 0) return 'Home';
    if (target === last) return 'End';
    var nearer = Math.min(target, last - target) + 1;
    if (!busy || nearer >= Math.abs(target - cur)) return null;
    return target < last - target ? 'Home' : 'End';
  }

  // Moves the deck to `target` with the keys it understands. The first and
  // last slide have a key of their own (Home, End), but many decks listen
  // to the arrows alone (#694): the two take turns until one works.
  // `oneStep` (next, prev): one arrow that works is the whole move, as the
  // user's own press, though it may be a step inside the slide. The walk
  // stops early once `move.over`.
  function drive(move, target, count, oneStep, then) {
    var isEnd = target === 0 || target === count - 1;
    var turn = isEnd && !oneStep ? 'edge' : 'arrow';
    // Kinds of key not pressed yet.
    var left = isEnd ? 2 : 1;
    var hears = keyed.hears;
    // An arrow did nothing on a deck that hears keys.
    var busy = false;
    // The kind of key that did nothing in full, until one works.
    var ignored = null;
    // An arrow did nothing, and not because the deck was busy: it may still
    // come, and one more would be a slide too far.
    var held = false;
    // When Home and End got their time alone on a busy deck.
    var probed = 0;
    var closest = Infinity;
    var stuck = 0;
    var began = Date.now();
    var quietSince = began;
    // The deck's number was brought to the target once in this command.
    var counted = false;
    if (own.at === null) own.at = activeIndex();
    if (own.counts && own.at !== activeIndex() && activeIndex() !== target) recount();
    else press();

    // Brings the deck's own number to the target, and the page with it.
    // Where that does not work out, the arrows go on one by one from the
    // slide that shows, to the target: `oneStep` holds no more.
    function recount() {
      var from = activeIndex();
      counted = true;
      oneStep = false;
      countTo(target, count);
      // On the target already it may be on its way past it.
      waitFor(function (idx) {
        return idx !== from || idx === target || move.over;
      }, STEP_TIMEOUT_MS, function () {
        waitRest(slides()[target], function () {
          return move.over;
        }, function (idx) {
          own.at = move.over ? null : idx;
          movedAt = quietSince = Date.now();
          press();
        });
      });
    }

    // An arrow moved the page from slide `cur`, where the deck's own number
    // was another (`own.at`): did the deck go on from the slide that showed,
    // or from its number? The first slide on a smooth scroll's way does not
    // tell, so `then` gets the last one, and whether the deck counts. Two
    // slides past the next one say it before the scroll ends.
    function whichWay(cur, way, then) {
      var next = Math.max(0, Math.min(count - 1, own.at + way));
      var round = (own.at + way + count) % count;
      var past = function (idx) {
        return (idx - cur) * way > 2 && (next - idx) * way >= 0;
      };
      waitRest(slides()[target], function (idx) {
        return move.over || past(idx);
      }, function (idx) {
        var counts = !move.over && idx !== cur + way && (past(idx) || idx === next || idx === round);
        own.at = move.over ? null : past(idx) ? next : idx;
        then(idx, counts);
      });
    }

    function press() {
      var cur = activeIndex();
      if (cur === target || move.over) {
        then();
        return;
      }
      var quiet = Date.now() - quietSince;
      if (stuck > MAX_STUCK || Date.now() - began > WALK_MS ||
          (left <= 0 && quiet >= (hears ? BUSY_MS : STEP_TIMEOUT_MS))) {
        showSlide(target, !hears);
        then();
        return;
      }
      var edge = edgeKey(cur, target, count, busy);
      var kind = edge ? turn : 'arrow';
      // The arrows work, Home and End are not known to. Taking turns is no
      // use on a deck that any key keeps busy, one it does not hear too:
      // Home could be the first key after each wait. So Home or End is
      // pressed alone for a while, once for the deck, then the arrows alone.
      var probing = false;
      if (edge && keyed.speed.arrow !== undefined && keyed.speed.edge === undefined) {
        if (busy && !oneStep && !keyed.noEdge) {
          if (!probed) probed = quietSince = Date.now();
          probing = Date.now() - probed < BUSY_MS / 2;
          if (probing) {
            kind = 'edge';
          } else {
            keyed.noEdge = true;
            quietSince = Date.now();
            quiet = 0;
          }
        }
        if (oneStep || keyed.noEdge) kind = 'arrow';
      }
      var arrow = kind === 'arrow';
      if (arrow && held) {
        waitFor(function (idx) {
          return idx !== cur;
        }, (hears ? BUSY_MS : STEP_TIMEOUT_MS) - quiet, function (idx) {
          left = 0;
          if (idx === cur) {
            press();
            return;
          }
          held = false;
          hears = keyed.hears = true;
          movedAt = quietSince = Date.now();
          if (oneStep) then();
          else press();
        });
        return;
      }
      var idle = Date.now() - movedAt > LATE_MS;
      if (!arrow) movedAt = Date.now();
      var speed = keyed.speed[kind];
      var full = arrow && speed !== undefined ? LATE_MS : STEP_TIMEOUT_MS;
      // Home and End are known to work: on a busy deck they are pressed
      // alone for a while, not to walk it slide by slide.
      var alone = probing || (!arrow && speed !== undefined && quiet < BUSY_MS / 2);
      // In full before another key: a deck that answers late, or on one
      // slide later than on the others, would take that one too. Less only
      // where the deck showed that no slide comes after what the key did,
      // and never for Next and Previous.
      var limit = function (what) {
        if (what === 'silent' && !arrow && speed === undefined && hears && keyed.tried.edge) {
          return alone ? ARROW_MS : EDGE_MS;
        }
        var shown = what === 'silent' ? keyed.locks : keyed.still[kind + ' ' + what];
        if (oneStep || !shown || speed === undefined) return full;
        return Math.min(full, Math.max(ARROW_MS, speed * 3));
      };
      left--;
      pressAndWait(arrow ? (target > cur ? 'ArrowRight' : 'ArrowLeft') : edge, limit, function (idx, did) {
        if (!arrow || idx === cur || own.at === cur || own.at === null || counted) {
          landed(idx, did);
          return;
        }
        whichWay(cur, target > cur ? 1 : -1, function (at, counts) {
          if (counts) {
            own.counts = hears = keyed.hears = true;
            recount();
          } else {
            landed(at, did);
          }
        });
      });

      function landed(idx, did) {
        var moved = idx !== cur;
        if (moved && !move.over) own.at = idx;
        keyed.tried[kind] = true;
        if (moved) {
          hears = keyed.hears = true;
          keyed.speed[kind] = Math.max(speed || 0, did.ms);
          keyed.locks = keyed.locks || ignored === kind;
          ignored = null;
          held = false;
          movedAt = Date.now();
        } else if (did.what === 'silent' && arrow && idle && !keyed.locks) {
          held = true;
        } else if (did.ms >= (arrow ? LATE_MS : STEP_TIMEOUT_MS)) {
          if (did.what === 'silent') ignored = kind;
          else if (did.what !== 'scroll') keyed.still[kind + ' ' + did.what] = true;
        }
        // Something in a slide hears the key (a chart, a page's carousel)
        // and no arrow has moved this deck: a page that scrolls is scrolled.
        if (!moved && did.step && keyed.speed[kind] === undefined) {
          byScroll(function () {
            pressed(idx, moved, did, kind, alone);
          });
        } else {
          pressed(idx, moved, did, kind, alone);
        }
      }
    }

    // Goes on from a press that left the deck on `idx`.
    function pressed(idx, moved, did, kind, alone) {
      var arrow = kind === 'arrow';
      if (arrow && oneStep && (moved || did.step)) {
        then();
        return;
      }
      // The deck says it moved (its counter), and shows the same slide:
      // its own scroll does not work here (`replit-deck`), or it keeps
      // its steps elsewhere.
      if (!moved && did.aside) {
        showSlide(target, false);
        if (oneStep) {
          then();
          return;
        }
      }
      if (moved || (arrow && (did.step || did.aside))) {
        hears = true;
        quietSince = Date.now();
        var gap = Math.abs(target - idx);
        stuck = gap < closest ? 0 : stuck + 1;
        closest = Math.min(closest, gap);
        // Busy again after this move: Home or End gets the next chance.
        if (busy) turn = 'edge';
        press();
        return;
      }
      hears = hears || did.taken;
      busy = busy || (arrow && hears);
      if (alone) {
        press();
        return;
      }
      turn = arrow ? 'edge' : 'arrow';
      // The key does nothing, and the page scrolls: no other key needed.
      byScroll(press);
    }

    // Scrolls to the target, or, when the page does not get there, goes on
    // with `otherwise`.
    function byScroll(otherwise) {
      var back = scrollPage(target);
      if (!back) {
        otherwise();
        return;
      }
      waitFor(function (at) {
        return at === target;
      }, SCROLLED_MS, function (at) {
        if (at === target) {
          press();
          return;
        }
        back();
        otherwise();
      });
    }
  }

  // Scrolls to a slide that the user could scroll to as well, and returns
  // what scrolls back, or null when nothing moved. A box or page that clips
  // (`hidden`) is left alone: a deck moves such a strip itself, and would
  // not know.
  function scrollPage(target) {
    var el = slides()[target];
    if (!el) return null;
    var boxes = [];
    for (var box = el.parentElement; box; box = box.parentElement) {
      boxes.push({ el: box, left: box.scrollLeft, top: box.scrollTop });
    }
    try {
      scrollWithin(el, true);
    } catch (_) {}
    var moved = boxes.filter(function (b) {
      return b.el.scrollLeft !== b.left || b.el.scrollTop !== b.top;
    });
    if (!moved.length) return null;
    return function () {
      moved.forEach(function (b) {
        b.el.scrollTo({ left: b.left, top: b.top, behavior: 'instant' });
      });
    };
  }

  // Shows a slide the deck's keys did not reach: scrolls to it and, in a
  // deck that hears no key (`deaf`) and marks the slide that shows, moves
  // the mark there, as the export does. A deck with keys keeps its own.
  function showSlide(target, deaf) {
    var list = slides();
    if (!list[target]) return;
    try {
      scrollWithin(list[target]);
    } catch (_) {}
    if (!deaf || markedIndex(list) < 0 || activeIndex(list) === target) return;
    ACTIVE_CLASSES.forEach(function (name) {
      var used = list.some(function (el) {
        return el.classList.contains(name);
      });
      if (!used) return;
      list.forEach(function (el, i) {
        touch(el, 'class', function () { el.classList.toggle(name, i === target); });
      });
    });
  }

  function navigate(action, index, requestId) {
    if (!deckAnnounced || !slides().length) return;
    var oneStep = action === 'next' || action === 'prev';
    if (action === 'go') {
      if (typeof index !== 'number' || !isFinite(index)) return;
    } else if (!oneStep && action !== 'first' && action !== 'last') return;
    driving++;
    var move = { action: action, index: index, requestId: requestId, over: false };
    if (!oneStep) {
      // A slide named outright makes the commands before it void.
      owed = owed.concat(moves);
      moves = [];
      if (moving) moving.over = true;
    } else if (moves.length) {
      // One Next or Previous waits, not each of an arrow key held down: the
      // deck would go on long after the key is up.
      owed.push(move);
      return;
    }
    moves.push(move);
    if (moving) return;
    // The deck is where the commands before this one left it: said now, not
    // with where this one leads.
    settled();
    nextMove();
  }

  function nextMove() {
    moving = moves.shift() || null;
    if (!moving) {
      answer();
      return;
    }
    var move = moving;
    var list = slides();
    var last = list.length - 1;
    var cur = activeIndex(list);
    var target;
    if (move.action === 'next') target = cur + 1;
    else if (move.action === 'prev') target = cur - 1;
    else if (move.action === 'first') target = 0;
    else if (move.action === 'last') target = last;
    else target = Math.floor(move.index);
    target = Math.max(0, Math.min(last, target));
    drive(move, target, list.length, move.action === 'next' || move.action === 'prev', function () {
      owed.push(move);
      nextMove();
    });
  }

  // Answers the commands done once the deck holds still, not on the way of
  // a newer one: that slide is none anyone asked for.
  function answer() {
    waitStable(function () {
      if (!moving) settled();
    });
  }

  function settled() {
    var due = owed;
    owed = [];
    due.forEach(function (move) {
      driving--;
      reportState(true, move.requestId);
    });
  }

  // A change while the window is hidden is read once it shows (#389).
  var observeLater = false;
  var observeTimer = 0;
  function observeDeck() {
    if (document.hidden) {
      observeLater = true;
      return;
    }
    if (driving || observeTimer) return;
    observeTimer = later(function () {
      observeTimer = 0;
      if (!driving) {
        waitStable(function () {
          if (!driving) reportState(false);
        });
      }
    }, 30);
  }

  // Inside a slide: a change there (a deck animating its content with
  // inline styles, GSAP and the like) moves no slide. Reading where the
  // deck is after each one measured every slide many times a second (#389).
  function insideSlide(el) {
    for (var p = el.parentElement; p; p = p.parentElement) {
      if (p.matches(SLIDE_SELECTOR)) return true;
    }
    return false;
  }

  function onDeckMutations(records) {
    for (var i = 0; i < records.length; i++) {
      var target = records[i].target;
      if (!target || target.nodeType !== 1 || !insideSlide(target)) {
        observeDeck();
        return;
      }
    }
  }

  function announceDeck() {
    if (deckAnnounced) return;
    var list = slides();
    if (!list.length || !looksLikeDeck(list)) return;
    deckAnnounced = true;
    own.at = activeIndex(list);
    post('od:deck-ready', {
      protocolVersion: PROTOCOL_VERSION,
      capabilities: ['absolute-navigation', 'state-events'],
      count: list.length
    });
    reportState(true);
    document.addEventListener('scroll', observeDeck, { capture: true, passive: true });
    document.addEventListener('click', observeDeck, true);
    document.addEventListener('transitionend', observeDeck, true);
    document.addEventListener('visibilitychange', function () {
      if (!document.hidden && observeLater) {
        observeLater = false;
        observeDeck();
      }
    });
    if (typeof MutationObserver === 'function') {
      new MutationObserver(onDeckMutations).observe(document.documentElement, {
        subtree: true,
        attributes: true,
        attributeFilter: ['class', 'aria-current', 'data-active', 'hidden', 'style']
      });
    }
  }

  // Bubble phase on window: runs after the deck's own handlers.
  window.addEventListener('keydown', function (e) {
    if (e.key === 'Escape') {
      post('od:esc', {});
      return;
    }
    if (e.isTrusted && deckAnnounced) observeDeck();
  });

  // ---------------------------------------------------------------------
  // New-window links: the desktop app refuses any navigation off the app,
  // this frame's included, and opens no new window itself (QA-061), so a
  // `target="_blank"` web link did nothing there (QA-054). The bridge names
  // the link to the host, which hands it to the system browser on desktop
  // (a browser opens its own tab). Only a real click the page left alone,
  // keyed: a page script can neither fake the click nor post the message.
  // A ⌘ / Ctrl-click opens any web link, as in a browser (QA-063); the
  // page's `window.open` counts only in its handler of a real click or key
  // (QA-061). A link or a handler inside a web component's (open) shadow
  // root counts the same.
  // ---------------------------------------------------------------------
  function webAddress(href) {
    return /^https?:\/\//i.test(href) ? href : null;
  }

  // The link the click went to: the nearest `a[href]` on the event's
  // composed path, so one inside a shadow root is found too (`target` is
  // the shadow host by the time the event reaches the window).
  var linkOf = (function () {
    try {
      var call = Function.prototype.call;
      var pathOf = Function.prototype.bind.call(call, Event.prototype.composedPath);
      var matchesOf = Function.prototype.bind.call(call, Element.prototype.matches);
      return function (e) {
        var path = pathOf(e);
        for (var i = 0; i < path.length; i++) {
          var n = path[i];
          if (n && n.nodeType === 1 && matchesOf(n, 'a[href]')) return n;
        }
        return null;
      };
    } catch (_) {
      return function (e) {
        var el = e.target;
        while (el && el.nodeType !== 1) el = el.parentNode;
        return el && el.closest ? el.closest('a[href]') : null;
      };
    }
  })();

  function newWindowLink(e) {
    if (!e.isTrusted || e.defaultPrevented || e.button !== 0) return null;
    if (e.shiftKey || e.altKey) return null;
    var a = linkOf(e);
    if (!a || a.hasAttribute('download')) return null;
    var newTab = e.metaKey || e.ctrlKey;
    if (!newTab && String(a.getAttribute('target')).toLowerCase() !== '_blank') return null;
    return webAddress(a.href);
  }

  // The press: the user's own click, tap or key in this frame, which lets
  // the page's `window.open` (or a `_blank` link) open one tab, as a
  // browser's popup blocker allows, however many of its events
  // (`pointerup`, `mouseup`, `click`; `keydown`, `keyup`) the page handles;
  // a held key's repeats open none. No press, no tab. One object and one
  // table (`odPress.transition`), with no DOM: bridges/press.test.mjs runs
  // it in node against random event sequences.
  //
  // state       event (trusted)                         next state
  // (any)       pointerdown (a touch's: the primary),   armed, a new id
  //             touchstart (one finger, no touch's
  //             pointerdown before it), keydown (not
  //             a repeat)
  // armed       its last event: `keyup` for a key;      ended (`endedBy`)
  //             `click`, `auxclick`, `pointercancel`,
  //             `dragend`, a mouse's `pointerup` or a
  //             touch's `touchend` for a pointer; a
  //             dialog that took focus
  // ended       an event the same input brings          ended, `endedBy` that event
  //             straight after `endedBy` (FOLLOWS)
  // armed       window.open in an event that opens      spent: one tab
  // ended       … in `endedBy` itself                   spent: one tab
  // ended       … in any other event                    spent: no tab
  // armed/ended focus leaves the frame, outside a       spent: no tab
  //             native call
  // armed/ended a `_blank` link's click                 held-by-link
  // held-by-link window.open in that same click         spent: one tab (the page's)
  // held-by-link dispatch over, the page left the link  spent: the link's tab
  // held-by-link dispatch over, the page cancelled it   armed / ended again for a
  //             (`settle`)                              key with no newer press and
  //                                                     no blur since; else spent
  // spent       anything                                spent
  //
  // Whether the press is over is read as it is spent, from the events
  // themselves, not from a timer set when it ended: a page that queues
  // thousands of short tasks holds such a timer back, and the user's input
  // still runs between them (a stray `keyup` in WebKit). So input that comes
  // in between closes the press: a key let go between a touch's `touchend`
  // and its `click`, which can come tasks later, or between a mouse's
  // `pointerup` and `click`, leaves that `click` opening nothing. A touch
  // press ends with the first `touchend` in this frame: a tap's `click` (if
  // any) comes after it, tasks later, but with nothing of the user's in
  // between; a finger that comes down while another is on the screen here
  // arms nothing (one touch, one press, however many fingers). Every object
  // the table reads or makes has all its fields as its own, so no getter a
  // page put on `Object.prototype` is consulted.
  // od-press:begin
  var odPress = (function () {
    var setOf = function (names) {
      var set = Object.create(null);
      for (var i = 0; i < names.length; i++) set[names[i]] = true;
      return set;
    };
    // The events whose handlers' `window.open` counts.
    var OPENS = setOf(['click', 'auxclick', 'mouseup', 'pointerup', 'touchend', 'keydown', 'keyup']);
    // The events that end a pointer's press (a touch's `pointerup` does not).
    var POINTER_ENDS = setOf(['click', 'auxclick', 'pointercancel', 'dragend', 'pointerup']);
    // What one input brings straight after an end: a mouse's `mouseup` and
    // `click` or `auxclick` after its `pointerup`, a Space key's `click`
    // after its `keyup`, a tap's `mouseup` and `click` after its `touchend`
    // (a page that cancels a tap's `pointerdown` gets its `click` with no
    // `mouseup`), the control's `click` a `<label>` passes on after its own.
    var FOLLOWS = Object.create(null);
    FOLLOWS.pointerup = setOf(['mouseup', 'click', 'auxclick']);
    FOLLOWS.mouseup = setOf(['click', 'auxclick']);
    FOLLOWS.keyup = setOf(['click']);
    FOLLOWS.click = setOf(['click']);
    FOLLOWS.touchend = setOf(['mouseup', 'click']);
    // `endedBy` of a press a dialog ended outside any event.
    var ENDED = { ended: true };

    var press = function (p, state, endedBy, endedType, link) {
      return {
        id: p.id,
        kind: p.kind,
        touch: p.touch,
        state: state,
        endedBy: endedBy,
        endedType: endedType,
        blursAt: p.blursAt,
        link: link
      };
    };
    var as = function (p, state) {
      return press(p, state, p.endedBy, p.endedType, state === 'held-by-link' ? p.link : null);
    };
    // `held`: the press a `_blank` link holds (still `press` unless a newer
    // one came); `last`: the last trusted input event; `touching`: a touch
    // armed by its `pointerdown` has not ended, so its `touchstart` arms no
    // second press (a key's press in between would otherwise get a tab of
    // its own on the touch's events, and the touch one more).
    var make = function (cur, held, blurs, last, ids, touching) {
      return { press: cur, held: held, blurs: blurs, last: last, ids: ids, touching: touching };
    };
    var world = function (s, cur, held) {
      return make(cur, held, s.blurs, s.last, s.ids, s.touching);
    };
    var out = function (armed, spent, id, open, restored) {
      return { armed: armed, spent: spent, id: id, open: open, restored: restored };
    };
    var NOTHING = out(false, false, 0, false, false);
    var result = function (s, o) {
      return { s: s, out: o };
    };
    var live = function (p) {
      return p !== null && (p.state === 'armed' || p.state === 'ended');
    };
    var ended = function (p, ev, type) {
      return press(p, p.state === 'armed' ? 'ended' : p.state, ev, type, p.link);
    };

    function input(s, type, f) {
      if (f.trusted !== true) return result(s, NOTHING);
      var p = s.press;
      if (p !== null && p.endedBy !== null && s.last === p.endedBy) {
        var after = FOLLOWS[p.endedType];
        if (after !== undefined && after[type] === true) p = press(p, p.state, f.ev, type, p.link);
      }
      if (type === 'pointerdown' || type === 'touchstart' || type === 'keydown') {
        return arm(make(p, s.held, s.blurs, f.ev, s.ids, s.touching), type, f);
      }
      var kind = type === 'keyup' ? 'key' : POINTER_ENDS[type] === true && !(type === 'pointerup' && f.touch) ? 'pointer' : null;
      var ends = p !== null && p.endedBy === null && (kind !== null ? p.kind === kind : type === 'touchend' && p.touch);
      var touching = s.touching && type !== 'touchend' && !(type === 'pointercancel' && f.touch);
      return result(make(ends ? ended(p, f.ev, type) : p, s.held, s.blurs, f.ev, s.ids, touching), NOTHING);
    }

    function arm(s, type, f) {
      if (type === 'keydown' && f.repeat) return result(s, NOTHING);
      var touch = type === 'touchstart' || (type === 'pointerdown' && f.touch);
      if (type === 'touchstart' && (f.fingers !== 1 || s.touching)) return result(s, NOTHING);
      if (touch && type === 'pointerdown' && !f.primary) return result(s, NOTHING);
      var id = s.ids + 1;
      var p = {
        id: id,
        kind: type === 'keydown' ? 'key' : 'pointer',
        touch: touch,
        state: 'armed',
        endedBy: null,
        endedType: '',
        blursAt: s.blurs,
        link: null
      };
      return result(make(p, s.held, s.blurs, s.last, id, type === 'pointerdown' ? touch : s.touching), out(true, false, id, false, false));
    }

    // `spend`: the page's window.open of a web address; `link`: a `_blank`
    // link's click. In the event being dispatched (`f.ev`, null outside one).
    function spend(s, type, f) {
      var p = s.press;
      if (f.selectMode === true) {
        return result(world(s, live(p) ? as(p, 'spent') : p, s.held), NOTHING);
      }
      var ev = f.ev;
      if (ev === null || f.trusted !== true || OPENS[f.type] !== true) return result(s, NOTHING);
      if ((f.type === 'keydown' || f.type === 'keyup') && f.repeat) return result(s, NOTHING);
      if (live(p) && p.endedBy !== null && ev !== p.endedBy) p = as(p, 'spent');
      if (live(p)) {
        if (type === 'link') {
          var held = press(p, 'held-by-link', p.endedBy, p.endedType, ev);
          return result(world(s, held, held), out(false, p.kind, p.id, false, false));
        }
        return result(world(s, as(p, 'spent'), s.held), out(false, p.kind, p.id, false, false));
      }
      var h = s.held;
      if (type === 'spend' && h !== null && h.link === ev) {
        var cur = p !== null && p.id === h.id ? as(p, 'spent') : p;
        return result(world(s, cur, null), out(false, 'link', h.id, false, false));
      }
      return result(world(s, p, s.held), NOTHING);
    }

    // Dispatch of the held link's click is over.
    function settle(s, f) {
      var h = s.held;
      if (h === null || h.link !== f.ev) return result(s, NOTHING);
      var p = s.press;
      var mine = p !== null && p.id === h.id;
      if (!f.prevented) {
        return result(world(s, mine ? as(p, 'spent') : p, null), out(false, false, h.id, true, false));
      }
      if (mine && p.kind === 'key' && p.blursAt === s.blurs) {
        var back = as(p, p.endedBy === null ? 'armed' : 'ended');
        return result(world(s, back, null), out(false, false, h.id, false, true));
      }
      return result(world(s, mine ? as(p, 'spent') : p, null), NOTHING);
    }

    // The next state and what to do, for an event `type` with `facts`.
    function transition(s, type, f) {
      var p = s.press;
      if (type === 'blur') {
        var cur = !f.inNative && live(p) ? as(p, 'spent') : p;
        return result(make(cur, s.held, s.blurs + 1, s.last, s.ids, s.touching), NOTHING);
      }
      if (type === 'dialog-blurred') {
        if (p === null || p.endedBy !== null) return result(s, NOTHING);
        var by = f.ev === null ? ENDED : f.ev;
        return result(world(s, ended(p, by, f.ev === null ? '' : f.type), s.held), NOTHING);
      }
      if (type === 'spend' || type === 'link') return spend(s, type, f);
      if (type === 'settle') return settle(s, f);
      if (type === 'nested-spend') {
        return result(world(s, live(p) ? as(p, 'spent') : p, s.held), NOTHING);
      }
      return input(s, type, f);
    }

    // Every field the table reads, so none is looked up on a prototype.
    // `flag` is `inNative` for `blur`, `selectMode` for `spend` and `link`,
    // `prevented` for `settle`.
    function facts(ev, type, trusted, repeat, touch, primary, fingers, flag) {
      return {
        ev: ev,
        type: type,
        trusted: trusted,
        repeat: repeat,
        touch: touch,
        primary: primary,
        fingers: fingers,
        inNative: flag,
        selectMode: flag,
        prevented: flag
      };
    }

    return {
      initial: function () {
        return make(null, null, 0, null, 0, false);
      },
      transition: transition,
      facts: facts,
      // A press that has not ended and opened nothing yet.
      armed: function (s) {
        return s.press !== null && s.press.state === 'armed';
      }
    };
  })();
  // od-press:end

  // Inside the native `window.open`, where WebKit runs timers, or a native
  // dialog (`alert`, `confirm`, `prompt`), which can take focus from the
  // app's window: the link's own open waits till it returns, and its
  // `blur` keeps the press for the rest of the handler; a dialog that took
  // focus ends the press once it returns (its key's `keyup` fell on the
  // dialog).
  var inNative = 0;
  var press = odPress.initial();
  var pressStep = function (type, facts) {
    var r = odPress.transition(press, type, facts);
    press = r.s;
    return r.out;
  };
  var timer = Function.prototype.bind.call(setTimeout, window);
  // What the page's window.open spent: 'key' or 'pointer' (the press),
  // 'link' (the press a link held); false when none.
  var spendGesture = function () {
    return false;
  };
  // A `_blank` link's click takes the press (true when it did) until the
  // dispatch is over; then `settleLink` says whether the link opens.
  var holdForLink = function () {
    return false;
  };
  var settleLink = function () {
    return false;
  };
  var endPress = function () {};
  // Around a native call: no event is being dispatched inside it, as far
  // as the page's window.open goes (WebKit runs the page's timers there).
  var enterNative = function () {};
  var leaveNative = function () {};
  // A nested copy's press, named to the bridge above over its port (see
  // "Nested srcdoc frames").
  var notePress = function () {};
  // In the bridge above: takes a press from a nested frame (true when
  // taken, null while this window has not seen its activation yet), and
  // spends it for a link that frame names (true when it may open).
  var pressNested = function () {
    return false;
  };
  var spendNested = function () {
    return false;
  };
  // Before this window's native `window.open`, which can spend the
  // activation a nested frame's press is still on its way with.
  var noteOpen = function () {};
  // A press arms at the first listener of the window, so the page cannot
  // stop it. Not `navigator.userActivation`: a click on the host (the
  // reload button, a file) can activate the frame too, and a page's timer
  // then opened the browser on load. Nor `window.event`: a handler inside
  // a shadow root does not set it. The event being dispatched is the
  // innermost one the window's first capture listener saw whose dispatch
  // is not over (`eventPhase` 0 once it is). `setTimeout` and prototypes
  // are the page's to replace, so what the check uses is taken now, before
  // any page script runs; `isTrusted` is unforgeable.
  (function () {
    try {
      var bind = Function.prototype.bind;
      var callOf = function (fn) {
        return bind.call(Function.prototype.call, fn);
      };
      var getterOf = function (proto, name) {
        return callOf(Object.getOwnPropertyDescriptor(proto, name).get);
      };
      var typeOf = getterOf(Event.prototype, 'type');
      var phaseOf = getterOf(Event.prototype, 'eventPhase');
      var repeatOf = getterOf(KeyboardEvent.prototype, 'repeat');
      var pointerTypeOf = getterOf(PointerEvent.prototype, 'pointerType');
      var primaryOf = getterOf(PointerEvent.prototype, 'isPrimary');
      var facts = odPress.facts;
      // Fingers on the screen after a touch event; none without touch events.
      var fingersOf = function () {
        return 0;
      };
      try {
        var touchesOf = getterOf(TouchEvent.prototype, 'touches');
        var lengthOf = getterOf(TouchList.prototype, 'length');
        fingersOf = function (e) {
          return lengthOf(touchesOf(e));
        };
      } catch (_) {}
      // The frame tree's user activation, which a press in a nested frame
      // gives this window too, and whether a tab has opened on it already:
      // one activation, one tab, whichever frame opens it. A press here
      // starts a new one; so does the activation running out (a few
      // seconds after the last press), seen by polling. Without the API a
      // nested frame's link needs a press here.
      var activeNow = null;
      try {
        var ua = navigator.userActivation;
        if (ua) activeNow = bind.call(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(ua), 'isActive').get, ua);
      } catch (_) {
        activeNow = null;
      }
      // The nested frame whose press holds the next tab, till when: taken
      // as the press comes, while the activation is fresh, since the
      // frame's own window.open can spend the activation (the app denies
      // the window it asks for) before its link reaches this window. As
      // long as an activation lasts in Chromium.
      var now = bind.call(performance.now, performance);
    } catch (_) {
      // No such getters: the page's window.open opens nothing.
      return;
    }
    var activationSpent = false;
    var watching = false;
    var pressFrom = null;
    var pressUntil = 0;
    // When this window's own native window.open last ran on a live
    // activation (WebKit spends it there, the app denying the window):
    // a nested press that comes within a second was on it.
    var openedActiveAt = -Infinity;
    noteOpen = function () {
      if (activeNow && activeNow()) openedActiveAt = now();
    };
    var spendActivation = function () {
      activationSpent = true;
      if (!activeNow || watching) return;
      watching = true;
      timer(function poll() {
        if (activationSpent && activeNow()) return timer(poll, 250);
        activationSpent = false;
        watching = false;
      }, 250);
    };

    // The events being dispatched, innermost last (a `<label>`'s click
    // dispatches its control's inside its own), and NATIVE for a native
    // call. A finished one is dropped when next looked at.
    var NATIVE = {};
    var stack = Object.create(null);
    var depth = 0;
    var settled = function () {
      while (depth > 0) {
        var top = stack[depth - 1];
        if (top === NATIVE || phaseOf(top) !== 0) return;
        stack[--depth] = null;
      }
    };
    var currentEvent = function () {
      settled();
      var top = depth > 0 ? stack[depth - 1] : null;
      return top === NATIVE ? null : top;
    };
    enterNative = function () {
      settled();
      stack[depth++] = NATIVE;
    };
    leaveNative = function () {
      settled();
      if (depth > 0 && stack[depth - 1] === NATIVE) stack[--depth] = null;
    };

    var track = function (type) {
      var key = type === 'keydown' || type === 'keyup';
      var pointer = type === 'pointerdown' || type === 'pointerup' || type === 'pointercancel';
      return function (e) {
        settled();
        stack[depth++] = e;
        var trusted = e.isTrusted === true;
        var out = pressStep(type, facts(
          e,
          type,
          trusted,
          trusted && key ? repeatOf(e) : false,
          trusted && pointer ? pointerTypeOf(e) === 'touch' : false,
          trusted && pointer ? primaryOf(e) : true,
          trusted && type === 'touchstart' ? fingersOf(e) : 0,
          false
        ));
        if (out.armed) {
          activationSpent = false;
          notePress();
        }
      };
    };
    ['pointerdown', 'keydown', 'keyup', 'click', 'auxclick', 'pointercancel', 'dragend', 'pointerup', 'mouseup'].forEach(function (type) {
      window.addEventListener(type, track(type), true);
    });
    ['touchstart', 'touchend'].forEach(function (type) {
      window.addEventListener(type, track(type), { capture: true, passive: true });
    });
    // Focus leaving the frame takes the end of the press with it (Tab out:
    // its keyup falls on the host).
    window.addEventListener('blur', function (e) {
      if (e.target !== window) return;
      pressStep('blur', facts(null, 'blur', true, false, false, true, 0, inNative > 0));
    }, true);
    // A dialog that took focus ends the press: the handler that showed it
    // may still spend it, nothing after.
    endPress = function () {
      var ev = currentEvent();
      pressStep('dialog-blurred', facts(ev, ev === null ? '' : typeOf(ev), true, false, false, true, 0, false));
    };

    var spendIn = function (type) {
      var ev = currentEvent();
      var trusted = ev !== null && ev.isTrusted === true;
      var t = trusted ? typeOf(ev) : '';
      var repeat = trusted && (t === 'keydown' || t === 'keyup') ? repeatOf(ev) : false;
      var out = pressStep(type, facts(ev, t, trusted, repeat, false, true, 0, selectMode === true));
      if (out.spent === 'key' || out.spent === 'pointer') spendActivation();
      return out.spent;
    };
    spendGesture = function () {
      return spendIn('spend');
    };
    holdForLink = function () {
      return spendIn('link') !== false;
    };
    // A cancelled link gives a key's press back: Enter's `keyup` is still
    // to come. Not once focus has left the frame since the key went down
    // (a dialog in the link's own handler), nor over a newer press.
    settleLink = function (e, prevented) {
      var out = pressStep('settle', facts(e, 'click', true, false, false, true, 0, prevented));
      if (out.restored) activationSpent = false;
      return out.open;
    };
    // A press in the frame while focus is there, on an activation no tab
    // has opened on yet (without the API, while a press here holds).
    pressNested = function (frame) {
      if (selectMode) return false;
      if (activeNow ? activationSpent : !odPress.armed(press)) return false;
      if (activeNow && !activeNow() && now() - openedActiveAt > 1000) return null;
      pressFrom = frame;
      pressUntil = now() + 5000;
      return true;
    };
    spendNested = function (frame) {
      if (selectMode || pressFrom !== frame || now() > pressUntil) return false;
      pressFrom = null;
      pressStep('nested-spend', facts(null, '', true, false, false, true, 0, false));
      spendActivation();
      return true;
    };
  })();

  function openLink(href) {
    if (NESTED) sendUp(href);
    else postKeyed({ type: 'od:open-link', key: EDIT_KEY, href: href });
  }

  // A window listener the page adds after this one runs after it, so
  // whether the page cancelled the click is read once dispatch is over;
  // till then the link holds the press: a page listener may open a tab of
  // its own instead, in the same event, and the link then opens none.
  window.addEventListener('click', function (e) {
    if (!CAN_OPEN) return;
    var href = newWindowLink(e);
    if (!href || !holdForLink()) return;
    timer(function settle() {
      if (inNative) return timer(settle);
      if (settleLink(e, e.defaultPrevented === true)) openLink(href);
    });
  });

  var nativeOpen = window.open;
  if (typeof nativeOpen === 'function') {
    // The press is spent before the native call: WebKit runs timers
    // inside it.
    window.open = function (url) {
      var href = null;
      if (CAN_OPEN && url != null && String(url) !== '') {
        try {
          href = webAddress(new URL(String(url), document.baseURI).href);
        } catch (_) {}
      }
      var spent = href !== null && spendGesture();
      var opened;
      noteOpen();
      inNative++;
      enterNative();
      try {
        opened = nativeOpen.apply(this, arguments);
      } finally {
        inNative--;
        leaveNative();
      }
      if (spent) openLink(href);
      return opened;
    };
  }
  ['alert', 'confirm', 'prompt'].forEach(function (name) {
    var nativeDialog = window[name];
    if (typeof nativeDialog !== 'function') return;
    window[name] = function () {
      var before = press.blurs;
      inNative++;
      enterNative();
      try {
        return nativeDialog.apply(this, arguments);
      } finally {
        inNative--;
        leaveNative();
        if (press.blurs !== before) endPress();
      }
    };
  });

  // ---------------------------------------------------------------------
  // Nested srcdoc frames (QA-065): a design's own `<iframe srcdoc>` has a
  // window of its own and, in the app, a fresh opaque origin (it inherits
  // the design frame's sandbox), so the bridge cannot reach its document
  // and a `_blank` link there did nothing. The bridge puts a copy of
  // itself at the very start of each such `srcdoc`, marked
  // `data-od-nested`. The copy keeps the same rules in that window (a real
  // press, the page left the click alone, one press one tab) and names the
  // link over a MessageChannel port the bridge above hands it on the
  // srcdoc's load, the first after the srcdoc was set; a later load (the
  // frame sent elsewhere) gets none. The copy takes the first port, in its
  // window's first message listener, so the frame's own scripts never hold
  // it; nothing else the frame posts counts. The bridge above still checks
  // for itself, as the press starts: the copy names each press over the
  // port before the page's listeners run, and the bridge above takes it
  // only while focus is in that frame, not while picking an element for a
  // comment, and on a user activation no tab has opened on yet
  // (`pressNested`). A link that frame names then spends that press, and
  // the activation with it, shared with the bridge's own press
  // (`spendNested`): one activation, one tab, across the frames; no press,
  // no tab. The page reads its srcdoc back without the copy. A frame the
  // bridge missed (in a shadow root) gets no port and opens nothing, as
  // before. Everything the port decision reads is taken now, before any
  // page script.
  // ---------------------------------------------------------------------
  var upPort = null;
  var sendUp = function () {};
  (function () {
    if (!CAN_OPEN || !SOURCE) return;
    try {
      var bind = Function.prototype.bind;
      var callOf = function (fn) {
        return bind.call(Function.prototype.call, fn);
      };
      var getterOf = function (proto, name) {
        return callOf(Object.getOwnPropertyDescriptor(proto, name).get);
      };
      var dataOf = getterOf(MessageEvent.prototype, 'data');
      var sourceOf = getterOf(MessageEvent.prototype, 'source');
      var portsOf = getterOf(MessageEvent.prototype, 'ports');
      var targetOf = getterOf(Event.prototype, 'target');
      var stopNow = callOf(Event.prototype.stopImmediatePropagation);
      var portPost = callOf(MessagePort.prototype.postMessage);
      var portClose = callOf(MessagePort.prototype.close);
      var setOnMessage = callOf(Object.getOwnPropertyDescriptor(MessagePort.prototype, 'onmessage').set);
      var Channel = MessageChannel;
      var port1Of = getterOf(MessageChannel.prototype, 'port1');
      var port2Of = getterOf(MessageChannel.prototype, 'port2');
      var winPost = callOf(window.postMessage);
      var localNameOf = getterOf(Element.prototype, 'localName');
      var getAttr = callOf(Element.prototype.getAttribute);
      var setAttr = callOf(Element.prototype.setAttribute);
      var contentWindowOf = getterOf(HTMLIFrameElement.prototype, 'contentWindow');
      var activeOf = bind.call(Object.getOwnPropertyDescriptor(Document.prototype, 'activeElement').get, document);
      var sliceOf = callOf(String.prototype.slice);
      var portOf = new WeakMap();
      // Frames whose srcdoc was set (or that came in with one) since their
      // last load: that load is the srcdoc's.
      var freshOf = new WeakMap();
      var mapGet = callOf(WeakMap.prototype.get);
      var mapSet = callOf(WeakMap.prototype.set);
      var Observer = MutationObserver;
      var observe = callOf(MutationObserver.prototype.observe);
    } catch (_) {
      return;
    }

    // The very first thing in the srcdoc, nothing the page wrote before
    // it (a regex for the page's own prolog read `<!-->` and `--!>` unlike
    // the parser). A srcdoc document is in standards mode whatever its
    // doctype; this one keeps `document.doctype`, the page's own after it
    // is ignored. Split so this source never holds a script tag.
    var TAG = '<!doctype html><scr' + 'ipt data-od-nested>' + SOURCE + '</scr' + 'ipt>';

    function hasCopy(doc) {
      return typeof doc === 'string' && doc.length >= TAG.length && sliceOf(doc, 0, TAG.length) === TAG;
    }

    // The page reads back the srcdoc it wrote, not the copy: a page that
    // keeps the attribute in step with its own (if it differs, set it)
    // would load the frame again and again.
    function bare(doc) {
      return hasCopy(doc) ? sliceOf(doc, TAG.length) : doc;
    }
    try {
      var srcdocProp = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'srcdoc');
      var srcdocOf = callOf(srcdocProp.get);
      Object.defineProperty(HTMLIFrameElement.prototype, 'srcdoc', {
        get: function () {
          return bare(srcdocOf(this));
        },
        set: srcdocProp.set,
        enumerable: srcdocProp.enumerable,
        configurable: true
      });
      Element.prototype.getAttribute = function getAttribute(name) {
        return bare(getAttr(this, name));
      };
    } catch (_) {}

    function isFrame(el) {
      try {
        return localNameOf(el) === 'iframe';
      } catch (_) {
        return false;
      }
    }

    // Setting srcdoc (or inserting a frame with one) loads it anew.
    function addCopy(el) {
      if (!isFrame(el)) return;
      var doc = getAttr(el, 'srcdoc');
      if (doc === null) return;
      mapSet(freshOf, el, true);
      if (!hasCopy(doc)) setAttr(el, 'srcdoc', TAG + doc);
    }

    function addCopies(node) {
      if (!node || node.nodeType !== 1) return;
      addCopy(node);
      if (typeof node.querySelectorAll !== 'function') return;
      var all = node.querySelectorAll('iframe[srcdoc]');
      for (var i = 0; i < all.length; i++) addCopy(all[i]);
    }

    observe(new Observer(function (records) {
      for (var i = 0; i < records.length; i++) {
        var r = records[i];
        if (r.type === 'attributes') addCopy(r.target);
        else for (var j = 0; j < r.addedNodes.length; j++) addCopies(r.addedNodes[j]);
      }
    }), document, { subtree: true, childList: true, attributes: true, attributeFilter: ['srcdoc'] });

    // A press, taken while focus is in its frame. Its activation can reach
    // this window after the message does (Chromium runs a sandboxed frame
    // in a process of its own): looked for again for up to 200 ms, and the
    // frame's link waits for it meanwhile.
    var pressWait = null;
    var heldHref = null;
    function takePress(frame, tries) {
      var got = activeOf() === frame ? pressNested(frame) : false;
      if (got === null && tries < 8) {
        pressWait = frame;
        return timer(function () {
          takePress(frame, tries + 1);
        }, 25);
      }
      if (pressWait !== frame) return;
      pressWait = null;
      var href = heldHref;
      heldHref = null;
      if (href) openNested(frame, href);
    }

    function openNested(frame, href) {
      if (activeOf() === frame && spendNested(frame)) openLink(href);
    }

    // A press, or a link to open on it.
    function fromNested(frame, data) {
      if (activeOf() !== frame || !data) return;
      if (data.press === true) {
        if (pressWait !== frame) heldHref = null;
        return takePress(frame, 0);
      }
      var href = typeof data.href === 'string' ? webAddress(data.href) : null;
      if (!href) return;
      if (pressWait === frame) heldHref = href;
      else openNested(frame, href);
    }

    // A frame's load: a fresh port for the document it now shows, if that
    // document starts with the copy. `load` reaches the document, not the
    // window, and this listener is its first.
    document.addEventListener('load', function (e) {
      if (e.isTrusted !== true) return;
      var frame = targetOf(e);
      if (!isFrame(frame)) return;
      var old = mapGet(portOf, frame);
      if (old) {
        mapSet(portOf, frame, null);
        try {
          portClose(old);
        } catch (_) {}
      }
      // A later load is a navigation away from the srcdoc (the frame's own
      // or the page's): whatever document it shows gets no port.
      var fresh = mapGet(freshOf, frame) === true;
      mapSet(freshOf, frame, false);
      if (!fresh || !hasCopy(getAttr(frame, 'srcdoc'))) return;
      var win = contentWindowOf(frame);
      if (!win) return;
      var channel = new Channel();
      var mine = port1Of(channel);
      setOnMessage(mine, function (m) {
        fromNested(frame, dataOf(m));
      });
      mapSet(portOf, frame, mine);
      try {
        winPost(win, { type: 'od:nested-port' }, '*', [port2Of(channel)]);
      } catch (_) {}
    }, true);

    if (!NESTED) return;
    // The copy: the first port from the parent is the bridge's.
    window.addEventListener('message', function (e) {
      var data = dataOf(e);
      if (!data || data.type !== 'od:nested-port') return;
      stopNow(e);
      if (upPort || sourceOf(e) !== host) return;
      var ports = portsOf(e);
      if (ports && ports.length) upPort = ports[0];
    }, true);
    sendUp = function (href) {
      if (upPort) portPost(upPort, { href: href });
    };
    // Each press, as it starts (before the page's own listeners run). A
    // touch's activation comes with its end.
    notePress = function () {
      if (upPort) portPost(upPort, { press: true });
    };
    window.addEventListener('touchend', function (e) {
      if (e.isTrusted === true) notePress();
    }, { capture: true, passive: true });
  })();
  // A nested copy does nothing more.
  if (NESTED) return;

  // ---------------------------------------------------------------------
  // Selection: hover and click elements for comments and edit mode. Elements
  // are named by the nearest `data-od-id`, else by a structural selector.
  // ---------------------------------------------------------------------
  var selectMode = false;
  // Edit mode: pick the element under the pointer, not the nearest
  // `data-od-id` around it (its text is what the user wants to edit;
  // `selectorFor` still names it from that `data-od-id`).
  var selectExact = false;
  var hovered = null;
  var overlay = null;

  var SVG_NS = 'http://www.w3.org/2000/svg';

  function odTarget(el) {
    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {
      if (n.hasAttribute('data-od-id')) return n;
    }
    return el && el.nodeType === 1 ? el : null;
  }

  function pickTarget(el) {
    if (!selectExact) return odTarget(el);
    return el && el.nodeType === 1 ? wholeIcon(el) : null;
  }

  // A press in an icon is on one of its shapes: the whole `svg` is meant.
  // HTML in a `foreignObject` is its own.
  function wholeIcon(el) {
    var svg = null;
    for (var n = el; n && n.nodeType === 1 && n.namespaceURI === SVG_NS; n = n.parentElement) {
      if (n.localName === 'foreignObject') break;
      if (n.localName === 'svg') svg = n;
    }
    return svg || el;
  }

  function quoteAttr(v) {
    return '"' + String(v).replace(/\\/g, '\\\\').replace(/"/g, '\\"') + '"';
  }

  // `plain`: from `html` down, whatever has a `data-od-id`.
  function selectorFor(el, plain) {
    var parts = [];
    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {
      if (!plain && n.hasAttribute('data-od-id')) {
        parts.unshift('[data-od-id=' + quoteAttr(n.getAttribute('data-od-id')) + ']');
        break;
      }
      if (n === document.documentElement) {
        parts.unshift('html');
        break;
      }
      var nth = 1;
      for (var s = n.previousElementSibling; s; s = s.previousElementSibling) {
        if (s.tagName === n.tagName) nth++;
      }
      parts.unshift(n.tagName.toLowerCase() + ':nth-of-type(' + nth + ')');
    }
    return parts.join(' > ');
  }

  // The path of `rec` in the source, or null: it is `selectorFor`'s on a
  // page with no script whose tags are all closed. `plain`: as there.
  function sourceSelector(rec, plain) {
    var parts = [];
    for (var r = rec; r; ) {
      if (!plain && r.id !== null) {
        parts.unshift('[data-od-id=' + quoteAttr(r.id) + ']');
        break;
      }
      if (!r.step) return null;
      parts.unshift(r.step);
      if (r === rootRec) break;
      r = sourceParent(r);
      if (!r) return null;
    }
    return parts.join(' > ');
  }

  // The record of what `rec` is in, in the source, or null.
  function sourceParent(rec) {
    return (rec.up === 'body' ? bodyRec : rec.up === 'head' ? headRec : rec.up === 'html' ? rootRec : byNumber[rec.up]) || null;
  }

  // The element where the page had `rec` as it loaded, in the one its
  // parent is now.
  function whereWas(rec) {
    if (rec.el.isConnected) return rec.el;
    var above = rec.parent ? whereWas(rec.parent) : null;
    var nth = 0;
    for (var c = above && above.firstElementChild; c; c = c.nextElementSibling) {
      if (c.tagName.toLowerCase() === rec.tag && ++nth === rec.nth) return c;
    }
    return null;
  }

  // Each element of the source by its paths there.
  function sources() {
    if (bySource) return bySource;
    var map = Object.create(null);
    sharedIds = Object.create(null);
    (function walk(rec) {
      if (rec.id !== null && map[named(rec.id)]) sharedIds[rec.id] = true;
      [sourceSelector(rec), sourceSelector(rec, true)].forEach(function (path) {
        if (path && !map[path]) map[path] = rec.el;
      });
      Object.keys(rec.kids).forEach(function (k) { walk(rec.kids[k]); });
    })(rootRec);
    bySource = map;
    return map;
  }

  // The record of `el`, or of what the page had at its place as it loaded.
  function sourceAt(el) {
    var rec = recOf.get(el);
    if (rec) return rec;
    var above = el.parentElement ? sourceAt(el.parentElement) : null;
    if (!above) return null;
    var nth = 1;
    for (var s = el.previousElementSibling; s; s = s.previousElementSibling) {
      if (s.tagName === el.tagName) nth++;
    }
    return above.kids[el.tagName.toLowerCase() + ':' + nth] || null;
  }

  // Whether `el` has the start tag that `rec` was loaded with, but for what
  // the bridge set.
  function sameTag(el, rec) {
    if (el.tagName !== rec.el.tagName) return false;
    var names = Object.keys(rec.attrs);
    for (var i = 0; i < el.attributes.length; i++) names.push(el.attributes[i].name);
    return names.every(function (name) {
      var now = el.getAttribute(name);
      return now === (name in rec.attrs ? rec.attrs[name] : null) || (name in rec.ours && now === rec.ours[name]);
    });
  }

  // The same, with each element in it: an image has no text that tells it
  // from another, nor has a box with only an image in it.
  function asLoaded(el, rec) {
    if (!sameTag(el, rec)) return false;
    var seen = Object.create(null);
    var kids = 0;
    for (var c = el.firstElementChild; c; c = c.nextElementSibling) {
      var tag = c.tagName.toLowerCase();
      if (UNMARKED.test(tag.toUpperCase())) continue;
      seen[tag] = (seen[tag] || 0) + 1;
      var kid = rec.kids[tag + ':' + seen[tag]];
      if (!kid || !asLoaded(c, kid)) return false;
      kids++;
    }
    return kids === Object.keys(rec.kids).length;
  }

  function only(selector) {
    var all = document.querySelectorAll(selector);
    return all.length === 1 ? all[0] : null;
  }

  function named(id) {
    return '[data-od-id=' + quoteAttr(id) + ']';
  }

  // The one rule for an element that a script made (#704): it is the source's
  // only if that one is gone, was at its place or has its `data-od-id`, and
  // had the same start tag. The daemon then asks for the same text, and that
  // no other element of the source has both. All else is the script's. Its
  // record, or null. `madeAgain` is the way back.
  function remadeOf(el) {
    if (recOf.has(el)) return null;
    var id = el.getAttribute('data-od-id');
    var own = id !== null && only(named(id)) === el ? sources()[named(id)] : null;
    var rec = own ? recOf.get(own) : sourceAt(el);
    return rec && !rec.el.isConnected && asLoaded(el, rec) ? rec : null;
  }

  // The element that is `rec` again, or null.
  function madeAgain(rec) {
    var el = (rec.id !== null && only(named(rec.id))) || whereWas(rec);
    return el && remadeOf(el) === rec ? el : null;
  }

  // Whether another element of the page is like `el`, which is `rec` again.
  function hasTwin(el, rec) {
    var text = plainText(el);
    return [].some.call(document.getElementsByTagName(el.tagName), function (o) {
      return o !== el && sameTag(o, rec) && plainText(o) === text;
    });
  }

  // The name edit mode gives `el`, which every write goes by: its path in
  // the source, wherever a script put it; for an element that a script made,
  // its path in the page and a mark that says so.
  function editSelector(el) {
    if (!MARKED || !rootRec) return selectorFor(el);
    var rec = recOf.get(el);
    if (rec) return ownPath(rec) || selectorFor(el, true) + MADE;
    var again = remadeOf(el);
    var was = again && sourceSelector(again, true);
    return was ? was + REMADE : selectorFor(el, true) + MADE;
  }

  // What the host tells `el` by, for as long as it is that element: a script
  // that makes it again changes its name, not its key. A path in the source
  // from the nearest `data-od-id`, or from the root when another element of
  // the source has that one too; the name of one that a script made. All keys
  // from one `data-od-id` go the same way, so the key of an element starts
  // with the key of each one around it: the host tells by it what is in what.
  function editKey(el) {
    var rec = MARKED && rootRec ? recOf.get(el) || remadeOf(el) : null;
    return (rec && ownPath(rec)) || editSelector(el);
  }

  // The path of `rec` in the source that is of no other element: not by a
  // `data-od-id` that two of them have (a card copied), which the daemon
  // refuses.
  function ownPath(rec) {
    var from = rec;
    while (from && from.id === null) from = sourceParent(from);
    sources();
    return sourceSelector(rec, !!from && !!sharedIds[from.id]);
  }

  // The key of the element that a message of the host is about.
  function keyIn(data) {
    return String(data.element == null ? data.selector || '' : data.element);
  }

  var CODE_TAGS = /^(SCRIPT|STYLE|TEMPLATE|NOSCRIPT)$/;

  // The element's text as the source reads it: no script or style code,
  // nothing of the bridge's own UI. Whitespace collapsed, capped.
  function plainText(el) {
    var out = '';
    (function walk(n) {
      for (var c = n.firstChild; c; c = c.nextSibling) {
        if (c.nodeType === 3) {
          out += c.nodeValue;
        } else if (c.nodeType === 1 && !CODE_TAGS.test(c.tagName.toUpperCase()) &&
            !c.hasAttribute('data-od-bridge-ui')) {
          walk(c);
        }
      }
    })(el);
    return out.replace(/\s+/g, ' ').trim().slice(0, 160);
  }

  // The text as laid out, for a label: blocks apart (QA-060), where
  // `plainText` runs them together as the source check reads them.
  function labelText(el) {
    var text = '';
    try {
      text = el.innerText || '';
    } catch (_) {}
    return String(text).replace(/\s+/g, ' ').trim().slice(0, 160);
  }

  function describe(el) {
    var r = el.getBoundingClientRect();
    return {
      odId: el.getAttribute('data-od-id'),
      selector: selectExact ? editSelector(el) : selectorFor(el),
      element: selectExact ? editKey(el) : null,
      tag: el.tagName.toLowerCase(),
      text: plainText(el),
      rect: { x: r.left, y: r.top, width: r.width, height: r.height }
    };
  }

  var overlayOn = null;

  function showOverlay(el) {
    overlayOn = el;
    if (!overlay) {
      overlay = document.createElement('div');
      overlay.setAttribute('data-od-bridge-ui', '');
      overlay.style.cssText =
        'position:fixed;pointer-events:none;z-index:2147483647;box-sizing:border-box;' +
        'border:2px solid #2563eb;background:rgba(37,99,235,.08);border-radius:2px;display:none';
      document.documentElement.appendChild(overlay);
    }
    if (!el) {
      overlay.style.display = 'none';
      return;
    }
    var r = el.getBoundingClientRect();
    overlay.style.left = r.left + 'px';
    overlay.style.top = r.top + 'px';
    overlay.style.width = r.width + 'px';
    overlay.style.height = r.height + 'px';
    overlay.style.display = 'block';
  }

  function setSelectMode(on, exact) {
    selectMode = !!on;
    selectExact = !!on && !!exact;
    hovered = null;
    showOverlay(null);
  }

  document.addEventListener('mousemove', function (e) {
    if (!selectMode || editing || onHandle(e.target)) return;
    var el = pickTarget(e.target);
    if (!el || el === hovered || el === overlay) return;
    hovered = el;
    showOverlay(el);
    post('od:hover', describe(el));
  }, { capture: true, passive: true });

  document.addEventListener('mouseleave', function () {
    if (!selectMode || editing) return;
    hovered = null;
    showOverlay(null);
  }, true);

  document.addEventListener('scroll', function () {
    if (selectMode) showOverlay(editing ? editing.el : hovered);
  }, { capture: true, passive: true });

  function pick(el) {
    var picked = describe(el);
    picked.label = labelText(el);
    post('od:select', picked);
  }

  // Edit mode has its own click (`onEditPress`).
  document.addEventListener('click', function (e) {
    if (!selectMode || editMode) return;
    var el = pickTarget(e.target);
    if (!el) return;
    e.preventDefault();
    e.stopPropagation();
    pick(el);
  }, true);

  // ---------------------------------------------------------------------
  // Locate: where stored comment selectors are now. The last request is
  // answered again after scroll and resize, so host pins follow reflow.
  // ---------------------------------------------------------------------
  var MAX_LOCATE = 500;
  var locating = null;
  var locateQueued = false;

  function locate() {
    if (!locating) return;
    post('od:located', {
      items: locating.map(function (it) {
        var el = null;
        try {
          el = document.querySelector(String(it.selector));
        } catch (_) {}
        if (!el) return { id: it.id, rect: null };
        var r = el.getBoundingClientRect();
        return {
          id: it.id,
          rect: { x: r.left, y: r.top, width: r.width, height: r.height },
          text: plainText(el)
        };
      })
    });
  }

  function queueLocate() {
    if (!locating || locateQueued) return;
    locateQueued = true;
    requestAnimationFrame(function () {
      locateQueued = false;
      locate();
    });
  }

  document.addEventListener('scroll', queueLocate, { capture: true, passive: true });
  window.addEventListener('resize', queueLocate);

  // ---------------------------------------------------------------------
  // Mark: the host's chosen element (a comment in its list, a layer in
  // manual edit) scrolled into view and outlined until the next mark.
  // ---------------------------------------------------------------------
  var marked = null;
  var markBox = null;

  function drawMark() {
    drawCards();
    drawSpaces();
    if (!markBox) return;
    if (!marked || !marked.isConnected) {
      markBox.style.display = 'none';
      return;
    }
    var r = marked.getBoundingClientRect();
    markBox.style.left = r.left + 'px';
    markBox.style.top = r.top + 'px';
    markBox.style.width = r.width + 'px';
    markBox.style.height = r.height + 'px';
    markBox.style.display = 'block';
  }

  // Whether `el` holds Find's match `text`, the bytes of the source it
  // matched (#563): the selector Find takes from the source can name
  // another element when the page's parser moved one. Its text holds the
  // match (entities read as the page reads them), or its markup does (a
  // match in a start tag: a class name). Case and runs of white space do
  // not count, as Find's match ignores case.
  function holdsMatch(el, text) {
    var fold = function (s) {
      return String(s).replace(/\s+/g, ' ').toLowerCase();
    };
    var want = fold(text).trim();
    if (!want) return true;
    var read = '';
    try {
      // A template's content is inert: no image loads, no script runs.
      var t = document.createElement('template');
      t.innerHTML = String(text);
      read = fold(t.content.textContent || '').trim();
    } catch (_) {}
    if (read && fold(el.textContent || '').indexOf(read) !== -1) return true;
    var html = '';
    try {
      html = el.outerHTML || '';
    } catch (_) {}
    return fold(html).indexOf(want) !== -1;
  }

  // `text`: Find's match, which the element must hold, else none is
  // outlined (no outline rather than a wrong one).
  function mark(selector, scroll, text) {
    marked = selector ? (editMode ? findEdited(selector) : find(selector)) : null;
    if (marked && text != null && !holdsMatch(marked, text)) marked = null;
    if (!marked) {
      cardsMarked = [];
      setSpaces(null);
    }
    if (!markBox) {
      markBox = document.createElement('div');
      markBox.setAttribute('data-od-bridge-ui', '');
      markBox.style.cssText =
        'position:fixed;pointer-events:none;z-index:2147483646;box-sizing:border-box;' +
        'border:2px solid #2a7560;border-radius:2px;display:none';
      document.documentElement.appendChild(markBox);
    }
    if (marked && scroll) {
      try {
        // Taller than the frame: its top, not its middle (QA-058).
        var tall = marked.getBoundingClientRect().height > window.innerHeight;
        marked.scrollIntoView({ block: tall ? 'start' : 'center', inline: 'nearest' });
      } catch (_) {}
    }
    if (watchMark) watchMark();
    drawMark();
  }

  document.addEventListener('scroll', drawMark, { capture: true, passive: true });
  window.addEventListener('resize', drawMark);

  // The other cards that change with the marked one (#696), each in a dashed
  // outline: [{ el, selector }], and their boxes.
  var cardsMarked = [];
  var cardBoxes = [];

  function markCards(items) {
    cardsMarked = (Array.isArray(items) ? items.slice(0, MAX_CARDS) : []).map(function (it) {
      return { el: null, selector: String((it && it.selector) || '') };
    });
    drawMark();
  }

  // The bridge's own box `css` on top of the page, which no page style reaches.
  function ownBox(css) {
    var box = document.createElement('div');
    box.setAttribute('data-od-bridge-ui', '');
    box.style.cssText = css;
    return box;
  }

  function drawCards() {
    while (cardBoxes.length < cardsMarked.length) {
      cardBoxes.push(document.documentElement.appendChild(ownBox(
        'position:fixed;pointer-events:none;z-index:2147483645;box-sizing:border-box;' +
        'border:2px dashed #2a7560;border-radius:2px;display:none')));
    }
    cardBoxes.forEach(function (box, i) {
      var card = cardsMarked[i];
      if (card && (!card.el || !card.el.isConnected)) card.el = findEdited(card.selector);
      if (!card || !card.el) {
        box.style.display = 'none';
        return;
      }
      var r = card.el.getBoundingClientRect();
      box.style.left = r.left + 'px';
      box.style.top = r.top + 'px';
      box.style.width = r.width + 'px';
      box.style.height = r.height + 'px';
      box.style.display = 'block';
    });
  }

  // ---------------------------------------------------------------------
  // Space above and below the picked section (#696): a band for each with its
  // size, and a handle on it to drag. The band that changes is darker. The
  // page keeps no value: the host hears where the pointer is, says where the
  // drag stops, and shows it as a preview. Down is more space for both: the
  // edge that moves goes along with the pointer.
  // ---------------------------------------------------------------------
  var SPACE_COLOR = '42,117,96';
  var MIN_DRAG = 3;
  var spaces = null; // { selector, key, el, words: { side: word }, scale }
  var spaceParts = null; // side -> { band, label, handle }
  var spaceDrag = null; // { side, pointer, y, from, moved }

  function onHandle(target) {
    return !!spaceParts && !!target && target.nodeType === 1 && ['top', 'bottom'].some(function (side) {
      return spaceParts[side].handle.contains(target);
    });
  }

  function setSpaces(data) {
    var on = editMode && data && data.selector;
    if (spaceDrag && (!on || spaces.key !== keyIn(data))) endSpaceDrag('cancel');
    spaces = on ? {
      selector: String(data.selector), key: keyIn(data), el: null,
      words: { top: String(data.above || ''), bottom: String(data.below || '') },
      scale: Math.min(1, Math.max(0.2, +data.scale || 1))
    } : null;
    drawSpaces();
  }

  function makeSpaceParts() {
    spaceParts = {};
    ['top', 'bottom'].forEach(function (side) {
      var band = ownBox('position:fixed;pointer-events:none;z-index:2147483644;box-sizing:border-box;display:none');
      var label = ownBox('position:fixed;pointer-events:none;z-index:2147483646;box-sizing:border-box;display:none;' +
        'transform:translate(-50%,-50%);padding:0 .5em;border-radius:.3em;background:rgb(' + SPACE_COLOR + ');color:#fff;' +
        'font-family:ui-monospace,Menlo,Consolas,monospace;font-weight:600;line-height:1.6;white-space:nowrap');
      // The target is larger than the pill drawn in it.
      var handle = ownBox('position:fixed;pointer-events:auto;z-index:2147483647;box-sizing:border-box;display:none;' +
        'transform:translate(-50%,-50%);cursor:ns-resize;touch-action:none;user-select:none;-webkit-user-select:none');
      handle.setAttribute('data-od-space', side);
      handle.setAttribute('aria-hidden', 'true');
      handle.appendChild(ownBox('position:absolute;inset:28% 15%;box-sizing:border-box;border:solid rgb(' + SPACE_COLOR + ');' +
        'border-radius:99px;background:#fff;pointer-events:none'));
      [band, label, handle].forEach(function (box) { document.documentElement.appendChild(box); });
      spaceParts[side] = { band: band, label: label, handle: handle };
    });
  }

  // The side whose space changes, or changed last and is not saved.
  function changingSpace() {
    if (spaceDrag) return spaceDrag.side;
    var side = function (prop) { return prop === 'padding-top' ? 'top' : prop === 'padding-bottom' ? 'bottom' : null; };
    if (preview && preview.el === spaces.el && side(preview.prop)) return side(preview.prop);
    var own = overrides[spaces.key] ? overrides[spaces.key].props : {};
    return Object.keys(own).map(side).filter(Boolean).pop() || null;
  }

  function drawSpaces() {
    if (spaces && (!spaces.el || !spaces.el.isConnected)) spaces.el = findEdited(spaces.selector);
    if (!spaces || !spaces.el || !spaces.el.getClientRects().length) {
      if (spaceParts) ['top', 'bottom'].forEach(function (side) {
        ['band', 'label', 'handle'].forEach(function (part) { spaceParts[side][part].style.display = 'none'; });
      });
      return;
    }
    if (!spaceParts) makeSpaceParts();
    var el = spaces.el;
    var cs = getComputedStyle(el);
    var r = el.getBoundingClientRect();
    // As large as the page draws it, where a transform scales it.
    var k = spaceScale(el);
    var px = 1 / spaces.scale;
    var changing = changingSpace();
    ['top', 'bottom'].forEach(function (side) {
      var part = spaceParts[side];
      var name = side === 'top' ? 'Top' : 'Bottom';
      var size = parseFloat(cs['padding' + name]) || 0;
      var border = (parseFloat(cs['border' + name + 'Width']) || 0) * k;
      var high = size * k;
      var top = side === 'top' ? r.top + border : r.bottom - border - high;
      var alpha = side === changing ? [0.34, 0.75] : [0.12, 0.3];
      var line = 1.5 * px + 'px';
      part.band.style.cssText += ';display:block;left:' + r.left + 'px;top:' + top + 'px;width:' + r.width + 'px;height:' + high + 'px;' +
        'background:repeating-linear-gradient(135deg,rgba(' + SPACE_COLOR + ',' + alpha[1] + ') 0 ' + line + ',transparent ' + line + ' ' + 6 * px + 'px),' +
        'rgba(' + SPACE_COLOR + ',' + alpha[0] + ')';
      part.band.setAttribute('data-od-changing', String(side === changing));
      part.label.textContent = spaces.words[side] + ' ' + Math.round(size * 100) / 100;
      part.label.style.cssText += ';display:block;left:' + (r.left + r.width / 2) + 'px;top:' + (top + high / 2) + 'px;font-size:' + 11 * px + 'px;' +
        'opacity:' + (side === changing ? 1 : 0.8);
      // Where the space meets what is in the section. That edge of the space
      // below stays where it is: in a drag the handle goes along by itself.
      var edge = side === 'top' ? top + high : top;
      if (side === 'bottom' && spaceDrag && spaceDrag.side === side) edge += (size - spaceDrag.from) * k;
      part.handle.style.cssText += ';display:block;left:' + (r.left + r.width / 2) + 'px;top:' + edge + 'px;' +
        'width:' + 44 * px + 'px;height:' + 18 * px + 'px';
      part.handle.firstChild.style.borderWidth = line;
      // Beside the handle where the two would meet.
      if (high < 32 * px) part.label.style.left = r.left + r.width / 2 + 62 * px + 'px';
    });
  }

  function spaceScale(el) {
    return (el.offsetHeight && el.getBoundingClientRect().height / el.offsetHeight) || 1;
  }

  function tellSpaceDrag(state, value, fine) {
    postKeyed({
      type: 'od:space-drag', key: EDIT_KEY, selector: spaces.selector, element: spaces.key,
      side: spaceDrag.side, state: state, value: value, fine: !!fine
    });
  }

  function endSpaceDrag(state) {
    if (spaceDrag.moved) tellSpaceDrag(state, 0);
    spaceDrag = null;
    later(redrawOutlines);
  }

  // A press on a handle, or a drag from it: nothing else hears of it. True
  // when `e` was one.
  function onSpacePointer(e) {
    if (!editMode || !e.isTrusted || !spaces) return false;
    if (!spaceDrag && !onHandle(e.target)) return false;
    var mine = spaceDrag && e.pointerId === spaceDrag.pointer;
    e.stopImmediatePropagation();
    if (e.type !== 'touchstart' && e.type !== 'touchend') e.preventDefault();
    if (e.type === 'pointerdown' && !spaceDrag && e.button === 0 && e.isPrimary) {
      finishEdit();
      var side = spaceParts.top.handle.contains(e.target) ? 'top' : 'bottom';
      var cs = getComputedStyle(spaces.el);
      spaceDrag = {
        side: side, pointer: e.pointerId, y: e.clientY, moved: false, k: spaceScale(spaces.el),
        from: parseFloat(side === 'top' ? cs.paddingTop : cs.paddingBottom) || 0
      };
      // It goes on over the edge of the frame.
      try { spaceParts[side].handle.setPointerCapture(e.pointerId); } catch (_) {}
      drawSpaces();
    } else if (e.type === 'pointermove' && mine) {
      var by = e.clientY - spaceDrag.y;
      if (!spaceDrag.moved && Math.abs(by) * spaces.scale < MIN_DRAG) return true;
      spaceDrag.moved = true;
      tellSpaceDrag('move', Math.max(0, spaceDrag.from + by / spaceDrag.k), e.shiftKey);
    } else if (e.type === 'pointerup' && mine) {
      endSpaceDrag('end');
    } else if ((e.type === 'pointercancel' || e.type === 'lostpointercapture') && mine) {
      endSpaceDrag('cancel');
    }
    return true;
  }
  ['pointermove', 'pointercancel', 'lostpointercapture'].forEach(function (type) {
    window.addEventListener(type, onSpacePointer, true);
  });

  // Both outlines again, where their elements are now: a style tried, a text
  // or an image that came moved them (a transition: at each of its steps).
  function redrawOutlines() {
    drawMark();
    if (overlayOn && overlayOn.isConnected) showOverlay(overlayOn);
  }
  if (typeof ResizeObserver === 'function') {
    var outlineSizes = new ResizeObserver(redrawOutlines);
    var watchedMark = null;
    var watchMark = function () {
      if (watchedMark === marked) return;
      if (watchedMark) outlineSizes.unobserve(watchedMark);
      watchedMark = marked;
      if (marked) outlineSizes.observe(marked);
    };
    outlineSizes.observe(document.documentElement);
  }

  // ---------------------------------------------------------------------
  // Layers: the body's element tree for manual edit, depth first, without
  // code elements, line breaks, the bridge's UI and tiny visible boxes.
  // ---------------------------------------------------------------------
  var MAX_LAYERS = 400;
  var MAX_FONTS = 12;
  var MAX_LAYER_DEPTH = 12;

  function layerKind(el) {
    var tag = el.tagName.toUpperCase();
    if (tag === 'A') return 'link';
    if (tag === 'IMG') return 'image';
    return isTextOnly(el) ? 'text' : 'container';
  }

  // Also the fonts of the texts, the most used one first.
  function layers() {
    var out = [];
    var fonts = Object.create(null);
    (function walk(parent, depth, hiddenAbove) {
      for (var c = parent.firstElementChild; c && out.length < MAX_LAYERS; c = c.nextElementSibling) {
        var tag = c.tagName.toUpperCase();
        if (CODE_TAGS.test(tag) || tag === 'BR' || c.hasAttribute('data-od-bridge-ui')) continue;
        var cs = getComputedStyle(c);
        var hidden = hiddenAbove || cs.display === 'none' || cs.visibility === 'hidden' ||
          c.hasAttribute('hidden');
        var r = c.getBoundingClientRect();
        if (!hidden && !c.firstElementChild && (r.width < 4 || r.height < 4)) continue;
        if (!hidden && isTextOnly(c)) fonts[cs.fontFamily] = (fonts[cs.fontFamily] || 0) + 1;
        out.push({
          selector: editSelector(c),
          element: editKey(c),
          odId: c.getAttribute('data-od-id'),
          tag: tag.toLowerCase(),
          kind: layerKind(c),
          label: String(c.getAttribute('data-od-label') || c.getAttribute('aria-label') ||
            c.getAttribute('alt') || plainText(c)).slice(0, 42),
          depth: depth,
          hidden: hidden
        });
        if (depth < MAX_LAYER_DEPTH && tag !== 'SVG' && tag !== 'SELECT') walk(c, depth + 1, hidden);
      }
    })(document.body || document.documentElement, 0, false);
    var used = Object.keys(fonts).sort(function (a, b) { return fonts[b] - fonts[a]; }).slice(0, MAX_FONTS);
    postKeyed({ type: 'od:layers', key: EDIT_KEY, items: out, fonts: used });
  }

  // ---------------------------------------------------------------------
  // Snapshot: no real screenshot. Clone the DOM with computed styles inlined
  // and draw it through an SVG foreignObject. That SVG, drawn as an image, is
  // a document of its own that loads nothing (#550), and it has none of the
  // page's viewport (#551):
  // - images and CSS url()s go in as data URLs, read back through a CORS
  //   <img> (the CSP has no connect-src; the daemon lets the preview frame
  //   read its own files) and a canvas. One that cannot be read keeps its URL;
  // - ::before/::after with plain content become real elements, so rules
  //   from a <link> stylesheet (not loaded) still show; animations stop;
  // - the clone sits in a box the size of the viewport and is moved by its
  //   margin, not a transform: fixed elements stay on screen and sticky ones
  //   stick. A scrolled box inside the page is moved the same way;
  // - the root's background paints the whole box, as the canvas does;
  // - the PNG is drawn at devicePixelRatio (#554), as vectors: no viewBox,
  //   which WebKit draws blank with a foreignObject.
  // WebKit decodes a large image inside the SVG only once it is drawn, so
  // the first draw can miss it: the PNG is drawn again until it stops
  // changing. Everything ends by SNAPSHOT_BUDGET_MS, under the host's wait.
  // ---------------------------------------------------------------------
  var SNAPSHOT_MAX_NODES = 20000;
  var SNAPSHOT_BUDGET_MS = 3000; // od-ui SNAPSHOT_WAIT_MS is 4 s
  var SNAPSHOT_LOAD_MS = 2000;
  var SNAPSHOT_MAX_IMAGE = 4096;
  var SNAPSHOT_MAX_AREA = 1.5e8;
  var SKIP_TAGS = { SCRIPT: 1, NOSCRIPT: 1, TEMPLATE: 1 };
  // Elements without ::before/::after boxes.
  var NO_PSEUDO = /^(IMG|INPUT|TEXTAREA|SELECT|BR|HR|VIDEO|AUDIO|CANVAS|IFRAME|OBJECT|EMBED|svg)$/i;
  var CSS_URL_PROPS = [
    'background-image', 'border-image-source', 'mask-image', '-webkit-mask-image',
    'list-style-image'
  ];
  var CSS_URL_RE = /url\(\s*(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|([^)"'\s]*))\s*\)/g;
  var SVG_NS = 'http://www.w3.org/2000/svg';
  var XLINK_NS = 'http://www.w3.org/1999/xlink';
  var STOP_MOTION = 'animation:none!important;transition:none!important;';
  var PSEUDO_OFF =
    '[data-od-snap-pseudo~="before"]::before,[data-od-snap-pseudo~="after"]::after' +
    '{content:none!important}';

  function cssUnescape(s) {
    return s.replace(/\\([0-9a-fA-F]{1,6})\s?|\\([\s\S])/g, function (_, hex, ch) {
      if (!hex) return ch;
      var cp = parseInt(hex, 16);
      try {
        return String.fromCodePoint(cp);
      } catch (_) {
        return '�';
      }
    });
  }

  function absUrl(u) {
    try {
      return new URL(u, document.baseURI).href;
    } catch (_) {
      return '';
    }
  }

  // An image to read back as a data URL: `kind` 'i' for an element's own
  // picture (any size keeps its look), 'c' for a CSS image (its own size
  // matters: background-size auto, border-image-slice).
  function want(snap, url, kind, rect) {
    if (!url || /^data:/i.test(url)) return;
    var key = kind + ' ' + url;
    var w = snap.images[key];
    if (!w) {
      w = snap.images[key] = { url: url, kind: kind, w: 0, h: 0, data: null };
      snap.order.push(w);
    }
    if (rect) {
      w.w = Math.max(w.w, rect.width);
      w.h = Math.max(w.h, rect.height);
    }
  }

  function cssUrls(snap, value, rect) {
    if (!value || value.indexOf('url(') < 0) return;
    CSS_URL_RE.lastIndex = 0;
    var m;
    while ((m = CSS_URL_RE.exec(value))) {
      var raw = m[1] != null ? m[1] : m[2] != null ? m[2] : m[3];
      want(snap, absUrl(cssUnescape(raw)), 'c', rect);
    }
  }

  // Inherited colours that default to `currentcolor`, which a computed
  // style gives as the colour itself: written out, the element's own
  // ::before and ::first-letter would inherit that colour, not follow
  // their rule's `color` (#550 "★ NEW" in black).
  var CURRENT_COLOR = {
    '-webkit-text-fill-color': 1, '-webkit-text-stroke-color': 1, 'text-emphasis-color': 1,
    '-webkit-text-emphasis-color': 1, 'caret-color': 1
  };

  function styleText(snap, cs, rect, skip) {
    var css = '';
    var color = cs.getPropertyValue('color');
    for (var i = 0; i < cs.length; i++) {
      var p = cs[i];
      if (skip && skip[p]) continue;
      var v = cs.getPropertyValue(p);
      if (CURRENT_COLOR[p] && v === color) continue;
      css += p + ':' + v + ';';
    }
    for (var j = 0; j < CSS_URL_PROPS.length; j++) {
      cssUrls(snap, cs.getPropertyValue(CSS_URL_PROPS[j]), rect);
    }
    return css + STOP_MOTION;
  }

  // The text and pictures of a computed `content`, or null when it holds
  // what only the page's own rule can show (counters, quotes).
  function pseudoParts(el, content) {
    if (!content || content === 'none' || content === 'normal') return null;
    var re = /\s*(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|url\(\s*(?:"((?:[^"\\]|\\.)*)"|([^)"\s]*))\s*\)|attr\(\s*([-\w]+)\s*\))\s*/g;
    var parts = [];
    var at = 0;
    var m;
    while (at < content.length) {
      re.lastIndex = at;
      m = re.exec(content);
      if (!m || m.index !== at || !m[0]) return null;
      if (m[1] != null || m[2] != null) parts.push({ text: cssUnescape(m[1] != null ? m[1] : m[2]) });
      else if (m[3] != null || m[4] != null) {
        parts.push({ url: absUrl(cssUnescape(m[3] != null ? m[3] : m[4])) });
      } else parts.push({ text: el.getAttribute(m[5]) || '' });
      at = re.lastIndex;
    }
    return parts;
  }

  function clonePseudo(snap, src, dst, which) {
    var cs;
    try {
      cs = getComputedStyle(src, '::' + which);
    } catch (_) {
      return;
    }
    var parts = pseudoParts(src, cs && cs.getPropertyValue('content'));
    if (!parts || --snap.budget < 0) return;
    var span = document.createElement('span');
    span.setAttribute('style', styleText(snap, cs, null, { content: 1 }));
    for (var i = 0; i < parts.length; i++) {
      if (parts[i].url) {
        var img = document.createElement('img');
        img.setAttribute('src', parts[i].url);
        want(snap, parts[i].url, 'i', null);
        span.appendChild(img);
      } else if (parts[i].text) {
        span.appendChild(document.createTextNode(parts[i].text));
      }
    }
    var mark = dst.getAttribute('data-od-snap-pseudo');
    dst.setAttribute('data-od-snap-pseudo', mark ? mark + ' ' + which : which);
    if (which === 'before') dst.insertBefore(span, dst.firstChild);
    else dst.appendChild(span);
    snap.pseudo = true;
  }

  function px(v) {
    var n = parseFloat(v);
    return isFinite(n) ? n : 0;
  }

  // A box scrolled inside the page: an empty first child with a negative
  // margin moves its content as far as it is scrolled, while the box itself
  // stays a scroll container at 0, so sticky children stick to it. Block and
  // one-line flex boxes only (grid and inline boxes keep their top).
  function scrollSpacer(src, dst, cs) {
    var top = src.scrollTop;
    var left = src.scrollLeft;
    if (!top && !left) return;
    if (src === document.documentElement || src === document.scrollingElement) return;
    if (cs.overflowX === 'visible' && cs.overflowY === 'visible') return;
    var d = cs.display;
    var css = 'display:block;width:0;height:0;padding:0;border:0;margin:0;';
    if (/flex$/.test(d)) {
      if (cs.flexWrap !== 'nowrap') return;
      var dir = cs.flexDirection;
      if (dir === 'column' && top) css += 'flex:none;margin-top:' + -(top + px(cs.rowGap)) + 'px;';
      else if (dir === 'row' && left) css += 'flex:none;margin-left:' + -(left + px(cs.columnGap)) + 'px;';
      else return;
    } else if (/^(block|flow-root|list-item)$/.test(d) && top) {
      css += 'margin-top:' + -top + 'px;';
    } else {
      return;
    }
    var spacer = document.createElement('span');
    spacer.setAttribute('style', css);
    dst.insertBefore(spacer, dst.firstChild);
  }

  // A picture the clone cannot load (canvas, video frame) as a data URL.
  function frameData(src, w, h) {
    if (!w || !h) return '';
    try {
      if (src.tagName === 'CANVAS') return src.toDataURL();
      var c = document.createElement('canvas');
      c.width = w;
      c.height = h;
      c.getContext('2d').drawImage(src, 0, 0, w, h);
      return c.toDataURL();
    } catch (_) {
      return ''; // tainted
    }
  }

  function cloneStyled(src, snap) {
    if (src.nodeType === 3) return src.cloneNode(false);
    if (src.nodeType !== 1) return null;
    if (SKIP_TAGS[src.tagName] || src.hasAttribute('data-od-bridge-ui')) return null;
    // <picture> picks its <source> first, which the clone cannot load.
    if (src.tagName === 'SOURCE' && src.parentNode && src.parentNode.tagName === 'PICTURE') return null;
    if (--snap.budget < 0) throw new Error('page too large to snapshot');
    var tag = src.tagName;
    var rect = src.getBoundingClientRect();
    var dst;
    if (tag === 'CANVAS' || tag === 'VIDEO') {
      dst = document.createElement('img');
      var data = tag === 'CANVAS' ? frameData(src, src.width, src.height) :
        frameData(src, src.videoWidth, src.videoHeight);
      if (data && data !== 'data:,') {
        dst.setAttribute('src', data);
        snap.inline.push(data);
      } else if (tag === 'VIDEO' && src.poster) {
        dst.setAttribute('src', src.poster);
        want(snap, src.poster, 'i', rect);
      }
    } else {
      dst = src.cloneNode(false);
    }
    var cs = getComputedStyle(src);
    dst.setAttribute('style', styleText(snap, cs, rect));
    if (tag === 'IMG') {
      var cur = src.currentSrc || src.src;
      dst.removeAttribute('srcset');
      dst.removeAttribute('sizes');
      if (cur) {
        dst.setAttribute('src', cur);
        want(snap, cur, 'i', rect);
      }
    } else if (tag === 'INPUT') {
      dst.setAttribute('value', src.value);
      if (src.checked) dst.setAttribute('checked', '');
      else dst.removeAttribute('checked');
      if (src.type === 'image' && src.src) {
        dst.setAttribute('src', src.src);
        want(snap, src.src, 'i', rect);
      }
    } else if (tag === 'OPTION') {
      if (src.selected) dst.setAttribute('selected', '');
      else dst.removeAttribute('selected');
    } else if (src.namespaceURI === SVG_NS && src.localName === 'image') {
      var href = src.getAttribute('href') || src.getAttributeNS(XLINK_NS, 'href');
      if (href) {
        var abs = absUrl(href);
        dst.removeAttributeNS(XLINK_NS, 'href');
        dst.setAttribute('href', abs);
        want(snap, abs, 'i', rect);
      }
    }
    if (tag === 'TEXTAREA') {
      dst.appendChild(document.createTextNode(src.value));
      return dst;
    }
    for (var c = src.firstChild; c; c = c.nextSibling) {
      var copy = cloneStyled(c, snap);
      if (copy) dst.appendChild(copy);
    }
    if (!NO_PSEUDO.test(tag) && src.namespaceURI !== SVG_NS) {
      clonePseudo(snap, src, dst, 'before');
      clonePseudo(snap, src, dst, 'after');
    }
    scrollSpacer(src, dst, cs);
    return dst;
  }

  var BG_PROPS = [
    'background-color', 'background-image', 'background-position', 'background-size',
    'background-repeat', 'background-origin', 'background-clip'
  ];

  function transparentBg(cs) {
    var c = cs.backgroundColor;
    return (c === 'transparent' || /^rgba\(.*,\s*0\)$/.test(c)) && cs.backgroundImage === 'none';
  }

  // The canvas background (CSS 2 14.2): the root's, or the body's when the
  // root has none. It moves from that element's clone onto a layer under
  // everything that covers the whole page. The root's overflow (or the
  // body's, when the root's is visible) is the viewport's, not a box's.
  function canvasLayer(rootClone, w, h, x, y) {
    var html = document.documentElement;
    var body = document.body;
    var hcs = getComputedStyle(html);
    var bcs = body ? getComputedStyle(body) : null;
    var bodyClone = null;
    for (var c = rootClone.firstChild; c; c = c.nextSibling) {
      if (c.nodeType === 1 && c.tagName === 'BODY') bodyClone = c;
    }
    var fromBody = transparentBg(hcs) && bcs && bodyClone && body.tagName === 'BODY';
    var cs = fromBody ? bcs : hcs;
    var own = fromBody ? bodyClone : rootClone;
    var css = 'position:absolute;z-index:-2147483648;margin:0;padding:0;border:0;' +
      'left:' + -x + 'px;top:' + -y + 'px;width:' + w + 'px;height:' + h + 'px;';
    for (var i = 0; i < BG_PROPS.length; i++) {
      css += BG_PROPS[i] + ':' + cs.getPropertyValue(BG_PROPS[i]) + ';';
    }
    own.style.setProperty('background-color', 'transparent', 'important');
    own.style.setProperty('background-image', 'none', 'important');
    if (hcs.overflowX === 'visible' && hcs.overflowY === 'visible') {
      if (bodyClone) bodyClone.style.setProperty('overflow', 'visible', 'important');
    } else {
      rootClone.style.setProperty('overflow', 'visible', 'important');
    }
    var layer = document.createElement('div');
    layer.setAttribute('style', css);
    return layer;
  }

  // Reads `w.url` back through a CORS <img> into `w.data`.
  function readImage(w, scale, done) {
    var img = new Image();
    var settled = false;
    function end() {
      if (settled) return;
      settled = true;
      done();
    }
    img.crossOrigin = 'anonymous';
    img.onload = function () {
      try {
        var nw = img.naturalWidth || Math.round(w.w) || 0;
        var nh = img.naturalHeight || Math.round(w.h) || 0;
        if (!nw || !nh) return end();
        var f = 1;
        var svg = /\.svgz?([?#]|$)/i.test(w.url);
        if (w.kind === 'i' && w.w && w.h) {
          f = Math.max((w.w * scale) / nw, (w.h * scale) / nh);
          if (!svg) f = Math.min(f, 1);
        }
        f = Math.min(f, SNAPSHOT_MAX_IMAGE / nw, SNAPSHOT_MAX_IMAGE / nh);
        var c = document.createElement('canvas');
        c.width = Math.max(1, Math.round(nw * f));
        c.height = Math.max(1, Math.round(nh * f));
        c.getContext('2d').drawImage(img, 0, 0, c.width, c.height);
        w.data = /\.jpe?g([?#]|$)/i.test(w.url) ? c.toDataURL('image/jpeg', 0.92) : c.toDataURL('image/png');
      } catch (_) {
        w.data = null; // no CORS: keeps its URL
      }
      end();
    };
    img.onerror = end;
    img.src = w.url;
  }

  function readImages(snap, scale, until, done) {
    var left = snap.order.length;
    var finished = false;
    function one() {
      if (--left <= 0) all();
    }
    function all() {
      if (finished) return;
      finished = true;
      clearTimeout(timer);
      done();
    }
    var timer = later(all, Math.max(0, until - Date.now()));
    if (!left) return all();
    for (var i = 0; i < snap.order.length; i++) readImage(snap.order[i], scale, one);
  }

  function xmlEsc(s) {
    return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
  }

  // Puts each read image in place of its URL: attribute values and CSS url().
  function inlineImages(snap, xml) {
    for (var i = 0; i < snap.order.length; i++) {
      var w = snap.order[i];
      if (!w.data) continue;
      var u = xmlEsc(w.url);
      if (w.kind === 'i') {
        xml = xml.split('="' + u + '"').join('="' + w.data + '"');
      } else {
        xml = xml.split('url(&quot;' + u + '&quot;)').join('url(&quot;' + w.data + '&quot;)')
          .split('url(' + u + ')').join('url(' + w.data + ')');
      }
      snap.inline.push(w.data);
    }
    return xml;
  }

  function sameData(a, b) {
    if (!a || !b || a.length !== b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i] !== b[i]) return false;
    }
    return true;
  }

  // Draws `img` at cw x ch; with data URLs inside (WebKit decodes them only
  // once drawn), again each frame until two draws match, after the same
  // pictures decoded in this document, or until `until`.
  function drawSettled(img, cw, ch, inline, until, done) {
    function draw() {
      var c = document.createElement('canvas');
      c.width = cw;
      c.height = ch;
      c.getContext('2d').drawImage(img, 0, 0, cw, ch);
      return c;
    }
    function sig(c) {
      var t = document.createElement('canvas');
      t.width = 128;
      t.height = 128;
      var g = t.getContext('2d');
      g.drawImage(c, 0, 0, 128, 128);
      return g.getImageData(0, 0, 128, 128).data;
    }
    var canvas = draw();
    if (!inline.length || typeof Promise !== 'function') return done(canvas);
    var decoded = inline.map(function (u) {
      var i = new Image();
      i.src = u;
      return i.decode ? i.decode().catch(function () {}) : null;
    });
    var waited = false;
    function compare() {
      if (waited) return;
      waited = true;
      var prev = sig((canvas = draw()));
      (function next() {
        if (Date.now() >= until) return done(canvas);
        later(function () {
          var c = draw();
          var s = sig(c);
          canvas = c;
          if (sameData(prev, s)) return done(canvas);
          prev = s;
          next();
        }, 32);
      })();
    }
    later(compare, Math.max(0, until - Date.now()));
    Promise.all(decoded).then(compare, compare);
  }

  function snapshot(req) {
    var id = req.requestId;
    var start = Date.now();
    try {
      var full = !!req.fullPage;
      var size = measure();
      var vw = window.innerWidth;
      var vh = window.innerHeight;
      var width = Math.max(1, Math.min(8192, Math.round(full ? size.width : vw)));
      var height = Math.max(1, Math.min(16384, Math.round(full ? size.height : vh)));
      var dpr = window.devicePixelRatio || 1;
      var scale = Math.max(1, Math.min(dpr, 16384 / width, 16384 / height,
        Math.sqrt(SNAPSHOT_MAX_AREA / (width * height))));
      var x = full ? 0 : window.scrollX;
      var y = full ? 0 : window.scrollY;
      var snap = { budget: SNAPSHOT_MAX_NODES, images: {}, order: [], inline: [], pseudo: false };
      var root = cloneStyled(document.documentElement, snap);
      var hcs = getComputedStyle(document.documentElement);
      // A root is a block formatting context: its margins do not join its
      // children's.
      if (hcs.display === 'block') root.style.setProperty('display', 'flow-root', 'important');
      root.style.setProperty('margin-left', px(hcs.marginLeft) - x + 'px', 'important');
      root.style.setProperty('margin-top', px(hcs.marginTop) - y + 'px', 'important');
      var box = document.createElement('div');
      box.setAttribute('style', 'position:relative;overflow:hidden;margin:0;padding:0;border:0;' +
        'width:' + width + 'px;height:' + height + 'px;');
      box.appendChild(canvasLayer(root, Math.max(size.width, vw), Math.max(size.height, vh), x, y));
      if (snap.pseudo) {
        var off = document.createElement('style');
        off.textContent = PSEUDO_OFF;
        box.appendChild(off);
      }
      box.appendChild(root);
      var until = start + SNAPSHOT_BUDGET_MS;
      readImages(snap, scale, Math.min(until, start + SNAPSHOT_LOAD_MS), function () {
        try {
          rasterize(req, id, snap, box, width, height, scale, until);
        } catch (err) {
          post('od:snapshot-result', { requestId: id, error: String(err && err.message || err) });
        }
      });
    } catch (err) {
      post('od:snapshot-result', { requestId: id, error: String(err && err.message || err) });
    }
  }

  function rasterize(req, id, snap, box, width, height, scale, until) {
    var xml = inlineImages(snap, new XMLSerializer().serializeToString(box));
    var svg =
      '<svg xmlns="http://www.w3.org/2000/svg" width="' + width + '" height="' + height + '">' +
      '<foreignObject x="0" y="0" width="100%" height="100%">' + xml + '</foreignObject></svg>';
    var url = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(svg);
    var reply = { requestId: id, width: width, height: height, scale: 1, format: 'svg', dataUrl: url };
    if (req.format !== 'png') {
      post('od:snapshot-result', reply);
      return;
    }
    var img = new Image();
    img.onload = function () {
      var cw = Math.round(width * scale);
      var ch = Math.round(height * scale);
      try {
        drawSettled(img, cw, ch, snap.inline, until, function (canvas) {
          try {
            reply.dataUrl = canvas.toDataURL('image/png');
            reply.format = 'png';
            reply.scale = cw / width;
          } catch (err) {
            reply.rasterError = String(err && err.message || err);
          }
          post('od:snapshot-result', reply);
        });
      } catch (err) {
        reply.rasterError = String(err && err.message || err);
        post('od:snapshot-result', reply);
      }
    };
    img.onerror = function () {
      reply.rasterError = 'svg image failed to load';
      post('od:snapshot-result', reply);
    };
    img.src = url;
  }

  // ---------------------------------------------------------------------
  // Inspect: read an element's computed style and override it inline.
  // Each override remembers the inline value it replaced, so reset puts
  // the element back exactly. Overrides are kept by the element's key, with
  // the selector it was last named by; the host replays its unsaved ones
  // after a reload.
  // ---------------------------------------------------------------------
  var INSPECT_PROPS = [
    'color', 'background-color', 'font-family', 'font-size', 'font-weight', 'line-height',
    'letter-spacing', 'text-align', 'padding', 'margin', 'border', 'border-radius',
    'width', 'height', 'opacity', 'padding-top', 'padding-bottom', 'direction'
  ];
  // The background's colour and its gradient or picture: a colour set by hand
  // takes the place of both.
  var BACKGROUND = ['background-color', 'background-image'];
  // The sides a shorthand sets.
  var SIDES = {
    padding: ['padding-top', 'padding-right', 'padding-bottom', 'padding-left'],
    margin: ['margin-top', 'margin-right', 'margin-bottom', 'margin-left'],
    'border-radius': ['border-top-left-radius', 'border-top-right-radius', 'border-bottom-right-radius',
      'border-bottom-left-radius']
  };
  var PROP_RE = /^-{0,2}[a-zA-Z][a-zA-Z0-9-]{0,63}$/;
  // key -> { selector, props: { prop -> { value, was, from, kept } }, background },
  // the props in the order they were set. `was`: [[prop, value, priority]] of
  // each side; `from`: the computed value before; `background`: the inline
  // background before (`inlineBackground`), while a part of it is set.
  var overrides = Object.create(null);

  function find(selector) {
    try {
      // A path has its tags in small letters; WebKit finds this one, which
      // holds HTML in an icon, only as it is written.
      return document.querySelector(String(selector).replace(/(^|> )foreignobject(?=:nth)/g, '$1foreignObject'));
    } catch (_) {
      return null;
    }
  }

  // The element that edit mode names `selector`: the one of the source,
  // wherever it is now. A script may make an element again after the host
  // got its name, or not yet have done so on a page that loaded again: the
  // two names are of one element (`remadeOf`). A path of one that a script
  // made is else never one of the source.
  function findEdited(selector) {
    if (!MARKED || !rootRec) return find(selector);
    var map = sources();
    var path = String(selector);
    var again = path.slice(-REMADE.length) === REMADE;
    var own = map[again ? path.slice(0, -REMADE.length) : path];
    if (own) {
      if (own.isConnected) return own;
      var rec = recOf.get(own);
      var now = madeAgain(rec);
      // Named before a script made it again: which one it is now can be told
      // only of one alone. The name of one made again says which.
      return now && (again || !hasTwin(now, rec)) ? now : null;
    }
    var el = again ? null : find(path);
    return el && path.slice(-MADE.length) === MADE && recOf.has(el) ? null : el;
  }

  function isTextOnly(el) {
    if (!el || el.nodeType !== 1 || el.children.length) return false;
    if (/^(SCRIPT|STYLE|TEMPLATE|NOSCRIPT|TEXTAREA|INPUT|SELECT|HTML|HEAD|BODY)$/.test(el.tagName)) {
      return false;
    }
    return (el.textContent || '').trim().length > 0;
  }

  // ---------------------------------------------------------------------
  // Alike (#707): which of the elements that read the same `el` is, for a
  // request to the AI: its number among them, how many they are, and a text
  // near it that is near no other (the heading of its card). Null when it is
  // the only one.
  // ---------------------------------------------------------------------
  function nearText(el, others) {
    var alone = function (node) {
      return !others.some(function (o) { return node === o || node.contains(o); });
    };
    // The first heading in `root`, else its first text, but `el`'s.
    var read = function (root) {
      if (root === el) return '';
      var all = [root].concat([].slice.call(root.querySelectorAll('*')));
      var texts = all.filter(function (n) {
        return !n.contains(el) && !el.contains(n) && plainText(n);
      });
      var head = texts.filter(function (n) { return /^H[1-6]$/.test(n.tagName); })[0] ||
        texts.filter(isTextOnly)[0];
      return head ? plainText(head) : '';
    };
    for (var a = el; a && a !== document.body && alone(a); a = a.parentElement) {
      var text = read(a);
      if (text) return text;
      // A heading above it in the same box, with none of the others between.
      for (var s = a.previousElementSibling; s && alone(s); s = s.previousElementSibling) {
        if (/^H[1-6]$/.test(s.tagName) && plainText(s)) return plainText(s);
      }
    }
    return '';
  }

  var MAX_ALIKE_SCAN = 5000;

  function alike(el) {
    var text = plainText(el);
    var alone = isTextOnly(el);
    var all = document.body ? document.body.getElementsByTagName(alone ? '*' : el.tagName) : [];
    var same = [];
    for (var i = 0; i < all.length && i < MAX_ALIKE_SCAN; i++) {
      var o = all[i];
      if (o === el || (isTextOnly(o) === alone && !CODE_TAGS.test(o.tagName.toUpperCase()) &&
          !o.hasAttribute('data-od-bridge-ui') && plainText(o) === text)) same.push(o);
    }
    var at = same.indexOf(el);
    if (at < 0 || same.length < 2) return null;
    return {
      n: at + 1,
      of: same.length,
      near: nearText(el, same.filter(function (o) { return o !== el; }))
    };
  }

  // A computed colour as [red, green, blue, alpha], each 0 to 255; null when
  // it is none. Computed values keep their own notation (`oklch(…)`,
  // `color(…)`), so a canvas paints the others.
  var colorPen;
  function rgbaOf(value) {
    var rgb = /^rgba?\(([^)]*)\)$/.exec(value);
    if (rgb) {
      var parts = rgb[1].split(/[\s,\/]+/).filter(Boolean);
      var alpha = parts.length > 3 ? parseFloat(parts[3]) * 255 : 255;
      return [parts[0], parts[1], parts[2], alpha].map(function (n) {
        return Math.round(Math.max(0, Math.min(255, +n)));
      });
    }
    try {
      if (!colorPen) {
        var canvas = document.createElement('canvas');
        canvas.width = canvas.height = 1;
        colorPen = canvas.getContext('2d', { willReadFrequently: true });
      }
      // A value the canvas does not know leaves the one before: ask twice.
      colorPen.fillStyle = '#000';
      colorPen.fillStyle = value;
      var known = colorPen.fillStyle;
      colorPen.fillStyle = '#fff';
      colorPen.fillStyle = value;
      if (colorPen.fillStyle !== known) return null;
      colorPen.clearRect(0, 0, 1, 1);
      colorPen.fillRect(0, 0, 1, 1);
      return [].slice.call(colorPen.getImageData(0, 0, 1, 1).data);
    } catch (_) {
      return null;
    }
  }

  function hexOf(list) {
    return '#' + list.map(function (n) { return ('0' + n.toString(16)).slice(-2); }).join('');
  }

  // A computed colour as `#rrggbb`, its alpha left out, or `transparent`:
  // what the swatches of the panel show (#709).
  function swatchOf(value) {
    var c = rgbaOf(value);
    return c && (c[3] === 0 ? 'transparent' : hexOf(c.slice(0, 3)));
  }

  // The same with its alpha, `#rrggbbaa`, when it has one.
  function paintOf(value) {
    var c = rgbaOf(value);
    return c && (c[3] === 0 ? 'transparent' : hexOf(c[3] === 255 ? c.slice(0, 3) : c));
  }

  // Runs `change` on the style of `el` with no transition, so that what is
  // read next is the end of it, not the first frame.
  function atOnce(el, change) {
    var was = el.style.getPropertyValue('transition-property');
    var priority = el.style.getPropertyPriority('transition-property');
    el.style.setProperty('transition-property', 'none', 'important');
    change();
    // Read once, or the change would still be seen with the transition on.
    void getComputedStyle(el).color;
    if (was) el.style.setProperty('transition-property', was, priority);
    else el.style.removeProperty('transition-property');
  }

  var inspectedAt = null; // the last `od:inspect-result`: { key, selector, el, alike, bare }

  // The styles of `el`, whose key is `key`, and those set by hand on it.
  function readStyles(el, cs, key) {
    var read = { styles: {}, colors: {}, exact: {}, overrides: {}, before: {}, kept: [] };
    INSPECT_PROPS.forEach(function (p) {
      read.styles[p] = cs.getPropertyValue(p);
      var swatch = /color$/.test(p) && swatchOf(read.styles[p]);
      if (swatch) {
        read.colors[p] = swatch;
        read.exact[p] = paintOf(read.styles[p]);
      }
    });
    read.image = cs.backgroundImage === 'none' ? null : cs.backgroundImage.slice(0, MAX_IMAGE_CHARS);
    var own = overrides[key] ? overrides[key].props : {};
    Object.keys(own).forEach(function (p) {
      read.overrides[p] = own[p].value;
      read.before[p] = (/color$/.test(p) && paintOf(own[p].from)) || own[p].from.slice(0, MAX_IMAGE_CHARS);
      if (own[p].kept) read.kept.push(p);
    });
    return read;
  }

  // The equal elements that stand next to each other, `el` among them, in page
  // order (#696): of one tag, and of one class in the source, or both of a
  // class that says card (`card`, `card featured`). One that a script made is
  // not in the source, and one that is not seen is not counted. Empty when `el`
  // is alone, or they are too many to change at once.
  var MAX_CARDS = 40;
  var CARD_CLASS = /(^|[_-])card([_-]|$)/i;

  function cardsOf(el) {
    var classes = function (o) {
      var rec = recOf.get(o);
      var has = rec ? rec.attrs['class'] : o.getAttribute('class');
      return (has || '').split(/\s+/).filter(Boolean).sort();
    };
    var own = classes(el);
    var equal = function (o) {
      if (o.tagName !== el.tagName) return false;
      var its = classes(o);
      return (own.length > 0 && its.join(' ') === own.join(' ')) ||
        its.some(function (c) { return CARD_CLASS.test(c) && own.indexOf(c) !== -1; });
    };
    var walk = function (step) {
      var found = [];
      for (var o = el[step]; o; o = o[step]) {
        if (CODE_TAGS.test(o.tagName.toUpperCase()) || o.hasAttribute('data-od-bridge-ui')) continue;
        if (MARKED && rootRec && !recOf.get(o) && !remadeOf(o)) continue;
        if (!equal(o)) break;
        if (o.getClientRects().length) found.push(o);
      }
      return found;
    };
    var all = walk('previousElementSibling').reverse().concat(el, walk('nextElementSibling'));
    return all.length > 1 && all.length <= MAX_CARDS ? all : [];
  }

  function readCard(el) {
    var key = editKey(el);
    var read = readStyles(el, getComputedStyle(el), key);
    read.selector = editSelector(el);
    read.element = key;
    read.tag = el.tagName.toLowerCase();
    read.text = plainText(el);
    return read;
  }

  // `text`: Find's match, as for `mark`; an element without it is missing.
  // `again`: after a change the host asked for.
  // `rest`: the pointer has left the page, so that no `:hover` of it is told.
  function inspectResult(selector, key, text, again, rest) {
    clickless = null;
    var el = findEdited(selector);
    if (el && text != null && !holdsMatch(el, text)) el = null;
    // Read once for an element: a style tried comes back here at each key.
    var near = !el ? null : again && inspectedAt && inspectedAt.el === el ? inspectedAt.alike : alike(el);
    // Without all of its style sheets it has other colours and sizes.
    var bare = !!el && !!sheetsComing().length;
    inspectedAt = { key: key, selector: selector, el: el, alike: near, bare: bare };
    if (!el) {
      postKeyed({ type: 'od:inspect-result', key: EDIT_KEY, selector: selector, element: key, missing: true });
      return;
    }
    var cs = getComputedStyle(el);
    var read = readStyles(el, cs, key);
    var info = describe(el);
    var facts = factsOf(el);
    postKeyed({
      type: 'od:inspect-result',
      key: EDIT_KEY,
      selector: selector,
      element: key,
      odId: info.odId,
      tag: info.tag,
      text: info.text,
      rect: info.rect,
      styles: read.styles,
      colors: read.colors,
      exact: read.exact,
      image: read.image,
      contrast: hasOwnText(el) ? contrastOf(el, cs) : worstInside(el),
      overrides: read.overrides,
      before: read.before,
      textOnly: isTextOnly(el),
      kept: read.kept,
      mobile: smallScreenProps(el),
      facts: facts,
      cards: facts.card ? cardsOf(el).map(readCard) : [],
      name: nameOf(el),
      around: around(el),
      alike: near,
      rest: !!rest,
      calm: !bare && !pointerIn && !el.matches(':hover') && !changesColour(el)
    });
  }

  // Where `selector` is in the window: its text, which may be narrower than its
  // box, else the box. A menu of the host goes beside it.
  function tellPlace(selector, key) {
    var el = findEdited(selector);
    if (!el) return;
    var range = document.createRange();
    range.selectNodeContents(el);
    var r = hasOwnText(el) ? range.getBoundingClientRect() : el.getBoundingClientRect();
    if (!r.width || !r.height) r = el.getBoundingClientRect();
    postKeyed({
      type: 'od:place', key: EDIT_KEY, selector: selector, element: key,
      left: r.left, top: r.top, right: r.right, bottom: r.bottom
    });
  }

  // What `el` is called by the page: its first heading, its label, and its
  // number among those like it, for one with neither. As text: the host puts
  // it into its own page.
  var MAX_NAME = 300;
  function nameOf(el) {
    var heading = '';
    [].some.call(el.querySelectorAll('h1,h2,h3,h4,h5,h6'), function (h) {
      return (heading = lineOf(h.innerText || h.textContent));
    });
    var list = deckAnnounced ? slides() : [];
    var like = list.indexOf(el) !== -1 ? list : el.localName === 'section' ? document.getElementsByTagName('section')
      : [].filter.call(el.parentElement ? el.parentElement.children : [], function (o) {
        return o.tagName === el.tagName && o.className === el.className;
      });
    return {
      heading: heading,
      label: lineOf(el.getAttribute('data-od-label')) || lineOf(el.getAttribute('aria-label')),
      number: [].indexOf.call(like, el) + 1
    };
  }

  function lineOf(text) {
    return String(text || '').replace(/\s+/g, ' ').trim().slice(0, MAX_NAME);
  }

  // The boxes around `el`, the nearest first. `same`: as large as the one in it.
  var MAX_AROUND = 40;
  function around(el) {
    var out = [];
    var inner = el.getBoundingClientRect();
    for (var p = el.parentElement; p && p !== document.body && p !== document.documentElement && out.length < MAX_AROUND; p = p.parentElement) {
      var r = p.getBoundingClientRect();
      out.push({
        selector: editSelector(p),
        element: editKey(p),
        tag: p.tagName.toLowerCase(),
        facts: factsOf(p),
        name: nameOf(p),
        same: r.width > 0 && Math.abs(r.width - inner.width) < 1 && Math.abs(r.height - inner.height) < 1
      });
      inner = r;
    }
    return out;
  }

  // The pointer is on an element as it is picked, so what was read may be its
  // `:hover`. Once the pointer has left the page and the transitions are over,
  // it is read again, and so is what was there before a style set meanwhile.
  var pointerIn = false;
  var REST_WAIT_MS = 50;
  var REST_WAITS = 80;

  function onPointer(e) {
    var left = e.type === 'mouseout';
    if (left && e.relatedTarget) return;
    var was = pointerIn;
    pointerIn = !left;
    if (left && was) later(function () { readAtRest(REST_WAITS); }, REST_WAIT_MS);
  }
  document.addEventListener('mousemove', onPointer, { capture: true, passive: true });
  document.addEventListener('mouseout', onPointer, { capture: true, passive: true });

  function changesColour(el) {
    for (; el; el = el.parentElement) {
      if (el.getAnimations && el.getAnimations().some(function (a) { return 'transitionProperty' in a && a.playState === 'running'; })) return true;
    }
    return false;
  }

  function readAtRest(waits) {
    if (preview) {
      whenPlain(function () { readAtRest(waits); });
      return;
    }
    var at = inspectedAt;
    if (pointerIn || !editMode || !at || !at.el || !at.el.isConnected) return;
    if (waits && changesColour(at.el)) {
      later(function () { readAtRest(waits - 1); }, REST_WAIT_MS);
      return;
    }
    var own = overrides[at.key] && overrides[at.key].props;
    if (own && Object.keys(own).some(function (p) { return own[p].hovered; })) {
      var again = Object.keys(own).map(function (p) { return [p, own[p].value]; });
      var selector = overrides[at.key].selector;
      resetOverride(at.key, null, selector);
      again.forEach(function (o) { setOverride(selector, at.key, o[0], o[1]); });
    }
    inspectResult(at.selector, at.key, null, true, true);
  }

  // Longest gradient told to the host, which draws it: a longer one is cut,
  // and so is no gradient any more. A picture is only told of.
  var MAX_IMAGE_CHARS = 2000;

  function hasOwnText(el) {
    return [].some.call(el.childNodes, function (n) { return n.nodeType === 3 && !!n.nodeValue.trim(); });
  }

  // `top` seen over `under`, which lets nothing through.
  function over(top, under) {
    var a = top[3] / 255;
    return [0, 1, 2].map(function (i) { return top[i] * a + under[i] * (1 - a); }).concat(255);
  }

  // What the page paints that no press lands on (`pointer-events: none`), so
  // that `elementsFromPoint` leaves it out. Read once for a result.
  var clickless = null;
  function clicklessPaint() {
    if (clickless) return clickless;
    clickless = [];
    var all = document.body ? document.body.getElementsByTagName('*') : [];
    for (var i = 0; i < all.length && i < MAX_COLOR_ELEMENTS; i++) {
      var cs = getComputedStyle(all[i]);
      if (cs.pointerEvents !== 'none' || cs.visibility === 'hidden' || all[i].closest('[data-od-bridge-ui]')) continue;
      if (isPicture(all[i]) || paints(cs)) clickless.push(all[i]);
    }
    return clickless;
  }

  function isPicture(el) {
    return /^(IMG|PICTURE|VIDEO|CANVAS|IFRAME|SVG|OBJECT|EMBED)$/i.test(el.tagName) || !!el.ownerSVGElement;
  }

  // Whether `cs` has a background, or one that is not known.
  function paints(cs) {
    var c = rgbaOf(cs.backgroundColor);
    return cs.backgroundImage !== 'none' || !c || c[3] > 0;
  }

  // How much of `el` its own opacity and that around it let be seen.
  function opacityOf(el) {
    var all = 1;
    for (; el; el = el.parentElement) all *= parseFloat(getComputedStyle(el).opacity);
    return all;
  }

  // The colour behind the text of `el`; null when a picture or a gradient is
  // there, or it is not known.
  function behind(el) {
    var r = el.getBoundingClientRect();
    var x = r.left + r.width / 2;
    var y = r.top + r.height / 2;
    var stack = document.elementsFromPoint(x, y);
    var at = stack.indexOf(el);
    var under = at === -1 ? [] : stack.slice(at);
    if (at === -1) for (var n = el; n; n = n.parentElement) under.push(n);
    var unseen = clicklessPaint().some(function (o) {
      if (o === el || (at === -1 && o.contains(el))) return false;
      var b = o.getBoundingClientRect();
      return b.left <= x && x <= b.right && b.top <= y && y <= b.bottom;
    });
    if (unseen) return null;
    // The background of the page fills the window, also where its box is not.
    var root = document.documentElement;
    var canvas = paints(getComputedStyle(root)) || !document.body ? root : document.body;
    under = under.filter(function (o) { return o !== canvas; }).concat(canvas);
    var seen = [];
    for (var i = 0; i < under.length; i++) {
      if (isPicture(under[i])) return null;
      var cs = getComputedStyle(under[i]);
      if (cs.backgroundImage !== 'none') return null;
      var c = rgbaOf(cs.backgroundColor);
      if (!c) return null;
      if (!c[3]) continue;
      if (opacityOf(under[i]) < 1) return null;
      seen.push(c);
      if (c[3] === 255) break;
    }
    var base = seen.length && seen[seen.length - 1][3] === 255 ? seen.pop() : null;
    // The window's own: white, but for a page that says it can be dark.
    if (!base && /dark/.test(getComputedStyle(root).colorScheme || '')) return null;
    return seen.reverse().reduce(function (all, c) { return over(c, all); }, base || [255, 255, 255, 255]);
  }

  // How well the text right in `el` is told from what is behind it: the
  // contrast of WCAG, and the least that its size needs. Null when that is
  // not known.
  function contrastOf(el, cs) {
    if (!hasOwnText(el) || /text/.test(cs.backgroundClip || cs.webkitBackgroundClip || '')) return null;
    var text = rgbaOf(cs.color);
    var seen = text ? opacityOf(el) : 0;
    var under = seen > 0 && behind(el);
    if (!under) return null;
    text = text.slice(0, 3).concat(text[3] * seen);
    var light = function (c) {
      var part = [0, 1, 2].map(function (i) {
        var v = c[i] / 255;
        return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
      });
      return 0.2126 * part[0] + 0.7152 * part[1] + 0.0722 * part[2];
    };
    var both = [light(over(text, under)), light(under)].sort(function (a, b) { return b - a; });
    var size = parseFloat(cs.fontSize);
    var large = size >= 24 || (size >= 18.66 && parseInt(cs.fontWeight, 10) >= 700);
    return { ratio: Math.round((both[0] + 0.05) / (both[1] + 0.05) * 100) / 100, needs: large ? 3 : 4.5 };
  }

  // Of the texts in `el` that are seen on its own background, the one hardest
  // to read: a colour picked for a section is behind them.
  var MAX_TEXTS_INSIDE = 60;
  function worstInside(el) {
    var worst = null;
    var all = el.ownerSVGElement ? [] : el.getElementsByTagName('*');
    for (var i = 0, texts = 0; i < all.length && i < MAX_COLOR_ELEMENTS && texts < MAX_TEXTS_INSIDE; i++) {
      var one = all[i];
      if (CODE_TAGS.test(one.tagName.toUpperCase()) || !hasOwnText(one) || !one.getClientRects().length) continue;
      var on = one;
      while (on && on !== el) {
        var cs = getComputedStyle(on);
        var c = rgbaOf(cs.backgroundColor);
        if (cs.backgroundImage !== 'none' || !c || c[3] === 255) break;
        on = on.parentElement;
      }
      if (on !== el) continue;
      texts++;
      var its = contrastOf(one, getComputedStyle(one));
      if (its && (!worst || its.ratio / its.needs < worst.ratio / worst.needs)) worst = its;
    }
    return worst;
  }

  // What tells the kind of `el`, for the controls the host shows, that its
  // tag does not say.
  function factsOf(el) {
    var cs = getComputedStyle(el);
    var clear = function (color) { return swatchOf(color) === 'transparent'; };
    var ownBox = parseFloat(cs.paddingLeft) > 0 && (!clear(cs.backgroundColor) || cs.backgroundImage !== 'none' ||
      (parseFloat(cs.borderTopWidth) > 0 && cs.borderTopStyle !== 'none'));
    var like = function (o) {
      return !!o && o.tagName === el.tagName && !!el.className && o.className === el.className;
    };
    return {
      role: el.getAttribute('role'),
      slide: !!deckAnnounced && slides().indexOf(el) !== -1,
      card: /(^|[\s_-])card([\s_-]|$)/i.test(el.getAttribute('class') || '') ||
        like(el.previousElementSibling) || like(el.nextElementSibling),
      ownBox: ownBox,
      ownText: hasOwnText(el),
      paints: el.localName === 'svg' && usesTextColor(el)
    };
  }

  // Each rule of the page's own style sheets, with whether a condition on the
  // width of the window is around it.
  var MAX_RULES = 5000;
  function eachRule(visit) {
    var left = MAX_RULES;
    var sizedBy = function (media) { return /width/.test((media && media.mediaText) || ''); };
    var walk = function (rules, sized) {
      for (var i = 0; rules && i < rules.length && left > 0; i++, left--) {
        var r = rules[i];
        if (r.selectorText && r.style) visit(r, sized);
        try {
          if (r.styleSheet) walk(r.styleSheet.cssRules, sized || sizedBy(r.media));
          else if (r.cssRules) walk(r.cssRules, sized || sizedBy(r.media));
        } catch (_) {} // of another site
      }
    };
    [].forEach.call(document.styleSheets, function (sheet) {
      try {
        walk(rulesOf(sheet), sizedBy(sheet.media));
      } catch (_) {}
    });
  }

  // The rules of `sheet`. The page has an origin of its own (`null`), so a
  // style sheet in a file of the project does not let its rules be read. The
  // same file is loaded once more in a way that does, for no screen, and the
  // element picked is told of again then.
  var fileRules = Object.create(null); // address: its rules, null until read
  var filesRead = 0; // how many are on their way
  function rulesOf(sheet) {
    try {
      return sheet.cssRules;
    } catch (_) {}
    var at = String(sheet.href || '');
    if (!at || at in fileRules) return fileRules[at];
    fileRules[at] = null;
    filesRead++;
    var link = document.createElementNS('http://www.w3.org/1999/xhtml', 'link');
    link.rel = 'stylesheet';
    link.crossOrigin = 'anonymous';
    link.media = 'not all';
    link.onload = link.onerror = function () {
      try {
        fileRules[at] = link.sheet.cssRules;
      } catch (_) {}
      link.remove();
      filesRead--;
      whenPlain(function () {
        if (fileRules[at] && inspectedAt && inspectedAt.el && inspectedAt.el.isConnected) {
          inspectResult(inspectedAt.selector, inspectedAt.key, null, true);
        }
      });
      if (!filesRead) askedColors();
    };
    link.href = at;
    document.head.appendChild(link);
    return null;
  }

  // ---------------------------------------------------------------------
  // The colours of the page, for the swatches of the strip (#696): its colour
  // variables, as they are at the element picked, and the colours painted,
  // each with how often. The host asks once for an element picked and once for
  // a page loaded; it puts them in order.
  // ---------------------------------------------------------------------
  var MAX_COLOR_ELEMENTS = 2000;
  var MAX_COLORS = 300;
  var MAX_COLOR_VARS = 300;
  var COLOR_FILE_WAIT_MS = 1000;
  var colorsFor = null; // what the host asked and was not told yet: { selector, key }

  function askColors(selector, key) {
    var ask = colorsFor = { selector: selector, key: key };
    // Not in the press itself: a second click comes, and is a double one.
    later(function () {
      askedColors();
      if (colorsFor === ask) later(function () {
        if (colorsFor !== ask) return;
        // Else only the names of the colours are missing.
        ask.early = !!sheetsComing().length;
        if (ask.early) whenPlain(function () { tellSizes(ask, true); });
        else askedSizes(ask);
        tellColors(true);
      }, COLOR_FILE_WAIT_MS);
    });
  }

  // Answers what the host asked, once the page has its style sheets: before
  // that it has other colours and sizes. The variables may be in a file, which
  // is read once more then.
  function askedColors() {
    var ask = colorsFor;
    if (!ask) return;
    var coming = sheetsComing();
    coming.forEach(function (link) {
      if (sheetsWatched.indexOf(link) !== -1) return;
      sheetsWatched.push(link);
      ['load', 'error'].forEach(function (end) {
        link.addEventListener(end, function () { askedColors(); });
      });
    });
    eachRule(function () {});
    if (coming.length) return;
    // What the element has was read before that style sheet too.
    if (inspectedAt && inspectedAt.bare && inspectedAt.key === ask.key) {
      whenPlain(function () { inspectResult(ask.selector, ask.key, null, true, true); });
    }
    askedSizes(ask);
    if (!filesRead) tellColors();
  }

  function askedSizes(ask) {
    if (ask.sized) return;
    ask.sized = true;
    whenPlain(function () { tellSizes(ask); });
  }

  // The page's style sheets in files that are on their way: one that failed
  // has an empty `sheet`. After its load the page has all that it gets, and a
  // link with none is of a type that no browser reads (`text/less`).
  var sheetsWatched = [];
  function sheetsComing() {
    if (document.readyState === 'complete') return [];
    return [].filter.call(document.querySelectorAll('link[rel~="stylesheet" i][href]'), function (link) {
      return !link.sheet && !link.disabled;
    });
  }

  // `early`: a style sheet is still on its way; told once more when it came.
  function tellColors(early) {
    if (preview) {
      whenPlain(function () { tellColors(early); });
      return;
    }
    var ask = colorsFor;
    if (!early) colorsFor = null;
    if (!ask) return;
    // Gone since: still answered, as the host waits for it with its "+".
    var el = findEdited(ask.selector);
    var known = Object.create(null);
    var paint = function (value) {
      if (!(value in known)) known[value] = paintOf(value);
      return known[value];
    };
    postKeyed({
      type: 'od:page-colors',
      key: EDIT_KEY,
      selector: ask.selector,
      element: ask.key,
      early: !!early && !!ask.early,
      vars: el ? colorVars(el, paint) : [],
      colors: paintedColors(paint)
    });
  }

  // The page's custom properties that are a colour, as `el` has them.
  function colorVars(el, paint) {
    var names = Object.create(null);
    var see = function (style) {
      for (var i = 0; i < style.length; i++) {
        var name = style[i];
        // Tailwind's own workings are no colours of the page.
        if (/^--[A-Za-z0-9_-]{1,62}$/.test(name) && !/^--tw-/.test(name) && !(name in names)) names[name] = 0;
      }
    };
    var used = [];
    eachRule(function (rule) {
      see(rule.style);
      var css = rule.style.cssText;
      if (css.indexOf('var(') !== -1) used.push(css);
    });
    [document.documentElement, document.body].forEach(function (root) { if (root) see(root.style); });
    used.forEach(function (css) {
      (css.match(/var\(\s*--[A-Za-z0-9_-]+/g) || []).forEach(function (use) {
        var name = use.slice(use.indexOf('--'));
        if (name in names) names[name]++;
      });
    });
    var cs = getComputedStyle(el);
    var out = [];
    Object.keys(names).some(function (name) {
      var value = cs.getPropertyValue(name).trim();
      if (!value || value.length > 200 || /^(inherit|initial|unset|revert|revert-layer)$|currentcolor/i.test(value) ||
          !CSS.supports('color', value)) return false;
      var color = paint(value) || paint(computedColor(value) || '');
      if (color && color !== 'transparent') out.push({ name: name, value: color, refs: names[name] });
      return out.length === MAX_COLOR_VARS;
    });
    return out;
  }

  // Runs `visit(el, style, where)` for the elements of the page, not all of a
  // large one: `where` is `open` on the open slide of a deck, else `other`.
  function eachSeen(visit) {
    var list = deckAnnounced ? slides() : [];
    var slide = list[Math.max(0, activeIndex(list))] || null;
    var left = MAX_COLOR_ELEMENTS;
    var count = function (el, where) {
      if (CODE_TAGS.test(el.tagName.toUpperCase()) || el.hasAttribute('data-od-bridge-ui')) return;
      left--;
      visit(el, getComputedStyle(el), where);
    };
    var each = function (root, where, not) {
      count(root, where);
      var all = root.getElementsByTagName('*');
      for (var i = 0; i < all.length && left > 0; i++) if (!not || !not.contains(all[i])) count(all[i], where);
    };
    if (slide) each(slide, 'open', null);
    count(document.documentElement, 'other');
    if (document.body && left > 0) each(document.body, 'other', slide);
  }

  // `found` as a list, the most used first.
  function mostUsed(found, most) {
    return Object.keys(found).map(function (one) { return found[one]; }).sort(function (a, b) {
      return b.open - a.open || b.other - a.other;
    }).slice(0, most);
  }

  // The colours of texts, backgrounds, borders and drawings, each with how
  // often.
  function paintedColors(paint) {
    var found = Object.create(null);
    eachSeen(function (el, cs, where) {
      var add = function (value) {
        if (value === 'rgba(0, 0, 0, 0)' || value === 'none') return;
        var color = paint(value);
        if (!color || color === 'transparent') return;
        if (!found[color]) found[color] = { value: color, open: 0, other: 0 };
        found[color][where]++;
      };
      if (el.ownerSVGElement) {
        if (/^(path|rect|circle|ellipse|line|polyline|polygon|text|use)$/.test(el.localName)) {
          add(cs.fill);
          add(cs.stroke);
        }
        return;
      }
      if (hasOwnText(el)) add(cs.color);
      add(cs.backgroundColor);
      ['Top', 'Bottom'].forEach(function (side) {
        if (parseFloat(cs['border' + side + 'Width']) > 0 && cs['border' + side + 'Style'] !== 'none') add(cs['border' + side + 'Color']);
      });
    });
    return mostUsed(found, MAX_COLORS);
  }

  // The sizes and spaces that the page uses, for the marks of the rulers of
  // the strip (#696): by property, and `icon` for the width of an icon.
  var MAX_SIZES = 40;
  function tellSizes(ask, early) {
    var found = Object.create(null);
    eachSeen(function (el, cs, where) {
      if (el.ownerSVGElement || !el.getClientRects().length) return;
      var add = function (prop, value) {
        var n = /^[\d.]+px$/.test(value) ? Math.round(parseFloat(value) * 100) / 100 : 0;
        if (!n) return;
        var of = found[prop] || (found[prop] = Object.create(null));
        if (!of[n]) of[n] = { value: n, open: 0, other: 0 };
        of[n][where]++;
      };
      // One length for all sides or corners; more of them are no mark.
      var even = function (prop) {
        var parts = SIDES[prop].map(function (p) { return cs.getPropertyValue(p); });
        if (parts.every(function (p) { return p === parts[0]; })) add(prop, parts[0]);
      };
      if (hasOwnText(el)) add('font-size', cs.fontSize);
      if (paints(cs) || isPicture(el) || parseFloat(cs.borderTopWidth) > 0) even('border-radius');
      even('padding');
      if (/^(section|header|footer|nav|main)$/.test(el.localName)) {
        add('padding-top', cs.paddingTop);
        add('padding-bottom', cs.paddingBottom);
      }
      if (/^(img|picture|video)$/.test(el.localName)) add('width', cs.width);
      if (el.localName === 'svg') add('icon', cs.width);
    });
    var sizes = {};
    Object.keys(found).forEach(function (prop) { sizes[prop] = mostUsed(found[prop], MAX_SIZES); });
    postKeyed({
      type: 'od:page-sizes', key: EDIT_KEY, selector: ask.selector, element: ask.key, early: !!early,
      deck: !!deckAnnounced, sizes: sizes
    });
  }

  function matches(el, rule) {
    try {
      return el.matches(rule.selectorText);
    } catch (_) {
      return false;
    }
  }

  // The properties that the page sets for `el` by the width of the window:
  // a value set by hand takes the place of each of them.
  function smallScreenProps(el) {
    var found = Object.create(null);
    eachRule(function (rule, sized) {
      if (!sized || !matches(el, rule)) return;
      INSPECT_PROPS.forEach(function (p) {
        if ((SIDES[p] || [p]).some(function (s) { return rule.style.getPropertyValue(s) !== ''; })) found[p] = true;
      });
    });
    return Object.keys(found);
  }

  // Whether a part of the icon `svg` is painted with the text colour.
  function usesTextColor(svg) {
    var word = /currentcolor/i;
    var parts = [svg].concat([].slice.call(svg.querySelectorAll('*')));
    [].forEach.call(svg.querySelectorAll('use'), function (use) {
      var id = String(use.getAttribute('href') || use.getAttribute('xlink:href') || '');
      var shape = id[0] === '#' ? document.getElementById(id.slice(1)) : null;
      if (shape) parts.push.apply(parts, [shape].concat([].slice.call(shape.querySelectorAll('*'))));
    });
    var rules = [];
    eachRule(function (rule) {
      if (word.test(rule.style.getPropertyValue('fill') + rule.style.getPropertyValue('stroke'))) rules.push(rule);
    });
    return parts.some(function (el) {
      return ['fill', 'stroke', 'stop-color', 'style'].some(function (a) { return word.test(el.getAttribute(a) || ''); }) ||
        rules.some(function (rule) { return matches(el, rule); });
    });
  }

  // `#fc0 !important` as its value and its priority.
  function withPriority(value) {
    var m = /^([\s\S]*?)\s*!\s*important\s*$/i.exec(value);
    return m ? [m[1], 'important'] : [value, ''];
  }

  // Sets the override `own` of `prop` on `el`, with no transition, and notes
  // whether the page keeps its value all the same: a rule of the page (or an
  // animation) wins, to which the same value with `!important` would not lose.
  function applyOverride(el, prop, own) {
    var set = withPriority(own.value);
    own.kept = false;
    atOnce(el, function () {
      el.style.setProperty(prop, set[0], set[1]);
      if (set[1]) return;
      var read = function () {
        var cs = getComputedStyle(el);
        return (SIDES[prop] || [prop]).map(function (p) { return cs.getPropertyValue(p); }).join('|');
      };
      var now = read();
      el.style.setProperty(prop, set[0], 'important');
      own.kept = read() !== now;
      el.style.setProperty(prop, set[0], '');
    });
  }

  function setOverride(selector, key, prop, value) {
    var el = findEdited(selector);
    if (!el || !PROP_RE.test(String(prop))) return;
    prop = String(prop).toLowerCase();
    var kept = overrides[key] || (overrides[key] = { props: Object.create(null), background: null });
    kept.selector = selector;
    var own = kept.props;
    var hovered = own[prop] ? own[prop].hovered : pointerIn;
    var from = own[prop] ? own[prop].from : valueBefore(el, prop, own);
    var was = own[prop] && own[prop].was;
    if (!was && BACKGROUND.indexOf(prop) !== -1) {
      was = [];
      if (!kept.background) kept.background = inlineBackground(el);
    } else if (!was) {
      var inline = function (p) { return [p, el.style.getPropertyValue(p), el.style.getPropertyPriority(p)]; };
      var sides = SIDES[prop] || [];
      var apart = sides.some(function (p) { return own[p]; }) || (sides.length && !inline(prop)[1]);
      // A side tried alone before: this takes its place.
      was = apart ? sides.map(function (p) { return own[p] ? own[p].was[0] : inline(p); }) : [inline(prop)];
    }
    // Last, as it is set now.
    delete own[prop];
    own[prop] = { was: was, from: from, value: String(value), kept: false, hovered: hovered };
    (SIDES[prop] || []).forEach(function (p) { delete own[p]; });
    touch(el, 'style', function () { applyOverride(el, prop, own[prop]); });
    redrawOutlines();
  }

  // Styles set in one step, also on elements beside the one picked: [{ selector,
  // element, prop, value }]. The host hears of those that the page has no more.
  function setItems(items) {
    var gone = [];
    items.forEach(function (it) {
      var selector = String(it.selector || '');
      if (findEdited(selector)) setOverride(selector, keyIn(it), it.prop, it.value);
      else gone.push({ selector: selector, element: keyIn(it), prop: String(it.prop || '') });
    });
    if (gone.length) post('od:inspect-replay-skipped', { items: gone });
  }

  // ---------------------------------------------------------------------
  // Preview (#696): styles shown on the element picked while the pointer rests
  // on a colour, a font or an alignment, or a ruler is dragged. They are no
  // override: nothing is told to the host, and any message that reads or
  // changes the page takes them away first (`KEEPS_PREVIEW`).
  // ---------------------------------------------------------------------
  var PREVIEW_FADE = ' 120ms ease-out';
  var MAX_PREVIEW_MS = 50;
  var KEEPS_PREVIEW = /^od:(preview-set|preview-clear|place-request|mark|mark-cards|spaces|not-in-source|size-request|slide-state-request)$/;
  var clock = performance.now.bind(performance); // the page may have its own
  // { parts: [{ el, selector, was and set: its style attribute before and now }],
  // el: the one picked, prop, top: where that one was in the window, x and y:
  // where the page was scrolled to, scrolled, stays: a scroll does not move it }
  var preview = null;
  var slowPreviews = Object.create(null); // property: how many in a row were slow
  var afterPreview = [];

  // Runs `read` now, or once no preview is on the page.
  function whenPlain(read) {
    if (preview) afterPreview.push(read);
    else read();
  }

  // Whether the user can scroll the page: a script can also where it is cut.
  function scrolls() {
    var root = getComputedStyle(document.documentElement).overflowY;
    var body = document.body && getComputedStyle(document.body).overflowY;
    return !deckAnnounced && !/hidden|clip/.test(root === 'visible' ? body : root);
  }

  // Scrolls the page so that `el` is `top` from the top of the window again: a
  // larger text moves itself where its box is centred. `false`: a scroll does
  // not move it (`fixed`, `sticky`), and the page is where it was.
  function keepPlace(el, top) {
    var now = el.getBoundingClientRect().top;
    if (Math.abs(now - top) < 1) return true;
    if (!scrolls()) return false;
    var x = window.scrollX;
    var y = window.scrollY;
    window.scrollBy({ left: 0, top: now - top, behavior: 'instant' });
    var by = window.scrollY - y;
    if (!by || Math.abs(el.getBoundingClientRect().top - now + by) < 1) return true;
    window.scrollTo({ left: x, top: y, behavior: 'instant' });
    return false;
  }

  // Sets the attribute `name` of `el`, and notes it in `done`.
  function putAttribute(done, el, name, value) {
    done.push({ el: el, name: name, was: el.getAttribute(name), now: value });
    touch(el, name, function () {
      if (value === null) el.removeAttribute(name);
      else el.setAttribute(name, value);
    });
  }

  // Shows the picture `src` in the `<img>` `el`, and none of those that a
  // browser takes before it: of its `srcset`, and of the `<source>`s before it
  // in its `<picture>`. What it changed, for `hidePicture`.
  function showPicture(el, src) {
    var done = [];
    var drop = function (one) {
      ['srcset', 'sizes'].forEach(function (name) { if (one.hasAttribute(name)) putAttribute(done, one, name, null); });
    };
    if (el.parentElement && el.parentElement.localName === 'picture') {
      for (var o = el.previousElementSibling; o; o = o.previousElementSibling) if (o.localName === 'source') drop(o);
    }
    drop(el);
    putAttribute(done, el, 'src', src);
    return done;
  }

  // What a script of the page changed since stays.
  function hidePicture(done) {
    done.slice().reverse().forEach(function (d) {
      if (d.el.getAttribute(d.name) !== d.now) return;
      touch(d.el, d.name, function () {
        if (d.was === null) d.el.removeAttribute(d.name);
        else d.el.setAttribute(d.name, d.was);
      });
    });
  }

  // The pictures chosen and not saved, by the key of their element:
  // { el, src, done }. The host tells all of them each time.
  var pictures = Object.create(null);
  function holdPictures(items) {
    var next = Object.create(null);
    items.forEach(function (i) { if (i && typeof i.src === 'string') next[keyIn(i)] = i; });
    Object.keys(pictures).forEach(function (key) {
      var p = pictures[key];
      if (next[key] && next[key].src === p.src && p.el.isConnected) return;
      hidePicture(p.done);
      delete pictures[key];
    });
    Object.keys(next).forEach(function (key) {
      var el = pictures[key] ? null : findEdited(String(next[key].selector || ''));
      if (el && el.localName === 'img') pictures[key] = { el: el, src: next[key].src, done: showPicture(el, next[key].src) };
    });
    redrawOutlines();
  }

  // The picture `src` where another one is chosen in its place: as the page has
  // it, with its `srcset`. Null when `src` is not that one.
  function showOwnPicture(el, src) {
    var held = Object.keys(pictures).map(function (key) { return pictures[key]; }).filter(function (p) { return p.el === el; })[0];
    var own = held && held.done.some(function (d) { return d.name === 'src' && d.was === src; });
    if (!own) return null;
    var done = [];
    held.done.forEach(function (d) { putAttribute(done, d.el, d.name, d.was); });
    return done;
  }

  function previewPicture(el, selector, src) {
    clearPreview();
    if (el.localName !== 'img') return;
    var p = preview = {
      parts: [], el: el, selector: selector, prop: 'src', top: el.getBoundingClientRect().top,
      x: window.scrollX, y: window.scrollY, scrolled: window.scrollY, picture: null
    };
    p.picture = showOwnPicture(el, src) || showPicture(el, src);
    // Its size is known once it is here.
    p.placed = function () {
      if (preview !== p) return;
      keepPlace(el, p.top);
      p.scrolled = window.scrollY;
      redrawOutlines();
    };
    el.addEventListener('load', p.placed, { once: true });
    p.placed();
  }

  // `also`: the same moment on other elements, [{ selector, styles }] (all the
  // cards). It is one preview still.
  function setPreview(selector, styles, also) {
    var clean = function (list) {
      return (Array.isArray(list) ? list : []).filter(function (s) { return s && PROP_RE.test(String(s.prop)); });
    };
    var wanted = [{ selector: selector, styles: styles }].concat(Array.isArray(also) ? also.slice(0, MAX_CARDS) : []).map(function (w) {
      return { el: findEdited(String(w.selector || '')), selector: String(w.selector || ''), styles: clean(w.styles) };
    });
    var el = wanted[0].el;
    wanted = wanted.filter(function (w) { return w.el && w.styles.length; });
    var prop = wanted.length ? wanted[0].styles[0].prop : '';
    // Slow twice in a row: no more of them until the page loads again.
    if (!el || !prop || editing || slowPreviews[prop] >= 2) {
      clearPreview();
      return;
    }
    if (prop === 'src') {
      previewPicture(el, wanted[0].selector, String(wanted[0].styles[0].value));
      return;
    }
    var goesOn = preview && preview.prop === prop && preview.parts.length === wanted.length && preview.parts.every(function (p, i) {
      return p.el === wanted[i].el && p.el.getAttribute('style') === p.set;
    });
    if (!goesOn) clearPreview();
    if (!preview) {
      preview = {
        parts: wanted.map(function (w) {
          return { el: w.el, selector: w.selector, was: w.el.getAttribute('style'), set: null };
        }),
        el: el, prop: prop, top: el.getBoundingClientRect().top, x: window.scrollX, y: window.scrollY, scrolled: 0
      };
    }
    var fades = /color$/.test(prop) && !matchMedia('(prefers-reduced-motion: reduce)').matches;
    var start = clock();
    wanted.forEach(function (w, i) {
      touch(w.el, 'style', function () {
        w.el.style.setProperty('transition', fades ? w.styles.map(function (s) { return s.prop + PREVIEW_FADE; }).join(', ') : 'none', 'important');
        w.styles.forEach(function (s) {
          // One that wins over a rule of the page goes on so.
          w.el.style.setProperty(s.prop, String(s.value), w.el.style.getPropertyPriority(s.prop));
        });
      });
      preview.parts[i].set = w.el.getAttribute('style');
    });
    if (!preview.stays) preview.stays = !keepPlace(el, preview.top);
    slowPreviews[prop] = clock() - start > MAX_PREVIEW_MS ? (slowPreviews[prop] || 0) + 1 : 0;
    preview.scrolled = window.scrollY;
    redrawOutlines();
  }

  function clearPreview() {
    var p = preview;
    if (!p) return;
    preview = null;
    if (p.picture) {
      p.el.removeEventListener('load', p.placed);
      hidePicture(p.picture);
    }
    p.parts.forEach(putBackPart);
    if (window.scrollY === p.scrolled && p.scrolled !== p.y) window.scrollTo({ left: p.x, top: p.y, behavior: 'instant' });
    redrawOutlines();
    afterPreview.splice(0).forEach(function (read) { later(function () { whenPlain(read); }); });
  }

  // The style that the element `p` of a preview had.
  function putBackPart(p) {
    var el = p.el;
    if (!el.isConnected) {
      // A script made it again, with the preview in its HTML.
      var rec = recOf.get(el);
      el = (rec && madeAgain(rec)) || findEdited(p.selector);
      if (!el || el.getAttribute('style') !== p.set) el = null;
    }
    if (el) touch(el, 'style', function () {
      if (el.getAttribute('style') !== p.set) {
        // A script changed its style meanwhile: only the preview goes.
        var before = document.createElement(el.localName).style;
        before.cssText = p.was || '';
        var now = document.createElement(el.localName).style;
        now.cssText = p.set || '';
        atOnce(el, function () {
          [].forEach.call(now, function (name) {
            if (/^transition/.test(name) || el.style.getPropertyValue(name) !== now.getPropertyValue(name)) return;
            el.style.setProperty(name, before.getPropertyValue(name), before.getPropertyPriority(name));
          });
        });
        [].forEach.call(now, function (name) {
          if (!/^transition/.test(name) || el.style.getPropertyPriority(name) !== 'important') return;
          el.style.setProperty(name, before.getPropertyValue(name), before.getPropertyPriority(name));
        });
        return;
      }
      // Back at once, not in a transition of the page.
      el.style.cssText = (p.was || '') + ';transition:none!important';
      void getComputedStyle(el).color;
      if (p.was === null) el.removeAttribute('style');
      else el.setAttribute('style', p.was);
      // A page may forbid the attribute (its CSP), but not the property.
      if (p.was && !el.style.length) el.style.cssText = p.was;
    });
  }

  // The computed value of `prop` with none of `own`, the styles set by hand:
  // all sides may be set over single ones.
  function valueBefore(el, prop, own) {
    var cs = getComputedStyle(el);
    var sides = SIDES[prop];
    if (!sides) return cs.getPropertyValue(prop);
    return sides.map(function (p) { return own[p] ? own[p].from : cs.getPropertyValue(p); }).join(' ');
  }

  // The inline background of `el`. A shorthand with a `var()` in it says
  // nothing of its parts, so it is kept whole; else its two parts.
  function inlineBackground(el) {
    var all = el.style.getPropertyValue('background');
    return (all ? ['background'] : BACKGROUND).map(function (p) {
      return [p, el.style.getPropertyValue(p), el.style.getPropertyPriority(p)];
    });
  }

  function resetOverride(key, prop, selector) {
    if (!overrides[key]) return;
    var kept = overrides[key];
    var own = kept.props;
    var el = findEdited(selector || kept.selector);
    var putBack = function () {
      var background = kept.background;
      if (background && BACKGROUND.some(function (p) { return own[p] && (!prop || p === prop); })) {
        BACKGROUND.forEach(function (p) {
          if (!prop || p === prop) delete own[p];
          if (el) el.style.removeProperty(p);
        });
        background.forEach(function (w) { if (el && w[1]) el.style.setProperty(w[0], w[1], w[2]); });
        // The part that stays set goes over it again.
        var stays = BACKGROUND.filter(function (p) { return own[p]; });
        if (!stays.length) kept.background = null;
        stays.forEach(function (p) {
          var set = withPriority(own[p].value);
          if (el) el.style.setProperty(p, set[0], set[1]);
        });
      }
      // The last one first: a side set after all sides goes back to those.
      Object.keys(own).reverse().forEach(function (p) {
        if (prop && p !== prop) return;
        own[p].was.forEach(function (w) {
          if (!el) return;
          if (w[1]) el.style.setProperty(w[0], w[1], w[2]);
          else el.style.removeProperty(w[0]);
        });
        delete own[p];
      });
    };
    if (el) {
      touch(el, 'style', function () {
        atOnce(el, putBack);
        // A side set after all sides stays when those go back.
        Object.keys(own).forEach(function (p) {
          var all = Object.keys(SIDES).filter(function (s) { return SIDES[s].indexOf(p) !== -1; })[0];
          if (!all || all !== prop) return;
          // It was set over those: it goes back to what the page has.
          own[p].was = [[p, el.style.getPropertyValue(p), el.style.getPropertyPriority(p)]];
          applyOverride(el, p, own[p]);
        });
      });
    } else {
      putBack();
    }
    if (!Object.keys(own).length) delete overrides[key];
    redrawOutlines();
  }

  // An element named by its own data-od-id keeps that name whatever a
  // script does to its text; a path does not.
  function anchored(selector) {
    var steps = String(selector).split(' > ');
    return steps[steps.length - 1].indexOf('[data-od-id=') === 0;
  }

  // Puts unsaved overrides back after a reload, only onto an element that
  // still has the tag (and, unless anchored, the text) it had when the
  // override was set: a script may have moved the path. A text that a script
  // changes says nothing (`scripted`): the host asked the source. The host
  // hears of the ones left out.
  function replay(items) {
    var skipped = [];
    items.forEach(function (it) {
      if (!it) return;
      var selector = String(it.selector || '');
      var el = findEdited(selector);
      var same = el && (!it.tag || (el.tagName.toLowerCase() === String(it.tag) &&
          (it.scripted === true || anchored(selector) || plainText(el) === String(it.text || ''))));
      if (same) setOverride(selector, keyIn(it), it.prop, it.value);
      else skipped.push({ selector: selector, element: keyIn(it), prop: String(it.prop || '') });
    });
    if (skipped.length) post('od:inspect-replay-skipped', { items: skipped });
    // Whether the page of now keeps its own values.
    var tried = [];
    Object.keys(overrides).forEach(function (key) {
      var own = overrides[key].props;
      Object.keys(own).forEach(function (p) {
        tried.push({ selector: overrides[key].selector, element: key, prop: p, value: own[p].value, kept: own[p].kept });
      });
    });
    postKeyed({ type: 'od:inspect-tried', key: EDIT_KEY, items: tried });
  }

  function extractOverrides() {
    var items = [];
    var css = '';
    Object.keys(overrides).forEach(function (key) {
      var own = overrides[key].props;
      var sel = overrides[key].selector;
      var body = Object.keys(own).map(function (p) {
        items.push({ selector: sel, prop: p, value: own[p].value });
        return '  ' + p + ': ' + own[p].value + ';';
      });
      // As the page has it: the rule is for its CSS.
      var at = findEdited(sel);
      if (body.length) css += (at ? selectorFor(at) : sel) + ' {\n' + body.join('\n') + '\n}\n';
    });
    post('od:inspect-overrides', { items: items, css: css });
  }

  // ---------------------------------------------------------------------
  // Edit mode (#666): one press picks the element at once (`od:select`), a
  // double one makes a text-only element editable in place. Enter, Esc or
  // leaving it commits; the host writes the change back to the source. The
  // page's own handlers see no real press meanwhile (a link opens nothing, a
  // button runs nothing), nor a key while a text is typed. Every listener is
  // on the window, first of all, so no page listener runs before it. What a
  // page script dispatches itself passes: a carousel keeps turning.
  // ---------------------------------------------------------------------
  var editMode = false;
  var editDoc = null; // the host's file, echoed with each edit
  var editing = null;
  var FORM_FIELD = /^(SELECT|OPTION|INPUT|TEXTAREA|AUDIO|VIDEO)$/;

  // The elements with an unsaved override that hold `el` (or are it), with
  // the text the source check reads in them now: a text edit changes it, and
  // the override is put back only on an element that reads as it says.
  function printsAround(el) {
    var out = [];
    Object.keys(overrides).forEach(function (key) {
      var sel = overrides[key].selector;
      var holder = findEdited(sel);
      if (holder && holder.contains(el)) out.push({ selector: sel, element: key, text: plainText(holder) });
    });
    return out;
  }

  // What was typed so far, for the host: it holds a reload of this page back
  // meanwhile, and writes the text itself if this page goes first.
  function reportTyping() {
    var cur = editing;
    postKeyed({
      type: 'od:text-typing',
      key: EDIT_KEY,
      active: !!cur,
      selector: cur ? cur.selector : '',
      element: cur ? cur.key : '',
      tag: cur ? cur.el.tagName.toLowerCase() : '',
      before: cur ? cur.before : '',
      text: cur ? cur.el.textContent || '' : '',
      doc: cur ? cur.doc : null,
      alike: cur ? cur.alike : null
    });
  }

  function finishEdit() {
    var cur = editing;
    if (!cur) return;
    editing = null;
    var el = cur.el;
    if (cur.gone) cur.gone.disconnect();
    touch(el, 'contenteditable', function () { el.removeAttribute('contenteditable'); });
    if (cur.select) {
      touch(el, 'style', function () {
        el.style.setProperty('-webkit-user-select', cur.select.was, cur.select.priority);
      });
    }
    showOverlay(null);
    var text = el.textContent || '';
    if (text !== cur.before) {
      postKeyed({
        type: 'od:text-edit',
        key: EDIT_KEY,
        selector: cur.selector,
        element: cur.key,
        odId: el.getAttribute('data-od-id'),
        tag: el.tagName.toLowerCase(),
        before: cur.before,
        text: text,
        doc: cur.doc,
        alike: cur.alike,
        printsBefore: cur.prints,
        prints: printsAround(el)
      });
    }
    reportTyping();
  }

  // Elements the host found no source for (#692), such as those a script of
  // the page made. By node, not by path: another may take the path later.
  var notInSource = new WeakSet();

  // The host's answer to the last inspect: it is about the element inspected
  // then, if that is still the one at the path (a script may have put
  // another before it meanwhile). It ends a text edit just started there,
  // unless the text was changed: that is the user's, and the host keeps it.
  // `not` false: the source has its text after all (a counter got to it).
  function markNotInSource(selector, key, not) {
    var el = findEdited(selector);
    if (!el || !inspectedAt || inspectedAt.key !== key || inspectedAt.el !== el) return;
    if (!not) {
      notInSource.delete(el);
      return;
    }
    notInSource.add(el);
    if (editing && wholeIcon(editing.el) === el && (editing.el.textContent || '') === editing.before) finishEdit();
  }

  // `false` when `el` holds no text of its own alone, or its text is not in
  // the source.
  function startEdit(el) {
    // A text in an icon: the panel spoke of the whole icon.
    if (!editMode || !isTextOnly(el) || notInSource.has(el) || notInSource.has(wholeIcon(el))) return false;
    if (editing && editing.el === el) return true;
    finishEdit();
    editing = {
      el: el,
      before: el.textContent || '',
      selector: editSelector(el),
      key: editKey(el),
      alike: alike(el),
      doc: editDoc,
      prints: printsAround(el),
      select: null,
      gone: null
    };
    // WebKit types nothing into text that cannot be selected (a button's).
    if (getComputedStyle(el).getPropertyValue('-webkit-user-select') === 'none') {
      editing.select = {
        was: el.style.getPropertyValue('-webkit-user-select'),
        priority: el.style.getPropertyPriority('-webkit-user-select')
      };
      touch(el, 'style', function () { el.style.setProperty('-webkit-user-select', 'text', 'important'); });
    }
    touch(el, 'contenteditable', function () { el.setAttribute('contenteditable', 'plaintext-only'); });
    // Taken out by a script of the page: no focusout comes.
    if (typeof MutationObserver === 'function') {
      editing.gone = new MutationObserver(function () {
        if (editing && !editing.el.isConnected) finishEdit();
      });
      editing.gone.observe(document, { childList: true, subtree: true });
    }
    showOverlay(el);
    window.focus();
    el.focus();
    try {
      var range = document.createRange();
      range.selectNodeContents(el);
      var sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(range);
    } catch (_) {}
    reportTyping();
    return true;
  }

  function setEditMode(on, doc) {
    if (!on) finishEdit();
    editMode = !!on;
    if (!on) {
      markCards([]);
      setSpaces(null);
    }
    editDoc = typeof doc === 'string' ? doc : null;
  }

  function inButton(el) {
    return !!el.closest('button, summary');
  }

  function typingIn(target) {
    return !!editing && !!target && target.nodeType === 1 && editing.el.contains(target);
  }

  // The last press began in the text being typed: let go outside it, a
  // selection dragged out, its click is on the element around both.
  var pressedInText = false;

  function onEditPress(e) {
    if (!editMode || !e.isTrusted || onSpacePointer(e)) return;
    e.stopImmediatePropagation();
    var inside = typingIn(e.target);
    switch (e.type) {
      case 'mousedown':
        pressedInText = inside;
        if (inside) return;
        finishEdit();
        // A field would open its list or take the focus: it is picked only.
        if (e.target && FORM_FIELD.test(e.target.tagName)) {
          e.preventDefault();
          window.focus();
        }
        return;
      case 'dragstart':
        if (!inside) e.preventDefault();
        return;
      case 'click': {
        e.preventDefault();
        // The second click of a double one picks nothing new.
        var el = inside || pressedInText || e.detail > 1 ? null : pickTarget(e.target);
        if (el) pick(el);
        return;
      }
      case 'dblclick':
        if (inside) return;
        e.preventDefault();
        if (!startEdit(e.target)) post('od:text-refused', {});
        return;
      case 'auxclick':
      case 'submit':
        e.preventDefault();
        return;
      default:
    }
  }
  ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'click', 'dblclick', 'auxclick', 'dragstart',
    'submit'].forEach(function (type) {
    window.addEventListener(type, onEditPress, true);
  });
  ['touchstart', 'touchend'].forEach(function (type) {
    window.addEventListener(type, onEditPress, { capture: true, passive: true });
  });

  // The element a key acts on: the one with the focus, unless it is the
  // page itself or a field that takes the key as text.
  function keyTarget() {
    var at = document.activeElement;
    if (!at || at === document.body || at === document.documentElement) return null;
    return at;
  }

  function onEditKey(e) {
    if (!editMode || !e.isTrusted) return;
    var down = e.type === 'keydown';
    if (editing) {
      e.stopImmediatePropagation();
      // An input method's own Enter or Esc ends its word, not the edit
      // (WebKit says 229 on the key that ended it).
      if (!down || e.isComposing || e.keyCode === 229) return;
      if ((e.key === 'Enter' && !e.shiftKey) || e.key === 'Escape') {
        e.preventDefault();
        finishEdit();
      } else if (e.key === ' ' && inButton(editing.el)) {
        // A button takes Space as a press.
        e.preventDefault();
        document.execCommand('insertText', false, ' ');
      }
      return;
    }
    if (e.key === 'Escape') {
      e.stopImmediatePropagation();
      if (down) post('od:edit-esc', {});
      return;
    }
    // To the box around the one picked, and back. A deck does not see them.
    if (e.altKey && !e.metaKey && !e.ctrlKey && !e.shiftKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) {
      e.stopImmediatePropagation();
      e.preventDefault();
      if (down) post('od:edit-step', { up: e.key === 'ArrowUp' });
      return;
    }
    if (e.key !== 'Enter' && e.key !== ' ') return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    var at = keyTarget();
    if (at && (FORM_FIELD.test(at.tagName) || at.isContentEditable)) return;
    // Space with nothing focused scrolls, or moves a deck on.
    if (!at && (e.key === ' ' || !marked)) return;
    e.stopImmediatePropagation();
    e.preventDefault();
    if (!down) return;
    // Enter picks what has the focus; on the one picked, it types in it.
    if (!at || at === marked) {
      if (!startEdit(marked)) post('od:text-refused', {});
    } else {
      pick(at);
    }
  }
  ['keydown', 'keypress', 'keyup'].forEach(function (type) {
    window.addEventListener(type, onEditKey, true);
  });

  window.addEventListener('input', function (e) {
    if (!typingIn(e.target)) return;
    showOverlay(editing.el);
    reportTyping();
  }, true);

  // Text the host is writing from its panel, shown at once: the overrides
  // around it are told the text they hold from now on.
  function setText(selector, text) {
    var el = findEdited(selector);
    // Also one emptied before: it gets its text back.
    if (!el || el.children.length) return;
    el.textContent = String(text);
    postKeyed({ type: 'od:text-prints', key: EDIT_KEY, prints: printsAround(el) });
  }

  // Hidden (screen locked or off with Contour in front: no focusout), the
  // host may swap this page for its still after a while: keep what was typed
  // as a blur would (#389).
  document.addEventListener('visibilitychange', function () {
    if (document.hidden) finishEdit();
  });
  // WebKit takes the focus off a button as soon as the caret is in it, and
  // the typing goes on: there only the frame losing the focus ends it (or a
  // press elsewhere, `onEditPress`).
  document.addEventListener('focusout', function (e) {
    if (editing && e.target === editing.el && !inButton(editing.el)) finishEdit();
  }, true);
  window.addEventListener('blur', function (e) {
    if (e.target === window) finishEdit();
  });

  // ---------------------------------------------------------------------
  // Palette: recolor the page in one of five presets. Chromatic colors
  // take the preset's hue and keep their own lightness (and saturation,
  // above a floor), so tints stay tints; mono-noir drops saturation.
  // Root custom properties are recolored too. Everything set here is
  // recorded and undone on the next swap.
  // ---------------------------------------------------------------------
  var PALETTES = {
    coral: { hue: 10, floor: 0.55 },
    electric: { hue: 262, floor: 0.55 },
    'acid-forest': { hue: 142, floor: 0.55 },
    risograph: { hue: 349, floor: 0.6 },
    'mono-noir': { mono: true }
  };
  var PALETTE_WALK_LIMIT = 10000;
  var paletteId = null;
  var paletteUndo = [];
  var colorProbe = null;

  function rgbOf(value) {
    var m = /^rgba?\(([^)]+)\)$/.exec(String(value || '').trim());
    if (!m) return null;
    var p = m[1].split(/[\s,/]+/).filter(Boolean).map(parseFloat);
    if (p.length < 3) return null;
    return { r: p[0] / 255, g: p[1] / 255, b: p[2] / 255, a: p.length > 3 ? p[3] : 1 };
  }

  function toHsl(c) {
    var max = Math.max(c.r, c.g, c.b);
    var min = Math.min(c.r, c.g, c.b);
    var l = (max + min) / 2;
    var d = max - min;
    if (!d) return { h: 0, s: 0, l: l };
    var s = d / (1 - Math.abs(2 * l - 1));
    var h;
    if (max === c.r) h = ((c.g - c.b) / d + 6) % 6;
    else if (max === c.g) h = (c.b - c.r) / d + 2;
    else h = (c.r - c.g) / d + 4;
    return { h: h * 60, s: s, l: l };
  }

  function hslCss(h, s, l, a) {
    var pct = function (x) {
      return Math.round(Math.max(0, Math.min(1, x)) * 1000) / 10 + '%';
    };
    return 'hsl(' + Math.round(h) + ' ' + pct(s) + ' ' + pct(l) + (a < 1 ? ' / ' + a : '') + ')';
  }

  // The recolored value, or null for grays, near-black/white and faint paint.
  function recolor(value, palette) {
    var c = rgbOf(value);
    if (!c || c.a < 0.3) return null;
    var hsl = toHsl(c);
    if (hsl.s < 0.08 || hsl.l < 0.04 || hsl.l > 0.98) return null;
    if (palette.mono) return hslCss(0, 0, hsl.l, c.a);
    return hslCss(palette.hue, Math.max(hsl.s, palette.floor * 0.7), hsl.l, c.a);
  }

  function computedColor(raw) {
    if (!colorProbe) {
      colorProbe = document.createElement('span');
      colorProbe.setAttribute('data-od-bridge-ui', '');
      colorProbe.style.display = 'none';
      document.documentElement.appendChild(colorProbe);
    }
    colorProbe.style.color = '';
    colorProbe.style.color = raw;
    return colorProbe.style.color ? getComputedStyle(colorProbe).color : null;
  }

  function setInline(el, prop, value) {
    paletteUndo.push({ el: el, prop: prop, was: el.style.getPropertyValue(prop), pri: el.style.getPropertyPriority(prop) });
    touch(el, 'style', function () { el.style.setProperty(prop, value, 'important'); });
  }

  function rootTokens() {
    var names = [];
    var walk = function (rules) {
      for (var i = 0; rules && i < rules.length; i++) {
        var r = rules[i];
        if (r.selectorText && /(^|,)\s*(:root|html|body)\s*(,|$)/.test(r.selectorText)) {
          for (var j = 0; j < r.style.length; j++) {
            if (r.style[j].indexOf('--') === 0) names.push(r.style[j]);
          }
        }
        if (r.cssRules) walk(r.cssRules);
      }
    };
    for (var s = 0; s < document.styleSheets.length; s++) {
      try {
        walk(document.styleSheets[s].cssRules);
      } catch (_) {}
    }
    return names;
  }

  function applyPalette(id) {
    for (var i = paletteUndo.length - 1; i >= 0; i--) {
      var u = paletteUndo[i];
      touch(u.el, 'style', function () {
        if (u.was) u.el.style.setProperty(u.prop, u.was, u.pri);
        else u.el.style.removeProperty(u.prop);
      });
    }
    paletteUndo = [];
    var palette = PALETTES[id];
    paletteId = palette ? id : null;
    if (palette) {
      var root = document.documentElement;
      var cs = getComputedStyle(root);
      rootTokens().forEach(function (name) {
        var raw = cs.getPropertyValue(name).trim();
        var next = raw && raw.indexOf('var(') < 0 ? recolor(computedColor(raw), palette) : null;
        if (next) setInline(root, name, next);
      });
      var all = document.body ? document.body.getElementsByTagName('*') : [];
      for (var k = 0; k < all.length && k < PALETTE_WALK_LIMIT; k++) {
        var el = all[k];
        if (el.hasAttribute('data-od-bridge-ui')) continue;
        var st = getComputedStyle(el);
        [['color', st.color], ['background-color', st.backgroundColor], ['border-color', st.borderTopColor],
          ['fill', el.hasAttribute('fill') ? st.fill : ''], ['stroke', el.hasAttribute('stroke') ? st.stroke : '']]
          .forEach(function (pair) {
            var next = pair[1] ? recolor(pair[1], palette) : null;
            if (next) setInline(el, pair[0], next);
          });
      }
    }
    post('od:palette-state', { id: paletteId });
  }

  // ---------------------------------------------------------------------
  // Tweaks: the artifact declares its knobs as JSON in a
  // `script[type="application/json"][data-od-tweaks]` element
  // ({"tweaks": [...]}, see README.md) and the host draws the panel. A value lands on a root custom property
  // (`var`) or a root attribute (`attr`); `od:tweak` fires on window too.
  // ---------------------------------------------------------------------
  var TWEAK_TYPES = { color: 1, range: 1, select: 1, toggle: 1, text: 1 };
  var MAX_TWEAKS = 24;
  var tweakDefs = [];

  function readTweaks() {
    var node = document.querySelector('script[type="application/json"][data-od-tweaks]');
    if (!node) return [];
    var list;
    try {
      var data = JSON.parse(node.textContent || 'null');
      list = Array.isArray(data) ? data : data && data.tweaks;
    } catch (_) {
      return [];
    }
    if (!Array.isArray(list)) return [];
    return list.filter(function (t) {
      return t && typeof t.id === 'string' && /^[A-Za-z0-9_-]{1,40}$/.test(t.id) && TWEAK_TYPES[t.type] &&
        ((typeof t.var === 'string' && /^--[A-Za-z0-9_-]{1,60}$/.test(t.var)) ||
          (typeof t.attr === 'string' && /^data-[a-z0-9-]{1,40}$/.test(t.attr)));
    }).slice(0, MAX_TWEAKS);
  }

  function setTweak(id, value) {
    var def = null;
    for (var i = 0; i < tweakDefs.length; i++) if (tweakDefs[i].id === id) def = tweakDefs[i];
    if (!def) return;
    var v = value;
    if (def.type === 'toggle') {
      var on = v === true || v === 'true';
      v = on ? (def.on != null ? def.on : 'true') : (def.off != null ? def.off : 'false');
    }
    v = String(v).slice(0, 200);
    if (def.type === 'range' && def.unit) v += String(def.unit);
    if (def.var) document.documentElement.style.setProperty(def.var, v);
    else document.documentElement.setAttribute(def.attr, v);
    try {
      window.dispatchEvent(new CustomEvent('od:tweak', { detail: { id: id, value: v } }));
    } catch (_) {}
  }

  function announceTweaks() {
    tweakDefs = readTweaks();
    post('od:tweaks', { tweaks: tweakDefs });
  }

  // ---------------------------------------------------------------------
  // Accessibility check (#527): the rules of `od-a11y.js` on the page as it
  // renders now. In a deck, a finding names the slide holding its element.
  // Keyed: the host takes findings only from the bridge.
  // ---------------------------------------------------------------------
  var MAX_A11Y_FINDINGS = 200;

  function a11yCheck(requestId) {
    var findings = [];
    var error = null;
    try {
      if (!A11Y_CHECK) throw new Error('the check is not part of this bridge');
      var res = A11Y_CHECK({});
      findings = (res && Array.isArray(res.findings) ? res.findings : []).slice(0, MAX_A11Y_FINDINGS);
    } catch (e) {
      error = String((e && e.message) || e || 'failed');
    }
    var list = deckAnnounced ? slides() : [];
    var out = [];
    for (var i = 0; i < findings.length; i++) {
      var f = findings[i] || {};
      var slide = null;
      var el = f.selector ? find(f.selector) : null;
      for (var k = 0; el && k < list.length; k++) {
        if (list[k].contains(el)) {
          slide = k + 1;
          break;
        }
      }
      out.push({
        severity: String(f.severity || 'P2'),
        id: String(f.id || ''),
        message: String(f.message || ''),
        fix: String(f.fix || ''),
        snippet: f.snippet == null ? null : String(f.snippet),
        selector: f.selector == null ? null : String(f.selector),
        measure: f.measure == null ? null : String(f.measure),
        slide: slide
      });
    }
    postKeyed({
      type: 'od:a11y-result',
      key: EDIT_KEY,
      requestId: String(requestId == null ? '' : requestId),
      findings: out,
      error: error
    });
  }

  // ---------------------------------------------------------------------
  // Host messages. Registered before any author listener, so a deck that
  // speaks `od:slide` itself is not driven twice.
  // ---------------------------------------------------------------------
  window.addEventListener('message', function (e) {
    if (host && e.source !== host) return;
    var data = e.data;
    if (!data || typeof data.type !== 'string' || data.type.indexOf('od:') !== 0) return;
    // What was shown is chosen now: it stays where it is in the window.
    var held = preview && data.type === 'od:inspect-set' ? preview.el : null;
    var top = held && held.getBoundingClientRect().top;
    var stays = held && preview.stays;
    if (!KEEPS_PREVIEW.test(data.type)) clearPreview();
    switch (data.type) {
      case 'od:slide':
        e.stopImmediatePropagation();
        if (data.protocolVersion != null && data.protocolVersion !== PROTOCOL_VERSION) return;
        navigate(data.action, data.index, data.requestId);
        break;
      case 'od:slide-state-request':
        reportState(true);
        break;
      case 'od:select-mode':
        setSelectMode(data.enabled, data.exact);
        break;
      case 'od:snapshot':
        snapshot(data);
        break;
      case 'od:locate':
        locating = Array.isArray(data.items) ? data.items.slice(0, MAX_LOCATE) : null;
        locate();
        break;
      case 'od:mark':
        mark(data.selector ? String(data.selector) : null, !!data.scroll,
          typeof data.text === 'string' ? data.text : null);
        break;
      case 'od:mark-cards':
        markCards(data.items);
        break;
      case 'od:spaces':
        setSpaces(data);
        break;
      case 'od:layers-request':
        layers();
        break;
      case 'od:size-request':
        lastSize = '';
        queueSize();
        break;
      case 'od:inspect':
        inspectResult(String(data.selector || ''), keyIn(data), typeof data.text === 'string' ? data.text : null);
        break;
      case 'od:page-colors-request':
        askColors(String(data.selector || ''), keyIn(data));
        break;
      case 'od:inspect-set':
        if (Array.isArray(data.items)) setItems(data.items);
        else setOverride(String(data.selector || ''), keyIn(data), data.prop, data.value);
        if (held && !stays) keepPlace(held, top);
        if (held) redrawOutlines();
        inspectResult(String(data.selector || ''), keyIn(data), null, true);
        break;
      case 'od:preview-set':
        setPreview(String(data.selector || ''), data.styles, data.also);
        break;
      case 'od:preview-clear':
        clearPreview();
        break;
      case 'od:pictures':
        holdPictures(Array.isArray(data.items) ? data.items.slice(0, MAX_LOCATE) : []);
        break;
      case 'od:outline':
        hovered = null;
        showOverlay(data.selector ? findEdited(String(data.selector)) : null);
        break;
      case 'od:place-request':
        tellPlace(String(data.selector || ''), keyIn(data));
        break;
      case 'od:inspect-reset':
        if (data.selector == null) {
          Object.keys(overrides).forEach(function (key) {
            resetOverride(key, null);
          });
        } else {
          if (Array.isArray(data.items)) {
            data.items.forEach(function (it) { resetOverride(keyIn(it), String(it.prop), String(it.selector || '')); });
          } else {
            resetOverride(keyIn(data), data.prop ? String(data.prop) : null, String(data.selector));
          }
          inspectResult(String(data.selector), keyIn(data), null, true);
        }
        break;
      case 'od:inspect-replay':
        replay(Array.isArray(data.items) ? data.items.slice(0, MAX_LOCATE) : []);
        break;
      case 'od:inspect-extract':
        extractOverrides();
        break;
      case 'od:edit-mode':
        setEditMode(data.enabled, data.doc);
        break;
      case 'od:text-start':
        if (!startEdit(findEdited(String(data.selector || '')))) post('od:text-refused', {});
        break;
      case 'od:not-in-source':
        markNotInSource(String(data.selector || ''), keyIn(data), data.not !== false);
        break;
      case 'od:text-set':
        setText(String(data.selector || ''), data.text);
        break;
      case 'od:palette':
        applyPalette(typeof data.id === 'string' ? data.id : null);
        break;
      case 'od:tweaks-request':
        announceTweaks();
        break;
      case 'od:tweak-set':
        setTweak(String(data.id || ''), data.value);
        break;
      case 'od:a11y-check':
        a11yCheck(data.requestId);
        break;
      default:
        break;
    }
  });

  // ---------------------------------------------------------------------
  // Export fit: what the daemon's exporters accept for this page, by their
  // own rules, so the Export menu offers only those. Selectors are
  // `od_export::renderer::SLIDE_SELECTOR` and `SLIDE_CLONE_SELECTOR`
  // (od-render-cdp tests keep them equal).
  // ---------------------------------------------------------------------
  var EXPORT_SLIDE_SELECTOR = '.slide, [data-screen-label], .deck-slide, .ppt-slide';
  var EXPORT_SLIDE_CLONE_SELECTOR = '.mini-slide, .overview, .notes-overlay, .thumb';
  var lastFit = '';

  function announceExportFit() {
    var slideCount = 0;
    var all = document.querySelectorAll(EXPORT_SLIDE_SELECTOR);
    for (var i = 0; i < all.length; i++) {
      if (!all[i].closest(EXPORT_SLIDE_CLONE_SELECTOR)) slideCount++;
    }
    var fit = {
      slides: slideCount,
      composition: !!document.querySelector('[data-composition-id]')
    };
    var key = fit.slides + ':' + fit.composition;
    if (key === lastFit) return;
    lastFit = key;
    post('od:export-fit', fit);
  }

  function onReady() {
    post('od:ready', {
      protocolVersion: PROTOCOL_VERSION,
      capabilities: [
        'deck', 'selection', 'locate', 'snapshot', 'size', 'redirect-guard', 'storage-shim',
        'inspect', 'text-edit', 'palette', 'tweaks', 'mark', 'layers', 'a11y'
      ]
    });
    watchSize();
    announceDeck();
    announceExportFit();
    announceTweaks();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', onReady);
  } else {
    later(onReady);
  }
  // Decks built by script after DOMContentLoaded.
  window.addEventListener('load', function () {
    announceDeck();
    announceExportFit();
    watchForDeck();
  });

  // A frame that loaded with no size: look again once it has one (#654).
  // Only then: a page looked at in full is not made a deck by a narrower
  // window (a strip of cards on a phone's width).
  window.addEventListener('resize', function () {
    if (deckUndecided && !deckAnnounced) announceDeck();
  });

  // Slides that render after `load` (fetched content, a framework's first
  // render): look again as the page changes, for a while.
  var DECK_WATCH_MS = 10000;
  function watchForDeck() {
    if (deckAnnounced || typeof MutationObserver !== 'function') return;
    var timer = 0;
    var watcher = new MutationObserver(function () {
      if (timer) return;
      timer = later(function () {
        timer = 0;
        announceDeck();
        if (deckAnnounced) watcher.disconnect();
      }, 100);
    });
    watcher.observe(document.documentElement, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['class', 'data-od-slide']
    });
    later(function () { watcher.disconnect(); }, DECK_WATCH_MS);
  }
})();
