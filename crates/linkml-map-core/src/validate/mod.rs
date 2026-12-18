//! Semantic validation of a transformation spec against source/target schemas.
//!
//! Native port of the *semantic* layer of Python `linkml_map.validator`
//! (commit `5a42c2af67`) — `validate_spec_semantics` and its helpers
//! (`_validate_class_derivation`, `_build_joined_class_map`,
//! `_check_cross_table_join`, `_check_class_inheritance_refs`,
//! `_validate_slot_derivation`, `_validate_enum_derivation`), plus the two
//! expression-reference extractors in [`expr_refs`].
//!
//! Later upstream validator changes ported on top: `cbf2f97` (dotted references
//! through joined tables), `e373d93` (`_check_join_keys`), `b332fc7`
//! (`range-override`), the `unknown-range` check of `f299f3a`, and the v0.6.0
//! `type-coercion` warning for a string-typed source slot used in arithmetic (#289).
//!
//! # What this checks
//!
//! Given a spec and the source and/or target [`SchemaProvider`]s, it
//! cross-references every derivation to catch mistakes that would otherwise
//! surface as silent nulls (a typo'd `populated_from`, an unresolvable `expr`
//! reference) or a runtime error at transform time:
//!
//! - target class / slot / enum names exist in the target schema;
//! - `populated_from` class / slot / enum names exist in the source schema;
//! - bare-name and `{alias.field}` expression references resolve to a source
//!   slot or a joined class's slot;
//! - a nested cross-table `populated_from` can be joined (explicit `joins:`,
//!   or an inferable implicit join key — reusing
//!   [`crate::normalize::join_utils`]);
//! - `is_a` / `mixins` refs resolve to a spec-internal class derivation or a
//!   target-schema class;
//! - every required target slot has a derivation.
//!
//! # Divergences from upstream (dict → typed struct)
//!
//! Upstream works off a *normalized dict*; this port works off the already
//! deserialized [`TransformationSpecification`] (serde has done the structural
//! validation the dict form needed). Consequently:
//!
//! - The JSON-Schema structural layer and the deprecated-field scan are **not**
//!   ported (serde rejects unknown/mis-typed fields at deserialize time, and
//!   the deprecated `sources`/`derived_from`/`object_derivations` fields do not
//!   exist in this crate's datamodel).
//! - `class_derivations` is a `Vec`, and `slot_derivations` / nested
//!   `class_derivations` / `enum_derivations` are `IndexMap`s whose `name`
//!   field is injected from the map key at deserialize time — so this port
//!   reads `.name` directly instead of upstream's `_iter_derivation_dicts`.
//!
//! It does not affect engine output. `map-data`, `compile`, `derive-schema` and `invert` run
//! it as upstream's CLI pre-flight (`cli.py::_pre_flight_validate`), over the spec pydantic
//! has built. `validate-spec` checks the normalised dict itself, as upstream does, with the
//! dict-level port in `linkml-map-cli` (`semantic.rs`), which shares this module's schema
//! queries.
//!
//! # Exceptions
//!
//! Upstream reads the schemas through `SchemaView`, whose `class_induced_slots` walks a
//! class's ancestors and raises `ValueError: No such class: "X"` for an `is_a` or mixin
//! naming a class the schema lacks; nothing in the validator catches it. The checks here
//! raise it at the same points (see [`check_class_ancestors`]), so a spec over such a
//! schema fails with the same error instead of producing findings. Likewise
//! `SchemaView.type_ancestors` raises `ValueError: No such type: "X"` for a `typeof` chain
//! naming a type the schema lacks, which the string-typed slot check and the
//! `range-override` check reach (see [`crate::schema::checked_type_ancestors`]).

mod enum_literals;
pub mod expr_refs;
mod identifiers;
mod scan;

use std::collections::BTreeSet;
use std::fmt;

use crate::datamodel::{ClassDerivation, SlotDerivation, TransformationSpecification};
use crate::error::{Error, Result};
use crate::normalize::join_utils::resolve_join;
use crate::schema::{SchemaError, SchemaProvider, checked_type_ancestors, coercible_datatype};

use expr_refs::{
    extract_expr_arithmetic_slots, extract_expr_attribute_references, extract_expr_slot_references,
};

pub use scan::check_deprecated_fields;
pub(crate) use scan::py_truthy;

// ── ValidationMessage ─────────────────────────────────────────────────────────

/// Severity of a [`ValidationMessage`]. Mirrors the Python
/// `Literal["error", "warning", "info"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        })
    }
}

/// A single validation finding with severity and location context.
///
/// Mirrors the Python `ValidationMessage` dataclass. `category` is an optional
/// tag downstream consumers can group/filter on. The [`fmt::Display`] impl
/// reproduces Python `__str__`: `"{path}: [{severity}] {message}"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationMessage {
    pub severity: Severity,
    pub path: String,
    pub message: String,
    pub category: Option<String>,
}

impl ValidationMessage {
    pub fn new(severity: Severity, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity,
            path: path.into(),
            message: message.into(),
            category: None,
        }
    }

    /// Tag this message with a `category` downstream consumers can group on.
    pub fn with_category(mut self, category: &str) -> Self {
        self.category = Some(category.to_owned());
        self
    }
}

