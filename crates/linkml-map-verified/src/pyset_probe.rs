//! Verified open-addressed probe sequence and capacity arithmetic for
//! `linkml-map-core::pyset`.
//!
//! Mirrors CPython 3.12.3's `Objects/setobject.c` constants and arithmetic
//! (unchanged in 3.13):
//! - Minimum table capacity `MIN_SIZE = 8` (`PySet_MINSIZE`)
//! - Linear probe window `LINEAR_PROBES = 9` (`LINEAR_PROBES`)
//! - Perturbation shift `PERTURB_SHIFT = 5` (`PERTURB_SHIFT`)
//! - Load-factor resize threshold `fill * 5 >= mask * 3`
//! - Power-of-two capacity growth (`next_capacity`)
//!
//! All functions are dual-compiled:
//! - Under `cargo`, they compile with zero external dependencies directly into
//!   `linkml-map-core`.
//! - Under Verus, every function is formally verified for overflow freedom,
//!   in-bounds slot indexing (`idx <= mask < cap`), power-of-two capacity
//!   preservation, and guaranteed empty-slot availability when `!needs_grow`.
//!
//! [`probe`] is the probe loop itself. Given a table with an unused slot, it
//! is proved to terminate and to stop where CPython's loop stops: once
//! `perturb` is spent, the step `i -> (5i + 1) mod cap` has full period on a
//! power-of-two table (`lemma_lcg_full_period`), so every slot is reached.

#[cfg(verus_keep_ghost)]
use vstd::arithmetic::div_mod::{
    lemma_add_mod_noop, lemma_fundamental_div_mod, lemma_mod_add_multiples_vanish, lemma_mod_mod,
    lemma_mod_multiples_vanish, lemma_mod_pos_bound, lemma_mod_twice, lemma_mul_mod_noop_right,
    lemma_small_mod,
};
#[cfg(verus_keep_ghost)]
use vstd::arithmetic::power2::{
    lemma_pow2_adds, lemma_pow2_pos, lemma_pow2_strictly_increases, lemma_pow2_unfold, lemma2_to64,
    pow2,
};
#[cfg(verus_keep_ghost)]
use vstd::bits::{lemma_u64_low_bits_mask_is_mod, low_bits_mask};
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// `PySet_MINSIZE`: minimum hash-table capacity (must be a power of two).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MIN_SIZE: usize = 8;

/// `LINEAR_PROBES`: after a collision, the next nine slots are tried linearly
/// when they fit without wrapping past `mask`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LINEAR_PROBES: usize = 9;

/// `PERTURB_SHIFT`: right-shift applied to the perturbation value on each
/// probe-sequence step.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const PERTURB_SHIFT: u32 = 5;

/// `used` threshold above which CPython doubles instead of quadrupling
/// `minused` during `set_add_entry` growth.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const GROWTH_THRESHOLD: usize = 50_000;

crate::verus_only! {
    /// Mathematical predicate: `n` is a positive power of two (`1, 2, 4, 8, ...`).
    pub open spec fn is_pow2(n: int) -> bool
        decreases n
    {
        if n <= 0 {
            false
        } else if n == 1 {
            true
        } else {
            (n % 2 == 0) && is_pow2(n / 2)
        }
    }

    /// A valid table capacity is a power of two at least `MIN_SIZE`.
    pub open spec fn is_valid_cap(cap: usize) -> bool {
        cap >= MIN_SIZE && is_pow2(cap as int)
    }

    /// A valid table mask for capacity `cap > 0` is `cap - 1`.
    pub open spec fn is_valid_mask(mask: usize, cap: usize) -> bool {
        cap > 0 && mask == cap - 1
    }

    /// `MIN_SIZE` (`8`) is a power of two.
    pub proof fn lemma_min_size_is_pow2()
        ensures
            is_pow2(MIN_SIZE as int),
    {
        assert(is_pow2(1));
        assert(is_pow2(2));
        assert(is_pow2(4));
        assert(is_pow2(8));
    }

    /// Doubling a positive power of two produces a power of two.
    pub proof fn lemma_pow2_double(n: int)
        requires
            n > 0,
            is_pow2(n),
        ensures
            is_pow2(2 * n),
    {
        assert((2 * n) % 2 == 0);
        assert((2 * n) / 2 == n);
    }

    /// CPython's probe step `i * 5 + 1 + perturb` in 64-bit wrapping arithmetic,
    /// before masking (`setobject.c`: `i = (i * 5 + 1 + perturb) & mask`).
    pub open spec fn spec_probe_mix(idx: usize, perturb: u64) -> int {
        (idx as int * 5 + 1 + perturb as int) % 0x1_0000_0000_0000_0000
    }

    /// The wrapping steps of [`next_probe`] compute [`spec_probe_mix`].
    pub proof fn lemma_probe_mix(idx: usize, perturb: u64, a: u64, b: u64, m: u64)
        requires
            a as int == (idx as int * 5) % 0x1_0000_0000_0000_0000,
            b as int == (a as int + 1) % 0x1_0000_0000_0000_0000,
            m as int == (b as int + perturb as int) % 0x1_0000_0000_0000_0000,
        ensures
            m as int == spec_probe_mix(idx, perturb),
    {
        let n: int = 0x1_0000_0000_0000_0000;
        let x = idx as int * 5;
        // ((x % n + 1) % n + p) % n == (x + 1 + p) % n, folding one `% n` at a time.
        vstd::arithmetic::div_mod::lemma_add_mod_noop(x % n + 1, perturb as int, n);
        vstd::arithmetic::div_mod::lemma_mod_twice(x % n + 1, n);
        vstd::arithmetic::div_mod::lemma_add_mod_noop(x % n + 1, perturb as int, n);
        vstd::arithmetic::div_mod::lemma_add_mod_noop(x, 1 + perturb as int, n);
        vstd::arithmetic::div_mod::lemma_add_mod_noop(x % n, 1 + perturb as int, n);
        vstd::arithmetic::div_mod::lemma_mod_twice(x, n);
    }

    /// Bitwise AND with `mask` always produces a value `<= mask`.
    pub proof fn lemma_bitand_le_mask(x: usize, mask: usize)
        ensures
            (x & mask) <= mask,
    {
        assert((x & mask) <= mask) by(bit_vector);
    }

    /// Shifting `p` right by `PERTURB_SHIFT` (5) never increases `p`, and
    /// strictly decreases any non-zero `p`.
    pub proof fn lemma_rshift_perturb(p: u64)
        ensures
            (p >> 5u32) <= p,
            p > 0 ==> (p >> 5u32) < p,
    {
        assert((p >> 5u32) <= p && (p > 0 ==> (p >> 5u32) < p)) by(bit_vector);
    }

    /// When `!needs_grow(fill, cap)` holds (`fill * 5 < (cap - 1) * 3`),
    /// strictly fewer than `cap` slots are filled (`fill < cap`), guaranteeing
    /// at least one empty slot so probing always terminates.
    pub proof fn lemma_no_grow_has_empty_slot(fill: usize, cap: usize)
        requires
            cap > 0,
            (fill as int) * 5 < ((cap - 1) as int) * 3,
        ensures
            fill < cap,
            cap >= MIN_SIZE ==> (fill as int) + 2 <= cap as int,
    {
    }
}

