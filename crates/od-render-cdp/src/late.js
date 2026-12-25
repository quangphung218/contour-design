// Waits until the page a still export shows adds nothing more by itself, at
// most `budget` ms; with `scroll`, goes through the page once and back when
// it listens for that. `script::late` puts `WATCHES` before it and calls it.
// Answers `late` (the page was still adding content at the end, or hid some
// again), `moved` (measure it again) and `added` (it has more than it had:
// that may bring more, so ask again).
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
  let missing = false;
  if (scroll && scroller.scrollHeight > innerHeight && listens()) {
    own.moved = true;
    const from = [window.scrollX, window.scrollY];
    const to = (left, top) => scrollTo({ left, top, behavior: 'instant' });
    const isShown = (el) => el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
    const isInView = (el) => {
      const box = el.getBoundingClientRect();
      return box.bottom > 0 && box.top < innerHeight && box.width > 0 && box.height > 0;
    };
    const positionOf = (el) => getComputedStyle(el).position;
    // It belongs to the window, not to a place of the page.
    const isPinned = (el) => {
      for (let at = el; at; at = at.parentElement) {
        const position = positionOf(at);
        if (position === 'fixed' || (position === 'sticky' && isInView(at))) return true;
      }
      return false;
    };
    const hasArea = (el) => { const box = el.getBoundingClientRect(); return box.width > 0 && box.height > 0; };
    // What of the page itself is to see in `el`.
    const contentOf = (el) => [el, ...el.querySelectorAll('*')].filter((e) => isShown(e) && hasArea(e) && !isPinned(e));
    // What is fixed to the window, and there to see.
    const overlays = () => Array.from(document.querySelectorAll('*'))
      .filter((el) => positionOf(el) === 'fixed' && isInView(el) && isShown(el));
    const overlaysBefore = new Set(overlays());

    // What is there before the scrolling, but not in the window.
    const below = new Set(Array.from(document.querySelectorAll('*')).filter((el) => el.checkVisibility() && !isInView(el)));

    // What the scrolling changes: how each element looked before it, by its
    // own attributes, and where each one taken out was.
    const LOOKS = ['class', 'style', 'hidden'];
    const looksOf = (el) => LOOKS.map((n) => el.getAttribute(n));
    const before = new Map();
    const taken = new Map();
    const filled = new Set();
    // What the page changes by its own clock, a carousel, stays as it is.
    const ownClock = new Set();
    // What the scrolling changed and has not been looked at in the window,
    // and what of the page showed in it there.
    const changed = new Set();
    const shown = new Set();
    const began = now();
    const note = (records) => {
      const isOwn = own.isOlder(began);
      for (const r of records) {
        if (r.type === 'attributes') {
          if (isOwn) { ownClock.add(r.target); continue; }
          changed.add(r.target);
          const was = before.get(r.target) || new Map();
          before.set(r.target, was);
          if (!was.has(r.attributeName)) was.set(r.attributeName, r.oldValue);
          continue;
        }
        for (const n of r.addedNodes) taken.delete(n);
        if (r.addedNodes.length) filled.add(r.target);
        for (const n of r.removedNodes) if (!isOwn && n.nodeType === 1) taken.set(n, [r.target, r.nextSibling]);
      }
    };
    const changes = new MutationObserver(note);
    changes.observe(document, {
      subtree: true, childList: true, attributes: true, attributeOldValue: true, attributeFilter: LOOKS,
    });
    const look = () => {
      for (const el of changed) {
        const content = isInView(el) ? contentOf(el) : [];
        for (const e of content) shown.add(e);
        if (content.length || !isInView(el)) changed.delete(el);
      }
    };
    const deepest = Math.min(DEEPEST, scroller.scrollHeight + MOST_GROWTH * innerHeight);
    let y = 0;
    for (;;) {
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
    const goBack = async () => {
      to(from[0], from[1]);
      await twoFrames();
      // A loop that follows the scroll little by little is still on its way.
      for (const w of odWatches()) w.renewFrames();
      return stable(end);
    };
    whole = await goBack();
    // Shown on the way and hidden now: a placeholder that has gone, or content
    // that shows only while it is in the window, and that the export misses.
    // Only the second shows again.
    const REVISITS = 5;
    const visited = [];
    for (const el of shown) {
      if (visited.length === REVISITS || now() >= end) break;
      if (!el.isConnected || isShown(el)) continue;
      let at = el;
      while (at && !at.checkVisibility()) at = at.parentElement;
      if (!at) continue;
      const box = at.getBoundingClientRect();
      const middle = window.scrollY + (box.top + box.bottom) / 2;
      if (visited.some((y) => Math.abs(y - middle) < innerHeight / 2)) continue;
      visited.push(middle);
      to(0, middle - innerHeight / 2);
      await twoFrames();
      await stable(end);
      if (isShown(el)) { missing = true; break; }
    }
    if (visited.length) whole = await goBack();
    changes.disconnect();

    const endAnimations = () => {
      for (const a of document.getAnimations()) {
        try { if (Number.isFinite(a.effect.getComputedTiming().endTime)) a.finish(); } catch (_) {}
      }
    };
    const put = (el, looks) => LOOKS.forEach((n, i) => {
      if (looks[i] === null) el.removeAttribute(n); else el.setAttribute(n, looks[i]);
    });

    // The page is back at its top, and so is what the scrolling changed of
    // the window: the first screen, and what is pinned to it. The rest of the
    // page stays as the scrolling left it: no guess at how it looked on the way.
    for (const [el, [parent, next]] of [...taken].reverse()) {
      // With something new in its place it was replaced.
      if (parent.isConnected && !filled.has(parent)) parent.insertBefore(el, next && next.parentNode === parent ? next : null);
    }
    endAnimations();
    for (const [el, was] of before) {
      if (!el.isConnected || ownClock.has(el)) continue;
      // Further down the page, also when it is gone from there: a placeholder.
      const isBelow = el.checkVisibility() ? !isInView(el) : below.has(el);
      if (isBelow && !isPinned(el)) continue;
      const is = looksOf(el);
      const content = contentOf(el);
      put(el, LOOKS.map((n, i) => (was.has(n) ? was.get(n) : is[i])));
      endAnimations();
      if (content.some((e) => !isShown(e) || !hasArea(e))) put(el, is);
    }
    endAnimations();
    for (const el of taken.keys()) if (el.isConnected && !(isShown(el) && isInView(el))) el.remove();
    for (const el of overlays()) if (!overlaysBefore.has(el)) el.style.setProperty('display', 'none', 'important');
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
    late: cut || missing || (!whole && watches.some((w) => w.growing())),
    moved: watches.some((w) => w.moved),
    added: watches.some((w) => w.added),
  };
}
