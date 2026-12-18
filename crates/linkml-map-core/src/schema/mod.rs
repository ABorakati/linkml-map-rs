//! Schema introspection abstraction for the linkml-map transform engine.
//!
//! The engine needs to interrogate schema metadata at transform time — slot
//! ranges, cardinalities, enum values, identifier slots, etc. — without
//! depending on any particular schema backend (Python SchemaView, serde-parsed
//! YAML, an in-memory stub for tests, …).
//!
//! This module defines:
//! - Plain data structs (`ClassDef`, `SlotDef`, `EnumDef`, `PermissibleValue`)
//!   that carry exactly the fields the engine needs.
//! - The [`SchemaProvider`] trait abstracting the lookups.
//! - [`InMemorySchema`]: a builder-based in-process stub, dependency-free,
//!   used by unit tests and as a reference implementation.

// gate:internal — import resolution shared by the schema view crates.
pub mod imports;
#[cfg(feature = "remote-imports")]
mod urllib;

use std::collections::HashMap;

use crate::error::Error;

// ── Data structs ─────────────────────────────────────────────────────────────

/// The kind of value a slot's `range` points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RangeKind {
    /// A named LinkML class.
    Class(String),
    /// A scalar type (string, integer, float, boolean, date, …).
    Type(String),
    /// A named LinkML enum.
    Enum(String),
    /// No range declared (treated as `string` by the Python engine).
    None,
}

impl RangeKind {
    /// The declared range name (class, type, or enum name), or `None` when no
    /// range is declared. Mirrors reading Python's `slot.range` string
    /// irrespective of what the name refers to.
    //
    // gate:internal — engine-only helper, not part of the binding-consumed
    // surface (no linkml-map-py usage), so it needs no Python-surface sync.
    pub fn name(&self) -> Option<&str> {
        match self {
            RangeKind::Class(n) | RangeKind::Type(n) | RangeKind::Enum(n) => Some(n.as_str()),
            RangeKind::None => None,
        }
    }
}

/// A single permissible value within an enum.
#[derive(Debug, Clone, Default)]
pub struct PermissibleValue {
    /// The text value (key in the permissible_values dict).
    pub text: String,
    /// Optional human-readable description.
    pub description: Option<String>,
    /// Optional meaning CURIE / URI.
    pub meaning: Option<String>,
    /// Optional `title` (a spelling data may use for this value).
    pub title: Option<String>,
    /// `aliases` (further spellings data may use for this value).
    pub aliases: Vec<String>,
}

/// Minimal projection of a LinkML `EnumDefinition` that the engine needs.
#[derive(Debug, Clone, Default)]
pub struct EnumDef {
    pub name: String,
    pub permissible_values: Vec<PermissibleValue>,
    /// True when the values are not (all) listed: the enum is defined partly or
    /// wholly by a query or by other enums (`reachable_from`, `matches`,
    /// `concepts`, `include`, `minus`, `inherits`). Mirrors upstream's
    /// `any(getattr(enum, s) for s in _DYNAMIC_ENUM_SLOTS)`.
    pub is_dynamic: bool,
}

/// Which unit metaslot a [`UnitRef`] came from. Mirrors the Python
/// `UnitSystem` dispatch in `linkml_map.functions.unit_conversion`: `ucum_code`
/// → UCUM (ucumvert registry), `iec61360code` → IEC61360, everything else
/// (`symbol`/`abbreviation`/`descriptive_name`) → a plain pint registry that
/// does not understand UCUM-only spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnitSystem {
    Ucum,
    Iec61360,
    #[default]
    Other,
}

/// A unit annotation plus the metaslot scheme it was declared under.
#[derive(Debug, Clone)]
pub struct UnitRef {
    pub code: String,
    pub system: UnitSystem,
}

/// Minimal projection of a LinkML `SlotDefinition` (induced / effective).
///
/// All fields here reflect the *induced* (inheritance-resolved) value as the
/// Python engine calls `sv.induced_slot(name, class_name)`.
#[derive(Debug, Clone)]
pub struct SlotDef {
    /// Slot name.
    pub name: String,
    /// Where the value lives (`RangeKind::Class`, `::Type`, `::Enum`, `::None`).
    pub range: RangeKind,
    /// True if the slot may hold multiple values (Python: `multivalued`).
    pub multivalued: bool,
    /// True if a class-ranged value is inlined (nested) rather than referenced.
    pub inlined: bool,
    /// True if an inlined multivalued slot is serialised as a list (not a dict).
    pub inlined_as_list: bool,
    /// True if the slot must be present (Python: `required`).
    pub required: bool,
    /// True if this slot is marked `identifier: true`.
    pub identifier: bool,
    /// True if this slot is marked `key: true` (unique within container).
    pub key: bool,
    /// Unit annotation, if present, with the metaslot it came from.
    pub unit: Option<UnitRef>,
    /// Any-of enum names when range is None/Any but `any_of` declares enums.
    pub any_of_enums: Vec<String>,
}

impl SlotDef {
    /// True for slots whose range is a class (not a scalar or enum).
    pub fn is_object_range(&self) -> bool {
        matches!(self.range, RangeKind::Class(_))
    }

    /// Returns the range class name, if this slot's range is a class.
    pub fn range_class(&self) -> Option<&str> {
        match &self.range {
            RangeKind::Class(c) => Some(c.as_str()),
            _ => None,
        }
    }

    /// Returns the range enum name, if this slot's range is an enum.
    pub fn range_enum(&self) -> Option<&str> {
        match &self.range {
            RangeKind::Enum(e) => Some(e.as_str()),
            _ => None,
        }
    }

    /// Returns the range type name, if this slot's range is a scalar type.
    pub fn range_type(&self) -> Option<&str> {
        match &self.range {
            RangeKind::Type(t) => Some(t.as_str()),
            _ => None,
        }
    }
}

