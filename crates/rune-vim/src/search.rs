//! `/`, `?`, `n`, `N`, `*` and `#`: plain-text search (no patterns), wrapping at the ends.

use crate::text::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Search {
    pub text: String,
    /// Only whole words (`*`, `#`).
    pub whole: bool,
    /// The way `n` goes.
    pub fwd: bool,
}

/// The end of `text` at `at`, if it matches there.
fn matches_at(s: &str, at: usize, text: &str, fold: bool) -> Option<usize> {
    if !fold {
        return s[at..].starts_with(text).then_some(at + text.len());
    }
    let mut p = at;
    for want in text.chars() {
        let c = char_at(s, p)?;
        if c != want && !c.to_lowercase().eq(want.to_lowercase()) {
            return None;
        }
        p += c.len_utf8();
    }
    Some(p)
}

/// Where the `n`th match from `cur` starts, wrapping around the buffer.
pub fn find(s: &str, cur: usize, q: &Search, fwd: bool, n: usize, fold: bool) -> Option<usize> {
    if q.text.is_empty() {
        return None;
    }
    let keyword = |c: Option<char>| c.is_some_and(|c| class(c, false) == 2);
    // A word's edge only counts where the text searched for has a word char.
    let (head, tail) = (keyword(q.text.chars().next()), keyword(q.text.chars().next_back()));
    let hits: Vec<usize> = s
        .char_indices()
        .map(|(i, _)| i)
        .filter(|&i| {
            matches_at(s, i, &q.text, fold).is_some_and(|end| {
                !q.whole
                    || !(head && keyword(s[..i].chars().next_back())
                        || tail && keyword(char_at(s, end)))
            })
        })
        .collect();
    if hits.is_empty() {
        return None;
    }
    let len = hits.len();
    // The first hit past the cursor going forward, or the first at or after it going back.
    let i = if fwd {
        hits.partition_point(|&h| h <= cur) + (n - 1) % len
    } else {
        hits.partition_point(|&h| h < cur) + len - 1 - (n - 1) % len
    };
    Some(hits[i % len])
}

/// The word `*` looks for: under the cursor or next on its line, else a run of punctuation. Its
/// start, and the word.
pub fn word_at(s: &str, cur: usize) -> Option<(usize, String)> {
    let end = line_end(s, cur);
    let find_class = |k: u8| {
        let mut p = cur;
        while p < end && class(char_at(s, p)?, false) != k {
            p = next_char(s, p);
        }
        (p < end).then_some(p)
    };
    let (at, k) = find_class(2)
        .map(|p| (p, 2))
        .or_else(|| find_class(1).map(|p| (p, 1)))?;
    let is = |c: char| c != '\n' && class(c, false) == k;
    let start = s[..at].char_indices().rev().take_while(|&(_, c)| is(c)).last().map_or(at, |(i, _)| i);
    let word: String = s[at..].chars().take_while(|&c| is(c)).collect();
    Some((start, format!("{}{word}", &s[start..at])))
}
