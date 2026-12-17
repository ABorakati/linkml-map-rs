//! Verified slot-derivation precedence and multi-source resolution kernel for `linkml-map-core::engine`.

#[cfg(verus_keep_ghost)]
use crate::model;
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
/// The branches of [`crate::model::Branch`] this kernel distinguishes
/// (`value` > `expr` > `populated_from` > `sources` > implicit same-name copy),
/// with the implicit copy split in two: `ImplicitCopy` when the row holds a value
/// under the slot's own name, `Omit` when it does not (upstream has no omit
/// branch: the copy then gives null). The branches the engine checks between
/// `value` and `expr` (`unit_conversion`, `pivot_operation`, and the engine-only
/// `aggregation_operation`) and the nested `class_derivations` branch after
/// `sources` are outside this kernel's inputs.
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
    /// The kernel's cells are the model's cells with the values erased.
    pub open spec fn to_model_cell(cell: SourceCell) -> model::Cell<()> {
        match cell {
            SourceCell::Missing => model::Cell::Missing,
            SourceCell::Present => model::Cell::Value(()),
            SourceCell::Ambiguous => model::Cell::Ambiguous,
        }
    }

    pub open spec fn model_cells(cells: Seq<SourceCell>) -> Seq<model::Cell<()>> {
        cells.map_values(|c: SourceCell| to_model_cell(c))
    }

    /// How a kernel result reads as a [`model::SourcesResolution`].
    pub open spec fn as_model_resolution(
        res: Result<Option<usize>, SourceResolveError>,
    ) -> model::SourcesResolution {
        match res {
            Ok(None) => model::SourcesResolution::Absent,
            Ok(Some(i)) => model::SourcesResolution::Selected(i as int),
            Err(SourceResolveError::Ambiguous(i)) => model::SourcesResolution::AmbiguousError(i as int),
            Err(SourceResolveError::Multiple) => model::SourcesResolution::Multiple,
        }
    }

    /// The kernel's name for the model's branch. `copy_included` says whether the
    /// row holds a value under the slot's own name; the branches outside the
    /// kernel's inputs never arise (their flags are false).
    pub open spec fn strategy_of(branch: model::Branch, copy_included: bool) -> SlotStrategy {
        match branch {
            model::Branch::Value => SlotStrategy::Value,
            model::Branch::Expr => SlotStrategy::Expr,
            model::Branch::PopulatedFrom => SlotStrategy::PopulatedFrom,
            model::Branch::Sources => SlotStrategy::Sources,
            model::Branch::ImplicitCopy => if copy_included {
                SlotStrategy::ImplicitCopy
            } else {
                SlotStrategy::Omit
            },
            _ => SlotStrategy::Omit,
        }
    }

    /// The model's branch flags for the fields the kernel takes.
    pub open spec fn kernel_flags(
        has_value: bool,
        has_expr: bool,
        has_populated_from: bool,
        has_sources: bool,
    ) -> model::BranchFlags {
        model::BranchFlags {
            value: has_value,
            unit_conversion: false,
            pivot_operation: false,
            expr: has_expr,
            populated_from: has_populated_from,
            sources: has_sources,
            class_derivations: false,
        }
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

    proof fn lemma_model_cells_missing(cells: Seq<SourceCell>)
        ensures
            model_cells(cells).len() == cells.len(),
            forall|k: int| 0 <= k < cells.len() ==> (#[trigger] model_cells(cells)[k] is Missing
                <==> cells[k] == SourceCell::Missing),
            forall|k: int| 0 <= k < cells.len() ==> (model_cells(cells)[k] is Ambiguous
                <==> #[trigger] cells[k] == SourceCell::Ambiguous),
    {
    }

    /// What the model-level `ensures` of [`resolve_single_source_index`] means in
    /// the kernel's own terms (the properties `verification/README.md` lists): it
    /// follows from the model, so nothing is lost by stating the spec there.
    pub proof fn lemma_resolution_properties(
        cells: Seq<SourceCell>,
        res: Result<Option<usize>, SourceResolveError>,
    )
        requires
            as_model_resolution(res) == model::resolve_source_cells(
                model_cells(cells),
                model::engine_ambiguous_source_policy(),
            ),
        ensures
            res == Ok::<Option<usize>, SourceResolveError>(None) <==> forall|k: int|
                0 <= k < cells.len() ==> cells[k] == SourceCell::Missing,
            forall|i: usize| res == Ok::<Option<usize>, SourceResolveError>(Some(i)) ==> {
                &&& i < cells.len()
                &&& cells[i as int] == SourceCell::Present
                &&& forall|k: int| 0 <= k < cells.len() && k != i ==> cells[k] == SourceCell::Missing
            },
            forall|i: usize| res == Err::<Option<usize>, SourceResolveError>(SourceResolveError::Ambiguous(i)) ==> {
                &&& i < cells.len()
                &&& cells[i as int] == SourceCell::Ambiguous
                &&& forall|k: int| 0 <= k < cells.len() && k != i ==> cells[k] == SourceCell::Missing
            },
            res == Err::<Option<usize>, SourceResolveError>(SourceResolveError::Multiple) <==> exists|i: int, j: int|
                0 <= i < j < cells.len() && cells[i] != SourceCell::Missing && cells[j] != SourceCell::Missing,
    {
        let mc = model_cells(cells);
        lemma_model_cells_missing(cells);
        model::theorem_pick_multiple_iff_two_present(mc);
        if exists|i: int, j: int|
            0 <= i < j < cells.len() && cells[i] != SourceCell::Missing && cells[j] != SourceCell::Missing {
            let (i, j) = choose|i: int, j: int|
                0 <= i < j < cells.len() && cells[i] != SourceCell::Missing && cells[j] != SourceCell::Missing;
            assert(model::present_at(mc, i) && model::present_at(mc, j));
        }
        if model::pick(mc) == model::Pick::Multiple {
            let (i, j) = choose|i: int, j: int| i != j && model::present_at(mc, i) && model::present_at(mc, j);
            if i < j {
                assert(cells[i] != SourceCell::Missing && cells[j] != SourceCell::Missing);
            } else {
                assert(cells[j] != SourceCell::Missing && cells[i] != SourceCell::Missing);
            }
        }
        if model::pick(mc) is One {
            let c = choose|c: int| model::only_present_at(mc, c);
            assert(model::only_present_at(mc, c));
        }
    }
}

/// Resolve a slice of deduplicated candidate source cells into at most one concrete source index.
///
/// The spec is [`crate::model::resolve_source_cells`] (upstream `_resolve_sources`)
/// under [`crate::model::engine_ambiguous_source_policy`]; in the kernel's terms
/// ([`lemma_resolution_properties`]):
/// - Two or more non-missing cells (including any `Ambiguous` cell) yield `Err(SourceResolveError::Multiple)`.
/// - One non-missing cell that is `Ambiguous` yields `Err(SourceResolveError::Ambiguous(idx))` (never leaks as `Ok`).
/// - One non-missing cell that is `Present` yields `Ok(Some(idx))`.
/// - Zero non-missing cells yields `Ok(None)`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        // The model's `_resolve_sources` under the engine's ambiguity policy.
        as_model_resolution(res) == model::resolve_source_cells(
            model_cells(cells@),
            model::engine_ambiguous_source_policy(),
        ),
        match res {
            Ok(Some(idx)) | Err(SourceResolveError::Ambiguous(idx)) => idx < cells.len(),
            _ => true,
        },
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
                        lemma_model_cells_missing(cells@);
                        model::lemma_pick_two_present(model_cells(cells@), prev as int, i as int);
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
                        lemma_model_cells_missing(cells@);
                        model::lemma_pick_two_present(model_cells(cells@), prev as int, i as int);
                    }
                    let _ = prev;
                    return Err(SourceResolveError::Multiple);
                }
                found = Some((i, true));
            }
        }
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_model_cells_missing(cells@);
        if let Some((idx, _)) = found {
            model::lemma_pick_one(model_cells(cells@), idx as int);
        }
    }
    match found {
        None => Ok(None),
        Some((idx, false)) => Ok(Some(idx)),
        Some((idx, true)) => Err(SourceResolveError::Ambiguous(idx)),
    }
}

