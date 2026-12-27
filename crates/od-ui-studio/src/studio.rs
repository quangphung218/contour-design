//! Studio: chat on the left, the live preview in the middle (the main
//! area), the file tree on the right, collapsible.
//! Keyboard: Cmd/Ctrl+P quick switcher, +T tab launcher, +W close tab, +1–9 pick a
//! tab, Ctrl+Tab cycle, Cmd/Ctrl+B files panel, Cmd/Ctrl+Shift+F find in project,
//! Cmd/Ctrl+= / - / 0 zoom;
//! arrows/Home/End drive a deck, Esc leaves present and comment modes
//! (spec 1.2). Cmd/Ctrl+K (palette) and ? (shortcuts) are app-wide.

use super::agent_w3::{SideChat, SideChatFab, SideChatPanel, is_side_chat_title};
use super::bridge::{self, Source};
use super::chat_view::{ChatItem, ChatPane};
use super::deck::{DeckBar, NotesPanel, ThumbRail};
use super::doc_view::{DocView, MarkdownView, is_document};
use super::export_menu::ExportMenu;
use super::files_panel::{FilesPanel, FilesToast, FilesUi, TabLauncher};
use super::icons::{Glyph, icon};
use super::preview_comments::CommentLayer;
use super::preview_tools::{self, DrawLayer, Tool, ToolBar, ToolHints, ToolPanel, Tools};
use super::sketch::{SketchView, is_sketch};
use super::sse::Sse;
use super::switcher::QuickSwitcher;
use super::tasks::Tasks;
use super::terminal::{self, TermTab, TerminalView};
use super::versions::VersionsPanel;
use super::{Shell, api};
use crate::chat::{AssistantTurn, Block, TurnState};
use crate::comment_board::{AnchorState, Feed, attached_images};
use crate::events::{
    ChatRequest, ConversationsResponse, CreateRunResponse, FileChanged, MessageRole,
    MessagesResponse, RunFrame, RunStatus, decode_frame,
};
use crate::file_tree::is_markdown;
use crate::highlight::{Lang, highlight};
use crate::i18n::{T, t, tf};
use crate::preview_bridge::{self as pb, BridgeMsg, DeckState, Slide};
use crate::workspace::{
    QueueHold, Queued, Tabs, decode_held, encode_held, held_for, queue_hold, touch_recent,
};
use leptos::ev;
use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use od_contracts::{
    CommentAttachment, CommentRect, CommentStatus, Conversation, ConversationResponse,
    CreateVersionRequest, FailureCategory, FileKind, FilesResponse, MemoryEntry, PreviewComment,
    Project, ProjectFile, ProjectResponse, SessionMode, UpdateCommentRequest, VersionSource,
};
use send_wrapper::SendWrapper;
use serde_json::json;
use std::collections::HashMap;

/// The pane a phone-width Studio shows (one at a time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrowPane {
    Chat,
    Preview,
    Files,
}

impl NarrowPane {
    fn key(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Preview => "preview",
            Self::Files => "files",
        }
    }
}

/// Preview frame widths (spec 1.2 device frames).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    Desktop,
    Tablet,
    Phone,
}

impl Device {
    const ALL: [Self; 3] = [Self::Desktop, Self::Tablet, Self::Phone];

    fn label(self) -> &'static str {
        match self {
            Self::Desktop => t(T::DeviceDesktop),
            Self::Tablet => t(T::DeviceTablet),
            Self::Phone => t(T::DevicePhone),
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Self::Desktop => Glyph::Desktop,
            Self::Tablet => Glyph::Tablet,
            Self::Phone => Glyph::Phone,
        }
    }

    /// The CSS size the page lays out at, (width, height) px: a portrait
    /// device, whatever the window (#552); `None` for Desktop, which takes
    /// the pane, at least [`DESKTOP_WIDTH`] wide ([`frame_dims`]).
    fn size(self) -> Option<(u32, u32)> {
        match self {
            Self::Desktop => None,
            Self::Tablet => Some((820, 1180)),
            Self::Phone => Some((390, 844)),
        }
    }
}

/// The narrowest width Desktop lays a page out at, CSS px: a narrower
/// stage shows it scaled down, so a desktop design keeps its desktop
/// layout beside the chat (#566).
pub(crate) const DESKTOP_WIDTH: u32 = 1280;

/// Zoom levels of the preview, percent.
pub const ZOOM_STEPS: [u32; 7] = [50, 67, 75, 100, 125, 150, 200];

/// The zoom step after `current` (`up`) or before it, clamped.
#[must_use]
pub fn zoom_step(current: u32, up: bool) -> u32 {
    let i = ZOOM_STEPS
        .iter()
        .position(|&z| z >= current)
        .unwrap_or(ZOOM_STEPS.len() - 1);
    let i = if up {
        (i + usize::from(ZOOM_STEPS[i] <= current)).min(ZOOM_STEPS.len() - 1)
    } else {
        i.saturating_sub(1)
    };
    ZOOM_STEPS[i]
}

/// `zoom` lowered to `cap`, the largest zoom a device frame fits at.
fn capped(zoom: u32, cap: Option<u32>) -> u32 {
    cap.map_or(zoom, |c| zoom.min(c))
}

/// The zoom a device frame is drawn at: the chosen one, lowered to the
/// fit `cap` unless zoomed in past it (`past_fit`).
fn shown_zoom(chosen: u32, cap: Option<u32>, past_fit: Option<u32>) -> u32 {
    if past_fit.is_some() {
        chosen
    } else {
        capped(chosen, cap)
    }
}

/// One zoom step from the zoom shown; `None` when it would not change the
/// size the page is drawn at. A step above the fit `cap` goes past it, the
/// stage scrolling as on Desktop (#553); `past_fit` keeps the zoom chosen
/// before. A step down to the fit or under it leaves it; − from the
/// smallest step, above a fit below it, comes back to the fit and to that
/// zoom (QA-024). `cap` is `None` for Desktop on a stage of 1280 px or
/// more, for a deck and for a stage not measured (`past_fit` then stays as
/// it is). Returns the new zoom and `past_fit`.
fn zoom_move(
    chosen: u32,
    cap: Option<u32>,
    past_fit: Option<u32>,
    up: bool,
) -> Option<(u32, Option<u32>)> {
    let shown = shown_zoom(chosen, cap, past_fit);
    let next = zoom_step(shown, up);
    let moves = if up { next > shown } else { next < shown };
    match cap {
        _ if !moves => match (up, past_fit) {
            (false, Some(before)) if cap.is_some_and(|c| c < next) => Some((before, None)),
            _ => None,
        },
        None => Some((next, past_fit)),
        Some(c) => Some((next, (next > c).then(|| past_fit.unwrap_or(chosen)))),
    }
}

/// Whether the frame no longer needs `past_fit`: it fits the stage at the
/// zoom chosen (a larger pane), or it has no fit (Desktop on a stage of
/// 1280 px or more, a deck). `None` while the stage is not `measured` (a
/// pane hidden on a narrow window): nothing changes.
fn leaves_past_fit(device: Device, chosen: u32, cap: Option<u32>, measured: bool) -> Option<bool> {
    match (cap, device.size()) {
        (Some(c), _) => Some(c >= chosen),
        (None, Some(_)) => None,
        (None, None) => measured.then_some(true),
    }
}

/// Slide states a deck restore waits through before it gives up (the
/// user may have moved on).
pub(super) const RESTORE_PATIENCE: u8 = 3;

/// A deck just announced (`count` slides): the state it shows and the
/// slide it is put back on, the one remembered for the file shown unless
/// that is the first or gone. It shows that slide at once, not the
/// frame's 0: the counter, thumbnails, notes and the presenter read
/// `deck.active`.
fn deck_announced(
    last: Option<&(String, u32)>,
    shown: Option<&str>,
    count: u32,
) -> (DeckState, Option<u32>) {
    let keep = match (last, shown) {
        (Some((p, i)), Some(cur)) if p == cur && *i > 0 && *i < count => Some(*i),
        _ => None,
    };
    let state = DeckState {
        active: keep.unwrap_or(0),
        count,
    };
    (state, keep)
}

/// What the slide places of a file mean while its frame reports no deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Loading {
    /// A deck that loads again: the slide it comes back on, its count.
    Deck { active: u32, count: u32 },
    /// No deck: it has no slides.
    Page,
    /// Not loaded since another file showed: nobody knows yet.
    Unknown,
}

/// [`Loading`] of the file `shown`, by what the last load said (`known`)
/// and the slide remembered (`last`). A deck comes back as
/// [`deck_announced`] will say.
fn loading(
    known: Option<&(String, Option<u32>)>,
    last: Option<&(String, u32)>,
    shown: Option<&str>,
) -> Loading {
    match known {
        Some((p, count)) if Some(p.as_str()) == shown => match count {
            Some(count) => Loading::Deck {
                active: deck_announced(last, shown, *count).0.active,
                count: *count,
            },
            None => Loading::Page,
        },
        _ => Loading::Unknown,
    }
}

/// A slide report (`active`) while a restore to `target` waits `left`
/// more reports: the slide the deck shows, and the reports still to wait
/// (`None`: the restore is over, `active` is where the user is). On the
/// way it shows the target, never the slide the frame passes through.
fn restore_step(active: u32, target: u32, left: u8) -> (u32, Option<u8>) {
    if active != target && left > 0 {
        (target, Some(left - 1))
    } else {
        (active, None)
    }
}

/// A slide report from a load whose deck is not announced yet
/// (`early`: reports left to skip) is skipped when the deck will be put
/// back on a slide it remembers (`last`, for the file shown): it is the
/// deck's first paint, slide 0, not where the user is. The Studio's
/// reloads and the presenter's start slide both go by it.
pub(super) fn restore_due(
    early: Option<u8>,
    last: Option<&(String, u32)>,
    shown: Option<&str>,
) -> bool {
    early.is_some_and(|n| n > 0)
        && matches!((last, shown), (Some((p, i)), Some(cur)) if p == cur && *i > 0)
}

/// A window hidden this long shows the design still (`still=1`) until it
/// is shown again (#389). A short look away keeps the live page, with its
/// scroll and what is typed in it.
const STILL_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// `localStorage` key of the files column state of project `id`: the
/// user's choice, kept per project (#566).
fn files_open_key(id: &str) -> String {
    format!("od.studio.files-open.{id}")
}
/// Below this window width the file column starts closed (until the user
/// opens it), so the preview keeps room for its toolbar and tool panels.
const FILES_OPEN_MIN_WIDTH: f64 = 1100.0;
/// A project with this many files or fewer starts with the file column
/// closed: the bar's Files button lists them (#566).
const FEW_FILES: usize = 3;

/// Whether the file column starts open for a project of `count` files
/// the user never opened or closed it in, the window `wide` enough.
fn files_open_by_default(count: usize, wide: bool) -> bool {
    count > FEW_FILES && wide
}

fn wide_window() -> bool {
    web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|w| w.as_f64())
        .is_none_or(|w| w >= FILES_OPEN_MIN_WIDTH)
}

/// A file version shown in place of the live preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewedVersion {
    /// The file it is a version of: shown only while that file is.
    pub path: String,
    pub id: String,
    pub version: u32,
    pub content: String,
}

/// Whether opening `cid` keeps the chat's turns: a message the user sent
/// while no conversation was shown yet (the Studio still reading the
/// list) or in `cid` itself, its run going (`sending`), is that
/// conversation's. Its turn is the one the run streams into; cleared, the
/// history read next showed the stored copy, whose stream the send's own
/// then closed: stuck on "Starting the agent…" (CI, 02/12).
fn keeps_sent_turn(shown: Option<&str>, cid: &str, sending: bool) -> bool {
    sending && shown.is_none_or(|s| s == cid)
}

/// `viewing` if it is a version of `active`: one viewed before another
/// file was picked is not that file's (QA-089).
fn version_of<'a>(
    viewing: Option<&'a ViewedVersion>,
    active: Option<&str>,
) -> Option<&'a ViewedVersion> {
    viewing.filter(|v| Some(v.path.as_str()) == active)
}

/// How far the load of the Studio's project went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    Pending,
    Done,
    /// Failed with this text; a retry may load it.
    Failed(String),
}

/// What the Studio is in, the one place every pane reads it from: the
/// workspace, the pane switch, the chat's load card, the composer and the
/// notice toast all `match` this, none of them decides on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioPhase {
    Loading,
    Ready,
    /// The project could not be loaded (text); Retry may load it.
    Failed(String),
    /// The project does not exist: deleted (another tab, another window)
    /// or a wrong link (STU-12, QA-076/079/080).
    Gone,
}

impl StudioPhase {
    /// The phase of a Studio whose project is `gone` (in [`Shell::gone`])
    /// or else loaded as `load` says. Gone wins: a project deleted after it
    /// loaded is gone, and a retry cannot bring it back.
    #[must_use]
    pub fn of(gone: bool, load: &Load) -> Self {
        if gone {
            return Self::Gone;
        }
        match load {
            Load::Pending => Self::Loading,
            Load::Done => Self::Ready,
            Load::Failed(e) => Self::Failed(e.clone()),
        }
    }

    #[must_use]
    pub fn is_gone(&self) -> bool {
        *self == Self::Gone
    }

    /// No project to work in: no composer, no workspace steps.
    #[must_use]
    pub fn unusable(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::Gone)
    }
}

/// Everything the Studio page shares between its panes.
#[derive(Clone, Copy)]
pub struct StudioCtx {
    /// App context, kept here because async tasks run without an owner.
    pub shell: Shell,
    /// The studio's async work: it stops once the studio is left.
    pub tasks: Tasks,
    pub project_id: StoredValue<String>,
    pub project: RwSignal<Option<Project>>,
    pub conversation_id: RwSignal<Option<String>>,
    pub conversations: RwSignal<Vec<Conversation>>,
    pub items: RwSignal<Vec<ChatItem>>,
    /// The run currently streaming, if any (`Some("")` while starting).
    pub live_run: RwSignal<Option<String>>,
    /// The composer's text (next steps and starter prompts fill it).
    pub draft: RwSignal<String>,
    /// Messages typed while a run was going, sent one by one after it.
    pub queue: RwSignal<Vec<Queued>>,
    /// The queue waits for the user (Send or Discard), and why: the run
    /// before it was stopped or cut off (UI-003, UI-008).
    pub queue_held: RwSignal<Option<QueueHold>>,
    /// Where the held queue is stored: the key of the conversation it was
    /// typed in, fixed when it is held, so it stays that conversation's
    /// whichever one is open.
    held_owner: StoredValue<Option<String>>,
    /// The assistant turn the queue last sent on its own once a run ended:
    /// the chat goes to it only if the reader is at the end already.
    pub dequeued: StoredValue<Option<String>>,
    pub files: RwSignal<Vec<ProjectFile>>,
    /// Open file tabs; the active tab is the previewed file.
    pub tabs: RwSignal<Tabs>,
    /// `tabs.active`, read through [`Self::active`].
    active: Memo<Option<String>>,
    /// Terminal tabs, after the file tabs.
    pub terms: RwSignal<Vec<TermTab>>,
    /// The terminal shown instead of the preview, if any.
    pub active_term: RwSignal<Option<String>>,
    /// Recently opened files, newest first (quick switcher).
    pub recent: RwSignal<Vec<String>>,
    /// Bumped to reload the preview iframe.
    pub preview_rev: RwSignal<u32>,
    /// The desktop shell stopped the design's preview: it kept opening
    /// dialogs and hung the window (QA-067). No frame until Run again.
    pub preview_stopped: RwSignal<bool>,
    pub notice: RwSignal<Option<String>>,
    /// The project's event stream dropped and is reconnecting.
    pub link_down: RwSignal<bool>,
    /// How the load of the project went; read [`Self::phase`] instead.
    pub load: RwSignal<Load>,
    /// What the Studio is in, from [`Self::load`] and [`Shell::gone`].
    pub phase: Memo<StudioPhase>,
    pub comments: RwSignal<Vec<PreviewComment>>,
    /// Load failure and unread comments of the Comments tab.
    pub comment_feed: RwSignal<Feed>,
    /// The latest comment load and the local comment changes on their
    /// way: an answer read before or across a change is dropped.
    pub(super) comments_sync: StoredValue<crate::comment_board::CommentSync>,
    pub comment_mode: RwSignal<bool>,
    /// Comments being written, by file: the element picked in comment
    /// mode, the note and images typed. Another file shown keeps them.
    pub comment_drafts: RwSignal<super::preview_comments::CommentDrafts>,
    /// This page's draft session: sent with the images uploaded for
    /// drafts, released when the page goes (`drafts`).
    pub draft_session: StoredValue<String>,
    /// Files and folders (`dir/`) whose rename or move is on its way: the
    /// watcher may list them gone before the answer says where they went,
    /// and their drafts and tabs must not go with that.
    pub moving: StoredValue<Vec<String>>,
    /// The file shown renamed (from, to): the next switch of the shown file
    /// is that rename, not another file, so its tool state stays.
    pub renamed: StoredValue<Option<(String, String)>>,
    /// Where each shown comment's element is now (`od:located`), so pins
    /// follow scroll and reflow; missing ids fall back to the stored box.
    pub pin_rects: RwSignal<HashMap<String, CommentRect>>,
    /// Anchor state of each located comment (Comments tab).
    pub anchors: RwSignal<HashMap<String, AnchorState>>,
    /// Bumped on every `od:ready`: the new document needs `od:locate`.
    pub frame_ready: RwSignal<u32>,
    /// Set once the previewed file turns out to be a deck.
    pub deck: RwSignal<Option<DeckState>>,
    /// What the last load of a file said it is: its path, and its slide
    /// count if it is a deck. `deck` is `None` from the start of each load
    /// until the frame reports; this says meanwhile what is loading.
    deck_known: RwSignal<Option<(String, Option<u32>)>>,
    /// What the exporters accept for the previewed page (`od:export-fit`);
    /// `None` until its bridge says.
    pub export_fit: RwSignal<Option<pb::ExportFit>>,
    /// Web fonts the preview blocked on the page shown (QA-110).
    pub fonts_blocked: RwSignal<Vec<String>>,
    pub notes: RwSignal<Vec<String>>,
    /// The shown deck's source as a slide move goes over it: its tag and
    /// slide count, read once per load. `None` while unread: no move.
    pub slide_source: RwSignal<Option<super::deck::SlideSource>>,
    /// A slide move on its way: no second one meanwhile.
    pub slide_moving: RwSignal<bool>,
    /// The thumbnail a slide moved from its menu gives the focus back to
    /// once the rail is built again (file, place, until when in ms): the
    /// reload the move sets off takes the focused one away.
    pub thumb_focus: StoredValue<Option<(String, u32, f64)>>,
    pub show_notes: RwSignal<bool>,
    pub presenting: RwSignal<bool>,
    pub switcher_open: RwSignal<bool>,
    /// Find in project (Cmd/Ctrl+Shift+F): its panel and query.
    pub find: super::find_panel::Find,
    /// Under 480 px: the one pane shown. Opening a file shows the preview.
    pub pane: RwSignal<NarrowPane>,
    pub history_open: RwSignal<bool>,
    /// Two versions of the page shown, compared (#526).
    pub comparing: RwSignal<Option<super::compare::Comparing>>,
    /// The Export menu is open (its button, or the Export chip in the chat).
    pub export_open: RwSignal<bool>,
    /// Under 480 px: the preview's edit and zoom tools show, on a row of
    /// their own, instead of folded behind "More actions".
    pub preview_tools_open: RwSignal<bool>,
    /// Read through [`Self::viewed`]: it may be another file's.
    viewing: RwSignal<Option<ViewedVersion>>,
    /// Edit mode, draw, tweaks, palette, lint (spec 1.2).
    pub tools: Tools,
    /// Mode of the open conversation, sent with each run.
    pub session_mode: RwSignal<SessionMode>,
    /// The project's Design Jury switch.
    pub jury: RwSignal<bool>,
    pub memory: RwSignal<Vec<MemoryEntry>>,
    pub side: SideChat,
    /// The file tree on the right; remembered in `localStorage`.
    pub files_open: RwSignal<bool>,
    /// The file column's state is the user's choice or was set from the
    /// first list of files ([`StudioCtx::decide_files`]).
    pub files_decided: StoredValue<bool>,
    /// Source of the active file instead of its rendering.
    pub show_code: RwSignal<bool>,
    /// Preview zoom, percent (one of [`ZOOM_STEPS`]).
    pub zoom: RwSignal<u32>,
    /// The largest zoom the device frame fits the preview at (`None` for
    /// Desktop, which follows the pane).
    zoom_cap: RwSignal<Option<u32>>,
    /// The scale the page is drawn at (zoom, fit or a deck's slide fit):
    /// a box laid over the page in its frame is scaled back by it, so its
    /// text keeps its size (#566 review).
    pub frame_scale: RwSignal<f64>,
    /// The width the preview's device lays a page out at, CSS px; `None`
    /// for Desktop (the pane, at least [`DESKTOP_WIDTH`]). The compare
    /// dialogs lay their frames out at it too (#599).
    pub device_width: RwSignal<Option<u32>>,
    /// Zoomed in past the fit ([`zoom_move`]), from this zoom: the cap
    /// does not apply.
    past_fit: RwSignal<Option<u32>>,
    /// Composer context, uploads and the chat pane's size (track B3-chat).
    pub chat: super::composer::ChatState,
    /// Last slide shown per deck file, restored when the deck reloads.
    last_slide: StoredValue<Option<(String, u32)>>,
    /// A restore in flight: (file, slide, states left to wait for).
    restoring: StoredValue<Option<(String, u32, u8)>>,
    /// Slide reports still to skip before the main frame's current load
    /// sends `od:deck-ready` (`None` once it did). A deck that speaks the
    /// protocol itself posts its slide (0) as its script runs, before the
    /// bridge announces it: that report must not become the slide to come
    /// back to. Bounded: a deck never announced still shows its slide.
    unannounced: StoredValue<Option<u8>>,
    /// Number of the latest file list request; older answers are dropped.
    files_seq: StoredValue<u32>,
    run_stream: StoredValue<Option<SendWrapper<Sse>>>,
    project_stream: StoredValue<Option<SendWrapper<Sse>>>,
}

