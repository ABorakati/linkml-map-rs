//! Executable twins of the decisions of the shared semantic model
//! ([`crate::model`]) beyond branch selection.
//!
//! Each twin is proved to compute the spec function of the same name with
//! `spec_` in front, which the value model in `model.rs` is built from. The tests
//! of `linkml-map-core` (`tests/slot_model_link.rs`) drive the engine through
//! each path these functions name and check it takes that path. They live apart
//! from `model.rs` so that checking them (and mutating them) does not re-check
//! the model's theorems.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

// The observation and step types, and (under Verus) the spec functions.
use crate::model::*;

/// Executable twin of [`spec_mapping_step`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_mapping_step(o),
))]
pub fn mapping_step(o: MappingObs) -> MappingStep {
    let vm_unset = matches!(o.vm, VmObs::Unset);
    let em_unset = matches!(o.em, EmObs::Unset);
    if o.value_null || (vm_unset && em_unset) {
        return MappingStep::Keep;
    }
    match o.vm {
        VmObs::HitValue => MappingStep::VmValue,
        VmObs::HitNull => MappingStep::VmNull,
        _ => match o.em {
            EmObs::HitExpr => MappingStep::EvalExpr,
            EmObs::HitNone => MappingStep::EvalNone,
            _ => MappingStep::Miss,
        },
    }
}

/// Executable twin of [`spec_offset_step`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_offset_step(o),
))]
pub fn offset_step(o: OffsetObs) -> OffsetStep {
    if !o.offset_set || o.value_null {
        return OffsetStep::Skip;
    }
    match o.field {
        CellObs::Missing => OffsetStep::NoField,
        CellObs::Ambiguous => OffsetStep::AmbiguousTypeError,
        CellObs::Value => {
            if o.reverse {
                OffsetStep::Subtract
            } else {
                OffsetStep::Add
            }
        }
    }
}

/// Executable twin of [`spec_dotted_route`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_dotted_route(o),
))]
pub fn dotted_route(o: DottedObs) -> DottedRoute {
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

/// Executable twin of [`spec_join_step`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_join_step(o),
))]
pub fn join_step(o: JoinObs) -> JoinStep {
    match o.prejoined {
        PrejoinedObs::Row => JoinStep::Prejoined,
        PrejoinedObs::NoRow => JoinStep::PrejoinedNoRow,
        PrejoinedObs::NotPrejoined => {
            if !o.keys_resolved {
                JoinStep::KeysError
            } else if matches!(o.key, CellObs::Missing) {
                JoinStep::NoKey
            } else if !o.index {
                JoinStep::NotInitialised
            } else {
                match o.lookup {
                    LookupObs::CatalogError => JoinStep::CatalogError,
                    LookupObs::NoRow => JoinStep::NoMatch,
                    LookupObs::Row => JoinStep::Match,
                }
            }
        }
    }
}

/// Executable twin of [`spec_post_pipeline`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_post_pipeline(o),
))]
pub fn post_pipeline(o: PostObs) -> Pipeline {
    if o.value_null || o.hide {
        Pipeline::NoPostProcessing
    } else if o.source_slot {
        Pipeline::Full
    } else if o.value_set || o.expr_set {
        Pipeline::Light
    } else {
        Pipeline::NoPostProcessing
    }
}

/// Executable twin of [`spec_cast_step`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_cast_step(t),
))]
pub fn cast_step(t: TargetKind) -> CastStep {
    match t {
        TargetKind::String => CastStep::Str,
        TargetKind::Integer => CastStep::Int,
        TargetKind::Float => CastStep::Float,
        TargetKind::Uri => CastStep::ExpandCurie,
        TargetKind::Curie => CastStep::CompressUri,
        TargetKind::Unset | TargetKind::Other => CastStep::Keep,
    }
}

/// Executable twin of [`probe_multivalued`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == probe_multivalued(o),
))]
fn probe_multivalued_exec(o: CardinalityObs) -> Probe {
    if matches!(o.cast, CastAs::MultiValued | CastAs::MultiValuedDict) {
        return Probe::Yes;
    }
    if !matches!(o.stringification, StringificationObs::Unset) && o.reversed {
        return Probe::Yes;
    }
    match o.target {
        TargetSlotObs::NoTargetSchema => Probe::No,
        TargetSlotObs::Missing => Probe::Raise,
        TargetSlotObs::Multivalued => Probe::Yes,
        TargetSlotObs::SingleValued => Probe::No,
    }
}

/// Executable twin of [`probe_singlevalued`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == probe_singlevalued(o),
))]
fn probe_singlevalued_exec(o: CardinalityObs) -> Probe {
    if matches!(o.cast, CastAs::SingleValued) {
        return Probe::Yes;
    }
    if !matches!(o.stringification, StringificationObs::Unset) && !o.reversed {
        return Probe::Yes;
    }
    match o.target {
        TargetSlotObs::NoTargetSchema => Probe::No,
        TargetSlotObs::Missing => Probe::Raise,
        TargetSlotObs::Multivalued => Probe::No,
        TargetSlotObs::SingleValued => Probe::Yes,
    }
}