/// Minimal projection of a LinkML `ClassDefinition`.
#[derive(Debug, Clone)]
pub struct ClassDef {
    pub name: String,
    /// True if this class is the schema's tree root.
    pub tree_root: bool,
    /// is_a parent class name, if any.
    pub is_a: Option<String>,
    /// Mixin class names.
    pub mixins: Vec<String>,
}

// ── Error type ────────────────────────────────────────────────────────────────

/// Errors returned by [`SchemaProvider`] methods.
#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    #[error("class not found: {0}")]
    ClassNotFound(String),
    #[error("slot not found: {slot} on class {class}")]
    SlotNotFound { class: String, slot: String },
    #[error("enum not found: {0}")]
    EnumNotFound(String),
    #[error("schema error: {0}")]
    Other(String),
}

pub type SchemaResult<T> = Result<T, SchemaError>;

// ── Trait ─────────────────────────────────────────────────────────────────────

/// Abstraction over LinkML schema introspection.
///
/// The transform engine calls exactly these methods at transform time.  Any
/// implementation — in-memory stub, serde-parsed YAML, or a wrapper around
/// the `linkml_schemaview` crate — only needs to satisfy this interface.
///
/// All methods take `&self` and return owned values so the trait can be used
/// behind `dyn SchemaProvider` without lifetime gymnastics.
pub trait SchemaProvider: Send + Sync {
    // ── Class-level queries ──────────────────────────────────────────────────

    /// Look up a class definition by name.
    ///
    /// Returns `Err(SchemaError::ClassNotFound)` if the name is unknown.
    fn get_class(&self, class_name: &str) -> SchemaResult<ClassDef>;

    /// The first name `SchemaView.class_slots(class_name)` lists (under `slots:` of the
    /// class or an ancestor) that the schema defines nowhere: upstream's
    /// `class_induced_slots` raises `ValueError: No such slot ...` for it. Such a name is
    /// left out of [`Self::induced_slots`].
    fn undefined_class_slot(&self, _class_name: &str) -> Option<String> {
        None
    }

    /// Return all class names defined in the schema (unordered).
    fn all_class_names(&self) -> Vec<String>;

    /// Return the *induced* (inheritance-resolved) slots for a class.
    ///
    /// This mirrors `sv.class_induced_slots(class_name)` in Python: the
    /// result includes slots inherited from is_a parents and mixins, with
    /// slot_usage overrides applied.
    fn induced_slots(&self, class_name: &str) -> SchemaResult<Vec<SlotDef>>;

    /// Return the identifier slot (or key slot) for a class, if any.
    ///
    /// Mirrors `sv.get_identifier_slot(class_name, use_key=True)`.
    fn identifier_slot(&self, class_name: &str) -> SchemaResult<Option<SlotDef>>;

    /// Return the name of the first `identifier: true` slot of a class, if any.
    ///
    /// Mirrors `sv.get_identifier_slot(class_name)` with its default
    /// `use_key=False`: unlike [`SchemaProvider::identifier_slot`], a `key:`
    /// slot does **not** count. Used by content-id synthesis.
    fn identifier_slot_without_key(&self, class_name: &str) -> Option<String> {
        self.induced_slots(class_name)
            .ok()?
            .into_iter()
            .find(|s| s.identifier)
            .map(|s| s.name)
    }

    /// The schema's own `id` (the base of every content-id namespace).
    ///
    /// The default is `None` for providers that do not carry one.
    fn schema_id(&self) -> Option<String> {
        None
    }

    /// True when the class is `abstract: true` or `mixin: true` (it never has
    /// instances of its own). Default `false`.
    fn is_abstract_or_mixin(&self, class_name: &str) -> bool {
        let _ = class_name;
        false
    }

    /// Names of the induced slots of a class that declare
    /// `list_elements_ordered: true`. Default: none.
    fn list_elements_ordered_slots(&self, class_name: &str) -> Vec<String> {
        let _ = class_name;
        Vec::new()
    }

    // ── Slot-level queries ───────────────────────────────────────────────────

    /// Return the induced slot definition for a single named slot on a class.
    ///
    /// Mirrors `sv.induced_slot(slot_name, class_name)`.
    fn induced_slot(&self, slot_name: &str, class_name: &str) -> SchemaResult<SlotDef>;

    /// [`SchemaProvider::induced_slot`] without the clone: a provider that
    /// holds its induced slots lends the slot. `None` means the provider cannot
    /// lend one (the default) or the slot is absent; callers then ask
    /// [`SchemaProvider::induced_slot`], which is authoritative.
    fn induced_slot_ref(&self, slot_name: &str, class_name: &str) -> Option<&SlotDef> {
        let _ = (slot_name, class_name);
        None
    }

    // ── Enum-level queries ───────────────────────────────────────────────────

    /// Look up an enum definition by name.
    fn get_enum(&self, enum_name: &str) -> SchemaResult<EnumDef>;

    /// Return all enum names defined in the schema (unordered).
    fn all_enum_names(&self) -> Vec<String>;

    /// Whether `enum_name` is in [`SchemaProvider::all_enum_names`] (Python
    /// `enum_name in sv.all_enums()`). Providers override this with a direct
    /// lookup; the engine asks per row.
    fn has_enum(&self, enum_name: &str) -> bool {
        self.all_enum_names().iter().any(|e| e == enum_name)
    }

    // ── Schema-level queries ─────────────────────────────────────────────────

    /// Return the names of all top-level types (scalars) in the schema.
    fn all_type_names(&self) -> Vec<String>;

    /// Whether `type_name` is in [`SchemaProvider::all_type_names`] (Python
    /// `type_name in sv.all_types()`). Providers override this with a direct
    /// lookup; the engine asks per row.
    fn has_type(&self, type_name: &str) -> bool {
        self.all_type_names().iter().any(|t| t == type_name)
    }

