//! Where each motion lands, and whether an operator over it is exclusive, inclusive or linewise.

use crate::parse::Motion;
use crate::search;
use crate::text::*;
use crate::view::ViewRow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Exclusive,
    Inclusive,
    Linewise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landing {
    pub pos: usize,
    pub kind: Kind,
    /// The display column `j`/`k` aim for afterwards; `None` keeps the current one, and
    /// `usize::MAX` means the end of the line (after `$`).
    pub want: Option<usize>,
}

/// What a motion needs besides the text and the cursor.
pub struct Ctx<'a> {
    pub want: usize,
    pub tabstop: usize,
    /// The last `f`/`F`/`t`/`T` (char, forward, till), for `;` and `,`.
    pub last_find: Option<(char, bool, bool)>,
    /// Whether an operator waits on this motion (it may then reach the line end).
    pub for_op: bool,
    /// Whether the caller is Visual mode (the cursor may then sit on the line end... not in
    /// Vim's default `selection=inclusive`, so this only matters for `$`).
    pub visual: bool,
    /// The last search, and whether it ignores case.
    pub search: Option<&'a crate::search::Search>,
    pub fold: bool,
    /// Where the mark named by a [`Motion::Mark`] is.
    pub mark: Option<usize>,
    /// The view's answer, for the motions over rows on screen; without one they go by lines.
    pub row: Option<&'a ViewRow>,
}

/// Where `want` lands on the row `r`, keeping the distance from the row's start, and the column
/// to aim for from there.
pub fn on_row(s: &str, cur: usize, r: &ViewRow, cx: &Ctx) -> (usize, usize) {
    let col = |p| display_col(s, p, cx.tabstop);
    let base = col(r.row.start);
    let want = if cx.want == usize::MAX {
        usize::MAX
    } else {
        let from = col(r.from);
        // The column aimed for is on another row of the line after a plain `j`.
        base + cx.want.checked_sub(from).unwrap_or_else(|| col(cur).saturating_sub(from))
    };
    let mut pos = pos_at_col(s, line_start(s, r.row.start), want, cx.tabstop, cx.visual).max(r.row.start);
    if pos >= r.row.end && r.row.end < line_end(s, r.row.start) {
        pos = prev_char(s, r.row.end);
    }
    (pos, want)
}

