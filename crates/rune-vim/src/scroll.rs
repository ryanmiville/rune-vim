//! Answers the engine's [`ViewRequest`]s from Rune's layout: reads where rows are drawn, scrolls
//! the viewport around the field, and says which row the cursor goes to.
//!
//! Rune answers layout reads after the handler that asks, and the reads those queue on the next
//! frame, so an answer takes a few steps, each a function here. Rows have any height (headings,
//! wrapped lines), so everything goes by where they are drawn.
//!
//! Between two rows there can be a gap taller than the view: a table, picture or diagram drawn
//! under a line. Scrolling goes through it as through text. While it fills the view no row
//! shows, so the cursor waits, out of sight, on the row the scroll came from (as Vim's does on a
//! line taller than the window with `smoothscroll`), and nothing scrolls back to it.

use std::cell::Cell;
use std::rc::Rc;

use rune::{TextLine, Tx};

use crate::field::VimField;
use crate::text::line_end;
use crate::view::{Place, ScrollBy, ViewRequest, ViewRow};

pub(crate) type Lens<S> = Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut VimField>;

/// The scroll viewport around a field ([`VimField::with_viewport`]).
#[derive(Clone, Debug)]
pub(crate) struct Viewport {
    pub key: Rc<str>,
    /// How much of its top and bottom the cursor's row keeps clear of.
    pub inset: [f32; 2],
}

/// Where the text shows, in window points.
#[derive(Clone, Copy, Debug)]
struct Screen {
    top: f32,
    bottom: f32,
    /// How far the viewport can scroll back and on.
    back: f32,
    on: f32,
    offset: f32,
}

impl Screen {
    /// Whether a row at `y` shows whole. Half a point of rounding isn't hidden.
    fn shows(&self, y: f32, h: f32) -> bool {
        y >= self.top - 0.5 && y + h <= self.bottom + 0.5
    }
    fn clamp(&self, by: f32) -> f32 {
        by.clamp(-self.back, self.on.max(-self.back))
    }
    /// How far to scroll for a row at `y` to show.
    fn reveal(&self, y: f32, h: f32) -> f32 {
        if self.shows(y, h) {
            0.0
        } else if y < self.top {
            self.clamp(y - self.top)
        } else {
            self.clamp((y + h - self.bottom).min(y - self.top))
        }
    }
}

/// How a scroll leaves the cursor's row.
#[derive(Clone, Copy, Debug)]
enum Rest {
    /// In sight.
    Shown,
    /// Perhaps out of sight: something drawn between rows fills the view.
    Behind,
}

/// One request being answered.
struct Job<S> {
    lens: Lens<S>,
    /// The field's key.
    key: Rc<str>,
    id: u64,
    /// The first byte of the cursor's row.
    from: usize,
    screen: Screen,
    /// How far the view will scroll.
    by: f32,
}

impl<S> Clone for Job<S> {
    fn clone(&self) -> Self {
        Job { lens: self.lens.clone(), key: self.key.clone(), ..*self }
    }
}

/// Reads where the text shows and the row holding `byte`, then runs `f`.
fn read<S: 'static>(
    s: &mut S,
    lens: &Lens<S>,
    key: &Rc<str>,
    byte: usize,
    tx: &mut Tx,
    f: impl FnOnce(&mut S, Option<(Screen, TextLine)>, &mut Tx) + 'static,
) {
    let viewport = lens(s).viewport.clone();
    let (rect, pos) = (Rc::new(Cell::new(None)), Rc::new(Cell::new(None)));
    let (rect2, pos2) = (rect.clone(), pos.clone());
    let around = viewport.as_ref().map_or(key, |v| &v.key);
    tx.read_layout(around.to_string(), move |_: &mut S, r, _| rect2.set(r));
    let inset = viewport.as_ref().map_or([0.0; 2], |v| v.inset);
    if let Some(v) = viewport {
        tx.read_scroll_offset(v.key.to_string(), move |_: &mut S, p, _| pos2.set(p));
    }
    // Reads run in order, so the two above have landed by now.
    tx.text_line(key.to_string(), byte, move |s: &mut S, line, tx| {
        let screen = rect.get().map(|[_, y, _, h]| {
            let (offset, max) = pos.get().map_or((0.0, 0.0), |p| (p.offset[1], p.max[1]));
            Screen {
                top: y + inset[0],
                bottom: y + h - inset[1],
                back: offset.max(0.0),
                on: (max - offset).max(0.0),
                offset,
            }
        });
        f(s, screen.zip(line), tx);
    });
}

