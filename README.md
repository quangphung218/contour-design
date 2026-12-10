<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/contour-wordmark-dark.svg">
    <img src="assets/brand/contour-wordmark.svg" alt="Contour" height="56">
  </picture>
</p>

<p align="center">
  <b>English</b> · <a href="README.vi.md">Tiếng Việt</a>
</p>

<p align="center">
  <b>Contour is a desktop design studio driven by the AI coding agent you already use.</b><br>
  It is for designers, founders, and developers who make pages, decks, and documents on their own machine, with no account and no telemetry.
</p>

<p align="center">
  <a href="https://github.com/quangphung218/contour-design/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/quangphung218/contour-design/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/quangphung218/contour-design/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/quangphung218/contour-design?include_prereleases&sort=semver"></a>
  <img alt="Status: beta" src="https://img.shields.io/badge/status-beta-d69e2e">
  <img alt="macOS · Windows · Linux" src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-desktop-2d81ff">
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue.svg"></a>
</p>

<p align="center">
  <a href="#download"><b>Download</b></a> ·
  <a href="#get-started-in-3-steps">Get started</a> ·
  <a href="#what-you-can-do">Features</a> ·
  <a href="#privacy">Privacy</a> ·
  <a href="#known-limitations">Limitations</a> ·
  <a href="#documentation">Docs</a>
</p>

<p align="center">
  <img src="docs/images/demo.gif" alt="Contour in use: a brief is typed on Home and sent; the project opens, the agent's plan and reply stream in the chat on the left and the tea shop page appears in the preview on the right; a comment pinned on the headline asks for leaf green, the agent applies it, and the page is exported as one HTML file" width="100%">
  <br>
  <sub>Brief → live preview → comment → export, in 20 seconds. A scripted stand-in agent plays the same reply each time; a real agent writes its own page.</sub>
</p>

## Get started in 3 steps

