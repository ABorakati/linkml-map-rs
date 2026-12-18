//! Upstream's `_reshape_collection` keys a list in place.
//!
//! PARITY: object_transformer.py::_reshape_collection L1219-1223:
//!
//! ```python
//! v = {v1[slot_derivation.dictionary_key]: v1 for v1 in v}
//! for v1 in v.values():
//!     del v1[slot_derivation.dictionary_key]
//! ```
//!
//! The `del` mutates the items themselves. Where nothing between the read of the row and the
//! reshape builds new objects, those items are the source row's own dicts, so the key is gone
//! from the row for every later slot of the row (a second keyed slot over the same field raises
//! `KeyError`, a plain copy or an expression sees the items without it) and from every value of
//! an earlier slot that is the same dicts (a plain copy of the field, or another keyed slot's
//! values). A Rust value is never shared, so the slot loop keeps the row and the earlier values
//! in step itself: [`SourceItems`] records which parts of the values derived so far are items of
//! the row, and each keying is replayed on the row and on those parts.
//!
//! The items reach the reshape unchanged (upstream hands the same objects on) only when every
//! step keeps them: the value is the row's own field (an undotted `populated_from`, or the
//! implicit copy of the slot's name), with no `value_mappings`, `expression_mappings` or
//! `offset`; the source slot's range is a type or an enum without an enum derivation
//! (`map_object` returns the object it was given); and no datatype or target enum applies
//! (`_coerce_datatype` and `_resolve_enum_value` rebuild every dict they meet). `[v]` of a
//! single dict (`_singlevalued_to_multivalued`) and `vs[0]` of a one-item list keep the object
//! too.
//!
//! A nested `class_derivations` block without a join maps the same row, so its keyings are
//! replayed on the enclosing block's row and values too (`RowBindings`' sink).
//!
//! Not modelled, as they need values that are shared objects: an item reached through a dotted
//! path, a join or `sources`; the merged row of a nested block over a join (upstream's merge
//! shares the parent's values); a dict nested in a class-ranged object that another derivation
//! maps again; a YAML alias that puts one dict in two places; and the index's copy of the input,
//! which an object of the index holding the same dicts would show.

use indexmap::IndexMap;

use super::ObjectTransformer;
use crate::datamodel::{ClassDerivation, SlotDerivation};
use crate::schema::RangeKind;
use crate::value::Value;

/// An item of the source row: the dict at `field` (`index: None`) or item `index` of the list
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceItem {
    field: String,
    index: Option<usize>,
}

/// `del item[key]` on an item of the row.
#[derive(Debug, Clone)]
pub(super) struct RowEdit {
    item: SourceItem,
    key: String,
}

/// Where in a slot's value an item of the row sits.
#[derive(Debug, Clone)]
enum At {
    /// The value itself.
    Whole,
    /// Item `i` of a list.
    Index(usize),
    /// The value of a key of a dict.
    Key(Value),
}

/// The parts of the values derived so far for one row that are items of the row, and the row as
/// the keyings so far left it.
#[derive(Debug, Default)]
pub(super) struct SourceItems {
    aliases: Vec<(String, At, SourceItem)>,
    edited: Option<IndexMap<String, Value>>,
    /// Whether expressions read the row through a typed index's proxies, which copy what they
    /// hand out; otherwise an expression's value may be the row's own objects.
    proxied: bool,
}

impl SourceItems {
    /// A tracker for a block whose slots key a list (`dictionary_key`) or derive nested objects
    /// from the same row (`class_derivations`, which may); `None` otherwise, which leaves the
    /// slot loop as it was.
    pub(super) fn for_block(class_deriv: &ClassDerivation, proxied: bool) -> Option<Self> {
        class_deriv
            .slot_derivations
            .as_ref()?
            .values()
            .any(|sd| {
                sd.dictionary_key.as_deref().is_some_and(|k| !k.is_empty())
                    || sd.class_derivations.as_ref().is_some_and(|c| !c.is_empty())
            })
            .then(|| Self {
                proxied,
                ..Self::default()
            })
    }

    /// The row as the keyings so far left it, if one changed it.
    pub(super) fn row(&self) -> Option<&IndexMap<String, Value>> {
        self.edited.as_ref()
    }
}

/// `del item[key]`, on a dict.
fn del_key(item: &mut Value, key: &str) {
    match item {
        Value::Map(m) => {
            m.shift_remove(key);
        }
        Value::Dict(d) => {
            let _ = d.remove(&Value::Str(key.to_owned()));
        }
        _ => {}
    }
}

fn is_dict(v: &Value) -> bool {
    matches!(v, Value::Map(_) | Value::Dict(_))
}

