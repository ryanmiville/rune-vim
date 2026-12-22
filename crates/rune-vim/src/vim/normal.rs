//! Normal-mode commands, undo and `.`.

use super::*;
use crate::keys::Key;
use crate::motion;
use crate::parse::{self, Action, Command, Motion, Operator, Target};
use crate::text::*;

impl Vim {
    // ---- Normal mode ----

    pub(super) fn is_change(action: &Action) -> bool {
        use Action::*;
        match action {
            Op { op, .. } => *op != Operator::Yank,
            Insert(_)
            | Replace
            | DeleteChar { .. }
            | Substitute
            | SubstituteLine
            | DeleteToEnd
            | ChangeToEnd
            | Put { .. }
            | Join { .. }
            | ReplaceChar(_)
            | ToggleCaseChar
            | Increment { .. }
            | VisualAgain { .. } => true,
            _ => false,
        }
    }

    pub(super) fn run(&mut self, cmd: Command) {
        if Self::is_change(&cmd.action) && !self.replaying {
            self.recording = Some(Repeat {
                cmd,
                typed: Vec::new(),
            });
        }
        let tracked = !matches!(cmd.action, Action::Undo | Action::Redo | Action::Repeat);
        if tracked {
            self.begin_change();
        }
        self.exec(cmd);
        if !self.mode.is_typing() && tracked {
            self.end_change();
            if let Some(r) = self.recording.take() {
                self.last_change = Some(r);
            }
        }
    }

    pub(super) fn exec(&mut self, cmd: Command) {
        let n = cmd.count1();
        let reg = cmd.register;
        use Action::*;
        match cmd.action {
            Cancel => {}
            Scroll(s) => self.scroll(s, cmd.count),
            SetMark(c) => self.set_mark(c),
            Move(m) => {
                if let Some(l) = self.motion(m, cmd.count, false) {
                    self.leave_jump(m);
                    self.cursor = l.pos;
                    self.apply_want(&l);
                }
            }
            Op { op, target } => self.operator(op, target, cmd.count, reg),
            Insert(kind) => self.start_insert(kind, n),
            Replace => {
                self.mode = Mode::Replace;
                self.insert = Some(self.session(n, false));
            }
            DeleteChar { fwd } => {
                let m = if fwd { Motion::Right } else { Motion::Left };
                // `x` on an empty line does nothing.
                if fwd && line_start(&self.text, self.cursor) == line_end(&self.text, self.cursor) {
                    return;
                }
                self.operator(Operator::Delete, Target::Motion(m), cmd.count, reg);
            }
            Substitute => {
                if line_start(&self.text, self.cursor) == line_end(&self.text, self.cursor) {
                    self.start_insert(parse::Insert::Before, 1);
                } else {
                    self.operator(
                        Operator::Change,
                        Target::Motion(Motion::Right),
                        cmd.count,
                        reg,
                    );
                }
            }
            SubstituteLine => self.operator(Operator::Change, Target::Lines, cmd.count, reg),
            DeleteToEnd => self.operator(
                Operator::Delete,
                Target::Motion(Motion::LineEnd),
                cmd.count,
                reg,
            ),
            ChangeToEnd => self.operator(
                Operator::Change,
                Target::Motion(Motion::LineEnd),
                cmd.count,
                reg,
            ),
            YankToEnd => self.operator(
                Operator::Yank,
                Target::Motion(Motion::LineEnd),
                cmd.count,
                reg,
            ),
            Put { before, after } => self.put(reg, n, before, after),
            Join { spaces } => {
                let line = line_of(&self.text, self.cursor);
                let lines = n.max(2) - 1;
                if line + 1 >= line_count(&self.text) {
                    // `3J` on the last line joins nothing but still goes to column 0.
                    if n > 2 {
                        self.cursor = line_start(&self.text, self.cursor);
                        self.set_want();
                    }
                    return;
                }
                self.join(line, lines, spaces);
            }
            ReplaceChar(c) => self.replace_chars(c, n),
            ToggleCaseChar => {
                let end_line = line_end(&self.text, self.cursor);
                if self.cursor == end_line {
                    return;
                }
                let mut end = self.cursor;
                for _ in 0..n {
                    if end < end_line {
                        end = next_char(&self.text, end);
                    }
                }
                let new = toggle(&self.text[self.cursor..end]);
                self.replace(self.cursor..end, &new);
                self.cursor = clamp_normal(&self.text, self.cursor + new.len());
                self.set_want();
            }
            Undo => {
                for _ in 0..n {
                    self.undo_step(true);
                }
            }
            Redo => {
                for _ in 0..n {
                    self.undo_step(false);
                }
            }
            Repeat => self.repeat(cmd.count),
            Visual { line } => {
                self.anchor = self.cursor;
                self.mode = if line { Mode::VisualLine } else { Mode::Visual };
            }
            Reselect => {
                if let Some((a, c, mode)) = self.last_visual {
                    let len = self.text.len();
                    self.anchor = clamp_normal(&self.text, a.min(len));
                    self.cursor = c.min(len);
                    self.mode = mode;
                }
            }
            Increment { by } => self.increment(by * n as i64),
            VisualAgain {
                action,
                line,
                lines,
                cols,
            } => {
                // Select an area the size of the last one, from the cursor, and act on it.
                self.anchor = self.cursor;
                let first = line_of(&self.text, self.cursor);
                let last = (first + lines - 1).min(line_count(&self.text) - 1);
                if line {
                    self.mode = Mode::VisualLine;
                    self.cursor = line_range(&self.text, last).start;
                } else {
                    self.mode = Mode::Visual;
                    if lines == 1 {
                        let end = line_end(&self.text, self.cursor);
                        let mut p = self.cursor;
                        for _ in 1..cols {
                            if next_char(&self.text, p) >= end {
                                break;
                            }
                            p = next_char(&self.text, p);
                        }
                        self.cursor = p;
                    } else {
                        let r = line_range(&self.text, last);
                        self.cursor = (r.start + cols).min(r.end);
                        while !self.text.is_char_boundary(self.cursor) {
                            self.cursor -= 1;
                        }
                    }
                }
                self.visual(reg, cmd.count, action);
            }
        }
    }

