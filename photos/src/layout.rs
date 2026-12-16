//! Where every tile goes: pure geometry, no GPUI.
//!
//! The grid is a column of rows: a section header (a day, or a month when zoomed far out), then
//! rows of tiles. Two arrangements:
//! - **Square**: equal square crops, as many columns as `tile` allows, stretched to fill the
//!   width (Apple Photos).
//! - **Justified**: whole pictures at their own aspect, packed into rows about `tile` tall
//!   and stretched to the width; a section's last row keeps the target height (P3K's web grid,
//!   the gallery site).
//!
//! `tile` is a float so zooming is continuous; the view animates tiles between layouts.
//! Positions are in content coordinates (y from the top of the scrolled content).

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Arrange {
    #[default]
    Square,
    Justified,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// Content width (px).
    pub width: f32,
    /// Square side / justified row height to aim for.
    pub tile: f32,
    /// Width / height of a square-arranged tile (1 for photos, 4:3 for month cards).
    pub tile_aspect: f32,
    pub gap: f32,
    /// Left and right padding.
    pub pad: f32,
    /// A section header's height (0: no headers).
    pub header_h: f32,
    /// Space above the first row (under the toolbar) and below the last.
    pub top: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub key: String,
    /// Positions `start..start + len` of the laid-out sequence.
    pub start: usize,
    pub len: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    Header(usize),
    /// Tiles for positions `first..first + xs.len()`.
    Tiles { first: usize, xs: Vec<f32>, ws: Vec<f32> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub y: f32,
    pub h: f32,
    pub kind: RowKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Debug, Default, Clone)]
pub struct Layout {
    pub rows: Vec<Row>,
    pub height: f32,
    /// For each position, the index of its row.
    pub row_of: Vec<u32>,
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// Lays out `aspects` (one per position, width / height) in `sections` (covering them in
/// order).
pub fn build(aspects: &[f32], sections: Vec<Section>, arrange: Arrange, p: Params) -> Layout {
    let avail = (p.width - 2.0 * p.pad).max(1.0);
    let mut rows = Vec::new();
    let mut row_of = vec![0u32; aspects.len()];
    let mut y = p.top;
    for (si, s) in sections.iter().enumerate() {
        if s.len == 0 {
            continue;
        }
        if p.header_h > 0.0 {
            rows.push(Row { y, h: p.header_h, kind: RowKind::Header(si) });
            y += p.header_h;
        }
        let range = s.start..(s.start + s.len).min(aspects.len());
        let packed = match arrange {
            Arrange::Square => pack_square(range, avail, p),
            Arrange::Justified => pack_justified(aspects, range, avail, p),
        };
        let n = packed.len();
        for (k, (first, xs, ws, h)) in packed.into_iter().enumerate() {
            for (j, _) in xs.iter().enumerate() {
                row_of[first + j] = rows.len() as u32;
            }
            rows.push(Row { y, h, kind: RowKind::Tiles { first, xs, ws } });
            y += h + if k + 1 < n { p.gap } else { 0.0 };
        }
        y += p.gap * 2.0;
    }
    Layout { rows, height: y + p.bottom, row_of, sections }
}

type Packed = Vec<(usize, Vec<f32>, Vec<f32>, f32)>;

fn columns(avail: f32, tile: f32, gap: f32) -> usize {
    (((avail + gap) / (tile.max(8.0) + gap)).floor() as usize).max(1)
}

fn pack_square(range: Range<usize>, avail: f32, p: Params) -> Packed {
    let cols = columns(avail, p.tile * p.tile_aspect.max(0.1), p.gap);
    let side = (avail - p.gap * (cols as f32 - 1.0)) / cols as f32;
    let h = side / p.tile_aspect.max(0.1);
    let mut out = Vec::new();
    let mut i = range.start;
    while i < range.end {
        let n = cols.min(range.end - i);
        let xs = (0..n).map(|c| p.pad + c as f32 * (side + p.gap)).collect();
        out.push((i, xs, vec![side; n], h));
        i += n;
    }
    out
}

fn pack_justified(aspects: &[f32], range: Range<usize>, avail: f32, p: Params) -> Packed {
    let target = p.tile.max(8.0);
    let mut out = Vec::new();
    let mut start = range.start;
    while start < range.end {
        // Grow the row until it is at least as wide as the content at the target height.
        let mut sum = 0.0;
        let mut end = start;
        while end < range.end {
            sum += aspects[end];
            end += 1;
            let gaps = p.gap * (end - start - 1) as f32;
            if sum * target + gaps >= avail {
                break;
            }
        }
        let n = end - start;
        let gaps = p.gap * (n as f32 - 1.0);
        let full = sum * target + gaps >= avail;
        // A full row is scaled to the width exactly; the last one keeps the target height
        // (and is never stretched past it).
        let h = if full { ((avail - gaps) / sum).max(1.0) } else { target };
        let mut xs = Vec::with_capacity(n);
        let mut ws = Vec::with_capacity(n);
        let mut x = p.pad;
        for i in start..end {
            let w = aspects[i] * h;
            xs.push(x);
            ws.push(w);
            x += w + p.gap;
        }
        if full {
            // Rounding: the last tile ends exactly at the right edge.
            if let (Some(lx), Some(lw)) = (xs.last().copied(), ws.last_mut()) {
                *lw = (p.pad + avail - lx).max(1.0);
            }
        }
        out.push((start, xs, ws, h));
        start = end;
    }
    out
}

impl Layout {
    /// Rows overlapping `top..bottom` (content y).
    pub fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let first = self.rows.partition_point(|r| r.y + r.h < top);
        let last = self.rows.partition_point(|r| r.y <= bottom);
        first..last.max(first)
    }

