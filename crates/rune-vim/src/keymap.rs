//! The user's own key mappings, written as in a vimrc (`map gl $`): [`Keymap::parse`] reads
//! them, and [`crate::Vim::set_keymap`] puts them in front of the built-in commands.

use std::fmt;

use crate::keys::{Key, notation};

/// Which modes a mapping works in, as Vim groups them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MapModes {
    pub normal: bool,
    /// Visual and Visual Line.
    pub visual: bool,
    /// After an operator (`d`, `gU`), where a motion or text object goes.
    pub operator: bool,
    /// Insert and Replace.
    pub insert: bool,
}

/// What the next key is for, which decides the mappings that apply to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MapMode {
    Normal,
    Visual,
    Operator,
    Insert,
}

impl MapModes {
    fn has(self, m: MapMode) -> bool {
        match m {
            MapMode::Normal => self.normal,
            MapMode::Visual => self.visual,
            MapMode::Operator => self.operator,
            MapMode::Insert => self.insert,
        }
    }

    fn without(self, o: MapModes) -> MapModes {
        MapModes {
            normal: self.normal && !o.normal,
            visual: self.visual && !o.visual,
            operator: self.operator && !o.operator,
            insert: self.insert && !o.insert,
        }
    }
}

/// The modes by name, for showing a mapping (`Normal, Visual`).
impl fmt::Display for MapModes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [
            (self.normal, "Normal"),
            (self.visual, "Visual"),
            (self.operator, "Operator-pending"),
            (self.insert, "Insert"),
        ];
        let on: Vec<_> = names.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
        f.write_str(&on.join(", "))
    }
}

/// Typing `from` does what typing `to` does. `to` means the built-in commands: mappings aren't
/// looked up in it (Vim's `noremap`), so two mappings can swap keys and none can loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub modes: MapModes,
    pub from: Vec<Key>,
    /// Empty for `<Nop>`.
    pub to: Vec<Key>,
}

/// A line that couldn't be used, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// From 1.
    pub line: usize,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    mappings: Vec<Mapping>,
}

impl Keymap {
    /// Reads mappings in vimrc syntax, one per line. Bad lines are skipped and reported; the
    /// others still work.
    ///
    /// `map` is for Normal, Visual and Operator-pending mode; `nmap`, `xmap` (or `vmap`),
    /// `omap` and `imap` for one of them, and `map!` is `imap`. The `noremap` spellings mean
    /// the same ([`Mapping`]). A line starting with `"` is a comment.
    ///
    /// ```
    /// use rune_vim::{Key, Keymap, Vim};
    ///
    /// let (keymap, problems) = Keymap::parse("\" End of line\nmap gl $\nimap jk <Esc>");
    /// assert!(problems.is_empty());
    /// let mut vim = Vim::new("hello world");
    /// vim.set_keymap(keymap);
    /// vim.feed_all(&Key::parse("wdgl"));
    /// assert_eq!(vim.text(), "hello ");
    /// ```
    pub fn parse(source: &str) -> (Keymap, Vec<Problem>) {
        let mut map = Keymap::default();
        let mut problems = Vec::new();
        for (i, line) in source.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('"') {
                continue;
            }
            match parse_line(line) {
                Ok(m) => map.add(m),
                Err(message) => problems.push(Problem { line: i + 1, message }),
            }
        }
        (map, problems)
    }

    /// Adds a mapping, in place of any for the same keys in the same modes.
    pub fn add(&mut self, new: Mapping) {
        for m in &mut self.mappings {
            if m.from == new.from {
                m.modes = m.modes.without(new.modes);
            }
        }
        self.mappings.retain(|m| m.modes != MapModes::default());
        self.mappings.push(new);
    }

    pub fn mappings(&self) -> &[Mapping] {
        &self.mappings
    }

    /// What exactly `keys` are mapped to.
    pub(crate) fn get(&self, mode: MapMode, keys: &[Key]) -> Option<&[Key]> {
        self.mappings
            .iter()
            .find(|m| m.modes.has(mode) && m.from == keys)
            .map(|m| m.to.as_slice())
    }

    /// Whether a longer mapping starts with `keys`.
    pub(crate) fn continues(&self, mode: MapMode, keys: &[Key]) -> bool {
        self.mappings
            .iter()
            .any(|m| m.modes.has(mode) && m.from.len() > keys.len() && m.from.starts_with(keys))
    }
}

fn modes_of(command: &str) -> Option<MapModes> {
    let none = MapModes::default();
    Some(match command {
        "map" | "noremap" => MapModes { normal: true, visual: true, operator: true, ..none },
        "nmap" | "nnoremap" => MapModes { normal: true, ..none },
        "xmap" | "xnoremap" | "vmap" | "vnoremap" => MapModes { visual: true, ..none },
        "omap" | "onoremap" => MapModes { operator: true, ..none },
        "imap" | "inoremap" | "map!" | "noremap!" => MapModes { insert: true, ..none },
        _ => return None,
    })
}

fn parse_line(line: &str) -> Result<Mapping, String> {
    let word = |s: &str| -> (String, String) {
        let (a, b) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
        (a.to_owned(), b.trim_start().to_owned())
    };
    let (command, mut rest) = word(line);
    let modes = modes_of(&command)
        .ok_or_else(|| format!("“{command}” isn't a mapping command (map, nmap, xmap, omap, imap)"))?;
    let from = loop {
        let (w, r) = word(&rest);
        rest = r;
        match w.to_ascii_lowercase().as_str() {
            // Nothing to be silent about, and mappings never wait on a buffer's own.
            "<silent>" | "<nowait>" | "<unique>" | "<buffer>" => {}
            "<expr>" | "<script>" => return Err(format!("{w} mappings aren't supported")),
            _ => break w,
        }
    };
    if from.is_empty() || rest.is_empty() {
        return Err(format!("write it as `{command} <keys> <what they do>`"));
    }
    let to = if rest.eq_ignore_ascii_case("<nop>") {
        Vec::new()
    } else {
        parse_keys(&rest)?
    };
    if !modes.insert && to.first() == Some(&Key::Char(':')) {
        return Err(format!("`{}`: `:` commands aren't supported", notation(&to)));
    }
    Ok(Mapping { modes, from: parse_keys(&from)?, to })
}

/// [`Key::parse`], refusing a `<…>` that reads like a key's name but isn't one.
fn parse_keys(s: &str) -> Result<Vec<Key>, String> {
    let mut rest = s;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(end) = rest.find('>')
            && rest.starts_with(|c: char| c.is_ascii_alphabetic())
            && !rest[..end].contains(|c: char| c.is_whitespace() || c == '<')
        {
            let name = format!("<{}>", &rest[..end]);
            if Key::parse(&name).len() != 1 {
                return Err(format!("{name} isn't a key rune-vim knows"));
            }
            rest = &rest[end + 1..];
        }
    }
    Ok(Key::parse(s))
}
