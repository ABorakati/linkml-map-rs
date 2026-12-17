//! Verified slot-derivation precedence and multi-source resolution kernel for `linkml-map-core::engine`.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Resolution state of a single deduplicated candidate source slot in a row.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SourceCell {
    /// The source slot is absent or holds `Value::Null`.
    Missing,
    /// The source slot holds a concrete non-null value.
    Present,
    /// The source slot is ambiguous in a merged row (upstream `_AMBIGUOUS` sentinel).
    Ambiguous,
}

/// Error returned when multi-source resolution cannot yield a single concrete value.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SourceResolveError {
    /// Exactly one non-missing source was found at `usize`, and it is ambiguous.
    Ambiguous(usize),
    /// Two or more non-missing sources (present or ambiguous) were found.
    Multiple,
}

/// Which derivation branch `_derive_slot` selects for a target slot.
///
/// Covers the core branches of upstream `ObjectTransformer._derive_slot`
/// (`value` > `expr` > `populated_from` > `sources` > implicit same-name copy).
/// The specialised branches the engine checks between `value` and `expr`
/// (`unit_conversion`, `pivot_operation`, `aggregation_operation`) and the
/// nested `class_derivations` branch after `sources` are not modelled here.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SlotStrategy {
    Value,
    Expr,
    PopulatedFrom,
    Sources,
    ImplicitCopy,
    Omit,
}

crate::verus_only! {
    pub open spec fn is_missing(cell: SourceCell) -> bool {
        cell == SourceCell::Missing
    }

    pub open spec fn all_missing(cells: Seq<SourceCell>) -> bool {
        forall|k: int| 0 <= k < cells.len() ==> cells[k] == SourceCell::Missing
    }

    pub open spec fn unique_at(cells: Seq<SourceCell>, idx: int, kind: SourceCell) -> bool {
        0 <= idx < cells.len()
            && cells[idx] == kind
            && forall|k: int| 0 <= k < cells.len() && k != idx ==> cells[k] == SourceCell::Missing
    }

    pub open spec fn has_multiple_non_missing(cells: Seq<SourceCell>) -> bool {
        exists|i: int, j: int|
            0 <= i < j < cells.len()
                && !is_missing(#[trigger] cells[i])
                && !is_missing(#[trigger] cells[j])
    }

    pub open spec fn resolve_loop_inv(
        cells: Seq<SourceCell>,
        i: usize,
        found: Option<(usize, bool)>,
    ) -> bool {
        0 <= i <= cells.len()
            && match found {
                None => forall|k: int| 0 <= k < i ==> cells[k] == SourceCell::Missing,
                Some((idx, is_amb)) =>
                    0 <= idx < i
                    && (if is_amb {
                        cells[idx as int] == SourceCell::Ambiguous
                    } else {
                        cells[idx as int] == SourceCell::Present
                    })
                    && (forall|k: int| 0 <= k < i && k != idx as int ==> cells[k] == SourceCell::Missing),
            }
    }

    pub open spec fn expected_slot_strategy(
        has_value: bool,
        has_expr: bool,
        has_populated_from: bool,
        has_sources: bool,
        copy_included: bool,
    ) -> SlotStrategy {
        if has_value {
            SlotStrategy::Value
        } else if has_expr {
            SlotStrategy::Expr
        } else if has_populated_from {
            SlotStrategy::PopulatedFrom
        } else if has_sources {
            SlotStrategy::Sources
        } else if copy_included {
            SlotStrategy::ImplicitCopy
        } else {
            SlotStrategy::Omit
        }
    }

    pub proof fn lemma_multiple_witness(cells: Seq<SourceCell>, i: int, j: int)
        requires
            0 <= i < j < cells.len(),
            !is_missing(cells[i]),
            !is_missing(cells[j]),
        ensures
            has_multiple_non_missing(cells),
            !all_missing(cells),
            forall|idx: int| !unique_at(cells, idx, SourceCell::Present),
            forall|idx: int| !unique_at(cells, idx, SourceCell::Ambiguous),
    {}
}

/// Resolve a slice of deduplicated candidate source cells into at most one concrete source index.
///
/// Precedence matches `linkml-map-core::engine::sources`:
/// - Two or more non-missing cells (including any `Ambiguous` cell) yield `Err(SourceResolveError::Multiple)`.
/// - One non-missing cell that is `Ambiguous` yields `Err(SourceResolveError::Ambiguous(idx))` (never leaks as `Ok`).
/// - One non-missing cell that is `Present` yields `Ok(Some(idx))`.
/// - Zero non-missing cells yields `Ok(None)`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        // 1. No-Sentinel-Leakage: never returns Ok(Some(idx)) pointing to an Ambiguous cell
        match res {
            Ok(Some(idx)) => idx < cells.len() && cells@[idx as int] != SourceCell::Ambiguous,
            _ => true,
        },
        // 2. Single-Present Soundness (and iff)
        match res {
            Ok(Some(idx)) => unique_at(cells@, idx as int, SourceCell::Present),
            _ => forall|idx: int| !unique_at(cells@, idx, SourceCell::Present),
        },
        // 3. All-Missing (iff)
        res == Ok(None) <==> all_missing(cells@),
        // 4. Single-Ambiguous (iff)
        match res {
            Err(SourceResolveError::Ambiguous(idx)) => unique_at(cells@, idx as int, SourceCell::Ambiguous),
            _ => forall|idx: int| !unique_at(cells@, idx, SourceCell::Ambiguous),
        },
        // 5. Multi-Source Detection (iff)
        res == Err(SourceResolveError::Multiple) <==> has_multiple_non_missing(cells@),
))]
pub fn resolve_single_source_index(
    cells: &[SourceCell],
) -> Result<Option<usize>, SourceResolveError> {
    let mut found: Option<(usize, bool)> = None;
    let mut i: usize = 0;

    while i < cells.len() {
        #[cfg(verus_keep_ghost)]
        invariant([resolve_loop_inv(cells.view(), i, found)]);
        #[cfg(verus_keep_ghost)]
        decreases(cells.len() - i);

        match cells[i] {
            SourceCell::Missing => {}
            SourceCell::Present => {
                if let Some((prev, _)) = found {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_multiple_witness(cells@, prev as int, i as int);
                    }
                    let _ = prev;
                    return Err(SourceResolveError::Multiple);
                }
                found = Some((i, false));
            }
            SourceCell::Ambiguous => {
                if let Some((prev, _)) = found {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_multiple_witness(cells@, prev as int, i as int);
                    }
                    let _ = prev;
                    return Err(SourceResolveError::Multiple);
                }
                found = Some((i, true));
            }
        }
        i += 1;
    }

    match found {
        None => Ok(None),
        Some((idx, false)) => Ok(Some(idx)),
        Some((idx, true)) => Err(SourceResolveError::Ambiguous(idx)),
    }
}

