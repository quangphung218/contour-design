//! Export menu (spec 1.3) over the M5 export API, plus handoff: open the
//! project folder, copy a prompt for a coding agent.

use super::api;
use super::downloads::{audio_note, download, mark_exported};
use super::icons::{Glyph, icon};
use super::lib_ui::{copy_text, menu_item};
use super::menu_scrim::MenuScrim;
use super::studio::StudioCtx;
use super::tasks::{self, Tasks};
use crate::i18n::{T, t, tf};
use crate::preview_bridge::ExportFit;
use leptos::prelude::*;
use od_contracts::file_ops::UI_ZIP_MAX_BYTES;
use od_contracts::{HandoffResponse, OkResponse};
use serde_json::json;

/// How long an export or handoff result stays on screen.
const TOAST_MS: u32 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Html,
    Zip,
    Pdf,
    Png,
    Jpeg,
    Webp,
    Pptx,
    PptxEditable,
    Mp4,
    Markdown,
}

impl Format {
    fn testid(self) -> String {
        match self {
            Self::PptxEditable => "export-pptx-editable".to_owned(),
            f => format!("export-{}", f.ext()),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Html => t(T::ExportHtml),
            Self::Zip => t(T::ExportZip),
            Self::Pdf => t(T::ExportPdf),
            Self::Png => t(T::ExportPng),
            Self::Jpeg => t(T::ExportJpeg),
            Self::Webp => t(T::ExportWebp),
            Self::Pptx => t(T::ExportPptx),
            Self::PptxEditable => t(T::ExportPptxEditable),
            Self::Mp4 => t(T::ExportMp4),
            Self::Markdown => t(T::ExportMarkdown),
        }
    }

    /// The name under its group: "PNG" under Image, "Editable" under
    /// PowerPoint.
    fn short_label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Pptx => t(T::ExportPptxSlides),
            Self::PptxEditable => t(T::ExportPptxEditableShort),
            f => f.label(),
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Zip => "zip",
            Self::Pdf => "pdf",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Pptx | Self::PptxEditable => "pptx",
            Self::Mp4 => "mp4",
            Self::Markdown => "md",
        }
    }

    /// Told apart in the download name: both PowerPoint kinds are `.pptx`.
    fn name_suffix(self) -> &'static str {
        match self {
            Self::Pptx => "-images",
            Self::PptxEditable => "-editable",
            _ => "",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Self::Html => "text/html",
            Self::Zip => "application/zip",
            Self::Pdf => "application/pdf",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Mp4 => "video/mp4",
            Self::Markdown => "text/markdown",
            Self::Pptx | Self::PptxEditable => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Self::Html => Glyph::FileCode,
            Self::Zip => Glyph::Download,
            Self::Pdf => Glyph::FileText,
            Self::Png | Self::Jpeg | Self::Webp => Glyph::FileImage,
            Self::Pptx | Self::PptxEditable => Glyph::Deck,
            Self::Mp4 => Glyph::Play,
            Self::Markdown => Glyph::Markdown,
        }
    }

    /// Needs a file to export (all but ZIP).
    fn needs_file(self) -> bool {
        self != Self::Zip
    }

    /// Whether the format applies to `path`: Markdown files export as
    /// Markdown, everything else needs an HTML page. PowerPoint and MP4
    /// also need what their exporter checks on the page (`fit`, unknown
    /// until the preview says): slides, a `[data-composition-id]` root.
    /// Offered without them, they end in a 422 (QA-031). On a film's tab
    /// (`.mp4`), MP4 is offered when `film` (a composition renders it:
    /// the daemon renders that one, or hands over the film if unchanged).
    fn fits(self, path: Option<&str>, fit: Option<ExportFit>, film: bool) -> bool {
        let fit = fit.unwrap_or_default();
        match (self, path) {
            (Self::Zip, _) => true,
            (_, None) => false,
            (Self::Markdown, Some(p)) => crate::file_tree::is_markdown(p),
            (Self::Pptx | Self::PptxEditable, Some(p)) => {
                super::studio::is_html_path(p) && fit.slides > 0
            }
            (Self::Mp4, Some(p)) => {
                (super::studio::is_html_path(p) && fit.composition) || (is_film(p) && film)
            }
            (_, Some(p)) => super::studio::is_html_path(p),
        }
    }
}

/// A row of the export list: a format, or a group folded under one name
/// (the image formats, the two PowerPoint kinds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    One(Format),
    Group(Group),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Image,
    PowerPoint,
}

impl Group {
    fn formats(self) -> &'static [Format] {
        match self {
            Self::Image => &[Format::Png, Format::Jpeg, Format::Webp],
            Self::PowerPoint => &[Format::Pptx, Format::PptxEditable],
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Image => t(T::Image),
            Self::PowerPoint => t(T::ExportPowerPoint),
        }
    }

    fn testid(self) -> &'static str {
        match self {
            Self::Image => "export-image",
            Self::PowerPoint => "export-powerpoint",
        }
    }

    fn glyph(self) -> Glyph {
        self.formats()[0].glyph()
    }
}

