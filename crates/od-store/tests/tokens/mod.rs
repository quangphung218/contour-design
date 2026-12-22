//! Reading Rust sources token by token, for the tests that scan them.

use proc_macro2::{Delimiter, TokenStream, TokenTree};

pub fn is_punct(t: Option<&TokenTree>, c: char) -> bool {
    matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

pub fn is_ident(t: Option<&TokenTree>, name: &str) -> bool {
    matches!(t, Some(TokenTree::Ident(i)) if i == name)
}

/// The tokens of `t`, when it is a group in `delimiter`.
pub fn group(t: Option<&TokenTree>, delimiter: Delimiter) -> Option<TokenStream> {
    match t {
        Some(TokenTree::Group(g)) if g.delimiter() == delimiter => Some(g.stream()),
        _ => None,
    }
}

/// Where the attribute at `at` ends, and whether it is `#[cfg(test)]`.
fn attribute(tokens: &[TokenTree], at: usize) -> Option<(usize, bool)> {
    if !is_punct(tokens.get(at), '#') {
        return None;
    }
    let open = at + 1 + usize::from(is_punct(tokens.get(at + 1), '!'));
    let inner: Vec<TokenTree> = group(tokens.get(open), Delimiter::Bracket)?
        .into_iter()
        .collect();
    let test = is_ident(inner.first(), "cfg")
        && group(inner.get(1), Delimiter::Parenthesis).is_some_and(|g| g.to_string() == "test");
    Some((open + 1, test))
}

/// Past the attributes at `at` (a doc comment is one too), and past the item
/// below them when it is one of `#[cfg(test)]`. `None`: no attribute there.
pub fn past_attributes(tokens: &[TokenTree], at: usize) -> Option<usize> {
    let (mut end, mut test) = attribute(tokens, at)?;
    while let Some((e, t)) = attribute(tokens, end) {
        (end, test) = (e, test || t);
    }
    if test {
        // Up to the item's end. One that ends later (`if … {} else {}`) has
        // its rest read as code: more is found, never less.
        while end < tokens.len()
            && !is_punct(tokens.get(end), ';')
            && !is_punct(tokens.get(end), ',')
            && group(tokens.get(end), Delimiter::Brace).is_none()
        {
            end += 1;
        }
        end += 1;
    }
    Some(end)
}