    /// The schema-level `default_range`, which an induced slot with no declared
    /// range falls back to (Python `SchemaView.induced_slot` applies it).
    ///
    /// The default implementation returns `None`.
    fn default_range(&self) -> Option<String> {
        None
    }

    /// The `typeof` chain of a type, starting with the type itself (Python
    /// `SchemaView.type_ancestors`). The default implementation returns just
    /// the type itself, i.e. a type with no known parent.
    fn type_ancestors(&self, type_name: &str) -> Vec<String> {
        vec![type_name.to_owned()]
    }

    /// The `base` of a type (Python `SchemaView.get_type(type_name).base`): the Python type
    /// its values take, such as `str` or `int`. The default implementation returns `None`.
    fn type_base(&self, type_name: &str) -> Option<String> {
        let _ = type_name;
        None
    }

    /// Whether the schema defines a top-level slot named `slot_name`: upstream's
    /// `SchemaView.get_slot(slot_name, attributes=False)`. An attribute of a class is not one.
    ///
    /// Upstream's `SchemaView.induced_slot(slot, class)` resolves a slot the class does not
    /// use when the schema defines it at the top level (it raises only for a name that is
    /// neither an attribute of the class's ancestors nor a top-level definition). The default
    /// is `false`, for providers that do not keep top-level slot definitions apart.
    fn has_slot_definition(&self, slot_name: &str) -> bool {
        let _ = slot_name;
        false
    }

    /// The top-level slot definition `slot_name` as `SchemaView.induced_slot` returns it for a
    /// class that does not use it (its own definition with its `is_a` ancestors' inherited
    /// metaslots), when [`SchemaProvider::has_slot_definition`] holds. The default is `None`:
    /// the slot resolves but its shape is unknown.
    fn top_level_slot(&self, slot_name: &str) -> Option<SlotDef> {
        let _ = slot_name;
        None
    }

    /// The name of the slot `SchemaView.slot_name_mappings().get(slot_name)` returns: the
    /// slot or attribute (of any class) whose [`underscore`]d name is `slot_name`, a later
    /// one in `all_slots()` order (top-level slots, then attributes) winning a clash.
    /// `induced_slot` falls back to it for a name it cannot find. The default is `None`,
    /// for providers that do not keep slot names apart.
    fn slot_name_mapping(&self, slot_name: &str) -> Option<String> {
        let _ = slot_name;
        None
    }

    /// The `multivalued` of upstream's class-less `SchemaView.induced_slot(slot_name, None)`,
    /// before its `slot_name_mappings()` fallback: `Some(None)` when `get_slot(slot_name)` finds
    /// no slot, `Some(Some(multivalued))` when it does. The default is `None`, for providers that
    /// cannot tell a top-level slot from an attribute (callers then resolve by class).
    ///
    /// `get_slot(slot_name)` (attributes included, linkml_runtime `schemaview.py` L875-899) is the
    /// top-level definition, else the attribute of that name if one class declares it, else a
    /// stub `SlotDefinition(slot_name)` if several do. With no class, `induced_slot` then copies
    /// every truthy inheritable metaslot of the top-level definitions among the slot's `is_a` /
    /// `mixins` ancestors (reflexive) onto it (L1887-1898), so the slot is multivalued when it or
    /// any of those is.
    fn classless_slot_multivalued(&self, slot_name: &str) -> Option<Option<bool>> {
        let _ = slot_name;
        None
    }

    /// Return the tree-root class name, if exactly one exists.
    ///
    /// Mirrors the pattern `[c.name for c in sv.all_classes().values() if c.tree_root]`.
    fn tree_root_class(&self) -> Option<String> {
        self.all_class_names()
            .into_iter()
            .find(|name| self.get_class(name).map(|c| c.tree_root).unwrap_or(false))
    }

    // ── CURIE / URI coercion helpers ─────────────────────────────────────────

    /// Upstream `SchemaView.expand_curie`: expand a CURIE (e.g. `"P:1"`) with
    /// the namespaces of every loaded schema and `default_curi_maps`.
    ///
    /// Returns `None` where upstream returns its argument unchanged: an
    /// unknown prefix, or an already-absolute URI. Enum resolution
    /// (`EnumIndex`) expands permissible-value meanings with it. The default
    /// implementation returns `None`; override in providers that carry a
    /// prefix map.
    fn schema_expand_curie(&self, curie: &str) -> Option<String> {
        let _ = curie;
        None
    }

    /// The source schema's half of upstream `Transformer.curie_converter`:
    /// `curies.Converter.expand` over the schema's **own** `prefixes` only
    /// (`source_schemaview.schema.prefixes`, not those of imports or
    /// `default_curi_maps`). The prefix is the text before the first `:`.
    ///
    /// Returns `None` if the prefix is not one of those. The engine calls this
    /// when it casts a value to a `uri` range. The default implementation
    /// returns `None`; override in providers that carry a prefix map.
    fn expand_curie(&self, curie: &str) -> Option<String> {
        let _ = curie;
        None
    }

    /// The source schema's half of upstream `Transformer.curie_converter`:
    /// `curies.Converter.compress` over the schema's **own** `prefixes` only,
    /// using the longest URI prefix the URI starts with (the URI prefix itself
    /// compresses to `prefix:`).
    ///
    /// Returns `None` if no URI prefix matches. The engine calls this when it
    /// casts a value to a `curie` range. The default implementation returns
    /// `None`; override in providers that carry a prefix map.
    fn compress_uri(&self, uri: &str) -> Option<String> {
        let _ = uri;
        None
    }

