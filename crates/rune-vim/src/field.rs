//! Vim keybindings on a Rune `text_input`: [`VimField`] keeps a [`Vim`] engine and the field's
//! `TextEdit` in step, and [`VimField::view`] builds the field with its key handler and a block
//! cursor outside Insert mode.

use std::rc::Rc;
use std::time::{Duration, Instant};

use rune::{CaretStyle, Color, El, KeyEvent, TextEdit, TextStyle, Tx, text_input};

use crate::keymap::Keymap;
use crate::keys::Key;
use crate::scroll::{self, Lens, Viewport};
use crate::shared::shared_keymap;
use crate::text::{line_end, next_char};
use crate::view::ViewRow;
use crate::vim::{Mode, Vim};

/// A text field's state with Vim keybindings: put one in your app's state and build it with
/// [`VimField::view`].
///
/// ```no_run
/// use rune::{Cx, El, TextStyle};
/// use rune_vim::VimField;
///
/// struct App { note: VimField }
///
/// fn view(s: &App, _: &mut Cx<App>) -> El {
///     s.note.view(TextStyle::new(14.0, 400.0).mono(), |s: &mut App| &mut s.note)
/// }
/// ```
pub struct VimField {
    vim: Vim,
    edit: TextEdit,
    look: Look,
    decor: Option<Decor>,
    /// The selection as the field took it: Rune moves an end off a concealed range, so it can
    /// differ from the engine's.
    placed: (usize, usize),
    /// Counts changes to the field's text, for [`Decor::made_for`].
    rev: u64,
    pub(crate) viewport: Option<Viewport>,
    /// The engine's request being answered from the layout ([`crate::scroll`]).
    pub(crate) answering: Option<u64>,
    mappings: Mappings,
    last_key: Option<Instant>,
}

/// Where the field's key mappings come from.
enum Mappings {
    /// The file every rune-vim app shares ([`crate::config_path`]), followed as it changes.
    Shared,
    /// The app's own ([`VimField::with_keymap`]).
    Own,
}

/// How long after a key the next can still complete a mapping with it: Vim's `timeoutlen`.
const MAP_TIMEOUT: Duration = Duration::from_secs(1);

/// An app's display transforms for the field ([`VimField::with_decorate`]): concealed ranges,
/// replacement text, inline marks and line blocks on the `TextEdit`, derived from the engine's
/// text and cursor. Rerun when the text changes or the cursor leaves its line, so a live
/// Markdown preview can show the cursor's line as source and the rest rendered.
pub type Decorate = Rc<dyn Fn(&mut TextEdit, &Vim)>;

struct Decor {
    decorate: Decorate,
    /// The text revision and cursor line the transforms were last made for.
    made_for: Option<(u64, usize)>,
}

/// How the field shows the cursor and selection in each mode.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// The Normal-mode block cursor's colour, drawn over the char under the cursor. The block
    /// takes that char's own width from the text layout, so it fits any font.
    pub block: Color,
    /// Visual mode's selection colour.
    pub selection: Color,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            block: Color::WHITE.alpha(0.55),
            selection: Color::WHITE.alpha(0.25),
        }
    }
}

impl VimField {
    pub fn new(text: impl Into<String>) -> VimField {
        let text = text.into();
        let mut f = VimField {
            vim: Vim::new(text.clone()),
            edit: TextEdit::new(text),
            look: Look::default(),
            decor: None,
            placed: (0, 0),
            rev: 0,
            viewport: None,
            answering: None,
            mappings: Mappings::Shared,
            last_key: None,
        };
        f.push_to_edit();
        f
    }

    pub fn with_look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    /// Names the scroll viewport around the field (the key of the element with `.scroll(..)`),
    /// which `<C-d>`, `zz` and the rest scroll. `inset` is how much of its top and bottom the
    /// cursor's row keeps clear of, for bars drawn over it. Without one, those keys only move
    /// the cursor, over the field's own height.
    pub fn with_viewport(mut self, key: impl Into<Rc<str>>, inset: [f32; 2]) -> Self {
        self.viewport = Some(Viewport { key: key.into(), inset });
        self
    }

    /// The app's own key mappings, in place of the user's shared ones ([`crate::config_path`]),
    /// which a field uses otherwise. `Keymap::default()` is none at all.
    pub fn with_keymap(mut self, keymap: Keymap) -> Self {
        self.mappings = Mappings::Own;
        self.vim.set_keymap(keymap);
        self
    }

