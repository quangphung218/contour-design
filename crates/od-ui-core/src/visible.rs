//! Whether the window is on screen (`document.hidden`), with one
//! `visibilitychange` listener for the whole app (#389). Repeated work
//! (polls, clocks) runs through [`every`]: its pace
//! says how often while shown and while hidden (`None` stops it), and a
//! window shown again runs it at once, so what it shows is fresh. Screens
//! never add a listener of their own.

use leptos::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

/// A ticker or watcher; [`Ticker::stop`] ends it. `Copy`, so a cleanup
/// can hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticker(u64);

type Run = Rc<dyn Fn()>;
type PaceFn = Rc<dyn Fn(bool) -> Option<Duration>>;
type WatchFn = Rc<dyn Fn(bool)>;

enum Entry {
    Tick {
        run: Run,
        pace: PaceFn,
        /// The timer set and its token: a timer that fires with another
        /// token was cancelled and does nothing. A cancel is not trusted
        /// to stop it (a cleared id may still fire, as under a test
        /// clock whose ids do not fit an `i32` handle).
        timer: Option<(timer::Handle, u64)>,
    },
    Watch(WatchFn),
}

struct State {
    shown: Cell<bool>,
    listening: Cell<bool>,
    next: Cell<u64>,
    tokens: Cell<u64>,
    entries: RefCell<BTreeMap<u64, Entry>>,
}

thread_local! {
    static STATE: State = const {
        State {
            shown: Cell::new(true),
            listening: Cell::new(false),
            next: Cell::new(0),
            tokens: Cell::new(0),
            entries: RefCell::new(BTreeMap::new()),
        }
    };
}

fn with<R>(f: impl FnOnce(&State) -> R) -> R {
    STATE.with(|s| {
        if !s.listening.replace(true)
            && let Some(shown) = timer::listen()
        {
            s.shown.set(shown);
        }
        f(s)
    })
}

fn add(entry: Entry) -> Ticker {
    with(|s| {
        let id = s.next.get();
        s.next.set(id + 1);
        s.entries.borrow_mut().insert(id, entry);
        Ticker(id)
    })
}

/// A token no timer had before.
fn token() -> u64 {
    STATE.with(|s| {
        s.tokens.set(s.tokens.get() + 1);
        s.tokens.get()
    })
}

/// Whether the window is shown now.
pub fn shown() -> bool {
    with(|s| s.shown.get())
}

/// Runs `run` every `pace(shown)`; `None` waits for the next change. A
/// window shown again runs it at once, then on its pace. The first run is
/// the caller's, as before a ticker (it does not run here).
pub fn every(
    pace: impl Fn(bool) -> Option<Duration> + 'static,
    run: impl Fn() + 'static,
) -> Ticker {
    let t = add(Entry::Tick {
        run: Rc::new(run),
        pace: Rc::new(pace),
        timer: None,
    });
    arm(t.0);
    t
}

/// Stops while hidden, runs every `period` while shown.
pub fn every_shown(period: Duration, run: impl Fn() + 'static) -> Ticker {
    every(move |shown| shown.then_some(period), run)
}

/// How often a job is asked about while the window is hidden: nobody
/// sees its progress, and a window shown again asks at once.
pub const HIDDEN_JOB_POLL: Duration = Duration::from_secs(10);

/// The pace of a poll of a job (a design system made): every `shown`
/// while shown, every [`HIDDEN_JOB_POLL`] while hidden.
pub fn job_pace(shown: Duration) -> impl Fn(bool) -> Option<Duration> + 'static {
    move |on| Some(if on { shown } else { HIDDEN_JOB_POLL })
}

/// One beat of `pace`, as [`every`] runs: a loop in a task waits with it
/// instead of a raw timer, so it stops or slows while hidden. `None`
/// waits for the window to show; a window shown again ends the wait at
/// once. Dropped before it ends (the task stopped), its ticker goes.
pub fn pause(pace: impl Fn(bool) -> Option<Duration> + 'static) -> Pause {
    let state = Rc::new(RefCell::new(Beat::default()));
    let s = state.clone();
    let ticker = every(pace, move || {
        let waker = {
            let mut s = s.borrow_mut();
            s.done = true;
            s.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    });
    Pause { state, ticker }
}

#[derive(Default)]
struct Beat {
    done: bool,
    waker: Option<std::task::Waker>,
}

/// The wait [`pause`] gives.
pub struct Pause {
    state: Rc<RefCell<Beat>>,
    ticker: Ticker,
}

impl std::future::Future for Pause {
    type Output = ();

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        let mut s = self.state.borrow_mut();
        if s.done {
            std::task::Poll::Ready(())
        } else {
            s.waker = Some(cx.waker().clone());
            std::task::Poll::Pending
        }
    }
}

