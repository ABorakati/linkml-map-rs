//! Verified f-string and bracket-nesting tracker for `linkml-map-core::expr::lexer`.
//!
//! Tracks open bracket depth (`level`), the current f-string replacement field's
//! minimum bracket depth (`bracket_floor`), and nested f-string field depth
//! (`fstring_level`), matching CPython's `Parser/tokenizer.c` limits
//! (`MAXLEVEL = 200`, `MAXFSTRINGLEVEL = 150`).

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// How many brackets (`(`, `[`, `{`) may be open at once. CPython's tokenizer
/// (`MAXLEVEL` in `tokenizer.c`) raises `SyntaxError: too many nested
/// parentheses` for a 201st; stopping here also bounds the parser's recursion.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_BRACKET_LEVEL: usize = 200;

/// How deeply f-string fields may nest (CPython's `MAXFSTRINGLEVEL`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_FSTRING_LEVEL: usize = 150;

/// Error returned when entering an f-string replacement field would exceed a
/// nesting limit.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FStringEnterError {
    /// `fstring_level >= MAX_FSTRING_LEVEL` (`"f-string: expressions nested too deeply"`).
    TooManyFStrings,
    /// `level >= MAX_BRACKET_LEVEL` (`"too many nested parentheses"`).
    TooManyBrackets,
}

/// Snapshot of `(level, bracket_floor)` saved before entering an f-string
/// replacement field and restored on exit.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BracketSave {
    pub level: usize,
    pub bracket_floor: usize,
}

/// Bracket and f-string nesting state machine for the expression lexer.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BracketTracker {
    /// Open brackets, counting the braces of f-string replacement fields.
    level: usize,
    /// Minimum `level` that closing brackets in the current f-string field may
    /// decrement down to, so unmatched `)`/`]`/`}` cannot underflow the field's `{`.
    bracket_floor: usize,
    /// Replacement fields currently being lexed (nested f-strings).
    fstring_level: usize,
}

