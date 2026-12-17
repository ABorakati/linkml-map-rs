//! Verified recursion-depth tracker for `linkml-map-core::expr::parser`.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Bounded recursion-depth counter used by the expression parser.
///
/// The fields are private behind the type invariant `depth <= max_depth`
/// (`DepthTracker::inv`), so it holds for every tracker the (unverified)
/// parsers can hold, and no operation has a precondition:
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

        /// Every tracker is within its limit.
        #[verifier::type_invariant]
        pub closed spec fn inv(&self) -> bool {
            self.depth <= self.max_depth
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl DepthTracker {
    /// Creates a new tracker at depth `0` with the given `max_depth` limit.
    #[cfg_attr(verus_keep_ghost, verus_spec(r =>
        ensures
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
            r <= self.spec_max_depth(),
    ))]
    pub fn depth(&self) -> usize {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
        }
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
        ensures
            final(self).spec_max_depth() == old(self).spec_max_depth(),
            res.is_ok() <==> old(self).spec_depth() < old(self).spec_max_depth(),
            res.is_ok() ==> final(self).spec_depth() == old(self).spec_depth() + 1,
            res.is_err() ==> final(self).spec_depth() == old(self).spec_depth(),
    ))]
    // Core's parser matches the error as `|()|`; a dedicated error type would touch it.
    #[allow(clippy::result_unit_err)]
    pub fn enter(&mut self) -> Result<(), ()> {
        if self.depth < self.max_depth {
            *self = Self {
                depth: self.depth + 1,
                max_depth: self.max_depth,
            };
            Ok(())
        } else {
            Err(())
        }
    }

    /// Exits one recursion level, saturating at `0` so it never underflows.
    #[cfg_attr(verus_keep_ghost, verus_spec(
        ensures
            final(self).spec_max_depth() == old(self).spec_max_depth(),
            old(self).spec_depth() > 0 ==> final(self).spec_depth() == old(self).spec_depth() - 1,
            old(self).spec_depth() == 0 ==> final(self).spec_depth() == 0,
    ))]
    pub fn exit(&mut self) {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(&*self);
        }
        if self.depth > 0 {
            *self = Self {
                depth: self.depth - 1,
                max_depth: self.max_depth,
            };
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