pub(super) fn is_previewable(f: &ProjectFile) -> bool {
    !f.path.starts_with('.') && !f.path.contains("/.")
}

pub fn is_html_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

/// The file to preview first: the project's entry file, else `index.html`,
/// else the first HTML file.
pub(super) fn pick_entry(project: Option<&Project>, files: &[ProjectFile]) -> Option<String> {
    let entry = project
        .and_then(|p| p.metadata.as_ref())
        .and_then(|m| m.entry_file.clone());
    let has = |p: &str| files.iter().any(|f| f.path == p);
    entry
        .filter(|e| has(e))
        .or_else(|| has("index.html").then(|| "index.html".to_owned()))
        .or_else(|| {
            files
                .iter()
                .find(|f| f.kind == FileKind::Html && is_previewable(f))
                .map(|f| f.path.clone())
        })
}

impl StudioCtx {
    /// Whether something goes with the next message besides its text:
    /// attached comments, a drawing or uploaded files. Then Send works
    /// with an empty composer.
    pub fn has_attached(self) -> bool {
        self.tools.attachments.with(|a| !a.is_empty())
            || self
                .comments
                .with(|c| c.iter().any(|c| c.status == CommentStatus::Attached))
    }

    pub fn base(self) -> String {
        format!("/api/projects/{}", api::seg(&self.project_id.get_value()))
    }

    pub(super) fn conversation_base(self, cid: &str) -> String {
        format!("{}/conversations/{}", self.base(), api::seg(cid))
    }

    /// The previewed file (tracked).
    /// The file shown. Tracks only which file it is: `tabs` changes for
    /// other reasons too (every files refresh, an upload, the watcher),
    /// and a view that read it directly was built again each time, with
    /// the state of the components in it (a comment being typed).
    pub fn active(self) -> Option<String> {
        self.active.get()
    }

    /// The version on view, if it is a version of the file shown. Every
    /// way to another file (a click, Ctrl+Tab, Cmd+1…9, Cmd+W, a tab
    /// closed, the Files panel) leaves the other file's version unshown,
    /// with no Restore against the wrong file (QA-089). Tracks both.
    pub fn viewed(self) -> Option<ViewedVersion> {
        let active = self.active();
        self.viewing
            .with(|v| version_of(v.as_ref(), active.as_deref()).cloned())
    }

    /// Whether a version of the file shown is on view ([`Self::viewed`]).
    pub fn is_viewing(self) -> bool {
        let active = self.active();
        self.viewing
            .with(|v| version_of(v.as_ref(), active.as_deref()).is_some())
    }

    /// Shows `v` in place of the live preview.
    pub fn view(self, v: ViewedVersion) {
        self.viewing.set(Some(v));
    }

    /// The deck shown as `path` comes back on slide `i` after its next
    /// reload (the way a live reload keeps the slide).
    pub fn keep_slide(self, path: &str, i: u32) {
        self.last_slide.set_value(Some((path.to_owned(), i)));
    }

    /// Back to the live file.
    pub fn back_to_live(self) {
        self.viewing.set(None);
    }

    pub fn active_untracked(self) -> Option<String> {
        self.tabs.with_untracked(|t| t.active.clone())
    }

    /// The slide the user is on, tracked. While a live reload puts the
    /// deck back where it was, that slide, not the slide 0 the deck goes
    /// through on the way: what hangs on the slide (a comment draft being
    /// typed in) must not be torn down and built again by a reload.
    /// The same from the moment the reload starts, before the frame says
    /// it is a deck: the pins of every slide showed over this one then.
    pub fn shown_slide(self) -> Option<u32> {
        let slide = self.deck_shown().map(|d| d.active);
        let path = self.active_untracked();
        self.restoring
            .with_value(|r| match (r, &path) {
                (Some((p, target, _)), Some(cur)) if p == cur => Some(*target),
                _ => None,
            })
            .or(slide)
    }

    /// The deck shown, also while it loads again ([`Loading::Deck`]).
    pub(super) fn deck_shown(self) -> Option<DeckState> {
        self.deck.get().or_else(|| match self.loading() {
            Loading::Deck { active, count } => Some(DeckState { active, count }),
            Loading::Page | Loading::Unknown => None,
        })
    }

    /// Whether nobody knows yet if the file shown is a deck, and on which
    /// slide it opens: what is on a slide waits for that. Tracked.
    pub(super) fn slide_unknown(self) -> bool {
        self.deck.with(Option::is_none) && self.loading() == Loading::Unknown
    }

    fn loading(self) -> Loading {
        let shown = self.active();
        self.deck_known.with(|k| {
            self.last_slide
                .with_value(|l| loading(k.as_ref(), l.as_ref(), shown.as_deref()))
        })
    }

    /// The frame reports the deck `state`.
    fn set_deck(self, state: DeckState) {
        let known = self.active_untracked().map(|p| (p, Some(state.count)));
        if self.deck_known.with_untracked(|k| *k != known) {
            self.deck_known.set(known);
        }
        self.deck.set(Some(state));
    }

    /// [`Self::shown_slide`], untracked: the slide an edit is made on.
    pub fn shown_slide_untracked(self) -> Option<u32> {
        untrack(|| self.shown_slide())
    }

    /// Opens `path` in a tab (or switches to its tab).
    /// Opens `path` in a tab and, on a phone-width window, shows the preview.
    pub fn open_file(self, path: &str) {
        self.show_tab(path);
        if self.pane.get_untracked() != NarrowPane::Preview {
            self.pane.set(NarrowPane::Preview);
        }
    }

    /// Opens `path` in a tab without leaving the pane shown (the entry file
    /// opened on load must not pull a phone away from the chat).
    pub(crate) fn show_tab(self, path: &str) {
        self.active_term.set(None);
        self.tabs.update(|t| t.open(path));
        self.recent.update(|r| touch_recent(r, path));
        self.viewing.set(None);
    }

    /// Files and folders renamed or moved in the app (`moves`, in order):
    /// what the Studio keeps by path follows them at once, in one go: the
    /// comment drafts and their images, the edit panel's changes not applied
    /// (QA-097), the tabs (renamed in place, the shown one still shown,
    /// with its tool state), the recent files, the slide to come back to,
    /// a text edit not written, the files attached to the next message,
    /// and the pins and images of the comments sent (the server moved
    /// those too, QA-099).
    pub(super) fn follow_moves(self, moves: &[super::drafts::Move]) {
        if moves.is_empty() {
            return;
        }
        let to = |p: &str| super::drafts::moved(moves, p);
        if let Some(active) = self.active_untracked()
            && let Some(next) = to(&active)
        {
            self.renamed.set_value(Some((active, next)));
        }
        if self.comment_drafts.with_untracked(|d| {
            d.iter()
                .any(|(f, d)| to(f).is_some() || d.images.iter().any(|p| to(p).is_some()))
        }) {
            let mut left = Vec::new();
            self.comment_drafts
                .update(|d| left = super::preview_comments::rename_drafts(d, moves));
            let images: Vec<String> = left.into_iter().flat_map(|d| d.images).collect();
            self.drop_draft_images(&images);
        }
        if self
            .tools
            .attachments
            .with_untracked(|a| a.iter().any(|p| to(p).is_some()))
        {
            self.tools.attachments.update(|a| {
                for p in a.iter_mut() {
                    if let Some(next) = to(p) {
                        *p = next;
                    }
                }
            });
        }
        self.tools.manual.rename(to);
        if self
            .tabs
            .with_untracked(|t| t.open.iter().any(|p| to(p).is_some()))
        {
            self.tabs.update(|t| t.rename(to));
        }
        if self
            .recent
            .with_untracked(|r| r.iter().any(|p| to(p).is_some()))
        {
            self.recent.update(|r| {
                for p in r.iter_mut() {
                    if let Some(next) = to(p) {
                        *p = next;
                    }
                }
            });
        }
        self.last_slide.update_value(|l| {
            if let Some((p, _)) = l
                && let Some(next) = to(p)
            {
                *p = next;
            }
        });
        if let Some((p, count)) = self.deck_known.get_untracked()
            && let Some(next) = to(&p)
        {
            self.deck_known.set(Some((next, count)));
        }
        // A text edit not written (QA-087): tied to its file by path too.
        let tools = self.tools;
        if tools
            .failed_text
            .with_untracked(|f| f.iter().any(|f| to(&f.file).is_some()))
        {
            tools.failed_text.update(|f| {
                for f in f.iter_mut() {
                    if let Some(next) = to(&f.file) {
                        f.file = next;
                    }
                }
            });
        }
        tools.typing_moved(to);
        if self.comments.with_untracked(|c| {
            c.iter().any(|c| {
                to(&c.file_path).is_some() || c.attachments.iter().any(|a| to(&a.path).is_some())
            })
        }) {
            self.comments_changed(|c| {
                for c in c.iter_mut() {
                    if let Some(next) = to(&c.file_path) {
                        c.file_path = next;
                    }
                    for a in &mut c.attachments {
                        if let Some(next) = to(&a.path) {
                            a.path = next;
                        }
                    }
                }
            });
        }
    }

    /// Files and folders (`dir/`) deleted in the app (`gone`): what the
    /// Studio keeps by path lets them go at once, as the server did: the
    /// comments sent on them (QA-100) and the images among them, from the
    /// comments sent and from the drafts, and the files attached to the
    /// next message. Drafts on a deleted file go with the next file list
    /// ([`super::preview_comments::forget_gone_drafts`]), which says so.
    pub(super) fn follow_deletes(self, gone: &[String]) {
        if gone.is_empty() {
            return;
        }
        // The path itself, or one under a folder deleted.
        let at = |p: &str| super::drafts::is_moving(gone, p);
        let mut comments = self.comments.get_untracked();
        if super::preview_comments::drop_deleted_comments(&mut comments, at) {
            self.comments_changed(|c| *c = comments);
        }
        let mut drafts = self.comment_drafts.get_untracked();
        if super::preview_comments::drop_deleted_images(&mut drafts, at) {
            self.comment_drafts.set(drafts);
        }
        if self
            .tools
            .attachments
            .with_untracked(|a| a.iter().any(|p| at(p)))
        {
            self.tools.attachments.update(|a| a.retain(|p| !at(p)));
        }
    }

    /// This page goes (`unloading`: reloaded or closed; else the Studio
    /// left in the app): the images of its drafts go, once the comments
    /// being sent are saved. As the page unloads, one still being sent
    /// keeps them: the server's sweep takes what it leaves.
    fn release_drafts(self, unloading: bool) {
        let (Some(session), Some(base)) = (
            self.draft_session.try_get_value(),
            self.project_id
                .try_with_value(|id| format!("/api/projects/{}", api::seg(id))),
        ) else {
            return;
        };
        let sends = self.shell.draft_sends;
        if unloading {
            if !sends.with_value(|s| s.busy(&session)) {
                super::drafts::release_unloading(&base, &session);
            }
        } else if sends
            .try_update_value(|s| s.leave(&session))
            .unwrap_or(true)
        {
            super::drafts::release(&base, &session);
        }
    }

    pub fn refresh_files(self) {
        let seq = self.files_seq.get_value().wrapping_add(1);
        self.files_seq.set_value(seq);
        self.tasks.spawn(async move {
            let Ok(res) = api::get::<FilesResponse>(&format!("{}/files", self.base())).await else {
                return;
            };
            // A slower, older answer must not undo a newer one (an upload
            // and the watcher's event both refresh).
            if self.files_seq.try_get_value() != Some(seq) {
                return;
            }
            let mut files: Vec<ProjectFile> =
                res.files.into_iter().filter(is_previewable).collect();
            files.sort_by(|a, b| a.path.cmp(&b.path));
            // A file being renamed keeps its tab: the rename moves it. A tab
            // that is no file (a live artifact's, before decision #15) goes.
            let moving = self.moving.get_value();
            self.tabs.update(|t| {
                t.retain_existing(|p| {
                    files.iter().any(|f| f.path == p) || super::drafts::is_moving(&moving, p)
                })
            });
            if self.active_untracked().is_none() {
                let entry = self
                    .project
                    .with_untracked(|p| pick_entry(p.as_ref(), &files));
                if let Some(entry) = entry {
                    self.show_tab(&entry);
                }
            }
            let count = files.len();
            self.files.set(files);
            self.decide_files(count);
        });
    }

    pub fn toggle_files(self) {
        // A dialog of the files panel would close with it, its text lost.
        if super::lib_ui::modal_open() {
            return;
        }
        let next = !self.files_open.get_untracked();
        self.files_decided.set_value(true);
        self.files_open.set(next);
        super::store_flag(&files_open_key(&self.project_id.get_value()), next);
    }

    /// The first list of files read: the file column opens for a project
    /// of many files, unless the user chose before. Only once: a file the
    /// agent writes later never moves the layout under the user (#566).
    fn decide_files(self, count: usize) {
        if self.files_decided.get_value() {
            return;
        }
        self.files_decided.set_value(true);
        self.files_open
            .set(files_open_by_default(count, wide_window()));
    }

    /// One zoom step from the size shown, when it changes that size.
    pub fn zoom_by(self, up: bool) {
        let (zoom, cap) = (self.zoom.get_untracked(), self.zoom_cap.get_untracked());
        if let Some((z, past)) = zoom_move(zoom, cap, self.past_fit.get_untracked(), up) {
            self.zoom.set(z);
            self.past_fit.set(past);
        }
    }

    fn can_zoom(self, up: bool) -> bool {
        zoom_move(
            self.zoom.get(),
            self.zoom_cap.get(),
            self.past_fit.get(),
            up,
        )
        .is_some()
    }

    pub fn reset_zoom(self) {
        self.zoom.set(100);
        self.past_fit.set(None);
    }

    /// Shows the row of a keep turn (#602) the daemon added to its chat:
    /// once, at the end, while that chat is the one shown (another opened
    /// meanwhile reads it with its messages).
    pub fn show_keep_row(self, message: &od_contracts::Message) {
        if self.conversation_id.get_untracked().as_deref() != Some(message.conversation_id.as_str())
        {
            return;
        }
        self.items.update(|items| {
            if !items.iter().any(|i| i.id == message.id) {
                items.push(ChatItem::assistant(
                    message.id.clone(),
                    RwSignal::new(AssistantTurn::from_stored(message)),
                ));
            }
        });
    }

    /// Reloads the preview frame. In the desktop app the page's dialogs
    /// show again, though the user blocked them before (QA-068). Not while
    /// a text is being typed in the page, or between the clicks of a double
    /// one: the reload comes once that ended (#666).
    pub fn reload_preview(self) {
        if self.holds_reload() {
            return;
        }
        self.preview_rev.update(|r| *r = r.wrapping_add(1));
        super::desktop::reset_dialog_gate();
    }

    /// Runs the preview the shell stopped (QA-067). The caller drops the
    /// mark from the address ([`PreviewStopped`]), so a reload runs it too.
    pub fn run_preview_again(self) {
        self.preview_stopped.set(false);
        self.reload_preview();
    }

    fn on_file_changed(self, changed: FileChanged) {
        self.refresh_files();
        let shown = self.active_untracked();
        if shown.as_deref() == Some(changed.path.as_str()) || shown.is_none() {
            self.reload_preview();
        }
        // A page written outside the daemon's writes (an agent's own Write,
        // an editor) may have moved the slides its comments are on: the
        // daemon lists each where its slide is now, so the pins follow
        // before the turn ends.
        if self
            .comments
            .with_untracked(|c| super::preview_comments::on_slides_of(c, &changed.path))
        {
            self.reload_comments();
        }
    }

    /// The agent the next run uses, and whether it can be steered.
    fn agent_supports_steer(shell: Shell) -> bool {
        let Some(id) = shell.agent_id() else {
            return false;
        };
        shell.agents.with_untracked(|a| match a {
            Some(Ok(list)) => list.iter().any(|a| a.id == id && a.supports_steer),
            _ => false,
        })
    }

    pub fn can_steer(self, shell: Shell) -> bool {
        self.live_run
            .with(|r| r.as_ref().is_some_and(|r| !r.is_empty()))
            && Self::agent_supports_steer(shell)
    }

    /// Sends a user turn, or queues it while a run is going.
    pub fn send(self, text: String, shell: Shell) {
        // The user's own Send takes the attached comments now: picking is
        // over until comment mode is turned on again. Queued (a run going),
        // they wait and the mode stays; the queue sending on its own later
        // never turns it off, so a comment being typed then stays open.
        let goes_now = !text.trim().is_empty() && self.live_run.get_untracked().is_none();
        let takes_comments = self
            .comments
            .with_untracked(|c| c.iter().any(|c| c.status == CommentStatus::Attached));
        if goes_now && takes_comments && self.comment_mode.get_untracked() {
            self.set_comment_mode(false);
        }
        self.send_at(text, shell, js_sys::Date::now() as i64, false, None, None);
    }

