//! The dict upstream's `validate-spec` validates: `validator._normalize_and_collect_messages`
//! (validator.py L149-168), i.e. `spec_normalizer.normalize_spec(obj, silent=True)` on a
//! shallow copy of the loaded spec, any exception swallowed, then `version` and
//! `publication_date` passed through `_coerce_yaml_types`.
//!
//! PARITY: `normalize_spec` mutates the dict in place, phase by phase, so an exception
//! leaves it as far as it got: compact keys expanded but not canonicalised when
//! `ReferenceValidator` raises (a key it does not declare that is not a URI or CURIE, a
//! slot that cannot be coerced), canonical but not migrated when the SCAN phase raises.
//! The validator then reports structural errors against that half-normalised dict. Each
//! step here is a transcription of its Python counterpart (spec_normalizer.py and
//! spec_scan.py at v0.6.0) over [`Obj`], keeping its in-place mutations and the
//! exceptions its operations raise.

use super::pyobj::{Dict, DictRef, Obj, PyErr, PyResult};
use super::refval::model;
use linkml_map_core::validate::{Severity, ValidationMessage};

/// `_normalize_and_collect_messages(obj)`: the dict and the SCAN phase's messages (none
/// when `normalize_spec` raised, in SCAN or after it).
///
/// # Errors
/// What `_coerce_yaml_types` raises (`str()` of an integer of more than 4300 digits),
/// which upstream does not catch.
pub fn normalized_for_validation(data: &DictRef) -> PyResult<(DictRef, Vec<ValidationMessage>)> {
    // `obj = dict(obj)`.
    let obj: DictRef = std::rc::Rc::new(std::cell::RefCell::new(data.borrow().clone()));
    // `try: messages = normalize_spec(obj, silent=True) or [] except Exception: pass`
    let messages = normalize_spec(&obj).unwrap_or_default();
    // `_COERCE_FIELDS = {"version", "publication_date"}`: each field is coerced on its own.
    for field in ["version", "publication_date"] {
        let value = obj.borrow().get_str(field);
        if let Some(value) = value {
            let coerced = coerce_yaml_types(&value)?;
            obj.borrow_mut().set_str(field, coerced);
        }
    }
    Ok((obj, messages))
}

/// `_coerce_yaml_types`.
fn coerce_yaml_types(x: &Obj) -> PyResult<Obj> {
    Ok(match x {
        Obj::Dict(d) => {
            let items = d.borrow().items();
            let mut out = Dict::default();
            for (k, v) in items {
                out.set(k, coerce_yaml_types(&v)?)?;
            }
            Obj::dict(out)
        }
        Obj::List(l) => {
            let items = l.borrow().clone();
            Obj::list(
                items
                    .iter()
                    .map(coerce_yaml_types)
                    .collect::<PyResult<Vec<_>>>()?,
            )
        }
        Obj::Temporal(t) => Obj::str(&Obj::isoformat(t)),
        // `isinstance(obj, int | float)`, `bool` included.
        Obj::Bool(_) | Obj::Int(_) | Obj::Big(_) | Obj::Float(_) => Obj::str(&x.py_str()?),
        other => other.clone(),
    })
}

/// `normalize_spec(obj, silent=True)`: SHAPE, SCAN, MIGRATE.
///
/// # Errors
/// The first exception a phase raises; the dict keeps what the phases before did.
fn normalize_spec(obj: &DictRef) -> PyResult<Vec<ValidationMessage>> {
    shape_normalize(obj)?;
    let messages = scan(obj)?;
    flatten_object_derivations(obj)?;
    inherit_populated_from(obj);
    coerce_pv_populated_from_to_list(obj);
    migrate_pv_sources_to_populated_from(obj)?;
    coerce_schema_refs(obj);
    Ok(messages)
}

fn get(d: &DictRef, key: &str) -> Obj {
    d.borrow().get_str(key).unwrap_or(Obj::None)
}

/// `_iter_values_or_list`: the dicts of a dict's values or of a list.
fn values_or_list(container: &Obj) -> Vec<DictRef> {
    let items = match container {
        Obj::Dict(d) => d.borrow().values(),
        Obj::List(l) => l.borrow().clone(),
        _ => Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|o| match o {
            Obj::Dict(d) => Some(d),
            _ => None,
        })
        .collect()
}

// ── SHAPE ────────────────────────────────────────────────────────────────────

/// `_shape_normalize`.
fn shape_normalize(obj: &DictRef) -> PyResult<()> {
    pre_shape_expand_compact_keys(obj);
    let normalized = normalize_transform_spec(obj)?;
    let items = normalized.borrow().items();
    let mut target = obj.borrow_mut();
    target.clear();
    for (k, v) in items {
        target.set(k, v)?;
    }
    Ok(())
}