    pub fn rect(&self, pos: usize) -> Option<Rect> {
        let row = self.rows.get(*self.row_of.get(pos)? as usize)?;
        match &row.kind {
            RowKind::Tiles { first, xs, ws } => {
                let j = pos.checked_sub(*first)?;
                Some(Rect { x: *xs.get(j)?, y: row.y, w: *ws.get(j)?, h: row.h })
            }
            RowKind::Header(_) => None,
        }
    }

    /// The position under (x, y), if any.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let r = self.visible(y, y);
        for row in &self.rows[r] {
            if let RowKind::Tiles { first, xs, ws } = &row.kind {
                if y < row.y || y >= row.y + row.h {
                    continue;
                }
                for (j, (&tx, &tw)) in xs.iter().zip(ws).enumerate() {
                    if x >= tx && x < tx + tw {
                        return Some(first + j);
                    }
                }
            }
        }
        None
    }

    /// Positions whose tiles overlap `r` (content coords).
    pub fn in_rect(&self, r: Rect) -> Vec<usize> {
        let mut out = Vec::new();
        for row in &self.rows[self.visible(r.y, r.y + r.h)] {
            if let RowKind::Tiles { first, xs, ws } = &row.kind {
                if row.y + row.h < r.y || row.y > r.y + r.h {
                    continue;
                }
                for (j, (&tx, &tw)) in xs.iter().zip(ws).enumerate() {
                    if tx + tw >= r.x && tx <= r.x + r.w {
                        out.push(first + j);
                    }
                }
            }
        }
        out
    }

    /// The position nearest to (x, y): the anchor kept in place while zooming.
    pub fn nearest(&self, x: f32, y: f32) -> Option<usize> {
        if self.row_of.is_empty() {
            return None;
        }
        let i = self.rows.partition_point(|r| r.y + r.h < y);
        let tiles = |k: usize| matches!(self.rows.get(k), Some(Row { kind: RowKind::Tiles { .. }, .. }));
        let k = (i..self.rows.len()).find(|&k| tiles(k)).or_else(|| (0..i).rev().find(|&k| tiles(k)))?;
        let RowKind::Tiles { first, xs, ws } = &self.rows[k].kind else { return None };
        let j = xs.iter().zip(ws).position(|(&tx, &tw)| x < tx + tw).unwrap_or(xs.len() - 1);
        Some(first + j)
    }

    /// Arrow-key movement: left/right through the sequence, up/down to the tile in the
    /// previous/next row closest in x.
    pub fn neighbour(&self, pos: usize, dir: Dir) -> Option<usize> {
        let n = self.row_of.len();
        match dir {
            Dir::Left => pos.checked_sub(1),
            Dir::Right => (pos + 1 < n).then_some(pos + 1),
            Dir::Up | Dir::Down => {
                let here = self.rect(pos)?;
                let cx = here.center().0;
                let mut k = self.row_of[pos] as usize;
                loop {
                    k = if dir == Dir::Up { k.checked_sub(1)? } else { k + 1 };
                    let row = self.rows.get(k)?;
                    if let RowKind::Tiles { first, xs, ws } = &row.kind {
                        let j = xs
                            .iter()
                            .zip(ws)
                            .enumerate()
                            .min_by(|a, b| {
                                let d = |(_, (x, w)): &(usize, (&f32, &f32))| ((*x + *w / 2.0) - cx).abs();
                                d(a).total_cmp(&d(b))
                            })
                            .map(|(j, _)| j)?;
                        return Some(first + j);
                    }
                }
            }
        }
    }
}