/// The part of `v` at `at`.
fn part_mut<'v>(v: &'v mut Value, at: &At) -> Option<&'v mut Value> {
    match (at, v) {
        (At::Whole, v) => Some(v),
        (At::Index(i), Value::List(items)) => items.get_mut(*i),
        (At::Key(Value::Str(k)), Value::Map(m)) => m.get_mut(k),
        (At::Key(k), Value::Dict(d)) => d.get_mut(k).ok().flatten(),
        _ => None,
    }
}

/// The parts of an expression's value that are items of the row.
///
/// PARITY: without an index `Bindings` binds a name to the row's own object (`vars` of
/// `dynamic_object`, which keeps a type-ranged value as it is), so `{items}`, `{items}[0]` or
/// `target = src.items` hand the row's dicts on, and a later keying reaches the slot's value.
/// The port has no identity to follow, so a dict of the value equal to an item of the row is
/// taken to be it (the first such item, for repeated content).
fn expression_items(row: &IndexMap<String, Value>, v: &Value) -> Vec<(At, SourceItem)> {
    let find = |x: &Value| {
        row.iter().find_map(|(field, raw)| match raw {
            Value::List(xs) => xs.iter().position(|y| y == x).map(|i| SourceItem {
                field: field.clone(),
                index: Some(i),
            }),
            y if y == x => Some(SourceItem {
                field: field.clone(),
                index: None,
            }),
            _ => None,
        })
    };
    match v {
        Value::List(out) => {
            // The whole list of a field: item for item.
            if let Some((field, Value::List(xs))) = row.iter().find(|(_, raw)| *raw == v) {
                return (0..xs.len())
                    .filter(|&i| is_dict(&xs[i]))
                    .map(|i| {
                        let item = SourceItem {
                            field: field.clone(),
                            index: Some(i),
                        };
                        (At::Index(i), item)
                    })
                    .collect();
            }
            out.iter()
                .enumerate()
                .filter(|(_, x)| is_dict(x))
                .filter_map(|(j, x)| find(x).map(|item| (At::Index(j), item)))
                .collect()
        }
        x if is_dict(x) => find(x).map(|item| (At::Whole, item)).into_iter().collect(),
        _ => Vec::new(),
    }
}

