//! Verus formal specification and machine-checked proof of the
//! **Idealised LinkML Schema & LinkML-Map Core Transformation Type Soundness**.
//!
//! Run with:
//!     verus verification/verus/schema_soundness.rs
//!
//! Formalises:
//!   1. Idealised LinkML Schema model: `TypeKind` (String, Integer, Boolean, Float),
//!      `EnumDef` (permissible values), `Range` (`Primitive` | `EnumRef` | `ClassRef`),
//!      `SlotDef` (id, range, required, multivalued), `ClassDef`, `Schema`.
//!   2. Idealised runtime values `Val` (`Null`, `Str`, `Int`, `Bool`, `Float`,
//!      `EnumVal`, `List`, `Obj`) with extensional specification views (`SpecVal`,
//!      `SpecField`, `SpecSchema`) and formal conformance predicates
//!      `conforms_scalar`, `conforms_val`, and `conforms_obj`.
//!   3. Idealised LinkML-Map `TransformationSpec`: `SlotDerivation` (`PopulatedFrom`,
//!      `ConstantValue`, `ValueMapping`, `EnumDerivation`, `CastSingleToList`,
//!      `CastListToSingle`), `CopyDirective` (`IncludeAll`, `ExcludeAll`, `Include`,
//!      `Exclude`), and `ClassDerivation`.
//!   4. Verified executable functions `derive_schema` and `map_object` with zero
//!      panics, zero integer overflow, and guaranteed termination.
//!
//! Machine-checked theorems (zero `admit()` / `assume()`):
//!   - `derive_schema_map_object_soundness`: Type Soundness / Preservation — if
//!     `src` conforms to `src_class` in `src_schema` and `spec` is well-formed
//!     against `src_schema`, then `map_object(src, spec)` conforms to `tgt_class`
//!     in `derive_schema(src_schema, spec)`.
//!   - `copy_directive_exclude_all_sound`, `copy_directive_exclude_sound`,
//!     `copy_directive_include_sound`, `copy_directive_include_all_sound`:
//!     `copy_directive` exclusion/inclusion soundness.
//!   - `cast_single_to_list_soundness`, `cast_list_to_single_soundness`:
//!     Cardinality cast soundness.
//!   - `value_mapping_range_preservation`, `enum_derivation_total_required_soundness`:
//!     Enum & value-mapping range preservation (including total required enum
//!     derivation without defaults).
//!   - `derive_schema_deterministic`, `map_object_deterministic`: Determinism
//!     and panic-freedom across all operations.

use vstd::prelude::*;