/// The export list in menu order, every format once.
const ROWS: [Row; 7] = [
    Row::One(Format::Html),
    Row::One(Format::Zip),
    Row::One(Format::Pdf),
    Row::Group(Group::Image),
    Row::Group(Group::PowerPoint),
    Row::One(Format::Mp4),
    Row::One(Format::Markdown),
];

/// The rows that apply to the open file `path`; a format that does not
/// (Markdown next to a page, PDF with nothing open) is left out, not shown
/// greyed without a reason.
fn rows_for(path: Option<&str>, fit: Option<ExportFit>, film: bool) -> Vec<Row> {
    ROWS.into_iter()
        .filter(|r| match r {
            Row::One(f) => f.fits(path, fit, film),
            Row::Group(g) => g.formats().iter().any(|f| f.fits(path, fit, film)),
        })
        .collect()
}

/// An MP4 file: a film a Motion project rendered, maybe.
fn is_film(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".mp4")
}

/// What an ended export says in its toast; `None`: nothing, the toast
/// closes (the Save dialog was closed).
type Outcome = Option<Result<String, String>>;

/// One export: the project, the file (none for a ZIP) and the format.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExportJob {
    project: String,
    file: Option<String>,
    format: Format,
}

/// Adds `job` to `running` unless the same export is running already:
/// whether it was added, so whether to start it.
fn start_job(running: &mut Vec<ExportJob>, job: &ExportJob) -> bool {
    if running.contains(job) {
        return false;
    }
    running.push(job.clone());
    true
}

/// The exports of every project, app-wide. The daemon goes on with an
/// export when the Studio is left, and its file still arrives, so the
/// Studio shown again must say it runs and must not render it a second
/// time (QA-075).
#[derive(Clone, Copy)]
pub struct Exports {
    running: RwSignal<Vec<ExportJob>>,
    /// Results not shown yet, by project: the Export menu of that project
    /// shows them, whether it is the one that started the export or the one
    /// of a Studio opened again since.
    /// A closed Save dialog is one too: its "Exporting…" toast must close.
    ended: RwSignal<Vec<(String, Outcome)>>,
}

impl Exports {
    pub fn new() -> Self {
        Self {
            running: RwSignal::new(Vec::new()),
            ended: RwSignal::new(Vec::new()),
        }
    }

    /// Starts `job`, or `false` when the same export is running.
    fn start(self, job: &ExportJob) -> bool {
        self.running
            .try_update(|r| start_job(r, job))
            .unwrap_or(false)
    }

    /// `job` is over with `outcome`.
    fn finish(self, job: &ExportJob, outcome: Outcome) {
        self.running.update(|r| r.retain(|j| j != job));
        self.ended
            .update(|e| e.push((job.project.clone(), outcome)));
    }

    /// The format of an export running in `project`, the latest started.
    fn running_in(self, project: &str) -> Option<Format> {
        self.running.with(|r| {
            r.iter()
                .rev()
                .find(|j| j.project == project)
                .map(|j| j.format)
        })
    }

    /// Takes the latest result not shown yet of `project`; `None` when no
    /// export of it ended since. A result with something to say wins over
    /// a later closed Save dialog: that one must not hide an error.
    fn take_ended(self, project: &str) -> Option<Outcome> {
        if !self.ended.with(|e| e.iter().any(|(p, _)| p == project)) {
            return None;
        }
        let mut last = None;
        self.ended.update(|e| {
            e.retain(|(p, outcome)| {
                if p == project && (outcome.is_some() || last.is_none()) {
                    last = Some(outcome.clone());
                }
                p != project
            });
        });
        last
    }
}

impl Default for Exports {
    fn default() -> Self {
        Self::new()
    }
}

/// What the Export menu's toast shows next, `None` to leave it as is: the
/// result of an export that `ended`, even nothing (a closed Save dialog
/// closes "Exporting…"); else, with nothing `shown`, the export still
/// `running`.
fn next_status(ended: Option<Outcome>, running: Option<Format>, shown: bool) -> Option<Outcome> {
    match (ended, running) {
        (Some(outcome), _) => Some(outcome),
        (None, Some(format)) if !shown => Some(Some(Ok(tf(T::Exporting, &[format.ext()])))),
        _ => None,
    }
}

/// Whether the toast numbered `shown` may close when its time is up:
/// never while an export is still running, never over a newer message
/// (each message gets a new number, even one with the same text).
fn toast_expired(busy: bool, current: u32, shown: u32) -> bool {
    if busy {
        return false;
    }
    current == shown
}

/// The name an export is saved as: `base` (the file's stem, the project's
/// name for a ZIP) without the cut mark a long project name ends in, so
/// `Deck 5 slide … Sli…` saves as `Deck 5 slide Sli.zip`.
fn download_name(base: &str, format: Format) -> String {
    format!(
        "{}{}.{}",
        uncut(base, "project"),
        format.name_suffix(),
        format.ext()
    )
}

/// `name` without cut marks (`…`, `...`) and the spaces around them, and
/// without the word a final cut mark ends (`Sli…`, cut mid-way) unless it
/// is the only one; `fallback` when nothing is left. For a file named
/// after a project (as the daemon's `sanitize_filename` names them).
pub(super) fn uncut(name: &str, fallback: &str) -> String {
    let name = name.trim();
    let cut_short = name.ends_with('…') || name.ends_with("...");
    let spaced = name.replace("...", " ").replace('…', " ");
    let mut words: Vec<&str> = spaced.split_whitespace().collect();
    if cut_short && words.len() > 1 {
        words.pop();
    }
    let joined = words.join(" ");
    let kept = joined.trim_matches(['.', '-', ' ']);
    if kept.is_empty() { fallback } else { kept }.to_owned()
}

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

