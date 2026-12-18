//! `is_a` / `mixins` inheritance between class derivations.
//!
//! Native port of `Transformer._class_derivation_ancestors`,
//! `Transformer._find_class_derivation_by_name` and
//! `Transformer._with_inherited_fields` (`transformer/transformer.py`).
//!
//! Upstream resolves ancestors by *name* against the original (un-normalised)
//! specification and merges **every** field of each ancestor into a copy of the
//! derivation: collections are merged (the child wins on a key clash), lists are
//! extended and unset scalars are copied. The merge is used by
//! `Transformer._get_class_derivation` (per object) and, since upstream
//! `cd395ff`, once per block by `transform_spec` (streaming tabular input).
//!
//! Both halves are verified kernels: the ancestor walk is
//! [`linkml_map_verified::inheritance`] and the merge of each field is
//! [`linkml_map_verified::inherit_merge::inherit_field`]. What is left here is
//! glue: reading each field's shape (interning dict keys), cloning the parts the
//! kernel names, and the error values. [`Inheritance`] builds the name graph of a
//! specification once, for callers that merge many of its derivations.

use indexmap::{IndexMap, IndexSet};
use linkml_map_verified::inherit_merge::{FieldShape, MergeError, Merged, Piece, inherit_field};
use linkml_map_verified::inheritance::{
    AncestorIndex, DeclNames, NamedInheritanceError, resolve_ancestors_by_name,
};

use crate::datamodel::ClassDerivation;
use crate::error::{Error, Result};

/// Find a class derivation by name; the first match wins.
///
/// Mirrors `Transformer._find_class_derivation_by_name`, which raises
/// `KeyError("No class derivation named '<name>'")` for an unknown name.
///
/// # Errors
/// Upstream's `KeyError` (see [`no_class_derivation_named`]) when no derivation has that name.
pub fn find_class_derivation_by_name<'a>(
    all: &'a [ClassDerivation],
    name: &str,
) -> Result<&'a ClassDerivation> {
    all.iter()
        .find(|cd| cd.name == name)
        .ok_or_else(|| no_class_derivation_named(name))
}

/// The `KeyError` `Transformer._find_class_derivation_by_name` raises for `name`; its `str`
/// is the `repr` of its message.
///
/// PARITY: transformer.py L609-618. A parent named by `is_a` or `mixins` is looked up there,
/// not by `_get_class_derivation` (whose failure is the `ValueError` of
/// [`Error::NoClassDerivation`]).
fn no_class_derivation_named(name: &str) -> Error {
    Error::Python(format!(
        "KeyError: {}",
        crate::pyfmt::py_repr_str(&format!("No class derivation named '{name}'"))
    ))
}

/// `cd`'s names as upstream's inheritance walk reads them.
fn decl_names(cd: &ClassDerivation) -> DeclNames<'_> {
    DeclNames {
        name: &cd.name,
        mixins: cd.mixins.as_deref().unwrap_or_default(),
        is_a: cd.is_a.as_deref(),
    }
}

/// The error upstream raises where the walk does.
///
/// PARITY: upstream raises `RecursionError` once the walk is about 1000 calls
/// deep (Python's recursion limit, less however deep the caller already is),
/// even on an acyclic chain. That depth is not a property of the
/// specification, so it cannot be reproduced faithfully; Rust returns `Ok` for
/// any acyclic chain, and reports `CyclicInheritance` exactly where upstream
/// would recurse at every limit. Upstream's `RecursionError` names no class;
/// the derivation named here is one on the cycle.
fn walk_error(all: &[ClassDerivation], err: NamedInheritanceError<'_>) -> Error {
    match err {
        NamedInheritanceError::Cycle(c) => Error::CyclicInheritance(all[c].name.clone()),
        NamedInheritanceError::MissingParent(name) => no_class_derivation_named(name),
    }
}

