//! Public library surface of `linkml-map-cli`.
//!
//! Exposes [`run_map_data_config`] and [`run_validate_config`] so integration
//! tests can exercise the CLI logic without spawning a subprocess.

use std::path::Path;

pub mod compile;
pub mod invert;
pub mod structural;
pub mod validate_spec;

use anyhow::Result;
use linkml_map_core::schema::SchemaProvider;
use linkml_map_core::validate::validate_spec_semantics;
use linkml_map_io::{Format, WriteOptions};
use linkml_map_pipeline::{PipelineConfig, PipelineStats, load_transform_spec};
use linkml_map_schemaview::SchemaViewProvider;

/// Re-exported from `linkml-map-core` so callers/tests of [`run_validate_config`]
/// can inspect message severity/content without depending on core directly.
pub use linkml_map_core::validate::{Severity, ValidationMessage};

// ── Format parsing (pub for tests) ───────────────────────────────────────────

/// Parse a user-supplied format string into `Option<Format>`.
/// `"auto"` returns `None` (auto-detect from path).
pub fn parse_format_str(s: &str) -> Result<Option<Format>> {
    match s.to_ascii_lowercase().as_str() {
        "auto" => Ok(None),
        "csv" => Ok(Some(Format::Csv)),
        "tsv" | "tab" => Ok(Some(Format::Tsv)),
        "json" => Ok(Some(Format::Json)),
        "jsonl" | "ndjson" => Ok(Some(Format::Jsonl)),
        "yaml" | "yml" => Ok(Some(Format::Yaml)),
        "parquet" => Ok(Some(Format::Parquet)),
        "duckdb" => Ok(Some(Format::DuckDb)),
        other => anyhow::bail!(
            "unknown format {:?}; expected one of: auto, csv, tsv, json, jsonl, yaml, parquet, duckdb",
            other
        ),
    }
}

// ── map-data: programmatic entry point ───────────────────────────────────────

/// Configuration for a `map-data` invocation (mirroring the CLI flags).
pub struct MapDataConfig {
    /// The transformation spec files and directories (`-T`, repeatable), merged into one
    /// spec as upstream's `_load_specs` does.
    pub specs: Vec<String>,
    /// Path to the source LinkML schema YAML (-s).
    pub source_schema: String,
    /// Path to the target LinkML schema YAML. `None` → same as `source_schema`.
    pub target_schema: Option<String>,
    /// Output file path (-o).  Pass `"-"` to write to stdout (requires explicit
    /// output_format).
    pub output: String,
    /// Upstream's `--source-type`: the table a single tabular file holds (default:
    /// its stem), or the source type of every block for a directory; see
    /// [`linkml_map_pipeline::PipelineConfig::source_class`]. `None` → resolved from the spec.
    pub source_class: Option<String>,
    /// Input format override string ("auto" | "csv" | "tsv" | "json" | "jsonl" | "yaml").
    pub input_format: String,
    /// Output format override string (same options).
    pub output_format: String,
    /// Rayon worker threads. 0 → global pool default (≈ num_cpus).
    pub workers: usize,
    /// `true` → rows written in arrival order (max throughput, output order undefined).
    pub unordered: bool,
    /// Strict mode (`--strict`): fail a row on an unbound `expr:` name or an
    /// enum value matching no (or more than one) permissible value of the
    /// target enum, instead of warning and carrying on.
    pub strict: bool,
    /// Unrestricted evaluation (`--unrestricted-eval`): `expr:` statement blocks
    /// run with the source object as `src`, and an expression the restricted
    /// evaluator rejects yields null. Off by default, as upstream: the safe,
    /// restricted evaluator has no `src` and evaluates one expression. Only
    /// enable it for trusted specs. See
    /// [`linkml_map_pipeline::PipelineConfig::unrestricted_eval`].
    pub unrestricted_eval: bool,
    /// The port's own extensions (`--rust-extensions`), none of which upstream has.
    /// Off by default: specs, input and output are read and written as upstream does.
    /// See [`linkml_map_pipeline::PipelineConfig::rust_extensions`].
    pub rust_extensions: bool,
    /// Upstream `--entity`: run only the class derivations with this name; see
    /// [`linkml_map_pipeline::filter_spec_to_entity`]. `None` runs them all.
    pub entity: Option<String>,
    /// Input data path — a single data file (default), or a *directory* of tables
    /// (each file is a named table matched by filename stem; every class
    /// derivation streams its own table and joined tables feed a lookup index). See
    /// [`linkml_map_pipeline::PipelineConfig::source_path`].
    pub input: String,
    /// Output-writer options: `--table-name`, `--chunk-size`, `-O/--additional-output`.
    pub write_options: WriteOptions,
    /// Upstream `--emit-spec`: write the resolved spec here; see
    /// [`linkml_map_pipeline::PipelineConfig::emit_spec`].
    pub emit_spec: Option<String>,
}

