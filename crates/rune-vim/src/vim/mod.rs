//! The editor state: the buffer, the cursor, the mode, and what each key does to them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

mod insert;
mod marks;
mod mapping;
mod normal;
mod outside;
mod ops;
mod registers;
mod scroll;
mod visual;

use crate::keymap::Keymap;
use crate::keys::Key;
use crate::motion::{Ctx, Landing};
use crate::parse::{self, Command, Parse};
use crate::search::Search;
use crate::text::*;
use crate::view::ViewRow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
}

impl Mode {
    pub fn is_visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::VisualLine)
    }
    /// Whether keys type text, so a UI should show a thin caret.
    pub fn is_typing(self) -> bool {
        matches!(self, Mode::Insert | Mode::Replace)
    }
}

/// Settings with the same meaning as Vim's options of the same name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub tabstop: usize,
    pub shiftwidth: usize,
    pub expandtab: bool,
    pub autoindent: bool,
    /// Vim's `startofline`: linewise commands (`dd`, `gg`, `>>`) move to the first non-blank.
    /// Off by default, as in Neovim.
    pub startofline: bool,
    /// Searches (`/`, `*`) ignore case; with `smartcase`, unless a `/` has a capital in it.
    pub ignorecase: bool,
    pub smartcase: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            tabstop: 4,
            shiftwidth: 4,
            expandtab: true,
            autoindent: true,
            startofline: false,
            ignorecase: false,
            smartcase: false,
        }
    }
}

/// A register's contents.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Register {
    pub text: String,
    /// Whole lines (from `yy`, `dd`, `V`): put above or below rather than inside a line.
    pub linewise: bool,
}

/// What the last yank took ([`Vim::yanked`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Yank {
    /// Differs for every yank, so a view can tell a new one from the one it has shown.
    pub id: u64,
    /// The bytes yanked: whole lines, without the last line break, when `linewise`.
    pub range: Range<usize>,
    pub linewise: bool,
}

/// Where the system clipboard registers (`"+` and `"*`) read and write.
pub trait Clipboard {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: &str);
}

#[derive(Clone, Debug)]
struct Snapshot {
    text: String,
    /// The cursor when the text first changed, which is where undo returns to. Set by any
    /// edit, even one that leaves the text as it was (`~` on a space), which Vim still
    /// records as a step.
    cursor: Option<usize>,
    /// The first line any edit touched, which the text alone can't show (`J` onto an empty
    /// line leaves the first line as it was).
    top: Option<usize>,
}

#[derive(Clone, Debug)]
struct UndoStep {
    before: Snapshot,
    after: String,
}

/// The last change, for `.`.
#[derive(Clone, Debug)]
struct Repeat {
    cmd: Command,
    typed: Vec<Key>,
}

#[derive(Clone, Debug)]
struct InsertSession {
    /// How many times the typed text goes in (`3ix<Esc>`).
    count: usize,
    /// `o`/`O`: repeats open new lines.
    lines: bool,
    /// Where typing began, for `<C-u>`.
    start: usize,
    /// Keys typed so far, for the count and for `.`.
    typed: Vec<Key>,
    /// A line holding only the indent `autoindent` put there: dropped when left empty.
    auto_indent: Option<usize>,
    /// Replace mode: the chars overwritten so far, for `<BS>` to restore.
    replaced: Vec<Option<char>>,
}

/// Vim's editing model over one buffer. Feed it keys; read back the text, cursor and mode.
///
/// ```
/// use rune_vim::{Key, Mode, Vim};
///
/// let mut vim = Vim::new("hello world");
/// vim.feed_all(&Key::parse("wdw"));
/// assert_eq!(vim.text(), "hello ");
/// vim.feed_all(&Key::parse("uiyo <Esc>"));
/// assert_eq!(vim.text(), "hello yo world");
/// assert_eq!(vim.mode(), Mode::Normal);
/// ```
#[derive(Clone)]
pub struct Vim {
    text: String,
    cursor: usize,
    mode: Mode,
    /// Visual mode's other end.
    anchor: usize,
    pending: Vec<Key>,
    /// The display column `j`/`k` keep to (`usize::MAX` after `$`).
    want: usize,
    last_find: Option<(char, bool, bool)>,
    registers: HashMap<char, Register>,
    /// The register `""` reads.
    unnamed: char,
    clipboard: Option<Rc<RefCell<dyn Clipboard>>>,
    undo: Vec<Rc<UndoStep>>,
    redo: Vec<Rc<UndoStep>>,
    /// The state before the change in progress (an operator, or an Insert session).
    change: Option<Snapshot>,
    insert: Option<InsertSession>,
    recording: Option<Repeat>,
    last_change: Option<Repeat>,
    replaying: bool,
    last_visual: Option<(usize, usize, Mode)>,
    last_search: Option<Search>,
    marks: marks::Marks,
    yanked: Option<Yank>,
    yanks: u64,
    /// Whether a view answers [`Vim::view_request`]; without one, commands never wait.
    has_view: bool,
    waiting: Option<scroll::Waiting>,
    /// The view's answer, while the command that asked runs.
    view_row: Option<ViewRow>,
    keymap: Rc<Keymap>,
    /// Keys that could still become a mapping ([`Vim::feed`]).
    held: Option<mapping::Held>,
    pub options: Options,
}

