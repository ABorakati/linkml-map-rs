//! The spec fields only this port reads, accepted only with `--rust-extensions`.
//!
//! Upstream's `ConfiguredBaseModel` is pydantic `extra="forbid"`
//! (`datamodel/transformer_model.py` L36-42), and its `UnitConversionConfiguration`
//! (L605-619) has no `molecular_weight` or `valence`. So by default a spec that sets
//! either fails to load, with the same `unknown field` error as any other unknown
//! field, in the same position of the walk. With the extensions on, the loader first
//! renames the two keys of every `unit_conversion` ([`mark_rust_extension_fields`]) to
//! names no YAML key is written as; only the renamed keys are read.

use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::{Map, Value};

use super::UnitConversionConfiguration;

/// What [`mark_rust_extension_fields`] renames `molecular_weight` to.
const MOLECULAR_WEIGHT: &str = "\u{0}rust-extension:molecular_weight";
/// What [`mark_rust_extension_fields`] renames `valence` to.
const VALENCE: &str = "\u{0}rust-extension:valence";

/// Accept the port's own spec fields (`--rust-extensions`): in every slot derivation's
/// `unit_conversion` of a normalised spec (see [`super::normalise_spec_json`]), rename
/// `molecular_weight` and `valence` so that [`UnitConversionConfiguration`] reads them.
/// Without this call they are unknown fields, as upstream.
pub fn mark_rust_extension_fields(root: &mut Value) {
    if let Value::Object(spec) = root {
        mark_sections(spec);
    }
}

/// The `class_derivations` and `slot_derivations` of a spec or a derivation.
fn mark_sections(node: &mut Map<String, Value>) {
    for (key, section) in node.iter_mut() {
        if key == "class_derivations" || key == "slot_derivations" {
            mark_section(section);
        }
    }
}

/// A `class_derivations` or `slot_derivations` section, as a mapping or a list.
fn mark_section(section: &mut Value) {
    let items: Box<dyn Iterator<Item = &mut Value>> = match section {
        Value::Object(by_name) => Box::new(by_name.values_mut()),
        Value::Array(items) => Box::new(items.iter_mut()),
        _ => return,
    };
    for item in items {
        let Value::Object(derivation) = item else {
            continue;
        };
        if let Some(Value::Object(uc)) = derivation.get_mut("unit_conversion") {
            rename(uc, "molecular_weight", MOLECULAR_WEIGHT);
            rename(uc, "valence", VALENCE);
        }
        mark_sections(derivation);
    }
}

/// Rename `from` to `to`, keeping the key's position.
fn rename(map: &mut Map<String, Value>, from: &str, to: &str) {
    if map.contains_key(from) {
        *map = std::mem::take(map)
            .into_iter()
            .map(|(k, v)| {
                if k == from {
                    (to.to_owned(), v)
                } else {
                    (k, v)
                }
            })
            .collect();
    }
}

/// Upstream's fields, in upstream's order.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, expecting = "struct UnitConversionConfiguration")]
struct UpstreamFields {
    target_unit: Option<String>,
    target_unit_scheme: Option<String>,
    source_unit: Option<String>,
    source_unit_scheme: Option<String>,
    source_unit_slot: Option<String>,
    source_magnitude_slot: Option<String>,
    target_unit_slot: Option<String>,
    target_magnitude_slot: Option<String>,
    none_if_non_numeric: Option<bool>,
}