    pub(super) fn apply_want(&mut self, l: &Landing) {
        if let Some(w) = l.want {
            self.want = w;
        }
    }

    pub(super) fn motion(
        &mut self,
        m: Motion,
        count: Option<usize>,
        for_op: bool,
    ) -> Option<Landing> {
        if let Motion::Find { c, fwd, till } = m {
            self.last_find = Some((c, fwd, till));
        }
        if let Motion::SearchWord { fwd, part } = m {
            self.search_word(fwd, part);
        }
        let mut l = motion::motion(&self.text, self.cursor, m, count, &self.ctx(for_op, m))?;
        // `gg`, `G`, `<CR>`-style motions and the `startofline` rule.
        let percent = m == Motion::MatchPair && count.is_some();
        if (matches!(m, Motion::GotoLine | Motion::FirstLine) || percent)
            && !self.options.startofline
        {
            l.pos = self.line_landing(line_of(&self.text, l.pos));
        }
        // `+`, `-`, `_` (and `gg`, `G` with `startofline`) set the column they land on.
        let sets_col = matches!(
            m,
            Motion::NextLineStart
                | Motion::PrevLineStart
                | Motion::CurrentLine
                | Motion::Mark { line: true, .. }
        ) || (self.options.startofline
            && matches!(m, Motion::GotoLine | Motion::FirstLine));
        if sets_col {
            l.want = Some(display_col(&self.text, l.pos, self.options.tabstop));
        }
        if self.mode.is_visual() && (m == Motion::LineEnd || m == Motion::RowEnd && l.want == Some(usize::MAX)) {
            // In Visual mode `$` sits on the line end, so the selection takes the line break.
            l.pos = line_end(&self.text, l.pos);
        }
        Some(l)
    }