const UNDO_LEVELS: usize = 1000;

impl Vim {
    pub fn new(text: impl Into<String>) -> Vim {
        Vim {
            text: text.into(),
            cursor: 0,
            mode: Mode::Normal,
            anchor: 0,
            pending: Vec::new(),
            want: 0,
            last_find: None,
            registers: HashMap::new(),
            unnamed: '"',
            clipboard: None,
            undo: Vec::new(),
            redo: Vec::new(),
            change: None,
            insert: None,
            recording: None,
            last_change: None,
            replaying: false,
            last_visual: None,
            last_search: None,
            marks: marks::Marks::default(),
            yanked: None,
            yanks: 0,
            has_view: false,
            waiting: None,
            view_row: None,
            keymap: Rc::default(),
            held: None,
            options: Options::default(),
        }
    }

    pub fn with_options(mut self, options: Options) -> Self {
        self.options = options;
        self
    }

    pub fn set_clipboard(&mut self, clipboard: impl Clipboard + 'static) {
        self.clipboard = Some(Rc::new(RefCell::new(clipboard)));
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The cursor's byte offset. In Normal and Visual mode it sits on a char (or on an empty
    /// line); in Insert mode it's between chars.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The cursor as (line, byte column), both from zero.
    pub fn line_col(&self) -> (usize, usize) {
        let line = line_of(&self.text, self.cursor);
        (line, self.cursor - line_start(&self.text, self.cursor))
    }

    /// Visual mode's other end.
    pub fn anchor(&self) -> Option<usize> {
        self.mode.is_visual().then_some(self.anchor)
    }

    /// The bytes Visual mode covers, or in Normal mode the char under the cursor (a block
    /// cursor), or an empty range at the caret while typing.
    pub fn selection(&self) -> Range<usize> {
        match self.mode {
            Mode::Visual | Mode::VisualLine => self.visual_range(),
            Mode::Normal => {
                self.cursor
                    ..next_char(&self.text, self.cursor)
                        .min(line_end(&self.text, self.cursor).max(self.cursor))
            }
            Mode::Insert | Mode::Replace => self.cursor..self.cursor,
        }
    }

    /// Keys typed toward a command that isn't complete yet (`2d`, `"a`), for a status line.
    pub fn pending(&self) -> &[Key] {
        &self.pending
    }

    pub fn register(&self, name: char) -> Option<&Register> {
        let name = if name == '"' {
            self.unnamed
        } else {
            name.to_ascii_lowercase()
        };
        self.registers.get(&name)
    }

    /// What the last yank took, until the text changes: for a view to flash, as Neovim's
    /// highlight-on-yank does.
    ///
    /// ```
    /// use rune_vim::{Key, Vim};
    ///
    /// let mut vim = Vim::new("one two\nthree");
    /// vim.feed_all(&Key::parse("wyiw"));
    /// assert_eq!(vim.yanked().map(|y| y.range.clone()), Some(4..7));
    /// vim.feed_all(&Key::parse("yy"));
    /// assert!(vim.yanked().is_some_and(|y| y.linewise && y.range == (0..7)));
    /// vim.feed_all(&Key::parse("x"));
    /// assert_eq!(vim.yanked(), None);
    /// ```
    pub fn yanked(&self) -> Option<&Yank> {
        self.yanked.as_ref()
    }

    /// Replaces the whole buffer from outside (the app set new text): the cursor is kept in
    /// range, Visual and Insert mode end, and the undo history is kept.
    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text == self.text {
            return;
        }
        self.yanked = None;
        self.marks.retext(&self.text, &text);
        // A row the view is finding would be in the old text.
        self.waiting = None;
        self.settle();
        self.text = text;
        self.cursor = self.cursor.min(self.text.len());
        while !self.text.is_char_boundary(self.cursor) {
            self.cursor -= 1;
        }
        if self.mode.is_visual() {
            self.mode = Mode::Normal;
        }
        if !self.mode.is_typing() {
            self.cursor = clamp_normal(&self.text, self.cursor);
        }
        self.anchor = self.anchor.min(self.cursor);
    }

