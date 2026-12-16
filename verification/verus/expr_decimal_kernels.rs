//! Verus formal verification of core pure kernels in `linkml-map-core`:
//!
//!   1. **Bounded-depth recursive-descent expression parser state machine**
//!      (mirroring `crates/linkml-map-core/src/expr/parser.rs`):
//!      - `ParserState { pos, depth }` over an abstract token slice `&[Tok]`
//!        with `MAX_DEPTH = 200`.
//!      - Proves panic-freedom (zero integer overflow/underflow, zero OOB
//!        indexing), `depth <= MAX_DEPTH`, monotonic `pos`, exact `depth`
//!        restoration on both `Ok` and `Err`, and guaranteed termination
//!        (`decreases`) across mutual recursion.
//!
//!   2. **Checked Decimal exponent arithmetic**
//!      (mirroring `crates/linkml-map-core/src/decimal.rs` & `fuzz/src/lib.rs`):
//!      - `DecimalMeta { neg, is_zero, exp }` with `MAX_EXP = 1_000_000_000`.
//!      - Implements `normalize_zero`, `add_exp`, `mul_exp`, and `scale_exp`,
//!        proving zero `i64` overflow/underflow, exact range-check
//!        completeness, and canonical zero preservation.
//!
//!   3. **Python-compatible `Value::py_eq` algebraic laws**
//!      (mirroring `crates/linkml-map-core/src/value.rs`):
//!      - `ScalarVal { Null, Bool(bool), Int(i64), FloatInt(i64), FloatNaN, Str(usize) }`
//!        with Python numeric cross-type equality (`True == 1 == 1.0`,
//!        `False == 0 == 0.0`, `NaN != NaN`).
//!      - Proves symmetry for all values, non-NaN reflexivity, NaN
//!        irreflexivity/absorption, transitivity (partial equivalence relation),
//!        and Bool-Int-Float coherence.
//!
//! Run with:
//!     verus verification/verus/expr_decimal_kernels.rs

use vstd::prelude::*;

verus! {

// ============================================================================
// 1. Bounded-depth recursive-descent expression parser state machine
//    (mirroring `crates/linkml-map-core/src/expr/parser.rs`)
// ============================================================================

pub const MAX_DEPTH: usize = 200;

/// Abstract expression tokens covering atoms, parenthesized sub-expressions,
/// binary operators, and unary prefix operators.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Tok {
    Atom,
    LParen,
    RParen,
    BinOp,
    UnaryOp,
}

/// Mirror of the cursor and recursion-depth state of `Parser` in
/// `crates/linkml-map-core/src/expr/parser.rs`.
pub struct ParserState {
    pub pos: usize,
    pub depth: usize,
}

impl ParserState {
    pub open spec fn inv(&self, len: usize) -> bool {
        &&& self.pos <= len
        &&& self.depth <= MAX_DEPTH
    }

    pub fn new() -> (s: Self)
        ensures
            s.pos == 0,
            s.depth == 0,
            forall|len: usize| s.inv(len),
    {
        ParserState { pos: 0, depth: 0 }
    }

    /// Peek at the current token without advancing, or `None` at EOF.
    pub fn peek(&self, tokens: &[Tok]) -> (tok: Option<Tok>)
        requires
            self.inv(tokens.len()),
        ensures
            self.pos < tokens.len() ==> tok == Some(tokens[self.pos as int]),
            self.pos == tokens.len() ==> tok.is_none(),
    {
        if self.pos < tokens.len() {
            Some(tokens[self.pos])
        } else {
            None
        }
    }

    /// Consume one token if not at EOF, preserving `depth`.
    pub fn advance(&mut self, tokens: &[Tok])
        requires
            old(self).inv(tokens.len()),
        ensures
            final(self).inv(tokens.len()),
            final(self).depth == old(self).depth,
            if old(self).pos < tokens.len() {
                final(self).pos == old(self).pos + 1
            } else {
                final(self).pos == old(self).pos
            },
    {
        if self.pos < tokens.len() {
            self.pos = self.pos + 1;
        }
    }