/// `normalize_transform_spec`.
fn normalize_transform_spec(obj: &DictRef) -> PyResult<DictRef> {
    let normalized = model().normalize(&Obj::Dict(obj.clone()))?;
    let Obj::Dict(out) = normalized else {
        return Err(PyErr::new(
            "AttributeError",
            "normalized spec is not a dict",
        ));
    };
    let class_derivations = out
        .borrow()
        .get_str("class_derivations")
        .unwrap_or_else(|| Obj::list(Vec::new()));
    let cd_iter = match &class_derivations {
        Obj::Dict(d) => d.borrow().values(),
        other => other.iterate()?,
    };
    for class_spec in cd_iter {
        let Obj::Dict(class_spec) = class_spec else {
            continue;
        };
        let slot_derivations = class_spec
            .borrow()
            .get_str("slot_derivations")
            .unwrap_or_else(|| Obj::dict(Dict::default()));
        for (slot_name, slot_spec) in items_of(&slot_derivations)? {
            let _ = slot_name;
            normalize_slot_class_derivations(&slot_spec)?;
        }
    }
    Ok(out)
}

/// `x.items()`: an `AttributeError` for anything but a `dict`.
fn items_of(x: &Obj) -> PyResult<Vec<(Obj, Obj)>> {
    match x {
        Obj::Dict(d) => Ok(d.borrow().items()),
        other => Err(PyErr::new(
            "AttributeError",
            format!("'{}' object has no attribute 'items'", other.type_name()),
        )),
    }
}

/// `_normalize_slot_class_derivations`.
fn normalize_slot_class_derivations(slot_spec: &Obj) -> PyResult<()> {
    let slot_cd = slot_spec.get_attr_get(&Obj::str("class_derivations"))?;
    let Obj::List(slot_cd) = slot_cd else {
        return Ok(());
    };
    expand_compact_keys(&slot_cd.borrow().clone(), &slot_cd);
    let entries = slot_cd.borrow().clone();
    for cd_entry in entries {
        let Obj::Dict(cd_entry) = cd_entry else {
            continue;
        };
        let normalized = model().normalize(&Obj::Dict(cd_entry.clone()))?;
        let items = items_of(&normalized)?;
        {
            let mut entry = cd_entry.borrow_mut();
            entry.clear();
            for (k, v) in items {
                entry.set(k, v)?;
            }
        }
        let nested = cd_entry
            .borrow()
            .get_str("slot_derivations")
            .unwrap_or_else(|| Obj::dict(Dict::default()));
        for (_, nested_sd) in items_of(&nested)? {
            if nested_sd.as_dict().is_some() {
                normalize_slot_class_derivations(&nested_sd)?;
            }
        }
    }
    Ok(())
}

/// `_expand_compact_keys(items)`: `items` is the list's current content, `list` the list.
fn expand_compact_keys(items: &[Obj], list: &std::rc::Rc<std::cell::RefCell<Vec<Obj>>>) {
    for (i, item) in items.iter().enumerate() {
        let Obj::Dict(d) = item else { continue };
        let only = {
            let d = d.borrow();
            if d.len() == 1 {
                d.items().into_iter().next()
            } else {
                None
            }
        };
        let Some((key, val)) = only else { continue };
        if key.as_str() == Some("name") {
            continue;
        }
        let expanded = match val {
            Obj::Dict(v) => v,
            Obj::None => std::rc::Rc::new(std::cell::RefCell::new(Dict::default())),
            _ => continue,
        };
        {
            let mut e = expanded.borrow_mut();
            if !e.contains_str("name") {
                e.set_str("name", key);
            }
        }
        list.borrow_mut()[i] = Obj::Dict(expanded);
    }
}

/// `_expand_compact_keys` of an object that may be a list.
fn expand_if_list(x: &Obj) {
    if let Obj::List(l) = x {
        let items = l.borrow().clone();
        expand_compact_keys(&items, l);
    }
}

/// `_pre_shape_expand_compact_keys`.
fn pre_shape_expand_compact_keys(obj: &DictRef) {
    preprocess_class_derivations(obj);
    preprocess_enum_derivations(obj);
    for cd in values_or_list(&get(obj, "class_derivations")) {
        expand_compact_keys_in_class_deriv(&cd);
    }
}

