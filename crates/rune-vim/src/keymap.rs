//! The user's own key mappings, written in TOML (`gl = "$"`): [`Keymap::parse`] reads them, and
//! [`crate::Vim::set_keymap`] puts them in front of the built-in commands.

use std::fmt;

use toml::Spanned;
use toml::de::{DeString, DeTable, DeValue};

use crate::keys::{Key, notation};

/// Which modes a mapping works in. Zed splits Vim's modes the same way for its keymap contexts
/// (`vim_mode == normal`, `visual`, `operator`, `insert`).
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
    /// Everywhere but where keys type text, as Zed's `VimControl` and Vim's `map`: what a motion
    /// wants.
    pub const CONTROL: MapModes =
        MapModes { normal: true, visual: true, operator: true, insert: false };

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
    /// Reads TOML: `[keys]` holds mappings for [`MapModes::CONTROL`], and `[keys.normal]`,
    /// `[keys.visual]`, `[keys.operator]` and `[keys.insert]` those for one mode, which win over
    /// `[keys]` there. A table per mode is Helix's layout; the shared one saves writing a motion
    /// three times. Lines that can't be used are skipped and reported; the others still work.
    ///
    /// ```
    /// use rune_vim::{Key, Keymap, Vim};
    ///
    /// let (keymap, problems) = Keymap::parse(
    ///     r#"
    ///     [keys]
    ///     gl = "$"
    ///
    ///     [keys.insert]
    ///     jk = "<Esc>"
    ///     "#,
    /// );
    /// assert!(problems.is_empty());
    /// let mut vim = Vim::new("hello world");
    /// vim.set_keymap(keymap);
    /// vim.feed_all(&Key::parse("wdgl"));
    /// assert_eq!(vim.text(), "hello ");
    /// ```
    pub fn parse(source: &str) -> (Keymap, Vec<Problem>) {
        let mut map = Keymap::default();
        let line_of = |at: usize| source[..at.min(source.len())].matches('\n').count() + 1;
        // A syntax error costs its own line, not the file.
        let (file, errors) = DeTable::parse_recoverable(source);
        let mut problems: Vec<Problem> = errors
            .iter()
            .map(|e| Problem {
                line: line_of(e.span().map_or(0, |s| s.start)),
                message: e.message().to_owned(),
            })
            .collect();
        problems.dedup_by_key(|p| p.line);
        // The parser guesses at what a broken line meant; it's skipped instead. So is all under a
        // broken `[keys.…]` line, which would join the table before it, in the wrong mode.
        let broken: Vec<usize> = problems.iter().map(|p| p.line).collect();
        let lines: Vec<&str> = source.lines().collect();
        let usable = |at: usize| {
            let line = line_of(at);
            let header = (1..=line).rev().find(|n| lines[n - 1].trim_start().starts_with('['));
            !broken.contains(&line) && header.is_none_or(|h| !broken.contains(&h))
        };
        let mut problem = |at: usize, message: String| {
            let line = line_of(at);
            if !problems.iter().any(|p| p.line == line) {
                problems.push(Problem { line, message });
            }
        };
        for (name, value) in file.get_ref() {
            match value.get_ref() {
                _ if !usable(name.span().start) => {}
                DeValue::Table(keys) if name.get_ref() == "keys" => {
                    map.add_keys(keys, &usable, &mut problem);
                }
                _ if name.get_ref() == "keys" => problem(
                    name.span().start,
                    "write [keys] once, in single brackets, with mappings under it".into(),
                ),
                _ => problem(
                    name.span().start,
                    format!("“{}” isn't a setting: key mappings go under [keys]", name.get_ref()),
                ),
            }
        }
        problems.sort_by_key(|p| p.line);
        (map, problems)
    }

    fn add_keys(
        &mut self,
        keys: &DeTable,
        usable: &impl Fn(usize) -> bool,
        problem: &mut impl FnMut(usize, String),
    ) {
        let (modes, shared): (Vec<_>, Vec<_>) =
            keys.iter().partition(|(_, v)| matches!(v.get_ref(), DeValue::Table(_)));
        let mut add = |modes: MapModes, from: &Spanned<DeString>, to: &Spanned<DeValue>| {
            if !usable(from.span().start) {
                return;
            }
            match parse_mapping(modes, from.get_ref(), to.get_ref()) {
                Ok(m) => self.add(m),
                Err(message) => problem(from.span().start, message),
            }
        };
        // The shared ones first, so that a mode's own replace them wherever they're written.
        for (from, to) in shared {
            add(MapModes::CONTROL, from, to);
        }
        let mut unknown = Vec::new();
        for (name, table) in modes {
            match (mode_named(name.get_ref()), table.get_ref()) {
                (Some(mode), DeValue::Table(table)) => {
                    for (from, to) in table {
                        add(mode, from, to);
                    }
                }
                _ => unknown.push(name),
            }
        }
        for name in unknown.into_iter().filter(|n| usable(n.span().start)) {
            // `g.x = "…"` is a table in TOML too.
            let message = format!(
                "“{name}” isn't a mode (normal, visual, operator, insert); to map keys like {name}.x, put them in quotes",
                name = name.get_ref()
            );
            problem(name.span().start, message);
        }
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

fn mode_named(name: &str) -> Option<MapModes> {
    let none = MapModes::default();
    Some(match name {
        "normal" => MapModes { normal: true, ..none },
        "visual" => MapModes { visual: true, ..none },
        "operator" => MapModes { operator: true, ..none },
        "insert" => MapModes { insert: true, ..none },
        _ => return None,
    })
}

fn parse_mapping(modes: MapModes, from: &str, to: &DeValue) -> Result<Mapping, String> {
    let to = match to {
        DeValue::String(to) => to,
        // `g.x = "…"` is a table in TOML.
        DeValue::Table(_) => return Err(format!("put the keys in quotes: \"{from}.…\" = \"…\"")),
        _ => return Err(format!("what {from} does goes in quotes: {from} = \"…\"")),
    };
    if from.is_empty() || to.is_empty() {
        return Err("no keys between the quotes (\"<Nop>\" turns a key off)".into());
    }
    let to = if to.eq_ignore_ascii_case("<nop>") {
        Vec::new()
    } else {
        parse_keys(to)?
    };
    if !modes.insert && to.first() == Some(&Key::Char(':')) {
        return Err(format!("`{}`: `:` commands aren't supported", notation(&to)));
    }
    Ok(Mapping { modes, from: parse_keys(from)?, to })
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
