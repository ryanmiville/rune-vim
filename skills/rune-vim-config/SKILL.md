---
name: rune-vim-config
description: Use when the user wants to add, change, remove, list or debug Vim key mappings for Platelet or any other rune-vim app, or mentions ~/.config/rune-vim/config.toml.
---

# rune-vim config

Every app built on rune-vim reads its Vim key mappings from one TOML file on the user's computer:

`~/.config/rune-vim/config.toml` (macOS too)

`$XDG_CONFIG_HOME` moves it, and `$RUNE_VIM_CONFIG` names a different file. If `platelet` is installed, `platelet keymap` prints the path in use.

## Format

```toml
[keys]              # Normal, Visual and after an operator (d, c, y)
gl = "$"
gh = "^"

[keys.visual]       # Visual only, wins over [keys]
gl = "g_"

[keys.insert]
jk = "<Esc>"
```

| Table | Works in |
|---|---|
| `[keys]` | everywhere but Insert |
| `[keys.normal]` | Normal |
| `[keys.visual]` | Visual and Visual Line |
| `[keys.operator]` | after an operator (`d` then `gl`) |
| `[keys.insert]` | Insert and Replace |

## Making a change

1. Read the file first. If it doesn't exist, create it and its folder.
2. Pick the table. Motions go in `[keys]`. Use a mode's table only when the key should work, or differ, in that mode alone.
3. Edit in place. Keep the user's other mappings and comments. Write each table header once, and add to an existing table rather than repeating it.
4. If the key is already mapped, or is a built-in command the user would lose, tell them.
5. Run `platelet keymap` if it's available. It lists the active mappings and any line that was skipped, with the reason. Fix the skipped lines you wrote.

Running apps pick up the edit without a restart.

## Rules

- Both sides are strings of Vim keys: `<Esc>`, `<CR>`, `<Space>`, `<C-d>`.
- Quote the left side if it has anything besides letters, digits, `-` and `_`: `"<Space>h" = "^"`, `"g." = "$"`. Unquoted `g.x` is a nested table in TOML and fails.
- Use single quotes when the keys contain `"` or `\`.
- The right side always means the built-in keys, never another mapping. Two keys can be swapped, but mappings can't build on each other.
- `"<Nop>"` turns a key off. To restore the built-in key, delete its line.
- After the first key, the rest of a mapping must be typed within a second.

## Not supported

- `:` commands such as `:w`, functions, app actions and a `<leader>` key. Write `<Space>` out instead.
- Settings other than key mappings. `[keys]` is the only top-level table.
- The older vimrc `map` lines and `[[keys]]` blocks with `modes`. Rewrite them in the format above.

A mapping can only use keys rune-vim supports. If one loads but does nothing, check the "What is supported" table in the [rune-vim README](https://github.com/ryanmiville/rune-vim#what-is-supported).