/// Classify which derivation strategy applies to a slot: the branch
/// [`crate::model::spec_select_branch`] takes (upstream `_derive_slot`'s order,
/// `Value > Expr > PopulatedFrom > Sources > ImplicitCopy`), with the implicit
/// copy reported as `Omit` when `copy_included` is false, that is, when the row
/// holds no value under the slot's own name and the copy gives null.
///
/// `has_expr`, `has_populated_from` and `has_sources` mean "set and non-empty",
/// as upstream's `elif slot_derivation.expr:` truthiness tests do.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == strategy_of(
            model::spec_select_branch(kernel_flags(has_value, has_expr, has_populated_from, has_sources)),
            copy_included,
        ),
))]
pub fn classify_slot_strategy(
    has_value: bool,
    has_expr: bool,
    has_populated_from: bool,
    has_sources: bool,
    copy_included: bool,
) -> SlotStrategy {
    #[cfg(verus_keep_ghost)]
    proof! {
        let flags = kernel_flags(has_value, has_expr, has_populated_from, has_sources);
        let order = model::spec_branch_order();
        model::lemma_branch_order_distinct();
        if has_value {
            model::lemma_first_firing_is_least(flags, order, 0, 0);
        } else if has_expr {
            model::lemma_first_firing_is_least(flags, order, 0, 3);
        } else if has_populated_from {
            model::lemma_first_firing_is_least(flags, order, 0, 4);
        } else if has_sources {
            model::lemma_first_firing_is_least(flags, order, 0, 5);
        } else {
            model::lemma_first_firing_none(flags, order, 0);
        }
    }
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