    /// Moves the cursor from outside (a click): clamped as the mode requires.
    pub fn set_cursor(&mut self, pos: usize) {
        self.settle();
        let mut pos = pos.min(self.text.len());
        while !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        self.cursor = if self.mode.is_typing() {
            pos
        } else {
            clamp_normal(&self.text, pos)
        };
        self.set_want();
    }

    pub fn feed_all(&mut self, keys: &[Key]) {
        for &k in keys {
            self.feed(k);
        }
    }

    /// [`Vim::feed`] past the mappings: the key's built-in meaning.
    fn feed_raw(&mut self, key: Key) -> bool {
        if self.queue(scroll::Queued::BuiltIn(key)) || self.search_edit(key) {
            return true;
        }
        match self.mode {
            Mode::Insert | Mode::Replace => self.insert_key(key),
            Mode::Normal => {
                self.pending.push(key);
                match parse::parse_normal(&self.pending) {
                    Parse::More => true,
                    Parse::Invalid => {
                        self.pending.clear();
                        false
                    }
                    Parse::Done((cmd, _)) => {
                        self.take_search();
                        self.pending.clear();
                        self.start(scroll::Ready::Normal(cmd));
                        true
                    }
                }
            }
            Mode::Visual | Mode::VisualLine => {
                self.pending.push(key);
                match parse::parse_visual(&self.pending) {
                    Parse::More => true,
                    Parse::Invalid => {
                        self.pending.clear();
                        false
                    }
                    Parse::Done((reg, count, action, _)) => {
                        self.take_search();
                        self.pending.clear();
                        self.start(scroll::Ready::Visual(reg, count, action));
                        true
                    }
                }
            }
        }
    }

    // ---- helpers ----

    fn ctx(&self, for_op: bool, m: parse::Motion) -> Ctx<'_> {
        Ctx {
            want: self.want,
            tabstop: self.options.tabstop,
            last_find: self.last_find,
            for_op,
            visual: self.mode.is_visual(),
            search: self.last_search.as_ref(),
            fold: self.fold(),
            mark: match m {
                parse::Motion::Mark { name, .. } => self.mark(name),
                _ => None,
            },
            row: self.view_row.as_ref(),
        }
    }

    fn set_want(&mut self) {
        self.want = display_col(&self.text, self.cursor, self.options.tabstop);
    }

    pub(crate) fn clamp(&mut self) {
        self.cursor = clamp_normal(&self.text, self.cursor.min(self.text.len()));
    }

    /// Where a linewise command leaves the cursor on `line`: the first non-blank with
    /// `startofline`, else the remembered column.
    fn line_landing(&self, line: usize) -> usize {
        let start = line_range(&self.text, line).start;
        if self.options.startofline {
            clamp_normal(&self.text, first_non_blank(&self.text, start))
        } else if self.want == usize::MAX {
            last_char(&self.text, start)
        } else {
            pos_at_col(&self.text, start, self.want, self.options.tabstop, false)
        }
    }

    fn first_non_blank_of(&self, line: usize) -> usize {
        let start = line_range(&self.text, line).start;
        clamp_normal(&self.text, first_non_blank(&self.text, start))
    }

    pub(crate) fn begin_change(&mut self) {
        if self.change.is_none() {
            self.change = Some(Snapshot {
                text: self.text.clone(),
                cursor: None,
                top: None,
            });
        }
    }

    pub(crate) fn end_change(&mut self) {
        if let Some(before) = self.change.take()
            && (before.text != self.text || before.cursor.is_some())
        {
            self.undo.push(Rc::new(UndoStep {
                before,
                after: self.text.clone(),
            }));
            if self.undo.len() > UNDO_LEVELS {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    pub(crate) fn replace(&mut self, range: Range<usize>, with: &str) {
        if let Some(c) = &mut self.change {
            if c.cursor.is_none() {
                c.cursor = Some(self.cursor);
            }
            let line = line_of(&self.text, range.start);
            c.top = Some(c.top.map_or(line, |t| t.min(line)));
        }
        self.yanked = None;
        self.marks.shift(&range, with.len());
        self.text.replace_range(range, with);
    }
}

fn toggle(s: &str) -> String {
    s.chars()
        .flat_map(|c| -> Box<dyn Iterator<Item = char>> {
            if c.is_lowercase() {
                Box::new(c.to_uppercase())
            } else if c.is_uppercase() {
                Box::new(c.to_lowercase())
            } else {
                Box::new(std::iter::once(c))
            }
        })
        .collect()
}
