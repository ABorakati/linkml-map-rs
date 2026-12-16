//! Verified multi-table merged-row cell state machine for `linkml-map-core::engine::merged_row`.
//!
//! Models unqualified column resolution across merged join tables:
//! - A column starts [`ColumnOrigin::Absent`].
//! - Seeing the column in a single table transitions it to [`ColumnOrigin::Unique`].
//! - Seeing the column again from the same table is idempotent.
//! - Seeing the column from a distinct table when it is not the join key transitions
//!   it to [`ColumnOrigin::Ambiguous`], never silently overwriting with the later table.
//! - Once [`ColumnOrigin::Ambiguous`], further merges stay [`ColumnOrigin::Ambiguous`].

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Table index representing the parent side of a pairwise row merge.
pub const PARENT_TABLE: usize = 0;

/// Table index representing the incoming joined side of a pairwise row merge.
pub const JOINED_TABLE: usize = 1;

/// Resolution state of an unqualified column across merged join tables.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColumnOrigin {
    /// The column is not present in any table merged so far.
    Absent,
    /// The column belongs unambiguously to a single table (identified by `usize`).
    Unique(usize),
    /// The column collided across distinct tables (upstream `_AMBIGUOUS` sentinel).
    Ambiguous,
}

/// Outcome of looking up an unqualified column in a merged row.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColumnLookup {
    /// The column is absent from all merged tables.
    Missing,
    /// The column resolves uniquely to table `usize`.
    Resolved(usize),
    /// The column is ambiguous and must raise an error rather than returning a value.
    Ambiguous,
}

crate::verus_only! {
    /// Pure specification of a single column-origin merge transition.
    pub open spec fn merge_origin_spec(
        existing: ColumnOrigin,
        incoming_table: usize,
        is_join_key: bool,
    ) -> ColumnOrigin {
        match existing {
            ColumnOrigin::Absent => ColumnOrigin::Unique(incoming_table),
            ColumnOrigin::Unique(t) => {
                if t == incoming_table || is_join_key {
                    ColumnOrigin::Unique(t)
                } else {
                    ColumnOrigin::Ambiguous
                }
            }
            ColumnOrigin::Ambiguous => ColumnOrigin::Ambiguous,
        }
    }

    /// Pure specification of merging a column that may or may not be present in the incoming table.
    pub open spec fn merge_optional_spec(
        existing: ColumnOrigin,
        incoming_table: usize,
        present_in_incoming: bool,
        is_join_key: bool,
    ) -> ColumnOrigin {
        if present_in_incoming {
            merge_origin_spec(existing, incoming_table, is_join_key)
        } else {
            existing
        }
    }

    /// Pure specification of unqualified column lookup.
    pub open spec fn lookup_spec(origin: ColumnOrigin) -> ColumnLookup {
        match origin {
            ColumnOrigin::Absent => ColumnLookup::Missing,
            ColumnOrigin::Unique(t) => ColumnLookup::Resolved(t),
            ColumnOrigin::Ambiguous => ColumnLookup::Ambiguous,
        }
    }

    /// Whether every table in `tables[..n]` equals `t`.
    pub open spec fn all_same_table(tables: Seq<usize>, n: int, t: usize) -> bool {
        forall|k: int| 0 <= k < n ==> tables[k] == t
    }

    /// Whether `tables[..n]` contains two distinct table identifiers.
    pub open spec fn has_distinct_tables(tables: Seq<usize>, n: int) -> bool {
        exists|i: int, j: int|
            0 <= i < n && 0 <= j < n && #[trigger] tables[i] != #[trigger] tables[j]
    }

    /// Loop invariant for [`fold_table_origins`].
    pub open spec fn fold_inv(
        tables: Seq<usize>,
        i: usize,
        is_join_key: bool,
        origin: ColumnOrigin,
    ) -> bool {
        0 <= i <= tables.len()
            && if i == 0 {
                origin == ColumnOrigin::Absent
            } else if is_join_key {
                origin == ColumnOrigin::Unique(tables[0])
            } else if all_same_table(tables, i as int, tables[0]) {
                origin == ColumnOrigin::Unique(tables[0])
            } else {
                origin == ColumnOrigin::Ambiguous
            }
    }

    /// **Absorbing ambiguity:** once `Ambiguous`, merging any further table stays `Ambiguous`.
    pub proof fn lemma_ambiguity_is_absorbing(
        incoming_table: usize,
        present_in_incoming: bool,
        is_join_key: bool,
    )
        ensures
            merge_origin_spec(ColumnOrigin::Ambiguous, incoming_table, is_join_key)
                == ColumnOrigin::Ambiguous,
            merge_optional_spec(
                ColumnOrigin::Ambiguous,
                incoming_table,
                present_in_incoming,
                is_join_key,
            ) == ColumnOrigin::Ambiguous,
    {}

    /// **Distinct-table collision detection:** merging a different table into `Unique(existing)`
    /// for a non-join-key column ALWAYS transitions to `Ambiguous` and never silently overwrites.
    pub proof fn lemma_distinct_table_collision_is_ambiguous(
        existing: usize,
        incoming: usize,
    )
        requires
            incoming != existing,
        ensures
            merge_origin_spec(ColumnOrigin::Unique(existing), incoming, false)
                == ColumnOrigin::Ambiguous,
            merge_origin_spec(ColumnOrigin::Unique(existing), incoming, false)
                != ColumnOrigin::Unique(incoming),
    {}

    /// **Idempotence for same table:** merging the same table preserves `Unique(t)`.
    pub proof fn lemma_same_table_is_idempotent(t: usize, is_join_key: bool)
        ensures
            merge_origin_spec(ColumnOrigin::Unique(t), t, is_join_key)
                == ColumnOrigin::Unique(t),
    {}

    /// **Single-table soundness:** inserting a column from a single table yields `Unique(t)`,
    /// never `Ambiguous`.
    pub proof fn lemma_single_table_is_unique(t: usize, is_join_key: bool)
        ensures
            merge_origin_spec(ColumnOrigin::Absent, t, is_join_key) == ColumnOrigin::Unique(t),
            merge_origin_spec(ColumnOrigin::Absent, t, is_join_key) != ColumnOrigin::Ambiguous,
    {}

    /// **No ambiguity leakage:** looking up an `Ambiguous` column never resolves to any table.
    pub proof fn lemma_ambiguous_never_resolves(t: usize)
        ensures
            lookup_spec(ColumnOrigin::Ambiguous) == ColumnLookup::Ambiguous,
            lookup_spec(ColumnOrigin::Ambiguous) != ColumnLookup::Resolved(t),
    {}
}

