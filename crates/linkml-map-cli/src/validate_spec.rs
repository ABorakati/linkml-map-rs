//! `linkml-tr-rs validate-spec`: a port of upstream `cli.py::validate_spec_cmd` and
//! `linkml_map.validator.validate_spec_file` / `validate_spec`.
//!
//! The command validates spec files individually (`_validate_spec_individual`: a header
//! and the findings on **stderr**, `<path>: ok` on **stdout**), or merged into one spec
//! (`--merge`, `_validate_spec_merged`), or lists the class-derivation names of the
//! merged spec (`--list-entities`). Exit status is 1 when any file has an error, or any
//! warning under `--strict`.
//!
//! Layers: the structural check (upstream validates the normalised dict against the
//! JSON Schema generated from `transformer_model.yaml`; here the typed datamodel's
//! deserialisation plays that part, so a structural message carries serde's text, not
//! jsonschema's), then the deprecated-field scan, then the semantic checks against the
//! source / target schemas (explicit, or auto-detected from the spec).

use std::io::Write;
use std::path::Path;

use linkml_map_core::datamodel::{
    SchemaReference, TransformationSpecification, normalise_spec_json,
};
use linkml_map_core::schema::SchemaProvider;
use linkml_map_core::validate::{
    Severity, ValidationMessage, check_deprecated_fields, validate_spec_semantics,
};
use linkml_map_pipeline::dump_specification_yaml;
use linkml_map_pipeline::spec_merge::{
    SpecMergeError, class_derivation_names, load_and_merge_specs, py_path_str, py_type_name,
    resolve_spec_paths,
};
use linkml_map_schemaview::{ImportError, SchemaViewProvider};
use serde_json::{Map, Value as Json};

/// The `validate-spec` options (upstream's click options).
#[derive(Debug, Clone, Default)]
pub struct ValidateSpecOptions {
    /// Spec files and/or directories (`SPEC_FILES...`).
    pub spec_files: Vec<String>,
    /// `--source-schema`: overrides auto-detection from the spec.
    pub source_schema: Option<String>,
    /// `--target-schema`: overrides auto-detection from the spec.
    pub target_schema: Option<String>,
    /// `--strict`: warnings are errors; unresolved expression references too.
    pub strict: bool,
    /// `--no-warnings`: do not print warnings.
    pub no_warnings: bool,
    /// `--merge`: merge all spec files into one before validating.
    pub merge: bool,
    /// `--entity`: with `--merge`, validate only this class derivation.
    pub entity: Option<String>,
    /// `--emit-spec`: with `--merge`, write the resolved spec here (`-` for stdout).
    pub emit_spec: Option<String>,
    /// `--list-entities`: print the merged spec's class-derivation names and exit.
    pub list_entities: bool,
}

/// Run `validate-spec`, writing to `out` (stdout) and `err` (stderr); returns the exit code.
pub fn run_validate_spec(
    opts: &ValidateSpecOptions,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let paths: Vec<&str> = opts.spec_files.iter().map(String::as_str).collect();
    if opts.list_entities {
        return match merge_or_exit(&paths, err) {
            Ok(merged) => {
                let mut names: Vec<String> = class_derivation_names(&merged);
                names.sort();
                names.dedup();
                for name in names {
                    let _ = writeln!(out, "{name}");
                }
                0
            }
            Err(code) => code,
        };
    }
    if opts.merge {
        validate_spec_merged(opts, &paths, out, err)
    } else {
        if opts.entity.is_some() || opts.emit_spec.is_some() {
            let _ = writeln!(err, "--entity and --emit-spec require --merge");
            return 1;
        }
        validate_spec_individual(opts, &paths, out, err)
    }
}

// ── individual files ─────────────────────────────────────────────────────────

