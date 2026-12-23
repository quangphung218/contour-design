# Contour guide

Contour turns a description into a design: pages, prototypes, slide decks, documents, images and video. Everything runs on this computer. A coding agent you already use (Claude Code, Codex, Gemini CLI…) or your own API key does the work; nothing is uploaded unless you configure a provider.

## Getting started

1. **Pick an agent.** On first run, choose an installed agent and let Contour test it, or paste an API key.
2. **Bring your brand (optional).** Give your website and Contour extracts a design system (palette, type, components). New projects start with it.
3. **Describe what you want** on Home and press Create. The Studio opens and the agent starts.

## Home

- The type tabs on top of the brief box (Prototype, Slide deck, Mobile app, Motion; more under **⋯**) set what the agent makes. Media types show ratio, duration and resolution.
- **+** attaches files, a plugin, a skill, an MCP server or assets from your media library. Type **@** to mention the same things inline, **/** for commands.
- **Start from** picks the design system, the template and the working folder.
- **Start from a template** shows cards for the type you picked. Click one to start from it. For a wireframe, a document or a WebGL page, press `Cmd/Ctrl+K` and type its name.
- **Continue where you left off** shows your recent projects, each with its state.

## Studio

- Chat on the left, preview in the middle, files on the right. **Files** in the tab bar shows or hides the file column. It starts hidden for 3 files or fewer.
- **Desktop** lays the page out at 1280 px and scales it down to fit a narrower preview. The zoom button in the bar gives the zoom.
- To change the page yourself, press **Edit** above the preview. Click an element to change its style or content. Double-click a text to retype it.
- The bar above the preview also has Comment, Draw, Tweaks, Palette and Lint. Comments you add are attached to the next message.
- **Export** saves HTML, ZIP, PDF, images, PowerPoint, MP4 or Markdown.
- **Design Jury** scores a design over several rounds before it ships. Turn it on in the chat's ⋯ menu. Press **Interrupt** (or Esc) to stop it; the best round so far ships. **Replay** plays a finished jury back.
- When the agent generates images, audio or video, a row in the chat shows each one as it is made.

## Design systems

Create one from a website, a GitHub repository, files, a pasted DESIGN.md or CSS variables, or copy an existing one. Upload font and logo files; until brand fonts are added, previews use substitutes.

## Memory

Settings ▸ Memory holds facts every project should respect. Turn memory off with the main switch. The memory hooks choose what runs on their own: your profile, rewriting short requests, self-checking against your rules and learning from chats. **Import** reads facts from a Markdown file; **Edit MEMORY.md** chooses which facts reach the prompt. In a chat, start a message with "Remember that…" to save a fact for that project.

## Keyboard

- `Cmd/Ctrl+K` command palette, `?` all shortcuts, `Cmd/Ctrl+,` Settings.
- In the Studio: `Cmd/Ctrl+B` files, `Cmd/Ctrl+T` new tab, `Cmd/Ctrl+P` find a file, `Cmd/Ctrl+Shift+F` find text in every file.

## When something goes wrong

- **The agent does not answer:** Settings ▸ Models ▸ Test, or Refresh on onboarding.
- **Export to PDF or images fails:** install Chrome, Edge or Chromium, or set `OD_CHROME_PATH`.
- **A newer version:** Help ▸ Check for Updates (or Settings ▸ About ▸ Check for updates) shows the newest release. In the desktop app, Update now downloads it, installs it if its signature is Contour's, and Restart opens it; View release opens its page, with the notes and the downloads. Contour only checks, and only downloads, when you ask.
- **Report an issue:** Help ▸ Report Issue copies a diagnostics summary (version, platform, agents, recent runs, nothing secret) to the clipboard and opens the run log folder. Paste it wherever you report the problem. Settings ▸ About ▸ Export diagnostics saves a full archive.
