//! Operators and the commands built on them: what `d`, `c`, `y`, `>`, `g~`, `p`, `J`, `r` and
//! `<C-a>` do to a range.

use std::ops::Range;

use super::*;
use crate::motion::{self, Kind};
use crate::parse::{Motion, Operator, Target};
use crate::text::*;

impl Vim {
    pub(super) fn op_range(
        &mut self,
        op: Operator,
        target: Target,
        count: Option<usize>,
    ) -> Option<(Range<usize>, bool, Option<Motion>)> {
        let n = count.unwrap_or(1).max(1);
        let cur = self.cursor;
        match target {
            Target::Lines => {
                let line = line_of(&self.text, cur);
                let last = line_count(&self.text) - 1;
                // A count past the end is fine, unless there's no line below to take.
                if n > 1 && line == last {
                    return None;
                }
                let end_line = (line + n - 1).min(last);
                // Like `_`: the range runs from the cursor (or, for all but `yy`, the first
                // non-blank of the last line, when that comes first).
                let landing = first_non_blank(&self.text, line_range(&self.text, end_line).start);
                let start = if op == Operator::Yank {
                    cur
                } else {
                    cur.min(landing)
                };
                Some((start..line_range(&self.text, end_line).end, true, None))
            }
            Target::Object { obj, inner } => {
                let sel = crate::object::select(&self.text, cur, obj, inner, n)?;
                Some((sel.range, sel.linewise, None))
            }
            Target::Motion(m) => {
                // `cw` on a word changes to its end, like `ce`, leaving the blanks after it.
                if op == Operator::Change
                    && let Motion::WordFwd { big } = m
                    && char_at(&self.text, cur).is_some_and(|c| !c.is_whitespace())
                {
                    let mut p = cur;
                    motion::end_word(&self.text, &mut p, n, big, true, false);
                    let p = p.min(
                        prev_char(&self.text, line_end(&self.text, p))
                            .max(line_start(&self.text, p)),
                    );
                    let end = if p < line_end(&self.text, p) {
                        next_char(&self.text, p)
                    } else {
                        p
                    };
                    return Some((
                        cur..end.max(next_char(&self.text, cur).min(line_end(&self.text, cur))),
                        false,
                        Some(m),
                    ));
                }
                let l = self.motion(m, count, true)?;
                // Motions that set the column outright (`|`, `$`) do so before the operator.
                if matches!(m, Motion::Column | Motion::LineEnd) {
                    self.apply_want(&l);
                }
                if l.kind == Kind::Linewise || matches!(m, Motion::Up | Motion::Down) {
                    let (mut a, b) = (cur.min(l.pos), cur.max(l.pos));
                    // On the cursor's own line (`y_`), the cursor is where the range starts.
                    if op == Operator::Yank
                        && line_of(&self.text, l.pos) == line_of(&self.text, cur)
                    {
                        a = cur;
                    }
                    // `yk` moves the cursor up with it.
                    return Some((a..b, true, Some(m)));
                }
                let (mut a, mut b) = (cur.min(l.pos), cur.max(l.pos));
                if l.kind == Kind::Inclusive && b < line_end(&self.text, b) {
                    b = next_char(&self.text, b);
                }
                if l.kind == Kind::Exclusive
                    && b > a
                    && line_start(&self.text, b) == b
                    && line_of(&self.text, a) < line_of(&self.text, b)
                {
                    // Exclusive and ending in column 0: back to the previous line's end, or
                    // whole lines when it started in the indent.
                    let ls = line_start(&self.text, a);
                    if a <= first_non_blank(&self.text, ls) {
                        return Some((a..prev_char(&self.text, b), true, Some(m)));
                    }
                    b -= 1;
                }
                if a > b {
                    a = b;
                }
                Some((a..b, false, Some(m)))
            }
        }
    }

