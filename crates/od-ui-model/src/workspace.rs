//! Workspace state that is pure data: open file tabs, recently opened files
//! and the queue of messages typed while a run is going (spec 1.1, 1.2).

/// Most recent files kept for the quick switcher.
const RECENT_MAX: usize = 20;

/// Open file tabs and the active one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tabs {
    pub open: Vec<String>,
    pub active: Option<String>,
}

impl Tabs {
    /// Activates `path`, opening a tab for it when needed.
    pub fn open(&mut self, path: &str) {
        if !self.open.iter().any(|p| p == path) {
            let at = self
                .active
                .as_ref()
                .and_then(|a| self.open.iter().position(|p| p == a))
                .map_or(self.open.len(), |i| i + 1);
            self.open.insert(at, path.to_owned());
        }
        self.active = Some(path.to_owned());
    }

    /// Closes `path`; the right neighbour (else the left one) becomes active.
    pub fn close(&mut self, path: &str) {
        let Some(i) = self.open.iter().position(|p| p == path) else {
            return;
        };
        self.open.remove(i);
        if self.active.as_deref() == Some(path) {
            self.active = self
                .open
                .get(i)
                .or_else(|| i.checked_sub(1).and_then(|j| self.open.get(j)))
                .cloned();
        }
    }

    /// Cmd/Ctrl+1–8 pick that tab; 9 picks the last one, like browsers.
    pub fn select_nth(&mut self, n: usize) {
        let pick = if n >= 9 {
            self.open.last()
        } else {
            n.checked_sub(1).and_then(|i| self.open.get(i))
        };
        if let Some(p) = pick.cloned() {
            self.active = Some(p);
        }
    }

    /// Ctrl+Tab (`forward`) and Ctrl+Shift+Tab, wrapping around.
    pub fn cycle(&mut self, forward: bool) {
        let n = self.open.len();
        if n == 0 {
            return;
        }
        let cur = self
            .active
            .as_ref()
            .and_then(|a| self.open.iter().position(|p| p == a))
            .unwrap_or(0);
        let next = if forward {
            (cur + 1) % n
        } else {
            (cur + n - 1) % n
        };
        self.active = Some(self.open[next].clone());
    }

    /// Tabs of files renamed or moved (`to` says where a path went) take
    /// the new path in place; the active one stays active.
    pub fn rename(&mut self, to: impl Fn(&str) -> Option<String>) {
        let mut open: Vec<String> = Vec::with_capacity(self.open.len());
        for p in &self.open {
            let next = to(p).unwrap_or_else(|| p.clone());
            if !open.contains(&next) {
                open.push(next);
            }
        }
        self.open = open;
        if let Some(next) = self.active.as_deref().and_then(&to) {
            self.active = Some(next);
        }
    }

    /// Drops tabs whose file no longer exists.
    pub fn retain_existing(&mut self, exists: impl Fn(&str) -> bool) {
        let active = self.active.clone();
        self.open.retain(|p| exists(p));
        if let Some(a) = active.filter(|a| !exists(a)) {
            self.open.retain(|p| *p != a);
            self.active = self.open.first().cloned();
        }
    }
}

/// Moves `path` to the front of the recent list.
pub fn touch_recent(recent: &mut Vec<String>, path: &str) {
    recent.retain(|p| p != path);
    recent.insert(0, path.to_owned());
    recent.truncate(RECENT_MAX);
}

/// Adds the `files` not already in `list`, keeping its order (a retry puts
/// back the attachments of the message it resends).
pub fn add_missing(list: &mut Vec<String>, files: Vec<String>) {
    for f in files {
        if !list.contains(&f) {
            list.push(f);
        }
    }
}

/// A message waiting for the running turn to end.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Queued {
    pub id: String,
    pub text: String,
    /// When the user queued it (epoch ms): the time it counts as sent.
    pub sent_at: i64,
    /// A prepared turn (Continue, Finalize…), not the user's draft: it goes
    /// without the composer's files, attached comments and @ chips.
    #[serde(default)]
    pub prepared: bool,
}