impl fmt::Display for ValidationMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: [{}] {}", self.path, self.severity, self.message)
    }
}

// ── entry point ───────────────────────────────────────────────────────────────

/// Shared, precomputed context threaded through the recursive validation.
///
/// Mirrors the keyword arguments upstream precomputes once and threads through
/// `_validate_class_derivation` (`derivation_pool`, `source_all_classes`,
/// `target_all_classes`) so nested derivations don't rebuild them.
struct Ctx<'a> {
    /// The spec being validated (for `mint_ids` / `class_defaults` and the
    /// top-level derivation pool; see [`identifiers`]).
    spec: &'a TransformationSpecification,
    source: Option<&'a dyn SchemaProvider>,
    target: Option<&'a dyn SchemaProvider>,
    strict: bool,
    /// Names of all top-level class derivations (the `is_a`/`mixins` pool).
    pool: BTreeSet<String>,
    source_classes: BTreeSet<String>,
    target_classes: BTreeSet<String>,
    target_enums: BTreeSet<String>,
    /// Names a slot derivation's `range` may use: elements of either schema,
    /// plus the spec's own derivations.
    known_ranges: BTreeSet<String>,
}

/// Validate a spec's references against the source and/or target schemas.
///
/// Native port of Python `validator.validate_spec_semantics`. Pass whichever
/// schemas are available; with neither, no semantic messages are produced.
/// When `strict` is true, unresolved expression references are reported as
/// [`Severity::Error`] instead of [`Severity::Warning`].
///
/// # Errors
/// The `ValueError` upstream's `SchemaView` raises while the checks read a class whose
/// ancestry names a class the schema lacks (see [`check_class_ancestors`]).
pub fn validate_spec_semantics(
    spec: &TransformationSpecification,
    source_schema: Option<&dyn SchemaProvider>,
    target_schema: Option<&dyn SchemaProvider>,
    strict: bool,
) -> Result<Vec<ValidationMessage>> {
    let mut messages = Vec::new();

    if source_schema.is_none() && target_schema.is_none() {
        return Ok(messages);
    }

    let known_ranges = collect_known_ranges(spec, source_schema, target_schema);
    let ctx = Ctx {
        spec,
        source: source_schema,
        target: target_schema,
        strict,
        pool: collect_class_derivation_pool(spec),
        source_classes: source_schema.map(class_name_set).unwrap_or_default(),
        target_classes: target_schema.map(class_name_set).unwrap_or_default(),
        target_enums: target_schema
            .map(|sv| sv.all_enum_names().into_iter().collect())
            .unwrap_or_default(),
        known_ranges,
    };

    identifiers::check_class_defaults(&ctx, &mut messages);

    for cd in spec.class_derivations.iter().flatten() {
        validate_class_derivation(&ctx, cd, None, "", &mut messages)?;
    }

    for ed in spec.enum_derivations.iter().flatten().map(|(_, v)| v) {
        validate_enum_derivation(&ctx, ed, &mut messages);
    }

    Ok(messages)
}

/// Names a slot derivation's `range` may use: elements of either schema, plus
/// the spec's own derivations, which range inference assigns to nested-object
/// slots. Mirrors the `known_ranges` set built in Python
/// `validate_spec_semantics` (upstream f299f3a).
fn collect_known_ranges(
    spec: &TransformationSpecification,
    source: Option<&dyn SchemaProvider>,
    target: Option<&dyn SchemaProvider>,
) -> BTreeSet<String> {
    let mut known = collect_class_derivation_pool(spec);
    known.extend(
        spec.enum_derivations
            .iter()
            .flatten()
            .map(|(_, ed)| ed.name.clone()),
    );
    for sv in [source, target].into_iter().flatten() {
        known.extend(sv.all_type_names());
        known.extend(sv.all_class_names());
        known.extend(sv.all_enum_names());
    }
    known
}

/// Names of all top-level class derivations. Mirrors Python
/// `_collect_class_derivation_pool` — only the top-level list, matching the
/// runtime's `_find_class_derivation_by_name`.
fn collect_class_derivation_pool(spec: &TransformationSpecification) -> BTreeSet<String> {
    spec.class_derivations
        .iter()
        .flatten()
        .map(|cd| cd.name.clone())
        .collect()
}

// ── helpers over the schema provider ────────────────────────────────────────

/// All class names of a schema as a set.
fn class_name_set(sv: &dyn SchemaProvider) -> BTreeSet<String> {
    sv.all_class_names().into_iter().collect()
}