crate::verus_only! {
    impl BracketSave {
        /// A saved bracket snapshot is valid when its floor does not exceed its
        /// level and its level is within `MAX_BRACKET_LEVEL`.
        pub open spec fn valid(&self) -> bool {
            self.bracket_floor <= self.level && self.level <= MAX_BRACKET_LEVEL
        }
    }

    impl BracketTracker {
        pub closed spec fn spec_level(&self) -> usize {
            self.level
        }

        pub closed spec fn spec_bracket_floor(&self) -> usize {
            self.bracket_floor
        }

        pub closed spec fn spec_fstring_level(&self) -> usize {
            self.fstring_level
        }

        /// State invariant preserved by every `BracketTracker` operation:
        /// - `bracket_floor <= level` (closing brackets inside an f-string field
        ///   cannot drop below the field's opening `{`)
        /// - `level <= MAX_BRACKET_LEVEL` (bracket depth is bounded)
        /// - `fstring_level <= MAX_FSTRING_LEVEL` (f-string nesting is bounded)
        pub open spec fn inv(&self) -> bool {
            self.spec_bracket_floor() <= self.spec_level()
                && self.spec_level() <= MAX_BRACKET_LEVEL
                && self.spec_fstring_level() <= MAX_FSTRING_LEVEL
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl Default for BracketTracker {
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.inv(),
            res.spec_level() == 0,
            res.spec_bracket_floor() == 0,
            res.spec_fstring_level() == 0,
    ))]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl BracketTracker {
    /// Create a fresh tracker at top level (`level = 0`, `bracket_floor = 0`,
    /// `fstring_level = 0`).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.inv(),
            res.spec_level() == 0,
            res.spec_bracket_floor() == 0,
            res.spec_fstring_level() == 0,
    ))]
    pub fn new() -> Self {
        Self {
            level: 0,
            bracket_floor: 0,
            fstring_level: 0,
        }
    }

    /// Current open bracket depth.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == self.spec_level(),
    ))]
    pub fn level(&self) -> usize {
        self.level
    }

    /// True when outside all brackets (`level == 0`).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures res == (self.spec_level() == 0),
    ))]
    pub fn is_top_level(&self) -> bool {
        self.level == 0
    }

    /// Open a bracket (`(`, `[`, or `{`), returning `Err(())` when already at
    /// [`MAX_BRACKET_LEVEL`].
    #[allow(clippy::result_unit_err)]
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_bracket_floor() == old(self).spec_bracket_floor(),
            final(self).spec_fstring_level() == old(self).spec_fstring_level(),
            match res {
                Ok(()) => old(self).spec_level() < MAX_BRACKET_LEVEL
                    && final(self).spec_level() == old(self).spec_level() + 1,
                Err(()) => old(self).spec_level() == MAX_BRACKET_LEVEL
                    && final(self).spec_level() == old(self).spec_level(),
            },
    ))]
    pub fn open_bracket(&mut self) -> Result<(), ()> {
        if self.level >= MAX_BRACKET_LEVEL {
            return Err(());
        }
        self.level += 1;
        Ok(())
    }

    /// Close a bracket (`)`, `]`, or `}`), clamping at `bracket_floor` so
    /// unmatched closers never underflow `0` or the enclosing f-string field's `{`.
    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_bracket_floor() == old(self).spec_bracket_floor(),
            final(self).spec_fstring_level() == old(self).spec_fstring_level(),
            final(self).spec_level() >= final(self).spec_bracket_floor(),
            if old(self).spec_level() > old(self).spec_bracket_floor() {
                final(self).spec_level() == old(self).spec_level() - 1
            } else {
                final(self).spec_level() == old(self).spec_level()
            },
    ))]
    pub fn close_bracket(&mut self) {
        if self.level > self.bracket_floor {
            self.level -= 1;
        }
    }

    /// Enter an f-string replacement field `{...}`: checks `fstring_level`
    /// first, then `level`, opens a bracket, raises `bracket_floor` to the new
    /// `level`, and increments `fstring_level`.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            match res {
                Ok(save) => old(self).spec_fstring_level() < MAX_FSTRING_LEVEL
                    && old(self).spec_level() < MAX_BRACKET_LEVEL
                    && save.valid()
                    && save.level == old(self).spec_level()
                    && save.bracket_floor == old(self).spec_bracket_floor()
                    && final(self).spec_level() == old(self).spec_level() + 1
                    && final(self).spec_bracket_floor() == final(self).spec_level()
                    && final(self).spec_fstring_level() == old(self).spec_fstring_level() + 1,
                Err(FStringEnterError::TooManyFStrings) =>
                    old(self).spec_fstring_level() == MAX_FSTRING_LEVEL
                    && final(self).spec_level() == old(self).spec_level()
                    && final(self).spec_bracket_floor() == old(self).spec_bracket_floor()
                    && final(self).spec_fstring_level() == old(self).spec_fstring_level(),
                Err(FStringEnterError::TooManyBrackets) =>
                    old(self).spec_fstring_level() < MAX_FSTRING_LEVEL
                    && old(self).spec_level() == MAX_BRACKET_LEVEL
                    && final(self).spec_level() == old(self).spec_level()
                    && final(self).spec_bracket_floor() == old(self).spec_bracket_floor()
                    && final(self).spec_fstring_level() == old(self).spec_fstring_level(),
            },
    ))]
    pub fn enter_fstring_field(&mut self) -> Result<BracketSave, FStringEnterError> {
        if self.fstring_level >= MAX_FSTRING_LEVEL {
            return Err(FStringEnterError::TooManyFStrings);
        }
        let save = BracketSave {
            level: self.level,
            bracket_floor: self.bracket_floor,
        };
        if self.open_bracket().is_err() {
            return Err(FStringEnterError::TooManyBrackets);
        }
        self.bracket_floor = self.level;
        self.fstring_level += 1;
        Ok(save)
    }

    /// Exit an f-string replacement field, restoring the saved `(level,
    /// bracket_floor)` and decrementing `fstring_level`.
    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires
            old(self).inv(),
            old(self).spec_fstring_level() > 0,
            save.valid(),
        ensures
            final(self).inv(),
            final(self).spec_level() == save.level,
            final(self).spec_bracket_floor() == save.bracket_floor,
            final(self).spec_fstring_level() == old(self).spec_fstring_level() - 1,
    ))]
    pub fn exit_fstring_field(&mut self, save: BracketSave) {
        self.level = save.level;
        self.bracket_floor = save.bracket_floor;
        self.fstring_level -= 1;
    }
}