    pub(super) fn operator(
        &mut self,
        op: Operator,
        target: Target,
        count: Option<usize>,
        reg: Option<char>,
    ) {
        let Some((range, mut linewise, m)) = self.op_range(op, target, count) else {
            return;
        };
        // Vi's quirk: `d` over a charwise multi-line range that starts in the indent and leaves
        // only blanks after it deletes whole lines.
        if op == Operator::Delete
            && !linewise
            && line_of(&self.text, range.start) != line_of(&self.text, range.end)
        {
            let ls = line_start(&self.text, range.start);
            let le = line_end(&self.text, range.end);
            if self.text[ls..range.start].chars().all(is_blank)
                && self.text[range.end..le].chars().all(is_blank)
            {
                linewise = true;
            }
        }
        if !linewise
            && op == Operator::Delete
            && range.is_empty()
            && line_start(&self.text, range.start) == line_end(&self.text, range.start)
        {
            return;
        }
        let start_cursor = self.cursor;
        self.apply(op, range, linewise, reg, 1, false);
        // A linewise yank downwards keeps the cursor where it was.
        if op == Operator::Yank
            && linewise
            && matches!(m, Some(Motion::Down) | Some(Motion::GotoLine))
        {
            self.cursor = start_cursor;
        }
        if op == Operator::Yank && matches!(target, Target::Lines) {
            self.cursor = start_cursor;
        }
    }

    /// Lines `a..=b` as a byte range that includes one line break, for deleting them.
    pub(super) fn lines_with_break(&self, a: usize, b: usize) -> Range<usize> {
        let ra = line_range(&self.text, a);
        let rb = line_range(&self.text, b);
        if rb.end < self.text.len() {
            ra.start..rb.end + 1
        } else if ra.start > 0 {
            ra.start - 1..rb.end
        } else {
            ra.start..rb.end
        }
    }

    /// Runs `op` over `range` (whole lines when `linewise`). `shifts` is how many times `>`
    /// and `<` indent (Visual mode's count).
    pub(super) fn apply(
        &mut self,
        op: Operator,
        range: Range<usize>,
        linewise: bool,
        reg: Option<char>,
        shifts: usize,
        visual: bool,
    ) {
        let (la, lb) = (
            line_of(&self.text, range.start),
            line_of(&self.text, range.end),
        );
        let lines = line_range(&self.text, la).start..line_range(&self.text, lb).end;
        self.cursor = range.start;
        if op != Operator::Yank
            && let Some(c) = &mut self.change
            && c.cursor.is_none()
        {
            c.cursor = Some(self.cursor);
        }
        match op {
            Operator::Yank => {
                let taken = if linewise { lines } else { range.clone() };
                let text = self.text[taken.clone()].to_owned();
                self.yanks += 1;
                self.yanked = Some(Yank {
                    id: self.yanks,
                    range: taken,
                    linewise,
                });
                self.write_register(reg, text, linewise, true);
                self.cursor = if linewise && visual {
                    line_range(&self.text, la)
                        .start
                        .max(range.start.min(self.cursor))
                } else {
                    range.start
                };
                if linewise && visual {
                    self.cursor = clamp_normal(&self.text, range.start);
                }
                self.clamp();
                self.set_want();
            }
            Operator::Delete => {
                if linewise {
                    let text = self.text[lines].to_owned();
                    self.write_register(reg, text, true, false);
                    let del = self.lines_with_break(la, lb);
                    self.replace(del, "");
                    let line = la.min(line_count(&self.text) - 1);
                    self.cursor = if self.options.startofline {
                        self.first_non_blank_of(line)
                    } else {
                        self.line_landing(line)
                    };
                    if self.options.startofline {
                        self.set_want();
                    }
                } else {
                    let text = self.text[range.clone()].to_owned();
                    self.write_register(reg, text, false, false);
                    self.replace(range.clone(), "");
                    self.cursor = range.start;
                    self.clamp();
                    self.set_want();
                }
            }
            Operator::Change => {
                if linewise {
                    let text = self.text[lines.clone()].to_owned();
                    self.write_register(reg, text, true, false);
                    let indent = if self.options.autoindent {
                        indent_of(&self.text, lines.start).to_owned()
                    } else {
                        String::new()
                    };
                    self.replace(lines.clone(), &indent);
                    self.cursor = lines.start + indent.len();
                    self.mode = Mode::Insert;
                    let mut s = self.session(1, false);
                    s.auto_indent = (!indent.is_empty()).then_some(lines.start);
                    self.insert = Some(s);
                } else {
                    let text = self.text[range.clone()].to_owned();
                    self.write_register(reg, text, false, false);
                    self.replace(range.clone(), "");
                    self.cursor = range.start;
                    self.mode = Mode::Insert;
                    self.insert = Some(self.session(1, false));
                }
            }
            Operator::Indent | Operator::Outdent => {
                for line in la..=lb {
                    self.shift_line(line, op == Operator::Indent, shifts.max(1));
                }
                if self.options.startofline {
                    self.cursor = self.first_non_blank_of(la);
                    self.set_want();
                } else {
                    // Without `startofline` the cursor keeps its column on the first line.
                    self.cursor = self.line_landing(la);
                }
            }
            Operator::ToggleCase | Operator::Lower | Operator::Upper => {
                let r = if linewise { lines } else { range };
                let old = &self.text[r.clone()];
                let new = match op {
                    Operator::Lower => old.to_lowercase(),
                    Operator::Upper => old.to_uppercase(),
                    _ => toggle(old),
                };
                self.replace(r.clone(), &new);
                self.cursor = r.start;
                self.clamp();
                self.set_want();
            }
        }
    }