/// The induced (inheritance-resolved) slot names of `class_name`, or empty on a
/// lookup error. Mirrors `{s.name for s in sv.class_induced_slots(class_name)}`.
///
/// # Errors
/// As [`check_class_ancestors`], which `class_induced_slots` runs first; then the
/// `ValueError` its `induced_slot` raises for a listed slot the schema does not define
/// (validator.py L691/L724, schemaview.py L1871-1876).
// gate:internal — shared with the CLI's dict-level `validate-spec` checks.
pub fn induced_slot_names(sv: &dyn SchemaProvider, class_name: &str) -> Result<BTreeSet<String>> {
    check_class_ancestors(sv, class_name)?;
    // The provider reports only a name no mapping resolves, for which the induced-slot lookup
    // raises upstream's `ValueError`.
    if let Some(name) = sv.undefined_class_slot(class_name) {
        crate::schema::check_induced_slot(sv, &name, class_name).map_err(Error::Python)?;
    }
    Ok(sv
        .induced_slots(class_name)
        .map(|slots| slots.into_iter().map(|s| s.name).collect())
        .unwrap_or_default())
}

/// Fail as upstream's `SchemaView.class_ancestors(class_name)` does, which
/// `class_induced_slots` (through `class_slots`) and the join-key inference (through
/// `find_common_columns`) run before anything else.
///
/// PARITY: linkml_runtime `schemaview.py` `class_ancestors` is `_closure(class_parents,
/// class_name)`: reflexive and depth-first (the last parent pushed is visited first), each
/// class's parents being its mixins, then its `is_a`. `class_parents` looks the visited class
/// up with `get_class(name, strict=True)`, which raises for a name the schema does not define
/// (L869-871). The schema providers resolve a class whose ancestry is broken without
/// complaint, so the walk is redone here over [`SchemaProvider::get_class`].
///
/// # Errors
/// `ValueError: No such class: "<name>"` for the first missing class the walk visits.
// gate:internal — shared with the CLI's dict-level `validate-spec` checks.
pub fn check_class_ancestors(sv: &dyn SchemaProvider, class_name: &str) -> Result<()> {
    let mut seen: BTreeSet<String> = BTreeSet::from([class_name.to_owned()]);
    let mut todo = vec![class_name.to_owned()];
    while let Some(name) = todo.pop() {
        let class = sv.get_class(&name).map_err(|e| match e {
            // A class whose slots cannot be induced: `class_induced_slots`' `ValueError`.
            SchemaError::Other(message) if message.starts_with("ValueError: No such slot ") => {
                Error::Python(message)
            }
            _ => Error::Python(format!("ValueError: No such class: \"{name}\"")),
        })?;
        // `rv_set` and `visited` together hold exactly the names pushed so far.
        for parent in class.mixins.into_iter().chain(class.is_a) {
            if seen.insert(parent.clone()) {
                todo.push(parent);
            }
        }
    }
    Ok(())
}

/// The single-valued source slots of `class_name` whose range is a string-based type:
/// upstream's `source_string_scalar_slots`, built with `_slot_is_string_typed`.
///
/// # Errors
/// The `ValueError` of [`checked_type_ancestors`] for a range whose `typeof` chain names a
/// type the schema lacks (multivalued slots are not looked at).
// gate:internal — shared with the CLI's dict-level `validate-spec` checks.
pub fn string_scalar_slot_names(
    sv: &dyn SchemaProvider,
    class_name: &str,
) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let Ok(slots) = sv.induced_slots(class_name) else {
        return Ok(names);
    };
    for slot in slots {
        if slot.multivalued {
            continue;
        }
        let range = slot
            .range
            .name()
            .map(str::to_owned)
            .or_else(|| sv.default_range());
        if slot_is_string_typed(sv, range.as_deref())? {
            names.insert(slot.name);
        }
    }
    Ok(names)
}

/// Whether a range resolves to a string-based scalar type: a type with `base: str` on its
/// `typeof` chain. Classes, enums and unresolvable ranges are not. Mirrors Python
/// `validator._slot_is_string_typed`.
fn slot_is_string_typed(sv: &dyn SchemaProvider, range: Option<&str>) -> Result<bool> {
    let Some(range) = range.filter(|r| sv.has_type(r)) else {
        return Ok(false);
    };
    Ok(checked_type_ancestors(sv, range)?
        .iter()
        .any(|ancestor| sv.type_base(ancestor).as_deref() == Some("str")))
}

/// Slot derivations of a class derivation, in declaration order.
fn slot_derivations(cd: &ClassDerivation) -> Vec<&SlotDerivation> {
    cd.slot_derivations
        .iter()
        .flatten()
        .map(|(_, v)| v)
        .collect()
}

/// Nested class derivations declared under a slot derivation, in order.
fn nested_class_derivations(sd: &SlotDerivation) -> impl Iterator<Item = &ClassDerivation> {
    sd.class_derivations.iter().flatten()
}

/// The effective source class of a class derivation: `populated_from`, falling
/// back to its own name (the identity case the runtime uses when
/// `populated_from` is omitted).
fn effective_source(cd: &ClassDerivation) -> Option<&str> {
    cd.populated_from
        .as_deref()
        .or(Some(cd.name.as_str()))
        .filter(|s| !s.is_empty())
}

// ── class derivation ────────────────────────────────────────────────────────

