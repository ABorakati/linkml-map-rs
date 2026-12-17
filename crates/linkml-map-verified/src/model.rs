//! Shared LinkML-Map semantic model: what upstream
//! `ObjectTransformer._derive_slot` does for one slot derivation of one class
//! derivation: the branch it takes, the value that branch gives, and the
//! post-processing that follows.
//!
//! This module is the one place these rules are written down. The Tier 1
//! kernel specs ([`crate::slot_precedence`]) state their `ensures` in terms of
//! it, and the Tier 2 file `verification/verus/slot_precedence.rs` includes this
//! file and states its precedence and `sources` theorems over it, so a kernel
//! spec and a spec theorem cannot silently disagree.
//!
//! Every rule cites the upstream line it comes from (`UPSTREAM:`), at the pinned
//! `v0.6.0` reference copy in `reference/upstream-python/`.
//!
//! # What is modelled
//!
//! * Branch selection: the `if / elif` chain of `_derive_slot`, written as "the
//!   first branch in upstream's order whose field is truthy" ([`spec_select_branch`]).
//! * The value of every branch ([`derive_branch`]):
//!   - `value`; `expr` (evaluation is an uninterpreted function);
//!   - `populated_from`: plain names, and dotted `table.field` paths in
//!     upstream's order (a join of the class derivation and its lookup, a table
//!     of a merged row, `SourceClass.field`, an inlined path, a foreign key, else
//!     the `ValueError`), then `missing_values`, `value_mappings` before
//!     `expression_mappings` (hit, miss, and a hit whose expression is `None`),
//!     then `offset`;
//!   - `sources`; the implicit same-name copy;
//!   - `unit_conversion`: the decision structure (which unit and unit system
//!     are chosen, when the conversion is skipped or fails, how null is
//!     handled); the numbers themselves are not modelled ([`convert_units`] is
//!     uninterpreted);
//!   - slot-level `pivot_operation`: `perform_melt`, with which slots are melted,
//!     which cells give a record and which id slots are copied;
//!   - nested `class_derivations`: which recursive `map_object` calls are made, in
//!     which order and with which row, source type and target type, which
//!     results are kept, and how the target slot's cardinality shapes the result.
//! * The post-processing after the branch ([`post_process`]): which of upstream's
//!   two pipelines runs (keyed on the source slot and on the `value` / `expr`
//!   fields, not on the branch), the order of its steps, the cardinality
//!   decisions (`cast_collection_as`, `stringification` by delimiter, JSON or
//!   YAML), the cast `map_object` applies to a type-ranged value (`str`, `int`,
//!   `float`, CURIE expansion and compression), which range the datatype and enum
//!   steps use, and the collection reshaping.
//! * The one deliberate divergence of `linkml-map-rs` from upstream in the
//!   `sources` branch, as a named parameter ([`AmbiguousSourcePolicy`]).
//!
//! Each decision has an executable twin, proved to compute the spec function
//! the value model is built from: [`select_branch`] here, and the rest in
//! [`crate::model_twins`] (kept apart so that checking them does not re-check
//! this module's theorems). The tests of `linkml-map-core`
//! (`tests/slot_precedence_link.rs`, `tests/slot_model_link.rs`) run the engine
//! against these twins.
//!
//! # What stays abstract
//!
//! Library calls are uninterpreted functions, named where they are declared:
//! expression evaluation, Python's arithmetic (`offset`), `str` / `int` /
//! `float`, CURIE expansion and compression, `str.split` / `str.join`, JSON and
//! YAML loading and dumping, `_coerce_datatype`'s conversions, enum resolution,
//! `convert_units`, the recursive `map_object` of a class- or enum-ranged value
//! and of a nested class derivation, the DuckDB lookup of a join, the walks of
//! an inlined path and of a foreign key, and `class_induced_slots`. Python
//! truthiness of a value and the shape of a value (scalar, list of n, dict) are
//! facts of the [`Context`]. Out of scope: `hide` beyond its gate on the
//! post-processing, class-level `pivot_operation`, and the dependence of
//! `slot('name')` on the order of slot derivations beyond passing the earlier
//! results to the expression evaluator.
//!
//! The engine also has three extensions that upstream `v0.6.0` does not have, all
//! off unless it is built with `with_rust_extensions(true)` (`--rust-extensions`):
//! an `aggregation_operation` branch (between `pivot_operation` and `expr`), a
//! `_source_class` virtual slot and `expr:` binding, and `molecular_weight` /
//! `valence` unit bridging. Without them the engine ignores `aggregation_operation`
//! (upstream's `_derive_slot` never reads it), reads `_source_class` as an ordinary
//! slot name, and its spec loader refuses the two unit fields, so this model
//! describes the engine's default path, `aggregation_operation` or not. With them,
//! the model does not describe the engine wherever an extension applies: a set
//! `aggregation_operation` pre-empts every branch after `pivot_operation`,
//! `populated_from: _source_class` yields the source class name, and a bridged unit
//! conversion succeeds where upstream raises `DimensionalityError`. Those paths are
//! outside this model and its claims.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// A branch of upstream `ObjectTransformer._derive_slot`. The order in which
/// upstream tries them is [`spec_branch_order`], not the declaration order here.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Branch {
    /// `if slot_derivation.value is not None:`, the constant.
    Value,
    /// `elif slot_derivation.unit_conversion:`.
    UnitConversion,
    /// `elif slot_derivation.pivot_operation:`, a melt.
    PivotMelt,
    /// `elif slot_derivation.expr:`.
    Expr,
    /// `elif slot_derivation.populated_from:`.
    PopulatedFrom,
    /// `elif slot_derivation.sources:`.
    Sources,
    /// `elif slot_derivation.class_derivations:`.
    NestedClassDerivations,
    /// The final `else:`, a copy of the source slot with the target slot's name.
    ImplicitCopy,
}

/// Which fields of a slot derivation upstream treats as set, by its own tests:
/// `value is not None`, and Python truthiness for the rest (an empty string or
/// list is unset).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BranchFlags {
    pub value: bool,
    pub unit_conversion: bool,
    pub pivot_operation: bool,
    pub expr: bool,
    pub populated_from: bool,
    pub sources: bool,
    pub class_derivations: bool,
}

// ============================================================================
// Observations and steps of the executable twins
// ============================================================================
//
// Each twin takes what upstream's control flow tests (an observation of the
// slot derivation, the row and the schemas) and returns the path it takes (a
// step). The spec functions `spec_*` below say which path upstream takes; the
// value model realises each path.

/// What `slot_derivation.value_mappings.get(str(v))` finds.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VmObs {
    /// No table, or an empty one (falsy).
    Unset,
    Miss,
    /// A `KeyVal` whose `value` is not `None`.
    HitValue,
    /// A `KeyVal` whose `value` is `None`.
    HitNull,
}

/// What `slot_derivation.expression_mappings.get(str(v))` finds.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EmObs {
    /// No table, or an empty one (falsy).
    Unset,
    Miss,
    /// A `KeyVal` whose `value` is an expression.
    HitExpr,
    /// A `KeyVal` whose `value` is `None`.
    HitNone,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MappingObs {
    /// The value, after `_nullify_missing_values`, is `None`.
    pub value_null: bool,
    pub vm: VmObs,
    pub em: EmObs,
}

/// The path through the mapping gate of `_derive_slot` and `_apply_mappings`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MappingStep {
    /// The gate is closed: the value is kept.
    Keep,
    /// `return vm_hit.value`, not `None`.
    VmValue,
    /// `return vm_hit.value`, which is `None`.
    VmNull,
    /// `return self._eval_expr(em_hit.value, ...)`.
    EvalExpr,
    /// `self._eval_expr(None, ...)`, which raises (`None.strip`).
    EvalNone,
    /// `return None`: neither table has the key.
    Miss,
}

/// What a row holds under a name: `source_obj.get(name)`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CellObs {
    /// Absent, or `None`.
    Missing,
    Value,
    /// The merged-row sentinel `_AMBIGUOUS`.
    Ambiguous,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OffsetObs {
    pub offset_set: bool,
    /// The value after the mappings is `None`.
    pub value_null: bool,
    /// `source_obj.get(off.offset_field)`.
    pub field: CellObs,
    /// `off.offset_reverse` is truthy.
    pub reverse: bool,
}

/// The path through the offset gate of `_derive_slot` and `_apply_offset`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OffsetStep {
    /// No offset, or a `None` value: nothing happens.
    Skip,
    /// The offset field is `None`: the value is kept.
    NoField,
    /// `offset_value * _AMBIGUOUS` raises `TypeError`.
    AmbiguousTypeError,
    /// `value + offset_value * field`.
    Add,
    /// `value - offset_value * field`.
    Subtract,
}

/// What `_derive_slot` tests of a dotted `populated_from` `table.field`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DottedObs {
    /// `context.class_deriv.joins and table_name in context.class_deriv.joins`.
    pub in_joins: bool,
    /// `isinstance(context.source_obj, MergedRow) and table_name in context.source_obj.rows_by_table`.
    pub merged_has_table: bool,
    /// `table_name == context.source_type`.
    pub table_is_source_type: bool,
    /// `self._is_inline_path(populated_from, context)`.
    pub inline_path: bool,
    /// `resolve_fk_path(context.sv, context.source_type, populated_from)` is not `None`.
    pub fk_path: bool,
}

/// Where a dotted `populated_from` is read from.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DottedRoute {
    /// `_perform_join_resolution(table_name, field_path, context)`.
    Join,
    /// `context.source_obj.rows_by_table[table_name].get(field_path)`.
    MergedTable,
    /// `context.source_obj.get(field_path)`, refusing `_AMBIGUOUS`.
    SourceTypeField,
    /// `_resolve_inline_path`.
    InlinePath,
    /// `_perform_fk_resolution`.
    ForeignKey,
    /// `ValueError: Dot-notation ... requires a matching join spec or FK path`.
    NoJoinOrForeignKey,
}

/// Whether the row is a merged row holding the join's table.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PrejoinedObs {
    NotPrejoined,
    /// `rows_by_table[table_name]` is `None`.
    NoRow,
    Row,
}

/// What `self.lookup_index.lookup_row(table_name, lookup_key, key_val)` does.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LookupObs {
    /// DuckDB has no such table (`CatalogException`).
    CatalogError,
    NoRow,
    Row,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct JoinObs {
    pub prejoined: PrejoinedObs,
    /// `join_keys(spec)` finds both keys (it raises otherwise).
    pub keys_resolved: bool,
    /// `source_obj.get(source_key)`.
    pub key: CellObs,
    /// `self.lookup_index is not None`.
    pub index: bool,
    pub lookup: LookupObs,
}

/// The path through `_resolve_joined_row`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum JoinStep {
    /// The merged row's own row for the table.
    Prejoined,
    /// The merged row holds `None` for the table.
    PrejoinedNoRow,
    /// `join_keys` raises `ValueError`.
    KeysError,
    /// The row has no key value: no joined row.
    NoKey,
    /// `ValueError: Join configured for ... but lookup_index has not been initialized`.
    NotInitialised,
    CatalogError,
    NoMatch,
    Match,
}

/// What the post-processing of `_derive_slot` tests.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PostObs {
    /// The branch handed back a source class slot.
    pub source_slot: bool,
    pub value_null: bool,
    /// `slot_derivation.hide`.
    pub hide: bool,
    /// `slot_derivation.value is not None`.
    pub value_set: bool,
    /// `slot_derivation.expr` is truthy.
    pub expr_set: bool,
}

/// Which post-processing pipeline runs.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pipeline {
    NoPostProcessing,
    /// `_map_value_by_range`, `_coerce_cardinality`, `_coerce_datatype`,
    /// `_resolve_enum_value`, `_reshape_collection`.
    Full,
    /// `_coerce_cardinality`, `_coerce_datatype`, `_resolve_enum_value`.
    Light,
}

/// The `target_type` `_map_value_by_range` passes to `map_object` (the spec's
/// `range`), as the type branch of `map_object` reads it.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TargetKind {
    /// `None` or empty.
    Unset,
    String,
    Integer,
    /// `float` or `double`.
    Float,
    Uri,
    Curie,
    /// Any other name, `uriorcurie` included.
    Other,
}

/// What the type branch of `map_object` does with a type-ranged value.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CastStep {
    Keep,
    /// `str(source_obj)`.
    Str,
    /// `int(source_obj)`.
    Int,
    /// `float(source_obj)`.
    Float,
    /// `self.expand_curie(source_obj)`.
    ExpandCurie,
    /// `self.compress_uri(source_obj)`.
    CompressUri,
}

/// `slot_derivation.cast_collection_as`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CastAs {
    Unset,
    SingleValued,
    MultiValued,
    MultiValuedList,
    MultiValuedDict,
}

/// `slot_derivation.stringification`, as `_singlevalued_to_multivalued` and
/// `_multivalued_to_singlevalued` read it.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StringificationObs {
    Unset,
    /// A truthy `delimiter` (it wins over `syntax`).
    Delimiter,
    Json,
    Yaml,
    /// A syntax other than JSON or YAML (`TURTLE`).
    OtherSyntax,
    /// Neither a delimiter nor a syntax.
    NoDelimiterOrSyntax,
}

/// `self.target_schemaview.induced_slot(slot, class)`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TargetSlotObs {
    /// No target schema (`target_schemaview is None`).
    NoTargetSchema,
    /// `induced_slot` raises `ValueError`.
    Missing,
    Multivalued,
    SingleValued,
}

/// The shape of a value, as `isinstance` and `len` see it.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShapeObs {
    Null,
    Scalar,
    List0,
    List1,
    ListMany,
    Dict,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CardinalityObs {
    pub cast: CastAs,
    pub stringification: StringificationObs,
    /// `stringification.reversed`.
    pub reversed: bool,
    /// The target slot on the class derivation's target class.
    pub target: TargetSlotObs,
    pub value: ShapeObs,
}

/// The path through `_coerce_cardinality`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardinalityStep {
    Keep,
    /// A target-schema probe raises `ValueError`.
    TargetSlotError,
    /// `[v]`.
    Wrap,
    /// `v.split(delimiter)`, `[""]` becoming `[]`.
    Split,
    JsonLoads,
    YamlLoad,
    /// `ValueError: Unknown syntax`, single to multivalued.
    UnknownSyntaxSingle,
    /// `ValueError: Cannot convert single valued to multivalued ... no delimiter`.
    NoDelimiterSingle,
    /// `delimiter.join(vs)`.
    Join,
    JsonDumps,
    YamlDump,
    /// `ValueError: Unknown syntax`, multi to single-valued.
    UnknownSyntaxMulti,
    /// `ValueError: Cannot convert multivalued to single valued ... no delimiter`.
    NoDelimiterMulti,
    /// `ValueError: Cannot coerce multiple values`.
    MultipleValues,
    /// `[]` becomes `None`.
    Empty,
    /// `vs[0]`.
    First,
}

/// The range `_coerce_datatype` is given.
/// The answer of a target-schema probe (`_is_coerce_to_multivalued`,
/// `_is_coerce_to_singlevalued`): raises, yes or no.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    Raise,
    Yes,
    No,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DatatypeSource {
    /// `slot_derivation.range`.
    SpecRange,
    /// `coercible_datatype` of the target slot's range.
    TargetRange,
    /// `None`: the value passes through.
    NoDatatype,
    /// `induced_slot` raises.
    TargetSlotError,
}

/// The range `_target_enum_index` resolves an enum from.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EnumSource {
    /// No target schema: no index, whatever the spec's range.
    NoTargetSchema,
    SpecRange,
    TargetRange,
    TargetSlotError,
}

/// The path through `_reshape_collection`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ReshapeStep {
    Keep,
    /// List to compact dict on `dictionary_key`.
    ToCompactDict,
    /// Compact dict to list (`cast_collection_as: MultiValuedList`).
    ToList,
}

/// A nested class derivation's `populated_from`, against the parent's source.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NestedPfObs {
    Unset,
    SameAsParent,
    Other,
}

/// What `_resolve_joined_row` gives for a nested class derivation.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum JoinRowObs {
    Row,
    NoRow,
    /// It raises.
    Error,
}

/// What the recursive `map_object` call for a nested class derivation gives.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NestedResultObs {
    /// It raises.
    Error,
    /// A dict whose values (the minted id aside) are all `None`.
    Hollow,
    Object,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NestedItemObs {
    pub pf: NestedPfObs,
    /// The parent's `joins` has the nested `populated_from`.
    pub join_declared: bool,
    pub joined: JoinRowObs,
    /// `join_keys(join_spec)` succeeds.
    pub keys_resolved: bool,
    pub result: NestedResultObs,
}

/// The row a nested `map_object` call receives.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RowArg {
    /// `source_obj`, the parent's row as it is.
    Parent,
    /// `_merge_rows(source_obj, joined_row, join_key, parent_source, nested_source)`.
    Merged,
}

/// The `source_type` a nested `map_object` call receives.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SourceArg {
    /// `cls_derivation.populated_from`.
    OwnPopulatedFrom,
    /// `parent_source`: `parent_class_deriv.populated_from or parent_class_deriv.name`.
    ParentSource,
}

/// One recursive `map_object(effective_obj, source_type=..., target_type=cls_derivation.name,
/// class_derivation=cls_derivation)` call.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NestedCallObs {
    /// The index of the nested class derivation.
    pub index: usize,
    pub row: RowArg,
    pub source: SourceArg,
    /// Its result is appended to `derived_objs`.
    pub kept: bool,
}

