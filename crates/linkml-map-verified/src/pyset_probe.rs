//! Verified open-addressed probe sequence and capacity arithmetic for
//! `linkml-map-core::pyset`.
//!
//! Mirrors CPython 3.13's `Objects/setobject.c` constants and arithmetic:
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

    /// Bitwise AND with `mask` always produces a value `<= mask`.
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

/// Initial probe index `(hash as usize) & mask`.
///
/// Always satisfies `res <= mask`, so whenever `mask == cap - 1` and `cap > 0`,
/// `res < cap` (guaranteed in-bounds).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <= mask,
        forall|cap: usize| is_valid_mask(mask, cap) ==> res < cap,
))]
pub fn probe_index(hash: u64, mask: usize) -> usize {
    let h = hash as usize;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_bitand_le_mask(h, mask);
    }
    h & mask
}

/// Advance CPython's perturbation value: `perturb >> PERTURB_SHIFT`.
///
/// Strictly decreases any non-zero `perturb`, so the perturbation term
/// converges to `0` in finitely many steps.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <= perturb,
        perturb > 0 ==> res < perturb,
))]
pub fn next_perturb(perturb: u64) -> u64 {
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_rshift_perturb(perturb);
    }
    perturb >> PERTURB_SHIFT
}

/// CPython's perturbed probe step: `(i * 5 + 1 + perturb) & mask` in wrapping
/// `u64` arithmetic.
///
/// Proved equal to that formula (`spec_probe_mix`, then `& mask`), overflow-free
/// for all inputs, and `res <= mask` (hence `res < cap` whenever
/// `mask == cap - 1` and `cap > 0`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == (spec_probe_mix(idx, perturb) as usize) & mask,
        res <= mask,
        forall|cap: usize| is_valid_mask(mask, cap) ==> res < cap,
))]
pub fn next_probe(idx: usize, perturb: u64, mask: usize) -> usize {
    let a = (idx as u64).wrapping_mul(5);
    let b = a.wrapping_add(1);
    let mixed = b.wrapping_add(perturb);
    let m = mixed as usize;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_probe_mix(idx, perturb, a, b, mixed);
        lemma_bitand_le_mask(m, mask);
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
pub fn probe_end(idx: usize, mask: usize) -> usize {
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
        invariant([is_valid_cap(newsize), newsize <= MIN_SIZE || newsize / 2 <= cap]);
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
    if idx >= mask {
        0
    } else {
        idx + 1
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
}
