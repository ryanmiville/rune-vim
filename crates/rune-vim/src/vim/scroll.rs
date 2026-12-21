//! Commands that wait for the view ([`crate::view`]), scrolling, and the search being typed.

use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::motion;
use crate::parse::{Action, Motion, Scroll, Target, VisualAction};
use crate::search;
use crate::view::{ScrollBy, ViewRequest};

/// A command ready to run.
#[derive(Clone, Copy, Debug)]
pub(super) enum Ready {
    Normal(Command),
    Visual(Option<char>, Option<usize>, VisualAction),
}

/// A command waiting for the view, and the keys typed since.
#[derive(Clone, Debug)]
pub(super) struct Waiting {
    id: u64,
    request: ViewRequest,
    ready: Ready,
    keys: Vec<Queued>,
}

/// A key held until the view answers.
#[derive(Clone, Copy, Debug)]
pub(super) enum Queued {
    /// From the user: it may start a mapping.
    Typed(Key),
    /// From a mapping's right side.
    BuiltIn(Key),
}

/// Ids are never used twice, not even by an engine put back to an earlier state (a mapping
/// undoes the keys that began it), so a late answer can't be taken for a newer request's.
static REQUESTS: AtomicU64 = AtomicU64::new(0);

/// How far `<C-d>` goes with no view to say what half of it is.
const HALF_VIEW: usize = 10;

impl Vim {
    /// While this is on, commands that need the view wait for [`Vim::answer_view`]: turn it on
    /// around [`Vim::feed`] when something will answer. Otherwise scrolling commands move the
    /// cursor by a fixed number of lines and `gj` moves like `j`.
    pub fn set_has_view(&mut self, on: bool) {
        self.has_view = on;
    }

    /// What the command typed last needs from the view, if it waits on one, and an id for
    /// [`Vim::answer_view`].
    pub fn view_request(&self) -> Option<(u64, ViewRequest)> {
        self.waiting.as_ref().map(|w| (w.id, w.request))
    }

    /// Runs the waiting command with the view's answer (`None` when the view can't tell), then
    /// the keys typed since, which may leave another request. An `id` no longer waiting (the
    /// app set new text meanwhile) does nothing.
    pub fn answer_view(&mut self, id: u64, row: Option<ViewRow>) {
        let Some(w) = self.waiting.take_if(|w| w.id == id) else {
            return;
        };
        self.view_row = row;
        self.finish(w.ready);
        self.view_row = None;
        for k in w.keys {
            match k {
                Queued::Typed(k) => self.feed(k),
                Queued::BuiltIn(k) => self.feed_raw(k),
            };
        }
    }

    /// Holds a key while a command waits for the view. False when none does.
    pub(super) fn queue(&mut self, key: Queued) -> bool {
        self.waiting.as_mut().map(|w| w.keys.push(key)).is_some()
    }

    pub(super) fn start(&mut self, ready: Ready) {
        if self.has_view
            && let Some(request) = self.request_for(ready)
        {
            self.waiting = Some(Waiting {
                id: REQUESTS.fetch_add(1, Ordering::Relaxed),
                request,
                ready,
                keys: Vec::new(),
            });
        } else {
            self.finish(ready);
        }
    }

    fn finish(&mut self, ready: Ready) {
        match ready {
            Ready::Normal(cmd) => self.run(cmd),
            Ready::Visual(reg, count, action) => self.visual(reg, count, action),
        }
    }

    fn request_for(&self, ready: Ready) -> Option<ViewRequest> {
        let (count, m) = match ready {
            Ready::Normal(cmd) => match cmd.action {
                Action::Scroll(s) => return Some(self.scroll_request(s, cmd.count)),
                Action::Move(m)
                | Action::Op {
                    target: Target::Motion(m),
                    ..
                } => (cmd.count, m),
                Action::Repeat => {
                    let mut last = self.last_change.as_ref()?.cmd;
                    last.count = cmd.count.or(last.count);
                    return self.request_for(Ready::Normal(last));
                }
                _ => return None,
            },
            Ready::Visual(_, count, VisualAction::Scroll(s)) => {
                return Some(self.scroll_request(s, count));
            }
            Ready::Visual(_, count, VisualAction::Move(m)) => (count, m),
            Ready::Visual(..) => return None,
        };
        let count = count.unwrap_or(1).max(1);
        Some(match m {
            Motion::ViewLine(at) => ViewRequest::Edge { at, count },
            Motion::RowDown => ViewRequest::Rows { count, down: true },
            Motion::RowUp => ViewRequest::Rows { count, down: false },
            Motion::RowStart | Motion::RowEnd => ViewRequest::Row,
            _ => return None,
        })
    }

