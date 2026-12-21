//! Answers the engine's [`ViewRequest`]s from Rune's layout: reads where rows are drawn, scrolls
//! the viewport around the field, and says which row the cursor goes to.
//!
//! Rune answers layout reads after the handler that asks, and the reads those queue on the next
//! frame, so an answer takes a few steps, each a function here. Rows have any height (headings,
//! wrapped lines, pictures between them), so everything goes by where they are drawn.

use std::cell::Cell;
use std::rc::Rc;

use rune::{TextLine, Tx};

use crate::field::VimField;
use crate::text::line_end;
use crate::view::{Place, ScrollBy, ViewRequest, ViewRow};

/// The most rows stepped over to find one that shows.
const STEPS: usize = 8;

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
    fn clamp(&self, by: f32) -> f32 {
        by.clamp(-self.back, self.on.max(-self.back))
    }
    /// How far to scroll for a row at `y` to show.
    fn reveal(&self, y: f32, h: f32) -> f32 {
        // Half a point of rounding isn't hidden.
        if y < self.top - 0.5 {
            self.clamp(y - self.top)
        } else if y + h > self.bottom + 0.5 {
            self.clamp((y + h - self.bottom).min(y - self.top))
        } else {
            0.0
        }
    }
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
        ViewRequest::Row => finish(s, job, line, tx),
        ViewRequest::Rows { count, down } => walk(s, job, line, count, down, tx),
        ViewRequest::Place { at, .. } => {
            job.by = job.screen.clamp(match at {
                Place::Top => y - top,
                Place::Middle => y + h / 2.0 - (top + bottom) / 2.0,
                Place::Bottom => y + h - bottom,
            });
            finish(s, job, line, tx);
        }
        ViewRequest::Scroll { by, down } => {
            let rows = |n: f32| n.max(1.0) * h;
            let far = match by {
                ScrollBy::Half(None) => rows(((bottom - top) / 2.0 / h).floor()),
                ScrollBy::Half(Some(n)) => rows(n as f32),
                ScrollBy::Pages(n) => n as f32 * rows(((bottom - top) / h).floor() - 2.0),
            } * sign(down);
            job.by = job.screen.clamp(far);
            // The cursor goes the whole way even where the text runs out, as in Vim.
            row_at(s, job, line, y + h / 2.0 + far, down, tx);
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
                finish(s, job, line, tx);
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

/// Finds the row drawn at `y`, then the first one from there, going `down` or up, that will show.
fn row_at<S: 'static>(_: &mut S, job: Job<S>, cursor: TextLine, y: f32, down: bool, tx: &mut Tx) {
    let key = job.key.to_string();
    tx.text_offset_at(key, cursor.rect[0] + 1.0, y, move |s: &mut S, at, tx| match at {
        Some(at) => showing(s, job, at, down, STEPS, tx),
        None => finish(s, job, cursor, tx),
    });
}

fn showing<S: 'static>(_: &mut S, job: Job<S>, at: usize, down: bool, steps: usize, tx: &mut Tx) {
    let key = job.key.to_string();
    tx.text_line(key, at, move |s: &mut S, line, tx| {
        let Some(line) = line else {
            job.lens.clone()(s).answer(job.id, None);
            return settle(s, job.key, job.lens, tx);
        };
        let y = line.rect[1] - job.by;
        let hidden = if down { y < job.screen.top - 0.5 } else { y + line.rect[3] > job.screen.bottom + 0.5 };
        match if down { line.next } else { line.prev } {
            Some(next) if hidden && steps > 0 => showing(s, job, next, down, steps - 1, tx),
            _ => finish(s, job, line, tx),
        }
    });
}

/// `count` rows on from `line`, or none of the way when there aren't that many.
fn walk<S: 'static>(s: &mut S, job: Job<S>, line: TextLine, count: usize, down: bool, tx: &mut Tx) {
    let next = if down { line.next } else { line.prev };
    match next {
        Some(next) if count > 0 => {
            let key = job.key.to_string();
            tx.text_line(key, next, move |s: &mut S, line, tx| match line {
                Some(line) => walk(s, job, line, count - 1, down, tx),
                None => {
                    job.lens.clone()(s).answer(job.id, None);
                    settle(s, job.key, job.lens, tx);
                }
            });
        }
        _ => finish(s, job, line, tx),
    }
}

/// Scrolls, runs the waiting command with the cursor's new row, and goes on to the next request
/// if the keys typed meanwhile made one.
fn finish<S: 'static>(s: &mut S, job: Job<S>, line: TextLine, tx: &mut Tx) {
    let field = (job.lens)(s);
    scroll(field, &job.screen, job.by, tx);
    let text = field.text();
    let start = line.start.min(text.len());
    let end = line.next.map_or(text.len(), |n| n.min(line_end(text, start)));
    field.answer(job.id, Some(ViewRow { from: job.from, row: start..end.max(start) }));
    if field.vim().view_request().is_some() {
        settle(s, job.key, job.lens, tx);
    } else {
        reveal(s, &job.key, &job.lens, tx);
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
    let field = lens(s);
    if field.viewport.is_none() {
        return;
    }
    let (lens2, byte) = (lens.clone(), field.vim().cursor());
    read(s, lens, key, byte, tx, move |s, got, tx| {
        if let Some((screen, line)) = got {
            let by = screen.reveal(line.rect[1], line.rect[3]);
            scroll(lens2(s), &screen, by, tx);
        }
    });
}