/// `_validate_spec_individual`.
fn validate_spec_individual(
    opts: &ValidateSpecOptions,
    paths: &[&str],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let resolved = match resolve_spec_paths(paths) {
        Ok(r) => r,
        Err(e) => {
            // Uncaught upstream: the traceback's last line.
            let _ = writeln!(err, "Error: FileNotFoundError: {e}");
            return 1;
        }
    };
    if resolved.is_empty() {
        let _ = writeln!(err, "No YAML files found in the provided paths");
        return 1;
    }

    let (mut has_errors, mut has_warnings) = (false, false);
    for path in &resolved {
        let shown = py_path_str(path);
        let messages = match validate_spec_file(
            path,
            opts.source_schema.as_deref(),
            opts.target_schema.as_deref(),
            opts.strict,
        ) {
            Ok(m) => m,
            Err(e) => {
                // Upstream lets the exception (unreadable file, YAML error) escape.
                let _ = writeln!(err, "Error: {}", escaped_error(&e));
                return 1;
            }
        };
        let errors: Vec<_> = messages
            .iter()
            .filter(|m| m.severity == Severity::Error)
            .collect();
        let warnings: Vec<_> = messages
            .iter()
            .filter(|m| m.severity == Severity::Warning)
            .collect();

        if !errors.is_empty() {
            has_errors = true;
            let _ = writeln!(err, "{shown}:");
            for msg in &errors {
                let _ = writeln!(err, "  {msg}");
            }
        }
        if !warnings.is_empty() {
            has_warnings = true;
        }
        if !warnings.is_empty() && !opts.no_warnings {
            if errors.is_empty() {
                let _ = writeln!(err, "{shown}:");
            }
            for msg in &warnings {
                let _ = writeln!(err, "  {msg}");
            }
        }
        if errors.is_empty() && warnings.is_empty() {
            let _ = writeln!(out, "{shown}: ok");
        } else if errors.is_empty() {
            let _ = writeln!(out, "{shown}: ok (with warnings)");
        }
    }
    i32::from(has_errors || (opts.strict && has_warnings))
}

/// `validator.validate_spec_file`: read a spec file and validate it.
///
/// # Errors
/// The file cannot be read or is not valid YAML (upstream lets those exceptions escape).
pub fn validate_spec_file(
    path: &Path,
    source_schema: Option<&str>,
    target_schema: Option<&str>,
    strict: bool,
) -> anyhow::Result<Vec<ValidationMessage>> {
    use anyhow::Context as _;
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading spec {}", path.display()))?;
    let data = load_yaml(&text).with_context(|| format!("parsing spec {}", path.display()))?;
    if !data.is_object() {
        return Ok(vec![ValidationMessage::new(
            Severity::Error,
            "$",
            format!(
                "Expected a YAML mapping at top level, got {}",
                py_type_name(&data)
            ),
        )]);
    }
    validate_spec_value(&data, source_schema, target_schema, strict, path.parent())
}

/// `validator.validate_spec`: the structural check, then (only when it finds nothing)
/// the deprecated-field scan and the semantic checks.
///
/// `base_path` is the directory relative schema paths in the spec resolve against.
///
/// # Errors
/// A schema's import cannot be loaded (see [`semantic_messages`]).
pub fn validate_spec_value(
    data: &Json,
    source_schema: Option<&str>,
    target_schema: Option<&str>,
    strict: bool,
    base_path: Option<&Path>,
) -> anyhow::Result<Vec<ValidationMessage>> {
    // The scan reads the raw shape (it handles compact keys itself); the typed
    // datamodel needs the normalised one.
    let scan_messages = check_deprecated_fields(data);
    let mut normalised = data.clone();
    normalise_spec_json(&mut normalised);
    let spec: TransformationSpecification = match serde_json::from_value(normalised) {
        Ok(spec) => spec,
        Err(e) => {
            return Ok(vec![ValidationMessage::new(
                Severity::Error,
                "$",
                e.to_string(),
            )]);
        }
    };

    let mut messages = scan_messages;
    messages.extend(semantic_messages(
        &spec,
        source_schema,
        target_schema,
        strict,
        base_path,
    )?);
    Ok(messages)
}