/// Validate one class derivation, recursing into nested class derivations.
/// Mirrors Python `_validate_class_derivation`.
fn validate_class_derivation(
    ctx: &Ctx,
    cd: &ClassDerivation,
    parent_cd: Option<&ClassDerivation>,
    parent_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> Result<()> {
    let cd_name = cd.name.as_str();
    let cd_path = if parent_path.is_empty() {
        format!("class_derivations[{cd_name}]")
    } else {
        format!("{parent_path}.class_derivations[{cd_name}]")
    };

    // Cross-table check for nested CDs (upstream #211).
    if let Some(parent) = parent_cd {
        check_cross_table_join(ctx, cd, parent, &cd_path, messages)?;
    }

    // is_a / mixins resolution (upstream #219).
    check_class_inheritance_refs(ctx, cd, &cd_path, messages);

    // Target: class name should exist.
    let mut target_class_slots: Option<BTreeSet<String>> = None;
    if let Some(target) = ctx.target {
        if !ctx.target_classes.contains(cd_name) {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &cd_path,
                format!("Target class '{cd_name}' not found in target schema"),
            ));
        } else {
            target_class_slots = Some(induced_slot_names(target, cd_name)?);
        }
    }

    // Source: populated_from class should exist.
    let mut source_class_slots: Option<BTreeSet<String>> = None;
    let mut resolved_source_class: Option<&str> = None;
    if let (Some(_), Some(source_class)) = (ctx.source, cd.populated_from.as_deref()) {
        if !ctx.source_classes.contains(source_class) {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &cd_path,
                format!(
                    "Source class '{source_class}' (populated_from) not found in source schema"
                ),
            ));
        } else {
            resolved_source_class = Some(source_class);
        }
    }

    // Fallback when source_sv is provided but no populated_from: nested CDs
    // inherit the parent's effective source; top-level CDs use identity
    // (cd_name). Mirrors the runtime's _derive_nested_objects behaviour.
    if ctx.source.is_some() && cd.populated_from.is_none() && resolved_source_class.is_none() {
        let fallback = match parent_cd {
            Some(parent) => parent
                .populated_from
                .as_deref()
                .unwrap_or(parent.name.as_str()),
            None => cd_name,
        };
        if !fallback.is_empty() && ctx.source_classes.contains(fallback) {
            resolved_source_class = Some(fallback);
        }
    }

    // Single-valued, string-typed source slots: their arithmetic use is coerced to a number
    // at runtime (#285), so it is flagged below.
    let mut source_string_scalar_slots: Option<BTreeSet<String>> = None;
    if let (Some(source), Some(class_name)) = (ctx.source, resolved_source_class) {
        source_class_slots = Some(induced_slot_names(source, class_name)?);
        source_string_scalar_slots = Some(string_scalar_slot_names(source, class_name)?);
    }

    check_join_keys(ctx, cd, resolved_source_class, &cd_path, messages)?;

    let sds = slot_derivations(cd);

    // alias -> (joined class, slot set) for cross-table expression checks.
    let joined_class_slots = build_joined_class_map(ctx, cd, &sds)?;

    for sd in &sds {
        validate_slot_derivation(
            ctx,
            sd,
            cd_name,
            &cd_path,
            source_class_slots.as_ref(),
            source_string_scalar_slots.as_ref(),
            target_class_slots.as_ref(),
            &joined_class_slots,
            messages,
        );

        let sd_path = format!("{cd_path}.slot_derivations[{}]", sd.name);
        check_range_exists(ctx, sd, &sd_path, messages);
        if let (Some(target), Some(target_slots)) = (ctx.target, target_class_slots.as_ref())
            && target_slots.contains(&sd.name)
        {
            check_range_override(ctx, sd, cd_name, target, &sd_path, messages)?;
            enum_literals::check_enum_literals(ctx, sd, cd_name, target, &sd_path, messages);
        }
        for nested in nested_class_derivations(sd) {
            validate_class_derivation(ctx, nested, Some(cd), &sd_path, messages)?;
        }
    }

    // Identifier slots must be derived or minted; other required target slots
    // with no derivation are a warning (upstream #342 reworked this block).
    if let (Some(target), Some(_)) = (ctx.target, target_class_slots.as_ref()) {
        identifiers::check_underived_slots(ctx, target, cd, &cd_path, messages);
    }
    Ok(())
}

/// Resolved joined class for an alias: `(class_name, Some(slot_set))`, or
/// `(class_name, None)` when the class can't be resolved in the source schema.
type JoinedClass = (String, Option<BTreeSet<String>>);

