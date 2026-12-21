//! The user's mappings, in front of the built-in keys.
//!
//! While the keys so far could still become a longer mapping, Vim waits (`timeoutlen`) and shows
//! nothing. Here they take effect at once, as if the mapping never came, and the state from
//! before them is kept: when the mapping completes, that state is put back and the mapping
//! runs. So typing `j` with `imap jk <Esc>` has no lag, and the engine needs no timer.

use std::rc::Rc;

use super::*;
use crate::keymap::{Keymap, MapMode};
use crate::parse::Awaiting;

/// Keys that begin a mapping, already in effect as themselves.
#[derive(Clone)]
pub(super) struct Held {
    before: Box<Vim>,
    mode: MapMode,
    keys: Vec<Key>,
}

impl Vim {
    /// The user's mappings, in front of the built-in keys.
    pub fn set_keymap(&mut self, keymap: impl Into<Rc<Keymap>>) {
        self.settle();
        self.keymap = keymap.into();
    }

    pub fn keymap(&self) -> &Rc<Keymap> {
        &self.keymap
    }

    /// Whether the last keys have taken effect but could still turn into a mapping. A UI calls
    /// [`Vim::settle`] when the next key comes too late to belong with them (Vim's
    /// `timeoutlen`). A half-typed command (`g` with `map gl $`) isn't counted: it waits for
    /// its next key anyway.
    pub fn could_map(&self) -> bool {
        self.held.is_some() && self.pending.is_empty()
    }

    /// Keeps the last keys as they are: the next key starts afresh.
    pub fn settle(&mut self) {
        self.held = None;
    }

    /// Handles one key, through the mappings. Returns false for a key that means nothing in the
    /// current state, so a UI can pass it on (in Insert mode, a key the engine doesn't type,
    /// like a shortcut).
    pub fn feed(&mut self, key: Key) -> bool {
        if self.queue(super::scroll::Queued::Typed(key)) {
            return true;
        }
        let (before, mode, keys) = match self.held.take() {
            Some(mut h) => {
                h.keys.push(key);
                (Some(h.before), h.mode, h.keys)
            }
            None => match self.map_mode(key) {
                Some(mode) => (None, mode, vec![key]),
                None => return self.feed_raw(key),
            },
        };
        let keymap = self.keymap.clone();
        if keymap.continues(mode, &keys) {
            let before = before.unwrap_or_else(|| Box::new(self.clone()));
            *self = (*before).clone();
            let mut rest = keys.as_slice();
            while !rest.is_empty() {
                rest = &rest[self.play_first(rest).0..];
            }
            self.held = Some(Held { before, mode, keys });
            return true;
        }
        // Nothing longer can come: the longest mapping they start with runs, and the keys after
        // it are read again.
        if let Some(before) = before {
            *self = *before;
        }
        let (used, mut handled) = self.play_first(&keys);
        for &k in &keys[used..] {
            handled = self.feed(k);
        }
        handled
    }

    /// Handles one key as its built-in command, whatever the user has mapped it to: for an app
    /// that drives the engine itself (`i` to start typing in a new note).
    pub fn feed_builtin(&mut self, key: Key) -> bool {
        self.settle();
        self.feed_raw(key)
    }

    /// Runs the longest mapping `keys` start with, or else their first key as itself. Returns
    /// how many keys that took, and whether they meant anything.
    fn play_first(&mut self, keys: &[Key]) -> (usize, bool) {
        let keymap = self.keymap.clone();
        if let Some(mode) = self.map_mode(keys[0]) {
            for n in (1..=keys.len()).rev() {
                if let Some(to) = keymap.get(mode, &keys[..n]) {
                    self.play(to);
                    return (n, true);
                }
            }
        }
        (1, self.feed_raw(keys[0]))
    }

    /// Types a mapping's right side, as built-in keys. As in Vim, a key that means nothing ends
    /// it, and `u` takes back all it changed at once.
    fn play(&mut self, keys: &[Key]) {
        let mut before = self.undo.len();
        for &k in keys {
            let known = self.feed_raw(k);
            before = before.min(self.undo.len());
            if !known {
                break;
            }
        }
        if self.undo.len() > before + 1 {
            let steps = self.undo.split_off(before);
            let (first, last) = (&steps[0], &steps[steps.len() - 1]);
            let mut joined = UndoStep { before: first.before.clone(), after: last.after.clone() };
            joined.before.top = steps.iter().filter_map(|s| s.before.top).min();
            self.undo.push(Rc::new(joined));
        }
    }

    /// Which mappings `key` could start, given the command typed so far. `None` where Vim reads
    /// a key as it is: the char after `f` or `r`, the second key of a `g` command, a count's 0.
    fn map_mode(&self, key: Key) -> Option<MapMode> {
        if self.keymap.mappings().is_empty() {
            return None;
        }
        if self.mode.is_typing() {
            return Some(MapMode::Insert);
        }
        let in_count = matches!(self.pending.last(), Some(Key::Char(c)) if c.is_ascii_digit());
        match parse::awaiting(&self.pending, self.mode.is_visual()) {
            Awaiting::Argument => None,
            _ if in_count && key == Key::Char('0') => None,
            Awaiting::Command if self.mode.is_visual() => Some(MapMode::Visual),
            Awaiting::Command => Some(MapMode::Normal),
            Awaiting::Target => Some(MapMode::Operator),
        }
    }
}