/// Starts on the engine's request, if it has one that isn't being answered yet.
pub(crate) fn settle<S: 'static>(s: &mut S, key: Rc<str>, lens: Lens<S>, tx: &mut Tx) {
    let field = lens(s);
    let Some((id, request)) = field.vim().view_request() else {
        return;
    };
    if field.answering == Some(id) {
        return;
    }
    field.answering = Some(id);
    let byte = match request {
        ViewRequest::Place { byte, .. } => byte,
        _ => field.vim().cursor(),
    };
    let (lens2, key2) = (lens.clone(), key.clone());
    read(s, &lens, &key, byte, tx, move |s, got, tx| {
        let Some((screen, line)) = got else {
            // Not laid out: the engine goes by lines.
            lens2(s).answer(id, None);
            return settle(s, key2, lens2, tx);
        };
        let job = Job { lens: lens2, key: key2, id, from: line.start, screen, by: 0.0 };
        answer(s, job, request, line, tx);
    });
}

fn answer<S: 'static>(s: &mut S, mut job: Job<S>, request: ViewRequest, line: TextLine, tx: &mut Tx) {
    let [_, y, _, h] = line.rect;
    let Screen { top, bottom, .. } = job.screen;
    let sign = |down: bool| if down { 1.0 } else { -1.0 };
    match request {
        ViewRequest::Row => finish(s, job, line, Rest::Shown, tx),
        ViewRequest::Rows { count, down } => walk(s, job, line, count, down, tx),
        ViewRequest::Place { at, .. } => {
            job.by = job.screen.clamp(match at {
                Place::Top => y - top,
                Place::Middle => y + h / 2.0 - (top + bottom) / 2.0,
                Place::Bottom => y + h - bottom,
            });
            finish(s, job, line, Rest::Shown, tx);
        }
        ViewRequest::Scroll { by, down } => {
            let rows = |n: f32| n.max(1.0) * h;
            let far = match by {
                ScrollBy::Half(None) => rows(((bottom - top) / 2.0 / h).floor()),
                ScrollBy::Half(Some(n)) => rows(n as f32),
                ScrollBy::Pages(n) => n as f32 * rows(((bottom - top) / h).floor() - 2.0),
            } * sign(down);
            job.by = job.screen.clamp(far);
            // The cursor goes the whole way even where the text runs out, as in Vim. One out of
            // sight counts from the edge it is past.
            let from = y.min(bottom - h).max(top);
            row_at(s, job, line, from + h / 2.0 + far, down, tx);
        }
        ViewRequest::Nudge { rows, down } => {
            job.by = job.screen.clamp(rows as f32 * h * sign(down));
            let seen = y - job.by;
            if seen < top - 0.5 {
                let y = top + job.by + 1.0;
                row_at(s, job, line, y, true, tx);
            } else if seen + h > bottom + 0.5 {
                let y = bottom + job.by - 1.0;
                row_at(s, job, line, y, false, tx);
            } else {
                finish(s, job, line, Rest::Shown, tx);
            }
        }
        ViewRequest::Edge { at, count } => {
            // The text can end above the view's bottom.
            let len = job.lens.clone()(s).text().len();
            let key = job.key.to_string();
            tx.text_line(key, len, move |s: &mut S, last, tx| {
                let end = last.map_or(bottom, |l| (l.rect[1] + l.rect[3]).min(bottom));
                let rows = (count - 1) as f32 * h;
                let (y, down) = match at {
                    Place::Top => ((top + 1.0 + rows).min(end - 1.0), true),
                    Place::Middle => ((top + end) / 2.0, true),
                    Place::Bottom => ((end - 1.0 - rows).max(top + 1.0), false),
                };
                row_at(s, job, line, y, down, tx);
            });
        }
    }
}

/// Finds the row for the cursor at `y`, before scrolling: the one drawn there, or the nearest
/// across a gap or past the view's edge that will show. When none will, the cursor waits on the
/// row before `y`, coming `down` or up.
fn row_at<S: 'static>(_: &mut S, job: Job<S>, cursor: TextLine, y: f32, down: bool, tx: &mut Tx) {
    let key = job.key.to_string();
    tx.text_offset_at(key.clone(), cursor.rect[0] + 1.0, y, move |s: &mut S, at, tx| match at {
        Some(at) => tx.text_line(key, at, move |s: &mut S, line, tx| match line {
            Some(line) => beside(s, job, line, y, down, tx),
            None => unknown(s, job, tx),
        }),
        None => finish(s, job, cursor, Rest::Shown, tx),
    });
}