/// How `_derive_nested_objects` ends.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NestedOutcome {
    /// `TransformationError: Nested class ... no implicit join could be synthesized`.
    NoJoinError(usize),
    /// `_resolve_joined_row` raised.
    JoinError(usize),
    /// `join_keys(join_spec)` raised after a pre-joined row.
    JoinKeysError(usize),
    /// The recursive `map_object` raised.
    CallError(usize),
    /// `self.target_schemaview` is `None`: `AttributeError`.
    NoTargetSchema,
    /// `induced_slot(slot_derivation.name, target_type)` raises.
    TargetSlotError,
    /// The kept objects, as a list.
    List,
    /// The first kept object.
    First,
    /// No object kept, single-valued: `None`.
    Null,
}

/// The executable twin's result for `_derive_nested_objects`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NestedPlan {
    pub calls: Vec<NestedCallObs>,
    pub outcome: NestedOutcome,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MeltObs {
    /// `pivot_op.source_slots` is truthy.
    pub source_slots: bool,
    /// `pivot_op.unmelt_to_class` is truthy.
    pub unmelt_to_class: bool,
    /// `target_sv` is not `None`.
    pub target_schema: bool,
}

/// Which slots `perform_melt` melts.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MeltSlots {
    SourceSlots,
    /// `target_sv.class_induced_slots(pivot_op.unmelt_to_class)`.
    TargetClassSlots,
    /// Every key of the row that is not an id slot, in row order.
    NonIdKeys,
}

/// A row's cell under a key, as `perform_melt` tests it (`in`, `is not None`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MeltCellObs {
    Absent,
    /// Present, holding `None`.
    Null,
    Value,
    /// Present, holding the merged-row sentinel `_AMBIGUOUS`.
    Ambiguous,
}

/// The unit field of the source slot, in the order upstream tries them.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SchemaUnitObs {
    /// `slot.unit` is unset.
    NoUnit,
    UcumCode,
    Iec61360Code,
    Symbol,
    Abbreviation,
    DescriptiveName,
    /// `slot.unit` is set but every field is unset: `NotImplementedError`.
    NoUnitField,
}

/// What `perform_unit_conversion` tests.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct UnitObs {
    /// `source_obj.get(slot_derivation.populated_from, None)`.
    pub value: CellObs,
    /// `sv.induced_slot(slot_derivation.populated_from, source_type)` succeeds.
    pub slot_found: bool,
    pub schema_unit: SchemaUnitObs,
    /// `uc.source_unit` is truthy.
    pub spec_unit: bool,
    /// The schema unit equals `uc.source_unit`.
    pub schema_eq_spec: bool,
    /// `uc.source_unit_slot` is truthy.
    pub structured: bool,
    /// The value is a dict.
    pub value_is_dict: bool,
    /// `curr_v.get(uc.source_unit_slot)` is truthy.
    pub value_unit: bool,
    /// That unit equals the schema or spec unit.
    pub value_unit_eq_expected: bool,
    /// `curr_v.get(uc.source_magnitude_slot)` is not `None`.
    pub magnitude: bool,
    /// `float(magnitude)` succeeds.
    pub numeric: bool,
    pub none_if_non_numeric: bool,
    /// `from_unit == (uc.target_unit or from_unit)`.
    pub from_eq_to: bool,
    /// `uc.target_magnitude_slot` is truthy.
    pub target_magnitude_slot: bool,
}

/// Where the unit converted from comes from.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnitSource {
    Schema,
    Spec,
    /// The structured value's unit slot.
    Value,
}

/// The `system` passed to `convert_units`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnitSys {
    Ucum,
    Iec61360,
    /// `None`: a plain pint registry.
    Plain,
}

/// The path through `perform_unit_conversion`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnitStep {
    /// No value: `None`, before any schema lookup.
    Null,
    NoSuchSlot,
    NoUnitField,
    /// `ValueError: Mismatch in source units`.
    SourceUnitMismatch,
    /// `ValueError: No source unit provided`.
    NoSourceUnit,
    /// `curr_v.get(...)` on a value that is not a dict: `AttributeError`.
    NotADict,
    /// `ValueError: Value unit ... does not match expected`.
    ValueUnitMismatch,
    /// `ValueError: Missing unit in structured value`.
    MissingUnit,
    /// `ValueError: Missing magnitude in structured value`.
    MissingMagnitude,
    /// `float(magnitude)` failed and `none_if_non_numeric` is set.
    NonNumericNull,
    /// `float(magnitude)` failed: it re-raises.
    NonNumericError,
    /// The magnitude is converted (or kept when the units are equal).
    Convert {
        from: UnitSource,
        system: UnitSys,
        identity: bool,
        structured: bool,
    },
}

crate::verus_only! {

// ============================================================================
// Branch selection
// ============================================================================

/// The order in which `_derive_slot` tests the fields of a slot derivation.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (reference/upstream-python/transformer/object_transformer.py, the `if` / `elif`
// chain from `if slot_derivation.value is not None:` to the final `else:`).
pub open spec fn spec_branch_order() -> Seq<Branch> {
    seq![
        Branch::Value,
        Branch::UnitConversion,
        Branch::PivotMelt,
        Branch::Expr,
        Branch::PopulatedFrom,
        Branch::Sources,
        Branch::NestedClassDerivations,
    ]
}

/// Whether branch `b`'s test succeeds. The final `else:` always does.
pub open spec fn fires(flags: BranchFlags, b: Branch) -> bool {
    match b {
        Branch::Value => flags.value,
        Branch::UnitConversion => flags.unit_conversion,
        Branch::PivotMelt => flags.pivot_operation,
        Branch::Expr => flags.expr,
        Branch::PopulatedFrom => flags.populated_from,
        Branch::Sources => flags.sources,
        Branch::NestedClassDerivations => flags.class_derivations,
        Branch::ImplicitCopy => true,
    }
}

/// The first branch of `order[i..]` that fires, else the `else:` arm.
pub open spec fn first_firing(flags: BranchFlags, order: Seq<Branch>, i: int) -> Branch
    decreases order.len() - i,
{
    if i < 0 || i >= order.len() {
        Branch::ImplicitCopy
    } else if fires(flags, order[i]) {
        order[i]
    } else {
        first_firing(flags, order, i + 1)
    }
}

/// The branch `_derive_slot` takes: the first in upstream's order whose field is
/// set. The choice depends only on the slot derivation, never on the row.
pub open spec fn spec_select_branch(flags: BranchFlags) -> Branch {
    first_firing(flags, spec_branch_order(), 0)
}

/// `first_firing` from `i` returns `order[k]` when `k` is the first index at or
/// after `i` whose branch fires.
pub proof fn lemma_first_firing_is_least(flags: BranchFlags, order: Seq<Branch>, i: int, k: int)
    requires
        0 <= i <= k < order.len(),
        fires(flags, order[k]),
        forall|j: int| i <= j < k ==> !fires(flags, #[trigger] order[j]),
    ensures
        first_firing(flags, order, i) == order[k],
    decreases k - i,
{
    if i < k {
        lemma_first_firing_is_least(flags, order, i + 1, k);
    }
}

/// `first_firing` from `i` is the `else:` arm when nothing at or after `i` fires.
pub proof fn lemma_first_firing_none(flags: BranchFlags, order: Seq<Branch>, i: int)
    requires
        0 <= i <= order.len(),
        forall|j: int| i <= j < order.len() ==> !fires(flags, #[trigger] order[j]),
    ensures
        first_firing(flags, order, i) == Branch::ImplicitCopy,
    decreases order.len() - i,
{
    if i < order.len() {
        lemma_first_firing_none(flags, order, i + 1);
    }
}

/// Theorem (first match): the branch taken is the earliest one in upstream's
/// order whose field is set; the `else:` arm exactly when none is.
pub proof fn theorem_branch_is_first_set_field(flags: BranchFlags)
    ensures
        forall|k: int|
            0 <= k < spec_branch_order().len() ==> (spec_select_branch(flags)
                == #[trigger] spec_branch_order()[k] <==> fires(flags, spec_branch_order()[k])
                && forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] spec_branch_order()[j])),
        spec_select_branch(flags) == Branch::ImplicitCopy <==> forall|j: int|
            0 <= j < spec_branch_order().len() ==> !fires(flags, #[trigger] spec_branch_order()[j]),
{
    let order = spec_branch_order();
    lemma_branch_order_distinct();
    let picked = spec_select_branch(flags);
    if exists|k: int| 0 <= k < order.len() && fires(flags, #[trigger] order[k]) {
        let k0 = choose|k: int| 0 <= k < order.len() && fires(flags, #[trigger] order[k]);
        lemma_least_firing_exists(flags, order, k0);
        let m = choose|m: int|
            0 <= m <= k0 && fires(flags, #[trigger] order[m]) && forall|j: int|
                0 <= j < m ==> !fires(flags, #[trigger] order[j]);
        lemma_first_firing_is_least(flags, order, 0, m);
        assert(picked == order[m]);
        assert forall|k: int| 0 <= k < order.len() implies (picked == #[trigger] order[k] <==> fires(
            flags,
            order[k],
        ) && forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] order[j])) by {
            if picked == order[k] {
                assert(k == m);
            }
            if fires(flags, order[k]) && forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] order[j]) {
                assert(!(m < k));
                assert(!(k < m));
            }
        }
    } else {
        lemma_first_firing_none(flags, order, 0);
    }
}

