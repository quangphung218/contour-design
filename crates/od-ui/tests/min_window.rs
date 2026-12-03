//! The desktop window's narrowest width (`min_inner_size` in
//! `apps/desktop/src/main.rs`) keeps the Studio side by side: no rule that
//! stacks it (the chat or the workspace in one column, the files panel
//! hidden) applies at that width (#446: at exactly 900 the Studio stacked
//! into a 66 px chat). Source scan of `styles/app.css`; a rule that only
//! narrows the columns (`@media (max-width: 1180px)`) is no stack.

use std::fs;
use std::path::Path;

/// `css` without comments.
fn strip_comments(css: &str) -> String {
    let mut out = String::new();
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    out.push_str(rest);
    out
}

/// Each `@media (max-width: Npx) { … }` of `css`: N and the block's text.
fn max_width_blocks(css: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let mut rest = css;
    while let Some(at) = rest.find("@media") {
        rest = &rest[at..];
        let Some(open) = rest.find('{') else { break };
        let query = &rest[..open];
        let mut depth = 0;
        let mut end = rest.len();
        for (i, c) in rest[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = rest[open + 1..end].to_owned();
        if let Some(n) = query
            .split("max-width:")
            .nth(1)
            .and_then(|v| v.trim().split("px").next())
            .and_then(|v| v.trim().parse().ok())
        {
            out.push((n, body));
        }
        rest = &rest[end.min(rest.len())..];
    }
    out
}

/// The rules of a block that stack the Studio: `.studio` or `.workspace`
/// in a single column (`grid-template-columns` with one track), or
/// `.files` hidden.
fn stacking_rules(block: &str) -> Vec<String> {
    let mut out = Vec::new();
    for rule in block.split('}') {
        let Some((selector, body)) = rule.split_once('{') else {
            continue;
        };
        let selector = selector.trim();
        let studio = selector.split(',').any(|s| {
            let s = s.trim();
            s == ".studio" || s == ".workspace" || s.starts_with(".studio.")
        });
        let files = selector.split(',').any(|s| s.trim() == ".files");
        for decl in body.split(';') {
            let Some((prop, value)) = decl.split_once(':') else {
                continue;
            };
            let (prop, value) = (prop.trim(), value.trim());
            // `1fr` or `minmax(0, 1fr)`: one track. Commas inside a
            // function do not split tracks.
            let mut depth = 0;
            let tracks = value
                .split(|c: char| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    c == ' ' && depth == 0
                })
                .filter(|t| !t.is_empty())
                .count();
            if (studio && prop == "grid-template-columns" && tracks == 1)
                || (files && prop == "display" && value == "none")
            {
                out.push(format!("{selector} {{ {prop}: {value} }}"));
            }
        }
    }
    out
}

fn min_window_width(main_rs: &str) -> u32 {
    let at = main_rs
        .find(".min_inner_size(")
        .unwrap_or_else(|| panic!("no min_inner_size in apps/desktop/src/main.rs"));
    let args = &main_rs[at + ".min_inner_size(".len()..];
    let width = args.split(',').next().unwrap_or_default().trim();
    let width: f64 = width
        .parse()
        .unwrap_or_else(|e| panic!("min_inner_size width {width:?}: {e}"));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a window width
    let w = width as u32;
    w
}

#[test]
fn the_studio_stays_side_by_side_at_the_narrowest_window() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let main_rs = fs::read_to_string(root.join("../../apps/desktop/src/main.rs"))
        .unwrap_or_else(|e| panic!("apps/desktop/src/main.rs: {e}"));
    let css = fs::read_to_string(root.join("styles/app.css"))
        .unwrap_or_else(|e| panic!("styles/app.css: {e}"));
    let narrowest = min_window_width(&main_rs);
    assert!(
        narrowest >= 600,
        "min_inner_size width {narrowest} not read"
    );
    let blocks = max_width_blocks(&strip_comments(&css));
    let stacks: Vec<(u32, Vec<String>)> = blocks
        .iter()
        .map(|(n, b)| (*n, stacking_rules(b)))
        .filter(|(_, r)| !r.is_empty())
        .collect();
    assert!(
        stacks.len() >= 2,
        "the scan finds the stacked and the phone layouts: {stacks:?}"
    );
    let wrong: Vec<_> = stacks.iter().filter(|(n, _)| *n >= narrowest).collect();
    assert!(
        wrong.is_empty(),
        "rules that stack the Studio at the desktop's narrowest window ({narrowest} px): {wrong:?}"
    );
}

#[test]
fn a_rule_that_only_narrows_the_columns_is_no_stack() {
    let css = "@media (max-width: 1180px) { .studio { grid-template-columns: minmax(300px, 34%) minmax(0, 1fr); } }\
               @media (max-width: 899px) { .studio { grid-template-columns: 1fr; } .files { display: none; } }";
    let blocks = max_width_blocks(css);
    assert_eq!(blocks.len(), 2);
    assert!(stacking_rules(&blocks[0].1).is_empty());
    assert_eq!(stacking_rules(&blocks[1].1).len(), 2);
    assert_eq!(min_window_width("x.min_inner_size(900.0, 600.0)"), 900);
}
