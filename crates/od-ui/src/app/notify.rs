//! Run notifications (Settings ▸ Notifications, the original's
//! `notifications`): a sound when a run succeeds or fails, and a desktop
//! notification while the window is in the background. [`RunWatcher`]
//! watches `GET /api/runs` app-wide; sounds are synthesized (no files).

use super::icons::{Glyph, icon};
use super::tasks::{Tasks, live};
use super::visible;
use super::{Shell, api};
use crate::i18n::{T, t};
use leptos::prelude::*;
use od_contracts::{RunStatus, RunsResponse};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(3);
/// The poll while the window is hidden and no run is going (#389).
const HIDDEN_POLL: Duration = Duration::from_secs(30);
pub const SUCCESS_SOUNDS: [&str; 4] = ["ding", "chime", "two-tone-up", "pluck"];
pub const FAILURE_SOUNDS: [&str; 3] = ["buzz", "two-tone-down", "thud"];

/// The stored choices, with the original's defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    pub sound: bool,
    pub success_sound: String,
    pub failure_sound: String,
    pub desktop: bool,
}

impl Prefs {
    #[must_use]
    pub fn from_config(v: Option<&Value>) -> Self {
        let v = v.cloned().unwrap_or(Value::Null);
        let text = |k: &str, d: &str, allowed: &[&str]| {
            v[k].as_str()
                .filter(|s| allowed.contains(s))
                .unwrap_or(d)
                .to_owned()
        };
        Self {
            sound: v["soundEnabled"].as_bool().unwrap_or(true),
            success_sound: text("successSound", "ding", &SUCCESS_SOUNDS),
            failure_sound: text("failureSound", "buzz", &FAILURE_SOUNDS),
            desktop: v["desktopEnabled"].as_bool().unwrap_or(true),
        }
    }

    fn to_value(&self) -> Value {
        json!({
            "soundEnabled": self.sound,
            "successSound": self.success_sound,
            "failureSound": self.failure_sound,
            "desktopEnabled": self.desktop,
        })
    }
}

/// The stored fields of `next` that differ from `base`. Defaults this
/// window never stored are left out: sent, they would undo what another
/// window saved (QA-108).
fn changed_fields(base: &Prefs, next: &Prefs) -> serde_json::Map<String, Value> {
    let (Value::Object(base), Value::Object(next)) = (base.to_value(), next.to_value()) else {
        return serde_json::Map::new();
    };
    next.into_iter()
        .filter(|(k, v)| base.get(k) != Some(v))
        .collect()
}

fn prefs(shell: Shell) -> Prefs {
    shell.config.with_untracked(|c| {
        Prefs::from_config(c.as_ref().and_then(|c| c.extra.get("notifications")))
    })
}

/// `(frequency Hz, start s, length s)` notes of a sound.
fn notes(sound: &str) -> &'static [(f32, f64, f64)] {
    match sound {
        "chime" => &[(880.0, 0.0, 0.5), (1320.0, 0.08, 0.6)],
        "two-tone-up" => &[(660.0, 0.0, 0.16), (990.0, 0.16, 0.22)],
        "pluck" => &[(740.0, 0.0, 0.18)],
        "buzz" => &[(140.0, 0.0, 0.32)],
        "two-tone-down" => &[(660.0, 0.0, 0.16), (440.0, 0.16, 0.24)],
        "thud" => &[(90.0, 0.0, 0.22)],
        _ => &[(1046.0, 0.0, 0.35)],
    }
}

/// One item shared by overlapping uses, given back after the last: each
/// use takes a turn, and only the latest turn's release returns it.
#[derive(Debug)]
struct Lease<T> {
    item: Option<T>,
    turn: u64,
}

impl<T: Clone> Lease<T> {
    const fn new() -> Self {
        Self {
            item: None,
            turn: 0,
        }
    }

    /// The item (made when there is none) and this use's turn.
    fn take(&mut self, make: impl FnOnce() -> Option<T>) -> Option<(T, u64)> {
        if self.item.is_none() {
            self.item = make();
        }
        let item = self.item.clone()?;
        self.turn += 1;
        Some((item, self.turn))
    }

    /// Ends use `turn`: the item, to close, when no later use came.
    fn release(&mut self, turn: u64) -> Option<T> {
        if turn == self.turn {
            self.item.take()
        } else {
            None
        }
    }
}

thread_local! {
    /// The one `AudioContext` all sounds play in. A running context is
    /// never collected: it renders silence on an audio thread until closed,
    /// and one per sound piled up over a long session (#389).
    static AUDIO: RefCell<Lease<web_sys::AudioContext>> = const { RefCell::new(Lease::new()) };
}