/// Classify which derivation strategy applies to a slot, in the order upstream
/// `ObjectTransformer._derive_slot` tests its branches:
/// `Value > Expr > PopulatedFrom > Sources > ImplicitCopy > Omit`.
///
/// `has_expr`, `has_populated_from` and `has_sources` mean "set and non-empty",
/// as upstream's `elif slot_derivation.expr:` truthiness tests do.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == expected_slot_strategy(has_value, has_expr, has_populated_from, has_sources, copy_included),
        (res == SlotStrategy::Value) <==> has_value,
        (res == SlotStrategy::Expr) <==> (!has_value && has_expr),
        (res == SlotStrategy::PopulatedFrom) <==> (!has_value && !has_expr && has_populated_from),
        (res == SlotStrategy::Sources) <==> (!has_value && !has_expr && !has_populated_from && has_sources),
        (res == SlotStrategy::ImplicitCopy) <==> (!has_value && !has_expr && !has_populated_from && !has_sources && copy_included),
        (res == SlotStrategy::Omit) <==> (!has_value && !has_expr && !has_populated_from && !has_sources && !copy_included),
))]
pub fn classify_slot_strategy(
    has_value: bool,
    has_expr: bool,
    has_populated_from: bool,
    has_sources: bool,
    copy_included: bool,
) -> SlotStrategy {
    if has_value {
        SlotStrategy::Value
    } else if has_expr {
        SlotStrategy::Expr
    } else if has_populated_from {
        SlotStrategy::PopulatedFrom
    } else if has_sources {
        SlotStrategy::Sources
    } else if copy_included {
        SlotStrategy::ImplicitCopy
    } else {
        SlotStrategy::Omit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_all_missing() {
        assert_eq!(resolve_single_source_index(&[]), Ok(None));
        assert_eq!(
            resolve_single_source_index(&[SourceCell::Missing, SourceCell::Missing]),
            Ok(None)
        );
    }

    #[test]
    fn resolve_single_present() {
        assert_eq!(
            resolve_single_source_index(&[
                SourceCell::Missing,
                SourceCell::Present,
                SourceCell::Missing
            ]),
            Ok(Some(1))
        );
    }

    #[test]
    fn resolve_single_ambiguous_never_leaks() {
        assert_eq!(
            resolve_single_source_index(&[
                SourceCell::Missing,
                SourceCell::Ambiguous,
                SourceCell::Missing
            ]),
            Err(SourceResolveError::Ambiguous(1))
        );
    }

    #[test]
    fn resolve_multiple_takes_precedence_over_ambiguous() {
        assert_eq!(
            resolve_single_source_index(&[SourceCell::Present, SourceCell::Present]),
            Err(SourceResolveError::Multiple)
        );
        assert_eq!(
            resolve_single_source_index(&[SourceCell::Present, SourceCell::Ambiguous]),
            Err(SourceResolveError::Multiple)
        );
        assert_eq!(
            resolve_single_source_index(&[SourceCell::Ambiguous, SourceCell::Present]),
            Err(SourceResolveError::Multiple)
        );
        assert_eq!(
            resolve_single_source_index(&[SourceCell::Ambiguous, SourceCell::Ambiguous]),
            Err(SourceResolveError::Multiple)
        );
    }

    #[test]
    fn classify_slot_strategy_precedence() {
        // Arguments: (value, expr, populated_from, sources, copy_included).
        assert_eq!(
            classify_slot_strategy(true, true, true, true, true),
            SlotStrategy::Value
        );
        assert_eq!(
            classify_slot_strategy(false, true, true, true, true),
            SlotStrategy::Expr
        );
        assert_eq!(
            classify_slot_strategy(false, false, true, true, true),
            SlotStrategy::PopulatedFrom
        );
        assert_eq!(
            classify_slot_strategy(false, false, false, true, true),
            SlotStrategy::Sources
        );
        assert_eq!(
            classify_slot_strategy(false, false, false, false, true),
            SlotStrategy::ImplicitCopy
        );
        assert_eq!(
            classify_slot_strategy(false, false, false, false, false),
            SlotStrategy::Omit
        );
    }
}
