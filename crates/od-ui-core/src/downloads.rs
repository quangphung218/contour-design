//! Saving a file the app made, shared by the Studio and the Library
//! screens. Moved from the Export menu (`od-ui-studio`, #581).

use crate::api;
use crate::i18n::{T, t, tf};
use serde_json::json;
use wasm_bindgen::JsCast;

/// Saves `bytes` as `name` through a temporary object URL.
pub fn download(bytes: &[u8], name: &str, mime: &str) -> Option<()> {
    let array = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::of1(&array);
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts).ok()?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).ok()?;
    let a: web_sys::HtmlAnchorElement = web_sys::window()?
        .document()?
        .create_element("a")
        .ok()?
        .dyn_into()
        .ok()?;
    a.set_href(&url);
    a.set_download(name);
    a.click();
    let _ = web_sys::Url::revoke_object_url(&url);
    Some(())
}

/// Settings ▸ About ▸ Your usage counts exported projects: call after a
/// file left the project (Export menu, MP4, screenshot, ZIP). `base` is
/// the project's `/api/projects/<id>`. A failure only logs, the file is
/// already saved.
pub async fn mark_exported(base: &str) {
    let path = format!("{base}/exported");
    if let Err(e) = api::post::<_, serde_json::Value>(&path, &json!({})).await {
        leptos::logging::warn!("{path}: {e}");
    }
}

/// ` · no audio` or ` · N audio tracks` after an MP4 export, from its
/// `x-od-audio-tracks` header (or `audioTracks`); empty when unknown.
pub fn audio_note(tracks: Option<u64>) -> String {
    match tracks {
        None => String::new(),
        Some(0) => format!(" · {}", t(T::ExportNoAudio)),
        Some(1) => format!(" · {}", t(T::ExportAudioTrack)),
        Some(n) => format!(" · {}", tf(T::ExportAudioTracks, &[&n.to_string()])),
    }
}