    /// The `(prefix_prefix, prefix_reference)` pairs the root schema declares
    /// under `prefixes:`, in order: upstream's `sv.schema.prefixes`, without
    /// `default_curi_maps` or the prefixes of imports. The engine replays them
    /// into a `curies.Converter` to raise its errors (`Transformer.curie_converter`).
    /// The default is none.
    fn declared_prefixes(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

// ── induced_slot resolution ───────────────────────────────────────────────────

/// `formatutils.underscore`: `ws_pattern.sub("_", txt.strip()).replace(",", "").replace("-", "_")`,
/// with `ws_pattern = re.compile(r"\s+")`.
// gate:internal — engine/provider helper, not part of the binding-consumed surface.
pub fn underscore(txt: &str) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    for c in txt.trim().chars() {
        if c.is_whitespace() {
            if !in_ws {
                out.push('_');
            }
            in_ws = true;
        } else {
            in_ws = false;
            out.push(c);
        }
    }
    out.replace(',', "").replace('-', "_")
}

/// Upstream's `SchemaView.induced_slot(slot_name, class_name)`, for a `class_name` the schema
/// defines: `Ok(Some(slot))`, or `Ok(None)` for a slot it resolves whose shape the provider
/// cannot tell (a top-level definition of a provider without
/// [`SchemaProvider::top_level_slot`]). `Err` holds the `ValueError` text it raises otherwise.
///
/// PARITY: `linkml_runtime/utils/schemaview.py::induced_slot` (L1820-1876 of the pinned
/// `linkml-runtime`): the slot is the top-level definition `get_slot(slot_name,
/// attributes=False)`, overridden by an attribute of the class or a (reflexive) ancestor,
/// `is_a` and mixins alike. An attribute of an unrelated class is neither. When both miss,
/// `slot_name_mappings().get(slot_name)` (keyed by [`underscore`] over every slot and
/// attribute) names a canonical slot, and a canonical name other than `slot_name` is looked
/// up once more (recursively; the message then names the canonical slot). No second hop is
/// possible: a canonical name differs from its key only by containing whitespace, `,` or
/// `-`, which no key does.
// gate:internal — engine helper, not part of the binding-consumed surface.
pub fn resolve_induced_slot(
    sp: &dyn SchemaProvider,
    slot_name: &str,
    class_name: &str,
) -> Result<Option<SlotDef>, String> {
    let lookup = |name: &str| match sp.induced_slot(name, class_name) {
        Ok(slot) => Some(Some(slot)),
        Err(_) => sp
            .has_slot_definition(name)
            .then(|| sp.top_level_slot(name)),
    };
    if let Some(found) = lookup(slot_name) {
        return Ok(found);
    }
    let missing = match sp.slot_name_mapping(slot_name) {
        Some(canonical) if canonical != slot_name => {
            if let Some(found) = lookup(&canonical) {
                return Ok(found);
            }
            canonical
        }
        _ => slot_name.to_owned(),
    };
    Err(format!(
        "ValueError: No such slot {missing} as an attribute of {class_name} ancestors or as a \
         slot definition in the schema"
    ))
}

/// The `multivalued` of upstream's class-less `SchemaView.induced_slot(slot_name, None)`: `Err`
/// holds the `ValueError` text it raises. `None` when the provider cannot tell (see
/// [`SchemaProvider::classless_slot_multivalued`]).
///
/// PARITY: `linkml_runtime/utils/schemaview.py::induced_slot` (L1820-1876 of the pinned
/// `linkml-runtime`) with `class_name=None`: `get_slot(slot_name)` with attributes, so an
/// attribute of any class resolves, and a name several classes declare as an attribute is a
/// stub that is not multivalued. A name it cannot find is looked up once more as the canonical
/// slot `slot_name_mappings()` names, as [`resolve_induced_slot`] does.
// gate:internal — engine helper, not part of the binding-consumed surface.
pub fn resolve_classless_slot_multivalued(
    sp: &dyn SchemaProvider,
    slot_name: &str,
) -> Option<Result<bool, String>> {
    if let Some(multivalued) = sp.classless_slot_multivalued(slot_name)? {
        return Some(Ok(multivalued));
    }
    let missing = match sp.slot_name_mapping(slot_name) {
        Some(canonical) if canonical != slot_name => {
            if let Some(Some(multivalued)) = sp.classless_slot_multivalued(&canonical) {
                return Some(Ok(multivalued));
            }
            canonical
        }
        _ => slot_name.to_owned(),
    };
    Some(Err(format!(
        "ValueError: No such slot {missing} as an attribute of None ancestors or as a slot \
         definition in the schema"
    )))
}

/// Whether [`resolve_induced_slot`] resolves: `Err` holds upstream's `ValueError` text.
// gate:internal — engine helper, not part of the binding-consumed surface.
pub fn check_induced_slot(
    sp: &dyn SchemaProvider,
    slot_name: &str,
    class_name: &str,
) -> Result<(), String> {
    resolve_induced_slot(sp, slot_name, class_name).map(|_| ())
}

// ── InMemorySchema ────────────────────────────────────────────────────────────

/// An in-process schema built from plain data structures.
///
/// Used by tests and as the reference implementation of [`SchemaProvider`].
/// Build with [`InMemorySchemaBuilder`].
#[derive(Debug, Default, Clone)]
pub struct InMemorySchema {
    classes: HashMap<String, ClassRecord>,
    enums: HashMap<String, EnumDef>,
    types: Vec<String>,
    schema_id: Option<String>,
    abstract_or_mixin: Vec<String>,
    ordered_slots: Vec<(String, String)>,
    /// `typeof` parent of each custom type.
    type_parents: HashMap<String, String>,
    /// `base` of each type that declares one.
    type_bases: HashMap<String, String>,
    default_range: Option<String>,
    /// `prefixes:` in declaration order.
    prefixes: Vec<(String, String)>,
}

/// Internal record for a class + its induced-slot table.
#[derive(Debug, Clone)]
struct ClassRecord {
    def: ClassDef,
    /// Slots in declaration order.
    slots: Vec<SlotDef>,
}

/// Builder for [`InMemorySchema`].
#[derive(Debug, Default)]
pub struct InMemorySchemaBuilder {
    schema: InMemorySchema,
}

impl InMemorySchemaBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a class.  Slots can be added later with [`add_slot`].
    pub fn add_class(mut self, def: ClassDef) -> Self {
        self.schema.classes.insert(
            def.name.clone(),
            ClassRecord {
                def,
                slots: Vec::new(),
            },
        );
        self
    }