    pub(super) fn shift_line(&mut self, line: usize, right: bool, times: usize) {
        let r = line_range(&self.text, line);
        if r.is_empty() {
            return;
        }
        let fnb = first_non_blank(&self.text, r.start);
        let ts = self.options.tabstop;
        let width = display_col(&self.text, fnb, ts);
        let sw = self.options.shiftwidth.max(1);
        // Without `shiftround`, the indent moves by whole shiftwidths from where it is.
        let new = if right {
            width + sw * times
        } else {
            width.saturating_sub(sw * times)
        };
        let indent = if self.options.expandtab {
            " ".repeat(new)
        } else {
            "\t".repeat(new / ts) + &" ".repeat(new % ts)
        };
        if fnb == r.end && !right {
            return;
        }
        self.replace(r.start..fnb, &indent);
    }

    pub(super) fn put(&mut self, reg: Option<char>, n: usize, before: bool, after: bool) {
        let Some(r) = self.read_register(reg) else {
            return;
        };
        if r.linewise {
            let block = vec![r.text.as_str(); n].join("\n");
            let (at, ins, first) = if before {
                let at = line_start(&self.text, self.cursor);
                (at, format!("{block}\n"), at)
            } else {
                let at = line_end(&self.text, self.cursor);
                (at, format!("\n{block}"), at + 1)
            };
            self.replace(at..at, &ins);
            self.cursor = clamp_normal(&self.text, first_non_blank(&self.text, first));
            if after {
                // `gp`: the line after the new ones.
                let l = line_of(&self.text, first) + n * (r.text.matches('\n').count() + 1);
                self.cursor = line_range(&self.text, l.min(line_count(&self.text) - 1)).start;
            }
        } else {
            let text = r.text.repeat(n);
            let at = if before
                || line_start(&self.text, self.cursor) == line_end(&self.text, self.cursor)
            {
                self.cursor
            } else {
                next_char(&self.text, self.cursor)
            };
            self.replace(at..at, &text);
            self.cursor = if after {
                at + text.len()
            } else if text.contains('\n') {
                at
            } else {
                prev_char(&self.text, at + text.len()).max(at)
            };
            if !after || self.cursor >= line_end(&self.text, self.cursor) {
                self.clamp();
            }
        }
        self.set_want();
    }

    /// Joins `count` lines after `line` onto it.
    pub(super) fn join(&mut self, line: usize, count: usize, spaces: bool) {
        let mut cursor = self.cursor;
        for _ in 0..count {
            let r = line_range(&self.text, line);
            if r.end >= self.text.len() {
                break;
            }
            let next = line_range(&self.text, line + 1);
            let body_start = if spaces {
                first_non_blank(&self.text, next.start)
            } else {
                next.start
            };
            let body_empty = body_start == next.end;
            let body_paren = self.text[body_start..next.end].starts_with(')');
            let cur_blank_end = self.text[r.clone()].ends_with([' ', '\t']);
            // One space between, unless the next line is empty, starts with `)`, or this one
            // is empty or already ends in a blank.
            let sep = if !spaces || body_empty || body_paren || cur_blank_end || r.is_empty() {
                ""
            } else {
                " "
            };
            // Trailing blanks on the current line stay; Vim removes none of them.
            let join_at = r.end;
            self.replace(join_at..body_start, sep);
            cursor = if sep.is_empty() {
                if body_empty {
                    prev_char(&self.text, join_at).max(line_start(&self.text, join_at))
                } else {
                    join_at
                }
            } else {
                join_at
            };
            if !spaces && !body_empty {
                cursor = join_at;
            }
        }
        self.cursor = clamp_normal(&self.text, cursor);
        self.set_want();
    }

