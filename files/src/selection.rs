//! Finder's selection rules over indices into the visible entries.

use std::collections::BTreeSet;

#[derive(Default, Debug)]
pub struct Selection {
    pub set: BTreeSet<usize>,
    /// Where Shift-ranges start.
    anchor: Option<usize>,
    /// The item keyboard moves from (the last one clicked or moved to).
    pub cursor: Option<usize>,
}

impl Selection {
    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    pub fn contains(&self, i: usize) -> bool {
        self.set.contains(&i)
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn only(&mut self, i: usize) {
        self.set.clear();
        self.set.insert(i);
        self.anchor = Some(i);
        self.cursor = Some(i);
    }

    /// Ctrl-click.
    pub fn toggle(&mut self, i: usize) {
        if !self.set.remove(&i) {
            self.set.insert(i);
        }
        self.anchor = Some(i);
        self.cursor = Some(i);
    }

    /// Shift-click / Shift-arrow: anchor..=i replaces the selection.
    pub fn extend_to(&mut self, i: usize) {
        let a = self.anchor.unwrap_or(i);
        self.set = (a.min(i)..=a.max(i)).collect();
        self.anchor = Some(a);
        self.cursor = Some(i);
    }

    pub fn all(&mut self, n: usize) {
        self.set = (0..n).collect();
        self.anchor = (n > 0).then_some(0);
        self.cursor = n.checked_sub(1);
    }

    /// Arrow keys: moves the cursor by `delta` (clamped to 0..n); with `extend`, as Shift.
    /// With nothing selected, the first arrow selects the first (or last, going back) item.
    pub fn step(&mut self, delta: isize, n: usize, extend: bool) -> Option<usize> {
        if n == 0 {
            return None;
        }
        let to = match self.cursor {
            None => if delta < 0 { n - 1 } else { 0 },
            Some(c) => (c as isize + delta).clamp(0, n as isize - 1) as usize,
        };
        if extend { self.extend_to(to) } else { self.only(to) }
        Some(to)
    }

    /// Drops indices past `n` (after a reload with fewer entries).
    #[allow(dead_code)] // for live reloads (plan P4)
    pub fn clamp(&mut self, n: usize) {
        self.set.retain(|&i| i < n);
        if self.cursor.is_some_and(|c| c >= n) {
            self.cursor = self.set.iter().next_back().copied();
        }
        if self.anchor.is_some_and(|a| a >= n) {
            self.anchor = self.cursor;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_ctrl_shift() {
        let mut s = Selection::default();
        s.only(2);
        s.toggle(5);
        assert_eq!(s.set.iter().copied().collect::<Vec<_>>(), [2, 5]);
        s.extend_to(3);
        assert_eq!(s.set.iter().copied().collect::<Vec<_>>(), [3, 4, 5]);
        s.toggle(4);
        assert_eq!(s.set.iter().copied().collect::<Vec<_>>(), [3, 5]);
    }

    #[test]
    fn arrows() {
        let mut s = Selection::default();
        assert_eq!(s.step(1, 10, false), Some(0));
        assert_eq!(s.step(4, 10, false), Some(4));
        assert_eq!(s.step(2, 10, true), Some(6));
        assert_eq!(s.len(), 3);
        assert_eq!(s.step(100, 10, false), Some(9));
        let mut e = Selection::default();
        assert_eq!(e.step(-1, 10, false), Some(9));
        s.clamp(5);
        assert!(s.set.is_empty() && s.cursor.is_none());
    }
}
