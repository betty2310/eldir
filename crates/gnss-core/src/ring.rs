//! A bounded history that is cheap to copy.
//!
//! The receiver thread copies its whole state for the UI about 20 times per
//! second. A plain `Vec` history would be copied in full each time. A
//! [`Ring`] keeps its items in shared chunks, so a copy clones one pointer
//! per chunk and the next push copies at most one chunk.

use std::collections::VecDeque;
use std::sync::Arc;

const CHUNK_LEN: usize = 256;

/// The newest `capacity` items pushed, oldest first.
#[derive(Clone, Debug)]
pub struct Ring<T> {
    chunks: VecDeque<Arc<Vec<T>>>,
    /// Items of the first chunk that fell out of the ring.
    skipped: usize,
    len: usize,
    capacity: usize,
}

impl<T: Clone> Ring<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            skipped: 0,
            len: 0,
            capacity: capacity.max(1),
        }
    }

    pub fn push(&mut self, item: T) {
        match self.chunks.back_mut() {
            Some(last) if last.len() < CHUNK_LEN => Arc::make_mut(last).push(item),
            _ => {
                let mut chunk = Vec::with_capacity(CHUNK_LEN);
                chunk.push(item);
                self.chunks.push_back(Arc::new(chunk));
            }
        }
        self.len += 1;
        if self.len > self.capacity {
            self.len -= 1;
            self.skipped += 1;
            if self.skipped == CHUNK_LEN {
                self.chunks.pop_front();
                self.skipped = 0;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The item at `index`, where 0 is the oldest item kept.
    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= self.len {
            return None;
        }
        let at = index + self.skipped;
        self.chunks.get(at / CHUNK_LEN)?.get(at % CHUNK_LEN)
    }

    pub fn last(&self) -> Option<&T> {
        self.chunks.back()?.last()
    }

    /// Changes the newest item. A copy of the ring keeps the old one.
    pub fn last_mut(&mut self) -> Option<&mut T> {
        Arc::make_mut(self.chunks.back_mut()?).last_mut()
    }

    /// The index of the first item for which `before` is false, or the
    /// length. The items must be sorted by it, as for a slice.
    pub fn partition_point(&self, before: impl Fn(&T) -> bool) -> usize {
        let (mut low, mut high) = (0, self.len);
        while low < high {
            let mid = low + (high - low) / 2;
            match self.get(mid) {
                Some(item) if before(item) => low = mid + 1,
                _ => high = mid,
            }
        }
        low
    }

    /// Oldest item first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + '_ {
        self.chunks.iter().enumerate().flat_map(move |(ix, chunk)| {
            let skipped = if ix == 0 { self.skipped } else { 0 };
            chunk[skipped..].iter()
        })
    }

    pub fn clear(&mut self) {
        self.chunks.clear();
        self.skipped = 0;
        self.len = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_items_in_order() {
        let mut ring = Ring::new(600);
        for n in 0..2000u32 {
            ring.push(n);
            assert!(ring.len() <= 600);
        }
        assert_eq!(ring.len(), 600);
        assert_eq!(ring.get(0), Some(&1400));
        assert_eq!(ring.get(599), Some(&1999));
        assert_eq!(ring.get(600), None);
        assert_eq!(ring.last(), Some(&1999));
        assert!(ring.iter().copied().eq(1400..2000));
    }

    #[test]
    fn a_copy_does_not_see_later_pushes() {
        let mut ring = Ring::new(1000);
        (0..300u32).for_each(|n| ring.push(n));
        let copy = ring.clone();
        (300..700u32).for_each(|n| ring.push(n));
        *ring.last_mut().unwrap() = 1000;

        assert!(copy.iter().copied().eq(0..300));
        assert!(ring.iter().copied().eq((0..699).chain([1000])));

        let copy = ring.clone();
        *ring.last_mut().unwrap() = 1;
        assert_eq!(copy.last(), Some(&1000));
    }
}
