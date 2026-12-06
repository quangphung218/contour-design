//! The path glob of a project file search (`GET /api/projects/{id}/search`
//! `glob=`, MCP `search_files` `pattern`): `*` and `?`, ASCII case ignored,
//! on the whole path, or on the base name when the pattern has no `/`.

/// Whether `path` matches `pattern`. It finds names in a list, never
/// decides whether one is taken.
#[must_use]
pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => go(&p[1..], s) || (!s.is_empty() && go(p, &s[1..])),
            (Some(b'?'), Some(_)) => go(&p[1..], &s[1..]),
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => go(&p[1..], &s[1..]),
            _ => false,
        }
    }
    let target = if pattern.contains('/') {
        path
    } else {
        path.rsplit('/').next().unwrap_or(path)
    };
    go(pattern.as_bytes(), target.as_bytes())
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
    }
}
