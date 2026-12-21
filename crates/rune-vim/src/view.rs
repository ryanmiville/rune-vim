//! What scrolling and screen-line commands need from the view drawing the buffer. The engine
//! knows lines of text, not where they are drawn, so `<C-d>`, `zz`, `H` or `gj` stop at a
//! [`ViewRequest`] until the view answers with a [`ViewRow`] (`VimField` does, from Rune's
//! layout). Keys typed meanwhile wait their turn.

use std::ops::Range;

/// A place in the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Top,
    Middle,
    Bottom,
}

/// How far a scroll that carries the cursor goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollBy {
    /// `<C-d>`, `<C-u>`: half the view, or the count's rows.
    Half(Option<usize>),
    /// `<C-f>`, `<C-b>`: this many views, less two rows each.
    Pages(usize),
}

/// What the view should do or find before the waiting command runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewRequest {
    /// Scroll, and answer with the row as far from the cursor's as the scroll goes.
    Scroll { by: ScrollBy, down: bool },
    /// `<C-e>`, `<C-y>`: scroll by rows, and answer with the cursor's row, or the nearest one
    /// still showing.
    Nudge { rows: usize, down: bool },
    /// `zt`, `zz`, `zb`: scroll the row holding this byte to a place. The answer isn't read.
    Place { at: Place, byte: usize },
    /// `H`, `M`, `L`: answer with the row there, `count - 1` rows in from the edge.
    Edge { at: Place, count: usize },
    /// `gj`, `gk`: answer with the row this many rows away (the cursor's own when there's none).
    Rows { count: usize, down: bool },
    /// `g0`, `g$`: answer with the cursor's row.
    Row,
}

/// A row on screen (a wrapped line has several), as bytes of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewRow {
    /// Where the row the cursor was on starts.
    pub from: usize,
    /// The row asked for: up to the next row's start, or to the end of its line.
    pub row: Range<usize>,
}
