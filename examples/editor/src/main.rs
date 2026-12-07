//! One text field with Vim keybindings, and a status line showing the mode and any half-typed
//! command. `cargo run -p editor`; `-- --snap editor.png` draws it headless.

use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, TextStyle, col, row, text};
use rune_vim::{Mode, VimField, notation};

struct State {
    field: VimField,
}

const SAMPLE: &str = "fn main() {\n    let greeting = \"hello, world\";\n    println!(\"{greeting}\");\n}\n\nTry: dw, ciw, 3j, Vjd, u, <C-r>, ., \"ayy\"ap, gUiw";

impl Default for State {
    fn default() -> Self {
        State {
            field: VimField::new(SAMPLE),
        }
    }
}

fn mode_label(m: Mode) -> &'static str {
    match m {
        Mode::Normal => "NORMAL",
        Mode::Insert => "INSERT",
        Mode::Replace => "REPLACE",
        Mode::Visual => "VISUAL",
        Mode::VisualLine => "VISUAL LINE",
    }
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let font = TextStyle::new(14.0, 400.0).mono();
    let field = s
        .field
        .view(font, |s: &mut State| &mut s.field)
        .key("editor")
        .w_full()
        .grow(1.0)
        .padding(12.0)
        .radius(8.0)
        .fill(t.card)
        .color(t.text)
        .autofocus();
    let vim = s.field.vim();
    let (line, column) = vim.line_col();
    let status = row()
        .key("status")
        .w_full()
        .justify_between()
        .child(
            text(mode_label(vim.mode()))
                .key("mode")
                .font(type_::LABEL)
                .color(tok::accent(0, true)),
        )
        .child(
            text(notation(vim.pending()))
                .key("pending")
                .font(font)
                .color(t.text_secondary),
        )
        .child(
            text(format!("{}:{}", line + 1, column + 1))
                .key("pos")
                .font(font)
                .color(t.text_secondary),
        );
    col()
        .w_full()
        .h_full()
        .padding(16.0)
        .gap(8.0)
        .fill(t.bg)
        .child(field)
        .child(status)
}

fn main() {
    rune::run(AppSpec::new(
        "Vim editor",
        (640.0, 420.0),
        State::default,
        view,
    ));
}
