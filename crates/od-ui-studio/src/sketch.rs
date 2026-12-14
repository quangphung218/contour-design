//! Sketches (Studio files ▸ New sketch): a `*.sketch.json` file drawn on a
//! white board with the Draw tool's pen, box and text, saved as you draw,
//! and sent to the chat as a PNG for the agent to build from.

use super::api;
use super::file_state::{Autosave, OnDisk, ReadState, Save, read_error_banner};
use super::files_panel::{FilesUi, SaveError, content_url, replace_content};
use super::icons::{Glyph, icon};
use super::lib_ui::ChangedElsewhere;
use super::preview_tools::{DRAW_COLORS, DrawSurface, compose, draw_controls, save_png};
use super::studio::StudioCtx;
use super::tasks::Tasks;
use crate::file_tree as ft;
use crate::i18n::{T, t, tf};
use crate::sketch_model::{History, Pen, SketchFile};
use leptos::prelude::*;
use od_contracts::{ContentEncoding, FileResponse, WriteFileRequest};

/// Quiet time before a sketch is saved, ms.
const SAVE_DELAY_MS: u32 = 700;

#[must_use]
pub fn is_sketch(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".sketch.json")
}

async fn create(ctx: StudioCtx, path: String, sketch: &SketchFile) -> Result<String, String> {
    let req = WriteFileRequest {
        name: path,
        content: serde_json::to_string(sketch).map_err(|e| e.to_string())?,
        encoding: ContentEncoding::Utf8,
        overwrite: Some(false),
        artifact_manifest: None,
    };
    api::post::<_, FileResponse>(&format!("{}/files", ctx.base()), &req)
        .await
        .map(|r| r.file.path)
        .map_err(|e| ctx.failed_to(T::FileCreateFailed, &e))
}

/// Creates a blank sketch in `dir` (`sketches/` at the root) and opens it.
pub fn new_sketch(ctx: StudioCtx, ui: FilesUi, dir: String) {
    let dir = if dir.is_empty() {
        "sketches".to_owned()
    } else {
        dir
    };
    let existing: Vec<String> = ctx
        .files
        .with_untracked(|f| f.iter().map(|f| f.path.clone()).collect());
    let path = ft::free_name(&existing, &dir, "sketch", "sketch.json");
    ctx.tasks.spawn(async move {
        match create(ctx, path, &SketchFile::blank()).await {
            Ok(p) => {
                ctx.refresh_files();
                ui.refresh(ctx);
                ui.open.update(|o| {
                    o.insert(ft::parent(&p).to_owned());
                });
                ctx.open_file(&p);
            }
            Err(e) => ctx.notice.set(Some(e)),
        }
    });
}