#[component]
pub fn ExportMenu(ctx: StudioCtx) -> impl IntoView {
    let open = ctx.export_open;
    let files_ui = super::files_panel::FilesUi::get();
    let template_open = RwSignal::new(false);
    let handoff_open = RwSignal::new(false);
    let status = RwSignal::new(None::<Result<String, String>>);
    let tasks = Tasks::here();
    let exports = super::AppSlots::get().exports;
    let project_id = ctx.project_id.get_value();
    // An export of this project runs, maybe started before the Studio was
    // left and opened again.
    let busy = Signal::derive({
        let project_id = project_id.clone();
        move || exports.running_in(&project_id).is_some()
    });
    // Back in the Studio: the export still running shows (QA-075), and the
    // result of one that ended meanwhile.
    Effect::new({
        let project_id = project_id.clone();
        move |_| {
            let next = next_status(
                exports.take_ended(&project_id),
                exports.running_in(&project_id),
                status.with_untracked(Option::is_some),
            );
            if let Some(next) = next {
                status.set(next);
            }
        }
    });
    // Numbers each message shown, so a timer only closes its own toast.
    let shown_seq = RwSignal::new(0u32);
    // The result shows as a toast for a few seconds, then leaves.
    Effect::new(move |_| {
        if status.with(Option::is_none) {
            return;
        }
        let shown = shown_seq.get_untracked().wrapping_add(1);
        shown_seq.set(shown);
        tasks.spawn(async move {
            gloo_timers::future::TimeoutFuture::new(TOAST_MS).await;
            // The menu may be gone (the user left the Studio): its signals
            // are disposed then, and reading them would panic.
            let Some(current) = shown_seq.try_get_untracked() else {
                return;
            };
            if toast_expired(busy.get_untracked(), current, shown) {
                status.set(None);
            }
        });
    });

    // On a film's tab, the composition it was rendered from, asked each
    // time the menu opens (a render may have just written the film).
    let film_source = LocalResource::new(move || {
        let film = ctx.active().filter(|p| is_film(p) && open.get());
        async move {
            let film = film?;
            let path = format!("{}/export/mp4-source?file={}", ctx.base(), api::seg(&film));
            api::get::<serde_json::Value>(&path)
                .await
                .ok()?
                .get("fileName")?
                .as_str()
                .map(str::to_owned)
        }
    });
    // The group unfolded in the menu (Image ▸, PowerPoint ▸).
    let expanded = RwSignal::new(None::<Group>);
    Effect::new(move |_| {
        if !open.get() {
            expanded.set(None);
        }
    });
    let export = move |format: Format| {
        open.set(false);
        let file = ctx.active_untracked();
        if format.needs_file() && file.is_none() {
            return;
        }
        let project = ctx
            .project
            .with_untracked(|p| p.as_ref().map(|p| p.name.clone()))
            .unwrap_or_else(|| "project".to_owned());
        let name = match &file {
            Some(f) if format.needs_file() => download_name(stem(f), format),
            _ => download_name(&project, format),
        };
        status.set(Some(Ok(tf(T::Exporting, &[format.ext()]))));
        let job = ExportJob {
            project: ctx.project_id.get_value(),
            file: file.clone().filter(|_| format.needs_file()),
            format,
        };
        // The same file in the same format is exporting already (maybe
        // from before the Studio was left): its toast stays, its file
        // comes once.
        if !exports.start(&job) {
            return;
        }
        let base = ctx.base();
        // Not a screen task: the export and its download go on when the
        // Studio is left; the result goes through `exports`, which the
        // Export menu shown then reads.
        tasks::detached(async move {
            let outcome = run_export(&base, format, file, &project, &name).await;
            exports.finish(&job, outcome);
        });
    };

    let open_folder = move |_| {
        open.set(false);
        tasks.spawn(async move {
            let path = format!("{}/handoff/open", ctx.base());
            match api::post::<_, OkResponse>(&path, &json!({})).await {
                Ok(_) => status.set(Some(Ok(t(T::FolderOpened).to_owned()))),
                Err(e) => status.set(Some(Err(api::failure(T::HandoffFailed, &e)))),
            }
        });
    };
    let copy_prompt = move |_| {
        open.set(false);
        tasks.spawn(async move {
            let path = format!("{}/handoff", ctx.base());
            let res = match api::get::<HandoffResponse>(&path).await {
                Ok(h) => copy_text(&h.prompt)
                    .await
                    .map_err(|e| tf(T::HandoffFailed, &[&e])),
                Err(e) => Err(api::failure(T::HandoffFailed, &e)),
            };
            match res {
                Ok(()) => status.set(Some(Ok(t(T::PromptCopied).to_owned()))),
                Err(e) => status.set(Some(Err(e))),
            }
        });
    };

    view! {
        <div class="menu-wrap">
            // The way out of the main flow: primary once there is a file.
            <button
                class="btn small"
                class:primary=move || ctx.active().is_some()
                class:active=move || open.get()
                data-testid="export"
                aria-haspopup="menu"
                aria-expanded=move || open.get().to_string()
                // The name stays when a narrow bar hides the word (#566).
                aria-label=t(T::Export)
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {icon(Glyph::Export)}
                <span class="btn-label">{t(T::Export)}</span>
                {icon(Glyph::ChevronDown)}
            </button>
            <Show when=move || open.get()>
                <MenuScrim on_close=move || open.set(false)/>
                <div class="menu" role="menu" data-testid="export-menu" aria-label=t(T::Export)
                    on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                    {move || {
                        let path = ctx.active();
                        rows_for(path.as_deref(), ctx.export_fit.get(), film_source.get().flatten().is_some())
                            .into_iter()
                            .map(|row| match row {
                                Row::One(f) => format_item(f, export, false).into_any(),
                                Row::Group(g) => {
                                    let unfolded = move || expanded.get() == Some(g);
                                    view! {
                                        <button
                                            class="menu-item"
                                            role="menuitem"
                                            data-testid=g.testid()
                                            aria-haspopup="true"
                                            aria-expanded=move || unfolded().to_string()
                                            on:click=move |_| expanded.update(|e| *e = if *e == Some(g) { None } else { Some(g) })
                                        >
                                            {icon(g.glyph())}
                                            {g.label()}
                                            <span class="menu-hint">{move || icon(if unfolded() { Glyph::ChevronDown } else { Glyph::ChevronRight })}</span>
                                        </button>
                                        {move || unfolded().then(|| g
                                            .formats()
                                            .iter()
                                            .map(|&f| format_item(f, export, true))
                                            .collect_view())}
                                    }
                                    .into_any()
                                }
                            })
                            .collect_view()
                    }}
                    <div class="menu-sep">{t(T::FileSection)}</div>
                    <button class="menu-item" role="menuitem" data-testid="file-new-tab" disabled=move || ctx.active().is_none()
                        on:click=move |_| { open.set(false); if let Some(p) = ctx.active_untracked() { super::files_panel::open_in_new_tab(ctx, &p); } }>
                        {icon(Glyph::ExternalLink)}{t(T::OpenInNewTab)}
                    </button>
                    <button class="menu-item" role="menuitem" data-testid="file-copy-path" disabled=move || ctx.active().is_none()
                        on:click=move |_| { open.set(false); if let Some(p) = ctx.active_untracked() { super::files_panel::copy_path(ctx, files_ui, &p, true); } }>
                        {icon(Glyph::Link)}{t(T::CopyFullPath)}
                    </button>
                    <button class="menu-item" role="menuitem" data-testid="file-download" disabled=move || ctx.active().is_none()
                        on:click=move |_| { open.set(false); if let Some(p) = ctx.active_untracked() { super::files_panel::download_file(ctx, &p); } }>
                        {icon(Glyph::Download)}{t(T::DownloadFile)}
                    </button>
                    <button class="menu-item" role="menuitem" data-testid="save-template" disabled=move || !ctx.active().is_some_and(|p| super::studio::is_html_path(&p))
                        on:click=move |ev| { super::focus::to_menu_button(&ev); open.set(false); template_open.set(true); }>
                        {icon(Glyph::Grid)}{t(T::SaveAsTemplate)}
                    </button>
                    <div class="menu-sep">{t(T::Handoff)}</div>
                    {menu_item(Glyph::FolderOpen, t(T::HandoffOpenFolder), "handoff-open", open_folder)}
                    <button class="menu-item" role="menuitem" data-testid="handoff-copy" on:click=copy_prompt>
                        {icon(Glyph::Handoff)}
                        {t(T::HandoffCopyPrompt)}
                        <span class="menu-hint">{format!("{}⇧K", super::shortcuts::modifier())}</span>
                    </button>
                    <button class="menu-item" role="menuitem" data-testid="finalize" disabled=move || ctx.live_run.with(Option::is_some)
                        on:click=move |_| { open.set(false); finalize(ctx); }>
                        {icon(Glyph::Markdown)}
                        {move || finalize_label(ctx)}
                    </button>
                    {menu_item(Glyph::Settings, t(T::HandoffChoose), "handoff-options", move |ev| { super::focus::to_menu_button(&ev); open.set(false); handoff_open.set(true); })}
                </div>
            </Show>
            <Show when=move || template_open.get()>
                <super::export_extra::SaveTemplateDialog ctx=ctx open=template_open status=status/>
            </Show>
            <Show when=move || handoff_open.get()>
                <super::export_extra::HandoffDialog ctx=ctx open=handoff_open status=status/>
            </Show>
            <div class="toast-region" aria-live="polite">
                {move || status.get().map(|s| {
                    let (error, text) = match s {
                        Ok(m) => (false, m),
                        Err(e) => (true, e),
                    };
                    let glyph = if error {
                        Glyph::Warning
                    } else if busy.get() {
                        Glyph::Loader
                    } else {
                        Glyph::CheckCircle
                    };
                    view! {
                        <div class="toast" class:error=error role="status" data-testid="export-status">
                            <span class="toast-ico" class:spin=move || busy.get()>{icon(glyph)}</span>
                            <span class="toast-text">{text}</span>
                            <button class="chip-x" aria-label=t(T::Close) on:click=move |_| status.set(None)>{icon(Glyph::Close)}</button>
                        </div>
                    }
                })}
            </div>
        </div>
    }
}

