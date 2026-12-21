//! Sentences, for `(`, `)`, `is` and `as`: they end at `.`, `!` or `?`, closing quotes and
//! brackets included, before a blank or the line's end, and at an empty line.

use std::ops::Range;

use crate::text::*;

/// Where every sentence starts. An empty line after text counts as one, as in Vim.
pub fn starts(s: &str) -> Vec<usize> {
    let mut out = Vec::new();
    // Whether the next char that isn't blank starts a sentence.
    let mut fresh = true;
    let mut after_text = false;
    let mut line = 0;
    while line <= s.len() {
        let end = line_end(s, line);
        if line == end {
            if after_text || line == 0 {
                out.push(line);
            }
            (fresh, after_text) = (true, false);
        }
        let mut p = line;
        while p < end {
            let c = char_at(s, p).unwrap_or(' ');
            if !is_blank(c) && fresh {
                out.push(p);
                fresh = false;
            }
            after_text |= !is_blank(c);
            p += c.len_utf8();
            if matches!(c, '.' | '!' | '?') {
                let mut q = p;
                while char_at(s, q).is_some_and(|c| ")]\"'".contains(c)) {
                    q += 1;
                }
                if q == end || char_at(s, q).is_some_and(is_blank) {
                    (fresh, p) = (true, q);
                }
            }
        }
        line = end + 1;
    }
    out
}

/// `is` and `as`: the sentence at `cur` (or, on the blanks between two, those blanks), and
/// `count` of them.
pub fn select(s: &str, cur: usize, inner: bool, count: usize) -> Option<Range<usize>> {
    // Sentences and the blanks between them, in order.
    let mut parts: Vec<(Range<usize>, bool)> = Vec::new();
    let starts = starts(s);
    if starts.first() != Some(&0) {
        parts.push((0..starts.first().copied().unwrap_or(s.len()), false));
    }
    for (i, &a) in starts.iter().enumerate() {
        let b = starts.get(i + 1).copied().unwrap_or(s.len());
        let body = a + s[a..b].trim_end_matches([' ', '\t', '\n']).len();
        parts.push((a..body, true));
        if body < b {
            parts.push((body..b, false));
        }
    }
    let i = parts.iter().rposition(|(r, _)| r.start <= cur && !r.is_empty())?;
    let n = count.max(1);
    if inner {
        let last = i + n - 1;
        return (last < parts.len()).then(|| parts[i].0.start..parts[last].0.end);
    }
    // `as`: each sentence with the blanks after it, or the ones before when none follow.
    let last = i + 2 * n - 1;
    // A line break alone isn't blanks to take, when there are some before.
    let gap = |k: usize| parts.get(k).filter(|p| !p.1).map(|p| &s[p.0.clone()]);
    if i > 0 && parts[i].1 && gap(last) == Some("\n") && gap(i - 1).is_some_and(|g| !g.contains('\n')) {
        return Some(parts[i - 1].0.start..parts[last - 1].0.end);
    }
    if last < parts.len() {
        return Some(parts[i].0.start..parts[last].0.end);
    }
    if last > parts.len() {
        return None;
    }
    let first = if i > 0 && parts[i].1 { i - 1 } else { i };
    Some(parts[first].0.start..parts[last - 1].0.end)
}