/// Why the queue waits for the user instead of going out on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum QueueHold {
    /// The user stopped the turn before it (UI-003).
    Stopped,
    /// Contour went away, or the run's stream was lost (UI-008).
    LinkLost,
}

/// Whether the queue waits once a run ends with `status` (`None`: its
/// stream was lost) and `failure`, and why. `None`: it goes out on its own,
/// only after a turn that ran to its end.
#[must_use]
pub fn queue_hold(
    status: Option<od_contracts::RunStatus>,
    failure: Option<od_contracts::FailureCategory>,
) -> Option<QueueHold> {
    use od_contracts::{FailureCategory, RunStatus};
    match status {
        Some(RunStatus::Succeeded) => None,
        Some(RunStatus::Failed) if failure != Some(FailureCategory::DaemonRestart) => None,
        Some(RunStatus::Canceled) => Some(QueueHold::Stopped),
        Some(RunStatus::Failed | RunStatus::Running) | None => Some(QueueHold::LinkLost),
    }
}

/// Why the queue waits once it is held again for `why`: a queue already
/// held keeps its reason (a message sent past a queue held by Stop that
/// then loses the connection does not make it "connection lost").
#[must_use]
pub fn held_for(current: Option<QueueHold>, why: QueueHold) -> QueueHold {
    current.unwrap_or(why)
}

/// A held queue as stored next to the conversation's draft, so a reload
/// or closing the app does not lose what the user typed.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredHold {
    why: QueueHold,
    items: Vec<Queued>,
}

/// What to store for a queue held for `why` (`None`: not held): empty
/// when there is nothing to keep.
#[must_use]
pub fn encode_held(why: Option<QueueHold>, items: &[Queued]) -> String {
    match why {
        Some(why) if !items.is_empty() => serde_json::to_string(&StoredHold {
            why,
            items: items.to_vec(),
        })
        .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The held queue [`encode_held`] stored, if any.
#[must_use]
pub fn decode_held(stored: &str) -> Option<(QueueHold, Vec<Queued>)> {
    let StoredHold { why, items } = serde_json::from_str(stored).ok()?;
    (!items.is_empty()).then_some((why, items))
}

/// Moves the item at `from` to `to` (both clamped), for drag and drop and
/// the up/down buttons.
pub fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from >= items.len() {
        return;
    }
    let item = items.remove(from);
    let to = to.min(items.len());
    items.insert(to, item);
}

/// Narrowest chat pane, px (the original's split layout).
pub const CHAT_MIN: f64 = 345.0;
/// Room the workspace keeps next to the chat, px.
const WORKSPACE_MIN: f64 = 400.0;

/// The chat pane width for a drag to `want` px in a split `total` px wide:
/// at least [`CHAT_MIN`], at most 720 or half the split (whichever is
/// larger), and never squeezing the workspace under 400 px.
#[must_use]
pub fn clamp_chat_width(want: f64, total: f64) -> f64 {
    let max = 720f64.max(total / 2.0).min(total - WORKSPACE_MIN);
    want.min(max).max(CHAT_MIN)
}

/// A tab's name in four parts, which together are the name: `head` and
/// `mid` shrink to an ellipsis in a narrow bar, `keep` and `end` stay
/// whole. `keep` is where the name parts from the other open tabs' names
/// (`page-9` among `page-1` … `page-14`), `end` its last chars with the
/// extension, so tabs sharing a long prefix and suffix stay apart (#452).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabParts {
    pub head: String,
    pub keep: String,
    pub mid: String,
    pub end: String,
}

/// Chars of a name always shown at its end (with the extension).
const TAB_END: usize = 8;
/// Most chars of the differing part kept whole; the rest may shrink.
const TAB_KEEP: usize = 12;