/// Exports `file` (the project for a ZIP) as `format`, saves it as `name`,
/// and says how it went; `None` when the user closed the Save dialog. It
/// reads no signal: it runs on after the Studio is left. `failed` gets the
/// HTTP status of a refused export.
async fn run_export(
    base: &str,
    format: Format,
    file: Option<String>,
    project: &str,
    name: &str,
) -> Option<Result<String, String>> {
    // What else the format has to say, what the page uses and the project
    // does not have (#693), and whether it was still adding content (#691).
    let res = match format {
        Format::Zip => api::get_bytes_with_header(
            &format!("{base}/archive?maxBytes={UI_ZIP_MAX_BYTES}"),
            od_contracts::left_out::HEADER,
        )
        .await
        .map(|(b, left_out)| (b, [left_out, None, None])),
        Format::Markdown => {
            let path = file.unwrap_or_default();
            api::get_bytes(&format!("{base}/raw/{}", api::file_path(&path)))
                .await
                .map(|b| (b, [None, None, None]))
        }
        _ => {
            let kind = match format {
                Format::Html => "html",
                Format::Pdf => "pdf",
                Format::Png | Format::Jpeg | Format::Webp => "image",
                Format::Mp4 => "mp4",
                Format::PptxEditable => "pptx-editable",
                _ => "pptx",
            };
            let mut body = json!({ "fileName": file, "title": project });
            if format == Format::Png {
                body["imageFormat"] = json!("png");
            } else if format == Format::Jpeg {
                body["imageFormat"] = json!("jpeg");
            } else if format == Format::Webp {
                body["imageFormat"] = json!("webp");
            }
            // An MP4 says how many audio tracks it mixes; a long page's
            // image whether it was scaled or cut (#450); an HTML file what
            // its scripts load and it does not hold (#661).
            let header = match kind {
                "image" => od_contracts::page_fit::HEADER,
                "html" => od_contracts::missing_files::HEADER,
                _ => "x-od-audio-tracks",
            };
            let headers = [
                header,
                od_contracts::missing_files::ABSENT_HEADER,
                od_contracts::late_content::HEADER,
            ];
            api::post_bytes_with_headers(&format!("{base}/export/{kind}"), &body, headers).await
        }
    };
    let (bytes, [note_header, absent, late]) = match res {
        Ok(r) => r,
        Err(e) => return Some(Err(api::failure_with_ref(T::ExportFailed, &e))),
    };
    // In the app, the Save dialog: the toast then names the file really
    // written and where (QA-048); a download could be renamed
    // (`index (1).pdf`) behind its back.
    let saved = match super::desktop::save_file(&bytes, name).await {
        // Outside the app (or a shell without the command): the
        // browser's download, as before.
        Err(e) if e == super::desktop::UNSUPPORTED => {
            download(&bytes, name, format.mime());
            Ok(Some(name.to_owned()))
        }
        other => other,
    };
    match saved {
        Ok(Some(saved)) => {
            let note = match format {
                Format::Png | Format::Jpeg | Format::Webp => page_fit_note(note_header.as_deref()),
                Format::Html => missing_files_note(note_header.as_deref()),
                Format::Zip => zip_left_out(note_header.as_deref())
                    .map_or_else(String::new, |n| format!(" · {n}")),
                _ => audio_note(note_header.and_then(|n| n.trim().parse().ok())),
            };
            let absent = absent_files_note(absent.as_deref());
            let late = late_note(late.as_deref());
            mark_exported(base).await;
            Some(Ok(format!(
                "{}{note}{absent}{late}",
                tf(T::Exported, &[&saved])
            )))
        }
        Ok(None) => None,
        Err(e) => Some(Err(tf(T::ExportFailed, &[&e]))),
    }
}