impl Drop for Pause {
    fn drop(&mut self) {
        self.ticker.stop();
    }
}

/// Calls `f(shown)` on each change.
pub fn watch(f: impl Fn(bool) + 'static) -> Ticker {
    add(Entry::Watch(Rc::new(f)))
}

/// True once the window has been hidden for `after`, false as soon as it
/// shows. Ends with the owner it is made in.
pub fn hidden_for(after: Duration) -> ReadSignal<bool> {
    let (out, set) = signal(false);
    // The wait set and its token (see `Entry::Tick::timer`).
    let wait = Rc::new(Cell::new(None::<(timer::Handle, u64)>));
    let arm_wait = {
        let wait = wait.clone();
        move |shown: bool| {
            if let Some((h, _)) = wait.take() {
                timer::cancel(h);
            }
            if shown {
                set.try_set(false);
            } else {
                let mine = token();
                let current = Rc::downgrade(&wait);
                let h = timer::schedule(after, move || {
                    let Some(current) = current.upgrade() else {
                        return;
                    };
                    if current.get().is_some_and(|(_, t)| t == mine) {
                        current.set(None);
                        set.try_set(true);
                    }
                });
                wait.set(h.map(|h| (h, mine)));
            }
        }
    };
    if !shown() {
        arm_wait(false);
    }
    let w = watch(arm_wait);
    let wait = send_wrapper::SendWrapper::new(wait);
    on_cleanup(move || {
        w.stop();
        if let Some((h, _)) = Cell::take(&*wait) {
            timer::cancel(h);
        }
    });
    out
}

impl Ticker {
    /// Ends it; a stopped ticker never runs again.
    pub fn stop(self) {
        let gone = STATE.with(|s| s.entries.borrow_mut().remove(&self.0));
        if let Some(Entry::Tick {
            timer: Some((h, _)),
            ..
        }) = gone
        {
            timer::cancel(h);
        }
    }

    /// Stops it when the current owner is cleaned up.
    pub fn until_cleanup(self) -> Self {
        on_cleanup(move || self.stop());
        self
    }
}

/// Sets the next run of ticker `id` from its pace, dropping any other.
fn arm(id: u64) {
    let Some((pace, shown)) = STATE.with(|s| {
        let mut entries = s.entries.borrow_mut();
        match entries.get_mut(&id) {
            Some(Entry::Tick { pace, timer, .. }) => {
                if let Some((h, _)) = timer.take() {
                    timer::cancel(h);
                }
                Some((pace.clone(), s.shown.get()))
            }
            _ => None,
        }
    }) else {
        return;
    };
    let Some(d) = pace(shown) else { return };
    let mine = token();
    let handle = timer::schedule(d, move || fire(id, mine));
    STATE.with(|s| match s.entries.borrow_mut().get_mut(&id) {
        Some(Entry::Tick { timer, .. }) => *timer = handle.map(|h| (h, mine)),
        // Stopped by its own pace: drop what was set.
        _ => {
            if let Some(h) = handle {
                timer::cancel(h);
            }
        }
    });
}

fn fire(id: u64, mine: u64) {
    let run = STATE.with(|s| match s.entries.borrow_mut().get_mut(&id) {
        // Only the timer set last: one cancelled may still come.
        Some(Entry::Tick { run, timer, .. }) if timer.is_some_and(|(_, t)| t == mine) => {
            *timer = None;
            Some(run.clone())
        }
        _ => None,
    });
    if let Some(run) = run {
        run();
        arm(id);
    }
}

