# rune-vim

Vim keybindings for text inputs in [Rune](https://github.com/anomalyco/rune) apps.

The crate has two layers:

- `Vim`, a toolkit-free engine that owns a buffer, a cursor, the mode, registers and undo
  history, and takes keys one at a time. It has no Rune dependency (build with
  `--no-default-features`).
- `VimField` (feature `rune`, on by default), which wraps a Rune `TextEdit` and builds a
  `text_input` with the engine's key handler, a block cursor in Normal mode and a selection in
  Visual mode.

## Use

```rust
use rune::{Cx, El, TextStyle};
use rune_vim::VimField;

struct App { note: VimField }

fn view(s: &App, _: &mut Cx<App>) -> El {
    s.note.view(TextStyle::new(14.0, 400.0).mono(), |s: &mut App| &mut s.note)
}
```

`VimField::vim()` exposes the engine for a status line (`mode()`, `pending()`, `line_col()`).
`Look` sets the block cursor's colour and the Visual selection colour.
`VimField::with_decorate` gives the field display transforms that follow the text and the cursor:
concealed ranges, replacement text, inline marks and line blocks on Rune's `TextEdit`. It reruns
when the text changes or the cursor changes line, which is enough for a live Markdown preview
whose cursor line shows its source (as `ryanmiville/rymi-notes` does).

`VimField::with_viewport` names the scroll viewport the field sits in, which `<C-d>`, `zz` and
the other scrolling keys scroll. They go by where Rune drew each row, so headings, wrapped lines
and pictures between lines count at their real height.

Rune is a git dependency pinned to one `anomalyco/rune` rev (the same one as
`ryanmiville/rycast`). An app that uses this crate must pin that same rev, or Cargo builds two
copies of Rune whose types don't match. Rune vendors its own patched crates at this rev, so no
`[patch.crates-io]` block is needed.

The engine on its own:

```rust
use rune_vim::{Key, Vim};

let mut vim = Vim::new("hello world");
vim.feed_all(&Key::parse("wciwthere<Esc>").unwrap());
assert_eq!(vim.text(), "hello there");
```

## Your own keys

Mappings go in one file, `~/.config/rune-vim/config.toml`, and work in every app that uses
`VimField`:

```toml
# Ends of the line: in Normal and Visual mode, and after an operator (dgl)
[[keys]]
gl = "$"
gh = "^"

# Leave Insert mode
[[keys]]
modes = ["insert"]
jk = "<Esc>"

# Delete without yanking
[[keys]]
modes = ["normal", "visual"]
"<Space>d" = '"_d'
```

Each `[[keys]]` block is for the `modes` it lists, in any combination, as a block of Zed's keymap is
for its context:

| Mode | When | Zed's context |
|---|---|---|
| `normal` | Normal mode | `vim_mode == normal` |
| `visual` | Visual and Visual Line | `vim_mode == visual` |
| `operator` | after an operator, where its motion goes (`d` then `gl`) | `vim_mode == operator` |
| `insert` | Insert and Replace | `vim_mode == insert` |
| no `modes` line | `normal`, `visual` and `operator`: right for motions | `VimControl` |

- Keys are written as in Vim (`<Esc>`, `<CR>`, `<Space>`, `<C-d>`). TOML wants quotes around a key
  that has more than letters, digits, `-` and `_`. Single quotes take everything as it is, which suits
  `'"_dd'`.
- The right side always means the built-in keys, never another mapping (Vim's `noremap`), so keys
  can swap. `"<Nop>"` turns a key off. A later block wins over an earlier one.
- Edits apply within half a second of typing, with no restart. A line that can't be used is
  skipped and printed to stderr; `rune_vim::read_shared()` gives an app the mappings and the
  problems to show.
- Keys that begin a mapping act at once and are taken back if the mapping completes, so `j` has no
  lag with `jk = "<Esc>"`. The rest of a mapping must follow within a second (Vim's `timeoutlen`).
- `$XDG_CONFIG_HOME` is respected, and `RUNE_VIM_CONFIG` names another file (`/dev/null` for none).

An app gets this for free. `VimField::with_keymap` gives a field its own mappings instead. Feed
keys from outside with `VimField::feed`, which applies them too. The engine alone reads no file:
`vim.set_keymap(Keymap::parse(source).0)`.

## What is supported

| Area | Keys |
|---|---|
| Modes | Normal, Insert, Replace (`R`), Visual (`v`), Visual Line (`V`) |
| Motions | `h j k l` `w b e ge W B E gE` `0 ^ $ g_ _ + - <CR>` `gg G` `f F t T ; ,` `%` `{ }` `( )` `gj gk g0 g$` (rows of a wrapped line) `<Left> <Right> <Up> <Down> <Home> <End>` |
| Search | `/ ?` `n N` `* #` `g* g#`, wrapping, as motions too (`d/foo<CR>`): plain text, no patterns. `*` in Visual searches for the selection. `ignorecase` and `smartcase` in `Options` |
| Scrolling | `<C-d> <C-u>` `<C-f> <C-b> <PageDown> <PageUp>` `<C-e> <C-y>`, `zt zz zb` and `z<CR> z. z-`, `H M L`, with counts |
| Marks | `ma`-`mz`, `'a` and `` `a ``, `''` (before the last jump), `'.` `'^` `'<` `'>`; they move with the text |
| Operators | `d c y` `> <` `g~ gu gU ~`, doubled for whole lines (`dd`, `cc`, `>>` ...) |
| Text objects | `iw aw iW aW` `ip ap` `is as`, quotes `i" a" i' a' i\` a\``, pairs `i( a( i[ a[ i{ a{ i< a<` and their aliases `b B` |
| Edits | `x X s S D C Y r J gJ p P gp gP` `~` `<C-a> <C-x>` |
| Insert | `i a I A gI gi o O`, `<BS> <Del> <C-w> <C-u> <Tab> <CR>` with autoindent |
| macOS text-field chords | In Insert: `⌥←/→` by word, `⌥↑/↓` by paragraph, `⌘←/→` line start/end, `⌘↑/↓` text start/end, `⌥⌫ ⌥⌦` delete a word, `⌘⌫` to line start (Ctrl+←/→ by word off macOS). In Normal and Visual the arrows are motions (`b e 0 $ gg G { }`). Notation `<M-Left>`, `<D-Left>`, `<M-BS>`, `<D-BS>` ... |
| Visual | all operators, `o`, `gv`, `p P`, `r`, `J gJ`, `<C-a> <C-x>`, `iw ap i(` ... to grow the selection |
| Counts | before commands and motions, `2d3w` style |
| Repeat | `.` for Normal and Visual changes, with a new count |
| Undo | `u <C-r>`, one step per change, cursor placed as Neovim places it |
| Registers | unnamed, `"a`-`"z` (and `"A` to append), `"0` yank, `"1`-`"9` delete history, `"-` small delete, `"_` black hole, `"+`/`"*` through an optional `Clipboard` |

`Options` defaults: `tabstop=4 shiftwidth=4 expandtab autoindent nostartofline`. The Neovim
tests use the same settings.

Left out on purpose: windows and panes, macros (`q` and `@` are swallowed), `:` commands,
search patterns, the jump list (`<C-o>`), Visual Block mode (`<C-v>`).

## Tests

`tests/differential.rs` runs every case in `tests/cases.txt` (701 of them) through the engine
and through a headless Neovim over its msgpack RPC API, and compares buffer, mode, cursor,
Visual anchor and the unnamed register. Each line of `cases.txt` is `text<TAB>keys`, where `|`
marks the start cursor and `\n` / `\t` are escaped.

Neovim's answers are cached in `tests/golden.txt`, so the test still runs on a machine with no
`nvim`. After adding cases, regenerate it with Neovim installed:

```sh
UPDATE_GOLDEN=1 cargo test -p rune-vim --no-default-features --test differential
```

`tests/mappings.rs` checks user mappings against written answers, and against Neovim when it is
installed.

`tests/fuzz.rs` feeds random command sequences to both and reports differences. It is ignored
by default; run it with `cargo test -p rune-vim --no-default-features --test fuzz -- --ignored`
(`RUNE_VIM_FUZZ=<cases>`, `RUNE_VIM_FUZZ_SEED=<n>`). A few percent of random sequences still
differ, mostly Neovim 0.9 quirks such as `{` on the last line.

## Example

`examples/editor` is one field with a status line:

```sh
cargo run -p editor
cargo run -p editor -- --script examples/editor/scripts/edit.json --snap editor.png  # headless
```

## Credit

The behaviour was checked against Zed's vim mode and Neovim. Zed's code is GPL, so none of it
is copied here; it served only as a reference for which behaviours matter.