    /// Sends a prepared turn, one a button wrote (Save as skill, Finalize,
    /// Continue, a lint report, a media retry, a form's answers): the
    /// agent gets `text`, the chat shows `shown` (else `text`). It is not
    /// the user's draft, so it takes none of the composer's files,
    /// attached comments or @ chips, and the store keeps `text` for a Retry
    /// after a reload. While a run goes, one without `shown` waits in the
    /// queue (still prepared); one with `shown` is not sent, as the queue
    /// shows only the text it sends.
    pub fn send_prepared(self, text: String, shown: Option<String>, shell: Shell) {
        if self.live_run.get_untracked().is_some() && shown.is_some() {
            return;
        }
        let shown = shown.unwrap_or_else(|| text.trim().to_owned());
        self.send_at(
            text,
            shell,
            js_sys::Date::now() as i64,
            false,
            None,
            Some(shown),
        );
    }

    /// [`Self::send`] for a turn the user sent at `sent_at` (epoch ms):
    /// a queued message keeps its own time for Recent projects, and
    /// `from_queue` marks it as not sent by the reader just now. `clear`, a
    /// patch of the project, goes to the server first, in the same work as
    /// the run (the brief from Home: see [`Self::load`]). `shown`: a
    /// prepared turn and what the chat shows for it ([`Self::send_prepared`]).
    fn send_at(
        self,
        text: String,
        shell: Shell,
        sent_at: i64,
        from_queue: bool,
        clear: Option<serde_json::Value>,
        shown: Option<String>,
    ) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        // The stored draft of this conversation goes once the message is out:
        // a queued one is not (the queue lives only in memory, so a reload
        // brings it back to the composer).
        if self.live_run.get_untracked().is_some() {
            if self.queue.with_untracked(Vec::is_empty) {
                // A new queue: whatever held the last one is over.
                self.queue_held.set(None);
            }
            self.queue.update(|q| {
                q.push(Queued {
                    id: api::random_id(),
                    text,
                    sent_at,
                    prepared: shown.is_some(),
                });
            });
            return;
        }
        let draft_key = self.draft_key();
        let user_id = api::random_id();
        let assistant_id = api::random_id();
        let turn = RwSignal::new(AssistantTurn::new());
        // A prepared turn ([`Self::send_prepared`]) is not the user's draft: it
        // takes none of the composer's files, attached comments or @ chips,
        // and leaves them all where they are for the user's own message.
        let bare = shown.is_some();
        let files = if bare {
            Vec::new()
        } else {
            self.tools.attachments.get_untracked()
        };
        self.items.update(|items| {
            let bubble = shown.clone().unwrap_or_else(|| text.clone());
            items.push(
                ChatItem::user(user_id.clone(), bubble)
                    .with_attachments(files.clone())
                    .with_sent(shown.is_some().then(|| text.clone())),
            );
            items.push(ChatItem::assistant(assistant_id.clone(), turn));
        });
        if from_queue {
            self.dequeued.set_value(Some(assistant_id.clone()));
        }
        let Some(agent_id) = shell.agent_id() else {
            fail(turn, t(T::NoAgentSelected).to_owned());
            return;
        };
        let project = self.project.get_untracked();
        let selection = shell.config.with_untracked(|c| {
            c.as_ref()
                .map(|c| crate::models::selection(c, &agent_id))
                .unwrap_or_default()
        });
        // Mentioned skills, plugin and MCP servers still in the text.
        let staged = if bare {
            Vec::new()
        } else {
            self.chat.context.get_untracked()
        };
        let extras = crate::mention::extras(&staged, &text);
        let attached: Vec<PreviewComment> = if bare {
            Vec::new()
        } else {
            self.comments.with_untracked(|c| {
                c.iter()
                    .filter(|c| c.status == CommentStatus::Attached)
                    .cloned()
                    .collect()
            })
        };
        let req = ChatRequest {
            agent_id,
            message: extras.message,
            shown_message: shown.clone(),
            project_id: self.project_id.get_value(),
            conversation_id: self.conversation_id.get_untracked(),
            user_message_id: Some(user_id),
            assistant_message_id: Some(assistant_id),
            client_request_id: Some(api::random_id()),
            skill_id: project.as_ref().and_then(|p| p.skill_id.clone()),
            design_system_id: project.as_ref().and_then(|p| p.design_system_id.clone()),
            comment_attachments: attached
                .iter()
                .zip(1u32..)
                .map(|(c, i)| CommentAttachment::from_comment(c, i))
                .collect(),
            model: selection.model,
            reasoning: selection.reasoning,
            skill_ids: extras.skill_ids,
            plugin_id: extras.plugin_id,
            plugin_inputs: extras.plugin_inputs,
            locale: Some(shell.locale.get_untracked().tag().to_owned()),
            session_mode: Some(self.session_mode.get_untracked()),
            attachments: {
                // Images on the attached comments go along too.
                let mut files = files.clone();
                for path in attached_images(&attached) {
                    if !files.contains(&path) {
                        files.push(path);
                    }
                }
                files
            },
            sent_at: Some(sent_at),
        };
        self.tools.deliverable.set(None);
        self.live_run.set(Some(String::new()));
        let req_attachments = req.attachments.clone();
        // The run and its stored draft's clearing go through even if the
        // studio is left meanwhile: back on it, the composer must not offer
        // the sent message again.
        let sent = text.clone();
        let base = self.base();
        let project_id = self.project_id.get_value();
        let work = async move {
            if let Some(patch) = clear {
                let _ = api::patch::<_, ProjectResponse>(&base, &patch).await;
            }
            let res = api::post::<_, CreateRunResponse>("/api/runs", &req).await;
            if let (Ok(_), Some(k)) = (&res, &draft_key) {
                super::composer::clear_draft_if(k, &sent);
            }
            // Refused: the project was deleted from another tab (QA-076).
            // Not a call on the project's path, so it is named here.
            let gone = matches!(&res, Err(e) if e.project_missing());
            if let Err(e) = &res {
                api::note_project(&project_id, e);
            }
            (res, gone)
        };
        self.tasks.spawn_then(work, move |(res, gone)| {
            match res {
                // Not the agent's fault, nor the link's: the Studio says
                // the project is gone, and the turn only that it failed.
                Err(_) if gone => {
                    turn.update(|t| t.state = TurnState::Failed);
                    self.live_run.set(None);
                }
                Ok(res) => {
                    self.tools.attachments.update(|a| {
                        a.retain(|p| !req_attachments.contains(p));
                    });
                    self.chat
                        .context
                        .update(|c| c.retain(|x| !staged.contains(x)));
                    self.conversation_id.set(Some(res.conversation_id));
                    turn.update(|t| {
                        t.run_id = Some(res.run_id.clone());
                        t.skills.clone_from(&res.skills);
                    });
                    self.attach(res.run_id, turn, Some(shown.unwrap_or(text)));
                    // The daemon moves them to applying, then resolved or
                    // back to attached when the run ends; mirror it here.
                    if !attached.is_empty() {
                        self.comments_changed(|list| {
                            for c in list
                                .iter_mut()
                                .filter(|c| attached.iter().any(|a| a.id == c.id))
                            {
                                c.status = CommentStatus::Applying;
                            }
                        });
                    }
                }
                Err(e) if e.status == 0 => {
                    // Contour is unreachable: one line in the user's words,
                    // Retry only, and the queue waits (UI-008).
                    turn.update(|t| {
                        t.state = TurnState::Failed;
                        t.failure = Some(FailureCategory::DaemonRestart);
                    });
                    self.live_run.set(None);
                    self.hold_queue(QueueHold::LinkLost);
                }
                Err(e) => {
                    fail(turn, api::failure(T::MessageFailed, &e));
                    self.live_run.set(None);
                    // A held queue waits for the user's Send, whatever
                    // happened to a message sent past it (UI-003).
                    if self.queue_held.get_untracked().is_none() {
                        self.send_next(shell, false);
                    }
                }
            }
        });
    }

    /// `localStorage` key of the open conversation's composer draft.
    fn draft_key(self) -> Option<String> {
        self.conversation_id
            .get_untracked()
            .map(|c| super::composer::draft_key(&self.project_id.get_value(), &c))
    }

    /// Takes a queued message off the queue once it is steered or deleted:
    /// its stored draft goes too, as after a send (QA-019).
    pub fn drop_queued(self, id: &str) {
        let text = self.queue.try_update(|q| {
            let i = q.iter().position(|x| x.id == id)?;
            Some(q.remove(i).text)
        });
        if let (Some(Some(text)), Some(key)) = (text, self.draft_key()) {
            super::composer::clear_draft_if(&key, &text);
        }
    }

    /// `localStorage` key of the open conversation's held queue.
    fn held_queue_key(self) -> Option<String> {
        self.conversation_id
            .get_untracked()
            .map(|c| super::composer::held_queue_key(&self.project_id.get_value(), &c))
    }

    /// Stores the held queue whenever it or its hold changes, so a reload
    /// or quitting does not lose what the user typed; gone once it is sent
    /// or discarded.
    fn keep_held_queue(self) {
        Effect::new(move |_| {
            let why = self.queue_held.get();
            let stored = self.queue.with(|q| encode_held(why, q));
            if let Some(key) = self.held_owner.get_value() {
                super::composer::save_draft(&key, &stored);
                if stored.is_empty() {
                    // Sent or discarded: gone for good.
                    self.held_owner.set_value(None);
                }
            }
        });
    }

    /// Opening another conversation leaves the held queue where it was
    /// typed: stored under its own conversation, out of this one's view.
    fn leave_held_queue(self, opening: &str) {
        let key = super::composer::held_queue_key(&self.project_id.get_value(), opening);
        if self.queue_held.get_untracked().is_none()
            || self.held_owner.get_value().as_deref() == Some(key.as_str())
        {
            return;
        }
        // Detached first, so clearing it here does not clear what is stored.
        self.held_owner.set_value(None);
        self.queue.set(Vec::new());
        self.queue_held.set(None);
    }

    /// Brings back the held queue of the conversation just opened.
    fn restore_held_queue(self) {
        if self.queue.with_untracked(|q| !q.is_empty()) {
            return;
        }
        let held = self
            .held_queue_key()
            .and_then(|k| super::composer::load_draft(&k))
            .and_then(|s| decode_held(&s));
        if let Some((why, items)) = held {
            self.held_owner.set_value(self.held_queue_key());
            self.queue.set(items);
            self.queue_held.set(Some(why));
        }
    }

    /// Keeps the queue for the user to send or discard (UI-003).
    fn hold_queue(self, why: QueueHold) {
        if self.queue.with_untracked(|q| !q.is_empty()) {
            let held = self.queue_held.get_untracked();
            if held.is_none() {
                // Typed in the open conversation (it cannot change while
                // a run goes), so it is that conversation's.
                self.held_owner.set_value(self.held_queue_key());
            }
            self.queue_held.set(Some(held_for(held, why)));
        }
    }

    /// `cid` was deleted: its held queue goes with it, from the screen if
    /// it shows there and from `localStorage`.
    pub fn forget_held_queue(self, cid: &str) {
        let key = super::composer::held_queue_key(&self.project_id.get_value(), cid);
        if self.held_owner.get_value().as_deref() == Some(key.as_str()) {
            // Detached first, so clearing it does not store it again.
            self.held_owner.set_value(None);
            self.queue.set(Vec::new());
            self.queue_held.set(None);
        }
        super::composer::save_draft(&key, "");
    }

    /// Send on a held queue: its first message goes now (or after the
    /// run going), the rest one by one after it.
    pub fn release_queue(self, shell: Shell) {
        self.queue_held.set(None);
        if self.live_run.get_untracked().is_none() {
            self.send_next(shell, false);
        }
    }

    /// Discard on a held queue: every waiting message goes, with its
    /// stored draft.
    pub fn discard_queue(self) {
        let ids: Vec<String> = self
            .queue
            .with_untracked(|q| q.iter().map(|x| x.id.clone()).collect());
        for id in ids {
            self.drop_queued(&id);
        }
        self.queue_held.set(None);
    }

    /// Sends the first queued message, if any; `auto` when the queue sends
    /// it on its own after a run (the chat then stays where the reader is).
    fn send_next(self, shell: Shell, auto: bool) {
        let next = self
            .queue
            .try_update(|q| (!q.is_empty()).then(|| q.remove(0)));
        if let Some(Some(next)) = next {
            // A prepared turn stays one: the draft typed meanwhile is not its.
            let shown = next.prepared.then(|| next.text.clone());
            self.send_at(next.text, shell, next.sent_at, auto, None, shown);
        }
    }

    /// Pushes a queued message into the running turn (Claude only).
    pub fn steer(self, id: String) {
        let Some(run_id) = self.live_run.get_untracked().filter(|r| !r.is_empty()) else {
            return;
        };
        let Some(item) = self
            .queue
            .with_untracked(|q| q.iter().find(|q| q.id == id).cloned())
        else {
            return;
        };
        // The steer and its stored draft's clearing go through even if the
        // studio is left meanwhile: back on it, the composer must not offer
        // the steered message again, nor its stored held queue.
        let draft_key = self.draft_key();
        let held_key = self.held_owner.get_value();
        let text = item.text.clone();
        let steered_id = id.clone();
        let work = async move {
            let path = format!("/api/runs/{}/steer", api::seg(&run_id));
            let res = api::post::<_, serde_json::Value>(&path, &json!({ "message": text })).await;
            if res.is_ok() {
                if let Some(k) = &draft_key {
                    super::composer::clear_draft_if(k, &text);
                }
                if let Some(k) = &held_key {
                    drop_held(k, &steered_id);
                }
            }
            res
        };
        self.tasks.spawn_then(work, move |res| match res {
            Ok(_) => {
                self.drop_queued(&id);
                let turn = self.items.with_untracked(|items| {
                    items.iter().rev().find_map(|i| match &i.kind {
                        super::chat_view::ItemKind::Assistant(turn) => Some(*turn),
                        super::chat_view::ItemKind::User(_) => None,
                    })
                });
                if let Some(turn) = turn {
                    turn.update(|t| t.blocks.push(Block::Steered(item.text)));
                }
            }
            Err(e) => self.notice.set(Some(api::failure(T::SteerFailed, &e))),
        });
    }

    /// Streams `run_id` into `turn` until its `end` frame. `prompt` is the
    /// user message, recorded on the AI versions of the files the turn wrote.
    pub fn attach(self, run_id: String, turn: RwSignal<AssistantTurn>, prompt: Option<String>) {
        let shell = self.shell;
        self.live_run.set(Some(run_id.clone()));
        let url = format!("/api/runs/{}/events", api::seg(&run_id));
        let prompt = StoredValue::new(prompt);
        let run = StoredValue::new(run_id);
        let stream = Sse::open(
            &url,
            &["start", "agent", "error", "end"],
            move |name, data| {
                let frame = decode_frame(name, &data);
                // One per argument fragment (about a thousand for a 10 KB
                // page) and nothing to show: `tool_in_flight` carries what
                // the user sees of them.
                if matches!(
                    &frame,
                    RunFrame::Agent(crate::events::AgentEvent::ToolInputDelta { .. })
                ) {
                    return;
                }
                let ended = match &frame {
                    RunFrame::End(end) => Some(end.status),
                    _ => None,
                };
                let wrote = matches!(
                    &frame,
                    RunFrame::Agent(crate::events::AgentEvent::ToolResult { .. })
                );
                turn.update(|t| t.apply(frame));
                if wrote {
                    // Cheap fallback when project events are unavailable.
                    self.refresh_files();
                }
                if let Some(status) = ended {
                    if turn.with_untracked(|t| t.critique.is_some()) {
                        self.settle_jury(turn);
                    }
                    if status == RunStatus::Succeeded {
                        let files = turn.with_untracked(AssistantTurn::touched_files);
                        self.record_versions(files.clone(), prompt.get_value());
                        self.check_deliverable(run.get_value(), files);
                    }
                    let failure = turn.with_untracked(|t| t.failure);
                    self.finish_run(shell, queue_hold(Some(status), failure));
                }
            },
            move || {
                if turn.with_untracked(|t| t.state.is_live()) {
                    fail(turn, t(T::LostRunStream).to_owned());
                }
                self.finish_run(shell, Some(QueueHold::LinkLost));
            },
        );
        match stream {
            Some(s) => self.run_stream.set_value(Some(SendWrapper::new(s))),
            None => {
                fail(turn, t(T::CannotOpenRunStream).to_owned());
                self.live_run.set(None);
            }
        }
    }

    /// Snapshots the HTML files a turn wrote as AI versions (spec 1.2).
    fn record_versions(self, files: Vec<String>, prompt: Option<String>) {
        let files: Vec<String> = files.into_iter().filter(|f| is_html_path(f)).collect();
        if files.is_empty() {
            return;
        }
        // Every file's version is saved, the studio left or not. A turn that
        // only reordered a deck's slides has its comments moved by the daemon
        // as the version is saved: the comments are read again after it.
        let base = self.base();
        let work = async move {
            for f in files {
                let path = format!("{base}/files/{}/versions", api::file_path(&f));
                let req = CreateVersionRequest {
                    prompt: prompt.clone(),
                    source: Some(VersionSource::Ai),
                    label: None,
                };
                let _ = api::post::<_, serde_json::Value>(&path, &req).await;
            }
        };
        self.tasks
            .spawn_then(work, move |()| self.reload_comments());
    }

    /// Closes the run stream after the current event handler returns, then
    /// sends the next queued message unless the run's end holds the queue
    /// (`hold`, see [`queue_hold`]) or it is held already; then it waits.
    fn finish_run(self, shell: Shell, hold: Option<QueueHold>) {
        self.live_run.set(None);
        self.run_stream.with_value(|s| {
            if let Some(s) = s {
                s.close();
            }
        });
        self.tasks.spawn(async move {
            self.run_stream.set_value(None);
            match (hold, self.queue_held.get_untracked()) {
                (None, None) => self.send_next(shell, true),
                (Some(why), _) => self.hold_queue(why),
                (None, Some(_)) => {}
            }
        });
        self.refresh_files();
        self.reload_preview();
        self.reload_comments();
    }

    pub fn cancel(self) {
        let Some(run_id) = self.live_run.get_untracked().filter(|r| !r.is_empty()) else {
            return;
        };
        self.tasks.spawn(async move {
            let path = format!("/api/runs/{}/cancel", api::seg(&run_id));
            if let Err(e) = api::post::<_, serde_json::Value>(&path, &json!({})).await {
                self.notice.set(Some(api::failure(T::StopFailed, &e)));
            }
        });
    }

    fn watch_project(self) {
        let url = format!("{}/events", self.base());
        let stream = Sse::open(
            &url,
            &["file-changed", "reload-all", "conversation-created"],
            move |name, data| {
                if name == "conversation-created" {
                    self.reload_conversations();
                } else if name == "reload-all" {
                    // The watcher lost events: any file may have changed.
                    self.refresh_files();
                    self.reload_preview();
                } else if let Ok(changed) = serde_json::from_str::<FileChanged>(&data) {
                    self.on_file_changed(changed);
                }
            },
            // The browser gave up: the stream answered an error, a 404 once
            // the project is deleted (QA-076), with no code to read.
            move || self.check_gone(),
        )
        .map(|s| s.on_connection(move |up| self.on_project_link(up)));
        self.project_stream.set_value(stream.map(SendWrapper::new));
    }

    /// Re-reads the open conversation's comments (statuses change when a
    /// run that applies them ends); see [`Self::load_comments`].
    pub fn reload_comments(self) {
        self.tasks.spawn(self.load_comments());
    }

    pub fn reload_conversations(self) {
        self.tasks.spawn(async move {
            let path = format!("{}/conversations", self.base());
            if let Ok(r) = api::get::<ConversationsResponse>(&path).await {
                self.conversations.set(r.conversations);
            }
        });
    }

    /// Shows `cid`: its messages, its comments, and its live run if any.
    pub async fn open_conversation(self, cid: String) {
        self.leave_held_queue(&cid);
        let shown = self.conversation_id.get_untracked();
        self.conversation_id.set(Some(cid.clone()));
        let mode = self
            .conversations
            .with_untracked(|list| list.iter().find(|c| c.id == cid).map(|c| c.session_mode));
        self.session_mode.set(mode.unwrap_or_default());
        let sending = self.live_run.get_untracked().is_some();
        if !keeps_sent_turn(shown.as_deref(), &cid, sending) {
            self.items.set(Vec::new());
        }
        self.comments.set(Vec::new());
        self.comment_feed.update(Feed::reset);
        self.load_comments().await;
        let base = self.conversation_base(&cid);
        let Ok(res) = api::get::<MessagesResponse>(&format!("{base}/messages")).await else {
            return;
        };
        if self.conversation_id.get_untracked().as_deref() != Some(cid.as_str()) {
            return; // Another conversation was opened meanwhile.
        }
        let mut resume = None;
        let items = res
            .messages
            .iter()
            .map(|m| match m.role {
                MessageRole::User => ChatItem::user(m.id.clone(), m.content.clone())
                    .with_attachments(m.attachments.clone())
                    .with_sent(m.prepared_message.clone()),
                // A keep turn's row (#602) is a finished turn of its own.
                MessageRole::Assistant | MessageRole::Keep => {
                    let turn = RwSignal::new(AssistantTurn::from_stored(m));
                    if turn.with_untracked(|t| t.state.is_live()) {
                        resume = m.run_id.clone().map(|r| (r, turn, m.id.clone()));
                    }
                    ChatItem::assistant(m.id.clone(), turn)
                }
            })
            .collect();
        // A message sent while this loaded (or before, see
        // `keeps_sent_turn`) is in `items` already, its turn attached to
        // the run: merge, do not replace (QA-002), nor attach again.
        let local = self.items.get_untracked();
        let resume = resume.filter(|(_, _, id)| !local.iter().any(|l| &l.id == id));
        self.items
            .set(crate::chat::merge_loaded(items, local, |i| i.id.as_str()));
        self.restore_held_queue();
        if let Some((run_id, turn, _)) = resume {
            // Replay from the start: the turn is rebuilt from frames.
            turn.update(|t| {
                *t = AssistantTurn {
                    started_at: t.started_at,
                    skills: std::mem::take(&mut t.skills),
                    ..AssistantTurn::new()
                };
            });
            self.attach(run_id, turn, None);
        }
    }

    /// Starts an empty conversation, or a fork of the current one that
    /// keeps the messages up to `after` (inclusive).
    pub fn new_conversation(self, fork_after: Option<String>) {
        if self.live_run.get_untracked().is_some() {
            return;
        }
        let current = self.conversation_id.get_untracked();
        let mut body = json!({});
        if let (Some(after), Some(cid)) = (fork_after, current.clone()) {
            let side = self.side.conversation_id.get_untracked();
            let title = self.conversations.with_untracked(|list| {
                main_conversation_title(list, side.as_deref(), &cid).unwrap_or_default()
            });
            body = json!({
                "title": tf(T::ForkTitle, &[&title]),
                "seedFromConversationId": cid,
                "forkAfterMessageId": after,
            });
        }
        self.tasks.spawn(async move {
            let path = format!("{}/conversations", self.base());
            match api::post::<_, ConversationResponse>(&path, &body).await {
                Ok(r) => {
                    let id = r.conversation.id.clone();
                    self.conversations.update(|list| {
                        if !list.iter().any(|c| c.id == id) {
                            list.insert(0, r.conversation);
                        }
                    });
                    self.open_conversation(id).await;
                }
                Err(e) => self
                    .notice
                    .set(Some(self.failed_to(T::ConversationCreateFailed, &e))),
            }
        });
    }

    pub fn set_comment_status(self, id: &str, status: CommentStatus) {
        let Some(cid) = self.conversation_id.get_untracked() else {
            return;
        };
        let id = id.to_owned();
        self.begin_comment_write(|list| {
            if let Some(c) = list.iter_mut().find(|c| c.id == id) {
                c.status = status;
            }
        });
        let path = format!(
            "{}/comments/{}",
            self.conversation_base(&cid),
            api::seg(&id)
        );
        let req = UpdateCommentRequest {
            status: Some(status),
            note: None,
        };
        self.tasks.spawn_then(
            async move { api::patch::<_, serde_json::Value>(&path, &req).await },
            move |res| self.comment_write_done(&cid, res.err(), T::CommentFailed),
        );
    }

    pub fn remove_comment(self, id: &str) {
        let Some(cid) = self.conversation_id.get_untracked() else {
            return;
        };
        let id = id.to_owned();
        self.begin_comment_write(|list| list.retain(|c| c.id != id));
        let path = format!(
            "{}/comments/{}",
            self.conversation_base(&cid),
            api::seg(&id)
        );
        self.tasks.spawn_then(
            async move { api::delete::<serde_json::Value>(&path).await },
            move |res| self.comment_write_done(&cid, res.err(), T::DeleteFailed),
        );
    }

    /// A comment change shown before its answer (#442) landed: the
    /// comments are read again ([`Self::end_comment_write`]), so after a
    /// failure the list shows what is stored, not a guess put back
    /// (another change may have landed since). A failure in conversation
    /// `cid` says why unless the comment is gone already (404: what a
    /// removal wanted). Another conversation open now: nothing to say.
    fn comment_write_done(self, cid: &str, failed: Option<api::HttpError>, key: T) {
        self.end_comment_write();
        let Some(e) = failed else {
            return;
        };
        if self.conversation_id.get_untracked().as_deref() != Some(cid) {
            return;
        }
        if e.status != 404 {
            self.notice.set(Some(self.failed_to(key, &e)));
        }
    }

    pub fn set_comment_mode(self, on: bool) {
        if on {
            self.leave_tool();
            // Comments are placed on the rendered page.
            self.show_code.set(false);
        }
        // Off keeps the drafts: their box shows again with comment mode.
        self.comment_mode.set(on);
        bridge::post_main(&pb::select_mode(on, false));
    }

    pub fn slide(self, cmd: Slide) {
        bridge::post_main(&cmd.message());
    }

    fn on_bridge(self, source: Source, msg: BridgeMsg) {
        match (source, msg) {
            (Source::Main, BridgeMsg::Ready) => {
                if self.comment_mode.get_untracked() {
                    bridge::post_main(&pb::select_mode(true, false));
                }
                self.pin_rects.set(HashMap::new());
                self.rescue_typing();
                self.frame_ready.update(|n| *n = n.wrapping_add(1));
                self.tools_ready();
            }
            (Source::Main, BridgeMsg::Located { items }) => {
                self.on_located(&items);
                self.on_draft_located(&items);
                self.pin_rects.set(
                    items
                        .into_iter()
                        .filter_map(|l| Some((l.id, l.rect?)))
                        .collect(),
                );
            }
            (Source::Main, BridgeMsg::DeckReady { count }) => {
                // Live reload keeps the slide the user was on. The restore
                // is noted before the deck is set, and the deck says the
                // target until the frame gets there, so nothing that reads
                // it sees the slide 0 in between.
                let path = self.active_untracked();
                self.unannounced.set_value(None);
                let (shown, keep) = self
                    .last_slide
                    .with_value(|l| deck_announced(l.as_ref(), path.as_deref(), count));
                self.set_deck(shown);
                match keep {
                    Some(i) => {
                        self.restoring
                            .set_value(path.map(|p| (p, i, RESTORE_PATIENCE)));
                        self.slide(Slide::Go(i));
                    }
                    None => bridge::post_main(&pb::slide_state_request()),
                }
            }
            (Source::Main, BridgeMsg::SlideState { active, count, .. }) => {
                let path = self.active_untracked();
                // Every way the file reloads (live reload, a manual save, an
                // upload, a restore) comes here: a report before this load's
                // `deck-ready` is the deck's own first paint, not the user's
                // slide. `deck-ready` puts the remembered slide back.
                let early = self.unannounced.get_value();
                if self
                    .last_slide
                    .with_value(|l| restore_due(early, l.as_ref(), path.as_deref()))
                {
                    self.unannounced.set_value(early.map(|n| n - 1));
                    return;
                }
                // The bridge reports slide 0 right after `deck-ready`, before
                // the restore lands; a reload in between must not take that
                // for where the user was. The restore is settled before the
                // deck is set, so `shown_slide` reads where the deck ends.
                let pending = self.restoring.get_value();
                if let Some((p, target, left)) = pending.filter(|(p, ..)| Some(p) == path.as_ref())
                {
                    let (shown, wait) = restore_step(active, target, left);
                    self.restoring.set_value(wait.map(|left| (p, target, left)));
                    if wait.is_some() {
                        // Still on the way: the deck shows the target.
                        self.set_deck(DeckState {
                            active: shown,
                            count,
                        });
                        return;
                    }
                }
                let was = self.deck.get_untracked().map(|d| d.active);
                self.set_deck(DeckState { active, count });
                if let Some(path) = path {
                    self.last_slide.set_value(Some((path, active)));
                }
                // The Lint panel's accessibility check is of the slide shown,
                // but not again on the slide a finding clicked went to.
                if self.a11y_after_slide(was, active) {
                    self.check_a11y();
                }
            }
            (Source::Main, BridgeMsg::ExportFit(fit)) => self.export_fit.set(Some(fit)),
            (Source::Main, BridgeMsg::FontsBlocked { urls }) => self.fonts_blocked.set(urls),
            (Source::Main, BridgeMsg::Esc) => self.presenting.set(false),
            (Source::Main, BridgeMsg::Select(picked)) => {
                if self.comment_mode.get_untracked() {
                    self.pick_for_comment(picked);
                } else if self.tools.tool.get_untracked() == Some(Tool::Edit) {
                    self.tools.pressed();
                    self.manual_select(&picked.name(), false);
                }
            }
            (Source::Thumb(i), BridgeMsg::DeckReady { .. }) => {
                bridge::post_thumb(i, &Slide::Go(i).message());
            }
            (Source::Main, msg) => {
                self.on_tool_msg(&msg);
            }
            _ => {}
        }
    }

    fn on_key(self, ev: &web_sys::KeyboardEvent) {
        let key = ev.key();
        let modifier = ev.ctrl_key() || ev.meta_key();
        if modifier && !ev.alt_key() {
            let handled = match key.to_ascii_lowercase().as_str() {
                "f" if ev.shift_key() => {
                    self.find.show();
                    true
                }
                "p" => {
                    self.switcher_open.set(true);
                    true
                }
                "b" => {
                    self.toggle_files();
                    true
                }
                "=" | "+" => {
                    self.zoom_by(true);
                    true
                }
                "-" => {
                    self.zoom_by(false);
                    true
                }
                "0" => {
                    self.reset_zoom();
                    true
                }
                "w" => {
                    if let Some(term) = self.active_term.get_untracked() {
                        terminal::close(self, term);
                    } else if let Some(active) = self.active_untracked() {
                        self.tabs.update(|t| t.close(&active));
                    }
                    true
                }
                d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() && d != "0" => {
                    let n = usize::from(d.as_bytes()[0] - b'0');
                    self.tabs.update(|t| t.select_nth(n));
                    true
                }
                _ => false,
            };
            if handled {
                ev.prevent_default();
                return;
            }
        }
        if ev.ctrl_key() && key == "Tab" {
            ev.prevent_default();
            self.tabs.update(|t| t.cycle(!ev.shift_key()));
            return;
        }
        // Esc in a field of the edit panel goes to the panel, where the next
        // one steps back; what is typed stays (and a style is set).
        if key == "Escape" && is_editing(ev) && !ev.is_composing() && in_edit_panel(ev) {
            ev.prevent_default();
            super::focus::focus_testid_next_frame("tool-panel");
            return;
        }
        if self.switcher_open.get_untracked() || is_editing(ev) || in_modal(ev) {
            return;
        }
        if matches!(key.as_str(), "ArrowUp" | "ArrowDown")
            && ev.alt_key()
            && !modifier
            && self.tools.tool.get_untracked() == Some(Tool::Edit)
        {
            ev.prevent_default();
            self.manual_step(key == "ArrowUp", false);
            return;
        }
        if key == "Escape" {
            if self.presenting.get_untracked() {
                self.presenting.set(false);
            } else if self.comment_mode.get_untracked() {
                self.set_comment_mode(false);
            } else if self.tools.tool.get_untracked() == Some(Tool::Edit) {
                self.edit_back(false);
            } else if self.tools.tool.get_untracked().is_some() {
                self.set_tool(None);
            }
            return;
        }
        // The arrow keys of the edit strip are its own, and Space presses its
        // buttons.
        if self.deck.get_untracked().is_none() || modifier || in_edit_strip(ev) {
            return;
        }
        let cmd = match key.as_str() {
            "ArrowRight" | "PageDown" | " " => Slide::Next,
            "ArrowLeft" | "PageUp" => Slide::Prev,
            "Home" => Slide::First,
            "End" => Slide::Last,
            _ => return,
        };
        ev.prevent_default();
        self.slide(cmd);
    }

    /// A failed call on this project, as the text shown for it. The
    /// project itself gone, the text says so in the words of the not-found
    /// state, not the daemon's bare 404 (QA-079); the call already marked
    /// it gone (`api::watch_gone`), which empties the workspace.
    pub fn failed(self, e: &api::HttpError) -> String {
        if e.project_missing() {
            t(T::ProjectGone).to_owned()
        } else {
            e.to_string()
        }
    }

    /// [`Self::failed`] that says what was not done: `key` is a template
    /// such as "Could not save the comment: {0}" (see [`api::failure`]).
    pub fn failed_to(self, key: T, e: &api::HttpError) -> String {
        if e.project_missing() {
            t(T::ProjectGone).to_owned()
        } else {
            api::failure(key, e)
        }
    }

    /// The project's event stream failed, which says no status: asks the
    /// daemon for the project, whose answer marks it gone if it is
    /// (`api::watch_gone`). Every other call on the project says so itself.
    fn check_gone(self) {
        if self.phase.get_untracked().is_gone() {
            return;
        }
        let base = self.base();
        self.tasks.spawn(async move {
            let _ = api::get::<ProjectResponse>(&base).await;
        });
    }

    /// Leaves what a gone project's Studio would still do, once: the
    /// Studio switches to its not-found state, the workspace empty as for
    /// a wrong link (QA-079).
    fn on_phase(self, phase: &StudioPhase) {
        if phase.is_gone() {
            // Its event stream would only retry and say "Reconnecting".
            self.project_stream.set_value(None);
            self.link_down.set(false);
            // A toast already up said what failed in it; the state says why.
            self.notice.set(None);
        }
    }

    /// Loads history, resumes a live run, then sends a pending prompt.
    pub async fn load(self, shell: Shell) {
        let base = self.base();
        let project = match api::get::<ProjectResponse>(&base).await {
            Ok(r) => r.project,
            Err(e) => {
                // Not a toast: without its project the Studio is unusable,
                // so the error stays until a retry loads it. A 404 with
                // no code (a proxy) reads as a wrong link too.
                if e.status == 404 && e.code.is_none() {
                    api::mark_gone(&self.project_id.get_value());
                }
                self.load.set(Load::Failed(e.to_string()));
                return;
            }
        };
        self.load.set(Load::Done);
        let pending = project.pending_prompt.clone();
        self.project.set(Some(project));
        self.refresh_files();
        self.watch_project();
        // A copy just made: what it does not hold is said here.
        if let Some(note) = self
            .project_id
            .with_value(|id| od_ui_core::copy_note::take(id))
        {
            self.notice.set(Some(note));
        }
        self.load_w3();
        terminal::restore(self);

        let conversations = api::get::<ConversationsResponse>(&format!("{base}/conversations"))
            .await
            .map(|r| r.conversations)
            .unwrap_or_default();
        // The side chat keeps its own conversation out of the main pane.
        let side = conversations
            .iter()
            .find(|c| is_side_chat_title(c.title.as_deref()))
            .map(|c| c.id.clone());
        self.side.conversation_id.set(side.clone());
        let first = conversations
            .iter()
            .find(|c| Some(&c.id) != side.as_ref())
            .map(|c| c.id.clone());
        self.conversations.set(conversations);
        if let Some(cid) = first {
            self.open_conversation(cid).await;
        }
        if self.live_run.get_untracked().is_some() {
            return;
        }
        if let Some(prompt) = pending.filter(|p| !p.trim().is_empty()) {
            // Files and mentions staged on Home ride with the brief.
            let mut meta = self
                .project
                .with_untracked(|p| p.as_ref().and_then(|p| p.metadata.clone()));
            let staged = meta
                .as_mut()
                .map(super::composer::take_pending)
                .unwrap_or_default();
            // Cleared first so a reload never sends the brief twice, in the
            // send's own work: leaving the Studio meanwhile drops neither.
            let mut patch = json!({ "pendingPrompt": null });
            if staged.is_some() {
                patch["metadata"] = json!(meta);
            }
            if let Some((files, context)) = staged {
                self.tools
                    .attachments
                    .update(|a| crate::workspace::add_missing(a, files));
                self.chat.context.set(context);
            }
            let now = js_sys::Date::now() as i64;
            self.send_at(prompt, shell, now, false, Some(patch), None);
        }
    }
}