proof fn lemma_least_firing_exists(flags: BranchFlags, order: Seq<Branch>, k: int)
    requires
        0 <= k < order.len(),
        fires(flags, order[k]),
    ensures
        exists|m: int|
            0 <= m <= k && fires(flags, #[trigger] order[m]) && forall|j: int|
                0 <= j < m ==> !fires(flags, #[trigger] order[j]),
    decreases k,
{
    if exists|j: int| 0 <= j < k && fires(flags, #[trigger] order[j]) {
        let j = choose|j: int| 0 <= j < k && fires(flags, #[trigger] order[j]);
        lemma_least_firing_exists(flags, order, j);
    } else {
        assert(forall|j: int| 0 <= j < k ==> !fires(flags, #[trigger] order[j]));
    }
}

/// Each branch appears once in upstream's order, and the `else:` arm not at all.
pub proof fn lemma_branch_order_distinct()
    ensures
        forall|i: int, j: int|
            0 <= i < spec_branch_order().len() && 0 <= j < spec_branch_order().len() && i != j
                ==> #[trigger] spec_branch_order()[i] != #[trigger] spec_branch_order()[j],
        forall|i: int|
            0 <= i < spec_branch_order().len() ==> #[trigger] spec_branch_order()[i]
                != Branch::ImplicitCopy,
        spec_branch_order().len() == 7,
{
    let o = spec_branch_order();
    assert(o[0] == Branch::Value);
    assert(o[1] == Branch::UnitConversion);
    assert(o[2] == Branch::PivotMelt);
    assert(o[3] == Branch::Expr);
    assert(o[4] == Branch::PopulatedFrom);
    assert(o[5] == Branch::Sources);
    assert(o[6] == Branch::NestedClassDerivations);
}


// ============================================================================
// Values: the data the model reads
// ============================================================================

/// A slot, class, table or column name.
pub type Name = Seq<char>;

/// What `source_obj.get(name)` gives for a row.
pub enum Cell<V> {
    /// The key is absent or holds `None`.
    Missing,
    /// A value other than `None`.
    Value(V),
    /// The merged-row sentinel `_AMBIGUOUS`: a column both a parent and a joined
    /// table have.
    // UPSTREAM: transformer/object_transformer.py::_AmbiguousType and
    // ObjectTransformer._merge_rows (reference/upstream-python/transformer/object_transformer.py)
    Ambiguous,
}

/// The source class slot a branch hands to the post-processing:
/// `induced_slot(name, owner)`.
pub struct SlotRef {
    pub owner: Name,
    pub name: Name,
}

/// One row of a table: `row.get(field)` (`None` for absent or `None`). The
/// original rows a merged row keeps hold no sentinel.
pub type TableRow<V> = spec_fn(Name) -> Option<V>;

/// `source_obj.rows_by_table.get(table)`.
#[verifier::reject_recursive_types(V)]
pub enum TableEntry<V> {
    /// The row is not a `MergedRow`, or it holds no such table.
    Absent,
    /// The table is there with no row (`None`).
    NoRow,
    Row(TableRow<V>),
}

/// What `lookup_index.lookup_row(table, key_col, str(key_val))` does (a DuckDB
/// query, left abstract).
#[verifier::reject_recursive_types(V)]
pub enum LookupResult<V> {
    CatalogError,
    NoRow,
    Row(TableRow<V>),
}

/// `self.lookup_index`.
#[verifier::reject_recursive_types(V)]
pub enum LookupIndex<V> {
    NotInitialised,
    /// `lookup_row(table, key_col, key_str)`.
    Index(spec_fn(Name, Name, Seq<char>) -> LookupResult<V>),
}

/// A join of the class derivation (`AliasedClass`).
// UPSTREAM: datamodel/transformer_model.py::AliasedClass
pub struct JoinSpec {
    pub source_key: Option<Name>,
    pub lookup_key: Option<Name>,
    pub join_on: Option<Name>,
    pub class_named: Option<Name>,
}

/// What `_resolve_inline_path` gives (its walk is left abstract).
pub enum Read<V> {
    /// It raised.
    Raise(DeriveError),
    /// The value (`None` included) and the source class slot, if any.
    Got(Option<V>, Option<SlotRef>),
}

/// What `self.target_schemaview.induced_slot(slot, class)` gives.
pub enum TargetSlot {
    NoTargetSchema,
    /// `induced_slot` raises `ValueError`.
    Missing,
    Found { multivalued: bool, range: Option<Seq<char>> },
}

/// What kind of slot a source class slot is, as `_map_value_by_range` reads it.
pub enum SlotKind {
    /// A single-valued slot whose range is a type: `map_object` takes its type
    /// branch.
    SingleValuedType,
    /// Anything else (class, enum, `any_of` enums, no range, multivalued): the
    /// recursion is left abstract.
    Other,
}

/// Everything a slot's derivation may read besides the slot derivation itself.
#[verifier::reject_recursive_types(V)]
pub struct Context<V> {
    /// `context.source_obj.get(name)`.
    pub row: spec_fn(Name) -> Cell<V>,
    /// The keys of `context.source_obj`, in order.
    pub keys: Seq<Name>,
    /// Whether `context.sv.induced_slot(name, context.source_type)` succeeds, that
    /// is, the source class has the slot (otherwise upstream raises `ValueError`).
    pub declares: spec_fn(Name) -> bool,
    /// Python's `str(v)`, the key of `missing_values` and `value_mappings`.
    pub py_str: spec_fn(V) -> Seq<char>,
    /// The target slots derived so far (`tgt_attrs`), read by `slot('name')`.
    pub derived_so_far: spec_fn(Name) -> Option<V>,
    /// `context.source_type`.
    pub source_type: Name,
    /// `context.class_deriv.name`.
    pub class_name: Name,
    /// `context.class_deriv.populated_from`.
    pub class_populated_from: Option<Name>,
    /// The `target_type` argument of the enclosing `map_object` call.
    pub target_type: Option<Name>,
    /// `context.class_deriv.joins.get(name)` (`None` when there are no joins).
    pub joins: spec_fn(Name) -> Option<JoinSpec>,
    /// `context.source_obj.rows_by_table`.
    pub merged: spec_fn(Name) -> TableEntry<V>,
    /// `self.lookup_index`.
    pub lookup: LookupIndex<V>,
    /// `name in context.sv.all_classes()`.
    pub is_class: spec_fn(Name) -> bool,
    /// `context.sv.induced_slot(slot, class)` succeeds.
    pub induced: spec_fn(Name, Name) -> bool,
    /// `slot in context.sv.class_slots(class)`.
    pub class_has_slot: spec_fn(Name, Name) -> bool,
    /// `self._is_inline_path(populated_from, context)`.
    pub inline_path: spec_fn(Name) -> bool,
    /// `self._resolve_inline_path(populated_from, ...)`.
    pub inline_walk: spec_fn(Name) -> Read<V>,
    /// `resolve_fk_path(...)` resolves, and its `final_slot`.
    pub fk_path: spec_fn(Name) -> Option<Option<SlotRef>>,
    /// The value `_perform_fk_resolution` reads through the foreign key.
    pub fk_value: spec_fn(Name) -> Option<V>,
    /// The kind of a source class slot.
    pub slot_kind: spec_fn(SlotRef) -> SlotKind,
    /// `self.target_schemaview is not None`.
    pub has_target_schema: bool,
    /// `self.target_schemaview.induced_slot(slot, class)` (`class` `None`: the
    /// class-less lookup).
    pub target_slot: spec_fn(Option<Name>, Name) -> TargetSlot,
    /// `coercible_datatype(target_sv, range)`.
    pub coercible: spec_fn(Option<Seq<char>>) -> Option<Seq<char>>,
    /// `range in target_sv.all_enums()`: the enum whose index resolves values.
    pub target_enum: spec_fn(Option<Seq<char>>) -> Option<Seq<char>>,
    /// The shape of a value (`isinstance(v, list)`, `len(v)`, `isinstance(v, dict)`).
    pub shape: spec_fn(V) -> ShapeObs,
    /// `target_sv.class_induced_slots(class)`; `None` when it raises.
    pub class_induced_slots: spec_fn(Name) -> Option<Seq<Name>>,
    /// The recursive `map_object` of a nested class derivation.
    pub nested_map_object: spec_fn(NestedCall) -> NestedResult<V>,
    /// The facts `perform_unit_conversion` tests besides the value, for the
    /// slot derivation of this name.
    pub unit_facts: spec_fn(Name) -> UnitObs,
}

/// The parts of upstream `SlotDerivation` the model reads.
// UPSTREAM: datamodel/transformer_model.py::SlotDerivation
// (reference/upstream-python/datamodel/transformer_model.py)
pub struct SlotDerivation<V> {
    pub name: Name,
    pub value: Option<V>,
    pub unit_conversion: Option<UnitConversion>,
    pub pivot_operation: Option<PivotOperation>,
    pub expr: Option<Seq<char>>,
    pub populated_from: Option<Name>,
    pub sources: Seq<Name>,
    pub class_derivations: Seq<NestedClassDerivation>,
    /// `{str(mv) for mv in slot_derivation.missing_values}`.
    pub missing_values: Set<Seq<char>>,
    /// `value_mappings`: key to `KeyVal.value` (which may be `None`).
    pub value_mappings: Map<Seq<char>, Option<V>>,
    /// `expression_mappings`: key to `KeyVal.value`, an expression (or `None`).
    pub expression_mappings: Map<Seq<char>, Option<Seq<char>>>,
    pub offset: Option<OffsetSpec>,
    pub hide: bool,
    pub range: Option<Seq<char>>,
    pub cast_collection_as: CastAs,
    pub stringification: Option<Stringification>,
    pub dictionary_key: Option<Name>,
}

/// `UnitConversionConfiguration`.
// UPSTREAM: datamodel/transformer_model.py::UnitConversionConfiguration
pub struct UnitConversion {
    pub source_unit: Option<Seq<char>>,
    pub target_unit: Option<Seq<char>>,
    pub source_unit_slot: Option<Name>,
    pub source_magnitude_slot: Option<Name>,
    pub target_unit_slot: Option<Name>,
    pub target_magnitude_slot: Option<Name>,
}

/// `PivotOperation`, as `perform_melt` reads it.
// UPSTREAM: datamodel/transformer_model.py::PivotOperation
pub struct PivotOperation {
    pub variable_slot: Option<Name>,
    pub value_slot: Option<Name>,
    pub source_slots: Seq<Name>,
    pub unmelt_to_class: Option<Name>,
    pub id_slots: Seq<Name>,
}

/// A nested `ClassDerivation`, as `_derive_nested_objects` reads it.
pub struct NestedClassDerivation {
    pub name: Name,
    pub populated_from: Option<Name>,
}

/// `Offset`. `offset_value` is a float and only reaches Python's arithmetic,
/// which is left abstract.
// UPSTREAM: datamodel/transformer_model.py::Offset
pub struct OffsetSpec {
    pub field: Name,
    pub offset_value: int,
    /// `offset_reverse` is truthy.
    pub reverse: bool,
}

/// `SerializationSyntaxType`.
pub enum Syntax {
    Json,
    Yaml,
    Turtle,
}

/// `StringificationConfiguration`.
pub struct Stringification {
    pub delimiter: Option<Seq<char>>,
    pub syntax: Option<Syntax>,
    pub reversed: bool,
}

/// A slot derivation with only its name, as `SlotDerivation(name=...)`.
pub open spec fn bare<V>(name: Name) -> SlotDerivation<V> {
    SlotDerivation {
        name,
        value: None,
        unit_conversion: None,
        pivot_operation: None,
        expr: None,
        populated_from: None,
        sources: Seq::empty(),
        class_derivations: Seq::empty(),
        missing_values: Set::empty(),
        value_mappings: Map::empty(),
        expression_mappings: Map::empty(),
        offset: None,
        hide: false,
        range: None,
        cast_collection_as: CastAs::Unset,
        stringification: None,
        dictionary_key: None,
    }
}

/// Python truthiness of an optional string: set and non-empty.
pub open spec fn truthy_str(s: Option<Seq<char>>) -> bool {
    s is Some && s->Some_0.len() > 0
}

/// `a or b` on optional strings.
pub open spec fn or_else(a: Option<Seq<char>>, b: Seq<char>) -> Seq<char> {
    if truthy_str(a) {
        a->Some_0
    } else {
        b
    }
}

/// The fields `_derive_slot` tests, as it tests them. A configuration object
/// (`unit_conversion`, `pivot_operation`) is truthy when set.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`value is not None`, then `elif slot_derivation.<field>:` truthiness)
pub open spec fn flags_of<V>(sd: SlotDerivation<V>) -> BranchFlags {
    BranchFlags {
        value: sd.value is Some,
        unit_conversion: sd.unit_conversion is Some,
        pivot_operation: sd.pivot_operation is Some,
        expr: truthy_str(sd.expr),
        populated_from: truthy_str(sd.populated_from),
        sources: sd.sources.len() > 0,
        class_derivations: sd.class_derivations.len() > 0,
    }
}

/// The deliberate divergence of `linkml-map-rs` in this slice, as a parameter.
///
/// When exactly one name in `sources` has a non-`None` cell and that cell is
/// `_AMBIGUOUS`, upstream `_resolve_sources` returns the sentinel as the slot's
/// value (YAML writes `!!python/object/apply:..._AmbiguousType []`, JSON raises
/// `TypeError`, CSV / TSV write `<AMBIGUOUS>`). The engine raises the
/// ambiguous-column error that `populated_from` and the implicit copy raise.
/// See `tests/differential/corpus/fa1c0134ade9/expected_divergence.md`.
pub enum AmbiguousSourcePolicy {
    /// Upstream `v0.6.0`: the sentinel becomes the value.
    LeakSentinel,
    /// `linkml-map-rs`: `Column '<name>' is ambiguous ...`.
    RaiseAmbiguousColumn,
}

/// The policy of upstream `linkml-map` at the pinned tag.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_sources
// (no `_AMBIGUOUS` check; `vmap` keeps the sentinel because it `is not None`)
pub open spec fn upstream_ambiguous_source_policy() -> AmbiguousSourcePolicy {
    AmbiguousSourcePolicy::LeakSentinel
}

/// The policy of `linkml-map-core` (`engine/sources.rs`, PARITY note).
pub open spec fn engine_ambiguous_source_policy() -> AmbiguousSourcePolicy {
    AmbiguousSourcePolicy::RaiseAmbiguousColumn
}

/// Why a derivation fails.
pub enum DeriveError {
    /// `Column '<name>' is ambiguous ...` (`_raise_ambiguous_column`).
    AmbiguousColumn(Name),
    /// `No such slot <name> ...` from `induced_slot`.
    NoSuchSlot(Name),
    /// `Multiple sources for <slot>: {...}`.
    MultipleSources,
    /// The expression evaluator raised.
    Expr,
    /// `ValueError: Dot-notation '<populated_from>' in populated_from requires ...`.
    DotNotation(Name),
    /// `AttributeError`: `rows_by_table[table]` is `None`.
    NoneRow,
    /// `join_keys` raised.
    JoinKeys,
    /// `ValueError: Join configured for ... but lookup_index has not been initialized`.
    LookupNotInitialised,
    /// DuckDB has no such table.
    Catalog,
    /// `offset_value * _AMBIGUOUS` raised `TypeError`.
    OffsetAmbiguous,
    /// A target-schema `induced_slot` raised (`ValueError`), or there is no
    /// target schema where `_derive_nested_objects` needs one (`AttributeError`).
    TargetSlot,
    /// `_coerce_cardinality` raised (no delimiter, unknown syntax, several values).
    Cardinality(CardinalityStep),
    /// The nested class derivation at this index has no join to its table.
    NestedNoJoin(int),
    /// A nested class derivation's recursive `map_object` raised.
    Nested(int),
    /// `perform_unit_conversion` raised.
    Unit(UnitStep),
    /// `target_sv.class_induced_slots(pivot_op.unmelt_to_class)` raised.
    Melt,
    /// A library call (Python's arithmetic, a cast, a parser) raised.
    Library,
}

/// The value `_derive_slot` computes.
pub enum Derived<V> {
    Value(V),
    /// `None`: the slot is null.
    Null,
    /// Upstream's `_AMBIGUOUS` sentinel as the slot's value.
    AmbiguousSentinel,
    Error(DeriveError),
    /// Something this model does not state (the post-processing of the
    /// sentinel, under upstream's policy).
    NotModelled,
}

/// A step of a computation on a Python value (`None` included) that may raise.
pub enum Step<V> {
    Ok(Option<V>),
    Err(DeriveError),
}

pub open spec fn derived_of<V>(s: Step<V>) -> Derived<V> {
    match s {
        Step::Ok(Some(v)) => Derived::Value(v),
        Step::Ok(None) => Derived::Null,
        Step::Err(e) => Derived::Error(e),
    }
}

/// The branch's value and the source class slot it hands to the post-processing.
pub struct Resolved<V> {
    pub value: Derived<V>,
    pub source_slot: Option<SlotRef>,
}

pub open spec fn cell_value<V>(c: Cell<V>) -> Option<V> {
    match c {
        Cell::Value(v) => Some(v),
        _ => None,
    }
}

pub open spec fn cell_obs<V>(c: Cell<V>) -> CellObs {
    match c {
        Cell::Missing => CellObs::Missing,
        Cell::Value(_) => CellObs::Value,
        Cell::Ambiguous => CellObs::Ambiguous,
    }
}

// ---------------------------------------------------------------------------
// Library calls, left uninterpreted
// ---------------------------------------------------------------------------

/// What evaluating an expression gives. It has no sentinel: the evaluator's
/// bindings raise for an ambiguous column rather than return it.
// UPSTREAM: transformer/object_transformer.py::Bindings (the `_AMBIGUOUS` check on
// a name lookup) and ObjectTransformer._eval_expr
pub enum ExprOutcome<V> {
    Value(V),
    Null,
    Error,
}

/// Expression evaluation (`simpleeval`, with the `asteval` fallback), left
/// uninterpreted: the model says when an expression is evaluated and what
/// becomes of its result, not what it computes.
pub uninterp spec fn eval_expr<V>(expr: Seq<char>, ctx: Context<V>) -> ExprOutcome<V>;

/// Python's `off.offset_value * off_field_val`.
pub uninterp spec fn py_offset_delta<V>(offset_value: int, field: V) -> Step<V>;

/// Python's `value + delta`.
pub uninterp spec fn py_add<V>(value: V, delta: V) -> Step<V>;

/// Python's `value - delta`.
pub uninterp spec fn py_sub<V>(value: V, delta: V) -> Step<V>;

/// The type branch of `map_object`: `str(v)`, `int(v)`, `float(v)`,
/// `self.expand_curie(v)` (curies' `Converter.expand`), `self.compress_uri(v)`.
pub uninterp spec fn py_cast<V>(step: CastStep, v: V) -> Step<V>;

/// The rest of `_map_value_by_range`: `transform_enum` over `any_of` enums, the
/// recursive `map_object` of a class- or enum-ranged value, and the per-item map
/// of a multivalued slot.
pub uninterp spec fn map_value_by_range_rec<V>(v: V, slot: SlotRef, target_range: Option<Seq<char>>) -> Step<V>;

/// The conversions of `_coerce_cardinality` (`[v]`, `str.split`, `json.loads`,
/// `yaml.safe_load`, `str.join`, `dumps_json`, `dump_yaml`, `vs[0]`).
pub uninterp spec fn py_cardinality<V>(step: CardinalityStep, v: V, delimiter: Seq<char>) -> Step<V>;

/// `self._coerce_datatype(v, target_range)` for a range that is not `None`.
pub uninterp spec fn py_coerce_datatype<V>(v: Option<V>, datatype: Seq<char>) -> Step<V>;

/// `self._resolve_enum_value(v, enum_index(sv, enum))`.
pub uninterp spec fn py_resolve_enum<V>(v: Option<V>, enum_name: Seq<char>) -> Step<V>;

/// `_reshape_collection`'s two conversions.
pub uninterp spec fn py_reshape<V>(step: ReshapeStep, v: V, dictionary_key: Option<Name>, slot: SlotRef) -> Step<V>;

/// The list `derived_objs` of `_derive_nested_objects`.
pub uninterp spec fn py_list<V>(items: Seq<V>) -> V;

/// The records `perform_melt` returns: `base_record` and one record per melted
/// `(slot, value)`.
pub uninterp spec fn py_melt_records<V>(
    variable_slot: Name,
    value_slot: Name,
    base: Seq<(Name, Cell<V>)>,
    melted: Seq<(Name, Cell<V>)>,
) -> V;

/// `convert_units(magnitude, from_unit=..., to_unit=..., system=...)`, or the
/// magnitude itself when the units are equal, and the `{target_magnitude_slot:
/// ..., target_unit_slot: ...}` dict when asked for: the numbers (pint, UCUM)
/// are not modelled.
pub uninterp spec fn convert_units<V>(uc: UnitConversion, value: Cell<V>, step: UnitStep) -> Step<V>;

pub open spec fn from_expr<V>(o: ExprOutcome<V>) -> Derived<V> {
    match o {
        ExprOutcome::Value(v) => Derived::Value(v),
        ExprOutcome::Null => Derived::Null,
        ExprOutcome::Error => Derived::Error(DeriveError::Expr),
    }
}

pub open spec fn step_of_expr<V>(o: ExprOutcome<V>) -> Step<V> {
    match o {
        ExprOutcome::Value(v) => Step::Ok(Some(v)),
        ExprOutcome::Null => Step::Ok(None),
        ExprOutcome::Error => Step::Err(DeriveError::Expr),
    }
}

// ============================================================================
// `missing_values`, the mappings and `offset`
// ============================================================================

/// A declared missing-value code reads as `None`.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._nullify_missing_values
// (`str(value) in {str(mv) for mv in slot_derivation.missing_values}`)
pub open spec fn nullify_missing<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: V) -> Option<V> {
    if sd.missing_values.contains((ctx.py_str)(v)) {
        None
    } else {
        Some(v)
    }
}

pub open spec fn nullify_opt<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> Option<V> {
    match v {
        Some(x) => nullify_missing(sd, ctx, x),
        None => None,
    }
}

pub open spec fn has_value_mappings<V>(sd: SlotDerivation<V>) -> bool {
    exists|k: Seq<char>| sd.value_mappings.contains_key(k)
}

pub open spec fn has_expression_mappings<V>(sd: SlotDerivation<V>) -> bool {
    exists|k: Seq<char>| sd.expression_mappings.contains_key(k)
}

/// The path upstream takes through the mapping gate and `_apply_mappings`:
/// `value_mappings` first, then `expression_mappings`, else `None`. A falsy
/// (empty) table counts as unset; an unmapped value is dropped, not passed
/// through.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`if (slot_derivation.value_mappings or slot_derivation.expression_mappings) and v is not None:`)
// and ObjectTransformer._apply_mappings (`vm_hit = ...value_mappings.get(str_v) if
// slot_derivation.value_mappings else None`, `if vm_hit is not None: return vm_hit.value`,
// `if slot_derivation.expression_mappings: em_hit = ...get(str_v)`,
// `if em_hit is not None: return self._eval_expr(em_hit.value, ...)`, `return None`)
pub open spec fn spec_mapping_step(o: MappingObs) -> MappingStep {
    if o.value_null || (o.vm == VmObs::Unset && o.em == EmObs::Unset) {
        MappingStep::Keep
    } else if o.vm == VmObs::HitValue {
        MappingStep::VmValue
    } else if o.vm == VmObs::HitNull {
        MappingStep::VmNull
    } else if o.em == EmObs::HitExpr {
        MappingStep::EvalExpr
    } else if o.em == EmObs::HitNone {
        MappingStep::EvalNone
    } else {
        MappingStep::Miss
    }
}

pub open spec fn observe_mapping<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> MappingObs {
    let key = match v {
        Some(x) => (ctx.py_str)(x),
        None => Seq::empty(),
    };
    MappingObs {
        value_null: v is None,
        vm: if !has_value_mappings(sd) {
            VmObs::Unset
        } else if !sd.value_mappings.contains_key(key) {
            VmObs::Miss
        } else if sd.value_mappings[key] is Some {
            VmObs::HitValue
        } else {
            VmObs::HitNull
        },
        em: if !has_expression_mappings(sd) {
            EmObs::Unset
        } else if !sd.expression_mappings.contains_key(key) {
            EmObs::Miss
        } else if sd.expression_mappings[key] is Some {
            EmObs::HitExpr
        } else {
            EmObs::HitNone
        },
    }
}

/// The mappings applied to a value.
pub open spec fn apply_mappings<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> Step<V> {
    let key = match v {
        Some(x) => (ctx.py_str)(x),
        None => Seq::empty(),
    };
    match spec_mapping_step(observe_mapping(sd, ctx, v)) {
        MappingStep::Keep => Step::Ok(v),
        MappingStep::VmValue => Step::Ok(sd.value_mappings[key]),
        MappingStep::VmNull => Step::Ok(None),
        MappingStep::EvalExpr => step_of_expr(eval_expr(sd.expression_mappings[key]->Some_0, ctx)),
        // `_eval_expr(None)`: `None.strip()` raises `AttributeError`.
        MappingStep::EvalNone => Step::Err(DeriveError::Expr),
        MappingStep::Miss => Step::Ok(None),
    }
}

/// The path through the offset gate and `_apply_offset`.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`if slot_derivation.offset and v is not None: v = self._apply_offset(...)`) and
// ObjectTransformer._apply_offset (`off_field_val = source_obj.get(off.offset_field)`,
// `if off_field_val is None: return value`, `delta = off.offset_value * off_field_val`,
// `result = value - delta if off.offset_reverse else value + delta`)
pub open spec fn spec_offset_step(o: OffsetObs) -> OffsetStep {
    if !o.offset_set || o.value_null {
        OffsetStep::Skip
    } else {
        match o.field {
            CellObs::Missing => OffsetStep::NoField,
            CellObs::Ambiguous => OffsetStep::AmbiguousTypeError,
            CellObs::Value => if o.reverse {
                OffsetStep::Subtract
            } else {
                OffsetStep::Add
            },
        }
    }
}

pub open spec fn observe_offset<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> OffsetObs {
    OffsetObs {
        offset_set: sd.offset is Some,
        value_null: v is None,
        field: match sd.offset {
            Some(off) => cell_obs((ctx.row)(off.field)),
            None => CellObs::Missing,
        },
        reverse: sd.offset is Some && sd.offset->Some_0.reverse,
    }
}

/// The offset applied to the value after the mappings.
pub open spec fn apply_offset<V>(sd: SlotDerivation<V>, ctx: Context<V>, s: Step<V>) -> Step<V> {
    match s {
        Step::Err(e) => Step::Err(e),
        Step::Ok(v) => {
            let off = sd.offset->Some_0;
            match spec_offset_step(observe_offset(sd, ctx, v)) {
                OffsetStep::Skip => Step::Ok(v),
                OffsetStep::NoField => Step::Ok(v),
                OffsetStep::AmbiguousTypeError => Step::Err(DeriveError::OffsetAmbiguous),
                OffsetStep::Add => match py_offset_delta(off.offset_value, cell_value((ctx.row)(off.field))->Some_0) {
                    Step::Ok(Some(d)) => py_add(v->Some_0, d),
                    Step::Ok(None) => Step::Err(DeriveError::Library),
                    Step::Err(e) => Step::Err(e),
                },
                OffsetStep::Subtract => match py_offset_delta(off.offset_value, cell_value((ctx.row)(off.field))->Some_0) {
                    Step::Ok(Some(d)) => py_sub(v->Some_0, d),
                    Step::Ok(None) => Step::Err(DeriveError::Library),
                    Step::Err(e) => Step::Err(e),
                },
            }
        },
    }
}

// ============================================================================
// `populated_from`
// ============================================================================

/// Whether a name contains `.`, which sends `populated_from` to the dotted
/// resolution.
pub open spec fn is_dotted(n: Name) -> bool {
    n.contains('.')
}

/// The index of the first `.` at or after `i`, else `n.len()`.
pub open spec fn first_dot(n: Name, i: nat) -> nat
    decreases n.len() - i,
{
    if i >= n.len() {
        n.len()
    } else if n[i as int] == '.' {
        i
    } else {
        first_dot(n, i + 1)
    }
}

/// `populated_from.split(".", 1)[0]`.
pub open spec fn dot_table(n: Name) -> Name {
    n.subrange(0, first_dot(n, 0) as int)
}

/// `populated_from.split(".", 1)[1]`.
pub open spec fn dot_field(n: Name) -> Name {
    if first_dot(n, 0) < n.len() {
        n.subrange(first_dot(n, 0) as int + 1, n.len() as int)
    } else {
        Seq::empty()
    }
}

/// A plain `populated_from` read: the cell, the sentinel refused, then the
/// source class must have the slot.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_fk_or_literal
// (no `.`, so no inline path and no FK path: `v = context.source_obj.get(populated_from, None)`,
// `if v is _AMBIGUOUS: _raise_ambiguous_column`, then
// `context.sv.induced_slot(populated_from, context.source_type)`)
pub open spec fn read_literal<V>(pf: Name, ctx: Context<V>) -> Read<V> {
    match (ctx.row)(pf) {
        Cell::Ambiguous => Read::Raise(DeriveError::AmbiguousColumn(pf)),
        c => if (ctx.declares)(pf) {
            Read::Got(cell_value(c), Some(SlotRef { owner: ctx.source_type, name: pf }))
        } else {
            Read::Raise(DeriveError::NoSuchSlot(pf))
        },
    }
}

/// Where upstream reads a dotted `populated_from` from: the first test that
/// holds, in order.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot (the
// `if "." in populated_from:` arm: `if context.class_deriv.joins and table_name in ...joins`,
// `elif isinstance(context.source_obj, MergedRow) and table_name in ...rows_by_table`,
// `elif table_name == context.source_type`, `else: self._resolve_fk_or_literal(..., require_fk=True)`)
// and ObjectTransformer._resolve_fk_or_literal (`if "." in populated_from and
// self._is_inline_path(...)`, `fk_resolution = resolve_fk_path(...)`, `if require_fk: raise ValueError`)
pub open spec fn spec_dotted_route(o: DottedObs) -> DottedRoute {
    if o.in_joins {
        DottedRoute::Join
    } else if o.merged_has_table {
        DottedRoute::MergedTable
    } else if o.table_is_source_type {
        DottedRoute::SourceTypeField
    } else if o.inline_path {
        DottedRoute::InlinePath
    } else if o.fk_path {
        DottedRoute::ForeignKey
    } else {
        DottedRoute::NoJoinOrForeignKey
    }
}

pub open spec fn observe_dotted<V>(pf: Name, ctx: Context<V>) -> DottedObs {
    let t = dot_table(pf);
    DottedObs {
        in_joins: (ctx.joins)(t) is Some,
        merged_has_table: !((ctx.merged)(t) is Absent),
        table_is_source_type: t == ctx.source_type,
        inline_path: (ctx.inline_path)(pf),
        fk_path: (ctx.fk_path)(pf) is Some,
    }
}

/// `join_keys(spec)`: each side falls back to `join_on`; `None` when it raises.
// UPSTREAM: utils/join_utils.py::join_keys (`source_key = spec.source_key or spec.join_on`,
// `lookup_key = spec.lookup_key or spec.join_on`, `if not source_key or not lookup_key: raise`)
pub open spec fn join_keys(spec: JoinSpec) -> Option<(Name, Name)> {
    let source_key = if truthy_str(spec.source_key) {
        spec.source_key
    } else {
        spec.join_on
    };
    let lookup_key = if truthy_str(spec.lookup_key) {
        spec.lookup_key
    } else {
        spec.join_on
    };
    if truthy_str(source_key) && truthy_str(lookup_key) {
        Some((source_key->Some_0, lookup_key->Some_0))
    } else {
        None
    }
}

/// `str(_AMBIGUOUS)`, its `__repr__`.
pub open spec fn ambiguous_str() -> Seq<char> {
    seq!['<', 'A', 'M', 'B', 'I', 'G', 'U', 'O', 'U', 'S', '>']
}

/// The `str(key_val)` a join looks its row up by.
pub open spec fn key_str<V>(c: Cell<V>, ctx: Context<V>) -> Seq<char> {
    match c {
        Cell::Value(k) => (ctx.py_str)(k),
        _ => ambiguous_str(),
    }
}

/// What the lookup gives for the row's key, when it can be asked.
pub open spec fn join_lookup<V>(table: Name, ctx: Context<V>) -> LookupResult<V> {
    let spec = (ctx.joins)(table)->Some_0;
    let (source_key, lookup_key) = join_keys(spec)->Some_0;
    match ctx.lookup {
        LookupIndex::Index(f) => f(table, lookup_key, key_str((ctx.row)(source_key), ctx)),
        LookupIndex::NotInitialised => LookupResult::NoRow,
    }
}

/// The path through `_resolve_joined_row`.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_joined_row
// (`if isinstance(source_obj, MergedRow) and table_name in source_obj.rows_by_table: return
// source_obj.rows_by_table[table_name]`, `source_key, lookup_key = join_keys(spec)`,
// `key_val = source_obj.get(source_key)`, `if key_val is None: return None`,
// `if self.lookup_index is None: raise ValueError(...)`,
// `return self.lookup_index.lookup_row(table_name, lookup_key, key_val)`) and
// utils/lookup_index.py::LookupIndex.lookup_row (`[str(key_val)]`, `LIMIT 1`)
pub open spec fn spec_join_step(o: JoinObs) -> JoinStep {
    match o.prejoined {
        PrejoinedObs::Row => JoinStep::Prejoined,
        PrejoinedObs::NoRow => JoinStep::PrejoinedNoRow,
        PrejoinedObs::NotPrejoined => if !o.keys_resolved {
            JoinStep::KeysError
        } else if o.key == CellObs::Missing {
            JoinStep::NoKey
        } else if !o.index {
            JoinStep::NotInitialised
        } else {
            match o.lookup {
                LookupObs::CatalogError => JoinStep::CatalogError,
                LookupObs::NoRow => JoinStep::NoMatch,
                LookupObs::Row => JoinStep::Match,
            }
        },
    }
}

pub open spec fn observe_join<V>(table: Name, ctx: Context<V>) -> JoinObs {
    let spec = (ctx.joins)(table)->Some_0;
    let keys = join_keys(spec);
    JoinObs {
        prejoined: match (ctx.merged)(table) {
            TableEntry::Absent => PrejoinedObs::NotPrejoined,
            TableEntry::NoRow => PrejoinedObs::NoRow,
            TableEntry::Row(_) => PrejoinedObs::Row,
        },
        keys_resolved: keys is Some,
        key: match keys {
            Some((source_key, _)) => cell_obs((ctx.row)(source_key)),
            None => CellObs::Missing,
        },
        index: ctx.lookup is Index,
        lookup: match join_lookup(table, ctx) {
            LookupResult::CatalogError => LookupObs::CatalogError,
            LookupResult::NoRow => LookupObs::NoRow,
            LookupResult::Row(_) => LookupObs::Row,
        },
    }
}

/// What `_resolve_joined_row` gives: a row, no row, or an error.
#[verifier::reject_recursive_types(V)]
pub enum JoinedRow<V> {
    Raise(DeriveError),
    NoRow,
    Row(TableRow<V>),
}

pub open spec fn resolve_joined_row<V>(table: Name, ctx: Context<V>) -> JoinedRow<V> {
    match spec_join_step(observe_join(table, ctx)) {
        JoinStep::Prejoined => JoinedRow::Row((ctx.merged)(table)->Row_0),
        JoinStep::PrejoinedNoRow => JoinedRow::NoRow,
        JoinStep::KeysError => JoinedRow::Raise(DeriveError::JoinKeys),
        JoinStep::NoKey => JoinedRow::NoRow,
        JoinStep::NotInitialised => JoinedRow::Raise(DeriveError::LookupNotInitialised),
        JoinStep::CatalogError => JoinedRow::Raise(DeriveError::Catalog),
        JoinStep::NoMatch => JoinedRow::NoRow,
        JoinStep::Match => JoinedRow::Row(join_lookup(table, ctx)->Row_0),
    }
}

/// `_perform_join_resolution`: the joined row's field, and the joined class's
/// slot when the joined class is a source class that has the field.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._perform_join_resolution
// (`v = row.get(field_path) if row else None`,
// `joined_class = context.class_deriv.joins[table_name].class_named or table_name`,
// `if joined_class in context.sv.all_classes(): if field_path in context.sv.class_slots(joined_class):
// source_class_slot = context.sv.induced_slot(field_path, joined_class)`)
pub open spec fn perform_join_resolution<V>(table: Name, field: Name, ctx: Context<V>) -> Read<V> {
    let spec = (ctx.joins)(table)->Some_0;
    let joined_class = or_else(spec.class_named, table);
    let slot = if (ctx.is_class)(joined_class) && (ctx.class_has_slot)(joined_class, field) {
        Some(SlotRef { owner: joined_class, name: field })
    } else {
        None
    };
    match resolve_joined_row(table, ctx) {
        JoinedRow::Raise(e) => Read::Raise(e),
        JoinedRow::NoRow => Read::Got(None, slot),
        JoinedRow::Row(r) => Read::Got(r(field), slot),
    }
}

/// A dotted `populated_from` read, by [`spec_dotted_route`].
pub open spec fn read_dotted<V>(pf: Name, ctx: Context<V>) -> Read<V> {
    let t = dot_table(pf);
    let f = dot_field(pf);
    match spec_dotted_route(observe_dotted(pf, ctx)) {
        DottedRoute::Join => perform_join_resolution(t, f, ctx),
        // UPSTREAM: `v = context.source_obj.rows_by_table[table_name].get(field_path)`, then
        // `context.sv.induced_slot(field_path, table_name) if table_name in context.sv.all_classes() else None`
        DottedRoute::MergedTable => match (ctx.merged)(t) {
            TableEntry::Row(r) => if !(ctx.is_class)(t) {
                Read::Got(r(f), None)
            } else if (ctx.induced)(f, t) {
                Read::Got(r(f), Some(SlotRef { owner: t, name: f }))
            } else {
                Read::Raise(DeriveError::NoSuchSlot(f))
            },
            _ => Read::Raise(DeriveError::NoneRow),
        },
        // UPSTREAM: `v = context.source_obj.get(field_path)`, `if v is _AMBIGUOUS: _raise_ambiguous_column`,
        // `context.sv.induced_slot(field_path, context.source_type)`
        DottedRoute::SourceTypeField => read_literal(f, ctx),
        DottedRoute::InlinePath => (ctx.inline_walk)(pf),
        // UPSTREAM: `_perform_fk_resolution` returns `fk_resolution.final_slot`
        DottedRoute::ForeignKey => Read::Got((ctx.fk_value)(pf), (ctx.fk_path)(pf)->Some_0),
        DottedRoute::NoJoinOrForeignKey => Read::Raise(DeriveError::DotNotation(pf)),
    }
}

/// The `populated_from` branch: the read, then `missing_values`, the mappings
/// and the offset, in that order; the source class slot from the read.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot (the
// `elif slot_derivation.populated_from:` arm: the read, `_nullify_missing_values`,
// `_apply_mappings`, `_apply_offset`)
pub open spec fn derive_populated_from_full<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> Resolved<V> {
    let pf = sd.populated_from->Some_0;
    let read = if is_dotted(pf) {
        read_dotted(pf, ctx)
    } else {
        read_literal(pf, ctx)
    };
    match read {
        Read::Raise(e) => Resolved { value: Derived::Error(e), source_slot: None },
        Read::Got(v, slot) => {
            let v1 = nullify_opt(sd, ctx, v);
            Resolved { value: derived_of(apply_offset(sd, ctx, apply_mappings(sd, ctx, v1))), source_slot: slot }
        },
    }
}

pub open spec fn derive_populated_from<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> Derived<V> {
    derive_populated_from_full(sd, ctx).value
}

/// The implicit same-name copy: require the slot, read it, refuse the
/// sentinel, nullify missing-value codes. No mapping, no offset. When the row
/// has no value under the name the slot is null: upstream has no "omit" branch.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot (final `else:`:
// `induced_slot(slot_derivation.name, ...)` first, then `source_obj.get(...)`,
// `if v is _AMBIGUOUS`, `_nullify_missing_values`)
pub open spec fn derive_implicit_copy<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> Derived<V> {
    if !(ctx.declares)(sd.name) {
        Derived::Error(DeriveError::NoSuchSlot(sd.name))
    } else {
        match (ctx.row)(sd.name) {
            Cell::Ambiguous => Derived::Error(DeriveError::AmbiguousColumn(sd.name)),
            Cell::Missing => Derived::Null,
            Cell::Value(v) => match nullify_missing(sd, ctx, v) {
                Some(v) => Derived::Value(v),
                None => Derived::Null,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// `sources`
// ---------------------------------------------------------------------------

/// `sources` with repeats removed, keeping first occurrences: the key order of
/// the dict `{s: ... for s in slot_derivation.sources}`.
pub open spec fn dedup(s: Seq<Name>) -> Seq<Name>
    decreases s.len(),
{
    if s.len() == 0 {
        s
    } else {
        let d = dedup(s.drop_last());
        if d.contains(s.last()) {
            d
        } else {
            d.push(s.last())
        }
    }
}

pub open spec fn present_at<V>(cells: Seq<Cell<V>>, i: int) -> bool {
    0 <= i < cells.len() && !(cells[i] is Missing)
}

/// Cell `i` is the only one that is not `Missing`.
pub open spec fn only_present_at<V>(cells: Seq<Cell<V>>, i: int) -> bool {
    present_at(cells, i) && forall|j: int| 0 <= j < cells.len() && j != i ==> cells[j] is Missing
}

/// How many of the candidate cells hold something: none, exactly one, or more.
pub enum Pick {
    NoneFound,
    One(int),
    Multiple,
}

/// `len(vmap)` after `vmap = {k: v for k, v in vmap.items() if v is not None}`:
/// the sentinel is not `None`, so it counts.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_sources
pub open spec fn pick<V>(cells: Seq<Cell<V>>) -> Pick {
    if forall|i: int| 0 <= i < cells.len() ==> cells[i] is Missing {
        Pick::NoneFound
    } else if exists|i: int| only_present_at(cells, i) {
        Pick::One(choose|i: int| only_present_at(cells, i))
    } else {
        Pick::Multiple
    }
}

/// The outcome of `_resolve_sources` over the (deduplicated) candidate cells,
/// by index.
pub enum SourcesResolution {
    /// No candidate holds a value: the slot is null.
    Absent,
    /// The one candidate holding a value.
    Selected(int),
    /// The one candidate is `_AMBIGUOUS` and the policy raises.
    AmbiguousError(int),
    /// The one candidate is `_AMBIGUOUS` and the policy lets it through.
    SentinelLeak(int),
    /// Two or more candidates hold something (the sentinel included).
    Multiple,
}

pub open spec fn resolve_source_cells<V>(cells: Seq<Cell<V>>, policy: AmbiguousSourcePolicy) -> SourcesResolution {
    match pick(cells) {
        Pick::NoneFound => SourcesResolution::Absent,
        Pick::Multiple => SourcesResolution::Multiple,
        Pick::One(i) => if cells[i] is Ambiguous {
            match policy {
                AmbiguousSourcePolicy::LeakSentinel => SourcesResolution::SentinelLeak(i),
                AmbiguousSourcePolicy::RaiseAmbiguousColumn => SourcesResolution::AmbiguousError(i),
            }
        } else {
            SourcesResolution::Selected(i)
        },
    }
}

pub open spec fn source_cells<V>(names: Seq<Name>, ctx: Context<V>) -> Seq<Cell<V>> {
    names.map_values(|n: Name| (ctx.row)(n))
}

/// The `sources` branch: no `missing_values`, mapping or offset (only the
/// post-processing, not modelled, follows). With exactly one candidate,
/// upstream calls `induced_slot` on it before returning, whatever the policy.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_sources
pub open spec fn derive_sources<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy) -> Derived<V> {
    let names = dedup(sd.sources);
    let cells = source_cells(names, ctx);
    match resolve_source_cells(cells, policy) {
        SourcesResolution::Absent => Derived::Null,
        SourcesResolution::Multiple => Derived::Error(DeriveError::MultipleSources),
        SourcesResolution::Selected(i) => if !(ctx.declares)(names[i]) {
            Derived::Error(DeriveError::NoSuchSlot(names[i]))
        } else {
            match cells[i] {
                Cell::Value(v) => Derived::Value(v),
                _ => Derived::Null,
            }
        },
        SourcesResolution::AmbiguousError(i) => if !(ctx.declares)(names[i]) {
            Derived::Error(DeriveError::NoSuchSlot(names[i]))
        } else {
            Derived::Error(DeriveError::AmbiguousColumn(names[i]))
        },
        SourcesResolution::SentinelLeak(i) => if !(ctx.declares)(names[i]) {
            Derived::Error(DeriveError::NoSuchSlot(names[i]))
        } else {
            Derived::AmbiguousSentinel
        },
    }
}


/// The source class slot `_resolve_sources` hands on: `induced_slot` of the one
/// candidate with a value (the sentinel included), else none.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._resolve_sources
// (`source_class_slot = context.sv.induced_slot(source_class_slot_name, context.source_type)`)
pub open spec fn sources_source_slot<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy) -> Option<SlotRef> {
    let names = dedup(sd.sources);
    match resolve_source_cells(source_cells(names, ctx), policy) {
        SourcesResolution::Selected(i) => Some(SlotRef { owner: ctx.source_type, name: names[i] }),
        SourcesResolution::SentinelLeak(i) => Some(SlotRef { owner: ctx.source_type, name: names[i] }),
        _ => None,
    }
}

// ============================================================================
// `unit_conversion`: the decision structure (the numbers are not modelled)
// ============================================================================

/// The unit system of a schema unit; with none, `system` keeps its initial
/// `UnitSystem.UCUM`.
// UPSTREAM: functions/unit_conversion.py::perform_unit_conversion (`system = UnitSystem.UCUM`;
// `ucum_code` keeps it, `iec61360code` sets `IEC61360`, `symbol` / `abbreviation` /
// `descriptive_name` set `None`)
pub open spec fn spec_unit_system(u: SchemaUnitObs) -> UnitSys {
    match u {
        SchemaUnitObs::Iec61360Code => UnitSys::Iec61360,
        SchemaUnitObs::Symbol => UnitSys::Plain,
        SchemaUnitObs::Abbreviation => UnitSys::Plain,
        SchemaUnitObs::DescriptiveName => UnitSys::Plain,
        _ => UnitSys::Ucum,
    }
}

/// The magnitude's conversion once the unit is known.
pub open spec fn spec_unit_numeric(o: UnitObs, from: UnitSource) -> UnitStep {
    if !(o.numeric && o.value == CellObs::Value) {
        // UPSTREAM: `except (TypeError, ValueError): if uc.none_if_non_numeric: return None; raise`
        if o.none_if_non_numeric {
            UnitStep::NonNumericNull
        } else {
            UnitStep::NonNumericError
        }
    } else {
        // UPSTREAM: `to_unit = uc.target_unit or from_unit`, `if from_unit == to_unit: result = magnitude`,
        // `if uc.target_magnitude_slot: return {...}`
        UnitStep::Convert {
            from,
            system: spec_unit_system(o.schema_unit),
            identity: o.from_eq_to,
            structured: o.target_magnitude_slot,
        }
    }
}

/// The path through `perform_unit_conversion`.
// UPSTREAM: functions/unit_conversion.py::perform_unit_conversion
// (`curr_v = source_obj.get(slot_derivation.populated_from, None)`, `if curr_v is None: return None`;
// `slot = sv.induced_slot(...)`; the `slot.unit` cascade and its `NotImplementedError`;
// `if schema_unit and spec_unit: if schema_unit != spec_unit: raise ValueError`; `elif schema_unit`,
// `elif spec_unit`, `else: if uc.source_unit_slot: from_unit = None else: raise ValueError`;
// `if uc.source_unit_slot: from_unit_val = curr_v.get(uc.source_unit_slot)`,
// `if from_unit_val: if from_unit and from_unit_val != from_unit: raise ValueError; from_unit = from_unit_val`,
// `else: raise ValueError(Missing unit ...)`, `magnitude = curr_v.get(uc.source_magnitude_slot)`,
// `if magnitude is None: raise ValueError(Missing magnitude ...)`; `else: magnitude = curr_v`; `float(magnitude)`)
pub open spec fn spec_unit_step(o: UnitObs) -> UnitStep {
    if o.value == CellObs::Missing {
        UnitStep::Null
    } else if !o.slot_found {
        UnitStep::NoSuchSlot
    } else if o.schema_unit == SchemaUnitObs::NoUnitField {
        UnitStep::NoUnitField
    } else {
        let schema = o.schema_unit != SchemaUnitObs::NoUnit;
        if schema && o.spec_unit && !o.schema_eq_spec {
            UnitStep::SourceUnitMismatch
        } else if !schema && !o.spec_unit && !o.structured {
            UnitStep::NoSourceUnit
        } else if o.structured {
            // A sentinel is no dict: `_AMBIGUOUS.get` raises too.
            if !(o.value == CellObs::Value && o.value_is_dict) {
                UnitStep::NotADict
            } else if !o.value_unit {
                UnitStep::MissingUnit
            } else if (schema || o.spec_unit) && !o.value_unit_eq_expected {
                UnitStep::ValueUnitMismatch
            } else if !o.magnitude {
                UnitStep::MissingMagnitude
            } else {
                spec_unit_numeric(o, UnitSource::Value)
            }
        } else {
            spec_unit_numeric(
                o,
                if schema {
                    UnitSource::Schema
                } else {
                    UnitSource::Spec
                },
            )
        }
    }
}

pub open spec fn observe_unit<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> UnitObs {
    let facts = (ctx.unit_facts)(sd.name);
    UnitObs {
        value: match sd.populated_from {
            Some(pf) => cell_obs((ctx.row)(pf)),
            // `source_obj.get(None)`
            None => CellObs::Missing,
        },
        ..facts
    }
}

/// The `unit_conversion` branch: `None`, an error, or the converted value.
pub open spec fn perform_unit_conversion<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> Derived<V> {
    let step = spec_unit_step(observe_unit(sd, ctx));
    match step {
        UnitStep::Null => Derived::Null,
        UnitStep::NonNumericNull => Derived::Null,
        UnitStep::Convert { .. } => derived_of(
            convert_units(sd.unit_conversion->Some_0, (ctx.row)(sd.populated_from->Some_0), step),
        ),
        _ => Derived::Error(DeriveError::Unit(step)),
    }
}

// ============================================================================
// Slot-level `pivot_operation`: `perform_melt`
// ============================================================================

/// Which slots `perform_melt` melts.
// UPSTREAM: transformer/pivot.py::perform_melt (`if pivot_op.source_slots:`,
// `elif pivot_op.unmelt_to_class and target_sv:`, `else:` the non-id keys)
pub open spec fn spec_melt_slots(o: MeltObs) -> MeltSlots {
    if o.source_slots {
        MeltSlots::SourceSlots
    } else if o.unmelt_to_class && o.target_schema {
        MeltSlots::TargetClassSlots
    } else {
        MeltSlots::NonIdKeys
    }
}

/// Whether a slot gives a record: `slot_name in source_obj and source_obj[slot_name] is not None`.
/// The sentinel is not `None`, so an ambiguous column gives a record.
pub open spec fn spec_melt_keeps(c: MeltCellObs) -> bool {
    c == MeltCellObs::Value || c == MeltCellObs::Ambiguous
}

/// Whether an id slot is copied to the base record: `if id_slot in source_obj`.
pub open spec fn spec_melt_copies_id(c: MeltCellObs) -> bool {
    c != MeltCellObs::Absent
}

pub open spec fn melt_cell<V>(ctx: Context<V>, n: Name) -> MeltCellObs {
    if !ctx.keys.contains(n) {
        MeltCellObs::Absent
    } else {
        match (ctx.row)(n) {
            Cell::Missing => MeltCellObs::Null,
            Cell::Value(_) => MeltCellObs::Value,
            Cell::Ambiguous => MeltCellObs::Ambiguous,
        }
    }
}

pub open spec fn variable_slot_name() -> Name {
    seq!['v', 'a', 'r', 'i', 'a', 'b', 'l', 'e']
}

pub open spec fn value_slot_name() -> Name {
    seq!['v', 'a', 'l', 'u', 'e']
}

/// `perform_melt(slot_derivation.pivot_operation, context.source_obj, self.target_schemaview)`:
/// the row passed is the whole (possibly merged) row.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`v = perform_melt(slot_derivation.pivot_operation, context.source_obj, self.target_schemaview)`)
// and transformer/pivot.py::perform_melt
pub open spec fn perform_melt<V>(op: PivotOperation, ctx: Context<V>, target_schema: bool) -> Derived<V> {
    let obs = MeltObs {
        source_slots: op.source_slots.len() > 0,
        unmelt_to_class: truthy_str(op.unmelt_to_class),
        target_schema,
    };
    let slots: Option<Seq<Name>> = match spec_melt_slots(obs) {
        MeltSlots::SourceSlots => Some(op.source_slots),
        MeltSlots::TargetClassSlots => (ctx.class_induced_slots)(op.unmelt_to_class->Some_0),
        MeltSlots::NonIdKeys => Some(ctx.keys.filter(|k: Name| !op.id_slots.contains(k))),
    };
    match slots {
        None => Derived::Error(DeriveError::Melt),
        Some(slots) => {
            let base = op.id_slots.filter(|n: Name| spec_melt_copies_id(melt_cell(ctx, n))).map_values(
                |n: Name| (n, (ctx.row)(n)),
            );
            let melted = slots.filter(|n: Name| spec_melt_keeps(melt_cell(ctx, n))).map_values(
                |n: Name| (n, (ctx.row)(n)),
            );
            Derived::Value(
                py_melt_records(
                    or_else(op.variable_slot, variable_slot_name()),
                    or_else(op.value_slot, value_slot_name()),
                    base,
                    melted,
                ),
            )
        },
    }
}

// ============================================================================
// Nested `class_derivations`: `_derive_nested_objects`
// ============================================================================

/// The arguments of one recursive `map_object` call.
pub struct NestedCall {
    /// The index of the nested class derivation.
    pub index: int,
    /// `effective_obj`: the parent row, or its merge with the joined table's row
    /// (`_merge_rows(source_obj, joined_row, join_key, parent_source, nested_source)`).
    pub row: RowArg,
    /// The joined table and the parent-side join key, for a merged row.
    pub merged_with: Option<(Name, Name)>,
    /// `source_type=cls_derivation.populated_from or parent_source`.
    pub source_type: Name,
    /// `target_type=cls_derivation.name`.
    pub target_type: Name,
}

/// What a recursive `map_object` call gives (left abstract).
pub enum NestedResult<V> {
    Error,
    /// A dict whose values (the minted id aside) are all `None`.
    Hollow,
    Object(V),
}

/// One nested class derivation's step: an error, a skip (a join miss) or a call.
pub enum NestedItemStep {
    NoJoinError,
    JoinError,
    JoinKeysError,
    Skip,
    Call(RowArg, SourceArg),
}

/// What `_derive_nested_objects` does with one nested class derivation, up to
/// the call.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_nested_objects
// (`if nested_source and nested_source != parent_source:`, `has_join = parent_class_deriv.joins and
// nested_source in parent_class_deriv.joins`, `joined_row = self._resolve_joined_row(...)`,
// `if joined_row is None: continue`, `join_key, _ = join_keys(join_spec)`,
// `effective_obj = self._merge_rows(...)`, `else: raise TransformationError(...)`; then
// `self.map_object(effective_obj, source_type=cls_derivation.populated_from or parent_source, ...)`)
pub open spec fn spec_nested_item_step(it: NestedItemObs) -> NestedItemStep {
    match it.pf {
        NestedPfObs::Other => if !it.join_declared {
            NestedItemStep::NoJoinError
        } else {
            match it.joined {
                JoinRowObs::Error => NestedItemStep::JoinError,
                JoinRowObs::NoRow => NestedItemStep::Skip,
                JoinRowObs::Row => if it.keys_resolved {
                    NestedItemStep::Call(RowArg::Merged, SourceArg::OwnPopulatedFrom)
                } else {
                    NestedItemStep::JoinKeysError
                },
            }
        },
        NestedPfObs::SameAsParent => NestedItemStep::Call(RowArg::Parent, SourceArg::OwnPopulatedFrom),
        NestedPfObs::Unset => NestedItemStep::Call(RowArg::Parent, SourceArg::ParentSource),
    }
}

/// How many calls' results are kept.
pub open spec fn kept_count(calls: Seq<NestedCallObs>) -> nat
    decreases calls.len(),
{
    if calls.len() == 0 {
        0
    } else {
        kept_count(calls.subrange(0, calls.len() - 1)) + if calls[calls.len() - 1].kept {
            1nat
        } else {
            0nat
        }
    }
}

/// The end of `_derive_nested_objects`: the target slot decides between the
/// list and its first item.
// UPSTREAM: `target_class_slot = self.target_schemaview.induced_slot(slot_derivation.name, target_type)`,
// `if target_class_slot.multivalued: v = derived_objs`, `else: v = derived_objs[0] if derived_objs else None`
pub open spec fn spec_nested_assemble(target: TargetSlotObs, kept: nat) -> NestedOutcome {
    match target {
        TargetSlotObs::NoTargetSchema => NestedOutcome::NoTargetSchema,
        TargetSlotObs::Missing => NestedOutcome::TargetSlotError,
        TargetSlotObs::Multivalued => NestedOutcome::List,
        TargetSlotObs::SingleValued => if kept > 0 {
            NestedOutcome::First
        } else {
            NestedOutcome::Null
        },
    }
}

/// The plan of `_derive_nested_objects` from item `i` on, given the calls made
/// so far: the `for` loop over the nested class derivations, in order, stopping
/// at the first error.
pub open spec fn spec_nested_run(
    items: Seq<NestedItemObs>,
    target: TargetSlotObs,
    i: int,
    calls: Seq<NestedCallObs>,
) -> (Seq<NestedCallObs>, NestedOutcome)
    decreases items.len() - i,
{
    if i < 0 || i >= items.len() {
        (calls, spec_nested_assemble(target, kept_count(calls)))
    } else {
        let it = items[i];
        match spec_nested_item_step(it) {
            NestedItemStep::NoJoinError => (calls, NestedOutcome::NoJoinError(i as usize)),
            NestedItemStep::JoinError => (calls, NestedOutcome::JoinError(i as usize)),
            NestedItemStep::JoinKeysError => (calls, NestedOutcome::JoinKeysError(i as usize)),
            NestedItemStep::Skip => spec_nested_run(items, target, i + 1, calls),
            NestedItemStep::Call(row, source) => {
                let call = NestedCallObs {
                    index: i as usize,
                    row,
                    source,
                    kept: it.result == NestedResultObs::Object,
                };
                if it.result == NestedResultObs::Error {
                    (calls.push(call), NestedOutcome::CallError(i as usize))
                } else {
                    spec_nested_run(items, target, i + 1, calls.push(call))
                }
            },
        }
    }
}

pub open spec fn spec_nested_plan(items: Seq<NestedItemObs>, target: TargetSlotObs) -> (Seq<NestedCallObs>, NestedOutcome) {
    spec_nested_run(items, target, 0, Seq::empty())
}

/// `parent_class_deriv.populated_from or parent_class_deriv.name`.
pub open spec fn parent_source<V>(ctx: Context<V>) -> Name {
    or_else(ctx.class_populated_from, ctx.class_name)
}

/// The arguments of the call for nested class derivation `i`.
pub open spec fn nested_call<V>(cds: Seq<NestedClassDerivation>, ctx: Context<V>, i: int, row: RowArg) -> NestedCall {
    let c = cds[i];
    let ns = c.populated_from->Some_0;
    NestedCall {
        index: i,
        row,
        merged_with: match row {
            RowArg::Merged => Some((ns, join_keys((ctx.joins)(ns)->Some_0)->Some_0.0)),
            RowArg::Parent => None,
        },
        source_type: or_else(c.populated_from, parent_source(ctx)),
        target_type: c.name,
    }
}

pub open spec fn observe_nested_item<V>(cds: Seq<NestedClassDerivation>, ctx: Context<V>, i: int) -> NestedItemObs {
    let c = cds[i];
    let ns = c.populated_from;
    let pf = if !truthy_str(ns) {
        NestedPfObs::Unset
    } else if ns->Some_0 == parent_source(ctx) {
        NestedPfObs::SameAsParent
    } else {
        NestedPfObs::Other
    };
    let joined = match resolve_joined_row(ns->Some_0, ctx) {
        JoinedRow::Raise(_) => JoinRowObs::Error,
        JoinedRow::NoRow => JoinRowObs::NoRow,
        JoinedRow::Row(_) => JoinRowObs::Row,
    };
    let row = if pf == NestedPfObs::Other {
        RowArg::Merged
    } else {
        RowArg::Parent
    };
    NestedItemObs {
        pf,
        join_declared: truthy_str(ns) && (ctx.joins)(ns->Some_0) is Some,
        joined,
        keys_resolved: truthy_str(ns) && (ctx.joins)(ns->Some_0) is Some && join_keys((ctx.joins)(ns->Some_0)->Some_0) is Some,
        result: match (ctx.nested_map_object)(nested_call(cds, ctx, i, row)) {
            NestedResult::Error => NestedResultObs::Error,
            NestedResult::Hollow => NestedResultObs::Hollow,
            NestedResult::Object(_) => NestedResultObs::Object,
        },
    }
}

pub open spec fn observe_target_slot(t: TargetSlot) -> TargetSlotObs {
    match t {
        TargetSlot::NoTargetSchema => TargetSlotObs::NoTargetSchema,
        TargetSlot::Missing => TargetSlotObs::Missing,
        TargetSlot::Found { multivalued, .. } => if multivalued {
            TargetSlotObs::Multivalued
        } else {
            TargetSlotObs::SingleValued
        },
    }
}

/// The object a kept call gave.
pub open spec fn nested_object<V>(cds: Seq<NestedClassDerivation>, ctx: Context<V>, call: NestedCallObs) -> V {
    (ctx.nested_map_object)(nested_call(cds, ctx, call.index as int, call.row))->Object_0
}

/// The nested `class_derivations` branch: the plan, realised. The target slot
/// is looked up on the enclosing call's `target_type` (`None` at the top level:
/// a class-less lookup).
pub open spec fn derive_nested<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> Derived<V> {
    nested_derivation(sd.name, sd.class_derivations, ctx)
}

/// [`derive_nested`] over the two fields it reads.
pub open spec fn nested_derivation<V>(name: Name, cds: Seq<NestedClassDerivation>, ctx: Context<V>) -> Derived<V> {
    let items = Seq::new(cds.len(), |i: int| observe_nested_item(cds, ctx, i));
    let target = observe_target_slot((ctx.target_slot)(ctx.target_type, name));
    let (calls, outcome) = spec_nested_plan(items, target);
    let objects = calls.filter(|c: NestedCallObs| c.kept).map_values(|c: NestedCallObs| nested_object(cds, ctx, c));
    match outcome {
        NestedOutcome::NoJoinError(i) => Derived::Error(DeriveError::NestedNoJoin(i as int)),
        NestedOutcome::JoinError(i) => Derived::Error(DeriveError::Nested(i as int)),
        NestedOutcome::JoinKeysError(_) => Derived::Error(DeriveError::JoinKeys),
        NestedOutcome::CallError(i) => Derived::Error(DeriveError::Nested(i as int)),
        NestedOutcome::NoTargetSchema => Derived::Error(DeriveError::TargetSlot),
        NestedOutcome::TargetSlotError => Derived::Error(DeriveError::TargetSlot),
        NestedOutcome::List => Derived::Value(py_list(objects)),
        NestedOutcome::First => Derived::Value(objects[0]),
        NestedOutcome::Null => Derived::Null,
    }
}

// ============================================================================
// The branch value
// ============================================================================

/// The value the branch `_derive_slot` takes computes, and the source class
/// slot it hands to the post-processing (upstream's `source_class_slot`).
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
pub open spec fn derive_branch<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy) -> Resolved<V> {
    match spec_select_branch(flags_of(sd)) {
        Branch::Value => Resolved { value: Derived::Value(sd.value->Some_0), source_slot: None },
        Branch::UnitConversion => Resolved { value: perform_unit_conversion(sd, ctx), source_slot: None },
        Branch::PivotMelt => Resolved {
            value: perform_melt(sd.pivot_operation->Some_0, ctx, ctx.has_target_schema),
            source_slot: None,
        },
        Branch::Expr => Resolved { value: from_expr(eval_expr(sd.expr->Some_0, ctx)), source_slot: None },
        Branch::PopulatedFrom => derive_populated_from_full(sd, ctx),
        Branch::Sources => Resolved {
            value: derive_sources(sd, ctx, policy),
            source_slot: sources_source_slot(sd, ctx, policy),
        },
        Branch::NestedClassDerivations => Resolved { value: derive_nested(sd, ctx), source_slot: None },
        Branch::ImplicitCopy => Resolved {
            value: derive_implicit_copy(sd, ctx),
            source_slot: Some(SlotRef { owner: ctx.source_type, name: sd.name }),
        },
    }
}

/// The value `_derive_slot` computes before post-processing.
pub open spec fn derive_slot<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy) -> Derived<V> {
    derive_branch(sd, ctx, policy).value
}

// ============================================================================
// Post-processing
// ============================================================================

/// Which pipeline runs after the branch. It is keyed on the source class slot
/// and on the `value` / `expr` *fields*, not on the branch: a slot with both
/// `unit_conversion` and `expr` takes the light pipeline on its converted value.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`if source_class_slot and v is not None and not slot_derivation.hide:` ...
// `elif (slot_derivation.value is not None or slot_derivation.expr) and v is not None and not slot_derivation.hide:`)
pub open spec fn spec_post_pipeline(o: PostObs) -> Pipeline {
    if o.source_slot && !o.value_null && !o.hide {
        Pipeline::Full
    } else if (o.value_set || o.expr_set) && !o.value_null && !o.hide {
        Pipeline::Light
    } else {
        Pipeline::NoPostProcessing
    }
}

/// `target_type` as the type branch of `map_object` compares it.
pub open spec fn target_kind(range: Option<Seq<char>>) -> TargetKind {
    if !truthy_str(range) {
        TargetKind::Unset
    } else {
        let r = range->Some_0;
        if r == seq!['s', 't', 'r', 'i', 'n', 'g'] {
            TargetKind::String
        } else if r == seq!['i', 'n', 't', 'e', 'g', 'e', 'r'] {
            TargetKind::Integer
        } else if r == seq!['f', 'l', 'o', 'a', 't'] || r == seq!['d', 'o', 'u', 'b', 'l', 'e'] {
            TargetKind::Float
        } else if r == seq!['u', 'r', 'i'] {
            TargetKind::Uri
        } else if r == seq!['c', 'u', 'r', 'i', 'e'] {
            TargetKind::Curie
        } else {
            TargetKind::Other
        }
    }
}

/// The type branch of `map_object`: a type-ranged value is cast to the target
/// type. Only `uri` expands a CURIE and only `curie` compresses a URI
/// (`uriorcurie` is left alone).
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer.map_object
// (`if source_type in sv.all_types(): if target_type: if target_type == "string": return str(source_obj)`,
// `"integer"`: `int`, `{"float", "double"}`: `float`, `"uri"`: `self.expand_curie`,
// `"curie"`: `self.compress_uri`; `return source_obj`)
pub open spec fn spec_cast_step(t: TargetKind) -> CastStep {
    match t {
        TargetKind::String => CastStep::Str,
        TargetKind::Integer => CastStep::Int,
        TargetKind::Float => CastStep::Float,
        TargetKind::Uri => CastStep::ExpandCurie,
        TargetKind::Curie => CastStep::CompressUri,
        _ => CastStep::Keep,
    }
}

/// `_map_value_by_range(v, source_class_slot, target_range, ...)`.
pub open spec fn map_value_by_range<V>(v: V, slot: SlotRef, range: Option<Seq<char>>, ctx: Context<V>) -> Step<V> {
    match (ctx.slot_kind)(slot) {
        SlotKind::SingleValuedType => match spec_cast_step(target_kind(range)) {
            CastStep::Keep => Step::Ok(Some(v)),
            step => py_cast(step, v),
        },
        SlotKind::Other => map_value_by_range_rec(v, slot, range),
    }
}

pub open spec fn is_list(s: ShapeObs) -> bool {
    s == ShapeObs::List0 || s == ShapeObs::List1 || s == ShapeObs::ListMany
}

/// `_is_coerce_to_multivalued`.
// UPSTREAM: transformer/transformer.py::Transformer._is_coerce_to_multivalued
// (`cast_as in [MultiValued, MultiValuedDict, MultiValuedDict]`,
// `slot_derivation.stringification and slot_derivation.stringification.reversed`,
// `if sv: slot = sv.induced_slot(...)`, `if slot.multivalued`)
pub open spec fn probe_multivalued(o: CardinalityObs) -> Probe {
    if o.cast == CastAs::MultiValued || o.cast == CastAs::MultiValuedDict {
        Probe::Yes
    } else if o.stringification != StringificationObs::Unset && o.reversed {
        Probe::Yes
    } else {
        match o.target {
            TargetSlotObs::NoTargetSchema => Probe::No,
            TargetSlotObs::Missing => Probe::Raise,
            TargetSlotObs::Multivalued => Probe::Yes,
            TargetSlotObs::SingleValued => Probe::No,
        }
    }
}

/// `_is_coerce_to_singlevalued`.
// UPSTREAM: transformer/transformer.py::Transformer._is_coerce_to_singlevalued
// (`cast_as == SingleValued`, `slot_derivation.stringification and not ...reversed`,
// `if sv: slot = sv.induced_slot(...)`, `if not slot.multivalued`)
pub open spec fn probe_singlevalued(o: CardinalityObs) -> Probe {
    if o.cast == CastAs::SingleValued {
        Probe::Yes
    } else if o.stringification != StringificationObs::Unset && !o.reversed {
        Probe::Yes
    } else {
        match o.target {
            TargetSlotObs::NoTargetSchema => Probe::No,
            TargetSlotObs::Missing => Probe::Raise,
            TargetSlotObs::Multivalued => Probe::No,
            TargetSlotObs::SingleValued => Probe::Yes,
        }
    }
}

/// `_singlevalued_to_multivalued`.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._singlevalued_to_multivalued
pub open spec fn single_to_multi(o: CardinalityObs) -> CardinalityStep {
    match o.stringification {
        StringificationObs::Unset => CardinalityStep::Wrap,
        StringificationObs::Delimiter => CardinalityStep::Split,
        StringificationObs::Json => CardinalityStep::JsonLoads,
        StringificationObs::Yaml => CardinalityStep::YamlLoad,
        StringificationObs::OtherSyntax => CardinalityStep::UnknownSyntaxSingle,
        StringificationObs::NoDelimiterOrSyntax => CardinalityStep::NoDelimiterSingle,
    }
}

/// `_multivalued_to_singlevalued`.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._multivalued_to_singlevalued
pub open spec fn multi_to_single(o: CardinalityObs) -> CardinalityStep {
    match o.stringification {
        StringificationObs::Unset => if o.value == ShapeObs::ListMany {
            CardinalityStep::MultipleValues
        } else if o.value == ShapeObs::List0 {
            CardinalityStep::Empty
        } else {
            CardinalityStep::First
        },
        StringificationObs::Delimiter => CardinalityStep::Join,
        StringificationObs::Json => CardinalityStep::JsonDumps,
        StringificationObs::Yaml => CardinalityStep::YamlDump,
        StringificationObs::OtherSyntax => CardinalityStep::UnknownSyntaxMulti,
        StringificationObs::NoDelimiterOrSyntax => CardinalityStep::NoDelimiterMulti,
    }
}

/// The path through `_coerce_cardinality`. The to-multivalued probe always runs
/// first; the to-single-valued probe runs whenever the first condition fails.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._coerce_cardinality
// (`if self._is_coerce_to_multivalued(...) and v is not None and not isinstance(v, list):`
// `return self._singlevalued_to_multivalued(v, ...)`,
// `elif self._is_coerce_to_singlevalued(...) and isinstance(v, list):`
// `return self._multivalued_to_singlevalued(v, ...)`, `return v`)
pub open spec fn spec_cardinality_step(o: CardinalityObs) -> CardinalityStep {
    let to_multi = probe_multivalued(o);
    if to_multi == Probe::Raise {
        CardinalityStep::TargetSlotError
    } else if to_multi == Probe::Yes && o.value != ShapeObs::Null && !is_list(o.value) {
        single_to_multi(o)
    } else {
        let to_single = probe_singlevalued(o);
        if to_single == Probe::Raise {
            CardinalityStep::TargetSlotError
        } else if to_single == Probe::Yes && is_list(o.value) {
            multi_to_single(o)
        } else {
            CardinalityStep::Keep
        }
    }
}

pub open spec fn observe_stringification(s: Option<Stringification>) -> StringificationObs {
    match s {
        None => StringificationObs::Unset,
        Some(st) => if truthy_str(st.delimiter) {
            StringificationObs::Delimiter
        } else {
            match st.syntax {
                Some(Syntax::Json) => StringificationObs::Json,
                Some(Syntax::Yaml) => StringificationObs::Yaml,
                Some(Syntax::Turtle) => StringificationObs::OtherSyntax,
                None => StringificationObs::NoDelimiterOrSyntax,
            }
        },
    }
}

pub open spec fn class_target_slot<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> TargetSlot {
    (ctx.target_slot)(Some(ctx.class_name), sd.name)
}

pub open spec fn observe_cardinality<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> CardinalityObs {
    CardinalityObs {
        cast: sd.cast_collection_as,
        stringification: observe_stringification(sd.stringification),
        reversed: sd.stringification is Some && sd.stringification->Some_0.reversed,
        target: observe_target_slot(class_target_slot(sd, ctx)),
        value: match v {
            None => ShapeObs::Null,
            Some(x) => (ctx.shape)(x),
        },
    }
}

pub open spec fn coerce_cardinality<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> Step<V> {
    let delimiter = match sd.stringification {
        Some(st) => or_else(st.delimiter, Seq::empty()),
        None => Seq::empty(),
    };
    match spec_cardinality_step(observe_cardinality(sd, ctx, v)) {
        CardinalityStep::Keep => Step::Ok(v),
        CardinalityStep::TargetSlotError => Step::Err(DeriveError::TargetSlot),
        CardinalityStep::Empty => Step::Ok(None),
        step => if step == CardinalityStep::UnknownSyntaxSingle || step == CardinalityStep::NoDelimiterSingle
            || step == CardinalityStep::UnknownSyntaxMulti || step == CardinalityStep::NoDelimiterMulti
            || step == CardinalityStep::MultipleValues {
            Step::Err(DeriveError::Cardinality(step))
        } else {
            py_cardinality(step, v->Some_0, delimiter)
        },
    }
}

/// Which range `_coerce_datatype` is given: the spec's `range`, else the
/// target slot's coercible datatype.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`self._coerce_datatype(v, target_range or self._target_slot_datatype(...))`) and
// transformer/transformer.py::Transformer._resolve_target_slot_datatype
// (`if sv is None: return None`, `coercible_datatype(sv, sv.induced_slot(slot_name, class_name).range)`)
pub open spec fn spec_datatype_source(range_set: bool, target: TargetSlotObs) -> DatatypeSource {
    if range_set {
        DatatypeSource::SpecRange
    } else {
        match target {
            TargetSlotObs::NoTargetSchema => DatatypeSource::NoDatatype,
            TargetSlotObs::Missing => DatatypeSource::TargetSlotError,
            _ => DatatypeSource::TargetRange,
        }
    }
}

pub open spec fn coerce_datatype<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> Step<V> {
    let t = class_target_slot(sd, ctx);
    match spec_datatype_source(truthy_str(sd.range), observe_target_slot(t)) {
        DatatypeSource::SpecRange => py_coerce_datatype(v, sd.range->Some_0),
        DatatypeSource::TargetRange => match (ctx.coercible)(t->range) {
            Some(dt) => py_coerce_datatype(v, dt),
            None => Step::Ok(v),
        },
        DatatypeSource::NoDatatype => Step::Ok(v),
        DatatypeSource::TargetSlotError => Step::Err(DeriveError::TargetSlot),
    }
}

/// Which range `_target_enum_index` reads: none without a target schema, else
/// the spec's `range`, else the target slot's.
// UPSTREAM: transformer/transformer.py::Transformer._target_enum_index
// (`if sv is not None: slot_range = slot_derivation.range or sv.induced_slot(...).range`,
// `if slot_range in sv.all_enums(): index = enum_index(sv, slot_range)`)
pub open spec fn spec_enum_source(range_set: bool, target: TargetSlotObs) -> EnumSource {
    if target == TargetSlotObs::NoTargetSchema {
        EnumSource::NoTargetSchema
    } else if range_set {
        EnumSource::SpecRange
    } else if target == TargetSlotObs::Missing {
        EnumSource::TargetSlotError
    } else {
        EnumSource::TargetRange
    }
}

pub open spec fn resolve_enum<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: Option<V>) -> Step<V> {
    let t = class_target_slot(sd, ctx);
    let range = match spec_enum_source(truthy_str(sd.range), observe_target_slot(t)) {
        EnumSource::SpecRange => Some((ctx.target_enum)(sd.range)),
        EnumSource::TargetRange => Some((ctx.target_enum)(t->range)),
        EnumSource::NoTargetSchema => Some(None),
        EnumSource::TargetSlotError => None,
    };
    match range {
        None => Step::Err(DeriveError::TargetSlot),
        Some(None) => Step::Ok(v),
        Some(Some(e)) => py_resolve_enum(v, e),
    }
}

/// The path through `_reshape_collection`.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._reshape_collection
// (`if slot_derivation.dictionary_key and isinstance(v, list):`,
// `elif slot_derivation.cast_collection_as and ... == CollectionType.MultiValuedList and isinstance(v, dict):`)
pub open spec fn spec_reshape_step(dictionary_key: bool, cast: CastAs, value: ShapeObs) -> ReshapeStep {
    if dictionary_key && is_list(value) {
        ReshapeStep::ToCompactDict
    } else if cast == CastAs::MultiValuedList && value == ShapeObs::Dict {
        ReshapeStep::ToList
    } else {
        ReshapeStep::Keep
    }
}

pub open spec fn reshape<V>(sd: SlotDerivation<V>, ctx: Context<V>, slot: SlotRef, v: Option<V>) -> Step<V> {
    let shape = match v {
        None => ShapeObs::Null,
        Some(x) => (ctx.shape)(x),
    };
    match spec_reshape_step(truthy_str(sd.dictionary_key), sd.cast_collection_as, shape) {
        ReshapeStep::Keep => Step::Ok(v),
        step => py_reshape(step, v->Some_0, sd.dictionary_key, slot),
    }
}

/// Run `f` on an `Ok` step; an error stops the pipeline.
pub open spec fn then<V>(s: Step<V>, f: spec_fn(Option<V>) -> Step<V>) -> Step<V> {
    match s {
        Step::Ok(v) => f(v),
        Step::Err(e) => Step::Err(e),
    }
}

/// The full pipeline, in upstream's order.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`_map_value_by_range`, `_coerce_cardinality`, `_coerce_datatype`, `_resolve_enum_value`,
// `_reshape_collection`)
pub open spec fn full_pipeline<V>(sd: SlotDerivation<V>, ctx: Context<V>, slot: SlotRef, v: V) -> Step<V> {
    let s1 = map_value_by_range(v, slot, sd.range, ctx);
    let s2 = then(s1, |x: Option<V>| coerce_cardinality(sd, ctx, x));
    let s3 = then(s2, |x: Option<V>| coerce_datatype(sd, ctx, x));
    let s4 = then(s3, |x: Option<V>| resolve_enum(sd, ctx, x));
    then(s4, |x: Option<V>| reshape(sd, ctx, slot, x))
}

/// The light pipeline of a `value` / `expr` slot.
// UPSTREAM: transformer/object_transformer.py::ObjectTransformer._derive_slot
// (`_coerce_cardinality`, `_coerce_datatype`, `_resolve_enum_value`)
pub open spec fn light_pipeline<V>(sd: SlotDerivation<V>, ctx: Context<V>, v: V) -> Step<V> {
    let s2 = coerce_cardinality(sd, ctx, Some(v));
    let s3 = then(s2, |x: Option<V>| coerce_datatype(sd, ctx, x));
    then(s3, |x: Option<V>| resolve_enum(sd, ctx, x))
}

pub open spec fn observe_post<V>(sd: SlotDerivation<V>, r: Resolved<V>) -> PostObs {
    PostObs {
        source_slot: r.source_slot is Some,
        value_null: !(r.value is Value || r.value is AmbiguousSentinel),
        hide: sd.hide,
        value_set: sd.value is Some,
        expr_set: truthy_str(sd.expr),
    }
}

/// The post-processing of a branch's result. Errors and `None` pass through;
/// the sentinel (upstream's policy only) through a pipeline is not modelled.
pub open spec fn post_process<V>(sd: SlotDerivation<V>, ctx: Context<V>, r: Resolved<V>) -> Derived<V> {
    match spec_post_pipeline(observe_post(sd, r)) {
        Pipeline::NoPostProcessing => r.value,
        Pipeline::Full => match r.value {
            Derived::Value(v) => derived_of(full_pipeline(sd, ctx, r.source_slot->Some_0, v)),
            _ => Derived::NotModelled,
        },
        Pipeline::Light => match r.value {
            Derived::Value(v) => derived_of(light_pipeline(sd, ctx, v)),
            _ => Derived::NotModelled,
        },
    }
}

/// The value `_derive_slot` returns: the branch's value, post-processed.
pub open spec fn derive_slot_value<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy) -> Derived<V> {
    post_process(sd, ctx, derive_branch(sd, ctx, policy))
}

// ============================================================================
// Lemmas about `pick` (used by the kernel proof in `slot_precedence.rs`)
// ============================================================================

/// The one candidate is the one `pick` names.
pub proof fn lemma_pick_one<V>(cells: Seq<Cell<V>>, i: int)
    requires
        only_present_at(cells, i),
    ensures
        pick(cells) == Pick::One(i),
{
    assert(!(cells[i] is Missing));
    let c = choose|c: int| only_present_at(cells, c);
    if c != i {
        assert(cells[i] is Missing);
    }
}

/// Two candidates holding something make `Multiple`, sentinel or not.
pub proof fn lemma_pick_two_present<V>(cells: Seq<Cell<V>>, i: int, j: int)
    requires
        present_at(cells, i),
        present_at(cells, j),
        i != j,
    ensures
        pick(cells) == Pick::Multiple,
{
    assert(!(cells[i] is Missing));
    assert forall|k: int| !only_present_at(cells, k) by {
        if only_present_at(cells, k) {
            if k == i {
                assert(cells[j] is Missing);
            } else {
                assert(cells[i] is Missing);
            }
        }
    }
}

/// `Multiple` exactly when two distinct candidates hold something.
pub proof fn theorem_pick_multiple_iff_two_present<V>(cells: Seq<Cell<V>>)
    ensures
        pick(cells) == Pick::Multiple <==> exists|i: int, j: int|
            i != j && present_at(cells, i) && present_at(cells, j),
{
    if exists|i: int, j: int| i != j && present_at(cells, i) && present_at(cells, j) {
        let (i, j) = choose|i: int, j: int| i != j && present_at(cells, i) && present_at(cells, j);
        lemma_pick_two_present(cells, i, j);
    } else if pick(cells) == Pick::Multiple {
        let i = choose|i: int| 0 <= i < cells.len() && !(cells[i] is Missing);
        assert(present_at(cells, i));
        assert forall|j: int| 0 <= j < cells.len() && j != i implies cells[j] is Missing by {
            if !(cells[j] is Missing) {
                assert(present_at(cells, j));
            }
        }
        assert(only_present_at(cells, i));
    }
}

// ============================================================================
// Theorems about the model
// ============================================================================

/// A constant wins: whatever else the slot derivation sets and whatever the
/// row holds, a `value` is the slot's value.
pub proof fn theorem_value_wins<V>(sd: SlotDerivation<V>, ctx: Context<V>, policy: AmbiguousSourcePolicy)
    requires
        sd.value is Some,
    ensures
        derive_slot(sd, ctx, policy) == Derived::Value(sd.value->Some_0),
{
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 0);
}

/// The branch depends on the slot derivation alone: once a plain
/// `populated_from` is chosen, the slot reads only that column (and the source
/// class), unless an expression mapping or an offset reads more. In particular
/// an absent `populated_from` column gives null; it does not fall through to
/// `sources` or to the same-name column.
pub proof fn theorem_populated_from_reads_only_its_column<V>(
    sd: SlotDerivation<V>,
    ctx1: Context<V>,
    ctx2: Context<V>,
    p1: AmbiguousSourcePolicy,
    p2: AmbiguousSourcePolicy,
)
    requires
        spec_select_branch(flags_of(sd)) == Branch::PopulatedFrom,
        !is_dotted(sd.populated_from->Some_0),
        !has_expression_mappings(sd),
        sd.offset is None,
        ctx1.source_type == ctx2.source_type,
        (ctx1.row)(sd.populated_from->Some_0) == (ctx2.row)(sd.populated_from->Some_0),
        (ctx1.declares)(sd.populated_from->Some_0) == (ctx2.declares)(sd.populated_from->Some_0),
        ctx1.py_str == ctx2.py_str,
    ensures
        derive_slot(sd, ctx1, p1) == derive_slot(sd, ctx2, p2),
{
}

/// The `sources` branch is taken, exactly one candidate holds something, it is
/// the sentinel, and the source class has that slot.
pub open spec fn lone_ambiguous_source<V>(sd: SlotDerivation<V>, ctx: Context<V>) -> bool {
    let names = dedup(sd.sources);
    let cells = source_cells(names, ctx);
    &&& spec_select_branch(flags_of(sd)) == Branch::Sources
    &&& pick(cells) is One
    &&& cells[pick(cells)->One_0] is Ambiguous
    &&& (ctx.declares)(names[pick(cells)->One_0])
}

/// The ambiguity policy matters only on a [`lone_ambiguous_source`]: everywhere
/// else upstream and the engine agree; there upstream leaks the sentinel and the
/// engine raises the ambiguous-column error.
pub proof fn theorem_policies_differ_only_on_a_lone_ambiguous_source<V>(sd: SlotDerivation<V>, ctx: Context<V>)
    ensures
        derive_slot(sd, ctx, upstream_ambiguous_source_policy()) != derive_slot(
            sd,
            ctx,
            engine_ambiguous_source_policy(),
        ) <==> lone_ambiguous_source(sd, ctx),
        lone_ambiguous_source(sd, ctx) ==> derive_slot(sd, ctx, upstream_ambiguous_source_policy())
            == Derived::<V>::AmbiguousSentinel,
        lone_ambiguous_source(sd, ctx) ==> derive_slot(sd, ctx, engine_ambiguous_source_policy())
            == Derived::<V>::Error(
            DeriveError::AmbiguousColumn(dedup(sd.sources)[pick(source_cells(dedup(sd.sources), ctx))->One_0]),
        ),
{
}

/// Under the engine's policy the sentinel is never a slot's value, for any
/// slot derivation and any row.
pub proof fn theorem_engine_never_yields_the_sentinel<V>(sd: SlotDerivation<V>, ctx: Context<V>)
    ensures
        derive_slot(sd, ctx, engine_ambiguous_source_policy()) != Derived::<V>::AmbiguousSentinel,
{
}

/// The implicit copy of a column the row lacks is null (what the kernel's
/// `classify_slot_strategy` calls `Omit`).
pub proof fn theorem_implicit_copy_of_an_absent_column_is_null<V>(
    sd: SlotDerivation<V>,
    ctx: Context<V>,
    policy: AmbiguousSourcePolicy,
)
    requires
        spec_select_branch(flags_of(sd)) == Branch::ImplicitCopy,
        (ctx.declares)(sd.name),
        (ctx.row)(sd.name) is Missing,
    ensures
        derive_slot(sd, ctx, policy) == Derived::<V>::Null,
{
}

/// `dedup` keeps exactly the names of its input.
pub proof fn lemma_dedup_contains(s: Seq<Name>, x: Name)
    ensures
        dedup(s).contains(x) <==> s.contains(x),
    decreases s.len(),
{
    if s.len() > 0 {
        let d = dedup(s.drop_last());
        lemma_dedup_contains(s.drop_last(), x);
        lemma_dedup_contains(s.drop_last(), s.last());
        if s.contains(x) {
            let k = choose|k: int| 0 <= k < s.len() && s[k] == x;
            if k < s.len() - 1 {
                assert(s.drop_last()[k] == x);
            }
        }
        if s.drop_last().contains(x) {
            let k = choose|k: int| 0 <= k < s.drop_last().len() && s.drop_last()[k] == x;
            assert(s[k] == x);
        }
        if !d.contains(s.last()) {
            assert(d.push(s.last())[d.len() as int] == s.last());
            if d.contains(x) {
                let k = choose|k: int| 0 <= k < d.len() && d[k] == x;
                assert(d.push(s.last())[k] == x);
            }
            if d.push(s.last()).contains(x) && x != s.last() {
                let k = choose|k: int| 0 <= k < d.len() + 1 && d.push(s.last())[k] == x;
                assert(d[k] == x);
            }
        }
    }
}

/// Naming a source twice changes nothing: `sources` behaves as a set of
/// names, as upstream's dict comprehension does.
pub proof fn theorem_repeated_source_is_ignored<V>(
    sd: SlotDerivation<V>,
    ctx: Context<V>,
    policy: AmbiguousSourcePolicy,
    k: int,
)
    requires
        0 <= k < sd.sources.len(),
    ensures
        derive_slot(SlotDerivation { sources: sd.sources.push(sd.sources[k]), ..sd }, ctx, policy)
            == derive_slot(sd, ctx, policy),
{
    let s = sd.sources;
    let s2 = s.push(s[k]);
    assert(s2.drop_last() =~= s);
    assert(s.contains(s[k]));
    lemma_dedup_contains(s, s[k]);
    assert(dedup(s2) == dedup(s));
    let sd2 = SlotDerivation { sources: s2, ..sd };
    assert(flags_of(sd2) == flags_of(sd));
}

// ============================================================================
// Examples from upstream behaviour (concrete inputs)
// ============================================================================

pub open spec fn n_name() -> Name {
    seq!['n', 'a', 'm', 'e']
}

pub open spec fn n_onick() -> Name {
    seq!['o', 'n', 'i', 'c', 'k']
}

pub open spec fn n_label() -> Name {
    seq!['l', 'a', 'b', 'e', 'l']
}

pub open spec fn n_alias() -> Name {
    seq!['a', 'l', 'i', 'a', 's']
}

pub open spec fn s(c: char) -> Seq<char> {
    seq![c]
}

/// A context over string values (`str(v)` is `v`) whose source class declares
/// every name and which has derived nothing yet.
pub open spec fn string_ctx(row: spec_fn(Name) -> Cell<Seq<char>>) -> Context<Seq<char>> {
    Context {
        row,
        keys: Seq::empty(),
        declares: |n: Name| true,
        py_str: |v: Seq<char>| v,
        derived_so_far: |n: Name| None,
        source_type: n_person(),
        class_name: n_agent(),
        class_populated_from: Some(n_person()),
        target_type: None,
        joins: |n: Name| None,
        merged: |n: Name| TableEntry::Absent,
        lookup: LookupIndex::NotInitialised,
        is_class: |n: Name| false,
        induced: |s: Name, c: Name| false,
        class_has_slot: |c: Name, s: Name| false,
        inline_path: |n: Name| false,
        inline_walk: |n: Name| Read::Raise(DeriveError::Library),
        fk_path: |n: Name| None,
        fk_value: |n: Name| None,
        slot_kind: |s: SlotRef| SlotKind::Other,
        has_target_schema: false,
        target_slot: |c: Option<Name>, s: Name| TargetSlot::NoTargetSchema,
        coercible: |r: Option<Seq<char>>| None,
        target_enum: |r: Option<Seq<char>>| None,
        shape: |v: Seq<char>| ShapeObs::Scalar,
        class_induced_slots: |c: Name| None,
        nested_map_object: |c: NestedCall| NestedResult::Error,
        unit_facts: |n: Name| no_unit_facts(),
    }
}

pub open spec fn n_person() -> Name {
    seq!['P', 'e', 'r', 's', 'o', 'n']
}

pub open spec fn n_agent() -> Name {
    seq!['A', 'g', 'e', 'n', 't']
}

/// Unit facts of a slot derivation without `unit_conversion` (never read).
pub open spec fn no_unit_facts() -> UnitObs {
    UnitObs {
        value: CellObs::Missing,
        slot_found: false,
        schema_unit: SchemaUnitObs::NoUnit,
        spec_unit: false,
        schema_eq_spec: false,
        structured: false,
        value_is_dict: false,
        value_unit: false,
        value_unit_eq_expected: false,
        magnitude: false,
        numeric: false,
        none_if_non_numeric: false,
        from_eq_to: false,
        target_magnitude_slot: false,
    }
}

proof fn lemma_example_names_distinct()
    ensures
        n_name() != n_onick(),
        n_name() != n_label(),
        n_name() != n_alias(),
        n_onick() != n_label(),
        n_alias() != n_label(),
{
    assert(n_name()[0] != n_onick()[0]);
    assert(n_name()[0] != n_label()[0]);
    assert(n_name()[0] != n_alias()[0]);
    assert(n_onick()[0] != n_label()[0]);
    assert(n_alias()[0] != n_label()[0]);
}

proof fn lemma_dedup_one(a: Name)
    ensures
        dedup(seq![a]) == seq![a],
{
    assert(seq![a].drop_last() =~= Seq::<Name>::empty());
    assert(dedup(Seq::<Name>::empty()) == Seq::<Name>::empty());
    assert(!Seq::<Name>::empty().contains(a));
    assert(Seq::<Name>::empty().push(a) =~= seq![a]);
}

proof fn lemma_dedup_two(a: Name, b: Name)
    requires
        a != b,
    ensures
        dedup(seq![a, b]) == seq![a, b],
{
    lemma_dedup_one(a);
    assert(seq![a, b].drop_last() =~= seq![a]);
    assert(!seq![a].contains(b)) by {
        if seq![a].contains(b) {
            let k = choose|k: int| 0 <= k < 1 && seq![a][k] == b;
        }
    }
    assert(seq![a].push(b) =~= seq![a, b]);
}

/// Corpus case `fa1c0134ade9`: `label: {sources: [name]}` in a nested class
/// derivation joined to a table that also has `name`, so `name` is `_AMBIGUOUS`.
/// Upstream writes the sentinel; the engine raises `Column 'name' is ambiguous`.
pub proof fn example_lone_ambiguous_source_fa1c0134ade9() {
    let sd = SlotDerivation { sources: seq![n_name()], ..bare::<Seq<char>>(n_label()) };
    let ctx = string_ctx(|n: Name| if n == n_name() { Cell::Ambiguous } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 5);
    lemma_dedup_one(n_name());
    let cells = source_cells(dedup(sd.sources), ctx);
    lemma_pick_one(cells, 0);
    assert(derive_slot(sd, ctx, upstream_ambiguous_source_policy()) == Derived::<Seq<char>>::AmbiguousSentinel);
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Error(
        DeriveError::AmbiguousColumn(n_name()),
    ));
}

