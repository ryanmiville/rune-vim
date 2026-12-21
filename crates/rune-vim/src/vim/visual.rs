//! Visual mode.

use std::ops::Range;

use super::*;
use crate::parse::{self, Action, Command, Operator};
use crate::text::*;

impl Vim {
    // ---- Visual mode ----

    pub(super) fn visual_range(&self) -> Range<usize> {
        let (a, b) = (self.anchor.min(self.cursor), self.anchor.max(self.cursor));
        if self.mode == Mode::VisualLine {
            let start = line_start(&self.text, a);
            let end = line_end(&self.text, b);
            start..end
        } else {
            let end = if b < self.text.len() {
                next_char(&self.text, b)
            } else {
                b
            };
            a..end
        }
    }

    pub(super) fn leave_visual(&mut self) {
        self.last_visual = Some((self.anchor, self.cursor, self.mode));
        self.mode = Mode::Normal;
    }

    pub(super) fn visual(
        &mut self,
        reg: Option<char>,
        count: Option<usize>,
        action: parse::VisualAction,
    ) {
        use parse::VisualAction as V;
        let n = count.unwrap_or(1).max(1);
        let linewise = self.mode == Mode::VisualLine;
        let changes = matches!(
            action,
            V::Op(_)
                | V::DeleteLines
                | V::ChangeLines
                | V::Put { .. }
                | V::Join { .. }
                | V::ReplaceChar(_)
                | V::Increment { .. }
        ) && action != V::Op(Operator::Yank);
        if changes && !self.replaying {
            let r = self.visual_range();
            let (la, lb) = (line_of(&self.text, r.start), line_of(&self.text, r.end));
            let cols = if la == lb {
                self.text[r.clone()].chars().count()
            } else {
                self.anchor.max(self.cursor) - line_start(&self.text, self.anchor.max(self.cursor))
            };
            let again = Action::VisualAgain {
                action,
                line: linewise,
                lines: lb - la + 1,
                cols,
            };
            self.recording = Some(Repeat {
                cmd: Command {
                    register: reg,
                    count,
                    action: again,
                },
                typed: Vec::new(),
            });
        }
        self.visual_inner(reg, count, action, n, linewise);
        if !self.mode.is_typing()
            && let Some(r) = self.recording.take()
        {
            self.last_change = Some(r);
        }
    }