/// The main pane's conversations in list order, each with its number for
/// "Conversation N": 1 is the oldest by `created_at`, so a number stays put
/// when another conversation moves up the list (the list is newest
/// activity first). The side chat's conversation is left out.
pub fn main_conversations<'a>(
    list: &'a [Conversation],
    side: Option<&str>,
) -> Vec<(&'a Conversation, usize)> {
    let shown: Vec<&Conversation> = list
        .iter()
        .filter(|c| Some(c.id.as_str()) != side && !is_side_chat_title(c.title.as_deref()))
        .collect();
    let mut by_age = shown.clone();
    by_age.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    shown
        .into_iter()
        .map(|c| {
            let n = by_age
                .iter()
                .position(|o| o.id == c.id)
                .map_or(0, |i| i + 1);
            (c, n)
        })
        .collect()
}

/// The main pane's name for conversation `id`.
pub fn main_conversation_title(
    list: &[Conversation],
    side: Option<&str>,
    id: &str,
) -> Option<String> {
    main_conversations(list, side)
        .into_iter()
        .find(|(c, _)| c.id == id)
        .map(|(c, n)| conversation_title(c, n))
}

/// A conversation's name: its title, else "Conversation N" (1 = oldest).
pub fn conversation_title(c: &Conversation, number: usize) -> String {
    c.title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| tf(T::ConversationN, &[&number.to_string()]))
}