impl<'de> Deserialize<'de> for UnitConversionConfiguration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        let mut extension = |name: &str| -> Result<Option<f64>, D::Error> {
            match value.as_object_mut().and_then(|map| map.shift_remove(name)) {
                Some(v) => Option::<f64>::deserialize(v).map_err(D::Error::custom),
                None => Ok(None),
            }
        };
        let molecular_weight = extension(MOLECULAR_WEIGHT)?;
        let valence = extension(VALENCE)?;
        let fields = UpstreamFields::deserialize(value).map_err(D::Error::custom)?;
        Ok(Self {
            target_unit: fields.target_unit,
            target_unit_scheme: fields.target_unit_scheme,
            source_unit: fields.source_unit,
            source_unit_scheme: fields.source_unit_scheme,
            source_unit_slot: fields.source_unit_slot,
            source_magnitude_slot: fields.source_magnitude_slot,
            target_unit_slot: fields.target_unit_slot,
            target_magnitude_slot: fields.target_magnitude_slot,
            none_if_non_numeric: fields.none_if_non_numeric,
            molecular_weight,
            valence,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datamodel::{TransformationSpecification, normalise_spec_json};

    fn load(yaml: &str, extensions: bool) -> Result<TransformationSpecification, String> {
        let mut v: Value = serde_yaml_ng::from_str(yaml).unwrap();
        normalise_spec_json(&mut v);
        if extensions {
            mark_rust_extension_fields(&mut v);
        }
        serde_json::from_value(v).map_err(|e| e.to_string())
    }

    const UPSTREAM_LIST: &str = "expected one of `target_unit`, `target_unit_scheme`, \
        `source_unit`, `source_unit_scheme`, `source_unit_slot`, `source_magnitude_slot`, \
        `target_unit_slot`, `target_magnitude_slot`, `none_if_non_numeric`";

    fn with_uc(uc: &str) -> String {
        format!(
            "class_derivations:\n  A:\n    slot_derivations:\n      s:\n        unit_conversion: {uc}\n"
        )
    }

    /// Upstream's model has neither field and forbids extras: by default each is an unknown
    /// field, reported exactly as an unknown field upstream also lacks (`bogus`).
    #[test]
    fn extension_fields_are_unknown_by_default() {
        for field in ["molecular_weight", "valence", "bogus"] {
            let err =
                load(&with_uc(&format!("{{source_unit: mg, {field}: 2}}")), false).unwrap_err();
            assert_eq!(err, format!("unknown field `{field}`, {UPSTREAM_LIST}"));
        }
    }

    /// The first unknown field of the walk is the one reported, wherever it is.
    #[test]
    fn the_first_unknown_field_is_reported() {
        let yaml = "class_derivations:\n  A:\n    slot_derivations:\n      \
                    s: {unit_conversion: {valence: 1}}\n      t: {bogus: 1}\n";
        assert!(
            load(yaml, false)
                .unwrap_err()
                .starts_with("unknown field `valence`")
        );
        let yaml = "class_derivations:\n  A:\n    slot_derivations:\n      \
                    t: {bogus: 1}\n      s: {unit_conversion: {valence: 1}}\n";
        assert!(
            load(yaml, false)
                .unwrap_err()
                .starts_with("unknown field `bogus`")
        );
    }

    /// With the extensions on, both load, at every depth, in mapping or list form.
    #[test]
    fn extension_fields_load_when_marked() {
        let yaml = "class_derivations:\n  - name: A\n    slot_derivations:\n      \
                    s: {unit_conversion: {molecular_weight: 180.16, valence: 2}}\n      \
                    n:\n        class_derivations:\n          B:\n            slot_derivations:\n              \
                    t: {unit_conversion: {valence: 3}}\n\
                    slot_derivations:\n  u: {unit_conversion: {molecular_weight: 1}}\n";
        let spec = load(yaml, true).unwrap();
        let a = &spec.class_derivations.as_ref().unwrap()[0];
        let sds = a.slot_derivations.as_ref().unwrap();
        let uc = sds["s"].unit_conversion.as_ref().unwrap();
        assert_eq!((uc.molecular_weight, uc.valence), (Some(180.16), Some(2.0)));
        let b = &sds["n"].class_derivations.as_ref().unwrap()[0];
        let t = b.slot_derivations.as_ref().unwrap()["t"]
            .unit_conversion
            .as_ref()
            .unwrap();
        assert_eq!(t.valence, Some(3.0));
        let u = spec.slot_derivations.as_ref().unwrap()["u"]
            .unit_conversion
            .as_ref()
            .unwrap();
        assert_eq!(u.molecular_weight, Some(1.0));
        // A field upstream lacks is still unknown, and so is a wrongly typed extension field.
        assert!(
            load(&with_uc("{bogus: 1}"), true)
                .unwrap_err()
                .starts_with("unknown field `bogus`")
        );
        assert!(
            load(&with_uc("{valence: x}"), true)
                .unwrap_err()
                .contains("invalid type")
        );
    }

    /// Errors other than unknown fields read as they did with the derived implementation.
    #[test]
    fn other_errors_keep_their_text() {
        assert_eq!(
            load(&with_uc("5"), false).unwrap_err(),
            "invalid type: integer `5`, expected struct UnitConversionConfiguration"
        );
        assert_eq!(
            load(&with_uc("{source_unit: [1]}"), false).unwrap_err(),
            "invalid type: sequence, expected a string"
        );
    }
}
