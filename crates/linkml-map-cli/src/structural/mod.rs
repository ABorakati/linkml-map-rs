//! `validate-spec`'s structural check: a port of upstream `validator._validate_structural`
//! applied to `validator._normalize_and_collect_messages(data)` (validator.py L149-185).
//!
//! Upstream normalises the loaded spec with `spec_normalizer.normalize_spec` (swallowing
//! any exception), coerces `version` / `publication_date` to `str`, then validates the
//! result with `jsonschema.Draft202012Validator` against the JSON Schema generated from
//! `transformer_model.yaml`, reporting each error as `<json_path>: [error] <message>`,
//! sorted by `json_path`.
//!
//! * [`pyobj`]: the loaded objects, with Python's identity and `dict` semantics.
//! * [`normalize`]: `normalize_spec` and the coercion, phase by phase.
//! * [`refval`]: linkml-runtime's `ReferenceValidator.normalize` over the derived model.
//! * [`uri`]: `URIorCURIE.is_valid`, which the validator's reports apply to unknown keys.
//! * [`jsonschema`]: the validator, its messages and `json_path`.
//!
//! The JSON Schema (`transformer_model.schema.json`) and the derived model's facts
//! (`transformer_model.derived.json`) are generated from linkml-map v0.6.0's
//! `transformer_model.yaml` (Apache-2.0) by `tools/gen_structural_model.py`.

pub mod jsonschema;
pub mod normalize;
pub mod pyobj;
pub mod refval;
pub mod uri;

use std::sync::OnceLock;

use linkml_map_core::validate::{Severity, ValidationMessage};
use serde_json::Value as Json;

use pyobj::{Obj, PyErr};

/// The vendored `validator._build_json_schema()`.
pub fn transformer_json_schema() -> &'static Json {
    static SCHEMA: OnceLock<Json> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        serde_json::from_str(include_str!("transformer_model.schema.json"))
            .expect("vendored transformer_model.schema.json")
    })
}

/// `_validate_structural(_normalize_and_collect_messages(data)[0])` of a loaded spec dict.
///
/// # Errors
/// The exceptions upstream lets escape: `str()` of an integer of more than 4300 digits in
/// `version` / `publication_date` or in an error message, and the `TypeError` of
/// `json_path` for an error under a key that is neither a `str` nor an `int` (`None`, a
/// `float`, a date).
pub fn structural_messages(data: &Obj) -> Result<Vec<ValidationMessage>, PyErr> {
    structural_check(data).map(|check| check.errors)
}

/// What `validate_spec` takes from `_normalize_and_collect_messages` and
/// `_validate_structural` (validator.py L1495-1496).
pub struct StructuralCheck {
    /// The structural errors, sorted by `json_path`.
    pub errors: Vec<ValidationMessage>,
    /// The normalised dict they were found in, which upstream goes on to check
    /// semantically when there are none.
    pub normalized: Obj,
    /// The SCAN phase's messages (none when `normalize_spec` raised).
    pub scan: Vec<ValidationMessage>,
}

/// [`structural_messages`], with the normalised dict and the scan's messages.
///
/// # Errors
/// As [`structural_messages`].
pub fn structural_check(data: &Obj) -> Result<StructuralCheck, PyErr> {
    let Obj::Dict(d) = data else {
        return Err(PyErr::new("AttributeError", "spec is not a dict"));
    };
    let (normalized, scan) = normalize::normalized_for_validation(d)?;
    let normalized = Obj::Dict(normalized);
    let errors = jsonschema::Validator::new(transformer_json_schema()).iter_errors(&normalized)?;
    // `sorted(..., key=lambda e: e.json_path)`: every key is computed before the
    // (stable) sort.
    let mut keyed = errors
        .into_iter()
        .map(|e| Ok((jsonschema::json_path(&e.path)?, e.message)))
        .collect::<Result<Vec<_>, PyErr>>()?;
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let errors = keyed
        .into_iter()
        .map(|(path, message)| ValidationMessage::new(Severity::Error, path, message))
        .collect();
    Ok(StructuralCheck {
        errors,
        normalized,
        scan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key of every subschema is a keyword the validator applies or an annotation.
    #[test]
    fn schema_uses_only_ported_keywords() {
        fn walk(schema: &Json) {
            let Some(map) = schema.as_object() else {
                return;
            };
            for (k, v) in map {
                assert!(
                    jsonschema::APPLIED.contains(&k.as_str())
                        || jsonschema::IGNORED.contains(&k.as_str()),
                    "unported keyword {k}"
                );
                match k.as_str() {
                    "$defs" | "properties" => v.as_object().unwrap().values().for_each(walk),
                    "anyOf" => v.as_array().unwrap().iter().for_each(walk),
                    "items" | "additionalProperties" => walk(v),
                    "$ref" => assert!(v.as_str().unwrap().starts_with("#/$defs/")),
                    _ => {}
                }
            }
        }
        walk(transformer_json_schema());
    }
}
