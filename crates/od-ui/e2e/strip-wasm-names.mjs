// Drops the `name` section from the UI bundle's wasm in DIST, before the
// e2e serve it (run.sh, qa/run.sh). Usage: node strip-wasm-names.mjs DIST
//
// Why: a debug `trunk build` writes a 482 MB wasm, of which 454 MB is the
// `name` section (function names of the debug build; the code is 28 MB).
// With it, Playwright's WebKit on the Linux runner left a page's fetches
// open for good in 26 of 48 runs of frames.e2e (#407): the daemon had
// answered each one on the socket in a few ms and WebKit had taken the
// next request on that socket, but the page never got the answer. Without
// the section (29 MB) it passed 33 runs of 33, as with the release bundle
// (15 MB, no `name` section: wasm-opt drops it), which the apps ship.
// Debug tools lose the function names in a wasm stack trace; a panic still
// says its message and place.
//
// Idempotent: a wasm with no `name` section is left as it is.
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const dist = process.argv[2];
if (!dist) {
  console.error('usage: node strip-wasm-names.mjs DIST');
  process.exit(2);
}

/** Reads an unsigned LEB128 at `at`: [value, next offset]. */
function leb(bytes, at) {
  let value = 0;
  let shift = 0;
  for (;;) {
    const b = bytes[at++];
    value += (b & 0x7f) * 2 ** shift;
    shift += 7;
    if (b < 0x80) return [value, at];
  }
}

/** The module without its custom section `name`, or null when it has none. */
function withoutNames(bytes) {
  const kept = [bytes.subarray(0, 8)];
  let dropped = false;
  let at = 8;
  while (at < bytes.length) {
    const start = at;
    const id = bytes[at++];
    const [size, body] = leb(bytes, at);
    const end = body + size;
    if (end > bytes.length) throw new Error(`section at ${start} runs past the end`);
    let isName = false;
    if (id === 0) {
      const [len, name] = leb(bytes, body);
      isName = Buffer.from(bytes.subarray(name, name + len)).toString() === 'name';
    }
    if (isName) dropped = true;
    else kept.push(bytes.subarray(start, end));
    at = end;
  }
  return dropped ? Buffer.concat(kept) : null;
}

// No bundle yet (a script test's stand-in tree, a skipped build): nothing
// to strip; a scenario that needs the page says so itself.
if (!existsSync(join(dist, 'index.html'))) {
  console.log(`[e2e] no UI bundle in ${dist}: no wasm name section to drop`);
  process.exit(0);
}
// The one-page stand-in of `make ui-dist-stub` (CI's test job on a pull
// request) has no wasm either.
if (existsSync(join(dist, '.stub'))) {
  console.log(`[e2e] UI stand-in in ${dist} (make ui-dist-stub): no wasm name section to drop`);
  process.exit(0);
}
const index = readFileSync(join(dist, 'index.html'), 'utf8');
const wasms = readdirSync(dist).filter((f) => f.endsWith('_bg.wasm'));
if (wasms.length === 0) throw new Error(`no *_bg.wasm in ${dist}`);
for (const file of wasms) {
  // A hash of the file in the page (trunk's preload, kept on Windows by
  // Trunk.toml) would no longer match: refuse rather than serve a page
  // that cannot load.
  if (new RegExp(`<[^>]*${file.replace(/\./g, '\\.')}[^>]*integrity=`).test(index)) {
    throw new Error(`${file} has an integrity hash in index.html; stripping it would break the page`);
  }
  const path = join(dist, file);
  const bytes = readFileSync(path);
  const out = withoutNames(bytes);
  if (!out) continue;
  if (!WebAssembly.validate(out)) throw new Error(`${file} is not a valid module without its name section`);
  writeFileSync(path, out);
  console.log(`[e2e] ${file}: name section dropped, ${(bytes.length / 1e6).toFixed(1)} MB -> ${(out.length / 1e6).toFixed(1)} MB`);
}