/// Icon of a file, from its extension.
pub fn file_glyph(path: &str) -> Glyph {
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" | "css" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "svelte" | "vue" => {
            Glyph::FileCode
        }
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" | "ico" => Glyph::FileImage,
        "md" | "markdown" => Glyph::Markdown,
        "json" | "toml" | "yaml" | "yml" => Glyph::Braces,
        "txt" | "csv" => Glyph::FileText,
        _ => Glyph::File,
    }
}

/// Whether a key press belongs to a text field rather than the workspace.
pub fn is_editing(ev: &web_sys::KeyboardEvent) -> bool {
    is_editing_target(ev.target())
}

/// Delete on a focused item (a tab, a terminal tab) removes it. A Mac's
/// delete key sends `Backspace`; its Delete (fn ⌫) is the forward one
/// (QA-093).
fn is_delete_key(ev: &web_sys::KeyboardEvent) -> bool {
    matches!(ev.key().as_str(), "Delete" | "Backspace")
}

/// Whether the key comes from inside a modal dialog: its keys are its
/// own (an arrow on the compare view's tabs moves no slide behind it).
fn in_modal(ev: &web_sys::KeyboardEvent) -> bool {
    use wasm_bindgen::JsCast;
    ev.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest("[aria-modal=\"true\"]").ok().flatten())
        .is_some()
}

/// Whether the key comes from inside the edit panel.
fn in_edit_panel(ev: &web_sys::KeyboardEvent) -> bool {
    use wasm_bindgen::JsCast;
    ev.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest("[data-testid=manual-edit-panel]").ok().flatten())
        .is_some()
}

/// Whether the key comes from the edit strip.
fn in_edit_strip(ev: &web_sys::KeyboardEvent) -> bool {
    use wasm_bindgen::JsCast;
    ev.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest(".edit-strip").ok().flatten())
        .is_some()
}

/// Whether `target` is a text field (input, textarea, editable, terminal).
pub(super) fn is_editing_target(target: Option<web_sys::EventTarget>) -> bool {
    use wasm_bindgen::JsCast;
    let Some(el) = target.and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else {
        return false;
    };
    matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")
        || el.get_attribute("contenteditable").is_some()
        || el.get_attribute("data-terminal").is_some()
}

/// Takes the message `id` off the held queue stored under `key`, for a
/// steer that lands once the studio is gone (no queue left to store it).
fn drop_held(key: &str, id: &str) {
    let Some((why, mut items)) = super::composer::load_draft(key).and_then(|s| decode_held(&s))
    else {
        return;
    };
    items.retain(|x| x.id != id);
    super::composer::save_draft(key, &encode_held(Some(why), &items));
}

fn fail(turn: RwSignal<AssistantTurn>, message: String) {
    turn.update(|t| {
        t.blocks.push(Block::Error(message));
        t.state = TurnState::Failed;
    });
}

#[component]
pub fn Studio() -> impl IntoView {
    let shell = Shell::get();
    let slots = super::AppSlots::get();
    let params = use_params_map();
    let project_id = params.with_untracked(|p| p.get("id").unwrap_or_default());
    let load = RwSignal::new(Load::Pending);
    let phase = {
        let id = project_id.clone();
        Memo::new(move |_| {
            let gone = shell.gone.with(|g| g.contains(&id));
            load.with(|l| StudioPhase::of(gone, l))
        })
    };
    let tabs = RwSignal::new(Tabs::default());
    // Closed until the first list of files says otherwise, so a project
    // of few files never shows the column and then hides it.
    let files_choice = super::stored_flag(&files_open_key(&project_id));
    let ctx = StudioCtx {
        shell,
        tasks: Tasks::here(),
        project_id: StoredValue::new(project_id),
        project: RwSignal::new(None),
        conversation_id: RwSignal::new(None),
        conversations: RwSignal::new(Vec::new()),
        items: RwSignal::new(Vec::new()),
        live_run: RwSignal::new(None),
        draft: RwSignal::new(String::new()),
        queue: RwSignal::new(Vec::new()),
        queue_held: RwSignal::new(None),
        held_owner: StoredValue::new(None),
        dequeued: StoredValue::new(None),
        files: RwSignal::new(Vec::new()),
        tabs,
        active: Memo::new(move |_| tabs.with(|t| t.active.clone())),
        terms: RwSignal::new(Vec::new()),
        active_term: RwSignal::new(None),
        recent: RwSignal::new(Vec::new()),
        preview_rev: RwSignal::new(0),
        // The router's address, not `window.location`: on a move inside
        // the app the page is built before the address bar changes, so
        // the window still has the last project's `?preview=stopped`.
        preview_stopped: RwSignal::new(super::desktop::preview_was_stopped(
            &leptos_router::hooks::use_location().search.get_untracked(),
        )),
        notice: RwSignal::new(None),
        link_down: RwSignal::new(false),
        load,
        phase,
        comments: RwSignal::new(Vec::new()),
        comment_feed: RwSignal::new(Feed::default()),
        comments_sync: StoredValue::new(crate::comment_board::CommentSync::default()),
        comment_mode: RwSignal::new(false),
        comment_drafts: RwSignal::new(Default::default()),
        draft_session: StoredValue::new(super::drafts::new_session()),
        moving: StoredValue::new(Vec::new()),
        renamed: StoredValue::new(None),
        pin_rects: RwSignal::new(HashMap::new()),
        anchors: RwSignal::new(HashMap::new()),
        frame_ready: RwSignal::new(0),
        deck: RwSignal::new(None),
        deck_known: RwSignal::new(None),
        export_fit: RwSignal::new(None),
        fonts_blocked: RwSignal::new(Vec::new()),
        notes: RwSignal::new(Vec::new()),
        slide_source: RwSignal::new(None),
        slide_moving: RwSignal::new(false),
        thumb_focus: StoredValue::new(None),
        show_notes: RwSignal::new(false),
        presenting: RwSignal::new(false),
        switcher_open: RwSignal::new(false),
        find: super::find_panel::Find::new(),
        pane: RwSignal::new(NarrowPane::Chat),
        history_open: RwSignal::new(false),
        comparing: RwSignal::new(None),
        export_open: RwSignal::new(false),
        preview_tools_open: RwSignal::new(false),
        viewing: RwSignal::new(None),
        session_mode: RwSignal::new(SessionMode::default()),
        jury: RwSignal::new(false),
        memory: RwSignal::new(Vec::new()),
        side: SideChat::new(),
        files_open: RwSignal::new(files_choice.unwrap_or(false)),
        files_decided: StoredValue::new(files_choice.is_some()),
        show_code: RwSignal::new(false),
        zoom: RwSignal::new(100),
        zoom_cap: RwSignal::new(None),
        frame_scale: RwSignal::new(1.0),
        device_width: RwSignal::new(None),
        past_fit: RwSignal::new(None),
        chat: super::composer::ChatState::new(),
        tools: Tools::new(),
        last_slide: StoredValue::new(None),
        restoring: StoredValue::new(None),
        unannounced: StoredValue::new(None),
        files_seq: StoredValue::new(0),
        run_stream: StoredValue::new(None),
        project_stream: StoredValue::new(None),
    };
    provide_context(ctx);
    let files_ui = FilesUi::new();
    provide_context(files_ui);
    preview_tools::watch_lint(ctx);
    super::deck::sync_deck(ctx);
    super::composer::keep_draft(ctx.draft, ctx.chat, ctx.project_id, ctx.conversation_id);
    // Leaving the Studio asks while any file has a comment not sent or a
    // change of the page not written, and names the files.
    super::leave_guard::guard_leaving(Callback::new(move |()| ctx.unsent_files()));
    super::preview_comments::forget_gone_drafts(ctx);
    // The images of drafts go with this page, whichever way it goes: the
    // Studio left in the app (the cleanup below), or the page reloaded or
    // closed. A page back from the back-forward cache let its session go:
    // it takes a new one, its drafts' images gone with the old.
    let unload = window_event_listener(ev::pagehide, move |_| ctx.release_drafts(true));
    let back = window_event_listener(ev::pageshow, move |e| {
        if e.persisted() {
            ctx.draft_session.set_value(super::drafts::new_session());
            ctx.comment_drafts
                .update(|d| d.values_mut().for_each(|d| d.images.clear()));
            ctx.tools
                .manual
                .session_gone(ctx.active_untracked().as_deref());
        }
    });
    ctx.keep_held_queue();
    // The command palette offers this Studio's commands while it is open.
    slots.studio.set(Some(ctx));

    // Wait for settings so the first turn uses the configured agent.
    let started = StoredValue::new(false);
    Effect::new(move |_| {
        if shell.config.with(Option::is_some) && !started.get_value() {
            started.set_value(true);
            ctx.tasks.spawn(ctx.load(shell));
        }
    });
    let keys = window_event_listener(ev::keydown, move |ev| ctx.on_key(&ev));
    let more_keys = window_event_listener(ev::keydown, move |ev| {
        super::files_panel::on_studio_key(ctx, files_ui, &ev);
    });
    let messages = window_event_listener(ev::message, move |ev| {
        if let Some((source, msg)) = bridge::decode(&ev) {
            ctx.on_bridge(source, msg);
        }
    });
    on_cleanup(move || {
        unload.remove();
        back.remove();
        ctx.release_drafts(false);
        keys.remove();
        more_keys.remove();
        messages.remove();
        ctx.run_stream.set_value(None);
        ctx.project_stream.set_value(None);
        ctx.side.close_stream();
        slots.studio.set(None);
    });

    // Under 480 px (a phone browser) one pane shows at a time, picked here;
    // the CSS hides the switch on wider windows.
    let pane = ctx.pane;
    Effect::new(move |_| {
        if !ctx.files_open.get() && pane.get_untracked() == NarrowPane::Files {
            pane.set(NarrowPane::Preview);
        }
    });
    Effect::new(move |_| ctx.phase.with(|p| ctx.on_phase(p)));
    // No project: its not-found state is in the chat pane, and the other
    // two have nothing left to show (QA-079). Tracks `pane` too, so every
    // way in (tabs, a chat file link, switcher, palette) lands back on Chat.
    Effect::new(move |_| {
        if ctx.phase.with(StudioPhase::is_gone) && pane.get() != NarrowPane::Chat {
            pane.set(NarrowPane::Chat);
        }
    });
    let pick = move |p: NarrowPane| {
        // A gone project keeps the Chat tab, where its not-found card is
        // (QA-080); the other two are off, this covers a stale click.
        if ctx.phase.with_untracked(StudioPhase::is_gone) && p != NarrowPane::Chat {
            return;
        }
        match p {
            NarrowPane::Chat => ctx.chat.collapsed.set(false),
            NarrowPane::Files => ctx.files_open.set(true),
            NarrowPane::Preview => {}
        }
        pane.set(p);
    };
    let beside = RwSignal::new(side_by_side());
    let resize = window_event_listener(ev::resize, move |_| beside.set(side_by_side()));
    on_cleanup(move || resize.remove());
    // A terminal hides the strip.
    let strip_docks = Memo::new(move |_| {
        beside.get()
            && strip_shows(ctx)
            && ctx.active_term.with(Option::is_none)
            && !ctx.phase.with(StudioPhase::is_gone)
    });
    let pane_seg = move |p: NarrowPane, label: T| {
        view! {
            <button class="seg" role="radio" data-testid=format!("pane-{}", p.key())
                aria-checked=move || (pane.get() == p).to_string() tabindex=move || super::focus::roving(pane.get() == p)
                class:active=move || pane.get() == p
                disabled=move || p != NarrowPane::Chat && ctx.phase.with(StudioPhase::is_gone)
                on:click=move |_| pick(p)>
                {t(label)}
            </button>
        }
    };
    view! {
        <div
            class="studio"
            class:chat-collapsed=move || ctx.chat.collapsed.get()
            class:load-failed=move || ctx.phase.with(StudioPhase::unusable)
            class:focus=move || files_ui.focus.get()
            class:link-down=move || ctx.link_down.get()
            data-pane=move || pane.get().key()
            style=move || ctx.chat.width.get().map(|w| format!("--chat-w:{w:.0}px"))
        >
            // One banner for the whole Studio, in the flow above both panes:
            // seen with the chat folded, in focus or on a phone's Preview
            // tab, and it covers no control (UI-009).
            <super::recovery_tip::WorkspaceRecoveryTip ctx=ctx/>
            <div class="segmented small studio-switch" role="radiogroup" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::ViewMode) data-testid="studio-switch">
                {pane_seg(NarrowPane::Chat, T::Chat)}
                {pane_seg(NarrowPane::Preview, T::Preview)}
                {pane_seg(NarrowPane::Files, T::Files)}
            </div>
            <ChatPane ctx=ctx/>
            <Show when=move || ctx.chat.collapsed.get() && !strip_docks.get()>
                <ShowChat ctx=ctx/>
            </Show>
            // No project (a wrong link, or deleted in another tab): nothing
            // of it to preview, list, restore or ask about (QA-079). The right
            // frame says so too, not "Nothing to preview yet" (QA-080).
            <Show when=move || !ctx.phase.with(StudioPhase::is_gone) fallback=move || view! {
                <section class="workspace files-closed">
                    <section class="preview" data-testid="preview-pane">
                        <PreviewGone/>
                    </section>
                </section>
            }>
                <section
                    class="workspace"
                    class:files-closed=move || !ctx.files_open.get() && !ctx.find.open.get()
                    class:finding=move || ctx.find.open.get()
                >
                    <PreviewPane ctx=ctx strip_docks=strip_docks/>
                    // Find takes the files panel's place while it is open.
                    <Show when=move || ctx.find.open.get() fallback=move || view! {
                        <Show when=move || ctx.files_open.get()>
                            <FilesPanel ctx=ctx/>
                        </Show>
                    }>
                        <super::find_panel::FindPanel ctx=ctx/>
                    </Show>
                    <SideChatPanel ctx=ctx/>
                </section>
            </Show>
            <Show when=move || ctx.switcher_open.get()>
                <QuickSwitcher ctx=ctx/>
            </Show>
            {move || ctx.comparing.get().map(|c| view! { <super::compare::CompareView ctx=ctx c=c/> })}
            <NoticeToast ctx=ctx/>
            <FilesToast/>
            <super::project_actions::BrandReady ctx=ctx/>
        </div>
    }
}

#[component]
fn TabsBar(ctx: StudioCtx) -> impl IntoView {
    // Left/Right move between tabs, as in the WAI-ARIA tabs pattern; a
    // tab opens on Enter or a click, not on focus (it loads a file).
    let tab_keys = move |ev: ev::KeyboardEvent| super::focus::group_keys(&ev, false);
    let list = NodeRef::<leptos::html::Div>::new();
    // The list scrolls sideways in a narrow window: keep the active tab in
    // view when it changes (UI-015).
    // Tabs off either edge: the list fades there (`more-left`,
    // `more-right`), its scrollbar being hidden (#452).
    let more = RwSignal::new((false, false));
    // `try_`: the frame queued below can run after the Studio is gone, when
    // `list` and `more` are already disposed (c4-depth e2e panic).
    let measure = move || {
        if let Some(el) = list.try_get_untracked().flatten() {
            let (left, width, all) = (el.scroll_left(), el.client_width(), el.scroll_width());
            more.try_set((left > 1, left + width < all - 1));
        }
    };
    // The list takes the room its tabs need, so it gets narrower when the
    // bar's other controls take more (the file column closed, the pane past
    // a breakpoint): the active tab is kept in view then too (#619).
    let list_size = observe_size(list);
    Effect::new(move |_| {
        ctx.tabs.with(|t| (t.active.clone(), t.open.len()));
        ctx.active_term.track();
        ctx.terms.with(Vec::len);
        list_size.track();
        if let Some(el) = list.get() {
            request_animation_frame(move || {
                reveal_active_tab(&el);
                measure();
            });
        }
    });
    let resize = window_event_listener(ev::resize, move |_| measure());
    on_cleanup(move || resize.remove());
    // A mouse wheel without a horizontal axis scrolls the list sideways.
    let wheel = move |ev: ev::WheelEvent| {
        let Some(el) = list.get_untracked() else {
            return;
        };
        if ev.delta_x() == 0.0 && ev.delta_y() != 0.0 && el.scroll_width() > el.client_width() {
            ev.prevent_default();
            #[allow(clippy::cast_possible_truncation)] // wheel deltas are small
            el.set_scroll_left(el.scroll_left() + ev.delta_y() as i32);
        }
    };
    view! {
        <div class="tabs" data-testid="tabs">
            // Only the tabs sit in the tablist: the "+" launcher and the focus
            // toggle are siblings, and each close "×" is a mouse shortcut
            // hidden from assistive tech (Delete on a focused tab closes it).
            <div class="tab-list" role="tablist" node_ref=list on:keydown=tab_keys on:wheel=wheel
                on:scroll=move |_| measure()
                class:more-left=move || more.get().0 class:more-right=move || more.get().1
                data-testid="tab-list">
            {move || {
                let tabs = ctx.tabs.get();
                let term_active = ctx.active_term.with(Option::is_some);
                let names: Vec<&str> = tabs.open.iter().map(|p| p.rsplit('/').next().unwrap_or(p)).collect();
                tabs.open
                    .iter()
                    .map(|path| {
                        let active = !term_active && tabs.active.as_deref() == Some(path.as_str());
                        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                        // Cut where the names do not differ, by CSS: the
                        // label's text stays the whole name (#452).
                        let parts = crate::workspace::tab_parts(&name, &names);
                        let open = path.clone();
                        let close = path.clone();
                        let close_key = path.clone();
                        view! {
                            <div class="tab" class:active=active class:short=crate::workspace::short_tab(&name) role="presentation" data-testid="tab" title=path.clone()>
                                <button class="tab-name" role="tab" aria-selected=active.to_string() aria-keyshortcuts="Delete Backspace"
                                    on:click=move |_| ctx.open_file(&open)
                                    on:keydown=move |ev| if is_delete_key(&ev) { ev.prevent_default(); ctx.tabs.update(|t| t.close(&close_key)); }
                                >{icon(file_glyph(&name))}<span class="tab-label"><span class="tab-head">{parts.head}</span><span class="tab-keep">{parts.keep}</span><span class="tab-mid">{parts.mid}</span><span class="tab-end"><bdi>{parts.end}</bdi></span></span></button>
                                <button
                                    class="tab-close"
                                    tabindex="-1"
                                    aria-hidden="true"
                                    title=t(T::CloseTab)
                                    on:click=move |_| ctx.tabs.update(|t| t.close(&close))
                                >
                                    {icon(Glyph::Close)}
                                </button>
                            </div>
                        }
                    })
                    .collect_view()
            }}
            {move || {
                ctx.terms
                    .get()
                    .into_iter()
                    .map(|term| {
                        let active = ctx.active_term.with(|a| a.as_deref() == Some(term.id.as_str()));
                        let (show, close, close_key) = (term.id.clone(), term.id.clone(), term.id.clone());
                        view! {
                            <div class="tab term-tab" class:active=active role="presentation" data-testid="terminal-tab">
                                <button class="tab-name" role="tab" aria-selected=active.to_string() aria-keyshortcuts="Delete Backspace"
                                    on:click=move |_| ctx.active_term.set(Some(show.clone()))
                                    on:keydown=move |ev| if is_delete_key(&ev) { ev.prevent_default(); terminal::close(ctx, close_key.clone()); }
                                >
                                    {icon(Glyph::Terminal)}
                                    {tf(T::TerminalTab, &[&term.number.to_string()])}
                                </button>
                                <button
                                    class="tab-close"
                                    tabindex="-1"
                                    aria-hidden="true"
                                    title=t(T::CloseTerminal)
                                    data-testid="terminal-close"
                                    on:click=move |_| terminal::close(ctx, close.clone())
                                >
                                    {icon(Glyph::Close)}
                                </button>
                            </div>
                        }
                    })
                    .collect_view()
            }}
            </div>
            <TabLauncher ctx=ctx/>
            // The file column, open or closed, with the number of files: it
            // starts closed for a few files (#566). Cmd+B does the same.
            <button
                class="btn small ghost files-btn"
                class:active=move || ctx.files_open.get()
                data-testid="show-files"
                aria-pressed=move || ctx.files_open.get().to_string()
                aria-keyshortcuts="Meta+B Control+B"
                data-tip=move || t(if ctx.files_open.get() { T::HideFiles } else { T::ShowFiles })
                on:click=move |_| ctx.toggle_files()
            >
                {icon(Glyph::Folder)}
                <span class="btn-label">{t(T::Files)}</span>
                <span class="files-count">{move || ctx.files.with(Vec::len).to_string()}</span>
            </button>
            <span class="spacer"></span>
            <super::files_panel::FocusToggle/>
        </div>
    }
}

