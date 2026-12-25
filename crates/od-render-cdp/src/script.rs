//! Page scripts run through `Runtime.evaluate`. Each returns a value or a
//! promise; selectors come from `od_export::renderer`.

use od_export::renderer::{HIDE_CHROME_SELECTOR, SLIDE_CLONE_SELECTOR, SLIDE_SELECTOR};

fn js_str(s: &str) -> String {
    serde_json::Value::String(s.to_owned()).to_string()
}

/// `function` returning the real slides (presenter clones filtered out).
fn slides_fn() -> String {
    format!(
        "function odSlides() {{ return Array.prototype.slice.call(document.querySelectorAll({})).filter(function (el) {{ return !el.closest({}); }}); }}",
        js_str(SLIDE_SELECTOR),
        js_str(SLIDE_CLONE_SELECTOR)
    )
}

/// What [`settle`] does with the page's animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Animations {
    /// Still exports (PDF, images, slides, layouts): show the page as it
    /// looks once its entrance animations end (QA-113).
    Finish,
    /// Films: leave them at their start, where the page's clock holds them
    /// (`film::FilmClock`); frames seek them one by one. A finished
    /// animation with fill `none` leaves `document.getAnimations()`, so a
    /// seek would no longer reach it and the film would not move.
    Play,
}

/// `function` returning every animation of the page.
/// `document.getAnimations()` leaves out shadow trees and frames, so the
/// animations are gathered from the document, every open shadow root and
/// every frame whose document can be read, at any depth. Closed shadow
/// roots cannot be reached, and animations a script draws itself frame by
/// frame are not seen. With `svgs`, a list, it adds the outermost `<svg>`
/// elements to it: each keeps the time of the `<animate>` elements in it.
const ALL_ANIMATIONS: &str = r"function odAllAnimations(svgs) {
    const out = [];
    const seen = new Set();
    const visit = (root) => {
      if (!root || seen.has(root)) return;
      seen.add(root);
      try { if (root.getAnimations) out.push(...root.getAnimations()); } catch (_) {}
      let els = [];
      try { els = root.querySelectorAll('*'); } catch (_) {}
      for (const el of els) {
        if (el.shadowRoot) visit(el.shadowRoot);
        if (svgs && el.localName === 'svg' && !el.ownerSVGElement && el.setCurrentTime) svgs.push(el);
        if (el.tagName === 'IFRAME' || el.tagName === 'FRAME') {
          try { visit(el.contentDocument); } catch (_) {}
        }
      }
    };
    visit(document);
    return out;
  }";

/// `async function` that ends every finite animation and transition
/// (CSS, Web Animations) and pauses the infinite ones at their start (the
/// same frame in every tab and every export, #532), then
/// waits two frames; again while that started new ones (a transition set
/// off by an `animationend` or by a script on load), up to 5 rounds.
/// Needs [`ALL_ANIMATIONS`] before it.
const FINISH_ANIMATIONS: &str = r"async function odFinishAnimations() {
    for (let round = 0; round < 5; round++) {
      let ended = 0;
      for (const a of odAllAnimations()) {
        try {
          const end = a.effect && a.effect.getComputedTiming ? a.effect.getComputedTiming().endTime : Infinity;
          if (Number.isFinite(end)) {
            if (a.playState !== 'finished') { a.finish(); ended++; }
          } else if (a.playState !== 'paused') {
            a.pause();
            a.currentTime = 0;
          }
        } catch (_) {}
      }
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      if (!ended) break;
    }
  }";

/// The browser's own `setTimeout`, for our scripts: [`plain_timers`] holds
/// the page's, and a page may have replaced it. Set in films and in the go
/// without a wait; `watch.js` counts none as long as ours.
const TIMERS: &str = "(window[Symbol.for('od.timers')] || window)";
/// Before a script of ours shows something new of a deck: see
/// [`plain_timers`].
const RENEW_TIMERS: &str =
    "if (window[Symbol.for('od.timers')]) window[Symbol.for('od.timers')].renew();";