// Full period of the probe recurrence once `perturb` is spent.
//
// After at most 13 windows `perturb` is 0 and CPython's step is
// `i -> (5i + 1) mod cap`. For `cap` a power of two this linear congruential
// map has full period (Hull–Dobell: the increment 1 is odd and the multiplier
// minus one, 4, is divisible by 4), so it reaches every slot within `cap`
// steps. The proof below is constructive and avoids counting arguments:
// over the integers, `2^k` steps of `x -> 5x + 1` add `2^k` modulo `2^(k+1)`,
// so a step count that hits the right residue modulo `2^k` can be corrected
// to one that hits it modulo `2^(k+1)` by adding `2^k`.
crate::verus_only! {
    /// `n` steps of `x -> 5x + 1` over the integers.
    pub open spec fn lcg_int(x: int, n: nat) -> int
        decreases n
    {
        if n == 0 { x } else { lcg_int(5 * x + 1, (n - 1) as nat) }
    }

    /// `n` steps of `i -> (5i + 1) mod cap`: CPython's probe step once
    /// `perturb` is 0.
    pub open spec fn lcg_mod(i: int, n: nat, cap: int) -> int
        decreases n
    {
        if n == 0 { i } else { lcg_mod((5 * i + 1) % cap, (n - 1) as nat, cap) }
    }

    /// `1 + 5 + ... + 5^(n-1)`, in the recursive form `g(n) = 5 g(n-1) + 1`.
    pub open spec fn geo5(n: nat) -> int
        decreases n
    {
        if n == 0 { 0 } else { 5 * geo5((n - 1) as nat) + 1 }
    }

    /// The odd factor of `geo5(2^k)` (see [`lemma_geo5_pow2`]).
    pub open spec fn geo5_odd(k: nat) -> int
        decreases k
    {
        if k == 0 { 1 } else { geo5_odd((k - 1) as nat) * (2 * geo5(pow2((k - 1) as nat)) + 1) }
    }

    proof fn lemma_geo5_nonneg(n: nat)
        ensures
            geo5(n) >= 0,
        decreases n
    {
        if n > 0 {
            lemma_geo5_nonneg((n - 1) as nat);
        }
    }

    proof fn lemma_lcg_int_nonneg(x: int, n: nat)
        requires
            x >= 0,
        ensures
            lcg_int(x, n) >= 0,
        decreases n
    {
        if n > 0 {
            lemma_lcg_int_nonneg(5 * x + 1, (n - 1) as nat);
        }
    }

    /// Closed form: `n` steps from `x` land on `x + geo5(n) * (4x + 1)`.
    proof fn lemma_lcg_closed(x: int, n: nat)
        ensures
            lcg_int(x, n) == x + geo5(n) * (4 * x + 1),
        decreases n
    {
        if n > 0 {
            let m = (n - 1) as nat;
            lemma_lcg_closed(5 * x + 1, m);
            let g = geo5(m);
            assert(5 * x + 1 + g * (4 * (5 * x + 1) + 1) == x + (5 * g + 1) * (4 * x + 1))
                by (nonlinear_arith);
        }
    }

    /// `a + b` steps are `a` steps followed by `b` steps.
    proof fn lemma_lcg_compose(x: int, a: nat, b: nat)
        ensures
            lcg_int(x, a + b) == lcg_int(lcg_int(x, a), b),
        decreases a
    {
        if a > 0 {
            lemma_lcg_compose(5 * x + 1, (a - 1) as nat, b);
            assert((a + b - 1) as nat == ((a - 1) as nat + b) as nat);
        }
    }

    /// `geo5(2m) == 2 geo5(m) (2 geo5(m) + 1)`.
    proof fn lemma_geo5_double(m: nat)
        ensures
            geo5(2 * m) == 2 * geo5(m) * (2 * geo5(m) + 1),
    {
        lemma_lcg_compose(0, m, m);
        assert(m + m == 2 * m);
        lemma_lcg_closed(0, 2 * m);
        lemma_lcg_closed(0, m);
        let g = geo5(m);
        assert(lcg_int(0, m) == 0 + g * (4 * 0 + 1));
        assert(lcg_int(0, m) == g);
        assert(lcg_int(0, 2 * m) == geo5(2 * m));
        lemma_lcg_closed(g, m);
        assert(g + g * (4 * g + 1) == 2 * g * (2 * g + 1)) by (nonlinear_arith);
    }

    proof fn lemma_odd_mul(a: int, b: int)
        requires
            a % 2 == 1,
            b % 2 == 1,
        ensures
            (a * b) % 2 == 1,
    {
        let u = a / 2;
        let v = b / 2;
        lemma_fundamental_div_mod(a, 2);
        lemma_fundamental_div_mod(b, 2);
        assert(a * b == 2 * (2 * u * v + u + v) + 1) by (nonlinear_arith)
            requires
                a == 2 * u + 1,
                b == 2 * v + 1,
        ;
        lemma_mod_multiples_vanish(2 * u * v + u + v, 1, 2);
    }

    /// `geo5(2^k)` is `2^k` times an odd number.
    proof fn lemma_geo5_pow2(k: nat)
        ensures
            geo5(pow2(k)) == pow2(k) * geo5_odd(k),
            geo5_odd(k) % 2 == 1,
            geo5_odd(k) > 0,
        decreases k
    {
        if k == 0 {
            assert(pow2(0) == 1) by {
                lemma2_to64();
            }
            reveal_with_fuel(geo5, 2);
        } else {
            let j = (k - 1) as nat;
            lemma_pow2_unfold(k);
            lemma_geo5_pow2(j);
            lemma_geo5_double(pow2(j));
            lemma_geo5_nonneg(pow2(j));
            let g = geo5(pow2(j));
            let o = geo5_odd(j);
            let p = pow2(j) as int;
            assert(2 * (p * o) * (2 * g + 1) == (2 * p) * (o * (2 * g + 1))) by (nonlinear_arith);
            assert(o * (2 * g + 1) > 0) by (nonlinear_arith)
                requires
                    o > 0,
                    g >= 0,
            ;
            lemma_odd_mul(o, 2 * g + 1);
        }
    }

    /// `2^k` steps from `y` add `2^k` modulo `2^(k+1)`.
    proof fn lemma_lcg_half_turn(y: int, k: nat)
        requires
            y >= 0,
        ensures
            lcg_int(y, pow2(k)) % (2 * pow2(k) as int) == (y + pow2(k)) % (2 * pow2(k) as int),
    {
        lemma_lcg_closed(y, pow2(k));
        lemma_geo5_pow2(k);
        lemma_pow2_pos(k);
        let p = pow2(k) as int;
        let o = geo5_odd(k);
        lemma_odd_mul(o, 4 * y + 1);
        let q = (o * (4 * y + 1)) / 2;
        lemma_fundamental_div_mod(o * (4 * y + 1), 2);
        assert(lcg_int(y, pow2(k)) == (y + p) + (2 * p) * q) by (nonlinear_arith)
            requires
                lcg_int(y, pow2(k)) == y + (p * o) * (4 * y + 1),
                o * (4 * y + 1) == 2 * q + 1,
        ;
        lemma_mod_multiples_vanish(q, y + p, 2 * p);
    }

    /// `r` in `[0, 2m)` lies in the lower or the upper half.
    proof fn lemma_mod_halves(r: int, m: int)
        requires
            m > 0,
            0 <= r < 2 * m,
        ensures
            r < m ==> r % m == r,
            r >= m ==> r % m == r - m,
    {
        if r < m {
            lemma_small_mod(r as nat, m as nat);
        } else {
            lemma_small_mod((r - m) as nat, m as nat);
            lemma_mod_add_multiples_vanish(r - m, m);
        }
    }

    /// From any `x >= 0`, `x -> 5x + 1` reaches every residue modulo `2^k`
    /// within `2^k` steps.
    proof fn lemma_lcg_int_reaches(x: int, j: int, k: nat) -> (n: nat)
        requires
            x >= 0,
            0 <= j < pow2(k),
        ensures
            n < pow2(k),
            lcg_int(x, n) % (pow2(k) as int) == j,
        decreases k
    {
        if k == 0 {
            assert(pow2(0) == 1) by {
                lemma2_to64();
            }
            0
        } else {
            let h = (k - 1) as nat;
            let m = pow2(h) as int;
            lemma_pow2_unfold(k);
            lemma_pow2_pos(h);
            lemma_mod_halves(j, m);
            lemma_mod_pos_bound(j, m);
            let n0 = lemma_lcg_int_reaches(x, j % m, h);
            let y = lcg_int(x, n0);
            lemma_lcg_int_nonneg(x, n0);
            let r = y % (2 * m);
            lemma_mod_pos_bound(y, 2 * m);
            lemma_mod_mod(y, m, 2);
            assert(m * 2 == 2 * m);
            lemma_mod_halves(r, m);
            if r == j {
                n0
            } else {
                // `r` and `j` agree modulo `m` but differ, so `r + m` is `j`
                // or `j + 2m`; another `m` steps add exactly `m`.
                lemma_lcg_compose(x, n0, pow2(h));
                lemma_lcg_half_turn(y, h);
                lemma_add_mod_noop(y, m, 2 * m);
                lemma_small_mod(m as nat, (2 * m) as nat);
                if r + m >= 2 * m {
                    lemma_mod_add_multiples_vanish(r + m - 2 * m, 2 * m);
                    lemma_small_mod((r + m - 2 * m) as nat, (2 * m) as nat);
                } else {
                    lemma_small_mod((r + m) as nat, (2 * m) as nat);
                }
                (n0 + m) as nat
            }
        }
    }

    /// Iterating modulo `cap` is iterating over the integers, then reducing.
    proof fn lemma_lcg_mod_int(x: int, n: nat, cap: int)
        requires
            x >= 0,
            cap > 0,
        ensures
            lcg_mod(x % cap, n, cap) == lcg_int(x, n) % cap,
        decreases n
    {
        if n > 0 {
            lemma_mul_mod_noop_right(5, x, cap);
            lemma_add_mod_noop(5 * x, 1, cap);
            lemma_add_mod_noop(5 * (x % cap), 1, cap);
            lemma_mod_twice(1, cap);
            lemma_mod_twice(5 * x, cap);
            lemma_lcg_mod_int(5 * x + 1, (n - 1) as nat, cap);
        }
    }

    /// A positive power of two is `2^k` for some `k`.
    pub proof fn lemma_is_pow2_exp(n: int) -> (k: nat)
        requires
            is_pow2(n),
        ensures
            pow2(k) == n,
        decreases n
    {
        if n == 1 {
            lemma2_to64();
            0
        } else {
            let k = lemma_is_pow2_exp(n / 2);
            lemma_pow2_unfold(k + 1);
            k + 1
        }
    }

    /// **Full period.** For a power-of-two `cap`, iterating CPython's
    /// perturbation-free probe step `i -> (5i + 1) mod cap` from any slot
    /// reaches every slot `j` of the table within `cap` steps.
    pub proof fn lemma_lcg_full_period(i: int, j: int, cap: int) -> (n: nat)
        requires
            is_pow2(cap),
            0 <= i < cap,
            0 <= j < cap,
        ensures
            n < cap,
            lcg_mod(i, n, cap) == j,
    {
        let k = lemma_is_pow2_exp(cap);
        let n = lemma_lcg_int_reaches(i, j, k);
        lemma_small_mod(i as nat, cap as nat);
        lemma_lcg_mod_int(i, n, cap);
        n
    }

    /// For a power-of-two `cap <= usize::MAX` with `mask == cap - 1`,
    /// `x & mask == x mod cap`, on 32- and 64-bit targets alike.
    pub proof fn lemma_and_mask_is_mod(x: u64, mask: usize, cap: usize)
        requires
            is_pow2(cap as int),
            is_valid_mask(mask, cap),
        ensures
            ((x as usize) & mask) as int == x as int % (cap as int),
    {
        let k = lemma_is_pow2_exp(cap as int);
        lemma2_to64();
        if k > 64 {
            lemma_pow2_strictly_increases(64, k);
        }
        lemma_pow2_pos(k);
        reveal(low_bits_mask);
        assert(low_bits_mask(k) == mask);
        lemma_u64_low_bits_mask_is_mod(x, k);
        assert(((x as usize) & mask) as u64 == x & (mask as u64)) by (bit_vector);
    }

    /// Reducing a `u64` value modulo a power-of-two `cap <= usize::MAX`
    /// forgets the 64-bit wrap-around.
    proof fn lemma_mod_u64_wrap(v: int, cap: int)
        requires
            is_pow2(cap),
            cap <= usize::MAX,
        ensures
            (v % 0x1_0000_0000_0000_0000) % cap == v % cap,
    {
        let k = lemma_is_pow2_exp(cap);
        lemma2_to64();
        if k > 64 {
            lemma_pow2_strictly_increases(64, k);
            assert(false);
        }
        lemma_pow2_adds(k, (64 - k) as nat);
        lemma_pow2_pos((64 - k) as nat);
        lemma_mod_mod(v, cap, pow2((64 - k) as nat) as int);
    }
}

