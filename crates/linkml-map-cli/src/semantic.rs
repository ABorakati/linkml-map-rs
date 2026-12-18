//! `validate-spec`'s semantic checks: a port of upstream `validator.validate_spec_semantics`
//! (validator.py L490-596) and its helpers over the *normalised dict*, as upstream runs them.
//!
//! The structural check has already passed, so every field the JSON Schema types holds a
//! value of that type; the untyped ones (a derivation's `name`, `is_a`, the keys of a `joins`
//! entry, a value mapping, a `value`) may hold any object `yaml.safe_load` builds. Upstream
//! reads those with Python's semantics, which this module reproduces on [`Obj`]: a value is
//! formatted with `str()`, compared with `==`, looked up in a set or dict by hash (so a `dict`
//! or `list` raises `TypeError: unhashable type`), and an expression that is not a `str`
//! makes `ast.parse` raise. Such an exception escapes `validate-spec`, as upstream's does.
//!
//! [`linkml_map_core::validate::validate_spec_semantics`] is the same check over the typed
//! spec, for the CLI pre-flight, which upstream runs on `spec.model_dump()`.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::rc::Rc;

use linkml_map_core::datamodel::SchemaReference;
use linkml_map_core::engine::content_id::missing_identifier_message;
use linkml_map_core::enum_index::enum_index;
use linkml_map_core::schema::SchemaProvider;
use linkml_map_core::validate::expr_refs::{
    extract_expr_arithmetic_slots, extract_expr_attribute_references, extract_expr_slot_references,
};
use linkml_map_core::validate::{
    Severity, ValidationMessage, induced_slot_names, join_resolution_message,
    range_override_message, string_scalar_slot_names,
};
use linkml_map_pipeline::resolve_schemaview;
use linkml_map_schemaview::SchemaViewProvider;

use crate::structural::pyobj::{Dict, Obj, PyErr, PyResult};

/// A schema `_resolve_schemaview` returned: `SchemaView(path)` reads only the root file, so an
/// import that cannot be loaded is raised the first time the closure is read
/// (`set(sv.all_classes())`, validator.py L546-547), not where it is loaded.
enum Resolved {
    None,
    Loaded(Box<SchemaViewProvider>),
    BrokenImport(anyhow::Error),
}

impl Resolved {
    fn is_none(&self) -> bool {
        matches!(self, Resolved::None)
    }

    /// `set(sv.all_classes())`, raising a deferred import failure (once).
    fn all_classes(&mut self) -> anyhow::Result<BTreeSet<String>> {
        if matches!(self, Resolved::BrokenImport(_))
            && let Resolved::BrokenImport(e) = std::mem::replace(self, Resolved::None)
        {
            return Err(e);
        }
        Ok(self
            .sv()
            .map(|sv| sv.all_class_names().into_iter().collect())
            .unwrap_or_default())
    }

    fn sv(&self) -> Option<&dyn SchemaProvider> {
        match self {
            Resolved::Loaded(sv) => Some(sv.as_ref()),
            _ => None,
        }
    }
}

/// The context the checks share: upstream's keyword arguments to `_validate_class_derivation`.
struct Ctx<'a> {
    source: Option<&'a dyn SchemaProvider>,
    target: Option<&'a dyn SchemaProvider>,
    strict: bool,
    /// `_collect_class_derivation_pool(data)`: top-level class derivations by name.
    pool: Dict,
    source_all_classes: BTreeSet<String>,
    target_all_classes: BTreeSet<String>,
    /// `target_sv.all_enums()`.
    target_enums: BTreeSet<String>,
    /// The `str` members of `known_ranges` (only a `str` `range` is looked up in it).
    known_ranges: BTreeSet<String>,
    spec_mint_ids: Obj,
    /// `_class_default_mint_ids(data.get("class_defaults"))`.
    class_default_mint_ids: Dict,
}

impl Ctx<'_> {
    fn expr_severity(&self) -> Severity {
        if self.strict {
            Severity::Error
        } else {
            Severity::Warning
        }
    }
}

