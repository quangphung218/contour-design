// Waits until the page a still export shows adds nothing more by itself, at
// most `budget` ms; with `scroll`, goes through the page once and back when
// it listens for that. `script::late` puts `WATCHES` before it and calls it.
// Answers `late` (the page was still adding content at the end), `moved`
// (measure it again) and `added` (it has more than it had: that may bring
// more, so ask again).
async ({ budget, scroll }) => {
  const own = window[Symbol.for('od.watch')];
  if (!own) return { late: false, moved: false, added: false };
  const { now, Promise, Map, Set, setTimeout, requestAnimationFrame, scrollTo, MutationObserver } = own.native;
  // The tallest page an image holds, CSS px: no use in going further.
  const DEEPEST = 40000;
  // How many windows a page may grow as it is scrolled through: a feed grows
  // each time its end is reached.
  const MOST_GROWTH = 5;
  const end = now() + budget;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const twoFrames = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  // `false`: the page was not still at `until`.
  const stable = async (until) => {
    const began = now();
    const watches = odWatches();
    while (watches.some((w) => w.busy(now() - began))) {
      if (now() >= until) return false;
      await sleep(20);
    }
    return true;
  };

  const scroller = document.scrollingElement || document.documentElement;
  // CSS animations that follow the scroll position, not the time.
  const followers = () => document.getAnimations().filter((a) => a.timeline && a.timeline !== document.timeline);
  const listens = () => odWatches().some((w) => w.scrolls)
    || window.onscroll || document.onscroll || (document.body && document.body.onscroll) || followers().length > 0;
  // One that types for ever still has to be scrolled through.
  let whole = await stable(scroll && listens() ? end - budget / 2 : end);
  let cut = false;
  if (scroll && scroller.scrollHeight > innerHeight && listens()) {
    own.moved = true;
    const from = [window.scrollX, window.scrollY];
    const to = (left, top) => scrollTo({ left, top, behavior: 'instant' });
    const isInView = (box) => box.bottom > 0 && box.top < innerHeight && box.width > 0 && box.height > 0;
    // How each element looked, by its own attributes, when it was nearest to
    // the middle of the window: a page may hide what it scrolls past again.
    const LOOKS = ['class', 'style', 'hidden'];
    const seen = new Map();
    const changed = new Set();
    // What the page changes by its own clock, a carousel, stays as it is.
    const ownClock = new Set();
    let stopAt = now();
    const changes = new MutationObserver((records) => {
      const isOwn = own.isOlder(stopAt);
      for (const r of records) (isOwn ? ownClock : changed).add(r.target);
    });
    changes.observe(document, { subtree: true, attributes: true, attributeFilter: LOOKS });
    // A button that shows while the page is scrolled belongs to the window.
    const isPinned = (el) => {
      for (let a = el; a; a = a.parentElement) {
        if (/fixed|sticky/.test(getComputedStyle(a).position)) return true;
      }
      return false;
    };
    const look = () => {
      for (const el of changed) {
        const box = el.getBoundingClientRect();
        if (!isInView(box) || isPinned(el)) continue;
        const off = Math.abs((box.top + box.bottom - innerHeight) / 2);
        const best = seen.get(el);
        if (!best || off < best.off) seen.set(el, { off, looks: LOOKS.map((n) => el.getAttribute(n)) });
      }
    };
    const deepest = Math.min(DEEPEST, scroller.scrollHeight + MOST_GROWTH * innerHeight);
    let y = 0;
    for (;;) {
      stopAt = now();
      to(0, y);
      await twoFrames();
      for (let i = 0; i < 12 && odWatches().some((w) => w.putOff()); i++) await sleep(20);
      look();
      const bottom = () => scroller.scrollHeight - innerHeight;
      if (y + innerHeight >= deepest) { cut = y < bottom() && deepest < DEEPEST; break; }
      if (now() >= end) { cut = y < bottom(); break; }
      if (y >= bottom()) {
        for (const w of odWatches()) w.renewFrames();
        // The end may bring more page.
        if (!await stable(end) || y >= bottom()) break;
      }
      y = Math.min(y + Math.max(innerHeight / 2, 100), bottom(), deepest - innerHeight);
    }
    look();
    changes.disconnect();
    to(from[0], from[1]);
    await twoFrames();
    whole = await stable(end);

    const endAnimations = () => {
      for (const a of document.getAnimations()) {
        try { if (Number.isFinite(a.effect.getComputedTiming().endTime)) a.finish(); } catch (_) {}
      }
    };
    const put = (el, looks) => LOOKS.forEach((n, i) => {
      if (looks[i] === null) el.removeAttribute(n); else el.setAttribute(n, looks[i]);
    });
    const isShown = (el) => el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
    // One with no box now (`display: none`) had none before the scrolling.
    const isHidden = (el) => el.checkVisibility() && !isShown(el);
    endAnimations();
    const gone = [];
    for (const [el, { looks }] of seen) {
      if (el.isConnected && !ownClock.has(el) && !isInView(el.getBoundingClientRect()) && isHidden(el)) {
        gone.push([el, LOOKS.map((n) => el.getAttribute(n))]);
        put(el, looks);
      }
    }
    if (gone.length) {
      endAnimations();
      for (const [el, was] of gone) if (!isShown(el)) put(el, was);
    }
    // What a view timeline drives: as it is in the middle of the window. Its
    // progress there is 50 %, counted from the start of the animation's range.
    for (const a of followers()) {
      if (!window.ViewTimeline || !(a.timeline instanceof ViewTimeline)) continue;
      try {
        a.play();
        await a.ready;
        const start = a.startTime.value;
        a.pause();
        a.currentTime = CSS.percent(50 - start);
      } catch (_) {}
    }
  }
  const watches = odWatches();
  return {
    late: cut || (!whole && watches.some((w) => w.growing())),
    moved: watches.some((w) => w.moved),
    added: watches.some((w) => w.added),
  };
}