/// All `is_a` / `mixins` ancestors of `cd`, keyed by name in upstream's
/// insertion order: each parent (mixins first, then `is_a`) followed by that
/// parent's own ancestors.
///
/// Mirrors `Transformer._class_derivation_ancestors`. Ancestors are the raw
/// entries of `all`, not merged copies. Only `cd`'s parents are read: every
/// parent name, `cd`'s own included, is looked up in `all` (first match), so
/// `cd` need not be an entry of `all`, and a walk that comes back to `cd`'s
/// name continues from the first derivation of that name.
///
/// Builds the name graph of `all` for this one call; [`Inheritance`] builds it
/// once for many.
///
/// # Errors
/// Upstream's `KeyError` for an unknown parent name;
/// [`Error::CyclicInheritance`] if the chain loops (upstream would hit a
/// `RecursionError`).
pub fn class_derivation_ancestors<'a>(
    cd: &ClassDerivation,
    all: &'a [ClassDerivation],
) -> Result<IndexMap<String, &'a ClassDerivation>> {
    // Interning, name lookup, first-match resolution and the walk are the
    // verified `resolve_ancestors_by_name`; what is left here is building its
    // input and the result.
    let names: Vec<DeclNames> = all.iter().map(decl_names).collect();
    let order =
        resolve_ancestors_by_name(&names, &decl_names(cd)).map_err(|e| walk_error(all, e))?;

    // The kernel returns each key once, as the first derivation of its name,
    // so every insert adds a new key.
    let mut out = IndexMap::with_capacity(order.len());
    for idx in order {
        let ancestor = &all[idx];
        out.insert(ancestor.name.clone(), ancestor);
    }
    Ok(out)
}

/// Return `cd` with the fields it leaves unset filled in from its
/// `is_a` / `mixins` ancestors: [`Inheritance::with_inherited_fields`] for one
/// derivation.
///
/// # Errors
/// As [`Inheritance::with_inherited_fields`].
pub fn with_inherited_fields(
    cd: &ClassDerivation,
    all: &[ClassDerivation],
) -> Result<ClassDerivation> {
    Inheritance::new(all).with_inherited_fields(cd)
}

/// The class derivations of a specification with their `is_a` / `mixins` name
/// graph built once, so that merging every derivation costs time linear in
/// the ancestors each one has, not in the length of the specification.
pub struct Inheritance<'a> {
    all: &'a [ClassDerivation],
    index: AncestorIndex<'a>,
}

impl<'a> Inheritance<'a> {
    /// Intern the names of `all` and build their inheritance graph.
    pub fn new(all: &'a [ClassDerivation]) -> Self {
        let names: Vec<DeclNames<'a>> = all.iter().map(decl_names).collect();
        Self {
            all,
            index: AncestorIndex::new(&names),
        }
    }