/// `validate_spec_semantics(data, source_schema=..., target_schema=..., strict=...,
/// spec_base_path=...)` over the normalised dict `data`.
///
/// # Errors
/// What upstream lets escape: a schema import that cannot be loaded, the `ValueError` of a
/// class whose ancestry names a class the schema lacks, and the Python exceptions the dict's
/// values raise (`TypeError: unhashable type: 'dict'`, a non-`str` expression, ...).
// gate:internal — called by `validate-spec`, not binding-consumed.
pub fn validate_spec_semantics_dict(
    data: &Obj,
    source_schema: Option<&str>,
    target_schema: Option<&str>,
    strict: bool,
    base_path: Option<&Path>,
) -> anyhow::Result<Vec<ValidationMessage>> {
    let mut messages = Vec::new();
    let mut source = resolve(
        data,
        "source_schema",
        source_schema,
        base_path,
        &mut messages,
    )?;
    let mut target = resolve(
        data,
        "target_schema",
        target_schema,
        base_path,
        &mut messages,
    )?;
    if source.is_none() && target.is_none() {
        return Ok(messages);
    }

    let pool = collect_class_derivation_pool(data)?;
    let source_all_classes = source.all_classes()?;
    let target_all_classes = target.all_classes()?;
    let (source_sv, target_sv) = (source.sv(), target.sv());

    let mut known_ranges: BTreeSet<String> = str_keys(&pool);
    for ed in iter_derivation_dicts(&get(data, "enum_derivations"))? {
        let name = get(&ed, "name");
        hash_check(&name)?;
        if let Obj::Str(s) = name {
            known_ranges.insert(s.to_string());
        }
    }
    for sv in [source_sv, target_sv].into_iter().flatten() {
        known_ranges.extend(sv.all_type_names());
        known_ranges.extend(sv.all_class_names());
        known_ranges.extend(sv.all_enum_names());
    }

    let class_default_mint_ids = class_default_mint_ids(&get(data, "class_defaults"))?;
    if target_sv.is_some() {
        for name in class_default_mint_ids.keys() {
            if !in_str_set(&name, &target_all_classes)? {
                messages.push(ValidationMessage::new(
                    Severity::Error,
                    format!("class_defaults[{}]", name.py_str()?),
                    format!(
                        "class_defaults names {}, which is not a class in the target schema",
                        name.repr()?
                    ),
                ));
            }
        }
    }

    let ctx = Ctx {
        source: source_sv,
        target: target_sv,
        strict,
        pool,
        source_all_classes,
        target_all_classes,
        target_enums: target_sv
            .map(|sv| sv.all_enum_names().into_iter().collect())
            .unwrap_or_default(),
        known_ranges,
        spec_mint_ids: get(data, "mint_ids"),
        class_default_mint_ids,
    };

    for cd in iter_derivation_dicts(&get(data, "class_derivations"))? {
        validate_class_derivation(&ctx, &cd, None, "", &mut messages)?;
    }
    for ed in iter_derivation_dicts(&get(data, "enum_derivations"))? {
        validate_enum_derivation(&ctx, &ed, &mut messages)?;
    }
    Ok(messages)
}

/// `_resolve_schemaview(None, data.get(field), explicit, spec_base_path, field, messages)`.
fn resolve(
    data: &Obj,
    field: &str,
    explicit: Option<&str>,
    base_path: Option<&Path>,
    messages: &mut Vec<ValidationMessage>,
) -> anyhow::Result<Resolved> {
    // `_resolve_schema_path` reads the spec's value only without an explicit path.
    let spec_value = match explicit {
        Some(_) => None,
        None => schema_reference(&get(data, field))?,
    };
    match resolve_schemaview(spec_value.as_ref(), explicit, base_path, field, messages) {
        Ok(Some(sv)) => Ok(Resolved::Loaded(Box::new(sv))),
        Ok(None) => Ok(Resolved::None),
        Err(e)
            if e.downcast_ref::<linkml_map_schemaview::ImportError>()
                .is_some() =>
        {
            Ok(Resolved::BrokenImport(e))
        }
        Err(e) => Err(e),
    }
}

/// The `source_file` and `name` that `_resolve_schema_path` reads from a schema reference
/// (`spec_value.get(...)`): the JSON Schema has made it a `dict` (or `None`) whose two fields
/// are `str` (or `None`).
fn schema_reference(value: &Obj) -> PyResult<Option<SchemaReference>> {
    let text = |key: &str| -> PyResult<Option<String>> {
        match value.get_attr_get(&Obj::str(key))? {
            Obj::None => Ok(None),
            other => Ok(Some(other.py_str()?)),
        }
    };
    if value.is_none() {
        return Ok(None);
    }
    Ok(Some(SchemaReference {
        name: text("name")?,
        source_file: text("source_file")?,
        ..SchemaReference::default()
    }))
}

// ── Python helpers ───────────────────────────────────────────────────────────

/// `d.get(key)` of a dict the JSON Schema guarantees (anything else is `None`).
fn get(d: &Obj, key: &str) -> Obj {
    match d {
        Obj::Dict(d) => d.borrow().get_str(key).unwrap_or(Obj::None),
        _ => Obj::None,
    }
}

/// `d.get(key, default)`.
fn get_or(d: &Obj, key: &str, default: &str) -> Obj {
    match d {
        Obj::Dict(d) => d.borrow().get_str(key).unwrap_or_else(|| Obj::str(default)),
        _ => Obj::str(default),
    }
}

