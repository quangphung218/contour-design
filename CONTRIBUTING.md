# Contributing to Contour

Thanks for helping. This page covers how to get a working checkout, what to
run before a pull request, how to write commit messages and how review works.
The developer guide ([docs/development.md](docs/development.md)) has the
details on the toolchain, crate layout and debugging. Everyone taking part
follows the [code of conduct](CODE_OF_CONDUCT.md).

## Getting set up

```bash
git clone https://github.com/quangphung218/contour-design.git
cd contour-design
make setup      # checks the toolchain, prints the command for anything missing
make run        # daemon + UI at http://127.0.0.1:7456
```

`make help` lists every target.

## Before you open a pull request

| Run | When | What it does |
|---|---|---|
| `make quick` | while you work, after each change | fmt, then clippy and tests of only the crates changed since `origin/main` and their direct dependents (a few minutes) |
| `make check` | always, before review | `cargo fmt --check`, clippy with `-D warnings`, all workspace tests |
| `make lint` | you touched `crates/od-ui` | adds clippy for the `wasm32` UI build |
| `make e2e` | you touched the UI or an API the UI calls | Playwright against a real daemon and a mock agent |
| `make deny` | you added or bumped a dependency | licence and advisory policy (`deny.toml`) |
| `make links` | you edited Markdown | every relative link and heading anchor resolves |
| `make ci` | before asking for review | all of the above plus actionlint and commitlint, as CI runs them; the macOS gate (CI on pull requests does not run on macOS) |

Also:

- Add a line under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md) for
  anything a user would notice: one line, at most 25 words, starting with
  a verb and ending with the PR number, such as "Fail exports within a
  minute when Chrome quits, instead of waiting forever (#270)." Details go
  in the pull request. `scripts/changelog-lint.sh` checks it.
- Update the README or `docs/` when a command, flag or behaviour changes.
- Rust code follows the `rust-skills` guidelines in
  `.claude/skills/rust-skills` and the workspace lints in `Cargo.toml`
  (`unsafe_code = "forbid"`, no `unwrap()` outside tests). `od-desktop`
  alone denies `unsafe_code` instead and allows it in
  `apps/desktop/src/js_dialogs.rs` (decision 7); it copies the other
  workspace lints by hand, so change both together.
- Behaviour is specified in [docs/spec.md](docs/spec.md); settled questions
  are in [docs/decisions.md](docs/decisions.md). Propose a change to a
  decision in the pull request description rather than working around it.
- Nothing may reach the network except the agent or provider the user
  configured. The e2e suite blocks every request that leaves loopback.

## Commit messages

Commits follow [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/)
in the Angular style. CI checks every commit of a pull request with
commitlint ([commitlint.config.mjs](commitlint.config.mjs)); run
`make commitlint` to check your branch against `main` locally.

`make hooks` turns on a pre-push hook (`.githooks/pre-push`) for the CI
reds that take seconds to catch. It checks the commit you push, in a
checkout of its own (files not committed do not count), and prints the
command that fixes each failure. On every push: commitlint, the CHANGELOG
checks, `cargo fmt --all --check`, removed feature names
(`scripts/stale-names.sh`) and `cargo deny check` (needs cargo-deny). When
the branch changes them: doc links (`*.md`, `docs/`), licences and the
workspace hack (`Cargo.toml`, `Cargo.lock`), and the script tests that name
a changed script or workflow. About 10 seconds, up to a minute after a
dependency change. Skip it once with `git push --no-verify`.

```
type(scope): subject

Optional body: what changed and why, wrapped at 100 columns.

Optional footer: Fixes #123, BREAKING CHANGE: …
```

- **type**: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`,
  `ci`, `style`, `chore`, `revert`.
- **scope** (required): a crate directory name (`od-ui`, `od-server`,
  `od-store`, …), `desktop` for `apps/desktop`, or one of `brand`, `e2e`,
  `ci`, `docs`, `build`, `release`, `deps`.
- **subject**: English, imperative, starts lowercase, no full stop, and the
  whole first line fits in 72 characters.
- One logical change per commit. Split a branch into commits by kind
  (build, ci, docs, fix) so each can be reviewed and reverted on its own.

Examples:

```
fix(od-ui): give the hidden zip input an accessible name
feat(od-export): export a deck as editable pptx
build(release): add make targets for bundles and versioning
docs(docs): translate the spec to english
```

## Review

- Every change lands through a pull request into `main`; nobody pushes to
  `main` directly.
- CI must be green: lint, Linux and Windows tests, e2e, cargo-deny, docs
  links and commit messages. CI on pull requests does not run on macOS;
  macOS runs at release time or on a manual run, so **`make ci` on macOS
  is the main gate** there: say in the pull request that it passed.
- A reviewer reads the diff against the spec and decisions, runs it when the
  change is visible, and asks for tests for every new guard or bug fix.
- Authors answer every comment, either with a change or with a reason.
  Resolve threads only once the reviewer agrees.

## Licence

By contributing you agree that your work is released under the
[Apache License 2.0](LICENSE), the licence of this project and of the
original OpenDesign app. Content copied from elsewhere must keep its licence
and be listed in [NOTICE](NOTICE).