// CPython's probe order, stated as modular arithmetic.
//
// `set_lookkey`, `set_add_entry` and `set_insert_clean` examine slots in
// windows. Window `t` starts at slot `spec_window_start(hash, cap, t)` and
// covers that slot plus, when they fit before the end of the table, the next
// `LINEAR_PROBES` slots. A position `(t, idx)` is slot `idx` examined in
// window `t`; positions are met in lexicographic order.
crate::verus_only! {
    /// `perturb` when CPython computes the start of window `t`: the hash,
    /// shifted right by `PERTURB_SHIFT` (divided by 32) once per window.
    pub open spec fn spec_perturb_at(hash: u64, t: nat) -> int
        decreases t
    {
        if t == 0 { hash as int } else { spec_perturb_at(hash, (t - 1) as nat) / 32 }
    }

    /// Start of window `t` in a table of `cap` slots: `hash mod cap`, then
    /// `(5i + 1 + perturb) mod cap`.
    pub open spec fn spec_window_start(hash: u64, cap: int, t: nat) -> int
        decreases t
    {
        if t == 0 {
            hash as int % cap
        } else {
            (5 * spec_window_start(hash, cap, (t - 1) as nat) + 1 + spec_perturb_at(hash, t)) % cap
        }
    }

    /// Window `t` examines slot `idx`.
    pub open spec fn spec_visits(hash: u64, cap: int, t: nat, idx: int) -> bool {
        let s = spec_window_start(hash, cap, t);
        idx == s || (s + LINEAR_PROBES < cap && s < idx <= s + LINEAR_PROBES)
    }

    /// Position `(t1, i1)` is met before position `(t2, i2)`.
    pub open spec fn spec_before(t1: nat, i1: int, t2: nat, i2: int) -> bool {
        t1 < t2 || (t1 == t2 && i1 < i2)
    }

    /// The table invariant [`probe`] relies on: `table` has one state per
    /// slot and at least one slot is unused. A set table keeps an unused slot
    /// because it grows before `fill` reaches three fifths of the capacity
    /// (`needs_grow`); `pyset_table::SlotTable::wf` proves it does.
    pub open spec fn probe_table_ok(table: Seq<SlotState>, mask: usize) -> bool {
        &&& table.len() == mask as int + 1
        &&& exists|e: int| 0 <= e < table.len() && table[e] == SlotState::Unused
    }

    /// `s`, an answer of the slot closure, is true to `t`, the slot's state in
    /// the table: an unused slot and a dummy are reported as such, and an
    /// active entry as holding the key (`Match`) or not (`Other`). Which of
    /// the two is up to the closure (the key comparison), and may differ from
    /// one visit of the slot to the next.
    pub open spec fn reports(s: SlotState, t: SlotState) -> bool {
        &&& (s == SlotState::Unused <==> t == SlotState::Unused)
        &&& (s == SlotState::Dummy <==> t == SlotState::Dummy)
    }

    /// `ans` records answers the closure `slot` gave: the answer at position
    /// `(t, i)` is one `slot(i)` returns.
    #[verifier::prophetic]
    pub open spec fn answered<F: Fn(usize) -> SlotState>(
        slot: F,
        ans: Map<(nat, int), SlotState>,
        mask: usize,
    ) -> bool {
        forall|p: (nat, int)| #[trigger] ans.contains_key(p) ==> {
            &&& 0 <= p.1 <= mask
            &&& call_ensures(slot, (p.1 as usize,), ans[p])
        }
    }

    /// Every slot examined before position `(t, idx)` is not unused, and the
    /// answer given there (`ans`) was not the key, so CPython's loop runs on
    /// past it.
    pub open spec fn probed_past(
        table: Seq<SlotState>,
        ans: Map<(nat, int), SlotState>,
        hash: u64,
        cap: int,
        t: nat,
        idx: int,
    ) -> bool {
        forall|t2: nat, i2: int|
            #[trigger] spec_visits(hash, cap, t2, i2) && spec_before(t2, i2, t, idx) ==> {
                &&& table[i2] != SlotState::Unused
                &&& ans.contains_key((t2, i2))
                &&& ans[(t2, i2)] != SlotState::Match
            }
    }

    /// Slot `d`, examined at position `(t1, d)`, is a dummy, and no later
    /// position before `(t, idx)` is.
    pub open spec fn last_dummy_at(
        table: Seq<SlotState>,
        hash: u64,
        cap: int,
        t1: nat,
        d: int,
        t: nat,
        idx: int,
    ) -> bool {
        &&& spec_visits(hash, cap, t1, d)
        &&& spec_before(t1, d, t, idx)
        &&& table[d] == SlotState::Dummy
        &&& forall|t2: nat, i2: int|
            #[trigger] spec_visits(hash, cap, t2, i2) && spec_before(t1, d, t2, i2)
                && spec_before(t2, i2, t, idx) ==> table[i2] != SlotState::Dummy
    }

    /// `dummy` is the last dummy slot met before position `(t, idx)`, or
    /// `None` when there is none.
    pub open spec fn last_dummy_before(
        table: Seq<SlotState>,
        hash: u64,
        cap: int,
        t: nat,
        idx: int,
        dummy: Option<usize>,
    ) -> bool {
        match dummy {
            None => forall|t2: nat, i2: int|
                #[trigger] spec_visits(hash, cap, t2, i2) && spec_before(t2, i2, t, idx)
                    ==> table[i2] != SlotState::Dummy,
            Some(d) => exists|t1: nat| #[trigger] last_dummy_at(table, hash, cap, t1, d as int, t, idx),
        }
    }

    /// Loop invariant of [`probe`]: everything met before position `(t, idx)`
    /// is accounted for, and `dt` is the window of the last dummy met.
    pub open spec fn scan_inv(
        table: Seq<SlotState>,
        ans: Map<(nat, int), SlotState>,
        hash: u64,
        cap: int,
        t: nat,
        idx: int,
        dummy: Option<usize>,
        dt: nat,
    ) -> bool {
        &&& probed_past(table, ans, hash, cap, t, idx)
        &&& last_dummy_before(table, hash, cap, t, idx, dummy)
        &&& (dummy matches Some(d) ==> last_dummy_at(table, hash, cap, dt, d as int, t, idx))
    }

    /// Termination measure of [`probe`]: once `perturb` is 0, the unused slot
    /// `e` is `n < cap` perturbation-free steps away from window start `i`.
    pub open spec fn lcg_fuel(perturb: u64, n: nat, i: int, e: int, cap: int) -> bool {
        perturb == 0 ==> n < cap && lcg_mod(i, n, cap) == e
    }

    /// `end` is [`probe_end`]'s window end for start `i`.
    pub open spec fn window_end_ok(i: int, end: int, cap: int) -> bool {
        &&& end == i || end == i + LINEAR_PROBES
        &&& (end == i + LINEAR_PROBES <==> i + LINEAR_PROBES < cap)
        &&& end < cap
    }

    /// Examining slot `idx` at position `(t, idx)` and being answered `s`,
    /// neither unused nor the key, extends [`scan_inv`] past it.
    proof fn lemma_scan_step(
        table: Seq<SlotState>,
        ans: Map<(nat, int), SlotState>,
        hash: u64,
        cap: int,
        t: nat,
        idx: usize,
        s: SlotState,
        dummy: Option<usize>,
        dt: nat,
        dummy2: Option<usize>,
        dt2: nat,
    )
        requires
            idx < table.len(),
            spec_visits(hash, cap, t, idx as int),
            scan_inv(table, ans, hash, cap, t, idx as int, dummy, dt),
            reports(s, table[idx as int]),
            s == SlotState::Dummy || s == SlotState::Other,
            s == SlotState::Dummy ==> dummy2 == Some(idx) && dt2 == t,
            s == SlotState::Other ==> dummy2 == dummy && dt2 == dt,
        ensures
            scan_inv(table, ans.insert((t, idx as int), s), hash, cap, t, idx as int + 1, dummy2, dt2),
    {
        let ans2 = ans.insert((t, idx as int), s);
        assert forall|t2: nat, i2: int|
            #[trigger] spec_visits(hash, cap, t2, i2) && spec_before(t2, i2, t, idx as int + 1) implies {
                &&& table[i2] != SlotState::Unused
                &&& ans2.contains_key((t2, i2))
                &&& ans2[(t2, i2)] != SlotState::Match
            } by {
            if !spec_before(t2, i2, t, idx as int) {
                assert(t2 == t && i2 == idx as int);
            } else {
                assert((t2, i2) != (t, idx as int));
            }
        }
        assert(probed_past(table, ans2, hash, cap, t, idx as int + 1));
        if s == SlotState::Dummy {
            assert(dummy2 == Some(idx));
            assert(last_dummy_at(table, hash, cap, t, idx as int, t, idx as int + 1));
            // Unfold the option for the solver.
            assert(dummy2 matches Some(d) && d == idx);
        } else {
            match dummy {
                None => {
                    assert forall|t2: nat, i2: int|
                        #[trigger] spec_visits(hash, cap, t2, i2) && spec_before(t2, i2, t, idx as int + 1)
                        implies table[i2] != SlotState::Dummy by {
                        if !spec_before(t2, i2, t, idx as int) {
                            assert(t2 == t && i2 == idx as int);
                        }
                    }
                },
                Some(d) => {
                    assert forall|t2: nat, i2: int|
                        #[trigger] spec_visits(hash, cap, t2, i2) && spec_before(dt, d as int, t2, i2)
                            && spec_before(t2, i2, t, idx as int + 1)
                        implies table[i2] != SlotState::Dummy by {
                        if !spec_before(t2, i2, t, idx as int) {
                            assert(t2 == t && i2 == idx as int);
                        }
                    }
                    assert(last_dummy_at(table, hash, cap, dt, d as int, t, idx as int + 1));
                },
            }
        }
    }

    /// Finishing window `t` (ending at `end`) without a hit is reaching the
    /// start of window `t + 1`.
    proof fn lemma_next_window(
        table: Seq<SlotState>,
        ans: Map<(nat, int), SlotState>,
        hash: u64,
        cap: int,
        t: nat,
        end: int,
        dummy: Option<usize>,
        dt: nat,
    )
        requires
            window_end_ok(spec_window_start(hash, cap, t), end, cap),
            scan_inv(table, ans, hash, cap, t, end + 1, dummy, dt),
        ensures
            scan_inv(table, ans, hash, cap, t + 1, spec_window_start(hash, cap, t + 1), dummy, dt),
    {
        let s1 = spec_window_start(hash, cap, t + 1);
        assert forall|t2: nat, i2: int| #[trigger] spec_visits(hash, cap, t2, i2) implies
            (spec_before(t2, i2, t + 1, s1) <==> spec_before(t2, i2, t, end + 1)) by {
        }
        if let Some(d) = dummy {
            assert(last_dummy_at(table, hash, cap, dt, d as int, t + 1, s1));
        }
    }

    /// Recording the answer `s` that `slot(idx)` just gave keeps [`answered`].
    proof fn lemma_answered_insert<F: Fn(usize) -> SlotState>(
        slot: F,
        ans: Map<(nat, int), SlotState>,
        mask: usize,
        t: nat,
        idx: usize,
        s: SlotState,
    )
        requires
            answered(slot, ans, mask),
            idx <= mask,
            call_ensures(slot, (idx,), s),
        ensures
            answered(slot, ans.insert((t, idx as int), s), mask),
    {
        let ans2 = ans.insert((t, idx as int), s);
        assert forall|p: (nat, int)| #[trigger] ans2.contains_key(p) implies {
            &&& 0 <= p.1 <= mask
            &&& call_ensures(slot, (p.1 as usize,), ans2[p])
        } by {
            if p != (t, idx as int) {
                assert(ans.contains_key(p));
            }
        }
    }

    /// A closure that answers exactly `table` (the key comparison is pure)
    /// gives [`probe`] its plain reading: no slot met before position
    /// `(t, idx)` holds the key.
    pub proof fn lemma_exact_answers<F: Fn(usize) -> SlotState>(
        slot: F,
        table: Seq<SlotState>,
        ans: Map<(nat, int), SlotState>,
        hash: u64,
        mask: usize,
        t: nat,
        idx: int,
    )
        requires
            table.len() == mask as int + 1,
            forall|i: usize, s: SlotState|
                i <= mask && #[trigger] call_ensures(slot, (i,), s) ==> s == table[i as int],
            answered(slot, ans, mask),
            probed_past(table, ans, hash, mask as int + 1, t, idx),
        ensures
            forall|t2: nat, i2: int|
                #[trigger] spec_visits(hash, mask as int + 1, t2, i2) && spec_before(t2, i2, t, idx)
                    ==> table[i2] != SlotState::Unused && table[i2] != SlotState::Match,
    {
        assert forall|t2: nat, i2: int|
            #[trigger] spec_visits(hash, mask as int + 1, t2, i2) && spec_before(t2, i2, t, idx)
                implies table[i2] != SlotState::Unused && table[i2] != SlotState::Match by {
            assert(ans.contains_key((t2, i2)));
            assert(call_ensures(slot, ((t2, i2).1 as usize,), ans[(t2, i2)]));
        }
    }
}