/// `_expand_compact_keys_in_class_deriv`.
fn expand_compact_keys_in_class_deriv(cd: &DictRef) {
    for sd in values_or_list(&get(cd, "slot_derivations")) {
        let nested_cds = get(&sd, "class_derivations");
        expand_if_list(&nested_cds);
        for ncd in values_or_list(&nested_cds) {
            expand_compact_keys_in_class_deriv(&ncd);
        }
        if let Obj::List(ods) = get(&sd, "object_derivations") {
            let ods = ods.borrow().clone();
            for od in ods {
                let Obj::Dict(od) = od else { continue };
                let od_cds = get(&od, "class_derivations");
                expand_if_list(&od_cds);
                for ncd in values_or_list(&od_cds) {
                    expand_compact_keys_in_class_deriv(&ncd);
                }
            }
        }
    }
}

/// Replace the `None` values of a dict by new empty dicts.
fn none_values_to_dicts(d: &DictRef) {
    let items = d.borrow().items();
    for (k, v) in items {
        if v.is_none() {
            let _ = d.borrow_mut().set(k, Obj::dict(Dict::default()));
        }
    }
}

/// `_preprocess_enum_derivations`.
fn preprocess_enum_derivations(obj: &DictRef) {
    match get(obj, "enum_derivations") {
        Obj::Dict(eds) => none_values_to_dicts(&eds),
        eds @ Obj::List(_) => expand_if_list(&eds),
        _ => {}
    }
    for ed in values_or_list(&get(obj, "enum_derivations")) {
        expand_if_list(&get(&ed, "permissible_value_derivations"));
    }
}

/// `_preprocess_class_derivations`.
fn preprocess_class_derivations(obj: &DictRef) {
    match get(obj, "class_derivations") {
        Obj::Dict(cd) => none_values_to_dicts(&cd),
        cd @ Obj::List(_) => expand_if_list(&cd),
        _ => {}
    }
}

// ── SCAN ─────────────────────────────────────────────────────────────────────