/// Executable twin of [`spec_cardinality_step`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_cardinality_step(o),
))]
pub fn cardinality_step(o: CardinalityObs) -> CardinalityStep {
    let list = matches!(
        o.value,
        ShapeObs::List0 | ShapeObs::List1 | ShapeObs::ListMany
    );
    let to_multi = probe_multivalued_exec(o);
    match to_multi {
        Probe::Raise => return CardinalityStep::TargetSlotError,
        Probe::Yes => {
            if !matches!(o.value, ShapeObs::Null) && !list {
                return match o.stringification {
                    StringificationObs::Unset => CardinalityStep::Wrap,
                    StringificationObs::Delimiter => CardinalityStep::Split,
                    StringificationObs::Json => CardinalityStep::JsonLoads,
                    StringificationObs::Yaml => CardinalityStep::YamlLoad,
                    StringificationObs::OtherSyntax => CardinalityStep::UnknownSyntaxSingle,
                    StringificationObs::NoDelimiterOrSyntax => CardinalityStep::NoDelimiterSingle,
                };
            }
        }
        Probe::No => {}
    }
    match probe_singlevalued_exec(o) {
        Probe::Raise => CardinalityStep::TargetSlotError,
        Probe::Yes if list => match o.stringification {
            StringificationObs::Unset => match o.value {
                ShapeObs::ListMany => CardinalityStep::MultipleValues,
                ShapeObs::List0 => CardinalityStep::Empty,
                _ => CardinalityStep::First,
            },
            StringificationObs::Delimiter => CardinalityStep::Join,
            StringificationObs::Json => CardinalityStep::JsonDumps,
            StringificationObs::Yaml => CardinalityStep::YamlDump,
            StringificationObs::OtherSyntax => CardinalityStep::UnknownSyntaxMulti,
            StringificationObs::NoDelimiterOrSyntax => CardinalityStep::NoDelimiterMulti,
        },
        _ => CardinalityStep::Keep,
    }
}

/// Executable twin of [`spec_datatype_source`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_datatype_source(range_set, target),
))]
pub fn datatype_source(range_set: bool, target: TargetSlotObs) -> DatatypeSource {
    if range_set {
        return DatatypeSource::SpecRange;
    }
    match target {
        TargetSlotObs::NoTargetSchema => DatatypeSource::NoDatatype,
        TargetSlotObs::Missing => DatatypeSource::TargetSlotError,
        TargetSlotObs::Multivalued | TargetSlotObs::SingleValued => DatatypeSource::TargetRange,
    }
}

/// Executable twin of [`spec_enum_source`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_enum_source(range_set, target),
))]
pub fn enum_source(range_set: bool, target: TargetSlotObs) -> EnumSource {
    match target {
        TargetSlotObs::NoTargetSchema => EnumSource::NoTargetSchema,
        TargetSlotObs::Missing => {
            if range_set {
                EnumSource::SpecRange
            } else {
                EnumSource::TargetSlotError
            }
        }
        TargetSlotObs::Multivalued | TargetSlotObs::SingleValued => {
            if range_set {
                EnumSource::SpecRange
            } else {
                EnumSource::TargetRange
            }
        }
    }
}

/// Executable twin of [`spec_reshape_step`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_reshape_step(dictionary_key, cast, value),
))]
pub fn reshape_step(dictionary_key: bool, cast: CastAs, value: ShapeObs) -> ReshapeStep {
    let list = matches!(
        value,
        ShapeObs::List0 | ShapeObs::List1 | ShapeObs::ListMany
    );
    if dictionary_key && list {
        ReshapeStep::ToCompactDict
    } else if matches!(cast, CastAs::MultiValuedList) && matches!(value, ShapeObs::Dict) {
        ReshapeStep::ToList
    } else {
        ReshapeStep::Keep
    }
}

/// Executable twin of [`spec_melt_slots`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_melt_slots(o),
))]
pub fn melt_slots(o: MeltObs) -> MeltSlots {
    if o.source_slots {
        MeltSlots::SourceSlots
    } else if o.unmelt_to_class && o.target_schema {
        MeltSlots::TargetClassSlots
    } else {
        MeltSlots::NonIdKeys
    }
}

/// Executable twin of [`spec_melt_keeps`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_melt_keeps(c),
))]
pub fn melt_keeps(c: MeltCellObs) -> bool {
    matches!(c, MeltCellObs::Value | MeltCellObs::Ambiguous)
}

/// Executable twin of [`spec_melt_copies_id`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_melt_copies_id(c),
))]
pub fn melt_copies_id(c: MeltCellObs) -> bool {
    !matches!(c, MeltCellObs::Absent)
}