/// Most chars of a name its tab never cuts (#653): `index.html` is read
/// whole at every window width.
const TAB_SHORT: usize = 12;

/// Whether the tab of `name` keeps its width in a narrow bar.
#[must_use]
pub fn short_tab(name: &str) -> bool {
    name.chars().count() <= TAB_SHORT
}

/// `name` split for its tab among `others`, the names of the other tabs.
#[must_use]
pub fn tab_parts(name: &str, others: &[&str]) -> TabParts {
    let chars: Vec<char> = name.chars().collect();
    let n = chars.len();
    let ext = chars.iter().rposition(|c| *c == '.').map_or(0, |i| n - i);
    let end_at = n - TAB_END.max(ext).min(n);
    let is_sep = |c: char| matches!(c, '-' | '_' | '.' | ' ');
    let text = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let mut prefix = 0;
    let mut suffix = 0;
    for o in others.iter().filter(|o| **o != name) {
        let o: Vec<char> = o.chars().collect();
        let p = chars.iter().zip(&o).take_while(|(a, b)| a == b).count();
        let s = chars
            .iter()
            .rev()
            .zip(o.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        prefix = prefix.max(p);
        // The suffix shared with this name never reaches into the
        // prefix shared with it: "-1-" and "-11-" share both "1"s.
        suffix = suffix.max(s.min(n - p));
    }
    if prefix == 0 && suffix == 0 {
        return TabParts {
            head: text(0, end_at),
            end: text(end_at, n),
            ..TabParts::default()
        };
    }
    // Whole words: back to the start of the word where the names part,
    // on to the separator that starts the shared ending.
    let from = (0..prefix)
        .rev()
        .find(|i| is_sep(chars[*i]))
        .map_or(0, |i| i + 1);
    let mut to = (n - suffix).max(from);
    while to < n && !is_sep(chars[to]) {
        to += 1;
    }
    // The differing part may reach into the last chars: then the end
    // starts after it.
    let keep_to = to.min(from + TAB_KEEP);
    let end_from = end_at.max(to);
    TabParts {
        head: text(0, from),
        keep: text(from, keep_to),
        mid: text(keep_to, end_from),
        end: text(end_from, n),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_name_of_12_chars_or_less_is_short() {
        use super::short_tab;
        assert!(short_tab("index.html"));
        assert!(short_tab("contact.html"));
        assert!(!short_tab("products.html"));
        // Chars, not bytes.
        assert!(short_tab("giới-thiệu.m"));
    }

    #[test]
    fn a_tab_keeps_the_part_of_its_name_that_differs() {
        use super::tab_parts;
        let names: Vec<String> = (1..=14)
            .map(|n| format!("trang-con-so-{n}-voi-ten-file-kha-dai.html"))
            .collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let parts: Vec<_> = refs.iter().map(|n| tab_parts(n, &refs)).collect();
        for (name, p) in refs.iter().zip(&parts) {
            assert_eq!(format!("{}{}{}{}", p.head, p.keep, p.mid, p.end), *name);
            assert_eq!(p.end, "dai.html", "{name}");
        }
        let kept: Vec<&str> = parts.iter().map(|p| p.keep.as_str()).collect();
        let want: Vec<String> = (1..=14).map(|n| n.to_string()).collect();
        assert_eq!(kept, want);
        // One tab: the end kept, the rest may shrink.
        let alone = tab_parts("a-very-long-unique-page-name.html", &[]);
        assert_eq!((alone.keep.as_str(), alone.end.as_str()), ("", "ame.html"));
        // A long extension stays whole; a short name is all `end`.
        assert_eq!(tab_parts("notes.markdown", &[]).end, ".markdown");
        assert_eq!(tab_parts("a.md", &[]).end, "a.md");
        // Names apart from the start: the differing word, at most 12 chars.
        let p = tab_parts("trang-gioi-thieu-cong-ty-abc.html", &["trang-lien-he.html"]);
        assert_eq!(p.head, "trang-");
        assert_eq!(p.keep, "gioi-thieu-c");
        assert_eq!(
            format!("{}{}{}{}", p.head, p.keep, p.mid, p.end),
            "trang-gioi-thieu-cong-ty-abc.html"
        );
        // Same name in two folders: nothing tells them apart but the path.
        let same = tab_parts("index.html", &["index.html"]);
        assert_eq!(
            format!("{}{}{}{}", same.head, same.keep, same.mid, same.end),
            "index.html"
        );
        // Vietnamese and other non-ASCII names split on chars.
        let p = tab_parts("báo-cáo-quý-2.html", &["báo-cáo-quý-10.html"]);
        assert_eq!(p.keep, "2");
    }

    #[test]
    fn a_retry_adds_back_only_the_missing_attachments() {
        let mut list = vec!["a.png".to_owned()];
        add_missing(&mut list, vec!["b.pdf".to_owned(), "a.png".to_owned()]);
        assert_eq!(list, ["a.png", "b.pdf"]);
    }

    use super::*;

    fn tabs(open: &[&str], active: &str) -> Tabs {
        Tabs {
            open: open.iter().map(|s| (*s).to_owned()).collect(),
            active: Some(active.to_owned()),
        }
    }

    #[test]
    fn open_inserts_after_active_and_activates() {
        let mut t = tabs(&["a", "b"], "a");
        t.open("c");
        assert_eq!(t, tabs(&["a", "c", "b"], "c"));
        t.open("b");
        assert_eq!(t, tabs(&["a", "c", "b"], "b"), "existing tab is reused");
    }

    #[test]
    fn close_picks_a_neighbour() {
        let mut t = tabs(&["a", "b", "c"], "b");
        t.close("b");
        assert_eq!(t, tabs(&["a", "c"], "c"));
        t.close("c");
        assert_eq!(t, tabs(&["a"], "a"));
        t.close("a");
        assert_eq!(t, Tabs::default());
        let mut t = tabs(&["a", "b"], "a");
        t.close("b");
        assert_eq!(
            t,
            tabs(&["a"], "a"),
            "closing another tab keeps the active one"
        );
    }

    #[test]
    fn nth_and_cycle() {
        let mut t = tabs(&["a", "b", "c"], "a");
        t.select_nth(2);
        assert_eq!(t.active.as_deref(), Some("b"));
        t.select_nth(9);
        assert_eq!(t.active.as_deref(), Some("c"));
        t.select_nth(7);
        assert_eq!(t.active.as_deref(), Some("c"), "missing tab: no change");
        t.cycle(true);
        assert_eq!(t.active.as_deref(), Some("a"));
        t.cycle(false);
        assert_eq!(t.active.as_deref(), Some("c"));
    }

    #[test]
    fn a_rename_keeps_the_tab_in_place_and_active() {
        let mut t = tabs(&["a", "b", "c"], "b");
        t.rename(|p| (p == "b").then(|| "x".to_owned()));
        assert_eq!(t, tabs(&["a", "x", "c"], "x"));
        // A folder moved: every tab in it; another file shown stays shown.
        let mut t = tabs(&["d/a", "b", "d/c"], "b");
        t.rename(|p| p.strip_prefix("d/").map(|r| format!("e/{r}")));
        assert_eq!(t, tabs(&["e/a", "b", "e/c"], "b"));
        // Onto a path open already: one tab.
        let mut t = tabs(&["a", "b"], "a");
        t.rename(|p| (p == "a").then(|| "b".to_owned()));
        assert_eq!(t, tabs(&["b"], "b"));
    }

    #[test]
    fn retain_existing_moves_off_deleted_active() {
        let mut t = tabs(&["a", "b", "c"], "b");
        t.retain_existing(|p| p != "b");
        assert_eq!(t, tabs(&["a", "c"], "a"));
    }

    #[test]
    fn recent_and_queue_moves() {
        let mut r = vec!["a".to_owned(), "b".to_owned()];
        touch_recent(&mut r, "b");
        assert_eq!(r, ["b", "a"]);
        let mut q = vec![1, 2, 3];
        move_item(&mut q, 0, 2);
        assert_eq!(q, [2, 3, 1]);
        move_item(&mut q, 2, 0);
        assert_eq!(q, [1, 2, 3]);
        move_item(&mut q, 5, 0);
        assert_eq!(q, [1, 2, 3]);
    }

    #[test]
    fn a_held_queue_keeps_why_it_waits() {
        assert_eq!(
            held_for(Some(QueueHold::Stopped), QueueHold::LinkLost),
            QueueHold::Stopped
        );
        assert_eq!(
            held_for(Some(QueueHold::LinkLost), QueueHold::Stopped),
            QueueHold::LinkLost
        );
        assert_eq!(held_for(None, QueueHold::LinkLost), QueueHold::LinkLost);
    }

    #[test]
    fn only_a_turn_that_ran_to_its_end_sends_the_queue() {
        use od_contracts::{FailureCategory, RunStatus};
        assert_eq!(queue_hold(Some(RunStatus::Succeeded), None), None);
        assert_eq!(
            queue_hold(Some(RunStatus::Failed), Some(FailureCategory::AgentError)),
            None
        );
        // UI-003: Stop means stop.
        assert_eq!(
            queue_hold(Some(RunStatus::Canceled), None),
            Some(QueueHold::Stopped)
        );
        // QA-114: Contour quitting stopped the turn before.
        assert_eq!(
            queue_hold(Some(RunStatus::Canceled), Some(FailureCategory::AppQuit)),
            Some(QueueHold::Stopped)
        );
        // UI-008: Contour went away; sending now would fail too, and the
        // hint must not say the turn was stopped.
        assert_eq!(
            queue_hold(
                Some(RunStatus::Failed),
                Some(FailureCategory::DaemonRestart)
            ),
            Some(QueueHold::LinkLost)
        );
        assert_eq!(
            queue_hold(None, None),
            Some(QueueHold::LinkLost),
            "stream lost"
        );
    }

    #[test]
    fn a_held_queue_is_kept_across_a_reload() {
        let items = vec![Queued {
            id: "q1".into(),
            text: "queued while cut".into(),
            sent_at: 7,
            prepared: false,
        }];
        // Stored before `prepared` existed: a message the user wrote.
        assert_eq!(
            decode_held(
                r#"{"why":"LinkLost","items":[{"id":"q1","text":"queued while cut","sent_at":7}]}"#
            ),
            Some((QueueHold::LinkLost, items.clone()))
        );
        let stored = encode_held(Some(QueueHold::LinkLost), &items);
        assert_eq!(
            decode_held(&stored),
            Some((QueueHold::LinkLost, items.clone()))
        );
        // Not held, or nothing left: nothing is kept.
        assert_eq!(encode_held(None, &items), "");
        assert_eq!(encode_held(Some(QueueHold::Stopped), &[]), "");
        assert_eq!(decode_held(""), None);
        assert_eq!(decode_held("not json"), None);
    }

    #[test]
    fn chat_width_stays_in_bounds() {
        assert_eq!(clamp_chat_width(100.0, 1400.0), CHAT_MIN);
        assert_eq!(clamp_chat_width(500.0, 1400.0), 500.0);
        assert_eq!(clamp_chat_width(900.0, 1400.0), 720.0);
        assert_eq!(clamp_chat_width(1500.0, 2400.0), 1200.0);
        assert_eq!(
            clamp_chat_width(900.0, 1000.0),
            600.0,
            "workspace keeps 400"
        );
        assert_eq!(
            clamp_chat_width(900.0, 600.0),
            CHAT_MIN,
            "never under the minimum"
        );
    }
}