/// Corpus case `5ff6e29dfc7e`: `label: {sources: [name, onick]}` with `name`
/// ambiguous and `onick` set. The sentinel counts as a value, so both upstream
/// and the engine raise `Multiple sources for label`.
pub proof fn example_ambiguous_and_present_sources_5ff6e29dfc7e() {
    let sd = SlotDerivation { sources: seq![n_name(), n_onick()], ..bare::<Seq<char>>(n_label()) };
    let ctx = string_ctx(
        |n: Name|
            if n == n_name() {
                Cell::Ambiguous
            } else if n == n_onick() {
                Cell::Value(s('o'))
            } else {
                Cell::Missing
            },
    );
    lemma_example_names_distinct();
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 5);
    lemma_dedup_two(n_name(), n_onick());
    let cells = source_cells(dedup(sd.sources), ctx);
    lemma_pick_two_present(cells, 0, 1);
    assert(derive_slot(sd, ctx, upstream_ambiguous_source_policy()) == Derived::<Seq<char>>::Error(
        DeriveError::MultipleSources,
    ));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Error(
        DeriveError::MultipleSources,
    ));
}

/// `{populated_from: name, sources: [alias]}` on a row with `alias` but no
/// `name`: the slot is null. `populated_from` is chosen from the specification,
/// so the absent column does not fall through to `sources`.
pub proof fn example_populated_from_does_not_fall_through() {
    let sd = SlotDerivation {
        populated_from: Some(n_name()),
        sources: seq![n_alias()],
        ..bare::<Seq<char>>(n_label())
    };
    let ctx = string_ctx(|n: Name| if n == n_alias() { Cell::Value(s('a')) } else { Cell::Missing });
    lemma_example_names_distinct();
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}

