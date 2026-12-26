# Preview bridge

`od-anchor.js` goes in with the `<base href>` into the preview scope
wherever a page's scripts run (with the bridge, and alone in a page over
2 MiB). The base makes a link within the page (`#s2`) resolve in the
scope's folder; the script makes a click on it move to `#s2` of the page
itself, after the page's own listeners, unless the page cancelled it.

`od-bridge.js` is injected by `od-preview` at the top of every bridged preview
document (before any author script). It is written from scratch for
Contour; nothing is copied from the original app.

The host and the bridge talk with `window.postMessage`. Every `type` starts
with `od:`. The bridge only accepts messages whose `source` is its parent
window, so a page cannot drive itself through the protocol.

## Host → bridge

| type | fields | effect |
|---|---|---|
| `od:slide` | `action`: `next` `prev` `first` `last` `go`; `index` (0-based, for `go`); `protocolVersion?`; `requestId?` (a number) | Moves the deck, then replies `od:slide-state` with the same `requestId` |
| `od:slide-state-request` | | Replies `od:slide-state` |
| `od:select-mode` | `enabled`, `exact?` | Turns hover/click selection on or off; with `exact` the element under the pointer is named, not the nearest `data-od-id` |
| `od:snapshot` | `requestId`; `fullPage?`; `format?`: `svg` (default) or `png` | Replies `od:snapshot-result` |
| `od:size-request` | | Replies `od:size` |
| `od:locate` | `items`: `[{id, selector}]` (≤ 500) | Replies `od:located`, and again after every scroll or resize until the next `od:locate` |
| `od:inspect` | `selector`, `text?` | Replies `od:inspect-result`; with `text` (Find's match), `missing: true` when the element does not hold it |
| `od:inspect-set` | `selector`, `prop`, `value` | Overrides one inline style property, then replies `od:inspect-result`. A `value` that ends in `!important` is set with that priority. With `items`: `[{selector, element, prop, value}]` in place of `prop` and `value`, it sets each of them in one step (all equal cards, #696) and replies for `selector`. An item whose element is gone is named in `od:inspect-replay-skipped` |
| `od:inspect-reset` | `selector?`, `prop?` | Undoes overrides of one property, one element, or (no `selector`) all. With `items`: `[{selector, element, prop}]`, it undoes those and replies for `selector` |
| `od:inspect-replay` | `items`: `[{selector, prop, value, tag, text, scripted?}]` | Sets overrides again (the host replays its unsaved ones after a reload), only on an element that still has `tag` and `text` (`tag` alone when the selector ends in the element's own `[data-od-id]`, or with `scripted`: a script changes its text, #705); replies `od:inspect-replay-skipped` for the rest, and `od:inspect-tried` |
| `od:inspect-extract` | | Replies `od:inspect-overrides` |
| `od:edit-mode` | `enabled`, `doc` | Edit mode on or off for the host's file `doc`; off, it ends a text being typed |
| `od:text-start` | `selector` | Types in the element's text, as a double-click on it does |
| `od:not-in-source` | `selector`, `not?` | With `not: false`, takes back what an earlier one said. The source does not have the element last inspected (a script of the page made it, for example), or not its text (a script changes it, #705): its text is not typed in; a text edit just started in it ends, unless the text changed |
| `od:text-set` | `selector`, `text` | Shows a text the host writes to the source; replies `od:text-prints` |
| `od:palette` | `id`: `coral` `electric` `acid-forest` `risograph` `mono-noir`, or `null` | Recolors the page, or restores it; replies `od:palette-state` |
| `od:tweaks-request` | | Replies `od:tweaks` |
| `od:tweak-set` | `id`, `value` | Sets a declared tweak |
| `od:mark` | `selector` (or `null`), `scroll?`, `text?` | Outlines one element (scrolled into view with `scroll`: centred, or its top when taller than the frame) until the next mark; with `text` (Find's match, #563), only an element whose text or markup holds it, case and white space aside |
| `od:layers-request` | | Replies `od:layers` |
| `od:page-colors-request` | `selector`, `element?` | Replies `od:page-colors` and `od:page-sizes`, once. The host asks at a pick and after a load, not for each style tried |
| `od:mark-cards` | `items`: `[{selector, element}]` | Draws a dashed outline on the cards that change together with the picked one (#696); an empty list removes them. Edit mode off removes them too |
| `od:spaces` | `selector?`, `element?`, `above`, `below`, `scale` | Draws the space above and below that section, each with its word, its size and a handle to drag (#696). `scale`: the size that the frame is shown at, so that the handles keep their size on the screen. Without `selector`, or with edit mode off, they go |
| `od:preview-set` | `selector`, `element?`, `styles`: `[{prop, value}]`, `also?`: `[{selector, element, styles}]` for the other cards | Shows the styles on one element, in place of any other preview (#696). No reply: it is no override, so no answer names it. After two slow ones (> 50 ms) in a row of one property, that property shows none until the next load. The `prop` `src` shows a picture in an `<img>`, without the `srcset` that would show another |
| `od:preview-clear` | | Puts the `style` attribute back as it was. Any other message of edit mode does so first |
| `od:pictures` | `items`: `[{selector, element, src}]` | Shows the pictures chosen and not saved: all of them each time. An `<img>` that is not in the list any more gets its own back |
| `od:outline` | `selector` (or `null`), `element?` | Outlines one element as the pointer does, or none |
| `od:place-request` | `selector`, `element?` | Replies `od:place` |
| `od:a11y-check` | `requestId` | Runs the accessibility check (`od-a11y.js`) on the page as it renders now; replies `od:a11y-result` |

## Bridge → host

| type | fields | when |
|---|---|---|
| `od:ready` | `protocolVersion`, `capabilities` | Each document load (DOMContentLoaded) |
| `od:deck-ready` | `protocolVersion`, `capabilities`, `count` | Slides found |
| `od:slide-state` | `protocolVersion`, `active` (0-based), `count`; `requestId` when it answers an `od:slide` that had one | After a command, and whenever the visible slide changes |
| `od:esc` | | Escape pressed inside the preview |
| `od:hover`, `od:select` | `odId`, `selector`, `tag`, `text`, `rect`; `od:select` also `label` (the text as laid out, blocks apart) | Selection mode |
| `od:snapshot-result` | `requestId`, `width`, `height` (CSS px), `scale` (device px per CSS px of a PNG: `devicePixelRatio`, capped), `format`, `dataUrl` (or `error`, `rasterError`) | After `od:snapshot`, within 3 s |
| `od:size` | `width`, `height` | Content size changed |
| `od:located` | `items`: `[{id, rect, text}]` (`rect` null when the selector matches nothing; `text` as `od:select` prints it) | After `od:locate`, scroll, resize |
| `od:fonts-blocked` | `urls`: the blocked web fonts so far, first 10 | The preview CSP blocked a font file, or a stylesheet from a font service (`<link>`, `@import`); once per new URL |
| `od:redirect-loop-blocked` | `hops` | The page reloaded itself more than 15 times, each < 1 s apart |
| `od:inspect-result` | `key`, `selector`, `tag`, `text`, `rect`, `styles` (computed), `colors` (the computed colours as `#rrggbb` or `transparent`), `exact` (the same with their alpha, `#rrggbbaa`), `image`: the computed gradient or picture behind it, or `null`, `contrast`: `{ratio, needs}` of its own text, else of the text inside that is hardest to read on its background, or `null` when it is not known, `overrides`, `before`: what the page had for each of them, `textOnly`, `alike`: `{n, of, near}` or `null` (which one it is of those that read the same, #707), `kept`: the overridden properties whose value the page keeps its own of, `mobile`: the properties that the page sets for a small screen, `facts`: what the strip names the element by (#696); or `key`, `selector`, `missing: true`; `name`: `{heading, label, number}`, what the page calls the element, as text; `around`: the boxes around it, the nearest first, each with its own `name` and `same` (as large as the one in it); `cards`: the equal cards that stand next to each other, this one among them, each with `selector`, `element`, `tag`, `text`, `styles`, `exact`, `image`, `overrides`, `before` and `kept` (empty for one alone, for more than 40, and without those that a script made); `calm`: no pointer, focus or transition changes its colours now | After `od:inspect`, `od:inspect-set`, `od:inspect-reset`; again with `rest: true` once the pointer has left the page, so that no value is of a `:hover` |
| `od:space-drag` | `key`, `selector`, `element`, `side`: `top` or `bottom`, `state`: `move`, `end` or `cancel`, `value`: the size at the pointer in pixels, `fine`: with Shift | While a handle of `od:spaces` is dragged. The page changes nothing: the host answers with a preview, and with an override once the handle is let go |
| `od:inspect-replay-skipped` | `items`: `[{selector, prop}]` | Overrides `od:inspect-replay` left out; the host drops them |
| `od:inspect-tried` | `key`, `items`: `[{selector, prop, value, kept}]` | After `od:inspect-replay`: each override, and whether the page keeps its own value of it (`kept`) |
| `od:inspect-overrides` | `items`: `[{selector, prop, value}]`, `css` | After `od:inspect-extract` |
| `od:text-edit` | `key`, `selector`, `odId`, `tag`, `before`, `text`, `doc`, `alike`, `printsBefore`, `prints` | A text edit ended (Enter, Esc or blur) and changed the text; `prints`: `[{selector, text}]` of the overridden elements around it |
| `od:text-typing` | `key`, `active`, `selector`, `tag`, `before`, `text`, `doc`, `alike` | A text edit started, changed or ended (`active: false`) |
| `od:text-prints` | `key`, `prints` | After `od:text-set` |
| `od:text-refused` | | A double-click, or Enter, on an element that is not text alone, or that `od:not-in-source` named |
| `od:edit-esc` | | Escape pressed in edit mode with no text being typed |
| `od:edit-step` | `up` | Alt+Up (`true`) or Alt+Down pressed in edit mode with no text being typed. The page does not see the keys |
| `od:place` | `key`, `selector`, `element`, `left`, `top`, `right`, `bottom` | After `od:place-request`: where the text of the element is in the frame, or its box |
| `od:palette-state` | `id` (or `null`) | After `od:palette` |
| `od:tweaks` | `tweaks`: the valid declared tweaks (may be empty) | Each document load, and after `od:tweaks-request` |
| `od:a11y-result` | `key`, `requestId`, `findings`: `[{severity, id, message, fix, snippet, selector, measure, slide}]` (≤ 200; `slide` 1-based, the deck's slide holding the element, else `null`), `error` (or `null`) | After `od:a11y-check` |
| `od:layers` | `key`, `items`: `[{selector, odId, tag, kind, label, depth, hidden}]` (≤ 400, depth ≤ 12; `kind` is `link`, `image`, `text` or `container`), `fonts`: the font families the page uses | After `od:layers-request` |
| `od:page-colors` | `key`, `selector`, `element`, `vars`: `[{name, value, refs}]`, the custom properties that are a colour, as the element has them, `colors`: `[{value, open, other}]`, the colours painted by the first 2,000 elements; `open` counts the open slide of a deck | After `od:page-colors-request`. It waits 1 s at most for style sheets in files. `early: true`: some are still to come, and one more answer follows |
| `od:page-sizes` | `key`, `selector`, `element`, `deck`, `sizes`: by property, `[{value, open, other}]`, the sizes used by the same elements as in `od:page-colors`; `icon` is the width of drawings | After `od:page-colors-request` |
| `od:open-link` | `key`, `href` (http or https) | A real plain click on a `target="_blank"` web link, or a real ⌘ / Ctrl-click on any web link, that the page did not cancel; or the page's `window.open` of a web address in its handler of a real click or key, a link or handler inside an open shadow root included. The desktop app opens `href` in the system browser |

## How each part works

- **Accessibility check** (`od-a11y.js`, #527): one function expression, written from scratch. od-preview's
  `BRIDGE_JS` puts it in front of this script as a block-scoped `const odA11yCheck`, so the page cannot replace it.
  The daemon runs the same file in Chrome for `od lint`, once per slide. Rules: `color-contrast` (colours through a
  canvas, so `oklch()`, `color()` and variables resolve; the background is the element's and its ancestors' laid over
  white; none when an image or gradient is behind), `image-alt`, `button-name`, `link-name`, `label`, `html-has-lang`,
  `heading-order`, `target-size` (24×24 CSS px, with WCAG 2.5.8's exceptions: a link in running text, a control at the browser's own size (measured against a copy with `all: revert` in a hidden box taken out at once), and a small target whose 24 px circle meets no other target or small target's circle; a labelled field is left out too).
  The spacing check reads only the targets in the 24 px cells near one, so a long page stays fast (#564). A rule
  stops at 25 findings (`MAX_PER_RULE`); its last one then has `more: true`, shown as "25+". Only what
  renders is checked. Keep it ASCII (non-ASCII as `\u` escapes) and free of the closing script tag.

- **Deck**: slides are top-level matches of `[data-od-slide], .slide, .reveal .slides > section`. A bare `.slide` inside an ARIA carousel (`aria-roledescription="carousel"` or `"slide"`) or a carousel library's box (`.carousel`, `.swiper`, `.slider`, `.splide`, `.glide`, `.slick-slider`, `.embla`, `.flickity-slider`) is not a slide, and bare `.slide`s make a deck only when they fill the page: one slide (layout size, before transforms) at least half the viewport wide, and a slide, the box holding them, or the slides stacked together at least half the page tall. A frame with no size yet (1 px, or not displayed) is not judged: the bridge looks again when it gets one. Otherwise there is no `od:deck-ready`, and `od:slide` / `od:slide-state-request` do nothing. The active slide is the one marked `active`/`is-active`/`current`/`present`/`aria-current`/`data-active`, else the one covering most of the viewport. A `.slide` inside the deck's own overview or notes (`.overview`, `.mini-slide`, `.thumb`, `.notes-overlay`) is a copy, not a slide; a slide that has such a class itself is one, and so are all slides of a deck that is in such a box. Navigation presses keys the deck already understands. The first and last slide have Home and End, and Home, End and the arrows take turns, since many decks have the arrows alone (#694). When a key does nothing for 0.7 s and the page scrolls, the bridge scrolls to the slide. So it does when a key only changes something in a slide and no arrow ever moved the deck. `next` and `prev` press one arrow, which may be a step inside the slide (a bullet that comes in); the other commands go on through such steps. A deck that heard a key is pressed again for up to 2 s, as many ignore keys while a slide comes in. An arrow in a deck that arrows move gets 1 s first. It gets less only on the way to a slide, in a deck that has shown that no slide comes after what the key did. An arrow pressed over 1 s after the last move is not pressed again: a slide that takes longer would come twice. When only the arrows are known to work there, Home and End get one second alone, once, and then the arrows are pressed alone. A deck may scroll to a slide number of its own, which stays the same when the bridge or the user scrolls the page (#708). When an arrow takes such a deck on from its own number, the bridge presses the arrows that are missing, all at once, and waits until the page holds still. In a deck that hears no key and marks the active slide by class, the bridge moves that class. Commands run one after the other: `first`, `last` and `go` end the ones before them, and one `next` or `prev` at most waits. Each command is answered once the deck holds still.
- **Selection**: an element is named by its nearest `data-od-id`; without one, by a `tag:nth-of-type()` path from the nearest tagged ancestor or `html`.
- **Source elements** (#704): the page's scripts move, copy, wrap and make elements, so a place in the page is not a place in the source. On a load with an edit key, the daemon marks each start tag of the source with its number and its place there (`data-od-n`, `crates/od-preview/src/source_marks.rs`; the file is not changed) and puts `data-od-marks` on the bridge's own tag. The place is the one the daemon reads, also where the browser reads the page otherwise (a `<p>` ends at a `<div>`). The bridge takes the marks off before any script of the page runs and remembers each element's place in the source by its node. In edit mode an element of the source is then named by its path in the source, wherever it is now. One that a script made is named by its path in the page and `:not([data-od-made])`: the daemon writes nothing to it (`ELEMENT_NOT_IN_SOURCE`). One that a script made again as the source has it ends in `:not([data-od-remade])`. One rule says so, for each kind of edit (`remadeOf`). The element of the source is gone from the page, and the new one is at its place or has its `data-od-id`. The new one has the tag and all attributes that the page loaded with, and so has each element in it. What the bridge set itself (a style tried, `contenteditable`) does not count (`touch`). The daemon then asks for the same text, and that no other element of the source has the same start tag and text. All else is an element that a script made: a slideshow that draws another image is not the image of the source. So a page that doubles its content (`innerHTML +=`) has each element that is alike refused, and the ones alone in the source written. Comments, Find and Lint keep the path in the page.
- **`element`**: in edit mode, each message about an element holds this key beside `selector`, to the host and back. It
  stays the same when a script draws the element again, and `selector` does not. No two elements of the source have one
  key, also when they share a `data-od-id`. The host tells elements apart by the key
  alone (`od_ui_model::element_name::ElementName`). The bridge keeps its overrides by it. With no `element`, the key is
  the `selector`.
  The key of an element starts with the key of the element that holds it, then ` > `. The host asks by this
  (`ElementName::holds`) which overrides are around a text. So a new form of key must keep the parent's key at its
  start, also for elements that share a `data-od-id` (`editKey`).
- **Icon**: in edit mode, a press on a part of an `svg` picks the whole outer `svg`. An element of the page in a
  `foreignObject` is picked itself.
- **Locate**: `querySelector` on each stored selector, `getBoundingClientRect` in viewport pixels, so the host can draw comment pins where the element is now.
- **Inspect**: computed style of a fixed property list. An override is an inline `style.setProperty`; the bridge keeps the inline value it replaced, so a reset restores the element exactly. The host writes overrides back to the source with `POST /api/projects/:id/source-edits`, sending the tag and text (`expectTag`, `expectText`) the element had, so a path a script shifted onto another element is refused (409). It also sends the element's place in the source (`expectPlace`, from `source-element`), so a path that names another element with the same text is refused too. Before a replay, the host compares these places and drops the overrides whose element moved away. The text leaves out `script`/`style` code, as the source check does.
  After each override the bridge compares the computed value with the one that it asks for. A page that has
  `!important` keeps its own value: the property is then in `kept`, and the host does not count it or write it.
  An override of all sides (`padding`) puts back the overrides of its sides.
  For `mobile` the bridge reads the media rules of the page's style sheets (`max-width` up to a tablet). The page has
  an origin of its own, so the rules of a file of the project are not readable. The bridge loads that file once more
  with `crossorigin`, for no screen (`media="not all"`), and sends `od:inspect-result` again when it is read. The rules
  of a style sheet from another site stay unknown.
- **Edit mode**: a click posts `od:select` in the click itself. A double-click on a text-only element (no child elements; not `script`, `style`, form fields) makes it `contenteditable="plaintext-only"`. Enter, Esc or leaving the element commits. While the mode is on, window capture listeners stop every real press before the page's own handlers, so a link opens nothing and a button runs nothing; keys are stopped only while a text is typed. Only trusted (real) events count: what a page script dispatches passes, and starts no edit. The host writes the text back with `expectText` = the text before and `expectPlace` = the element's place when the typing began, so a source that moved on is refused (409), never overwritten. It takes an edit only for the file it named in `od:edit-mode`, while the mode is on or a text was being typed (the artifact's scripts share the bridge's window). While `od:text-typing` is active the host reloads nothing; if the frame goes first, the host writes the text itself.
- **Edit key**: the artifact's scripts share the bridge's window, so they can post anything the bridge can. The host loads the frame with `raw?bridge=1&key=<id>`; the daemon puts a fresh secret on the bridge's own tag (`data-od-key`) for the first load of `<id>` only, and the bridge takes and removes it before any author script runs. The host claims the key once (`POST /api/projects/:id/edit-keys/<id>`, refused to `Origin: null`) and acts on `od:text-edit` and `od:inspect-result` only when they carry it. Keyed messages are built as one literal and posted directly, so no setter an author put on `Object.prototype` sees them.
- **Layers**: the body's elements depth first, without `script`/`style`/`template`/`noscript`, `br`, the bridge's UI, and visible leaves smaller than 4px; `hidden` is inherited from a hidden ancestor. SVG and `select` contents are not listed. The host shows them as the manual-edit layer tree and reads the picked one from the source (`POST /api/projects/:id/source-element`).
- **Palette**: each chromatic color (computed `color`, `background-color`, `border-color`, `fill`, `stroke`, plus custom properties declared on `:root`/`html`/`body`) takes the preset's hue and keeps its lightness, and its saturation above a floor; grays, near-black and near-white stay. `mono-noir` drops saturation. Every change is recorded and undone on the next swap.
- **Tweaks**: the artifact declares its knobs as JSON in a `script[type="application/json"][data-od-tweaks]` element: `{"tweaks": [{"id", "type", "label?", "var" | "attr", "default?", …}]}`. `type` is `color`, `range` (`min`, `max`, `step`, `unit?`), `select` (`options`: strings or `{label, value}`), `toggle` (`on?`, `off?`, default `"true"`/`"false"`) or `text`. A value lands on the root custom property `var` (`--name`) or the root attribute `attr` (`data-*`), and the bridge fires `od:tweak` (`detail: {id, value}`) on `window` for script-driven knobs. At most 24 tweaks.
- **Snapshot**: clones the DOM with computed styles inlined (scripts and bridge UI dropped) and wraps it in an SVG `foreignObject`. No screenshot API. An SVG drawn as an image loads nothing and has no viewport of its own, so before it is drawn: images (`img`, `picture`, video poster, SVG `image`) and CSS `url()`s become data URLs, read back through a CORS `<img>` (the preview CSP has no `connect-src`; the daemon answers the frame's `Origin: null` with `Access-Control-Allow-Origin: *`); canvases and readable video frames are copied; `::before`/`::after` with plain content (strings, `url()`, `attr()`) become elements, so rules from a `<link>` stylesheet show; `<style>` stays (counters, `::first-letter`), animations stop; inherited `currentcolor` colours are not written out. The clone sits in a box the size of the viewport, moved by its margin (not a transform), so fixed elements stay on screen and sticky ones stick; a box scrolled inside the page (block or one-line flex) is moved by an empty first child; the root's (or body's) background paints the whole box. `fullPage` draws the whole page from its top, fixed elements where they are at scroll 0. A PNG is drawn at `devicePixelRatio` as vectors, again each frame until it stops changing (WebKit decodes a large image inside the SVG only once drawn); all within 3 s, then with what loaded. An image the daemon does not let the frame read (a raw URL written out absolute, which Chromium requests without `Referer`), web fonts, WebGL without `preserveDrawingBuffer` and nested frames stay out.
- **New-window links**: one press (a real click, tap or key in the frame) opens at most one tab, and no press opens none. The press is one object (`id`, `kind`, `touch`, `state`: `armed`, `ended`, `spent` or `held-by-link`, `endedBy`, `blursAt`) moved by a pure table, `odPress.transition`, between the `od-press:begin` and `od-press:end` comments; `press.test.mjs` runs that table in node against random event sequences (fixed seeds), and `crates/od-ui/e2e/bridge.e2e.mjs` runs it before its Chromium and WebKit cases. The link is the nearest `a[href]` on the click's `composedPath()`; the event a handler runs in is the innermost one the window's first capture listener saw whose `eventPhase` is not 0, not `window.event`, which a handler in a shadow root does not set.
- **Redirect guard**: a hop counter in `window.name` survives reloads; past the limit the bridge calls `window.stop()` before any author script runs.
- **Web Storage shim**: opaque-origin sandboxes throw on `localStorage`/`sessionStorage`; the bridge swaps in an in-memory store.

The script must never contain the closing script tag sequence, since it is inlined (a unit test checks this).

## Compare script

`od-compare.js` goes right after the bridge into a version's frame in the
Versions compare view (`GET …/versions/<vid>?compare=1`, `od_preview::inject_compare`;
a page over 2 MB gets neither and shows as it is). The host forwards one
frame's scroll to the other.

| type | way | fields | when |
|---|---|---|---|
| `od:scroll` | frame → host | `x`, `y`: how far the page scrolled, as fractions of what can scroll | The user scrolled (once a frame); never for a scroll `od:scroll-to` made, so two frames never drive each other round |
| `od:scroll-to` | host → frame | `x`, `y`, as above | The other frame scrolled |
| `od:compare-key` | frame → host | `key`: `[` or `]` | Pressed in the frame (not in a text field): the host steps to the slide that changed before or after |
