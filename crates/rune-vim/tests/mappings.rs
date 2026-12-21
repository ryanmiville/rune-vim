//! User mappings: each case is checked against its written answer, and against Neovim with the
//! same mappings when `nvim` is installed.

// Only part of the client is used here.
#[allow(dead_code)]
mod nvim;

use nvim::Nvim;
use rune_vim::{Key, Keymap, Mode, Vim};

/// Mappings (as Vim commands, for Neovim), text and result (`|` marks the cursor), keys, and the mode they end in.
const CASES: &[(&str, &str, &str, &str, &str)] = &[
    ("map gl $", "|one two", "gl", "one tw|o", "n"),
    ("map gl $", "|one two three", "wdgl", "one| ", "n"),
    ("map gl $", "|one two", "vgld", "|", "n"),
    // Built-in `g` commands, and `gl`'s own prefix, still work.
    ("map gl $", "one\n|two", "gg", "|one\ntwo", "n"),
    ("map gl $", "|one two", "gUiw", "|ONE two", "n"),
    ("map gl $", "one| two", "dge", "on|two", "n"),
    // `nmap` leaves operators and Visual mode alone.
    ("nmap L $", "|one two", "L", "one tw|o", "n"),
    ("nmap w $", "|one two", "dw", "|two", "n"),
    ("omap w $", "|one two", "wdw", "one| ", "n"),
    ("xmap w $", "|one two", "vwd", "|", "n"),
    // Not where Vim reads the key itself: after `f` and `r`, or a count's 0.
    ("map o $", "|one two", "fo", "one tw|o", "n"),
    ("map x $", "|one two", "rx", "|xne two", "n"),
    ("map 0 $", "|abcdefghijklmn", "10l", "abcdefghij|klmn", "n"),
    ("map 0 ^", "  one| two", "0", "  |one two", "n"),
    // After a count or a register.
    ("map J 2j", "|a\nb\nc\nd", "J", "a\nb\n|c\nd", "n"),
    ("map H b", "one two three| x", "2H", "one |two three x", "n"),
    ("nmap Q yy", "|a\nb", "\"aQj\"ap", "a\nb\n|a", "n"),
    // The right side is built in, so keys can swap.
    ("noremap j k\nnoremap k j", "|a\nb\nc", "kkj", "a\n|b\nc", "n"),
    // Insert mode.
    ("imap jk <Esc>", "|x", "ihijkx", "h|x", "n"),
    ("imap jk <Esc>", "|x", "ijjkx", "|x", "n"),
    ("imap jk <Esc>", "|x", "ijab", "jab|x", "i"),
    ("inoremap jjk <Esc>", "|x", "iajjjk", "a|jx", "n"),
    ("inoremap jk <Esc>", "|x\ny", "Aajkj.", "xa\ny|a", "n"),
    ("inoremap <C-e> <End>", "|x y", "ia<C-e>b", "ax yb|", "i"),
    // A key that does something itself, starting a longer mapping.
    ("nnoremap ss dd", "|one\ntwo", "ss", "|two", "n"),
    ("nnoremap ss dd", "|one\ntwo", "sa", "a|ne\ntwo", "i"),
    ("nnoremap <Space>d \"_dd", "yy|\ntwo", "yy<Space>dp", "two\n|yy", "n"),
    ("nnoremap <Space> <Nop>\nnnoremap <Space>l $", "|one", "<Space>l", "on|e", "n"),
    ("nnoremap <Space> <Nop>\nnnoremap <Space>l $", "|one", "<Space>x", "|ne", "n"),
    ("nnoremap a $\nnnoremap abc dd\nnnoremap b 0", "o|ne", "abx", "|ne", "n"),
    // Undo and `.` after a mapping.
    ("nnoremap <CR> o<Esc>", "|a\nb", "<CR>u", "|a\nb", "n"),
    ("nnoremap X dw", "|a b c d", "X.", "|c d", "n"),
    ("nnoremap Q xxx", "|abcdef", "Qu", "|abcdef", "n"),
    ("nnoremap Q xixy<Esc>", "|abcdef", "Qu", "|abcdef", "n"),
    ("nnoremap Q xxx", "|abcdefgh", "xQuu", "|abcdefgh", "n"),
];

fn split(marked: &str) -> (String, usize) {
    (marked.replacen('|', "", 1), marked.find('|').unwrap())
}

/// Vim's `map` lines as the TOML that says the same.
fn toml(maps: &str) -> String {
    let mut out = String::new();
    for line in maps.lines() {
        let mut words = line.splitn(3, ' ');
        let command = words.next().unwrap().replace("nore", "");
        let modes = match command.as_str() {
            "map" => "",
            "nmap" => "modes = \"normal\"\n",
            "xmap" => "modes = [\"visual\"]\n",
            "omap" => "modes = [\"operator\"]\n",
            "imap" => "modes = [\"insert\"]\n",
            other => panic!("{other}"),
        };
        let (from, to) = (words.next().unwrap(), words.next().unwrap());
        out += &format!("[[keys]]\n{modes}'{from}' = '{to}'\n");
    }
    out
}

