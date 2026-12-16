//! Verus formal verification of the bracket/f-string nesting state machine in
//! `crates/linkml-map-core/src/expr/lexer.rs`.
//!
//! Run with:
//!     verus verification/verus/lexer_brackets.rs
//!
//! Proves (for all input lengths and all arbitrary sequences of open/close
//! brackets, nested f-string replacement fields, and early lex errors):
//!   1. Panic-freedom: zero integer overflow or underflow on `level`,
//!      `bracket_floor`, and `fstring_level`.
//!   2. Floor invariant: closing brackets (`)`, `]`, `}`) inside an f-string
//!      field can never decrement `level` below the field's opening `{`
//!      (`bracket_floor <= level <= MAX_BRACKET_LEVEL`).
//!   3. Exact state restoration: `fstring_field` always restores `level`,
//!      `bracket_floor`, and `fstring_level` on both `Ok` and `Err` return.
//!   4. Termination: bounded recursion via `MAX_FSTRING_LEVEL` and remaining
//!      token stream length.

use vstd::prelude::*;

verus! {

pub const MAX_BRACKET_LEVEL: usize = 200;
pub const MAX_FSTRING_LEVEL: usize = 150;

/// Mirror of the bracket-tracking fields of `Lexer` in
/// `crates/linkml-map-core/src/expr/lexer.rs`.
pub struct LexerState {
    pub level: usize,
    pub bracket_floor: usize,
    pub fstring_level: usize,
}

/// Abstract token-stream actions that can occur inside an f-string field or
/// top-level expression.
#[derive(Copy, Clone)]
pub enum Action {
    OpenBracket,
    CloseBracket,
    EnterFString,
    ExitFString,
    LexError,
}

impl LexerState {
    pub open spec fn inv(&self) -> bool {
        &&& self.bracket_floor <= self.level
        &&& self.level <= MAX_BRACKET_LEVEL
        &&& self.fstring_level <= MAX_FSTRING_LEVEL
    }

    pub fn new() -> (s: Self)
        ensures
            s.inv(),
            s.level == 0,
            s.bracket_floor == 0,
            s.fstring_level == 0,
    {
        LexerState {
            level: 0,
            bracket_floor: 0,
            fstring_level: 0,
        }
    }

    /// Mirror of `Lexer::open_bracket`.
    pub fn open_bracket(&mut self) -> (res: Result<(), ()>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).bracket_floor == old(self).bracket_floor,
            final(self).fstring_level == old(self).fstring_level,
            match res {
                Ok(()) => final(self).level == old(self).level + 1,
                Err(()) => final(self).level == old(self).level && old(self).level == MAX_BRACKET_LEVEL,
            },
    {
        if self.level >= MAX_BRACKET_LEVEL {
            return Err(());
        }
        self.level = self.level + 1;
        Ok(())
    }

    /// Mirror of `')' | ']' | '}'` in `Lexer::operator`:
    /// `self.level = self.level.saturating_sub(1).max(self.bracket_floor);`
    pub fn close_bracket(&mut self)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).bracket_floor == old(self).bracket_floor,
            final(self).fstring_level == old(self).fstring_level,
            final(self).level >= final(self).bracket_floor,
            if old(self).level > old(self).bracket_floor {
                final(self).level == old(self).level - 1
            } else {
                final(self).level == old(self).bracket_floor
            },
    {
        let dec = if self.level > 0 { self.level - 1 } else { 0 };
        self.level = if dec >= self.bracket_floor { dec } else { self.bracket_floor };
    }

    /// Mirror of `Lexer::fstring_field`: opens the field's `{`, raises
    /// `bracket_floor`, lexes arbitrary actions (including nested f-strings and
    /// early errors), and unconditionally restores `level`, `bracket_floor`,
    /// and `fstring_level`.
    pub fn fstring_field(&mut self, actions: &[Action], idx: usize) -> (res: Result<usize, ()>)
        requires
            old(self).inv(),
            idx <= actions.len(),
        ensures
            final(self).inv(),
            final(self).level == old(self).level,
            final(self).bracket_floor == old(self).bracket_floor,
            final(self).fstring_level == old(self).fstring_level,
            match res {
                Ok(next) => idx <= next && next <= actions.len(),
                Err(()) => true,
            },
        decreases MAX_FSTRING_LEVEL - old(self).fstring_level, actions.len() - idx, 1nat,
    {
        if self.fstring_level >= MAX_FSTRING_LEVEL {
            return Err(());
        }
        let saved_level = self.level;
        let saved_floor = self.bracket_floor;
        match self.open_bracket() {
            Ok(()) => {}
            Err(()) => return Err(()),
        }
        self.bracket_floor = self.level;
        self.fstring_level = self.fstring_level + 1;

        let result = self.fstring_field_parts(actions, idx);

        self.level = saved_level;
        self.bracket_floor = saved_floor;
        self.fstring_level = self.fstring_level - 1;
        result
    }

    /// Mirror of `Lexer::fstring_field_parts` + `Lexer::tokens(..., true)`.
    fn fstring_field_parts(&mut self, actions: &[Action], start: usize) -> (res: Result<usize, ()>)
        requires
            old(self).inv(),
            old(self).fstring_level >= 1,
            old(self).level == old(self).bracket_floor,
            start <= actions.len(),
        ensures
            final(self).inv(),
            final(self).bracket_floor == old(self).bracket_floor,
            final(self).fstring_level == old(self).fstring_level,
            match res {
                Ok(next) => start <= next && next <= actions.len(),
                Err(()) => true,
            },
        decreases MAX_FSTRING_LEVEL - old(self).fstring_level, actions.len() - start, 0nat,
    {
        let base = self.level;
        let mut i = start;
        while i < actions.len()
            invariant
                self.inv(),
                self.bracket_floor == old(self).bracket_floor,
                self.fstring_level == old(self).fstring_level,
                base == self.bracket_floor,
                start <= i && i <= actions.len(),
            decreases actions.len() - i,
        {
            let act = actions[i];
            i = i + 1;
            match act {
                Action::OpenBracket => {
                    match self.open_bracket() {
                        Ok(()) => {}
                        Err(()) => return Err(()),
                    }
                }
                Action::CloseBracket => {
                    self.close_bracket();
                }
                Action::EnterFString => {
                    match self.fstring_field(actions, i) {
                        Ok(next) => {
                            i = next;
                        }
                        Err(()) => return Err(()),
                    }
                }
                Action::ExitFString => {
                    if self.level == base {
                        return Ok(i);
                    } else {
                        self.close_bracket();
                    }
                }
                Action::LexError => {
                    return Err(());
                }
            }
        }
        Err(())
    }
}

/// Top-level entry point mirroring `lex(src)`: runs any sequence of actions
/// from the initial state without ever panicking or violating `inv()`.
pub fn lex_actions(actions: &[Action]) -> (res: Result<(), ()>)
    ensures
        true,
{
    let mut state = LexerState::new();
    let mut i: usize = 0;
    while i < actions.len()
        invariant
            state.inv(),
            state.bracket_floor == 0,
            state.fstring_level == 0,
            i <= actions.len(),
        decreases actions.len() - i,
    {
        let act = actions[i];
        i = i + 1;
        match act {
            Action::OpenBracket => {
                if state.open_bracket().is_err() {
                    return Err(());
                }
            }
            Action::CloseBracket | Action::ExitFString => {
                state.close_bracket();
            }
            Action::EnterFString => {
                match state.fstring_field(actions, i) {
                    Ok(next) => {
                        i = next;
                    }
                    Err(()) => return Err(()),
                }
            }
            Action::LexError => return Err(()),
        }
    }
    Ok(())
}

fn main() {}

} // verus!
