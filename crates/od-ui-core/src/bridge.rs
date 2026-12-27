//! Talking to preview iframes over `postMessage` (the host side of
//! `bridges/od-bridge.js`).

use crate::preview_bridge::BridgeMsg;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{HtmlIFrameElement, MessageEvent};

/// The live preview frame.
pub const MAIN_FRAME: &str = "iframe[data-testid=\"preview\"]";
/// Deck thumbnails carry `data-thumb="<index>"`.
pub const THUMB_FRAMES: &str = "iframe[data-thumb]";

/// Who sent a bridge message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Main,
    Thumb(u32),
}

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

fn frame(selector: &str) -> Option<HtmlIFrameElement> {
    document()?.query_selector(selector).ok()??.dyn_into().ok()
}

/// Posts `msg` (JSON) to `frame`'s window. Previews run in an opaque
/// origin, so the target origin is `*`; nothing secret is sent.
pub fn post(frame: &HtmlIFrameElement, msg: &serde_json::Value) {
    let Some(win) = frame.content_window() else {
        return;
    };
    if let Ok(js) = js_sys::JSON::parse(&msg.to_string()) {
        let _ = win.post_message(&js, "*");
    }
}

/// The live preview frame's height in CSS pixels, the frame's own (the
/// zoom scales it as a whole), as the bridge's rects measure.
pub fn main_frame_height() -> Option<f64> {
    frame(MAIN_FRAME).map(|f| f64::from(f.client_height()))
}

/// Where the live preview frame is in the window.
pub fn main_rect() -> Option<web_sys::DomRect> {
    frame(MAIN_FRAME).map(|f| f.get_bounding_client_rect())
}

/// How large the zoom shows a pixel of the live preview frame.
pub fn main_scale() -> Option<f64> {
    let f = frame(MAIN_FRAME)?;
    let width = f64::from(f.offset_width());
    (width > 0.0).then(|| f.get_bounding_client_rect().width() / width)
}

pub fn post_main(msg: &serde_json::Value) {
    if let Some(f) = frame(MAIN_FRAME) {
        post(&f, msg);
    }
}

/// Gives the live preview frame the focus: the page inside may then focus
/// one of its elements.
pub fn focus_main() {
    if let Some(f) = frame(MAIN_FRAME) {
        let _ = f.focus();
    }
}

pub fn post_thumb(index: u32, msg: &serde_json::Value) {
    if let Some(f) = frame(&format!("iframe[data-thumb=\"{index}\"]")) {
        post(&f, msg);
    }
}

fn same(a: &JsValue, b: &JsValue) -> bool {
    js_sys::Object::is(a, b)
}

/// Decodes a window `message` event from one of `frames`: its place in
/// the list and the message (the compare view's frames, #526).
pub fn decode_from(ev: &MessageEvent, frames: &[HtmlIFrameElement]) -> Option<(usize, BridgeMsg)> {
    let source: JsValue = ev.source()?.into();
    let i = frames
        .iter()
        .position(|f| f.content_window().is_some_and(|w| same(&source, &w)))?;
    let msg = BridgeMsg::decode(&String::from(js_sys::JSON::stringify(&ev.data()).ok()?))?;
    Some((i, msg))
}

/// Decodes a window `message` event from any window: a frame taken out of
/// the page is none of ours any more, but what it sent before still comes.
/// The caller checks the edit key in the message.
pub fn decode_any(ev: &MessageEvent) -> Option<BridgeMsg> {
    BridgeMsg::decode(&String::from(js_sys::JSON::stringify(&ev.data()).ok()?))
}

/// Decodes a window `message` event from one of our preview frames.
pub fn decode(ev: &MessageEvent) -> Option<(Source, BridgeMsg)> {
    let source: JsValue = ev.source()?.into();
    let msg = BridgeMsg::decode(&String::from(js_sys::JSON::stringify(&ev.data()).ok()?))?;
    if let Some(win) = frame(MAIN_FRAME).and_then(|f| f.content_window())
        && same(&source, &win)
    {
        return Some((Source::Main, msg));
    }
    let thumbs = document()?.query_selector_all(THUMB_FRAMES).ok()?;
    for i in 0..thumbs.length() {
        let Some(f) = thumbs
            .item(i)
            .and_then(|n| n.dyn_into::<HtmlIFrameElement>().ok())
        else {
            continue;
        };
        if f.content_window().is_some_and(|w| same(&source, &w)) {
            let index = f.get_attribute("data-thumb")?.parse().ok()?;
            return Some((Source::Thumb(index), msg));
        }
    }
    None
}
