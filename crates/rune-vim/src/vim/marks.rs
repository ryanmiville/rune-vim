//! Marks: places in the text that `` ` `` and `'` go back to. They move with the text around them.

use std::collections::HashMap;
use std::ops::Range;

use super::Vim;

#[derive(Clone, Debug, Default)]
pub(super) struct Marks {
    /// `ma` to `mz`.
    named: HashMap<char, usize>,
    /// `''`: where the last jump left from.
    pub(super) jump: Option<usize>,
    /// `'.`: the last change.
    change: Option<usize>,
    /// `'^`: where Insert mode last ended, for `gi`.
    pub(super) insert: Option<usize>,
}

impl Marks {
    /// `range` was replaced by `len` bytes.
    pub(super) fn shift(&mut self, range: &Range<usize>, len: usize) {
        let all = self.named.values_mut().chain(&mut self.jump).chain(&mut self.insert);
        for p in all {
            if *p >= range.end {
                *p = *p - range.len() + len;
            } else if *p > range.start {
                *p = range.start;
            }
        }
        self.change = Some(range.start);
    }

    /// The text went from `old` to `new` some other way (undo, the app).
    pub(super) fn retext(&mut self, old: &str, new: &str) {
        let a = old.bytes().zip(new.bytes()).take_while(|(x, y)| x == y).count();
        let max = old.len().min(new.len()) - a;
        let z = old.bytes().rev().zip(new.bytes().rev()).take(max).take_while(|(x, y)| x == y).count();
        self.shift(&(a..old.len() - z), new.len() - z - a);
    }
}

impl Vim {
    pub(super) fn set_mark(&mut self, name: char) {
        match name {
            '\'' | '`' => self.marks.jump = Some(self.cursor),
            _ => {
                self.marks.named.insert(name, self.cursor);
            }
        }
    }

    pub(super) fn mark(&self, name: char) -> Option<usize> {
        let ends = |(a, c, _): (usize, usize, _)| (a.min(c), a.max(c));
        let p = match name {
            '\'' | '`' => Some(self.marks.jump.unwrap_or(0)),
            '.' => self.marks.change,
            '^' => self.marks.insert,
            '<' => self.last_visual.map(|v| ends(v).0),
            '>' => self.last_visual.map(|v| ends(v).1),
            _ => self.marks.named.get(&name).copied(),
        }?;
        let mut p = p.min(self.text.len());
        while !self.text.is_char_boundary(p) {
            p -= 1;
        }
        Some(p)
    }
}
