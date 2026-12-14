//! Standard desktop commands (#451): New Design, New Conversation, Back and
//! Forward, from the app's menu bar (`od:menu`) and from their keys, in the
//! app and in a browser. Inside the router: a way out asks the leave guard.
//!
//! On macOS the menu takes its key before the page sees it (QA-042); where
//! that is not so, the page and the menu may both get one press. A command
//! that comes again within [`REPEAT_MS`] is that same press: one Back goes
//! back once.

use super::api::{self, HttpError};
use super::leave_guard::use_open_after_click;
use super::{Shell, desktop};
use crate::i18n::T;
use leptos::prelude::*;
use std::collections::BTreeMap;

/// A command the menu bar and a key both give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    /// Home, with the brief focused.
    NewDesign,
    /// An empty conversation in the open Studio.
    NewConversation,
    Back,
    Forward,
}

/// The shell's `od:menu` detail of a refused File ▸ Import ZIP…: this, then
/// the refusal as the daemon's error body has it (od-desktop
/// `IMPORT_FAILED_MENU`).
const IMPORT_FAILED_MENU: &str = "import-failed:";

/// Within this many ms, the same command again is the same press reaching
/// the page by its key and by the menu.
const REPEAT_MS: f64 = 300.0;

impl Command {
    /// The command of an `od:menu` detail (the shell's menu item id).
    fn from_menu(detail: &str) -> Option<Self> {
        Some(match detail {
            "new-design" => Self::NewDesign,
            "new-conversation" => Self::NewConversation,
            "back" => Self::Back,
            "forward" => Self::Forward,
            _ => return None,
        })
    }

    /// The command of a key press. ⌘ on macOS, Ctrl elsewhere (a Mac's
    /// Ctrl+N moves down a line in a text field). Back and Forward only in
    /// the app: a browser has its own, and both would go back twice. A key
    /// in the Studio's terminal is the terminal's off macOS (Ctrl+N is the
    /// shell's next line, Alt+← a word back).
    fn from_key(k: &Key, mac: bool, desktop: bool) -> Option<Self> {
        if k.in_terminal && !mac {
            return None;
        }
        let command = if mac {
            k.meta && !k.ctrl
        } else {
            k.ctrl && !k.meta
        };
        if command && !k.alt && k.key.eq_ignore_ascii_case("n") {
            return Some(if k.shift {
                Self::NewConversation
            } else {
                Self::NewDesign
            });
        }
        if !desktop || k.shift {
            return None;
        }
        // macOS: ⌘[ / ⌘]. Elsewhere Alt+← / Alt+→, as the menu (Ctrl+[ is
        // Esc in a terminal).
        let (back, forward, held) = if mac {
            ("[", "]", command && !k.alt)
        } else {
            ("ArrowLeft", "ArrowRight", k.alt && !k.ctrl && !k.meta)
        };
        match k.key.as_str() {
            key if held && key == back => Some(Self::Back),
            key if held && key == forward => Some(Self::Forward),
            _ => None,
        }
    }
}

/// What [`Command::from_key`] reads of a `keydown`.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)] // the event's own flags
struct Key {
    key: String,
    ctrl: bool,
    meta: bool,
    alt: bool,
    shift: bool,
    in_terminal: bool,
}

impl Key {
    fn of(ev: &web_sys::KeyboardEvent) -> Self {
        use wasm_bindgen::JsCast;
        let in_terminal = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|el| el.closest("[data-terminal], .xterm").ok().flatten())
            .is_some();
        Self {
            key: ev.key(),
            ctrl: ev.ctrl_key(),
            meta: ev.meta_key(),
            alt: ev.alt_key(),
            shift: ev.shift_key(),
            in_terminal,
        }
    }
}

/// Whether `command` at `now` (ms) is the press `last` already ran.
fn repeats(last: Option<(Command, f64)>, command: Command, now: f64) -> bool {
    last.is_some_and(|(c, at)| c == command && (0.0..REPEAT_MS).contains(&(now - at)))
}

