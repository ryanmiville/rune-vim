//! Turns pending keys into a command: `["x][count]` then a motion, an operator with its target,
//! or a simple command. Parsing is retried on the whole pending sequence after each key, so the
//! grammar is plain functions rather than a hand-written state machine.

use crate::keys::Key;
use crate::view::Place;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    /// `<BS>` in Normal mode: left, wrapping to the previous line.
    BackWrap,
    /// `<Space>` in Normal mode: right, wrapping to the next line.
    SpaceWrap,
    WordFwd {
        big: bool,
    },
    WordBack {
        big: bool,
    },
    WordEnd {
        big: bool,
    },
    WordEndBack {
        big: bool,
    },
    LineStart,
    FirstNonBlank,
    LineEnd,
    LastNonBlank,
    Column,
    /// `G`: the count's line, else the last.
    GotoLine,
    /// `gg`: the count's line, else the first.
    FirstLine,
    NextLineStart,
    PrevLineStart,
    /// `_`: first non-blank, count - 1 lines down.
    CurrentLine,
    Find {
        c: char,
        fwd: bool,
        till: bool,
    },
    RepeatFind {
        reverse: bool,
    },
    ParaFwd,
    ParaBack,
    /// `)` and `(`
    SentenceFwd,
    SentenceBack,
    MatchPair,
    /// `/` and `?`: the text typed is the engine's last search by the time this runs.
    Search {
        fwd: bool,
    },
    /// `n` and `N`
    SearchNext {
        reverse: bool,
    },
    /// `*` and `#`, or with `part` `g*` and `g#`: the word under the cursor, whole or not.
    SearchWord {
        fwd: bool,
        part: bool,
    },
    /// `` `a ``, or with `line` `'a`.
    Mark {
        name: char,
        line: bool,
    },
    /// `H`, `M`, `L`
    ViewLine(Place),
    /// `gj` and `gk`: rows on screen, where a wrapped line has several.
    RowDown,
    RowUp,
    /// `g0` and `g$`
    RowStart,
    RowEnd,
}