/// The drawing in a sketch file's text, or why it cannot be read: a file
/// cut short by a write in progress, or not a sketch. Shown blank, the
/// next stroke would save over it (QA-084). An empty file holds nothing
/// to lose and opens blank.
fn read_sketch(text: &str) -> Result<SketchFile, String> {
    if text.trim().is_empty() {
        return Ok(SketchFile::blank());
    }
    serde_json::from_str(text).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveState {
    Clean,
    Saving,
    Done,
    Failed,
}

/// The sketch editor shown in place of the preview.
#[component]
pub fn SketchView(ctx: StudioCtx, path: String) -> impl IntoView {
    let ui = FilesUi::get();
    let history = RwSignal::new(History::default());
    let pen = RwSignal::new(Pen::Free);
    let color = RwSignal::new(DRAW_COLORS[0]);
    let canvas_ref = NodeRef::<leptos::html::Canvas>::new();
    // Loaded only once the file is read: it turns the autosave on.
    let read = RwSignal::new(ReadState::<()>::default());
    let saved = RwSignal::new(SaveState::Clean);
    let busy = RwSignal::new(false);
    let size = StoredValue::new((SketchFile::WIDTH, SketchFile::HEIGHT));
    // What the file holds as far as this editor knows, and its tag (#438).
    let on_disk = StoredValue::new(OnDisk::default());
    // A save found the file changed since: the drawing stays, the user
    // picks Reload or Save anyway; no autosave goes meanwhile.
    let conflict = RwSignal::new(false);
    let path = StoredValue::new(path);
    let tasks = Tasks::here();
    // The drawing as a save writes it.
    let drawn = move || {
        let (width, height) = size.get_value();
        serde_json::to_string(&SketchFile {
            version: 1,
            width,
            height,
            strokes: history.with_untracked(|h| h.strokes().to_vec()),
        })
        .ok()
    };
    // Whether the drawing differs from the file as last read or sent: as a
    // save would write it, so a file the agent wrote otherwise (spaces,
    // keys in another order) is no change.
    let dirty = move || {
        let disk = on_disk.with_value(|d| read_sketch(&d.text).ok());
        disk.and_then(|f| serde_json::to_string(&f).ok()) != drawn()
    };
    // `force`: Reload (drops what is drawn since).
    let read_file = move |force: bool| {
        read.update(ReadState::retry);
        // Read before the task: its first step runs even after the view went.
        let url = content_url(ctx, &path.get_value());
        let started = on_disk.with_value(OnDisk::start_read);
        tasks.spawn(async move {
            let got = api::get_text_tagged(&url).await;
            let loaded = read.with_untracked(ReadState::loaded);
            let res = match got {
                // A file cut short by a write in progress is not shown
                // over the drawing: the read after the write shows it.
                Ok(got) => read_sketch(&got.value).map(|file| {
                    let shown = if force {
                        on_disk.update_value(|d| d.reloaded(got.value, got.tag));
                        conflict.set(false);
                        saved.set(SaveState::Clean);
                        true
                    } else {
                        let dirty = loaded && dirty();
                        let mut shown = false;
                        on_disk.update_value(|d| {
                            shown = d.read(started, got.value, got.tag, loaded, dirty);
                        });
                        shown
                    };
                    if shown {
                        size.set_value((file.width.max(1), file.height.max(1)));
                        history.set(History::from_strokes(file.strokes));
                    }
                }),
                Err(e) => Err(ctx.failed(&e)),
            };
            read.update(|r| r.read(res));
        });
    };
    let load = move || read_file(false);
    // Load, and again when the file changes on disk (the agent, another
    // window) unless the drawing has changes not saved.
    Effect::new(move |_| {
        ctx.preview_rev.track();
        load();
    });
    let again = StoredValue::new_local(None::<Autosave>);
    // Sends `body` over the copy tagged `tag` (`api::ANY`: Save anyway).
    let send = move |save: Save, body: String, tag: String| {
        saved.set(SaveState::Saving);
        let mut sent = None;
        on_disk.update_value(|d| sent = Some(d.sent(body.clone())));
        let Some(sent) = sent else { return };
        // Started here: on leaving, the save runs after the view is disposed.
        let work = replace_content(
            ctx,
            tasks,
            &path.get_value(),
            &body,
            &tag,
            "Sketch",
            T::MdSaveFailed,
            save,
        );
        tasks.spawn_then(work, move |res| {
            let written = res.as_ref().ok().map(|(_, tag)| tag.clone());
            let went = res.is_ok();
            on_disk.update_value(|d| d.landed(sent, written));
            match &res {
                Ok(_) => {}
                Err(SaveError::Changed { .. }) => {
                    save.failed();
                    conflict.set(true);
                }
                Err(SaveError::Failed(_)) => save.failed(),
            }
            if save.is_latest() {
                saved.set(match res {
                    Ok(_) => SaveState::Done,
                    Err(SaveError::Changed { .. }) => SaveState::Clean,
                    Err(SaveError::Failed(_)) => SaveState::Failed,
                });
            }
            if went && let Some(a) = again.get_value() {
                a.flush();
            }
        });
    };
    // Saved a moment after the last change, and at once when the view
    // goes (tab switch, leaving the Studio) with a change not saved yet.
    let autosave = Autosave::new(SAVE_DELAY_MS, move |save: Save| {
        if !dirty() {
            return;
        }
        let Some(body) = drawn() else {
            saved.set(SaveState::Failed);
            return;
        };
        let (tag, busy) = on_disk.with_value(|d| (d.tag.clone(), d.busy()));
        if (conflict.get_untracked() || busy) && !save.leaving() {
            save.failed();
            return;
        }
        let Some(tag) = tag else {
            // No copy read to save over: never written blind.
            save.failed();
            saved.set(SaveState::Failed);
            return;
        };
        send(save, body, tag);
    });
    again.set_value(Some(autosave));
    Effect::new(move |first: Option<()>| {
        history.track();
        if first.is_none() || !read.with_untracked(ReadState::loaded) {
            return;
        }
        autosave.changed();
    });
    let to_chat = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let (w, h) = size.get_value();
        let strokes = history.with_untracked(|h| h.strokes().to_vec());
        tasks.spawn(async move {
            let stem = path.get_value();
            let stem = stem
                .strip_suffix(".sketch.json")
                .unwrap_or(&stem)
                .to_owned();
            let res = match compose(w, h, None, &strokes) {
                Ok(png) => {
                    save_png(
                        ctx,
                        T::SketchAttachFailed,
                        format!("{stem}-{}.png", js_sys::Date::now() as u64),
                        &png,
                    )
                    .await
                }
                Err(e) => Err(tf(T::SketchAttachFailed, &[&e])),
            };
            busy.set(false);
            match res {
                Ok(p) => {
                    ctx.tools.attachments.update(|a| a.push(p.clone()));
                    ctx.refresh_files();
                    ui.say(tf(T::SketchAttached, &[ft::base(&p)]));
                }
                Err(e) => ctx.notice.set(Some(e)),
            }
        });
    };
    let (w, h) = size.get_value();
    view! {
        <div class="sketch-view" data-testid="sketch-view">
            <div class="draw-tools sketch-tools">
                {draw_controls(history, pen, color)}
                <span class="spacer"></span>
                <span class="subtle sketch-status" data-testid="sketch-status">
                    {move || match saved.get() {
                        SaveState::Clean => String::new(),
                        SaveState::Saving => t(T::Saving).to_owned(),
                        SaveState::Done => t(T::Saved).to_owned(),
                        SaveState::Failed => t(T::NotSaved).to_owned(),
                    }}
                </span>
                <button class="btn small primary" data-testid="sketch-to-chat"
                    disabled=move || busy.get() || history.with(History::is_empty)
                    on:click=to_chat>
                    {icon(Glyph::Attachment)}{t(T::SketchToChat)}
                </button>
            </div>
            <Show when=move || conflict.get()>
                <ChangedElsewhere testid="sketch-save"
                    on_reload=Callback::new(move |()| read_file(true))
                    on_save_anyway=Callback::new(move |()| {
                        conflict.set(false);
                        if let Some(body) = drawn() {
                            send(autosave.manual(), body, api::ANY.to_owned());
                        }
                    })/>
            </Show>
            <div class="sketch-board">
                <div class="sketch-paper" style=format!("aspect-ratio:{w}/{h}")>
                    {read_error_banner(read, "sketch-error", "sketch", T::SketchReadFailed, load)}
                    <Show when=move || read.with(ReadState::loaded) fallback=move || read.with(ReadState::waiting).then(|| view! { <div class="skeleton sketch-skeleton"></div> })>
                        <DrawSurface history=history pen=pen color=color canvas_ref=canvas_ref size=size.get_value() class="sketch-canvas" left_with_label=Callback::new(move |()| autosave.changed())/>
                    </Show>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sketch_is_read_with_its_strokes() {
        let text = r##"{"version":1,"width":800,"height":600,"strokes":[{"pen":"free","color":"#000","points":[[1.0,2.0]]}]}"##;
        let file = read_sketch(text).expect("a sketch");
        assert_eq!((file.width, file.height, file.strokes.len()), (800, 600, 1));
    }

    #[test]
    fn an_empty_file_opens_blank() {
        assert_eq!(read_sketch(" \n"), Ok(SketchFile::blank()));
    }

    #[test]
    fn a_file_that_is_not_a_sketch_is_not_shown_blank() {
        // Cut short by a write in progress, or another kind of file: blank,
        // the next stroke would save over it (QA-084).
        assert!(read_sketch(r#"{"version":1,"width":800,"strok"#).is_err());
        assert!(read_sketch("<html>").is_err());
    }
}