/// Map alias -> resolved joined class + slot set, combining explicit `joins:`
/// aliases and the implicit nested-CD `populated_from` targets the runtime's
/// normalization will synthesize joins for. Mirrors Python
/// `_build_joined_class_map`.
fn build_joined_class_map(
    ctx: &Ctx,
    cd: &ClassDerivation,
    sds: &[&SlotDerivation],
) -> Result<std::collections::BTreeMap<String, JoinedClass>> {
    let mut result: std::collections::BTreeMap<String, JoinedClass> =
        std::collections::BTreeMap::new();

    for (alias, spec) in cd.joins.iter().flatten() {
        let joined_class = spec.class_named.clone().unwrap_or_else(|| alias.clone());
        let entry = resolve_joined_class(ctx, joined_class)?;
        result.insert(alias.clone(), entry);
    }

    // Identity case: populated_from omitted -> the CD's own name is the source.
    if let Some(source) = ctx.source
        && let Some(parent_source) = effective_source(cd)
    {
        for sd in sds {
            for nested in nested_class_derivations(sd) {
                if let Some(nested_source) = nested.populated_from.as_deref()
                    && nested_source != parent_source
                    && !result.contains_key(nested_source)
                {
                    let entry = resolve_joined_class(ctx, nested_source.to_string())?;
                    result.insert(nested_source.to_string(), entry);
                }
            }
        }

        // Implicit join targets named by a dotted reference — `populated_from:
        // Other.slot` or `{Other.slot}` in an expression, where `Other` is
        // another source class rather than a slot (upstream cbf2f97).
        let source_slots = if ctx.source_classes.contains(parent_source) {
            induced_slot_names(source, parent_source)?
        } else {
            BTreeSet::new()
        };
        for sd in sds {
            let mut bases: BTreeSet<String> = sd
                .expr
                .as_deref()
                .filter(|e| !e.is_empty())
                .map(|e| {
                    // `extract_expr_attribute_references` -> `_scan_expr`.
                    crate::expr::pywarn::scan_expr(e);
                    extract_expr_attribute_references(e).into_keys().collect()
                })
                .unwrap_or_default();
            if let Some((base, _)) = sd
                .populated_from
                .as_deref()
                .and_then(|pf| pf.split_once('.'))
            {
                bases.insert(base.to_owned());
            }
            // Python: `bases - source_slots - set(result) - {parent_source}`,
            // evaluated before this `sd`'s additions land in `result`.
            let new_bases: Vec<String> = bases
                .into_iter()
                .filter(|b| {
                    !source_slots.contains(b) && !result.contains_key(b) && b != parent_source
                })
                .collect();
            for base in new_bases {
                if ctx.source_classes.contains(&base) {
                    let slots = induced_slot_names(source, &base)?;
                    result.insert(base.clone(), (base, Some(slots)));
                }
            }
        }
    }

    Ok(result)
}

/// Resolve a joined class name to `(name, Some(slots))` when it exists in the
/// source schema, else `(name, None)`.
fn resolve_joined_class(ctx: &Ctx, joined_class: String) -> Result<JoinedClass> {
    Ok(match ctx.source {
        Some(source) if ctx.source_classes.contains(&joined_class) => {
            let slots = induced_slot_names(source, &joined_class)?;
            (joined_class, Some(slots))
        }
        _ => (joined_class, None),
    })
}

/// An optional string key, treating `""` as absent (Python truthiness).
fn non_empty(key: &Option<String>) -> Option<&str> {
    key.as_deref().filter(|v| !v.is_empty())
}

