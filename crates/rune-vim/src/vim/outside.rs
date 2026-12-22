//! Edits from outside the keyboard (another program changed the buffer: a collaborator, an
//! agent, a file written by another editor), applied as edits rather than a new buffer, so
//! everything that points into the text keeps pointing at the same text.

use std::ops::Range;
use std::rc::Rc;

use super::{Snapshot, UndoStep, Vim, UNDO_LEVELS};
use crate::text::*;

/// Where `pos` lands after `range` became `len` bytes. A position at an insertion stays before
/// it: the user's caret keeps its place, and what they type next goes before the new text.
fn map(pos: usize, range: &Range<usize>, len: usize) -> usize {
    if range.is_empty() && pos == range.start {
        pos
    } else if pos >= range.end {
        pos - range.len() + len
    } else if pos > range.start {
        range.start
    } else {
        pos
    }
}

impl Vim {
    /// Applies `edits` (ranges of the current text, in order, not overlapping, each replaced by
    /// its string) from outside. The cursor, the Visual area, marks and an Insert session in
    /// progress keep their place in the text around the edits; the mode stays. The edits are
    /// one undo step of their own: typing already in progress ends its step there and goes on
    /// in a new one, so `u` right after undoes only the outside change.
    ///
    /// ```
    /// use rune_vim::{Key, Vim};
    ///
    /// let mut vim = Vim::new("one\ntwo");
    /// vim.feed_all(&Key::parse("jA!"));
    /// vim.apply_outside(&[(0..0, "zero\n".to_owned())]);
    /// vim.feed_all(&Key::parse("?<Esc>"));
    /// assert_eq!(vim.text(), "zero\none\ntwo!?");
    /// vim.feed_all(&Key::parse("u"));
    /// assert_eq!(vim.text(), "zero\none\ntwo!");
    /// vim.feed_all(&Key::parse("u"));
    /// assert_eq!(vim.text(), "one\ntwo!");
    /// ```
    pub fn apply_outside(&mut self, edits: &[(Range<usize>, String)]) {
        let valid = edits.windows(2).all(|w| w[0].0.end <= w[1].0.start)
            && edits.iter().all(|(r, _)| r.start <= r.end && r.end <= self.text.len() && self.text.is_char_boundary(r.start) && self.text.is_char_boundary(r.end));
        if edits.is_empty() || !valid {
            return;
        }
        self.settle();
        // A row the view is finding would be in the old text.
        self.waiting = None;
        self.yanked = None;
        let typing = self.change.is_some();
        if typing {
            self.end_change();
        }
        let before = Snapshot {
            text: self.text.clone(),
            cursor: Some(self.cursor),
            top: Some(line_of(&self.text, edits[0].0.start)),
        };
        for (range, with) in edits.iter().rev() {
            let len = with.len();
            self.cursor = map(self.cursor, range, len);
            self.anchor = map(self.anchor, range, len);
            if let Some(s) = self.insert.as_mut() {
                s.start = map(s.start, range, len);
                s.auto_indent = s.auto_indent.map(|p| map(p, range, len));
            }
            if let Some((a, c, m)) = self.last_visual {
                self.last_visual = Some((map(a, range, len), map(c, range, len), m));
            }
            self.marks.shift(range, len);
            self.text.replace_range(range.clone(), with);
        }
        self.undo.push(Rc::new(UndoStep { before, after: self.text.clone() }));
        if self.undo.len() > UNDO_LEVELS {
            self.undo.remove(0);
        }
        self.redo.clear();
        if typing {
            self.begin_change();
        }
        if !self.mode.is_typing() && !self.mode.is_visual() {
            self.clamp();
        }
    }
}