/// Runs before any script of the page, in each of its frames, when it is
/// loaded once more because it was lost ([`crate::Purpose::Plain`]). What
/// took it away the first time is there again, most of all a timer that goes
/// elsewhere or never ends, and on a busy computer the export is not done
/// before that. So the page's timers run for 250 ms of their own time, the
/// delays added up, and no further: which ones run does not depend on how
/// long the export takes. An idle computer took about that long. A slide that
/// is shown has as long again for the timers it sets (`renew`); those held
/// before stay so.
///
/// A page that loads slowly had run more of them by then, and was there
/// still: they run up to `ran` ([`mark_here`]), if that is more.
pub fn plain_timers(ran: u64) -> String {
    PLAIN_TIMERS
        .replace("__OD_MOST__", &PLAIN_MOST.to_string())
        .replace("__OD_RAN__", &ran.to_string())
}

/// How far the timers of a page loaded once more run at least, ms.
pub const PLAIN_MOST: u64 = 250;

const PLAIN_TIMERS: &str = r"(() => {
  const MOST = __OD_MOST__;
  const { Math, Number, Reflect, Object, String, eval: runScript } = window;
  // When, by the delays, the last timer that ran was due.
  let time = 0;
  let until = Math.max(MOST, __OD_RAN__);
  const own = { renew() { until = time + MOST; } };
  for (const name of ['setTimeout', 'setInterval']) {
    const original = window[name].bind(window);
    own[name] = original;
    window[name] = { [name](fn, delay, ...args) {
      // As the browser reads it: `Infinity` is 0.
      const ms = Math.max(0, Number(delay) | 0);
      const last = until;
      let due = time + ms;
      return original(() => {
        if (due > last) return;
        time = Math.max(time, due);
        if (name === 'setInterval') due += Math.max(ms, 4);
        if (typeof fn === 'function') Reflect.apply(fn, window, args); else runScript(String(fn));
      }, delay);
    } }[name];
  }
  Object.defineProperty(window, Symbol.for('od.timers'), { value: own });
})();";

/// Notes, from before the page's first script on, what a page still has to
/// add: its timers, its growth, whether it listens for scrolling. For the
/// pages of still exports, in each of their frames ([`late`]).
pub fn watch() -> String {
    include_str!("watch.js").replace("__OD_SLIDES__", &js_str(SLIDE_SELECTOR))
}

/// `function` returning the watch ([`watch`]) of the page and of every frame
/// whose document can be read, at any depth and in open shadow roots.
const WATCHES: &str = r"function odWatches() {
    const out = [];
    const visit = (view, root) => {
      if (view && view[Symbol.for('od.watch')]) out.push(view[Symbol.for('od.watch')]);
      for (const el of root.querySelectorAll('*')) {
        if (el.shadowRoot) visit(null, el.shadowRoot);
        if (el.tagName === 'IFRAME' && el.contentDocument) visit(el.contentWindow, el.contentDocument);
      }
    };
    visit(window, document);
    return out;
  }";

/// Marks the document that has loaded, and gives its URL.
/// With `ran`, as [`ran`] gives it.
pub fn mark_here() -> String {
    format!(
        "((window[Symbol.for('od.here')] = true), {{ url: location.href, ran: {} }})",
        ran()
    )
}

/// When, by the delays, the last timer was due that has run so far, in any
/// frame ([`watch`]): a whole number of ms.
pub fn ran() -> String {
    format!("(() => {{\n{WATCHES}\nreturn Math.max(0, ...odWatches().map((w) => w.ran));\n}})()")
}

/// Whether the document is the one [`mark_here`] marked.
pub const IS_HERE: &str = "window[Symbol.for('od.here')] === true";

/// Waits, at most `budget`, until the page adds nothing more by itself: no
/// timer of up to 2 s is still to come (`watch.js` says which count) and
/// nothing was added for a moment. With `scroll`, a page that listens for
/// scrolling is gone through once, so that it shows what it shows on the
/// way, and is put back where it was. Then `{late, moved, added}`: whether it
/// was still adding content when the time was up, whether anything ran or
/// changed since [`settle`] measured it, and whether it has more since.
pub fn late(budget: std::time::Duration, scroll: bool) -> String {
    format!(
        "(() => {{\n{WATCHES}\nreturn ({})({{ budget: {}, scroll: {scroll} }});\n}})()",
        include_str!("late.js").trim_end().trim_end_matches(';'),
        budget.as_millis(),
    )
}