crate::verus_only! {
    /// Proof lemma: entering an f-string field, performing any balanced or
    /// unbalanced sequence of `open_bracket` / `close_bracket` operations
    /// inside the field (represented by any post-body state `after_body` that
    /// still satisfies `inv()` and has the same `fstring_level`), and exiting
    /// with the saved `BracketSave` restores the exact pre-entry
    /// `(level, bracket_floor, fstring_level)` and preserves `inv()`.
    pub proof fn lemma_fstring_enter_exit_roundtrip(
        before: BracketTracker,
        save: BracketSave,
        entered: BracketTracker,
        after_body: BracketTracker,
        after_exit: BracketTracker,
    )
        requires
            before.inv(),
            before.spec_fstring_level() < MAX_FSTRING_LEVEL,
            before.spec_level() < MAX_BRACKET_LEVEL,
            save.valid(),
            save.level == before.spec_level(),
            save.bracket_floor == before.spec_bracket_floor(),
            entered.inv(),
            entered.spec_level() == before.spec_level() + 1,
            entered.spec_bracket_floor() == entered.spec_level(),
            entered.spec_fstring_level() == before.spec_fstring_level() + 1,
            after_body.inv(),
            after_body.spec_fstring_level() == entered.spec_fstring_level(),
            after_exit.inv(),
            after_exit.spec_level() == save.level,
            after_exit.spec_bracket_floor() == save.bracket_floor,
            after_exit.spec_fstring_level() == after_body.spec_fstring_level() - 1,
        ensures
            after_exit.inv(),
            after_exit.spec_level() == before.spec_level(),
            after_exit.spec_bracket_floor() == before.spec_bracket_floor(),
            after_exit.spec_fstring_level() == before.spec_fstring_level(),
    {
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    #[test]
    fn bracket_limits_and_floor_clamping() {
        let mut t = BracketTracker::new();
        assert!(t.is_top_level());
        assert_eq!(t.level(), 0);

        // Closing at top level does not underflow.
        t.close_bracket();
        assert_eq!(t.level(), 0);

        // Opening up to MAX_BRACKET_LEVEL succeeds; one more fails.
        for expected in 1..=MAX_BRACKET_LEVEL {
            assert_eq!(t.open_bracket(), Ok(()));
            assert_eq!(t.level(), expected);
        }
        assert_eq!(t.open_bracket(), Err(()));
        assert_eq!(t.level(), MAX_BRACKET_LEVEL);

        // Closing back to 0 works cleanly.
        for expected in (0..MAX_BRACKET_LEVEL).rev() {
            t.close_bracket();
            assert_eq!(t.level(), expected);
        }
        assert!(t.is_top_level());
    }

    #[test]
    fn fstring_enter_exit_and_floor() {
        let mut t = BracketTracker::new();
        assert_eq!(t.open_bracket(), Ok(()));
        assert_eq!(t.level(), 1);

        let save = t.enter_fstring_field().expect("enter f-string field");
        assert_eq!(t.level(), 2);

        // Unmatched closing brackets inside the field cannot drop below floor (2).
        t.close_bracket();
        t.close_bracket();
        assert_eq!(t.level(), 2);

        // Nested brackets inside the field can open and close normally.
        assert_eq!(t.open_bracket(), Ok(()));
        assert_eq!(t.level(), 3);
        t.close_bracket();
        assert_eq!(t.level(), 2);

        // Exiting restores pre-entry level and floor even if extra brackets were left open.
        assert_eq!(t.open_bracket(), Ok(()));
        t.exit_fstring_field(save);
        assert_eq!(t.level(), 1);
        t.close_bracket();
        assert!(t.is_top_level());
    }

    #[test]
    fn fstring_nesting_limit() {
        let mut t = BracketTracker::new();
        let mut saves = Vec::new();
        for _ in 0..MAX_FSTRING_LEVEL {
            saves.push(t.enter_fstring_field().expect("within fstring limit"));
        }
        assert_eq!(
            t.enter_fstring_field(),
            Err(FStringEnterError::TooManyFStrings)
        );
        while let Some(save) = saves.pop() {
            t.exit_fstring_field(save);
        }
        assert!(t.is_top_level());
    }

    #[test]
    fn fstring_respects_bracket_limit() {
        let mut t = BracketTracker::new();
        for _ in 0..MAX_BRACKET_LEVEL {
            assert_eq!(t.open_bracket(), Ok(()));
        }
        assert_eq!(
            t.enter_fstring_field(),
            Err(FStringEnterError::TooManyBrackets)
        );
    }
}