    /// The ancestors of `cd` among the derivations, in upstream's order: as
    /// [`class_derivation_ancestors`], without the names.
    ///
    /// # Errors
    /// As [`class_derivation_ancestors`].
    pub fn ancestors(&mut self, cd: &'a ClassDerivation) -> Result<Vec<&'a ClassDerivation>> {
        let all = self.all;
        let order = self
            .index
            .resolve(&decl_names(cd))
            .map_err(|e| walk_error(all, e))?;
        Ok(order.into_iter().map(|idx| &all[idx]).collect())
    }

    /// Return `cd` with the fields it leaves unset filled in from its
    /// `is_a` / `mixins` ancestors.
    ///
    /// Mirrors `Transformer._with_inherited_fields`: for each ancestor (in
    /// [`class_derivation_ancestors`] order) and each of its fields that is
    /// neither `None` nor `[]`, a list field is extended, a mapping field is
    /// merged with the descendant's entries winning (and earlier ancestors
    /// winning over later ones), and a field the descendant leaves `None` takes
    /// the ancestor's value. Returns a plain clone when `cd` has no ancestors.
    ///
    /// Not idempotent for list fields (`mixins`, `implements`, `comments`,
    /// `sources`), exactly like upstream, so apply it once per derivation, to
    /// the raw entry of the specification.
    ///
    /// `cd`'s own slot derivations are first induced as upstream's
    /// `derived_specification` holds them ([`induce_populated_from`]).
    ///
    /// # Errors
    /// As [`class_derivation_ancestors`]; [`Error::Python`] with the
    /// `TypeError` upstream raises merging an untyped field (`overrides`,
    /// `target_definition`) of one shape into another.
    pub fn with_inherited_fields(&mut self, cd: &'a ClassDerivation) -> Result<ClassDerivation> {
        self.with_inherited_fields_as_derived(cd, false)
    }

    /// [`Inheritance::with_inherited_fields`] on `cd` as upstream's
    /// `derived_specification` holds it: `source_class` says whether `cd`'s
    /// name is a class of the source schema, in which case a `cd` without a
    /// (truthy) `populated_from` reads that class.
    ///
    /// PARITY: `induce_missing_values` (`inference/inference.py`) first sets
    /// `cd.populated_from = cd.name` on every such derivation, and the
    /// `_with_inherited_fields` of `_get_class_derivation` and `transform_spec`
    /// merges the derivation of `derived_specification`, so its induced
    /// `populated_from` is set and no ancestor's is taken.
    ///
    /// # Errors
    /// As [`Inheritance::with_inherited_fields`].
    pub fn with_inherited_fields_as_derived(
        &mut self,
        cd: &'a ClassDerivation,
        source_class: bool,
    ) -> Result<ClassDerivation> {
        let ancestors = self.ancestors(cd)?;
        let mut own = cd.clone();
        if source_class && own.populated_from.as_deref().is_none_or(str::is_empty) {
            own.populated_from = Some(own.name.clone());
        }
        induce_populated_from(&mut own);
        if ancestors.is_empty() {
            return Ok(own);
        }
        let owners: Vec<&ClassDerivation> = std::iter::once(&own).chain(ancestors).collect();
        merge_fields(&owners)
    }
}

/// The part of upstream `induce_missing_values` that rewrites slot derivations: a slot
/// derivation of `cd` itself with none of `populated_from`, `expr`, `value` or (non-empty)
/// `class_derivations` gets `populated_from = <its name>` (the "null mapping copies the
/// same-named source slot" default).
///
/// Everything that reads `populated_from` then sees what it sees upstream: `value_mappings`,
/// `missing_values`, `offset` and unit conversion apply to the copied value, and `sources`
/// is dead (`_derive_slot` tries `populated_from` first). Only `cd`'s own slot derivations are
/// induced: those inherited through `is_a` / `mixins` come from the raw specification, and
/// nested `class_derivations` are never visited, so both stay bare and keep their `sources`.
/// Induction also infers `range` from the source slot's class range; that step is not ported.
///
/// "Unset" is `None`, not falsy, as in upstream: `populated_from: ""` or `expr: ""` is set,
/// so it is not induced, and (being falsy) it matches no arm at run time.
fn induce_populated_from(cd: &mut ClassDerivation) {
    for sd in cd.slot_derivations.iter_mut().flat_map(|m| m.values_mut()) {
        if sd.populated_from.is_none()
            && sd.expr.is_none()
            && sd.value.is_none()
            && sd.class_derivations.as_ref().is_none_or(Vec::is_empty)
        {
            sd.populated_from = Some(sd.name.clone());
        }
    }
}

/// The body of `_with_inherited_fields`' loop over `ancestor.__dict__`, for
/// every field: `owners[0]` is the derivation, `owners[i + 1]` its `i`-th
/// ancestor.
///
/// Each field is its own fold over the ancestors (no step reads another
/// field), run by the verified [`inherit_field`]. Rust's `None` for a list or
/// dict field is upstream's default `[]` or `{}`; an empty result keeps the
/// derivation's own `None` or empty value.
///
/// PARITY: upstream's `setattr(cd, k, v)` gives the copy the ancestor's own
/// list or dict, which a later ancestor's `extend` / `update` then changes in
/// place, in `self.specification`, for every later call. That happens only to
/// a field the derivation leaves `None`: the untyped `overrides` and
/// `target_definition`, which nothing downstream reads, or a list or dict
/// field written `null` (Rust reads it as unset, as it reads it absent). The
/// history this leaves behind is not reproduced; each merge here sees the
/// specification as written.
fn merge_fields(owners: &[&ClassDerivation]) -> Result<ClassDerivation> {
    let own = owners[0];
    // Only the untyped fields can raise. Upstream raises at the first ancestor
    // that does, and within it at the field `__dict__` lists first.
    let overrides = inherit_json(owners, |c| &c.overrides);
    let target_definition = inherit_json(owners, |c| &c.target_definition);
    let (overrides, target_definition) = match (overrides, target_definition) {
        (Ok(o), Ok(t)) => (o, t),
        (Err((_, e)), Ok(_)) | (Ok(_), Err((_, e))) => return Err(e.into()),
        (Err((i, e)), Err((j, f))) => return Err(if i <= j { e } else { f }.into()),
    };
    let str_shape = |s: &String| FieldShape::Str(s.chars().count());
    Ok(ClassDerivation {
        // A `str`, never `None`: the loop leaves it alone.
        name: own.name.clone(),
        sources: inherit_list(owners, |c| &c.sources),
        expression_mappings: inherit_map(owners, |c| &c.expression_mappings),
        populated_from: inherit_scalar(owners, |c| &c.populated_from, str_shape),
        joins: inherit_map(owners, |c| &c.joins),
        slot_derivations: inherit_map(owners, |c| &c.slot_derivations),
        target_definition,
        pivot_operation: inherit_scalar(owners, |c| &c.pivot_operation, |_| FieldShape::Other),
        mint_ids: inherit_scalar(owners, |c| &c.mint_ids, |_| FieldShape::Other),
        copy_directives: inherit_map(owners, |c| &c.copy_directives),
        overrides,
        is_a: inherit_scalar(owners, |c| &c.is_a, str_shape),
        mixins: inherit_list(owners, |c| &c.mixins),
        value_mappings: inherit_map(owners, |c| &c.value_mappings),
        expression_to_value_mappings: inherit_map(owners, |c| &c.expression_to_value_mappings),
        expression_to_expression_mappings: inherit_map(owners, |c| {
            &c.expression_to_expression_mappings
        }),
        mirror_source: inherit_scalar(owners, |c| &c.mirror_source, |_| FieldShape::Other),
        description: inherit_scalar(owners, |c| &c.description, str_shape),
        implements: inherit_list(owners, |c| &c.implements),
        comments: inherit_list(owners, |c| &c.comments),
    })
}

/// [`inherit_field`] over the shapes of every owner's value.
fn run_kernel(shapes: &[FieldShape], nkeys: usize) -> std::result::Result<Merged, MergeError> {
    inherit_field(&shapes[0], &shapes[1..], nkeys)
}

/// A dict field (`Option<IndexMap>`, unset meaning `{}`).
fn inherit_map<'o, V: Clone + 'o>(
    owners: &[&'o ClassDerivation],
    field: impl Fn(&'o ClassDerivation) -> &'o Option<IndexMap<String, V>>,
) -> Option<IndexMap<String, V>> {
    let mut keys: IndexSet<&str> = IndexSet::new();
    let shapes: Vec<FieldShape> = owners
        .iter()
        .map(|&cd| {
            FieldShape::Dict(
                field(cd)
                    .iter()
                    .flatten()
                    .map(|(k, _)| keys.insert_full(k.as_str()).0)
                    .collect(),
            )
        })
        .collect();
    match run_kernel(&shapes, keys.len()) {
        Ok(Merged::Dict(entries)) if entries.is_empty() => field(owners[0]).clone(),
        Ok(Merged::Dict(entries)) => Some(
            entries
                .into_iter()
                .map(|(_, at)| {
                    let (k, v) = field(owners[at.owner])
                        .as_ref()
                        .and_then(|m| m.get_index(at.pos))
                        .expect("the kernel's origins are in their owners");
                    (k.clone(), v.clone())
                })
                .collect(),
        ),
        _ => unreachable!("a dict merged with dicts stays a dict and never raises"),
    }
}

/// A list field (`Option<Vec<String>>`, unset meaning `[]`).
fn inherit_list<'o>(
    owners: &[&'o ClassDerivation],
    field: impl Fn(&'o ClassDerivation) -> &'o Option<Vec<String>>,
) -> Option<Vec<String>> {
    let shapes: Vec<FieldShape> = owners
        .iter()
        .map(|&cd| FieldShape::List(field(cd).as_ref().map_or(0, Vec::len)))
        .collect();
    match run_kernel(&shapes, 0) {
        Ok(Merged::List(pieces)) if pieces.is_empty() => field(owners[0]).clone(),
        Ok(Merged::List(pieces)) => Some(
            pieces
                .into_iter()
                .map(|piece| match piece {
                    Piece::Item(at) => field(owners[at.owner])
                        .as_ref()
                        .expect("the kernel's origins are in their owners")[at.pos]
                        .clone(),
                    _ => unreachable!("lists extended by lists hold their items"),
                })
                .collect(),
        ),
        _ => unreachable!("a list extended by lists stays a list and never raises"),
    }
}

/// A field holding neither a list nor a dict; `shape` reads a set value.
fn inherit_scalar<'o, T: Clone + 'o>(
    owners: &[&'o ClassDerivation],
    field: impl Fn(&'o ClassDerivation) -> &'o Option<T>,
    shape: impl Fn(&T) -> FieldShape,
) -> Option<T> {
    let shapes: Vec<FieldShape> = owners
        .iter()
        .map(|&cd| field(cd).as_ref().map_or(FieldShape::Unset, &shape))
        .collect();
    match run_kernel(&shapes, 0) {
        Ok(Merged::Unset) => None,
        Ok(Merged::Whole(owner)) => field(owners[owner]).clone(),
        _ => unreachable!("a value that is neither a list nor a dict never becomes one"),
    }
}

/// A `TypeError` of the merge, before it is known at which ancestor.
enum MergeTypeError {
    NotIterable(&'static str),
    NotAMapping(&'static str),
}

impl From<MergeTypeError> for Error {
    fn from(e: MergeTypeError) -> Self {
        Error::Python(match e {
            MergeTypeError::NotIterable(ty) => format!("TypeError: '{ty}' object is not iterable"),
            MergeTypeError::NotAMapping(ty) => format!("TypeError: '{ty}' object is not a mapping"),
        })
    }
}

/// Python's type name for a YAML value.
fn py_type_name(v: &serde_json::Value) -> &'static str {
    use serde_json::Value as J;
    match v {
        J::Null => "NoneType",
        J::Bool(_) => "bool",
        J::Number(n) if n.is_f64() => "float",
        J::Number(_) => "int",
        J::String(_) => "str",
        J::Array(_) => "list",
        J::Object(_) => "dict",
    }
}

/// An untyped field (`overrides`, `target_definition`: `Any` upstream), whose
/// value may be of any shape: every branch of the loop applies to it.
fn inherit_json<'o>(
    owners: &[&'o ClassDerivation],
    field: impl Fn(&'o ClassDerivation) -> &'o Option<serde_json::Value>,
) -> std::result::Result<Option<serde_json::Value>, (usize, MergeTypeError)> {
    use serde_json::Value as J;
    let mut keys: IndexSet<&str> = IndexSet::new();
    let shapes: Vec<FieldShape> = owners
        .iter()
        .map(|&cd| match field(cd) {
            None | Some(J::Null) => FieldShape::Unset,
            Some(J::Array(items)) => FieldShape::List(items.len()),
            Some(J::Object(m)) => {
                FieldShape::Dict(m.keys().map(|k| keys.insert_full(k.as_str()).0).collect())
            }
            Some(J::String(s)) => FieldShape::Str(s.chars().count()),
            Some(J::Bool(_) | J::Number(_)) => FieldShape::Other,
        })
        .collect();
    let value = |owner: usize| field(owners[owner]).as_ref().expect("a set value");
    let type_name = |i: usize| py_type_name(value(i + 1));
    match run_kernel(&shapes, keys.len()) {
        Ok(Merged::Unset) => Ok(field(owners[0]).clone()),
        Ok(Merged::Whole(owner)) => Ok(field(owners[owner]).clone()),
        Ok(Merged::List(pieces)) => {
            let mut chars: Vec<Option<Vec<char>>> = vec![None; owners.len()];
            let mut items = Vec::with_capacity(pieces.len());
            for piece in pieces {
                items.push(match piece {
                    Piece::Item(at) => value(at.owner)[at.pos].clone(),
                    Piece::Key(k) => J::String(keys[k].to_owned()),
                    Piece::Char(at) => {
                        let cs = chars[at.owner].get_or_insert_with(|| {
                            value(at.owner)
                                .as_str()
                                .unwrap_or_default()
                                .chars()
                                .collect()
                        });
                        J::String(cs[at.pos].to_string())
                    }
                });
            }
            Ok(Some(J::Array(items)))
        }
        Ok(Merged::Dict(entries)) => Ok(Some(J::Object(
            entries
                .into_iter()
                .map(|(k, at)| {
                    let key = keys[k];
                    (key.to_owned(), value(at.owner)[key].clone())
                })
                .collect(),
        ))),
        Err(MergeError::NotIterable(i)) => Err((i, MergeTypeError::NotIterable(type_name(i)))),
        Err(MergeError::NotAMapping(i)) => Err((i, MergeTypeError::NotAMapping(type_name(i)))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datamodel::{AliasedClass, TransformationSpecification};
    use serde_json::json;

    fn spec(class_derivations: serde_json::Value) -> Vec<ClassDerivation> {
        let mut obj = json!({ "class_derivations": class_derivations });
        crate::datamodel::normalise_spec_json(&mut obj);
        serde_json::from_value::<TransformationSpecification>(obj)
            .unwrap()
            .class_derivations
            .unwrap()
    }

    fn slot_names(cd: &ClassDerivation) -> Vec<&str> {
        cd.slot_derivations
            .iter()
            .flatten()
            .map(|(k, _)| k.as_str())
            .collect()
    }

    #[test]
    fn ancestors_are_parent_then_its_ancestors_mixins_before_is_a() {
        let all = spec(json!({
            "G": {},
            "P1": {"is_a": "G"},
            "M": {},
            "C": {"is_a": "P1", "mixins": ["M"]},
        }));
        let names: Vec<_> = class_derivation_ancestors(&all[3], &all)
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(names, ["M", "P1", "G"]);
    }

    #[test]
    fn child_wins_and_earlier_ancestor_wins_over_later() {
        let all = spec(json!({
            "Base": {"slot_derivations": {
                "a": {"value": "base"}, "b": {"value": "base"}, "c": {"value": "base"}}},
            "Mid": {"is_a": "Base", "slot_derivations": {
                "a": {"value": "mid"}, "b": {"value": "mid"}}},
            "Leaf": {"is_a": "Mid", "slot_derivations": {"a": {"value": "leaf"}}},
        }));
        let leaf = with_inherited_fields(&all[2], &all).unwrap();
        let val = |n: &str| leaf.slot_derivations.as_ref().unwrap()[n].value.clone();
        assert_eq!(val("a"), Some(json!("leaf")));
        assert_eq!(val("b"), Some(json!("mid")));
        assert_eq!(val("c"), Some(json!("base")));
        // The descendant's own slots keep their position; inherited ones follow.
        assert_eq!(slot_names(&leaf), ["a", "b", "c"]);
    }

    /// Upstream iterates `ancestor.__dict__`, so every field is merged:
    /// `sources` (a list) and `expression_mappings` (a dict) too, and
    /// `target_definition` (untyped) by its shape, like `overrides`.
    #[test]
    fn every_field_is_merged_by_its_shape() {
        let all = spec(json!({
            "A": {
                "sources": ["s1"],
                "expression_mappings": {"k": {"key": "k", "value": "1"}},
                "target_definition": {"a": 1, "b": 2},
                "overrides": {"x": 1},
            },
            "C": {
                "is_a": "A",
                "sources": ["s0"],
                "target_definition": {"b": 9, "c": 3},
            },
        }));
        let c = with_inherited_fields(&all[1], &all).unwrap();
        assert_eq!(c.sources, Some(vec!["s0".to_owned(), "s1".to_owned()]));
        assert_eq!(
            c.expression_mappings
                .as_ref()
                .map(|m| m.keys().map(String::as_str).collect::<Vec<_>>()),
            Some(vec!["k"])
        );
        // Upstream: {'b': 9, 'c': 3, 'a': 1}.
        assert_eq!(c.target_definition, Some(json!({"b": 9, "c": 3, "a": 1})));
        let keys: Vec<&String> = c
            .target_definition
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(keys, ["b", "c", "a"]);
        assert_eq!(c.overrides, Some(json!({"x": 1})));
    }

    /// The untyped fields take every branch of upstream's loop, `TypeError`s
    /// included (each line checked against upstream 0.6.0).
    #[test]
    fn untyped_fields_follow_every_branch_of_the_loop() {
        let merge = |own: Option<serde_json::Value>, parents: &[serde_json::Value]| {
            let mut all: Vec<ClassDerivation> = parents
                .iter()
                .enumerate()
                .map(|(i, v)| ClassDerivation {
                    name: format!("A{i}"),
                    overrides: Some(v.clone()),
                    ..Default::default()
                })
                .collect();
            all.push(ClassDerivation {
                name: "C".into(),
                mixins: Some((0..parents.len()).map(|i| format!("A{i}")).collect()),
                overrides: own,
                ..Default::default()
            });
            with_inherited_fields(&all[parents.len()], &all).map(|c| c.overrides)
        };
        let type_error = |text: &str| Error::Python(format!("TypeError: {text}")).to_string();
        // A dict takes the keys it lacks; the first ancestor wins.
        assert_eq!(
            merge(
                Some(json!({"a": 1})),
                &[json!({"b": 2, "a": 5}), json!({"b": 3, "c": 4})]
            )
            .unwrap(),
            Some(json!({"a": 1, "b": 2, "c": 4}))
        );
        // A dict cannot take a value that is not a mapping.
        for (v, ty) in [
            (json!("s"), "str"),
            (json!(3), "int"),
            (json!(1.5), "float"),
            (json!([1]), "list"),
        ] {
            assert_eq!(
                merge(Some(json!({"a": 1})), &[v]).unwrap_err().to_string(),
                type_error(&format!("'{ty}' object is not a mapping"))
            );
        }
        // A list is extended by a list, a dict's keys or a string's characters...
        assert_eq!(
            merge(
                Some(json!([1, 2])),
                &[json!({"x": 1, "y": 2}), json!("ab"), json!([3])]
            )
            .unwrap(),
            Some(json!([1, 2, "x", "y", "a", "b", 3]))
        );
        // ...and not by anything else.
        for (v, ty) in [(json!(5), "int"), (json!(true), "bool")] {
            assert_eq!(
                merge(Some(json!([1, 2])), &[v]).unwrap_err().to_string(),
                type_error(&format!("'{ty}' object is not iterable"))
            );
        }
        // `None` and `[]` are skipped, before the shape is looked at.
        assert_eq!(
            merge(Some(json!({"a": 1})), &[json!([])]).unwrap(),
            Some(json!({"a": 1}))
        );
        assert_eq!(merge(None, &[json!([])]).unwrap(), None);
        // Unset takes the first set value (`{}`, `0`, `""` are set), which
        // then merges the next if it is a list or a dict.
        assert_eq!(merge(None, &[json!(0), json!(1)]).unwrap(), Some(json!(0)));
        assert_eq!(
            merge(None, &[json!(""), json!({"a": 1})]).unwrap(),
            Some(json!(""))
        );
        assert_eq!(
            merge(None, &[json!({}), json!({"a": 1})]).unwrap(),
            Some(json!({"a": 1}))
        );
        // A scalar never changes.
        assert_eq!(
            merge(Some(json!("s")), &[json!([1, 2])]).unwrap(),
            Some(json!("s"))
        );
        // The first ancestor to raise wins, and within one, `overrides` (before
        // `target_definition` in `__dict__`).
        let mut all = vec![
            ClassDerivation {
                name: "A0".into(),
                overrides: Some(json!(1)),
                target_definition: Some(json!("s")),
                ..Default::default()
            },
            ClassDerivation {
                name: "C".into(),
                is_a: Some("A0".into()),
                overrides: Some(json!([0])),
                target_definition: Some(json!({"a": 1})),
                ..Default::default()
            },
        ];
        assert_eq!(
            with_inherited_fields(&all[1], &all)
                .unwrap_err()
                .to_string(),
            type_error("'int' object is not iterable")
        );
        all[1].overrides = None;
        assert_eq!(
            with_inherited_fields(&all[1], &all)
                .unwrap_err()
                .to_string(),
            type_error("'str' object is not a mapping")
        );
    }

    #[test]
    fn joins_and_unset_scalars_are_inherited() {
        let all = spec(json!({
            "Base": {
                "populated_from": "tbl",
                "description": "from base",
                "joins": {"sites": {"source_key": "site", "lookup_key": "code"}},
            },
            "Child": {"is_a": "Base", "description": "own"},
        }));
        let child = with_inherited_fields(&all[1], &all).unwrap();
        assert_eq!(child.populated_from.as_deref(), Some("tbl"));
        assert_eq!(child.description.as_deref(), Some("own"));
        assert_eq!(
            child.joins.unwrap()["sites"],
            AliasedClass {
                alias: "sites".into(),
                source_key: Some("site".into()),
                lookup_key: Some("code".into()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn empty_is_a_means_no_parent() {
        let all = spec(json!({"C": {"is_a": "", "slot_derivations": {"x": {"value": 1}}}}));
        assert!(
            class_derivation_ancestors(&all[0], &all)
                .unwrap()
                .is_empty()
        );
        assert_eq!(with_inherited_fields(&all[0], &all).unwrap(), all[0]);
        let all = spec(json!({"C": {"mixins": [""]}}));
        assert!(with_inherited_fields(&all[0], &all).is_err());
    }

    #[test]
    fn no_ancestors_is_a_plain_copy() {
        let all = spec(json!({"Solo": {"slot_derivations": {"x": {"value": 1}}}}));
        assert_eq!(with_inherited_fields(&all[0], &all).unwrap(), all[0]);
    }

    fn ancestor_names(cd: &ClassDerivation, all: &[ClassDerivation]) -> Result<Vec<String>> {
        Ok(class_derivation_ancestors(cd, all)?.into_keys().collect())
    }

    /// Upstream walks from the `cd` it was given, but every parent it meets is
    /// looked up by name, first match. A walk that comes back to `cd`'s own name
    /// therefore continues from the *first* derivation of that name, not from
    /// `cd`; it is no cycle unless that first derivation loops too.
    #[test]
    fn duplicate_root_name_continues_from_the_first_match() {
        let all = spec(json!([
            {"name": "X", "is_a": "Q"},
            {"name": "X", "is_a": "P"},
            {"name": "P", "is_a": "X"},
            {"name": "Q"},
        ]));
        // Upstream: P, then X (the first one, `all[0]`), then its parent Q.
        assert_eq!(ancestor_names(&all[1], &all).unwrap(), ["P", "X", "Q"]);
        let ancestors = class_derivation_ancestors(&all[1], &all).unwrap();
        assert!(std::ptr::eq(ancestors["X"], &all[0]));
        // From the first X the walk never comes back to X.
        assert_eq!(ancestor_names(&all[0], &all).unwrap(), ["Q"]);

        // The first X has a missing parent: upstream raises `KeyError` for it.
        let all = spec(json!([
            {"name": "X", "is_a": "Nope"},
            {"name": "X", "mixins": ["P"]},
            {"name": "P", "is_a": "X"},
        ]));
        assert_eq!(
            class_derivation_ancestors(&all[1], &all)
                .unwrap_err()
                .py_line(),
            "KeyError: \"No class derivation named 'Nope'\""
        );

        // The first X loops through P: upstream recurses until `RecursionError`.
        let all = spec(json!([
            {"name": "X", "is_a": "P"},
            {"name": "X", "is_a": "P"},
            {"name": "P", "is_a": "X"},
        ]));
        assert!(matches!(
            class_derivation_ancestors(&all[1], &all),
            Err(Error::CyclicInheritance(_))
        ));
    }

    /// `cd` need not be an entry of `all` (upstream passes a derivation from
    /// `derived_specification` and looks parents up in `specification`): its
    /// name is never looked up, only its parents are.
    #[test]
    fn root_outside_all_is_only_a_source_of_parents() {
        let all = spec(json!([
            {"name": "X", "is_a": "Q"},
            {"name": "P", "is_a": "X"},
            {"name": "Q"},
        ]));
        let mut cd = all[0].clone();
        cd.is_a = Some("P".into());
        assert_eq!(ancestor_names(&cd, &all).unwrap(), ["P", "X", "Q"]);
        cd.name = "Elsewhere".into();
        assert_eq!(ancestor_names(&cd, &all).unwrap(), ["P", "X", "Q"]);
    }

    /// Upstream recurses once per `is_a` link and raises `RecursionError` about
    /// 1000 deep; Rust resolves any acyclic chain, and the walk does not use
    /// the call stack, so a chain far deeper than a 2 MiB test thread could
    /// recurse through still resolves.
    #[test]
    fn deep_is_a_chain_resolves_without_recursion() {
        const DEPTH: usize = 100_000;
        let all: Vec<ClassDerivation> = (0..DEPTH)
            .map(|i| ClassDerivation {
                name: format!("C{i}"),
                is_a: (i + 1 < DEPTH).then(|| format!("C{}", i + 1)),
                ..Default::default()
            })
            .collect();
        let ancestors = class_derivation_ancestors(&all[0], &all).unwrap();
        assert_eq!(ancestors.len(), DEPTH - 1);
        assert_eq!(ancestors.keys().last().map(String::as_str), Some("C99999"));
    }

    #[test]
    fn unknown_parent_and_cycles_are_errors() {
        let all = spec(json!({"C": {"is_a": "Nope"}}));
        assert_eq!(
            with_inherited_fields(&all[0], &all).unwrap_err().py_line(),
            "KeyError: \"No class derivation named 'Nope'\""
        );
        let all = spec(json!({"A": {"is_a": "B"}, "B": {"is_a": "A"}}));
        assert!(matches!(
            with_inherited_fields(&all[0], &all),
            Err(Error::CyclicInheritance(_))
        ));
    }
}