/// `{expr: "", populated_from: name}`: `elif slot_derivation.expr:` treats the
/// empty string as unset, so the slot reads `name` (engine PARITY note in
/// `engine/mod.rs::derive_slot`).
pub proof fn example_empty_expr_is_unset() {
    let sd = SlotDerivation {
        expr: Some(Seq::empty()),
        populated_from: Some(n_name()),
        ..bare::<Seq<char>>(n_label())
    };
    let ctx = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('n')) } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(!has_value_mappings(sd));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::Value(s('n')));
}

/// `value_mappings: {M: {value: male}}` on `populated_from: name`: `M` maps to
/// `male`, and an unmapped `X` becomes null rather than passing through.
pub proof fn example_value_mappings_hit_and_miss() {
    let male = seq!['m', 'a', 'l', 'e'];
    let sd = SlotDerivation {
        populated_from: Some(n_name()),
        value_mappings: Map::empty().insert(s('M'), Some(male)),
        ..bare::<Seq<char>>(n_label())
    };
    let hit = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('M')) } else { Cell::Missing });
    let miss = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('X')) } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(sd.value_mappings.contains_key(s('M')));
    assert(has_value_mappings(sd));
    assert(s('X') != s('M')) by {
        assert(s('X')[0] != s('M')[0]);
    }
    assert(derive_slot(sd, hit, engine_ambiguous_source_policy()) == Derived::Value(male));
    assert(derive_slot(sd, miss, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}

/// `missing_values: [-9]` nulls a `-9` read through `populated_from`.
pub proof fn example_missing_value_code_is_null() {
    let code = seq!['-', '9'];
    let sd = SlotDerivation {
        populated_from: Some(n_name()),
        missing_values: Set::empty().insert(code),
        ..bare::<Seq<char>>(n_label())
    };
    let ctx = string_ctx(|n: Name| if n == n_name() { Cell::Value(code) } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}

/// `sources: [alias, alias]` with `alias` set: one dict key, so one value,
/// not "Multiple sources".
pub proof fn example_repeated_source_is_one_candidate() {
    let sd = SlotDerivation { sources: seq![n_alias(), n_alias()], ..bare::<Seq<char>>(n_label()) };
    let ctx = string_ctx(|n: Name| if n == n_alias() { Cell::Value(s('a')) } else { Cell::Missing });
    let one = SlotDerivation { sources: seq![n_alias()], ..sd };
    assert(seq![n_alias()].push(seq![n_alias()][0]) =~= seq![n_alias(), n_alias()]);
    theorem_repeated_source_is_ignored(one, ctx, engine_ambiguous_source_policy(), 0);
    assert(SlotDerivation { sources: one.sources.push(one.sources[0]), ..one } == sd);
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(one), spec_branch_order(), 0, 5);
    lemma_dedup_one(n_alias());
    lemma_pick_one(source_cells(dedup(one.sources), ctx), 0);
    assert(derive_slot(sd, ctx, engine_ambiguous_source_policy()) == Derived::Value(s('a')));
}

/// A slot derivation with nothing set copies the same-name column; on a row
/// without it, the slot is null.
pub proof fn example_implicit_copy() {
    let sd = bare::<Seq<char>>(n_label());
    let with = string_ctx(|n: Name| if n == n_label() { Cell::Value(s('l')) } else { Cell::Missing });
    let without = string_ctx(|n: Name| Cell::<Seq<char>>::Missing);
    lemma_branch_order_distinct();
    lemma_first_firing_none(flags_of(sd), spec_branch_order(), 0);
    assert(derive_slot(sd, with, engine_ambiguous_source_policy()) == Derived::Value(s('l')));
    assert(derive_slot(sd, without, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Null);
}


// ============================================================================
// Theorems about the extensions
// ============================================================================

/// `value_mappings` shadows `expression_mappings`: a key both tables have takes
/// the value mapping and never evaluates the expression.
pub proof fn theorem_value_mapping_shadows_expression_mapping(o: MappingObs)
    requires
        !o.value_null,
        o.vm == VmObs::HitValue || o.vm == VmObs::HitNull,
    ensures
        spec_mapping_step(o) != MappingStep::EvalExpr,
        spec_mapping_step(o) != MappingStep::EvalNone,
{
}

/// A mapping table that misses drops the value, whichever table missed.
pub proof fn theorem_mapping_miss_is_null(o: MappingObs)
    requires
        !o.value_null,
        o.vm == VmObs::Unset || o.vm == VmObs::Miss,
        o.em == EmObs::Unset || o.em == EmObs::Miss,
        !(o.vm == VmObs::Unset && o.em == EmObs::Unset),
    ensures
        spec_mapping_step(o) == MappingStep::Miss,
{
}

/// The offset never runs on a `None` value, and an absent offset field keeps
/// the value as it is.
pub proof fn theorem_offset_skips_null_and_absent_field(o: OffsetObs)
    ensures
        o.value_null ==> spec_offset_step(o) == OffsetStep::Skip,
        o.offset_set && !o.value_null && o.field == CellObs::Missing ==> spec_offset_step(o)
            == OffsetStep::NoField,
{
}

/// A join alias wins over every other reading of `alias.field`; a merged row's
/// table wins over the source type's own column.
pub proof fn theorem_dotted_join_first(o: DottedObs)
    ensures
        o.in_joins ==> spec_dotted_route(o) == DottedRoute::Join,
        !o.in_joins && o.merged_has_table ==> spec_dotted_route(o) == DottedRoute::MergedTable,
        spec_dotted_route(o) == DottedRoute::NoJoinOrForeignKey <==> !o.in_joins && !o.merged_has_table
            && !o.table_is_source_type && !o.inline_path && !o.fk_path,
{
}

/// A pre-joined row is used as it is, before the join's keys are even read.
pub proof fn theorem_prejoined_row_skips_the_lookup(o: JoinObs)
    requires
        o.prejoined != PrejoinedObs::NotPrejoined,
    ensures
        spec_join_step(o) == JoinStep::Prejoined || spec_join_step(o) == JoinStep::PrejoinedNoRow,
{
}

/// The pipeline is chosen from the fields, not the branch: `unit_conversion`
/// with an `expr` takes the light pipeline, and `hide` or a `None` value skip
/// post-processing.
pub proof fn theorem_pipeline_follows_the_fields(o: PostObs)
    ensures
        !o.source_slot && o.expr_set && !o.value_null && !o.hide ==> spec_post_pipeline(o) == Pipeline::Light,
        o.hide || o.value_null ==> spec_post_pipeline(o) == Pipeline::NoPostProcessing,
{
}

/// `uriorcurie` (any range but the cast names) leaves a type-ranged value as
/// it is: only `uri` expands and only `curie` compresses.
pub proof fn theorem_only_uri_and_curie_rewrite_identifiers()
    ensures
        spec_cast_step(target_kind(Some(seq!['u', 'r', 'i', 'o', 'r', 'c', 'u', 'r', 'i', 'e'])))
            == CastStep::Keep,
        spec_cast_step(target_kind(Some(seq!['u', 'r', 'i']))) == CastStep::ExpandCurie,
        spec_cast_step(target_kind(Some(seq!['c', 'u', 'r', 'i', 'e']))) == CastStep::CompressUri,
{
    let uoc = seq!['u', 'r', 'i', 'o', 'r', 'c', 'u', 'r', 'i', 'e'];
    assert(uoc != seq!['s', 't', 'r', 'i', 'n', 'g']) by { assert(uoc[0] != 's'); }
    assert(uoc != seq!['i', 'n', 't', 'e', 'g', 'e', 'r']) by { assert(uoc[0] != 'i'); }
    assert(uoc != seq!['f', 'l', 'o', 'a', 't']) by { assert(uoc[0] != 'f'); }
    assert(uoc != seq!['d', 'o', 'u', 'b', 'l', 'e']) by { assert(uoc[0] != 'd'); }
    assert(uoc != seq!['u', 'r', 'i']) by { assert(uoc.len() != 3); }
    assert(uoc != seq!['c', 'u', 'r', 'i', 'e']) by { assert(uoc[0] != 'c'); }
    let u = seq!['u', 'r', 'i'];
    assert(u != seq!['s', 't', 'r', 'i', 'n', 'g']) by { assert(u[0] != 's'); }
    assert(u != seq!['i', 'n', 't', 'e', 'g', 'e', 'r']) by { assert(u[0] != 'i'); }
    assert(u != seq!['f', 'l', 'o', 'a', 't']) by { assert(u[0] != 'f'); }
    assert(u != seq!['d', 'o', 'u', 'b', 'l', 'e']) by { assert(u[0] != 'd'); }
    let c = seq!['c', 'u', 'r', 'i', 'e'];
    assert(c != seq!['s', 't', 'r', 'i', 'n', 'g']) by { assert(c[0] != 's'); }
    assert(c != seq!['i', 'n', 't', 'e', 'g', 'e', 'r']) by { assert(c[0] != 'i'); }
    assert(c != seq!['f', 'l', 'o', 'a', 't']) by { assert(c[0] != 'f'); }
    assert(c != seq!['d', 'o', 'u', 'b', 'l', 'e']) by { assert(c[0] != 'd'); }
    assert(c != seq!['u', 'r', 'i']) by { assert(c.len() != 3); }
}

/// Without a source unit in the schema, the unit system stays UCUM, whether
/// the unit comes from the spec or from a structured value.
pub proof fn theorem_unit_system_defaults_to_ucum(o: UnitObs)
    requires
        o.schema_unit == SchemaUnitObs::NoUnit,
    ensures
        match spec_unit_step(o) {
            UnitStep::Convert { system, .. } => system == UnitSys::Ucum,
            _ => true,
        },
{
}

/// `unit_conversion` on a row without the `populated_from` value is null,
/// before the schema is consulted.
pub proof fn theorem_unit_conversion_of_nothing_is_null(o: UnitObs)
    requires
        o.value == CellObs::Missing,
    ensures
        spec_unit_step(o) == UnitStep::Null,
{
}

/// `MultiValuedList` does not make `_coerce_cardinality` wrap a scalar (it is
/// missing from upstream's to-multivalued list); only the reshaping step reads it.
pub proof fn theorem_multivalued_list_cast_does_not_wrap(o: CardinalityObs)
    requires
        o.cast == CastAs::MultiValuedList,
        o.stringification == StringificationObs::Unset,
        o.target == TargetSlotObs::NoTargetSchema,
        o.value == ShapeObs::Scalar,
    ensures
        spec_cardinality_step(o) == CardinalityStep::Keep,
{
}

/// The nested calls run in the order of the nested class derivations, and a
/// failure stops the loop: every call made is for an index below the failure.
pub proof fn theorem_nested_calls_in_order(
    items: Seq<NestedItemObs>,
    target: TargetSlotObs,
    i: int,
    calls: Seq<NestedCallObs>,
)
    requires
        0 <= i,
        forall|k: int| 0 <= k < calls.len() ==> (#[trigger] calls[k]).index < i,
        forall|k: int, l: int| 0 <= k < l < calls.len() ==> (#[trigger] calls[k]).index < (#[trigger] calls[l]).index,
        i <= items.len() <= usize::MAX,
    ensures
        forall|k: int, l: int|
            0 <= k < l < spec_nested_run(items, target, i, calls).0.len() ==> (#[trigger] spec_nested_run(
                items,
                target,
                i,
                calls,
            ).0[k]).index < (#[trigger] spec_nested_run(items, target, i, calls).0[l]).index,
    decreases items.len() - i,
{
    if i < items.len() {
        let it = items[i];
        let step = spec_nested_item_step(it);
        if let NestedItemStep::Call(row, source) = step {
            let call = NestedCallObs {
                index: i as usize,
                row,
                source,
                kept: it.result == NestedResultObs::Object,
            };
            let c2 = calls.push(call);
            assert forall|k: int| 0 <= k < c2.len() implies (#[trigger] c2[k]).index < i + 1 by {
                if k < calls.len() {
                    assert(c2[k] == calls[k]);
                }
            }
            assert forall|k: int, l: int| 0 <= k < l < c2.len() implies (#[trigger] c2[k]).index < (
            #[trigger] c2[l]).index by {
                if l < calls.len() {
                    assert(c2[k] == calls[k] && c2[l] == calls[l]);
                } else {
                    assert(c2[k] == calls[k]);
                }
            }
            if it.result != NestedResultObs::Error {
                theorem_nested_calls_in_order(items, target, i + 1, c2);
            }
        } else if step is Skip {
            theorem_nested_calls_in_order(items, target, i + 1, calls);
        }
    }
}

/// `{populated_from: name, value_mappings: {M: male}, expression_mappings: {M: ..., X: None}}`:
/// `M` takes the value mapping; `X` hits an expression mapping whose value is
/// `None`, and `_eval_expr(None)` raises.
pub proof fn example_value_mapping_before_expression_mapping() {
    let male = seq!['m', 'a', 'l', 'e'];
    let sd = SlotDerivation {
        populated_from: Some(n_name()),
        value_mappings: Map::empty().insert(s('M'), Some(male)),
        expression_mappings: Map::empty().insert(s('M'), Some(s('e'))).insert(s('X'), None),
        ..bare::<Seq<char>>(n_label())
    };
    let hit = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('M')) } else { Cell::Missing });
    let none_expr = string_ctx(|n: Name| if n == n_name() { Cell::Value(s('X')) } else { Cell::Missing });
    lemma_branch_order_distinct();
    lemma_first_firing_is_least(flags_of(sd), spec_branch_order(), 0, 4);
    assert(!is_dotted(n_name()));
    assert(sd.value_mappings.contains_key(s('M')));
    assert(has_value_mappings(sd));
    assert(sd.expression_mappings.contains_key(s('X')));
    assert(has_expression_mappings(sd));
    assert(s('X') != s('M')) by {
        assert(s('X')[0] != s('M')[0]);
    }
    assert(!sd.value_mappings.contains_key(s('X')));
    assert(derive_slot(sd, hit, engine_ambiguous_source_policy()) == Derived::Value(male));
    assert(derive_slot(sd, none_expr, engine_ambiguous_source_policy()) == Derived::<Seq<char>>::Error(
        DeriveError::Expr,
    ));
}

} // verus_only!