    /// Display transforms: `decorate` runs after every change to the text, and whenever the
    /// cursor moves to another line.
    pub fn with_decorate(mut self, decorate: impl Fn(&mut TextEdit, &Vim) + 'static) -> Self {
        self.decor = Some(Decor { decorate: Rc::new(decorate), made_for: None });
        self.push_to_edit();
        self
    }

    /// Runs the decorator again (after a change it depends on outside the text, a theme).
    pub fn redecorate(&mut self) {
        if let Some(d) = &mut self.decor {
            d.made_for = None;
        }
        self.push_to_edit();
    }

    pub fn vim(&self) -> &Vim {
        &self.vim
    }

    /// The engine, for settings (`vim_mut().options`) or for moving its cursor. Call
    /// [`VimField::sync`] after changing its text or cursor.
    pub fn vim_mut(&mut self) -> &mut Vim {
        &mut self.vim
    }

    pub fn edit(&self) -> &TextEdit {
        &self.edit
    }

    pub fn text(&self) -> &str {
        self.vim.text()
    }

    pub fn mode(&self) -> Mode {
        self.vim.mode()
    }

    /// Applies edits made outside the keyboard ([`Vim::apply_outside`]): the cursor stays with
    /// its text, and the change is its own undo step.
    pub fn apply_outside(&mut self, edits: &[(std::ops::Range<usize>, String)]) {
        self.vim.apply_outside(edits);
        self.push_to_edit();
    }

