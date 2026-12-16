//! Verified recursion-depth tracker for `linkml-map-core::expr::parser`.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Bounded recursion-depth counter used by the expression parser.
///
/// Maintains the invariant `depth <= max_depth` across all operations:
/// - [`DepthTracker::enter`] increments `depth` by 1 iff `depth < max_depth`,
///   otherwise returns `Err(())` without modifying `depth`.
/// - [`DepthTracker::exit`] decrements `depth` by 1 when `depth > 0`, saturating
///   at `0` so it can never underflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct DepthTracker {
    depth: usize,
    max_depth: usize,
}

crate::verus_only! {
    impl DepthTracker {
        pub closed spec fn spec_depth(&self) -> usize {
            self.depth
        }

        pub closed spec fn spec_max_depth(&self) -> usize {
            self.max_depth
        }

        pub open spec fn inv(&self) -> bool {
            self.spec_depth() <= self.spec_max_depth()
        }

        pub closed spec fn spec_after_enter(self) -> Self {
            if self.depth < self.max_depth {
                DepthTracker {
                    depth: (self.depth + 1) as usize,
                    max_depth: self.max_depth,
                }
            } else {
                self
            }
        }

        pub closed spec fn spec_after_exit(self) -> Self {
            if self.depth > 0 {
                DepthTracker {
                    depth: (self.depth - 1) as usize,
                    max_depth: self.max_depth,
                }
            } else {
                self
            }
        }
    }

    /// A successful `enter()` followed by `exit()` restores the exact `depth`
    /// and preserves `inv()` and `max_depth`.
    pub proof fn lemma_enter_exit_roundtrip(
        t0: DepthTracker,
        t1: DepthTracker,
        t2: DepthTracker,
    )
        requires
            t0.inv(),
            t0.spec_depth() < t0.spec_max_depth(),
            t1.inv(),
            t1.spec_max_depth() == t0.spec_max_depth(),
            t1.spec_depth() == t0.spec_depth() + 1,
            t2.inv(),
            t2.spec_max_depth() == t1.spec_max_depth(),
            t1.spec_depth() > 0 ==> t2.spec_depth() == t1.spec_depth() - 1,
            t1.spec_depth() == 0 ==> t2.spec_depth() == 0,
        ensures
            t2.spec_depth() == t0.spec_depth(),
            t2.spec_max_depth() == t0.spec_max_depth(),
            t2.inv(),
    {
    }

    /// Ghost-transition form: `spec_after_enter` followed by `spec_after_exit`
    /// is the identity whenever `depth < max_depth`.
    pub proof fn lemma_spec_enter_exit_identity(t: DepthTracker)
        requires
            t.inv(),
            t.spec_depth() < t.spec_max_depth(),
        ensures
            t.spec_after_enter().inv(),
            t.spec_after_enter().spec_after_exit() == t,
    {
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl DepthTracker {
    /// Creates a new tracker at depth `0` with the given `max_depth` limit.
    #[cfg_attr(verus_keep_ghost, verus_spec(r =>
        ensures
            r.inv(),
            r.spec_depth() == 0,
            r.spec_max_depth() == max_depth,
    ))]
    pub fn new(max_depth: usize) -> Self {
        Self {
            depth: 0,
            max_depth,
        }
    }

    /// Returns the current recursion depth.
    #[cfg_attr(verus_keep_ghost, verus_spec(r =>
        ensures
            r == self.spec_depth(),
    ))]
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Returns the configured maximum recursion depth.
    #[cfg_attr(verus_keep_ghost, verus_spec(r =>
        ensures
            r == self.spec_max_depth(),
    ))]
    pub fn max_depth(&self) -> usize {
        self.max_depth
    }

    /// Enters one recursion level if `depth < max_depth`, returning `Err(())`
    /// if the limit has already been reached.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_max_depth() == old(self).spec_max_depth(),
            res.is_ok() <==> old(self).spec_depth() < old(self).spec_max_depth(),
            res.is_ok() ==> final(self).spec_depth() == old(self).spec_depth() + 1,
            res.is_err() ==> final(self).spec_depth() == old(self).spec_depth(),
    ))]
    pub fn enter(&mut self) -> Result<(), ()> {
        if self.depth < self.max_depth {
            self.depth += 1;
            Ok(())
        } else {
            Err(())
        }
    }

    /// Exits one recursion level, saturating at `0` so it never underflows.
    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_max_depth() == old(self).spec_max_depth(),
            old(self).spec_depth() > 0 ==> final(self).spec_depth() == old(self).spec_depth() - 1,
            old(self).spec_depth() == 0 ==> final(self).spec_depth() == 0,
    ))]
    pub fn exit(&mut self) {
        if self.depth > 0 {
            self.depth -= 1;
        }
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::DepthTracker;

    #[test]
    fn enter_exit_respects_bound_and_saturates_at_zero() {
        let mut tracker = DepthTracker::new(2);
        assert_eq!(tracker.depth(), 0);
        assert_eq!(tracker.max_depth(), 2);

        // Exiting at 0 saturates at 0.
        tracker.exit();
        assert_eq!(tracker.depth(), 0);

        assert_eq!(tracker.enter(), Ok(()));
        assert_eq!(tracker.depth(), 1);
        assert_eq!(tracker.enter(), Ok(()));
        assert_eq!(tracker.depth(), 2);

        // At max_depth: enter fails and leaves depth unchanged.
        assert_eq!(tracker.enter(), Err(()));
        assert_eq!(tracker.depth(), 2);

        tracker.exit();
        assert_eq!(tracker.depth(), 1);
        tracker.exit();
        assert_eq!(tracker.depth(), 0);
        tracker.exit();
        assert_eq!(tracker.depth(), 0);
    }

    #[test]
    fn zero_max_depth_rejects_first_enter() {
        let mut tracker = DepthTracker::new(0);
        assert_eq!(tracker.enter(), Err(()));
        assert_eq!(tracker.depth(), 0);
    }
}
