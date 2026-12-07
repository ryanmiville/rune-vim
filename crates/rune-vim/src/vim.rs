//! The editor state: the buffer, the cursor, the mode, and what each key does to them.

use std::collections::HashMap;
use std::ops::Range;

use crate::keys::Key;
use crate::motion::{self, Ctx, Kind, Landing};
use crate::parse::{self, Action, Command, Motion, Operator, Parse, Target};
use crate::text::*;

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
}

impl Default for Options {
    fn default() -> Self {
        Options { tabstop: 4, shiftwidth: 4, expandtab: true, autoindent: true, startofline: false }
    }
}

/// A register's contents.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Register {
    pub text: String,
    /// Whole lines (from `yy`, `dd`, `V`): put above or below rather than inside a line.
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
    clipboard: Option<Box<dyn Clipboard>>,
    undo: Vec<UndoStep>,
    redo: Vec<UndoStep>,
    /// The state before the change in progress (an operator, or an Insert session).
    change: Option<Snapshot>,
    insert: Option<InsertSession>,
    recording: Option<Repeat>,
    last_change: Option<Repeat>,
    replaying: bool,
    last_visual: Option<(usize, usize, Mode)>,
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
            options: Options::default(),
        }
    }

    pub fn with_options(mut self, options: Options) -> Self {
        self.options = options;
        self
    }

    pub fn set_clipboard(&mut self, clipboard: impl Clipboard + 'static) {
        self.clipboard = Some(Box::new(clipboard));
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
            Mode::Normal => self.cursor..next_char(&self.text, self.cursor).min(line_end(&self.text, self.cursor).max(self.cursor)),
            Mode::Insert | Mode::Replace => self.cursor..self.cursor,
        }
    }

    /// Keys typed toward a command that isn't complete yet (`2d`, `"a`), for a status line.
    pub fn pending(&self) -> &[Key] {
        &self.pending
    }

    pub fn register(&self, name: char) -> Option<&Register> {
        let name = if name == '"' { self.unnamed } else { name.to_ascii_lowercase() };
        self.registers.get(&name)
    }

    /// Replaces the whole buffer from outside (the app set new text): the cursor is kept in
    /// range, Visual and Insert mode end, and the undo history is kept.
    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text == self.text {
            return;
        }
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
        let mut pos = pos.min(self.text.len());
        while !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        self.cursor = if self.mode.is_typing() { pos } else { clamp_normal(&self.text, pos) };
        self.set_want();
    }

    pub fn feed_all(&mut self, keys: &[Key]) {
        for &k in keys {
            self.feed(k);
        }
    }

    /// Handles one key. Returns false for a key that means nothing in the current state, so a
    /// UI can pass it on (in Insert mode, a key the engine doesn't type, like a shortcut).
    pub fn feed(&mut self, key: Key) -> bool {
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
                        self.pending.clear();
                        self.run(cmd);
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
                        self.pending.clear();
                        self.visual(reg, count, action);
                        true
                    }
                }
            }
        }
    }

    // ---- helpers ----

    fn ctx(&self, for_op: bool) -> Ctx {
        Ctx {
            want: self.want,
            tabstop: self.options.tabstop,
            last_find: self.last_find,
            for_op,
            visual: self.mode.is_visual(),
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
            self.change = Some(Snapshot { text: self.text.clone(), cursor: None, top: None });
        }
    }

    pub(crate) fn end_change(&mut self) {
        if let Some(before) = self.change.take()
            && (before.text != self.text || before.cursor.is_some())
        {
            self.undo.push(UndoStep { before, after: self.text.clone() });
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
        self.text.replace_range(range, with);
    }

    // ---- registers ----

    fn read_register(&mut self, name: Option<char>) -> Option<Register> {
        let name = name.unwrap_or('"');
        if matches!(name, '+' | '*')
            && let Some(cb) = &mut self.clipboard
        {
            let text = cb.get()?;
            let linewise = text.ends_with('\n');
            let text = if linewise { text[..text.len() - 1].to_owned() } else { text };
            return Some(Register { text, linewise });
        }
        let name = if name == '"' { self.unnamed } else { name.to_ascii_lowercase() };
        self.registers.get(&name).cloned()
    }

    /// Stores yanked or deleted text: `"0` for yanks, `"1`-`"9` for deletes of a line or more,
    /// `"-` for smaller deletes, or the named register.
    fn write_register(&mut self, name: Option<char>, text: String, linewise: bool, yank: bool) {
        let reg = Register { text, linewise };
        match name {
            Some('_') => return,
            Some(c @ ('+' | '*')) => {
                if let Some(cb) = &mut self.clipboard {
                    let mut t = reg.text.clone();
                    if reg.linewise {
                        t.push('\n');
                    }
                    cb.set(&t);
                }
                self.registers.insert(c, reg);
                self.unnamed = c;
                return;
            }
            Some(c) if c.is_ascii_uppercase() => {
                let lower = c.to_ascii_lowercase();
                let merged = match self.registers.remove(&lower) {
                    Some(old) if old.linewise || reg.linewise => {
                        Register { text: format!("{}\n{}", old.text, reg.text), linewise: true }
                    }
                    Some(old) => Register { text: old.text + &reg.text, linewise: false },
                    None => reg,
                };
                self.registers.insert(lower, merged);
                self.unnamed = lower;
                return;
            }
            Some(c) if c != '"' => {
                self.registers.insert(c, reg.clone());
                self.unnamed = c;
                if yank || c.is_ascii_digit() {
                    return;
                }
                // A named delete still shifts the numbered registers when it's a line or more.
                if reg.linewise || reg.text.contains('\n') {
                    self.shift_numbered(reg);
                }
                return;
            }
            _ => {}
        }
        if yank {
            self.registers.insert('0', reg);
            self.unnamed = '0';
        } else if reg.linewise || reg.text.contains('\n') {
            self.shift_numbered(reg);
            self.unnamed = '1';
        } else {
            self.registers.insert('-', reg);
            self.unnamed = '-';
        }
    }

    fn shift_numbered(&mut self, reg: Register) {
        for d in (1..9).rev() {
            let from = char::from_digit(d, 10).unwrap();
            let to = char::from_digit(d + 1, 10).unwrap();
            if let Some(r) = self.registers.remove(&from) {
                self.registers.insert(to, r);
            }
        }
        self.registers.insert('1', reg);
    }

    // ---- Normal mode ----

    fn is_change(action: &Action) -> bool {
        use Action::*;
        match action {
            Op { op, .. } => *op != Operator::Yank,
            Insert(_) | Replace | DeleteChar { .. } | Substitute | SubstituteLine | DeleteToEnd
            | ChangeToEnd | Put { .. } | Join { .. } | ReplaceChar(_) | ToggleCaseChar
            | Increment { .. } | VisualAgain { .. } => true,
            _ => false,
        }
    }

    fn run(&mut self, cmd: Command) {
        if Self::is_change(&cmd.action) && !self.replaying {
            self.recording = Some(Repeat { cmd, typed: Vec::new() });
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

    fn exec(&mut self, cmd: Command) {
        let n = cmd.count1();
        let reg = cmd.register;
        use Action::*;
        match cmd.action {
            Cancel => {}
            Move(m) => {
                if let Some(l) = self.motion(m, cmd.count, false) {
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
                    self.operator(Operator::Change, Target::Motion(Motion::Right), cmd.count, reg);
                }
            }
            SubstituteLine => self.operator(Operator::Change, Target::Lines, cmd.count, reg),
            DeleteToEnd => self.operator(Operator::Delete, Target::Motion(Motion::LineEnd), cmd.count, reg),
            ChangeToEnd => self.operator(Operator::Change, Target::Motion(Motion::LineEnd), cmd.count, reg),
            YankToEnd => self.operator(Operator::Yank, Target::Motion(Motion::LineEnd), cmd.count, reg),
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
            VisualAgain { action, line, lines, cols } => {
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

    fn apply_want(&mut self, l: &Landing) {
        match l.want {
            Some(w) => self.want = w,
            None => {}
        }
    }

    fn motion(&mut self, m: Motion, count: Option<usize>, for_op: bool) -> Option<Landing> {
        if let Motion::Find { c, fwd, till } = m {
            self.last_find = Some((c, fwd, till));
        }
        let mut l = motion::motion(&self.text, self.cursor, m, count, &self.ctx(for_op))?;
        // `gg`, `G`, `<CR>`-style motions and the `startofline` rule.
        let percent = m == Motion::MatchPair && count.is_some();
        if (matches!(m, Motion::GotoLine | Motion::FirstLine) || percent) && !self.options.startofline {
            l.pos = self.line_landing(line_of(&self.text, l.pos));
        }
        if matches!(m, Motion::GotoLine | Motion::FirstLine | Motion::NextLineStart | Motion::PrevLineStart | Motion::CurrentLine) {
            if self.options.startofline || !matches!(m, Motion::GotoLine | Motion::FirstLine) {
                l.want = Some(display_col(&self.text, l.pos, self.options.tabstop));
            }
        }
        if self.mode.is_visual() && m == Motion::LineEnd {
            // In Visual mode `$` sits on the line end, so the selection takes the line break.
            l.pos = line_end(&self.text, l.pos);
        }
        Some(l)
    }

    fn start_insert(&mut self, kind: parse::Insert, count: usize) {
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
            Column0 => self.cursor = line_start(s, self.cursor),
            LineEnd => self.cursor = line_end(s, self.cursor),
            Below | Above => {
                let indent = if self.options.autoindent { indent_of(s, self.cursor).to_owned() } else { String::new() };
                let at = if kind == Below { line_end(s, self.cursor) } else { line_start(s, self.cursor) };
                let ins = if kind == Below { format!("\n{indent}") } else { format!("{indent}\n") };
                self.replace(at..at, &ins);
                self.cursor = if kind == Below { at + ins.len() } else { at + indent.len() };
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

    fn session(&self, count: usize, lines: bool) -> InsertSession {
        InsertSession { count, lines, start: self.cursor, typed: Vec::new(), auto_indent: None, replaced: Vec::new() }
    }

    /// The range and kind an operator acts on, before Vim's exclusive-motion adjustments.
    fn op_range(&mut self, op: Operator, target: Target, count: Option<usize>) -> Option<(Range<usize>, bool, Option<Motion>)> {
        let n = count.unwrap_or(1).max(1);
        let cur = self.cursor;
        match target {
            Target::Lines => {
                let line = line_of(&self.text, cur);
                let last = line_count(&self.text) - 1;
                if line + n - 1 > last && n > 1 && op != Operator::Change && op != Operator::Delete && op != Operator::Yank {
                    // `3>>` near the end shifts what's there.
                }
                // A count past the end is fine, unless there's no line below to take.
                if n > 1 && line == last {
                    return None;
                }
                let end_line = (line + n - 1).min(last);
                if line + n - 1 > last && matches!(op, Operator::Delete | Operator::Yank | Operator::Change) && false {
                    return None;
                }
                // Like `_`: the range runs from the cursor (or, for all but `yy`, the first
                // non-blank of the last line, when that comes first).
                let landing = first_non_blank(&self.text, line_range(&self.text, end_line).start);
                let start = if op == Operator::Yank { cur } else { cur.min(landing) };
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
                    let p = p.min(prev_char(&self.text, line_end(&self.text, p)).max(line_start(&self.text, p)));
                    let end = if p < line_end(&self.text, p) { next_char(&self.text, p) } else { p };
                    return Some((cur..end.max(next_char(&self.text, cur).min(line_end(&self.text, cur))), false, Some(m)));
                }
                let l = self.motion(m, count, true)?;
                // Motions that set the column outright (`|`, `$`) do so before the operator.
                if matches!(m, Motion::Column | Motion::LineEnd) {
                    self.apply_want(&l);
                }
                if l.kind == Kind::Linewise || matches!(m, Motion::Up | Motion::Down) {
                    let (mut a, b) = (cur.min(l.pos), cur.max(l.pos));
                    // On the cursor's own line (`y_`), the cursor is where the range starts.
                    if op == Operator::Yank && line_of(&self.text, l.pos) == line_of(&self.text, cur) {
                        a = cur;
                    }
                    // `yk` moves the cursor up with it.
                    return Some((a..b, true, Some(m)));
                }
                let (mut a, mut b) = (cur.min(l.pos), cur.max(l.pos));
                if l.kind == Kind::Inclusive && b < self.text.len() && b < line_end(&self.text, b) {
                    b = next_char(&self.text, b);
                } else if l.kind == Kind::Inclusive && b == line_end(&self.text, b) && b > a {
                    // An inclusive motion onto the line end (`v$`) takes the line break too.
                }
                if l.kind == Kind::Exclusive && b > a && line_start(&self.text, b) == b && line_of(&self.text, a) < line_of(&self.text, b) {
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

    fn operator(&mut self, op: Operator, target: Target, count: Option<usize>, reg: Option<char>) {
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
            if self.text[ls..range.start].chars().all(is_blank) && self.text[range.end..le].chars().all(is_blank) {
                linewise = true;
            }
        }
        if !linewise && op == Operator::Delete && range.is_empty() && line_start(&self.text, range.start) == line_end(&self.text, range.start) {
            return;
        }
        let start_cursor = self.cursor;
        self.apply(op, range, linewise, reg, 1, false);
        // A linewise yank downwards keeps the cursor where it was.
        if op == Operator::Yank && linewise && matches!(m, Some(Motion::Down) | Some(Motion::GotoLine)) {
            self.cursor = start_cursor;
        }
        if op == Operator::Yank && matches!(target, Target::Lines) {
            self.cursor = start_cursor;
        }
    }

    /// Lines `a..=b` as a byte range that includes one line break, for deleting them.
    fn lines_with_break(&self, a: usize, b: usize) -> Range<usize> {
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
    fn apply(&mut self, op: Operator, range: Range<usize>, linewise: bool, reg: Option<char>, shifts: usize, visual: bool) {
        let (la, lb) = (line_of(&self.text, range.start), line_of(&self.text, range.end));
        let lines = line_range(&self.text, la).start..line_range(&self.text, lb).end;
        let _ = self.cursor - line_start(&self.text, self.cursor);
        self.cursor = range.start;
        if op != Operator::Yank
            && let Some(c) = &mut self.change
            && c.cursor.is_none()
        {
            c.cursor = Some(self.cursor);
        }
        match op {
            Operator::Yank => {
                let text = if linewise { self.text[lines].to_owned() } else { self.text[range.clone()].to_owned() };
                self.write_register(reg, text, linewise, true);
                self.cursor = if linewise && visual { line_range(&self.text, la).start.max(range.start.min(self.cursor)) } else { range.start };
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
                    self.cursor = if self.options.startofline { self.first_non_blank_of(line) } else { self.line_landing(line) };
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
                    let indent = if self.options.autoindent { indent_of(&self.text, lines.start).to_owned() } else { String::new() };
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

    fn shift_line(&mut self, line: usize, right: bool, times: usize) {
        let r = line_range(&self.text, line);
        if r.is_empty() {
            return;
        }
        let fnb = first_non_blank(&self.text, r.start);
        let ts = self.options.tabstop;
        let width = display_col(&self.text, fnb, ts);
        let sw = self.options.shiftwidth.max(1);
        // Without `shiftround`, the indent moves by whole shiftwidths from where it is.
        let new = if right { width + sw * times } else { width.saturating_sub(sw * times) };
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

    fn put(&mut self, reg: Option<char>, n: usize, before: bool, after: bool) {
        let Some(r) = self.read_register(reg) else { return };
        if r.linewise {
            let block = vec![r.text.as_str(); n].join("\n");
            let line = line_of(&self.text, self.cursor);
            let (at, ins, first) = if before {
                let at = line_start(&self.text, self.cursor);
                (at, format!("{block}\n"), at)
            } else {
                let at = line_end(&self.text, self.cursor);
                (at, format!("\n{block}"), at + 1)
            };
            self.replace(at..at, &ins);
            let _ = line;
            self.cursor = clamp_normal(&self.text, first_non_blank(&self.text, first));
            if after {
                // `gp`: the line after the new ones.
                let l = line_of(&self.text, first) + n * (r.text.matches('\n').count() + 1);
                self.cursor = line_range(&self.text, l.min(line_count(&self.text) - 1)).start;
            }
        } else {
            let text = r.text.repeat(n);
            let at = if before || line_start(&self.text, self.cursor) == line_end(&self.text, self.cursor) {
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
    fn join(&mut self, line: usize, count: usize, spaces: bool) {
        let mut cursor = self.cursor;
        for _ in 0..count {
            let r = line_range(&self.text, line);
            if r.end >= self.text.len() {
                break;
            }
            let next = line_range(&self.text, line + 1);
            let body_start = if spaces { first_non_blank(&self.text, next.start) } else { next.start };
            let body_empty = body_start == next.end;
            let body_paren = self.text[body_start..next.end].starts_with(')');
            let cur_blank_end = self.text[r.clone()].ends_with([' ', '\t']);
            let sep = if !spaces || body_empty || body_paren {
                ""
            } else if cur_blank_end {
                ""
            } else if r.is_empty() {
                ""
            } else {
                " "
            };
            // Trailing blanks on the current line stay; Vim removes none of them.
            let join_at = r.end;
            self.replace(join_at..body_start, sep);
            cursor = if sep.is_empty() {
                if body_empty { prev_char(&self.text, join_at).max(line_start(&self.text, join_at)) } else { join_at }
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

    fn replace_chars(&mut self, c: char, n: usize) {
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

    fn increment(&mut self, by: i64) {
        let (ls, le) = (line_start(&self.text, self.cursor), line_end(&self.text, self.cursor));
        let line = &self.text[ls..le];
        let col = self.cursor - ls;
        let b = line.as_bytes();
        // The number under or after the cursor.
        let mut i = col;
        while i > 0 && b[i - 1].is_ascii_hexdigit() && !(i < b.len() && !b[i].is_ascii_hexdigit() && !b[i].is_ascii_digit()) {
            i -= 1;
            if !b[i].is_ascii_digit() && !(i + 1 < b.len() && b[i] == b'x') {
                i += 1;
                break;
            }
        }
        let mut start = (i..b.len()).find(|&k| b[k].is_ascii_digit());
        let Some(mut s0) = start.take() else { return };
        // Hex `0x..`.
        let hex_at = |k: usize| k + 1 < b.len() && b[k] == b'0' && (b[k + 1] == b'x' || b[k + 1] == b'X') && k + 2 < b.len() && b[k + 2].is_ascii_hexdigit();
        if s0 >= 1 && hex_at(s0 - 1) {
            s0 -= 1;
        }
        if hex_at(s0) {
            let mut e = s0 + 2;
            while e < b.len() && b[e].is_ascii_hexdigit() {
                e += 1;
            }
            let digits = &line[s0 + 2..e];
            let v = i64::from_str_radix(digits, 16).unwrap_or(0).wrapping_add(by);
            let upper = digits.chars().any(|c| c.is_ascii_uppercase());
            let mut out = if upper { format!("{:X}", v) } else { format!("{:x}", v) };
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
        let Ok(v) = line[start..e].parse::<i64>() else { return };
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

    fn undo_step(&mut self, undo: bool) {
        let Some(step) = (if undo { self.undo.pop() } else { self.redo.pop() }) else { return };
        let (from, to) = if undo { (step.after.clone(), step.before.text.clone()) } else { (step.before.text.clone(), step.after.clone()) };
        self.text = to;
        // The first changed line, and how many lines of the restored text changed.
        let a: Vec<&str> = from.split('\n').collect();
        let b: Vec<&str> = self.text.split('\n').collect();
        let top = a.iter().zip(&b).take_while(|(x, y)| x == y).count().min(step.before.top.unwrap_or(usize::MAX));
        let tail = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count().min(a.len().min(b.len()) - top);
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
        if undo { self.redo.push(step) } else { self.undo.push(step) }
    }

    fn repeat(&mut self, count: Option<usize>) {
        let Some(mut r) = self.last_change.clone() else { return };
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
        if count.is_some() {
            if let Some(l) = &mut self.last_change {
                l.cmd.count = count;
            }
        }
    }

    // ---- Insert and Replace mode ----

    fn insert_key(&mut self, key: Key) -> bool {
        let handled = self.insert_key_inner(key);
        if handled
            && key != Key::Esc
            && let Some(s) = &mut self.insert
        {
            s.typed.push(key);
        }
        handled
    }

    fn insert_key_inner(&mut self, key: Key) -> bool {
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
                    while p > ls && is_blank(char_at(&self.text, prev_char(&self.text, p)).unwrap()) {
                        p = prev_char(&self.text, p);
                    }
                    if p > ls {
                        let k = class(char_at(&self.text, prev_char(&self.text, p)).unwrap(), false);
                        while p > ls && class(char_at(&self.text, prev_char(&self.text, p)).unwrap(), false) == k {
                            p = prev_char(&self.text, p);
                        }
                    }
                    let start = self.insert.as_ref().map_or(0, |s| s.start);
                    if start > p && start < self.cursor && line_of(&self.text, start) == line_of(&self.text, self.cursor) {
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
                let target = if key == Key::Up { line.checked_sub(1) } else { (line + 1 < line_count(&self.text)).then_some(line + 1) };
                if let Some(t) = target {
                    let col = display_col(&self.text, self.cursor, self.options.tabstop);
                    let start = line_range(&self.text, t).start;
                    self.cursor = pos_at_col(&self.text, start, col, self.options.tabstop, true);
                }
            }
            Key::Home => self.cursor = line_start(&self.text, self.cursor),
            Key::End => self.cursor = line_end(&self.text, self.cursor),
            _ => return false,
        }
        true
    }

    fn type_char(&mut self, c: char, replace: bool) {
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
    fn drop_auto_indent(&mut self) {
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

    fn newline(&mut self) {
        let indent = if self.options.autoindent { indent_of(&self.text, self.cursor).to_owned() } else { String::new() };
        let indent = indent[..indent.len().min(self.cursor - line_start(&self.text, self.cursor))].to_owned();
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

    fn backspace(&mut self, replace: bool) {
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

    fn finish_insert(&mut self) {
        let Some(sess) = self.insert.clone() else {
            self.mode = Mode::Normal;
            return;
        };
        // The count: type it all again.
        if sess.count > 1 && !self.replaying_typed() {
            let typed = sess.typed.clone();
            for _ in 1..sess.count {
                if sess.lines {
                    self.drop_auto_indent();
                    let indent = if self.options.autoindent { indent_of(&self.text, self.cursor).to_owned() } else { String::new() };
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

    fn replaying_typed(&self) -> bool {
        false
    }

    // ---- Visual mode ----

    fn visual_range(&self) -> Range<usize> {
        let (a, b) = (self.anchor.min(self.cursor), self.anchor.max(self.cursor));
        if self.mode == Mode::VisualLine {
            let start = line_start(&self.text, a);
            let end = line_end(&self.text, b);
            start..end
        } else {
            let end = if b < self.text.len() { next_char(&self.text, b) } else { b };
            a..end
        }
    }

    fn leave_visual(&mut self) {
        self.last_visual = Some((self.anchor, self.cursor, self.mode));
        self.mode = Mode::Normal;
    }

    fn visual(&mut self, reg: Option<char>, count: Option<usize>, action: parse::VisualAction) {
        use parse::VisualAction as V;
        let n = count.unwrap_or(1).max(1);
        let linewise = self.mode == Mode::VisualLine;
        let changes = matches!(
            action,
            V::Op(_) | V::DeleteLines | V::ChangeLines | V::Put { .. } | V::Join { .. } | V::ReplaceChar(_) | V::Increment { .. }
        ) && action != V::Op(Operator::Yank);
        if changes && !self.replaying {
            let r = self.visual_range();
            let (la, lb) = (line_of(&self.text, r.start), line_of(&self.text, r.end));
            let cols = if la == lb {
                self.text[r.clone()].chars().count()
            } else {
                self.anchor.max(self.cursor) - line_start(&self.text, self.anchor.max(self.cursor))
            };
            let again = Action::VisualAgain { action, line: linewise, lines: lb - la + 1, cols };
            self.recording = Some(Repeat { cmd: Command { register: reg, count, action: again }, typed: Vec::new() });
        }
        self.visual_inner(reg, count, action, n, linewise);
        if !self.mode.is_typing()
            && let Some(r) = self.recording.take()
        {
            self.last_change = Some(r);
        }
    }

    fn visual_inner(&mut self, reg: Option<char>, count: Option<usize>, action: parse::VisualAction, n: usize, linewise: bool) {
        use parse::VisualAction as V;
        match action {
            V::Move(m) => {
                if let Some(l) = self.motion(m, count, false) {
                    self.cursor = l.pos;
                    self.apply_want(&l);
                }
            }
            V::Object { obj: obj @ parse::Object::Word { .. }, inner } if self.anchor != self.cursor && self.cursor >= self.anchor => {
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
                    if sel.linewise {
                        self.mode = Mode::VisualLine;
                        self.cursor = line_start(&self.text, self.cursor);
                    } else if matches!(obj, parse::Object::Pair(..) | parse::Object::Quote(_) | parse::Object::Word { .. }) {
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
                let shifts = if matches!(op, Operator::Indent | Operator::Outdent) { n } else { 1 };
                let start = range.start;
                self.apply(op, range, linewise, reg, shifts, true);
                if !linewise && matches!(op, Operator::Yank | Operator::ToggleCase | Operator::Lower | Operator::Upper) {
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
                let (la, lb) = (line_of(&self.text, range.start), line_of(&self.text, range.end));
                if linewise {
                    let old = self.text[range.clone()].to_owned();
                    if !keep {
                        self.write_register(None, old, true, false);
                    }
                    let body = if r.linewise { r.text.clone() } else { r.text.clone() };
                    self.replace(range.clone(), &body);
                    self.cursor = clamp_normal(&self.text, first_non_blank(&self.text, range.start));
                    let _ = (la, lb);
                } else {
                    let old = self.text[range.clone()].to_owned();
                    if !keep {
                        self.write_register(None, old, false, false);
                    }
                    if r.linewise {
                        let ins = format!("\n{}\n", r.text);
                        self.replace(range.clone(), &ins);
                        self.cursor = clamp_normal(&self.text, first_non_blank(&self.text, range.start + 1));
                    } else {
                        self.replace(range.clone(), &r.text);
                        self.cursor = clamp_normal(&self.text, prev_char(&self.text, range.start + r.text.len()).max(range.start));
                    }
                }
                self.set_want();
                self.end_change();
            }
            V::Join { spaces } => {
                let range = self.visual_range();
                let (la, lb) = (line_of(&self.text, range.start), line_of(&self.text, range.end));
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
                let new: String = self.text[range.clone()].chars().map(|ch| if ch == '\n' { ch } else { c }).collect();
                self.replace(range.clone(), &new);
                self.cursor = clamp_normal(&self.text, range.start);
                self.end_change();
            }
            V::Increment { by } => {
                let range = self.visual_range();
                let (la, lb) = (line_of(&self.text, range.start), line_of(&self.text, range.end));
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