    /// Replaces the text from the app.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.vim.set_text(text);
        self.push_to_edit();
    }

    /// Shows the engine's text, cursor and selection in the field.
    pub fn sync(&mut self) {
        self.push_to_edit();
    }

    /// [`VimField::feed`] with the layout to go by, so `<C-d>`, `zz` and the like do as when typed.
    /// `key` is the field's own key, and `lens` finds it in the app's state, as for
    /// [`VimField::view`].
    pub fn feed_in_view<S: 'static>(
        s: &mut S,
        keys: &[Key],
        key: impl Into<Rc<str>>,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut VimField + 'static,
        tx: &mut Tx,
    ) {
        let (key, lens): (Rc<str>, Lens<S>) = (key.into(), Rc::new(lens));
        let field = lens(s);
        field.vim.set_has_view(true);
        field.feed(keys);
        field.vim.set_has_view(false);
        if field.vim.view_request().is_some() {
            scroll::settle(s, key, lens, tx);
        } else {
            scroll::reveal(s, &key, &lens, tx);
        }
    }

    /// Runs the command waiting on the view with its answer.
    pub(crate) fn answer(&mut self, id: u64, row: Option<ViewRow>) {
        // The keys typed since may need the view too.
        self.vim.set_has_view(true);
        self.vim.answer_view(id, row);
        self.vim.set_has_view(false);
        self.answering = None;
        self.push_to_edit();
    }

    /// Takes in what changed in the field without a key (a click, a paste from the menu, an
    /// input method's text).
    fn pull_from_edit(&mut self) {
        if self.edit.text != self.vim.text() {
            self.rev += 1;
            self.vim.set_text(self.edit.text.clone());
            self.vim.set_cursor(self.edit.focus);
            self.push_to_edit();
            return;
        }
        if (self.edit.anchor, self.edit.focus) != self.placed {
            // A click moved the caret.
            self.vim.set_cursor(self.edit.focus.min(self.edit.anchor));
            self.push_to_edit();
        }
    }

    /// Where the field's selection should be for the engine's state: the char under the cursor
    /// in Normal mode (drawn as a one-char selection, the block), the Visual area, or the
    /// Insert caret.
    fn shown_selection(&self) -> (usize, usize) {
        let c = self.vim.cursor();
        match self.vim.mode() {
            Mode::Normal if self.on_char() => (c, next_char(self.vim.text(), c)),
            Mode::Visual | Mode::VisualLine => {
                let r = self.vim.selection();
                let anchor = self.vim.anchor().unwrap_or(c);
                if anchor <= c {
                    (r.start, r.end)
                } else {
                    (r.end, r.start)
                }
            }
            _ => (c, c),
        }
    }

    fn push_to_edit(&mut self) {
        let new = self.vim.text();
        if self.edit.text != new {
            // Replace only what changed, so the field keeps its marks and layout elsewhere.
            let old = self.edit.text.as_str();
            let mut a = old
                .bytes()
                .zip(new.bytes())
                .take_while(|(x, y)| x == y)
                .count();
            while !new.is_char_boundary(a) || !old.is_char_boundary(a) {
                a -= 1;
            }
            let max_tail = old.len().min(new.len()) - a;
            let mut t = old
                .bytes()
                .rev()
                .zip(new.bytes().rev())
                .take(max_tail)
                .take_while(|(x, y)| x == y)
                .count();
            while !new.is_char_boundary(new.len() - t) || !old.is_char_boundary(old.len() - t) {
                t -= 1;
            }
            let (old_end, mid) = (old.len() - t, new[a..new.len() - t].to_owned());
            self.edit.set_selection(a, old_end);
            self.edit.insert(&mid);
            self.rev += 1;
        }
        let (anchor, focus) = self.shown_selection();
        self.edit.set_selection(anchor, focus);
        if let Some(d) = &mut self.decor {
            let key = (self.rev, self.vim.line_col().0);
            if d.made_for != Some(key) {
                d.made_for = Some(key);
                (d.decorate)(&mut self.edit, &self.vim);
                // The transforms may have snapped the caret (off a concealed range): put it back.
                self.edit.set_selection(anchor, focus);
            }
        }
        self.placed = (self.edit.anchor, self.edit.focus);
    }

    /// Types keys into the field, through the user's mappings, and shows the result. Returns
    /// whether any meant something.
    pub fn feed(&mut self, keys: &[Key]) -> bool {
        if let Mappings::Shared = self.mappings {
            let keymap = shared_keymap();
            if !Rc::ptr_eq(&keymap, self.vim.keymap()) {
                self.vim.set_keymap(keymap);
            }
        }
        let mut used = false;
        for &k in keys {
            used |= self.vim.feed(k);
        }
        self.push_to_edit();
        used
    }

    /// Handles a key for the focused field. Returns true when the key is used, so the field
    /// doesn't also type it. Outside Insert mode every typing key is used, so none reach the
    /// field; Tab and the platform's shortcut chords (⌘C, ⌘V) pass through. [`VimField::view`]
    /// calls this and then answers a command that waits on the layout; called alone, one such
    /// goes by lines ([`Vim::set_has_view`]).
    pub fn key(&mut self, ev: &KeyEvent) -> bool {
        self.pull_from_edit();
        let typing = self.vim.mode().is_typing();
        let keys = convert(ev);
        if keys.is_empty() {
            return !typing && !is_passthrough(ev);
        }
        let now = Instant::now();
        let late = self.last_key.is_some_and(|t| now.duration_since(t) > MAP_TIMEOUT);
        if late && self.vim.could_map() {
            self.vim.settle();
        }
        self.last_key = Some(now);
        let used = self.feed(&keys);
        used || (!typing && !is_passthrough(ev))
    }

    /// The field: a `text_input` showing this state, with the Vim key handler. `lens` finds
    /// this `VimField` in the app's state.
    pub fn view<S: 'static>(
        &self,
        style: TextStyle,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut VimField + 'static,
    ) -> El {
        let lens: Lens<S> = Rc::new(lens);
        let l2 = lens.clone();
        let l3 = lens.clone();
        let mode = self.vim.mode();
        let mut e = text_input(&self.edit, style)
            .on_edit(move |s: &mut S| &mut l2(s).edit)
            // A click moves the field's caret: move the cursor there and show it as a block.
            .on_input_selection(move |s: &mut S, _| l3(s).pull_from_edit())
            .on_input_key(move |s: &mut S, ev: &KeyEvent, tx| {
                let field = lens(s);
                field.vim.set_has_view(true);
                let used = field.key(ev);
                field.vim.set_has_view(false);
                if let Some(key) = tx.focused_path().map(Rc::from) {
                    scroll::settle(s, key, lens.clone(), tx);
                }
                used
            });
        e = match mode {
            Mode::Insert | Mode::Replace => e,
            // On a char the block is a selection of that char, so it sits exactly over the
            // glyph. A caret, which Rune centres on its position, would hang half a char to
            // the left. On an empty line or past the end there is no char: a bar instead.
            Mode::Normal if self.on_char() => e
                .selection_color(self.look.block)
                .caret_color(Color::TRANSPARENT),
            Mode::Normal => e
                .caret_color(self.look.block)
                .caret_style(CaretStyle {
                    width: 2.0,
                    ..CaretStyle::default()
                })
                .caret_blink(false),
            Mode::Visual | Mode::VisualLine => e
                .selection_color(self.look.selection)
                .caret_color(Color::TRANSPARENT),
        };
        e
    }

    /// Whether the cursor is on a char of its line (not an empty line or the end of the text).
    fn on_char(&self) -> bool {
        let c = self.vim.cursor();
        let t = self.vim.text();
        c < line_end(t, c) && next_char(t, c) <= line_end(t, c)
    }
}

