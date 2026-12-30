// Adapted from gelenmedya/rustyfiles v1.3.5, crates/rf-core/src/filediff.rs
// Copyright (c) 2026 Özer Güzel (gelenmedya) · MIT, see LICENSE-MIT.
//! Comparing two files: a line diff for text shown side by side (Myers' algorithm over the lines,
//! no dependency), the changed middle of a changed line, and where two byte streams differ.
//! Pure: the caller reads the files and draws the result.

use std::collections::HashMap;

use std::ops::Range;

/// Past this many inserted and removed lines the middle of the two texts is shown as one changed
/// block instead of being aligned line by line. WHY: Myers' algorithm keeps one row of its search
/// per edit to trace the answer back (memory grows with the square of the edits); two unrelated
/// files would otherwise take seconds and hundreds of megabytes for a picture nobody can read.
pub const MAX_EDITS: usize = 1024;

/// What one row of the side-by-side view holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// The same line on both sides.
    Same,
    /// A line on each side, in the same place of a block of changes.
    Changed,
    /// A line only on the left.
    Removed,
    /// A line only on the right.
    Added,
}

/// One row of the side-by-side view: the line numbers (from 0) it shows on each side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// How the lines align.
    pub kind: RowKind,
    /// Left index if present.
    pub left: Option<u32>,
    /// Right index if present.
    pub right: Option<u32>,
}

/// Two texts lined up side by side.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineDiff {
    /// Aligned pairs in display order.
    pub rows: Vec<Row>,
    /// Where each block of changes begins (indices into `rows`), in order.
    pub hunks: Vec<usize>,
    /// Lines of the left text that are not on the right (changed ones included).
    pub removed: usize,
    /// Lines of the right text that are not on the left (changed ones included).
    pub added: usize,
    /// The texts differed in more than [`MAX_EDITS`] lines: their differing middle is one block,
    /// not aligned line by line.
    pub coarse: bool,
}

impl LineDiff {
    /// Whether all lines agree.
    pub fn is_same(&self) -> bool {
        self.hunks.is_empty()
    }
}

/// The lines of a text: split at `\n`, a `\r` before it dropped (a file saved on Windows and the
/// same one saved elsewhere have the same lines), no empty last line after a final line break.
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if text.ends_with('\n') || text.is_empty() {
        lines.pop();
    }
    lines
}

/// One step of an edit script, as line numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Same(usize, usize),
    Removed(usize),
    Added(usize),
}

/// Lines up two texts' lines. `None` when `cancelled` said so part way.
pub fn diff_lines<S: AsRef<str>>(
    a: &[S],
    b: &[S],
    cancelled: &dyn Fn() -> bool,
) -> Option<LineDiff> {
    diff_lines_capped(a, b, MAX_EDITS, cancelled)
}

fn diff_lines_capped<S: AsRef<str>>(
    a: &[S],
    b: &[S],
    max_edits: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<LineDiff> {
    // every distinct line gets a number: the search compares numbers, not strings
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let a_ids = number(&mut ids, a.iter().map(AsRef::as_ref));
    let b_ids = number(&mut ids, b.iter().map(AsRef::as_ref));
    let (edits, coarse) = edit_script(&a_ids, &b_ids, max_edits, cancelled)?;
    Some(rows_of(&edits, coarse))
}

fn number<'a>(ids: &mut HashMap<&'a str, u32>, lines: impl Iterator<Item = &'a str>) -> Vec<u32> {
    lines
        .map(|l| {
            let next = ids.len() as u32;
            *ids.entry(l).or_insert(next)
        })
        .collect()
}