    /// Parse `expr := unary (BinOp unary)*` with bounded recursion depth.
    ///
    /// Guarantees:
    /// - `depth` never exceeds `MAX_DEPTH`.
    /// - `depth` is restored to `old(self).depth` on both `Ok` and `Err`.
    /// - `pos` never decreases and stays within `0..=tokens.len()`.
    /// - Every `Ok` parse consumes at least one token.
    pub fn parse_expr(&mut self, tokens: &[Tok]) -> (res: Result<(), ()>)
        requires
            old(self).inv(tokens.len()),
        ensures
            final(self).inv(tokens.len()),
            final(self).depth == old(self).depth,
            old(self).pos <= final(self).pos,
            res.is_ok() ==> old(self).pos < final(self).pos,
        decreases MAX_DEPTH - old(self).depth, tokens.len() - old(self).pos, 2nat,
    {
        if self.depth >= MAX_DEPTH {
            return Err(());
        }
        self.depth = self.depth + 1;

        match self.parse_unary(tokens) {
            Ok(()) => {}
            Err(()) => {
                self.depth = self.depth - 1;
                return Err(());
            }
        }

        while self.pos < tokens.len()
            invariant
                self.inv(tokens.len()),
                self.depth == old(self).depth + 1,
                self.depth >= 1,
                old(self).pos < self.pos,
            decreases tokens.len() - self.pos,
        {
            match tokens[self.pos] {
                Tok::BinOp => {
                    self.pos = self.pos + 1;
                    match self.parse_unary(tokens) {
                        Ok(()) => {}
                        Err(()) => {
                            self.depth = self.depth - 1;
                            return Err(());
                        }
                    }
                }
                _ => break,
            }
        }

        self.depth = self.depth - 1;
        Ok(())
    }

    /// Parse `unary := UnaryOp unary | primary` with bounded recursion depth.
    pub fn parse_unary(&mut self, tokens: &[Tok]) -> (res: Result<(), ()>)
        requires
            old(self).inv(tokens.len()),
        ensures
            final(self).inv(tokens.len()),
            final(self).depth == old(self).depth,
            old(self).pos <= final(self).pos,
            res.is_ok() ==> old(self).pos < final(self).pos,
        decreases MAX_DEPTH - old(self).depth, tokens.len() - old(self).pos, 1nat,
    {
        if self.pos < tokens.len() {
            match tokens[self.pos] {
                Tok::UnaryOp => {
                    if self.depth >= MAX_DEPTH {
                        return Err(());
                    }
                    self.pos = self.pos + 1;
                    self.depth = self.depth + 1;
                    let res = self.parse_unary(tokens);
                    self.depth = self.depth - 1;
                    return res;
                }
                _ => {}
            }
        }
        self.parse_primary(tokens)
    }

    /// Parse `primary := Atom | LParen expr RParen`.
    pub fn parse_primary(&mut self, tokens: &[Tok]) -> (res: Result<(), ()>)
        requires
            old(self).inv(tokens.len()),
        ensures
            final(self).inv(tokens.len()),
            final(self).depth == old(self).depth,
            old(self).pos <= final(self).pos,
            res.is_ok() ==> old(self).pos < final(self).pos,
        decreases MAX_DEPTH - old(self).depth, tokens.len() - old(self).pos, 0nat,
    {
        if self.pos >= tokens.len() {
            return Err(());
        }
        match tokens[self.pos] {
            Tok::Atom => {
                self.pos = self.pos + 1;
                Ok(())
            }
            Tok::LParen => {
                self.pos = self.pos + 1;
                match self.parse_expr(tokens) {
                    Ok(()) => {}
                    Err(()) => return Err(()),
                }
                if self.pos < tokens.len() {
                    match tokens[self.pos] {
                        Tok::RParen => {
                            self.pos = self.pos + 1;
                            Ok(())
                        }
                        _ => Err(()),
                    }
                } else {
                    Err(())
                }
            }
            Tok::RParen | Tok::BinOp | Tok::UnaryOp => Err(()),
        }
    }
}

