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
use od_contracts::{RunInfo, RunResponse, RunStatus, RunsResponse};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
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

/// One item shared by overlapping uses, given back when the use that ends
/// last is done: each use takes a turn with its end, and only the release
/// of the turn with the latest end returns it. A short sound after a long
/// one does not close the context under the long one's notes.
#[derive(Debug)]
struct Lease<T> {
    item: Option<T>,
    turn: u64,
    /// The turn whose end is the latest, and that end.
    closer: u64,
    last_end: f64,
}

impl<T: Clone> Lease<T> {
    const fn new() -> Self {
        Self {
            item: None,
            turn: 0,
            closer: 0,
            last_end: f64::NEG_INFINITY,
        }
    }

    /// The item (made when there is none) and this use's turn; the use
    /// ends at `end` (any clock, the same for every use).
    fn take(&mut self, make: impl FnOnce() -> Option<T>, end: f64) -> Option<(T, u64)> {
        if self.item.is_none() {
            self.item = make();
        }
        let item = self.item.clone()?;
        self.turn += 1;
        if end >= self.last_end {
            self.closer = self.turn;
            self.last_end = end;
        }
        Some((item, self.turn))
    }

    /// Ends use `turn`: the item, to close, when no use ends after it.
    /// The closer's release is always still to come while the item is
    /// held, so the item is always given back.
    fn release(&mut self, turn: u64) -> Option<T> {
        if turn == self.closer {
            let item = self.item.take();
            self.forget();
            item
        } else {
            None
        }
    }