/// Transition an unqualified column's [`ColumnOrigin`] when `incoming_table` also contains it.
///
/// Matches upstream `_merge_rows`:
/// - `Absent` -> `Unique(incoming_table)`
/// - `Unique(t)` -> `Unique(t)` if `t == incoming_table` or `is_join_key`, else `Ambiguous`
/// - `Ambiguous` -> `Ambiguous`
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == merge_origin_spec(existing, incoming_table, is_join_key),
        // Absorbing ambiguity
        existing == ColumnOrigin::Ambiguous ==> res == ColumnOrigin::Ambiguous,
        // Single-table soundness
        existing == ColumnOrigin::Absent ==> res == ColumnOrigin::Unique(incoming_table),
        // Idempotence for same table
        existing == ColumnOrigin::Unique(incoming_table) ==> res == ColumnOrigin::Unique(incoming_table),
        // Distinct-table collision detection
        match existing {
            ColumnOrigin::Unique(t) =>
                (t != incoming_table && !is_join_key) ==> res == ColumnOrigin::Ambiguous,
            _ => true,
        },
))]
pub fn merge_column_origin(
    existing: ColumnOrigin,
    incoming_table: usize,
    is_join_key: bool,
) -> ColumnOrigin {
    match existing {
        ColumnOrigin::Absent => ColumnOrigin::Unique(incoming_table),
        ColumnOrigin::Unique(t) => {
            if t == incoming_table || is_join_key {
                ColumnOrigin::Unique(t)
            } else {
                ColumnOrigin::Ambiguous
            }
        }
        ColumnOrigin::Ambiguous => ColumnOrigin::Ambiguous,
    }
}

/// Transition an unqualified column's [`ColumnOrigin`] for an incoming table that may or may not
/// contain the column.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == merge_optional_spec(existing, incoming_table, present_in_incoming, is_join_key),
        existing == ColumnOrigin::Ambiguous ==> res == ColumnOrigin::Ambiguous,
        !present_in_incoming ==> res == existing,
))]
pub fn merge_optional_column(
    existing: ColumnOrigin,
    incoming_table: usize,
    present_in_incoming: bool,
    is_join_key: bool,
) -> ColumnOrigin {
    if present_in_incoming {
        merge_column_origin(existing, incoming_table, is_join_key)
    } else {
        existing
    }
}

/// Resolve an unqualified column origin into a [`ColumnLookup`] outcome.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == lookup_spec(origin),
        origin == ColumnOrigin::Ambiguous ==> res == ColumnLookup::Ambiguous,
        origin == ColumnOrigin::Absent ==> res == ColumnLookup::Missing,
))]
pub fn lookup_unqualified(origin: ColumnOrigin) -> ColumnLookup {
    match origin {
        ColumnOrigin::Absent => ColumnLookup::Missing,
        ColumnOrigin::Unique(t) => ColumnLookup::Resolved(t),
        ColumnOrigin::Ambiguous => ColumnLookup::Ambiguous,
    }
}