/// Top-level entry point mirroring `parse(src)`: parses an entire token stream
/// and checks EOF, guaranteeing panic-freedom, termination, and `depth == 0`.
pub fn parse_tokens(tokens: &[Tok]) -> (res: Result<(), ()>)
    ensures
        res.is_ok() ==> tokens.len() > 0,
{
    let mut state = ParserState::new();
    match state.parse_expr(tokens) {
        Ok(()) => {
            assert(state.depth == 0);
            if state.pos == tokens.len() {
                Ok(())
            } else {
                Err(())
            }
        }
        Err(()) => {
            assert(state.depth == 0);
            Err(())
        }
    }
}

// ============================================================================
// 2. Checked Decimal exponent arithmetic
//    (mirroring `crates/linkml-map-core/src/decimal.rs` & `fuzz/src/lib.rs`)
// ============================================================================

pub const MAX_EXP: i64 = 1_000_000_000;

/// Abstract metadata of a `Decimal` value: sign, zero flag, and base-10
/// exponent bounded by `[-MAX_EXP, MAX_EXP]`.
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct DecimalMeta {
    pub neg: bool,
    pub is_zero: bool,
    pub exp: i64,
}

impl DecimalMeta {
    /// Canonical invariant: exponent is in `[-MAX_EXP, MAX_EXP]`, and zero is
    /// always canonical (`neg == false`, `exp == 0`).
    pub open spec fn inv(&self) -> bool {
        &&& -(MAX_EXP as int) <= self.exp as int
        &&& self.exp as int <= MAX_EXP as int
        &&& (self.is_zero ==> (!self.neg && self.exp == 0))
    }

    pub open spec fn is_canonical_zero(&self) -> bool {
        self.is_zero && !self.neg && self.exp == 0
    }

    /// Construct canonical zero (`0`, non-negative, exponent 0).
    pub fn zero() -> (z: Self)
        ensures
            z.inv(),
            z.is_canonical_zero(),
    {
        DecimalMeta {
            neg: false,
            is_zero: true,
            exp: 0,
        }
    }

    /// Canonicalize any zero representation (`-0E+k`, `0E-k`, etc.) to
    /// `DecimalMeta { neg: false, is_zero: true, exp: 0 }`, leaving non-zero
    /// values unchanged.
    pub fn normalize_zero(&self) -> (out: Self)
        requires
            !self.is_zero ==> (-(MAX_EXP as int) <= self.exp as int && self.exp as int <= MAX_EXP as int),
        ensures
            out.inv(),
            self.is_zero ==> out.is_canonical_zero(),
            !self.is_zero ==> out == *self,
    {
        if self.is_zero {
            DecimalMeta::zero()
        } else {
            *self
        }
    }

    /// Checked exponent shift `exp + delta` (used when folding trailing zeros
    /// or adjusting scale).
    ///
    /// Proves:
    /// - Zero `i64` overflow or underflow for any `delta: i64`.
    /// - Canonical zero is preserved (returns `Ok(zero)` regardless of `delta`).
    /// - Exactness: for non-zero inputs, returns `Ok` iff
    ///   `-MAX_EXP <= exp + delta <= MAX_EXP`.
    pub fn add_exp(&self, delta: i64) -> (res: Result<DecimalMeta, ()>)
        requires
            self.inv(),
        ensures
            match res {
                Ok(out) => {
                    &&& out.inv()
                    &&& if self.is_zero {
                        out.is_canonical_zero()
                    } else {
                        &&& !out.is_zero
                        &&& out.neg == self.neg
                        &&& out.exp as int == self.exp as int + delta as int
                    }
                }
                Err(()) => {
                    &&& !self.is_zero
                    &&& ((self.exp as int + delta as int) < -(MAX_EXP as int)
                        || (self.exp as int + delta as int) > MAX_EXP as int)
                }
            },
    {
        if self.is_zero {
            return Ok(self.normalize_zero());
        }
        let max_delta: i64 = 2 * MAX_EXP;
        if delta < -max_delta || delta > max_delta {
            return Err(());
        }
        let new_exp: i64 = self.exp + delta;
        if new_exp < -MAX_EXP || new_exp > MAX_EXP {
            return Err(());
        }
        Ok(DecimalMeta {
            neg: self.neg,
            is_zero: false,
            exp: new_exp,
        })
    }