/// The edit script turning `a` into `b`: the common start and end are taken off first (most
/// edits touch a few places of a long file), then Myers' greedy search finds the shortest script
/// for the middle. Past `max_edits` the middle is removed and added as a whole (`true`).
fn edit_script(
    a: &[u32],
    b: &[u32],
    max_edits: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<(Vec<Edit>, bool)> {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    let mut edits: Vec<Edit> = (0..prefix).map(|i| Edit::Same(i, i)).collect();
    let (middle, coarse) = match myers(ma, mb, max_edits, cancelled)? {
        Alignment::Exact(m) => (m, false),
        Alignment::Coarse => (
            (0..ma.len())
                .map(Edit::Removed)
                .chain((0..mb.len()).map(Edit::Added))
                .collect(),
            true,
        ),
    };
    edits.extend(middle.into_iter().map(|e| match e {
        Edit::Same(x, y) => Edit::Same(x + prefix, y + prefix),
        Edit::Removed(x) => Edit::Removed(x + prefix),
        Edit::Added(y) => Edit::Added(y + prefix),
    }));
    edits.extend((0..suffix).map(|i| Edit::Same(a.len() - suffix + i, b.len() - suffix + i)));
    Some((edits, coarse))
}

enum Alignment {
    Exact(Vec<Edit>),
    Coarse,
}

/// Myers' O((N+M)·D) greedy search, traced back through the furthest point reached on every
/// diagonal after each step. `Alignment::Coarse`: more than `max_edits` edits; `None`: cancelled.
fn myers(
    a: &[u32],
    b: &[u32],
    max_edits: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<Alignment> {
    let (n, m) = (a.len().cast_signed(), b.len().cast_signed());
    if n == 0 || m == 0 {
        let e = (0..a.len())
            .map(Edit::Removed)
            .chain((0..b.len()).map(Edit::Added))
            .collect();
        return Some(Alignment::Exact(e));
    }
    let max = (n + m) as usize;
    let limit = max.min(max_edits);
    let off = max.cast_signed() + 1;
    let mut v = vec![0i32; 2 * max + 3];
    // before step d, the diagonals d may read (-d-1 ..= d+1)
    let mut trace: Vec<Vec<i32>> = Vec::new();
    for d in 0..=limit.cast_signed() {
        if d % 64 == 0 && cancelled() {
            return None;
        }
        trace.push(v[(off - d - 1) as usize..=(off + d + 1) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let down = k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]);
            let mut x = if down {
                v[(off + k + 1) as usize] as isize
            } else {
                v[(off + k - 1) as usize] as isize + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x as i32;
            if x >= n && y >= m {
                return Some(Alignment::Exact(trace_back(&trace, n, m)));
            }
            k += 2;
        }
    }
    Some(Alignment::Coarse)
}

fn trace_back(trace: &[Vec<i32>], n: isize, m: isize) -> Vec<Edit> {
    let mut out = Vec::new();
    let (mut x, mut y) = (n, m);
    for (d, row) in trace.iter().enumerate().rev() {
        let d = d.cast_signed();
        // row[i] is diagonal i - d - 1
        let at = |k: isize| row[(k + d + 1) as usize] as isize;
        let k = x - y;
        let prev_k = if k == -d || (k != d && at(k - 1) < at(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = at(prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            out.push(Edit::Same((x - 1) as usize, (y - 1) as usize));
            x -= 1;
            y -= 1;
        }
        if d > 0 {
            if x == prev_x {
                out.push(Edit::Added((y - 1) as usize));
            } else {
                out.push(Edit::Removed((x - 1) as usize));
            }
        }
        x = prev_x;
        y = prev_y;
    }
    out.reverse();
    out
}

/// The rows of the side-by-side view: in each block of changes the removed and the added lines
/// are paired in order (a changed line faces its new version), the rest stand alone.
fn rows_of(edits: &[Edit], coarse: bool) -> LineDiff {
    let mut d = LineDiff {
        coarse,
        ..LineDiff::default()
    };
    let mut i = 0;
    while i < edits.len() {
        if let Edit::Same(x, y) = edits[i] {
            d.rows.push(Row {
                kind: RowKind::Same,
                left: Some(x as u32),
                right: Some(y as u32),
            });
            i += 1;
            continue;
        }
        let (mut gone, mut came) = (Vec::new(), Vec::new());
        while i < edits.len() {
            match edits[i] {
                Edit::Removed(x) => gone.push(x as u32),
                Edit::Added(y) => came.push(y as u32),
                Edit::Same(..) => break,
            }
            i += 1;
        }
        d.hunks.push(d.rows.len());
        d.removed += gone.len();
        d.added += came.len();
        for j in 0..gone.len().max(came.len()) {
            let (l, r) = (gone.get(j).copied(), came.get(j).copied());
            let kind = match (l, r) {
                (Some(_), Some(_)) => RowKind::Changed,
                (Some(_), None) => RowKind::Removed,
                _ => RowKind::Added,
            };
            d.rows.push(Row {
                kind,
                left: l,
                right: r,
            });
        }
    }
    d
}

/// The part of a changed line that changed: what is left of each side once the common start and
/// end are taken off (byte ranges on character boundaries; one may be empty).
pub fn changed_span(a: &str, b: &str) -> (Range<usize>, Range<usize>) {
    let start: usize = a
        .chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let end: usize = a[start..]
        .chars()
        .rev()
        .zip(b[start..].chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|(c, _)| c.len_utf8())
        .sum();
    (start..a.len() - end, start..b.len() - end)
}