/// A refused File ▸ Import ZIP… as the page words it: the daemon's body
/// (`code`, `message`, `params`) in the user's language (#441).
fn import_refusal(body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let params: BTreeMap<String, String> = v["params"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    let e = HttpError {
        status: 400,
        code: serde_json::from_value(v["code"].clone()).ok(),
        message: v["message"].as_str().unwrap_or_default().to_owned(),
        request_id: None,
        params,
    };
    api::failure(T::ImportZipFailed, &e)
}

pub(super) fn is_mac() -> bool {
    web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .is_some_and(|ua| ua.contains("Mac OS"))
}

/// The commands' keys and menu items. Once, inside the router.
#[component]
pub fn AppCommands() -> impl IntoView {
    let shell = Shell::get();
    let slots = super::AppSlots::get();
    let open_page = use_open_after_click();
    let location = leptos_router::hooks::use_location();
    let last = StoredValue::new(None::<(Command, f64)>);
    let run = Callback::new(move |command: Command| {
        let now = js_sys::Date::now();
        if repeats(last.get_value(), command, now) {
            return;
        }
        last.set_value(Some((command, now)));
        match command {
            Command::NewDesign => {
                // Home focuses the brief once it shows (already there: now).
                shell.focus_brief.set(true);
                if location.pathname.get_untracked() != "/" {
                    open_page("/");
                }
            }
            Command::NewConversation => {
                // Outside a Studio, or with a run going (the `+` is off
                // then too): nothing.
                if let Some(ctx) = slots.studio.get_untracked() {
                    ctx.new_conversation(None);
                }
            }
            // The leave guard takes the `popstate` and asks first (QA-022).
            Command::Back => {
                if let Some(Ok(h)) = web_sys::window().map(|w| w.history()) {
                    let _ = h.back();
                }
            }
            Command::Forward => {
                if let Some(Ok(h)) = web_sys::window().map(|w| w.history()) {
                    let _ = h.forward();
                }
            }
        }
    });
    let (mac, desktop) = (is_mac(), desktop::is_desktop());
    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.default_prevented() || ev.is_composing() {
            return;
        }
        if let Some(command) = Command::from_key(&Key::of(&ev), mac, desktop) {
            ev.prevent_default();
            run.run(command);
        }
    });
    let menu = window_event_listener(
        leptos::ev::Custom::<web_sys::CustomEvent>::new("od:menu"),
        move |ev| {
            let Some(detail) = ev.detail().as_string() else {
                return;
            };
            if let Some(body) = detail.strip_prefix(IMPORT_FAILED_MENU) {
                shell.notice.set(Some(import_refusal(body)));
            } else if let Some(command) = Command::from_menu(&detail) {
                run.run(command);
            }
        },
    );
    on_cleanup(move || {
        keys.remove();
        menu.remove();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: &str) -> Key {
        Key {
            key: key.to_owned(),
            ..Key::default()
        }
    }

    #[test]
    fn the_menu_items_name_their_commands() {
        assert_eq!(Command::from_menu("new-design"), Some(Command::NewDesign));
        assert_eq!(
            Command::from_menu("new-conversation"),
            Some(Command::NewConversation)
        );
        assert_eq!(Command::from_menu("back"), Some(Command::Back));
        assert_eq!(Command::from_menu("forward"), Some(Command::Forward));
        // The shell's other items are someone else's.
        for other in ["palette", "settings", "reload", "open-project:p1", "quit:0"] {
            assert_eq!(Command::from_menu(other), None, "{other}");
        }
    }

    #[test]
    fn new_design_and_conversation_take_cmd_on_a_mac_and_ctrl_elsewhere() {
        let cmd = |k: &str, shift| Key {
            meta: true,
            shift,
            ..key(k)
        };
        let ctrl = |k: &str, shift| Key {
            ctrl: true,
            shift,
            ..key(k)
        };
        for desktop in [false, true] {
            assert_eq!(
                Command::from_key(&cmd("n", false), true, desktop),
                Some(Command::NewDesign)
            );
            assert_eq!(
                Command::from_key(&cmd("N", true), true, desktop),
                Some(Command::NewConversation)
            );
            assert_eq!(
                Command::from_key(&ctrl("n", false), false, desktop),
                Some(Command::NewDesign)
            );
            assert_eq!(
                Command::from_key(&ctrl("N", true), false, desktop),
                Some(Command::NewConversation)
            );
            // A Mac's Ctrl+N moves down a line; ⌘ is not Ctrl elsewhere.
            assert_eq!(Command::from_key(&ctrl("n", false), true, desktop), None);
            assert_eq!(Command::from_key(&cmd("n", false), false, desktop), None);
            // With Alt, another key.
            let alt = Key {
                alt: true,
                ..cmd("n", false)
            };
            assert_eq!(Command::from_key(&alt, true, desktop), None);
            assert_eq!(Command::from_key(&key("n"), true, desktop), None);
        }
    }

    #[test]
    fn back_and_forward_are_the_apps_and_a_browser_keeps_its_own() {
        let cmd = |k: &str| Key {
            meta: true,
            ..key(k)
        };
        let alt = |k: &str| Key {
            alt: true,
            ..key(k)
        };
        // The app on a Mac: ⌘[ / ⌘].
        assert_eq!(
            Command::from_key(&cmd("["), true, true),
            Some(Command::Back)
        );
        assert_eq!(
            Command::from_key(&cmd("]"), true, true),
            Some(Command::Forward)
        );
        // Alt+← on a Mac moves a word.
        assert_eq!(Command::from_key(&alt("ArrowLeft"), true, true), None);
        // The app elsewhere: Alt+← / Alt+→, not Ctrl+[ (Esc in a terminal).
        assert_eq!(
            Command::from_key(&alt("ArrowLeft"), false, true),
            Some(Command::Back)
        );
        assert_eq!(
            Command::from_key(&alt("ArrowRight"), false, true),
            Some(Command::Forward)
        );
        let ctrl = Key {
            ctrl: true,
            ..key("[")
        };
        assert_eq!(Command::from_key(&ctrl, false, true), None);
        // Ctrl+Alt+← is the Studio's previous tab.
        let tab = Key {
            ctrl: true,
            ..alt("ArrowLeft")
        };
        assert_eq!(Command::from_key(&tab, false, true), None);
        // A browser goes back by itself.
        assert_eq!(Command::from_key(&cmd("["), true, false), None);
        assert_eq!(Command::from_key(&alt("ArrowLeft"), false, false), None);
    }

    #[test]
    fn a_key_in_the_terminal_is_the_terminals_off_a_mac() {
        let term = |k: Key| Key {
            in_terminal: true,
            ..k
        };
        let ctrl_n = Key {
            ctrl: true,
            ..key("n")
        };
        assert_eq!(Command::from_key(&term(ctrl_n), false, true), None);
        let alt_left = Key {
            alt: true,
            ..key("ArrowLeft")
        };
        assert_eq!(Command::from_key(&term(alt_left), false, true), None);
        // ⌘ is never the terminal's.
        let cmd_n = Key {
            meta: true,
            ..key("n")
        };
        assert_eq!(
            Command::from_key(&term(cmd_n), true, true),
            Some(Command::NewDesign)
        );
    }

    #[test]
    fn one_press_seen_by_key_and_menu_runs_once() {
        let back = Some((Command::Back, 1_000.0));
        // The menu's copy of the same press.
        assert!(repeats(back, Command::Back, 1_000.0));
        assert!(repeats(back, Command::Back, 1_299.0));
        // A second press, later.
        assert!(!repeats(back, Command::Back, 1_300.0));
        // Another command at once.
        assert!(!repeats(back, Command::Forward, 1_000.0));
        assert!(!repeats(None, Command::Back, 1_000.0));
        // A clock set back is not a repeat.
        assert!(!repeats(back, Command::Back, 900.0));
    }

    #[test]
    fn a_refused_import_is_said_in_the_users_language() {
        crate::i18n::set_locale(crate::i18n::Locale::Vi);
        let text = import_refusal(
            r#"{"code":"ARCHIVE_TOO_LARGE","message":"the archive is larger than 100 MB","params":{"maxMb":"100"}}"#,
        );
        assert!(text.contains("File ZIP lớn hơn 100 MB."), "{text}");
        assert!(!text.contains("archive"), "{text}");
        crate::i18n::set_locale(crate::i18n::Locale::En);
        let text = import_refusal(r#"{"message":"cannot read /x.zip: not a file"}"#);
        assert!(text.contains("cannot read /x.zip: not a file"), "{text}");
    }
}
