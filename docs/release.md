# Releasing

This page tells you how to take a version of Contour from `main` to a
published GitHub Release. It is for the maintainer who makes a release.
CI builds the files. A person decides when to release and checks the result.

## Before you begin

You need these items:

- A Mac. CI on `main` does not run on macOS, and only a person on a Mac
  checks the macOS download.
- The `gh` CLI, for the release text and the download counts.

## Versioning

- Contour uses Semantic Versioning. Before 1.0, a minor bump (`0.2.0`) can
  break things. A patch bump (`0.1.1`) only fixes them.
- **One source:** `[workspace.package] version` in the root `Cargo.toml`.
  Every crate inherits it. The daemon reports it (`od --version`,
  `GET /api/health`). The desktop bundle reads it, because
  `apps/desktop/tauri.conf.json` has no `version` of its own.
- Tags are `v<version>`, for example `v0.2.0`. The release workflow refuses a
  tag that does not match `Cargo.toml`.

## Steps

1. **Start from a green `main`.** CI on `main` runs on Linux and Windows.
   Pull `main` and run the full local check on macOS:

   ```bash
   git switch main && git pull
   make ci
   ```

2. **Review the changelog.** Make sure that each user-visible change since the
   last release has a file `changelog.d/<slug>.<group>.md`, for example
   `changelog.d/export-timeout.fixed.md`. Each change has one short line
   ([Changelog lines](../CONTRIBUTING.md#changelog-lines)). To check the files,
   run `scripts/changelog-lint.sh`.

3. **Bump the version** on a release branch. Make the branch:

   ```bash
   git switch -c release/v0.2.0
   ```

   Optional: write the highlights to a file `changelog.d/<slug>.highlights.md`.
   Put in it 2–4 bullets that users care about most. Each bullet is a bold name
   and one sentence. The bullets go first in the release text
   ([Release text](#release-text)).

   Then bump the version:

   ```bash
   make version V=0.2.0
   ```

   The command does these changes:

   - It rewrites the workspace version and refreshes `Cargo.lock`.
   - It adds the section `## [0.2.0] - <today>` to
     [CHANGELOG.md](../CHANGELOG.md), below an empty `## [Unreleased]`.
   - It moves the lines of all files in `changelog.d/` into that section, with
     any lines that are under `## [Unreleased]`. The groups are Highlights,
     Added, Changed, Removed, Fixed, and Security, in this order.
   - It deletes the files that it moved. `changelog.d/README.md` stays.
   - It updates the compare links at the bottom.

   If a step fails, the command puts all files back. Fix the problem and run
   the command again.

   Check the notes that it prints:

   ```bash
   scripts/release-notes.sh 0.2.0
   git diff
   ```

4. **Build locally once.** This finds bundling problems before CI does:

   ```bash
   make app-release      # Contour.app, about 110 MB (UI WASM about 8 MB)
   make dmg              # Contour_0.2.0_aarch64.dmg (no Finder window layout locally)
   ```

5. **Commit and merge** through a pull request:

   ```bash
   git commit -am "build(release): v0.2.0"
   ```

   If you merge `main` into the branch after the bump, `changelog.d/` can get
   new files. CI then fails and names them. Move their lines into the new
   section of `CHANGELOG.md`, then delete the files.

6. **Tag the merge commit** on `main` and push the tag:

   ```bash
   git switch main && git pull
   git tag -a v0.2.0 -m "Contour v0.2.0"
   git push origin v0.2.0
   ```

7. **Watch the Release workflow** (`.github/workflows/release.yml`):

   | Job | Output |
   |---|---|
   | check | fails fast if the tag, `Cargo.toml` and `CHANGELOG.md` disagree |
   | tests | `ci.yml` (`only: release`): every CI test on the tagged commit (lint, the Linux, macOS and Windows tests, e2e, cargo-deny, the Chrome tests on macOS). Pull requests run only the jobs their change needs and the version bump runs none, so this is where the release is tested whole. The bundles build alongside; the draft release waits for it, so a failure, the Windows tests included, stops the release |
   | Windows build (does not block) | `ci.yml` (`only: windows`): the Windows compile check of every target; nothing waits for it, a failure shows on the run but the release goes on (best effort, like the Windows bundle) |
   | bundle (macos-universal) | `Contour_<v>_universal.dmg` (Apple silicon and Intel), and with the updater key `Contour_<v>_universal.app.tar.gz` and its `.sig` for Update now ([Updater signing](#updater-signing)). Made from three jobs that run at the same time: macOS binary (aarch64-apple-darwin) and macOS binary (x86_64-apple-darwin) compile the release binary for each architecture, UI bundle (release) builds the UI once on Ubuntu (the Linux and Windows bundles use it too); this job joins the binaries with `lipo` and runs `tauri bundle`, which signs and notarises |
   | bundle (linux-x64) | `Contour_<v>_amd64.AppImage`, `Contour_<v>_amd64.deb` (built on Ubuntu 22.04), and with the updater key `Contour_<v>_amd64.AppImage.sig` |
   | Linux smoke | `linux-smoke.yml`: installs the `.deb` with `apt` and runs the AppImage on clean Ubuntu 22.04 and 24.04 containers, opens the app under Xvfb, checks `/api/health` reports `<v>`, runs an agent turn and a PDF export, installs the MCP server into Claude Code through Integrations and runs the registered command (`initialize`, `tools/list`, `list_projects` over stdio, no display); screenshots and logs are uploaded as `smoke-ubuntu-*` artifacts. The draft release waits for it |
   | bundle (windows-x64) | `Contour_<v>_x64_en-US.msi`, best effort: a failed build does not block the release (the Windows smoke test is then skipped with a warning). WiX takes numeric versions only, so the installer gets the version from `scripts/msi-version.sh` (`0.2.0-beta.2` → `0.2.0.102`, a release → `x.y.z.1000`); with the updater key also its `.msi.sig` |
   | Windows smoke | `windows-smoke.yml`: installs the `.msi` silently on clean Windows Server 2025 and 2022 runners, checks the files, the uninstall entry and the Start Menu shortcut, opens the app from it, checks `/api/health` reports `<v>`, runs an agent turn through an npm-style `claude.cmd` on the user's `Path`, checks that Check again finds a `codex.cmd` added to it while the app runs, installs the MCP server into both as Integrations does (`POST /api/mcp/install/{agent}`) and checks the `mcp add` command and the app path each got, then runs that command as the agent would (`initialize`, `tools/list`, `list_projects` over stdio), runs a PDF export through Edge, closes the app and uninstalls it. Then, in release runs and manual runs (not on pull requests, where fetching the old `.msi` would add to its download count), it upgrades: installs the `.msi` of the latest published release other than `<v>` (none, or no `.msi` in it: skipped with a warning; a failed GitHub API call or download fails the smoke test), makes a project, installs the new `.msi` over it and checks there is one uninstall entry with the new version, the app reports `<v>`, and the project and a file in the data folder are still there (`scripts/windows-upgrade-smoke.ps1`). Screenshots and logs are uploaded as `smoke-windows-*` artifacts. When the Windows bundle built, the draft release waits for it and a failure stops the draft; when it did not build, the smoke test is skipped with a warning and the release goes on without an `.msi` |
   | release | `latest.json` when the bundles are signed for the updater (`scripts/updater-manifest.py`), `SHA256SUMS` (every file, `latest.json` and the `.sig` files included) and a **draft** GitHub Release titled `Contour v<v>` with the CHANGELOG section as notes |

8. **Check the packaged app** with the files on the draft, as in
   [Before publishing](#before-publishing-check-the-packaged-app).

9. **Set the release text** ([Release text](#release-text)).

10. Press **Publish** on the draft. Update now sees the release only after you
    publish it. The releases list that the app checks does not include drafts.

11. **After publishing**, follow [After publishing](#after-publishing).

To rebuild a release, run the workflow by hand from the Actions tab with the
existing tag. For example, do this after a runner failed for no clear reason.
The workflow replaces files only while the release is a draft.
It never rewrites a published release; the job fails instead.
If the release is published, cut a new patch version.
A rebuild also sets the text of the draft back to the CHANGELOG section.
After a rebuild, set the [release text](#release-text) again.

## Before publishing: check the packaged app

CI tests the source, and the smoke tests open the Linux and Windows packages.
Only a person on a Mac checks what a macOS user downloads.

1. Use the files attached to the draft, not a local build.
2. Install a renamed copy with its own data folder, as
   [first-run-beta50-native.md](qa/first-run-beta50-native.md) describes.
   Do not change the owner's own Contour or its data.
3. Check each item in this list:

- [ ] **Checksums.** Download the `.dmg` and `SHA256SUMS`;
      `shasum -a 256 --ignore-missing -c SHA256SUMS` prints `OK` for each.
- [ ] **Signature.** `scripts/macos-signature.sh Contour_<v>_universal.dmg`
      passes; on the installed app, `codesign --verify --deep --strict
      --verbose=2` says "valid on disk" and "satisfies its Designated
      Requirement", and `codesign -dv` shows `Sealed Resources version=2`.
- [ ] **Install and first open.** Drag to Applications. Gatekeeper says
      "“Contour” Not Opened"; the README's `xattr` step lets it open.
- [ ] **Main flow.** Use an empty data folder and a real agent (Claude Code).
      Check these results:
      - The agent screen finds and tests the agent.
      - A one-sentence brief on Home becomes a page.
      - One comment changes the page.
      - HTML, PDF, and PNG export through the Save panel.
        Open each exported file.
- [ ] **Linux and Windows.** The `smoke-ubuntu-*` and `smoke-windows-*`
      screenshots show the window on each system.
- [ ] **Updater.** `latest.json` is on the draft and lists
      `darwin-aarch64`, `darwin-x86_64`, `linux-x86_64` and (when the
      Windows bundle built) `windows-x86_64`.

Write what you ran into a note under [docs/qa/](qa/). Include the build, OS,
agent version, and the result and time of each step. If what works changed,
update [STATUS.md](STATUS.md).

If you did not run a step, it stays open. Say so in the note and in the
Verified line, or leave the release in draft.

## Release text

`scripts/release-notes.sh <version>` prints the CHANGELOG section without
its `### Highlights` block. `release.yml` uses this output for the draft and
for `latest.json`. The app shows `latest.json` in Update now. Before you
publish, replace the text of the draft with the full release body.

Do this step **after the last run of the Release workflow** for the tag.
Each run on a draft sets the text of the draft again from the CHANGELOG
(`gh release edit --notes-file`). Thus a rebuild after this step removes the
body.

```bash
gh release view v0.2.0 --json assets -q '.assets[].name' > /tmp/assets
scripts/release-notes.sh --body 0.2.0 \
  --verified "Checked by hand on macOS 26, Apple silicon, with Claude Code: [QA note](https://github.com/quangphung218/contour-design/blob/main/docs/qa/<note>.md)" \
  --assets /tmp/assets > release-body.md
gh release edit v0.2.0 --notes-file release-body.md
```

The body has four parts:

| Part | From |
|---|---|
| Highlights | the bullets of the version's `### Highlights` block; no Highlights part when the version has none |
| What's changed | the CHANGELOG section, without the Highlights block |
| Verified | the `--verified` line; without it, "Automated checks only … not yet checked by hand" |
| Downloads | a row per installer in `--assets` (every row without it), linked to the release, then the `SHA256SUMS` and `codesign` note |

`scripts/tests/release_notes_test.sh` covers each part (`make test-scripts`).

## After publishing

- [ ] **Update now** from the previous release, on a Mac. If you can, also
      check the AppImage and the `.msi`. Check these results:
      - **Check for Updates** finds the new version.
      - **Update now** downloads it.
      - **Restart** opens it.
      - **About** shows the new version.

      CI cannot check this. Record the result in the QA note.
- [ ] **The Releases page** shows the new version with its Highlights and
      every file in the Downloads table.
- [ ] **Issues fixed in this release**: close each one only when the tag
      contains the fix (`git merge-base --is-ancestor <fix-commit> v<v>`).
      Add a comment with the version and how you checked the fix.
- [ ] **STATUS.md** says which version it describes.
- [ ] **Downloads after 7 days.** In the QA note of that release, record
      how often users downloaded each file:

      ```bash
      gh api repos/quangphung218/contour-design/releases/tags/v<v> \
        --jq '.assets[] | "\(.name) \(.download_count)"'
      ```

## Signing and notarisation (macOS)

Signing is optional. Without these secrets, the workflow signs the bundle
**ad-hoc** (`APPLE_SIGNING_IDENTITY=-`), prints a warning, and continues.
Gatekeeper still blocks an ad-hoc bundle. Users allow it once in one of
these ways (see getting-started.md):

- On macOS 15 and later: **System Settings ▸ Privacy & Security ▸ Open Anyway**.
- On macOS 14 and earlier: Control-click ▸ **Open**.
- On all versions: `xattr -dr com.apple.quarantine /Applications/Contour.app`.

The ad-hoc signature seals the whole `.app` (resources and `Info.plist`).
Thus macOS can keep a privacy grant, such as Documents access. A linker-only
signature cannot do this. This is the signature that `cargo` leaves on the
binary. With it, macOS asked for Documents on every agent run (QA-112).
Each version has a new code hash, so macOS asks once again after each update.

The "Sealed signature" step checks the `.app` inside the `.dmg` and inside
the updater archive. Each must pass `scripts/macos-signature.sh`
(`codesign --verify --deep --strict` and sealed resources). If one fails,
the release fails. Run the script on a local build the same way.

Add the secrets under **Settings ▸ Secrets and variables ▸ Actions**:

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE` | the Developer ID Application certificate exported as `.p12`, base64-encoded (`base64 -i cert.p12 \| pbcopy`) |
| `APPLE_CERTIFICATE_PASSWORD` | the `.p12` password |
| `APPLE_SIGNING_IDENTITY` | for example, `Developer ID Application: Your Name (TEAMID)` |
| `APPLE_ID` | Apple ID used for notarisation |
| `APPLE_PASSWORD` | an app-specific password for that Apple ID |
| `APPLE_TEAM_ID` | the 10-character team id |

With the first three secrets, the Tauri CLI signs the bundle. With all six,
the Tauri CLI also notarises and staples it. The values go only to the
environment of the "Tauri bundle" step, never to `GITHUB_ENV` or other steps.
The workflow never prints them.

To sign a local build, export the same variables before `make dmg`.
For an ad-hoc signature, run `APPLE_SIGNING_IDENTITY=- make dmg`.

## Updater signing

Update now is in **Check for Updates**, in the app from a `.dmg`, the
AppImage, or the `.msi`. It installs a release only if the build has a
minisign signature from the private key of the updater.

The matching public key is in the app: `plugins.updater.pubkey` in
`apps/desktop/tauri.conf.json`. This key is public and safe to commit.
You cannot turn the check off. The UI does not get the IPC commands of the
plugin. It uses `install_update` of the shell, which takes only a version.

**Where the app looks.** For the release that the check found (`v<v>`, betas
included), the app reads
`https://github.com/quangphung218/contour-design/releases/download/v<v>/latest.json`.
It does not read `releases/latest/download/latest.json`. GitHub resolves
`latest` to the newest release that is not a pre-release. Thus a beta never
sees the next beta.

**Secrets** (Settings ▸ Secrets and variables ▸ Actions):

| Secret | Value |
|---|---|
| `TAURI_SIGNING_PRIVATE_KEY` | the content of the private key file (not its path) |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | its password (empty if it has none) |

The secrets go only to the "Tauri bundle" steps (Linux, Windows, macOS).
The workflow never prints them.

With the key, these steps pass
`--config '{"bundle":{"createUpdaterArtifacts":true}}'`. Then:

1. The Tauri CLI signs `Contour.app.tar.gz`, the AppImage, and the `.msi`.
2. The release job writes `latest.json` from the `.sig` files.

Without the key, every job still passes, with these results:

- Each step prints a warning.
- The release has no `latest.json` and no `.sig`.
- Update now in older apps says that the app cannot install this release.
  It shows **View release**.

A `.sig` made for a different version stops the draft (`scripts/updater-manifest.py`).

**Make a key** (once, on a trusted machine):

```bash
npx @tauri-apps/cli@2.12.4 signer generate -w ~/.tauri/contour-updater.key
cat ~/.tauri/contour-updater.key.pub   # what goes in plugins.updater.pubkey
```

Keep the private key and its password in a password manager and in the
secrets. **If you lose the key, no installed copy can update itself again.**
Users must then download the next release by hand.

**Rotate the key** if it leaked, or to stop its use. Installed apps trust
only the public key that they were built with. Thus, do these steps:

1. Make a new key pair. Put the new public key in `tauri.conf.json`.
2. Release that change **signed with the old key**. Keep the old secrets for
   this one release. Apps on the old key update to it. After that, they trust
   the new key.
3. Replace both secrets with the new key. Later releases use the new key.

If the old key leaked, do step 2 as soon as possible. In the notes, say that
users must update copies older than that release by hand once. The reason:
anyone with the old key can sign a build that those copies accept.

If you lost the old key, skip step 2. Then every copy updates by hand once.

CI cannot check the updater, so check these items by hand on each published
release. Use Update now from the previous release, through **Restart**:

- macOS, both architectures, from the universal bundle.
- The AppImage.
- The `.msi`.

## Hotfixes

To make a hotfix, run these commands. Branch from the release tag, fix, bump
the patch version, and tag:

```bash
git switch -c hotfix/v0.2.1 v0.2.0
# fix, commit (fix(<scope>): …), add changelog.d/<slug>.fixed.md
make version V=0.2.1
git commit -am "build(release): v0.2.1"
git tag -a v0.2.1 -m "Contour v0.2.1" && git push origin hotfix/v0.2.1 v0.2.1
```

Then merge the hotfix branch back into `main`.

## Installing a build locally

```bash
make app-release
make install          # replaces /Applications/Contour.app only if it is Contour
```

`make install` checks the bundle identifier (`dev.contour.desktop`) of an
existing `/Applications/Contour.app`. It refuses to replace a different app.
It never changes other apps in `/Applications`. To install in a different
folder, run `INSTALL_DIR=~/Applications make install`.
