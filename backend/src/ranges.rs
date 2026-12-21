//! Sorted, disjoint, half-open byte ranges.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeSet(pub Vec<(u64, u64)>);

impl RangeSet {
    pub fn insert(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        let (mut s, mut e) = (start, end);
        let mut out = Vec::with_capacity(self.0.len() + 1);
        let mut placed = false;
        for &(a, b) in &self.0 {
            if b < s {
                out.push((a, b));
            } else if a > e {
                if !placed {
                    out.push((s, e));
                    placed = true;
                }
                out.push((a, b));
            } else {
                s = s.min(a);
                e = e.max(b);
            }
        }
        if !placed {
            out.push((s, e));
        }
        self.0 = out;
    }

    pub fn len(&self) -> u64 {
        self.0.iter().map(|(a, b)| b - a).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn covers(&self, start: u64, end: u64) -> bool {
        start >= end || self.0.iter().any(|&(a, b)| a <= start && b >= end)
    }

    /// First uncovered range within [from, to).
    pub fn first_gap(&self, from: u64, to: u64) -> Option<(u64, u64)> {
        let mut cur = from;
        for &(a, b) in &self.0 {
            if b <= cur {
                continue;
            }
            if a > cur {
                return Some((cur, a.min(to))).filter(|(s, e)| s < e);
            }
            cur = b;
            if cur >= to {
                return None;
            }
        }
        (cur < to).then_some((cur, to))
    }

    /// Drops everything at or beyond `limit` (used when a size is re-validated).
    pub fn clamp(&mut self, limit: u64) {
        self.0.retain(|&(a, _)| a < limit);
        if let Some(last) = self.0.last_mut() {
            last.1 = last.1.min(limit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_and_finds_gaps() {
        let mut r = RangeSet::default();
        r.insert(10, 20);
        r.insert(30, 40);
        r.insert(20, 25);
        assert_eq!(r.0, vec![(10, 25), (30, 40)]);
        assert_eq!(r.first_gap(0, 50), Some((0, 10)));
        assert_eq!(r.first_gap(10, 50), Some((25, 30)));
        assert_eq!(r.first_gap(30, 40), None);
        r.insert(0, 50);
        assert_eq!(r.0, vec![(0, 50)]);
        assert!(r.covers(0, 50));
        assert_eq!(r.len(), 50);
        r.insert(60, 70);
        r.insert(50, 60);
        assert_eq!(r.0, vec![(0, 70)]);
        r.clamp(65);
        assert_eq!(r.0, vec![(0, 65)]);
    }
}