/// Initial probe index `(hash as usize) & mask`.
///
/// Always satisfies `res <= mask`, so whenever `mask == cap - 1` and `cap > 0`,
/// `res < cap` (guaranteed in-bounds). For a power-of-two `cap` it is
/// `hash mod cap`, on 32- and 64-bit targets alike.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <= mask,
        forall|cap: usize| is_valid_mask(mask, cap) ==> res < cap,
        forall|cap: usize| #[trigger] is_valid_mask(mask, cap) && is_pow2(cap as int)
            ==> res as int == hash as int % cap as int,
))]
pub fn probe_index(hash: u64, mask: usize) -> usize {
    let h = hash as usize;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_bitand_le_mask(h, mask);
        if mask < usize::MAX && is_pow2(mask as int + 1) {
            lemma_and_mask_is_mod(hash, mask, (mask + 1) as usize);
        }
    }
    h & mask
}

/// Advance CPython's perturbation value: `perturb >> PERTURB_SHIFT`.
///
/// Equals `perturb / 32` and strictly decreases any non-zero `perturb`, so the
/// perturbation term converges to `0` in finitely many steps.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res as int == perturb as int / 32,
        res <= perturb,
        perturb > 0 ==> res < perturb,
))]
pub(crate) fn next_perturb(perturb: u64) -> u64 {
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_rshift_perturb(perturb);
        assert(perturb >> 5u32 == perturb / 32) by (bit_vector);
    }
    perturb >> PERTURB_SHIFT
}