/// Splits a sequence into sections by a key (consecutive equal keys = one section).
pub fn sections_by<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for (i, k) in keys.enumerate() {
        match out.last_mut() {
            Some(s) if s.key == k => s.len += 1,
            _ => out.push(Section { key: k.to_string(), start: i, len: 1 }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(width: f32, tile: f32) -> Params {
        Params { width, tile, tile_aspect: 1.0, gap: 2.0, pad: 10.0, header_h: 40.0, top: 50.0, bottom: 20.0 }
    }

    #[test]
    fn square_fills_the_width() {
        let a = vec![1.0; 10];
        let l = build(&a, vec![Section { key: "d".into(), start: 0, len: 10 }], Arrange::Square, params(1020.0, 200.0));
        // 1000 px available, 200 px tiles + 2 px gaps: 4 columns of 248.5
        let r0 = l.rect(0).unwrap();
        let r3 = l.rect(3).unwrap();
        assert_eq!(l.rows[0].kind, RowKind::Header(0));
        assert!((r0.w - 248.5).abs() < 0.01 && r0.w == r0.h);
        assert!((r3.x + r3.w - 1010.0).abs() < 0.01);
        assert_eq!(l.rect(4).unwrap().y, r0.y + r0.h + 2.0);
        assert_eq!(l.rows.len(), 1 + 3);
    }

    #[test]
    fn justified_rows_reach_the_edge_and_last_row_keeps_height() {
        let a = vec![1.5, 0.66, 1.0, 1.5, 1.5, 1.33, 0.75];
        let p = params(820.0, 200.0);
        let l = build(&a, vec![Section { key: "d".into(), start: 0, len: a.len() }], Arrange::Justified, p);
        let tile_rows: Vec<_> = l.rows.iter().filter(|r| matches!(r.kind, RowKind::Tiles { .. })).collect();
        assert!(tile_rows.len() >= 2);
        for r in &tile_rows[..tile_rows.len() - 1] {
            let RowKind::Tiles { xs, ws, .. } = &r.kind else { unreachable!() };
            let end = xs.last().unwrap() + ws.last().unwrap();
            assert!((end - 810.0).abs() < 0.01, "row ends at {end}");
            assert!(r.h <= 200.0 * 1.01);
        }
        let last = tile_rows.last().unwrap();
        assert!(last.h <= 200.0);
        // aspect kept
        let r = l.rect(0).unwrap();
        assert!((r.w / r.h - 1.5).abs() < 0.01);
    }

    #[test]
    fn sections_start_new_rows() {
        let a = vec![1.0; 5];
        let secs = sections_by(["b", "b", "b", "a", "a"].into_iter());
        assert_eq!(secs.len(), 2);
        let l = build(&a, secs, Arrange::Square, params(1020.0, 100.0));
        assert_eq!(l.rect(3).unwrap().x, 10.0);
        assert!(l.rect(3).unwrap().y > l.rect(2).unwrap().y);
    }

    #[test]
    fn visible_hit_nearest_neighbour() {
        let a = vec![1.0; 40];
        let l = build(&a, vec![Section { key: "d".into(), start: 0, len: 40 }], Arrange::Square, params(1020.0, 200.0));
        let r5 = l.rect(5).unwrap();
        let (cx, cy) = r5.center();
        assert_eq!(l.hit(cx, cy), Some(5));
        assert_eq!(l.hit(5.0, cy), None); // in the padding
        assert_eq!(l.nearest(5.0, cy), Some(4));
        let v = l.visible(r5.y, r5.y + 1.0);
        assert!(v.contains(&(l.row_of[5] as usize)));
        assert_eq!(l.neighbour(5, Dir::Up), Some(1));
        assert_eq!(l.neighbour(5, Dir::Down), Some(9));
        assert_eq!(l.neighbour(0, Dir::Left), None);
        assert_eq!(l.neighbour(39, Dir::Right), None);
        assert_eq!(l.neighbour(1, Dir::Up), None);
        assert!(l.height > l.rect(39).unwrap().y);
    }

    #[test]
    fn many_items_fast() {
        let a: Vec<f32> = (0..50_000).map(|i| [1.5, 0.66, 1.0][i % 3]).collect();
        let keys: Vec<String> = (0..50_000).map(|i| format!("{}", i / 37)).collect();
        let secs = sections_by(keys.iter().map(|s| s.as_str()));
        let t = std::time::Instant::now();
        let l = build(&a, secs, Arrange::Justified, params(1600.0, 180.0));
        let el = t.elapsed();
        assert!(l.rect(49_999).is_some());
        // a layout per frame while zooming must be cheap (debug build bound; release ~10x less)
        assert!(el.as_millis() < 400, "{el:?}");
    }
}