    pub(super) fn start_insert(&mut self, kind: parse::Insert, count: usize) {
        use parse::Insert::*;
        let s = &self.text;
        let mut auto = None;
        match kind {
            Before => {}
            After => {
                if self.cursor < line_end(s, self.cursor) {
                    self.cursor = next_char(s, self.cursor);
                }
            }
            LineStart => self.cursor = first_non_blank(s, line_start(s, self.cursor)),
            Last => self.cursor = self.mark('^').unwrap_or(self.cursor),
            Column0 => self.cursor = line_start(s, self.cursor),
            LineEnd => self.cursor = line_end(s, self.cursor),
            Below | Above => {
                let indent = if self.options.autoindent {
                    indent_of(s, self.cursor).to_owned()
                } else {
                    String::new()
                };
                let at = if kind == Below {
                    line_end(s, self.cursor)
                } else {
                    line_start(s, self.cursor)
                };
                let ins = if kind == Below {
                    format!("\n{indent}")
                } else {
                    format!("{indent}\n")
                };
                self.replace(at..at, &ins);
                self.cursor = if kind == Below {
                    at + ins.len()
                } else {
                    at + indent.len()
                };
                if !indent.is_empty() {
                    auto = Some(line_start(&self.text, self.cursor));
                }
            }
        }
        self.mode = Mode::Insert;
        let mut sess = self.session(count, matches!(kind, Below | Above));
        sess.auto_indent = auto;
        self.insert = Some(sess);
    }

    pub(super) fn session(&self, count: usize, lines: bool) -> InsertSession {
        InsertSession {
            count,
            lines,
            start: self.cursor,
            typed: Vec::new(),
            auto_indent: None,
            replaced: Vec::new(),
        }
    }

    /// The range and kind an operator acts on, before Vim's exclusive-motion adjustments.
    pub(super) fn undo_step(&mut self, undo: bool) {
        let Some(step) = (if undo {
            self.undo.pop()
        } else {
            self.redo.pop()
        }) else {
            return;
        };
        let (from, to) = if undo {
            (step.after.clone(), step.before.text.clone())
        } else {
            (step.before.text.clone(), step.after.clone())
        };
        self.marks.retext(&self.text, &to);
        self.yanked = None;
        self.text = to;
        // The first changed line, and how many lines of the restored text changed.
        let a: Vec<&str> = from.split('\n').collect();
        let b: Vec<&str> = self.text.split('\n').collect();
        let top = a
            .iter()
            .zip(&b)
            .take_while(|(x, y)| x == y)
            .count()
            .min(step.before.top.unwrap_or(usize::MAX));
        let tail = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .take_while(|(x, y)| x == y)
            .count()
            .min(a.len().min(b.len()) - top);
        let newsize = b.len() - top - tail;
        let saved = step.before.cursor.unwrap_or(0).min(step.before.text.len());
        let saved_line = line_of(&step.before.text, saved);
        let saved_col = saved - line_start(&step.before.text, saved);
        let last = line_count(&self.text) - 1;
        let mut line = top.min(last);
        let fits = saved_line + 1 >= top && saved_line <= top + newsize;
        if from == self.text {
            // A step that changed nothing (`~` on a space): back to where it was made.
            line = saved_line.min(last);
        } else if fits && undo {
            line = saved_line.min(last);
        } else if saved_line + 1 == line && line > 0 {
            line -= 1;
        }
        let ls = line_range(&self.text, line).start;
        self.cursor = if saved_line == line {
            clamp_normal(&self.text, (ls + saved_col).min(line_end(&self.text, ls)))
        } else {
            clamp_normal(&self.text, first_non_blank(&self.text, ls))
        };
        while !self.text.is_char_boundary(self.cursor) {
            self.cursor -= 1;
        }
        self.set_want();
        if undo {
            self.redo.push(step)
        } else {
            self.undo.push(step)
        }
    }

    pub(super) fn repeat(&mut self, count: Option<usize>) {
        let Some(mut r) = self.last_change.clone() else {
            return;
        };
        if count.is_some() {
            r.cmd.count = count;
        }
        self.replaying = true;
        self.run(r.cmd);
        if self.mode.is_typing() {
            for &k in &r.typed {
                self.insert_key(k);
            }
            self.insert_key(Key::Esc);
        }
        self.replaying = false;
        if count.is_some()
            && let Some(l) = &mut self.last_change
        {
            l.cmd.count = count;
        }
    }
}