/// `spec_scan.iter_derivation_dicts`.
fn iter_derivation_dicts(raw: &Obj) -> Vec<DictRef> {
    match raw {
        Obj::List(l) => l
            .borrow()
            .iter()
            .filter_map(|o| o.as_dict().cloned())
            .collect(),
        Obj::Dict(d) => {
            let items = d.borrow().items();
            items
                .into_iter()
                .map(|(name, body)| {
                    let mut copied = match &body {
                        Obj::Dict(b) => b.borrow().clone(),
                        _ => Dict::default(),
                    };
                    if !copied.contains_str("name") {
                        copied.set_str("name", name);
                    }
                    std::rc::Rc::new(std::cell::RefCell::new(copied))
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// `spec_scan.check_deprecated_fields` over the post-SHAPE dict, so names are the objects
/// the dict holds (formatted with `str()`), not the raw spec's.
///
/// # Errors
/// `", ".join(names[:5])` raises `TypeError` when one of the first five names of a list
/// is not a `str` (a derivation whose `name` is `null`), which stops `normalize_spec`
/// before MIGRATE; `str()` of a name raises for an integer of more than 4300 digits.
fn scan(data: &DictRef) -> PyResult<Vec<ValidationMessage>> {
    let name_of = |d: &DictRef| {
        d.borrow()
            .get_str("name")
            .unwrap_or_else(|| Obj::str("<unnamed>"))
    };
    let truthy = |d: &DictRef, key: &str| get(d, key).truthy();
    let mut messages = Vec::new();
    let mut sources_counts: [(&str, Vec<Obj>); 4] = [
        ("ClassDerivation", Vec::new()),
        ("SlotDerivation", Vec::new()),
        ("EnumDerivation", Vec::new()),
        ("PermissibleValueDerivation", Vec::new()),
    ];
    let mut derived_from_names = Vec::new();
    let mut object_derivation_names = Vec::new();
    for cd in iter_derivation_dicts(&get(data, "class_derivations")) {
        let cd_name = name_of(&cd);
        if truthy(&cd, "sources") {
            sources_counts[0].1.push(cd_name.clone());
        }
        for sd in iter_derivation_dicts(&get(&cd, "slot_derivations")) {
            let sd_name = name_of(&sd);
            if truthy(&sd, "sources") {
                sources_counts[1].1.push(sd_name.clone());
            }
            if truthy(&sd, "derived_from") {
                derived_from_names.push(sd_name.clone());
            }
            if truthy(&sd, "object_derivations") {
                object_derivation_names.push(sd_name.clone());
                if truthy(&sd, "class_derivations") {
                    let (cd_name, sd_name) = (cd_name.py_str()?, sd_name.py_str()?);
                    messages.push(ValidationMessage::new(
                        Severity::Error,
                        format!("$.class_derivations[{cd_name}].slot_derivations[{sd_name}]"),
                        format!(
                            "SlotDerivation '{sd_name}' sets both 'object_derivations' and \
                             'class_derivations'. Remove 'object_derivations' and use \
                             'class_derivations' only."
                        ),
                    ));
                }
            }
        }
    }
    for ed in iter_derivation_dicts(&get(data, "enum_derivations")) {
        let ed_name = name_of(&ed);
        if truthy(&ed, "sources") {
            sources_counts[2].1.push(ed_name.clone());
        }
        for pvd in iter_derivation_dicts(&get(&ed, "permissible_value_derivations")) {
            let pvd_name = name_of(&pvd);
            if truthy(&pvd, "sources") {
                sources_counts[3].1.push(pvd_name.clone());
                if truthy(&pvd, "populated_from") {
                    let (ed_name, pvd_name) = (ed_name.py_str()?, pvd_name.py_str()?);
                    messages.push(ValidationMessage::new(
                        Severity::Error,
                        format!(
                            "$.enum_derivations[{ed_name}].permissible_value_derivations[{pvd_name}]"
                        ),
                        format!(
                            "PermissibleValueDerivation '{pvd_name}' sets both 'populated_from' \
                             and 'sources'. These are alternative spellings of the same field; \
                             set only 'populated_from' (which now accepts a list)."
                        ),
                    ));
                }
            }
        }
    }
    for (deriv_type, names) in &sources_counts {
        if !names.is_empty() {
            let (preview, suffix) = preview(names)?;
            messages.push(deprecated(
                format!("$.{deriv_type}"),
                format!(
                    "{} {deriv_type}(s) use 'sources', which is deprecated: {preview}{suffix}. \
                     Use 'populated_from' instead. 'sources' will be removed in a future version.",
                    names.len()
                ),
            ));
        }
    }
    if !object_derivation_names.is_empty() {
        let (preview, suffix) = preview(&object_derivation_names)?;
        messages.push(deprecated(
            "$.SlotDerivation".to_owned(),
            format!(
                "{} SlotDerivation(s) use 'object_derivations', which is deprecated and \
                 flattened into 'class_derivations' at load time: {preview}{suffix}. Use \
                 list-based 'class_derivations' instead. 'object_derivations' will be removed \
                 in a future version. See https://github.com/linkml/linkml-map/issues/112",
                object_derivation_names.len()
            ),
        ));
    }
    if !derived_from_names.is_empty() {
        let (preview, suffix) = preview(&derived_from_names)?;
        messages.push(deprecated(
            "$.SlotDerivation".to_owned(),
            format!(
                "{} SlotDerivation(s) use 'derived_from', which is deprecated and ignored by \
                 the runtime: {preview}{suffix}. This field can be removed \u{2014} source slot \
                 dependencies are derivable from 'expr'. 'derived_from' will be removed in a \
                 future version.",
                derived_from_names.len()
            ),
        ));
    }
    for schema_field in ["source_schema", "target_schema"] {
        if matches!(get(data, schema_field), Obj::Str(_)) {
            messages.push(deprecated(
                format!("$.{schema_field}"),
                format!(
                    "'{schema_field}' is set to a bare string, which is deprecated. Use the \
                     SchemaReference object form '{schema_field}: {{name: ...}}'. The string \
                     form will be removed in a future version."
                ),
            ));
        }
    }
    Ok(messages)
}

/// `", ".join(names[:5])` and the `" (and N more)"` suffix.
fn preview(names: &[Obj]) -> PyResult<(String, String)> {
    let mut parts = Vec::new();
    for (i, name) in names.iter().take(5).enumerate() {
        match name.as_str() {
            Some(s) => parts.push(s.to_owned()),
            None => {
                return Err(PyErr::new(
                    "TypeError",
                    format!(
                        "sequence item {i}: expected str instance, {} found",
                        name.type_name()
                    ),
                ));
            }
        }
    }
    let suffix = if names.len() > 5 {
        format!(" (and {} more)", names.len() - 5)
    } else {
        String::new()
    };
    Ok((parts.join(", "), suffix))
}

/// A `warning` in the `deprecated` category.
fn deprecated(path: String, message: String) -> ValidationMessage {
    ValidationMessage::new(Severity::Warning, path, message).with_category("deprecated")
}

// ── MIGRATE ──────────────────────────────────────────────────────────────────

/// `_flatten_object_derivations`.
fn flatten_object_derivations(obj: &DictRef) -> PyResult<()> {
    for cd in values_or_list(&get(obj, "class_derivations")) {
        flatten_ods_in_class_deriv(&cd)?;
    }
    Ok(())
}

/// `_flatten_ods_in_class_deriv`.
fn flatten_ods_in_class_deriv(cd: &DictRef) -> PyResult<()> {
    for sd in values_or_list(&get(cd, "slot_derivations")) {
        let ods = get(&sd, "object_derivations");
        if ods.truthy() {
            let mut flattened = Vec::new();
            for od in ods.iterate()? {
                let Obj::Dict(od) = od else { continue };
                let od_cd = od
                    .borrow()
                    .get_str("class_derivations")
                    .unwrap_or_else(|| Obj::dict(Dict::default()));
                match &od_cd {
                    Obj::Dict(by_name) => {
                        for (name, body) in by_name.borrow().items() {
                            let entry = match body {
                                Obj::Dict(b) => b,
                                _ => std::rc::Rc::new(std::cell::RefCell::new(Dict::default())),
                            };
                            if !entry.borrow().contains_str("name") {
                                entry.borrow_mut().set_str("name", name);
                            }
                            flattened.push(Obj::Dict(entry));
                        }
                    }
                    Obj::List(items) => flattened.extend(items.borrow().iter().cloned()),
                    _ => {}
                }
            }
            let mut sd_mut = sd.borrow_mut();
            sd_mut.set_str("class_derivations", Obj::list(flattened));
            sd_mut.pop_str("object_derivations");
        }
        for ncd in values_or_list(&get(&sd, "class_derivations")) {
            flatten_ods_in_class_deriv(&ncd)?;
        }
    }
    Ok(())
}

/// `_inherit_populated_from`.
fn inherit_populated_from(obj: &DictRef) {
    for cd in values_or_list(&get(obj, "class_derivations")) {
        inherit_pf_in_slots(&get(&cd, "slot_derivations"), &get(&cd, "populated_from"));
    }
}

/// `_inherit_pf_in_slots`.
fn inherit_pf_in_slots(slots: &Obj, parent_pf: &Obj) {
    for sd in values_or_list(slots) {
        for ncd in values_or_list(&get(&sd, "class_derivations")) {
            if !get(&ncd, "populated_from").truthy() && parent_pf.truthy() {
                ncd.borrow_mut()
                    .set_str("populated_from", parent_pf.clone());
            }
            inherit_pf_in_slots(&get(&ncd, "slot_derivations"), &get(&ncd, "populated_from"));
        }
    }
}

/// `_iter_pv_derivations`.
fn pv_derivations(obj: &DictRef) -> Vec<DictRef> {
    let eds = match get(obj, "enum_derivations") {
        Obj::Dict(d) => d.borrow().values(),
        Obj::List(l) => l.borrow().clone(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for ed in eds {
        let Obj::Dict(ed) = ed else { continue };
        let pvds = match get(&ed, "permissible_value_derivations") {
            Obj::Dict(d) => d.borrow().values(),
            Obj::List(l) => l.borrow().clone(),
            _ => continue,
        };
        out.extend(pvds.into_iter().filter_map(|p| p.as_dict().cloned()));
    }
    out
}

/// `_coerce_pv_populated_from_to_list`.
fn coerce_pv_populated_from_to_list(obj: &DictRef) {
    for pvd in pv_derivations(obj) {
        let Some(pf) = pvd.borrow().get_str("populated_from") else {
            continue;
        };
        let all_none = pf
            .as_list()
            .is_some_and(|l| l.borrow().iter().all(Obj::is_none));
        if pf.is_none() || all_none {
            pvd.borrow_mut().pop_str("populated_from");
        } else if pf.as_str().is_some() {
            pvd.borrow_mut()
                .set_str("populated_from", Obj::list(vec![pf]));
        }
    }
}

/// `_migrate_pv_sources_to_populated_from`.
fn migrate_pv_sources_to_populated_from(obj: &DictRef) -> PyResult<()> {
    for pvd in pv_derivations(obj) {
        let srcs = pvd.borrow_mut().pop_str("sources").unwrap_or(Obj::None);
        if srcs.truthy() && !get(&pvd, "populated_from").truthy() {
            let value = match &srcs {
                Obj::Str(_) => Obj::list(vec![srcs.clone()]),
                other => Obj::list(other.iterate()?),
            };
            pvd.borrow_mut().set_str("populated_from", value);
        }
    }
    Ok(())
}

/// `_coerce_schema_refs`.
fn coerce_schema_refs(obj: &DictRef) {
    for field in ["source_schema", "target_schema"] {
        let value = get(obj, field);
        if value.as_str().is_some() {
            let mut d = Dict::default();
            d.set_str("name", value);
            obj.borrow_mut().set_str(field, Obj::dict(d));
        }
    }
}