/// Scrolls `list` so its active tab is in view. A tab wider than the list
/// shows from its start.
fn reveal_active_tab(list: &web_sys::HtmlDivElement) {
    let Ok(Some(tab)) = list.query_selector(".tab.active") else {
        return;
    };
    let (box_, rect) = (
        list.get_bounding_client_rect(),
        tab.get_bounding_client_rect(),
    );
    let room_right = box_.right();
    let shift = if rect.left() < box_.left() || rect.width() > room_right - box_.left() {
        rect.left() - box_.left()
    } else if rect.right() > room_right {
        rect.right() - room_right
    } else {
        return;
    };
    if shift.abs() < 0.5 {
        return;
    }
    #[allow(clippy::cast_possible_truncation)] // pixel offsets
    list.set_scroll_left(list.scroll_left() + shift.ceil() as i32);
}

/// Whether the Edit strip is under the page.
fn strip_shows(ctx: StudioCtx) -> bool {
    ctx.active().is_some_and(|p| is_html_path(&p))
        && ctx.tools.tool.get() == Some(Tool::Edit)
        && !ctx.presenting.get()
}

/// Whether the chat and the preview are side by side (the CSS breakpoint).
/// Else the preview takes the upper half alone, and the strip is not at the
/// bottom of the Studio.
fn side_by_side() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(min-width: 900px)").ok().flatten())
        .is_none_or(|m| m.matches())
}

/// Shows the chat again: in the corner of the Studio, or above the Edit
/// strip, which has its buttons there.
#[component]
fn ShowChat(ctx: StudioCtx) -> impl IntoView {
    view! {
        <button class="btn small show-chat" data-testid="show-chat" on:click=move |_| ctx.chat.collapsed.set(false)>
            {icon(Glyph::SidebarUnfold)}{t(T::ShowChat)}
        </button>
    }
}

/// `strip_docks`: "Show chat" goes above the Edit strip.
#[component]
fn PreviewPane(ctx: StudioCtx, strip_docks: Memo<bool>) -> impl IntoView {
    let tasks = Tasks::here();
    let device = RwSignal::new(Device::Desktop);
    Effect::new(move |_| ctx.device_width.set(device.get().size().map(|(w, _)| w)));
    let stage = NodeRef::<leptos::html::Div>::new();
    let stage_size = observe_size(stage);
    // A deck lays out at its design size and is scaled to the stage, so a
    // narrow pane shows the same slide, only smaller. Remembered per file:
    // a reload (an auto-save) keeps the slide size instead of flashing the
    // reflowed page until the bridge reports the deck again.
    let deck_shown =
        Memo::new(move |_| device.get() == Device::Desktop && ctx.deck_shown().is_some());
    // A device lays out at its own size and is scaled down to fit the
    // stage, both ways (#552); Desktop at 1280 px at least (#566). A deck
    // has its own fit (`slide_fit`), not this one as well.
    let cap = Memo::new(move |_| fit_cap(device.get(), stage_size.get(), deck_shown.get()));
    let zoom = Memo::new(move |_| shown_zoom(ctx.zoom.get(), cap.get(), ctx.past_fit.get()));
    // The CSS size the frame lays out at; `None` for Desktop taking the
    // stage's own width.
    let dims =
        Memo::new(move |_| frame_dims(device.get(), stage_size.get(), zoom.get(), cap.get()));
    Effect::new(move |_| {
        let (device, cap) = (device.get(), cap.get());
        let (w, h) = stage_size.get();
        // A stage not measured (the pane hidden) keeps the zoom as it is.
        let Some(leave) =
            leaves_past_fit(device, ctx.zoom.get_untracked(), cap, w >= 1.0 && h >= 1.0)
        else {
            return;
        };
        ctx.zoom_cap.set(cap);
        if leave && ctx.past_fit.get_untracked().is_some() {
            ctx.past_fit.set(None);
        }
    });
    let slide_scale = Memo::new(move |_| {
        if !deck_shown.get() {
            return None;
        }
        slide_fit(stage_size.get(), zoom.get())
    });
    let frame_box = move || match slide_scale.get() {
        Some(scale) => slide_box(scale),
        None => zoom_box(dims.get(), zoom.get()),
    };
    let scale = Memo::new(move |_| {
        slide_scale
            .get()
            .unwrap_or_else(|| f64::from(zoom.get()) / 100.0)
    });
    Effect::new(move |_| ctx.frame_scale.set(scale.get()));
    // `--frame-scale`: what a box over the page scales back by (app.css).
    let frame_inner = move || {
        let inner = match slide_scale.get() {
            Some(scale) => slide_frame(scale),
            None => zoomed(dims.get(), zoom.get()),
        };
        format!("{inner};--frame-scale:{:.4}", scale.get())
    };
    let still = super::visible::hidden_for(STILL_AFTER);
    let src = Memo::new(move |_| {
        let path = ctx.active()?;
        let rev = ctx.preview_rev.get();
        let raw = format!(
            "/api/projects/{}/raw/{}",
            api::seg(&ctx.project_id.get_value()),
            api::file_path(&path)
        );
        // HTML goes through the bridge: deck control, comments, guards.
        // A React component renders through its own page.
        Some(if is_html_path(&path) {
            format!("{raw}?bridge=1&v={rev}")
        } else if crate::file_tree::is_component(&path) {
            format!(
                "/api/projects/{}/react/{}?v={rev}",
                api::seg(&ctx.project_id.get_value()),
                api::file_path(&path)
            )
        } else {
            format!("{raw}?v={rev}")
        })
    });
    // A load that reports no deck (the file is a page now) forgets it. The
    // bridge posts `od:deck-ready` on the frame's own load, so its message
    // can land just after the frame's `load` event: give it a moment. A
    // still page (`still_url`) has no scripts, so it says nothing of the file.
    let forget_deck = move |_| {
        if still.get_untracked() {
            return;
        }
        let loaded = src.get_untracked();
        tasks.spawn(async move {
            gloo_timers::future::TimeoutFuture::new(DECK_READY_WITHIN_MS).await;
            // `try_`: the studio may be gone by then.
            if src.try_get_untracked() == Some(loaded)
                && ctx.deck.try_with_untracked(Option::is_none) == Some(true)
            {
                ctx.deck_known
                    .try_set(ctx.active_untracked().map(|p| (p, None)));
            }
        });
    };
    // A new document: deck state comes back with its `od:deck-ready`.
    Effect::new(move |_| {
        // Read, not `track()`: a memo never read has no sources and
        // never changes.
        src.with(|_| ());
        ctx.deck.set(None);
        ctx.export_fit.set(None);
        ctx.fonts_blocked.set(Vec::new());
    });
    // The file shown, not its content: a reload of the same file (the
    // agent or the watcher wrote it) keeps what the user is typing over
    // it, and the views that hold it (QA-095).
    // Another file keeps the comment draft of the last one, for when it
    // shows again.
    let shown = Memo::new(move |_| ctx.active());
    // Speaker notes follow the document and its slide count.
    let notes_key = Memo::new(move |_| (src.get(), ctx.deck.with(|d| d.map(|d| d.count))));
    Effect::new(move |_| match notes_key.get() {
        (Some(_), Some(count)) => {
            super::deck::load_notes(ctx, count);
            super::deck::load_slide_source(ctx, count);
        }
        _ => {
            ctx.notes.set(Vec::new());
            ctx.slide_source.set(None);
        }
    });
    // A memo: a files refresh (any upload) must not rebuild the frame and
    // what sits on it (comment draft, drawing) unless this flips.
    let image_shown = Memo::new(move |_| {
        let path = ctx.active();
        ctx.files.with(|files| {
            files
                .iter()
                .find(|f| Some(&f.path) == path.as_ref())
                .is_some_and(|f| matches!(f.kind, FileKind::Image))
        })
    });
    let is_image = move || image_shown.get();
    let is_html = move || ctx.active().is_some_and(|p| is_html_path(&p));
    // Another device starts fitted: a zoom past the fit of the last one
    // goes back to the zoom chosen before it.
    let pick_device = move |d: Device| {
        if device.get_untracked() == d {
            return;
        }
        device.set(d);
        if let Some(before) = ctx.past_fit.get_untracked() {
            ctx.zoom.set(before);
            ctx.past_fit.set(None);
        }
    };
    // Markdown, sketches and documents have their own views, kept across
    // preview reloads (an auto-save reloads the preview).
    let special = Memo::new(move |_| {
        let path = ctx.active()?;
        if ctx.show_code.get() || ctx.is_viewing() {
            return None;
        }
        if is_markdown(&path) {
            return Some(Special::Markdown(path));
        }
        if is_sketch(&path) {
            return Some(Special::Sketch(path));
        }
        let doc = ctx
            .files
            .with(|f| f.iter().any(|f| f.path == path && is_document(f)));
        doc.then_some(Special::Doc(path))
    });
    // The CSS width the page shown lays out at: the device's, a deck's
    // design size, or Desktop's pane at the zoom. None where no page frame
    // shows (code, an image, Markdown, a sketch, a document).
    let laid_width = Signal::derive(move || {
        if ctx.show_code.get()
            || ctx.preview_stopped.get()
            || shown.with(Option::is_none)
            || is_image()
            || special.with(Option::is_some)
        {
            return None;
        }
        if slide_scale.get().is_some() {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            return Some(SLIDE_SIZE.0 as u32);
        }
        dims.get().map(|(w, _)| w).or_else(|| {
            let (w, h) = stage_size.get();
            let scale = f64::from(zoom.get()) / 100.0;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // pane px
            (w >= 1.0 && h >= 1.0).then(|| (w / scale).round() as u32)
        })
    });
    // Rendered pages, images and versions. Built again for another file
    // only: on a reload only the frame (keyed by its URL) is new, and the
    // comment draft and drawing over it stay (QA-095).
    let live_page = move || match (shown.get(), ctx.viewed()) {
        (None, _) => view! { <PreviewEmpty ctx=ctx/> }.into_any(),
        // A version on view shows its own source, not the live file's.
        (Some(_), Some(v)) if ctx.show_code.get() => {
            view! { <CodeView ctx=ctx version=Some(v.content)/> }.into_any()
        }
        (Some(_), None) if ctx.show_code.get() && !is_image() => {
            view! { <CodeView ctx=ctx version=None/> }.into_any()
        }
        (Some(_), Some(v)) => view! {
            <div class="frame-zoom" style=move || zoom_box(dims.get(), zoom.get())>
            <iframe
                class="preview-frame"
                data-testid="version-preview"
                title=tf(T::ViewingVersion, &[&v.version.to_string()])
                sandbox="allow-scripts"
                srcdoc=v.content
                style=move || zoomed(dims.get(), zoom.get())
            ></iframe>
            </div>
        }
        .into_any(),
        (Some(_), None) if is_image() => {
            view! { <img class="preview-image" src=move || src.get() alt=t(T::Preview)/> }
                .into_any()
        }
        (Some(_), None) => {
            // Each load of a bridged frame gets a fresh
            // edit-key id (od-preview `edit_key`).
            let frame_url = move || {
                src.get().map(|url| {
                    if url.contains("bridge=1") && still.get() {
                        // Hidden a while: the page without its scripts, so
                        // a design's own animation or WebGL loop stops. Shown
                        // again, the live page loads and its slide comes back
                        // as after a live reload (#389).
                        super::lazy_frame::still_url(&url)
                    } else if url.contains("bridge=1") {
                        // A new load: its deck is not announced yet.
                        ctx.unannounced.set_value(Some(RESTORE_PATIENCE));
                        format!("{url}&key={}", ctx.tools.new_frame_kid())
                    } else {
                        url
                    }
                })
            };
            view! {
                <div class="frame-zoom" style=frame_box style:translate=move || {
                    let up = ctx.tools.manual.clear.up.get();
                    (up > 0.0).then(|| format!("0 -{up}px"))
                }>
                <div class="frame-wrap" style=frame_inner>
                    // No allow-same-origin: artifact scripts run in an
                    // opaque origin and cannot call the daemon API.
                    // One iframe per URL. Leptos rebuilds a view of the same
                    // shape in place, and a new `src` on a live iframe adds an
                    // entry to the tab's history: Back then stepped the
                    // preview back to an older load instead of leaving, and
                    // the leave guard lost count (QA-033). A new iframe's
                    // first load adds none.
                    <For each=frame_url key=|u: &String| u.clone() let:url>
                        // Gone with a text being typed in it: written.
                        {on_cleanup(move || ctx.page_left())}
                        <iframe
                            class="preview-frame"
                            data-testid="preview"
                            title=t(T::Preview)
                            sandbox="allow-scripts allow-forms allow-popups allow-modals"
                            src=url
                            on:load=forget_deck
                        ></iframe>
                    </For>
                    <CommentLayer ctx=ctx/>
                    {move || (ctx.tools.tool.get() == Some(Tool::Draw)).then(|| view! { <DrawLayer ctx=ctx/> })}
                </div>
                </div>
            }.into_any()
        }
    };
    // A design the shell stopped (QA-067) shows no frame until Run again.
    let page = move || {
        if ctx.preview_stopped.get() {
            view! { <PreviewStopped ctx=ctx/> }.into_any()
        } else {
            live_page()
        }
    };
    // A page shows in a frame: the device, zoom and the tools act on it.
    let page_frame = Signal::derive(move || {
        !ctx.show_code.get()
            && !ctx.preview_stopped.get()
            && shown.with(Option::is_some)
            && !is_image()
            && special.with(Option::is_none)
    });
    view! {
        <section class="preview" class:presenting=move || ctx.presenting.get() data-testid="preview-pane">
            // One bar: the file tabs and Files, then what acts on the page
            // shown (device, tools, zoom), then History and Export (#566).
            <div class="preview-top">
                <TabsBar ctx=ctx/>
                <StackFrame>
                <Show when=move || ctx.active_term.with(Option::is_none)>
                    <PreviewBar ctx=ctx device=device zoom=zoom laid_width=laid_width page_frame=page_frame
                        image=Signal::derive(is_image) html=Signal::derive(is_html) on_device=Callback::new(pick_device)/>
                </Show>
                </StackFrame>
                <div class="preview-actions">
                    <Show when=move || is_html() && ctx.active_term.with(Option::is_none)>
                        <button
                            class="icon-btn"
                            class:active=move || ctx.history_open.get()
                            aria-pressed=move || ctx.history_open.get().to_string()
                            aria-label=t(T::History)
                            data-tip=t(T::History)
                            data-tip-pos="left"
                            data-testid="history"
                            on:click=move |_| ctx.history_open.update(|o| *o = !*o)
                        >
                            {icon(Glyph::History)}
                        </button>
                    </Show>
                    <ExportMenu ctx=ctx/>
                </div>
            </div>
            <StackFrame>
            {move || ctx.active_term.get().map(|id| view! { <TerminalView id=id/> })}
            <div class="preview-main" style=move || if ctx.active_term.with(Option::is_some) { "display:none" } else { "display:contents" }>
            <Show when=move || is_html() && !ctx.is_viewing() && !ctx.show_code.get()>
                <ToolHints ctx=ctx/>
            </Show>
            {move || ctx.comment_mode.get().then(|| view! { <p class="mode-hint">{icon(Glyph::Comment)}{t(T::CommentModeOn)}</p> })}
            // The live page links web fonts the preview blocked (QA-110).
            <Show when=move || {
                ctx.fonts_blocked.with(|f| !f.is_empty()) && is_html() && !ctx.is_viewing() && !ctx.show_code.get()
            }>
                <p class="mode-hint fonts-hint" role="status" data-testid="fonts-blocked">{icon(Glyph::Info)}{t(T::WebFontsBlocked)}</p>
            </Show>
            <div class="preview-body">
                <ThumbRail ctx=ctx src=src/>
                <div class="preview-stage" node_ref=stage>
                    {move || match special.get() {
                        Some(Special::Markdown(path)) => view! { <MarkdownView ctx=ctx path=path/> }.into_any(),
                        Some(Special::Sketch(path)) => view! { <SketchView ctx=ctx path=path/> }.into_any(),
                        Some(Special::Doc(path)) => match ctx.files.with_untracked(|f| f.iter().find(|f| f.path == path).cloned()) {
                            Some(file) => view! { <DocView ctx=ctx file=file/> }.into_any(),
                            None => ().into_any(),
                        },
                        None => page().into_any(),
                    }}
                </div>
                <Show when=move || ctx.history_open.get() && !ctx.presenting.get()>
                    <VersionsPanel ctx=ctx/>
                </Show>
                <Show when=move || !ctx.presenting.get()>
                    <ToolPanel ctx=ctx/>
                </Show>
            </div>
            // Under the slide, not a third bar over it (designer audit 30/11).
            <DeckBar ctx=ctx/>
            <Show when=move || strip_shows(ctx)>
                <div class="strip-dock">
                    <Show when=move || ctx.chat.collapsed.get() && strip_docks.get()>
                        <ShowChat ctx=ctx/>
                    </Show>
                    <super::edit_strip::EditStrip ctx=ctx/>
                </div>
            </Show>
            <NotesPanel ctx=ctx/>
            </div>
            </StackFrame>
            <SideChatFab ctx=ctx/>
        </section>
    }
}

