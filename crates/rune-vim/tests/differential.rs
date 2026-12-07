//! Runs every case in `cases.txt` through the engine and through Neovim, and compares the text,
//! mode, cursor, Visual anchor and unnamed register.
//!
//! Neovim's answers are kept in `golden.txt`, so the suite runs without Neovim installed. With
//! `nvim` on the path (or `RUNE_VIM_NVIM` naming one), the answers come from Neovim itself;
//! `UPDATE_GOLDEN=1` writes them back to `golden.txt`.

mod nvim;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use nvim::{Nvim, State};
use rune_vim::{Key, Mode, Vim};

struct Case {
    /// The line as written in `cases.txt`, which keys the golden file.
    source: String,
    text: String,
    cursor: usize,
    keys: String,
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// `text<TAB>keys` per line; `|` marks the cursor (first one only), `\n` and `\t` escape.
fn cases() -> Vec<Case> {
    let src = std::fs::read_to_string(dir().join("cases.txt")).unwrap();
    src.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (text, keys) = l
                .split_once('\t')
                .unwrap_or_else(|| panic!("no tab in case: {l}"));
            let text = unescape(text);
            let cursor = text.find('|').unwrap_or(0);
            let text = text.replacen('|', "", 1);
            Case {
                source: l.to_owned(),
                text,
                cursor,
                keys: keys.to_owned(),
            }
        })
        .collect()
}

fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::Normal => "n",
        Mode::Insert => "i",
        Mode::Replace => "R",
        Mode::Visual => "v",
        Mode::VisualLine => "V",
    }
}

fn engine(case: &Case) -> State {
    let mut vim = Vim::new(case.text.clone());
    vim.set_cursor(case.cursor);
    vim.feed_all(&Key::parse(&case.keys));
    let text = vim.text();
    let pos = |p: usize| {
        let line = text[..p].matches('\n').count();
        (line, p - text[..p].rfind('\n').map_or(0, |i| i + 1))
    };
    let reg = vim.register('"').cloned().unwrap_or_default();
    let mode = if !vim.pending().is_empty() && vim.mode() == Mode::Normal {
        "no"
    } else {
        mode_name(vim.mode())
    };
    State {
        lines: text.split('\n').map(str::to_owned).collect(),
        mode: mode.to_owned(),
        cursor: vim.line_col(),
        anchor: vim.anchor().map(pos),
        register: (reg.text, reg.linewise),
    }
}

fn encode(s: &State) -> String {
    let anchor = s.anchor.map_or("-".to_owned(), |(l, c)| format!("{l},{c}"));
    format!(
        "{}\t{}\t{},{}\t{}\t{}\t{}",
        escape(&s.lines.join("\n")),
        s.mode,
        s.cursor.0,
        s.cursor.1,
        anchor,
        escape(&s.register.0),
        s.register.1 as u8
    )
}

fn decode(line: &str) -> State {
    let f: Vec<&str> = line.split('\t').collect();
    let pair = |s: &str| {
        let (a, b) = s.split_once(',').unwrap();
        (a.parse().unwrap(), b.parse().unwrap())
    };
    State {
        lines: unescape(f[0]).split('\n').map(str::to_owned).collect(),
        mode: f[1].to_owned(),
        cursor: pair(f[2]),
        anchor: (f[3] != "-").then(|| pair(f[3])),
        register: (unescape(f[4]), f[5] == "1"),
    }
}

fn golden() -> HashMap<String, State> {
    let Ok(src) = std::fs::read_to_string(dir().join("golden.txt")) else {
        return HashMap::new();
    };
    let lines: Vec<&str> = src.lines().collect();
    lines
        .chunks(2)
        .filter(|c| c.len() == 2)
        .map(|c| (c[0].to_owned(), decode(c[1])))
        .collect()
}

fn show(s: &State) -> String {
    format!(
        "mode {} cursor {:?} anchor {:?} reg {:?}\n      {:?}",
        s.mode, s.cursor, s.anchor, s.register, s.lines
    )
}

#[test]
fn matches_neovim() {
    let cases = cases();
    let have_nvim = Nvim::start().is_some();
    let gold = golden();
    let mut answers = Vec::new();
    let mut failures = String::new();
    let mut failed = 0;
    for case in &cases {
        if std::env::var_os("TRACE").is_some() {
            eprintln!("case {:?}", case.source);
        }
        // A fresh Neovim per case: registers, `.` and the last Visual area are global to it.
        let want = match have_nvim.then(|| Nvim::start().unwrap()) {
            Some(mut n) => {
                n.load(&case.text, case.cursor);
                assert!(
                    n.input(&case.keys),
                    "nvim waits for more keys after {:?}",
                    case.source
                );
                n.state()
            }
            None => match gold.get(&case.source) {
                Some(s) => s.clone(),
                None => panic!(
                    "no golden answer for {:?}: run with nvim installed and UPDATE_GOLDEN=1",
                    case.source
                ),
            },
        };
        answers.push((case.source.clone(), want.clone()));
        let got = engine(case);
        if got != want {
            failed += 1;
            let _ = writeln!(
                failures,
                "\n{:?} keys {:?}\n  nvim {}\n  ours {}",
                case.text,
                case.keys,
                show(&want),
                show(&got)
            );
        }
    }
    if have_nvim && std::env::var_os("UPDATE_GOLDEN").is_some() {
        let mut out = String::new();
        for (src, s) in &answers {
            let _ = writeln!(out, "{src}\n{}", encode(s));
        }
        std::fs::write(dir().join("golden.txt"), out).unwrap();
    }
    assert!(
        failed == 0,
        "{failed} of {} cases differ from Neovim:{failures}",
        cases.len()
    );
}
