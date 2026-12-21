//! Byte-offset helpers over a `&str` buffer split into `\n`-separated lines.
//!
//! Every position is a byte offset on a char boundary. A line's range never includes its `\n`.

use std::ops::Range;

/// Start of the line holding `pos`.
pub fn line_start(s: &str, pos: usize) -> usize {
    s[..pos].rfind('\n').map_or(0, |i| i + 1)
}

/// End of the line holding `pos`: the offset of its `\n`, or the buffer's length.
pub fn line_end(s: &str, pos: usize) -> usize {
    s[pos..].find('\n').map_or(s.len(), |i| pos + i)
}

/// Zero-based line index of `pos`.
pub fn line_of(s: &str, pos: usize) -> usize {
    s.as_bytes()[..pos].iter().filter(|&&b| b == b'\n').count()
}

pub fn line_count(s: &str) -> usize {
    s.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1
}

/// Byte range of line `line` (clamped to the last line), without its `\n`.
pub fn line_range(s: &str, line: usize) -> Range<usize> {
    let mut start = 0;
    for _ in 0..line {
        match s[start..].find('\n') {
            Some(i) => start += i + 1,
            None => break,
        }
    }
    start..line_end(s, start)
}

pub fn char_at(s: &str, pos: usize) -> Option<char> {
    s[pos..].chars().next()
}

/// Offset just past the char at `pos` (or `pos` at the end).
pub fn next_char(s: &str, pos: usize) -> usize {
    char_at(s, pos).map_or(pos, |c| pos + c.len_utf8())
}

/// Offset of the char before `pos` (or 0).
pub fn prev_char(s: &str, pos: usize) -> usize {
    s[..pos]
        .chars()
        .next_back()
        .map_or(0, |c| pos - c.len_utf8())
}

/// First non-blank char of the line starting at `start`, or the line end if it's all blank.
pub fn first_non_blank(s: &str, start: usize) -> usize {
    let end = line_end(s, start);
    s[start..end]
        .char_indices()
        .find(|(_, c)| !is_blank(*c))
        .map_or(end, |(i, _)| start + i)
}

/// The last char of the line holding `pos`, or the line start when the line is empty: the
/// furthest right Normal mode's cursor may sit.
pub fn last_char(s: &str, pos: usize) -> usize {
    let (start, end) = (line_start(s, pos), line_end(s, pos));
    if start == end {
        start
    } else {
        prev_char(s, end)
    }
}

/// Clamps `pos` onto a char of its line, as Normal mode's cursor must be.
pub fn clamp_normal(s: &str, pos: usize) -> usize {
    pos.min(last_char(s, pos.min(s.len())))
}

pub fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// Vim's character class: 0 blank, 1 punctuation, 2 keyword. With `big`, only blank or not.
pub fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        2
    } else {
        1
    }
}

/// Display column of `pos` within its line, with tabs expanded to `tabstop`.
pub fn display_col(s: &str, pos: usize, tabstop: usize) -> usize {
    let start = line_start(s, pos);
    s[start..pos]
        .chars()
        .fold(0, |col, c| advance(col, c, tabstop))
}

fn advance(col: usize, c: char, tabstop: usize) -> usize {
    if c == '\t' {
        col + tabstop - col % tabstop
    } else {
        col + 1
    }
}

/// The char of the line starting at `start` that covers display column `want`, or its last char
/// when the line is shorter. With `past_end`, the line end is allowed (Insert mode).
pub fn pos_at_col(s: &str, start: usize, want: usize, tabstop: usize, past_end: bool) -> usize {
    let end = line_end(s, start);
    let mut col = 0;
    for (i, c) in s[start..end].char_indices() {
        let next = advance(col, c, tabstop);
        if next > want {
            return start + i;
        }
        col = next;
    }
    if past_end { end } else { last_char(s, start) }
}

/// The leading blanks of the line holding `pos`.
pub fn indent_of(s: &str, pos: usize) -> &str {
    let start = line_start(s, pos);
    &s[start..first_non_blank(s, start)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let s = "ab\n\ncd";
        assert_eq!(line_count(s), 3);
        assert_eq!(line_range(s, 0), 0..2);
        assert_eq!(line_range(s, 1), 3..3);
        assert_eq!(line_range(s, 2), 4..6);
        assert_eq!(line_range(s, 9), 4..6);
        assert_eq!(line_of(s, 5), 2);
        assert_eq!(last_char(s, 3), 3);
        assert_eq!(last_char(s, 0), 1);
    }

    #[test]
    fn columns() {
        let s = "\tab";
        assert_eq!(display_col(s, 1, 8), 8);
        assert_eq!(pos_at_col(s, 0, 3, 8, false), 0);
        assert_eq!(pos_at_col(s, 0, 9, 8, false), 2);
        assert_eq!(pos_at_col(s, 0, 99, 8, true), 3);
    }
}

/// Where Option+← lands in a macOS text field: back over anything that isn't a word char
/// (blanks, punctuation, line breaks), then to the start of the word before.
pub fn mac_word_back(s: &str, pos: usize) -> usize {
    let mut p = pos;
    while p > 0 && class(char_at(s, prev_char(s, p)).unwrap(), false) != 2 {
        p = prev_char(s, p);
    }
    while p > 0 && class(char_at(s, prev_char(s, p)).unwrap(), false) == 2 {
        p = prev_char(s, p);
    }
    p
}

/// Where Option+→ lands in a macOS text field: past the next word's end.
pub fn mac_word_fwd(s: &str, pos: usize) -> usize {
    let mut p = pos;
    while p < s.len() && class(char_at(s, p).unwrap(), false) != 2 {
        p = next_char(s, p);
    }
    while p < s.len() && class(char_at(s, p).unwrap(), false) == 2 {
        p = next_char(s, p);
    }
    p
}