impl MapDataConfig {
    /// Convenience constructor with sensible defaults for format + workers.
    pub fn new(
        spec: impl Into<String>,
        source_schema: impl Into<String>,
        input: impl Into<String>,
        output: impl Into<String>,
    ) -> Self {
        Self {
            specs: vec![spec.into()],
            source_schema: source_schema.into(),
            target_schema: None,
            output: output.into(),
            source_class: None,
            input_format: "auto".into(),
            output_format: "auto".into(),
            workers: 4,
            unordered: false,
            strict: false,
            unrestricted_eval: false,
            rust_extensions: false,
            entity: None,
            input: input.into(),
            write_options: WriteOptions::default(),
            emit_spec: None,
        }
    }
}

/// Run `map-data` programmatically and return pipeline statistics.
///
/// Progress messages are written to stderr (same as the CLI).
pub async fn run_map_data_config(cfg: MapDataConfig) -> Result<PipelineStats> {
    run_map_data_config_with_options(cfg, false).await
}

/// Run `map-data` with its row-error policy.
///
/// `continue_on_error` mirrors the CLI flag of the same name.  It keeps
/// processing after a row-level transformation error, reports the error at
/// once, and returns a non-zero result after otherwise clean completion.
pub async fn run_map_data_config_with_options(
    cfg: MapDataConfig,
    continue_on_error: bool,
) -> Result<PipelineStats> {
    let source_format = parse_format_str(&cfg.input_format)?;
    let out_format = parse_format_str(&cfg.output_format)?;

    let pipeline_cfg = PipelineConfig {
        source_path: cfg.input.clone(),
        source_format,
        schema_path: cfg.source_schema.clone(),
        target_schema_path: cfg.target_schema.clone(),
        spec_paths: cfg.specs.clone(),
        emit_spec: cfg.emit_spec.clone(),
        out_path: cfg.output.clone(),
        out_format,
        source_class: cfg.source_class.clone(),
        workers: cfg.workers,
        ordered: !cfg.unordered,
        channel_depth: 256,
        write_options: cfg.write_options.clone(),
        strict: cfg.strict,
        unrestricted_eval: cfg.unrestricted_eval,
        rust_extensions: cfg.rust_extensions,
        entity: cfg.entity.clone(),
    };

    eprintln!(
        "linkml-tr-rs map-data: {} -> {} (spec: {})",
        cfg.input,
        cfg.output,
        cfg.specs.join(", ")
    );

    let stats =
        linkml_map_pipeline::run_pipeline_with_options(pipeline_cfg, continue_on_error).await?;

    eprintln!(
        "rows_in={} rows_out={} elapsed={:.3}s throughput={:.0} rows/s",
        stats.rows_in,
        stats.rows_out,
        stats.elapsed.as_secs_f64(),
        stats.rows_per_sec,
    );

    Ok(stats)
}

// ── validate: programmatic entry point ────────────────────────────────────────

/// Configuration for a `validate` invocation (mirroring the CLI flags).
///
/// Validation is a read-only pre-flight check: it cross-references the spec
/// against whichever schemas are supplied and never runs a transform. At least
/// one of `source_schema` / `target_schema` should be set — with neither,
/// [`validate_spec_semantics`] has nothing to check and returns no messages.
pub struct ValidateConfig {
    /// Path to the transformation spec YAML (-T).
    pub spec: String,
    /// Path to the source LinkML schema YAML (-s). `None` → skip source checks.
    pub source_schema: Option<String>,
    /// Path to the target LinkML schema YAML. `None` → skip target checks.
    pub target_schema: Option<String>,
    /// When `true`, unresolved expression references are errors, not warnings.
    pub strict: bool,
}

/// Run `validate` programmatically and return every [`ValidationMessage`].
///
/// The source schema is loaded with the spec's `source_schema_patches` applied
/// (matching the transform path); the target schema is loaded unpatched (as it
/// is everywhere else in the codebase). The returned messages are in the same
/// order [`validate_spec_semantics`] produces them.
pub fn run_validate_config(cfg: ValidateConfig) -> Result<Vec<ValidationMessage>> {
    let spec = load_transform_spec(Path::new(&cfg.spec))?;

    let source = cfg
        .source_schema
        .as_deref()
        .map(|p| {
            SchemaViewProvider::load_from_path_with_patch(
                Path::new(p),
                spec.source_schema_patches.as_ref(),
            )
        })
        .transpose()?;

    let target = cfg
        .target_schema
        .as_deref()
        .map(|p| SchemaViewProvider::load_from_path(Path::new(p)))
        .transpose()?;

    let messages = validate_spec_semantics(
        &spec,
        source.as_ref().map(|p| p as &dyn SchemaProvider),
        target.as_ref().map(|p| p as &dyn SchemaProvider),
        cfg.strict,
    )?;

    Ok(messages)
}