/// The context is closed this long after its last note ends.
const CLOSE_AFTER_S: f64 = 0.25;

/// Seconds from the first note's start to the last one's end.
fn length(sound: &str) -> f64 {
    notes(sound)
        .iter()
        .map(|&(_, start, len)| start + len + 0.05)
        .fold(0.0, f64::max)
}

/// Plays `sound` with the Web Audio API; silent when unavailable.
pub fn play(sound: &str) {
    // The one place that makes a context (clippy.toml).
    #[allow(clippy::disallowed_methods)]
    let fresh = || web_sys::AudioContext::new().ok();
    let Some((ctx, turn)) = AUDIO.with(|a| {
        let mut a = a.borrow_mut();
        // Closed from elsewhere: a new one.
        if a.item
            .as_ref()
            .is_some_and(|c| c.state() == web_sys::AudioContextState::Closed)
        {
            a.item = None;
        }
        a.take(fresh)
    }) else {
        return;
    };
    if ctx.state() == web_sys::AudioContextState::Suspended {
        let _ = ctx.resume();
    }
    set_timeout(
        move || {
            if let Some(ctx) = AUDIO.with(|a| a.borrow_mut().release(turn)) {
                let _ = ctx.close();
            }
        },
        Duration::from_secs_f64(length(sound) + CLOSE_AFTER_S),
    );
    let now = ctx.current_time();
    let wave = if matches!(sound, "buzz" | "thud") {
        web_sys::OscillatorType::Square
    } else {
        web_sys::OscillatorType::Sine
    };
    for &(freq, start, len) in notes(sound) {
        let (Ok(osc), Ok(gain)) = (ctx.create_oscillator(), ctx.create_gain()) else {
            return;
        };
        osc.set_type(wave);
        osc.frequency().set_value(freq);
        let g = gain.gain();
        let _ = g.set_value_at_time(0.0001, now + start);
        let _ = g.exponential_ramp_to_value_at_time(0.18, now + start + 0.01);
        let _ = g.exponential_ramp_to_value_at_time(0.0001, now + start + len);
        let _ = osc.connect_with_audio_node(&gain);
        let _ = gain.connect_with_audio_node(&ctx.destination());
        let _ = osc.start_with_when(now + start);
        let _ = osc.stop_with_when(now + start + len + 0.05);
    }
}

fn in_background() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .is_some_and(|d| d.hidden() || !d.has_focus().unwrap_or(true))
}

/// A desktop notification when permitted; clicking focuses the window.
pub fn desktop(title: &str, body: &str) {
    if web_sys::Notification::permission() != web_sys::NotificationPermission::Granted {
        return;
    }
    let opts = web_sys::NotificationOptions::new();
    opts.set_body(body);
    if let Ok(n) = web_sys::Notification::new_with_options(title, &opts) {
        let focus = wasm_bindgen::closure::Closure::<dyn Fn()>::new(|| {
            if let Some(w) = web_sys::window() {
                let _ = w.focus();
            }
        });
        n.set_onclick(Some(wasm_bindgen::JsCast::unchecked_ref(focus.as_ref())));
        focus.forget();
    }
}

/// Watches runs app-wide and announces the ones that end.
#[component]
pub fn RunWatcher() -> impl IntoView {
    let shell = Shell::get();
    let running = StoredValue::new(None::<BTreeSet<String>>);
    // The message center's count follows this poll; it polls nothing itself.
    let feed = super::inbox::Feed::get();
    let tasks = Tasks::here();
    let tick = move || {
        tasks.spawn(async move {
            let Ok(r) = api::get::<RunsResponse>("/api/runs").await else {
                return;
            };
            let now: BTreeSet<String> = r
                .runs
                .iter()
                .filter(|r| r.status == RunStatus::Running)
                .map(|r| r.id.clone())
                .collect();
            // The app rebuilds on a language switch; a poll that answers
            // after that finds this watcher gone.
            let Some(before) = running.try_get_value() else {
                return;
            };
            running.try_set_value(Some(now.clone()));
            feed.take_runs(&r.runs);
            // First poll: only learn what is running.
            let Some(before) = before else { return };
            let p = prefs(shell);
            for run in r
                .runs
                .iter()
                .filter(|r| before.contains(&r.id) && !now.contains(&r.id))
            {
                let ok = match run.status {
                    RunStatus::Succeeded => true,
                    RunStatus::Failed => false,
                    // A canceled run was the user's own doing.
                    RunStatus::Canceled | RunStatus::Running => continue,
                };
                if p.sound {
                    play(if ok {
                        &p.success_sound
                    } else {
                        &p.failure_sound
                    });
                }
                if p.desktop && in_background() {
                    let (title, body) = if ok {
                        (t(T::NotifyDone), t(T::NotifyDoneBody))
                    } else {
                        (t(T::NotifyFailed), t(T::NotifyFailedBody))
                    };
                    desktop(title, body);
                }
            }
        });
    };
    tick();
    // Hidden with nothing running: slower; a run that starts then is still
    // announced. Hidden with a run on: as often, so its desktop
    // notification comes on time (what this watcher is for).
    visible::every(
        move |shown| {
            let busy = running
                .try_with_value(|r| r.as_ref().is_some_and(|r| !r.is_empty()))
                .unwrap_or(false);
            Some(poll_pace(shown, busy))
        },
        tick,
    )
    .until_cleanup();
}

