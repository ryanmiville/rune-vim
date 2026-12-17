//! Vim keybindings for text inputs: a toolkit-free engine ([`Vim`]) that owns a buffer and
//! takes [`Key`]s, plus (with the default `rune` feature) the glue for a Rune `text_input`.

#[cfg(feature = "rune")]
mod field;
mod keys;
mod motion;
mod object;
mod parse;
mod text;
mod vim;

#[cfg(feature = "rune")]
pub use field::Decorate;
#[cfg(feature = "rune")]
pub use field::Look;
#[cfg(feature = "rune")]
pub use field::VimField;
pub use keys::Key;
pub use keys::notation;
pub use vim::Clipboard;
pub use vim::Mode;
pub use vim::Options;
pub use vim::Register;
pub use vim::Vim;
