//! A set of half-open byte ranges, merged as they are inserted.
use std::collections::BTreeMap;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RangeSet {
    map: BTreeMap<u64, u64>,
    total: u64,
}

impl RangeSet {
    pub fn insert(&mut self, mut start: u64, mut end: u64) {
        if start >= end {
            return;
        }
        // Absorb every existing range that overlaps or touches the new one.
        while let Some((&s, &e)) = self.map.range(..=end).next_back() {
            if e < start {
                break;
            }
            self.map.remove(&s);
            self.total -= e - s;
            start = start.min(s);
            end = end.max(e);
        }
        self.map.insert(start, end);
        self.total += end - start;
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn covers(&self, start: u64, end: u64) -> bool {
        start >= end
            || self.map.range(..=start).next_back().is_some_and(|(_, &e)| e >= end)
    }

    /// Parts of `[start, end)` that are not in the set.
    pub fn missing(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut at = start;
        if let Some((_, &e)) = self.map.range(..=start).next_back() {
            at = at.max(e);
        }
        for (&s, &e) in self.map.range(start..end.max(start)) {
            if s > at {
                out.push((at, s));
            }
            at = at.max(e);
        }
        if at < end {
            out.push((at, end));
        }
        out
    }

    pub fn to_vec(&self) -> Vec<(u64, u64)> {
        self.map.iter().map(|(&s, &e)| (s, e)).collect()
    }

    pub fn from_ranges(v: &[(u64, u64)]) -> Self {
        let mut r = Self::default();
        for &(s, e) in v {
            r.insert(s, e);
        }
        r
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
        assert_eq!(r.missing(0, 50), vec![(0, 10), (20, 30), (40, 50)]);
        assert_eq!(r.missing(12, 35), vec![(20, 30)]);
        r.insert(20, 30);
        assert_eq!(r.to_vec(), vec![(10, 40)]);
        assert_eq!(r.total(), 30);
        assert!(r.covers(15, 40) && !r.covers(5, 12));
        r.insert(0, 100);
        assert_eq!((r.to_vec(), r.total()), (vec![(0, 100)], 100));
    }

    #[test]
    fn matches_a_naive_model() {
        let mut seed = 7u64;
        let mut rnd = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..200 {
            let (mut r, mut model) = (RangeSet::default(), [false; 64]);
            for _ in 0..12 {
                let (a, b) = (rnd(64), rnd(64));
                r.insert(a, b);
                (a..b).for_each(|i| model[i as usize] = true);
                assert_eq!(r.total(), model.iter().filter(|x| **x).count() as u64);
                let (lo, hi) = (rnd(64), rnd(64));
                let want: Vec<u64> = (lo..hi).filter(|&i| !model[i as usize]).collect();
                let got: Vec<u64> = r.missing(lo, hi).iter().flat_map(|&(s, e)| s..e).collect();
                assert_eq!(got, want);
            }
        }
    }
}