    fn scroll_request(&self, s: Scroll, count: Option<usize>) -> ViewRequest {
        let n = count.unwrap_or(1).max(1);
        match s {
            Scroll::Half { down } => ViewRequest::Scroll {
                by: ScrollBy::Half(count),
                down,
            },
            Scroll::Page { down } => ViewRequest::Scroll {
                by: ScrollBy::Pages(n),
                down,
            },
            Scroll::Line { down } => ViewRequest::Nudge { rows: n, down },
            Scroll::Cursor { at, .. } => ViewRequest::Place {
                at,
                byte: self.count_line(count),
            },
        }
    }

    /// The cursor, or the same column of the line `count` names (`5zz`).
    fn count_line(&self, count: Option<usize>) -> usize {
        count.map_or(self.cursor, |c| {
            self.line_landing((c.max(1) - 1).min(line_count(&self.text) - 1))
        })
    }

    /// Moves the cursor as a scroll does. The view has scrolled by now.
    pub(super) fn scroll(&mut self, s: Scroll, count: Option<usize>) {
        if let Scroll::Cursor { indent, .. } = s {
            self.cursor = self.count_line(count);
            if indent {
                self.cursor = self.first_non_blank_of(line_of(&self.text, self.cursor));
                self.set_want();
            }
            return;
        }
        if let Some(r) = &self.view_row {
            if r.row.start != r.from {
                let cx = self.ctx(false, Motion::RowDown);
                (self.cursor, self.want) = motion::on_row(&self.text, self.cursor, r, &cx);
            }
            return;
        }
        let (down, lines) = match s {
            Scroll::Half { down } => (down, count.unwrap_or(HALF_VIEW)),
            Scroll::Page { down } => (down, 2 * HALF_VIEW * count.unwrap_or(1)),
            _ => return,
        };
        let m = if down { Motion::Down } else { Motion::Up };
        if let Some(l) = self.motion(m, Some(lines), false) {
            self.cursor = l.pos;
        }
    }

    /// Before a motion that jumps, remembers where from, for `''`.
    pub(super) fn leave_jump(&mut self, m: Motion) {
        use Motion::*;
        if matches!(
            m,
            GotoLine
                | FirstLine
                | MatchPair
                | ParaFwd
                | ParaBack
                | SentenceFwd
                | SentenceBack
                | Search { .. }
                | SearchNext { .. }
                | SearchWord { .. }
                | Mark { .. }
                | ViewLine(_)
        ) {
            self.marks.jump = Some(self.cursor);
        }
    }

    // ---- Search ----

    /// `<BS>` and `<Esc>` while a `/` search is being typed: take back a char, or give up.
    pub(super) fn search_edit(&mut self, key: Key) -> bool {
        let Some(start) = parse::search_text(&self.pending) else {
            return false;
        };
        match key {
            Key::Backspace | Key::Ctrl('h') if self.pending.len() > start => {
                self.pending.pop();
            }
            Key::Ctrl('u') => self.pending.truncate(start),
            Key::Esc | Key::Ctrl('c') | Key::Backspace | Key::Ctrl('h') => self.pending.clear(),
            _ => return false,
        }
        true
    }

    /// Keeps the text of a search just typed; an empty one (`/<CR>`) is the last text again.
    pub(super) fn take_search(&mut self) {
        let Some(start) = parse::search_text(&self.pending) else {
            return;
        };
        let fwd = self.pending[start - 1] == Key::Char('/');
        let text: String = self.pending[start..]
            .iter()
            .filter_map(|k| match k {
                Key::Char(c) => Some(*c),
                Key::Tab => Some('\t'),
                _ => None,
            })
            .collect();
        if !text.is_empty() {
            self.last_search = Some(Search {
                text,
                whole: false,
                fwd,
            });
        } else if let Some(s) = &mut self.last_search {
            s.fwd = fwd;
        }
    }

    pub(super) fn search_word(&mut self, fwd: bool, part: bool) {
        if let Some((_, text)) = search::word_at(&self.text, self.cursor) {
            self.last_search = Some(Search {
                text,
                whole: !part,
                fwd,
            });
        }
    }

    /// Whether the last search ignores case.
    pub(super) fn fold(&self) -> bool {
        // As in Vim, `smartcase` is for typed searches: `*` on a capitalised word ignores it.
        let capital = |s: &Search| !s.whole && s.text.chars().any(char::is_uppercase);
        self.options.ignorecase
            && !(self.options.smartcase && self.last_search.as_ref().is_some_and(capital))
    }
}
