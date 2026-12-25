// Runs before any script of a page a still export opens, in every frame of
// it (`script::watch`). Notes what the page still has to come, for `late.js`
// and `script::settle`: timers and animation frames not run yet, when the
// page last grew, and whether it listens for scrolling. Changes nothing the
// page can tell by its results.
//
// Later scripts of ours take what they need from here (`native`): a page may
// have replaced `setTimeout`, `Promise` and the like by then.
(() => {
  const KEY = Symbol.for('od.watch');
  // A frame's first empty document leaves its window to the next one.
  if (window[KEY]) { window[KEY].observe(); return; }

  // A timer is waited for up to this delay, ms.
  const LONGEST_DELAY = 2000;
  // A run of timers that set each other is waited for this long after it
  // began or last added something: a clock adds nothing.
  const PATIENCE = 2500;

  const { eval: runScript, String, MutationObserver, MessageChannel, Promise, Reflect, Map, WeakMap, Set, Math, Number } = window;
  const now = performance.now.bind(performance);
  const native = {
    now,
    Promise,
    Map,
    Set,
    setTimeout: window.setTimeout.bind(window),
    requestAnimationFrame: window.requestAnimationFrame.bind(window),
    scrollTo: window.scrollTo.bind(window),
    MutationObserver,
  };

  const watch = {
    native,
    // Something ran or changed since `script::settle` last measured.
    moved: false,
    // The page has more than it had then.
    added: false,
    grew: -Infinity,
    changed: -Infinity,
    scrolls: false,
    // A slide came after the parser was done: a script builds the deck.
    builds: false,
    // When, by the delays, the last timer that ran was due: which timers a
    // page that is loaded once more may run (`script::plain_timers`).
    ran: 0,
  };

  // The run of timers whose callback is running, its promise jobs included:
  // a message is a task of its own, after them.
  let current = null;
  const channel = new MessageChannel();
  channel.port1.onmessage = () => { current = null; };
  const run = (entry, fn, args) => {
    watch.moved = true;
    watch.ran = Math.max(watch.ran, entry.due);
    current = entry.chain;
    channel.port2.postMessage(0);
    return Reflect.apply(fn, window, args);
  };

  // By id, what has not run: `first` until the first callback of a run of
  // timers, one the page set by itself or in an event.
  const timers = new Map();
  const frames = new Map();
  const idles = new Map();
  const add = (map, id, delay) => {
    const chain = current || { began: now(), grew: -Infinity };
    const entry = { chain, first: !current, delay, due: watch.ran + delay };
    map.set(id, entry);
    return entry;
  };
  const once = (name, map, delayOf) => {
    const original = window[name];
    if (typeof original !== 'function') return;
    window[name] = { [name](fn, ...rest) {
      if (typeof fn !== 'function') {
        if (map !== timers) return Reflect.apply(original, window, arguments);
        const script = fn;
        fn = () => runScript(String(script));
      }
      let entry;
      const extra = map === timers ? rest.slice(1) : null;
      const id = original.call(window, (...given) => {
        map.delete(id);
        return run(entry, fn, extra || given);
      }, ...(rest.length ? [rest[0]] : []));
      entry = add(map, id, delayOf(rest[0]));
      return id;
    } }[name];
  };
  // As the browser reads it: `Infinity` is 0.
  const msOf = (delay) => Math.max(0, Number(delay) | 0);
  once('setTimeout', timers, msOf);
  once('requestAnimationFrame', frames, () => 0);
  once('requestIdleCallback', idles, () => 0);
  const setEvery = window.setInterval;
  window.setInterval = { setInterval(fn, delay, ...args) {
    if (typeof fn !== 'function') {
      const script = fn;
      fn = () => runScript(String(script));
    }
    let entry;
    const id = setEvery.call(window, () => {
      entry.first = false;
      try { return run(entry, fn, args); } finally { entry.due += Math.max(entry.delay, 4); }
    }, delay);
    entry = add(timers, id, msOf(delay));
    return id;
  } }.setInterval;
  for (const [name, map] of [['clearTimeout', timers], ['clearInterval', timers],
    ['cancelAnimationFrame', frames], ['cancelIdleCallback', idles]]) {
    const original = window[name];
    if (typeof original !== 'function') continue;
    window[name] = { [name](id) { map.delete(Number(id)); return Reflect.apply(original, window, arguments); } }[name];
  }

  // Who waits to be scrolled to. `onscroll` is looked up in `late.js`.
  const observe = window.IntersectionObserver && IntersectionObserver.prototype.observe;
  if (observe) {
    IntersectionObserver.prototype.observe = { observe() {
      watch.scrolls = true;
      return Reflect.apply(observe, this, arguments);
    } }.observe;
  }
  const listen = EventTarget.prototype.addEventListener;
  EventTarget.prototype.addEventListener = { addEventListener(type) {
    if (type === 'scroll' || type === 'scrollend') watch.scrolls = true;
    // Called with no object, it is the window's.
    return Reflect.apply(listen, this === undefined ? window : this, arguments);
  } }.addEventListener;

  // The page grows when it has more than it ever had. That is counted for
  // what stays, not for each element: a clock or a table may make new
  // elements at each beat, in the same place.
  //
  // How much there is in `node`: elements, and letters. Digits are left out:
  // a clock or a counter is not a page that grows.
  const letters = (text) => text.replace(/[\d\s]+/g, '').length;
  const size = (node) => (node.nodeType === 1
    ? 1 + node.getElementsByTagName('*').length + letters(node.textContent)
    : node.nodeType === 3 ? letters(node.data) : 0);
  // What scripts put in since the page was parsed, and the most that each
  // element from before had: what is in a new one is counted there.
  const added = new WeakSet();
  const most = new WeakMap();
  const lasting = (node) => {
    let found = node.nodeType === 1 ? node : node.parentElement;
    for (let at = found; at && at.parentElement; at = at.parentElement) {
      if (added.has(at)) found = at.parentElement;
    }
    return found;
  };
  // How much more the attributes show than at first, on the whole page: the
  // least and the most that ever was. What one element gains as another one
  // loses it is no more: a carousel moves its `active` class along. Less than
  // ever is more to see too: a page takes `loading` away.
  let shown = 0;
  let range = [0, 0];
  const SHOWING = ['class', 'style', 'hidden', 'src', 'srcset', 'open'];
  const shows = (name, value) => {
    if (name === 'class') return (value || '').split(/\s+/).filter(Boolean).length;
    if (name === 'hidden') return value === null ? 1 : 0;
    if (name !== 'style') return value === null ? 0 : 1;
    const said = value || '';
    if (/(^|[;\s])(display:\s*none|visibility:\s*hidden|opacity:\s*0(\.0*)?\s*(;|!|$))/.test(said)) return -1;
    return /(^|[;\s])(display|visibility|opacity):/.test(said) ? 1 : 0;
  };
  // How much of `shown` is of each element.
  const change = new WeakMap();
  const changeIn = (node) => (node.nodeType === 1
    ? Array.from(node.getElementsByTagName('*')).reduce((sum, el) => sum + (change.get(el) || 0), change.get(node) || 0)
    : 0);
  const SLIDES = __OD_SLIDES__;
  const hasSlide = (n) => n.nodeType === 1 && (n.matches(SLIDES) || n.querySelector(SLIDES) !== null);
  const observer = new MutationObserver((records) => {
    watch.moved = true;
    watch.changed = now();
    // What the parser adds is no late content.
    if (document.readyState === 'loading') return;
    // What each lasting element gained, and the first value of each attribute.
    const gains = new Map();
    const were = new Map();
    const gain = (node, by) => {
      const at = lasting(node);
      if (at && at.isConnected) gains.set(at, (gains.get(at) || 0) + by);
    };
    for (const r of records) {
      if (r.type === 'childList') {
        let by = 0;
        for (const n of r.addedNodes) {
          watch.builds = watch.builds || hasSlide(n);
          added.add(n);
          by += size(n);
          shown += changeIn(n);
        }
        for (const n of r.removedNodes) {
          by -= size(n);
          shown -= changeIn(n);
        }
        gain(r.target, by);
      } else if (r.type === 'characterData') {
        gain(r.target, letters(r.target.data) - letters(r.oldValue || ''));
      } else {
        const was = were.get(r.target) || new Map();
        were.set(r.target, was);
        if (!was.has(r.attributeName)) was.set(r.attributeName, r.oldValue);
      }
    }
    for (const [el, was] of were) {
      let by = 0;
      for (const [name, value] of was) {
        const before = shows(name, value);
        const after = shows(name, el.getAttribute(name));
        // A style that said nothing before was the other way round.
        by += after - (name === 'style' ? before || -after : before);
      }
      change.set(el, (change.get(el) || 0) + by);
      shown += by;
    }
    let more = shown < range[0] || shown > range[1];
    range = [Math.min(range[0], shown), Math.max(range[1], shown)];
    for (const [el, by] of gains) {
      const is = size(el);
      const before = most.has(el) ? most.get(el) : is - by;
      more = more || is > before;
      most.set(el, Math.max(is, before));
    }
    if (more) {
      watch.grew = now();
      watch.added = true;
      if (current) current.grew = watch.grew;
    }
  });
  watch.observe = () => {
    observer.disconnect();
    observer.observe(document, {
      subtree: true, childList: true, characterData: true, characterDataOldValue: true,
      attributes: true, attributeOldValue: true, attributeFilter: SHOWING,
    });
  };
  watch.observe();

  const entries = () => [...timers.values(), ...frames.values(), ...idles.values()];
  // Whether to wait for `entry`; `waited` ms into the wait. A page that sets
  // a new timer in one event after another ends it too.
  const isDue = (entry, waited) => {
    if (entry.delay > LONGEST_DELAY) return false;
    if (entry.first) return Math.min(waited, now() - watch.grew) < PATIENCE + LONGEST_DELAY;
    return now() - Math.max(entry.chain.began, entry.chain.grew) < PATIENCE;
  };
  // The page may still add something of its own soon.
  watch.busy = (waited) => now() - watch.grew < 150 || entries().some((e) => isDue(e, waited));
  // It did a moment ago, and will go on.
  watch.growing = () => now() - watch.grew < PATIENCE && entries().some((e) => isDue(e, 0));
  // A handler of the last scroll put its work off a little (throttle).
  watch.putOff = () => entries().some((e) => e.first && e.delay <= 200);
  // Whether what runs now is a timer the page had set before `at`.
  watch.isOlder = (at) => current !== null && current.began < at;
  // Animations a script draws, set off by scrolling, run in a loop that began
  // long ago: their time starts now.
  watch.renewFrames = () => {
    if (now() - watch.changed > 100) return;
    for (const e of frames.values()) e.chain.began = now();
  };

  Object.defineProperty(window, KEY, { value: watch });
})();
