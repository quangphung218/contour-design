//! Keyboard shortcuts help (`?`, or from the command palette).

use super::Shell;
use super::icons::Glyph;
use super::lib_ui::Modal;
use crate::i18n::{T, t};
use leptos::prelude::*;

/// "⌘" on macOS, else "Ctrl+".
pub fn modifier() -> &'static str {
    let mac = web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .is_some_and(|ua| ua.contains("Mac OS"));
    if mac { "⌘" } else { "Ctrl+" }
}

/// The history keys: the app's (View ▸ Back / Forward) and a browser's.
fn history_keys(mac: bool) -> &'static str {
    if mac {
        "⌘[ / ⌘]"
    } else {
        "Alt+← / Alt+→"
    }
}

/// Groups of (keys, what they do); `{m}` is the platform modifier,
/// `{history}` [`history_keys`].
const GROUPS: [(T, &[(&str, T)]); 5] = [
    (
        T::ShortcutsGeneral,
        &[
            ("{m}K", T::CommandPalette),
            ("{m}N", T::NewDesign),
            ("{history}", T::ShortcutBackForward),
            ("{m},", T::NavSettings),
            ("{m}B", T::ShortcutToggleSidebar),
            // `?` in the page; {m}/ is Help ▸ Keyboard Shortcuts in the app.
            ("? / {m}/", T::KeyboardShortcuts),
            ("Esc", T::ShortcutEsc),
        ],
    ),
    (
        T::ShortcutsStudio,
        &[
            ("{m}P", T::QuickOpen),
            ("{m}⇧N", T::NewConversation),
            ("{m}T", T::NewTab),
            ("{m}B", T::ToggleFilesPanel),
            ("{m}⇧F", T::FindInProject),
            ("{m}W", T::CloseTab),
            ("{m}1…9", T::ShortcutPickTab),
            ("Ctrl+Tab / Ctrl+PageDown", T::ShortcutCycleTabs),
            ("Ctrl+Shift+Tab / Ctrl+PageUp", T::ShortcutPrevTab),
            ("{m}⌥← / {m}⌥→", T::ShortcutTabArrows),
            ("{m}= / {m}- / {m}0", T::ShortcutZoom),
            ("{m}⇧K", T::ShortcutContinueCli),
            ("{m}Enter", T::ShortcutSendComment),
            ("{m}Z / {m}⇧Z", T::ShortcutUndoDraw),
        ],
    ),
    (
        T::ShortcutsChat,
        &[
            ("Enter", T::Send),
            ("Shift+Enter", T::ShortcutNewLine),
            ("@", T::ShortcutMention),
            ("/", T::ShortcutSlash),
        ],
    ),
    (
        T::ShortcutsDeck,
        &[
            ("→ / {space}", T::ShortcutNextSlide),
            ("←", T::ShortcutPrevSlide),
            ("Home / End", T::ShortcutFirstLast),
            ("R", T::ShortcutDeckReset),
        ],
    ),
    (
        // A design system's page (`ds_page.rs` `keydown`); its buttons
        // carry the same keys in their tooltips.
        T::NavDesignSystems,
        &[
            ("E", T::Edit),
            ("C", T::Copy),
            ("U", T::UploadLogoOrFont),
            ("R", T::RebuildTokens),
            ("⌫", T::Delete),
        ],
    ),
];

#[component]
pub fn ShortcutsDialog() -> impl IntoView {
    let shell = Shell::get();
    let m = modifier();
    let history = history_keys(m == "⌘");
    // Closed on the next task: closing inside a click would drop the
    // listeners the same click still reaches on its way up (microtasks run
    // between listeners, so a spawned future is not late enough).
    let close = move || {
        super::tasks::detached(async move {
            gloo_timers::future::TimeoutFuture::new(0).await;
            shell.shortcuts.set(false);
        });
    };
    view! {
        <Modal title=t(T::KeyboardShortcuts).to_owned() glyph=Glyph::Keyboard class="shortcuts" testid="shortcuts"
            on_close=Callback::new(move |()| close())>
            <div class="dialog-body shortcut-groups">
                {GROUPS
                    .iter()
                    .map(|(title, rows)| view! {
                        <section class="shortcut-group">
                            <h3 class="eyebrow">{t(*title)}</h3>
                            <dl>
                                {rows
                                    .iter()
                                    .map(|(keys, label)| view! {
                                        <div class="shortcut-row">
                                            <dt>{t(*label)}</dt>
                                            <dd><kbd>{keys.replace("{m}", m).replace("{history}", history).replace("{space}", t(T::KeySpace))}</kbd></dd>
                                        </div>
                                    })
                                    .collect_view()}
                            </dl>
                        </section>
                    })
                    .collect_view()}
            </div>
        </Modal>
    }
}