/// Commands that move the view, the cursor following.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// `<C-d>` and `<C-u>`
    Half { down: bool },
    /// `<C-f>` and `<C-b>`
    Page { down: bool },
    /// `<C-e>` and `<C-y>`
    Line { down: bool },
    /// `zt`, `zz`, `zb`; with `indent` (`z<CR>`, `z.`, `z-`) also to the first non-blank.
    Cursor { at: Place, indent: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Object {
    Word { big: bool },
    Quote(char),
    Pair(char, char),
    Paragraph,
    Sentence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
    ToggleCase,
    Lower,
    Upper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Motion(Motion),
    Object {
        obj: Object,
        inner: bool,
    },
    /// The doubled operator (`dd`, `yy`, `>>`): count lines.
    Lines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Insert {
    /// `i`
    Before,
    /// `a`
    After,
    /// `I`
    LineStart,
    /// `A`
    LineEnd,
    /// `gI`
    Column0,
    /// `gi`: where Insert mode last ended.
    Last,
    /// `o`
    Below,
    /// `O`
    Above,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Move(Motion),
    Scroll(Scroll),
    /// `m`
    SetMark(char),
    Op {
        op: Operator,
        target: Target,
    },
    Insert(Insert),
    /// `R`
    Replace,
    /// `x` (`fwd`) and `X`
    DeleteChar {
        fwd: bool,
    },
    /// `s`
    Substitute,
    /// `S`
    SubstituteLine,
    /// `D`
    DeleteToEnd,
    /// `C`
    ChangeToEnd,
    /// `Y` (Neovim's default: to the end of the line)
    YankToEnd,
    Put {
        before: bool,
        after: bool,
    },
    Join {
        spaces: bool,
    },
    ReplaceChar(char),
    /// `~`
    ToggleCaseChar,
    Undo,
    Redo,
    Repeat,
    Visual {
        line: bool,
    },
    /// `gv`
    Reselect,
    /// `<C-a>` and `<C-x>`
    Increment {
        by: i64,
    },
    /// `<Esc>` in Normal mode: nothing.
    Cancel,
    /// `.` after a Visual-mode change: the same change over an area of the same size.
    VisualAgain {
        action: VisualAction,
        line: bool,
        lines: usize,
        cols: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub register: Option<char>,
    /// The count typed before the command, times the one before an operator's motion.
    pub count: Option<usize>,
    pub action: Action,
}

impl Command {
    pub fn count1(&self) -> usize {
        self.count.unwrap_or(1).max(1)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parse<T> {
    Done(T),
    More,
    Invalid,
}

use Parse::*;

macro_rules! next {
    ($keys:expr, $i:expr) => {{
        match $keys.get(*$i) {
            Some(k) => {
                *$i += 1;
                *k
            }
            None => return More,
        }
    }};
}

fn parse_register(keys: &[Key], i: &mut usize) -> Parse<Option<char>> {
    if keys.get(*i) != Some(&Key::Char('"')) {
        return Done(None);
    }
    *i += 1;
    match next!(keys, i) {
        Key::Char(c) if c.is_ascii_alphanumeric() || "\"-_+*".contains(c) => Done(Some(c)),
        _ => Invalid,
    }
}

fn parse_count(keys: &[Key], i: &mut usize) -> Option<usize> {
    let mut n: Option<usize> = None;
    while let Some(Key::Char(c)) = keys.get(*i) {
        let Some(d) = c.to_digit(10) else { break };
        if d == 0 && n.is_none() {
            break;
        }
        n = Some(n.unwrap_or(0).saturating_mul(10).saturating_add(d as usize));
        *i += 1;
    }
    n
}

/// A motion starting at `keys[*i]`. `first` is that key, already consumed.
fn parse_motion(first: Key, keys: &[Key], i: &mut usize) -> Parse<Motion> {
    use Motion::*;
    Done(match first {
        Key::Char('h') | Key::Left | Key::Ctrl('h') => Left,
        Key::Char('l') | Key::Right => Right,
        Key::Char('k') | Key::Up | Key::Ctrl('p') => Up,
        Key::Char('j') | Key::Down | Key::Ctrl('j') | Key::Ctrl('n') => Down,
        Key::Backspace => BackWrap,
        Key::Char(' ') => SpaceWrap,
        Key::Char('w') => WordFwd { big: false },
        Key::Char('W') => WordFwd { big: true },
        Key::Char('b') | Key::AltLeft => WordBack { big: false },
        Key::Char('B') => WordBack { big: true },
        Key::Char('e') | Key::AltRight => WordEnd { big: false },
        Key::Char('E') => WordEnd { big: true },
        Key::Char('0') | Key::Home | Key::CmdLeft => LineStart,
        Key::Char('^') => FirstNonBlank,
        Key::Char('$') | Key::End | Key::CmdRight => LineEnd,
        Key::Char('|') => Column,
        Key::Char('G') | Key::CmdDown => GotoLine,
        Key::Char('+') | Key::Enter | Key::Ctrl('m') => NextLineStart,
        Key::Char('-') => PrevLineStart,
        Key::Char('_') => CurrentLine,
        Key::Char(';') => RepeatFind { reverse: false },
        Key::Char(',') => RepeatFind { reverse: true },
        Key::Char('}') | Key::AltDown => ParaFwd,
        Key::Char('{') | Key::AltUp => ParaBack,
        Key::Char('%') => MatchPair,
        Key::Char(')') => SentenceFwd,
        Key::Char('(') => SentenceBack,
        Key::Char(c @ ('/' | '?')) => loop {
            if next!(keys, i) == Key::Enter {
                break Search { fwd: c == '/' };
            }
        },
        Key::Char('n') => SearchNext { reverse: false },
        Key::Char('N') => SearchNext { reverse: true },
        Key::Char(c @ ('*' | '#')) => SearchWord { fwd: c == '*', part: false },
        Key::Char(c @ ('\'' | '`')) => match next!(keys, i) {
            Key::Char(name) if name.is_ascii_lowercase() || "'`.^<>".contains(name) => Mark { name, line: c == '\'' },
            _ => return Invalid,
        },
        Key::Char('H') => ViewLine(Place::Top),
        Key::Char('M') => ViewLine(Place::Middle),
        Key::Char('L') => ViewLine(Place::Bottom),
        Key::Char(f @ ('f' | 'F' | 't' | 'T')) => match next!(keys, i) {
            Key::Char(c) => Find {
                c,
                fwd: f.is_lowercase(),
                till: f == 't' || f == 'T',
            },
            Key::Tab => Find {
                c: '\t',
                fwd: f.is_lowercase(),
                till: f == 't' || f == 'T',
            },
            _ => return Invalid,
        },
        Key::CmdUp => FirstLine,
        Key::Char('g') => match next!(keys, i) {
            Key::Char('g') => FirstLine,
            Key::Char('e') => WordEndBack { big: false },
            Key::Char('E') => WordEndBack { big: true },
            Key::Char('_') => LastNonBlank,
            Key::Char('0') | Key::Home => RowStart,
            Key::Char('$') | Key::End => RowEnd,
            Key::Char('j') | Key::Down => RowDown,
            Key::Char('k') | Key::Up => RowUp,
            Key::Char(c @ ('*' | '#')) => SearchWord { fwd: c == '*', part: true },
            _ => return Invalid,
        },
        _ => return Invalid,
    })
}

fn parse_object(keys: &[Key], i: &mut usize) -> Parse<Object> {
    use Object::*;
    Done(match next!(keys, i) {
        Key::Char('w') => Word { big: false },
        Key::Char('W') => Word { big: true },
        Key::Char('p') => Paragraph,
        Key::Char('s') => Sentence,
        Key::Char(q @ ('"' | '\'' | '`')) => Quote(q),
        Key::Char('(' | ')' | 'b') => Pair('(', ')'),
        Key::Char('[' | ']') => Pair('[', ']'),
        Key::Char('{' | '}' | 'B') => Pair('{', '}'),
        Key::Char('<' | '>') => Pair('<', '>'),
        _ => return Invalid,
    })
}

fn multiply(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(1).saturating_mul(b.unwrap_or(1))),
    }
}

/// An operator's key(s): `d`, `c`, `y`, `>`, `<`, `g~`, `gu`, `gU`. `first` is consumed.
fn operator_of(first: Key, keys: &[Key], i: &mut usize) -> Parse<Option<Operator>> {
    use Operator::*;
    Done(Some(match first {
        Key::Char('d') => Delete,
        Key::Char('c') => Change,
        Key::Char('y') => Yank,
        Key::Char('>') => Indent,
        Key::Char('<') => Outdent,
        Key::Char('g') => match keys.get(*i) {
            None => return More,
            Some(Key::Char('~')) => ToggleCase,
            Some(Key::Char('u')) => Lower,
            Some(Key::Char('U')) => Upper,
            Some(_) => return Done(None),
        },
        _ => return Done(None),
    }))
}

/// `<C-d>` and the other keys that scroll, which Normal and Visual mode share. `None` when
/// `first` isn't one.
fn parse_scroll(first: Key, keys: &[Key], i: &mut usize) -> Parse<Option<Scroll>> {
    use Scroll::*;
    let place = |at, indent| Cursor { at, indent };
    Done(Some(match first {
        Key::Ctrl('d') => Half { down: true },
        Key::Ctrl('u') => Half { down: false },
        Key::Ctrl('f') | Key::PageDown => Page { down: true },
        Key::Ctrl('b') | Key::PageUp => Page { down: false },
        Key::Ctrl('e') => Line { down: true },
        Key::Ctrl('y') => Line { down: false },
        Key::Char('z') => match next!(keys, i) {
            Key::Char('t') => place(Place::Top, false),
            Key::Char('z') => place(Place::Middle, false),
            Key::Char('b') => place(Place::Bottom, false),
            Key::Enter => place(Place::Top, true),
            Key::Char('.') => place(Place::Middle, true),
            Key::Char('-') => place(Place::Bottom, true),
            _ => return Invalid,
        },
        _ => return Done(None),
    }))
}

/// Where the text of a `/` or `?` search starts in `keys`, once one is being typed: after a
/// register, counts and an operator.
pub fn search_text(keys: &[Key]) -> Option<usize> {
    let mut i = 0;
    let Done(_) = parse_register(keys, &mut i) else { return None };
    parse_count(keys, &mut i);
    let first = *keys.get(i)?;
    let mut j = i + 1;
    if let Done(Some(_)) = operator_of(first, keys, &mut j) {
        i = if first == Key::Char('g') { j + 1 } else { j };
        parse_count(keys, &mut i);
    }
    matches!(keys.get(i)?, Key::Char('/' | '?')).then_some(i + 1)
}

/// The key that, typed after `op`, makes it act on whole lines (`dd`, `g~~`, `gUU`).
fn line_key(op: Operator) -> char {
    match op {
        Operator::Delete => 'd',
        Operator::Change => 'c',
        Operator::Yank => 'y',
        Operator::Indent => '>',
        Operator::Outdent => '<',
        Operator::ToggleCase => '~',
        Operator::Lower => 'u',
        Operator::Upper => 'U',
    }
}

pub fn parse_normal(keys: &[Key]) -> Parse<(Command, usize)> {
    let mut i = 0;
    let register = match parse_register(keys, &mut i) {
        Done(r) => r,
        More => return More,
        Invalid => return Invalid,
    };
    let count = parse_count(keys, &mut i);
    let first = next!(keys, &mut i);
    let before = i;
    match operator_of(first, keys, &mut i) {
        More => return More,
        Invalid => return Invalid,
        Done(Some(op)) => {
            if first == Key::Char('g') {
                i += 1;
            }
            let count2 = parse_count(keys, &mut i);
            let count = multiply(count, count2);
            let k = next!(keys, &mut i);
            let target = match k {
                Key::Char(c) if c == line_key(op) => Target::Lines,
                // `g~g~`, `gugu`, `gUgU`
                Key::Char('g')
                    if first == Key::Char('g') && keys.get(i) == Some(&Key::Char(line_key(op))) =>
                {
                    i += 1;
                    Target::Lines
                }
                Key::Char('g') if first == Key::Char('g') && keys.get(i).is_none() => return More,
                Key::Char(io @ ('i' | 'a')) => match parse_object(keys, &mut i) {
                    Done(obj) => Target::Object {
                        obj,
                        inner: io == 'i',
                    },
                    More => return More,
                    Invalid => return Invalid,
                },
                Key::Esc => {
                    return Done((
                        Command {
                            register,
                            count,
                            action: Action::Cancel,
                        },
                        i,
                    ));
                }
                k => match parse_motion(k, keys, &mut i) {
                    Done(m) => Target::Motion(m),
                    More => return More,
                    Invalid => return Invalid,
                },
            };
            return Done((
                Command {
                    register,
                    count,
                    action: Action::Op { op, target },
                },
                i,
            ));
        }
        Done(None) => i = before,
    }
    match parse_scroll(first, keys, &mut i) {
        Done(None) => {}
        Done(Some(s)) => {
            let action = Action::Scroll(s);
            return Done((Command { register, count, action }, i));
        }
        More => return More,
        Invalid => return Invalid,
    }
    use Action::*;
    let action = match first {
        Key::Char('m') => match next!(keys, &mut i) {
            Key::Char(c) if c.is_ascii_lowercase() || "'`".contains(c) => SetMark(c),
            _ => Cancel,
        },
        Key::Char('i') => Insert(self::Insert::Before),
        Key::Char('a') => Insert(self::Insert::After),
        Key::Char('I') => Insert(self::Insert::LineStart),
        Key::Char('A') => Insert(self::Insert::LineEnd),
        Key::Char('o') => Insert(self::Insert::Below),
        Key::Char('O') => Insert(self::Insert::Above),
        Key::Char('R') => Replace,
        Key::Char('x') | Key::Delete => DeleteChar { fwd: true },
        Key::Char('X') => DeleteChar { fwd: false },
        Key::Char('s') => Substitute,
        Key::Char('S') => SubstituteLine,
        Key::Char('D') => DeleteToEnd,
        Key::Char('C') => ChangeToEnd,
        Key::Char('Y') => YankToEnd,
        Key::Char('p') => Put {
            before: false,
            after: false,
        },
        Key::Char('P') => Put {
            before: true,
            after: false,
        },
        Key::Char('J') => Join { spaces: true },
        Key::Char('~') => ToggleCaseChar,
        Key::Char('u') => Undo,
        Key::Ctrl('r') => Redo,
        Key::Char('.') => Repeat,
        Key::Char('v') => Visual { line: false },
        Key::Char('V') => Visual { line: true },
        Key::Ctrl('a') => Increment { by: 1 },
        Key::Ctrl('x') => Increment { by: -1 },
        Key::Esc => Cancel,
        Key::Char('r') => match next!(keys, &mut i) {
            Key::Char(c) => ReplaceChar(c),
            Key::Enter => ReplaceChar('\n'),
            Key::Tab => ReplaceChar('\t'),
            _ => Cancel,
        },
        // Macros aren't supported: `q{reg}` and `@{reg}` take their key and do nothing.
        Key::Char('q' | '@') => {
            next!(keys, &mut i);
            Cancel
        }
        Key::Char('g') => match keys.get(i) {
            None => return More,
            Some(Key::Char('J')) => {
                i += 1;
                Join { spaces: false }
            }
            Some(Key::Char('v')) => {
                i += 1;
                Reselect
            }
            Some(Key::Char('i')) => {
                i += 1;
                Insert(self::Insert::Last)
            }
            Some(Key::Char('I')) => {
                i += 1;
                Insert(self::Insert::Column0)
            }
            Some(Key::Char(c @ ('p' | 'P'))) => {
                let before = *c == 'P';
                i += 1;
                Put {
                    before,
                    after: true,
                }
            }
            _ => match parse_motion(first, keys, &mut i) {
                Done(m) => Move(m),
                More => return More,
                Invalid => return Invalid,
            },
        },
        k => match parse_motion(k, keys, &mut i) {
            Done(m) => Move(m),
            More => return More,
            Invalid => return Invalid,
        },
    };
    Done((
        Command {
            register,
            count,
            action,
        },
        i,
    ))
}

/// Commands in Visual mode. Operators act on the selection at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualAction {
    Move(Motion),
    Scroll(Scroll),
    /// `m`
    SetMark(char),
    Object {
        obj: Object,
        inner: bool,
    },
    Op(Operator),
    /// `x` and `X`/`D` act like `d` (the latter linewise).
    DeleteLines,
    ChangeLines,
    YankLines,
    /// `p`, or with `keep` `P`, which leaves the unnamed register as it was.
    Put {
        keep: bool,
    },
    Join {
        spaces: bool,
    },
    ReplaceChar(char),
    /// `o`
    SwapEnds,
    /// `v` / `V`: switch kind, or leave when already that kind.
    Switch {
        line: bool,
    },
    Exit,
    Increment {
        by: i64,
    },
}

pub fn parse_visual(keys: &[Key]) -> Parse<(Option<char>, Option<usize>, VisualAction, usize)> {
    let mut i = 0;
    let register = match parse_register(keys, &mut i) {
        Done(r) => r,
        More => return More,
        Invalid => return Invalid,
    };
    let count = parse_count(keys, &mut i);
    let first = next!(keys, &mut i);
    match parse_scroll(first, keys, &mut i) {
        Done(None) => {}
        Done(Some(s)) => return Done((register, count, VisualAction::Scroll(s), i)),
        More => return More,
        Invalid => return Invalid,
    }
    use VisualAction::*;
    let action = match first {
        Key::Char('m') => match next!(keys, &mut i) {
            Key::Char(c) if c.is_ascii_lowercase() || "'`".contains(c) => SetMark(c),
            _ => Exit,
        },
        Key::Char('d' | 'x') | Key::Delete => Op(Operator::Delete),
        Key::Char('c' | 's') => Op(Operator::Change),
        Key::Char('y') => Op(Operator::Yank),
        Key::Char('>') => Op(Operator::Indent),
        Key::Char('<') => Op(Operator::Outdent),
        Key::Char('~') => Op(Operator::ToggleCase),
        Key::Char('u') => Op(Operator::Lower),
        Key::Char('U') => Op(Operator::Upper),
        Key::Char('X' | 'D') => DeleteLines,
        Key::Char('C' | 'S' | 'R') => ChangeLines,
        Key::Char('Y') => YankLines,
        Key::Char('p') => Put { keep: false },
        Key::Char('P') => Put { keep: true },
        Key::Char('J') => Join { spaces: true },
        Key::Char('o' | 'O') => SwapEnds,
        Key::Char('v') => Switch { line: false },
        Key::Char('V') => Switch { line: true },
        Key::Esc | Key::Ctrl('c') => Exit,
        Key::Ctrl('a') => Increment { by: 1 },
        Key::Ctrl('x') => Increment { by: -1 },
        Key::Char('r') => match next!(keys, &mut i) {
            Key::Char(c) => ReplaceChar(c),
            Key::Enter => ReplaceChar('\n'),
            _ => Exit,
        },
        Key::Char(io @ ('i' | 'a')) => match parse_object(keys, &mut i) {
            Done(obj) => Object {
                obj,
                inner: io == 'i',
            },
            More => return More,
            Invalid => return Invalid,
        },
        Key::Char('g') => match keys.get(i) {
            None => return More,
            Some(Key::Char('J')) => {
                i += 1;
                Join { spaces: false }
            }
            Some(Key::Char('~')) => {
                i += 1;
                Op(Operator::ToggleCase)
            }
            Some(Key::Char('u')) => {
                i += 1;
                Op(Operator::Lower)
            }
            Some(Key::Char('U')) => {
                i += 1;
                Op(Operator::Upper)
            }
            _ => match parse_motion(first, keys, &mut i) {
                Done(m) => Move(m),
                More => return More,
                Invalid => return Invalid,
            },
        },
        k => match parse_motion(k, keys, &mut i) {
            Done(m) => Move(m),
            More => return More,
            Invalid => return Invalid,
        },
    };
    Done((register, count, action, i))
}

/// What the next key is, after `keys` of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Awaiting {
    /// A command, a motion or an operator (perhaps after a register and count).
    Command,
    /// An operator's motion or text object.
    Target,
    /// The rest of a command: the char for `f`, the second key after `g`.
    Argument,
}

pub fn awaiting(keys: &[Key], visual: bool) -> Awaiting {
    let mut i = 0;
    if !matches!(parse_register(keys, &mut i), Done(_)) {
        return Awaiting::Argument;
    }
    parse_count(keys, &mut i);
    let Some(&first) = keys.get(i) else {
        return Awaiting::Command;
    };
    i += 1;
    if !visual && matches!(operator_of(first, keys, &mut i), Done(Some(_))) {
        if first == Key::Char('g') {
            i += 1;
        }
        parse_count(keys, &mut i);
        if i == keys.len() {
            return Awaiting::Target;
        }
    }
    Awaiting::Argument
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Parse<(Command, usize)> {
        parse_normal(&Key::parse(s))
    }

    #[test]
    fn grammar() {
        assert_eq!(p("d"), More);
        assert_eq!(p("2d3"), More);
        let Done((c, n)) = p("2d3w") else { panic!() };
        assert_eq!(n, 4);
        assert_eq!(c.count, Some(6));
        assert_eq!(
            c.action,
            Action::Op {
                op: Operator::Delete,
                target: Target::Motion(Motion::WordFwd { big: false })
            }
        );
        let Done((c, _)) = p("\"ayy") else { panic!() };
        assert_eq!(c.register, Some('a'));
        assert_eq!(
            c.action,
            Action::Op {
                op: Operator::Yank,
                target: Target::Lines
            }
        );
        let Done((c, _)) = p("gUiw") else { panic!() };
        assert_eq!(
            c.action,
            Action::Op {
                op: Operator::Upper,
                target: Target::Object {
                    obj: Object::Word { big: false },
                    inner: true
                }
            }
        );
        let Done((c, _)) = p("gUU") else { panic!() };
        assert_eq!(
            c.action,
            Action::Op {
                op: Operator::Upper,
                target: Target::Lines
            }
        );
        let Done((c, _)) = p("g~g~") else { panic!() };
        assert_eq!(
            c.action,
            Action::Op {
                op: Operator::ToggleCase,
                target: Target::Lines
            }
        );
        assert_eq!(p("df"), More);
        let Done((c, _)) = p("0") else { panic!() };
        assert_eq!(c.action, Action::Move(Motion::LineStart));
        let Done((c, _)) = p("10j") else { panic!() };
        assert_eq!(c.count, Some(10));
        assert_eq!(p("Q"), Invalid);
    }
}