/// The window turned `shown` (true) or hidden.
fn turn(shown: bool) {
    let ids: Vec<u64> = STATE.with(|s| {
        if s.shown.replace(shown) == shown {
            return Vec::new();
        }
        s.entries.borrow().keys().copied().collect()
    });
    for id in ids {
        enum Due {
            Tick(Run),
            Watch(WatchFn),
        }
        let due = STATE.with(|s| match s.entries.borrow_mut().get_mut(&id) {
            Some(Entry::Tick { run, timer, .. }) => {
                if let Some((h, _)) = timer.take() {
                    timer::cancel(h);
                }
                Some(Due::Tick(run.clone()))
            }
            Some(Entry::Watch(f)) => Some(Due::Watch(f.clone())),
            None => None,
        });
        match due {
            Some(Due::Tick(run)) => {
                if shown {
                    run();
                }
                arm(id);
            }
            Some(Due::Watch(f)) => f(shown),
            None => {}
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod timer {
    use leptos::prelude::{TimeoutHandle, set_timeout_with_handle};
    use std::time::Duration;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;

    pub type Handle = TimeoutHandle;

    pub fn schedule(d: Duration, f: impl FnOnce() + 'static) -> Option<Handle> {
        set_timeout_with_handle(f, d).ok()
    }

    pub fn cancel(h: Handle) {
        h.clear();
    }

    /// The app's one `visibilitychange` listener; the state now.
    pub fn listen() -> Option<bool> {
        let doc = web_sys::window()?.document()?;
        let on_change = Closure::<dyn Fn()>::new(|| {
            let hidden = web_sys::window()
                .and_then(|w| w.document())
                .is_some_and(|d| d.hidden());
            super::turn(!hidden);
        });
        doc.add_event_listener_with_callback(
            "visibilitychange",
            on_change.as_ref().unchecked_ref(),
        )
        .ok()?;
        // For the page's life: one listener for the app.
        on_change.forget();
        Some(!doc.hidden())
    }
}

/// A clock the tests move by hand. Native builds are tests only: the tests
/// of `od-ui` (`notify.rs`) move it too, so it is not `cfg(test)` (#581).
#[cfg(not(target_arch = "wasm32"))]
mod timer {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    pub type Handle = u64;
    type Due = (Handle, Duration, Box<dyn FnOnce()>);

    thread_local! {
        static NOW: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static NEXT: Cell<Handle> = const { Cell::new(0) };
        static QUEUE: RefCell<Vec<Due>> = RefCell::new(Vec::new());
        static LEAKY: Cell<bool> = const { Cell::new(false) };
    }

    pub fn schedule(d: Duration, f: impl FnOnce() + 'static) -> Option<Handle> {
        let h = NEXT.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        let at = NOW.with(Cell::get) + d;
        QUEUE.with(|q| q.borrow_mut().push((h, at, Box::new(f))));
        Some(h)
    }

    pub fn cancel(h: Handle) {
        if LEAKY.with(Cell::get) {
            return;
        }
        QUEUE.with(|q| q.borrow_mut().retain(|(x, ..)| *x != h));
    }

    /// From now on a cancelled timer still fires.
    #[cfg(test)]
    pub fn leak_cancels() {
        LEAKY.with(|l| l.set(true));
    }

    pub fn listen() -> Option<bool> {
        None
    }

    /// Timers waiting now.
    pub fn pending() -> usize {
        QUEUE.with(|q| q.borrow().len())
    }

    /// Moves the clock on by `d`, running what falls due in order.
    pub fn advance(d: Duration) {
        let end = NOW.with(Cell::get) + d;
        loop {
            let next = QUEUE.with(|q| {
                let mut q = q.borrow_mut();
                let i = (0..q.len())
                    .filter(|&i| q[i].1 <= end)
                    .min_by_key(|&i| (q[i].1, q[i].0))?;
                Some(q.remove(i))
            });
            let Some((_, at, f)) = next else { break };
            NOW.with(|n| n.set(at));
            f();
        }
        NOW.with(|n| n.set(end));
    }
}

/// The test clock and window, for tests of other modules' paces.
#[cfg(not(target_arch = "wasm32"))]
pub mod clock {
    pub use super::timer::{advance, pending};

    /// The window turns shown (true) or hidden.
    pub fn turn(shown: bool) {
        super::turn(shown);
    }
}

#[cfg(test)]
mod tests {
    use super::timer::{advance, leak_cancels, pending};
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn counter() -> (Rc<Cell<u32>>, impl Fn() + 'static) {
        let n = Rc::new(Cell::new(0));
        let m = n.clone();
        (n, move || m.set(m.get() + 1))
    }

    #[test]
    fn a_poll_stops_while_hidden_and_runs_once_when_shown_again() {
        let (runs, run) = counter();
        let t = every_shown(3 * S, run);
        advance(9 * S);
        assert_eq!(runs.get(), 3, "every 3 s while shown");
        turn(false);
        assert_eq!(pending(), 0, "no timer while hidden");
        advance(60 * S);
        assert_eq!(runs.get(), 3, "nothing while hidden");
        turn(true);
        assert_eq!(runs.get(), 4, "shown again: one run at once");
        advance(3 * S);
        assert_eq!(runs.get(), 5, "then on its pace");
        t.stop();
        advance(30 * S);
        assert_eq!((runs.get(), pending()), (5, 0), "stopped: never again");
    }

    /// A cancelled timer that fires anyway (a cleared id that still
    /// comes, as under Playwright's clock) runs nothing: hidden stays quiet.
    #[test]
    fn a_cancelled_timer_that_fires_anyway_runs_nothing() {
        leak_cancels();
        let (runs, run) = counter();
        let t = every_shown(3 * S, run);
        advance(S);
        turn(false);
        advance(60 * S);
        assert_eq!(runs.get(), 0, "the timer set while shown came while hidden");
        turn(true);
        advance(S);
        assert_eq!(
            runs.get(),
            1,
            "shown: one run at once, the old timer does nothing"
        );
        advance(2 * S);
        assert_eq!(runs.get(), 2);
        t.stop();
        advance(30 * S);
        assert_eq!(runs.get(), 2, "stopped, though its timer still came");
        let owner = Owner::new();
        owner.with(|| {
            let still = hidden_for(30 * S);
            turn(false);
            advance(20 * S);
            turn(true);
            turn(false);
            advance(15 * S);
            assert!(
                !still.get_untracked(),
                "the first wait, cut short, does not count"
            );
            advance(15 * S);
            assert!(still.get_untracked());
        });
    }

    /// Whether `p` has ended (polled once, as a task's wake-up would).
    fn ended(p: &mut Pause) -> bool {
        use std::future::Future;
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        std::pin::Pin::new(p).poll(&mut cx).is_ready()
    }

    #[test]
    fn a_pause_ends_on_its_beat_and_waits_for_the_window_while_hidden() {
        // Shown: one beat.
        let mut p = pause(|shown| shown.then_some(S));
        assert!(!ended(&mut p));
        advance(S);
        assert!(ended(&mut p), "shown: ends after its beat");
        drop(p);
        assert_eq!(pending(), 0, "ended and dropped: no timer left");
        // Hidden with `None`: no timer, nothing ends until shown.
        turn(false);
        let mut p = pause(|shown| shown.then_some(S));
        assert_eq!(pending(), 0, "hidden: no timer");
        advance(60 * S);
        assert!(!ended(&mut p));
        turn(true);
        assert!(ended(&mut p), "shown again: ends at once");
        drop(p);
        // A job's pace: slower while hidden, never stopped.
        turn(false);
        let mut p = pause(job_pace(S));
        advance(HIDDEN_JOB_POLL - S);
        assert!(!ended(&mut p), "hidden: not on the shown beat");
        advance(S);
        assert!(ended(&mut p), "hidden: on the hidden beat");
        drop(p);
        turn(true);
        // Dropped before its end (the task stopped): its ticker goes.
        let p = pause(|shown| shown.then_some(S));
        drop(p);
        assert_eq!(pending(), 0, "dropped: its timer is gone");
        turn(false);
        turn(true);
        assert_eq!(pending(), 0, "and it is not armed again when shown");
    }

    #[test]
    fn a_pace_may_go_slower_while_hidden() {
        let (runs, run) = counter();
        let _t = every(|shown| Some(if shown { 3 * S } else { 30 * S }), run);
        turn(false);
        advance(29 * S);
        assert_eq!(runs.get(), 0);
        advance(S);
        assert_eq!(runs.get(), 1, "every 30 s while hidden");
        assert_eq!(pending(), 1);
    }

    #[test]
    fn the_same_state_twice_runs_nothing() {
        let (runs, run) = counter();
        let _t = every_shown(3 * S, run);
        turn(true);
        assert_eq!(
            (runs.get(), pending()),
            (0, 1),
            "shown and shown: no extra run, one timer"
        );
        turn(false);
        turn(false);
        turn(true);
        assert_eq!((runs.get(), pending()), (1, 1));
    }

    #[test]
    fn a_ticker_stopped_by_its_own_run_is_not_armed_again() {
        let runs = Rc::new(Cell::new(0));
        let me = Rc::new(Cell::new(None::<Ticker>));
        let t = {
            let (runs, me) = (runs.clone(), me.clone());
            every_shown(S, move || {
                runs.set(runs.get() + 1);
                if let Some(t) = me.get() {
                    t.stop();
                }
            })
        };
        me.set(Some(t));
        advance(5 * S);
        assert_eq!((runs.get(), pending()), (1, 0));
    }

    #[test]
    fn hidden_for_turns_on_after_its_wait_and_off_when_shown() {
        let owner = Owner::new();
        owner.with(|| {
            let still = hidden_for(30 * S);
            turn(false);
            advance(29 * S);
            assert!(
                !still.get_untracked(),
                "a short look away keeps the page live"
            );
            advance(S);
            assert!(still.get_untracked());
            turn(true);
            assert!(!still.get_untracked(), "shown: live again at once");
            turn(false);
            advance(10 * S);
            turn(true);
            advance(60 * S);
            assert!(
                !still.get_untracked(),
                "a wait cut short by showing never lands"
            );
        });
        owner.cleanup();
        assert_eq!(pending(), 0, "cleaned up: no watcher, no timer");
        turn(false);
        assert_eq!(pending(), 0);
    }
}