/// `validator.validate_spec_semantics`'s schema resolution around the typed check.
///
/// # Errors
/// PARITY: `_resolve_schemaview` (validator.py L448-487) turns a schema that cannot be
/// *loaded* into a message, but `SchemaView(path)` reads only the root file; its imports are
/// loaded the first time the closure is read, by `set(source_sv.all_classes())` (L546), which
/// nothing catches. An [`ImportError`] therefore ends the command, like an unreadable spec,
/// and so does the `ValueError` of a class whose `is_a` or mixin names a missing class (see
/// [`validate_spec_semantics`]).
fn semantic_messages(
    spec: &TransformationSpecification,
    source_schema: Option<&str>,
    target_schema: Option<&str>,
    strict: bool,
    base_path: Option<&Path>,
) -> anyhow::Result<Vec<ValidationMessage>> {
    let mut messages = Vec::new();
    // PARITY: `_load_schemaview_with_timeout` is a bare `SchemaView(path)`: `validate-spec`
    // does not apply `source_schema_patches` (only the transformer does, in
    // `Transformer._apply_source_schema_patches`).
    let source = resolve_schemaview(
        spec.source_schema.as_ref(),
        source_schema,
        base_path,
        "source_schema",
        SchemaViewProvider::load_from_path,
        &mut messages,
    )?;
    let target = resolve_schemaview(
        spec.target_schema.as_ref(),
        target_schema,
        base_path,
        "target_schema",
        SchemaViewProvider::load_from_path,
        &mut messages,
    )?;
    messages.extend(validate_spec_semantics(
        spec,
        source.as_ref().map(|p| p as &dyn SchemaProvider),
        target.as_ref().map(|p| p as &dyn SchemaProvider),
        strict,
    )?);
    Ok(messages)
}

/// `validator._resolve_schema_path`: an explicit path wins; else the spec's
/// `source_file` (or `name`) as a path relative to the spec's directory, as given, or a
/// URL. Identifier-style names are not auto-resolved.
fn resolve_schema_path(
    spec_value: Option<&SchemaReference>,
    explicit: Option<&str>,
    base_path: Option<&Path>,
) -> Option<(String, bool)> {
    if let Some(explicit) = explicit {
        return Some((explicit.to_owned(), true));
    }
    let locator = spec_value?.path().filter(|l| !l.is_empty())?;
    if let Some(base) = base_path {
        let candidate = base.join(locator);
        if candidate.exists() {
            return Some((candidate.to_string_lossy().into_owned(), false));
        }
    }
    if Path::new(locator).exists() || locator.contains("://") {
        return Some((locator.to_owned(), false));
    }
    None
}

/// `validator._resolve_schemaview`: load the schema, recording a failure as an error
/// (explicit path) or a warning (auto-detected).
///
/// # Errors
/// The text of an exception upstream lets escape: the last line of its traceback for an
/// [`ImportError`] (`FileNotFoundError: ...`, `urllib.error.HTTPError: ...`), the error chain
/// otherwise.
fn escaped_error(e: &anyhow::Error) -> String {
    match e.root_cause().downcast_ref::<ImportError>() {
        Some(import) => import.py_line(),
        None => format!("{e:#}"),
    }
}