/// A menu item that exports `f`; `nested` under its group's name.
fn format_item(f: Format, export: impl Fn(Format) + 'static, nested: bool) -> impl IntoView {
    view! {
        <button
            class="menu-item"
            class:menu-sub=nested
            role="menuitem"
            data-testid=f.testid()
            on:click=move |_| export(f)
        >
            {icon(f.glyph())}
            {if nested { f.short_label() } else { f.label() }}
        </button>
    }
}

/// DESIGN.md state of the project: missing, current, or older than the
/// newest page (the spec is stale).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DesignMd {
    Missing,
    Current,
    Stale,
}

pub(super) fn design_md_state(files: &[od_contracts::ProjectFile]) -> DesignMd {
    let Some(spec) = files.iter().find(|f| f.path == DESIGN_MD) else {
        return DesignMd::Missing;
    };
    let newest_page = files
        .iter()
        .filter(|f| super::studio::is_html_path(&f.path))
        .map(|f| f.mtime)
        .fold(f64::MIN, f64::max);
    if newest_page > spec.mtime {
        DesignMd::Stale
    } else {
        DesignMd::Current
    }
}

/// The hand-off spec file at the project root.
const DESIGN_MD: &str = "DESIGN.md";

fn finalize_label(ctx: StudioCtx) -> &'static str {
    match ctx.files.with(|f| design_md_state(f)) {
        DesignMd::Missing => t(T::Finalize),
        DesignMd::Current => t(T::Refinalize),
        DesignMd::Stale => t(T::RefinalizeStale),
    }
}