/// CPython's perturbed probe step: `(i * 5 + 1 + perturb) & mask` in wrapping
/// `u64` arithmetic.
///
/// Proved equal to that formula (`spec_probe_mix`, then `& mask`), overflow-free
/// for all inputs, and `res <= mask` (hence `res < cap` whenever
/// `mask == cap - 1` and `cap > 0`). For a power-of-two `cap` it is
/// `(5 * idx + 1 + perturb) mod cap`: the 64-bit wrap-around never shows.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == (spec_probe_mix(idx, perturb) as usize) & mask,
        res <= mask,
        forall|cap: usize| is_valid_mask(mask, cap) ==> res < cap,
        forall|cap: usize| #[trigger] is_valid_mask(mask, cap) && is_pow2(cap as int)
            ==> res as int == (5 * idx as int + 1 + perturb as int) % cap as int,
))]
pub(crate) fn next_probe(idx: usize, perturb: u64, mask: usize) -> usize {
    let a = (idx as u64).wrapping_mul(5);
    let b = a.wrapping_add(1);
    let mixed = b.wrapping_add(perturb);
    let m = mixed as usize;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_probe_mix(idx, perturb, a, b, mixed);
        lemma_bitand_le_mask(m, mask);
        if mask < usize::MAX && is_pow2(mask as int + 1) {
            lemma_and_mask_is_mod(mixed, mask, (mask + 1) as usize);
            lemma_mod_u64_wrap(idx as int * 5 + 1 + perturb as int, mask as int + 1);
        }
    }
    m & mask
}

