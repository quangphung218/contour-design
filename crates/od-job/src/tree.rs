//! POSIX process trees from one `ps` listing of parent links.

use nix::sys::signal::{Signal, killpg};
use nix::unistd::{Pid, getpgrp};
use std::collections::BTreeSet;
use std::process::Command;

/// Process groups of every descendant of `root` (not `root` itself), as
/// `ps` lists them now. Empty when `ps` cannot run.
#[must_use]
pub fn descendant_groups(root: u32) -> Vec<i32> {
    let Ok(out) = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid="])
        .output()
    else {
        return Vec::new();
    };
    groups_below(root, &String::from_utf8_lossy(&out.stdout))
}

/// [`descendant_groups`] over a `pid ppid pgid` listing.
fn groups_below(root: u32, listing: &str) -> Vec<i32> {
    let procs: Vec<(u32, u32, i32)> = listing
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            Some((
                f.next()?.parse().ok()?,
                f.next()?.parse().ok()?,
                f.next()?.parse().ok()?,
            ))
        })
        .collect();
    let mut tree = BTreeSet::from([root]);
    let mut groups = Vec::new();
    // Parents may be listed after their children: repeat until stable.
    loop {
        let before = tree.len();
        for &(pid, ppid, pgid) in &procs {
            if tree.contains(&ppid) && tree.insert(pid) {
                groups.push(pgid);
            }
        }
        if tree.len() == before {
            return groups;
        }
    }
}

/// Sends `signal` to every group of `groups` (`None`: no signal, only
/// whether the group is there), skipping `0`, `1` and the caller's own
/// group: a kill of that would end the daemon. True when a group took it.
pub fn signal_groups(groups: &[i32], signal: Option<Signal>) -> bool {
    let own = getpgrp().as_raw();
    let mut took = false;
    // Every group, not only up to the first that takes it.
    for &g in groups.iter().filter(|&&g| g > 1 && g != own) {
        took |= killpg(Pid::from_raw(g), signal).is_ok();
    }
    took
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group of our own child takes the signal; the daemon's own group,
    /// `0` (the caller's group to `killpg`) and `1` never do.
    #[test]
    fn only_another_group_is_signalled() {
        use std::os::unix::process::CommandExt;
        let own = getpgrp().as_raw();
        assert!(!signal_groups(&[own, 0, 1, -1], None));
        let mut child = Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = i32::try_from(child.id()).unwrap();
        assert!(
            signal_groups(&[own, group], None),
            "the child's group is there"
        );
        assert!(signal_groups(&[group], Some(Signal::SIGKILL)));
        let status = child.wait().unwrap();
        assert!(!status.success(), "killed: {status:?}");
        assert!(!signal_groups(&[group], None), "gone with its leader");
    }

    /// macOS `ps` is setuid root: inside `sandbox-exec` (how the maintainer's pre-merge check runs
    /// `make check`) it cannot be executed, so the process-tree cleanup these
    /// tests check has nothing to list. They skip there and run everywhere else.
    fn ps_unavailable() -> bool {
        std::process::Command::new("ps")
            .args(["-p", "1"])
            .output()
            .is_err()
    }

    #[test]
    fn walks_children_listed_in_any_order() {
        let listing = "  1     0     1\n 30    20    30\n 20    10    10\n 10     1    10\n 40     1    40\nbad\n";
        let mut groups = groups_below(10, listing);
        groups.sort_unstable();
        assert_eq!(groups, [10, 30]);
        assert!(groups_below(40, listing).is_empty());
    }

    #[test]
    fn finds_a_live_child() {
        if ps_unavailable() {
            eprintln!("skipping: ps cannot run in this sandbox");
            return;
        }
        let mut child = Command::new("sleep").arg("5").spawn().expect("spawn sleep");
        let groups = descendant_groups(std::process::id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(!groups.is_empty());
    }
}