/// `hash(x)`, for its `TypeError`.
fn hash_check(x: &Obj) -> PyResult<()> {
    if x.hashable() {
        Ok(())
    } else {
        Err(PyErr::new(
            "TypeError",
            format!("unhashable type: '{}'", x.type_name()),
        ))
    }
}

/// `x in s` for a set of `str`: only a `str` can be a member, and an unhashable `x` raises.
fn in_str_set(x: &Obj, s: &BTreeSet<String>) -> PyResult<bool> {
    hash_check(x)?;
    Ok(x.as_str().is_some_and(|x| s.contains(x)))
}

/// The `str` keys of a dict (a `str` is only ever looked up in it).
fn str_keys(d: &Dict) -> BTreeSet<String> {
    d.keys()
        .iter()
        .filter_map(|k| k.as_str().map(str::to_owned))
        .collect()
}

/// `spec_scan.iter_derivation_dicts(raw)`: the `dict` items of a list (the same objects), or a
/// copy of each body of a dict with its key as the default `name`.
fn iter_derivation_dicts(raw: &Obj) -> PyResult<Vec<Obj>> {
    Ok(match raw {
        Obj::List(items) => items
            .borrow()
            .iter()
            .filter(|item| matches!(item, Obj::Dict(_)))
            .cloned()
            .collect(),
        Obj::Dict(d) => {
            let mut result = Vec::new();
            for (name, body) in d.borrow().items() {
                let mut copy = match &body {
                    Obj::Dict(b) => b.borrow().clone(),
                    _ => Dict::default(),
                };
                if !copy.contains_str("name") {
                    copy.set(Obj::str("name"), name)?;
                }
                result.push(Obj::dict(copy));
            }
            result
        }
        _ => Vec::new(),
    })
}

/// `_scan_expr(expr)` needs a `str`: `ast.parse` of anything else raises.
fn expr_text(expr: &Obj) -> PyResult<&str> {
    expr.as_str().ok_or_else(|| {
        PyErr::new(
            "TypeError",
            "compile() arg 1 must be a string, bytes or AST object",
        )
    })
}

/// `_collect_class_derivation_pool(data)`: `{cd["name"]: cd for cd in ... if cd.get("name")}`.
fn collect_class_derivation_pool(data: &Obj) -> PyResult<Dict> {
    let mut pool = Dict::default();
    for cd in iter_derivation_dicts(&get(data, "class_derivations"))? {
        let name = get(&cd, "name");
        if name.truthy() {
            pool.set(name, cd)?;
        }
    }
    Ok(pool)
}

/// `_class_default_mint_ids(raw)`: `mint_ids` per target class.
fn class_default_mint_ids(raw: &Obj) -> PyResult<Dict> {
    let mut result = Dict::default();
    if let Obj::Dict(d) = raw {
        for (name, body) in d.borrow().items() {
            let mint = match &body {
                Obj::Bool(_) => body.clone(),
                b if !b.truthy() => Obj::None,
                b => b.get_attr_get(&Obj::str("mint_ids"))?,
            };
            result.set(name, mint)?;
        }
        return Ok(result);
    }
    for d in iter_derivation_dicts(raw)? {
        if let Obj::Dict(body) = &d
            && body.borrow().contains_str("name")
        {
            let name = get(&d, "name");
            result.set(name, get(&d, "mint_ids"))?;
        }
    }
    Ok(result)
}

// ── class derivation ─────────────────────────────────────────────────────────