pub fn motion(s: &str, cur: usize, m: Motion, count: Option<usize>, cx: &Ctx) -> Option<Landing> {
    let n = count.unwrap_or(1).max(1);
    let col = |pos: usize| display_col(s, pos, cx.tabstop);
    let ex = |pos: usize| {
        Some(Landing {
            pos,
            kind: Kind::Exclusive,
            want: Some(col(pos)),
        })
    };
    let incl = |pos: usize| {
        Some(Landing {
            pos,
            kind: Kind::Inclusive,
            want: Some(col(pos)),
        })
    };
    let line_to = |line: usize, pos_in: &dyn Fn(usize) -> usize| {
        let start = line_range(s, line).start;
        Some(Landing {
            pos: pos_in(start),
            kind: Kind::Linewise,
            want: None,
        })
    };
    use Motion::*;
    match m {
        Left => {
            let start = line_start(s, cur);
            if cur == start {
                return None;
            }
            let mut p = cur;
            for _ in 0..n {
                if p == start {
                    break;
                }
                p = prev_char(s, p);
            }
            ex(p)
        }
        Right => {
            let end = line_end(s, cur);
            let limit = if cx.for_op { end } else { last_char(s, cur) };
            if cur >= limit {
                return None;
            }
            let mut p = cur;
            for _ in 0..n {
                if p >= limit {
                    break;
                }
                p = next_char(s, p);
            }
            ex(p)
        }
        BackWrap | SpaceWrap => {
            let mut p = cur;
            for _ in 0..n {
                let q = if m == BackWrap {
                    back_wrap(s, p, cx.for_op)
                } else {
                    space_wrap(s, p, cx.for_op)
                };
                match q {
                    Some(q) => p = q,
                    None if p == cur => return None,
                    None => break,
                }
            }
            ex(p)
        }
        Up | Down => {
            let line = line_of(s, cur);
            let last = line_count(s) - 1;
            let target = if m == Up {
                if line == 0 {
                    return None;
                }
                line.saturating_sub(n)
            } else {
                if line == last {
                    return None;
                }
                (line + n).min(last)
            };
            let start = line_range(s, target).start;
            // Visual mode may sit on the line end.
            let pos = if cx.want == usize::MAX {
                if cx.visual {
                    line_end(s, start)
                } else {
                    last_char(s, start)
                }
            } else {
                pos_at_col(s, start, cx.want, cx.tabstop, cx.visual)
            };
            Some(Landing {
                pos,
                kind: Kind::Linewise,
                want: None,
            })
        }
        WordFwd { big } => {
            let mut p = cur;
            fwd_word(s, &mut p, n, big, cx.for_op);
            if !cx.for_op {
                p = clamp_normal(s, p);
            }
            if p == cur {
                return None;
            }
            ex(p)
        }
        WordBack { big } => {
            let mut p = cur;
            if !bck_word(s, &mut p, n, big, false) && p == cur {
                return None;
            }
            ex(clamp_normal(s, p))
        }
        WordEnd { big } => {
            let mut p = cur;
            let ok = end_word(s, &mut p, n, big, false, false);
            let p = clamp_normal(s, p);
            // At the buffer's end `e` fails, but an operator still takes the cursor's char.
            if !ok && p == cur && !cx.for_op {
                return None;
            }
            incl(p)
        }
        WordEndBack { big } => {
            let mut p = cur;
            if !bckend_word(s, &mut p, n, big) && p == cur {
                return None;
            }
            incl(clamp_normal(s, p))
        }
        LineStart => ex(line_start(s, cur)),
        FirstNonBlank => {
            let p = first_non_blank(s, line_start(s, cur));
            ex(if cx.for_op { p } else { clamp_normal(s, p) })
        }
        LineEnd => {
            let line = line_of(s, cur);
            let last = line_count(s) - 1;
            if n > 1 && line == last {
                return None;
            }
            let target = (line + n - 1).min(last);
            let r = line_range(s, target);
            let pos = if cx.for_op || r.is_empty() {
                r.end
            } else {
                last_char(s, r.start)
            };
            // `d$` on an empty line deletes nothing, but stays charwise.
            let pos = if cx.for_op && !r.is_empty() {
                prev_char(s, r.end)
            } else {
                pos
            };
            Some(Landing {
                pos,
                kind: Kind::Inclusive,
                want: Some(usize::MAX),
            })
        }
        LastNonBlank => {
            let last = line_count(s) - 1;
            if n > 1 && line_of(s, cur) == last {
                return None;
            }
            let line = (line_of(s, cur) + n - 1).min(last);
            let r = line_range(s, line);
            let t = s[r.clone()].trim_end_matches([' ', '\t']);
            let pos = if t.is_empty() {
                r.start
            } else {
                prev_char(s, r.start + t.len())
            };
            incl(pos)
        }
        Column => {
            let start = line_start(s, cur);
            let p = pos_at_col(s, start, n - 1, cx.tabstop, false);
            Some(Landing {
                pos: p,
                kind: Kind::Exclusive,
                want: Some(n - 1),
            })
        }
        GotoLine | FirstLine => {
            let last = line_count(s) - 1;
            let line = match count {
                Some(c) => c.max(1) - 1,
                None if m == GotoLine => last,
                None => 0,
            }
            .min(last);
            line_to(line, &|st| clamp_normal(s, first_non_blank(s, st)))
        }
        NextLineStart | CurrentLine => {
            let steps = if m == CurrentLine { n - 1 } else { n };
            let line = line_of(s, cur);
            let last = line_count(s) - 1;
            // Like `j`: a count past the end stops at the last line, unless already there.
            if steps > 0 && line == last {
                return None;
            }
            line_to((line + steps).min(last), &|st| {
                clamp_normal(s, first_non_blank(s, st))
            })
        }
        PrevLineStart => {
            let line = line_of(s, cur);
            if line == 0 {
                return None;
            }
            line_to(line.saturating_sub(n), &|st| {
                clamp_normal(s, first_non_blank(s, st))
            })
        }
        Find { c, fwd, till } => find(s, cur, c, fwd, till, n, false),
        RepeatFind { reverse } => {
            let (c, fwd, till) = cx.last_find?;
            find(s, cur, c, fwd != reverse, till, n, true)
        }
        ParaFwd | ParaBack => {
            let mut line = line_of(s, cur);
            let last = line_count(s) - 1;
            let blank = |l: usize| line_range(s, l).is_empty();
            for i in 0..n {
                let more = i + 1 < n;
                if m == ParaFwd {
                    if line == last {
                        if more {
                            return None;
                        }
                        break;
                    }
                    while line < last && blank(line) {
                        line += 1;
                    }
                    while line < last && !blank(line) {
                        line += 1;
                    }
                    if line == last && more && !blank(line) {
                        return None;
                    }
                } else {
                    if line == 0 {
                        if more {
                            return None;
                        }
                        break;
                    }
                    while line > 0 && blank(line) {
                        line -= 1;
                    }
                    while line > 0 && !blank(line) {
                        line -= 1;
                    }
                    if line == 0 && more && !blank(line) {
                        return None;
                    }
                }
            }
            let r = line_range(s, line);
            // Past the last paragraph, `}` lands on the last char of the buffer.
            let pos = if m == ParaFwd && line == last && !blank(line) {
                if cx.for_op {
                    s.len()
                } else {
                    last_char(s, r.start)
                }
            } else {
                r.start
            };
            // An operator up to the very end is inclusive of the last char.
            if cx.for_op && m == ParaFwd && pos == s.len() && line == last && !blank(line) {
                return Some(Landing {
                    pos,
                    kind: Kind::Exclusive,
                    want: Some(col(pos)),
                });
            }
            ex(pos)
        }
        SentenceFwd | SentenceBack => {
            let starts = crate::sentence::starts(s);
            let mut p = cur;
            for _ in 0..n {
                p = if m == SentenceFwd {
                    starts.iter().find(|&&q| q > p).copied().or_else(|| {
                        // Past the last sentence is the end of the text.
                        let end = if cx.for_op { s.len() } else { last_char(s, s.len()) };
                        (p < end).then_some(end)
                    })
                } else {
                    starts.iter().rev().find(|&&q| q < p).copied().or((p > 0).then_some(0))
                }?;
            }
            ex(p)
        }
        Search { fwd } => ex(search::find(s, cur, cx.search?, fwd, n, cx.fold)?),
        SearchNext { reverse } => {
            let q = cx.search?;
            ex(search::find(s, cur, q, q.fwd != reverse, n, cx.fold)?)
        }
        SearchWord { fwd, .. } => {
            let (at, _) = search::word_at(s, cur)?;
            ex(search::find(s, at, cx.search?, fwd, n, cx.fold)?)
        }
        Mark { line: false, .. } => {
            let p = cx.mark?;
            ex(if cx.for_op { p } else { clamp_normal(s, p) })
        }
        Mark { line: true, .. } => line_to(line_of(s, cx.mark?), &|st| {
            clamp_normal(s, first_non_blank(s, st))
        }),
        ViewLine(_) => {
            let (pos, _) = on_row(s, cur, cx.row?, cx);
            Some(Landing { pos, kind: Kind::Linewise, want: None })
        }
        RowDown | RowUp => {
            let Some(r) = cx.row else {
                let l = motion(s, cur, if m == RowDown { Down } else { Up }, count, cx)?;
                return Some(Landing { kind: Kind::Exclusive, ..l });
            };
            if r.row.start == r.from {
                return None;
            }
            let (pos, want) = on_row(s, cur, r, cx);
            Some(Landing { pos, kind: Kind::Exclusive, want: Some(want) })
        }
        RowStart => ex(cx.row.map_or(line_start(s, cur), |r| r.row.start)),
        RowEnd => match cx.row {
            Some(r) if r.row.end < line_end(s, cur) => incl(prev_char(s, r.row.end)),
            _ => motion(s, cur, LineEnd, count, cx),
        },
        MatchPair => {
            if count.is_some() {
                // `N%` goes to N percent of the file: whole lines.
                let lines = line_count(s);
                let line = ((n * lines).div_ceil(100)).clamp(1, lines) - 1;
                return line_to(line, &|st| clamp_normal(s, first_non_blank(s, st)));
            }
            incl(match_pair(s, cur)?)
        }
    }
}