/// Check that each entry of a class derivation's `joins:` has keys that resolve.
///
/// An entry needs `join_on`, or both `source_key` and `lookup_key`; without them
/// the runtime raises. A key that isn't a slot on its class passes that check but
/// silently resolves every joined value to null, so it is reported too:
/// `source_key` against the primary class, `lookup_key` against the joined class,
/// and `join_on` against both. `primary_class` is the class the derivation reads
/// rows from, or `None` if unresolved. Mirrors Python `_check_join_keys`
/// (upstream e373d93).
fn check_join_keys(
    ctx: &Ctx,
    cd: &ClassDerivation,
    primary_class: Option<&str>,
    cd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> Result<()> {
    for (alias, join_spec) in cd.joins.iter().flatten() {
        let join_path = format!("{cd_path}.joins[{alias}]");
        // PARITY: Python truthiness — an empty string counts as missing.
        let join_on = non_empty(&join_spec.join_on);
        let source_key = non_empty(&join_spec.source_key);
        let lookup_key = non_empty(&join_spec.lookup_key);
        if join_on.is_none() && !(source_key.is_some() && lookup_key.is_some()) {
            messages.push(ValidationMessage::new(
                Severity::Warning,
                &join_path,
                format!(
                    "Join spec for '{alias}' is missing keys: must specify 'join_on' or both \
                     'source_key' and 'lookup_key'. Runtime will raise ValueError."
                ),
            ));
            continue;
        }
        let joined_class = non_empty(&join_spec.class_named).unwrap_or(alias.as_str());
        let (Some(source), Some(primary_class)) = (ctx.source, primary_class) else {
            continue;
        };
        if !ctx.source_classes.contains(primary_class) || !ctx.source_classes.contains(joined_class)
        {
            continue;
        }
        let primary_slots = induced_slot_names(source, primary_class)?;
        let joined_slots = induced_slot_names(source, joined_class)?;
        let key_checks: [(&str, &str, &BTreeSet<String>, &str); 2] = match join_on {
            Some(k) => [
                ("join_on", k, &primary_slots, primary_class),
                ("join_on", k, &joined_slots, joined_class),
            ],
            None => [
                (
                    "source_key",
                    source_key.unwrap_or_default(),
                    &primary_slots,
                    primary_class,
                ),
                (
                    "lookup_key",
                    lookup_key.unwrap_or_default(),
                    &joined_slots,
                    joined_class,
                ),
            ],
        };
        for (key_label, key_value, slot_set, class_name) in key_checks {
            if slot_set.contains(key_value) {
                continue;
            }
            messages.push(ValidationMessage::new(
                Severity::Warning,
                &join_path,
                format!(
                    "Join spec for '{alias}': '{key_label}={key_value}' is not a slot on \
                     source class '{class_name}'. Runtime will silently resolve cross-table \
                     values to null."
                ),
            ));
        }
    }
    Ok(())
}

/// Diagnose a nested CD referencing a different source table than its parent.
/// Mirrors Python `_check_cross_table_join`.
fn check_cross_table_join(
    ctx: &Ctx,
    nested_cd: &ClassDerivation,
    parent_cd: &ClassDerivation,
    nested_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> Result<()> {
    let Some(nested_source) = nested_cd.populated_from.as_deref() else {
        return Ok(());
    };
    let Some(parent_source) = effective_source(parent_cd) else {
        return Ok(());
    };
    if nested_source == parent_source {
        return Ok(());
    }

    // An explicit join covers the nested source; its keys are checked with the
    // parent's other joins in `check_join_keys`.
    if parent_cd
        .joins
        .as_ref()
        .is_some_and(|j| j.contains_key(nested_source))
    {
        return Ok(());
    }

    let Some(source) = ctx.source else {
        return Ok(());
    };
    if !ctx.source_classes.contains(parent_source) || !ctx.source_classes.contains(nested_source) {
        // Missing-class errors are emitted elsewhere; can't predict joinability.
        return Ok(());
    }
    messages.push(join_resolution_message(
        source,
        parent_source,
        nested_source,
        nested_path,
    )?);
    Ok(())
}

/// The finding of `_check_cross_table_join` once both classes are known source classes and no
/// explicit join covers the nested one: `resolve_join(source_sv, parent_source, nested_source)`
/// gives an `info` naming the implicit join key, or a `warning` with the reason none can be
/// picked.
///
/// # Errors
/// As [`check_class_ancestors`], which `find_common_columns` reaches first for the parent's
/// class, then for the nested one.
// gate:internal — shared with the CLI's dict-level `validate-spec` checks.
pub fn join_resolution_message(
    source: &dyn SchemaProvider,
    parent_source: &str,
    nested_source: &str,
    nested_path: &str,
) -> Result<ValidationMessage> {
    // PARITY: `resolve_join` starts with `find_common_columns`, which reads
    // `class_induced_slots` of the parent's class, then of the nested one.
    check_class_ancestors(source, parent_source)?;
    check_class_ancestors(source, nested_source)?;

    // PARITY: validator.py L1061 calls `resolve_join` (join_utils.py L117-157), which prefers a
    // shared subject-id column (`SUBJECT_KEY_CANDIDATES`) before `pick_join_key`, and joins the
    // sorted candidates unquoted (`", ".join(sorted(common))`).
    let resolution = resolve_join(source, parent_source, nested_source);
    if let Some(key) = resolution.key {
        return Ok(ValidationMessage::new(
            Severity::Info,
            nested_path,
            format!(
                "Nested 'populated_from={nested_source}' differs from parent \
                 'populated_from={parent_source}'. No explicit join entry for \
                 '{nested_source}'; implicit join will be synthesized on column '{key}'. \
                 Consider declaring the join explicitly."
            ),
        ));
    }
    let reason = resolution.reason.unwrap_or_default();
    Ok(ValidationMessage::new(
        Severity::Warning,
        nested_path,
        format!(
            "Nested 'populated_from={nested_source}' differs from parent \
             'populated_from={parent_source}', but no implicit join can be synthesized: \
             {reason}. Add an explicit join entry for '{nested_source}' — cross-table values \
             will otherwise resolve to null."
        ),
    ))
}

/// Resolve `is_a` / `mixins` string references. Mirrors Python
/// `_check_class_inheritance_refs`: each must resolve to a spec-internal class
/// derivation or a target-schema class, and this is only checked when a target
/// schema is available (ambiguous otherwise).
fn check_class_inheritance_refs(
    ctx: &Ctx,
    cd: &ClassDerivation,
    cd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) {
    if ctx.target.is_none() {
        return;
    }

    let mut parents: Vec<(&str, &str)> = Vec::new();
    if let Some(is_a) = cd.is_a.as_deref() {
        parents.push(("is_a", is_a));
    }
    for m in cd.mixins.iter().flatten() {
        parents.push(("mixins", m));
    }

    for (field_label, parent_name) in parents {
        if ctx.pool.contains(parent_name) || ctx.target_classes.contains(parent_name) {
            continue;
        }
        messages.push(ValidationMessage::new(
            Severity::Error,
            cd_path,
            format!(
                "'{field_label}: {parent_name}' does not resolve to a class_derivation in this \
                 spec or a class in the target schema"
            ),
        ));
    }
}

// ── slot derivation ─────────────────────────────────────────────────────────

/// Validate one slot derivation. Mirrors Python `_validate_slot_derivation`.
#[allow(clippy::too_many_arguments)]
fn validate_slot_derivation(
    ctx: &Ctx,
    sd: &SlotDerivation,
    parent_class_name: &str,
    parent_path: &str,
    source_class_slots: Option<&BTreeSet<String>>,
    source_string_scalar_slots: Option<&BTreeSet<String>>,
    target_class_slots: Option<&BTreeSet<String>>,
    joined_class_slots: &std::collections::BTreeMap<String, JoinedClass>,
    messages: &mut Vec<ValidationMessage>,
) {
    let sd_name = sd.name.as_str();
    let sd_path = format!("{parent_path}.slot_derivations[{sd_name}]");

    // Target: slot name should be valid on the target class.
    if let Some(target_slots) = target_class_slots
        && !target_slots.contains(sd_name)
    {
        messages.push(ValidationMessage::new(
            Severity::Error,
            &sd_path,
            format!("Slot '{sd_name}' not found on target class '{parent_class_name}'"),
        ));
    }

    // Source: populated_from slot should be valid on the source class. A dotted
    // reference is checked through the joined class when its first segment is a
    // join alias; otherwise the first segment must be a source slot.
    // PARITY: upstream validator._validate_slot_derivation (cbf2f97).
    if let (Some(source_slots), Some(populated_from)) =
        (source_class_slots, sd.populated_from.as_deref())
    {
        let (base, attr) = populated_from
            .split_once('.')
            .unwrap_or((populated_from, ""));
        if let Some((joined_class, joined_slots)) = joined_class_slots.get(base)
            && !attr.is_empty()
        {
            let attr = attr.split('.').next().unwrap_or_default();
            if let Some(joined_slots) = joined_slots
                && !joined_slots.contains(attr)
            {
                messages.push(ValidationMessage::new(
                    Severity::Error,
                    &sd_path,
                    format!(
                        "Source slot '{populated_from}' (populated_from): '{attr}' is not a \
                         slot on joined class '{joined_class}'"
                    ),
                ));
            }
        } else if !source_slots.contains(base) {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &sd_path,
                format!(
                    "Source slot '{populated_from}' (populated_from) not found on source class"
                ),
            ));
        }
    }

    let (Some(expr), Some(source_slots)) = (sd.expr.as_deref(), source_class_slots) else {
        return;
    };
    // `scan = _scan_expr(expr)`.
    crate::expr::pywarn::scan_expr(expr);

    let expr_severity = if ctx.strict {
        Severity::Error
    } else {
        Severity::Warning
    };

    // Bare-name refs — join aliases are a "base", not a source slot.
    let mut refs = extract_expr_slot_references(expr);
    for alias in joined_class_slots.keys() {
        refs.remove(alias);
    }
    for r in &refs {
        if !source_slots.contains(r) {
            messages.push(ValidationMessage::new(
                expr_severity,
                &sd_path,
                format!("Expression references '{r}' which is not a slot on the source class"),
            ));
        }
    }

    // String-typed source slots used directly in arithmetic are silently coerced to numbers
    // at runtime (#285): a warning, unless strict.
    if let Some(string_slots) = source_string_scalar_slots.filter(|s| !s.is_empty()) {
        for slot in extract_expr_arithmetic_slots(expr).intersection(string_slots) {
            messages.push(
                ValidationMessage::new(
                    expr_severity,
                    &sd_path,
                    format!(
                        "Expression uses '{slot}' in arithmetic, but it is declared with a \
                         non-numeric range on the source class; its value is coerced to a \
                         number at runtime. Declare a numeric range to make the intent explicit."
                    ),
                )
                .with_category("type-coercion"),
            );
        }
    }

    // Cross-table attribute refs — {alias.field} against the joined class.
    for (base, attrs) in extract_expr_attribute_references(expr) {
        let Some((joined_class, joined_slots)) = joined_class_slots.get(&base) else {
            continue;
        };
        let Some(joined_slots) = joined_slots else {
            continue;
        };
        let class_descriptor = if *joined_class == base {
            format!("joined class '{joined_class}'")
        } else {
            format!("joined class '{joined_class}' (alias '{base}')")
        };
        for attr in &attrs {
            if !joined_slots.contains(attr) {
                messages.push(ValidationMessage::new(
                    expr_severity,
                    &sd_path,
                    format!(
                        "Expression references '{base}.{attr}' but '{attr}' is not a slot on \
                         {class_descriptor}"
                    ),
                ));
            }
        }
    }
}