/// `_validate_class_derivation`.
fn validate_class_derivation(
    ctx: &Ctx,
    cd: &Obj,
    parent: Option<&Obj>,
    parent_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> anyhow::Result<()> {
    let cd_name = get_or(cd, "name", "?");
    let cd_name_text = cd_name.py_str()?;
    let cd_path = if parent_path.is_empty() {
        format!("class_derivations[{cd_name_text}]")
    } else {
        format!("{parent_path}.class_derivations[{cd_name_text}]")
    };

    if let Some(parent) = parent {
        check_cross_table_join(ctx, cd, parent, &cd_path, messages)?;
    }
    check_class_inheritance_refs(ctx, cd, &cd_path, messages)?;

    // Target: the class name should exist.
    let mut target_class_slots: Option<BTreeSet<String>> = None;
    if let Some(target) = ctx.target {
        if !in_str_set(&cd_name, &ctx.target_all_classes)? {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &cd_path,
                format!("Target class '{cd_name_text}' not found in target schema"),
            ));
        } else {
            target_class_slots = Some(induced_slot_names(target, &cd_name_text)?);
        }
    }

    // Source: the populated_from class should exist.
    let source_class = get(cd, "populated_from");
    let mut resolved_source_class: Option<String> = None;
    if ctx.source.is_some() && !source_class.is_none() {
        if !in_str_set(&source_class, &ctx.source_all_classes)? {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &cd_path,
                format!(
                    "Source class '{}' (populated_from) not found in source schema",
                    source_class.py_str()?
                ),
            ));
        } else {
            resolved_source_class = Some(source_class.py_str()?);
        }
    }

    // No populated_from: a nested derivation reads its parent's source, a top-level one the
    // class of its own name.
    if ctx.source.is_some() && source_class.is_none() && resolved_source_class.is_none() {
        let fallback = match parent {
            Some(parent) => or(get(parent, "populated_from"), get(parent, "name")),
            None => cd_name.clone(),
        };
        if fallback.truthy() && in_str_set(&fallback, &ctx.source_all_classes)? {
            resolved_source_class = Some(fallback.py_str()?);
        }
    }

    let mut source_class_slots: Option<BTreeSet<String>> = None;
    let mut source_string_scalar_slots: Option<BTreeSet<String>> = None;
    if let (Some(source), Some(class_name)) = (ctx.source, resolved_source_class.as_deref()) {
        source_class_slots = Some(induced_slot_names(source, class_name)?);
        source_string_scalar_slots = Some(string_scalar_slot_names(source, class_name)?);
    }

    check_join_keys(
        ctx,
        cd,
        resolved_source_class.as_deref(),
        &cd_path,
        messages,
    )?;

    let sds = iter_derivation_dicts(&get(cd, "slot_derivations"))?;
    let joined_class_slots = build_joined_class_map(ctx, cd, &sds)?;

    for sd in &sds {
        let sd_name = get_or(sd, "name", "?");
        let sd_path = format!("{cd_path}.slot_derivations[{}]", sd_name.py_str()?);
        validate_slot_derivation(
            ctx,
            sd,
            &cd_name_text,
            &cd_path,
            source_class_slots.as_ref(),
            source_string_scalar_slots.as_ref(),
            target_class_slots.as_ref(),
            &joined_class_slots,
            messages,
        )?;
        check_range_exists(ctx, sd, &sd_path, messages)?;
        if let (Some(target), Some(slots)) = (ctx.target, target_class_slots.as_ref())
            && in_str_set(&sd_name, slots)?
        {
            let name = sd_item(sd, "name")?.py_str()?;
            let spec_range = get(sd, "range");
            messages.extend(range_override_message(
                target,
                &ctx.target_enums,
                &name,
                spec_range.as_str(),
                &cd_name_text,
                &sd_path,
                ctx.strict,
            )?);
            check_enum_literals(ctx, target, sd, &name, &cd_name_text, &sd_path, messages)?;
        }
        for nested in iter_derivation_dicts(&get(sd, "class_derivations"))? {
            validate_class_derivation(ctx, &nested, Some(cd), &sd_path, messages)?;
        }
    }

    if let (Some(target), Some(_)) = (ctx.target, target_class_slots.as_ref()) {
        check_underived_slots(ctx, target, cd, &cd_name_text, &cd_path, messages)?;
    }
    Ok(())
}

/// `a or b`.
fn or(a: Obj, b: Obj) -> Obj {
    if a.truthy() { a } else { b }
}

/// `d[key]` of a derivation dict.
fn sd_item(d: &Obj, key: &str) -> PyResult<Obj> {
    match d {
        Obj::Dict(dict) => dict
            .borrow()
            .get_str(key)
            .ok_or_else(|| PyErr::new("KeyError", format!("'{key}'"))),
        other => Err(PyErr::new(
            "TypeError",
            format!("'{}' object is not subscriptable", other.type_name()),
        )),
    }
}

