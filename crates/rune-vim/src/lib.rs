//! Vim keybindings for text inputs: a toolkit-free engine ([`Vim`]) that owns a buffer and
//! takes [`Key`]s, plus (with the default `rune` feature) the glue for a Rune `text_input`.

#[cfg(feature = "rune")]
mod field;
mod keymap;
mod keys;
mod motion;
mod object;
mod parse;
#[cfg(feature = "rune")]
mod scroll;
mod search;
mod sentence;
mod shared;
mod text;
mod view;
mod vim;

#[cfg(feature = "rune")]
pub use field::Decorate;
#[cfg(feature = "rune")]
pub use field::Look;
#[cfg(feature = "rune")]
pub use field::VimField;
pub use keymap::Keymap;
pub use keymap::MapModes;
pub use keymap::Mapping;
pub use keymap::Problem;
pub use keys::Key;
pub use keys::notation;
pub use view::{Place, ScrollBy, ViewRequest, ViewRow};
pub use shared::Shared;
pub use shared::CONFIG_ENV;
pub use shared::read_shared;
pub use shared::config_path;
pub use vim::Clipboard;
pub use vim::Mode;
pub use vim::Options;
pub use vim::Register;
pub use vim::Vim;
pub use vim::Yank;