/// Fonts, images (5 s budget), then the page's `animations` (finished or
/// left running) and two animation frames; then
/// `{slides, w, h, scrollHeight, builds}` with the first measurable slide's
/// size, and whether a script put slides in after the page was parsed.
pub fn settle(animations: Animations) -> String {
    format!(
        r#"(async () => {{
  {slides}
  {all}
  {finish}
  {watches}
  // An image below the fold would start to load only once the capture
  // reaches it.
  for (const img of document.images) if (img.loading === 'lazy') img.loading = 'eager';
  const budget = new Promise((r) => {timers}.setTimeout(r, 5000));
  const fonts = document.fonts ? document.fonts.ready.catch(() => {{}}) : Promise.resolve();
  // One that the page asks for again and again before it came (a live
  // picture) never says that it has loaded. The last one is waited for with
  // the page's files (`Session::arrive`).
  const images = Promise.all(Array.from(document.images).map((img) =>
    img.complete ? null : new Promise((r) => {{
      img.addEventListener('load', r);
      img.addEventListener('error', r);
      let again = 0;
      new MutationObserver((records) => {{
        again += records.length;
        if (again >= 3) r();
      }}).observe(img, {{ attributes: true, attributeFilter: ['src'] }});
    }})));
  await Promise.race([Promise.all([fonts, images]), budget]);
  await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  if ({finish_now}) await odFinishAnimations();
  // What comes from here on is not measured.
  for (const w of odWatches()) w.moved = w.added = false;
  const slides = odSlides();
  let w = 0, h = 0;
  for (const s of slides) {{
    if (s.offsetWidth > 0 && s.offsetHeight > 0) {{ w = s.offsetWidth; h = s.offsetHeight; break; }}
  }}
  const doc = document.scrollingElement || document.documentElement;
  const scrollHeight = Math.max(doc ? doc.scrollHeight : 0, document.body ? document.body.scrollHeight : 0);
  const builds = odWatches().some((w) => w.builds);
  return {{ slides: slides.length, w, h, scrollHeight, builds }};
}})()"#,
        slides = slides_fn(),
        all = ALL_ANIMATIONS,
        finish = FINISH_ANIMATIONS,
        finish_now = animations == Animations::Finish,
        timers = TIMERS,
        watches = WATCHES,
    )
}

/// Loads `marker` as an image, after every file the page needs for how it
/// is now, and settles once it has its answer (`gate::Gate::marker`). So
/// does every frame whose document can be read, at any depth and in open
/// shadow roots, with a marker of its own: its requests come in an order of
/// their own. Reading the layout makes a document ask for the pictures and
/// fonts of a style set just before; otherwise it asks when it next draws.
///
/// The caller bounds the wait. This runs in every page, so it uses no name a
/// page may have for something of its own: a component `Image`, a
/// `setTimeout` that calls back at once.
pub fn files_asked(marker: &str) -> String {
    format!(
        r"(async () => {{
  const asked = [];
  const visit = (root) => {{
    for (const el of root.querySelectorAll('*')) {{
      if (el.shadowRoot) visit(el.shadowRoot);
      if (el.tagName === 'IFRAME' && el.contentDocument) ask(el.contentDocument);
    }}
  }};
  const ask = (doc) => {{
    if (!doc.documentElement) return;
    doc.documentElement.getBoundingClientRect();
    const img = doc.createElement('img');
    asked.push(new Promise((r) => {{ img.onload = img.onerror = r; }}));
    img.src = {marker} + '.' + asked.length;
    visit(doc);
  }};
  ask(document);
  await Promise.all(asked);
}})()",
        marker = js_str(marker),
    )
}

/// Waits until the pictures at `urls` are decoded and the fonts are there,
/// then two animation frames, so they are drawn. The page has asked for each
/// already: an image on the same URL joins that load. The caller bounds the
/// wait; no name of the page's own, as in [`files_asked`].
pub fn files_shown(urls: &[String]) -> String {
    format!(
        r"(async () => {{
  const fonts = document.fonts ? document.fonts.ready.catch(() => {{}}) : null;
  const pictures = {urls}.map((url) => {{
    const img = document.createElement('img');
    img.src = url;
    return img.decode().catch(() => {{}});
  }});
  await Promise.all([fonts, ...pictures]);
  // Not the page's own frames, which `watch.js` counts.
  const watch = window[Symbol.for('od.watch')];
  const frame = watch ? watch.native.requestAnimationFrame : requestAnimationFrame;
  await new Promise((r) => frame(() => frame(r)));
}})()",
        urls = serde_json::json!(urls),
    )
}

