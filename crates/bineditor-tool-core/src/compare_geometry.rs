//! Fixed-position proof for comparison. No byte values or source references
//! are retained by a page. Cuts summarize exact immutable presence geometry.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Fixed {
    at: u64,
    bit: bool,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Fold {
    first: Option<Fixed>,
    last: Option<Fixed>,
    zeros: u64,
    ones: u64,
    min: u64,
    max: u64,
}
impl Fold {
    fn bridge(a: Fixed, b: Fixed) -> (u64, u64) {
        debug_assert!(a.at < b.at);
        let min = u64::from(!a.bit && b.bit);
        let max = ((u128::from(b.at - a.at) + u128::from(b.bit) - u128::from(a.bit)) / 2) as u64;
        (min, max)
    }
    fn piece(r: ByteRange, state: Option<bool>) -> Self {
        match state.filter(|_| !r.is_empty()) {
            None => Self::default(),
            Some(bit) => Self {
                first: Some(Fixed { at: r.start, bit }),
                last: Some(Fixed { at: r.end - 1, bit }),
                zeros: if bit { 0 } else { r.len() },
                ones: if bit { r.len() } else { 0 },
                min: 0,
                max: 0,
            },
        }
    }
    fn join(self, right: Self) -> Self {
        let (Some(l), Some(r)) = (self.last, right.first) else {
            return if self.first.is_some() { self } else { right };
        };
        let (lo, hi) = Self::bridge(l, r);
        Self {
            first: self.first,
            last: right.last,
            zeros: self.zeros + right.zeros,
            ones: self.ones + right.ones,
            min: self.min + right.min + lo,
            max: self.max + right.max + hi,
        }
    }
    fn suffix(self, left: Self, first: Option<Fixed>) -> Option<Self> {
        let zeros = self.zeros.checked_sub(left.zeros)?;
        let ones = self.ones.checked_sub(left.ones)?;
        if zeros == 0 && ones == 0 {
            return Some(Self::default());
        }
        let first = first?;
        let (lo, hi) = left.last.map_or((0, 0), |l| Self::bridge(l, first));
        Some(Self {
            first: Some(first),
            last: self.last,
            zeros,
            ones,
            min: self.min.checked_sub(left.min)?.checked_sub(lo)?,
            max: self.max.checked_sub(left.max)?.checked_sub(hi)?,
        })
    }
    fn prefix(self, right: Self, last: Option<Fixed>) -> Option<Self> {
        let zeros = self.zeros.checked_sub(right.zeros)?;
        let ones = self.ones.checked_sub(right.ones)?;
        if zeros == 0 && ones == 0 {
            return Some(Self::default());
        }
        let last = last?;
        let (lo, hi) = right.first.map_or((0, 0), |r| Self::bridge(last, r));
        Some(Self {
            first: self.first,
            last: Some(last),
            zeros,
            ones,
            min: self.min.checked_sub(right.min)?.checked_sub(lo)?,
            max: self.max.checked_sub(right.max)?.checked_sub(hi)?,
        })
    }
    // Count within an arbitrary half-open interval in scan order, with an
    // entering bit. Fixed endpoints make internal transition bounds additive.
    // An optional required final zero is a separator, not another difference.
    fn bounds(
        self,
        r: ByteRange,
        reverse: bool,
        prior: bool,
        first_zero: bool,
        final_zero: bool,
    ) -> Option<(u64, u64)> {
        let free = |n: u64, p: bool, q: Option<bool>| -> Option<(u64, u64)> {
            if n == 0 {
                return q.is_none_or(|q| q == p).then_some((0, 0));
            }
            let min = u64::from(q == Some(true) && !p);
            let max = ((u128::from(n) + u128::from(q.unwrap_or(true)) - u128::from(p)) / 2) as u64;
            Some((min, max))
        };
        let (Some(first), Some(last)) = (self.first, self.last) else {
            if first_zero {
                if r.is_empty() {
                    return None;
                }
                return free(r.len() - 1, false, final_zero.then_some(false));
            }
            return free(r.len(), prior, final_zero.then_some(false));
        };
        let (first, last, mut leading, trailing, internal_min, internal_max) = if reverse {
            (
                last,
                first,
                r.end - 1 - last.at,
                first.at - r.start,
                (u128::from(self.min) + u128::from(first.bit) - u128::from(last.bit)) as u64,
                (u128::from(self.max) + u128::from(first.bit) - u128::from(last.bit)) as u64,
            )
        } else {
            (
                first,
                last,
                first.at - r.start,
                r.end - 1 - last.at,
                self.min,
                self.max,
            )
        };
        let mut prior = prior;
        if first_zero {
            if leading == 0 && first.bit {
                return None;
            }
            leading = leading.saturating_sub(1);
            prior = false;
        }
        let first_min = u64::from(!prior && first.bit);
        let first_max =
            ((u128::from(leading) + 1 + u128::from(first.bit) - u128::from(prior)) / 2) as u64;
        let (tail_min, tail_max) = free(trailing, last.bit, final_zero.then_some(false))?;
        Some((
            first_min + internal_min + tail_min,
            first_max + internal_max + tail_max,
        ))
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Cut {
    pub(super) at: u64,
    prefix: Fold,
    next: Option<Fixed>,
}
impl Cut {
    pub(super) fn start(total: Fold) -> Self {
        Self {
            at: 0,
            prefix: Fold::default(),
            next: total.first,
        }
    }
    pub(super) fn end(total: Fold) -> Self {
        Self {
            at: u64::MAX,
            prefix: total,
            next: None,
        }
    }
    fn between(self, right: Self) -> Option<Fold> {
        if self.at > right.at {
            return None;
        }
        if self.at == right.at {
            return (self == right).then_some(Fold::default());
        }
        right.prefix.suffix(self.prefix, self.next)
    }
    pub(super) fn allows_run(self, right: Self) -> bool {
        self.at < right.at && self.between(right).is_some_and(|f| f.zeros == 0)
    }
    // The count of new runs between two cuts, under prescribed entering
    // state and optional far separator. Both cuts carry exact fixed structure.
    pub(super) fn allows(
        self,
        right: Self,
        reverse: bool,
        prior: bool,
        first_zero: bool,
        final_zero: bool,
        count: u64,
    ) -> bool {
        self.between(right)
            .and_then(|f| {
                f.bounds(
                    ByteRange {
                        start: self.at,
                        end: right.at,
                    },
                    reverse,
                    prior,
                    first_zero,
                    final_zero,
                )
            })
            .is_some_and(|(lo, hi)| (lo..=hi).contains(&count))
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RunProof {
    pub(super) start: Cut,
    pub(super) end: Cut,
}
impl RunProof {
    pub(super) fn matches(self, r: ByteRange) -> bool {
        self.start.at == r.start && self.end.at == r.end && self.start.allows_run(self.end)
    }
}

#[cfg(test)]
thread_local! { pub(super) static TEST_VISITS:std::cell::Cell<u64>=const{std::cell::Cell::new(0)}; }
#[derive(Clone, Copy)]
pub(super) struct Geometry<'a> {
    pub(super) sources: &'a [CompareSource; 2],
}
impl Geometry<'_> {
    fn coverage(s: &CompareSource, at: u64) -> (ByteRange, bool) {
        let r = s.info.aligned;
        if r.is_empty() {
            return (
                ByteRange {
                    start: 0,
                    end: u64::MAX,
                },
                false,
            );
        }
        if at < r.start {
            return (
                ByteRange {
                    start: 0,
                    end: r.start,
                },
                false,
            );
        }
        if at >= r.end {
            return (
                ByteRange {
                    start: r.end,
                    end: u64::MAX,
                },
                false,
            );
        }
        let (r, has) = s.data.coverage_at(at - s.info.base);
        (
            ByteRange {
                start: r.start + s.info.base,
                end: r.end + s.info.base,
            },
            has,
        )
    }
    pub(super) fn state_at(self, at: u64) -> (ByteRange, Option<bool>) {
        #[cfg(test)]
        TEST_VISITS.with(|v| v.set(v.get() + 1));
        let (a, ha) = Self::coverage(&self.sources[0], at);
        let (b, hb) = Self::coverage(&self.sources[1], at);
        (
            intersect(a, b).expect("both cover query"),
            if ha && hb { None } else { Some(ha != hb) },
        )
    }
    fn nearest(self, at: u64, reverse: bool) -> Option<Fixed> {
        let mut pos = at;
        loop {
            if (reverse && pos == 0) || (!reverse && pos == u64::MAX) {
                return None;
            }
            let addr = if reverse { pos - 1 } else { pos };
            let (r, k) = self.state_at(addr);
            if let Some(bit) = k {
                return Some(Fixed { at: addr, bit });
            }
            // Both sources cover this maximal interval. At its endpoint at
            // least one becomes absent; no distant fragments are walked.
            pos = if reverse { r.start } else { r.end };
        }
    }
}
pub(super) struct Cursor<'a> {
    geometry: Geometry<'a>,
    reverse: bool,
    at: u64,
    fold: Fold,
    total: Option<Fold>,
    cached: Option<(ByteRange, Option<bool>)>,
}
impl<'a> Cursor<'a> {
    pub(super) fn new(
        geometry: Geometry<'a>,
        at: u64,
        reverse: bool,
        seed: Option<(Cut, Fold)>,
    ) -> Option<Self> {
        let (fold, total) = match seed {
            Some((cut, total)) if cut.at == at => (
                if reverse {
                    total.suffix(cut.prefix, cut.next)?
                } else {
                    cut.prefix
                },
                Some(total),
            ),
            None if !reverse => (
                Fold::piece(ByteRange { start: 0, end: at }, Some(false)),
                None,
            ),
            _ => return None,
        };
        Some(Self {
            geometry,
            reverse,
            at,
            fold,
            total,
            cached: None,
        })
    }
    pub(super) fn advance(&mut self, target: u64) -> Option<()> {
        if (self.reverse && target > self.at) || (!self.reverse && target < self.at) {
            return None;
        }
        while self.at != target {
            let addr = if self.reverse { self.at - 1 } else { self.at };
            let (r, state) = match self.cached {
                Some((r, k)) if r.start <= addr && addr < r.end => (r, k),
                _ => {
                    let found = self.geometry.state_at(addr);
                    self.cached = Some(found);
                    found
                }
            };
            let part = if self.reverse {
                ByteRange {
                    start: r.start.max(target),
                    end: self.at,
                }
            } else {
                ByteRange {
                    start: self.at,
                    end: r.end.min(target),
                }
            };
            let piece = Fold::piece(part, state);
            self.fold = if self.reverse {
                piece.join(self.fold)
            } else {
                self.fold.join(piece)
            };
            self.at = if self.reverse { part.start } else { part.end };
        }
        Some(())
    }
    pub(super) fn cut(&mut self, target: u64) -> Option<Cut> {
        self.advance(target)?;
        let (prefix, next) = if self.reverse {
            (
                self.total?
                    .prefix(self.fold, self.geometry.nearest(target, true))?,
                self.fold.first,
            )
        } else {
            (self.fold, self.geometry.nearest(target, false))
        };
        Some(Cut {
            at: target,
            prefix,
            next,
        })
    }
    pub(super) fn complete(&mut self) -> Option<Fold> {
        if let Some(total) = self.total {
            return Some(total);
        }
        self.advance(u64::MAX)?;
        Some(self.fold)
    }
}

#[cfg(test)]
pub(super) fn synthetic_overlapping_free(end: u64, ranges: &[ByteRange]) -> (Fold, Vec<RunProof>) {
    let total = Fold::piece(
        ByteRange {
            start: end,
            end: u64::MAX,
        },
        Some(false),
    );
    let cut = |at| {
        assert!(at <= end);
        Cut {
            at,
            prefix: Fold::default(),
            next: total.first,
        }
    };
    (
        total,
        ranges
            .iter()
            .map(|r| RunProof {
                start: cut(r.start),
                end: cut(r.end),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    // Enumerate actual fixed-position sequences, enumerate representative
    // unknown values separately, and test every cut and endpoint state.
    #[test]
    fn compare_geometry_exact_fixed_position_oracle() {
        let mut checked = 0u64;
        for n in 0..=3u64 {
            for mut code in 0..3u64.pow(n as u32) {
                let mut cells = Vec::new();
                for _ in 0..n {
                    cells.push(match code % 3 {
                        0 => Some(false),
                        1 => Some(true),
                        _ => None,
                    });
                    code /= 3;
                }
                let mut cuts = Vec::new();
                let mut prefix = Fold::default();
                for at in 0..=n {
                    cuts.push(Cut {
                        at,
                        prefix,
                        next: cells
                            .iter()
                            .enumerate()
                            .skip(at as usize)
                            .find_map(|(i, v)| v.map(|bit| Fixed { at: i as u64, bit })),
                    });
                    if at < n {
                        prefix = prefix.join(Fold::piece(
                            ByteRange {
                                start: at,
                                end: at + 1,
                            },
                            cells[at as usize],
                        ));
                    }
                }
                for start in 0..=n {
                    for end in start..=n {
                        let left = cuts[start as usize];
                        let right = cuts[end as usize];
                        let f = left.between(right).unwrap();
                        let mut direct = Fold::default();
                        for at in start..end {
                            direct = direct.join(Fold::piece(
                                ByteRange {
                                    start: at,
                                    end: at + 1,
                                },
                                cells[at as usize],
                            ));
                        }
                        assert_eq!(f, direct);
                        for reverse in [false, true] {
                            for prior in [false, true] {
                                for first_zero in [false, true] {
                                    for final_zero in [false, true] {
                                        let mut possible = [false; 8];
                                        for mask in 0..(1u64 << (end - start)) {
                                            let mut count = 0usize;
                                            let mut prev = prior;
                                            let mut valid = !(first_zero && start == end);
                                            for i in 0..end - start {
                                                let at =
                                                    if reverse { end - 1 - i } else { start + i };
                                                let bit = (mask & (1 << i)) != 0;
                                                if cells[at as usize].is_some_and(|v| v != bit)
                                                    || (i == 0 && first_zero && bit)
                                                {
                                                    valid = false;
                                                }
                                                count += usize::from(!prev && bit);
                                                prev = bit;
                                            }
                                            if final_zero && prev {
                                                valid = false;
                                            }
                                            if valid {
                                                possible[count] = true;
                                            }
                                        }
                                        for count in 0..=n {
                                            assert_eq!(
                                                left.allows(
                                                    right, reverse, prior, first_zero, final_zero,
                                                    count
                                                ),
                                                possible[count as usize],
                                                "cells={cells:?} [{start},{end}) r={reverse} p={prior} first={first_zero} last={final_zero} count={count}"
                                            );
                                            checked += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        println!("fixed-position cut/endpoint oracle checks={checked}");
    }
}
