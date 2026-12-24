# Contributing to Contour

This page is for people who send changes to Contour. Thank you for your help.
It tells you how to get a working checkout and what to run before a pull request.
It also tells you how to write commit messages and how review works.

For details on the toolchain, crate layout, and debugging, see the developer
guide ([docs/development.md](docs/development.md)). Everyone who takes part
follows the [code of conduct](CODE_OF_CONDUCT.md).

## Getting set up

To get a working checkout, run these commands:

```bash
git clone https://github.com/quangphung218/contour-design.git
cd contour-design
make setup      # checks the toolchain, prints the command for anything missing
make run        # daemon + UI at http://127.0.0.1:7456
```

To see every target, run `make help`.

## Before you open a pull request

Run these targets before you open a pull request:

| Run | When | What it does |
|---|---|---|
| `make quick` | while you work, after each change | fmt, then clippy and tests of only the crates changed since `origin/main` and their direct dependents, and the tests that scan all crate sources (a few minutes) |
| `make check` | always, before review | `cargo fmt --check`, clippy with `-D warnings`, all workspace tests |
| `make lint` | you touched `crates/od-ui` | adds clippy for the `wasm32` UI build |
| `make e2e` | you touched the UI or an API the UI calls | Playwright against a real daemon and a mock agent |
| `make deny` | you added or bumped a dependency | licence and advisory policy (`deny.toml`) |
| `make links` | you edited Markdown | every relative link and heading anchor resolves |
| `make ci` | before asking for review | all of the above plus actionlint and commitlint, as CI runs them; the macOS gate (CI on pull requests does not run on macOS) |

Also:

- If a user can see the change, add a file to `changelog.d/`
  ([Changelog lines](#changelog-lines)). Do not edit `CHANGELOG.md`.
- If a command, flag, or behaviour changes, update the README or `docs/`.
- Write docs in the style of [docs/writing-style.md](docs/writing-style.md).
  Check them with `scripts/check-doc-sentences.py`.
- Rust code follows the `rust-skills` guidelines in
  `.claude/skills/rust-skills` and the workspace lints in `Cargo.toml`
  (`unsafe_code = "forbid"`, no `unwrap()` outside tests).
- Only `od-desktop` denies `unsafe_code` instead. It allows `unsafe_code` in
  `apps/desktop/src/js_dialogs.rs` (decision 7). It copies the other workspace
  lints by hand. If you change the lints, change both places.
- [docs/spec.md](docs/spec.md) specifies the behaviour.
  [docs/decisions.md](docs/decisions.md) has the settled questions. Do not work
  around a decision. Propose a change to it in the pull request description.
- Do not let the app reach the network, except the agent or provider that the
  user configured. The e2e suite blocks every request that leaves loopback.

## Changelog lines

Each pull request writes its changelog lines to a file of its own. Two pull
requests then never change the same lines. `make version` moves the lines of
all files into [CHANGELOG.md](CHANGELOG.md) and deletes the files.

Name the file `changelog.d/<slug>.<group>.md`:

- `<slug>` is a short name for the change, for example your branch name.
- `<group>` is `added`, `changed`, `removed`, `fixed`, `security`, or
  `highlights`. A release uses `highlights` for its 2–4 most important changes.

For example, `changelog.d/export-timeout.fixed.md` contains this line:

```markdown
- Fail exports within a minute when Chrome quits, instead of waiting forever (#270).
```

The lines have these rules:

- Start each line with `- `. Write only such lines in the file.
- Write one line of 25 words or fewer for each change.
- Start with a verb and end with the PR number.
- Put the details in the pull request.
- Write a link as a full `https://` address. A relative link breaks when the
  line moves to `CHANGELOG.md`.

If a pull request changes two groups, add two files. `scripts/changelog-lint.sh`
checks the file names and the lines. `scripts/changelog-placement.sh` fails when
a pull request that is not a release adds a line to `CHANGELOG.md`. Each check
prints how to fix the problem.

## Commit messages

Commits follow [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/)
in the Angular style. CI checks every commit of a pull request with
commitlint ([commitlint.config.mjs](commitlint.config.mjs)). To check your
branch against `main` locally, run `make commitlint`.

`make hooks` turns on a pre-push hook (`.githooks/pre-push`). The hook finds
the CI failures that take seconds to find. It checks the commit that you push,
in a checkout of its own. Files that are not committed do not count. For each
failure, it prints the command that fixes it.

The hook runs these checks on every push:

- commitlint.
- The changelog checks (`changelog.d/` and `CHANGELOG.md`).
- `cargo fmt --all --check`.
- Removed feature names (`scripts/stale-names.sh`).
- `cargo deny check` (needs cargo-deny).

The hook runs these checks only when the branch changes the related files:

- Doc links (`*.md`, `docs/`).
- Licences and the workspace hack (`Cargo.toml`, `Cargo.lock`).
- The script tests that name a changed script or workflow.

The hook takes about 10 seconds. After a dependency change, it takes up to a
minute. To skip it once, run `git push --no-verify`.

```
type(scope): subject

Optional body: what changed and why, wrapped at 100 columns.

Optional footer: Fixes #123, BREAKING CHANGE: …
```

- **type**: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`,
  `ci`, `style`, `chore`, `revert`.
- **scope** (required): one of these values:
  - A crate directory name (`od-ui`, `od-server`, `od-store`, and others).
  - `desktop` for `apps/desktop`.
  - One of `brand`, `e2e`, `ci`, `docs`, `build`, `release`, or `deps`.
- **subject**: English, imperative, starts lowercase, no full stop, and the
  whole first line fits in 72 characters.
- One logical change per commit. Split a branch into commits by kind
  (build, ci, docs, fix). Then you can review and revert each one alone.

Examples:

```
fix(od-ui): give the hidden zip input an accessible name
feat(od-export): export a deck as editable pptx
build(release): add make targets for bundles and versioning
docs(docs): translate the spec to english
```

## Review

- Every change goes into `main` through a pull request. Nobody pushes to
  `main` directly.
- CI must pass these checks: lint, Linux and Windows tests, e2e, cargo-deny,
  docs links, and commit messages.
- CI on pull requests does not run on macOS. macOS runs every night, at release
  time, or on a manual run. Thus **`make ci` on macOS is the main gate** for macOS. Say in
  the pull request that it passed.
- A reviewer compares the diff with the spec and decisions. If the change is
  visible, the reviewer runs it. The reviewer asks for tests for every new
  guard or bug fix.
- Authors answer every comment, with a change or with a reason.
  Resolve a thread only after the reviewer agrees.

## Licence

When you contribute, you agree to release your work under the
[Apache License 2.0](LICENSE). This is the licence of this project and of the
original OpenDesign app. If you copy content from a different source, keep its
licence and add it to [NOTICE](NOTICE).