/// Asks the agent to write (or refresh) `DESIGN.md`, the design package a
/// coding agent starts from.
fn finalize(ctx: StudioCtx) {
    ctx.send_prepared(t(T::FinalizePrompt).to_owned(), None, ctx.shell);
}

/// What the export toast adds for a long page's image (#450): the
/// [`od_contracts::page_fit::HEADER`] in words; nothing when absent.
fn page_fit_note(header: Option<&str>) -> String {
    use od_contracts::page_fit::{PageFit, group};
    match header.and_then(PageFit::parse) {
        None => String::new(),
        Some(PageFit {
            page_height,
            cut_at: Some(cut),
            ..
        }) => format!(
            " · {}",
            tf(T::ExportImageCut, &[&group(cut), &group(page_height)])
        ),
        Some(fit) => format!(
            " · {}",
            tf(
                T::ExportImageScaled,
                &[&group(fit.page_height), &fit.scale_percent.to_string()]
            )
        ),
    }
}

/// What the export toast adds when the page was still adding content as it
/// was exported (#691): the [`od_contracts::late_content::HEADER`] in words;
/// nothing when absent.
fn late_note(header: Option<&str>) -> String {
    if od_contracts::late_content::is_late(header) {
        format!(" · {}", t(T::ExportLate))
    } else {
        String::new()
    }
}

/// What a ZIP does not hold, in words ([`od_contracts::left_out::HEADER`],
/// #662); `None` when it holds everything.
pub(super) fn zip_left_out(header: Option<&str>) -> Option<String> {
    header
        .and_then(od_contracts::left_out::LeftOut::parse)
        .map(|l| tf(T::NotInZip, &[&l.list(MISSING_NAMED)]))
}

/// How many missing files the toast names; the rest is a count.
const MISSING_NAMED: usize = 3;

/// What the export toast adds when the page uses project files an HTML
/// export does not hold (#661): the
/// [`od_contracts::missing_files::HEADER`] in words; nothing when absent.
fn missing_files_note(header: Option<&str>) -> String {
    files_note(T::ExportHtmlMissing, header)
}

/// What the export toast adds when the page uses files the project does not
/// have (#693): the [`od_contracts::missing_files::ABSENT_HEADER`] in words;
/// nothing when absent.
fn absent_files_note(header: Option<&str>) -> String {
    files_note(T::ExportAbsentFiles, header)
}

fn files_note(note: T, header: Option<&str>) -> String {
    use od_contracts::missing_files::MissingFiles;
    header
        .and_then(MissingFiles::parse)
        .map_or_else(String::new, |m| {
            format!(" · {}", tf(note, &[&m.list(MISSING_NAMED)]))
        })
}

#[cfg(test)]
mod tests {
    use super::{
        DesignMd, absent_files_note, audio_note, design_md_state, late_note, missing_files_note,
        page_fit_note, toast_expired,
    };
    use od_contracts::{FileKind, ProjectFile};

    fn file(path: &str, mtime: f64) -> ProjectFile {
        ProjectFile {
            name: path.to_owned(),
            path: path.to_owned(),
            entry_type: "file".to_owned(),
            size: 1,
            mtime,
            kind: FileKind::Text,
            mime: "text/plain".to_owned(),
            artifact_kind: None,
            artifact_manifest: None,
        }
    }

    #[test]
    fn design_md_is_stale_once_a_page_is_newer() {
        assert_eq!(
            design_md_state(&[file("index.html", 5.0)]),
            DesignMd::Missing
        );
        let spec = file("DESIGN.md", 10.0);
        assert_eq!(
            design_md_state(&[spec.clone(), file("index.html", 5.0)]),
            DesignMd::Current
        );
        assert_eq!(
            design_md_state(&[spec, file("a/b.html", 11.0)]),
            DesignMd::Stale
        );
    }

    #[test]
    fn the_menu_lists_only_what_the_open_file_exports_to() {
        use super::{ExportFit, Format, Group, Row, rows_for};
        assert_eq!(rows_for(None, None, false), [Row::One(Format::Zip)]);
        let deck = ExportFit {
            slides: 3,
            composition: false,
        };
        let page = rows_for(Some("deck.html"), Some(deck), false);
        assert!(page.contains(&Row::Group(Group::Image)));
        assert!(page.contains(&Row::Group(Group::PowerPoint)));
        assert!(!page.contains(&Row::One(Format::Mp4)));
        assert!(!page.contains(&Row::One(Format::Markdown)));
        assert_eq!(
            rows_for(Some("notes.md"), None, false),
            [Row::One(Format::Zip), Row::One(Format::Markdown)]
        );
        // A React component previews but exports only with its project
        // (the JSX exports were removed in beta.87).
        assert_eq!(
            rows_for(Some("ui/Card.tsx"), None, false),
            [Row::One(Format::Zip)]
        );
        // Every format is reachable once.
        let mut all: Vec<Format> = super::ROWS
            .iter()
            .flat_map(|r| match r {
                Row::One(f) => vec![*f],
                Row::Group(g) => g.formats().to_vec(),
            })
            .collect();
        all.dedup();
        assert_eq!(all.len(), 10);
    }

