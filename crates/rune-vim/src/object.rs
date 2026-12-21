//! Text objects (`iw`, `a"`, `i(`, `ap`): the range an operator or Visual mode selects.

use std::ops::Range;

use crate::parse::Object;
use crate::text::*;

pub struct Selected {
    pub range: Range<usize>,
    pub linewise: bool,
}

pub fn select(s: &str, cur: usize, obj: Object, inner: bool, count: usize) -> Option<Selected> {
    let n = count.max(1);
    match obj {
        Object::Word { big } => word(s, cur, big, inner, n),
        Object::Quote(q) => quote(s, cur, q, inner, n),
        Object::Pair(open, close) => pair(s, cur, open, close, inner, n),
        Object::Sentence => sentence(s, cur, inner, n),
        Object::Paragraph => paragraph(s, cur, inner, n),
    }
}

fn class_at(s: &str, p: usize, big: bool) -> u8 {
    char_at(s, p)
        .filter(|&c| c != '\n')
        .map_or(0, |c| class(c, big))
}

/// The run of same-class chars around `p` on its line.
fn run(s: &str, p: usize, big: bool) -> Range<usize> {
    let (ls, le) = (line_start(s, p), line_end(s, p));
    let k = class_at(s, p, big);
    let mut a = p;
    while a > ls && class_at(s, prev_char(s, a), big) == k {
        a = prev_char(s, a);
    }
    let mut b = p;
    while b < le && class_at(s, b, big) == k {
        b = next_char(s, b);
    }
    a..b
}

fn word(s: &str, cur: usize, big: bool, inner: bool, n: usize) -> Option<Selected> {
    let (ls, le) = (line_start(s, cur), line_end(s, cur));
    if ls == le {
        // An empty line: `iw`/`aw` select it (linewise in Vim, a no-op range here).
        return Some(Selected {
            range: cur..cur,
            linewise: false,
        });
    }
    let first = run(s, cur, big);
    let on_blank = class_at(s, cur, big) == 0;
    let mut range = first.clone();
    if inner {
        for _ in 1..n {
            // A count past the line's end fails.
            if range.end >= le {
                return None;
            }
            range.end = run(s, range.end, big).end;
        }
        return Some(Selected {
            range,
            linewise: false,
        });
    }
    // `aw`: a word and the blanks after it, or the blanks before it when none follow; on blanks,
    // the blanks and the word after them.
    for i in 0..n {
        if on_blank {
            if range.end < le {
                range.end = run(s, range.end, big).end;
            }
        } else if range.end < le && class_at(s, range.end, big) == 0 {
            range.end = run(s, range.end, big).end;
        } else if i == 0 {
            // No blanks after: take the ones before, if any.
            if range.start > ls && class_at(s, prev_char(s, range.start), big) == 0 {
                range.start = run(s, prev_char(s, range.start), big).start;
            }
        }
        if i + 1 < n {
            if range.end >= le {
                return None;
            }
            range.end = run(s, range.end, big).end;
            if on_blank {
                continue;
            }
        }
    }
    Some(Selected {
        range,
        linewise: false,
    })
}

fn quote(s: &str, cur: usize, q: char, inner: bool, n: usize) -> Option<Selected> {
    let (ls, le) = (line_start(s, cur), line_end(s, cur));
    // Unescaped quote positions on the line.
    let mut quotes = Vec::new();
    let mut escaped = false;
    for (i, c) in s[ls..le].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
        } else if c == q {
            quotes.push(ls + i);
        }
    }
    let (open, close) = if let Some(k) = quotes.iter().position(|&p| p == cur) {
        // On a quote: it opens when an even number of quotes come before it.
        if k % 2 == 0 {
            (cur, *quotes.get(k + 1)?)
        } else {
            (quotes[k - 1], cur)
        }
    } else {
        let before = quotes.iter().filter(|&&p| p < cur).count();
        if before % 2 == 1 {
            let open = *quotes.iter().rfind(|&&p| p < cur)?;
            let close = *quotes.iter().find(|&&p| p > cur)?;
            (open, close)
        } else {
            // Not inside a string: the first one after the cursor.
            let mut after = quotes.iter().filter(|&&p| p > cur);
            (*after.next()?, *after.next()?)
        }
    };
    let range = if inner && n > 1 {
        // `2i"`: the quotes too, but not the blanks around them.
        open..close + q.len_utf8()
    } else if inner {
        open + q.len_utf8()..close
    } else {
        let mut r = open..close + q.len_utf8();
        let trailing = s[r.end..le].len() - s[r.end..le].trim_start_matches([' ', '\t']).len();
        if trailing > 0 {
            r.end += trailing;
        } else {
            let leading = s[ls..r.start].len() - s[ls..r.start].trim_end_matches([' ', '\t']).len();
            r.start -= leading;
        }
        r
    };
    Some(Selected {
        range,
        linewise: false,
    })
}