/// Executable twin of [`spec_select_branch`], proved equal to it. The tests of
/// `linkml-map-core` run the engine on every combination of set fields and
/// compare the branch it takes with this function.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_select_branch(flags),
))]
pub fn select_branch(flags: BranchFlags) -> Branch {
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_branch_order_distinct();
        let order = spec_branch_order();
        if flags.value {
            lemma_first_firing_is_least(flags, order, 0, 0);
        } else if flags.unit_conversion {
            lemma_first_firing_is_least(flags, order, 0, 1);
        } else if flags.pivot_operation {
            lemma_first_firing_is_least(flags, order, 0, 2);
        } else if flags.expr {
            lemma_first_firing_is_least(flags, order, 0, 3);
        } else if flags.populated_from {
            lemma_first_firing_is_least(flags, order, 0, 4);
        } else if flags.sources {
            lemma_first_firing_is_least(flags, order, 0, 5);
        } else if flags.class_derivations {
            lemma_first_firing_is_least(flags, order, 0, 6);
        } else {
            lemma_first_firing_none(flags, order, 0);
        }
    }
    if flags.value {
        Branch::Value
    } else if flags.unit_conversion {
        Branch::UnitConversion
    } else if flags.pivot_operation {
        Branch::PivotMelt
    } else if flags.expr {
        Branch::Expr
    } else if flags.populated_from {
        Branch::PopulatedFrom
    } else if flags.sources {
        Branch::Sources
    } else if flags.class_derivations {
        Branch::NestedClassDerivations
    } else {
        Branch::ImplicitCopy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: BranchFlags = BranchFlags {
        value: false,
        unit_conversion: false,
        pivot_operation: false,
        expr: false,
        populated_from: false,
        sources: false,
        class_derivations: false,
    };

    #[test]
    fn nothing_set_is_the_implicit_copy() {
        assert_eq!(select_branch(NONE), Branch::ImplicitCopy);
    }

    #[test]
    fn each_field_alone_selects_its_branch() {
        let cases = [
            (
                BranchFlags {
                    value: true,
                    ..NONE
                },
                Branch::Value,
            ),
            (
                BranchFlags {
                    unit_conversion: true,
                    ..NONE
                },
                Branch::UnitConversion,
            ),
            (
                BranchFlags {
                    pivot_operation: true,
                    ..NONE
                },
                Branch::PivotMelt,
            ),
            (BranchFlags { expr: true, ..NONE }, Branch::Expr),
            (
                BranchFlags {
                    populated_from: true,
                    ..NONE
                },
                Branch::PopulatedFrom,
            ),
            (
                BranchFlags {
                    sources: true,
                    ..NONE
                },
                Branch::Sources,
            ),
            (
                BranchFlags {
                    class_derivations: true,
                    ..NONE
                },
                Branch::NestedClassDerivations,
            ),
        ];
        for (flags, branch) in cases {
            assert_eq!(select_branch(flags), branch, "{flags:?}");
        }
    }
}