    pub(super) fn replace_chars(&mut self, c: char, n: usize) {
        let end_line = line_end(&self.text, self.cursor);
        let mut end = self.cursor;
        for _ in 0..n {
            if end >= end_line {
                return;
            }
            end = next_char(&self.text, end);
        }
        if c == '\n' {
            self.replace(self.cursor..end, "\n");
            self.cursor += 1;
        } else {
            let s: String = std::iter::repeat_n(c, n).collect();
            self.replace(self.cursor..end, &s);
            self.cursor = prev_char(&self.text, self.cursor + s.len());
        }
        self.set_want();
    }

    pub(super) fn increment(&mut self, by: i64) {
        let (ls, le) = (
            line_start(&self.text, self.cursor),
            line_end(&self.text, self.cursor),
        );
        let line = &self.text[ls..le];
        let col = self.cursor - ls;
        let b = line.as_bytes();
        // The number under or after the cursor.
        let mut i = col;
        while i > 0
            && b[i - 1].is_ascii_hexdigit()
            && !(i < b.len() && !b[i].is_ascii_hexdigit() && !b[i].is_ascii_digit())
        {
            i -= 1;
            if !b[i].is_ascii_digit() && !(i + 1 < b.len() && b[i] == b'x') {
                i += 1;
                break;
            }
        }
        let mut start = (i..b.len()).find(|&k| b[k].is_ascii_digit());
        let Some(mut s0) = start.take() else { return };
        // Hex `0x..`.
        let hex_at = |k: usize| {
            k + 1 < b.len()
                && b[k] == b'0'
                && (b[k + 1] == b'x' || b[k + 1] == b'X')
                && k + 2 < b.len()
                && b[k + 2].is_ascii_hexdigit()
        };
        if s0 >= 1 && hex_at(s0 - 1) {
            s0 -= 1;
        }
        if hex_at(s0) {
            let mut e = s0 + 2;
            while e < b.len() && b[e].is_ascii_hexdigit() {
                e += 1;
            }
            let digits = &line[s0 + 2..e];
            let v = i64::from_str_radix(digits, 16)
                .unwrap_or(0)
                .wrapping_add(by);
            let upper = digits.chars().any(|c| c.is_ascii_uppercase());
            let mut out = if upper {
                format!("{:X}", v)
            } else {
                format!("{:x}", v)
            };
            while out.len() < digits.len() {
                out.insert(0, '0');
            }
            let new = format!("{}{}", &line[s0..s0 + 2], out);
            self.replace(ls + s0..ls + e, &new);
            self.cursor = ls + s0 + new.len() - 1;
            self.set_want();
            return;
        }
        // Walk back to the number's start (and a minus sign).
        while s0 > 0 && b[s0 - 1].is_ascii_digit() {
            s0 -= 1;
        }
        let neg = s0 > 0 && b[s0 - 1] == b'-';
        let mut e = s0;
        while e < b.len() && b[e].is_ascii_digit() {
            e += 1;
        }
        let start = if neg { s0 - 1 } else { s0 };
        let Ok(v) = line[start..e].parse::<i64>() else {
            return;
        };
        let r = v.wrapping_add(by);
        let mut new = r.unsigned_abs().to_string();
        // Leading zeros keep the width (`007` becomes `008`).
        if b[s0] == b'0' && e - s0 > 1 {
            while new.len() < e - s0 {
                new.insert(0, '0');
            }
        }
        if r < 0 {
            new.insert(0, '-');
        }
        self.replace(ls + start..ls + e, &new);
        self.cursor = ls + start + new.len() - 1;
        self.set_want();
    }
}