verus! {

// ============================================================================
// Section 1: Idealised LinkML Schema Model (Exec + Extensional Spec Views)
// ============================================================================

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum TypeKind {
    String,
    Integer,
    Boolean,
    Float,
}

pub struct EnumDef {
    pub id: usize,
    pub permissible_values: Vec<usize>,
}

pub struct SpecEnumDef {
    pub id: usize,
    pub permissible_values: Seq<usize>,
}

impl View for EnumDef {
    type V = SpecEnumDef;

    open spec fn view(&self) -> SpecEnumDef {
        SpecEnumDef {
            id: self.id,
            permissible_values: self.permissible_values@,
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Range {
    Primitive(TypeKind),
    EnumRef(usize),
    ClassRef(usize),
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub struct SlotDef {
    pub id: usize,
    pub range: Range,
    pub required: bool,
    pub multivalued: bool,
}

pub struct ClassDef {
    pub id: usize,
    pub slots: Vec<SlotDef>,
}

pub struct SpecClassDef {
    pub id: usize,
    pub slots: Seq<SlotDef>,
}

impl View for ClassDef {
    type V = SpecClassDef;

    open spec fn view(&self) -> SpecClassDef {
        SpecClassDef {
            id: self.id,
            slots: self.slots@,
        }
    }
}

pub struct Schema {
    pub classes: Vec<ClassDef>,
    pub enums: Vec<EnumDef>,
}

pub struct SpecSchema {
    pub classes: Seq<SpecClassDef>,
    pub enums: Seq<SpecEnumDef>,
}

pub open spec fn enums_view(es: Seq<EnumDef>) -> Seq<SpecEnumDef> {
    Seq::new(es.len(), |i: int| es[i]@)
}

pub open spec fn classes_view(cs: Seq<ClassDef>) -> Seq<SpecClassDef> {
    Seq::new(cs.len(), |i: int| cs[i]@)
}

impl View for Schema {
    type V = SpecSchema;

    open spec fn view(&self) -> SpecSchema {
        SpecSchema {
            classes: classes_view(self.classes@),
            enums: enums_view(self.enums@),
        }
    }
}

/// Whether `sym` is a permissible value of `edef`.
pub open spec fn enum_has_value(edef: SpecEnumDef, sym: usize) -> bool {
    exists|i: int| 0 <= i < edef.permissible_values.len() && edef.permissible_values[i] == sym
}

/// Whether `range` resolves to valid enum/class indices.
pub open spec fn range_wf_counts(range: Range, num_enums: nat, num_classes: nat) -> bool {
    match range {
        Range::Primitive(_) => true,
        Range::EnumRef(eid) => (eid as nat) < num_enums,
        Range::ClassRef(cid) => (cid as nat) < num_classes,
    }
}

pub open spec fn range_wf(range: Range, schema: SpecSchema) -> bool {
    range_wf_counts(range, schema.enums.len(), schema.classes.len())
}

/// Slot IDs in a class definition are pairwise unique.
pub open spec fn slots_unique(slots: Seq<SlotDef>) -> bool {
    forall|a: int, b: int| 0 <= a < b < slots.len() ==> slots[a].id != slots[b].id
}

/// A class definition is well-formed against `schema`.
pub open spec fn class_wf(class: SpecClassDef, schema: SpecSchema) -> bool {
    &&& slots_unique(class.slots)
    &&& forall|i: int| 0 <= i < class.slots.len() ==> range_wf(class.slots[i].range, schema)
}

/// A schema is well-formed: classes and enums are index-addressed and every
/// class definition is well-formed.
pub open spec fn schema_wf(schema: SpecSchema) -> bool {
    &&& forall|i: int| 0 <= i < schema.enums.len() ==> schema.enums[i].id == i
    &&& forall|i: int| 0 <= i < schema.classes.len() ==>
        schema.classes[i].id == i && class_wf(schema.classes[i], schema)
}

/// Spec-level lookup of a slot by `slot_id` in `slots`.
pub open spec fn has_slot(slots: Seq<SlotDef>, slot_id: usize) -> bool {
    exists|i: int| 0 <= i < slots.len() && slots[i].id == slot_id
}

/// Spec-level retrieval of a slot by `slot_id` (requires `has_slot`).
pub open spec fn get_slot(slots: Seq<SlotDef>, slot_id: usize) -> SlotDef {
    let idx = choose|i: int| 0 <= i < slots.len() && slots[i].id == slot_id;
    slots[idx]
}

/// When `slots_unique(slots)`, any index matching `slot_id` equals `get_slot`.
proof fn lemma_unique_slot_get(slots: Seq<SlotDef>, idx: int, slot_id: usize)
    requires
        slots_unique(slots),
        0 <= idx < slots.len(),
        slots[idx].id == slot_id,
    ensures
        has_slot(slots, slot_id),
        get_slot(slots, slot_id) == slots[idx],
{
    assert(has_slot(slots, slot_id));
    let c = choose|i: int| 0 <= i < slots.len() && slots[i].id == slot_id;
    if c != idx {
        if c < idx {
            assert(slots[c].id != slots[idx].id);
        } else {
            assert(slots[idx].id != slots[c].id);
        }
    }
}

// ============================================================================
// Section 2: Idealised Runtime Values & Formal Conformance Predicates
// ============================================================================

pub struct Field {
    pub slot_id: usize,
    pub value: Val,
}

pub enum Val {
    Null,
    Str(usize),
    Int(i64),
    Bool(bool),
    Float(i64),
    EnumVal(usize),
    List(Vec<Val>),
    Obj(Vec<Field>),
}

pub struct SpecField {
    pub slot_id: usize,
    pub value: SpecVal,
}

pub enum SpecVal {
    Null,
    Str(usize),
    Int(i64),
    Bool(bool),
    Float(i64),
    EnumVal(usize),
    List(Seq<SpecVal>),
    Obj(Seq<SpecField>),
}

pub open spec fn vals_view(vs: Seq<Val>) -> Seq<SpecVal>
    decreases vs, 0nat,
{
    Seq::new(vs.len(), |i: int| if 0 <= i < vs.len() { val_view(vs[i]) } else { arbitrary() })
}

pub open spec fn fields_view(fs: Seq<Field>) -> Seq<SpecField>
    decreases fs, 0nat,
{
    Seq::new(fs.len(), |i: int| if 0 <= i < fs.len() {
        SpecField { slot_id: fs[i].slot_id, value: val_view(fs[i].value) }
    } else {
        arbitrary()
    })
}

pub open spec fn val_view(v: Val) -> SpecVal
    decreases v, 1nat,
{
    match v {
        Val::Null => SpecVal::Null,
        Val::Str(s) => SpecVal::Str(s),
        Val::Int(n) => SpecVal::Int(n),
        Val::Bool(b) => SpecVal::Bool(b),
        Val::Float(f) => SpecVal::Float(f),
        Val::EnumVal(e) => SpecVal::EnumVal(e),
        Val::List(items) => SpecVal::List(vals_view(items@)),
        Val::Obj(fields) => SpecVal::Obj(fields_view(fields@)),
    }
}

impl View for Val {
    type V = SpecVal;

    open spec fn view(&self) -> SpecVal {
        val_view(*self)
    }
}

impl View for Field {
    type V = SpecField;

    open spec fn view(&self) -> SpecField {
        SpecField { slot_id: self.slot_id, value: val_view(self.value) }
    }
}

/// Field slot IDs in a runtime object are pairwise unique.
pub open spec fn fields_unique(fields: Seq<SpecField>) -> bool {
    forall|a: int, b: int| 0 <= a < b < fields.len() ==> fields[a].slot_id != fields[b].slot_id
}

pub open spec fn has_field(fields: Seq<SpecField>, slot_id: usize) -> bool {
    exists|i: int| 0 <= i < fields.len() && fields[i].slot_id == slot_id
}

pub open spec fn get_field(fields: Seq<SpecField>, slot_id: usize) -> SpecVal {
    let idx = choose|i: int| 0 <= i < fields.len() && fields[i].slot_id == slot_id;
    fields[idx].value
}

proof fn lemma_unique_field_get(fields: Seq<SpecField>, idx: int, slot_id: usize)
    requires
        fields_unique(fields),
        0 <= idx < fields.len(),
        fields[idx].slot_id == slot_id,
    ensures
        has_field(fields, slot_id),
        get_field(fields, slot_id) == fields[idx].value,
{
    assert(has_field(fields, slot_id));
    let c = choose|i: int| 0 <= i < fields.len() && fields[i].slot_id == slot_id;
    if c != idx {
        if c < idx {
            assert(fields[c].slot_id != fields[idx].slot_id);
        } else {
            assert(fields[idx].slot_id != fields[c].slot_id);
        }
    }
}

/// Structural conformance of a single non-null scalar value against `range`.
pub open spec fn conforms_scalar(v: SpecVal, range: Range, schema: SpecSchema) -> bool
    decreases v, 1nat,
{
    match range {
        Range::Primitive(TypeKind::String) => match v { SpecVal::Str(_) => true, _ => false },
        Range::Primitive(TypeKind::Integer) => match v { SpecVal::Int(_) => true, _ => false },
        Range::Primitive(TypeKind::Boolean) => match v { SpecVal::Bool(_) => true, _ => false },
        Range::Primitive(TypeKind::Float) => match v { SpecVal::Float(_) => true, _ => false },
        Range::EnumRef(eid) =>
            (eid as int) < schema.enums.len() &&
            match v {
                SpecVal::EnumVal(sym) => enum_has_value(schema.enums[eid as int], sym),
                _ => false,
            },
        Range::ClassRef(cid) =>
            (cid as int) < schema.classes.len() &&
            match v {
                SpecVal::Obj(fields) => conforms_obj(fields, schema.classes[cid as int], schema),
                _ => false,
            },
    }
}

/// Conformance of a runtime value `v` against a slot definition `slot`.
pub open spec fn conforms_val(v: SpecVal, slot: SlotDef, schema: SpecSchema) -> bool
    decreases v, 2nat,
{
    match v {
        SpecVal::Null => !slot.required,
        SpecVal::List(items) =>
            slot.multivalued &&
            forall|i: int| 0 <= i < items.len() ==>
                conforms_scalar(items[i], slot.range, schema),
        _ =>
            !slot.multivalued && conforms_scalar(v, slot.range, schema),
    }
}

/// Conformance of a runtime object `fields` against `class` in `schema`.
pub open spec fn conforms_obj(fields: Seq<SpecField>, class: SpecClassDef, schema: SpecSchema) -> bool
    decreases fields, 0nat,
{
    &&& fields_unique(fields)
    &&& forall|i: int| 0 <= i < fields.len() ==> {
        let f = #[trigger] fields[i];
        exists|s: int| 0 <= s < class.slots.len() &&
            class.slots[s].id == f.slot_id &&
            conforms_val(f.value, class.slots[s], schema)
    }
    &&& forall|s: int| 0 <= s < class.slots.len() && class.slots[s].required ==> {
        let slot = #[trigger] class.slots[s];
        exists|i: int| 0 <= i < fields.len() && fields[i].slot_id == slot.id
    }
}

/// Schema monotonic extension relation: `ext` preserves all classes and enums
/// of `base` at their original indices.
pub open spec fn schema_extends(base: SpecSchema, ext: SpecSchema) -> bool {
    &&& base.enums.len() <= ext.enums.len()
    &&& base.classes.len() <= ext.classes.len()
    &&& forall|i: int| 0 <= i < base.enums.len() ==> ext.enums[i] == base.enums[i]
    &&& forall|i: int| 0 <= i < base.classes.len() ==> ext.classes[i] == base.classes[i]
}

/// Monotonicity of `conforms_scalar` under schema extension.
pub proof fn lemma_conforms_scalar_extends(v: SpecVal, range: Range, base: SpecSchema, ext: SpecSchema)
    requires
        schema_extends(base, ext),
        conforms_scalar(v, range, base),
    ensures
        conforms_scalar(v, range, ext),
    decreases v, 1nat,
{
    match range {
        Range::Primitive(_) => {}
        Range::EnumRef(eid) => {
            assert(ext.enums[eid as int] == base.enums[eid as int]);
        }
        Range::ClassRef(cid) => {
            match v {
                SpecVal::Obj(fields) => {
                    assert(ext.classes[cid as int] == base.classes[cid as int]);
                    lemma_conforms_obj_extends(fields, base.classes[cid as int], base, ext);
                }
                _ => {}
            }
        }
    }
}

/// Monotonicity of `conforms_val` under schema extension.
pub proof fn lemma_conforms_val_extends(v: SpecVal, slot: SlotDef, base: SpecSchema, ext: SpecSchema)
    requires
        schema_extends(base, ext),
        conforms_val(v, slot, base),
    ensures
        conforms_val(v, slot, ext),
    decreases v, 2nat,
{
    match v {
        SpecVal::Null => {}
        SpecVal::List(items) => {
            assert forall|i: int| 0 <= i < items.len() implies
                conforms_scalar(items[i], slot.range, ext) by
            {
                lemma_conforms_scalar_extends(items[i], slot.range, base, ext);
            }
        }
        _ => {
            lemma_conforms_scalar_extends(v, slot.range, base, ext);
        }
    }
}

/// Monotonicity of `conforms_obj` under schema extension.
pub proof fn lemma_conforms_obj_extends(fields: Seq<SpecField>, class: SpecClassDef, base: SpecSchema, ext: SpecSchema)
    requires
        schema_extends(base, ext),
        conforms_obj(fields, class, base),
    ensures
        conforms_obj(fields, class, ext),
    decreases fields, 0nat,
{
    assert forall|i: int| 0 <= i < fields.len() implies {
        let f = #[trigger] fields[i];
        exists|s: int| 0 <= s < class.slots.len() &&
            class.slots[s].id == f.slot_id &&
            conforms_val(f.value, class.slots[s], ext)
    } by
    {
        let s = choose|s: int| 0 <= s < class.slots.len() &&
            class.slots[s].id == fields[i].slot_id &&
            conforms_val(fields[i].value, class.slots[s], base);
        lemma_conforms_val_extends(fields[i].value, class.slots[s], base, ext);
        assert(class.slots[s].id == fields[i].slot_id &&
            conforms_val(fields[i].value, class.slots[s], ext));
    }
}

// ============================================================================
// Deep-Clone Exec Helpers (preserving exact spec views)
// ============================================================================

pub fn clone_val(v: &Val) -> (res: Val)
    ensures
        val_view(res) == val_view(*v),
    decreases *v, 1nat,
{
    match v {
        Val::Null => Val::Null,
        Val::Str(s) => Val::Str(*s),
        Val::Int(n) => Val::Int(*n),
        Val::Bool(b) => Val::Bool(*b),
        Val::Float(f) => Val::Float(*f),
        Val::EnumVal(e) => Val::EnumVal(*e),
        Val::List(items) => {
            let out = clone_vals(items);
            Val::List(out)
        }
        Val::Obj(fields) => {
            let out = clone_fields(fields);
            Val::Obj(out)
        }
    }
}

pub fn clone_vals(items: &Vec<Val>) -> (res: Vec<Val>)
    ensures
        vals_view(res@) == vals_view(items@),
    decreases items@, 0nat,
{
    let mut out: Vec<Val> = Vec::new();
    let mut i: usize = 0;
    while i < items.len()
        invariant
            i <= items.len(),
            out@.len() == i,
            forall|k: int| 0 <= k < i ==> val_view(out@[k]) == val_view(items@[k]),
        decreases items.len() - i,
    {
        let item = clone_val(&items[i]);
        out.push(item);
        i = i + 1;
    }
    proof {
        assert(vals_view(out@) =~= vals_view(items@));
    }
    out
}

pub fn clone_fields(fields: &Vec<Field>) -> (res: Vec<Field>)
    ensures
        fields_view(res@) == fields_view(fields@),
    decreases fields@, 0nat,
{
    let mut out: Vec<Field> = Vec::new();
    let mut i: usize = 0;
    while i < fields.len()
        invariant
            i <= fields.len(),
            out@.len() == i,
            forall|k: int| 0 <= k < i ==>
                out@[k].slot_id == fields@[k].slot_id &&
                val_view(out@[k].value) == val_view(fields@[k].value),
        decreases fields.len() - i,
    {
        let v = clone_val(&fields[i].value);
        out.push(Field { slot_id: fields[i].slot_id, value: v });
        i = i + 1;
    }
    proof {
        assert(fields_view(out@) =~= fields_view(fields@));
    }
    out
}

pub fn clone_usize_vec(xs: &Vec<usize>) -> (res: Vec<usize>)
    ensures
        res@ == xs@,
{
    let mut out: Vec<usize> = Vec::new();
    let mut i: usize = 0;
    while i < xs.len()
        invariant
            i <= xs.len(),
            out@.len() == i,
            forall|k: int| 0 <= k < i ==> out@[k] == xs@[k],
        decreases xs.len() - i,
    {
        out.push(xs[i]);
        i = i + 1;
    }
    assert(out@ =~= xs@);
    out
}

pub fn clone_enum_def(e: &EnumDef) -> (res: EnumDef)
    ensures
        res@ == e@,
{
    let pvs = clone_usize_vec(&e.permissible_values);
    EnumDef { id: e.id, permissible_values: pvs }
}

pub fn clone_slot_vec(slots: &Vec<SlotDef>) -> (res: Vec<SlotDef>)
    ensures
        res@ == slots@,
{
    let mut out: Vec<SlotDef> = Vec::new();
    let mut i: usize = 0;
    while i < slots.len()
        invariant
            i <= slots.len(),
            out@.len() == i,
            forall|k: int| 0 <= k < i ==> out@[k] == slots@[k],
        decreases slots.len() - i,
    {
        out.push(slots[i]);
        i = i + 1;
    }
    assert(out@ =~= slots@);
    out
}

pub fn clone_class_def(c: &ClassDef) -> (res: ClassDef)
    ensures
        res@ == c@,
{
    let slots = clone_slot_vec(&c.slots);
    ClassDef { id: c.id, slots }
}

// ============================================================================
// Section 3: Idealised LinkML-Map TransformationSpec & Well-Formedness
// ============================================================================

#[derive(Copy, Clone, PartialEq, Eq)]
pub struct ValueMappingEntry {
    pub src_val: usize,
    pub tgt_val: usize,
}

pub enum SlotDerivationKind {
    /// Copy directly from `src_slot_id` (preserving range & cardinality).
    PopulatedFrom { src_slot_id: usize },
    /// Always emit a constant value of `range`.
    ConstantValue { value: Val, range: Range },
    /// Map a source string or enum symbol into `tgt_enum_id`.
    ValueMapping {
        src_slot_id: usize,
        tgt_enum_id: usize,
        mappings: Vec<ValueMappingEntry>,
        default_val: Option<usize>,
    },
    /// Map a source enum slot into `tgt_enum_id`.
    EnumDerivation {
        src_slot_id: usize,
        tgt_enum_id: usize,
        mappings: Vec<ValueMappingEntry>,
        default_val: Option<usize>,
    },
    /// Cast a single-valued source slot into a multivalued list slot.
    CastSingleToList { src_slot_id: usize },
    /// Cast a multivalued list source slot into a single-valued slot (first element or Null).
    CastListToSingle { src_slot_id: usize },
}

pub struct SlotDerivation {
    pub tgt_slot_id: usize,
    pub kind: SlotDerivationKind,
    pub required: bool,
}

pub enum CopyDirective {
    IncludeAll,
    ExcludeAll,
    Include(Vec<usize>),
    Exclude(Vec<usize>),
}

pub struct ClassDerivation {
    pub src_class_id: usize,
    pub tgt_class_id: usize,
    pub copy_directive: CopyDirective,
    pub slot_derivations: Vec<SlotDerivation>,
}

pub struct TransformationSpec {
    pub class_derivation: ClassDerivation,
    pub target_enums: Vec<EnumDef>,
}

/// Spec helper: membership in a `Seq<usize>`.
pub open spec fn seq_contains(xs: Seq<usize>, x: usize) -> bool {
    exists|i: int| 0 <= i < xs.len() && xs[i] == x
}

/// Whether `copy_directive` selects `slot_id` for automatic copying.
pub open spec fn should_copy_spec(dir: CopyDirective, slot_id: usize) -> bool {
    match dir {
        CopyDirective::IncludeAll => true,
        CopyDirective::ExcludeAll => false,
        CopyDirective::Include(ids) => seq_contains(ids@, slot_id),
        CopyDirective::Exclude(ids) => !seq_contains(ids@, slot_id),
    }
}

/// Whether `slot_id` is explicitly derived by any entry in `derivs`.
pub open spec fn has_derivation_for_spec(derivs: Seq<SlotDerivation>, slot_id: usize) -> bool {
    exists|i: int| 0 <= i < derivs.len() && derivs[i].tgt_slot_id == slot_id
}

/// Target enum table formed by appending `spec.target_enums` to `src_schema.enums`.
pub open spec fn combined_enums(src_schema: SpecSchema, spec: TransformationSpec) -> Seq<SpecEnumDef> {
    src_schema.enums + enums_view(spec.target_enums@)
}

/// Whether every mapping entry in `mappings` targets a permissible value of `tgt_enum`.
pub open spec fn mappings_target_enum(mappings: Seq<ValueMappingEntry>, tgt_enum: SpecEnumDef) -> bool {
    forall|i: int| 0 <= i < mappings.len() ==> enum_has_value(tgt_enum, mappings[i].tgt_val)
}

/// Spec lookup of `src_sym` in `mappings` (first-match semantics).
pub open spec fn lookup_mapping_spec(mappings: Seq<ValueMappingEntry>, src_sym: usize) -> Option<usize>
    decreases mappings.len(),
{
    if mappings.len() == 0 {
        None
    } else if mappings[0].src_val == src_sym {
        Some(mappings[0].tgt_val)
    } else {
        lookup_mapping_spec(mappings.skip(1), src_sym)
    }
}

/// Whether `mappings` covers every permissible value of `src_enum`.
pub open spec fn mappings_cover_enum(mappings: Seq<ValueMappingEntry>, src_enum: SpecEnumDef) -> bool {
    forall|i: int| 0 <= i < src_enum.permissible_values.len() ==> {
        let pv = #[trigger] src_enum.permissible_values[i];
        exists|j: int| 0 <= j < mappings.len() && mappings[j].src_val == pv
    }
}

/// Lemma: if `mappings` contains an entry with `src_val == sym`, `lookup_mapping_spec` returns `Some`.
proof fn lemma_lookup_mapping_some(mappings: Seq<ValueMappingEntry>, sym: usize, idx: int)
    requires
        0 <= idx < mappings.len(),
        mappings[idx].src_val == sym,
    ensures
        lookup_mapping_spec(mappings, sym).is_some(),
    decreases mappings.len(),
{
    if mappings[0].src_val == sym {
    } else {
        assert(idx > 0);
        assert(mappings.skip(1)[idx - 1] == mappings[idx]);
        lemma_lookup_mapping_some(mappings.skip(1), sym, idx - 1);
    }
}

/// Lemma: if `lookup_mapping_spec` returns `Some(v)`, then `v` is a permissible value of `tgt_enum`.
proof fn lemma_lookup_mapping_in_targets(mappings: Seq<ValueMappingEntry>, sym: usize, tgt_enum: SpecEnumDef)
    requires
        mappings_target_enum(mappings, tgt_enum),
        lookup_mapping_spec(mappings, sym).is_some(),
    ensures
        enum_has_value(tgt_enum, lookup_mapping_spec(mappings, sym).unwrap()),
    decreases mappings.len(),
{
    if mappings.len() > 0 {
        if mappings[0].src_val == sym {
            assert(enum_has_value(tgt_enum, mappings[0].tgt_val));
        } else {
            assert forall|i: int| 0 <= i < mappings.skip(1).len() implies
                enum_has_value(tgt_enum, mappings.skip(1)[i].tgt_val) by
            {
                assert(mappings.skip(1)[i] == mappings[i + 1]);
            }
            lemma_lookup_mapping_in_targets(mappings.skip(1), sym, tgt_enum);
        }
    }
}

/// Target `SlotDef` derived from a `SlotDerivation` and `src_class`.
pub open spec fn derived_slot_def_spec(sd: SlotDerivation, src_class: SpecClassDef) -> SlotDef {
    match sd.kind {
        SlotDerivationKind::PopulatedFrom { src_slot_id } => {
            let s = get_slot(src_class.slots, src_slot_id);
            SlotDef {
                id: sd.tgt_slot_id,
                range: s.range,
                required: sd.required,
                multivalued: s.multivalued,
            }
        }
        SlotDerivationKind::ConstantValue { value: _, range } => {
            SlotDef {
                id: sd.tgt_slot_id,
                range,
                required: sd.required,
                multivalued: false,
            }
        }
        SlotDerivationKind::ValueMapping { src_slot_id: _, tgt_enum_id, mappings: _, default_val: _ } => {
            SlotDef {
                id: sd.tgt_slot_id,
                range: Range::EnumRef(tgt_enum_id),
                required: sd.required,
                multivalued: false,
            }
        }
        SlotDerivationKind::EnumDerivation { src_slot_id: _, tgt_enum_id, mappings: _, default_val: _ } => {
            SlotDef {
                id: sd.tgt_slot_id,
                range: Range::EnumRef(tgt_enum_id),
                required: sd.required,
                multivalued: false,
            }
        }
        SlotDerivationKind::CastSingleToList { src_slot_id } => {
            let s = get_slot(src_class.slots, src_slot_id);
            SlotDef {
                id: sd.tgt_slot_id,
                range: s.range,
                required: sd.required,
                multivalued: true,
            }
        }
        SlotDerivationKind::CastListToSingle { src_slot_id } => {
            let s = get_slot(src_class.slots, src_slot_id);
            SlotDef {
                id: sd.tgt_slot_id,
                range: s.range,
                required: sd.required,
                multivalued: false,
            }
        }
    }
}

/// Well-formedness of a single `SlotDerivation` against `src_schema`, `src_class`,
/// and the combined target enum table.
pub open spec fn slot_derivation_wf(
    sd: SlotDerivation,
    src_schema: SpecSchema,
    src_class: SpecClassDef,
    all_enums: Seq<SpecEnumDef>,
) -> bool {
    match sd.kind {
        SlotDerivationKind::PopulatedFrom { src_slot_id } => {
            &&& has_slot(src_class.slots, src_slot_id)
            &&& (sd.required ==> get_slot(src_class.slots, src_slot_id).required)
        }
        SlotDerivationKind::ConstantValue { value, range } => {
            &&& range_wf_counts(range, all_enums.len(), src_schema.classes.len())
            &&& match val_view(value) {
                SpecVal::Null => !sd.required,
                SpecVal::Str(_) => range == Range::Primitive(TypeKind::String),
                SpecVal::Int(_) => range == Range::Primitive(TypeKind::Integer),
                SpecVal::Bool(_) => range == Range::Primitive(TypeKind::Boolean),
                SpecVal::Float(_) => range == Range::Primitive(TypeKind::Float),
                SpecVal::EnumVal(sym) => match range {
                    Range::EnumRef(eid) =>
                        (eid as int) < all_enums.len() && enum_has_value(all_enums[eid as int], sym),
                    _ => false,
                },
                SpecVal::List(_) => false,
                SpecVal::Obj(fields) => match range {
                    Range::ClassRef(cid) =>
                        (cid as int) < src_schema.classes.len() &&
                        conforms_obj(fields, src_schema.classes[cid as int], src_schema),
                    _ => false,
                },
            }
        }
        SlotDerivationKind::ValueMapping { src_slot_id, tgt_enum_id, mappings, default_val } => {
            &&& has_slot(src_class.slots, src_slot_id)
            &&& !get_slot(src_class.slots, src_slot_id).multivalued
            &&& match get_slot(src_class.slots, src_slot_id).range {
                Range::Primitive(TypeKind::String) => true,
                Range::EnumRef(_) => true,
                _ => false,
            }
            &&& (tgt_enum_id as int) < all_enums.len()
            &&& mappings_target_enum(mappings@, all_enums[tgt_enum_id as int])
            &&& match default_val {
                Some(d) => enum_has_value(all_enums[tgt_enum_id as int], d),
                None => !sd.required,
            }
        }
        SlotDerivationKind::EnumDerivation { src_slot_id, tgt_enum_id, mappings, default_val } => {
            &&& has_slot(src_class.slots, src_slot_id)
            &&& !get_slot(src_class.slots, src_slot_id).multivalued
            &&& match get_slot(src_class.slots, src_slot_id).range {
                Range::EnumRef(src_eid) =>
                    (src_eid as int) < src_schema.enums.len() &&
                    (tgt_enum_id as int) < all_enums.len() &&
                    mappings_target_enum(mappings@, all_enums[tgt_enum_id as int]) &&
                    match default_val {
                        Some(d) => enum_has_value(all_enums[tgt_enum_id as int], d),
                        None => !sd.required || (
                            get_slot(src_class.slots, src_slot_id).required &&
                            mappings_cover_enum(mappings@, src_schema.enums[src_eid as int])
                        ),
                    },
                _ => false,
            }
        }
        SlotDerivationKind::CastSingleToList { src_slot_id } => {
            &&& has_slot(src_class.slots, src_slot_id)
            &&& !get_slot(src_class.slots, src_slot_id).multivalued
            &&& (sd.required ==> get_slot(src_class.slots, src_slot_id).required)
        }
        SlotDerivationKind::CastListToSingle { src_slot_id } => {
            &&& has_slot(src_class.slots, src_slot_id)
            &&& get_slot(src_class.slots, src_slot_id).multivalued
            &&& !sd.required
        }
    }
}

/// Well-formedness of a `TransformationSpec` against `src_schema`.
pub open spec fn spec_wf(spec: TransformationSpec, src_schema: SpecSchema) -> bool {
    let cd = spec.class_derivation;
    let all_enums = combined_enums(src_schema, spec);
    &&& schema_wf(src_schema)
    &&& (cd.src_class_id as int) < src_schema.classes.len()
    &&& cd.tgt_class_id == src_schema.classes.len()
    &&& src_schema.classes.len() < usize::MAX
    &&& src_schema.enums.len() + spec.target_enums@.len() <= usize::MAX
    &&& forall|i: int| 0 <= i < spec.target_enums@.len() ==>
        spec.target_enums@[i].id == src_schema.enums.len() + i
    &&& forall|a: int, b: int| 0 <= a < b < cd.slot_derivations@.len() ==>
        cd.slot_derivations@[a].tgt_slot_id != cd.slot_derivations@[b].tgt_slot_id
    &&& forall|i: int| 0 <= i < cd.slot_derivations@.len() ==>
        slot_derivation_wf(
            cd.slot_derivations@[i],
            src_schema,
            src_schema.classes[cd.src_class_id as int],
            all_enums,
        )
}

// ============================================================================
// Section 4: Verified Exec Helpers (Lookup, CopyDirective, Casts, Mappings)
// ============================================================================

pub fn vec_contains_usize(xs: &Vec<usize>, x: usize) -> (res: bool)
    ensures
        res == seq_contains(xs@, x),
{
    let mut i: usize = 0;
    while i < xs.len()
        invariant
            i <= xs.len(),
            forall|k: int| 0 <= k < i ==> xs@[k] != x,
        decreases xs.len() - i,
    {
        if xs[i] == x {
            return true;
        }
        i = i + 1;
    }
    false
}

pub fn should_copy(dir: &CopyDirective, slot_id: usize) -> (res: bool)
    ensures
        res == should_copy_spec(*dir, slot_id),
{
    match dir {
        CopyDirective::IncludeAll => true,
        CopyDirective::ExcludeAll => false,
        CopyDirective::Include(ids) => vec_contains_usize(ids, slot_id),
        CopyDirective::Exclude(ids) => !vec_contains_usize(ids, slot_id),
    }
}

pub fn has_derivation_for(derivs: &Vec<SlotDerivation>, slot_id: usize) -> (res: bool)
    ensures
        res == has_derivation_for_spec(derivs@, slot_id),
{
    let mut i: usize = 0;
    while i < derivs.len()
        invariant
            i <= derivs.len(),
            forall|k: int| 0 <= k < i ==> derivs@[k].tgt_slot_id != slot_id,
        decreases derivs.len() - i,
    {
        if derivs[i].tgt_slot_id == slot_id {
            return true;
        }
        i = i + 1;
    }
    false
}

pub fn lookup_slot(slots: &Vec<SlotDef>, slot_id: usize) -> (res: SlotDef)
    requires
        slots_unique(slots@),
        has_slot(slots@, slot_id),
    ensures
        res == get_slot(slots@, slot_id),
        exists|idx: int| 0 <= idx < slots@.len() && slots@[idx] == res && res.id == slot_id,
{
    let mut i: usize = 0;
    while i < slots.len()
        invariant
            i <= slots.len(),
            slots_unique(slots@),
            has_slot(slots@, slot_id),
            forall|k: int| 0 <= k < i ==> slots@[k].id != slot_id,
        decreases slots.len() - i,
    {
        if slots[i].id == slot_id {
            proof {
                lemma_unique_slot_get(slots@, i as int, slot_id);
            }
            return slots[i];
        }
        i = i + 1;
    }
    proof {
        let idx = choose|idx: int| 0 <= idx < slots@.len() && slots@[idx].id == slot_id;
        assert(false);
    }
    unreached()
}

pub fn lookup_field(fields: &Vec<Field>, slot_id: usize) -> (res: Option<usize>)
    requires
        fields_unique(fields_view(fields@)),
    ensures
        match res {
            Some(idx) =>
                (idx as int) < fields@.len() &&
                fields@[idx as int].slot_id == slot_id &&
                has_field(fields_view(fields@), slot_id) &&
                get_field(fields_view(fields@), slot_id) == val_view(fields@[idx as int].value),
            None => !has_field(fields_view(fields@), slot_id),
        },
{
    let mut i: usize = 0;
    while i < fields.len()
        invariant
            i <= fields.len(),
            fields_unique(fields_view(fields@)),
            forall|k: int| 0 <= k < i ==> fields_view(fields@)[k].slot_id != slot_id,
        decreases fields.len() - i,
    {
        if fields[i].slot_id == slot_id {
            proof {
                assert(fields_view(fields@)[i as int].slot_id == slot_id);
                lemma_unique_field_get(fields_view(fields@), i as int, slot_id);
            }
            return Some(i);
        }
        i = i + 1;
    }
    None
}

pub fn lookup_mapping(mappings: &Vec<ValueMappingEntry>, src_sym: usize) -> (res: Option<usize>)
    ensures
        res == lookup_mapping_spec(mappings@, src_sym),
{
    let mut i: usize = 0;
    proof {
        assert(mappings@.skip(0) =~= mappings@);
    }
    while i < mappings.len()
        invariant
            i <= mappings.len(),
            lookup_mapping_spec(mappings@, src_sym) == lookup_mapping_spec(mappings@.skip(i as int), src_sym),
        decreases mappings.len() - i,
    {
        proof {
            assert(mappings@.skip(i as int)[0] == mappings@[i as int]);
            assert(mappings@.skip(i as int).skip(1) =~= mappings@.skip((i + 1) as int));
        }
        if mappings[i].src_val == src_sym {
            return Some(mappings[i].tgt_val);
        }
        i = i + 1;
    }
    proof {
        assert(mappings@.skip(mappings@.len() as int).len() == 0);
    }
    None
}

/// Pure spec for casting a single value to a list value.
pub open spec fn spec_cast_single_to_list(v: SpecVal) -> SpecVal {
    match v {
        SpecVal::Null => SpecVal::Null,
        _ => SpecVal::List(seq![v]),
    }
}

/// Verified exec implementation of `CastSingleToList`.
pub fn exec_cast_single_to_list(v: &Val) -> (res: Val)
    ensures
        val_view(res) == spec_cast_single_to_list(val_view(*v)),
{
    match v {
        Val::Null => Val::Null,
        _ => {
            let mut items: Vec<Val> = Vec::new();
            items.push(clone_val(v));
            proof {
                assert(vals_view(items@) =~= seq![val_view(*v)]);
            }
            Val::List(items)
        }
    }
}

/// Pure spec for casting a list value to a single value (first element or Null).
pub open spec fn spec_cast_list_to_single(v: SpecVal) -> SpecVal {
    match v {
        SpecVal::List(items) => if items.len() > 0 { items[0] } else { SpecVal::Null },
        _ => SpecVal::Null,
    }
}

/// Verified exec implementation of `CastListToSingle`.
pub fn exec_cast_list_to_single(v: &Val) -> (res: Val)
    ensures
        val_view(res) == spec_cast_list_to_single(val_view(*v)),
{
    match v {
        Val::List(items) => {
            if items.len() > 0 {
                clone_val(&items[0])
            } else {
                Val::Null
            }
        }
        _ => Val::Null,
    }
}

/// Spec function for `ValueMapping` / `EnumDerivation` evaluation.
pub open spec fn spec_eval_mapping(
    src_val: Option<SpecVal>,
    mappings: Seq<ValueMappingEntry>,
    default_val: Option<usize>,
) -> SpecVal {
    let mapped = match src_val {
        Some(SpecVal::Str(sym)) => lookup_mapping_spec(mappings, sym),
        Some(SpecVal::EnumVal(sym)) => lookup_mapping_spec(mappings, sym),
        _ => None,
    };
    match mapped {
        Some(tgt) => SpecVal::EnumVal(tgt),
        None => match default_val {
            Some(d) => SpecVal::EnumVal(d),
            None => SpecVal::Null,
        },
    }
}

/// Verified exec implementation of `ValueMapping` and `EnumDerivation`.
pub fn exec_eval_mapping(
    src_fields: &Vec<Field>,
    src_slot_id: usize,
    mappings: &Vec<ValueMappingEntry>,
    default_val: Option<usize>,
) -> (res: Val)
    requires
        fields_unique(fields_view(src_fields@)),
    ensures
        val_view(res) == spec_eval_mapping(
            if has_field(fields_view(src_fields@), src_slot_id) {
                Some(get_field(fields_view(src_fields@), src_slot_id))
            } else {
                None
            },
            mappings@,
            default_val,
        ),
{
    let mapped = match lookup_field(src_fields, src_slot_id) {
        Some(idx) => match &src_fields[idx].value {
            Val::Str(sym) => lookup_mapping(mappings, *sym),
            Val::EnumVal(sym) => lookup_mapping(mappings, *sym),
            _ => None,
        },
        None => None,
    };
    match mapped {
        Some(tgt) => Val::EnumVal(tgt),
        None => match default_val {
            Some(d) => Val::EnumVal(d),
            None => Val::Null,
        },
    }
}

// ============================================================================
// Section 5: Core Exec Engines — `derive_schema` and `map_object`
// ============================================================================

/// Spec characterization of the copied source slots (in source order, excluding
/// slots overridden by explicit `SlotDerivation`s).
pub open spec fn spec_copied_slots(
    src_slots: Seq<SlotDef>,
    dir: CopyDirective,
    derivs: Seq<SlotDerivation>,
) -> Seq<SlotDef>
    decreases src_slots.len(),
{
    if src_slots.len() == 0 {
        Seq::empty()
    } else {
        let prefix = spec_copied_slots(src_slots.drop_last(), dir, derivs);
        let s = src_slots.last();
        if should_copy_spec(dir, s.id) && !has_derivation_for_spec(derivs, s.id) {
            prefix.push(s)
        } else {
            prefix
        }
    }
}

pub open spec fn spec_derived_slots(
    derivs: Seq<SlotDerivation>,
    src_class: SpecClassDef,
) -> Seq<SlotDef> {
    Seq::new(derivs.len(), |i: int| derived_slot_def_spec(derivs[i], src_class))
}

pub open spec fn spec_target_class_slots(
    src_class: SpecClassDef,
    cd: ClassDerivation,
) -> Seq<SlotDef> {
    spec_copied_slots(src_class.slots, cd.copy_directive, cd.slot_derivations@)
        + spec_derived_slots(cd.slot_derivations@, src_class)
}

/// Pure deterministic specification of `derive_schema`.
pub open spec fn spec_derive_schema(src_schema: SpecSchema, spec: TransformationSpec) -> SpecSchema {
    let cd = spec.class_derivation;
    let tgt_class = SpecClassDef {
        id: cd.tgt_class_id,
        slots: spec_target_class_slots(src_schema.classes[cd.src_class_id as int], cd),
    };
    SpecSchema {
        classes: src_schema.classes.push(tgt_class),
        enums: combined_enums(src_schema, spec),
    }
}

/// Helper lemma: every slot in `spec_copied_slots` came from `src_slots`,
/// satisfies `should_copy_spec`, and is not overridden in `derivs`.
proof fn lemma_copied_slots_props(
    src_slots: Seq<SlotDef>,
    dir: CopyDirective,
    derivs: Seq<SlotDerivation>,
)
    requires
        slots_unique(src_slots),
    ensures
        slots_unique(spec_copied_slots(src_slots, dir, derivs)),
        forall|i: int| 0 <= i < spec_copied_slots(src_slots, dir, derivs).len() ==> {
            let s = #[trigger] spec_copied_slots(src_slots, dir, derivs)[i];
            &&& has_slot(src_slots, s.id)
            &&& get_slot(src_slots, s.id) == s
            &&& should_copy_spec(dir, s.id)
            &&& !has_derivation_for_spec(derivs, s.id)
        },
        forall|j: int| 0 <= j < src_slots.len()
            && should_copy_spec(dir, src_slots[j].id)
            && !has_derivation_for_spec(derivs, src_slots[j].id) ==>
            exists|i: int| 0 <= i < spec_copied_slots(src_slots, dir, derivs).len()
                && spec_copied_slots(src_slots, dir, derivs)[i] == #[trigger] src_slots[j],
    decreases src_slots.len(),
{
    if src_slots.len() > 0 {
        let init = src_slots.drop_last();
        let last = src_slots.last();
        assert(slots_unique(init)) by {
            assert forall|a: int, b: int| 0 <= a < b < init.len() implies init[a].id != init[b].id by {
                assert(init[a] == src_slots[a]);
                assert(init[b] == src_slots[b]);
            }
        }
        lemma_copied_slots_props(init, dir, derivs);
        let prev = spec_copied_slots(init, dir, derivs);
        let cur = spec_copied_slots(src_slots, dir, derivs);
        if should_copy_spec(dir, last.id) && !has_derivation_for_spec(derivs, last.id) {
            assert(cur == prev.push(last));
            assert forall|i: int| 0 <= i < prev.len() implies prev[i].id != last.id by {
                let k = choose|k: int| 0 <= k < init.len() && init[k].id == prev[i].id;
                assert(src_slots[k] == init[k]);
                assert(k < src_slots.len() - 1);
                assert(src_slots[k].id != last.id);
            }
            assert(slots_unique(cur));
            assert forall|i: int| 0 <= i < cur.len() implies {
                let s = #[trigger] cur[i];
                &&& has_slot(src_slots, s.id)
                &&& get_slot(src_slots, s.id) == s
                &&& should_copy_spec(dir, s.id)
                &&& !has_derivation_for_spec(derivs, s.id)
            } by {
                if i < prev.len() {
                    let k = choose|k: int| 0 <= k < init.len() && init[k].id == prev[i].id;
                    assert(src_slots[k] == init[k]);
                    lemma_unique_slot_get(src_slots, k, prev[i].id);
                    lemma_unique_slot_get(init, k, prev[i].id);
                } else {
                    lemma_unique_slot_get(src_slots, src_slots.len() - 1, last.id);
                }
            }
            assert forall|j: int| 0 <= j < src_slots.len()
                && should_copy_spec(dir, src_slots[j].id)
                && !has_derivation_for_spec(derivs, src_slots[j].id) implies
                exists|i: int| 0 <= i < cur.len() && cur[i] == #[trigger] src_slots[j] by
            {
                if j < init.len() {
                    assert(init[j] == src_slots[j]);
                    let i = choose|i: int| 0 <= i < prev.len() && prev[i] == init[j];
                    assert(cur[i] == prev[i]);
                } else {
                    assert(j == src_slots.len() - 1);
                    assert(cur[prev.len() as int] == last);
                }
            }
        } else {
            assert(cur == prev);
            assert forall|i: int| 0 <= i < cur.len() implies {
                let s = #[trigger] cur[i];
                &&& has_slot(src_slots, s.id)
                &&& get_slot(src_slots, s.id) == s
                &&& should_copy_spec(dir, s.id)
                &&& !has_derivation_for_spec(derivs, s.id)
            } by {
                let k = choose|k: int| 0 <= k < init.len() && init[k].id == prev[i].id;
                assert(src_slots[k] == init[k]);
                lemma_unique_slot_get(src_slots, k, prev[i].id);
                lemma_unique_slot_get(init, k, prev[i].id);
            }
            assert forall|j: int| 0 <= j < src_slots.len()
                && should_copy_spec(dir, src_slots[j].id)
                && !has_derivation_for_spec(derivs, src_slots[j].id) implies
                exists|i: int| 0 <= i < cur.len() && cur[i] == #[trigger] src_slots[j] by
            {
                assert(j < init.len());
                assert(init[j] == src_slots[j]);
            }
        }
    }
}

/// Verified exec implementation of `derive_schema`.
///
/// Produces a well-formed target `Schema` whose view equals
/// `spec_derive_schema(src_schema@, *spec)` and monotonically extends `src_schema@`.
pub fn derive_schema(src_schema: &Schema, spec: &TransformationSpec) -> (tgt_schema: Schema)
    requires
        spec_wf(*spec, src_schema@),
    ensures
        tgt_schema@ == spec_derive_schema(src_schema@, *spec),
        schema_wf(tgt_schema@),
        schema_extends(src_schema@, tgt_schema@),
{
    // 1. Copy existing enums and append spec.target_enums
    let mut enums: Vec<EnumDef> = Vec::new();
    let mut ei: usize = 0;
    while ei < src_schema.enums.len()
        invariant
            ei <= src_schema.enums.len(),
            enums@.len() == ei,
            forall|k: int| 0 <= k < ei ==> enums@[k]@ == src_schema.enums@[k]@,
        decreases src_schema.enums.len() - ei,
    {
        enums.push(clone_enum_def(&src_schema.enums[ei]));
        ei = ei + 1;
    }
    let mut tei: usize = 0;
    while tei < spec.target_enums.len()
        invariant
            tei <= spec.target_enums.len(),
            enums@.len() == src_schema.enums@.len() + tei,
            forall|k: int| 0 <= k < src_schema.enums@.len() ==> enums@[k]@ == src_schema.enums@[k]@,
            forall|k: int| 0 <= k < tei ==> enums@[src_schema.enums@.len() + k]@ == spec.target_enums@[k]@,
        decreases spec.target_enums.len() - tei,
    {
        enums.push(clone_enum_def(&spec.target_enums[tei]));
        tei = tei + 1;
    }
    proof {
        assert(enums_view(enums@) =~= combined_enums(src_schema@, *spec));
    }

    // 2. Copy existing classes
    let mut classes: Vec<ClassDef> = Vec::new();
    let mut ci: usize = 0;
    while ci < src_schema.classes.len()
        invariant
            ci <= src_schema.classes.len(),
            classes@.len() == ci,
            forall|k: int| 0 <= k < ci ==> classes@[k]@ == src_schema.classes@[k]@,
        decreases src_schema.classes.len() - ci,
    {
        classes.push(clone_class_def(&src_schema.classes[ci]));
        ci = ci + 1;
    }

    // 3. Build derived target class slots: copied slots + explicit derivations
    let cd = &spec.class_derivation;
    let src_class = &src_schema.classes[cd.src_class_id];
    let mut tgt_slots: Vec<SlotDef> = Vec::new();

    let mut si: usize = 0;
    while si < src_class.slots.len()
        invariant
            si <= src_class.slots.len(),
            tgt_slots@ == spec_copied_slots(
                src_class.slots@.take(si as int),
                cd.copy_directive,
                cd.slot_derivations@,
            ),
        decreases src_class.slots.len() - si,
    {
        let s = src_class.slots[si];
        let copy = should_copy(&cd.copy_directive, s.id);
        let overridden = has_derivation_for(&cd.slot_derivations, s.id);
        proof {
            let next_take = src_class.slots@.take((si + 1) as int);
            assert(next_take.drop_last() =~= src_class.slots@.take(si as int));
            assert(next_take.last() == s);
        }
        if copy && !overridden {
            tgt_slots.push(s);
        }
        si = si + 1;
    }
    proof {
        assert(src_class.slots@.take(src_class.slots@.len() as int) =~= src_class.slots@);
    }
    let ghost copied_slots = tgt_slots@;

    let mut di: usize = 0;
    while di < cd.slot_derivations.len()
        invariant
            spec_wf(*spec, src_schema@),
            *cd == spec.class_derivation,
            src_class@ == src_schema@.classes[cd.src_class_id as int],
            di <= cd.slot_derivations.len(),
            tgt_slots@.len() == copied_slots.len() + di,
            tgt_slots@.take(copied_slots.len() as int) =~= copied_slots,
            forall|k: int| 0 <= k < di ==>
                tgt_slots@[copied_slots.len() + k] ==
                derived_slot_def_spec(cd.slot_derivations@[k], src_class@),
        decreases cd.slot_derivations.len() - di,
    {
        let sd = &cd.slot_derivations[di];
        proof {
            assert(class_wf(src_schema@.classes[cd.src_class_id as int], src_schema@));
            assert(slots_unique(src_class.slots@));
            assert(slot_derivation_wf(
                cd.slot_derivations@[di as int],
                src_schema@,
                src_class@,
                combined_enums(src_schema@, *spec),
            ));
        }
        let new_slot = match &sd.kind {
            SlotDerivationKind::PopulatedFrom { src_slot_id } => {
                let s = lookup_slot(&src_class.slots, *src_slot_id);
                SlotDef {
                    id: sd.tgt_slot_id,
                    range: s.range,
                    required: sd.required,
                    multivalued: s.multivalued,
                }
            }
            SlotDerivationKind::ConstantValue { value: _, range } => {
                SlotDef {
                    id: sd.tgt_slot_id,
                    range: *range,
                    required: sd.required,
                    multivalued: false,
                }
            }
            SlotDerivationKind::ValueMapping { src_slot_id: _, tgt_enum_id, mappings: _, default_val: _ } => {
                SlotDef {
                    id: sd.tgt_slot_id,
                    range: Range::EnumRef(*tgt_enum_id),
                    required: sd.required,
                    multivalued: false,
                }
            }
            SlotDerivationKind::EnumDerivation { src_slot_id: _, tgt_enum_id, mappings: _, default_val: _ } => {
                SlotDef {
                    id: sd.tgt_slot_id,
                    range: Range::EnumRef(*tgt_enum_id),
                    required: sd.required,
                    multivalued: false,
                }
            }
            SlotDerivationKind::CastSingleToList { src_slot_id } => {
                let s = lookup_slot(&src_class.slots, *src_slot_id);
                SlotDef {
                    id: sd.tgt_slot_id,
                    range: s.range,
                    required: sd.required,
                    multivalued: true,
                }
            }
            SlotDerivationKind::CastListToSingle { src_slot_id } => {
                let s = lookup_slot(&src_class.slots, *src_slot_id);
                SlotDef {
                    id: sd.tgt_slot_id,
                    range: s.range,
                    required: sd.required,
                    multivalued: false,
                }
            }
        };
        tgt_slots.push(new_slot);
        di = di + 1;
    }

    let tgt_class = ClassDef { id: cd.tgt_class_id, slots: tgt_slots };
    classes.push(tgt_class);

    let tgt_schema = Schema { classes, enums };

    proof {
        assert(tgt_schema@.classes[cd.tgt_class_id as int].slots =~=
            spec_target_class_slots(src_class@, *cd));
        assert(tgt_schema@.classes =~= src_schema@.classes.push(SpecClassDef {
            id: cd.tgt_class_id,
            slots: spec_target_class_slots(src_class@, *cd),
        }));
        assert(tgt_schema@.enums =~= combined_enums(src_schema@, *spec));
        assert(tgt_schema@ == spec_derive_schema(src_schema@, *spec));
        lemma_derive_schema_wf(src_schema@, *spec);
    }

    tgt_schema
}

/// Lemma: `spec_derive_schema(src_schema, spec)` is well-formed and monotonically
/// extends `src_schema`.
pub proof fn lemma_derive_schema_wf(src_schema: SpecSchema, spec: TransformationSpec)
    requires
        spec_wf(spec, src_schema),
    ensures
        schema_wf(spec_derive_schema(src_schema, spec)),
        schema_extends(src_schema, spec_derive_schema(src_schema, spec)),
{
    let cd = spec.class_derivation;
    let src_class = src_schema.classes[cd.src_class_id as int];
    let tgt_schema = spec_derive_schema(src_schema, spec);
    let tgt_class = tgt_schema.classes[cd.tgt_class_id as int];
    let copied_slots = spec_copied_slots(src_class.slots, cd.copy_directive, cd.slot_derivations@);

    assert(schema_extends(src_schema, tgt_schema));

    assert forall|i: int| 0 <= i < tgt_schema.enums.len() implies tgt_schema.enums[i].id == i by {
        if i < src_schema.enums.len() {
            assert(tgt_schema.enums[i] == src_schema.enums[i]);
        } else {
            let j = i - src_schema.enums.len();
            assert(tgt_schema.enums[i] == spec.target_enums@[j]@);
        }
    }

    lemma_copied_slots_props(src_class.slots, cd.copy_directive, cd.slot_derivations@);

    let ts = tgt_class.slots;
    assert(slots_unique(ts)) by {
        assert forall|a: int, b: int| 0 <= a < b < ts.len() implies ts[a].id != ts[b].id by {
            if b < copied_slots.len() {
                assert(ts[a] == copied_slots[a] && ts[b] == copied_slots[b]);
            } else if a < copied_slots.len() {
                let db = b - copied_slots.len();
                assert(ts[a] == copied_slots[a]);
                assert(ts[b].id == cd.slot_derivations@[db].tgt_slot_id);
                assert(!has_derivation_for_spec(cd.slot_derivations@, copied_slots[a].id));
                assert(ts[a].id != ts[b].id);
            } else {
                let da = a - copied_slots.len();
                let db = b - copied_slots.len();
                assert(ts[a].id == cd.slot_derivations@[da].tgt_slot_id);
                assert(ts[b].id == cd.slot_derivations@[db].tgt_slot_id);
            }
        }
    }

    assert forall|i: int| 0 <= i < ts.len() implies range_wf(ts[i].range, tgt_schema) by {
        if i < copied_slots.len() {
            let s = copied_slots[i];
            let idx = choose|k: int| 0 <= k < src_class.slots.len() && src_class.slots[k].id == s.id;
            lemma_unique_slot_get(src_class.slots, idx, s.id);
            assert(range_wf(src_class.slots[idx].range, src_schema));
        } else {
            let d = i - copied_slots.len();
            let sd = cd.slot_derivations@[d];
            assert(slot_derivation_wf(sd, src_schema, src_class, tgt_schema.enums));
            match sd.kind {
                SlotDerivationKind::PopulatedFrom { src_slot_id }
                | SlotDerivationKind::CastSingleToList { src_slot_id }
                | SlotDerivationKind::CastListToSingle { src_slot_id } => {
                    let idx = choose|k: int| 0 <= k < src_class.slots.len() && src_class.slots[k].id == src_slot_id;
                    lemma_unique_slot_get(src_class.slots, idx, src_slot_id);
                    assert(range_wf(src_class.slots[idx].range, src_schema));
                }
                _ => {}
            }
        }
    }

    assert forall|i: int| 0 <= i < tgt_schema.classes.len() implies
        tgt_schema.classes[i].id == i && class_wf(tgt_schema.classes[i], tgt_schema) by
    {
        if i < src_schema.classes.len() {
            assert(tgt_schema.classes[i] == src_schema.classes[i]);
            assert forall|j: int| 0 <= j < tgt_schema.classes[i].slots.len() implies
                range_wf(tgt_schema.classes[i].slots[j].range, tgt_schema) by
            {
                assert(range_wf(src_schema.classes[i].slots[j].range, src_schema));
            }
        }
    }
}

/// Pure spec for evaluating a single `SlotDerivation` on `src_fields`.
/// Returns `Some(val)` when a field should be emitted, or `None` when omitted.
pub open spec fn spec_eval_slot_derivation(
    sd: SlotDerivation,
    src_fields: Seq<SpecField>,
) -> Option<SpecVal> {
    match sd.kind {
        SlotDerivationKind::PopulatedFrom { src_slot_id } => {
            if has_field(src_fields, src_slot_id) {
                Some(get_field(src_fields, src_slot_id))
            } else {
                None
            }
        }
        SlotDerivationKind::ConstantValue { value, range: _ } => {
            Some(val_view(value))
        }
        SlotDerivationKind::ValueMapping { src_slot_id, tgt_enum_id: _, mappings, default_val } => {
            Some(spec_eval_mapping(
                if has_field(src_fields, src_slot_id) {
                    Some(get_field(src_fields, src_slot_id))
                } else {
                    None
                },
                mappings@,
                default_val,
            ))
        }
        SlotDerivationKind::EnumDerivation { src_slot_id, tgt_enum_id: _, mappings, default_val } => {
            Some(spec_eval_mapping(
                if has_field(src_fields, src_slot_id) {
                    Some(get_field(src_fields, src_slot_id))
                } else {
                    None
                },
                mappings@,
                default_val,
            ))
        }
        SlotDerivationKind::CastSingleToList { src_slot_id } => {
            if has_field(src_fields, src_slot_id) {
                Some(spec_cast_single_to_list(get_field(src_fields, src_slot_id)))
            } else {
                None
            }
        }
        SlotDerivationKind::CastListToSingle { src_slot_id } => {
            if has_field(src_fields, src_slot_id) {
                Some(spec_cast_list_to_single(get_field(src_fields, src_slot_id)))
            } else {
                Some(SpecVal::Null)
            }
        }
    }
}

/// Pure spec for copied fields (in `src_fields` order).
pub open spec fn spec_copied_fields(
    src_fields: Seq<SpecField>,
    dir: CopyDirective,
    derivs: Seq<SlotDerivation>,
) -> Seq<SpecField>
    decreases src_fields.len(),
{
    if src_fields.len() == 0 {
        Seq::empty()
    } else {
        let prefix = spec_copied_fields(src_fields.drop_last(), dir, derivs);
        let f = src_fields.last();
        if should_copy_spec(dir, f.slot_id) && !has_derivation_for_spec(derivs, f.slot_id) {
            prefix.push(f)
        } else {
            prefix
        }
    }
}

/// Pure spec for explicitly derived fields (in `derivs` order).
pub open spec fn spec_derived_fields(
    derivs: Seq<SlotDerivation>,
    src_fields: Seq<SpecField>,
) -> Seq<SpecField>
    decreases derivs.len(),
{
    if derivs.len() == 0 {
        Seq::empty()
    } else {
        let prefix = spec_derived_fields(derivs.drop_last(), src_fields);
        let sd = derivs.last();
        match spec_eval_slot_derivation(sd, src_fields) {
            Some(val) => prefix.push(SpecField { slot_id: sd.tgt_slot_id, value: val }),
            None => prefix,
        }
    }
}

/// Pure deterministic specification of `map_object`.
pub open spec fn spec_map_object(src_fields: Seq<SpecField>, spec: TransformationSpec) -> Seq<SpecField> {
    let cd = spec.class_derivation;
    spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@)
        + spec_derived_fields(cd.slot_derivations@, src_fields)
}

/// Lemma characterizing membership and uniqueness of `spec_copied_fields`.
proof fn lemma_copied_fields_props(
    src_fields: Seq<SpecField>,
    dir: CopyDirective,
    derivs: Seq<SlotDerivation>,
)
    requires
        fields_unique(src_fields),
    ensures
        fields_unique(spec_copied_fields(src_fields, dir, derivs)),
        forall|i: int| 0 <= i < spec_copied_fields(src_fields, dir, derivs).len() ==> {
            let f = #[trigger] spec_copied_fields(src_fields, dir, derivs)[i];
            &&& has_field(src_fields, f.slot_id)
            &&& get_field(src_fields, f.slot_id) == f.value
            &&& should_copy_spec(dir, f.slot_id)
            &&& !has_derivation_for_spec(derivs, f.slot_id)
        },
        forall|j: int| 0 <= j < src_fields.len()
            && should_copy_spec(dir, src_fields[j].slot_id)
            && !has_derivation_for_spec(derivs, src_fields[j].slot_id) ==>
            exists|i: int| 0 <= i < spec_copied_fields(src_fields, dir, derivs).len()
                && spec_copied_fields(src_fields, dir, derivs)[i] == #[trigger] src_fields[j],
    decreases src_fields.len(),
{
    if src_fields.len() > 0 {
        let init = src_fields.drop_last();
        let last = src_fields.last();
        assert(fields_unique(init)) by {
            assert forall|a: int, b: int| 0 <= a < b < init.len() implies init[a].slot_id != init[b].slot_id by {
                assert(init[a] == src_fields[a]);
                assert(init[b] == src_fields[b]);
            }
        }
        lemma_copied_fields_props(init, dir, derivs);
        let prev = spec_copied_fields(init, dir, derivs);
        let cur = spec_copied_fields(src_fields, dir, derivs);
        if should_copy_spec(dir, last.slot_id) && !has_derivation_for_spec(derivs, last.slot_id) {
            assert(cur == prev.push(last));
            assert forall|i: int| 0 <= i < prev.len() implies prev[i].slot_id != last.slot_id by {
                let k = choose|k: int| 0 <= k < init.len() && init[k].slot_id == prev[i].slot_id;
                assert(src_fields[k] == init[k]);
                assert(k < src_fields.len() - 1);
                assert(src_fields[k].slot_id != last.slot_id);
            }
            assert(fields_unique(cur));
            assert forall|i: int| 0 <= i < cur.len() implies {
                let f = #[trigger] cur[i];
                &&& has_field(src_fields, f.slot_id)
                &&& get_field(src_fields, f.slot_id) == f.value
                &&& should_copy_spec(dir, f.slot_id)
                &&& !has_derivation_for_spec(derivs, f.slot_id)
            } by {
                if i < prev.len() {
                    let k = choose|k: int| 0 <= k < init.len() && init[k].slot_id == prev[i].slot_id;
                    assert(src_fields[k] == init[k]);
                    lemma_unique_field_get(src_fields, k, prev[i].slot_id);
                    lemma_unique_field_get(init, k, prev[i].slot_id);
                } else {
                    lemma_unique_field_get(src_fields, src_fields.len() - 1, last.slot_id);
                }
            }
            assert forall|j: int| 0 <= j < src_fields.len()
                && should_copy_spec(dir, src_fields[j].slot_id)
                && !has_derivation_for_spec(derivs, src_fields[j].slot_id) implies
                exists|i: int| 0 <= i < cur.len() && cur[i] == #[trigger] src_fields[j] by
            {
                if j < init.len() {
                    assert(init[j] == src_fields[j]);
                    let i = choose|i: int| 0 <= i < prev.len() && prev[i] == init[j];
                    assert(cur[i] == prev[i]);
                } else {
                    assert(j == src_fields.len() - 1);
                    assert(cur[prev.len() as int] == last);
                }
            }
        } else {
            assert(cur == prev);
            assert forall|i: int| 0 <= i < cur.len() implies {
                let f = #[trigger] cur[i];
                &&& has_field(src_fields, f.slot_id)
                &&& get_field(src_fields, f.slot_id) == f.value
                &&& should_copy_spec(dir, f.slot_id)
                &&& !has_derivation_for_spec(derivs, f.slot_id)
            } by {
                let k = choose|k: int| 0 <= k < init.len() && init[k].slot_id == prev[i].slot_id;
                assert(src_fields[k] == init[k]);
                lemma_unique_field_get(src_fields, k, prev[i].slot_id);
                lemma_unique_field_get(init, k, prev[i].slot_id);
            }
            assert forall|j: int| 0 <= j < src_fields.len()
                && should_copy_spec(dir, src_fields[j].slot_id)
                && !has_derivation_for_spec(derivs, src_fields[j].slot_id) implies
                exists|i: int| 0 <= i < cur.len() && cur[i] == #[trigger] src_fields[j] by
            {
                assert(j < init.len());
                assert(init[j] == src_fields[j]);
            }
        }
    }
}

/// Lemma: every field in `spec_derived_fields` corresponds to a derivation in `derivs`,
/// and if `derivs` have unique `tgt_slot_id`s, `spec_derived_fields` has `fields_unique`.
proof fn lemma_derived_fields_props(
    derivs: Seq<SlotDerivation>,
    src_fields: Seq<SpecField>,
)
    requires
        forall|a: int, b: int| 0 <= a < b < derivs.len() ==>
            derivs[a].tgt_slot_id != derivs[b].tgt_slot_id,
    ensures
        fields_unique(spec_derived_fields(derivs, src_fields)),
        forall|i: int| 0 <= i < spec_derived_fields(derivs, src_fields).len() ==> {
            let f = #[trigger] spec_derived_fields(derivs, src_fields)[i];
            exists|d: int| 0 <= d < derivs.len() &&
                derivs[d].tgt_slot_id == f.slot_id &&
                spec_eval_slot_derivation(derivs[d], src_fields) == Some(f.value)
        },
        forall|d: int| 0 <= d < derivs.len() && spec_eval_slot_derivation(#[trigger] derivs[d], src_fields).is_some() ==>
            exists|i: int| 0 <= i < spec_derived_fields(derivs, src_fields).len() &&
                spec_derived_fields(derivs, src_fields)[i].slot_id == derivs[d].tgt_slot_id &&
                spec_derived_fields(derivs, src_fields)[i].value ==
                    spec_eval_slot_derivation(derivs[d], src_fields).unwrap(),
    decreases derivs.len(),
{
    if derivs.len() > 0 {
        let init = derivs.drop_last();
        let last = derivs.last();
        assert forall|a: int, b: int| 0 <= a < b < init.len() implies
            init[a].tgt_slot_id != init[b].tgt_slot_id by
        {
            assert(init[a] == derivs[a]);
            assert(init[b] == derivs[b]);
        }
        lemma_derived_fields_props(init, src_fields);
        let prev = spec_derived_fields(init, src_fields);
        let cur = spec_derived_fields(derivs, src_fields);
        match spec_eval_slot_derivation(last, src_fields) {
            Some(val) => {
                assert(cur == prev.push(SpecField { slot_id: last.tgt_slot_id, value: val }));
                assert forall|i: int| 0 <= i < prev.len() implies prev[i].slot_id != last.tgt_slot_id by {
                    let d = choose|d: int| 0 <= d < init.len() && init[d].tgt_slot_id == prev[i].slot_id;
                    assert(derivs[d] == init[d]);
                    assert(d < derivs.len() - 1);
                    assert(derivs[d].tgt_slot_id != last.tgt_slot_id);
                }
                assert(fields_unique(cur));
                assert forall|i: int| 0 <= i < cur.len() implies {
                    let f = #[trigger] cur[i];
                    exists|d: int| 0 <= d < derivs.len() &&
                        derivs[d].tgt_slot_id == f.slot_id &&
                        spec_eval_slot_derivation(derivs[d], src_fields) == Some(f.value)
                } by
                {
                    if i < prev.len() {
                        let d = choose|d: int| 0 <= d < init.len() &&
                            init[d].tgt_slot_id == prev[i].slot_id &&
                            spec_eval_slot_derivation(init[d], src_fields) == Some(prev[i].value);
                        assert(derivs[d] == init[d]);
                        assert(cur[i] == prev[i]);
                    } else {
                        assert(derivs[derivs.len() - 1] == last);
                    }
                }
                assert forall|d: int| 0 <= d < derivs.len() &&
                    spec_eval_slot_derivation(#[trigger] derivs[d], src_fields).is_some() implies
                    exists|i: int| 0 <= i < cur.len() &&
                        cur[i].slot_id == derivs[d].tgt_slot_id &&
                        cur[i].value == spec_eval_slot_derivation(derivs[d], src_fields).unwrap() by
                {
                    if d < init.len() {
                        assert(init[d] == derivs[d]);
                        let i = choose|i: int| 0 <= i < prev.len() &&
                            prev[i].slot_id == init[d].tgt_slot_id &&
                            prev[i].value == spec_eval_slot_derivation(init[d], src_fields).unwrap();
                        assert(cur[i] == prev[i]);
                    } else {
                        assert(d == derivs.len() - 1);
                        assert(cur[prev.len() as int].slot_id == last.tgt_slot_id);
                    }
                }
            }
            None => {
                assert(cur == prev);
                assert forall|i: int| 0 <= i < cur.len() implies {
                    let f = #[trigger] cur[i];
                    exists|d: int| 0 <= d < derivs.len() &&
                        derivs[d].tgt_slot_id == f.slot_id &&
                        spec_eval_slot_derivation(derivs[d], src_fields) == Some(f.value)
                } by
                {
                    let d = choose|d: int| 0 <= d < init.len() &&
                        init[d].tgt_slot_id == prev[i].slot_id &&
                        spec_eval_slot_derivation(init[d], src_fields) == Some(prev[i].value);
                    assert(derivs[d] == init[d]);
                }
                assert forall|d: int| 0 <= d < derivs.len() &&
                    spec_eval_slot_derivation(#[trigger] derivs[d], src_fields).is_some() implies
                    exists|i: int| 0 <= i < cur.len() &&
                        cur[i].slot_id == derivs[d].tgt_slot_id &&
                        cur[i].value == spec_eval_slot_derivation(derivs[d], src_fields).unwrap() by
                {
                    assert(d < init.len());
                    assert(init[d] == derivs[d]);
                }
            }
        }
    }
}

/// Core soundness lemma for a single `SlotDerivation`.
proof fn lemma_slot_derivation_conforms(
    sd: SlotDerivation,
    src_fields: Seq<SpecField>,
    src_schema: SpecSchema,
    src_class: SpecClassDef,
    tgt_schema: SpecSchema,
)
    requires
        schema_wf(src_schema),
        schema_wf(tgt_schema),
        schema_extends(src_schema, tgt_schema),
        class_wf(src_class, src_schema),
        conforms_obj(src_fields, src_class, src_schema),
        slot_derivation_wf(sd, src_schema, src_class, tgt_schema.enums),
    ensures
        match spec_eval_slot_derivation(sd, src_fields) {
            Some(v) => conforms_val(v, derived_slot_def_spec(sd, src_class), tgt_schema),
            None => !derived_slot_def_spec(sd, src_class).required,
        },
{
    let tgt_slot = derived_slot_def_spec(sd, src_class);
    match sd.kind {
        SlotDerivationKind::PopulatedFrom { src_slot_id } => {
            let src_slot = get_slot(src_class.slots, src_slot_id);
            let sidx = choose|k: int| 0 <= k < src_class.slots.len() && src_class.slots[k].id == src_slot_id;
            lemma_unique_slot_get(src_class.slots, sidx, src_slot_id);
            if has_field(src_fields, src_slot_id) {
                let fidx = choose|i: int| 0 <= i < src_fields.len() && src_fields[i].slot_id == src_slot_id;
                lemma_unique_field_get(src_fields, fidx, src_slot_id);
                let s2 = choose|s: int| 0 <= s < src_class.slots.len() &&
                    src_class.slots[s].id == src_fields[fidx].slot_id &&
                    conforms_val(src_fields[fidx].value, src_class.slots[s], src_schema);
                lemma_unique_slot_get(src_class.slots, s2, src_slot_id);
                let v = get_field(src_fields, src_slot_id);
                assert(conforms_val(v, src_slot, src_schema));
                lemma_conforms_val_extends(v, src_slot, src_schema, tgt_schema);
                match v {
                    SpecVal::Null => {
                        assert(!src_slot.required);
                        assert(!sd.required);
                    }
                    _ => {}
                }
                assert(conforms_val(v, tgt_slot, tgt_schema));
            } else {
                if sd.required {
                    assert(src_slot.required);
                    let fidx = choose|i: int| 0 <= i < src_fields.len() && src_fields[i].slot_id == src_slot.id;
                    assert(has_field(src_fields, src_slot_id));
                }
            }
        }
        SlotDerivationKind::ConstantValue { value, range } => {
            let vv = val_view(value);
            match vv {
                SpecVal::Null => {
                    assert(!sd.required);
                }
                SpecVal::Str(_) | SpecVal::Int(_) | SpecVal::Bool(_) | SpecVal::Float(_) => {}
                SpecVal::EnumVal(sym) => {
                    match range {
                        Range::EnumRef(eid) => {
                            assert(enum_has_value(tgt_schema.enums[eid as int], sym));
                        }
                        _ => {}
                    }
                }
                SpecVal::List(_) => {}
                SpecVal::Obj(fields) => {
                    match range {
                        Range::ClassRef(cid) => {
                            assert(tgt_schema.classes[cid as int] == src_schema.classes[cid as int]);
                            lemma_conforms_obj_extends(fields, src_schema.classes[cid as int], src_schema, tgt_schema);
                        }
                        _ => {}
                    }
                }
            }
            assert(conforms_val(vv, tgt_slot, tgt_schema));
        }
        SlotDerivationKind::ValueMapping { src_slot_id, tgt_enum_id, mappings, default_val } => {
            let tgt_enum = tgt_schema.enums[tgt_enum_id as int];
            let src_val = if has_field(src_fields, src_slot_id) {
                Some(get_field(src_fields, src_slot_id))
            } else {
                None
            };
            match src_val {
                Some(SpecVal::Str(sym)) => {
                    if lookup_mapping_spec(mappings@, sym).is_some() {
                        lemma_lookup_mapping_in_targets(mappings@, sym, tgt_enum);
                    }
                }
                Some(SpecVal::EnumVal(sym)) => {
                    if lookup_mapping_spec(mappings@, sym).is_some() {
                        lemma_lookup_mapping_in_targets(mappings@, sym, tgt_enum);
                    }
                }
                _ => {}
            }
            let out = spec_eval_mapping(src_val, mappings@, default_val);
            assert(conforms_val(out, tgt_slot, tgt_schema));
        }
        SlotDerivationKind::EnumDerivation { src_slot_id, tgt_enum_id, mappings, default_val } => {
            let tgt_enum = tgt_schema.enums[tgt_enum_id as int];
            let src_slot = get_slot(src_class.slots, src_slot_id);
            let sidx = choose|k: int| 0 <= k < src_class.slots.len() && src_class.slots[k].id == src_slot_id;
            lemma_unique_slot_get(src_class.slots, sidx, src_slot_id);
            let src_val = if has_field(src_fields, src_slot_id) {
                Some(get_field(src_fields, src_slot_id))
            } else {
                None
            };
            match src_val {
                Some(SpecVal::Str(sym)) => {
                    if lookup_mapping_spec(mappings@, sym).is_some() {
                        lemma_lookup_mapping_in_targets(mappings@, sym, tgt_enum);
                    }
                }
                Some(SpecVal::EnumVal(sym)) => {
                    if lookup_mapping_spec(mappings@, sym).is_some() {
                        lemma_lookup_mapping_in_targets(mappings@, sym, tgt_enum);
                    }
                }
                _ => {}
            }
            if sd.required && default_val.is_none() {
                match src_slot.range {
                    Range::EnumRef(src_eid) => {
                        let src_enum = src_schema.enums[src_eid as int];
                        assert(src_slot.required);
                        let fidx = choose|i: int| 0 <= i < src_fields.len() && src_fields[i].slot_id == src_slot_id;
                        lemma_unique_field_get(src_fields, fidx, src_slot_id);
                        let s2 = choose|s: int| 0 <= s < src_class.slots.len() &&
                            src_class.slots[s].id == src_fields[fidx].slot_id &&
                            conforms_val(src_fields[fidx].value, src_class.slots[s], src_schema);
                        lemma_unique_slot_get(src_class.slots, s2, src_slot_id);
                        let v = get_field(src_fields, src_slot_id);
                        assert(conforms_val(v, src_slot, src_schema));
                        match v {
                            SpecVal::EnumVal(sym) => {
                                assert(enum_has_value(src_enum, sym));
                                let pvi = choose|p: int| 0 <= p < src_enum.permissible_values.len() &&
                                    src_enum.permissible_values[p] == sym;
                                let mj = choose|j: int| 0 <= j < mappings@.len() &&
                                    mappings@[j].src_val == src_enum.permissible_values[pvi];
                                lemma_lookup_mapping_some(mappings@, sym, mj);
                                lemma_lookup_mapping_in_targets(mappings@, sym, tgt_enum);
                            }
                            _ => {
                                assert(false);
                            }
                        }
                    }
                    _ => {
                        assert(false);
                    }
                }
            }
            let out = spec_eval_mapping(src_val, mappings@, default_val);
            assert(conforms_val(out, tgt_slot, tgt_schema));
        }
        SlotDerivationKind::CastSingleToList { src_slot_id } => {
            let src_slot = get_slot(src_class.slots, src_slot_id);
            let sidx = choose|k: int| 0 <= k < src_class.slots.len() && src_class.slots[k].id == src_slot_id;
            lemma_unique_slot_get(src_class.slots, sidx, src_slot_id);
            if has_field(src_fields, src_slot_id) {
                let fidx = choose|i: int| 0 <= i < src_fields.len() && src_fields[i].slot_id == src_slot_id;
                lemma_unique_field_get(src_fields, fidx, src_slot_id);
                let s2 = choose|s: int| 0 <= s < src_class.slots.len() &&
                    src_class.slots[s].id == src_fields[fidx].slot_id &&
                    conforms_val(src_fields[fidx].value, src_class.slots[s], src_schema);
                lemma_unique_slot_get(src_class.slots, s2, src_slot_id);
                let v = get_field(src_fields, src_slot_id);
                assert(conforms_val(v, src_slot, src_schema));
                match v {
                    SpecVal::Null => {
                        assert(!src_slot.required);
                        assert(!sd.required);
                        assert(conforms_val(SpecVal::Null, tgt_slot, tgt_schema));
                    }
                    SpecVal::List(_) => {
                        assert(false);
                    }
                    _ => {
                        assert(conforms_scalar(v, src_slot.range, src_schema));
                        lemma_conforms_scalar_extends(v, src_slot.range, src_schema, tgt_schema);
                        let res = spec_cast_single_to_list(v);
                        assert(conforms_val(res, tgt_slot, tgt_schema));
                    }
                }
            } else {
                if sd.required {
                    assert(src_slot.required);
                    let fidx = choose|i: int| 0 <= i < src_fields.len() && src_fields[i].slot_id == src_slot.id;
                    assert(has_field(src_fields, src_slot_id));
                }
            }
        }
        SlotDerivationKind::CastListToSingle { src_slot_id } => {
            let src_slot = get_slot(src_class.slots, src_slot_id);
            let sidx = choose|k: int| 0 <= k < src_class.slots.len() && src_class.slots[k].id == src_slot_id;
            lemma_unique_slot_get(src_class.slots, sidx, src_slot_id);
            if has_field(src_fields, src_slot_id) {
                let fidx = choose|i: int| 0 <= i < src_fields.len() && src_fields[i].slot_id == src_slot_id;
                lemma_unique_field_get(src_fields, fidx, src_slot_id);
                let s2 = choose|s: int| 0 <= s < src_class.slots.len() &&
                    src_class.slots[s].id == src_fields[fidx].slot_id &&
                    conforms_val(src_fields[fidx].value, src_class.slots[s], src_schema);
                lemma_unique_slot_get(src_class.slots, s2, src_slot_id);
                let v = get_field(src_fields, src_slot_id);
                assert(conforms_val(v, src_slot, src_schema));
                match v {
                    SpecVal::List(items) => {
                        if items.len() > 0 {
                            assert(conforms_scalar(items[0], src_slot.range, src_schema));
                            lemma_conforms_scalar_extends(items[0], src_slot.range, src_schema, tgt_schema);
                            match items[0] {
                                SpecVal::Null | SpecVal::List(_) => {
                                    assert(false);
                                }
                                _ => {
                                    assert(conforms_val(items[0], tgt_slot, tgt_schema));
                                }
                            }
                        } else {
                            assert(conforms_val(SpecVal::Null, tgt_slot, tgt_schema));
                        }
                    }
                    _ => {
                        assert(conforms_val(SpecVal::Null, tgt_slot, tgt_schema));
                    }
                }
            } else {
                assert(conforms_val(SpecVal::Null, tgt_slot, tgt_schema));
            }
        }
    }
}

/// Verified exec implementation of `map_object`.
///
/// Transforms a source object `src` according to `spec`, producing a target
/// object whose view equals `spec_map_object(fields_view(src@), *spec)`.
pub fn map_object(
    src: &Vec<Field>,
    spec: &TransformationSpec,
) -> (tgt: Vec<Field>)
    requires
        fields_unique(fields_view(src@)),
        forall|a: int, b: int| 0 <= a < b < spec.class_derivation.slot_derivations@.len() ==>
            spec.class_derivation.slot_derivations@[a].tgt_slot_id !=
            spec.class_derivation.slot_derivations@[b].tgt_slot_id,
    ensures
        fields_view(tgt@) == spec_map_object(fields_view(src@), *spec),
        fields_unique(fields_view(tgt@)),
{
    let cd = &spec.class_derivation;
    let mut out: Vec<Field> = Vec::new();

    // 1. Copy source fields allowed by copy_directive and not overridden
    let mut fi: usize = 0;
    while fi < src.len()
        invariant
            fi <= src.len(),
            fields_view(out@) == spec_copied_fields(
                fields_view(src@).take(fi as int),
                cd.copy_directive,
                cd.slot_derivations@,
            ),
        decreases src.len() - fi,
    {
        let f = &src[fi];
        let copy = should_copy(&cd.copy_directive, f.slot_id);
        let overridden = has_derivation_for(&cd.slot_derivations, f.slot_id);
        proof {
            let next_take = fields_view(src@).take((fi + 1) as int);
            assert(next_take.drop_last() =~= fields_view(src@).take(fi as int));
            assert(next_take.last() == f@);
        }
        if copy && !overridden {
            let cloned = clone_val(&f.value);
            let ghost prev_out = fields_view(out@);
            out.push(Field { slot_id: f.slot_id, value: cloned });
            proof {
                assert(fields_view(out@) =~= prev_out.push(f@));
            }
        }
        fi = fi + 1;
    }
    proof {
        assert(fields_view(src@).take(fields_view(src@).len() as int) =~= fields_view(src@));
    }
    let ghost copied_out = fields_view(out@);

    // 2. Apply explicit slot derivations
    let mut di: usize = 0;
    while di < cd.slot_derivations.len()
        invariant
            fields_unique(fields_view(src@)),
            di <= cd.slot_derivations.len(),
            fields_view(out@) == copied_out + spec_derived_fields(
                cd.slot_derivations@.take(di as int),
                fields_view(src@),
            ),
        decreases cd.slot_derivations.len() - di,
    {
        let sd = &cd.slot_derivations[di];
        let val_opt: Option<Val> = match &sd.kind {
            SlotDerivationKind::PopulatedFrom { src_slot_id } => {
                match lookup_field(src, *src_slot_id) {
                    Some(idx) => Some(clone_val(&src[idx].value)),
                    None => None,
                }
            }
            SlotDerivationKind::ConstantValue { value, range: _ } => {
                Some(clone_val(value))
            }
            SlotDerivationKind::ValueMapping { src_slot_id, tgt_enum_id: _, mappings, default_val } => {
                Some(exec_eval_mapping(src, *src_slot_id, mappings, *default_val))
            }
            SlotDerivationKind::EnumDerivation { src_slot_id, tgt_enum_id: _, mappings, default_val } => {
                Some(exec_eval_mapping(src, *src_slot_id, mappings, *default_val))
            }
            SlotDerivationKind::CastSingleToList { src_slot_id } => {
                match lookup_field(src, *src_slot_id) {
                    Some(idx) => Some(exec_cast_single_to_list(&src[idx].value)),
                    None => None,
                }
            }
            SlotDerivationKind::CastListToSingle { src_slot_id } => {
                match lookup_field(src, *src_slot_id) {
                    Some(idx) => Some(exec_cast_list_to_single(&src[idx].value)),
                    None => Some(Val::Null),
                }
            }
        };
        proof {
            let next_take = cd.slot_derivations@.take((di + 1) as int);
            assert(next_take.drop_last() =~= cd.slot_derivations@.take(di as int));
            assert(next_take.last() == *sd);
        }
        match val_opt {
            Some(v) => {
                let ghost prev_out = fields_view(out@);
                let ghost vv = val_view(v);
                assert(spec_eval_slot_derivation(*sd, fields_view(src@)) == Some(vv));
                out.push(Field { slot_id: sd.tgt_slot_id, value: v });
                proof {
                    assert(fields_view(out@) =~= prev_out.push(SpecField { slot_id: sd.tgt_slot_id, value: vv }));
                    let prev_der = spec_derived_fields(cd.slot_derivations@.take(di as int), fields_view(src@));
                    let next_der = spec_derived_fields(cd.slot_derivations@.take((di + 1) as int), fields_view(src@));
                    assert(next_der == prev_der.push(SpecField { slot_id: sd.tgt_slot_id, value: vv }));
                    assert(fields_view(out@) =~= copied_out + next_der);
                }
            }
            None => {
                proof {
                    assert(spec_eval_slot_derivation(*sd, fields_view(src@)).is_none());
                }
            }
        }
        di = di + 1;
    }

    proof {
        assert(cd.slot_derivations@.take(cd.slot_derivations@.len() as int) =~= cd.slot_derivations@);
        assert(fields_view(out@) =~= spec_map_object(fields_view(src@), *spec));
        lemma_copied_fields_props(fields_view(src@), cd.copy_directive, cd.slot_derivations@);
        lemma_derived_fields_props(cd.slot_derivations@, fields_view(src@));
        let derived_out = spec_derived_fields(cd.slot_derivations@, fields_view(src@));
        let fout = fields_view(out@);
        assert(fields_unique(fout)) by {
            assert forall|a: int, b: int| 0 <= a < b < fout.len() implies fout[a].slot_id != fout[b].slot_id by {
                if b < copied_out.len() {
                    assert(fout[a] == copied_out[a] && fout[b] == copied_out[b]);
                } else if a < copied_out.len() {
                    let db = b - copied_out.len();
                    assert(fout[a] == copied_out[a]);
                    assert(fout[b] == derived_out[db]);
                    let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                        cd.slot_derivations@[d].tgt_slot_id == derived_out[db].slot_id;
                    assert(!has_derivation_for_spec(cd.slot_derivations@, copied_out[a].slot_id));
                    assert(fout[a].slot_id != fout[b].slot_id);
                } else {
                    let da = a - copied_out.len();
                    let db = b - copied_out.len();
                    assert(fout[a] == derived_out[da] && fout[b] == derived_out[db]);
                }
            }
        }
    }

    out
}

// ============================================================================
// Section 6: Machine-Checked Theorems
// ============================================================================

/// Helper 1 for Theorem 1: output fields of `spec_map_object` have unique slot IDs.
proof fn lemma_soundness_unique(
    src_schema: SpecSchema,
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
)
    requires
        spec_wf(spec, src_schema),
        fields_unique(src_fields),
    ensures
        fields_unique(spec_map_object(src_fields, spec)),
{
    let cd = spec.class_derivation;
    let copied_fields = spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@);
    let derived_fields = spec_derived_fields(cd.slot_derivations@, src_fields);
    let tgt_fields = spec_map_object(src_fields, spec);

    lemma_copied_fields_props(src_fields, cd.copy_directive, cd.slot_derivations@);
    lemma_derived_fields_props(cd.slot_derivations@, src_fields);

    assert forall|a: int, b: int| 0 <= a < b < tgt_fields.len() implies
        tgt_fields[a].slot_id != tgt_fields[b].slot_id by
    {
        if b < copied_fields.len() {
            assert(tgt_fields[a] == copied_fields[a] && tgt_fields[b] == copied_fields[b]);
        } else if a < copied_fields.len() {
            let db = b - copied_fields.len();
            assert(tgt_fields[a] == copied_fields[a]);
            assert(tgt_fields[b] == derived_fields[db]);
            let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                cd.slot_derivations@[d].tgt_slot_id == derived_fields[db].slot_id;
            assert(!has_derivation_for_spec(cd.slot_derivations@, copied_fields[a].slot_id));
        } else {
            let da = a - copied_fields.len();
            let db = b - copied_fields.len();
            assert(tgt_fields[a] == derived_fields[da] && tgt_fields[b] == derived_fields[db]);
        }
    }
}

/// Helper 2 for Theorem 1: every field emitted by `spec_map_object` matches a
/// slot in `tgt_class` and conforms to it in `tgt_schema`.
proof fn lemma_soundness_fields_conform(
    src_schema: SpecSchema,
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
)
    requires
        spec_wf(spec, src_schema),
        conforms_obj(
            src_fields,
            src_schema.classes[spec.class_derivation.src_class_id as int],
            src_schema,
        ),
    ensures
        forall|i: int| 0 <= i < spec_map_object(src_fields, spec).len() ==> {
            let tf = #[trigger] spec_map_object(src_fields, spec)[i];
            let tgt_schema = spec_derive_schema(src_schema, spec);
            let tgt_class = tgt_schema.classes[spec.class_derivation.tgt_class_id as int];
            exists|s: int| 0 <= s < tgt_class.slots.len() &&
                tgt_class.slots[s].id == tf.slot_id &&
                conforms_val(tf.value, tgt_class.slots[s], tgt_schema)
        },
{
    let cd = spec.class_derivation;
    let src_class = src_schema.classes[cd.src_class_id as int];
    let tgt_schema = spec_derive_schema(src_schema, spec);
    let tgt_class = tgt_schema.classes[cd.tgt_class_id as int];
    let copied_slots = spec_copied_slots(src_class.slots, cd.copy_directive, cd.slot_derivations@);
    let derived_slots = spec_derived_slots(cd.slot_derivations@, src_class);
    let copied_fields = spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@);
    let derived_fields = spec_derived_fields(cd.slot_derivations@, src_fields);
    let tgt_fields = spec_map_object(src_fields, spec);

    lemma_derive_schema_wf(src_schema, spec);
    lemma_copied_slots_props(src_class.slots, cd.copy_directive, cd.slot_derivations@);
    lemma_copied_fields_props(src_fields, cd.copy_directive, cd.slot_derivations@);
    lemma_derived_fields_props(cd.slot_derivations@, src_fields);

    assert forall|i: int| 0 <= i < tgt_fields.len() implies {
        let tf = #[trigger] tgt_fields[i];
        exists|s: int| 0 <= s < tgt_class.slots.len() &&
            tgt_class.slots[s].id == tf.slot_id &&
            conforms_val(tf.value, tgt_class.slots[s], tgt_schema)
    } by
    {
        if i < copied_fields.len() {
            let f = copied_fields[i];
            let fidx = choose|k: int| 0 <= k < src_fields.len() && src_fields[k].slot_id == f.slot_id;
            lemma_unique_field_get(src_fields, fidx, f.slot_id);
            let s_src = choose|s: int| 0 <= s < src_class.slots.len() &&
                src_class.slots[s].id == src_fields[fidx].slot_id &&
                conforms_val(src_fields[fidx].value, src_class.slots[s], src_schema);
            let cs_idx = choose|c: int| 0 <= c < copied_slots.len() &&
                copied_slots[c] == src_class.slots[s_src];
            assert(tgt_class.slots[cs_idx] == copied_slots[cs_idx]);
            lemma_conforms_val_extends(f.value, src_class.slots[s_src], src_schema, tgt_schema);
            assert(tgt_class.slots[cs_idx].id == tgt_fields[i].slot_id);
            assert(conforms_val(tgt_fields[i].value, tgt_class.slots[cs_idx], tgt_schema));
        } else {
            let di = i - copied_fields.len();
            let f = derived_fields[di];
            let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                cd.slot_derivations@[d].tgt_slot_id == f.slot_id &&
                spec_eval_slot_derivation(cd.slot_derivations@[d], src_fields) == Some(f.value);
            let sd = cd.slot_derivations@[d];
            lemma_slot_derivation_conforms(sd, src_fields, src_schema, src_class, tgt_schema);
            let ts_idx = copied_slots.len() + d;
            assert(tgt_class.slots[ts_idx] == derived_slots[d]);
            assert(tgt_class.slots[ts_idx] == derived_slot_def_spec(sd, src_class));
            assert(tgt_class.slots[ts_idx].id == tgt_fields[i].slot_id);
            assert(conforms_val(tgt_fields[i].value, tgt_class.slots[ts_idx], tgt_schema));
        }
    }
}

/// Helper 3 for Theorem 1: every required slot in `tgt_class` is present in `spec_map_object`.
proof fn lemma_soundness_required_present(
    src_schema: SpecSchema,
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
)
    requires
        spec_wf(spec, src_schema),
        conforms_obj(
            src_fields,
            src_schema.classes[spec.class_derivation.src_class_id as int],
            src_schema,
        ),
    ensures
        forall|s: int|
            0 <= s < spec_derive_schema(src_schema, spec).classes[spec.class_derivation.tgt_class_id as int].slots.len()
            && spec_derive_schema(src_schema, spec).classes[spec.class_derivation.tgt_class_id as int].slots[s].required ==> {
                let slot = #[trigger] spec_derive_schema(src_schema, spec).classes[spec.class_derivation.tgt_class_id as int].slots[s];
                exists|i: int| 0 <= i < spec_map_object(src_fields, spec).len() &&
                    spec_map_object(src_fields, spec)[i].slot_id == slot.id
            },
{
    let cd = spec.class_derivation;
    let src_class = src_schema.classes[cd.src_class_id as int];
    let tgt_schema = spec_derive_schema(src_schema, spec);
    let tgt_class = tgt_schema.classes[cd.tgt_class_id as int];
    let copied_slots = spec_copied_slots(src_class.slots, cd.copy_directive, cd.slot_derivations@);
    let copied_fields = spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@);
    let derived_fields = spec_derived_fields(cd.slot_derivations@, src_fields);
    let tgt_fields = spec_map_object(src_fields, spec);

    lemma_derive_schema_wf(src_schema, spec);
    lemma_copied_slots_props(src_class.slots, cd.copy_directive, cd.slot_derivations@);
    lemma_copied_fields_props(src_fields, cd.copy_directive, cd.slot_derivations@);
    lemma_derived_fields_props(cd.slot_derivations@, src_fields);

    assert forall|s: int| 0 <= s < tgt_class.slots.len() && tgt_class.slots[s].required implies {
        let slot = #[trigger] tgt_class.slots[s];
        exists|i: int| 0 <= i < tgt_fields.len() && tgt_fields[i].slot_id == slot.id
    } by
    {
        if s < copied_slots.len() {
            let slot = copied_slots[s];
            let s_src = choose|k: int| 0 <= k < src_class.slots.len() && src_class.slots[k].id == slot.id;
            lemma_unique_slot_get(src_class.slots, s_src, slot.id);
            assert(src_class.slots[s_src] == slot);
            let f_src = choose|j: int| 0 <= j < src_fields.len() && src_fields[j].slot_id == slot.id;
            let cf_idx = choose|c: int| 0 <= c < copied_fields.len() && copied_fields[c] == src_fields[f_src];
            assert(tgt_fields[cf_idx] == copied_fields[cf_idx]);
            assert(tgt_fields[cf_idx].slot_id == slot.id);
        } else {
            let d = s - copied_slots.len();
            let sd = cd.slot_derivations@[d];
            assert(tgt_class.slots[s] == derived_slot_def_spec(sd, src_class));
            lemma_slot_derivation_conforms(sd, src_fields, src_schema, src_class, tgt_schema);
            assert(spec_eval_slot_derivation(sd, src_fields).is_some());
            let df_idx = choose|k: int| 0 <= k < derived_fields.len() &&
                derived_fields[k].slot_id == sd.tgt_slot_id;
            let tf_idx = copied_fields.len() + df_idx;
            assert(tgt_fields[tf_idx] == derived_fields[df_idx]);
            assert(tgt_fields[tf_idx].slot_id == tgt_class.slots[s].id);
        }
    }
}

/// **Theorem 1: Type Soundness / Preservation (`derive_schema_map_object_soundness`)**
///
/// If `src` conforms to `src_class` in `src_schema` and `spec` is well-formed
/// against `src_schema`, then `map_object(src, spec)` conforms to `tgt_class`
/// in `derive_schema(src_schema, spec)`.
pub proof fn derive_schema_map_object_soundness(
    src_schema: SpecSchema,
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
)
    requires
        spec_wf(spec, src_schema),
        conforms_obj(
            src_fields,
            src_schema.classes[spec.class_derivation.src_class_id as int],
            src_schema,
        ),
    ensures
        conforms_obj(
            spec_map_object(src_fields, spec),
            spec_derive_schema(src_schema, spec).classes[spec.class_derivation.tgt_class_id as int],
            spec_derive_schema(src_schema, spec),
        ),
{
    lemma_soundness_unique(src_schema, spec, src_fields);
    lemma_soundness_fields_conform(src_schema, spec, src_fields);
    lemma_soundness_required_present(src_schema, spec, src_fields);
}

/// End-to-end verified exec pipeline combining `derive_schema` and `map_object`.
pub fn transform_and_verify(
    src_schema: &Schema,
    spec: &TransformationSpec,
    src_fields: &Vec<Field>,
) -> (res: (Schema, Vec<Field>))
    requires
        spec_wf(*spec, src_schema@),
        conforms_obj(
            fields_view(src_fields@),
            src_schema@.classes[spec.class_derivation.src_class_id as int],
            src_schema@,
        ),
    ensures
        schema_wf(res.0@),
        conforms_obj(
            fields_view(res.1@),
            res.0@.classes[spec.class_derivation.tgt_class_id as int],
            res.0@,
        ),
{
    let tgt_schema = derive_schema(src_schema, spec);
    let tgt_fields = map_object(src_fields, spec);
    proof {
        derive_schema_map_object_soundness(src_schema@, *spec, fields_view(src_fields@));
    }
    (tgt_schema, tgt_fields)
}

/// **Theorem 2a: `CopyDirective::ExcludeAll` Soundness**
/// Under `ExcludeAll`, no non-derived slot ever appears in `map_object` output.
pub proof fn copy_directive_exclude_all_sound(
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
    slot_id: usize,
)
    requires
        fields_unique(src_fields),
        spec.class_derivation.copy_directive == CopyDirective::ExcludeAll,
        forall|a: int, b: int| 0 <= a < b < spec.class_derivation.slot_derivations@.len() ==>
            spec.class_derivation.slot_derivations@[a].tgt_slot_id !=
            spec.class_derivation.slot_derivations@[b].tgt_slot_id,
        !has_derivation_for_spec(spec.class_derivation.slot_derivations@, slot_id),
    ensures
        !has_field(spec_map_object(src_fields, spec), slot_id),
{
    let cd = spec.class_derivation;
    lemma_copied_fields_props(src_fields, cd.copy_directive, cd.slot_derivations@);
    lemma_derived_fields_props(cd.slot_derivations@, src_fields);
    let out = spec_map_object(src_fields, spec);
    let cf = spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@);
    let df = spec_derived_fields(cd.slot_derivations@, src_fields);
    if has_field(out, slot_id) {
        let i = choose|i: int| 0 <= i < out.len() && out[i].slot_id == slot_id;
        if i < cf.len() {
            assert(should_copy_spec(CopyDirective::ExcludeAll, slot_id));
            assert(false);
        } else {
            let di = i - cf.len();
            let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                cd.slot_derivations@[d].tgt_slot_id == df[di].slot_id;
            assert(has_derivation_for_spec(cd.slot_derivations@, slot_id));
            assert(false);
        }
    }
}

/// **Theorem 2b: `CopyDirective::Exclude(ids)` Soundness**
/// Any slot in `ids` (and not explicitly overridden by a `SlotDerivation`)
/// never appears in the output; any non-excluded source slot (not overridden)
/// is preserved with its exact value.
pub proof fn copy_directive_exclude_sound(
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
    ids: Vec<usize>,
    slot_id: usize,
)
    requires
        fields_unique(src_fields),
        spec.class_derivation.copy_directive == CopyDirective::Exclude(ids),
        forall|a: int, b: int| 0 <= a < b < spec.class_derivation.slot_derivations@.len() ==>
            spec.class_derivation.slot_derivations@[a].tgt_slot_id !=
            spec.class_derivation.slot_derivations@[b].tgt_slot_id,
        !has_derivation_for_spec(spec.class_derivation.slot_derivations@, slot_id),
    ensures
        seq_contains(ids@, slot_id) ==> !has_field(spec_map_object(src_fields, spec), slot_id),
        (!seq_contains(ids@, slot_id) && has_field(src_fields, slot_id)) ==>
            (has_field(spec_map_object(src_fields, spec), slot_id) &&
             get_field(spec_map_object(src_fields, spec), slot_id) == get_field(src_fields, slot_id)),
{
    let cd = spec.class_derivation;
    lemma_copied_fields_props(src_fields, cd.copy_directive, cd.slot_derivations@);
    lemma_derived_fields_props(cd.slot_derivations@, src_fields);
    let out = spec_map_object(src_fields, spec);
    let cf = spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@);
    let df = spec_derived_fields(cd.slot_derivations@, src_fields);
    assert(fields_unique(out)) by {
        assert forall|a: int, b: int| 0 <= a < b < out.len() implies out[a].slot_id != out[b].slot_id by {
            if b < cf.len() {
            } else if a < cf.len() {
                let db = b - cf.len();
                let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                    cd.slot_derivations@[d].tgt_slot_id == df[db].slot_id;
                assert(!has_derivation_for_spec(cd.slot_derivations@, cf[a].slot_id));
            } else {
            }
        }
    }
    if seq_contains(ids@, slot_id) {
        if has_field(out, slot_id) {
            let i = choose|i: int| 0 <= i < out.len() && out[i].slot_id == slot_id;
            if i < cf.len() {
                assert(should_copy_spec(cd.copy_directive, slot_id));
                assert(false);
            } else {
                let di = i - cf.len();
                let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                    cd.slot_derivations@[d].tgt_slot_id == df[di].slot_id;
                assert(has_derivation_for_spec(cd.slot_derivations@, slot_id));
                assert(false);
            }
        }
    } else if has_field(src_fields, slot_id) {
        let j = choose|j: int| 0 <= j < src_fields.len() && src_fields[j].slot_id == slot_id;
        lemma_unique_field_get(src_fields, j, slot_id);
        let i = choose|i: int| 0 <= i < cf.len() && cf[i] == src_fields[j];
        assert(out[i] == cf[i]);
        lemma_unique_field_get(out, i, slot_id);
    }
}

/// **Theorem 2c: `CopyDirective::Include(ids)` Soundness**
/// Non-included slots (not overridden) never appear in output; included source
/// slots (not overridden) are preserved with their exact value.
pub proof fn copy_directive_include_sound(
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
    ids: Vec<usize>,
    slot_id: usize,
)
    requires
        fields_unique(src_fields),
        spec.class_derivation.copy_directive == CopyDirective::Include(ids),
        forall|a: int, b: int| 0 <= a < b < spec.class_derivation.slot_derivations@.len() ==>
            spec.class_derivation.slot_derivations@[a].tgt_slot_id !=
            spec.class_derivation.slot_derivations@[b].tgt_slot_id,
        !has_derivation_for_spec(spec.class_derivation.slot_derivations@, slot_id),
    ensures
        !seq_contains(ids@, slot_id) ==> !has_field(spec_map_object(src_fields, spec), slot_id),
        (seq_contains(ids@, slot_id) && has_field(src_fields, slot_id)) ==>
            (has_field(spec_map_object(src_fields, spec), slot_id) &&
             get_field(spec_map_object(src_fields, spec), slot_id) == get_field(src_fields, slot_id)),
{
    let cd = spec.class_derivation;
    lemma_copied_fields_props(src_fields, cd.copy_directive, cd.slot_derivations@);
    lemma_derived_fields_props(cd.slot_derivations@, src_fields);
    let out = spec_map_object(src_fields, spec);
    let cf = spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@);
    let df = spec_derived_fields(cd.slot_derivations@, src_fields);
    assert(fields_unique(out)) by {
        assert forall|a: int, b: int| 0 <= a < b < out.len() implies out[a].slot_id != out[b].slot_id by {
            if b < cf.len() {
            } else if a < cf.len() {
                let db = b - cf.len();
                let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                    cd.slot_derivations@[d].tgt_slot_id == df[db].slot_id;
                assert(!has_derivation_for_spec(cd.slot_derivations@, cf[a].slot_id));
            } else {
            }
        }
    }
    if !seq_contains(ids@, slot_id) {
        if has_field(out, slot_id) {
            let i = choose|i: int| 0 <= i < out.len() && out[i].slot_id == slot_id;
            if i < cf.len() {
                assert(should_copy_spec(cd.copy_directive, slot_id));
                assert(false);
            } else {
                let di = i - cf.len();
                let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                    cd.slot_derivations@[d].tgt_slot_id == df[di].slot_id;
                assert(has_derivation_for_spec(cd.slot_derivations@, slot_id));
                assert(false);
            }
        }
    } else if has_field(src_fields, slot_id) {
        let j = choose|j: int| 0 <= j < src_fields.len() && src_fields[j].slot_id == slot_id;
        lemma_unique_field_get(src_fields, j, slot_id);
        let i = choose|i: int| 0 <= i < cf.len() && cf[i] == src_fields[j];
        assert(out[i] == cf[i]);
        lemma_unique_field_get(out, i, slot_id);
    }
}

/// **Theorem 2d: `CopyDirective::IncludeAll` Soundness**
/// Every non-overridden source slot is preserved with its exact value.
pub proof fn copy_directive_include_all_sound(
    spec: TransformationSpec,
    src_fields: Seq<SpecField>,
    slot_id: usize,
)
    requires
        fields_unique(src_fields),
        spec.class_derivation.copy_directive == CopyDirective::IncludeAll,
        forall|a: int, b: int| 0 <= a < b < spec.class_derivation.slot_derivations@.len() ==>
            spec.class_derivation.slot_derivations@[a].tgt_slot_id !=
            spec.class_derivation.slot_derivations@[b].tgt_slot_id,
        !has_derivation_for_spec(spec.class_derivation.slot_derivations@, slot_id),
        has_field(src_fields, slot_id),
    ensures
        has_field(spec_map_object(src_fields, spec), slot_id),
        get_field(spec_map_object(src_fields, spec), slot_id) == get_field(src_fields, slot_id),
{
    let cd = spec.class_derivation;
    lemma_copied_fields_props(src_fields, cd.copy_directive, cd.slot_derivations@);
    lemma_derived_fields_props(cd.slot_derivations@, src_fields);
    let out = spec_map_object(src_fields, spec);
    let cf = spec_copied_fields(src_fields, cd.copy_directive, cd.slot_derivations@);
    let df = spec_derived_fields(cd.slot_derivations@, src_fields);
    assert(fields_unique(out)) by {
        assert forall|a: int, b: int| 0 <= a < b < out.len() implies out[a].slot_id != out[b].slot_id by {
            if b < cf.len() {
            } else if a < cf.len() {
                let db = b - cf.len();
                let d = choose|d: int| 0 <= d < cd.slot_derivations@.len() &&
                    cd.slot_derivations@[d].tgt_slot_id == df[db].slot_id;
                assert(!has_derivation_for_spec(cd.slot_derivations@, cf[a].slot_id));
            } else {
            }
        }
    }
    let j = choose|j: int| 0 <= j < src_fields.len() && src_fields[j].slot_id == slot_id;
    lemma_unique_field_get(src_fields, j, slot_id);
    let i = choose|i: int| 0 <= i < cf.len() && cf[i] == src_fields[j];
    assert(out[i] == cf[i]);
    lemma_unique_field_get(out, i, slot_id);
}

/// **Theorem 3a: Cardinality Cast Soundness (`CastSingleToList`)**
pub proof fn cast_single_to_list_soundness(
    v: SpecVal,
    src_slot: SlotDef,
    tgt_slot: SlotDef,
    schema: SpecSchema,
)
    requires
        !src_slot.multivalued,
        tgt_slot.multivalued,
        tgt_slot.range == src_slot.range,
        tgt_slot.required ==> src_slot.required,
        conforms_val(v, src_slot, schema),
    ensures
        conforms_val(spec_cast_single_to_list(v), tgt_slot, schema),
        v != SpecVal::Null ==> match spec_cast_single_to_list(v) {
            SpecVal::List(items) => items.len() == 1 && conforms_scalar(items[0], tgt_slot.range, schema),
            _ => false,
        },
{
    match v {
        SpecVal::Null => {}
        SpecVal::List(_) => { assert(false); }
        _ => {
            assert(conforms_scalar(v, src_slot.range, schema));
        }
    }
}

/// **Theorem 3b: Cardinality Cast Soundness (`CastListToSingle`)**
pub proof fn cast_list_to_single_soundness(
    v: SpecVal,
    src_slot: SlotDef,
    tgt_slot: SlotDef,
    schema: SpecSchema,
)
    requires
        src_slot.multivalued,
        !tgt_slot.multivalued,
        !tgt_slot.required,
        tgt_slot.range == src_slot.range,
        conforms_val(v, src_slot, schema),
    ensures
        conforms_val(spec_cast_list_to_single(v), tgt_slot, schema),
{
    match v {
        SpecVal::List(items) => {
            if items.len() > 0 {
                assert(conforms_scalar(items[0], src_slot.range, schema));
                match items[0] {
                    SpecVal::Null | SpecVal::List(_) => { assert(false); }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// **Theorem 4a: Value-Mapping & Enum-Derivation Range Preservation**
/// Every non-null output of `spec_eval_mapping` is an `EnumVal(sym)` where
/// `sym` is a permissible value of `tgt_enum`.
pub proof fn value_mapping_range_preservation(
    src_val: Option<SpecVal>,
    mappings: Seq<ValueMappingEntry>,
    default_val: Option<usize>,
    tgt_enum: SpecEnumDef,
)
    requires
        mappings_target_enum(mappings, tgt_enum),
        match default_val {
            Some(d) => enum_has_value(tgt_enum, d),
            None => true,
        },
    ensures
        match spec_eval_mapping(src_val, mappings, default_val) {
            SpecVal::EnumVal(sym) => enum_has_value(tgt_enum, sym),
            SpecVal::Null => default_val.is_none(),
            _ => false,
        },
{
    match src_val {
        Some(SpecVal::Str(sym)) => {
            if lookup_mapping_spec(mappings, sym).is_some() {
                lemma_lookup_mapping_in_targets(mappings, sym, tgt_enum);
            }
        }
        Some(SpecVal::EnumVal(sym)) => {
            if lookup_mapping_spec(mappings, sym).is_some() {
                lemma_lookup_mapping_in_targets(mappings, sym, tgt_enum);
            }
        }
        _ => {}
    }
}

/// **Theorem 4b: Total Enum Derivation Soundness (Required without Default)**
/// When `mappings` covers every permissible value of `src_enum` and maps into
/// `tgt_enum`, any conforming `SpecVal::EnumVal` from `src_enum` maps to a
/// non-null permissible value of `tgt_enum` even when `default_val` is `None`.
pub proof fn enum_derivation_total_required_soundness(
    src_sym: usize,
    src_enum: SpecEnumDef,
    tgt_enum: SpecEnumDef,
    mappings: Seq<ValueMappingEntry>,
)
    requires
        enum_has_value(src_enum, src_sym),
        mappings_cover_enum(mappings, src_enum),
        mappings_target_enum(mappings, tgt_enum),
    ensures
        match spec_eval_mapping(Some(SpecVal::EnumVal(src_sym)), mappings, None) {
            SpecVal::EnumVal(tgt_sym) => enum_has_value(tgt_enum, tgt_sym),
            _ => false,
        },
{
    let pvi = choose|p: int| 0 <= p < src_enum.permissible_values.len() &&
        src_enum.permissible_values[p] == src_sym;
    let mj = choose|j: int| 0 <= j < mappings.len() &&
        mappings[j].src_val == src_enum.permissible_values[pvi];
    lemma_lookup_mapping_some(mappings, src_sym, mj);
    lemma_lookup_mapping_in_targets(mappings, src_sym, tgt_enum);
}

/// **Theorem 5a: Determinism of `derive_schema`**
/// Two invocations of `derive_schema` on extensionally equal inputs always
/// yield extensionally identical target schemas.
pub fn derive_schema_deterministic(
    s1: &Schema,
    s2: &Schema,
    spec1: &TransformationSpec,
    spec2: &TransformationSpec,
) -> (res: (Schema, Schema))
    requires
        spec_wf(*spec1, s1@),
        s1@ == s2@,
        *spec1 == *spec2,
    ensures
        res.0@ == res.1@,
{
    let t1 = derive_schema(s1, spec1);
    let t2 = derive_schema(s2, spec2);
    (t1, t2)
}

/// **Theorem 5b: Determinism of `map_object`**
/// Two invocations of `map_object` on extensionally equal inputs always yield
/// extensionally identical output objects.
pub fn map_object_deterministic(
    src1: &Vec<Field>,
    src2: &Vec<Field>,
    spec1: &TransformationSpec,
    spec2: &TransformationSpec,
) -> (res: (Vec<Field>, Vec<Field>))
    requires
        fields_unique(fields_view(src1@)),
        forall|a: int, b: int| 0 <= a < b < spec1.class_derivation.slot_derivations@.len() ==>
            spec1.class_derivation.slot_derivations@[a].tgt_slot_id !=
            spec1.class_derivation.slot_derivations@[b].tgt_slot_id,
        fields_view(src1@) == fields_view(src2@),
        *spec1 == *spec2,
    ensures
        fields_view(res.0@) == fields_view(res.1@),
{
    let o1 = map_object(src1, spec1);
    let o2 = map_object(src2, spec2);
    (o1, o2)
}

fn main() {}

} // verus!