/// The `file://` URLs of the pictures the page shows, `<img>` and CSS
/// background.
pub const SHOWN_FILES: &str = r#"(() => {
  const urls = new Set();
  for (const el of document.querySelectorAll('*')) {
    if (!el.getClientRects().length) continue;
    if (el.tagName === 'IMG') urls.add(el.currentSrc || el.src);
    for (const m of getComputedStyle(el).backgroundImage.matchAll(/url\("(file:[^"]+)"\)/g)) urls.add(m[1]);
  }
  return Array.from(urls).filter((u) => u.startsWith('file:'));
})()"#;

const ACTIVE_CLASSES: &str = r#"["active", "is-active", "current", "present"]"#;

/// Shows exactly slide `i`, pinned to the top-left `w`×`h` box (padding and
/// border inside: `w`×`h` is the measured `offsetWidth`/`offsetHeight`), then
/// ends the animations that showing it started and waits two frames.
/// Ancestors lose every property that makes a box hold `position: fixed`
/// and the slide's stacking: transforms (`transform`, `translate`,
/// `rotate`, `scale`, `perspective`, `transform-style: preserve-3d`),
/// `filter`, `backdrop-filter`, `contain`, `content-visibility` and
/// `will-change` (`ib-pitch-book`'s `will-change` drew its banner and
/// controls over the slide; review of #287), and `opacity`, `isolation`,
/// `z-index`, `mix-blend-mode`, `clip-path` and `mask`, which start a stacking
/// context the slide's `z-index` cannot leave. `container-type` holds none in
/// Chrome (probed). The deck's own "active" classes move to slide `i`. The ancestors are held again after the animations end: a deck
/// script that follows the classes can set its strip's inline `transform` in
/// between (`kami-deck`; review of #285). They lose their `transition` too:
/// holding `transform: none` would start one, and a running transition
/// outranks `!important` (`kami-deck` captured slides 2–9 off screen).
pub fn show_slide(i: usize, w: u32, h: u32) -> String {
    let css = format!(
        "{hide} {{ display: none !important; }} \
         html, body {{ overflow: hidden !important; }} \
         [data-od-capture-hidden] {{ display: none !important; }} \
         [data-od-capture-active] {{ position: fixed !important; left: 0 !important; top: 0 !important; right: auto !important; bottom: auto !important; \
           width: {w}px !important; height: {h}px !important; box-sizing: border-box !important; margin: 0 !important; transform: none !important; translate: none !important; scale: none !important; \
           opacity: 1 !important; visibility: visible !important; z-index: 2147483647 !important; }}",
        hide = HIDE_CHROME_SELECTOR
    );
    format!(
        r#"(async () => {{
  {slides}
  {all}
  {finish}
  {renew}
  const slides = odSlides();
  let style = document.getElementById('od-capture-style');
  if (!style) {{
    style = document.createElement('style');
    style.id = 'od-capture-style';
    style.textContent = {css};
    (document.head || document.documentElement).appendChild(style);
  }}
  const used = {active}.filter((c) => slides.some((s) => s.classList.contains(c)));
  slides.forEach((s, k) => {{
    s.removeAttribute('data-od-capture-active');
    s.removeAttribute('data-od-capture-hidden');
    s.setAttribute(k === {i} ? 'data-od-capture-active' : 'data-od-capture-hidden', '');
    used.forEach((c) => s.classList.toggle(c, k === {i}));
    if (k === {i}) {{ s.removeAttribute('hidden'); s.setAttribute('aria-hidden', 'false'); }}
  }});
  const slide = slides[{i}];
  const hold = () => {{
    for (let a = slide && slide.parentElement; a; a = a.parentElement) {{
      // Each of these but `transition` makes `a` hold the slide's `position:
      // fixed` or its stacking (from `opacity` on: a deck control outside `a`
      // drew over the slide); a held transform would start a transition.
      for (const [p, v] of [['transition', 'none'], ['transform', 'none'], ['translate', 'none'], ['rotate', 'none'],
          ['scale', 'none'], ['perspective', 'none'], ['transform-style', 'flat'], ['filter', 'none'],
          ['backdrop-filter', 'none'], ['contain', 'none'], ['content-visibility', 'visible'],
          ['will-change', 'auto'], ['opacity', '1'], ['isolation', 'auto'], ['z-index', 'auto'],
          ['mix-blend-mode', 'normal'], ['clip-path', 'none'], ['mask', 'none']]) {{
        a.style.setProperty(p, v, 'important');
      }}
    }}
  }};
  if (slide) {{
    hold();
    if (getComputedStyle(slide).display === 'none') slide.style.setProperty('display', 'block', 'important');
  }}
  await odFinishAnimations();
  // A deck script that follows the classes moved above may have set its
  // strip's inline transform meanwhile (kami-deck): hold the ancestors again.
  hold();
  // That script runs after the first round found nothing to end, and the
  // transitions it starts (a dot widening) would be taken midway, a little
  // further in each tab: end them too.
  await odFinishAnimations();
  await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  return true;
}})()"#,
        slides = slides_fn(),
        all = ALL_ANIMATIONS,
        finish = FINISH_ANIMATIONS,
        css = js_str(&css),
        renew = RENEW_TIMERS,
        active = ACTIVE_CLASSES,
    )
}