// ── unknown range ───────────────────────────────────────────────────────────

/// Report a slot derivation `range` that names nothing the schemas or spec
/// define. Mirrors Python `_check_range_exists` (upstream f299f3a).
///
/// Values are coerced only to ranges the transformer recognises; any other name
/// passes them through unchanged, so a misspelt `range: integr` would otherwise
/// go unnoticed.
fn check_range_exists(
    ctx: &Ctx,
    sd: &SlotDerivation,
    sd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) {
    let Some(range_name) = sd.range.as_deref() else {
        return;
    };
    if ctx.known_ranges.contains(range_name) {
        return;
    }
    messages.push(
        ValidationMessage::new(
            if ctx.strict {
                Severity::Error
            } else {
                Severity::Warning
            },
            sd_path,
            format!(
                "range '{range_name}' is not a type, class or enum in the source or target schema"
            ),
        )
        .with_category("unknown-range"),
    );
}

// ── range override ──────────────────────────────────────────────────────────

/// Datatypes whose values count as numbers (Python `_NUMERIC_DATATYPES`).
const NUMERIC_DATATYPES: [&str; 3] = ["integer", "float", "decimal"];

/// Whether values coerced to `spec_datatype` still validate against
/// `target_datatype`. Mirrors Python `_datatype_fits`.
///
/// Integers and floats are valid wherever a float or decimal is; anything that
/// isn't a number or a boolean stays a string. `None` is a range with no
/// coercion, whose values pass through as the strings they arrived as.
fn datatype_fits(spec_datatype: Option<&str>, target_datatype: &str) -> bool {
    match target_datatype {
        "string" => spec_datatype.is_none_or(|d| !NUMERIC_DATATYPES.contains(&d) && d != "boolean"),
        "float" | "decimal" => spec_datatype.is_some_and(|d| NUMERIC_DATATYPES.contains(&d)),
        other => spec_datatype == Some(other),
    }
}

