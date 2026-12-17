//! Verified f-string and bracket-nesting tracker for `linkml-map-core::expr::lexer`.
//!
//! Tracks open bracket depth (`level`), the current f-string replacement field's
//! minimum bracket depth (`bracket_floor`), and nested f-string field depth
//! (`fstring_level`), matching CPython's `Parser/tokenizer.c` limits
//! (`MAXLEVEL = 200`, `MAXFSTRINGLEVEL = 150`).
//!
//! Both types keep their fields private behind a `#[verifier::type_invariant]`,
//! so the bounds hold for every value the (unverified) lexer can hold, and no
//! operation has a precondition: each is free of overflow and underflow
//! whatever order the lexer calls them in. `exit_fstring_field` restores the
//! whole state saved by its `enter_fstring_field`, `fstring_level` included,
//! even if a nested field was left without its own exit.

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

/// Snapshot of the whole tracker (`level`, `bracket_floor`, `fstring_level`)
/// saved before entering an f-string replacement field and restored on exit.
///
/// The fields are private and [`BracketTracker::enter_fstring_field`] is the
/// only constructor, so every save satisfies the type invariant
/// `BracketSave::valid`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BracketSave {
    level: usize,
    bracket_floor: usize,
    fstring_level: usize,
}

/// Bracket and f-string nesting state machine for the expression lexer.
///
/// The fields are private and every constructor and operation is verified, so
/// every tracker satisfies the type invariant `BracketTracker::inv`: no
/// operation has a precondition its (unverified) caller must establish.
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
    /// The bounds every tracker state satisfies:
    /// - `bracket_floor <= level` (closing brackets inside an f-string field
    ///   cannot drop below the field's opening `{`)
    /// - `level <= MAX_BRACKET_LEVEL` (bracket depth is bounded)
    /// - `fstring_level <= MAX_FSTRING_LEVEL` (f-string nesting is bounded)
    pub open spec fn spec_bounds(level: usize, bracket_floor: usize, fstring_level: usize) -> bool {
        bracket_floor <= level && level <= MAX_BRACKET_LEVEL && fstring_level <= MAX_FSTRING_LEVEL
    }

    impl BracketSave {
        pub closed spec fn spec_level(&self) -> usize {
            self.level
        }

        pub closed spec fn spec_bracket_floor(&self) -> usize {
            self.bracket_floor
        }

        pub closed spec fn spec_fstring_level(&self) -> usize {
            self.fstring_level
        }

        /// Every save is of a state that satisfied the tracker's bounds and
        /// could still open a field (`fstring_level < MAX_FSTRING_LEVEL`).
        #[verifier::type_invariant]
        pub closed spec fn valid(&self) -> bool {
            spec_bounds(self.level, self.bracket_floor, self.fstring_level)
                && self.fstring_level < MAX_FSTRING_LEVEL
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

        /// State invariant of every `BracketTracker`: `spec_bounds`.
        #[verifier::type_invariant]
        pub closed spec fn inv(&self) -> bool {
            spec_bounds(self.level, self.bracket_floor, self.fstring_level)
        }

    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl Default for BracketTracker {
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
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
        ensures
            res == self.spec_level(),
            res <= MAX_BRACKET_LEVEL,
    ))]
    pub fn level(&self) -> usize {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(self);
        }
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
        ensures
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
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(&*self);
        }
        if self.level >= MAX_BRACKET_LEVEL {
            return Err(());
        }
        *self = Self {
            level: self.level + 1,
            bracket_floor: self.bracket_floor,
            fstring_level: self.fstring_level,
        };
        Ok(())
    }

    /// Close a bracket (`)`, `]`, or `}`), clamping at `bracket_floor` so
    /// unmatched closers never underflow `0` or the enclosing f-string field's `{`.
    #[cfg_attr(verus_keep_ghost, verus_spec(
        ensures
            final(self).spec_bracket_floor() == old(self).spec_bracket_floor(),
            final(self).spec_fstring_level() == old(self).spec_fstring_level(),
            if old(self).spec_level() > old(self).spec_bracket_floor() {
                final(self).spec_level() == old(self).spec_level() - 1
            } else {
                final(self).spec_level() == old(self).spec_level()
            },
    ))]
    pub fn close_bracket(&mut self) {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(&*self);
        }
        if self.level > self.bracket_floor {
            *self = Self {
                level: self.level - 1,
                bracket_floor: self.bracket_floor,
                fstring_level: self.fstring_level,
            };
        }
    }

    /// Enter an f-string replacement field `{...}`: checks `fstring_level`
    /// first, then `level`, opens a bracket, raises `bracket_floor` to the new
    /// `level`, and increments `fstring_level`. On success the returned save
    /// holds the whole state before the call.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            match res {
                Ok(save) => old(self).spec_fstring_level() < MAX_FSTRING_LEVEL
                    && old(self).spec_level() < MAX_BRACKET_LEVEL
                    && save.spec_level() == old(self).spec_level()
                    && save.spec_bracket_floor() == old(self).spec_bracket_floor()
                    && save.spec_fstring_level() == old(self).spec_fstring_level()
                    && final(self).spec_level() == old(self).spec_level() + 1
                    && final(self).spec_bracket_floor() == final(self).spec_level()
                    && final(self).spec_fstring_level() == old(self).spec_fstring_level() + 1,
                Err(FStringEnterError::TooManyFStrings) =>
                    old(self).spec_fstring_level() == MAX_FSTRING_LEVEL
                    && *final(self) == *old(self),
                Err(FStringEnterError::TooManyBrackets) =>
                    old(self).spec_fstring_level() < MAX_FSTRING_LEVEL
                    && old(self).spec_level() == MAX_BRACKET_LEVEL
                    && *final(self) == *old(self),
            },
    ))]
    pub fn enter_fstring_field(&mut self) -> Result<BracketSave, FStringEnterError> {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(&*self);
        }
        if self.fstring_level >= MAX_FSTRING_LEVEL {
            return Err(FStringEnterError::TooManyFStrings);
        }
        let save = BracketSave {
            level: self.level,
            bracket_floor: self.bracket_floor,
            fstring_level: self.fstring_level,
        };
        if self.open_bracket().is_err() {
            return Err(FStringEnterError::TooManyBrackets);
        }
        *self = Self {
            level: self.level,
            bracket_floor: self.level,
            fstring_level: self.fstring_level + 1,
        };
        Ok(save)
    }

    /// Exit an f-string replacement field: restore the whole state saved by
    /// the matching [`Self::enter_fstring_field`], whatever happened inside
    /// the field (unbalanced brackets, a nested field left by an error).
    #[cfg_attr(verus_keep_ghost, verus_spec(
        ensures
            final(self).spec_level() == save.spec_level(),
            final(self).spec_bracket_floor() == save.spec_bracket_floor(),
            final(self).spec_fstring_level() == save.spec_fstring_level(),
    ))]
    pub fn exit_fstring_field(&mut self, save: BracketSave) {
        #[cfg(verus_keep_ghost)]
        proof! {
            use_type_invariant(&save);
        }
        *self = Self {
            level: save.level,
            bracket_floor: save.bracket_floor,
            fstring_level: save.fstring_level,
        };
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
    fn exit_restores_the_whole_state_even_past_an_unexited_inner_field() {
        let mut t = BracketTracker::new();
        assert_eq!(t.open_bracket(), Ok(()));
        let before = t;
        let outer = t.enter_fstring_field().expect("outer field");
        // An inner field that is never exited (as when an error unwinds past it
        // before its own exit ran) and an unclosed bracket.
        let _inner = t.enter_fstring_field().expect("inner field");
        assert_eq!(t.open_bracket(), Ok(()));
        t.exit_fstring_field(outer);
        assert_eq!(t, before);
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
