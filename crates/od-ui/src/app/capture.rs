//! Screenshot of the preview (Studio preview toolbar): to the clipboard,
//! to the next chat message, or as a PNG download. The page is captured
//! by the bridge (`od:snapshot`), so it works without Chrome.

use super::export_menu::download;
use super::files_panel::FilesUi;
use super::icons::{Glyph, icon};
use super::preview_tools::{page_png, save_png};
use super::studio::StudioCtx;
use super::tasks::Tasks;
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use wasm_bindgen::{JsCast, JsValue};

/// Folder (in the project) for screenshots sent to the chat.
const SCREENSHOTS_DIR: &str = "screenshots";

/// Bytes of a `data:…;base64,` URL.
fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    let b64 = url.split_once(',')?.1;
    let bin = web_sys::window()?.atob(b64).ok()?;
    Some(bin.chars().map(|c| c as u8).collect())
}

fn png_blob(bytes: &[u8]) -> Result<web_sys::Blob, JsValue> {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("image/png");
    web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts)
}

async fn shot(ctx: StudioCtx) -> Result<String, String> {
    page_png(ctx.tools)
        .await
        .ok_or_else(|| t(T::ScreenshotFailed).to_owned())
}

/// Copies the page as an image. The clipboard item is made inside the
/// click with a promise of the image (WebKit needs the user gesture). The
/// snapshot is waited for on the Studio's tools: a Studio left meanwhile
/// rejects the promise rather than read them.
fn copy_to_clipboard(ctx: StudioCtx, ui: FilesUi) {
    let blob = ctx.tasks.promise(async move {
        let png = shot(ctx).await.map_err(|e| JsValue::from_str(&e))?;
        let bytes = data_url_bytes(&png).ok_or_else(|| JsValue::from_str("bad image data"))?;
        Ok(png_blob(&bytes)?.into())
    });
    let write = (|| -> Result<js_sys::Promise, JsValue> {
        let window = web_sys::window().ok_or("no window")?;
        let ctor: js_sys::Function =
            js_sys::Reflect::get(&window, &JsValue::from_str("ClipboardItem"))?
                .dyn_into()
                .map_err(|_| JsValue::from_str("no ClipboardItem"))?;
        let record = js_sys::Object::new();
        js_sys::Reflect::set(&record, &JsValue::from_str("image/png"), &blob)?;
        let item = js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&record))?;
        Ok(window
            .navigator()
            .clipboard()
            .write(&js_sys::Array::of1(&item)))
    })();
    ctx.tasks.spawn(async move {
        let res = match write {
            Ok(p) => wasm_bindgen_futures::JsFuture::from(p).await.map(|_| ()),
            Err(e) => Err(e),
        };
        match res {
            Ok(()) => ui.say(t(T::ScreenshotCopied).to_owned()),
            Err(e) => ctx.notice.set(Some(tf(
                T::ScreenshotCopyFailed,
                &[&e.as_string().unwrap_or_else(|| format!("{e:?}"))],
            ))),
        }
    });
}

/// Saves the page under `screenshots/` and attaches it to the next message;
/// `tasks` and `busy` are the menu's.
fn to_chat(ctx: StudioCtx, ui: FilesUi, tasks: Tasks, busy: RwSignal<bool>) {
    busy.set(true);
    tasks.spawn(async move {
        let res = match shot(ctx).await {
            Ok(png) => {
                let name = format!(
                    "{SCREENSHOTS_DIR}/screenshot-{}.png",
                    js_sys::Date::now() as u64
                );
                save_png(ctx, T::ScreenshotAttachFailed, name, &png).await
            }
            Err(e) => Err(e),
        };
        busy.set(false);
        match res {
            Ok(path) => {
                ctx.tools.attachments.update(|a| a.push(path));
                ctx.refresh_files();
                ui.say(t(T::ScreenshotAttached).to_owned());
            }
            Err(e) => ctx.notice.set(Some(e)),
        }
    });
}

fn save_file(ctx: StudioCtx, tasks: Tasks, busy: RwSignal<bool>) {
    busy.set(true);
    let stem = ctx
        .active_untracked()
        .map(|p| {
            let name = p.rsplit('/').next().unwrap_or(&p).to_owned();
            name.rsplit_once('.')
                .map_or(name.clone(), |(s, _)| s.to_owned())
        })
        .unwrap_or_else(|| "preview".to_owned());
    tasks.spawn(async move {
        let res = shot(ctx).await;
        busy.set(false);
        match res.map(|png| data_url_bytes(&png)) {
            Ok(Some(bytes)) => {
                download(&bytes, &format!("{stem}.png"), "image/png");
                super::export_menu::mark_exported(&ctx.base()).await;
            }
            Ok(None) => ctx.notice.set(Some(t(T::ScreenshotFailed).to_owned())),
            Err(e) => ctx.notice.set(Some(e)),
        }
    });
}

/// Screenshot of the shown page: copy, attach to the chat, save. Items of
/// the preview's `⋯` (`preview_tools::ToolMore`), which owns `tasks` and
/// `busy`: they outlive the menu, which closes as an item is picked.
#[component]
pub fn ScreenshotItems(
    ctx: StudioCtx,
    tasks: Tasks,
    busy: RwSignal<bool>,
    #[prop(into)] on_pick: Callback<()>,
) -> impl IntoView {
    let ui = FilesUi::get();
    view! {
        <div class="menu-sep" role="presentation">{icon(Glyph::Screenshot)}{t(T::Screenshot)}</div>
        <button class="menu-item" data-testid="screenshot-copy" disabled=move || busy.get()
            on:click=move |_| { on_pick.run(()); copy_to_clipboard(ctx, ui); }>
            {icon(Glyph::Clipboard)}{t(T::ScreenshotCopy)}
        </button>
        <button class="menu-item" data-testid="screenshot-chat" disabled=move || busy.get()
            on:click=move |_| { on_pick.run(()); to_chat(ctx, ui, tasks, busy); }>
            {icon(Glyph::Attachment)}{t(T::ScreenshotToChat)}
        </button>
        <button class="menu-item" data-testid="screenshot-save" disabled=move || busy.get()
            on:click=move |_| { on_pick.run(()); save_file(ctx, tasks, busy); }>
            {icon(Glyph::Download)}{t(T::ScreenshotSave)}
        </button>
    }
}
