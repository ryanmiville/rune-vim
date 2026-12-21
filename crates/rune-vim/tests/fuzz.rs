//! Random key sequences on random text, compared with Neovim. Skipped without `nvim`.
//!
//! `RUNE_VIM_FUZZ=N` sets how many sequences (default 300) and `RUNE_VIM_FUZZ_SEED` the seed.
//! A failure prints the case in `cases.txt` form, to paste there once it's fixed.

mod nvim;

use nvim::{Nvim, State};
use rune_vim::{Key, Mode, Vim};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[(self.next() % xs.len() as u64) as usize]
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const TEXTS: &[&str] = &[
    "fn main() {\n    let x = foo(a, b);\n    if x > 1 {\n        bar(\"hi\");\n    }\n}",
    "the quick brown fox\njumps over\n\nthe lazy dog.",
    "one two three\n  four five\n\n\nsix",
    "a.b(c) [d] {e}\n'f' \"g h\"\n  i_j-k",
    "x\n\ny\n  z",
    "hello",
    "",
];

const MOTIONS: &[&str] = &[
    "h", "j", "k", "l", "w", "W", "b", "B", "e", "E", "ge", "0", "^", "$", "gg", "G", "fo", "Fo",
    "t ", "T ", ";", ",", "}", "{", "%", "+", "-", "_", "<Space>", "<BS>", "2|", "g_",
    ")", "(", "/o<CR>", "?e<CR>", "n", "N", "gj",
];
const OBJECTS: &[&str] = &[
    "iw", "aw", "iW", "i(", "a(", "i\"", "a\"", "ip", "ap", "i{", "a{", "i[", "ib", "is", "as",
];
const OPS: &[&str] = &["d", "c", "y", ">", "<lt>", "gU", "gu", "g~"];
const SIMPLE: &[&str] = &[
    "x", "X", "D", "Y", "p", "P", "J", "gJ", "~", "rz", "u", "<C-r>", ".", "dd", "yy", "cc", "S",
    ">>", "<lt><lt>", "<C-a>", "<C-x>", "gp", "*", "#", "g*",
];
const TYPED: &[&str] = &[
    "ab", "x y", "<CR>", "<BS>", "<C-w>", "(", "<Tab>", "q<CR>  r",
];

fn command(r: &mut Rng) -> String {
    let count = if r.below(5) == 0 {
        format!("{}", 2 + r.below(3))
    } else {
        String::new()
    };
    let reg = if r.below(12) == 0 {
        r.pick(&["\"a", "\"A", "\"_", "\"0", "\"1"]).to_owned()
    } else {
        String::new()
    };
    match r.below(10) {
        0..=2 => format!("{count}{}", r.pick(MOTIONS)),
        3..=4 => {
            let op = r.pick(OPS);
            let target = if r.below(2) == 0 {
                r.pick(MOTIONS)
            } else {
                r.pick(OBJECTS)
            };
            let tail = if op == "c" {
                format!("{}<Esc>", r.pick(TYPED))
            } else {
                String::new()
            };
            format!("{reg}{count}{op}{target}{tail}")
        }
        5 => format!("{reg}{count}{}", r.pick(SIMPLE)),
        6 => format!(
            "{count}{}{}<Esc>",
            r.pick(&["i", "a", "I", "A", "o", "O", "s"]),
            r.pick(TYPED)
        ),
        7 => {
            let v = r.pick(&["v", "V"]);
            let moves: String = (0..1 + r.below(2)).map(|_| r.pick(MOTIONS)).collect();
            let act = r.pick(&[
                "d", "c<Esc>", "y", ">", "J", "U", "~", "p", "P", "x", "rq", "<Esc>", "o<Esc>",
                "iw<Esc>",
            ]);
            format!("{v}{moves}{reg}{act}")
        }
        8 => "u".into(),
        _ => format!("{count}{}", r.pick(SIMPLE)),
    }
}

fn engine(text: &str, cursor: usize, keys: &str) -> State {
    let mut vim = Vim::new(text.to_owned());
    vim.set_cursor(cursor);
    vim.feed_all(&Key::parse(keys));
    let t = vim.text();
    let pos = |p: usize| {
        (
            t[..p].matches('\n').count(),
            p - t[..p].rfind('\n').map_or(0, |i| i + 1),
        )
    };
    let reg = vim.register('"').cloned().unwrap_or_default();
    let mode = match vim.mode() {
        Mode::Normal => "n",
        Mode::Insert => "i",
        Mode::Replace => "R",
        Mode::Visual => "v",
        Mode::VisualLine => "V",
    };
    State {
        lines: t.split('\n').map(str::to_owned).collect(),
        mode: mode.into(),
        cursor: vim.line_col(),
        anchor: vim.anchor().map(pos),
        register: (reg.text, reg.linewise),
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

#[test]
#[ignore = "opt-in: compares random command sequences to nvim; some known differences remain"]
fn fuzz_against_neovim() {
    if Nvim::start().is_none() {
        eprintln!("nvim not found: skipping");
        return;
    }
    let n: usize = std::env::var("RUNE_VIM_FUZZ")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    let seed: u64 = std::env::var("RUNE_VIM_FUZZ_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x5eed);
    let mut r = Rng(seed | 1);
    let mut failures = Vec::new();
    for _ in 0..n {
        let text = r.pick(TEXTS);
        let cursor = if text.is_empty() {
            0
        } else {
            let mut c = r.below(text.len());
            while !text.is_char_boundary(c) {
                c -= 1;
            }
            c
        };
        let keys: String = (0..1 + r.below(4)).map(|_| command(&mut r)).collect();
        if std::env::var_os("TRACE").is_some() {
            eprintln!("case {text:?} {cursor} {keys}");
        }
        // A fresh Neovim each time: its `.`, last Visual area and search state are global.
        let mut nv = Nvim::start().unwrap();
        nv.load(text, cursor);
        if !nv.input(&keys) {
            continue;
        }
        let want = nv.state();
        let got = match std::panic::catch_unwind(|| engine(text, cursor, &keys)) {
            Ok(g) => g,
            Err(_) => {
                let mut t = text.to_owned();
                t.insert(cursor, '|');
                failures.push(format!("{}\t{}\n  PANICKED", escape(&t), keys));
                continue;
            }
        };
        if want != got {
            let mut t = text.to_owned();
            t.insert(cursor, '|');
            failures.push(format!(
                "{}\t{}\n  nvim {:?}\n  ours {:?}",
                escape(&t),
                keys,
                want,
                got
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {n} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