fn back_wrap(s: &str, p: usize, for_op: bool) -> Option<usize> {
    if p == 0 {
        return None;
    }
    let q = prev_char(s, p);
    // Onto the previous line's last char (or the empty line); for an operator, just past it,
    // so the line break goes but the char stays.
    if char_at(s, q) == Some('\n') && !for_op {
        Some(last_char(s, q))
    } else {
        Some(q)
    }
}

fn space_wrap(s: &str, p: usize, for_op: bool) -> Option<usize> {
    let end = line_end(s, p);
    let q = next_char(s, p);
    if q < end || (for_op && q == end && p < end) {
        return Some(q);
    }
    if end >= s.len() {
        return None;
    }
    Some(end + 1)
}

/// The start of the next word, an empty line counting as one, or the buffer end.
/// Vim's cursor stepping, where a line's end (its `\n`, or the buffer end) is a position too.
/// `inc` returns 0 within a line, 2 onto the line end, 1 onto the next line, -1 at the end.
fn inc(s: &str, p: &mut usize) -> i8 {
    let end = line_end(s, *p);
    if *p < end {
        *p = next_char(s, *p);
        return if *p == end { 2 } else { 0 };
    }
    if end < s.len() {
        *p = end + 1;
        return 1;
    }
    -1
}

/// `dec` returns 0 within a line, 1 onto the previous line's end, -1 at the start.
fn dec(s: &str, p: &mut usize) -> i8 {
    if *p > line_start(s, *p) {
        *p = prev_char(s, *p);
        return 0;
    }
    if *p > 0 {
        *p -= 1;
        return 1;
    }
    -1
}