/// Report a slot derivation `range` that keeps values from matching the target
/// slot's range. Mirrors Python `_check_range_override`.
///
/// An explicit `range` wins over the target schema's, so values are coerced to
/// it instead and not resolved against a target enum. That is only a problem
/// when the two disagree: a `range: string` on a slot whose target range is an
/// enum or a decimal leaves the output invalid with no other sign of why.
/// Under `strict` the finding is an error rather than a warning.
fn check_range_override(
    ctx: &Ctx,
    sd: &SlotDerivation,
    class_name: &str,
    target: &dyn SchemaProvider,
    sd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> Result<()> {
    messages.extend(range_override_message(
        target,
        &ctx.target_enums,
        &sd.name,
        sd.range.as_deref(),
        class_name,
        sd_path,
        ctx.strict,
    )?);
    Ok(())
}

/// The finding of `_check_range_override` for the slot derivation `sd_name` of the target
/// class `class_name` whose `range` is `spec_range`, if any. `target_enums` is
/// `target_sv.all_enums()`.
///
/// # Errors
/// As [`coercible_datatype`], for a `typeof` chain naming a type the schema lacks.
// gate:internal — shared with the CLI's dict-level `validate-spec` checks.
pub fn range_override_message(
    target: &dyn SchemaProvider,
    target_enums: &BTreeSet<String>,
    sd_name: &str,
    spec_range: Option<&str>,
    class_name: &str,
    sd_path: &str,
    strict: bool,
) -> Result<Option<ValidationMessage>> {
    // Python `induced_slot(...).range` falls back to the schema's `default_range`.
    let Ok(target_slot) = target.induced_slot(sd_name, class_name) else {
        return Ok(None);
    };
    let target_range = target_slot
        .range
        .name()
        .map(str::to_owned)
        .or_else(|| target.default_range());
    let (Some(spec_range), Some(target_range)) = (spec_range, target_range.as_deref()) else {
        return Ok(None);
    };
    if spec_range == target_range {
        return Ok(None);
    }
    let consequence = if target_enums.contains(target_range) {
        "its values aren't resolved to the target enum's permissible values".to_owned()
    } else {
        let Some(target_datatype) = coercible_datatype(target, Some(target_range))? else {
            return Ok(None);
        };
        let spec_datatype = if target_enums.contains(spec_range) {
            Some("string")
        } else {
            coercible_datatype(target, Some(spec_range))?
        };
        if datatype_fits(spec_datatype, target_datatype) {
            return Ok(None);
        }
        format!("its values aren't coerced to {target_datatype}")
    };
    Ok(Some(
        ValidationMessage::new(
            if strict {
                Severity::Error
            } else {
                Severity::Warning
            },
            sd_path,
            format!(
                "range '{spec_range}' overrides the target slot's range '{target_range}', so \
                 {consequence}. Remove the range to use the target schema's."
            ),
        )
        .with_category("range-override"),
    ))
}

// ── enum derivation ─────────────────────────────────────────────────────────

/// Validate one enum derivation. Mirrors Python `_validate_enum_derivation`.
fn validate_enum_derivation(
    ctx: &Ctx,
    ed: &crate::datamodel::EnumDerivation,
    messages: &mut Vec<ValidationMessage>,
) {
    let ed_name = ed.name.as_str();
    let ed_path = format!("enum_derivations[{ed_name}]");

    if let Some(target) = ctx.target {
        let target_enums: BTreeSet<String> = target.all_enum_names().into_iter().collect();
        if !target_enums.contains(ed_name) {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &ed_path,
                format!("Target enum '{ed_name}' not found in target schema"),
            ));
        }
    }

    if let (Some(source), Some(populated_from)) = (ctx.source, ed.populated_from.as_deref()) {
        let source_enums: BTreeSet<String> = source.all_enum_names().into_iter().collect();
        if !source_enums.contains(populated_from) {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &ed_path,
                format!(
                    "Source enum '{populated_from}' (populated_from) not found in source schema"
                ),
            ));
        }
    }
}

#[cfg(test)]
mod tests;