/// `_check_cross_table_join`.
fn check_cross_table_join(
    ctx: &Ctx,
    nested_cd: &Obj,
    parent_cd: &Obj,
    nested_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> anyhow::Result<()> {
    let nested_source = get(nested_cd, "populated_from");
    let parent_source = or(get(parent_cd, "populated_from"), get(parent_cd, "name"));
    if !nested_source.truthy() || !parent_source.truthy() || nested_source.py_eq(&parent_source) {
        return Ok(());
    }
    if let Obj::Dict(joins) = or(get(parent_cd, "joins"), Obj::dict(Dict::default()))
        && joins.borrow().contains(&nested_source)?
    {
        return Ok(());
    }
    let Some(source) = ctx.source else {
        return Ok(());
    };
    if !in_str_set(&parent_source, &ctx.source_all_classes)?
        || !in_str_set(&nested_source, &ctx.source_all_classes)?
    {
        return Ok(());
    }
    messages.push(join_resolution_message(
        source,
        &parent_source.py_str()?,
        &nested_source.py_str()?,
        nested_path,
    )?);
    Ok(())
}

/// `_check_class_inheritance_refs`: a `str` `is_a` and the `str` items of a `list` of
/// `mixins` must name a top-level class derivation or a target-schema class.
fn check_class_inheritance_refs(
    ctx: &Ctx,
    cd: &Obj,
    cd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> PyResult<()> {
    let mut parents: Vec<(&str, String)> = Vec::new();
    if let Obj::Str(is_a) = get(cd, "is_a") {
        parents.push(("is_a", is_a.to_string()));
    }
    if let Obj::List(mixins) = get(cd, "mixins") {
        for m in mixins.borrow().iter() {
            if let Obj::Str(m) = m {
                parents.push(("mixins", m.to_string()));
            }
        }
    }
    if parents.is_empty() || ctx.target.is_none() {
        return Ok(());
    }
    for (field_label, parent_name) in parents {
        if ctx.pool.contains_str(&parent_name) || ctx.target_all_classes.contains(&parent_name) {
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
    Ok(())
}

/// What `_build_joined_class_map` maps an alias to: the joined class, and its slots when it
/// is a source class.
type Joined = (Obj, Option<BTreeSet<String>>);

/// The alias map: a `dict` keyed by an alias (any hashable key of `joins`) or a class name.
#[derive(Default)]
struct JoinedMap {
    keys: Dict,
    entries: Vec<Joined>,
}

impl JoinedMap {
    fn insert(&mut self, key: Obj, value: Joined) -> PyResult<()> {
        let index = match self.keys.get(&key)? {
            Some(Obj::Int(i)) => usize::try_from(i).unwrap_or_default(),
            _ => {
                let i = self.entries.len();
                self.keys
                    .set(key, Obj::Int(i64::try_from(i).unwrap_or_default()))?;
                self.entries.push((Obj::None, None));
                i
            }
        };
        self.entries[index] = value;
        Ok(())
    }

    fn get(&self, key: &str) -> Option<&Joined> {
        match self.keys.get_str(key) {
            Some(Obj::Int(i)) => self.entries.get(usize::try_from(i).ok()?),
            _ => None,
        }
    }

    fn contains(&self, key: &str) -> bool {
        self.keys.contains_str(key)
    }
}

/// `_build_joined_class_map`.
fn build_joined_class_map(ctx: &Ctx, cd: &Obj, sds: &[Obj]) -> anyhow::Result<JoinedMap> {
    let mut result = JoinedMap::default();

    if let Obj::Dict(joins) = or(get(cd, "joins"), Obj::dict(Dict::default())) {
        for (alias, spec) in joins.borrow().items() {
            let joined_class = match &spec {
                Obj::Dict(_) => or(get(&spec, "class_named"), alias.clone()),
                _ => alias.clone(),
            };
            let entry = match ctx.source {
                Some(source) if in_str_set(&joined_class, &ctx.source_all_classes)? => {
                    let slots = induced_slot_names(source, &joined_class.py_str()?)?;
                    (joined_class, Some(slots))
                }
                _ => (joined_class, None),
            };
            result.insert(alias, entry)?;
        }
    }

    let parent_source = or(get(cd, "populated_from"), get(cd, "name"));
    let Some(source) = ctx.source else {
        return Ok(result);
    };
    if !parent_source.truthy() {
        return Ok(result);
    }
    for sd in sds {
        for nested in iter_derivation_dicts(&get(sd, "class_derivations"))? {
            let nested_source = get(&nested, "populated_from");
            let Obj::Str(name) = &nested_source else {
                continue;
            };
            if name.is_empty() || nested_source.py_eq(&parent_source) || result.contains(name) {
                continue;
            }
            let slots = if ctx.source_all_classes.contains(&**name) {
                Some(induced_slot_names(source, name)?)
            } else {
                None
            };
            result.insert(nested_source.clone(), (nested_source.clone(), slots))?;
        }
    }

    let source_slots = if in_str_set(&parent_source, &ctx.source_all_classes)? {
        induced_slot_names(source, &parent_source.py_str()?)?
    } else {
        BTreeSet::new()
    };
    for sd in sds {
        let expr = get(sd, "expr");
        let mut bases: BTreeSet<String> = if expr.truthy() {
            let text = expr_text(&expr)?;
            // `extract_expr_attribute_references` -> `_scan_expr`, which prints the parse's
            // SyntaxWarnings.
            linkml_map_core::expr::pywarn::scan_expr(text);
            extract_expr_attribute_references(text)
                .into_keys()
                .collect()
        } else {
            BTreeSet::new()
        };
        if let Obj::Str(pf) = get(sd, "populated_from")
            && let Some((base, _)) = pf.split_once('.')
        {
            bases.insert(base.to_owned());
        }
        // `bases - source_slots - set(result) - {parent_source}`, taken before this slot
        // derivation's additions.
        let new_bases: Vec<String> = bases
            .into_iter()
            .filter(|b| {
                !source_slots.contains(b)
                    && !result.contains(b)
                    && parent_source.as_str() != Some(b.as_str())
            })
            .collect();
        for base in new_bases {
            if ctx.source_all_classes.contains(&base) {
                let slots = induced_slot_names(source, &base)?;
                result.insert(Obj::str(&base), (Obj::str(&base), Some(slots)))?;
            }
        }
    }
    Ok(result)
}

/// `_check_join_keys`.
fn check_join_keys(
    ctx: &Ctx,
    cd: &Obj,
    primary_class: Option<&str>,
    cd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> anyhow::Result<()> {
    let Obj::Dict(joins) = or(get(cd, "joins"), Obj::dict(Dict::default())) else {
        return Ok(());
    };
    for (alias, spec) in joins.borrow().items() {
        let spec = match spec {
            Obj::Dict(_) => spec,
            _ => Obj::dict(Dict::default()),
        };
        let alias_text = alias.py_str()?;
        let join_path = format!("{cd_path}.joins[{alias_text}]");
        let join_on = get(&spec, "join_on");
        let source_key = get(&spec, "source_key");
        let lookup_key = get(&spec, "lookup_key");
        if !join_on.truthy() && !(source_key.truthy() && lookup_key.truthy()) {
            messages.push(ValidationMessage::new(
                Severity::Warning,
                &join_path,
                format!(
                    "Join spec for '{alias_text}' is missing keys: must specify 'join_on' or \
                     both 'source_key' and 'lookup_key'. Runtime will raise ValueError."
                ),
            ));
            continue;
        }
        let joined_class = or(get(&spec, "class_named"), alias.clone());
        let Some(source) = ctx.source else {
            continue;
        };
        let Some(primary_class) = primary_class.filter(|p| ctx.source_all_classes.contains(*p))
        else {
            continue;
        };
        if !in_str_set(&joined_class, &ctx.source_all_classes)? {
            continue;
        }
        let joined_class = joined_class.py_str()?;
        let primary_slots = induced_slot_names(source, primary_class)?;
        let joined_slots = induced_slot_names(source, &joined_class)?;
        let key_checks = if join_on.truthy() {
            [
                ("join_on", &join_on, &primary_slots, primary_class),
                ("join_on", &join_on, &joined_slots, joined_class.as_str()),
            ]
        } else {
            [
                ("source_key", &source_key, &primary_slots, primary_class),
                (
                    "lookup_key",
                    &lookup_key,
                    &joined_slots,
                    joined_class.as_str(),
                ),
            ]
        };
        for (key_label, key_value, slot_set, class_name) in key_checks {
            if in_str_set(key_value, slot_set)? {
                continue;
            }
            messages.push(ValidationMessage::new(
                Severity::Warning,
                &join_path,
                format!(
                    "Join spec for '{alias_text}': '{key_label}={}' is not a slot on source \
                     class '{class_name}'. Runtime will silently resolve cross-table values to \
                     null.",
                    key_value.py_str()?
                ),
            ));
        }
    }
    Ok(())
}

// ── slot derivation ──────────────────────────────────────────────────────────

/// `_validate_slot_derivation`.
#[allow(clippy::too_many_arguments)]
fn validate_slot_derivation(
    ctx: &Ctx,
    sd: &Obj,
    parent_class_name: &str,
    parent_path: &str,
    source_class_slots: Option<&BTreeSet<String>>,
    source_string_scalar_slots: Option<&BTreeSet<String>>,
    target_class_slots: Option<&BTreeSet<String>>,
    joined_class_slots: &JoinedMap,
    messages: &mut Vec<ValidationMessage>,
) -> anyhow::Result<()> {
    let sd_name = get_or(sd, "name", "?");
    let sd_name_text = sd_name.py_str()?;
    let sd_path = format!("{parent_path}.slot_derivations[{sd_name_text}]");

    if let Some(target_slots) = target_class_slots
        && !in_str_set(&sd_name, target_slots)?
    {
        messages.push(ValidationMessage::new(
            Severity::Error,
            &sd_path,
            format!("Slot '{sd_name_text}' not found on target class '{parent_class_name}'"),
        ));
    }

    // A dotted populated_from is checked through the joined class when its first segment is
    // a join alias; otherwise its first segment must be a source slot.
    if let (Some(source_slots), Obj::Str(populated_from)) =
        (source_class_slots, get(sd, "populated_from"))
    {
        let (base, attr) = populated_from
            .split_once('.')
            .unwrap_or((&populated_from, ""));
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
                        "Source slot '{populated_from}' (populated_from): '{attr}' is not a slot \
                         on joined class '{}'",
                        joined_class.py_str()?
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

    let expr = get(sd, "expr");
    let Some(source_slots) = source_class_slots.filter(|_| !expr.is_none()) else {
        return Ok(());
    };
    let expr = expr_text(&expr)?;
    // `scan = _scan_expr(expr)` (validator.py L1216) prints the parse's SyntaxWarnings.
    linkml_map_core::expr::pywarn::scan_expr(expr);
    let severity = ctx.expr_severity();

    let refs: BTreeSet<String> = extract_expr_slot_references(expr)
        .into_iter()
        .filter(|r| !joined_class_slots.contains(r))
        .collect();
    for r in &refs {
        if !source_slots.contains(r) {
            messages.push(ValidationMessage::new(
                severity,
                &sd_path,
                format!("Expression references '{r}' which is not a slot on the source class"),
            ));
        }
    }

    if let Some(string_slots) = source_string_scalar_slots.filter(|s| !s.is_empty()) {
        for slot in extract_expr_arithmetic_slots(expr).intersection(string_slots) {
            messages.push(
                ValidationMessage::new(
                    severity,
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

    for (base, attrs) in extract_expr_attribute_references(expr) {
        let Some((joined_class, Some(joined_slots))) = joined_class_slots.get(&base) else {
            continue;
        };
        let joined_text = joined_class.py_str()?;
        let class_descriptor = if joined_class.as_str() == Some(base.as_str()) {
            format!("joined class '{joined_text}'")
        } else {
            format!("joined class '{joined_text}' (alias '{base}')")
        };
        for attr in &attrs {
            if !joined_slots.contains(attr) {
                messages.push(ValidationMessage::new(
                    severity,
                    &sd_path,
                    format!(
                        "Expression references '{base}.{attr}' but '{attr}' is not a slot on \
                         {class_descriptor}"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// `_check_range_exists`.
fn check_range_exists(
    ctx: &Ctx,
    sd: &Obj,
    sd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> PyResult<()> {
    let range = get(sd, "range");
    if range.is_none() || in_str_set(&range, &ctx.known_ranges)? {
        return Ok(());
    }
    messages.push(
        ValidationMessage::new(
            ctx.expr_severity(),
            sd_path,
            format!(
                "range '{}' is not a type, class or enum in the source or target schema",
                range.py_str()?
            ),
        )
        .with_category("unknown-range"),
    );
    Ok(())
}

/// `_check_enum_literals`: a slot's `value` and `value_mappings` targets must name values of
/// its target enum.
fn check_enum_literals(
    ctx: &Ctx,
    target: &dyn SchemaProvider,
    sd: &Obj,
    sd_name: &str,
    class_name: &str,
    sd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> PyResult<()> {
    // `sd.get("range") or target_sv.induced_slot(sd["name"], class_name).range`, which falls
    // back to the schema's `default_range`.
    let spec_range = get(sd, "range");
    let slot_range = if spec_range.truthy() {
        spec_range.as_str().map(str::to_owned)
    } else {
        target.induced_slot(sd_name, class_name).ok().and_then(|s| {
            s.range
                .name()
                .map(str::to_owned)
                .or_else(|| target.default_range())
        })
    };
    let Some(slot_range) = slot_range.filter(|r| ctx.target_enums.contains(r)) else {
        return Ok(());
    };
    let Some(index) = enum_index(target, &slot_range) else {
        return Ok(());
    };

    let mut literals: Vec<(String, Obj)> = Vec::new();
    let value = get(sd, "value");
    if !value.is_none() {
        literals.push(("value".to_owned(), value));
    }
    let value_mappings = match sd {
        Obj::Dict(d) => d
            .borrow()
            .get_str("value_mappings")
            .unwrap_or_else(|| Obj::dict(Dict::default())),
        _ => Obj::dict(Dict::default()),
    };
    let mappings = match &value_mappings {
        Obj::Dict(d) => d.borrow().values(),
        other => {
            return Err(PyErr::new(
                "AttributeError",
                format!("'{}' object has no attribute 'values'", other.type_name()),
            ));
        }
    };
    for vm in mappings {
        if vm.get_attr_get(&Obj::str("value"))?.is_none() {
            continue;
        }
        let key = sd_item(&vm, "key")?;
        literals.push((
            format!("value_mappings[{}]", key.py_str()?),
            sd_item(&vm, "value")?,
        ));
    }

    for (field, literal) in literals {
        if let Err(problem) = index.resolve(&literal.py_str()?, target) {
            messages.push(ValidationMessage::new(
                ctx.expr_severity(),
                sd_path,
                format!("{field}: {problem}"),
            ));
        }
    }
    Ok(())
}

// ── underived target slots ───────────────────────────────────────────────────

/// `_with_inherited_derivations(cd, derivation_pool)`: the slot-derivation names of `cd` and
/// of the class derivations it inherits from (`mixins`, then `is_a`, depth-first), with the
/// first `mint_ids` set on the way.
fn with_inherited_derivations(ctx: &Ctx, cd: &Obj) -> PyResult<(BTreeSet<String>, Obj)> {
    fn visit(
        ctx: &Ctx,
        node: &Obj,
        seen: &mut HashSet<usize>,
        names: &mut BTreeSet<String>,
        mint_ids: &mut Obj,
    ) -> PyResult<()> {
        // `id(node)`: the derivation dicts are identified by object.
        let id = match node {
            Obj::Dict(d) => Rc::as_ptr(d) as usize,
            _ => return Ok(()),
        };
        if !seen.insert(id) {
            return Ok(());
        }
        for sd in iter_derivation_dicts(&get(node, "slot_derivations"))? {
            if let Obj::Dict(d) = &sd
                && let Some(name) = d.borrow().get_str("name")
            {
                hash_check(&name)?;
                if let Obj::Str(name) = name {
                    names.insert(name.to_string());
                }
            }
        }
        if mint_ids.is_none() {
            *mint_ids = get(node, "mint_ids");
        }
        let mut parents = or(get(node, "mixins"), Obj::list(Vec::new())).iterate()?;
        let is_a = get(node, "is_a");
        if is_a.truthy() {
            parents.push(is_a);
        }
        for parent in parents {
            if let Some(parent_cd) = ctx.pool.get(&parent)? {
                visit(ctx, &parent_cd, seen, names, mint_ids)?;
            }
        }
        Ok(())
    }

    let mut names = BTreeSet::new();
    let mut mint_ids = Obj::None;
    visit(ctx, cd, &mut HashSet::new(), &mut names, &mut mint_ids)?;
    Ok((names, mint_ids))
}

/// `content_id.mints_ids`: the first setting given wins (the derivation's, its class's entry
/// in `class_defaults`, the specification's); none given is off.
fn mints_ids(spec: &Obj, default: &Obj, class: &Obj) -> bool {
    [class, default, spec]
        .into_iter()
        .find(|s| !s.is_none())
        .is_some_and(Obj::truthy)
}

/// The tail of `_validate_class_derivation`: target slots of `cd`'s class that no derivation
/// (own or inherited) covers. An identifier slot is minted (info) or missing (error); another
/// required slot is a warning.
fn check_underived_slots(
    ctx: &Ctx,
    target: &dyn SchemaProvider,
    cd: &Obj,
    cd_name: &str,
    cd_path: &str,
    messages: &mut Vec<ValidationMessage>,
) -> anyhow::Result<()> {
    let (derived, class_mint_ids) = with_inherited_derivations(ctx, cd)?;
    let instantiable = !target.is_abstract_or_mixin(cd_name);
    let default_mint_ids = ctx
        .class_default_mint_ids
        .get_str(cd_name)
        .unwrap_or(Obj::None);
    let Ok(slots) = target.induced_slots(cd_name) else {
        return Ok(());
    };
    for slot in slots {
        if derived.contains(&slot.name) {
            continue;
        }
        if slot.identifier && !instantiable {
            continue;
        }
        if slot.identifier && mints_ids(&ctx.spec_mint_ids, &default_mint_ids, &class_mint_ids) {
            messages.push(ValidationMessage::new(
                Severity::Info,
                cd_path,
                format!(
                    "Identifier slot '{}' has no derivation; it will be synthesized from a hash \
                     of the record's content",
                    slot.name
                ),
            ));
        } else if slot.identifier {
            messages.push(ValidationMessage::new(
                Severity::Error,
                cd_path,
                missing_identifier_message(cd_name, &slot.name),
            ));
        } else if slot.required {
            messages.push(ValidationMessage::new(
                Severity::Warning,
                cd_path,
                format!("Required target slot '{}' has no derivation", slot.name),
            ));
        }
    }
    Ok(())
}

// ── enum derivation ──────────────────────────────────────────────────────────

/// `_validate_enum_derivation`.
fn validate_enum_derivation(
    ctx: &Ctx,
    ed: &Obj,
    messages: &mut Vec<ValidationMessage>,
) -> PyResult<()> {
    let ed_name = get_or(ed, "name", "?");
    let ed_name_text = ed_name.py_str()?;
    let ed_path = format!("enum_derivations[{ed_name_text}]");
    if ctx.target.is_some() && !in_str_set(&ed_name, &ctx.target_enums)? {
        messages.push(ValidationMessage::new(
            Severity::Error,
            &ed_path,
            format!("Target enum '{ed_name_text}' not found in target schema"),
        ));
    }
    let populated_from = get(ed, "populated_from");
    if let Some(source) = ctx.source
        && !populated_from.is_none()
    {
        let source_enums: BTreeSet<String> = source.all_enum_names().into_iter().collect();
        if !in_str_set(&populated_from, &source_enums)? {
            messages.push(ValidationMessage::new(
                Severity::Error,
                &ed_path,
                format!(
                    "Source enum '{}' (populated_from) not found in source schema",
                    populated_from.py_str()?
                ),
            ));
        }
    }
    Ok(())
}