    /// Drops the item (closed from elsewhere) and what was known of its uses.
    fn forget(&mut self) {
        self.item = None;
        self.closer = 0;
        self.last_end = f64::NEG_INFINITY;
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
    // Whole milliseconds: the timer and the end it is compared by agree.
    let close_after =
        Duration::from_millis(((length(sound) + CLOSE_AFTER_S) * 1000.0).ceil() as u64);
    let Some((ctx, turn)) = AUDIO.with(|a| {
        let mut a = a.borrow_mut();
        // Closed from elsewhere: a new one.
        if a.item
            .as_ref()
            .is_some_and(|c| c.state() == web_sys::AudioContextState::Closed)
        {
            a.forget();
        }
        a.take(
            fresh,
            js_sys::Date::now() + close_after.as_secs_f64() * 1000.0,
        )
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
        close_after,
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

/// How far before the newest run seen a poll asks for runs made since: a
/// run made just before another may be listed after it.
const SINCE_MARGIN_MS: i64 = 60_000;

/// What a read of one run (`GET /api/runs/{id}`) gave.
#[derive(Debug, Clone, PartialEq)]
enum Read {
    Run(Box<RunInfo>),
    /// 404: the daemon knows no such run any more.
    Gone,
    /// No answer: asked again on the next poll.
    Failed,
}

/// What one poll found.
#[derive(Debug, Default, PartialEq)]
struct Found {
    /// Runs that ended since the poll before, succeeded or failed:
    /// announced. One made and ended between two polls counts too.
    ended: Vec<RunInfo>,
    /// Every ended run the poll saw: the messages take them.
    done: Vec<RunInfo>,
}

/// What the run watcher keeps between polls. A poll asks only for the runs
/// going and those made lately (`?since=`), not the whole history (543 KB
/// for 1,200 runs, every 3 s); a run seen going that is not in the answer
/// any more (made before `since`, ended since) is read on its own.
#[derive(Debug, Default)]
struct Watch {
    /// The runs going at the last poll, and those whose end could not be
    /// read yet; `None` before the first poll.
    running: Option<BTreeSet<String>>,
    /// The newest `created_at` seen (the daemon's clock, never this one's).
    newest: Option<i64>,
    /// The ended runs seen (id → `created_at`), each announced at most
    /// once. Kept while a poll may list them again (made since `since`).
    /// By id, not by time: two runs that end close together may be listed
    /// out of order.
    ended: BTreeMap<String, i64>,
}

impl Watch {
    /// What this poll asks: the whole list the first time (the messages
    /// need the runs ended before the app opened), then what is going and
    /// what was made since the newest run seen, less [`SINCE_MARGIN_MS`].
    fn url(&self) -> String {
        match (&self.running, self.since()) {
            (Some(_), Some(since)) => format!("/api/runs?since={since}"),
            _ => "/api/runs".to_owned(),
        }
    }

    /// The `since` of the next poll: a minute before the newest run seen.
    fn since(&self) -> Option<i64> {
        self.newest.map(|n| n - SINCE_MARGIN_MS)
    }

    /// The runs going at the last poll that `list` leaves out: each is read
    /// on its own (`GET /api/runs/{id}`) to learn how it ended.
    fn missing(&self, list: &[RunInfo]) -> Vec<String> {
        self.running
            .iter()
            .flatten()
            .filter(|id| !list.iter().any(|r| &r.id == *id))
            .cloned()
            .collect()
    }

    /// Takes a poll's `list` and the `reads` of the runs it left out.
    fn take(&mut self, list: &[RunInfo], reads: Vec<(String, Read)>) -> Found {
        let mut seen: Vec<RunInfo> = list.to_vec();
        let mut retry = BTreeSet::new();
        for (id, read) in reads {
            match read {
                Read::Run(run) => seen.push(*run),
                Read::Failed => {
                    retry.insert(id);
                }
                Read::Gone => {}
            }
        }
        if let Some(n) = seen.iter().map(|r| r.created_at).max() {
            self.newest = Some(self.newest.map_or(n, |m| m.max(n)));
        }
        let now: BTreeSet<String> = seen
            .iter()
            .filter(|r| r.status == RunStatus::Running)
            .map(|r| r.id.clone())
            .chain(retry)
            .collect();
        let first = self.running.replace(now).is_none();
        let done: Vec<RunInfo> = seen
            .into_iter()
            .filter(|r| r.status.is_terminal())
            .collect();
        let mut ended = Vec::new();
        for r in &done {
            let new = self.ended.insert(r.id.clone(), r.created_at).is_none();
            // First poll: only learn what is going and what ended before.
            // A canceled run was the user's own doing.
            if new && !first && r.status != RunStatus::Canceled {
                ended.push(r.clone());
            }
        }
        // A run made before `since` is listed no more (an ended one is not
        // read alone either): forgotten.
        if let Some(since) = self.since() {
            self.ended.retain(|_, created| *created >= since);
        }
        Found { ended, done }
    }

    fn busy(&self) -> bool {
        self.running.as_ref().is_some_and(|r| !r.is_empty())
    }

    /// How often to poll next: hidden with no run going, slower.
    fn pace(&self, shown: bool) -> Duration {
        poll_pace(shown, self.busy())
    }
}

/// Watches runs app-wide and announces the ones that end.
#[component]
pub fn RunWatcher() -> impl IntoView {
    let shell = Shell::get();
    let watch = StoredValue::new(Watch::default());
    // The message center's count follows this poll; it polls nothing itself.
    let feed = super::inbox::Feed::get();
    let tasks = Tasks::here();
    let tick = move || {
        // The app rebuilds on a language switch; a poll that answers
        // after that finds this watcher gone (`try_`).
        let Some(url) = watch.try_with_value(Watch::url) else {
            return;
        };
        tasks.spawn(async move {
            let Ok(r) = api::get::<RunsResponse>(&url).await else {
                return;
            };
            let Some(missing) = watch.try_with_value(|w| w.missing(&r.runs)) else {
                return;
            };
            let mut reads = Vec::with_capacity(missing.len());
            for id in missing {
                let read =
                    match api::get::<RunResponse>(&format!("/api/runs/{}", api::seg(&id))).await {
                        Ok(one) => Read::Run(Box::new(one.run)),
                        Err(e) if e.status == 404 => Read::Gone,
                        Err(_) => Read::Failed,
                    };
                reads.push((id, read));
            }
            let Some(found) = watch.try_update_value(|w| w.take(&r.runs, reads)) else {
                return;
            };
            feed.take_runs(&found.done);
            let p = prefs(shell);
            for run in &found.ended {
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
            Some(
                watch
                    .try_with_value(|w| w.pace(shown))
                    .unwrap_or_else(|| poll_pace(shown, false)),
            )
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

    /// Sounds one over another share one context; only the end of the one
    /// that ends last closes it, and the next sound makes a new one (#389).
    #[test]
    fn many_sounds_keep_at_most_one_context_alive() {
        let made = std::cell::Cell::new(0u32);
        let mut lease = Lease::<u32>::new();
        let make = || {
            made.set(made.get() + 1);
            Some(made.get())
        };
        let turns: Vec<u64> = (0..5)
            .map(|i| lease.take(make, f64::from(i)).unwrap().1)
            .collect();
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
        let (c, t) = lease.take(make, 10.0).unwrap();
        assert_eq!((c, made.get()), (2, 2), "the next sound opens a new one");
        let (_, later) = lease.take(make, 11.0).unwrap();
        assert_eq!(lease.release(t), None, "a sound after it keeps it open");
        assert_eq!(lease.release(later), Some(2));
        let mut none = Lease::<u32>::new();
        assert!(none.take(|| None, 0.0).is_none(), "no Web Audio: silent");
    }

    /// Which sound's end closes the context: the one that ends last, not
    /// the one that started last.
    #[test]
    fn the_sound_that_ends_last_closes_the_context() {
        let mut lease = Lease::<u32>::new();
        // A long chime, then a short pluck over it: the pluck's end must
        // not cut the chime.
        let (_, long) = lease.take(|| Some(1), 650.0).unwrap();
        let (_, short) = lease.take(|| Some(9), 230.0).unwrap();
        assert_eq!(lease.release(short), None, "long then short: still playing");
        assert_eq!(lease.release(long), Some(1), "closed at the long one's end");
        // Short then long: the long one closes it.
        let (_, short) = lease.take(|| Some(2), 230.0).unwrap();
        let (_, long) = lease.take(|| Some(9), 650.0).unwrap();
        assert_eq!(lease.release(short), None, "short then long");
        assert_eq!(lease.release(long), Some(2));
        // Two that end together: the later turn closes it.
        let (_, first) = lease.take(|| Some(3), 500.0).unwrap();
        let (_, second) = lease.take(|| Some(9), 500.0).unwrap();
        assert_eq!(lease.release(first), None, "same end");
        assert_eq!(lease.release(second), Some(3));
        // Closed from elsewhere while a long sound was on: the new context
        // knows nothing of the old one's uses; its own last end closes it.
        let (_, old) = lease.take(|| Some(4), 900.0).unwrap();
        lease.forget();
        let (c, fresh) = lease.take(|| Some(5), 100.0).unwrap();
        assert_eq!(c, 5);
        assert_eq!(lease.release(old), None, "the old turn closes nothing");
        assert_eq!(lease.release(fresh), Some(5), "the new one's end closes it");
    }

    #[test]
    fn a_hidden_window_polls_slower_unless_a_run_is_on() {
        assert_eq!(poll_pace(true, false), POLL);
        assert_eq!(poll_pace(true, true), POLL);
        assert_eq!(poll_pace(false, true), POLL, "its notification on time");
        assert_eq!(poll_pace(false, false), HIDDEN_POLL);
        assert!(length("chime") > 0.6 && length("pluck") < 0.3);
    }

    use super::super::visible::{self, clock};
    use std::cell::RefCell;

    fn info(id: &str, status: RunStatus, created_at: i64) -> RunInfo {
        RunInfo {
            id: id.to_owned(),
            status,
            agent_id: "claude".to_owned(),
            project_id: None,
            conversation_id: None,
            assistant_message_id: None,
            client_request_id: None,
            created_at,
            ended_at: status.is_terminal().then_some(created_at + 1),
            last_event_id: 0,
            prompt: None,
        }
    }

    /// The daemon's runs; `fail_reads`: a `GET /api/runs/{id}` gets no answer.
    #[derive(Default)]
    struct Daemon {
        runs: Vec<RunInfo>,
        fail_reads: bool,
        asked: Vec<String>,
    }

    impl Daemon {
        /// `GET /api/runs[?since=]`, as `od-server` `routes/runs.rs:list`.
        fn list(&mut self, url: &str) -> Vec<RunInfo> {
            self.asked.push(url.to_owned());
            let since: Option<i64> = url.split_once("?since=").map(|(_, n)| n.parse().unwrap());
            self.runs
                .iter()
                .filter(|r| since.is_none_or(|s| !r.status.is_terminal() || r.created_at >= s))
                .cloned()
                .collect()
        }

        fn read(&mut self, id: &str) -> Read {
            self.asked.push(format!("/api/runs/{id}"));
            if self.fail_reads {
                return Read::Failed;
            }
            self.runs
                .iter()
                .find(|r| r.id == id)
                .map_or(Read::Gone, |r| Read::Run(Box::new(r.clone())))
        }

        fn set(&mut self, id: &str, status: RunStatus) {
            let r = self.runs.iter_mut().find(|r| r.id == id).unwrap();
            r.status = status;
            r.ended_at = status.is_terminal().then_some(r.created_at + 1);
        }
    }

    /// The watcher's poll, without the network: what it announced and
    /// the messages' runs.
    #[derive(Default)]
    struct World {
        daemon: Daemon,
        watch: Watch,
        announced: Vec<String>,
        messages: Vec<RunInfo>,
    }

    impl World {
        fn poll(&mut self) {
            let list = self.daemon.list(&self.watch.url());
            let reads = self
                .watch
                .missing(&list)
                .into_iter()
                .map(|id| {
                    let read = self.daemon.read(&id);
                    (id, read)
                })
                .collect();
            let found = self.watch.take(&list, reads);
            self.announced
                .extend(found.ended.iter().map(|r| r.id.clone()));
            self.messages = super::super::inbox::with_ended_for_tests(&self.messages, &found.done);
        }

        fn lists(&self) -> usize {
            self.daemon
                .asked
                .iter()
                .filter(|u| u.starts_with("/api/runs?") || *u == "/api/runs")
                .count()
        }
    }

    /// The watcher on the test clock, as `RunWatcher` sets it up.
    fn watcher(world: &Rc<RefCell<World>>) -> visible::Ticker {
        world.borrow_mut().poll();
        let (w, p) = (world.clone(), world.clone());
        visible::every(
            move |shown| Some(w.borrow().watch.pace(shown)),
            move || p.borrow_mut().poll(),
        )
    }

    fn ids(runs: &[RunInfo]) -> Vec<&str> {
        runs.iter().map(|r| r.id.as_str()).collect()
    }

    /// Luật 5 table: shown or hidden × no run, a run going, a run that
    /// ends between two polls (listed, or read on its own), a run made
    /// and ended between two polls. Each case runs shown and hidden.
    #[test]
    fn the_watcher_announces_each_run_that_ends_shown_or_hidden() {
        for shown in [true, false] {
            let label = if shown { "shown" } else { "hidden" };
            clock::turn(true);
            let world = Rc::new(RefCell::new(World::default()));
            // History: 1,000 old runs, ended long ago.
            world.borrow_mut().daemon.runs = (0..1000)
                .map(|i| info(&format!("old{i}"), RunStatus::Succeeded, i * 100_000))
                .collect();
            let t = watcher(&world);
            assert_eq!(
                world.borrow().messages.len(),
                100,
                "{label}: the first poll reads the history"
            );
            if !shown {
                clock::turn(false);
            }
            let pace = if shown { POLL } else { HIDDEN_POLL };

            // No run: polls at its pace and each lists nothing old.
            let before = world.borrow().lists();
            clock::advance(pace * 2);
            {
                let mut w = world.borrow_mut();
                assert_eq!(w.lists() - before, 2, "{label}: no run, every {pace:?}");
                assert!(w.announced.is_empty());
                let url = w.watch.url();
                // Only the newest (made in the minute before it) again.
                assert_eq!(
                    ids(&w.daemon.list(&url)),
                    ["old999"],
                    "{label}: old runs not listed again"
                );
            }

            // A run made and ended between two polls (hidden, 30 s apart, a
            // short run always is): announced once, and its message.
            world
                .borrow_mut()
                .daemon
                .runs
                .push(info("quick", RunStatus::Failed, 200_000_000));
            clock::advance(pace);
            assert_eq!(
                world.borrow().announced,
                ["quick"],
                "{label}: never seen going, still announced"
            );
            assert_eq!(
                world.borrow().messages[0].id,
                "quick",
                "{label}: and its message is there"
            );
            clock::advance(pace * 3);
            assert_eq!(
                world.borrow().announced,
                ["quick"],
                "{label}: listed again, not announced again"
            );

            // A run going: hidden, polled as often as shown.
            world
                .borrow_mut()
                .daemon
                .runs
                .push(info("r1", RunStatus::Running, 200_100_000));
            clock::advance(pace);
            let before = world.borrow().lists();
            clock::advance(POLL * 3);
            assert_eq!(
                world.borrow().lists() - before,
                3,
                "{label}: a run on, every 3 s"
            );
            // It ends between two polls: listed (made since), announced once.
            world.borrow_mut().daemon.set("r1", RunStatus::Succeeded);
            clock::advance(POLL);
            assert_eq!(
                world.borrow().announced,
                ["quick", "r1"],
                "{label}: announced"
            );
            clock::advance(POLL * 3);
            assert_eq!(world.borrow().announced, ["quick", "r1"], "{label}: once");
            assert_eq!(world.borrow().messages[0].id, "r1");

            // A long run (made long before the newest run seen) ends
            // between two polls: the list leaves it out, it is read alone.
            world
                .borrow_mut()
                .daemon
                .runs
                .push(info("long", RunStatus::Running, 200_200_000));
            world
                .borrow_mut()
                .daemon
                .runs
                .push(info("new", RunStatus::Running, 300_000_000));
            clock::advance(pace);
            world.borrow_mut().daemon.set("long", RunStatus::Failed);
            // Its read fails once: asked again on the next poll.
            world.borrow_mut().daemon.fail_reads = true;
            clock::advance(POLL);
            assert_eq!(
                world.borrow().announced,
                ["quick", "r1"],
                "{label}: not read yet"
            );
            assert!(
                world.borrow().watch.busy(),
                "{label}: still counted as going"
            );
            world.borrow_mut().daemon.fail_reads = false;
            clock::advance(POLL);
            assert_eq!(
                world.borrow().announced,
                ["quick", "r1", "long"],
                "{label}: read alone, announced"
            );
            assert!(
                world
                    .borrow()
                    .daemon
                    .asked
                    .iter()
                    .any(|u| u == "/api/runs/long")
            );
            assert_eq!(ids(&world.borrow().messages[..2]), ["long", "r1"]);

            // A run the daemon no longer knows (404): dropped, no sound.
            world.borrow_mut().daemon.runs.retain(|r| r.id != "new");
            clock::advance(POLL);
            assert_eq!(world.borrow().announced, ["quick", "r1", "long"]);
            assert!(!world.borrow().watch.busy(), "{label}: nothing going");
            // Nothing going: back to its pace.
            let before = world.borrow().lists();
            clock::advance(pace * 2);
            assert_eq!(
                world.borrow().lists() - before,
                2,
                "{label}: back to every {pace:?}"
            );
            t.stop();
            clock::advance(HIDDEN_POLL);
        }
        clock::turn(true);
        assert_eq!(clock::pending(), 0);
    }

    /// Hidden, then shown: one poll at once, which announces a run that
    /// ended while hidden.
    #[test]
    fn shown_again_the_watcher_polls_at_once() {
        let world = Rc::new(RefCell::new(World::default()));
        world
            .borrow_mut()
            .daemon
            .runs
            .push(info("r", RunStatus::Running, 1));
        let t = watcher(&world);
        clock::turn(false);
        world.borrow_mut().daemon.set("r", RunStatus::Succeeded);
        let before = world.borrow().lists();
        clock::turn(true);
        assert_eq!(world.borrow().lists() - before, 1, "one poll at once");
        assert_eq!(world.borrow().announced, ["r"]);
        t.stop();
    }

    /// Two runs made close together may be listed out of order: one made
    /// just before the newest run seen, ended before it is first listed,
    /// still comes with a later poll (its message), as `since` asks a minute
    /// before the newest.
    #[test]
    fn a_run_made_just_before_the_newest_seen_still_comes() {
        let mut w = World::default();
        w.daemon.runs.push(info("a", RunStatus::Succeeded, 100_000));
        w.poll();
        w.daemon.runs.push(info("late", RunStatus::Failed, 99_000));
        w.poll();
        assert_eq!(ids(&w.messages), ["a", "late"]);
        assert_eq!(
            w.announced,
            ["late"],
            "ended after an earlier end seen: announced"
        );
        assert!(
            !w.daemon.asked.iter().any(|u| u == "/api/runs/late"),
            "listed, not read alone"
        );
    }

    /// Which ended runs are announced, each once: luật 5 table of a run
    /// seen going or not × succeeded, failed or canceled × listed again.
    #[test]
    fn each_ended_run_is_announced_once_and_a_canceled_one_never() {
        let mut w = World::default();
        // First poll: a run that just ended is history, not news.
        w.daemon
            .runs
            .push(info("old", RunStatus::Succeeded, 100_000));
        w.daemon
            .runs
            .push(info("going", RunStatus::Running, 100_500));
        w.poll();
        assert!(w.announced.is_empty(), "first poll: nothing announced");
        // Made and ended between two polls: succeeded and failed are
        // announced, canceled is the user's own doing.
        for (id, status) in [
            ("ok", RunStatus::Succeeded),
            ("bad", RunStatus::Failed),
            ("stopped", RunStatus::Canceled),
        ] {
            w.daemon.runs.push(info(id, status, 101_000));
        }
        w.poll();
        assert_eq!(w.announced, ["ok", "bad"]);
        // Seen going, then ended: announced once, not by two paths.
        w.daemon.set("going", RunStatus::Succeeded);
        w.poll();
        assert_eq!(w.announced, ["ok", "bad", "going"]);
        // All listed again (`since` reaches a minute back): nothing new.
        for _ in 0..3 {
            w.poll();
        }
        assert_eq!(w.announced, ["ok", "bad", "going"], "listed again: once");
        assert!(
            w.daemon.list(&w.watch.url()).iter().any(|r| r.id == "ok"),
            "still listed, so kept"
        );
        // A run much newer moves `since` on: the old ids are forgotten
        // (never listed again), the watcher keeps only the recent ones.
        w.daemon
            .runs
            .push(info("later", RunStatus::Succeeded, 10_000_000));
        w.poll();
        assert_eq!(w.announced, ["ok", "bad", "going", "later"]);
        assert_eq!(w.watch.ended.keys().collect::<Vec<_>>(), ["later"]);
        w.poll();
        assert_eq!(
            w.announced.len(),
            4,
            "the old ones, not listed: not announced"
        );
    }

    /// The first poll asks for the whole list and announces nothing; then
    /// only what is going and was made since the newest run seen.
    #[test]
    fn the_first_poll_reads_all_then_only_the_runs_made_lately() {
        let mut w = Watch::default();
        assert_eq!(w.url(), "/api/runs");
        let found = w.take(&[info("a", RunStatus::Succeeded, 100_000)], vec![]);
        assert!(found.ended.is_empty());
        assert_eq!(ids(&found.done), ["a"]);
        assert_eq!(
            w.url(),
            format!("/api/runs?since={}", 100_000 - SINCE_MARGIN_MS)
        );
        w.take(&[info("b", RunStatus::Running, 50)], vec![]);
        assert_eq!(
            w.url(),
            format!("/api/runs?since={}", 100_000 - SINCE_MARGIN_MS),
            "an older run does not move it back"
        );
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