1. **Install Contour.** Download it for macOS, Windows or Ubuntu from [Download](#download).
2. **Connect an agent.** Install a coding agent and sign in to it once, for example
   `npm install -g @anthropic-ai/claude-code`, then run `claude`. Contour finds it on first launch.
   No agent? Choose **API key** and paste a key from your model provider.
3. **Describe what you want.** Type a brief on Home, such as *"Landing page for a tea shop, warm colours"*,
   and press Enter. The page appears as the agent writes it. Comment, edit, then **Export**.

For the full walk-through, with what you see at each step, see [Getting started](docs/getting-started.md).

## What you can do

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>Use your own agent</h3>
      Contour works with 15 coding-agent CLIs, such as Claude Code, Codex, Cursor, Copilot, OpenCode, Qwen Code and Gemini CLI. No agent installed? Use an API key with one of 28 provider presets.
    </td>
    <td width="50%" valign="top">
      <h3>See it, comment, edit</h3>
      The preview reloads each time the agent writes a file. Pin a comment on any element for the next turn, or change text and style yourself. Every change goes back to the source file.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Start from good material</h3>
      169 skills, 173 templates and 152 design systems are included. Make your own design system from a website, a repo or a brand description.
    </td>
    <td width="50%" valign="top">
      <h3>Keep every version, export anywhere</h3>
      Each page keeps its history, so you can restore any saved version. Export to 9 file types: HTML, ZIP, PDF, PNG, JPEG, WebP, PowerPoint, MP4 and Markdown.
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/home.png" alt="Contour's Home screen: the sidebar with Create, Library and Automate groups, a brief box with Prototype, Slide deck, Motion and Image tabs on top and a Start from picker, three example cards, and the tea shop project under Continue where you left off, marked Done" width="100%"><br>
      <sub><b>Home:</b> pick the output type, describe it in a sentence.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/studio.png" alt="The Contour studio in light mode: the chat with the agent on the left; on the right, one bar with the file tab, Files, Desktop 1280, the tools and Export above the live preview of the tea shop page, laid out at 1280 and scaled to fit" width="100%"><br>
      <sub><b>Studio:</b> chat on the left, live preview on the right. The file column opens from Files.</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" valign="top">
      <img src="docs/images/studio-dark.png" alt="The same studio and tea shop page in dark mode" width="100%"><br>
      <sub><b>Dark mode:</b> the same project. The app speaks 20 languages.</sub>
    </td>
  </tr>
</table>

Contour also has these features:

- Motion films from a video link that you paste. This needs the network, and yt-dlp downloads the video.
- Decks with speaker notes.
- Terminal tabs.
- Automations on a schedule.
- An MCP server and the `od` CLI.

For the full list, see [Features](docs/features.md).

## Download

All builds are on the [Releases page](https://github.com/quangphung218/contour-design/releases).
Betas are marked as pre-releases.

| System | File | Install |
|---|---|---|
| macOS 13.3+, Apple silicon and Intel | `Contour_<version>_universal.dmg` | Drag Contour to Applications, then [allow it once](#first-open-on-macos) |
| Windows 10 and 11, x64 | `Contour_<version>_x64_en-US.msi` | SmartScreen asks once: **More info ▸ Run anyway** ([details](docs/getting-started.md#install-on-windows)) |
| Ubuntu 22.04 and 24.04, x64 | `Contour_<version>_amd64.deb` or `.AppImage` | `sudo apt install ./Contour_<version>_amd64.deb` ([details](docs/getting-started.md#install-on-ubuntu)) |

Each release has a `SHA256SUMS` file to check your download
([how](docs/getting-started.md#check-a-download)).

### First open on macOS

The app is not signed with an Apple Developer ID yet. The first launch says **"Contour" Not Opened**.
Click **Done**, then run this once in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/Contour.app
```

Prefer no Terminal? On macOS 15 and later, use **System Settings ▸ Privacy & Security ▸ Open Anyway**.
On macOS 13.3 to 14, Control-click the app and choose **Open**
([step by step](docs/getting-started.md#open-a-build-without-developer-id-on-macos)).

### Build from source

You need Rust 1.89+, Node.js 20+, and `trunk`. Run `make setup`, then `make app-release`.
For the full steps, see [Getting started](docs/getting-started.md#build-from-source) and
[Development](docs/development.md).

## Status

> [!IMPORTANT]
> **Contour is in beta.** New `0.2.0-beta.N` builds come out often; see the
> [Changelog](CHANGELOG.md).
>
> - **Checked by hand:** the main flow (agent → design → comment and edit → export) with Claude Code on the
>   released macOS build.
> - **Checked by automated tests:** Windows and Ubuntu installs, the other agents (against recorded output),
>   PPTX and MP4 export.
>
> [docs/STATUS.md](docs/STATUS.md) lists each part and how it was checked. Found a bug?
> [Open an issue](https://github.com/quangphung218/contour-design/issues).

## Privacy

- **No telemetry, no account, no cloud.** The code has no analytics, crash-reporting or tracing client.
- **Your files stay on your machine.** Projects are plain folders. Data goes out only to the services that you set
  up. These are your agent or model provider, and any MCP server or media provider that you add.
- **Downloads only what you ask for.** Contour uses yt-dlp to fetch a video link that you paste as a reference.
  If yt-dlp is not installed, Contour fetches the official build once and checks its SHA-256 first.
- **Updates only when you click.** **Help ▸ Check for Updates** asks GitHub Releases. Contour never checks in the
  background.

## Known limitations

- **Platforms:** macOS 13.3+, Windows 10/11 x64 and Ubuntu 22.04/24.04 x64. No ARM build for Windows or Linux.
- **Unsigned builds:** macOS and Windows ask once on first open (see above).
- **PDF, image, PowerPoint and MP4 export need Chrome, Edge or Chromium.** Contour never downloads a browser.
  MP4 also needs `ffmpeg`.
- **The `.deb` and source builds do not update themselves.** Install the newer build by hand.
- **External MCP servers reach Claude, ACP agents and OpenCode only.**

More in [docs/STATUS.md](docs/STATUS.md#known-limitations).

## How is this different from OpenDesign?

Contour began as a Rust rewrite of [OpenDesign](https://github.com/nexu-io/open-design). It keeps
OpenDesign's behaviour, content and prompts, and leaves out what needs an account or a cloud service.

| | Contour | OpenDesign |
|---|---|---|
| Telemetry | None | On by default, can be turned off in part |
| Account and cloud | None | Optional cloud with sign-in |
| Built with | Rust: axum daemon, Leptos/WASM UI, Tauri 2 shell | TypeScript: Node daemon, Next.js UI, Electron shell |

For the feature-by-feature comparison, see [docs/parity.md](docs/parity.md#how-contour-differs). For the
reasons for each choice, see [docs/decisions.md](docs/decisions.md).

## Documentation

| For | Read |
|---|---|
| Using Contour | [Getting started](docs/getting-started.md), [Features](docs/features.md), [Troubleshooting](docs/troubleshooting.md) |
| What works | [Status](docs/STATUS.md), [Parity with OpenDesign](docs/parity.md), [Changelog](CHANGELOG.md) |
| Contributing | [CONTRIBUTING.md](CONTRIBUTING.md), [Development](docs/development.md), [Architecture](docs/architecture.md), [Release process](docs/release.md) |
| Design | [Spec](docs/spec.md), [Decisions](docs/decisions.md), [Design system](docs/design-system.md), [Brand](docs/brand.md) |
| Security | [SECURITY.md](SECURITY.md) |

## License and credits

Contour is licensed under the [Apache License 2.0](LICENSE), like OpenDesign. It is built on OpenDesign by
nexu-io and contributors. These parts come from OpenDesign (commit `e03d5c2`): the skills, design systems, craft guides,
plugins, prompts, and 112 of the 173 templates. They keep their own licences and attribution. The other 61
templates were made for Contour. [NOTICE](NOTICE) lists the bundled third-party code and the files Contour
changed. [THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES) holds the licence text of every Rust crate and
vendored asset. The app shows both in **Settings ▸ About ▸ Licenses**.

**Trademarks.** 90 of the 152 design systems are named after a real company or product (Airbnb, Apple,
Stripe, and others). Each uses ideas from the public design language of that brand. Contour is not affiliated with or
endorsed by any of them. Claude Code, Codex, Cursor, Copilot and other names are trademarks of their
owners.