/// Inclusive upper bound of CPython's linear probe window starting at `idx`.
///
/// Returns `idx + LINEAR_PROBES` when `idx + LINEAR_PROBES <= mask` (checked
/// without overflow), or `idx` otherwise. Every index `j` in `idx..=res`
/// satisfies `idx <= j <= mask < cap`, guaranteeing zero out-of-bounds panics.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        idx <= mask,
    ensures
        idx <= res,
        res <= mask,
        res == idx || res == idx + LINEAR_PROBES,
        (res == idx + LINEAR_PROBES)
            <==> ((idx as int) + (LINEAR_PROBES as int) <= (mask as int)),
        forall|cap: usize| is_valid_mask(mask, cap) ==> (idx <= res && res < cap),
))]
pub(crate) fn probe_end(idx: usize, mask: usize) -> usize {
    if mask >= LINEAR_PROBES && idx <= mask - LINEAR_PROBES {
        idx + LINEAR_PROBES
    } else {
        idx
    }
}

/// CPython's load-factor resize predicate: `fill * 5 >= (cap - 1) * 3`.
///
/// Computed in `u128` so it never overflows for any `usize` inputs. When this
/// returns `false`, `fill < cap` is guaranteed (and for `cap >= MIN_SIZE`, at
/// least two empty slots remain), ensuring open-addressed probing always finds
/// an empty slot and terminates.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        cap > 0,
    ensures
        res <==> (fill as int) * 5 >= ((cap - 1) as int) * 3,
        !res ==> fill < cap,
        !res && cap >= MIN_SIZE ==> (fill as int) + 2 <= cap as int,
))]
pub fn needs_grow(fill: usize, cap: usize) -> bool {
    let mask = cap - 1;
    (fill as u128) * 5 >= (mask as u128) * 3
}

/// Target `minused` passed to `resize` after `set_add_entry` triggers growth:
/// `used * 4` while `used <= 50_000`, and `used * 2` above that (saturating on
/// overflow).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        used <= GROWTH_THRESHOLD ==> res == used * 4,
        used > GROWTH_THRESHOLD && used <= usize::MAX / 2 ==> res == used * 2,
        res >= used,
))]
pub fn minused_for_add(used: usize) -> usize {
    if used > GROWTH_THRESHOLD {
        if used <= usize::MAX / 2 {
            used * 2
        } else {
            usize::MAX
        }
    } else {
        used * 4
    }
}

/// Smallest power-of-two capacity `>= MIN_SIZE` strictly greater than `cap`,
/// saturating at the largest power of two representable in `usize` when `cap`
/// is already at or above that ceiling.
///
/// Used both as `resize(minused)`'s capacity computation and to advance a
/// power-of-two table capacity.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        is_valid_cap(res),
        res >= MIN_SIZE,
        cap <= usize::MAX / 2 ==> res > cap,
        res <= usize::MAX / 2 ==> res > cap,
        // Smallest: CPython's `while (newsize <= minused) newsize <<= 1;`
        // stops at the first power of two above `cap`, and capacity decides
        // set iteration order.
        res > MIN_SIZE ==> res / 2 <= cap,
))]
pub fn next_capacity(cap: usize) -> usize {
    let mut newsize: usize = MIN_SIZE;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_min_size_is_pow2();
    }
    while newsize <= cap && newsize <= usize::MAX / 2 {
        #[cfg(verus_keep_ghost)]
        invariant([
            is_valid_cap(newsize),
            newsize <= MIN_SIZE || newsize / 2 <= cap,
        ]);
        #[cfg(verus_keep_ghost)]
        decreases(usize::MAX - newsize);

        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_pow2_double(newsize as int);
        }
        newsize *= 2;
    }
    newsize
}

/// Advance `set_pop`'s scan finger by one slot, wrapping to `0` after `mask`.
///
/// Overflow-free even at `mask == usize::MAX` and guaranteed `res <= mask`
/// (hence `res < cap` when `mask == cap - 1` and `cap > 0`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <= mask,
        idx < mask ==> res == idx + 1,
        idx >= mask ==> res == 0,
        forall|cap: usize| is_valid_mask(mask, cap) ==> res < cap,
))]
pub fn next_finger(idx: usize, mask: usize) -> usize {
    if idx >= mask { 0 } else { idx + 1 }
}

/// What one slot of the caller's table holds, as seen by the key being probed
/// for.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SlotState {
    /// Never used since the last resize (`key == NULL`): the probe stops here.
    Unused,
    /// A deleted entry (`key == dummy`).
    Dummy,
    /// An active entry equal to the key.
    Match,
    /// An active entry holding another key.
    Other,
}

/// Where [`probe`] stops.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ProbeHit {
    /// The key is at this slot.
    Found(usize),
    /// The key is absent. `unused` is the first unused slot met; `dummy` is
    /// the last dummy met before it, which `set_add_entry` reuses.
    Vacant { unused: usize, dummy: Option<usize> },
}