    #[test]
    fn an_mp4_export_says_how_much_sound_it_carries() {
        assert_eq!(audio_note(None), "");
        assert!(audio_note(Some(0)).contains("no audio"));
        assert!(audio_note(Some(1)).contains("1 audio track"));
        assert!(audio_note(Some(2)).contains("2 audio tracks"));
    }

    #[test]
    fn an_export_that_may_miss_content_says_so() {
        assert_eq!(late_note(None), "");
        assert_eq!(late_note(Some("0")), "");
        let note = late_note(Some(od_contracts::late_content::VALUE));
        assert!(note.contains("some of it may be missing"), "{note}");
    }

    #[test]
    fn a_long_pages_image_says_it_was_scaled_or_cut() {
        assert_eq!(page_fit_note(None), "");
        assert_eq!(page_fit_note(Some("garbage")), "");
        let scaled = page_fit_note(Some("page=30379; scale=66"));
        assert!(
            scaled.contains("30,379 px") && scaled.contains("66%"),
            "{scaled}"
        );
        let cut = page_fit_note(Some("page=100000; scale=50; cut=40000"));
        assert!(
            cut.contains("40,000 px") && cut.contains("100,000 px") && cut.contains("PDF"),
            "{cut}"
        );
    }

    #[test]
    fn an_html_export_names_the_files_it_does_not_hold() {
        assert_eq!(missing_files_note(None), "");
        assert_eq!(missing_files_note(Some("garbage")), "");
        let note = missing_files_note(Some("total=5; files=img/tea.png,b.png,c.png,d.png"));
        assert!(
            note.contains("img/tea.png, b.png, c.png +2") && note.contains("ZIP"),
            "{note}"
        );
    }

    /// #693: no advice to export a ZIP, which would not have them either.
    #[test]
    fn an_export_names_the_files_the_project_does_not_have() {
        assert_eq!(absent_files_note(None), "");
        assert_eq!(absent_files_note(Some("garbage")), "");
        let note = absent_files_note(Some("total=4; files=img/tea.png,b.png,c.png,d.png"));
        assert_eq!(
            note,
            " · the page uses files that are not in the project: img/tea.png, b.png, c.png +1"
        );
    }

    #[test]
    fn a_zip_names_the_folders_it_does_not_hold() {
        use super::zip_left_out;
        assert_eq!(zip_left_out(None), None);
        assert_eq!(zip_left_out(Some("garbage")), None);
        let note = zip_left_out(Some("total=5; files=node_modules,.git,venv,lib")).unwrap();
        assert!(note.contains("node_modules, .git, venv +2"), "{note}");
    }

    #[test]
    fn a_films_tab_offers_mp4_when_a_composition_renders_it() {
        use super::{Format, Row, rows_for};
        assert!(rows_for(Some("film.mp4"), None, true).contains(&Row::One(Format::Mp4)));
        assert!(rows_for(Some("Renders/Film.MP4"), None, true).contains(&Row::One(Format::Mp4)));
        assert!(!rows_for(Some("film.mp4"), None, false).contains(&Row::One(Format::Mp4)));
        // Only MP4: no page to print or capture there.
        assert_eq!(
            rows_for(Some("film.mp4"), None, true),
            [Row::One(Format::Zip), Row::One(Format::Mp4)]
        );
        // A page is still judged by what its preview says.
        assert!(!rows_for(Some("index.html"), None, true).contains(&Row::One(Format::Mp4)));
    }

    #[test]
    fn an_export_is_never_named_with_a_cut_mark() {
        use super::{Format, download_name};
        assert_eq!(
            download_name("Deck 5 slide … Sli…", Format::Zip),
            "Deck 5 slide.zip"
        );
        assert_eq!(
            download_name("Tea shop for Hanoi st...", Format::Pdf),
            "Tea shop for Hanoi.pdf"
        );
        assert_eq!(
            download_name("Deck … about tea", Format::Pdf),
            "Deck about tea.pdf"
        );
        assert_eq!(download_name("…", Format::Zip), "project.zip");
        assert_eq!(
            download_name("Deck…", Format::PptxEditable),
            "Deck-editable.pptx"
        );
        assert_eq!(download_name("v1.2 deck", Format::Pdf), "v1.2 deck.pdf");
    }

    #[test]
    fn a_plain_page_is_not_offered_powerpoint_or_mp4() {
        // QA-031: the daemon answers 422 for both on a page without slides
        // or a composition root.
        use super::{ExportFit, Format, Group, Row, rows_for};
        for fit in [None, Some(ExportFit::default())] {
            let page = rows_for(Some("index.html"), fit, false);
            assert!(page.contains(&Row::One(Format::Pdf)));
            assert!(page.contains(&Row::Group(Group::Image)));
            assert!(!page.contains(&Row::Group(Group::PowerPoint)), "{fit:?}");
            assert!(!page.contains(&Row::One(Format::Mp4)), "{fit:?}");
        }
        let motion = ExportFit {
            slides: 0,
            composition: true,
        };
        let page = rows_for(Some("index.html"), Some(motion), false);
        assert!(page.contains(&Row::One(Format::Mp4)));
        assert!(!page.contains(&Row::Group(Group::PowerPoint)));
    }

