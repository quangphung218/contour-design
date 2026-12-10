/*
 * Contour accessibility check (#527). Written from scratch. One function
 * expression, run on the page as it renders: by the daemon in Chrome
 * (`Renderer::evaluate_slides`, once per slide of a deck, for `od lint`)
 * and by the preview bridge in the app (`od:a11y-check`; od-preview
 * `BRIDGE_JS` puts this file in front of `od-bridge.js`). It returns
 * `{ findings: [...] }`, each in the shape of od-contracts `LintFinding`.
 *
 * Only elements that render are checked (a deck's hidden slides are
 * checked when shown). Colours go through a canvas, so `oklch()`, `lab()`,
 * `color()` and variables come out as the sRGB the screen shows.
 *
 * Must stay free of the closing script tag sequence: the bridge inlines it.
 */
(function odA11yCheck(opts) {
  'use strict';
  opts = opts || {};
  var MAX_PER_RULE = 25;
  // Tests set a higher cap to compare every finding (#564).
  var maxPerRule = opts.maxPerRule > 0 ? opts.maxPerRule : MAX_PER_RULE;
  var MIN_TARGET = 24;
  var CODE_TAGS = /^(SCRIPT|STYLE|TEMPLATE|NOSCRIPT|HEAD|TITLE|META|LINK)$/;
  var findings = [];
  var counts = {};
  // Rules that found more than `maxPerRule`: they stop looking (#564).
  var capped = {};

  function quoteAttr(v) {
    return '"' + String(v).replace(/\\/g, '\\\\').replace(/"/g, '\\"') + '"';
  }

  // The bridge's `selectorFor`, so `od:mark` finds the element.
  function selectorFor(el) {
    var parts = [];
    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {
      if (n.hasAttribute('data-od-id')) {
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

  function snippet(el) {
    var html = '';
    try {
      html = el.outerHTML || '';
    } catch (_) {}
    var end = html.indexOf('>');
    var start = end === -1 ? html : html.slice(0, end + 1);
    // Its text without the code of scripts and styles (the bridge's own
    // source sits in the page's first script) or the bridge's UI.
    var text = '';
    (function walk(n) {
      for (var c = n.firstChild; c && text.length < 200; c = c.nextSibling) {
        if (c.nodeType === 3) text += c.nodeValue;
        else if (c.nodeType === 1 && !CODE_TAGS.test(c.tagName.toUpperCase()) && !isOurs(c)) walk(c);
      }
    })(el);
    text = text.replace(/\s+/g, ' ').trim();
    var out = start + (text ? ' ' + text : '');
    out = out.replace(/\s+/g, ' ');
    return out.length > 160 ? out.slice(0, 159) + '\u2026' : out;
  }

  // One more finding of rule `id`. Past `maxPerRule`, the last one kept
  // says there are more (`more`, shown as "25+") and the rule is `full`:
  // its loop stops, as the rest would be dropped anyway.
  function add(severity, id, el, message, fix, measure) {
    if (capped[id]) return;
    if ((counts[id] || 0) >= maxPerRule) {
      capped[id] = true;
      for (var i = findings.length - 1; i >= 0; i--) {
        if (findings[i].id === id) {
          findings[i].more = true;
          break;
        }
      }
      return;
    }
    counts[id] = (counts[id] || 0) + 1;
    var f = { severity: severity, id: id, message: message, fix: fix };
    if (el) {
      f.selector = selectorFor(el);
      f.snippet = snippet(el);
    }
    if (measure) f.measure = measure;
    findings.push(f);
  }

  function full(id) {
    return !!capped[id];
  }

  function isOurs(el) {
    return !!(el.closest && el.closest('[data-od-bridge-ui]'));
  }

  function rendered(el) {
    if (!el || el.nodeType !== 1 || isOurs(el)) return false;
    if (!el.getClientRects || el.getClientRects().length === 0) return false;
    var cs = getComputedStyle(el);
    return cs.visibility !== 'hidden' && cs.visibility !== 'collapse';
  }

  function ariaHidden(el) {
    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {
      if (n.getAttribute('aria-hidden') === 'true') return true;
    }
    return false;
  }

  function all(selector) {
    var list = document.querySelectorAll(selector);
    var out = [];
    for (var i = 0; i < list.length; i++) {
      if (rendered(list[i]) && !ariaHidden(list[i])) out.push(list[i]);
    }
    return out;
  }

  // ------------------------------------------------------------------
  // Accessible names (the parts of the spec designs use).
  // ------------------------------------------------------------------
  function idsText(el, attr) {
    var ids = (el.getAttribute(attr) || '').split(/\s+/);
    var out = '';
    for (var i = 0; i < ids.length; i++) {
      var ref = ids[i] && document.getElementById(ids[i]);
      if (ref) out += ' ' + contentName(ref, true);
    }
    return out.trim();
  }

  // Text of `el`'s subtree as a name: text nodes, `alt` of images, an svg's
  // `title`, a nested control's label; aria-hidden parts left out unless
  // the content is referenced on purpose.
  function contentName(el, referenced) {
    var out = '';
    (function walk(n) {
      for (var c = n.firstChild; c; c = c.nextSibling) {
        if (c.nodeType === 3) {
          out += ' ' + c.nodeValue;
          continue;
        }
        if (c.nodeType !== 1 || CODE_TAGS.test(c.tagName.toUpperCase())) continue;
        if (!referenced && c.getAttribute('aria-hidden') === 'true') continue;
        var label = c.getAttribute('aria-label');
        if (label && label.trim()) {
          out += ' ' + label;
          continue;
        }
        var tag = c.tagName.toUpperCase();
        if (tag === 'IMG' || (tag === 'INPUT' && c.type === 'image')) {
          out += ' ' + (c.getAttribute('alt') || '');
          continue;
        }
        if (tag === 'SVG' || c.namespaceURI === 'http://www.w3.org/2000/svg') {
          var t = c.querySelector && c.querySelector('title');
          if (tag === 'SVG' && t) out += ' ' + t.textContent;
          else if (tag !== 'SVG') walk(c);
          continue;
        }
        walk(c);
      }
    })(el);
    return out.replace(/\s+/g, ' ').trim();
  }

  // The labels of each field, from the page's labels once (in page
  // order, as `el.labels` lists them): `el.labels` reads the whole page on
  // each call in Chromium, 2 s for 16,000 fields (#564). A label names
  // its `control`.
  var labelMap = null;

  function labelsOf(el) {
    if (!labelMap) {
      labelMap = new Map();
      var all = document.getElementsByTagName('label');
      for (var i = 0; i < all.length; i++) {
        var c = all[i].control;
        if (!c) continue;
        var list = labelMap.get(c);
        if (list) list.push(all[i]);
        else labelMap.set(c, [all[i]]);
      }
    }
    return labelMap.get(el) || [];
  }

  function name(el) {
    var byId = idsText(el, 'aria-labelledby');
    if (byId) return byId;
    var label = (el.getAttribute('aria-label') || '').trim();
    if (label) return label;
    var tag = el.tagName.toUpperCase();
    if (tag === 'INPUT') {
      var type = (el.getAttribute('type') || 'text').toLowerCase();
      if (type === 'button' || type === 'submit' || type === 'reset') {
        var v = (el.getAttribute('value') || '').trim();
        if (v) return v;
        if (type !== 'button') return type; // the browser's own "Submit" / "Reset"
      }
      if (type === 'image') return (el.getAttribute('alt') || '').trim();
    }
    if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA') {
      var labels = labelsOf(el);
      if (labels.length) {
        var text = '';
        for (var i = 0; i < labels.length; i++) text += ' ' + contentName(labels[i], false);
        if (text.trim()) return text.trim();
      }
      var ph = (el.getAttribute('placeholder') || '').trim();
      if (ph) return ph;
    } else {
      var own = contentName(el, false);
      if (own) return own;
    }
    return (el.getAttribute('title') || '').trim();
  }

  // ------------------------------------------------------------------
  // Rules on names.
  // ------------------------------------------------------------------
  function checkLang() {
    var lang = (document.documentElement.getAttribute('lang') || '').trim();
    if (!lang) {
      add('P2', 'html-has-lang', document.documentElement,
        'The page does not say its language (<html> has no lang).',
        'Set lang on <html> to the language of the text, e.g. <html lang="en">.');
    }
  }

  function checkImages() {
    all('img').some(function (el) {
      if (full('image-alt')) return true;
      if (el.hasAttribute('alt')) return;
      var role = (el.getAttribute('role') || '').toLowerCase();
      if (role === 'presentation' || role === 'none') return;
      if (name(el)) return;
      add('P1', 'image-alt', el, 'An image has no alt text.',
        'Add alt that says what the image shows, or alt="" when it is only decoration.');
    });
  }

  function checkButtons() {
    all('button, [role="button"], input[type="button"], input[type="submit"], input[type="reset"], input[type="image"]')
      .some(function (el) {
        if (full('button-name')) return true;
        if (name(el)) return;
        add('P1', 'button-name', el, 'A button has no accessible name (an icon alone does not name it).',
          'Give the button visible text, or an aria-label that says what it does.');
      });
  }

  function checkLinks() {
    all('a[href], [role="link"]').some(function (el) {
      if (full('link-name')) return true;
      if (name(el)) return;
      add('P1', 'link-name', el, 'A link has no accessible name.',
        'Give the link text that says where it goes, or an aria-label.');
    });
  }

  var UNLABELLED_TYPES = /^(hidden|button|submit|reset|image)$/;

  function checkLabels() {
    all('input, select, textarea').some(function (el) {
      if (full('label')) return true;
      var type = (el.getAttribute('type') || 'text').toLowerCase();
      if (el.tagName.toUpperCase() === 'INPUT' && UNLABELLED_TYPES.test(type)) return;
      if (name(el)) return;
      add('P1', 'label', el, 'A form field has no label.',
        'Add a <label for> (or wrap the field in a <label>), or an aria-label.');
    });
  }

  function headingLevel(el) {
    var m = /^H([1-6])$/.exec(el.tagName.toUpperCase());
    if (m) return Number(m[1]);
    var level = parseInt(el.getAttribute('aria-level') || '', 10);
    return level > 0 ? level : 2;
  }

  function checkHeadings() {
    var last = 0;
    all('h1, h2, h3, h4, h5, h6, [role="heading"]').some(function (el) {
      if (full('heading-order')) return true;
      var level = headingLevel(el);
      if (last && level > last + 1) {
        add('P2', 'heading-order', el,
          'Heading levels skip: h' + last + ' is followed by h' + level + '.',
          'Use the next level down (h' + (last + 1) + ') or restyle the heading with CSS.',
          'h' + last + ' \u2192 h' + level);
      }
      last = level;
    });
  }

  // ------------------------------------------------------------------
  // Target size (WCAG 2.2 AA 2.5.8, 24x24 CSS px).
  // ------------------------------------------------------------------
  // `lengths` keeps each parent's text length: a parent of many links
  // (a tag cloud) is read once, not once per link (#564).
  function inlineInText(el, lengths) {
    if (getComputedStyle(el).display !== 'inline') return false;
    var p = el.parentElement;
    if (!p) return false;
    var text = lengths.get(p);
    if (text === undefined) {
      text = (p.textContent || '').replace(/\s+/g, '').length;
      lengths.set(p, text);
    }
    var own = (el.textContent || '').replace(/\s+/g, '');
    return text > own.length;
  }

  var NATIVE_CONTROL = /^(INPUT|SELECT|TEXTAREA|BUTTON)$/;

  // Attributes that change the size the browser gives a control.
  var SIZE_ATTRS = ['type', 'size', 'value', 'multiple', 'rows', 'cols'];

  // The "user agent control" exception: a native control the author left
  // at the size the browser gives it. Measured against a new control of
  // the same kind with every author style reverted (`all: revert`), in a
  // hidden box of our own taken out again at once. Not a clone: a copy
  // would take the page's state with it (a checked radio joins the
  // page's group and unchecks it), and a deep one would construct the
  // page's custom elements again. The copy holds only what sizes it: the
  // size attributes, a button's text, a select's option texts.
  // The copy's size depends only on what it holds, so copies alike are
  // measured once (`sizes`, by tag, size attributes and text): a page of
  // 16,000 fields lays out a few copies, not 16,000 (#564).
  function browserSized(el, r, box, sizes) {
    var tag = el.tagName.toUpperCase();
    if (!NATIVE_CONTROL.test(tag)) return false;
    var copy = document.createElement(tag.toLowerCase());
    var key = tag;
    for (var i = 0; i < SIZE_ATTRS.length; i++) {
      var v = el.getAttribute(SIZE_ATTRS[i]);
      key += '\u0000' + (v === null ? '\u0001' : v);
      if (v !== null) copy.setAttribute(SIZE_ATTRS[i], v);
    }
    if (tag === 'BUTTON') {
      copy.textContent = el.textContent;
      key += '\u0000' + el.textContent;
    }
    if (tag === 'SELECT') {
      for (var j = 0; j < el.options.length; j++) {
        var o = document.createElement('option');
        o.textContent = el.options[j].text;
        key += '\u0000' + el.options[j].text;
        copy.appendChild(o);
      }
    }
    var c = sizes.get(key);
    if (!c) {
      copy.setAttribute('style', 'all: revert !important');
      box.appendChild(copy);
      var b = copy.getBoundingClientRect();
      box.removeChild(copy);
      c = { width: b.width, height: b.height };
      sizes.set(key, c);
    }
    return Math.abs(c.width - r.width) < 0.5 && Math.abs(c.height - r.height) < 0.5;
  }

  // Distance from (x, y) to the nearest point of rect `r`.
  function distanceTo(x, y, r) {
    var dx = Math.max(r.left - x, 0, x - r.right);
    var dy = Math.max(r.top - y, 0, y - r.bottom);
    return Math.sqrt(dx * dx + dy * dy);
  }

  function small(r) {
    return r.width < MIN_TARGET || r.height < MIN_TARGET;
  }

  // Targets by the 24 px cells their boxes cover (#564), so the spacing
  // exception reads the targets near one and not every target of the
  // page. A box over more than BIG_CELLS cells (a link around a whole
  // card) is read by every query instead.
  var BIG_CELLS = 64;

  function cell(v) {
    return Math.floor(v / MIN_TARGET);
  }

  function Grid() {
    this.cells = new Map();
    this.big = [];
  }

  Grid.prototype.put = function (left, top, right, bottom, item) {
    var x0 = cell(left), x1 = cell(right), y0 = cell(top), y1 = cell(bottom);
    if ((x1 - x0 + 1) * (y1 - y0 + 1) > BIG_CELLS) {
      this.big.push(item);
      return;
    }
    for (var x = x0; x <= x1; x++) {
      for (var y = y0; y <= y1; y++) {
        var key = x + ',' + y;
        var list = this.cells.get(key);
        if (list) list.push(item);
        else this.cells.set(key, [item]);
      }
    }
  };

  // Whether `hit` is true of an item in a cell the box meets (an item may
  // come more than once).
  Grid.prototype.any = function (left, top, right, bottom, hit) {
    for (var i = 0; i < this.big.length; i++) {
      if (hit(this.big[i])) return true;
    }
    for (var x = cell(left); x <= cell(right); x++) {
      for (var y = cell(top); y <= cell(bottom); y++) {
        var list = this.cells.get(x + ',' + y);
        if (!list) continue;
        for (var j = 0; j < list.length; j++) {
          if (hit(list[j])) return true;
        }
      }
    }
    return false;
  };

  // The "spacing" exception: a 24 px circle on the target's centre that
  // meets no other target, nor the circle of another small one. A box
  // that comes nearer than 12 px meets the 24 px square on the centre;
  // a small target's centre nearer than 24 px is in the 48 px square.
  function spacedApart(t, boxes, centres) {
    var x = t.r.left + t.r.width / 2;
    var y = t.r.top + t.r.height / 2;
    var half = MIN_TARGET / 2;
    var meets = boxes.any(x - half, y - half, x + half, y + half, function (o) {
      return o !== t && distanceTo(x, y, o.r) < half;
    });
    if (meets) return false;
    return !centres.any(x - MIN_TARGET, y - MIN_TARGET, x + MIN_TARGET, y + MIN_TARGET, function (o) {
      if (o === t) return false;
      var dx = o.r.left + o.r.width / 2 - x;
      var dy = o.r.top + o.r.height / 2 - y;
      return Math.sqrt(dx * dx + dy * dy) < MIN_TARGET;
    });
  }

  function checkTargets() {
    var targets = [];
    var boxes = new Grid();
    var centres = new Grid();
    all('a[href], button, input, select, textarea, summary, [role="button"], [role="link"], [role="checkbox"], [role="tab"]')
      .forEach(function (el) {
        var type = (el.getAttribute('type') || '').toLowerCase();
        if (el.tagName.toUpperCase() === 'INPUT' && type === 'hidden') return;
        var b = el.getBoundingClientRect();
        if (b.width === 0 || b.height === 0) return;
        // Plain numbers, read once: a DOMRect's getters cost on each read.
        var r = { left: b.left, top: b.top, right: b.right, bottom: b.bottom, width: b.width, height: b.height };
        var t = { el: el, r: r };
        targets.push(t);
        boxes.put(r.left, r.top, r.right, r.bottom, t);
        if (small(r)) {
          var cx = r.left + r.width / 2;
          var cy = r.top + r.height / 2;
          centres.put(cx, cy, cx, cy, t);
        }
      });
    // A test passes the pairwise check of every target as the reference.
    var spaced = typeof opts.spacedApart === 'function'
      ? function (t) { return opts.spacedApart(t, targets); }
      : function (t) { return spacedApart(t, boxes, centres); };
    var lengths = new Map();
    var sizes = new Map();
    var box = null;
    try {
      for (var i = 0; i < targets.length && !full('target-size'); i++) {
        var el = targets[i].el;
        var r = targets[i].r;
        if (!small(r)) continue;
        // A field with a label: clicking the label hits it too.
        if (labelsOf(el).length) continue;
        if (inlineInText(el, lengths)) continue;
        if (spaced(targets[i])) continue;
        if (NATIVE_CONTROL.test(el.tagName.toUpperCase())) {
          if (!box) {
            box = document.createElement('div');
            box.setAttribute('data-od-bridge-ui', '');
            box.setAttribute('aria-hidden', 'true');
            box.setAttribute('style', 'all: initial; position: absolute; left: -10000px; top: 0; visibility: hidden');
            (document.body || document.documentElement).appendChild(box);
          }
          if (browserSized(el, r, box, sizes)) continue;
        }
        var w = Math.round(r.width * 10) / 10;
        var h = Math.round(r.height * 10) / 10;
        add('P2', 'target-size', el,
          'A tap target is ' + w + '\u00d7' + h + ' px; WCAG 2.2 AA needs 24\u00d724.',
          'Make the control at least 24\u00d724 px (padding counts), or leave 24 px around it.',
          w + '\u00d7' + h + ' px, needs 24\u00d724');
      }
    } finally {
      if (box && box.parentNode) box.parentNode.removeChild(box);
    }
  }

  // ------------------------------------------------------------------
  // Colour contrast (WCAG 1.4.3 AA).
  // ------------------------------------------------------------------
  var canvas = null;
  var ctx2d = null;
  var colorCache = {};

  // [r, g, b, a] (0-255, alpha 0-1) of any CSS colour, as the browser
  // draws it in sRGB. `null` when the browser cannot read it.
  function rgba(css) {
    if (!css) return null;
    if (colorCache.hasOwnProperty(css)) return colorCache[css];
    var out = null;
    var m = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:\s*[,/]\s*([\d.]+%?))?\s*\)$/.exec(css);
    if (m) {
      var a = m[4] === undefined ? 1 : (m[4].slice(-1) === '%' ? parseFloat(m[4]) / 100 : parseFloat(m[4]));
      out = [Number(m[1]), Number(m[2]), Number(m[3]), a];
    } else {
      try {
        if (!canvas) {
          canvas = document.createElement('canvas');
          canvas.width = 1;
          canvas.height = 1;
          ctx2d = canvas.getContext('2d', { willReadFrequently: true });
        }
        if (ctx2d) {
          ctx2d.clearRect(0, 0, 1, 1);
          ctx2d.fillStyle = '#010203';
          ctx2d.fillStyle = css;
          // A value the canvas cannot parse keeps the sentinel.
          var parsed = ctx2d.fillStyle !== '#010203' || /^#010203$/i.test(css);
          if (parsed) {
            ctx2d.fillRect(0, 0, 1, 1);
            var d = ctx2d.getImageData(0, 0, 1, 1).data;
            out = [d[0], d[1], d[2], d[3] / 255];
          }
        }
      } catch (_) {}
    }
    colorCache[css] = out;
    return out;
  }

  function over(top, bottom) {
    var a = top[3] + bottom[3] * (1 - top[3]);
    if (a === 0) return [0, 0, 0, 0];
    var mix = function (i) {
      return (top[i] * top[3] + bottom[i] * bottom[3] * (1 - top[3])) / a;
    };
    return [mix(0), mix(1), mix(2), a];
  }

  function luminance(c) {
    var ch = function (v) {
      v /= 255;
      return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2]);
  }

  function hex(c) {
    var h = function (v) {
      var s = Math.round(v).toString(16);
      return s.length === 1 ? '0' + s : s;
    };
    return '#' + h(c[0]) + h(c[1]) + h(c[2]);
  }

  // The colour behind `el`'s text: its own background and its ancestors',
  // laid over each other down to the first opaque one (white below the
  // root, as the browser paints the canvas). `null` when an image or a
  // gradient is in the way: the colour behind cannot be told.
  function backdrop(el) {
    var layers = [];
    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {
      var cs = getComputedStyle(n);
      if (cs.backgroundImage && cs.backgroundImage !== 'none') return null;
      var c = rgba(cs.backgroundColor);
      if (c && c[3] > 0) {
        layers.push(c);
        if (c[3] >= 1) break;
      }
    }
    var out = [255, 255, 255, 1];
    for (var i = layers.length - 1; i >= 0; i--) out = over(layers[i], out);
    return out;
  }

  function ownText(el) {
    var text = '';
    for (var c = el.firstChild; c; c = c.nextSibling) {
      if (c.nodeType === 3) text += c.nodeValue;
    }
    return text.replace(/\s+/g, ' ').trim();
  }

  function checkContrast() {
    var els = document.body ? document.body.getElementsByTagName('*') : [];
    for (var i = 0; i < els.length && !full('color-contrast'); i++) {
      var el = els[i];
      if (CODE_TAGS.test(el.tagName.toUpperCase())) continue;
      if (el.namespaceURI !== 'http://www.w3.org/1999/xhtml') continue;
      if (!ownText(el) || !rendered(el)) continue;
      var cs = getComputedStyle(el);
      var fg = rgba(cs.color);
      if (!fg || fg[3] === 0) continue;
      var bg = backdrop(el);
      if (!bg) continue;
      var text = over(fg, bg);
      var l1 = luminance(text);
      var l2 = luminance(bg);
      var ratio = (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
      var size = parseFloat(cs.fontSize) || 16;
      var weight = parseInt(cs.fontWeight, 10) || 400;
      var large = size >= 24 || (size >= 18.66 && weight >= 700);
      var needs = large ? 3 : 4.5;
      if (ratio >= needs) continue;
      // Rounded as axe shows it, but never up to the threshold it misses.
      var shown = Math.round(ratio * 100) / 100;
      if (shown >= needs) shown = Math.floor(ratio * 100) / 100;
      add('P1', 'color-contrast', el,
        'Text contrast is ' + shown.toFixed(2) + ':1 (' + hex(text) + ' on ' + hex(bg) + '); WCAG AA needs ' +
          needs + ':1 for ' + (large ? 'large' : 'normal') + ' text.',
        'Darken the text or lighten the background (or the other way round) until the ratio reaches ' + needs + ':1.',
        shown.toFixed(2) + ':1, needs ' + needs + ':1');
    }
  }

  var rules = [checkLang, checkImages, checkButtons, checkLinks, checkLabels, checkHeadings, checkTargets, checkContrast];
  for (var r = 0; r < rules.length; r++) {
    try {
      rules[r]();
    } catch (_) {}
  }
  return { findings: findings };
})