/// Fold [`merge_column_origin`] across a sequence of tables that contain a column.
///
/// Proves end-to-end multi-table invariants:
/// - Empty sequence -> `Absent`.
/// - Single table -> `Unique(tables[0])`, never `Ambiguous`.
/// - Repeated occurrences of the same table -> `Unique(tables[0])` (idempotent).
/// - Join key with at least one table -> `Unique(tables[0])` (parent side wins).
/// - Non-join-key with any two distinct tables -> `Ambiguous` (collision detected, never overwritten).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        tables.len() == 0 ==> res == ColumnOrigin::Absent,
        tables.len() == 1 ==> res == ColumnOrigin::Unique(tables@[0]),
        tables.len() > 0 && is_join_key ==> res == ColumnOrigin::Unique(tables@[0]),
        tables.len() > 0 && all_same_table(tables@, tables.len() as int, tables@[0])
            ==> res == ColumnOrigin::Unique(tables@[0]),
        !is_join_key && has_distinct_tables(tables@, tables.len() as int)
            ==> res == ColumnOrigin::Ambiguous,
        res == ColumnOrigin::Ambiguous
            <==> (!is_join_key && has_distinct_tables(tables@, tables.len() as int)),
))]
pub fn fold_table_origins(tables: &[usize], is_join_key: bool) -> ColumnOrigin {
    let mut origin = ColumnOrigin::Absent;
    let mut i: usize = 0;

    while i < tables.len() {
        #[cfg(verus_keep_ghost)]
        invariant([fold_inv(tables.view(), i, is_join_key, origin)]);
        #[cfg(verus_keep_ghost)]
        decreases(tables.len() - i);

        origin = merge_column_origin(origin, tables[i], is_join_key);
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        if !is_join_key && tables.len() > 0 {
            if all_same_table(tables@, tables.len() as int, tables@[0]) {
                assert(!has_distinct_tables(tables@, tables.len() as int));
            } else {
                assert(exists|k: int| 0 <= k < tables.len() && #[trigger] tables@[k] != tables@[0]);
                let k = choose|k: int| 0 <= k < tables.len() && #[trigger] tables@[k] != tables@[0];
                assert(tables@[0] != tables@[k]);
                assert(has_distinct_tables(tables@, tables.len() as int));
            }
        }
    }

    origin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_table_is_unique() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Absent, 0, false),
            ColumnOrigin::Unique(0)
        );
        assert_eq!(
            merge_column_origin(ColumnOrigin::Absent, 3, true),
            ColumnOrigin::Unique(3)
        );
        assert_eq!(fold_table_origins(&[7], false), ColumnOrigin::Unique(7));
    }

    #[test]
    fn same_table_is_idempotent() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(2), 2, false),
            ColumnOrigin::Unique(2)
        );
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(2), 2, true),
            ColumnOrigin::Unique(2)
        );
        assert_eq!(
            fold_table_origins(&[4, 4, 4], false),
            ColumnOrigin::Unique(4)
        );
    }

    #[test]
    fn distinct_table_collision_is_ambiguous() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(PARENT_TABLE), JOINED_TABLE, false),
            ColumnOrigin::Ambiguous
        );
        assert_eq!(
            fold_table_origins(&[0, 1], false),
            ColumnOrigin::Ambiguous
        );
        assert_eq!(
            fold_table_origins(&[0, 0, 2], false),
            ColumnOrigin::Ambiguous
        );
    }

    #[test]
    fn join_key_keeps_parent_table() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Unique(PARENT_TABLE), JOINED_TABLE, true),
            ColumnOrigin::Unique(PARENT_TABLE)
        );
        assert_eq!(
            fold_table_origins(&[0, 1, 2], true),
            ColumnOrigin::Unique(0)
        );
    }

    #[test]
    fn ambiguity_is_absorbing() {
        assert_eq!(
            merge_column_origin(ColumnOrigin::Ambiguous, 0, false),
            ColumnOrigin::Ambiguous
        );
        assert_eq!(
            merge_column_origin(ColumnOrigin::Ambiguous, 1, true),
            ColumnOrigin::Ambiguous
        );
        assert_eq!(
            merge_optional_column(ColumnOrigin::Ambiguous, 1, false, true),
            ColumnOrigin::Ambiguous
        );
        assert_eq!(
            fold_table_origins(&[0, 1, 0], false),
            ColumnOrigin::Ambiguous
        );
    }

    #[test]
    fn lookup_unqualified_outcomes() {
        assert_eq!(lookup_unqualified(ColumnOrigin::Absent), ColumnLookup::Missing);
        assert_eq!(
            lookup_unqualified(ColumnOrigin::Unique(1)),
            ColumnLookup::Resolved(1)
        );
        assert_eq!(
            lookup_unqualified(ColumnOrigin::Ambiguous),
            ColumnLookup::Ambiguous
        );
    }
}