    /// Add an induced slot to an existing class.
    ///
    /// # Panics
    /// Panics if `class_name` was not registered first.
    pub fn add_slot(mut self, class_name: &str, slot: SlotDef) -> Self {
        self.schema
            .classes
            .get_mut(class_name)
            .unwrap_or_else(|| panic!("class not found: {class_name}"))
            .slots
            .push(slot);
        self
    }

    /// Register an enum.
    pub fn add_enum(mut self, def: EnumDef) -> Self {
        self.schema.enums.insert(def.name.clone(), def);
        self
    }

    /// Register a scalar type name.
    pub fn add_type(mut self, name: impl Into<String>) -> Self {
        self.schema.types.push(name.into());
        self
    }

    /// Set the schema's `id` (the base of content-id namespaces).
    pub fn with_schema_id(mut self, id: impl Into<String>) -> Self {
        self.schema.schema_id = Some(id.into());
        self
    }

    /// Mark a class `abstract` (or `mixin`): it never has instances of its own.
    pub fn mark_abstract(mut self, class_name: impl Into<String>) -> Self {
        self.schema.abstract_or_mixin.push(class_name.into());
        self
    }

    /// Mark a slot of a class `list_elements_ordered: true`.
    pub fn mark_list_elements_ordered(
        mut self,
        class_name: impl Into<String>,
        slot_name: impl Into<String>,
    ) -> Self {
        self.schema
            .ordered_slots
            .push((class_name.into(), slot_name.into()));
        self
    }

    /// Register a scalar type that is a `typeof` another type.
    //
    // gate:internal — test-builder helper, not binding-consumed.
    pub fn add_type_with_parent(
        mut self,
        name: impl Into<String>,
        parent: impl Into<String>,
    ) -> Self {
        let name = name.into();
        self.schema.types.push(name.clone());
        self.schema.type_parents.insert(name, parent.into());
        self
    }

    /// Set the `base` of a registered type (`str`, `int`, ...).
    //
    // gate:internal — test-builder helper, not binding-consumed.
    pub fn with_type_base(mut self, name: impl Into<String>, base: impl Into<String>) -> Self {
        self.schema.type_bases.insert(name.into(), base.into());
        self
    }

    /// Set the schema-level `default_range`.
    //
    // gate:internal — test-builder helper, not binding-consumed.
    pub fn default_range(mut self, range: impl Into<String>) -> Self {
        self.schema.default_range = Some(range.into());
        self
    }

    /// Declare a prefix (`prefixes: {prefix: reference}`).
    // gate:internal — test-schema builder, not binding-consumed.
    pub fn add_prefix(mut self, prefix: &str, reference: &str) -> Self {
        self.schema
            .prefixes
            .push((prefix.to_owned(), reference.to_owned()));
        self
    }

    pub fn build(self) -> InMemorySchema {
        self.schema
    }
}

impl SchemaProvider for InMemorySchema {
    fn get_class(&self, class_name: &str) -> SchemaResult<ClassDef> {
        self.classes
            .get(class_name)
            .map(|r| r.def.clone())
            .ok_or_else(|| SchemaError::ClassNotFound(class_name.to_owned()))
    }

    fn all_class_names(&self) -> Vec<String> {
        self.classes.keys().cloned().collect()
    }

    fn induced_slots(&self, class_name: &str) -> SchemaResult<Vec<SlotDef>> {
        self.classes
            .get(class_name)
            .map(|r| r.slots.clone())
            .ok_or_else(|| SchemaError::ClassNotFound(class_name.to_owned()))
    }

    fn identifier_slot(&self, class_name: &str) -> SchemaResult<Option<SlotDef>> {
        let record = self
            .classes
            .get(class_name)
            .ok_or_else(|| SchemaError::ClassNotFound(class_name.to_owned()))?;
        Ok(record.slots.iter().find(|s| s.identifier || s.key).cloned())
    }

    fn induced_slot(&self, slot_name: &str, class_name: &str) -> SchemaResult<SlotDef> {
        let record = self
            .classes
            .get(class_name)
            .ok_or_else(|| SchemaError::ClassNotFound(class_name.to_owned()))?;
        record
            .slots
            .iter()
            .find(|s| s.name == slot_name)
            .cloned()
            .ok_or_else(|| SchemaError::SlotNotFound {
                class: class_name.to_owned(),
                slot: slot_name.to_owned(),
            })
    }

    fn induced_slot_ref(&self, slot_name: &str, class_name: &str) -> Option<&SlotDef> {
        self.classes
            .get(class_name)?
            .slots
            .iter()
            .find(|s| s.name == slot_name)
    }

    fn get_enum(&self, enum_name: &str) -> SchemaResult<EnumDef> {
        self.enums
            .get(enum_name)
            .cloned()
            .ok_or_else(|| SchemaError::EnumNotFound(enum_name.to_owned()))
    }

    fn all_enum_names(&self) -> Vec<String> {
        self.enums.keys().cloned().collect()
    }

    fn has_enum(&self, enum_name: &str) -> bool {
        self.enums.contains_key(enum_name)
    }

    fn all_type_names(&self) -> Vec<String> {
        self.types.clone()
    }

