//! Registers: where yanks and deletes go, and what puts read.

use super::*;

impl Vim {
    // ---- registers ----

    pub(super) fn read_register(&mut self, name: Option<char>) -> Option<Register> {
        let name = name.unwrap_or('"');
        if matches!(name, '+' | '*')
            && let Some(cb) = &self.clipboard
        {
            let text = cb.borrow_mut().get()?;
            let linewise = text.ends_with('\n');
            let text = if linewise {
                text[..text.len() - 1].to_owned()
            } else {
                text
            };
            return Some(Register { text, linewise });
        }
        let name = if name == '"' {
            self.unnamed
        } else {
            name.to_ascii_lowercase()
        };
        self.registers.get(&name).cloned()
    }

    /// Stores yanked or deleted text: `"0` for yanks, `"1`-`"9` for deletes of a line or more,
    /// `"-` for smaller deletes, or the named register.
    pub(super) fn write_register(
        &mut self,
        name: Option<char>,
        text: String,
        linewise: bool,
        yank: bool,
    ) {
        let reg = Register { text, linewise };
        match name {
            Some('_') => return,
            Some(c @ ('+' | '*')) => {
                if let Some(cb) = &self.clipboard {
                    let mut t = reg.text.clone();
                    if reg.linewise {
                        t.push('\n');
                    }
                    cb.borrow_mut().set(&t);
                }
                self.registers.insert(c, reg);
                self.unnamed = c;
                return;
            }
            Some(c) if c.is_ascii_uppercase() => {
                let lower = c.to_ascii_lowercase();
                let merged = match self.registers.remove(&lower) {
                    Some(old) if old.linewise || reg.linewise => Register {
                        text: format!("{}\n{}", old.text, reg.text),
                        linewise: true,
                    },
                    Some(old) => Register {
                        text: old.text + &reg.text,
                        linewise: false,
                    },
                    None => reg,
                };
                self.registers.insert(lower, merged);
                self.unnamed = lower;
                return;
            }
            Some(c) if c != '"' => {
                self.registers.insert(c, reg.clone());
                self.unnamed = c;
                if yank || c.is_ascii_digit() {
                    return;
                }
                // A named delete still shifts the numbered registers when it's a line or more.
                if reg.linewise || reg.text.contains('\n') {
                    self.shift_numbered(reg);
                }
                return;
            }
            _ => {}
        }
        if yank {
            self.registers.insert('0', reg);
            self.unnamed = '0';
        } else if reg.linewise || reg.text.contains('\n') {
            self.shift_numbered(reg);
            self.unnamed = '1';
        } else {
            self.registers.insert('-', reg);
            self.unnamed = '-';
        }
    }

    pub(super) fn shift_numbered(&mut self, reg: Register) {
        for d in (1..9).rev() {
            let from = char::from_digit(d, 10).unwrap();
            let to = char::from_digit(d + 1, 10).unwrap();
            if let Some(r) = self.registers.remove(&from) {
                self.registers.insert(to, r);
            }
        }
        self.registers.insert('1', reg);
    }
}