fn cls(s: &str, p: usize, big: bool) -> u8 {
    match char_at(s, p) {
        None | Some('\n') => 0,
        Some(c) => class(c, big).min(if big { 1 } else { 2 }),
    }
}

fn empty_line_at(s: &str, p: usize) -> bool {
    line_start(s, p) == p && line_end(s, p) == p
}

/// `w`: Ok when it moved (or reached the end), Err when it started on the buffer's last char.
/// With `eol` (an operator waits), the last word stops at its line's end.
pub(crate) fn fwd_word(s: &str, p: &mut usize, count: usize, big: bool, eol: bool) -> bool {
    for left in (0..count).rev() {
        let last = left == 0;
        let sclass = cls(s, *p, big);
        let last_line = line_end(s, *p) == s.len();
        let i = inc(s, p);
        if i == -1 || (i >= 1 && last_line) {
            return false;
        }
        if i >= 1 && eol && last {
            return true;
        }
        if sclass != 0 {
            while cls(s, *p, big) == sclass {
                let i = inc(s, p);
                if i == -1 || (i >= 1 && eol && last) {
                    return true;
                }
            }
        }
        while cls(s, *p, big) == 0 {
            if empty_line_at(s, *p) {
                break;
            }
            let i = inc(s, p);
            if i == -1 || (i >= 1 && eol && last) {
                return true;
            }
        }
    }
    true
}

fn skip_chars(s: &str, p: &mut usize, cclass: u8, big: bool, fwd: bool) -> bool {
    while cls(s, *p, big) == cclass {
        if (if fwd { inc(s, p) } else { dec(s, p) }) == -1 {
            return true;
        }
    }
    false
}

/// `b`, and with `stop` the `iw`-style "stay at a word start" variant.
pub(crate) fn bck_word(s: &str, p: &mut usize, count: usize, big: bool, mut stop: bool) -> bool {
    for _ in 0..count {
        let sclass = cls(s, *p, big);
        if dec(s, p) == -1 {
            return false;
        }
        let mut finished = false;
        if !stop || sclass == cls(s, *p, big) || sclass == 0 {
            while cls(s, *p, big) == 0 {
                if empty_line_at(s, *p) {
                    finished = true;
                    break;
                }
                if dec(s, p) == -1 {
                    return true;
                }
            }
            if !finished && skip_chars(s, p, cls(s, *p, big), big, false) {
                return true;
            }
        }
        if !finished {
            inc(s, p);
        }
        stop = false;
    }
    true
}