/// Lays every slide out as one `w`×`h` print page: siblings that hold no
/// slide are hidden, ancestors stop clipping, the last slide has no break
/// after it (no trailing blank page). Slides that were hidden start their
/// animations when shown, so those are ended too.
///
/// The page's own `@page` size is replaced by the paper's (`paper_in`,
/// inches): Chrome lays a CSS page size out and shrinks it onto the paper,
/// which on top of the print `scale` drew a deck's `@page { size: 1920px
/// 1080px }` at 2/3 of the page (QA-120).
///
/// Each slide prints as it shows on screen (bundled `html-ppt-*` decks):
/// - every slide gets the deck's "active" classes, as [`show_slide`] gives
///   the one it shows: decks lay a slide out (`.slide.active { display:
///   flex }`) or show its content only while it is active. The display
///   those classes give is pinned inline, since a deck script may take them
///   off all slides but one; content shown only under an active slide is
///   then still lost;
/// - ancestors lose an inline `width`: a slide strip a script sets to
///   N×100vw made the page N slides wide, and Chrome shrank it onto the paper.
///   They lose margin, padding, border and `min-height` too: a framed deck
///   pushed its first slide down past the page's bottom, a tall parent left a
///   blank last page. They are held again at the end, as in [`show_slide`],
///   since a script that answers the new classes can rewrite them;
/// - a slide is exactly `w`×`h` with its padding inside (`border-box`): `w`
///   and `h` are measured with the padding, and a `content-box` slide grew
///   by it again onto a second page (`ppt-keynote`);
/// - a slide is size-contained, so Chrome does not break it across pages
///   where a box reaches past its bottom before a transform moves it back,
///   and layout-contained: `contain` replaces the deck's own value, and a
///   slide's `position: fixed` boxes must stay on its page, not repeat on
///   every page (review of #285).
pub fn print_slides(w: u32, h: u32, paper_in: (f64, f64)) -> String {
    let (pw, ph) = paper_in;
    let css = format!(
        "@page {{ size: {pw}in {ph}in; margin: 0; }} \
         {hide} {{ display: none !important; }} \
         html, body {{ margin: 0 !important; padding: 0 !important; width: auto !important; height: auto !important; overflow: visible !important; }} \
         [data-od-print-hidden] {{ display: none !important; }} \
         [data-od-print-slide] {{ position: relative !important; inset: auto !important; left: auto !important; top: auto !important; \
           width: {w}px !important; height: {h}px !important; box-sizing: border-box !important; margin: 0 !important; transform: none !important; translate: none !important; scale: none !important; \
           opacity: 1 !important; visibility: visible !important; overflow: hidden !important; contain: size layout !important; \
           break-inside: avoid; page-break-inside: avoid; break-after: page; page-break-after: always; }} \
         [data-od-print-last] {{ break-after: auto !important; page-break-after: auto !important; }}",
        hide = HIDE_CHROME_SELECTOR
    );
    format!(
        r#"(async () => {{
  {slides}
  {all}
  {finish}
  {renew}
  const slides = odSlides();
  const style = document.createElement('style');
  style.textContent = {css};
  (document.head || document.documentElement).appendChild(style);
  const keep = new Set();
  slides.forEach((s) => {{ for (let a = s; a; a = a.parentElement) keep.add(a); }});
  const used = {active}.filter((c) => slides.some((s) => s.classList.contains(c)));
  const holders = new Set();
  const hold = () => holders.forEach((a) => {{
    for (const [p, v] of [['transform', 'none'], ['width', 'auto'], ['height', 'auto'], ['max-height', 'none'], ['overflow', 'visible'], ['position', 'static'], ['display', 'block'], ['margin', '0'], ['padding', '0'], ['border', 'none'], ['min-height', '0']]) {{
      a.style.setProperty(p, v, 'important');
    }}
  }});
  slides.forEach((s, k) => {{
    s.setAttribute('data-od-print-slide', '');
    if (k === slides.length - 1) s.setAttribute('data-od-print-last', '');
    used.forEach((c) => s.classList.add(c));
    s.removeAttribute('hidden');
    // Pin the display the active classes give: a deck script may take them
    // off every slide but one (review of #285).
    const d = getComputedStyle(s).display;
    s.style.setProperty('display', d === 'none' ? 'block' : d, 'important');
    for (let a = s.parentElement; a; a = a.parentElement) {{
      for (const c of a.children) {{
        if (!keep.has(c) && !slides.includes(c)) c.setAttribute('data-od-print-hidden', '');
      }}
      if (a === document.documentElement) break;
      holders.add(a);
    }}
  }});
  hold();
  await odFinishAnimations();
  // A deck script that follows the classes added above may have rewritten
  // an ancestor's inline style meanwhile (kami-deck): hold them again.
  hold();
  return slides.length;
}})()"#,
        slides = slides_fn(),
        all = ALL_ANIMATIONS,
        finish = FINISH_ANIMATIONS,
        css = js_str(&css),
        renew = RENEW_TIMERS,
        active = ACTIVE_CLASSES,
    )
}