/// The innermost unmatched `open` before (or at) `p`, and its match.
fn enclosing(s: &str, p: usize, open: char, close: char) -> Option<(usize, usize)> {
    let mut depth = 0;
    let mut start = None;
    // A cursor on the closing bracket belongs to its pair.
    let from = if char_at(s, p) == Some(close) {
        p
    } else {
        next_char(s, p)
    };
    for (i, c) in s[..from].char_indices().rev() {
        if c == close && i != p {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                start = Some(i);
                break;
            }
            depth -= 1;
        }
    }
    let start = start?;
    let mut depth = 0;
    for (i, c) in s[start..].char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some((start, start + i));
            }
        }
    }
    None
}

fn pair(s: &str, cur: usize, open: char, close: char, inner: bool, n: usize) -> Option<Selected> {
    // Not inside a pair: the next one after the cursor.
    let found = enclosing(s, cur, open, close).or_else(|| {
        let at = cur + s[cur..].find(open)?;
        enclosing(s, at, open, close)
    });
    let (mut a, mut b) = found?;
    for _ in 1..n {
        if a == 0 {
            return None;
        }
        (a, b) = enclosing(s, prev_char(s, a), open, close)?;
    }
    if !inner {
        return Some(Selected {
            range: a..b + close.len_utf8(),
            linewise: false,
        });
    }
    let mut start = a + open.len_utf8();
    let mut end = b;
    // `(` ending its line and `)` first on its own: the lines between, whole.
    let mut linewise = false;
    if char_at(s, start) == Some('\n') {
        let close_ls = line_start(s, b);
        if s[close_ls..b].chars().all(is_blank) && close_ls > start {
            start += 1;
            end = close_ls;
            linewise = start < end;
            if linewise {
                // Drop the last line's `\n` so the range is lines, as linewise ranges are.
                end -= 1;
            }
        }
    }
    Some(Selected {
        range: start..end,
        linewise,
    })
}

fn paragraph(s: &str, cur: usize, inner: bool, n: usize) -> Option<Selected> {
    let last = line_count(s) - 1;
    let blank = |l: usize| line_range(s, l).is_empty();
    let mut first = line_of(s, cur);
    let kind = blank(first);
    while first > 0 && blank(first - 1) == kind {
        first -= 1;
    }
    let mut end = line_of(s, cur);
    let mut kind_end = kind;
    let mut runs = if inner { n } else { 2 * n };
    loop {
        while end < last && blank(end + 1) == kind_end {
            end += 1;
        }
        runs -= 1;
        if runs == 0 {
            break;
        }
        if end == last {
            if inner || runs > 1 {
                return None;
            }
            break;
        }
        end += 1;
        kind_end = blank(end);
    }
    if runs > 0 && !inner {
        // No blank lines after the paragraph: take those before it.
        if runs == 1 && kind {
            // Blank lines with no paragraph after them.
            return None;
        } else if runs == 1 && !kind {
            while first > 0 && blank(first - 1) {
                first -= 1;
            }
        } else if runs > 1 {
            return None;
        }
    }
    let range = line_range(s, first).start..line_range(s, end).end;
    Some(Selected {
        range,
        linewise: true,
    })
}

/// Vim ends a sentence where the next one starts, and an area that would end in column 0 stops at
/// the line before instead: whole lines, when it also began in the indent.
fn sentence(s: &str, cur: usize, inner: bool, n: usize) -> Option<Selected> {
    let mut range = crate::sentence::select(s, cur, inner, n)?;
    if s[range.clone()].ends_with('\n') {
        range.end -= 1;
    }
    let indented = range.start <= first_non_blank(s, line_start(s, range.start));
    let linewise = !range.is_empty() && indented && char_at(s, range.end) == Some('\n');
    Some(Selected { range, linewise })
}