/// Executable twin of [`spec_unit_system`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_unit_system(u),
))]
pub fn unit_system(u: SchemaUnitObs) -> UnitSys {
    match u {
        SchemaUnitObs::Iec61360Code => UnitSys::Iec61360,
        SchemaUnitObs::Symbol | SchemaUnitObs::Abbreviation | SchemaUnitObs::DescriptiveName => {
            UnitSys::Plain
        }
        SchemaUnitObs::NoUnit | SchemaUnitObs::UcumCode | SchemaUnitObs::NoUnitField => {
            UnitSys::Ucum
        }
    }
}

/// Executable twin of [`spec_unit_numeric`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_unit_numeric(o, from),
))]
fn unit_numeric(o: UnitObs, from: UnitSource) -> UnitStep {
    if !(o.numeric && matches!(o.value, CellObs::Value)) {
        if o.none_if_non_numeric {
            UnitStep::NonNumericNull
        } else {
            UnitStep::NonNumericError
        }
    } else {
        UnitStep::Convert {
            from,
            system: unit_system(o.schema_unit),
            identity: o.from_eq_to,
            structured: o.target_magnitude_slot,
        }
    }
}

/// Executable twin of [`spec_unit_step`].
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_unit_step(o),
))]
pub fn unit_step(o: UnitObs) -> UnitStep {
    if matches!(o.value, CellObs::Missing) {
        return UnitStep::Null;
    }
    if !o.slot_found {
        return UnitStep::NoSuchSlot;
    }
    if matches!(o.schema_unit, SchemaUnitObs::NoUnitField) {
        return UnitStep::NoUnitField;
    }
    let schema = !matches!(o.schema_unit, SchemaUnitObs::NoUnit);
    if schema && o.spec_unit && !o.schema_eq_spec {
        return UnitStep::SourceUnitMismatch;
    }
    if !schema && !o.spec_unit && !o.structured {
        return UnitStep::NoSourceUnit;
    }
    if o.structured {
        if !(matches!(o.value, CellObs::Value) && o.value_is_dict) {
            UnitStep::NotADict
        } else if !o.value_unit {
            UnitStep::MissingUnit
        } else if (schema || o.spec_unit) && !o.value_unit_eq_expected {
            UnitStep::ValueUnitMismatch
        } else if !o.magnitude {
            UnitStep::MissingMagnitude
        } else {
            unit_numeric(o, UnitSource::Value)
        }
    } else if schema {
        unit_numeric(o, UnitSource::Schema)
    } else {
        unit_numeric(o, UnitSource::Spec)
    }
}

/// Executable twin of [`spec_nested_plan`]: the calls `_derive_nested_objects`
/// makes, in order, and how it ends.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res.calls@ == spec_nested_plan(items@, target).0,
        res.outcome == spec_nested_plan(items@, target).1,
))]
pub fn nested_plan(items: &[NestedItemObs], target: TargetSlotObs) -> NestedPlan {
    let mut calls: Vec<NestedCallObs> = Vec::new();
    let mut kept: usize = 0;
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= items@.len(),
            kept as nat == kept_count(calls@),
            kept <= i,
            spec_nested_run(items@, target, i as int, calls@) == spec_nested_plan(items@, target),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        let it = items[i];
        let (row, source) = match it.pf {
            NestedPfObs::Other => {
                if !it.join_declared {
                    return NestedPlan {
                        calls,
                        outcome: NestedOutcome::NoJoinError(i),
                    };
                }
                match it.joined {
                    JoinRowObs::Error => {
                        return NestedPlan {
                            calls,
                            outcome: NestedOutcome::JoinError(i),
                        };
                    }
                    JoinRowObs::NoRow => {
                        i += 1;
                        continue;
                    }
                    JoinRowObs::Row => {
                        if !it.keys_resolved {
                            return NestedPlan {
                                calls,
                                outcome: NestedOutcome::JoinKeysError(i),
                            };
                        }
                        (RowArg::Merged, SourceArg::OwnPopulatedFrom)
                    }
                }
            }
            NestedPfObs::SameAsParent => (RowArg::Parent, SourceArg::OwnPopulatedFrom),
            NestedPfObs::Unset => (RowArg::Parent, SourceArg::ParentSource),
        };
        let is_kept = matches!(it.result, NestedResultObs::Object);
        let call = NestedCallObs {
            index: i,
            row,
            source,
            kept: is_kept,
        };
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(calls@.push(call).subrange(0, calls@.len() as int) =~= calls@);
        }
        calls.push(call);
        if is_kept {
            kept += 1;
        }
        if matches!(it.result, NestedResultObs::Error) {
            return NestedPlan {
                calls,
                outcome: NestedOutcome::CallError(i),
            };
        }
        i += 1;
    }
    let outcome = match target {
        TargetSlotObs::NoTargetSchema => NestedOutcome::NoTargetSchema,
        TargetSlotObs::Missing => NestedOutcome::TargetSlotError,
        TargetSlotObs::Multivalued => NestedOutcome::List,
        TargetSlotObs::SingleValued => {
            if kept > 0 {
                NestedOutcome::First
            } else {
                NestedOutcome::Null
            }
        }
    };
    NestedPlan { calls, outcome }
}