    /// Checked exponent addition for decimal multiplication (`a * b`):
    /// - Zero absorbs (`0 * x == 0`, `x * 0 == 0`) with canonical zero output.
    /// - Non-zero signs XOR (`a.neg != b.neg`) and exponents sum without
    ///   `i64` overflow/underflow.
    /// - Exactness: returns `Err(())` iff both are non-zero and
    ///   `a.exp + b.exp` lies outside `[-MAX_EXP, MAX_EXP]`.
    pub fn mul_exp(a: DecimalMeta, b: DecimalMeta) -> (res: Result<DecimalMeta, ()>)
        requires
            a.inv(),
            b.inv(),
        ensures
            match res {
                Ok(out) => {
                    &&& out.inv()
                    &&& if a.is_zero || b.is_zero {
                        out.is_canonical_zero()
                    } else {
                        &&& !out.is_zero
                        &&& out.neg == (a.neg != b.neg)
                        &&& out.exp as int == a.exp as int + b.exp as int
                    }
                }
                Err(()) => {
                    &&& !a.is_zero && !b.is_zero
                    &&& ((a.exp as int + b.exp as int) < -(MAX_EXP as int)
                        || (a.exp as int + b.exp as int) > MAX_EXP as int)
                }
            },
    {
        if a.is_zero || b.is_zero {
            return Ok(DecimalMeta::zero());
        }
        let new_exp: i64 = a.exp + b.exp;
        if new_exp < -MAX_EXP || new_exp > MAX_EXP {
            return Err(());
        }
        Ok(DecimalMeta {
            neg: a.neg != b.neg,
            is_zero: false,
            exp: new_exp,
        })
    }

    /// Checked exponent scaling `exp * factor` (e.g., integer power scaling).
    ///
    /// Proves zero `i64` overflow/underflow for all `factor: i64`, canonical
    /// zero preservation, and exactness against `[-MAX_EXP, MAX_EXP]`.
    pub fn scale_exp(&self, factor: i64) -> (res: Result<DecimalMeta, ()>)
        requires
            self.inv(),
        ensures
            match res {
                Ok(out) => {
                    &&& out.inv()
                    &&& if self.is_zero {
                        out.is_canonical_zero()
                    } else {
                        &&& !out.is_zero
                        &&& out.neg == self.neg
                        &&& out.exp as int == (self.exp as int) * (factor as int)
                    }
                }
                Err(()) => {
                    &&& !self.is_zero
                    &&& (((self.exp as int) * (factor as int)) < -(MAX_EXP as int)
                        || ((self.exp as int) * (factor as int)) > MAX_EXP as int)
                }
            },
    {
        if self.is_zero {
            return Ok(self.normalize_zero());
        }
        if self.exp == 0 || factor == 0 {
            assert((self.exp as int) * (factor as int) == 0) by (nonlinear_arith)
                requires
                    self.exp == 0 || factor == 0;
            return Ok(DecimalMeta {
                neg: self.neg,
                is_zero: false,
                exp: 0,
            });
        }
        if factor < -MAX_EXP || factor > MAX_EXP {
            assert(((self.exp as int) * (factor as int)) < -(MAX_EXP as int)
                || ((self.exp as int) * (factor as int)) > MAX_EXP as int) by (nonlinear_arith)
                requires
                    self.exp != 0,
                    factor < -MAX_EXP || factor > MAX_EXP,
                    MAX_EXP == 1_000_000_000i64;
            return Err(());
        }
        // Both `self.exp` and `factor` are in `[-10^9, 10^9]`, so their product
        // lies in `[-10^18, 10^18]`, safely within `i64::MIN..=i64::MAX`.
        assert(-1_000_000_000_000_000_000int <= ((self.exp as int) * (factor as int))
            && ((self.exp as int) * (factor as int)) <= 1_000_000_000_000_000_000int)
            by (nonlinear_arith)
            requires
                -(MAX_EXP as int) <= self.exp as int && self.exp as int <= MAX_EXP as int,
                -(MAX_EXP as int) <= factor as int && factor as int <= MAX_EXP as int,
                MAX_EXP == 1_000_000_000i64;
        let prod: i64 = self.exp * factor;
        if prod < -MAX_EXP || prod > MAX_EXP {
            return Err(());
        }
        Ok(DecimalMeta {
            neg: self.neg,
            is_zero: false,
            exp: prod,
        })
    }
}