/// Installs the frame bridge over `window.__timelines` and the page's CSS and
/// Web Animations, and waits for the
/// root composition's timeline to register: not at all without scripts,
/// 1 s when the root declares `data-duration` and `require_timeline` is
/// off, else up to 15 s (a required timeline may register late, after a
/// declared duration). Without `has_duration` the film is as long as the page
/// says. The seconds are counted in timers of ours, not on the clock, so that
/// a timer of the page has its turn on a busy computer too. Resolves to
/// `{duration, timelines, rootId, rootTimeline}`: `duration` in seconds is
/// the root's `data-duration`, else the longest registered timeline;
/// `rootTimeline` whether `window.__timelines[rootId]` exists.
///
/// The bridge puts each animation at the film's time, counted from where it
/// began: the start of the film, the moment another one begins or ends, or
/// the frame at which a timeline starts it. The page's own clock stands still
/// meanwhile (`film::FilmClock`), so none of that depends on how fast the
/// computer is. A tab that begins midway makes the same stops as one that
/// begins at 0 s.
pub fn frame_ready(require_timeline: bool, has_duration: bool) -> String {
    r#"(async () => {
  const root = document.querySelector('[data-composition-id]');
  const id = root && root.getAttribute('data-composition-id');
  const timelines = () => {
    const all = window.__timelines;
    if (!all || typeof all !== 'object') return [];
    return Object.values(all).filter((tl) => tl && (typeof tl.seek === 'function' || typeof tl.totalTime === 'function'));
  };
  const clips = Array.from(document.querySelectorAll('[data-start][data-duration]')).filter((el) => el !== root);
  __OD_ALL_ANIMATIONS__
  const frame = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  // The film puts at its time what runs by the browser's clock, and that
  // before the page's timelines have their turn: a time the page sets itself
  // is the last word.
  //
  // Every animation of the film, kept from when it is first seen: one that
  // is over and has fill `none` is no longer listed. `since`: the time of
  // the film it began at, ms; `from`: its own time then; `put`: the time it
  // was last put at; `held`: its time is the page's to set.
  const film = new Map();
  // The outermost `<svg>` elements of the page: each has a clock for the
  // `<animate>` elements in it.
  let svgs = [];
  // Where the film is, ms, and the last frame the timelines were sought to.
  let at = 0;
  let last = -1;
  // Stops on the way left, two frames each: a page may start one short
  // animation after the other without end.
  const STOPS = 500;
  let stops = STOPS;
  const add = (a, since) => {
    // One that follows the scroll position takes no time: a percentage, or
    // nothing on a page that does not scroll.
    if (film.has(a) || (a.timeline && typeof a.timeline.currentTime !== 'number')) return;
    // It began at 0, or at its end when it runs backwards. Its time now says
    // nothing else: a page that plays by itself until the export pauses it
    // has moved it on already.
    film.set(a, { since, from: a.playbackRate < 0 ? Math.max(0, a.currentTime || 0) : 0 });
  };
  const note = (since) => {
    svgs = [];
    for (const a of odAllAnimations(svgs)) add(a, since);
    // Setting the time of a canceled one would start it again.
    for (const a of film.keys()) if (a.playState === 'idle') film.delete(a);
  };
  const put = (a, k) => {
    const own = k.from + (at - k.since) * a.playbackRate;
    // One that runs backwards shows nothing at the very end it starts from.
    a.currentTime = a.playbackRate < 0 ? own - 0.001 : own;
    k.put = a.currentTime;
  };
  const place = () => {
    for (const [a, k] of film) if (!k.held) put(a, k);
    for (const svg of svgs) if (!svg.animationsPaused()) svg.setCurrentTime(at / 1000);
  };
  // After the timelines had their turn: what they gave a time of their own
  // keeps it, and goes on from there unless it is paused.
  const yieldToPage = () => {
    const known = new Set(film.keys());
    // With frames skipped it is not known when one began that a timeline has
    // just started: it counts from 0 s.
    note(inOrder ? at : 0);
    for (const [a, k] of film) {
      const time = a.currentTime || 0;
      const isSet = known.has(a) ? k.put !== undefined && Math.abs(time - k.put) > 0.01
        : a.playState === 'paused' || (a.playbackRate > 0 && time > 0);
      if (isSet || k.held) Object.assign(k, { since: at, from: time, put: time, held: a.playState === 'paused' });
      else if (!known.has(a)) put(a, k);
    }
  };
  // When, in the film, `a` begins after its delay, and when it is over.
  const edges = ([a, { since, from, held }]) => {
    const rate = a.playbackRate;
    if (!a.effect || !rate || held) return [];
    const { delay, endTime } = a.effect.getComputedTiming();
    return (rate > 0 ? [delay, endTime] : [endTime, 0]).map((own) => since + (own - from) / rate);
  };
  // What the page does when an animation begins or ends, another one after
  // it, is part of the film: stops at the next such time up to `until`, if
  // there is one.
  const stopBefore = async (until) => {
    let next = Infinity;
    if (stops > 0 && document.scripts.length) {
      for (const one of film) for (const edge of edges(one)) if (edge > at && edge <= until && edge < next) next = edge;
    }
    if (next === Infinity) return false;
    stops--;
    at = next;
    place();
    await frame();
    note(at);
    return true;
  };
  // Whether a timeline may start CSS animations midway, by a class. Then no
  // frame is skipped, or it would not be known when they began.
  let inOrder = null;
  const startsMidway = () => timelines().length > 0
    && (document.querySelector('[style*="transition"], [style*="animation"]') !== null
      || Array.from(document.styleSheets).some((sheet) => {
        try {
          return Array.from(sheet.cssRules).some((rule) => /\b(transition|animation)\b/.test(rule.cssText));
        } catch (_) { return true; }
      }));

  // Scripts may register timelines late (GSAP loading). Nothing to wait
  // for without scripts; with a declared duration, only a short grace:
  // `seek` looks timelines up again on every frame anyway. A required
  // timeline gets the full wait: the render fails without it.
  const requireTimeline = __OD_REQUIRE_TIMELINE__;
  const declaredAtStart = Number(root && root.getAttribute('data-duration'));
  const isDeclared = Number.isFinite(declaredAtStart) && declaredAtStart > 0;
  // Counted in turns of 50 ms, not on the clock: a timer the page has set for
  // earlier runs before ours, however busy the computer is.
  const turns = !document.querySelector('script') ? 0 : !requireTimeline && isDeclared ? 20 : 300;
  // One the page registers once an animation is over never comes while the
  // clock stands still. So the film goes on ahead, from one end to the next,
  // and the first `seek` puts it back. That is the last resort: what the page
  // does on the way, a next scene shown when the first is over, stays done.
  // So only when there is no film without the timeline, and not before the
  // page had 5 s to register it by itself.
  const isNeeded = requireTimeline || !(isDeclared || __OD_HAS_DURATION__);
  const PATIENCE = 100;
  for (let turn = 0; turn < turns;) {
    const all = window.__timelines;
    if (all && (id ? all[id] : timelines().length > 0)) break;
    if (isNeeded && turn >= PATIENCE) {
      // What the page has started since the last stop, by a timer that the
      // end of an animation set: it begins there.
      note(at);
      // Two animation frames, a little less than a turn.
      if (await stopBefore(Infinity)) { turn += 0.5; continue; }
    }
    await new Promise((r) => __OD_TIMERS__.setTimeout(r, 50));
    turn++;
  }
  // Every tab makes its way from the start, with the same stops.
  at = 0;
  stops = STOPS;

  window.__odFrame = {
    // One of `HAND_OVER`.
    add(a) { add(a, at); },
    // Goes on to frame `i`; `false` at a stop on the way: call it again.
    async seek(i, fps) {
      if (inOrder === null) inOrder = startsMidway();
      // One the page has started since, in answer to what it was shown.
      note(at);
      for (let passed = 0; ; passed++) {
        const next = inOrder ? Math.min(last + 1, i) : i;
        const time = next * 1000 / fps;
        if (await stopBefore(time)) return false;
        if (passed === 60) return false;
        at = time;
        last = next;
        place();
        const t = next / fps;
        for (const tl of timelines()) {
          if (typeof tl.pause === 'function') tl.pause();
          if (typeof tl.seek === 'function') tl.seek(t, false); else tl.totalTime(t, false);
        }
        yieldToPage();
        if (next === i) break;
      }
      const t = i / fps;
      for (const el of clips) {
        const start = Number(el.getAttribute('data-start'));
        const dur = Number(el.getAttribute('data-duration'));
        if (Number.isFinite(start) && Number.isFinite(dur)) {
          el.style.visibility = t >= start && t < start + dur ? '' : 'hidden';
        }
      }
      for (const v of document.querySelectorAll('video')) {
        try { v.pause(); v.currentTime = t; } catch (_) {}
      }
      await frame();
      return true;
    }
  };
  const declared = Number(root && root.getAttribute('data-duration'));
  let duration = Number.isFinite(declared) && declared > 0 ? declared : 0;
  if (!duration) {
    for (const tl of timelines()) {
      const d = Number(typeof tl.duration === 'function' ? tl.duration() : tl.duration);
      if (Number.isFinite(d) && d > duration) duration = d;
    }
  }
  const all = window.__timelines;
  const rootTimeline = !!(all && typeof all === 'object' && (id ? all[id] : timelines().length > 0));
  return { duration, timelines: timelines().length, rootId: id, rootTimeline };
})()"#
        .replace("__OD_ALL_ANIMATIONS__", ALL_ANIMATIONS)
        .replace("__OD_REQUIRE_TIMELINE__", &require_timeline.to_string())
        .replace("__OD_HAS_DURATION__", &has_duration.to_string())
        .replace("__OD_TIMERS__", TIMERS)
}

/// Goes on towards frame `i` at `fps`, the timelines and the animations, and
/// waits two frames. `true` once the page shows it; `false` at a stop on the
/// way, where [`HAND_OVER`] comes before the next call.
pub fn seek_frame(i: u32, fps: u32) -> String {
    format!("window.__odFrame.seek({i}, {fps})")
}

/// Called on an `Animation` of the page, or of a frame of it: gives it to the
/// bridge of [`frame_ready`].
pub const HAND_OVER: &str = "function () { try { window.top.__odFrame.add(this); } catch (_) {} }";