/// CPython's probe loop (`set_lookkey`, `set_add_entry`, `set_insert_clean`):
/// examine the slots of `hash`'s probe sequence in order, through `slot`,
/// until one is unused or holds the key.
///
/// Window `t` starts at `spec_window_start(hash, mask + 1, t)` and covers the
/// next [`LINEAR_PROBES`] slots too when they fit before the end of the table;
/// then `perturb` is shifted and the next window starts at
/// `(5i + 1 + perturb) mod cap`.
///
/// `slot` must be true to one fixed table (the ghost `table`) in which at
/// least one slot is unused (`probe_table_ok`): every answer it gives
/// `reports` the slot's state. Whether an active entry holds the key is the
/// closure's to decide, at each visit: nothing requires it to answer the same
/// when a slot is visited twice, just as CPython calls `__eq__` afresh. Given
/// that, Verus proves:
/// - the loop terminates: `perturb` reaches 0 after at most 13 windows, and
///   from then on the window starts follow `i -> (5i + 1) mod cap`, which
///   reaches every slot within `cap` windows (`lemma_lcg_full_period`);
/// - the result is the first position of the probe sequence whose slot is
///   unused or was answered as holding the key (`probed_past`, over the
///   answers `ans` given at each position), and on a miss `dummy` is the last
///   dummy met before the unused slot (`last_dummy_before`).
///
/// For a closure that answers exactly `table`, this is the first position
/// whose slot is unused or holds the key (`lemma_exact_answers`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    with Ghost(table): Ghost<Seq<SlotState>>
    requires
        mask < usize::MAX,
        is_pow2(mask as int + 1),
        probe_table_ok(table, mask),
        forall|idx: usize| idx <= mask ==> call_requires(slot, (idx,)),
        forall|idx: usize, s: SlotState|
            idx <= mask && #[trigger] call_ensures(slot, (idx,), s) ==> reports(s, table[idx as int]),
    ensures
        match res {
            ProbeHit::Found(idx) => {
                &&& idx <= mask
                &&& call_ensures(slot, (idx,), SlotState::Match)
                &&& exists|t: nat, ans: Map<(nat, int), SlotState>|
                    spec_visits(hash, mask as int + 1, t, idx as int)
                    && answered(slot, ans, mask)
                    && #[trigger] probed_past(table, ans, hash, mask as int + 1, t, idx as int)
            },
            ProbeHit::Vacant { unused, dummy } => {
                &&& unused <= mask
                &&& table[unused as int] == SlotState::Unused
                &&& exists|t: nat, ans: Map<(nat, int), SlotState>|
                    spec_visits(hash, mask as int + 1, t, unused as int)
                    && answered(slot, ans, mask)
                    && #[trigger] probed_past(table, ans, hash, mask as int + 1, t, unused as int)
                    && last_dummy_before(table, hash, mask as int + 1, t, unused as int, dummy)
            },
        },
))]
pub fn probe<F: Fn(usize) -> SlotState>(hash: u64, mask: usize, slot: F) -> ProbeHit {
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost cap: int = mask as int + 1;
        let ghost e: int = choose|e: int| 0 <= e < table.len() && table[e] == SlotState::Unused;
        let ghost mut t: nat = 0;
        let ghost mut dt: nat = 0;
        let ghost mut n: nat = 0;
        let ghost mut ans: Map<(nat, int), SlotState> = Map::empty();
    }
    let mut i = probe_index(hash, mask);
    let mut perturb = hash;
    let mut dummy: Option<usize> = None;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(is_valid_mask(mask, (mask + 1) as usize));
        if perturb == 0 {
            n = lemma_lcg_full_period(i as int, e, cap);
        }
    }
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            mask < usize::MAX,
            is_pow2(cap),
            cap == mask as int + 1,
            probe_table_ok(table, mask),
            forall|idx: usize| idx <= mask ==> call_requires(slot, (idx,)),
            forall|idx: usize, s: SlotState|
                idx <= mask && #[trigger] call_ensures(slot, (idx,), s) ==> reports(s, table[idx as int]),
            answered(slot, ans, mask),
            0 <= e < cap,
            table[e] == SlotState::Unused,
            i <= mask,
            i as int == spec_window_start(hash, cap, t),
            perturb as int == spec_perturb_at(hash, t),
            lcg_fuel(perturb, n, i as int, e, cap),
            scan_inv(table, ans, hash, cap, t, i as int, dummy, dt),
        decreases perturb, n,
    ))]
    loop {
        let end = probe_end(i, mask);
        let mut idx = i;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                mask < usize::MAX,
                cap == mask as int + 1,
                probe_table_ok(table, mask),
                forall|idx: usize| idx <= mask ==> call_requires(slot, (idx,)),
                forall|idx: usize, s: SlotState|
                    idx <= mask && #[trigger] call_ensures(slot, (idx,), s) ==> reports(s, table[idx as int]),
                answered(slot, ans, mask),
                i <= idx <= end + 1,
                window_end_ok(i as int, end as int, cap),
                i as int == spec_window_start(hash, cap, t),
                scan_inv(table, ans, hash, cap, t, idx as int, dummy, dt),
            decreases end + 1 - idx,
        ))]
        while idx <= end {
            let state = slot(idx);
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(spec_visits(hash, cap, t, idx as int));
            }
            #[cfg(verus_keep_ghost)]
            proof_decl! {
                let ghost d0: Option<usize> = dummy;
            }
            match state {
                SlotState::Unused => return ProbeHit::Vacant { unused: idx, dummy },
                SlotState::Match => return ProbeHit::Found(idx),
                SlotState::Dummy => {
                    dummy = Some(idx);
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_scan_step(table, ans, hash, cap, t, idx, state, d0, dt, dummy, t);
                        lemma_answered_insert(slot, ans, mask, t, idx, state);
                        ans = ans.insert((t, idx as int), state);
                        dt = t;
                    }
                }
                SlotState::Other => {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_scan_step(table, ans, hash, cap, t, idx, state, d0, dt, dummy, dt);
                        lemma_answered_insert(slot, ans, mask, t, idx, state);
                        ans = ans.insert((t, idx as int), state);
                    }
                }
            }
            idx += 1;
        }

        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost i0: usize = i;
            let ghost p0: u64 = perturb;
        }
        perturb = next_perturb(perturb);
        i = next_probe(i, perturb, mask);
        #[cfg(verus_keep_ghost)]
        proof! {
            // The window start was examined and is not unused, so it is not `e`.
            assert(spec_visits(hash, cap, t, i0 as int));
            assert(i0 as int != e);
            assert(is_valid_mask(mask, (mask + 1) as usize));
            assert(i as int == spec_window_start(hash, cap, t + 1));
            lemma_next_window(table, ans, hash, cap, t, end as int, dummy, dt);
            if p0 == 0 {
                n = (n - 1) as nat;
            } else if perturb == 0 {
                n = lemma_lcg_full_period(i as int, e, cap);
            }
            t = t + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_index_stays_within_mask() {
        for &cap in &[8usize, 16, 32, 64, 1024] {
            let mask = cap - 1;
            for &h in &[0u64, 1, 7, 8, 9, u64::MAX, 0xdead_beef_cafe_babe] {
                let idx = probe_index(h, mask);
                assert!(idx <= mask);
                assert!(idx < cap);
                assert_eq!(idx, (h as usize) & mask);
            }
        }
    }

    #[test]
    fn next_probe_matches_cpython_and_never_overflows() {
        let mask = 31;
        assert_eq!(next_probe(0, 0, mask), 1);
        assert_eq!(next_probe(1, 0, mask), 6);
        assert_eq!(next_probe(6, 0, mask), 31);
        assert_eq!(next_probe(31, 0, mask), (31 * 5 + 1) & mask);

        // Extreme values must not panic or exceed mask.
        assert!(next_probe(usize::MAX, u64::MAX, mask) <= mask);
        assert_eq!(
            next_probe(usize::MAX, u64::MAX, usize::MAX),
            ((usize::MAX as u64)
                .wrapping_mul(5)
                .wrapping_add(1)
                .wrapping_add(u64::MAX)) as usize
        );
    }

    #[test]
    fn next_perturb_monotonically_reaches_zero() {
        let mut p = u64::MAX;
        let mut steps = 0;
        while p > 0 {
            let next = next_perturb(p);
            assert!(next < p);
            p = next;
            steps += 1;
        }
        assert_eq!(p, 0);
        assert_eq!(next_perturb(0), 0);
        assert_eq!(steps, 13); // ceil(64 / 5)
    }

    #[test]
    fn probe_end_respects_window_and_mask() {
        // Small table (cap = 8, mask = 7 < LINEAR_PROBES = 9): never extends.
        for i in 0..=7 {
            assert_eq!(probe_end(i, 7), i);
        }
        // Larger table (cap = 16, mask = 15): extends for i <= 6, not for i >= 7.
        for i in 0..=6 {
            assert_eq!(probe_end(i, 15), i + LINEAR_PROBES);
            assert!(probe_end(i, 15) < 16);
        }
        for i in 7..=15 {
            assert_eq!(probe_end(i, 15), i);
        }
        // Extreme mask near usize::MAX must not overflow.
        assert_eq!(probe_end(usize::MAX, usize::MAX), usize::MAX);
        assert_eq!(
            probe_end(usize::MAX - LINEAR_PROBES, usize::MAX),
            usize::MAX
        );
    }

    #[test]
    fn needs_grow_matches_three_fifths_threshold() {
        // cap = 8, mask = 7, mask * 3 = 21: fill <= 4 => false, fill >= 5 => true.
        for fill in 0..=4 {
            assert!(!needs_grow(fill, 8));
            assert!(fill < 8);
        }
        for fill in 5..=8 {
            assert!(needs_grow(fill, 8));
        }

        // cap = 32, mask = 31, mask * 3 = 93: fill <= 18 (90 < 93) => false, 19 (95 >= 93) => true.
        assert!(!needs_grow(18, 32));
        assert!(needs_grow(19, 32));

        // Large values must not overflow.
        assert!(needs_grow(usize::MAX, usize::MAX));
        assert!(!needs_grow(0, usize::MAX));
    }

    #[test]
    fn minused_for_add_matches_cpython_rule() {
        assert_eq!(minused_for_add(0), 0);
        assert_eq!(minused_for_add(5), 20);
        assert_eq!(minused_for_add(50_000), 200_000);
        assert_eq!(minused_for_add(50_001), 100_002);
        assert_eq!(minused_for_add(usize::MAX), usize::MAX);
    }

    #[test]
    fn next_capacity_is_power_of_two_and_strictly_larger() {
        for cap in 0..8 {
            assert_eq!(next_capacity(cap), 8);
        }
        assert_eq!(next_capacity(8), 16);
        assert_eq!(next_capacity(15), 16);
        assert_eq!(next_capacity(16), 32);
        assert_eq!(next_capacity(20), 32);
        assert_eq!(next_capacity(31), 32);
        assert_eq!(next_capacity(32), 64);

        // Saturation near usize::MAX stays a power of two.
        let max_pow2 = (usize::MAX / 2) + 1;
        assert!(max_pow2.is_power_of_two());
        assert_eq!(next_capacity(max_pow2 - 1), max_pow2);
        assert_eq!(next_capacity(max_pow2), max_pow2);
        assert_eq!(next_capacity(usize::MAX), max_pow2);
    }

    #[test]
    fn next_finger_wraps_cleanly() {
        assert_eq!(next_finger(0, 7), 1);
        assert_eq!(next_finger(6, 7), 7);
        assert_eq!(next_finger(7, 7), 0);
        assert_eq!(next_finger(usize::MAX, usize::MAX), 0);
    }

    #[test]
    fn perturbation_free_step_has_full_period() {
        for k in 0..=16 {
            let cap = 1usize << k;
            let mask = cap - 1;
            let mut seen = vec![false; cap];
            let mut i = 0;
            for _ in 0..cap {
                seen[i] = true;
                i = next_probe(i, 0, mask);
            }
            assert!(seen.iter().all(|&s| s), "cap {cap}");
            assert_eq!(i, 0, "cap {cap}: the cycle closes after cap steps");
        }
    }

    /// `set_add_entry`'s loop transcribed from CPython 3.12.3 `setobject.c`.
    fn cpython_probe(hash: u64, table: &[SlotState]) -> ProbeHit {
        let mask = table.len() - 1;
        let mut i = (hash as usize) & mask;
        let mut perturb = hash;
        let mut freeslot = None;
        loop {
            let mut probes = if i + LINEAR_PROBES <= mask {
                LINEAR_PROBES
            } else {
                0
            };
            let mut j = i;
            loop {
                match table[j] {
                    SlotState::Unused => {
                        return ProbeHit::Vacant {
                            unused: j,
                            dummy: freeslot,
                        };
                    }
                    SlotState::Match => return ProbeHit::Found(j),
                    SlotState::Dummy => freeslot = Some(j),
                    SlotState::Other => {}
                }
                j += 1;
                if probes == 0 {
                    break;
                }
                probes -= 1;
            }
            perturb >>= PERTURB_SHIFT;
            i = (i
                .wrapping_mul(5)
                .wrapping_add(1)
                .wrapping_add(perturb as usize))
                & mask;
        }
    }

    #[test]
    fn probe_matches_cpython_loop() {
        // A small deterministic generator: tables with one unused slot, many
        // dummies and the occasional match, for capacities 8 to 64.
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..4000 {
            let cap = 8usize << (round % 4);
            let mut table: Vec<SlotState> = (0..cap)
                .map(|_| match next() % 8 {
                    0..=2 => SlotState::Dummy,
                    3 if round % 3 == 0 => SlotState::Match,
                    _ => SlotState::Other,
                })
                .collect();
            let unused = (next() as usize) % cap;
            table[unused] = SlotState::Unused;
            let hash = next();
            let got = probe(hash, cap - 1, |idx| table[idx]);
            assert_eq!(
                got,
                cpython_probe(hash, &table),
                "hash {hash:#x}, cap {cap}"
            );
        }
    }

    #[test]
    fn probe_finds_a_lone_unused_slot() {
        // Every other slot full: the probe must reach the single unused one
        // from any hash, including after perturbation runs out.
        for cap in [8usize, 16, 32, 1024] {
            for unused in [0, 1, cap / 2, cap - 1] {
                let hit = probe(u64::MAX - 3, cap - 1, |idx| {
                    if idx == unused {
                        SlotState::Unused
                    } else {
                        SlotState::Other
                    }
                });
                assert_eq!(
                    hit,
                    ProbeHit::Vacant {
                        unused,
                        dummy: None
                    }
                );
            }
        }
    }
}
