//! The path glob of a project file search (`GET /api/projects/{id}/search`
//! `glob=`, MCP `search_files` `pattern`): `*` and `?`, ASCII case ignored,
//! on the whole path, or on the base name when the pattern has no `/`.

/// Whether `path` matches `pattern`. It finds names in a list, never
/// decides whether one is taken.
#[must_use]
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let target = if pattern.contains('/') {
        path
    } else {
        path.rsplit('/').next().unwrap_or(path)
    };
    matches(pattern.as_bytes(), target.as_bytes())
}

/// `*` and `?` over bytes, in at most `p.len() × s.len()` steps: on a
/// mismatch only the last `*` takes one byte more (an earlier `*` taking
/// more could only be matched again by that later one). A recursion on
/// each `*` was exponential: `*a*a*a*a*a*a*a*b` on 40 `a` took seconds.
fn matches(p: &[u8], s: &[u8]) -> bool {
    let (mut pi, mut si) = (0, 0);
    // The last `*` seen, and the byte of `s` it is to take up to next.
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        match p.get(pi) {
            Some(b'*') => {
                star = Some((pi, si));
                pi += 1;
            }
            Some(&c) if c == b'?' || c.eq_ignore_ascii_case(&s[si]) => {
                pi += 1;
                si += 1;
            }
            _ => match star {
                Some((at, taken)) => {
                    star = Some((at, taken + 1));
                    pi = at + 1;
                    si = taken + 1;
                }
                None => return false,
            },
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_the_base_name_or_the_whole_path() {
        assert!(glob_match("*.jsx", "src/App.jsx"));
        assert!(!glob_match("*.jsx", "src/App.tsx"));
        assert!(glob_match("src/*.css", "src/a.css"));
        assert!(glob_match("a?.html", "ab.html"));
        assert!(glob_match("*.HTML", "pages/a.html"));
        assert!(!glob_match("src/*.css", "lib/a.css"));
        assert!(glob_match("*", "a.html"));
        assert!(glob_match("**", ""));
        assert!(glob_match("a*", "a"));
        assert!(!glob_match("a?", "a"));
        assert!(glob_match("*a*b", "xaxxb"));
        assert!(!glob_match("*a*b", "xaxxbx"));
        assert!(glob_match("*.*.js", "a.min.js"));
        assert!(glob_match("p*/*/i*.HTML", "pages/x/index.html"));
    }

    /// The step-by-step match agrees with the plain recursive definition on
    /// every pattern and name over a small alphabet.
    #[test]
    fn the_match_is_the_recursive_definition() {
        fn rec(p: &[u8], s: &[u8]) -> bool {
            match (p.first(), s.first()) {
                (None, None) => true,
                (Some(b'*'), _) => rec(&p[1..], s) || (!s.is_empty() && rec(p, &s[1..])),
                (Some(b'?'), Some(_)) => rec(&p[1..], &s[1..]),
                (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => rec(&p[1..], &s[1..]),
                _ => false,
            }
        }
        fn all(alphabet: &[u8], len: usize) -> Vec<Vec<u8>> {
            let mut out = vec![Vec::new()];
            for _ in 0..len {
                let more: Vec<Vec<u8>> = out
                    .iter()
                    .filter(|w| w.len() == out.last().map_or(0, Vec::len))
                    .flat_map(|w| {
                        alphabet.iter().map(move |&c| {
                            let mut w = w.clone();
                            w.push(c);
                            w
                        })
                    })
                    .collect();
                out.extend(more);
            }
            out
        }
        let patterns = all(b"ab*?", 4);
        let names = all(b"abA", 5);
        for p in &patterns {
            for s in &names {
                assert_eq!(
                    matches(p, s),
                    rec(p, s),
                    "{:?} on {:?}",
                    String::from_utf8_lossy(p),
                    String::from_utf8_lossy(s)
                );
            }
        }
    }

    /// Many stars against a long name that does not match: at once.
    #[test]
    fn many_stars_take_no_time() {
        // The recursion took 6.4 s on this one (review of #534).
        let name = "a".repeat(40);
        let start = std::time::Instant::now();
        assert!(!glob_match("*a*a*a*a*a*a*a*b", &name));
        assert!(!glob_match(
            "*a*a*a*a*a*a*a*a*a*a*a*a*b",
            &"a".repeat(4_000)
        ));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
    }
}