/// Keys Vim leaves to the app even outside Insert mode.
fn is_passthrough(ev: &KeyEvent) -> bool {
    use rune::Key as K;
    match &ev.key {
        K::Tab => true,
        // ⌘ chords on macOS (Ctrl off macOS is Vim's).
        K::Command(_) => !ev.mods.ctrl,
        K::Function(_) | K::Modifier { .. } | K::Media(_) => true,
        _ => false,
    }
}

/// A Rune key event as engine keys (a text event can carry several chars).
fn convert(ev: &KeyEvent) -> Vec<Key> {
    use rune::Key as K;
    let ctrl = ev.mods.ctrl;
    if let Some(k) = text_field_chord(ev) {
        return vec![k];
    }
    match &ev.key {
        K::Text(s) => {
            if ctrl && !ev.mods.alt {
                return s
                    .chars()
                    .next()
                    .map(|c| vec![ctrl_key(c)])
                    .unwrap_or_default();
            }
            s.chars()
                .map(|c| match c {
                    '\u{1b}' => Key::Esc,
                    '\r' | '\n' => Key::Enter,
                    '\t' => Key::Tab,
                    '\u{8}' | '\u{7f}' => Key::Backspace,
                    c if (c as u32) < 0x20 => Key::Ctrl((b'a' + c as u8 - 1) as char),
                    c => Key::Char(c),
                })
                .collect()
        }
        K::Command(c) if ctrl => vec![ctrl_key(*c)],
        K::Escape => vec![Key::Esc],
        K::Enter => vec![Key::Enter],
        K::Backspace => vec![Key::Backspace],
        K::Delete => vec![Key::Delete],
        K::Tab => vec![Key::Tab],
        K::Left => vec![Key::Left],
        K::Right => vec![Key::Right],
        K::Up => vec![Key::Up],
        K::Down => vec![Key::Down],
        K::Home => vec![Key::Home],
        K::End => vec![Key::End],
        K::PageUp => vec![Key::PageUp],
        K::PageDown => vec![Key::PageDown],
        _ => Vec::new(),
    }
}

/// The text-field chords on arrows and deletes: ⌘ (to the ends) and ⌥ (by word) on macOS, and
/// Ctrl (by word) elsewhere, where `cmd` comes with `ctrl`. Shift is ignored: Insert mode has
/// no selection.
fn text_field_chord(ev: &KeyEvent) -> Option<Key> {
    use rune::Key as K;
    let m = ev.mods;
    let mac_cmd = m.cmd && !m.ctrl;
    let word = !mac_cmd && (m.alt || (m.ctrl && !cfg!(target_os = "macos")));
    Some(match (&ev.key, mac_cmd, word) {
        (K::Left, true, _) => Key::CmdLeft,
        (K::Right, true, _) => Key::CmdRight,
        (K::Up, true, _) => Key::CmdUp,
        (K::Down, true, _) => Key::CmdDown,
        (K::Backspace, true, _) => Key::CmdBackspace,
        (K::Left, _, true) => Key::AltLeft,
        (K::Right, _, true) => Key::AltRight,
        (K::Up, _, true) if m.alt => Key::AltUp,
        (K::Down, _, true) if m.alt => Key::AltDown,
        (K::Backspace, _, true) => Key::AltBackspace,
        (K::Delete, _, true) => Key::AltDelete,
        _ => return None,
    })
}

fn ctrl_key(c: char) -> Key {
    let c = c.to_ascii_lowercase();
    if c == '[' { Key::Esc } else { Key::Ctrl(c) }
}