/// What acts on the page shown, in the preview bar after the file tabs
/// (#566): the device (Desktop with the width it lays out at), the tools,
/// page or code, the zoom and ⋯. Only what means something for the file
/// shown: no device or zoom without a page frame, no tools but on HTML.
#[component]
#[allow(clippy::too_many_arguments)] // the pane's state it shows
fn PreviewBar(
    ctx: StudioCtx,
    device: RwSignal<Device>,
    zoom: Memo<u32>,
    laid_width: Signal<Option<u32>>,
    page_frame: Signal<bool>,
    image: Signal<bool>,
    html: Signal<bool>,
    on_device: Callback<Device>,
) -> impl IntoView {
    let tools_on = move || html.get() && !ctx.is_viewing() && !ctx.show_code.get();
    view! {
        <div class="pane-head preview-head" class:tools-open=move || ctx.preview_tools_open.get() data-testid="preview-toolbar">
            <Show when=move || page_frame.get()>
                <div class="segmented small icons device-switch" role="radiogroup" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::Device)>
                    {Device::ALL
                        .into_iter()
                        .map(|d| {
                            // Desktop chosen says the width it lays out at:
                            // the name holds the words shown (WCAG 2.5.3).
                            let wide = move || d == Device::Desktop && device.get() == d;
                            let name = move || match laid_width.get().filter(|_| wide()) {
                                Some(w) => format!("{} {w}", d.label()),
                                None => d.label().to_owned(),
                            };
                            view! {
                                <button
                                    class="seg"
                                    role="radio"
                                    aria-checked=move || (device.get() == d).to_string() tabindex=move || super::focus::roving(device.get() == d)
                                    aria-label=name
                                    data-tip=name
                                    class:active=move || device.get() == d
                                    on:click=move |_| on_device.run(d)
                                >
                                    {icon(d.glyph())}
                                    {move || wide().then(|| view! {
                                        <span class="btn-label">{d.label()}</span>
                                        <span class="device-width">{laid_width.get().map(|w| w.to_string())}</span>
                                    })}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            </Show>
            // Phone width: the tools after this fold behind it, so the
            // bar stays short and the page gets the height.
            <button
                class="icon-btn preview-more"
                class:active=move || ctx.preview_tools_open.get()
                aria-label=t(T::MoreActions)
                data-tip=t(T::MoreActions)
                data-tip-pos="left"
                aria-expanded=move || ctx.preview_tools_open.get().to_string()
                data-testid="preview-more"
                on:click=move |_| ctx.preview_tools_open.update(|o| *o = !*o)
            >
                {icon(Glyph::More)}
            </button>
            <span class="spacer"></span>
            <Show when=tools_on>
                <ToolBar ctx=ctx/>
            </Show>
            <div class="segmented small icons view-as" role="radiogroup" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::ViewAs)>
                <button
                    class="seg"
                    role="radio"
                    data-testid="view-preview"
                    aria-label=t(T::Preview)
                    data-tip=t(T::Preview)
                    aria-checked=move || (!ctx.show_code.get()).to_string() tabindex=move || super::focus::roving(!ctx.show_code.get())
                    class:active=move || !ctx.show_code.get()
                    on:click=move |_| ctx.show_code.set(false)
                >
                    {icon(Glyph::Eye)}
                </button>
                <button
                    class="seg"
                    role="radio"
                    data-testid="view-code"
                    aria-label=t(T::Code)
                    data-tip=t(T::Code)
                    aria-checked=move || ctx.show_code.get().to_string() tabindex=move || super::focus::roving(ctx.show_code.get())
                    class:active=move || ctx.show_code.get()
                    disabled=move || image.get() || ctx.active().is_none()
                    on:click=move |_| ctx.show_code.set(true)
                >
                    {icon(Glyph::Code)}
                </button>
            </div>
            <Show when=move || page_frame.get()>
                <ZoomMenu ctx=ctx zoom=zoom/>
            </Show>
            // A tab with no tool ⋯ (Markdown, a sketch, an image, a React
            // component) keeps the reload by itself: it reads the file
            // again. On HTML it is in ⋯.
            <Show when=move || !tools_on()>
                <button class="icon-btn reload-preview" data-testid="reload-preview" aria-label=t(T::ReloadPreview) data-tip=t(T::ReloadPreview) data-tip-pos="left" on:click=move |_| ctx.reload_preview()>
                    {icon(Glyph::Refresh)}
                </button>
            </Show>
            <Show when=tools_on>
                <preview_tools::ToolMore ctx=ctx/>
            </Show>
        </div>
    }
}

/// The zoom level as a button; it opens zoom out, back to 100% and zoom
/// in. The panel stays open while they are pressed again and again.
/// Cmd/Ctrl +, - and 0 still zoom without it.
#[component]
fn ZoomMenu(ctx: StudioCtx, zoom: Memo<u32>) -> impl IntoView {
    let open = RwSignal::new(false);
    let level = move || format!("{}%", zoom.get());
    view! {
        <div class="menu-wrap zoom">
            <button class="zoom-value" data-testid="zoom-menu" aria-haspopup="true"
                aria-expanded=move || open.get().to_string() class:active=move || open.get()
                // The shown level is part of the name (WCAG 2.5.3).
                aria-label=move || format!("{}: {}", t(T::Zoom), level())
                data-tip=t(T::Zoom)
                disabled=move || ctx.show_code.get()
                on:click=move |_| open.update(|o| *o = !*o)>
                {level}{icon(Glyph::ChevronDown)}
            </button>
            <Show when=move || open.get()>
                <super::menu_scrim::MenuScrim on_close=move || open.set(false)/>
                <div class="popover zoom-pop" role="group" data-testid="zoom-panel" aria-label=t(T::Zoom)
                    on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                    <button class="menu-item" data-testid="zoom-out"
                        disabled=move || ctx.show_code.get() || !ctx.can_zoom(false)
                        on:click=move |_| ctx.zoom_by(false)>{icon(Glyph::ZoomOut)}{t(T::ZoomOut)}</button>
                    <button class="menu-item" data-testid="zoom-in"
                        disabled=move || ctx.show_code.get() || !ctx.can_zoom(true)
                        on:click=move |_| ctx.zoom_by(true)>
                        {icon(Glyph::ZoomIn)}
                        // Off only at the largest step: it says so (STU-16).
                        {move || t(if zoom.get() >= ZOOM_STEPS[ZOOM_STEPS.len() - 1] { T::ZoomLargest } else { T::ZoomIn })}
                    </button>
                    <button class="menu-item" data-testid="zoom-reset"
                        on:click=move |_| { open.set(false); ctx.reset_zoom(); }>
                        {icon(Glyph::Refresh)}{t(T::ZoomReset)}
                    </button>
                </div>
            </Show>
        </div>
    }
}

/// Builds `children` in a frame of their own: the preview's body is one
/// large view, and built in its parent's frame it overflows the debug WASM
/// stack ("memory access out of bounds" on opening a project).
#[component]
fn StackFrame(children: Children) -> impl IntoView {
    children()
}

/// A file shown by its own view instead of the preview frame.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Special {
    Markdown(String),
    Sketch(String),
    Doc(String),
}

/// The largest zoom a device frame fits a `stage` of (width, height) px
/// at, whole of it: above 100 when there is room (#553), so that + can
/// enlarge it without the stage scrolling. Desktop fits by width only, and
/// only a stage narrower than [`DESKTOP_WIDTH`]: a wider one lays the page
/// out at its own width, never enlarged (#566). `None` for a wider stage,
/// a `deck` (it has its own fit) and while the stage is not measured
/// (0 × 0 while the pane is hidden).
fn fit_cap(device: Device, stage: (f64, f64), deck: bool) -> Option<u32> {
    let (sw, sh) = stage;
    if sw < 1.0 || sh < 1.0 {
        return None;
    }
    let fit = match device.size() {
        Some((w, h)) => (sw / f64::from(w)).min(sh / f64::from(h)),
        None if deck => return None,
        None => sw / f64::from(DESKTOP_WIDTH),
    };
    if device.size().is_none() && fit >= 1.0 {
        return None;
    }
    // Whole percent, rounded down so the frame never overflows.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1..=a few hundred
    Some((fit * 100.0).floor().max(1.0) as u32)
}

/// The CSS size, (width, height) px, a page lays out at on `device` in a
/// `stage` at `zoom` with the fit `cap`: a device's own size; Desktop in a
/// stage narrower than [`DESKTOP_WIDTH`] that width, and the stage's height
/// at that zoom (zoomed out under the fit, wider, the stage's width at the
/// zoom as before). `None` for Desktop with no fit: the stage's own width.
fn frame_dims(
    device: Device,
    stage: (f64, f64),
    zoom: u32,
    cap: Option<u32>,
) -> Option<(u32, u32)> {
    if let Some(size) = device.size() {
        return Some(size);
    }
    let cap = cap?;
    let (sw, sh) = stage;
    let scale = f64::from(zoom.max(1)) / 100.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // pane px
    let (wide, high) = ((sw / scale).round() as u32, (sh / scale).round() as u32);
    let width = if zoom < cap {
        wide.max(DESKTOP_WIDTH)
    } else {
        DESKTOP_WIDTH
    };
    Some((width, high.max(1)))
}

/// Follows the content size of `node`, (width, height) (a
/// `ResizeObserver`); 0 until it has been measured or where the observer
/// is missing.
pub(crate) fn observe_size(node: NodeRef<leptos::html::Div>) -> RwSignal<(f64, f64)> {
    use wasm_bindgen::JsCast;
    type SizeCallback = wasm_bindgen::closure::Closure<dyn FnMut(js_sys::Array)>;
    let size = RwSignal::new((0.0, 0.0));
    let observer = StoredValue::new(None::<SendWrapper<(web_sys::ResizeObserver, SizeCallback)>>);
    Effect::new(move |_| {
        let Some(el) = node.get() else {
            return;
        };
        let on_size = SizeCallback::new(move |entries: js_sys::Array| {
            let last = entries
                .iter()
                .filter_map(|e| e.dyn_into::<web_sys::ResizeObserverEntry>().ok())
                .next_back();
            if let Some(e) = last {
                let rect = e.content_rect();
                size.set((rect.width(), rect.height()));
            }
        });
        if let Ok(obs) = web_sys::ResizeObserver::new(on_size.as_ref().unchecked_ref()) {
            obs.observe(&el);
            observer.set_value(Some(SendWrapper::new((obs, on_size))));
        }
    });
    on_cleanup(move || {
        observer.with_value(|o| {
            if let Some(o) = o {
                o.0.disconnect();
            }
        });
    });
    size
}

/// The box a zoomed preview takes in the stage: its on-screen size. A
/// frame of its own size (`dims`, [`frame_dims`]) is centred in a taller
/// stage (`margin-block:auto`, 0 once it overflows, so its top can still
/// be scrolled to).
fn zoom_box(dims: Option<(u32, u32)>, zoom: u32) -> String {
    match dims {
        None => "width:100%".to_owned(),
        Some((w, h)) => {
            let scale = f64::from(zoom) / 100.0;
            format!(
                "width:{:.2}px;height:{:.2}px;max-width:none;margin-block:auto",
                f64::from(w) * scale,
                f64::from(h) * scale
            )
        }
    }
}

/// The frame inside [`zoom_box`]: laid out at `dims`, scaled to fit. A
/// transform, not CSS `zoom`, so WebKit and Chromium agree and the comment
/// pins and drawing (local coordinates) follow it. A frame of its own size
/// is never narrowed by the pane (`max-width:none`): its page must see that
/// width.
fn zoomed(dims: Option<(u32, u32)>, zoom: u32) -> String {
    let scale = if zoom == 100 {
        String::new()
    } else {
        format!(
            ";transform:scale({});transform-origin:0 0",
            f64::from(zoom) / 100.0
        )
    };
    match dims {
        // Width and height: the page's `100vh` and orientation are the
        // device's, whatever the window (#552).
        Some((w, h)) => format!("width:{w}px;height:{h}px;max-width:none{scale}"),
        None if zoom == 100 => "width:100%".to_owned(),
        None => format!(
            "width:calc(100% * 100 / {zoom});max-width:none;height:calc(100% * 100 / {zoom}){scale}"
        ),
    }
}

/// How long after its frame loads a deck has to say `od:deck-ready`, ms.
const DECK_READY_WITHIN_MS: u32 = 1_000;

/// The size a deck lays out at, px: the deck framework's canvas
/// (`DECK_FRAMEWORK_DIRECTIVE.md`) and html-ppt's design size.
pub const SLIDE_SIZE: (f64, f64) = (1920.0, 1080.0);

/// The scale a slide is shown at in a `stage` of (width, height) px: the
/// whole slide fits, times the chosen zoom. `None` while the stage is not
/// measured.
fn slide_fit(stage: (f64, f64), zoom: u32) -> Option<f64> {
    let (w, h) = stage;
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let fit = (w / SLIDE_SIZE.0).min(h / SLIDE_SIZE.1);
    Some(fit * f64::from(zoom) / 100.0)
}

/// The box a slide at `scale` takes in the stage, centred.
fn slide_box(scale: f64) -> String {
    format!(
        "width:{:.2}px;height:{:.2}px;max-width:none;align-self:var(--slide-align, safe center)",
        SLIDE_SIZE.0 * scale,
        SLIDE_SIZE.1 * scale
    )
}

/// The frame inside [`slide_box`]: the slide's design size, scaled.
fn slide_frame(scale: f64) -> String {
    format!(
        "width:{}px;height:{}px;max-width:none;transform:scale({scale:.4});transform-origin:0 0",
        SLIDE_SIZE.0, SLIDE_SIZE.1
    )
}

/// The shell stopped the design's preview (QA-067): why, and the way to
/// run it again.
#[component]
fn PreviewStopped(ctx: StudioCtx) -> impl IntoView {
    let location = leptos_router::hooks::use_location();
    let navigate = leptos_router::hooks::use_navigate();
    // Through the router, so its own idea of the address loses the mark
    // too (the leave guard pushes that address back).
    let run_again = move |_| {
        let search = location.search.get_untracked();
        let url = format!(
            "{}{}{}",
            location.pathname.get_untracked(),
            super::desktop::without_preview_stopped(&search),
            location.hash.get_untracked()
        );
        navigate(
            &url,
            leptos_router::NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
        ctx.run_preview_again();
    };
    // Why the shell stopped it (QA-071): the reason in the address.
    let why = match super::desktop::stop_reason(&location.search.get_untracked()) {
        super::desktop::StopReason::Dialogs => t(T::PreviewStopped),
        super::desktop::StopReason::Hung => t(T::PreviewStoppedHung),
        super::desktop::StopReason::Crashed => t(T::PreviewStoppedCrashed),
    };
    view! {
        <div class="empty-state preview-empty" data-testid="preview-stopped" role="status">
            <span class="empty-icon">{icon(Glyph::Desktop)}</span>
            <strong>{t(T::PreviewStoppedTitle)}</strong>
            <p>{why}</p>
            <button class="btn" data-testid="preview-run-again" on:click=run_again>
                {t(T::RunPreviewAgain)}
            </button>
        </div>
    }
}

/// No project (deleted, or a wrong link): the chat's not-found words and
/// way back, in the preview frame (QA-080). Not an alert: the chat's card
/// already announces it.
#[component]
fn PreviewGone() -> impl IntoView {
    view! {
        <div class="empty-state preview-empty" data-testid="preview-gone">
            <span class="empty-icon">{icon(Glyph::Warning)}</span>
            <strong>{t(T::ProjectLoadFailed)}</strong>
            <p>{t(T::ProjectGone)}</p>
            <a class="btn small ghost" href="/projects">{icon(Glyph::Projects)}{t(T::AllProjects)}</a>
        </div>
    }
}

/// No file to show yet: what happens next and how to get there.
#[component]
fn PreviewEmpty(ctx: StudioCtx) -> impl IntoView {
    let running = move || ctx.live_run.with(Option::is_some);
    // "Writing index.html · 6 KB" under step 2 while the agent streams a
    // file, before the preview has anything to show.
    let writing = move || {
        if !running() {
            return None;
        }
        let turn = ctx.items.with(|items| {
            items.iter().rev().find_map(|i| match &i.kind {
                super::chat_view::ItemKind::Assistant(turn) => Some(*turn),
                super::chat_view::ItemKind::User(_) => None,
            })
        })?;
        let act = turn.with(crate::guide::activity);
        matches!(act, crate::guide::Activity::Streaming { .. })
            .then(|| super::chat_view::activity_text(&act))
    };
    view! {
        <div class="empty-state preview-empty" data-testid="preview-empty">
            <span class="empty-icon">{move || if running() { view! { <span class="spinner"></span> }.into_any() } else { icon(Glyph::Desktop).into_any() }}</span>
            <strong>{move || if running() { t(T::PreviewWaitingTitle) } else { t(T::PreviewEmptyTitle) }}</strong>
            // No project: no steps to follow in it.
            <Show when=move || !ctx.phase.with(StudioPhase::unusable)>
                <p>{move || if running() { t(T::PreviewWaiting) } else { t(T::PreviewEmpty) }}</p>
                // While the agent runs, the user has done step 1 and step 2
                // is under way (UI-010).
                <ol class="empty-steps">
                    <li class:done=running>{t(T::PreviewStep1)}</li>
                    <li class:current=running aria-current=move || running().then_some("step")>
                        <span>
                            {t(T::PreviewStep2)}
                            {move || writing().map(|w| view! { <span class="muted empty-step-now" data-testid="preview-writing">{w}</span> })}
                        </span>
                    </li>
                    <li>{t(T::PreviewStep3)}</li>
                </ol>
            </Show>
        </div>
    }
}

/// How long an error notice stays, ms.
const NOTICE_MS: u32 = 8000;

/// Studio errors (stop, steer, load…) as a toast the user can close; it
/// leaves by itself after [`NOTICE_MS`] unless a newer one replaced it.
#[component]
fn NoticeToast(ctx: StudioCtx) -> impl IntoView {
    super::lib_ui::auto_clear(Tasks::here(), ctx.notice, NOTICE_MS);
    // The project gone, a failure in it is no news: the not-found state
    // says why (QA-079).
    let text = Signal::derive(move || {
        ctx.notice
            .get()
            .filter(|_| !ctx.phase.with(StudioPhase::is_gone))
    });
    view! { <super::lib_ui::ErrorToast text=text testid="notice" on_close=Callback::new(move |()| ctx.notice.set(None))/> }
}

/// Longest source shown in the code view; the rest is cut with a note.
const CODE_LINES: usize = 4000;

/// Read-only source of the active file, with line numbers and syntax
/// colors (`crate::highlight`); `version` is
/// the content of the version on view, shown instead of the live file.
#[component]
fn CodeView(ctx: StudioCtx, version: Option<String>) -> impl IntoView {
    let version = StoredValue::new(version);
    let text = LocalResource::new(move || {
        let path = ctx.active();
        let _rev = ctx.preview_rev.get();
        let shown = version.get_value();
        async move {
            if let Some(src) = shown {
                return Some(Ok(src));
            }
            let path = path?;
            let raw = format!("{}/raw/{}", ctx.base(), api::file_path(&path));
            Some(api::get_text(&raw).await.map_err(|e| e.to_string()))
        }
    });
    // A Find result opened here: its line scrolled into view once drawn,
    // once for each row opened (a read again of the file keeps the place).
    Effect::new(move |_| {
        let jump = ctx.find.jump.get();
        let wanted = ctx.find.line.with(Option::is_some);
        let drawn = text.with(|t| matches!(t, Some(Some(Ok(_)))));
        // The text drawn may still be the file shown before: done only
        // once the line is there.
        if wanted && drawn {
            request_animation_frame(move || {
                let line = document()
                    .query_selector(".code-view .code-line.hit")
                    .ok()
                    .flatten();
                if let Some(line) = line
                    && ctx.find.scrolled.try_get_value().is_some_and(|s| s != jump)
                {
                    ctx.find.scrolled.set_value(jump);
                    line.scroll_into_view();
                }
            });
        }
    });
    // The first line shown: past the cut, a Find result's line is shown in
    // the middle of the lines around it.
    let first = Memo::new(move |_| {
        let path = ctx.active()?;
        ctx.find.line.with(|l| match l {
            Some((p, n)) if *p == path && *n > CODE_LINES => Some(n - CODE_LINES / 2),
            _ => None,
        })
    });
    view! {
        <div class="code-view" data-testid="code-view">
            {move || match text.get() {
                None => view! { <div class="skeleton code-skeleton"></div> }.into_any(),
                Some(None) => ().into_any(),
                Some(Some(Err(e))) => view! { <p class="error-text" role="alert">{e}</p> }.into_any(),
                Some(Some(Ok(src))) => {
                    let lang = Lang::for_path(&ctx.active_untracked().unwrap_or_default());
                    let colored = highlight(&src, lang);
                    let total = colored.len();
                    let path = ctx.active_untracked().unwrap_or_default();
                    let skip = first.get().map_or(0, |f| f.min(total.saturating_sub(CODE_LINES)));
                    let lines = colored
                        .into_iter()
                        .enumerate()
                        .skip(skip)
                        .take(CODE_LINES)
                        .map(|(i, line)| {
                            let parts = line
                                .into_iter()
                                .map(|(tok, part)| view! { <span class=tok.class()>{part.to_owned()}</span> })
                                .collect_view();
                            let n = i + 1;
                            let path = path.clone();
                            // The line a Find result opened.
                            let hit = move || {
                                ctx.find
                                    .line
                                    .with(|l| l.as_ref().is_some_and(|(p, at)| *p == path && *at == n))
                            };
                            view! { <span class="code-line" class:hit=hit data-line=n>{parts}"\n"</span> }
                        })
                        .collect_view();
                    let cut = (total > CODE_LINES).then(|| {
                        let text = if skip == 0 {
                            tf(T::CodeCut, &[&CODE_LINES.to_string(), &total.to_string()])
                        } else {
                            let last = (skip + CODE_LINES).min(total);
                            tf(T::CodeLines, &[&(skip + 1).to_string(), &last.to_string(), &total.to_string()])
                        };
                        view! { <p class="subtle code-cut" data-testid="code-cut">{text}</p> }
                    });
                    // Line numbers count on from the first line shown.
                    let numbers = format!("counter-reset: line {skip}");
                    view! {
                        <pre class="code-src mono" style=numbers><code>{lines}</code></pre>
                        {cut}
                    }.into_any()
                }
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_sent_before_its_conversation_opened_stays() {
        // Sent while the list loaded (no conversation shown yet), its answer
        // not back or back already (then it named the conversation).
        assert!(keeps_sent_turn(None, "c1", true));
        assert!(keeps_sent_turn(Some("c1"), "c1", true));
        // Another conversation, or no run going: the chat starts over.
        assert!(!keeps_sent_turn(Some("c2"), "c1", true));
        assert!(!keeps_sent_turn(None, "c1", false));
        assert!(!keeps_sent_turn(Some("c1"), "c1", false));
    }

    #[test]
    fn a_version_shows_only_over_its_own_file() {
        let v = ViewedVersion {
            path: "a.html".into(),
            id: "v1".into(),
            version: 1,
            content: "<h1>A old</h1>".into(),
        };
        assert_eq!(version_of(Some(&v), Some("a.html")), Some(&v));
        assert_eq!(
            version_of(Some(&v), Some("b.html")),
            None,
            "Ctrl+Tab to b.html"
        );
        assert_eq!(version_of(Some(&v), None), None, "every tab closed");
        assert_eq!(version_of(None, Some("a.html")), None);
    }

    #[test]
    fn a_deck_first_paint_before_it_is_announced_is_not_the_slide_to_keep() {
        let on4 = ("deck.html".to_owned(), 3);
        let early = Some(RESTORE_PATIENCE);
        assert!(restore_due(early, Some(&on4), Some("deck.html")));
        assert!(
            !restore_due(None, Some(&on4), Some("deck.html")),
            "announced: the user's slide"
        );
        assert!(
            !restore_due(Some(0), Some(&on4), Some("deck.html")),
            "never announced: shown after all"
        );
        assert!(
            !restore_due(early, Some(&on4), Some("other.html")),
            "another deck's slide"
        );
        assert!(
            !restore_due(early, Some(&("deck.html".to_owned(), 0)), Some("deck.html")),
            "slide 1: nothing to put back"
        );
        assert!(!restore_due(early, None, Some("deck.html")));
        assert!(!restore_due(early, Some(&on4), None));
    }

    #[test]
    fn a_deck_that_loads_again_is_on_the_slide_it_comes_back_on() {
        let deck = ("deck.html".to_owned(), Some(5));
        let on4 = ("deck.html".to_owned(), 3);
        let at = |last, shown| loading(Some(&deck), last, Some(shown));
        let back = |active| Loading::Deck { active, count: 5 };
        assert_eq!(at(Some(&on4), "deck.html"), back(3));
        assert_eq!(at(None, "deck.html"), back(0), "opens on its first");
        let other = ("b.html".to_owned(), 2);
        assert_eq!(at(Some(&other), "deck.html"), back(0));
        // Another file: what it is, only its load says.
        assert_eq!(at(Some(&on4), "b.html"), Loading::Unknown);
        assert_eq!(
            loading(None, Some(&on4), Some("deck.html")),
            Loading::Unknown
        );
        let page = ("deck.html".to_owned(), None);
        assert_eq!(
            loading(Some(&page), Some(&on4), Some("deck.html")),
            Loading::Page,
            "a page now: no slides"
        );
    }

    #[test]
    fn a_deck_put_back_shows_the_slide_kept_all_the_way() {
        let on4 = ("deck.html".to_owned(), 3);
        let at = |active, count| DeckState { active, count };
        let kept = |count| deck_announced(Some(&on4), Some("deck.html"), count);
        assert_eq!(kept(5), (at(3, 5), Some(3)), "shows slide 4 at once");
        assert_eq!(kept(3), (at(0, 3), None), "slide gone");
        let other = deck_announced(Some(&on4), Some("b.html"), 5);
        assert_eq!(other, (at(0, 5), None), "another deck");
        let first = ("deck.html".to_owned(), 0);
        let first = deck_announced(Some(&first), Some("deck.html"), 5);
        assert_eq!(first, (at(0, 5), None));
        // The bridge's report of slide 0 on the way: the target shows.
        assert_eq!(
            restore_step(0, 3, RESTORE_PATIENCE),
            (3, Some(RESTORE_PATIENCE - 1))
        );
        assert_eq!(restore_step(3, 3, 2), (3, None), "arrived");
        assert_eq!(
            restore_step(1, 3, 0),
            (1, None),
            "gave up: where the deck is"
        );
    }

    fn conv(id: &str, title: Option<&str>, created_at: i64) -> Conversation {
        Conversation {
            id: id.to_owned(),
            project_id: "p".to_owned(),
            title: title.map(str::to_owned),
            session_mode: SessionMode::Design,
            created_at,
            updated_at: created_at,
        }
    }

    #[test]
    fn the_phase_follows_the_load_until_the_project_is_gone() {
        assert_eq!(StudioPhase::of(false, &Load::Pending), StudioPhase::Loading);
        assert_eq!(StudioPhase::of(false, &Load::Done), StudioPhase::Ready);
        assert_eq!(
            StudioPhase::of(false, &Load::Failed("locked".to_owned())),
            StudioPhase::Failed("locked".to_owned())
        );
        // Gone wins whatever the load says: deleted after it loaded, while
        // it loads, or a wrong link whose load failed.
        for load in [Load::Pending, Load::Done, Load::Failed("x".to_owned())] {
            assert_eq!(StudioPhase::of(true, &load), StudioPhase::Gone, "{load:?}");
        }
    }

    #[test]
    fn only_a_failed_or_gone_project_is_unusable() {
        assert!(!StudioPhase::Loading.unusable());
        assert!(!StudioPhase::Ready.unusable());
        assert!(StudioPhase::Failed("x".to_owned()).unusable());
        assert!(StudioPhase::Gone.unusable());
        assert!(StudioPhase::Gone.is_gone());
        assert!(!StudioPhase::Failed("x".to_owned()).is_gone());
    }

    #[test]
    fn conversations_are_numbered_by_age_without_the_side_chat() {
        // Newest activity first: "b" was used last, "a" is the oldest.
        let list = vec![
            conv("b", None, 3),
            conv("side", Some(t(T::SideChat)), 2),
            conv("a", None, 1),
        ];
        let names = |side| {
            main_conversations(&list, side)
                .into_iter()
                .map(|(c, n)| (c.id.as_str(), conversation_title(c, n)))
                .collect::<Vec<_>>()
        };
        let expected = vec![
            ("b", "Conversation 2".to_owned()),
            ("a", "Conversation 1".to_owned()),
        ];
        assert_eq!(names(None), expected, "the side chat is found by its title");
        assert_eq!(names(Some("side")), expected);
        assert_eq!(
            main_conversation_title(&list, Some("side"), "a").as_deref(),
            Some("Conversation 1"),
            "a number stays put when the conversation moves up the list"
        );
        let renamed = vec![conv("x", Some("Hero"), 5), conv("y", None, 4)];
        assert_eq!(
            main_conversation_title(&renamed, None, "x").as_deref(),
            Some("Hero")
        );
        assert_eq!(
            main_conversation_title(&renamed, None, "y").as_deref(),
            Some("Conversation 1")
        );
    }

    #[test]
    fn zoom_moves_one_step_and_stops_at_the_ends() {
        assert_eq!(zoom_step(100, true), 125);
        assert_eq!(zoom_step(100, false), 75);
        assert_eq!(zoom_step(60, true), 67);
        assert_eq!(zoom_step(60, false), 50);
        assert_eq!(zoom_step(200, true), 200);
        assert_eq!(zoom_step(50, false), 50);
    }

    #[test]
    fn a_device_frame_lays_out_at_the_device_size_both_ways_and_scales() {
        assert_eq!(zoomed(None, 100), "width:100%");
        assert_eq!(
            zoomed(None, 50),
            "width:calc(100% * 100 / 50);max-width:none;height:calc(100% * 100 / 50);transform:scale(0.5);transform-origin:0 0"
        );
        // Portrait at any window: the height is the device's, not the pane's (#552).
        assert_eq!(
            zoomed(Device::Tablet.size(), 100),
            "width:820px;height:1180px;max-width:none"
        );
        assert_eq!(
            zoomed(Device::Phone.size(), 50),
            "width:390px;height:844px;max-width:none;transform:scale(0.5);transform-origin:0 0"
        );
        assert_eq!(
            zoom_box(Device::Phone.size(), 50),
            "width:195.00px;height:422.00px;max-width:none;margin-block:auto"
        );
        assert_eq!(zoom_box(None, 50), "width:100%");
    }

    #[test]
    fn a_slide_keeps_its_design_size_and_scales_to_the_stage() {
        // A phone-wide stage, 384 × 520: the slide is 384 px wide.
        let phone = slide_fit((384.0, 520.0), 100).unwrap();
        assert!((phone - 0.2).abs() < 1e-9);
        assert_eq!(
            slide_box(phone),
            "width:384.00px;height:216.00px;max-width:none;align-self:var(--slide-align, safe center)"
        );
        // A wide, short stage: the height decides.
        assert!((slide_fit((1600.0, 540.0), 100).unwrap() - 0.5).abs() < 1e-9);
        // Zoom scales the fit; an unmeasured stage has none.
        assert!((slide_fit((960.0, 1080.0), 200).unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(slide_fit((0.0, 0.0), 100), None);
        assert_eq!(
            slide_frame(0.5),
            "width:1920px;height:1080px;max-width:none;transform:scale(0.5000);transform-origin:0 0"
        );
    }

    #[test]
    fn a_device_fits_the_stage_both_ways_and_may_fit_above_100() {
        // 1360 × 860 window: a 650 × 640 stage. Tablet's height decides.
        assert_eq!(fit_cap(Device::Tablet, (650.0, 640.0), false), Some(54));
        assert_eq!(fit_cap(Device::Phone, (650.0, 640.0), false), Some(75));
        // A wide, tall stage: Phone fits at 181 %, not 100 (#553).
        assert_eq!(fit_cap(Device::Phone, (706.0, 2000.0), false), Some(181));
        // A stage not measured (or hidden, one side 0) has no fit, rather
        // than a frame shrunk to 1 %.
        assert_eq!(fit_cap(Device::Phone, (0.0, 0.0), false), None);
        assert_eq!(fit_cap(Device::Phone, (650.0, 0.0), false), None);
        assert_eq!(fit_cap(Device::Phone, (1.0, 1.0), false), Some(1));
        // Shown: the chosen zoom under the fit, or as chosen past it.
        assert_eq!(shown_zoom(100, Some(54), None), 54);
        assert_eq!(shown_zoom(100, Some(181), None), 100);
        assert_eq!(shown_zoom(125, Some(54), Some(100)), 125);
        assert_eq!(shown_zoom(125, None, None), 125);
    }

    /// Every cell of: zoom chosen {under, at, over} the fit × past the fit
    /// {no, yes} × {+, −} × fit {device, Desktop, not measured}.
    #[test]
    fn zoom_moves_from_the_size_shown_and_past_the_fit() {
        // (chosen, fit, past the fit, up, the zoom and past the fit after)
        type Case = (
            u32,
            Option<u32>,
            Option<u32>,
            bool,
            Option<(u32, Option<u32>)>,
        );
        let cases: [Case; 22] = [
            // chosen under the fit (Phone in a tall pane, cap 181).
            (100, Some(181), None, true, Some((125, None))),
            (150, Some(181), None, true, Some((200, Some(150)))),
            (100, Some(181), None, false, Some((75, None))),
            // chosen at the fit.
            (75, Some(75), None, true, Some((100, Some(75)))),
            (75, Some(75), None, false, Some((67, None))),
            // chosen over the fit, so shown at it: + goes past it, from
            // the size shown (Desktop's 150 % on a Phone that fits at 140).
            (150, Some(140), None, true, Some((150, Some(150)))),
            (100, Some(79), None, true, Some((100, Some(100)))),
            (100, Some(79), None, false, Some((75, None))),
            // past the fit: + on to the largest step, − back down, and
            // out of it once the step fits.
            (100, Some(79), Some(100), true, Some((125, Some(100)))),
            (200, Some(79), Some(100), true, None),
            (125, Some(79), Some(100), false, Some((100, Some(100)))),
            (100, Some(79), Some(100), false, Some((75, None))),
            // A fit below the smallest step (QA-024): + to 50, − back to
            // the fit and the zoom chosen before; − at the fit does nothing.
            (100, Some(35), None, true, Some((50, Some(100)))),
            (50, Some(35), Some(100), true, Some((67, Some(100)))),
            (67, Some(35), Some(100), false, Some((50, Some(100)))),
            (50, Some(35), Some(100), false, Some((100, None))),
            (100, Some(35), None, false, None),
            // Desktop: the plain steps, clamped at both ends.
            (100, None, None, true, Some((125, None))),
            (200, None, None, true, None),
            (50, None, None, false, None),
            // Not measured: steps, past_fit as it was.
            (125, None, Some(100), false, Some((100, Some(100)))),
            (50, None, Some(100), false, None),
        ];
        for (chosen, cap, past, up, want) in cases {
            assert_eq!(
                zoom_move(chosen, cap, past, up),
                want,
                "zoom {chosen}, fit {cap:?}, past {past:?}, up {up}"
            );
        }
    }

    #[test]
    fn past_the_fit_ends_when_the_frame_fits_or_on_desktop_not_while_hidden() {
        // The pane grew so the zoom shown fits: no scrolling, same size.
        assert_eq!(
            leaves_past_fit(Device::Phone, 125, Some(140), true),
            Some(true)
        );
        assert_eq!(
            leaves_past_fit(Device::Phone, 125, Some(125), true),
            Some(true)
        );
        assert_eq!(
            leaves_past_fit(Device::Phone, 125, Some(79), true),
            Some(false)
        );
        // Desktop on a stage of 1280 px or more, or a deck: no fit.
        assert_eq!(
            leaves_past_fit(Device::Desktop, 125, None, true),
            Some(true)
        );
        // Desktop on a narrower stage goes by its fit, as a device does.
        assert_eq!(
            leaves_past_fit(Device::Desktop, 100, Some(70), true),
            Some(false)
        );
        assert_eq!(
            leaves_past_fit(Device::Desktop, 100, Some(100), true),
            Some(true)
        );
        // The pane hidden (0 × 0): the zoom chosen stays for its return.
        assert_eq!(leaves_past_fit(Device::Tablet, 125, None, false), None);
        assert_eq!(leaves_past_fit(Device::Desktop, 125, None, false), None);
    }

    /// #566: Desktop lays out at 1280 px at least and is scaled to a
    /// narrower stage; a wider stage is its own width, never enlarged; a
    /// deck keeps its own fit.
    #[test]
    fn desktop_lays_out_at_1280_and_is_scaled_to_a_narrower_stage() {
        // 1360 × 860 window, chat open: a 900 × 700 stage fits 1280 at 70 %.
        assert_eq!(fit_cap(Device::Desktop, (900.0, 700.0), false), Some(70));
        assert_eq!(shown_zoom(100, Some(70), None), 70);
        assert_eq!(
            frame_dims(Device::Desktop, (900.0, 700.0), 70, Some(70)),
            Some((1280, 1000))
        );
        // Drawn 896 px wide in the 900 px stage, laid out at 1280.
        assert_eq!(
            zoom_box(Some((1280, 1000)), 70),
            "width:896.00px;height:700.00px;max-width:none;margin-block:auto"
        );
        assert_eq!(
            zoomed(Some((1280, 1000)), 70),
            "width:1280px;height:1000px;max-width:none;transform:scale(0.7);transform-origin:0 0"
        );
        // Zoomed out under the fit: wider than 1280, the stage at that zoom.
        assert_eq!(
            frame_dims(Device::Desktop, (900.0, 700.0), 50, Some(70)),
            Some((1800, 1400))
        );
        // Past the fit: still 1280 wide, the stage scrolls sideways.
        assert_eq!(
            frame_dims(Device::Desktop, (900.0, 700.0), 100, Some(70)),
            Some((1280, 700))
        );
        // A stage of 1280 px or more: no fit, the stage's own width.
        assert_eq!(fit_cap(Device::Desktop, (1280.0, 700.0), false), None);
        assert_eq!(fit_cap(Device::Desktop, (1600.0, 900.0), false), None);
        assert_eq!(
            frame_dims(Device::Desktop, (1600.0, 900.0), 100, None),
            None
        );
        assert_eq!(zoom_box(None, 100), "width:100%");
        // A deck has its own fit, not this one on top of it.
        assert_eq!(fit_cap(Device::Desktop, (900.0, 700.0), true), None);
        assert_eq!(frame_dims(Device::Desktop, (900.0, 700.0), 100, None), None);
        // Not measured: nothing.
        assert_eq!(fit_cap(Device::Desktop, (0.0, 0.0), false), None);
        // A device keeps its own size whatever the fit.
        assert_eq!(
            frame_dims(Device::Phone, (900.0, 700.0), 70, Some(82)),
            Some((390, 844))
        );
        assert_eq!(fit_cap(Device::Phone, (900.0, 700.0), true), Some(82));
    }

    /// #566: the file column starts closed for 3 files or fewer, and in a
    /// window under 1100 px; the user's choice (a stored flag) comes first.
    #[test]
    fn the_file_column_opens_by_default_for_more_than_three_files_in_a_wide_window() {
        assert!(!files_open_by_default(0, true));
        assert!(!files_open_by_default(1, true));
        assert!(!files_open_by_default(3, true));
        assert!(files_open_by_default(4, true));
        assert!(!files_open_by_default(4, false));
        assert_eq!(files_open_key("p1"), "od.studio.files-open.p1");
    }
}