    fn has_type(&self, type_name: &str) -> bool {
        self.types.iter().any(|t| t == type_name)
    }

    fn schema_id(&self) -> Option<String> {
        self.schema_id.clone()
    }

    fn is_abstract_or_mixin(&self, class_name: &str) -> bool {
        self.abstract_or_mixin.iter().any(|c| c == class_name)
    }

    fn list_elements_ordered_slots(&self, class_name: &str) -> Vec<String> {
        self.ordered_slots
            .iter()
            .filter(|(c, _)| c == class_name)
            .map(|(_, s)| s.clone())
            .collect()
    }

    fn default_range(&self) -> Option<String> {
        self.default_range.clone()
    }

    fn declared_prefixes(&self) -> Vec<(String, String)> {
        self.prefixes.clone()
    }

    fn type_ancestors(&self, type_name: &str) -> Vec<String> {
        let mut chain = vec![type_name.to_owned()];
        while let Some(parent) = self
            .type_parents
            .get(chain.last().map_or("", String::as_str))
        {
            if chain.contains(parent) {
                break;
            }
            chain.push(parent.clone());
        }
        chain
    }

    fn type_base(&self, type_name: &str) -> Option<String> {
        self.type_bases.get(type_name).cloned()
    }
}

/// Python `SchemaView.type_ancestors(type_name)`: the `typeof` chain of a type, starting with
/// the type itself, as [`SchemaProvider::type_ancestors`] gives it.
///
/// Upstream's closure looks every type on the chain up with `get_type(name, strict=True)`
/// (`type_parents`, linkml-runtime `schemaview.py` L1189-1199), so a chain that names a type the
/// schema does not define (a `typeof: string` without the `linkml:types` import) raises instead
/// of ending there.
///
/// # Errors
/// `ValueError: No such type: "<name>"` for the first type on the chain the schema lacks.
//
// gate:internal — shared by the validator, the engine and the tabular loader; not
// binding-consumed.
pub fn checked_type_ancestors(
    sv: &dyn SchemaProvider,
    type_name: &str,
) -> crate::error::Result<Vec<String>> {
    let chain = sv.type_ancestors(type_name);
    match chain.iter().find(|name| !sv.has_type(name)) {
        Some(missing) => Err(no_such_type(missing)),
        None => Ok(chain),
    }
}

/// The `ValueError` linkml-runtime's `SchemaView.get_type(name, strict=True)` raises.
fn no_such_type(name: &str) -> Error {
    Error::Python(format!("ValueError: No such type: \"{name}\""))
}

/// The built-in datatypes a range can be coerced to.
const COERCIBLE_TYPES: [&str; 5] = ["integer", "float", "decimal", "string", "boolean"];