/// How often runs are polled: hidden with none running, every [`HIDDEN_POLL`].
fn poll_pace(shown: bool, busy: bool) -> Duration {
    if shown || busy { POLL } else { HIDDEN_POLL }
}

/// One control's change to the notification settings.
type Edit = Rc<dyn Fn(&mut Prefs)>;

/// The Settings section.
#[component]
pub fn NotificationSettings() -> impl IntoView {
    let shell = Shell::get();
    let current = RwSignal::new(prefs(shell));
    let permission = RwSignal::new(web_sys::Notification::permission());
    let state = RwSignal::new(None::<Result<(), String>>);
    let tasks = Tasks::here();
    // Each control changes only its own field: the save sends only the
    // fields that differ from this window's copy, so another window's
    // changes to the others stay (QA-108). Edits still being saved are
    // applied again on top when an answer comes back: an earlier answer
    // does not have them yet. The task holds its own `Rc`, as it goes on
    // after the screen is gone.
    let pending = StoredValue::new_local(Rc::<RefCell<Vec<Edit>>>::default());
    let with_pending = move |pending: &RefCell<Vec<Edit>>| {
        let mut next = prefs(shell);
        for e in pending.borrow().iter() {
            e(&mut next);
        }
        next
    };
    let save = move |edit: Edit| {
        current.update(|p| edit(p));
        let pending = pending.get_value();
        pending.borrow_mut().push(edit.clone());
        let work = async move {
            let mut config = shell.config.get_untracked().unwrap_or_default();
            let fields = changed_fields(&prefs(shell), &with_pending(&pending));
            let mut stored = config
                .extra
                .get("notifications")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            stored.extend(fields);
            config
                .extra
                .insert("notifications".to_owned(), Value::Object(stored));
            let res = shell.save_config(config).await;
            pending.borrow_mut().retain(|e| !Rc::ptr_eq(e, &edit));
            (pending, res)
        };
        tasks.spawn_then(work, move |(pending, res)| {
            current.set(with_pending(&pending));
            state.set(Some(res));
        });
    };
    let ask = move || {
        if let Ok(p) = web_sys::Notification::request_permission() {
            tasks.spawn(async move {
                let _ = wasm_bindgen_futures::JsFuture::from(p).await;
                permission.set(web_sys::Notification::permission());
            });
        }
    };
    let send_test = move |_| {
        let p = current.get_untracked();
        if p.sound {
            play(&p.success_sound);
        }
        if p.desktop {
            desktop(t(T::NotifyDone), t(T::NotifyTestBody));
        }
    };
    let sound_select = move |testid: &'static str,
                             label: &'static str,
                             list: &'static [&'static str],
                             get: fn(&Prefs) -> String,
                             put: fn(&mut Prefs, String)| {
        view! {
            <select class="small select-auto" data-testid=testid aria-label=label on:change=live(move |ev| {
                let value = event_target_value(&ev);
                let mut next = current.get_untracked();
                put(&mut next, value.clone());
                play(&get(&next));
                save(Rc::new(move |p| put(p, value.clone())));
            })>
                {list.iter().map(|s| {
                    let s = *s;
                    view! { <option value=s selected=move || current.with(|c| get(c) == s)>{s}</option> }
                }).collect_view()}
            </select>
        }
    };
    view! {
        <div class="card padded notification-settings" data-testid="notifications">
            <div class="row wrap">
                <label class="switch grow">
                    <input type="checkbox" data-testid="notify-sound" prop:checked=move || current.with(|c| c.sound)
                        on:change=live(move |ev| { let on = event_target_checked(&ev); save(Rc::new(move |p| p.sound = on)); })/>
                    <span>{icon(Glyph::Sound)}{t(T::CompletionSound)}</span>
                </label>
                // Each label wraps with its select, never apart (QA-052).
                <span class="sound-pick">
                    <span class="muted small">{t(T::SuccessSound)}</span>
                    {sound_select("notify-success-sound", t(T::SuccessSound), &SUCCESS_SOUNDS, |p| p.success_sound.clone(), |p, v| p.success_sound = v)}
                </span>
                <span class="sound-pick">
                    <span class="muted small">{t(T::FailureSound)}</span>
                    {sound_select("notify-failure-sound", t(T::FailureSound), &FAILURE_SOUNDS, |p| p.failure_sound.clone(), |p, v| p.failure_sound = v)}
                </span>
            </div>
            <label class="switch">
                <input type="checkbox" data-testid="notify-desktop" prop:checked=move || current.with(|c| c.desktop)
                    on:change=live(move |ev| {
                        let on = event_target_checked(&ev);
                        save(Rc::new(move |p| p.desktop = on));
                        if on { ask(); }
                    })/>
                <span>{icon(Glyph::Bell)}{t(T::DesktopNotification)}</span>
            </label>
            <p class="muted small">{t(T::DesktopNotificationHint)}</p>
            {move || (permission.get() == web_sys::NotificationPermission::Denied).then(|| view! {
                <p class="warning-text small">{t(T::NotificationsBlocked)}</p>
            })}
            <div class="row">
                <button class="btn small" data-testid="notify-test" on:click=send_test>{icon(Glyph::Play)}{t(T::SendTest)}</button>
                {move || match state.get() {
                    Some(Ok(())) => view! { <span class="ok-text small">{t(T::Saved)}</span> }.into_any(),
                    Some(Err(e)) => view! { <span class="error-text small">{e}</span> }.into_any(),
                    None => ().into_any(),
                }}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_unknown_sounds() {
        let p = Prefs::from_config(None);
        assert!(p.sound && p.desktop);
        assert_eq!(
            (p.success_sound.as_str(), p.failure_sound.as_str()),
            ("ding", "buzz")
        );
        let p = Prefs::from_config(Some(
            &json!({"soundEnabled": false, "successSound": "boom", "failureSound": "thud"}),
        ));
        assert!(!p.sound);
        assert_eq!(
            (p.success_sound.as_str(), p.failure_sound.as_str()),
            ("ding", "thud")
        );
        assert_eq!(Prefs::from_config(Some(&p.to_value())), p);
    }

    /// Sounds one over another share one context; only the last one's end
    /// closes it, and the next sound makes a new one (#389).
    #[test]
    fn many_sounds_keep_at_most_one_context_alive() {
        let made = std::cell::Cell::new(0u32);
        let mut lease = Lease::<u32>::new();
        let make = || {
            made.set(made.get() + 1);
            Some(made.get())
        };
        let turns: Vec<u64> = (0..5).map(|_| lease.take(make).unwrap().1).collect();
        assert_eq!(made.get(), 1, "five sounds, one context");
        for &t in &turns[..4] {
            assert_eq!(
                lease.release(t),
                None,
                "an earlier sound ends: still in use"
            );
        }
        assert_eq!(
            lease.release(turns[4]),
            Some(1),
            "the last sound ends: closed"
        );
        assert_eq!(lease.release(turns[4]), None);
        let (c, t) = lease.take(make).unwrap();
        assert_eq!((c, made.get()), (2, 2), "the next sound opens a new one");
        let (_, later) = lease.take(make).unwrap();
        assert_eq!(lease.release(t), None, "a sound after it keeps it open");
        assert_eq!(lease.release(later), Some(2));
        let mut none = Lease::<u32>::new();
        assert!(none.take(|| None).is_none(), "no Web Audio: silent");
    }

    #[test]
    fn a_hidden_window_polls_slower_unless_a_run_is_on() {
        assert_eq!(poll_pace(true, false), POLL);
        assert_eq!(poll_pace(true, true), POLL);
        assert_eq!(poll_pace(false, true), POLL, "its notification on time");
        assert_eq!(poll_pace(false, false), HIDDEN_POLL);
        assert!(length("chime") > 0.6 && length("pluck") < 0.3);
    }

    /// Nothing stored yet: picking a failure sound must not send the
    /// default "sound on", which would undo another window's "off".
    #[test]
    fn only_the_edited_field_is_sent() {
        let base = Prefs::from_config(None);
        let mut next = base.clone();
        next.failure_sound = "thud".to_owned();
        assert_eq!(
            Value::Object(changed_fields(&base, &next)),
            json!({"failureSound": "thud"})
        );
        assert!(changed_fields(&base, &base).is_empty());
    }
}
