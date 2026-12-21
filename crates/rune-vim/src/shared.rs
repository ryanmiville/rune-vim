//! The one config file every app using rune-vim reads: `~/.config/rune-vim/config.toml`. A mapping
//! written there works in all of them, and an edit to it is picked up while they run.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use crate::keymap::{Keymap, Problem};

/// Names another file to read instead (`/dev/null` for no mappings).
pub const CONFIG_ENV: &str = "RUNE_VIM_CONFIG";

/// The shared file: `$RUNE_VIM_CONFIG`, or `rune-vim/config.toml` in `$XDG_CONFIG_HOME` or
/// `~/.config` (on macOS too, where Neovim's config is).
pub fn config_path() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var(CONFIG_ENV).or_else(|| {
        let config = var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))?;
        Some(config.join("rune-vim").join("config.toml"))
    })
}

/// What the shared file says.
#[derive(Clone, Debug, Default)]
pub struct Shared {
    pub path: Option<PathBuf>,
    /// Whether the file is there.
    pub exists: bool,
    pub keymap: Rc<Keymap>,
    pub problems: Vec<Problem>,
}

/// Reads the shared file now. No file means no mappings.
pub fn read_shared() -> Shared {
    let Some(path) = config_path() else {
        return Shared::default();
    };
    let (exists, source, unread) = match std::fs::read_to_string(&path) {
        Ok(s) => (true, s, None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, String::new(), None),
        Err(e) => (true, String::new(), Some(e.to_string())),
    };
    let (keymap, mut problems) = Keymap::parse(&source);
    problems.extend(unread.map(|message| Problem { line: 1, message }));
    Shared { path: Some(path), exists, keymap: Rc::new(keymap), problems }
}

/// How often a field being typed in looks for an edit to the file.
#[cfg_attr(not(feature = "rune"), allow(dead_code))]
const CHECK_EVERY: Duration = Duration::from_millis(500);

struct Cached {
    checked: Instant,
    stamp: Option<(SystemTime, u64)>,
    keymap: Rc<Keymap>,
}

thread_local! {
    static CACHE: RefCell<Option<Cached>> = const { RefCell::new(None) };
}

/// The shared mappings, for a field about to read a key: from memory, checking the file's
/// timestamp at most every [`CHECK_EVERY`]. Every field on the thread shares them.
#[cfg_attr(not(feature = "rune"), allow(dead_code))]
pub(crate) fn shared_keymap() -> Rc<Keymap> {
    CACHE.with_borrow_mut(|cache| {
        if let Some(c) = cache
            && c.checked.elapsed() < CHECK_EVERY
        {
            return c.keymap.clone();
        }
        let stamp = config_path()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        match cache {
            Some(c) if c.stamp == stamp => {
                c.checked = Instant::now();
                c.keymap.clone()
            }
            _ => {
                let shared = read_shared();
                if let Some(path) = &shared.path {
                    for p in &shared.problems {
                        eprintln!("rune-vim: {}, {p}", path.display());
                    }
                }
                let keymap = shared.keymap;
                *cache = Some(Cached { checked: Instant::now(), stamp, keymap: keymap.clone() });
                keymap
            }
        }
    })
}