/// An [`ImportError`], which upstream raises later, outside the `try` (see
/// [`semantic_messages`]).
fn resolve_schemaview(
    spec_value: Option<&SchemaReference>,
    explicit: Option<&str>,
    base_path: Option<&Path>,
    label: &str,
    load: impl FnOnce(&Path) -> anyhow::Result<SchemaViewProvider>,
    messages: &mut Vec<ValidationMessage>,
) -> anyhow::Result<Option<SchemaViewProvider>> {
    let Some((path, explicit_provided)) = resolve_schema_path(spec_value, explicit, base_path)
    else {
        return Ok(None);
    };
    match load(Path::new(&path)) {
        Ok(sv) => Ok(Some(sv)),
        Err(exc) if exc.downcast_ref::<ImportError>().is_some() => Err(exc),
        Err(exc) => {
            messages.push(ValidationMessage::new(
                if explicit_provided {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                label,
                format!("Could not load {} '{path}': {exc}", label.replace('_', " ")),
            ));
            Ok(None)
        }
    }
}

// ── merged spec ──────────────────────────────────────────────────────────────

/// `_validate_spec_merged`.
fn validate_spec_merged(
    opts: &ValidateSpecOptions,
    paths: &[&str],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut merged = match merge_or_exit(paths, err) {
        Ok(m) => m,
        Err(code) => return code,
    };

    // Filter before validating, so only what `map-data --entity` would run is checked.
    if let Some(entity) = &opts.entity
        && let Some(cd) = merged.get_mut("class_derivations")
    {
        match cd {
            Json::Array(items) => items.retain(|item| {
                item.as_object().is_some_and(|o| {
                    o.get("name").and_then(Json::as_str) == Some(entity.as_str())
                        || (o.len() == 1 && o.contains_key(entity))
                })
            }),
            Json::Object(map) => map.retain(|k, _| k == entity),
            _ => {}
        }
    }

    let messages = match validate_spec_value(
        &Json::Object(merged.clone()),
        opts.source_schema.as_deref(),
        opts.target_schema.as_deref(),
        opts.strict,
        None,
    ) {
        Ok(m) => m,
        Err(e) => {
            // Upstream lets the exception (an import that cannot be loaded) escape.
            let _ = writeln!(err, "Error: {}", escaped_error(&e));
            return 1;
        }
    };
    let errors: Vec<_> = messages
        .iter()
        .filter(|m| m.severity == Severity::Error)
        .collect();
    let warnings: Vec<_> = messages
        .iter()
        .filter(|m| m.severity == Severity::Warning)
        .collect();

    if !errors.is_empty() {
        let _ = writeln!(err, "Merged spec validation errors:");
        for msg in &errors {
            let _ = writeln!(err, "  {msg}");
        }
    }
    if !warnings.is_empty() && !opts.no_warnings {
        let _ = writeln!(err, "Merged spec validation warnings:");
        for msg in &warnings {
            let _ = writeln!(err, "  {msg}");
        }
    }
    if !errors.is_empty() {
        return 1;
    }
    if warnings.is_empty() {
        let _ = writeln!(out, "Merged spec: ok");
    } else {
        let _ = writeln!(out, "Merged spec: ok (with warnings)");
    }
    if opts.strict && !warnings.is_empty() {
        return 1;
    }

    if let Some(emit_spec) = &opts.emit_spec {
        let mut normalised = Json::Object(merged);
        normalise_spec_json(&mut normalised);
        let spec: TransformationSpecification = match serde_json::from_value(normalised) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(err, "Error: {e}");
                return 1;
            }
        };
        let text = dump_specification_yaml(&spec);
        if emit_spec == "-" {
            let _ = writeln!(out, "{text}");
        } else if let Err(e) = std::fs::write(emit_spec, text) {
            let _ = writeln!(err, "Error: writing {emit_spec}: {e}");
            return 1;
        } else {
            let _ = writeln!(out, "Wrote resolved spec to {emit_spec}");
        }
    }
    0
}

/// `_merge_or_exit`: merge, reporting the expected failures cleanly (exit code 1).
///
/// PARITY: it catches only `SpecMergeError` (cli.py L813-827); anything else is a traceback,
/// whose last line is printed here (status 1 either way).
fn merge_or_exit(paths: &[&str], err: &mut dyn Write) -> Result<Map<String, Json>, i32> {
    load_and_merge_specs(paths).map_err(|e| {
        if let Some(merge) = e.downcast_ref::<SpecMergeError>() {
            let _ = writeln!(err, "{merge}");
        } else {
            let _ = writeln!(
                err,
                "Error: {}",
                linkml_map_pipeline::upstream_error_message(&e)
            );
        }
        1
    })
}

// ── helpers ──────────────────────────────────────────────────────────────────

/// `yaml.safe_load` of a single document, as JSON-shaped data.
fn load_yaml(text: &str) -> anyhow::Result<Json> {
    Ok(
        match linkml_map_io::yaml_load::safe_load_all(text)?.as_slice() {
            [] => Json::Null,
            [doc] => Json::from(doc),
            _ => anyhow::bail!("expected a single document in the stream"),
        },
    )
}
