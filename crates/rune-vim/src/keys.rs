//! The keys the engine understands, and Vim's `<Esc>`-style notation for writing them.

use std::fmt;

/// One key press, independent of any UI toolkit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A printable character, already shifted (`'G'`, `'$'`).
    Char(char),
    /// Control plus a letter or `[`, lower case (`Ctrl('r')`).
    Ctrl(char),
    Esc,
    Enter,
    Backspace,
    Delete,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// The macOS text-field chords, written as MacVim does (`<M-…>` Option, `<D-…>` Command).
    /// Option+arrow moves by word (`<M-Left>`, `<M-Right>`) or paragraph (`<M-Up>`,
    /// `<M-Down>`); Command+arrow to the line's ends (`<D-Left>`, `<D-Right>`) or the text's
    /// (`<D-Up>`, `<D-Down>`). Off macOS, Ctrl+←/→ arrive as the word keys.
    AltLeft,
    AltRight,
    AltUp,
    AltDown,
    /// Option+⌫ and Option+⌦: delete the word before or after the cursor.
    AltBackspace,
    AltDelete,
    CmdLeft,
    CmdRight,
    CmdUp,
    CmdDown,
    /// Command+⌫: delete to the start of the line.
    CmdBackspace,
}

impl Key {
    /// Parses Vim key notation: plain characters, plus `<Esc>`, `<CR>`, `<BS>`, `<Del>`,
    /// `<Tab>`, `<Left>`, `<Right>`, `<Up>`, `<Down>`, `<Home>`, `<End>`, `<PageUp>`, `<PageDown>`, `<Space>`, `<lt>`
    /// `<C-x>`, and the macOS chords `<M-Left>` … `<D-BS>` ([`Key::AltLeft`]). An unrecognised `<...>` is taken literally.
    ///
    /// ```
    /// use rune_vim::Key;
    /// assert_eq!(Key::parse("d2w<Esc>").len(), 4);
    /// assert_eq!(Key::parse("<C-r>"), vec![Key::Ctrl('r')]);
    /// ```
    pub fn parse(notation: &str) -> Vec<Key> {
        let mut keys = Vec::new();
        let mut rest = notation;
        while let Some(c) = rest.chars().next() {
            if c == '<'
                && let Some(end) = rest.find('>')
                && let Some(k) = Self::named(&rest[1..end])
            {
                keys.push(k);
                rest = &rest[end + 1..];
                continue;
            }
            keys.push(Key::Char(c));
            rest = &rest[c.len_utf8()..];
        }
        keys
    }

    fn named(name: &str) -> Option<Key> {
        let lower = name.to_ascii_lowercase();
        if let Some(c) = lower.strip_prefix("c-")
            && c.chars().count() == 1
        {
            let c = c.chars().next()?;
            return Some(if c == '[' { Key::Esc } else { Key::Ctrl(c) });
        }
        Some(match lower.as_str() {
            "esc" => Key::Esc,
            "cr" | "enter" | "return" => Key::Enter,
            "bs" => Key::Backspace,
            "del" => Key::Delete,
            "tab" => Key::Tab,
            "left" => Key::Left,
            "right" => Key::Right,
            "up" => Key::Up,
            "down" => Key::Down,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            "m-left" | "a-left" => Key::AltLeft,
            "m-right" | "a-right" => Key::AltRight,
            "m-up" | "a-up" => Key::AltUp,
            "m-down" | "a-down" => Key::AltDown,
            "m-bs" | "a-bs" => Key::AltBackspace,
            "m-del" | "a-del" => Key::AltDelete,
            "d-left" => Key::CmdLeft,
            "d-right" => Key::CmdRight,
            "d-up" => Key::CmdUp,
            "d-down" => Key::CmdDown,
            "d-bs" => Key::CmdBackspace,
            "space" => Key::Char(' '),
            "lt" => Key::Char('<'),
            "bar" => Key::Char('|'),
            "bslash" => Key::Char('\\'),
            _ => return None,
        })
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Char('<') => f.write_str("<lt>"),
            Key::Char(c) => write!(f, "{c}"),
            Key::Ctrl(c) => write!(f, "<C-{c}>"),
            Key::Esc => f.write_str("<Esc>"),
            Key::Enter => f.write_str("<CR>"),
            Key::Backspace => f.write_str("<BS>"),
            Key::Delete => f.write_str("<Del>"),
            Key::Tab => f.write_str("<Tab>"),
            Key::Left => f.write_str("<Left>"),
            Key::Right => f.write_str("<Right>"),
            Key::Up => f.write_str("<Up>"),
            Key::Down => f.write_str("<Down>"),
            Key::Home => f.write_str("<Home>"),
            Key::End => f.write_str("<End>"),
            Key::PageUp => f.write_str("<PageUp>"),
            Key::PageDown => f.write_str("<PageDown>"),
            Key::AltLeft => f.write_str("<M-Left>"),
            Key::AltRight => f.write_str("<M-Right>"),
            Key::AltUp => f.write_str("<M-Up>"),
            Key::AltDown => f.write_str("<M-Down>"),
            Key::AltBackspace => f.write_str("<M-BS>"),
            Key::AltDelete => f.write_str("<M-Del>"),
            Key::CmdLeft => f.write_str("<D-Left>"),
            Key::CmdRight => f.write_str("<D-Right>"),
            Key::CmdUp => f.write_str("<D-Up>"),
            Key::CmdDown => f.write_str("<D-Down>"),
            Key::CmdBackspace => f.write_str("<D-BS>"),
        }
    }
}

/// Formats keys back into notation that [`Key::parse`] reads.
pub fn notation(keys: &[Key]) -> String {
    keys.iter().map(|k| k.to_string()).collect()
}
