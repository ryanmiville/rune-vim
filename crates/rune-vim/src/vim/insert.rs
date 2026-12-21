//! Insert and Replace mode.

use super::*;
use crate::keys::Key;
use crate::text::*;

impl Vim {
    // ---- Insert and Replace mode ----

    pub(super) fn insert_key(&mut self, key: Key) -> bool {
        let handled = self.insert_key_inner(key);
        if handled
            && key != Key::Esc
            && let Some(s) = &mut self.insert
        {
            s.typed.push(key);
        }
        handled
    }

    pub(super) fn insert_key_inner(&mut self, key: Key) -> bool {
        let replace = self.mode == Mode::Replace;
        match key {
            Key::Esc | Key::Ctrl('c') => {
                self.finish_insert();
                return true;
            }
            Key::Char(c) => self.type_char(c, replace),
            Key::Tab => {
                if self.options.expandtab {
                    let col = display_col(&self.text, self.cursor, self.options.tabstop);
                    let ts = self.options.tabstop;
                    for _ in 0..ts - col % ts {
                        self.type_char(' ', replace);
                    }
                } else {
                    self.type_char('\t', replace);
                }
            }
            Key::Enter | Key::Ctrl('m') | Key::Ctrl('j') => self.newline(),
            Key::Backspace | Key::Ctrl('h') => self.backspace(replace),
            Key::Delete => {
                if replace {
                    return true;
                }
                let end = if self.cursor < line_end(&self.text, self.cursor) {
                    next_char(&self.text, self.cursor)
                } else {
                    (self.cursor + 1).min(self.text.len())
                };
                self.replace(self.cursor..end, "");
            }
            Key::Ctrl('w') => {
                let ls = line_start(&self.text, self.cursor);
                if self.cursor == ls {
                    self.backspace(replace);
                } else {
                    let mut p = self.cursor;
                    while p > ls && is_blank(char_at(&self.text, prev_char(&self.text, p)).unwrap())
                    {
                        p = prev_char(&self.text, p);
                    }
                    if p > ls {
                        let k = class(
                            char_at(&self.text, prev_char(&self.text, p)).unwrap(),
                            false,
                        );
                        while p > ls
                            && class(
                                char_at(&self.text, prev_char(&self.text, p)).unwrap(),
                                false,
                            ) == k
                        {
                            p = prev_char(&self.text, p);
                        }
                    }
                    let start = self.insert.as_ref().map_or(0, |s| s.start);
                    if start > p
                        && start < self.cursor
                        && line_of(&self.text, start) == line_of(&self.text, self.cursor)
                    {
                        p = start;
                    }
                    self.replace(p..self.cursor, "");
                    self.cursor = p;
                }
            }
            Key::Ctrl('u') => {
                let ls = line_start(&self.text, self.cursor);
                let start = self.insert.as_ref().map_or(ls, |s| s.start);
                let fnb = first_non_blank(&self.text, ls);
                let p = if start > ls && start < self.cursor {
                    start
                } else if fnb < self.cursor {
                    fnb
                } else {
                    ls
                };
                self.replace(p..self.cursor, "");
                self.cursor = p;
                if let Some(s) = &mut self.insert {
                    s.start = p;
                }
            }
            Key::Left => {
                if self.cursor > line_start(&self.text, self.cursor) {
                    self.cursor = prev_char(&self.text, self.cursor);
                }
            }
            Key::Right => {
                if self.cursor < line_end(&self.text, self.cursor) {
                    self.cursor = next_char(&self.text, self.cursor);
                }
            }
            Key::Up | Key::Down => {
                let line = line_of(&self.text, self.cursor);
                let target = if key == Key::Up {
                    line.checked_sub(1)
                } else {
                    (line + 1 < line_count(&self.text)).then_some(line + 1)
                };
                if let Some(t) = target {
                    let col = display_col(&self.text, self.cursor, self.options.tabstop);
                    let start = line_range(&self.text, t).start;
                    self.cursor = pos_at_col(&self.text, start, col, self.options.tabstop, true);
                }
            }
            Key::Home | Key::CmdLeft => self.cursor = line_start(&self.text, self.cursor),
            Key::End | Key::CmdRight => self.cursor = line_end(&self.text, self.cursor),
            // The macOS text-field chords, as NSTextView moves: Option by word or paragraph,
            // Command to the line's or the text's ends.
            Key::AltLeft => self.cursor = mac_word_back(&self.text, self.cursor),
            Key::AltRight => self.cursor = mac_word_fwd(&self.text, self.cursor),
            Key::AltUp => {
                let ls = line_start(&self.text, self.cursor);
                self.cursor = if self.cursor > ls || ls == 0 {
                    ls
                } else {
                    line_start(&self.text, ls - 1)
                };
            }
            Key::AltDown => {
                let le = line_end(&self.text, self.cursor);
                self.cursor = if self.cursor < le || le == self.text.len() {
                    le
                } else {
                    line_end(&self.text, le + 1)
                };
            }
            Key::CmdUp => self.cursor = 0,
            Key::CmdDown => self.cursor = self.text.len(),
            Key::AltBackspace => {
                let to = mac_word_back(&self.text, self.cursor);
                self.delete_back_to(to, replace);
            }
            Key::CmdBackspace => {
                let ls = line_start(&self.text, self.cursor);
                // At the start of a line, ⌘⌫ joins it to the line above, as ⌫ does.
                let to = if self.cursor == ls { prev_char(&self.text, ls) } else { ls };
                self.delete_back_to(to, replace);
            }
            Key::AltDelete => {
                if !replace {
                    let to = mac_word_fwd(&self.text, self.cursor);
                    self.replace(self.cursor..to, "");
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn type_char(&mut self, c: char, replace: bool) {
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        if replace && self.cursor < line_end(&self.text, self.cursor) {
            let old = char_at(&self.text, self.cursor);
            let end = next_char(&self.text, self.cursor);
            self.replace(self.cursor..end, s);
            if let Some(sess) = &mut self.insert {
                sess.replaced.push(old);
            }
        } else {
            self.replace(self.cursor..self.cursor, s);
            if replace && let Some(sess) = &mut self.insert {
                sess.replaced.push(None);
            }
        }
        self.cursor += s.len();
        if let Some(sess) = &mut self.insert {
            sess.auto_indent = None;
        }
    }

    /// Removes the indent `autoindent` left on a line nothing was typed on.
    pub(super) fn drop_auto_indent(&mut self) {
        if let Some(ls) = self.insert.as_mut().and_then(|s| s.auto_indent.take()) {
            let le = line_end(&self.text, ls);
            if ls <= self.text.len() && self.text[ls..le].chars().all(is_blank) {
                self.replace(ls..le, "");
                if self.cursor > ls {
                    self.cursor = ls;
                }
            }
        }
    }

    pub(super) fn newline(&mut self) {
        let indent = if self.options.autoindent {
            indent_of(&self.text, self.cursor).to_owned()
        } else {
            String::new()
        };
        let indent = indent[..indent
            .len()
            .min(self.cursor - line_start(&self.text, self.cursor))]
            .to_owned();
        self.drop_auto_indent();
        // With autoindent, the blanks the cursor was before don't move to the new line.
        let mut after = self.cursor;
        if self.options.autoindent && self.mode == Mode::Insert {
            let le = line_end(&self.text, self.cursor);
            while after < le && is_blank(char_at(&self.text, after).unwrap()) {
                after += 1;
            }
        }
        let ins = format!("\n{indent}");
        self.replace(self.cursor..after, &ins);
        self.cursor += ins.len();
        if self.mode == Mode::Replace
            && let Some(s) = &mut self.insert
        {
            s.replaced.push(None);
        }
        if let Some(s) = &mut self.insert {
            s.auto_indent = (!indent.is_empty()).then_some(self.cursor - indent.len());
        }
    }

    pub(super) fn backspace(&mut self, replace: bool) {
        if self.cursor == 0 {
            return;
        }
        if replace {
            let popped = self.insert.as_mut().and_then(|s| s.replaced.pop());
            let Some(old) = popped else {
                // Before where Replace began: just move left.
                self.cursor = prev_char(&self.text, self.cursor);
                return;
            };
            let p = prev_char(&self.text, self.cursor);
            match old {
                Some(c) => {
                    let mut buf = [0u8; 4];
                    let ch = &*c.encode_utf8(&mut buf);
                    self.replace(p..self.cursor, ch);
                }
                None => self.replace(p..self.cursor, ""),
            }
            self.cursor = p;
            return;
        }
        let p = prev_char(&self.text, self.cursor);
        self.replace(p..self.cursor, "");
        self.cursor = p;
        if let Some(s) = &mut self.insert
            && s.start > p
        {
            s.start = p;
        }
    }

    /// Deletes back to `to`, as that many ⌫ would (in Replace mode they restore what was
    /// typed over), in one change.
    fn delete_back_to(&mut self, to: usize, replace: bool) {
        if replace {
            while self.cursor > to {
                self.backspace(true);
            }
            return;
        }
        if to >= self.cursor {
            return;
        }
        self.replace(to..self.cursor, "");
        self.cursor = to;
        if let Some(s) = &mut self.insert
            && s.start > to
        {
            s.start = to;
        }
    }

    pub(super) fn finish_insert(&mut self) {
        let Some(sess) = self.insert.clone() else {
            self.mode = Mode::Normal;
            return;
        };
        // The count: type it all again.
        if sess.count > 1 {
            let typed = sess.typed.clone();
            for _ in 1..sess.count {
                if sess.lines {
                    self.drop_auto_indent();
                    let indent = if self.options.autoindent {
                        indent_of(&self.text, self.cursor).to_owned()
                    } else {
                        String::new()
                    };
                    let at = line_end(&self.text, self.cursor);
                    let ins = format!("\n{indent}");
                    self.replace(at..at, &ins);
                    self.cursor = at + ins.len();
                    if let Some(s) = &mut self.insert {
                        s.auto_indent = (!indent.is_empty()).then_some(at + 1);
                    }
                }
                for &k in &typed {
                    self.insert_key_inner(k);
                }
            }
        }
        self.drop_auto_indent();
        if let Some(r) = &mut self.recording {
            r.typed = sess.typed.clone();
        }
        self.insert = None;
        self.mode = Mode::Normal;
        self.marks.insert = Some(self.cursor);
        if self.cursor > line_start(&self.text, self.cursor) {
            self.cursor = prev_char(&self.text, self.cursor);
        }
        self.clamp();
        self.set_want();
        self.end_change();
        if let Some(r) = self.recording.take() {
            self.last_change = Some(r);
        }
    }
}