    pub(super) fn visual_inner(
        &mut self,
        reg: Option<char>,
        count: Option<usize>,
        action: parse::VisualAction,
        n: usize,
        linewise: bool,
    ) {
        use parse::VisualAction as V;
        match action {
            V::Move(parse::Motion::SearchWord { fwd, .. }) => {
                // As in Neovim, the selected text is what's searched for (its register is left
                // alone here).
                let r = self.visual_range();
                let (start, text) = (r.start, self.text[r].to_owned());
                self.leave_visual();
                self.last_search = Some(Search { text, whole: false, fwd });
                self.cursor = clamp_normal(&self.text, start);
                self.exec(Command {
                    register: None,
                    count,
                    action: Action::Move(parse::Motion::SearchNext { reverse: false }),
                });
            }
            V::Move(m) => {
                if let Some(l) = self.motion(m, count, false) {
                    self.leave_jump(m);
                    self.cursor = l.pos;
                    self.apply_want(&l);
                }
            }
            V::Scroll(s) => self.scroll(s, count),
            V::SetMark(c) => self.set_mark(c),
            V::Object {
                obj: obj @ parse::Object::Word { .. },
                inner,
            } if self.anchor != self.cursor && self.cursor >= self.anchor => {
                // A selection already: extend it by the next word (or blanks).
                let from = next_char(&self.text, self.cursor);
                if from < line_end(&self.text, from)
                    && let Some(sel) = crate::object::select(&self.text, from, obj, inner, n)
                {
                    self.cursor = prev_char(&self.text, sel.range.end).max(from);
                }
            }
            V::Object { obj, inner } => {
                if let Some(sel) = crate::object::select(&self.text, self.cursor, obj, inner, n) {
                    if sel.range.is_empty() {
                        return;
                    }
                    self.anchor = sel.range.start;
                    self.cursor = prev_char(&self.text, sel.range.end).max(sel.range.start);
                    if sel.linewise && obj != parse::Object::Sentence {
                        self.mode = Mode::VisualLine;
                        self.cursor = line_start(&self.text, self.cursor);
                    } else if matches!(
                        obj,
                        parse::Object::Pair(..)
                            | parse::Object::Quote(_)
                            | parse::Object::Word { .. }
                            | parse::Object::Sentence
                    ) {
                        self.mode = Mode::Visual;
                    }
                }
            }
            V::SwapEnds => std::mem::swap(&mut self.anchor, &mut self.cursor),
            V::Switch { line } => {
                let want = if line { Mode::VisualLine } else { Mode::Visual };
                if self.mode == want {
                    self.leave_visual();
                    self.clamp();
                } else {
                    self.mode = want;
                }
            }
            V::Exit => {
                self.leave_visual();
                self.clamp();
            }
            V::Op(op) => {
                let range = self.visual_range();
                self.leave_visual();
                self.begin_change();
                let shifts = if matches!(op, Operator::Indent | Operator::Outdent) {
                    n
                } else {
                    1
                };
                let start = range.start;
                self.apply(op, range, linewise, reg, shifts, true);
                if !linewise
                    && matches!(
                        op,
                        Operator::Yank | Operator::ToggleCase | Operator::Lower | Operator::Upper
                    )
                {
                    self.cursor = clamp_normal(&self.text, start);
                }
                if !self.mode.is_typing() {
                    self.end_change();
                }
            }
            V::DeleteLines | V::ChangeLines | V::YankLines => {
                let range = self.visual_range();
                self.leave_visual();
                self.begin_change();
                let op = match action {
                    V::DeleteLines => Operator::Delete,
                    V::ChangeLines => Operator::Change,
                    _ => Operator::Yank,
                };
                self.apply(op, range, true, reg, 1, true);
                if !self.mode.is_typing() {
                    self.end_change();
                }
            }
            V::Put { keep } => {
                let range = self.visual_range();
                let Some(r) = self.read_register(reg) else {
                    // Nothing to put: the selection just goes.
                    self.leave_visual();
                    self.begin_change();
                    // `p` still keeps what it replaced; `P` doesn't.
                    let to = if keep { Some('_') } else { reg };
                    self.apply(Operator::Delete, range, linewise, to, 1, true);
                    self.end_change();
                    return;
                };
                self.leave_visual();
                self.cursor = range.start;
                self.begin_change();
                if linewise {
                    let old = self.text[range.clone()].to_owned();
                    if !keep {
                        self.write_register(None, old, true, false);
                    }
                    // Lines or not, the register's text takes the lines' place.
                    self.replace(range.clone(), &r.text);
                    self.cursor =
                        clamp_normal(&self.text, first_non_blank(&self.text, range.start));
                } else {
                    let old = self.text[range.clone()].to_owned();
                    if !keep {
                        self.write_register(None, old, false, false);
                    }
                    if r.linewise {
                        let ins = format!("\n{}\n", r.text);
                        self.replace(range.clone(), &ins);
                        self.cursor =
                            clamp_normal(&self.text, first_non_blank(&self.text, range.start + 1));
                    } else {
                        self.replace(range.clone(), &r.text);
                        self.cursor = clamp_normal(
                            &self.text,
                            prev_char(&self.text, range.start + r.text.len()).max(range.start),
                        );
                    }
                }
                self.set_want();
                self.end_change();
            }
            V::Join { spaces } => {
                let range = self.visual_range();
                let (la, lb) = (
                    line_of(&self.text, range.start),
                    line_of(&self.text, range.end),
                );
                self.leave_visual();
                self.cursor = range.start;
                self.begin_change();
                if la + 1 < line_count(&self.text) {
                    self.join(la, (lb - la).max(1), spaces);
                }
                self.end_change();
            }
            V::ReplaceChar(c) => {
                let range = self.visual_range();
                self.leave_visual();
                self.cursor = range.start;
                self.begin_change();
                let new: String = self.text[range.clone()]
                    .chars()
                    .map(|ch| if ch == '\n' { ch } else { c })
                    .collect();
                self.replace(range.clone(), &new);
                self.cursor = clamp_normal(&self.text, range.start);
                self.end_change();
            }
            V::Increment { by } => {
                let range = self.visual_range();
                let (la, lb) = (
                    line_of(&self.text, range.start),
                    line_of(&self.text, range.end),
                );
                self.leave_visual();
                self.cursor = range.start;
                self.begin_change();
                for line in la..=lb {
                    self.cursor = line_range(&self.text, line).start;
                    self.increment(by * n as i64);
                }
                self.cursor = clamp_normal(&self.text, line_range(&self.text, la).start);
                self.end_change();
            }
        }
    }
}