/// Proof that `normalize_zero` is idempotent on all valid-exponent inputs.
pub proof fn lemma_normalize_zero_idempotent(d: DecimalMeta)
    requires
        !d.is_zero ==> (-(MAX_EXP as int) <= d.exp as int && d.exp as int <= MAX_EXP as int),
    ensures
        ({
            let n1 = if d.is_zero { DecimalMeta { neg: false, is_zero: true, exp: 0 } } else { d };
            let n2 = if n1.is_zero { DecimalMeta { neg: false, is_zero: true, exp: 0 } } else { n1 };
            n1 == n2 && n1.inv()
        }),
{
}

// ============================================================================
// 3. Python-compatible `Value::py_eq` algebraic laws
//    (mirroring `crates/linkml-map-core/src/value.rs`)
// ============================================================================

/// Scalar fragment of `Value` modeling Python cross-type numeric equality
/// (`Bool(true) == Int(1) == FloatInt(1)`, `Bool(false) == Int(0) == FloatInt(0)`)
/// and IEEE-754 `NaN` (`FloatNaN != FloatNaN`).
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum ScalarVal {
    Null,
    Bool(bool),
    Int(i64),
    FloatInt(i64),
    FloatNaN,
    Str(usize),
}

pub open spec fn is_nan(v: ScalarVal) -> bool {
    matches!(v, ScalarVal::FloatNaN)
}

pub open spec fn bool_to_i64(b: bool) -> i64 {
    if b { 1i64 } else { 0i64 }
}

/// Pure specification of Python-compatible equality on `ScalarVal`.
pub open spec fn py_eq_spec(a: ScalarVal, b: ScalarVal) -> bool {
    match (a, b) {
        (ScalarVal::Null, ScalarVal::Null) => true,
        (ScalarVal::Bool(x), ScalarVal::Bool(y)) => x == y,
        (ScalarVal::Int(x), ScalarVal::Int(y)) => x == y,
        (ScalarVal::FloatInt(x), ScalarVal::FloatInt(y)) => x == y,
        (ScalarVal::Bool(x), ScalarVal::Int(y)) => bool_to_i64(x) == y,
        (ScalarVal::Int(x), ScalarVal::Bool(y)) => x == bool_to_i64(y),
        (ScalarVal::Bool(x), ScalarVal::FloatInt(y)) => bool_to_i64(x) == y,
        (ScalarVal::FloatInt(x), ScalarVal::Bool(y)) => x == bool_to_i64(y),
        (ScalarVal::Int(x), ScalarVal::FloatInt(y)) => x == y,
        (ScalarVal::FloatInt(x), ScalarVal::Int(y)) => x == y,
        (ScalarVal::Str(x), ScalarVal::Str(y)) => x == y,
        (ScalarVal::FloatNaN, _) | (_, ScalarVal::FloatNaN) => false,
        _ => false,
    }
}

/// Executable mirror of `Value::py_eq` for `ScalarVal`, verified to match
/// `py_eq_spec` on all inputs.
pub fn py_eq(a: ScalarVal, b: ScalarVal) -> (eq: bool)
    ensures
        eq == py_eq_spec(a, b),
{
    match (a, b) {
        (ScalarVal::Null, ScalarVal::Null) => true,
        (ScalarVal::Bool(x), ScalarVal::Bool(y)) => x == y,
        (ScalarVal::Int(x), ScalarVal::Int(y)) => x == y,
        (ScalarVal::FloatInt(x), ScalarVal::FloatInt(y)) => x == y,
        (ScalarVal::Bool(x), ScalarVal::Int(y)) => (if x { 1i64 } else { 0i64 }) == y,
        (ScalarVal::Int(x), ScalarVal::Bool(y)) => x == (if y { 1i64 } else { 0i64 }),
        (ScalarVal::Bool(x), ScalarVal::FloatInt(y)) => (if x { 1i64 } else { 0i64 }) == y,
        (ScalarVal::FloatInt(x), ScalarVal::Bool(y)) => x == (if y { 1i64 } else { 0i64 }),
        (ScalarVal::Int(x), ScalarVal::FloatInt(y)) => x == y,
        (ScalarVal::FloatInt(x), ScalarVal::Int(y)) => x == y,
        (ScalarVal::Str(x), ScalarVal::Str(y)) => x == y,
        (ScalarVal::FloatNaN, _) | (_, ScalarVal::FloatNaN) => false,
        _ => false,
    }
}