impl ObjectTransformer<'_> {
    /// The row field whose objects `sd` hands on unchanged (see the module docs), if any, and
    /// whether its source slot is multivalued (`None` for a hidden slot, which is not coerced).
    fn passthrough_field<'d>(
        &self,
        sd: &'d SlotDerivation,
        class_deriv: &ClassDerivation,
        source_type: &str,
    ) -> Option<(&'d str, Option<bool>)> {
        let direct = sd.value.is_none()
            && sd.unit_conversion.is_none()
            && sd.pivot_operation.is_none()
            && sd.aggregation_operation.is_none()
            && sd.expr.as_deref().is_none_or(str::is_empty)
            && sd.value_mappings.as_ref().is_none_or(|m| m.is_empty())
            && sd.expression_mappings.as_ref().is_none_or(|m| m.is_empty())
            && sd.offset.is_none();
        if !direct {
            return None;
        }
        let field = match sd.populated_from.as_deref().filter(|p| !p.is_empty()) {
            Some(p) if p.contains('.') || p == "_source_class" => return None,
            Some(p) => p,
            None if sd.sources.as_deref().is_some_and(|s| !s.is_empty())
                || sd.class_derivations.as_ref().is_some_and(|c| !c.is_empty()) =>
            {
                return None;
            }
            None => sd.name.as_str(),
        };
        if sd.hide.unwrap_or(false) {
            // No range coercion: the value is the row's.
            return Some((field, None));
        }
        let ssd = self.require_source_slot(field, source_type).ok()??;
        let keeps = match &ssd.range {
            RangeKind::Type(_) => true,
            RangeKind::Enum(e) => self.enum_derivations_from(e).next().is_none(),
            _ => false,
        };
        let ts = self.target_slot(&class_deriv.name, &sd.name);
        (keeps
            // A datatype lookup that raises fails the row at coercion, before any item.
            && self
                .coercion_datatype(sd, class_deriv, ts)
                .is_ok_and(|d| d.is_none())
            && !self.has_target_enum_index(sd, class_deriv, ts))
        .then_some((field, Some(ssd.multivalued)))
    }

    /// Note the value `v` of slot `sd`, derived from the row (`source_map` as the keyings so far
    /// left it): replay the keyings a nested block made of the same row (`nested`), record which
    /// parts of `v` are items of the row, and replay a keying `sd` made of them on the row and on
    /// the earlier values (`tgt_attrs`) holding the same items. Returns the keyings replayed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn note_source_items(
        &self,
        items: &mut SourceItems,
        sd: &SlotDerivation,
        class_deriv: &ClassDerivation,
        source_type: &str,
        source_map: &IndexMap<String, Value>,
        v: &Value,
        tgt_attrs: &mut IndexMap<String, Value>,
        mut nested: Vec<RowEdit>,
    ) -> Vec<RowEdit> {
        items.apply(&nested, source_map, tgt_attrs);
        let (found, keyed) = self.items_of(items, sd, class_deriv, source_type, source_map, v);
        items.apply(&keyed, source_map, tgt_attrs);
        items.aliases.extend(
            found
                .into_iter()
                .map(|(at, src)| (sd.name.clone(), at, src)),
        );
        nested.extend(keyed);
        nested
    }

    /// The parts of `v` that are items of the row, and the keyings `sd` made of them.
    fn items_of(
        &self,
        items: &SourceItems,
        sd: &SlotDerivation,
        class_deriv: &ClassDerivation,
        source_type: &str,
        source_map: &IndexMap<String, Value>,
        v: &Value,
    ) -> (Vec<(At, SourceItem)>, Vec<RowEdit>) {
        let none = (Vec::new(), Vec::new());
        let row = items.edited.as_ref().unwrap_or(source_map);
        if !items.proxied && sd.expr.as_deref().is_some_and(|e| !e.is_empty()) {
            return (expression_items(row, v), Vec::new());
        }
        let Some((field, multivalued)) = self.passthrough_field(sd, class_deriv, source_type)
        else {
            return none;
        };
        let Some(raw) = row.get(field) else {
            return none;
        };
        let item = |index| SourceItem {
            field: field.to_owned(),
            index,
        };
        // The list `_reshape_collection` saw, as items of the row.
        let listed: Vec<(SourceItem, &Value)> = match raw {
            Value::List(xs) => xs
                .iter()
                .enumerate()
                .map(|(i, x)| (item(Some(i)), x))
                .collect(),
            // `_map_value_by_range` rebuilds the dict of a multivalued slot
            // (`{k1: map_object(v1, ...) for k1, v1 in v.items()}`).
            x if is_dict(x) && multivalued != Some(true) => vec![(item(None), x)],
            _ => return none,
        };
        let mut found = Vec::new();
        let mut keyed = Vec::new();
        match (v, raw) {
            (Value::List(out), Value::List(xs)) if out == xs => {
                found.extend(
                    (0..xs.len())
                        .filter(|&i| is_dict(&xs[i]))
                        .map(|i| (At::Index(i), item(Some(i)))),
                );
            }
            (Value::List(out), x) if is_dict(x) && out.len() == 1 && &out[0] == x => {
                found.push((At::Index(0), item(None)));
            }
            (out, Value::List(xs)) if is_dict(out) && xs.len() == 1 && out == &xs[0] => {
                found.push((At::Whole, item(Some(0))));
            }
            (out, x) if is_dict(out) && out == x => found.push((At::Whole, item(None))),
            (out, _) if is_dict(out) && !sd.hide.unwrap_or(false) => {
                let Some(key) = sd.dictionary_key.as_deref().filter(|k| !k.is_empty()) else {
                    return none;
                };
                // `{v1[key]: v1 for v1 in v}`: the last item of each key is the value; only
                // those lose the key.
                let mut last: IndexMap<crate::value::PyKey, (Value, SourceItem)> = IndexMap::new();
                for (src, x) in &listed {
                    let k = match x {
                        Value::Map(m) => m.get(key),
                        Value::Dict(d) => d.get(&Value::Str(key.to_owned())).ok().flatten(),
                        _ => None,
                    };
                    let Some(k) = k else { return none };
                    let Ok(pk) = k.py_key() else { return none };
                    match last.get_mut(&pk) {
                        // The first key object stays the dict's key.
                        Some(entry) => entry.1 = src.clone(),
                        None => {
                            last.insert(pk, (k.clone(), src.clone()));
                        }
                    }
                }
                for (k, src) in last.into_values() {
                    found.push((At::Key(k), src.clone()));
                    keyed.push(RowEdit {
                        item: src,
                        key: key.to_owned(),
                    });
                }
            }
            _ => {}
        }
        (found, keyed)
    }
}

impl SourceItems {
    /// `del item[key]` for every keying in `edits`: on the row and on every part of an earlier
    /// value that is the item.
    fn apply(
        &mut self,
        edits: &[RowEdit],
        source_map: &IndexMap<String, Value>,
        tgt_attrs: &mut IndexMap<String, Value>,
    ) {
        if edits.is_empty() {
            return;
        }
        let edited = self.edited.get_or_insert_with(|| source_map.clone());
        for RowEdit { item, key } in edits {
            let target = match (edited.get_mut(&item.field), item.index) {
                (Some(Value::List(xs)), Some(i)) => xs.get_mut(i),
                (Some(x), None) => Some(x),
                _ => None,
            };
            if let Some(x) = target {
                del_key(x, key);
            }
            for (slot, at, _) in self.aliases.iter().filter(|(_, _, s)| s == item) {
                if let Some(x) = tgt_attrs.get_mut(slot).and_then(|v| part_mut(v, at)) {
                    del_key(x, key);
                }
            }
        }
    }
}
