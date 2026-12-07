//! Which surfaces of a decoder's pool are in a consumer's hands.
//!
//! A picture handed out in its surface must stay there until the last
//! clone of the frame is gone, even after the decoder has no more use for
//! it as a reference. The consumer lives on other threads and the pool on
//! the worker's, so a dropped frame only posts its surface's index; the
//! worker collects the indices before it looks for a free surface.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};

/// The leases of one surface pool.
pub(crate) struct Leases {
    returned: Receiver<usize>,
    returns: Sender<usize>,
    /// Surfaces a consumer holds.
    out: HashSet<usize>,
    /// Surfaces the decoder released while a consumer held them.
    parked: HashSet<usize>,
    limit: usize,
}

/// One consumer's hold on a surface; dropping it posts the surface back.
pub(crate) struct Lease {
    surface: usize,
    returns: Sender<usize>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // The pool is gone with its decoder: nothing to hand back to.
        let _ = self.returns.send(self.surface);
    }
}

impl Leases {
    /// A pool that lends at most `limit` surfaces at a time.
    pub(crate) fn new(limit: usize) -> Self {
        let (returns, returned) = mpsc::channel();
        Self {
            returned,
            returns,
            out: HashSet::new(),
            parked: HashSet::new(),
            limit,
        }
    }

    /// How many surfaces the pool needs beyond the decoder's own, so that
    /// lent ones never starve it.
    pub(crate) const fn limit(&self) -> usize {
        self.limit
    }

    /// Lends `surface`; `None` when `limit` are out already, and the
    /// picture must be copied instead.
    pub(crate) fn lend(&mut self, surface: usize) -> Option<Lease> {
        self.collect_into(&mut Vec::new());
        if self.out.len() >= self.limit || !self.out.insert(surface) {
            return None;
        }
        Some(Lease {
            surface,
            returns: self.returns.clone(),
        })
    }

    /// The decoder is done with `surface`: whether it is free now, or
    /// only once its consumer returns it.
    pub(crate) fn release(&mut self, surface: usize) -> bool {
        if self.out.contains(&surface) {
            self.parked.insert(surface);
            false
        } else {
            true
        }
    }

    /// Takes in the returned surfaces, pushing onto `free` those the
    /// decoder had released meanwhile.
    pub(crate) fn collect_into(&mut self, free: &mut Vec<usize>) {
        while let Ok(surface) = self.returned.try_recv() {
            self.out.remove(&surface);
            if self.parked.remove(&surface) {
                free.push(surface);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lent_surface_is_free_only_once_both_sides_let_go() {
        let mut leases = Leases::new(2);
        let lease = leases.lend(3).unwrap();
        assert!(!leases.release(3), "still with the consumer");
        let mut free = Vec::new();
        leases.collect_into(&mut free);
        assert!(free.is_empty());

        // Returned from another thread, as a consumer would.
        std::thread::spawn(move || drop(lease)).join().unwrap();
        leases.collect_into(&mut free);
        assert_eq!(free, [3]);
        assert!(leases.release(3), "nobody holds it any more");
    }

    #[test]
    fn a_surface_returned_before_the_decoder_releases_it_is_freed_by_the_decoder() {
        let mut leases = Leases::new(2);
        drop(leases.lend(1).unwrap());
        let mut free = Vec::new();
        leases.collect_into(&mut free);
        assert!(free.is_empty(), "the decoder still references it");
        assert!(leases.release(1));
    }

    #[test]
    fn lending_stops_at_the_limit_and_resumes_when_a_surface_comes_back() {
        let mut leases = Leases::new(2);
        let first = leases.lend(0).unwrap();
        let _second = leases.lend(1).unwrap();
        assert!(leases.lend(2).is_none());
        drop(first);
        assert!(leases.lend(2).is_some());
    }

    #[test]
    fn a_lease_outlives_its_pool() {
        let mut leases = Leases::new(1);
        let lease = leases.lend(0).unwrap();
        drop(leases);
        drop(lease);
    }
}