/// Law 1 (Symmetry): `py_eq(a, b) == py_eq(b, a)` for ALL `ScalarVal`s,
/// including `FloatNaN` and cross-type `Bool`/`Int`/`FloatInt` pairs.
pub proof fn lemma_py_eq_symmetric(a: ScalarVal, b: ScalarVal)
    ensures
        py_eq_spec(a, b) == py_eq_spec(b, a),
{
}

/// Law 2 (Non-NaN Reflexivity): every non-NaN value equals itself.
pub proof fn lemma_py_eq_reflexive_non_nan(a: ScalarVal)
    requires
        !is_nan(a),
    ensures
        py_eq_spec(a, a),
{
}

/// Law 3 (NaN Irreflexivity & Absorption): `FloatNaN` is never equal to any
/// value (including itself), on either side.
pub proof fn lemma_py_eq_nan_irreflexive(a: ScalarVal, b: ScalarVal)
    requires
        is_nan(a),
    ensures
        !py_eq_spec(a, b),
        !py_eq_spec(b, a),
        !py_eq_spec(a, a),
{
}

/// Law 4 (Transitivity): `py_eq` is transitive on `ScalarVal` (forming a
/// partial equivalence relation whose domain is all non-NaN values).
pub proof fn lemma_py_eq_transitive(a: ScalarVal, b: ScalarVal, c: ScalarVal)
    requires
        py_eq_spec(a, b),
        py_eq_spec(b, c),
    ensures
        py_eq_spec(a, c),
{
}

/// Law 5 (Bool-Int-Float coherence): verifies Python's numeric tower equality
/// for `bool`, `int`, and exact-integer `float`, plus non-equality with
/// non-0/1 ints, `Null`, and `Str`.
pub proof fn lemma_bool_int_float_coherence()
    ensures
        py_eq_spec(ScalarVal::Bool(true), ScalarVal::Int(1)),
        py_eq_spec(ScalarVal::Bool(true), ScalarVal::FloatInt(1)),
        py_eq_spec(ScalarVal::Int(1), ScalarVal::FloatInt(1)),
        py_eq_spec(ScalarVal::Bool(false), ScalarVal::Int(0)),
        py_eq_spec(ScalarVal::Bool(false), ScalarVal::FloatInt(0)),
        py_eq_spec(ScalarVal::Int(0), ScalarVal::FloatInt(0)),
        !py_eq_spec(ScalarVal::Bool(true), ScalarVal::Int(2)),
        !py_eq_spec(ScalarVal::Bool(true), ScalarVal::Int(0)),
        !py_eq_spec(ScalarVal::Bool(false), ScalarVal::Int(1)),
        !py_eq_spec(ScalarVal::Bool(true), ScalarVal::FloatInt(2)),
        !py_eq_spec(ScalarVal::Bool(true), ScalarVal::Str(1)),
        !py_eq_spec(ScalarVal::Null, ScalarVal::Bool(false)),
        !py_eq_spec(ScalarVal::Null, ScalarVal::Int(0)),
        forall|k: i64|
            #![auto]
            k != 0 && k != 1 ==> !py_eq_spec(ScalarVal::Bool(true), ScalarVal::Int(k))
                && !py_eq_spec(ScalarVal::Bool(false), ScalarVal::Int(k))
                && !py_eq_spec(ScalarVal::Bool(true), ScalarVal::FloatInt(k))
                && !py_eq_spec(ScalarVal::Bool(false), ScalarVal::FloatInt(k)),
{
}

fn main() {}

} // verus!