fn engine(maps: &str, text: &str, keys: &str) -> (String, String) {
    let (text, cursor) = split(text);
    let (keymap, problems) = Keymap::parse(&toml(maps));
    assert_eq!(problems, [], "{maps}");
    let mut vim = Vim::new(text);
    vim.set_cursor(cursor);
    vim.set_keymap(keymap);
    vim.feed_all(&Key::parse(keys));
    let mut out = vim.text().to_owned();
    out.insert(vim.cursor(), '|');
    let mode = match vim.mode() {
        Mode::Normal => "n",
        Mode::Insert => "i",
        Mode::Replace => "R",
        Mode::Visual => "v",
        Mode::VisualLine => "V",
    };
    (out, mode.to_owned())
}

fn neovim(maps: &str, text: &str, keys: &str) -> Option<(String, String)> {
    let mut nvim = Nvim::start()?;
    let (text, cursor) = split(text);
    nvim.load(&text, cursor);
    nvim.command("set timeoutlen=50");
    for line in maps.lines() {
        // Ours never remap the right side.
        let line = if line.contains("noremap") { line.to_owned() } else { line.replacen("map", "noremap", 1) };
        nvim.command(&line);
    }
    nvim.request("nvim_input", vec![keys.into()]);
    std::thread::sleep(std::time::Duration::from_millis(80));
    let s = nvim.state();
    let mut out = s.lines.join("\n");
    let at: usize = s.lines[..s.cursor.0].iter().map(|l| l.len() + 1).sum();
    out.insert(at + s.cursor.1, '|');
    Some((out, s.mode))
}

#[test]
fn mappings() {
    let mut failures = String::new();
    for &(maps, text, keys, want, mode) in CASES {
        let want = (want.to_owned(), mode.to_owned());
        let ours = engine(maps, text, keys);
        let theirs = neovim(maps, text, keys);
        if ours != want || theirs.as_ref().is_some_and(|t| *t != want) {
            failures += &format!("\n{maps:?} on {text:?}, {keys:?}\n  want {want:?}\n  ours {ours:?}\n  nvim {theirs:?}");
        }
    }
    assert!(failures.is_empty(), "{failures}");
}

#[test]
fn config_file() {
    let source = r#"# comment
theme = "dark"
[[keys]]
gl = "$"
"<" = '<<'
g.x = "x"
"<F5>" = "dd"
Q = ":w<CR>"
gq = 3
gz = ""

[[keys]]
modes = ["normal", "visual"]
"<C-e>" = '"_dd'
gl = "0"
[[keys]]
modes = ["normal", "vusual"]
x = "y"
[[keys]]
modes = "insert"
jk = "<Esc>"
jj = <Esc>
kj = "<Esc>"
"#;
    let (map, problems) = Keymap::parse(source);
    let mut shown: Vec<_> = map
        .mappings()
        .iter()
        .map(|m| format!("{}: {} {}", m.modes, rune_vim::notation(&m.from), rune_vim::notation(&m.to)))
        .collect();
    shown.sort();
    let text: Vec<_> = problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        [
            "Insert: jk <Esc>",
            "Insert: kj <Esc>",
            "Normal, Visual, Operator-pending: <lt> <lt><lt>",
            "Normal, Visual: <C-e> \"_dd",
            "Normal, Visual: gl 0",
            "Operator-pending: gl $",
        ],
        "{text:#?}"
    );
    let lines: Vec<_> = problems.iter().map(|p| p.line).collect();
    assert_eq!(lines, [2, 6, 7, 8, 9, 10, 17, 22], "{text:#?}");
    println!("{text:#?}");
    // A broken header doesn't put its keys in the block above, nor do broken modes.
    for broken in ["[[keys]", "[[keys]]\nmodes = [normal]", "[[keys]]\nmodes = [\"normal\""] {
        let (map, problems) = Keymap::parse(&format!(
            "[[keys]]\nmodes = \"insert\"\njk = \"<Esc>\"\n{broken}\ngl = \"$\"\n[[keys]]\ngh = \"^\"\n"
        ));
        let from: Vec<_> = map.mappings().iter().map(|m| rune_vim::notation(&m.from)).collect();
        assert!(!problems.is_empty() && !from.contains(&"gl".to_owned()), "{broken}: {from:?} {problems:?}");
        println!("{broken:?}: {from:?} {problems:?}");
    }
    for shape in ["[keys]\ngl = \"$\"", "keys = [3]"] {
        assert_eq!(Keymap::parse(shape).1.len(), 1, "{shape}");
    }
}

/// Keys that wait on a mapping are in effect meanwhile, and settling keeps them.
#[test]
fn settle() {
    let (keymap, _) = Keymap::parse(&toml("imap jk <Esc>\nmap gl $"));
    let mut vim = Vim::new("abc");
    vim.set_keymap(keymap);
    vim.feed_all(&Key::parse("ij"));
    assert_eq!((vim.text(), vim.could_map()), ("jabc", true));
    vim.settle();
    vim.feed_all(&Key::parse("k<Esc>"));
    assert_eq!(vim.text(), "jkabc");
    vim.feed_all(&Key::parse("g"));
    assert_eq!((rune_vim::notation(vim.pending()).as_str(), vim.could_map()), ("g", false));
}