/// The built-in datatype a range coerces values to: the first of
/// `integer`/`float`/`decimal`/`string`/`boolean` on the range's `typeof`
/// chain. Custom types resolve through their ancestry. `None` for a class, an
/// enum, or a type with no coercible built-in ancestor.
///
/// Mirrors Python `transformer.coercible_datatype`.
///
/// # Errors
/// The `ValueError` of [`checked_type_ancestors`] when the range's `typeof` chain names a type
/// the schema lacks.
//
// gate:internal — shared by the validator and the engine; not binding-consumed.
pub fn coercible_datatype(
    sv: &dyn SchemaProvider,
    range: Option<&str>,
) -> crate::error::Result<Option<&'static str>> {
    let Some(range) = range else {
        return Ok(None);
    };
    // PARITY: `range_name not in sv.all_types()`: the built-in types are types only when the
    // schema's imports closure holds `linkml:types`, so without that import nothing coerces.
    if !sv.has_type(range) {
        return Ok(None);
    }
    Ok(checked_type_ancestors(sv, range)?
        .iter()
        .find_map(|t| COERCIBLE_TYPES.iter().find(|c| **c == t).copied()))
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a small schema used by multiple tests.
    ///
    /// Classes:
    ///   Person  (tree_root)
    ///     slots: id (identifier, string), name (string), age (integer),
    ///            status (StatusEnum), friends (Person, multivalued)
    ///   Address
    ///     slots: street (string, required), city (string)
    ///
    /// Enums:
    ///   StatusEnum  – Active, Inactive
    ///
    /// Types: string, integer
    fn build_test_schema() -> InMemorySchema {
        InMemorySchemaBuilder::new()
            // types
            .add_type("string")
            .add_type("integer")
            // enums
            .add_enum(EnumDef {
                name: "StatusEnum".into(),
                permissible_values: vec![
                    PermissibleValue {
                        text: "Active".into(),
                        description: Some("Currently active".into()),
                        meaning: Some("ex:Active".into()),
                        ..Default::default()
                    },
                    PermissibleValue {
                        text: "Inactive".into(),
                        description: None,
                        meaning: None,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            })
            // classes
            .add_class(ClassDef {
                name: "Person".into(),
                tree_root: true,
                is_a: None,
                mixins: vec![],
            })
            .add_slot(
                "Person",
                SlotDef {
                    name: "id".into(),
                    range: RangeKind::Type("string".into()),
                    multivalued: false,
                    required: true,
                    identifier: true,
                    key: false,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .add_slot(
                "Person",
                SlotDef {
                    name: "name".into(),
                    range: RangeKind::Type("string".into()),
                    multivalued: false,
                    required: false,
                    identifier: false,
                    key: false,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .add_slot(
                "Person",
                SlotDef {
                    name: "age".into(),
                    range: RangeKind::Type("integer".into()),
                    multivalued: false,
                    required: false,
                    identifier: false,
                    key: false,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .add_slot(
                "Person",
                SlotDef {
                    name: "status".into(),
                    range: RangeKind::Enum("StatusEnum".into()),
                    multivalued: false,
                    required: false,
                    identifier: false,
                    key: false,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .add_slot(
                "Person",
                SlotDef {
                    name: "friends".into(),
                    range: RangeKind::Class("Person".into()),
                    multivalued: true,
                    required: false,
                    identifier: false,
                    key: false,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .add_class(ClassDef {
                name: "Address".into(),
                tree_root: false,
                is_a: None,
                mixins: vec![],
            })
            .add_slot(
                "Address",
                SlotDef {
                    name: "street".into(),
                    range: RangeKind::Type("string".into()),
                    multivalued: false,
                    required: true,
                    identifier: false,
                    key: false,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .add_slot(
                "Address",
                SlotDef {
                    name: "city".into(),
                    range: RangeKind::Type("string".into()),
                    multivalued: false,
                    required: false,
                    identifier: false,
                    key: false,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .build()
    }

    #[test]
    fn get_class_returns_def() {
        let schema = build_test_schema();
        let cls = schema.get_class("Person").unwrap();
        assert_eq!(cls.name, "Person");
        assert!(cls.tree_root);
        assert!(cls.is_a.is_none());
    }

    #[test]
    fn get_class_unknown_is_err() {
        let schema = build_test_schema();
        let err = schema.get_class("NoSuchClass").unwrap_err();
        assert!(matches!(err, SchemaError::ClassNotFound(_)));
    }

    #[test]
    fn all_class_names_contains_registered_classes() {
        let schema = build_test_schema();
        let mut names = schema.all_class_names();
        names.sort();
        assert_eq!(names, vec!["Address", "Person"]);
    }

    #[test]
    fn tree_root_class_finds_root() {
        let schema = build_test_schema();
        assert_eq!(schema.tree_root_class(), Some("Person".to_owned()));
    }

    #[test]
    fn tree_root_class_none_when_no_root() {
        let schema = InMemorySchemaBuilder::new()
            .add_class(ClassDef {
                name: "A".into(),
                tree_root: false,
                is_a: None,
                mixins: vec![],
            })
            .build();
        assert!(schema.tree_root_class().is_none());
    }

    #[test]
    fn induced_slots_returns_all_slots() {
        let schema = build_test_schema();
        let slots = schema.induced_slots("Person").unwrap();
        let names: Vec<&str> = slots.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"id"));
        assert!(names.contains(&"name"));
        assert!(names.contains(&"age"));
        assert!(names.contains(&"status"));
        assert!(names.contains(&"friends"));
        assert_eq!(slots.len(), 5);
    }

    #[test]
    fn induced_slots_unknown_class_is_err() {
        let schema = build_test_schema();
        assert!(matches!(
            schema.induced_slots("Ghost").unwrap_err(),
            SchemaError::ClassNotFound(_)
        ));
    }

    #[test]
    fn induced_slot_returns_correct_slot() {
        let schema = build_test_schema();
        let slot = schema.induced_slot("age", "Person").unwrap();
        assert_eq!(slot.name, "age");
        assert_eq!(slot.range, RangeKind::Type("integer".into()));
        assert!(!slot.multivalued);
        assert!(!slot.required);
    }

    #[test]
    fn induced_slot_multivalued_flag() {
        let schema = build_test_schema();
        let slot = schema.induced_slot("friends", "Person").unwrap();
        assert!(slot.multivalued);
        assert_eq!(slot.range_class(), Some("Person"));
    }

    #[test]
    fn induced_slot_unknown_slot_is_err() {
        let schema = build_test_schema();
        assert!(matches!(
            schema.induced_slot("nonexistent", "Person").unwrap_err(),
            SchemaError::SlotNotFound { .. }
        ));
    }

    #[test]
    fn underscore_matches_formatutils() {
        // `ws_pattern.sub("_", txt.strip()).replace(",", "").replace("-", "_")`
        assert_eq!(underscore("lives at"), "lives_at");
        assert_eq!(underscore("  a \t b  "), "a_b");
        assert_eq!(underscore("a-b,c"), "a_bc");
        assert_eq!(underscore("plain"), "plain");
    }

    /// A provider over [`build_test_schema`] that keeps top-level slots and
    /// `slot_name_mappings()` apart, as `SchemaViewProvider` does.
    struct WithSlotDefinitions(InMemorySchema);

    impl SchemaProvider for WithSlotDefinitions {
        fn get_class(&self, class_name: &str) -> SchemaResult<ClassDef> {
            self.0.get_class(class_name)
        }
        fn all_class_names(&self) -> Vec<String> {
            self.0.all_class_names()
        }
        fn induced_slots(&self, class_name: &str) -> SchemaResult<Vec<SlotDef>> {
            self.0.induced_slots(class_name)
        }
        fn identifier_slot(&self, class_name: &str) -> SchemaResult<Option<SlotDef>> {
            self.0.identifier_slot(class_name)
        }
        fn induced_slot(&self, slot_name: &str, class_name: &str) -> SchemaResult<SlotDef> {
            self.0.induced_slot(slot_name, class_name)
        }
        fn get_enum(&self, enum_name: &str) -> SchemaResult<EnumDef> {
            self.0.get_enum(enum_name)
        }
        fn all_enum_names(&self) -> Vec<String> {
            self.0.all_enum_names()
        }
        fn all_type_names(&self) -> Vec<String> {
            self.0.all_type_names()
        }
        fn has_slot_definition(&self, slot_name: &str) -> bool {
            ["top slot", "top_level"].contains(&slot_name)
        }
        fn slot_name_mapping(&self, slot_name: &str) -> Option<String> {
            ["top slot", "other attr", "id"]
                .into_iter()
                .rfind(|name| underscore(name) == slot_name)
                .map(str::to_owned)
        }
    }

    #[test]
    fn check_induced_slot_follows_induced_slot() {
        let sp = WithSlotDefinitions(build_test_schema());
        let no_such = |name: &str| {
            Err(format!(
                "ValueError: No such slot {name} as an attribute of Person ancestors or as a \
                 slot definition in the schema"
            ))
        };
        // An attribute of the class, a top-level definition, and a name
        // `slot_name_mappings()` leads to a top-level definition all resolve.
        assert_eq!(check_induced_slot(&sp, "id", "Person"), Ok(()));
        assert_eq!(check_induced_slot(&sp, "top_level", "Person"), Ok(()));
        assert_eq!(check_induced_slot(&sp, "top_slot", "Person"), Ok(()));
        // A name leading to another class's attribute raises, naming the canonical slot.
        assert_eq!(
            check_induced_slot(&sp, "other_attr", "Person"),
            no_such("other attr")
        );
        assert_eq!(
            check_induced_slot(&sp, "nosuch", "Person"),
            no_such("nosuch")
        );
        // Without top-level slots or name mappings only the class's own slots resolve.
        let plain = build_test_schema();
        assert_eq!(check_induced_slot(&plain, "id", "Person"), Ok(()));
        assert_eq!(
            check_induced_slot(&plain, "top_level", "Person"),
            no_such("top_level")
        );
    }

    #[test]
    fn identifier_slot_found() {
        let schema = build_test_schema();
        let slot = schema.identifier_slot("Person").unwrap().unwrap();
        assert_eq!(slot.name, "id");
        assert!(slot.identifier);
    }

    #[test]
    fn identifier_slot_none_when_absent() {
        let schema = build_test_schema();
        let result = schema.identifier_slot("Address").unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn identifier_slot_uses_key_flag() {
        let schema = InMemorySchemaBuilder::new()
            .add_class(ClassDef {
                name: "Thing".into(),
                tree_root: false,
                is_a: None,
                mixins: vec![],
            })
            .add_slot(
                "Thing",
                SlotDef {
                    name: "code".into(),
                    range: RangeKind::Type("string".into()),
                    multivalued: false,
                    required: true,
                    identifier: false,
                    key: true,
                    unit: None,
                    any_of_enums: vec![],
                    inlined: false,
                    inlined_as_list: false,
                },
            )
            .build();
        let slot = schema.identifier_slot("Thing").unwrap().unwrap();
        assert_eq!(slot.name, "code");
        assert!(slot.key);
    }

    #[test]
    fn get_enum_returns_permissible_values() {
        let schema = build_test_schema();
        let e = schema.get_enum("StatusEnum").unwrap();
        assert_eq!(e.name, "StatusEnum");
        assert_eq!(e.permissible_values.len(), 2);
        let texts: Vec<&str> = e
            .permissible_values
            .iter()
            .map(|p| p.text.as_str())
            .collect();
        assert!(texts.contains(&"Active"));
        assert!(texts.contains(&"Inactive"));
    }

    #[test]
    fn get_enum_meaning_curie() {
        let schema = build_test_schema();
        let e = schema.get_enum("StatusEnum").unwrap();
        let active = e
            .permissible_values
            .iter()
            .find(|p| p.text == "Active")
            .unwrap();
        assert_eq!(active.meaning.as_deref(), Some("ex:Active"));
    }

    #[test]
    fn get_enum_unknown_is_err() {
        let schema = build_test_schema();
        assert!(matches!(
            schema.get_enum("NoEnum").unwrap_err(),
            SchemaError::EnumNotFound(_)
        ));
    }

    #[test]
    fn all_enum_names_returns_registered() {
        let schema = build_test_schema();
        assert_eq!(schema.all_enum_names(), vec!["StatusEnum"]);
    }

    #[test]
    fn all_type_names_contains_registered() {
        let schema = build_test_schema();
        let mut types = schema.all_type_names();
        types.sort();
        assert_eq!(types, vec!["integer", "string"]);
    }

    #[test]
    fn slot_range_helpers() {
        let schema = build_test_schema();

        let id_slot = schema.induced_slot("id", "Person").unwrap();
        assert_eq!(id_slot.range_type(), Some("string"));
        assert!(id_slot.range_class().is_none());
        assert!(id_slot.range_enum().is_none());
        assert!(!id_slot.is_object_range());

        let status_slot = schema.induced_slot("status", "Person").unwrap();
        assert_eq!(status_slot.range_enum(), Some("StatusEnum"));
        assert!(status_slot.range_class().is_none());
        assert!(status_slot.range_type().is_none());

        let friends_slot = schema.induced_slot("friends", "Person").unwrap();
        assert_eq!(friends_slot.range_class(), Some("Person"));
        assert!(friends_slot.is_object_range());
        assert!(friends_slot.range_type().is_none());
        assert!(friends_slot.range_enum().is_none());
    }

    #[test]
    fn trait_object_dispatch() {
        let schema = build_test_schema();
        let provider: &dyn SchemaProvider = &schema;
        assert!(provider.get_class("Person").is_ok());
        assert_eq!(provider.tree_root_class(), Some("Person".to_owned()));
    }

    #[test]
    fn any_of_enums_field_carried() {
        let schema = InMemorySchemaBuilder::new()
            .add_class(ClassDef {
                name: "Container".into(),
                tree_root: false,
                is_a: None,
                mixins: vec![],
            })
            .add_slot(
                "Container",
                SlotDef {
                    name: "value".into(),
                    range: RangeKind::None,
                    multivalued: false,
                    inlined: false,
                    inlined_as_list: false,
                    required: false,
                    identifier: false,
                    key: false,
                    unit: None,
                    any_of_enums: vec!["ColorEnum".into(), "SizeEnum".into()],
                },
            )
            .build();

        let slot = schema.induced_slot("value", "Container").unwrap();
        assert_eq!(slot.any_of_enums, vec!["ColorEnum", "SizeEnum"]);
    }
}