/// Chooses between `near`, the row nearest `y`, and the one on the other side of `y`.
fn beside<S: 'static>(s: &mut S, job: Job<S>, near: TextLine, y: f32, down: bool, tx: &mut Tx) {
    let shows = |l: &TextLine, job: &Job<S>| job.screen.shows(l.rect[1] - job.by, l.rect[3]);
    let [_, top, _, h] = near.rect;
    let in_gap = y < top || y > top + h;
    // Which way the other row is: across the gap, or in from the edge that cuts this one.
    let below = if in_gap { y > top } else { top - job.by < job.screen.top };
    // The row the scroll reaches first. With nowhere left to scroll, only the other is progress.
    let first = below == down;
    let stuck = in_gap && first && job.by.abs() < 0.5;
    if shows(&near, &job) && !stuck {
        return finish(s, job, near, Rest::Shown, tx);
    }
    let Some(other) = (if below { near.next } else { near.prev }) else {
        return finish(s, job, near, Rest::Behind, tx);
    };
    let key = job.key.to_string();
    tx.text_line(key, other, move |s: &mut S, other, tx| {
        let Some(other) = other else {
            return unknown(s, job, tx);
        };
        if shows(&other, &job) {
            finish(s, job, other, Rest::Shown, tx);
        } else {
            let wait = if in_gap && !first { other } else { near };
            finish(s, job, wait, Rest::Behind, tx);
        }
    });
}

/// The layout can't tell: the engine goes by lines.
fn unknown<S: 'static>(s: &mut S, job: Job<S>, tx: &mut Tx) {
    (job.lens)(s).answer(job.id, None);
    settle(s, job.key, job.lens, tx);
}

/// `count` rows on from `line`, or none of the way when there aren't that many.
fn walk<S: 'static>(s: &mut S, job: Job<S>, line: TextLine, count: usize, down: bool, tx: &mut Tx) {
    let next = if down { line.next } else { line.prev };
    match next {
        Some(next) if count > 0 => {
            let key = job.key.to_string();
            tx.text_line(key, next, move |s: &mut S, line, tx| match line {
                Some(line) => walk(s, job, line, count - 1, down, tx),
                None => unknown(s, job, tx),
            });
        }
        _ => finish(s, job, line, Rest::Shown, tx),
    }
}

/// Scrolls, runs the waiting command with the cursor's new row, and goes on to the next request
/// if the keys typed meanwhile made one.
fn finish<S: 'static>(s: &mut S, job: Job<S>, line: TextLine, rest: Rest, tx: &mut Tx) {
    let field = (job.lens)(s);
    scroll(field, &job.screen, job.by, tx);
    let text = field.text();
    let start = line.start.min(text.len());
    let end = line.next.map_or(text.len(), |n| n.min(line_end(text, start)));
    field.answer(job.id, Some(ViewRow { from: job.from, row: start..end.max(start) }));
    if field.vim().view_request().is_some() {
        settle(s, job.key, job.lens, tx);
    } else {
        place(s, &job.key, &job.lens, Some((line.rect[1] - job.by, rest)), tx);
    }
}

fn scroll(field: &VimField, screen: &Screen, by: f32, tx: &mut Tx) {
    if let Some(v) = &field.viewport
        && by.abs() > 0.01
    {
        tx.scroll_to_y(v.key.to_string(), screen.offset + by);
    }
}

/// Scrolls just far enough to show the cursor. Rune does so for a key's own changes, but not for
/// ones made after its handler, as an answer's are.
pub(crate) fn reveal<S: 'static>(s: &mut S, key: &Rc<str>, lens: &Lens<S>, tx: &mut Tx) {
    place(s, key, lens, None, tx);
}

/// Puts the cursor's row at `at`, where a scroll meant it to land: moving the cursor can redraw
/// what is above it at another height (a table is source while the cursor is in it). Then shows
/// it, unless it rests out of sight.
fn place<S: 'static>(s: &mut S, key: &Rc<str>, lens: &Lens<S>, at: Option<(f32, Rest)>, tx: &mut Tx) {
    let field = lens(s);
    if field.viewport.is_none() {
        return;
    }
    let (lens2, byte) = (lens.clone(), field.vim().cursor());
    read(s, lens, key, byte, tx, move |s, got, tx| {
        if let Some((screen, line)) = got {
            let [_, y, _, h] = line.rect;
            let by = match at {
                None => screen.reveal(y, h),
                Some((at, Rest::Behind)) => screen.clamp(y - at),
                Some((at, Rest::Shown)) => {
                    let by = screen.clamp(y - at);
                    screen.clamp(by + screen.reveal(y - by, h))
                }
            };
            scroll(lens2(s), &screen, by, tx);
        }
    });
}