    #[test]
    fn a_second_press_on_a_running_export_does_not_start_it_again() {
        // QA-075: back in the Studio mid-MP4, MP4 again joins the running one.
        use super::{ExportJob, Format, start_job};
        let job = |project: &str, file: Option<&str>, format| ExportJob {
            project: project.to_owned(),
            file: file.map(str::to_owned),
            format,
        };
        let mut running = Vec::new();
        let mp4 = job("p1", Some("film/index.html"), Format::Mp4);
        assert!(start_job(&mut running, &mp4));
        assert!(!start_job(&mut running, &mp4));
        assert_eq!(running.len(), 1);
        // Another format, file or project is another export.
        assert!(start_job(
            &mut running,
            &job("p1", Some("film/index.html"), Format::Pdf)
        ));
        assert!(start_job(
            &mut running,
            &job("p1", Some("other.html"), Format::Mp4)
        ));
        assert!(start_job(
            &mut running,
            &job("p2", Some("film/index.html"), Format::Mp4)
        ));
        assert_eq!(running.len(), 4);
    }

    #[test]
    fn an_ended_export_reaches_the_menu_even_with_nothing_to_say() {
        use super::{ExportJob, Exports, Format};
        use leptos::prelude::Owner;
        Owner::new().with(|| {
            let exports = Exports::new();
            let job = ExportJob {
                project: "p1".to_owned(),
                file: Some("film/index.html".to_owned()),
                format: Format::Mp4,
            };
            assert!(exports.start(&job));
            assert_eq!(exports.running_in("p1"), Some(Format::Mp4));
            assert_eq!(exports.take_ended("p1"), None);
            // The Save dialog closed: the menu still hears of it, so its
            // "Exporting mp4…" toast closes.
            exports.finish(&job, None);
            assert_eq!(exports.running_in("p1"), None);
            assert_eq!(exports.take_ended("p1"), Some(None));
            assert_eq!(exports.take_ended("p1"), None);
            // A result goes to its own project's menu, the latest one.
            assert!(exports.start(&job));
            exports.finish(&job, Some(Err("first".to_owned())));
            assert!(exports.start(&job));
            exports.finish(&job, Some(Ok("Exported index.mp4".to_owned())));
            assert_eq!(exports.take_ended("p2"), None);
            assert_eq!(
                exports.take_ended("p1"),
                Some(Some(Ok("Exported index.mp4".to_owned())))
            );
        });
    }

    #[test]
    fn a_closed_save_dialog_does_not_hide_another_export_s_result() {
        use super::{ExportJob, Exports, Format};
        use leptos::prelude::Owner;
        Owner::new().with(|| {
            let exports = Exports::new();
            let job = |format| ExportJob {
                project: "p1".to_owned(),
                file: Some("film/index.html".to_owned()),
                format,
            };
            let (mp4, pdf) = (job(Format::Mp4), job(Format::Pdf));
            // Away from the Studio: the MP4 fails, then the PDF's Save
            // dialog is closed.
            assert!(exports.start(&mp4));
            assert!(exports.start(&pdf));
            exports.finish(&mp4, Some(Err("render failed".to_owned())));
            exports.finish(&pdf, None);
            assert_eq!(
                exports.take_ended("p1"),
                Some(Some(Err("render failed".to_owned())))
            );
            // The other way round, the later result shows.
            assert!(exports.start(&mp4));
            assert!(exports.start(&pdf));
            exports.finish(&pdf, None);
            exports.finish(&mp4, Some(Ok("Exported index.mp4".to_owned())));
            assert_eq!(
                exports.take_ended("p1"),
                Some(Some(Ok("Exported index.mp4".to_owned())))
            );
        });
    }

    #[test]
    fn the_toast_follows_what_ended_even_a_closed_save_dialog() {
        use super::{Format, next_status};
        // A closed Save dialog: "Exporting…" closes, whatever shows.
        assert_eq!(next_status(Some(None), None, true), Some(None));
        assert_eq!(next_status(Some(None), Some(Format::Pdf), true), Some(None));
        let done = Some(Ok("Exported index.mp4".to_owned()));
        assert_eq!(next_status(Some(done.clone()), None, true), Some(done));
        // Still running: "Exporting…" when nothing shows, else as is.
        assert!(matches!(
            next_status(None, Some(Format::Mp4), false),
            Some(Some(Ok(text))) if text.contains("mp4")
        ));
        assert_eq!(next_status(None, Some(Format::Mp4), true), None);
        assert_eq!(next_status(None, None, false), None);
    }

    #[test]
    fn a_toast_closes_only_over_itself_and_not_mid_export() {
        assert!(toast_expired(false, 3, 3));
        // A newer message, even with the same text, has its own number and
        // keeps its full time on screen.
        assert!(!toast_expired(false, 4, 3));
        // "Exporting…" stays until the export ends, however long it takes.
        assert!(!toast_expired(true, 3, 3));
    }
}
