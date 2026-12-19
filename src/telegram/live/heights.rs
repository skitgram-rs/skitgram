//! Variable-height prefix index. All geometry is in logical pixels; ranges are
//! half-open. An anchor stores a screen coordinate, not a row number.
use std::{collections::HashMap, ops::Range};
#[derive(Clone, Copy)]
struct Row {
    id: i64,
    height: f32,
    measured: bool,
}
#[derive(Default)]
pub(super) struct Heights {
    rows: Vec<Row>,
    prefix: Vec<f32>,
}
impl Heights {
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn id(&self, n: usize) -> Option<i64> {
        self.rows.get(n).map(|r| r.id)
    }
    pub fn matches(&self, n: usize, id: i64, height: f32) -> bool {
        self.rows
            .get(n)
            .is_some_and(|r| r.id == id && r.measured && (r.height - height).abs() < 0.05)
    }
    pub fn offset(&self, n: usize) -> f32 {
        self.prefix.get(n).copied().unwrap_or_default()
    }
    pub fn extent(&self) -> f32 {
        self.offset(self.len())
    }
    pub fn mean(&self, range: Range<usize>) -> f32 {
        if range.is_empty() {
            return 56.;
        }
        (self.offset(range.end) - self.offset(range.start)) / range.len() as f32
    }
    /// The row a correction keeps still on screen: the first one that starts
    /// at or below `top`. A row cut by the top edge may change height (a photo
    /// or a sticker arriving) without moving anything the reader can see.
    fn anchor(&self, top: f32) -> usize {
        self.prefix
            .partition_point(|p| *p < top - 0.01)
            .min(self.len())
    }
    pub fn range(&self, start: f32, end: f32) -> Range<usize> {
        if self.len() == 0 || end <= start {
            return 0..0;
        }
        let a = self
            .prefix
            .partition_point(|p| *p <= start)
            .saturating_sub(1)
            .min(self.len());
        let b = self.prefix.partition_point(|p| *p < end).min(self.len());
        a..b.max(a)
    }
    pub fn reindex(
        &mut self,
        ids: &[i64],
        replaced: &[(i64, i64)],
        mut estimate: impl FnMut(usize) -> f32,
        top: f32,
    ) -> f32 {
        let previous = self
            .range(top, top + 1.)
            .start
            .min(self.len().saturating_sub(1));
        let map = |id| {
            replaced
                .iter()
                .find(|(old, _)| *old == id)
                .map_or(id, |pair| pair.1)
        };
        let old = self
            .rows
            .iter()
            .copied()
            .enumerate()
            .map(|(i, row)| (map(row.id), (i, row)))
            .collect::<HashMap<_, _>>();
        let mut nearest = None;
        self.rows = ids
            .iter()
            .copied()
            .enumerate()
            .map(|(i, id)| {
                if let Some(&(j, row)) = old.get(&id) {
                    let score = (j.abs_diff(previous), j < previous);
                    if nearest.is_none_or(|(best, _, _)| score < best) {
                        nearest = Some((score, j, i));
                    }
                    Row { id, ..row }
                } else {
                    Row {
                        id,
                        height: estimate(i).max(1.),
                        measured: false,
                    }
                }
            })
            .collect();
        let screen_y = nearest.map(|(_, j, _)| self.offset(j) - top);
        self.rebuild(0);
        nearest
            .zip(screen_y)
            .map_or(top, |((_, _, i), y)| self.offset(i) - y)
    }
    fn rebuild(&mut self, start: usize) {
        self.prefix.resize(self.rows.len() + 1, 0.);
        for i in start..self.len() {
            self.prefix[i + 1] = self.prefix[i] + self.rows[i].height;
        }
    }
    // A changed visible row keeps its last known height until Slint returns
    // the actual layout. Offscreen rows may use estimates after a font/width change.
    pub fn resize(
        &mut self,
        mut estimate: impl FnMut(usize) -> f32,
        top: f32,
        live: Range<usize>,
    ) -> f32 {
        let index = self.anchor(top);
        let old = self.offset(index);
        for (i, row) in self.rows.iter_mut().enumerate() {
            if !live.contains(&i) {
                row.height = estimate(i).max(1.);
                row.measured = false;
            }
        }
        self.rebuild(0);
        top + (self.offset(index) - old)
    }
    pub fn measure(
        &mut self,
        changes: impl IntoIterator<Item = (usize, i64, f32)>,
        top: f32,
    ) -> f32 {
        let index = self.anchor(top);
        let old = self.offset(index);
        let mut dirty = self.len();
        for (i, id, h) in changes {
            let Some(row) = self.rows.get_mut(i).filter(|r| r.id == id) else {
                continue;
            };
            if !h.is_finite() || !(1.0..=1_000_000.).contains(&h) {
                continue;
            }
            row.measured = true;
            if (row.height - h).abs() > 0.05 {
                row.height = h;
                dirty = dirty.min(i);
            }
        }
        if dirty < self.len() {
            self.rebuild(dirty);
        }
        top + (self.offset(index) - old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_and_removal() {
        let mut map = Heights::default();
        map.reindex(&[4, 5, 6, 7], &[], |_| 50., 0.);
        assert_eq!(map.range(50., 100.), 1..2);
        assert_eq!(map.range(-30., 1.), 0..1);
        assert_eq!(map.range(209., 240.), 4..4);
        let top = map.reindex(&[1, 2, 4, 5, 6, 7], &[], |_| 124., 60.);
        assert_eq!(top, 308.);
        let top = map.reindex(&[1, 2, 4, 6, 7], &[], |_| 0., top);
        assert_eq!(map.offset(3) - top, 40.);
        let top = map.reindex(&[1, 2, 4, 60, 70], &[(6, 60), (7, 70)], |_| 0., top);
        assert_eq!(map.id(3), Some(60));
        assert_eq!(map.offset(3) - top, 40.);
    }
    #[test]
    fn reaction_footer_growth_keeps_next_visible_row_in_place() {
        let mut h = Heights::default();
        h.reindex(&[4, 5, 6, 7], &[], |_| 50., 0.);
        let top = 70.;
        let before = h.offset(2) - top;
        // The clipped row above gets the same 36px footer as Bubble.
        let adjusted = h.measure([(1, 5, 86.)], top);
        assert_eq!(adjusted, top + 36.);
        assert_eq!(h.offset(2) - adjusted, before);
        assert_eq!(h.measure([(1, 5, 50.)], adjusted), top);
    }

    #[test]
    fn random_variable_measurements_keep_anchor() {
        let mut h = Heights::default();
        let mut seed = 12345678u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            seed >> 32
        };
        let ids = (1..=10000).collect::<Vec<_>>();
        h.reindex(&ids, &[], |_| (30 + next() % 400) as f32, 0.);
        for _ in 0..400 {
            let top = next() as f32 % (h.extent() - 800.);
            let i = h.anchor(top);
            let y = h.offset(i) - top;
            let j = next() as usize % (i + 1).min(h.len());
            let fresh = h.measure([(j, ids[j], (25 + next() % 800) as f32)], top);
            assert!((h.offset(i) - fresh - y).abs() < 0.51);
            let before = h.extent();
            h.measure([(j, -1, 12.)], fresh);
            assert_eq!(before, h.extent());
        }
    }
    #[test]
    fn row_cut_by_the_top_edge_grows_upward() {
        let mut h = Heights::default();
        h.reindex(&[1, 2, 3], &[], |_| 100., 0.);
        // Row 1 shows its lower 30 px; row 2 starts 30 px below the edge.
        let top = h.measure([(1, 2, 400.)], 170.);
        assert_eq!(h.offset(2) - top, 30.);
        // A row fully above the edge shifts the coordinates as before.
        let top = h.measure([(0, 1, 50.)], top);
        assert_eq!(h.offset(2) - top, 30.);
    }
}