/// `e`; with `stop`, a cursor already at a word's end stays (`cw`); with `empty`, an empty line
/// is a word end.
pub(crate) fn end_word(
    s: &str,
    p: &mut usize,
    count: usize,
    big: bool,
    mut stop: bool,
    empty: bool,
) -> bool {
    for _ in 0..count {
        let sclass = cls(s, *p, big);
        if inc(s, p) == -1 {
            return false;
        }
        let mut finished = false;
        if cls(s, *p, big) == sclass && sclass != 0 {
            if skip_chars(s, p, sclass, big, true) {
                return false;
            }
        } else if !stop || sclass == 0 {
            while cls(s, *p, big) == 0 {
                if empty_line_at(s, *p) && empty {
                    finished = true;
                    break;
                }
                if inc(s, p) == -1 {
                    return false;
                }
            }
            if !finished && skip_chars(s, p, cls(s, *p, big), big, true) {
                return false;
            }
        }
        if !finished {
            dec(s, p);
        }
        stop = false;
    }
    true
}

/// `ge`
fn bckend_word(s: &str, p: &mut usize, count: usize, big: bool) -> bool {
    for _ in 0..count {
        let sclass = cls(s, *p, big);
        if dec(s, p) == -1 {
            return false;
        }
        if sclass != 0 {
            while cls(s, *p, big) == sclass {
                if dec(s, p) == -1 {
                    return true;
                }
            }
        }
        while cls(s, *p, big) == 0 {
            if empty_line_at(s, *p) {
                break;
            }
            if dec(s, p) == -1 {
                return true;
            }
        }
    }
    true
}

fn find(
    s: &str,
    cur: usize,
    c: char,
    fwd: bool,
    till: bool,
    n: usize,
    repeat: bool,
) -> Option<Landing> {
    let (start, end) = (line_start(s, cur), line_end(s, cur));
    let mut p = cur;
    for i in 0..n {
        if fwd && p >= end {
            return None;
        }
        let from = if fwd { next_char(s, p) } else { p };
        // `;` after `t` skips the char right next to the cursor.
        let from = if repeat && till && i == 0 && fwd && char_at(s, from) == Some(c) && from < end {
            next_char(s, from)
        } else if repeat
            && till
            && i == 0
            && !fwd
            && from > start
            && char_at(s, prev_char(s, from)) == Some(c)
        {
            prev_char(s, from)
        } else {
            from
        };
        let found = if fwd {
            s[from..end].find(c).map(|k| from + k)
        } else {
            s[start..from].rfind(c).map(|k| start + k)
        }?;
        p = found;
        // `t` with a count steps past each match.
        if till && i + 1 < n {
            continue;
        }
    }
    let pos = if till {
        if fwd {
            prev_char(s, p)
        } else {
            next_char(s, p)
        }
    } else {
        p
    };
    if pos == cur && till {
        return None;
    }
    Some(Landing {
        pos,
        kind: if fwd {
            Kind::Inclusive
        } else {
            Kind::Exclusive
        },
        want: Some(display_col(s, pos, 8)),
    })
}

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// `%`: the first bracket at or after the cursor on its line, and the one that matches it.
fn match_pair(s: &str, cur: usize) -> Option<usize> {
    let end = line_end(s, cur);
    let (at, c) = s[cur..end]
        .char_indices()
        .find(|(_, c)| PAIRS.iter().any(|(o, cl)| c == o || c == cl))?;
    let at = cur + at;
    let (open, close, fwd) = PAIRS.iter().find_map(|&(o, cl)| {
        if c == o {
            Some((o, cl, true))
        } else if c == cl {
            Some((o, cl, false))
        } else {
            None
        }
    })?;
    let mut depth = 0i32;
    if fwd {
        for (i, ch) in s[at..].char_indices() {
            if ch == open {
                depth += 1;
            } else if ch == close {
                depth -= 1;
                if depth == 0 {
                    return Some(at + i);
                }
            }
        }
    } else {
        for (i, ch) in s[..=at].char_indices().rev() {
            if ch == close {
                depth += 1;
            } else if ch == open {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}
