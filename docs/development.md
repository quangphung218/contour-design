# Development

This page tells you how to build, run, test, and debug Contour from source.
It is for contributors who change the code.

For the pull request rules, start with [CONTRIBUTING.md](../CONTRIBUTING.md).
For how the parts fit together, see [architecture.md](architecture.md).
Before you build, install the tools in [Toolchain](#toolchain).

## Toolchain

Contour needs these tools:

| Tool | Used for | Install |
|---|---|---|
| Rust 1.92+ (edition 2024) with `rustfmt`, `clippy` | everything | [rustup.rs](https://rustup.rs) |
| target `wasm32-unknown-unknown` | the UI | `rustup target add wasm32-unknown-unknown` |
| `trunk` | bundles the UI (Leptos → WASM) | `cargo install trunk --locked` or `brew install trunk` |
| Node.js 20+ | e2e tests, Tauri CLI (`npx`), commitlint | `brew install node` |
| Playwright Chromium | e2e tests | `cd crates/od-ui/e2e && npx playwright install chromium` |
| `cargo-deny`, `actionlint` | `make deny`, `make ci` | `brew install cargo-deny actionlint` |
| Chrome, Edge or Chromium | PDF, image, PPTX, MP4 export at runtime | the one on your machine |
| `ffmpeg` (optional) | MP4 export | `brew install ffmpeg` |

Run `make setup` to check all of these tools. The command adds the wasm
target and the e2e npm packages. It prints the install command for each
other tool. It never installs system software.

On Debian or Ubuntu, the desktop crate also needs WebKitGTK and related
packages. `scripts/linux-deps.sh` installs the same packages that CI uses.

## Make targets

`make help` prints the full list. These are the important targets:

| Target | Does |
|---|---|
| `make setup` | check the toolchain |
| `make run` | daemon + UI at `http://127.0.0.1:7456` |
| `make dev` | daemon on `:7456` and `trunk serve` with hot reload on `:8080` |
| `make quick` | fmt, then clippy and tests of the crates changed since `origin/main` and their direct dependents, and the source guards of other crates ([Which check when](#which-check-when)) |
| `make check` | `cargo fmt --check`, clippy `-D warnings`, all tests |
| `make test` | tests only |
| `make lint` | fmt, clippy native and clippy for `wasm32` |
| `make e2e` | Playwright e2e (real daemon, mock agent, loopback only) |
| `make demo-gif` | record `docs/images/demo.gif` and the README screenshots (`home.png`, `studio.png`, `studio-dark.png`) with the scripted demo agent; needs ffmpeg |
| `make deny` | cargo-deny: licences, advisories, bans, sources |
| `make links` | relative links and anchors in Markdown |
| `make commitlint` | commit messages since `main` |
| `make mutants-diff` | mutation tests on the Rust lines changed since `origin/main` ([Mutation tests](#mutation-tests-on-changed-lines)) |
| `make ci` | everything CI runs, in the same order |
| `make app-debug` | debug `Contour.app` with devtools |
| `make app-release` | release `Contour.app` with the optimised UI |
| `make dmg` | release `.dmg` |
| `make install` | copy the release app to `/Applications` |
| `make version V=x.y.z` | bump the version ([release.md](release.md)) |
| `make clean` | remove the target dir, UI bundle and e2e results |

### Build settings

- **Target dir per worktree.** `make` sets
  `CARGO_TARGET_DIR=~/.cache/odrs-target-<checkout folder name>`.
  Do not share one target dir across git worktrees. Path crates get the same
  artifact hash in each worktree, so cargo reuses the stale build of another
  worktree. To override the setting, set `CARGO_TARGET_DIR` yourself.
- `CARGO_BUILD_JOBS=4` is the default. This value fits a 16 GB machine.
  To override it for one command, prefix the command, for example
  `CARGO_BUILD_JOBS=2 make check`.
- **Incremental builds** follow the cargo profiles. Dev and test builds
  (`make dev`, `make quick`, `trunk build`) are incremental. Release builds
  are not. With incremental builds, a one-line `od-ui` edit rebuilds the UI
  in about 20 s, not in over 2 minutes. The incremental caches make the
  target dir larger (`debug/incremental`,
  `wasm32-unknown-unknown/debug/incremental`). To build without them, prefix
  a command with `CARGO_INCREMENTAL=0`. CI sets `CARGO_INCREMENTAL=0` in
  every workflow that builds.
  To verify a checkout once on an empty target dir (for a review or a
  measurement), run `CARGO_INCREMENTAL=0 make check`. This leaves no
  incremental caches (about 6 GB). Do not use it on a target dir that you
  also build with `make quick`. The setting is part of the artifact hash of
  each workspace crate. So cargo builds every workspace crate and test binary
  again, and keeps both copies.
- The dev profile keeps only line tables for workspace crates and no debug
  info for dependencies. This keeps the target dir at a few GB. If you need
  full variable info in a debugger, set `CARGO_PROFILE_DEV_DEBUG=full`.
- **One feature set per dependency.** Every crate takes
  `crates/od-workspace-hack` as a dev-dependency. This crate asks for the
  features that the whole workspace turns on. Then `cargo test -p <crate>`,
  `make quick`, and `make check` build each dependency once. Without it, each
  command built the tree again beside the others. One `cargo test -p od-server`
  added 10 GB in a worktree. Release builds and `cargo build` do not see it.
  After you add or change a dependency, run `scripts/workspace-hack.py`.
  Commit its Cargo.toml and `Cargo.lock`. The CI lint job runs the script
  with `--check`. The check fails when either file differs from what the
  script writes: a missing feature, or a feature that no crate asks for any
  more. A new crate takes `od-workspace-hack.workspace = true` under
  `[dev-dependencies]`.
- **No unused dependencies.** The CI lint job runs `make machete`
  (cargo-machete). It fails when no source file of a crate uses one of its
  dependencies. It skips `od-workspace-hack`, which only turns on features.
  For a dependency that only a macro uses, add it to `ignored` under
  `[package.metadata.cargo-machete]` in the crate's Cargo.toml.
- **Release profiles.** The release profile strips the symbol table from
  `od` and `od-desktop`. The UI WASM uses the `wasm-release` profile
  (`opt-level = "z"`, selected in `crates/od-ui/index.html`).
  `scripts/wasm-size.sh` fails a release UI build over 9 MB. `make ui-release`
  and every workflow that runs `trunk build --release` run it.
- **One test binary per crate** for od-server, od-render-cdp, od-cli,
  od-ui, and od-runtime. Every test binary links the whole tree again. So
  `tests/it.rs` takes each file in `tests/` as a module (`autotests = false`).
  The name of a test is `<file>::<name>`
  (`cargo test -p od-server --test it drafts::`). A new file needs its `mod`
  in `tests/it.rs`. If it is missing, `scripts/test-targets.py` fails.
  Some files stay a `[[test]]` of their own: a file that signals its own
  process, sets process-wide state, or times a Chrome start or export.
  `cargo test` runs the files of one binary at the same time. Beside the
  other Chrome tests, those files ran past their limits.
- `make ui-dist` builds the UI bundle `crates/od-ui/dist` once (debug,
  ~76 MB of WASM). Later builds reuse it. If the bundle is a CI stand-in from
  `make ui-dist-stub`, `make ui-dist` builds over it. Release bundles always
  rebuild it with `trunk build --release` (~8 MB, profile `wasm-release`).

When you run `cargo` directly, export the same target dir first. Then cargo
shares the build with `make`:

```bash
export CARGO_TARGET_DIR="$HOME/.cache/odrs-target-$(basename "$PWD")"
```

## Repository layout

The repository has these main parts:

| Path | What |
|---|---|
| `crates/od-contracts` | serde DTOs shared by daemon, CLI and UI |
| `crates/od-store` | SQLite (WAL, migrations by `user_version`), project folders, file versions, safe paths, data folder |
| `crates/od-content` | index of skills, design templates, design systems, craft, plugins; legacy prompt assembly |
| `crates/od-runtime` | agent definitions (data), detection, spawning, stream parsers, run engine, BYOK |
| `crates/od-runs` | run registry: event ring, `events.jsonl`, `state.json`, fan-out, replay |
| `crates/od-preview` | preview serving: bridge injection, CSP, file watcher, lint, write-back of edits |
| `crates/od-export` | browser-free export: standalone HTML, ZIP, PDF/PPTX assembly, `Renderer` trait |
| `crates/od-render-cdp` | `Renderer` over the Chrome DevTools Protocol; `ffmpeg` for MP4 |
| `crates/od-media` | image, video and audio generation with user keys |
| `crates/od-mcp` | stdio MCP server backed by the daemon, `od mcp install` |
| `crates/od-mcp-client` | external MCP servers for agents: config, stdio/HTTP client, OAuth 2.1 PKCE |
| `crates/od-term` | terminal tabs: PTY in the project folder, scrollback replay, process-tree kill |
| `crates/od-automation` | routines: local cron, history, no overlap |
| `crates/od-job` | Windows Job Objects to kill process trees |
| `crates/od-server` | HTTP API (axum), origin/token middleware, SSE, WebSocket |
| `crates/od-cli` | the `od` binary: daemon and client commands |
| `crates/od-ui` | Leptos CSR UI compiled to WASM by `trunk`; xterm.js in `vendor/`; e2e in `e2e/` |
| `crates/od-ui-core`, `crates/od-ui-studio`, `crates/od-ui-library` | the UI's shared shell, its Studio and its Library screens, split from `od-ui` so cargo builds them side by side |
| `crates/od-ui-model` | the UI's state with no browser, tested natively |
| `apps/desktop` (`od-desktop`) | Tauri 2 shell running `od-server` in process |
| `content/` | bundled skills, templates, design systems, craft, plugins (licences in `NOTICE`) |
| `bridges/od-bridge.js` | script injected into previews ([protocol](../bridges/README.md)) |
| `assets/brand/` | logo sources and generator ([brand.md](brand.md)) |
| `scripts/` | helpers behind the Makefile and CI |

Crates keep the `od-` prefix from the first name of the project. See
[decisions.md](decisions.md) §5.

## Running

### Daemon and browser

To start the daemon and the UI, run:

```bash
make run
```

The daemon listens on `http://127.0.0.1:7456` and serves the UI. To use
another port and check the status of the daemon on that port, run:

```bash
cargo run -p od-cli --bin od -- daemon start --port 7460
cargo run -p od-cli --bin od -- --daemon-url http://127.0.0.1:7460 daemon status
```

Only one daemon runs for each data folder. A second daemon on the same
`OD_DATA_DIR` reports the first daemon and exits. To try changes without
touching your real projects, point the daemon at a scratch folder:

```bash
OD_DATA_DIR="$(mktemp -d)" cargo run -p od-cli --bin od -- daemon start --port 7460
```

### UI with hot reload

To start the UI with hot reload, run:

```bash
make dev
```

This command builds `od` and starts the daemon on `:7456`. Then it starts
`trunk serve` on `http://127.0.0.1:8080`. Trunk rebuilds the WASM on every
save. It proxies `/api/` to the daemon (`crates/od-ui/Trunk.toml`). To stop
both, press Ctrl-C.

### Desktop app

To run the desktop app, run:

```bash
make ui-dist
cargo run -p od-desktop
```

In debug builds, open the webview devtools with right-click ▸ **Inspect
Element** or Cmd+Option+I. To build a bundled app, run one of these
commands:

```bash
make app-debug        # $CARGO_TARGET_DIR/debug/bundle/macos/Contour.app
make app-release      # $CARGO_TARGET_DIR/release/bundle/macos/Contour.app
```

## Debugging

### Logs

The daemon and the desktop app log to stderr through `tracing`. The desktop
app also writes `<data folder>/logs/daemon.log`, because a Finder launch has
no stderr. For the CLI daemon, `od daemon start --log-file` or
`OD_LOG_FILE=1` does the same. The file rolls over at 5 MB and keeps 5 files
(`daemon.log`, `daemon.1.log` … `daemon.4.log`). A panic writes its message
and stack there first. `RUST_LOG` sets the filter (default `info`):

```bash
RUST_LOG=debug cargo run -p od-cli --bin od
RUST_LOG=info,od_runtime=trace,od_server=debug cargo run -p od-cli --bin od
```

This table shows where each log goes:

| What | Where |
|---|---|
| daemon log | the terminal running `od`; also `<data folder>/logs/daemon.log` with `--log-file` |
| desktop app log | `<data folder>/logs/daemon.log`, or stderr of the app started from a terminal, for example `RUST_LOG=debug "$CARGO_TARGET_DIR/release/bundle/macos/Contour.app/Contents/MacOS/od-desktop"` |
| agent output per run | `<data folder>/runs/<run-id>/events.jsonl`, final state in `state.json` |
| diagnostics summary | **Help ▸ Report Issue**, or **Settings ▸ About ▸ Export diagnostics**; both carry the last 200 lines of `daemon.log`, with secret-looking values (`api_key=…`, `?token=…` in a URL, `Bearer …`) redacted |
| `od mcp` server | stderr, default level `warn` |

### Data folder

The default data folder is `~/Library/Application Support/contour` (macOS),
`~/.local/share/contour` (Linux), or `%APPDATA%\contour` (Windows). If you
set `OD_DATA_DIR`, the data folder is that path. It holds `app.sqlite`,
`projects/<id>/`, `runs/<id>/`, `app-config.json`, and `0600` secret files.
`daemon.lock` stops a second daemon. To inspect the database, run
`sqlite3 app.sqlite .tables`.

### VS Code and CodeLLDB

The repository includes `.vscode/launch.json` and `.vscode/tasks.json`. To
debug in VS Code:

1. Install the
   [CodeLLDB](https://marketplace.visualstudio.com/items?itemName=vadimcn.vscode-lldb)
   extension.
2. In **Run and Debug**, select one of the configurations in this table:

| Configuration | Starts |
|---|---|
| Daemon (od) | `od daemon start --port 7456` with `RUST_LOG=info,od_server=debug,od_runtime=debug` |
| Daemon (od), scratch data folder | the daemon on `:7460` with `OD_DATA_DIR=.od-debug` (gitignored) |
| Desktop app (od-desktop) | the Tauri shell |
| Unit tests (pick a crate) | one crate's unit tests, with an optional name filter |

Each configuration builds through cargo with the same per-worktree target dir
as `make`. Each configuration runs the `ui-dist` task first. The tasks
(**Terminal ▸ Run Task**) wrap `make check`, `lint`, `e2e`, `dev`, and
`app-debug`. Breakpoints in workspace crates work with the default line
tables. To see every local variable, set `CARGO_PROFILE_DEV_DEBUG=full` in
the launch `env` of `cargo`.

## Tests

### Which check when

Use this table to select a check:

| Check | When | What it runs |
|---|---|---|
| `make quick` | after each change while you work | fmt, then clippy and tests of the crates you changed and the workspace crates that depend on them directly, and the source guards of other crates (tests that scan all crate sources); aim: under 5 minutes |
| `make check` | before you ask for review, and before every push | every crate: fmt, clippy, all tests, script tests, licences |
| `make e2e` | you changed the UI (`crates/od-ui`), the daemon's HTTP API, the preview bridge or content the UI shows | Playwright, about 13 minutes |
| `make ci` | before review on macOS, where pull request CI runs no job | everything CI runs, in its order |
| `make mutants-diff` | before you push a new guard (a lock, a check, a flag), optional | cargo-mutants on your changed lines; slow, so not in the pre-push hook |

`make quick` compares with `origin/main`, so run `git fetch` first. For
another base, set `QUICK_BASE=<ref>`. `make quick` also counts uncommitted
and untracked files. The changed files select the crates to check:

- A change to `Cargo.toml`, `Cargo.lock`, `.cargo/`, the toolchain, or
  `.config/nextest.toml` checks every crate.
- A change to `content/`, `bridges/`, or `crates/od-content/prompts/` checks
  the crates whose tests read them (`readers` in the script). So does a change
  to the READMEs and docs that od-runtime counts agents in.
- A change to no crate runs fmt only.

`make quick` uses `cargo nextest` if it is installed
(`cargo install cargo-nextest --locked` or `brew install cargo-nextest`).
Otherwise, it uses `cargo test`. `scripts/quick.sh --packages FILE…` prints
the crates that a set of files selects. `scripts/quick.sh --ci FILE…` prints
what the CI test job runs for a pull request
([Continuous integration](#continuous-integration)).

To run tests with cargo, use these commands:

```bash
make test                                      # everything
cargo test -p od-store                         # one crate
cargo test -p od-store first_run_takes_over    # tests whose name matches
cargo test -p od-server --test it http::       # one integration test file
cargo test -p od-ui --lib i18n                 # UI unit tests run natively
```

Property tests use `proptest` (a dev-dependency) through `od-testkit`.
`od_testkit::config()` runs 256 cases, or the value of `PROPTEST_CASES`. A
property that opens a store takes fewer cases (`config_cases`). It writes no
`proptest-regressions` file. A failure prints its input, shrunk. Keep that
input as an example test. `od_testkit` builds file names that one disk takes
as one name and another disk takes as two (case, full case folding, NFD). It
also builds Windows reserved names and 255-byte names. For a longer run, use
`PROPTEST_CASES=5000 cargo test -p od-store --test name_key_prop`.

### Mutation tests on changed lines

A mutation test changes one place in the code, for example it deletes a
guard or replaces `>` with `>=`. Then it runs the tests. A mutant that no
test fails on is "missed": the tests do not hold that line.

`make mutants-diff` runs [cargo-mutants](https://mutants.rs/) on the Rust
lines that changed since `origin/main` only. It leaves out test code
(`tests/`, `benches/`, `examples/`, `*_tests.rs`, `tests.rs`, `od-testkit`).
It also leaves out the browser UI crates (`od-ui`, `od-ui-core`,
`od-ui-library`, `od-ui-studio`), because e2e tests hold their code.
`od-ui-model` stays in. Commit your changes first, because the diff is to
`HEAD`.

```bash
brew install cargo-mutants                 # or: cargo install cargo-mutants
make mutants-diff                          # since origin/main
make mutants-diff P=od-store               # one crate only
make mutants-diff BASE=HEAD~1              # the last commit only
```

The script prints each missed mutant as `file:line: description`. The full
results are in `mutants.out/` (`missed.txt`, one log per mutant). Missed
mutants do not fail the command. A failure means that the run could not
start, for example the tests fail before any change. Each mutant builds and
tests its crate, so one mutant takes 1 to 3 minutes. Two build at the same
time (`MUTANTS_JOBS`), each in its own copy of the tree and target dir.

A mutant runs the tests of its own crate only. If only the tests of another
crate hold the line, the mutant shows as missed. To add those tests, give
`--test-package`, for example
`scripts/mutants-diff.sh origin/main -p od-fs --test-package od-fs,od-store --minimum-test-timeout 400`.
The baseline runs the tests of `od-fs` only, so set a longer minimum timeout.

### End-to-end

`make e2e` (`crates/od-ui/e2e/run.sh`) builds the UI and `od`. Then it runs
the Playwright scenarios against a real daemon, with a temporary data folder
and mock agents (`e2e/mock-agent`). Every request that leaves loopback is
aborted. The first run installs the npm packages. Chromium comes from
`npx playwright install chromium`.

The scenarios run `OD_E2E_JOBS` at a time: 2 by default, 3 on CI. A value of
`1` runs them one after another. Each scenario has its own port, data folder,
and browser. The output of each scenario goes to
`e2e/test-results/logs/<name>.log`, and the full log is printed when the
scenario ends. A failing scenario fails the run, and its log is printed again
at the end. `c4-depth` checks its 18 languages `OD_E2E_C4_TABS` at a time
(default 4).

Use these options to change a run:

- `run.sh <script>…` runs only those scripts, one after another.
- `OD_E2E_SKIP_BUILD=1` reuses the UI bundle, `od`, and the npm packages
  built by an earlier run.
- `OD_E2E_SHARD=K/N` runs every Nth scenario, starting with the Kth. CI
  splits the suite in two. Each shard runs a part of the cases of
  `edit.e2e.mjs`, the longest scenario (`OD_E2E_PART=K/N`).
- `OD_E2E_RETRIES=1` runs a failed scenario once more, alone. If it passes
  then, `test-results/logs/flaky.txt` lists it. `edit.e2e.mjs` runs only its
  failed cases then.

A scenario that ends unexpectedly, or a stopped `run.sh`, leaves no daemon
running. Each scenario runs in a process group of its own, which ends with
the scenario. `make e2e-qa` (`e2e/qa/run.sh`) works the same way, with
`QA_SKIP_BUILD=1` as its skip-build option.

To run one scenario, first run `make e2e` once to build everything. Then run:

```bash
cd crates/od-ui/e2e
export OD_UI_DIST="$PWD/../dist" OD_MOCK_AGENTS="$PWD/mock-agent" OD_RESOURCE_ROOT="$PWD/../../../content"
export OD_E2E_BIN="$CARGO_TARGET_DIR/debug/od"
node manage.e2e.mjs
```

The scenarios are `studio`, `design-system`, `library`, `manage`, `chat`,
`files`, `preview`, `c2`, `c3-runtimes`, `c4-depth`, and `routes`
(`<name>.e2e.mjs`). Screenshots of failures go to
`crates/od-ui/e2e/test-results/`. `screens.mjs` captures every main screen
in light and dark for design review.

`demo.mjs` (`make demo-gif`, or `run.sh demo.mjs`) records the README demo
with the scripted agent in `e2e/demo-agent`. This agent streams a short plan,
writes a finished page, and applies one pinned comment. So every recording
is the same. `demo.mjs` keeps the GIF under 4 MB (smaller, fewer colours,
then slower). It also takes the README screenshots of the same project in
`docs/images/`.

After you change `content/skills` or `content/design-templates`, regenerate
the golden files that the content tests compare against. To do this, run
`crates/od-content/tests/fixtures/regen/run.sh`. This script runs the loader
of the original app (see `crates/od-content/tests/fixtures/README.md`).

### Browser launch

Some changes need the two ignored tests that run the real Chrome inside a
temporary `.app` bundle. These changes are:

- A change to how a render starts Chrome: `Session::launch`, or
  `crates/od-render-cdp/src/launch_services.rs`, which starts Chrome through
  LaunchServices on macOS.
- A bump of `chromiumoxide`.

Run the tests on macOS, outside any sandbox:

```bash
cargo test -p od-render-cdp --test launch_services -- --ignored
```

The tests are ignored for two reasons. Chrome from a temporary bundle is slow
to open DevTools through LaunchServices under `make check` load. It took over
30 s in 2 of 6 runs (4–7 s idle). On the GitHub macOS runners, it never opens
DevTools.

Instead, CI runs `chrome-macos` every night and for each tag. This job
checks:

1. The exports with the runner's Chrome as Homebrew left it. This Chrome is
   quarantined, so the exports use the child fallback.
2. The exports with that Chrome approved. Here,
   `the_installed_chrome_starts_through_launch_services` checks that Chrome
   is a child of launchd, not a child of Contour.

When one of these checks fails, its panic lists the fake browsers and Chrome
profiles that were running.

Contour falls back to starting Chrome as its own child in two cases:

- A start through LaunchServices fails or takes more than 20 s.
- Chrome is quarantined and was never opened from Finder. LaunchServices then
  waits for someone to approve its first launch. Chrome from
  `brew install --cask` is in this state, as on the GitHub macOS runners.

Without the fallback, v0.2.0-beta.42 could not export on those runners.

### Benchmarks

These commands run the benchmarks of single crates:

```bash
cargo bench -p od-content --bench index           # index all of content/
cargo bench -p od-runs --bench replay             # run event replay
cargo bench -p od-server --bench sse_latency      # agent stdout → SSE latency
cargo bench -p od-export --bench standalone       # standalone HTML export
```

`scripts/bench` times the main user paths against a real release daemon:

- Daemon spawn → `/api/health`.
- Home cold in Chromium and WebKit.
- A 40-slide deck → slide 1.
- A brief sent → first token (a mock `claude` that answers at once).
- PDF and PPTX export of a 10-slide deck, and PPTX of the 40-slide deck.
- An 8 s 1080p30 MP4 export, first and again (the second from the download
  cache).

`bench.yml` runs it every night on the Linux runner. It also runs from the
Actions tab, and on a pull request that changes `scripts/bench/**`. It does
five runs of each path and compares the medians with
`scripts/bench/baseline.json`. The job is red when a metric takes more than
2× its baseline (and over 50 ms more), or was not measured. The table is in
the run summary.

To run the benchmarks on your machine, use these commands:

```bash
(cd crates/od-ui/e2e && npm ci && npx playwright install chromium webkit)
scripts/bench/run.sh --quick          # one run of each, then the table
BENCH_SKIP_BUILD=1 scripts/bench/run.sh home deck   # some parts, no rebuild
```

The script builds the release UI and `od` first. This takes 10–20 minutes
cold and several GB of memory. On a 16 GB machine, run it once, not in a
loop. It needs Chrome, ffmpeg, perl, and jq. Numbers on a dev machine differ
from the numbers on the runner. So use the table on a dev machine only as an
approximate guide. The baseline holds only runner numbers.

Update the baseline after a change that makes a path faster, or slower on
purpose:

1. On `main`, run **Bench** from the Actions tab.
2. Download the `bench` artifact of the run.
3. Copy its `baseline.json` over `scripts/bench/baseline.json`. This file
   holds the medians and the URL of the run.
4. Open a pull request.

The mock agent (`scripts/bench/agent/claude`) reads one line of stdin, not to
EOF. Contour keeps the stdin of the agent open
(`--input-format stream-json`). A mock that waits for EOF never answers.

On a pull request that tests every crate, the last step of the Linux test job
(`scripts/bench/test-time.sh`) can show a warning. It warns, without failing,
when the job took more than 1.5× the median of the same job in the last 10
pushes to `main`. The time is from the start of the job to the end of Doc
tests. A pull request that tests only some crates is not compared. A pull
request is also not compared when fewer than 10 runs are found.

## Continuous integration

CI has two tiers:

- **Pull requests run only the jobs that their change needs.**
- **The full tier runs every job on every OS** every night on `main` and on
  each release tag. So every test runs at least once before a release.

### Pull requests and pushes to `main`

The first job, `changed paths`, compares the change with its base
(`scripts/ci-changes.sh`). For a pull request, the base is the first parent
of the merge commit. For a push, the base is the previous commit. The job
then selects the other jobs. Its job summary tells which jobs it selected,
and why.

| Change | Jobs |
|---|---|
| code (anything below does not match) | fmt + clippy, MSRV, test (ubuntu-24.04), e2e, cargo-deny; plus the one below when it applies |
| … that reaches Windows | + test (windows-2025) |
| version bump only | none: `changed paths` itself checks the diff is only what `make version` writes |
| docs only | none (docs.yml checks the links) |

The MSRV job checks the workspace with the Rust version that `rust-version`
in `Cargo.toml` names. It runs on Linux only. If a dependency or the code
needs a newer Rust, raise `rust-version` and the versions in the docs.

`CI result`, the last job, passes when every job that ran passed. A skipped
job counts as passed. It is the check to require for merging, so a
version-only or docs-only pull request can merge too.

This table shows which paths pull in which job, and why:

| Paths | Pull in | Why |
|---|---|---|
| `apps/desktop/**`, `crates/od-job/**`, `crates/od-term/**`, `crates/od-runtime/src/{detect,login_path,process,engine}.rs` | Windows tests | what the Windows job is for: the desktop shell, the Job Object, the PTY, agent lookup through `.cmd` shims and the registry Path |
| any `.rs` file with `#[cfg(…)]`, `cfg!(…)` or `#[cfg_attr(…)]` naming `windows` or `unix` (`not(windows)` too), or `target_os` / `target_family = "windows"`, before or after the change | Windows tests | code that branches on the platform; Linux builds only one branch |
| `Cargo.toml`, `Cargo.lock`, `.cargo/**`, `rust-toolchain*`, any `build.rs`, `.config/nextest.toml` | Windows tests | the build itself |
| `.github/workflows/ci.yml`, `scripts/ci-changes.sh` | Windows tests | the plan itself |
| `docs/**`, Markdown outside `content/`, `crates/`, `apps/`, `bridges/` | nothing | no build reads them; Markdown under those folders is content or fixtures that tests read, so it counts as code |
| `CLAUDE.md` anywhere | nothing | notes for coding agents; no code reads them (the in-app guide `crates/od-ui/docs/` is included by od-ui, so it stays code) |

On a pull request, the Linux test job runs only the crates that the change
reaches. `scripts/quick.sh --ci` selects them, and the `changed paths`
summary lists them. These crates are:

- The changed crates.
- Every crate that depends on them, directly or indirectly.
- The crates whose tests read a changed file outside their folder
  (`content/`, `bridges/`, the READMEs).
- If a `.rs` file under `crates/` or `apps/` changes: the test files of
  other crates that scan all crate sources (`name_key`, `list_files_sites`,
  `cors_sites`, `reference_downloads`, `stdio_entry`).

A change to `Cargo.toml`, `Cargo.lock`, `.cargo/`, or `.config/nextest.toml`
runs every crate. Every push to `main`, the nightly, and the tags also run
every crate. So `main` catches what a pull request leaves out within one run.

No Rust test loads the UI bundle. The static routes of the server are tested
on a bundle of their own (`crates/od-server/tests/ui.rs`). So a pull request
gets a one-page stand-in instead of the debug UI build. The stand-in comes
from `make ui-dist-stub` and is marked `dist/.stub`, and `make ui-dist`
builds over it. `main` builds the real bundle. The e2e job builds the UI
itself, and clippy for wasm checks it.

No macOS job runs on a pull request or on a push to `main`. GitHub often has
no free macOS runner, and then the job ends with no result and blocks the
merge. From 14 to 24 December 2026, 71 of 227 pull request run attempts had
a macOS job with no runner. The nightly has the same problem, and
`nightly-rerun.yml` starts it again (see below).

The nightly and the tag run `test (macos-15)` and `Chrome on macOS`. A
release does not go out while one of them is red. If you change code that
runs only on macOS, run `make check` on a Mac before you push. To run the
macOS jobs on a branch, start the CI workflow from the Actions tab.

A version bump is version-only when the diff holds nothing but these
changes:

- The `[workspace.package]` version in `Cargo.toml`.
- The same old → new version of the workspace packages in `Cargo.lock`.
- `CHANGELOG.md` with the section of the new version.
- The files of `changelog.d/`, which `make version` deletes.
- Docs.

If the diff has one byte more, it runs as code. For example: a dependency,
an edition, another file, or `apps/desktop/tauri.conf.json`, which
`make version` never writes. File names outside ASCII are read as they are
(`core.quotepath=off`). The tag build tests the release in full.

### Full tier: nightly and release

`nightly.yml` runs `ci.yml` with `only: full` at 19:00 UTC on `main`. You
can also start it from the Actions tab. It runs fmt + clippy, MSRV, test on Ubuntu,
macOS, and Windows, e2e, cargo-deny, Chrome on macOS, and the Windows build.
A red nightly run shows on the Actions tab. The `CI result` table of the run
summary names each job. Nothing is opened or posted elsewhere.

`nightly-rerun.yml` starts a red nightly again when each failed job had no
runner. It makes at most 4 attempts. If a test failed, it does nothing, because
a second run can hide that failure.

The nightly job `mutants` runs `scripts/mutants-diff.sh` on the changes of
the last 24 hours on `main`, for at most 40 minutes. The run summary lists the
missed mutants, and the `mutants.out` artifact keeps the logs for 14 days.
Missed mutants do not make the nightly red. Only a failed script run does. To
test from another commit, start the workflow by hand with the `base` input. A manual
**Run workflow** of CI runs the same set.

`release.yml` calls `ci.yml` twice on the tagged commit:

- `only: release` runs every test, the Windows tests included. The draft
  release waits for it, so no release goes out with a red test on any OS.
- `only: windows` makes the Windows build of every target. It is best
  effort and never blocks the release.

On pull requests, the Windows tests run only for the paths above, and the
nightly reports them red. The tag is where they block. See
[release.md](release.md).

### Other workflows

These workflows run beside CI:

| Workflow | Runs on | Does |
|---|---|---|
| `docs.yml` | every pull request and push to `main` | `scripts/check-links.sh`, script tests, actionlint; commitlint over the pull request's commits |
| `linux-smoke.yml` | pull requests touching `apps/desktop/**` or the smoke files; release (blocks the draft); manual | builds the AppImage and `.deb`, then `scripts/linux-smoke.sh` in ubuntu:22.04 and ubuntu:24.04 containers |
| `bench.yml` | nightly at 20:00 UTC; pull requests touching `scripts/bench/**`; manual | `scripts/bench/run.sh` on ubuntu-24.04: the main user paths against `scripts/bench/baseline.json`, red over 2× (Benchmarks above) |
| `windows-smoke.yml` | pull requests touching `apps/desktop/**`, the agent lookup or the smoke files; release (blocks the draft when the `.msi` built); manual | builds the `.msi`, then `scripts/windows-smoke.ps1` on windows-2025 and windows-2022 |

### Speed and stability

These settings keep CI fast and stable:

- The test job runs `cargo nextest run --profile ci`, then the doc tests.
  nextest runs test binaries side by side; `cargo test` runs them one after
  another. `.config/nextest.toml` keeps the file-watcher tests of
  `od-preview` serial, as their mutex did under `cargo test`. Windows keeps
  `cargo test`.
- Rust caches (`Swatinem/rust-cache`) are saved from `main` only. A cache
  saved by a pull request or a tag serves only that ref. Those caches filled
  the 10 GB repository cache and pushed the `main` cache out, so pull
  requests built from cold.
- e2e runs in two shards side by side (`OD_E2E_SHARD=1/2`, `2/2`). Each shard
  takes every other scenario of the longest-first list, and half of the cases
  of `edit.e2e.mjs`. In one job, e2e was
  the longest job of a pull request (13–16 minutes).
- e2e: a scenario that fails runs once more, alone (`OD_E2E_RETRIES=1`). If
  it passes then, it is flaky. A flaky scenario gives a warning, a "flaky"
  section in the job summary, and `flaky-row:` lines in the log for
  [qa/flaky.md](qa/flaky.md). Its first log stays as
  `test-results/logs/<name>.try1.log` in the uploaded artifact.
- Setup steps that download (apt, brew, choco, npm, Playwright browsers) go
  through `scripts/ci-retry.sh`. This script makes three tries, 15 s and
  30 s apart.
- Every apt call goes through `scripts/linux-deps.sh`. This script gives each
  try 10 minutes and makes three tries. In CI, all tries together get
  10 minutes (`APT_BUDGET_SECONDS`). Then the step fails with an error that
  names the mirror, and does not use up the 45 minutes of the job.
  The test job installs ffmpeg through this script. The e2e job installs
  ffmpeg and what the Playwright Chromium and WebKit need
  (`--playwright crates/od-ui/e2e`, the list from
  `playwright install-deps --dry-run`). Then it downloads the browsers from
  the Playwright CDN without `--with-deps`. That flag ran its own
  `sudo apt-get` with no limit, no retry, and no cache. On 18–19 November
  2026, it took 35 to 44 minutes for 126 MB at 47 kB/s. e2e shard 2/2 hit
  its 45 minutes while `make e2e` (3 minutes) ran.
- The lint, test, and e2e jobs keep the downloaded `.deb` files
  (`APT_ARCHIVES`). Every run restores the newest `apt-<job>-…` cache.
  `main` saves a new cache when apt changed the folder, also after apt gave
  up. So the next run continues from there, not from zero. A pull request
  saves a cache when apt gave up, or when it found no cache of its job. e2e
  starts from the cache of the test job until it has its own. apt then
  fetches only the package lists (13 MB, seconds) and what changed since.
- cargo and rustup retry their own downloads. Tests are never retried,
  except the single e2e retry above.

Actions are pinned to commit SHAs, and permissions are read-only. A newer
push cancels the running workflow for the same branch. Dependabot opens at
most one grouped pull request per month for each of Cargo, GitHub Actions,
and the e2e npm packages. `make ci` runs the same checks locally (without
the OS matrix).
