//! High-throughput async + concurrent row-transformation pipeline for linkml-map.
//!
//! # Overview
//!
//! ```text
//!  AsyncReader (linkml-map-io)
//!      │  tokio bounded channel (backpressure)
//!      ▼
//!  rayon threadpool  ──→  ObjectTransformer (Arc<CompiledPlan>)
//!      │  tokio bounded channel
//!      ▼
//!  AsyncWriter (linkml-map-io)
//! ```
//!
//! The [`CompiledPlan`] is built once before any rows are processed.  It holds
//! the parsed [`TransformationSpecification`], both [`SchemaViewProvider`]s,
//! and the resolved source-class name.  All three are `Send + Sync` and shared
//! via `Arc` across worker threads — no per-row re-parsing.
//!
//! **Expr AST caching**: every slot/enum `expr:` string in the spec is lexed +
//! parsed exactly once at [`CompiledPlan::load`] into a [`CompiledExprs`] and
//! shared via `Arc<CompiledPlan>`.  Each per-row [`ObjectTransformer`] is built
//! `with_compiled_exprs`, so workers evaluate the cached AST instead of
//! re-parsing the expr string on every row.  This removes the per-row parse
//! cost that previously dominated CPU and capped thread scaling.

mod data_loader;
mod driver;
mod duckdb_csv;
mod join_order;
mod join_rows;
pub mod spec_merge;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use futures::StreamExt;
use linkml_map_core::{
    datamodel::{SchemaReference, TransformationSpecification},
    engine::{
        CompiledExprs, ContentIds, LookupIndex, ObjectIndex, ObjectTransformer,
        ResolvedDerivations, SourceSlots, TargetCoercions,
    },
    normalize::constant_blocks::{Block, classify_blocks},
    schema::{RangeKind, SchemaProvider, checked_type_ancestors},
    validate::{Severity, ValidationMessage, check_deprecated_fields, validate_spec_semantics},
    value::Value,
};
use linkml_map_io::{
    Format, NumericColumnHints, WriteOptions, validate_additional_outputs, write_all_with,
    write_all_writer_with,
};
use linkml_map_schemaview::SchemaViewProvider;
use tokio::sync::mpsc;

pub use data_loader::DataLoader;
use driver::{ConstantBlocks, DriveInput, DriveStats, RowSegment, Sink, Step};

// ── Public types ──────────────────────────────────────────────────────────────

/// Configuration for a single pipeline run.
#[derive(Debug, Clone)]
pub struct PipelineConfig {
    /// Path to the source data.
    ///
    /// **Single-file mode (default):** a path to one data file — the historical
    /// behavior; every row is a source object of the resolved source class.
    ///
    /// **Tabular file (`.tsv`/`.csv`):** the file holds one table, named by
    /// [`PipelineConfig::source_class`] or, failing that, its file stem. Every
    /// class derivation (block) reading that table streams the file's rows; a
    /// block reading another table is skipped. The run fails if no block reads it.
    ///
    /// **Directory mode (multi-table):** a path to a *directory* switches on the
    /// [`DataLoader`] convention mirrored from upstream Python. Each file is a
    /// named table matched by its **filename stem** to a block's table
    /// (`populated_from`, else the block's name). Every block streams its own
    /// table, in spec order; a block whose table has no file is skipped. Every
    /// table referenced by a synthesized/explicit `joins:` block is loaded into an
    /// in-memory [`LookupIndex`] for that block, so `{Table.col}` join references
    /// resolve at runtime instead of collapsing to null; a join whose table has no
    /// file is skipped, as upstream `transform_spec` does (a reference then fails for a
    /// row with a key value, as DuckDB does there), and a YAML join table is an error
    /// (`LookupIndex does not yet support 'yaml' files`).
    ///
    /// **Any other file** (YAML, JSON, JSONL): one source object class
    /// (`source_class`, else the first row block's table), as upstream's
    /// single-object `map_data` route.
    pub source_path: String,
    /// Format of the source file; if `None`, auto-detected from extension.
    pub source_format: Option<Format>,
    /// Path to the source LinkML schema YAML.
    pub schema_path: String,
    /// Path to the target LinkML schema YAML. `None` mirrors upstream's
    /// `target_schema=None`: no target-schema-driven behaviour (target-range
    /// coercion, enum resolution, induced target slots) is applied.
    pub target_schema_path: Option<String>,
    /// The transformation specification files and directories (upstream's repeatable `-T`),
    /// loaded and merged into one spec as upstream's `_load_specs` does (see
    /// [`load_transform_specs_with`]).
    pub spec_paths: Vec<String>,
    /// Upstream `--emit-spec`: write the resolved spec (merged, `--entity` applied, not yet
    /// derived) here as YAML once the identifier check has passed (see
    /// [`dump_specification_yaml`]). `None` writes nothing.
    pub emit_spec: Option<String>,
    /// Output file path.
    pub out_path: String,
    /// Format for the output file; if `None`, auto-detected from extension.
    pub out_format: Option<Format>,
    /// Upstream's `--source-type`. A tabular file: the table the file holds
    /// (default: its stem). A directory: the `source_type` handed to every block
    /// (default: each block's own table). Any other file: the source class.
    /// `None` → resolved from tree-root / first derivation for the latter.
    pub source_class: Option<String>,
    /// Number of rayon worker threads.  `0` → rayon global pool default (≈ num CPUs).
    pub workers: usize,
    /// Preserve input row order in the output.  `true` = ordered (slightly higher memory),
    /// `false` = unordered (first-finished-first-written, maximum throughput).
    pub ordered: bool,
    /// Depth of the tokio bounded channels (reader→workers and workers→writer).
    pub channel_depth: usize,
    /// Output-writer options: `--table-name`, `--chunk-size` and `-O` additional
    /// outputs. `single_object` is decided by the pipeline from the input kind and
    /// is overwritten here.
    pub write_options: WriteOptions,
    /// Strict mode (upstream `--strict`): an `expr:` that references an unbound
    /// name, or a value for an enum-ranged target slot that matches no
    /// permissible value (or more than one), fails the row instead of yielding
    /// null / passing through with a warning. Default `false`.
    pub strict: bool,
    /// Allow the unrestricted expression evaluator (upstream
    /// `--unrestricted-eval`): `expr:` statement blocks run with the source
    /// object as `src`, and an expression the restricted evaluator rejects
    /// yields null instead of failing the row. Default `false`: the safe,
    /// restricted evaluator, which has no `src` and evaluates one expression.
    /// Only enable it for trusted specs.
    pub unrestricted_eval: bool,
    /// The port's own extensions (`--rust-extensions`), none of which upstream v0.6.0
    /// has: `aggregation_operation`, the `_source_class` virtual slot and binding, the
    /// `molecular_weight` / `valence` unit bridges (see
    /// [`ObjectTransformer::with_rust_extensions`]), `.jsonl` / `.ndjson` input streamed
    /// one record per line, and `.jsonl` tables in a directory. Default `false`: input,
    /// spec and output are read and written as upstream does.
    pub rust_extensions: bool,
    /// Upstream `--entity`: keep only the class derivations with this name (see
    /// [`filter_spec_to_entity`]). `None` or empty runs every derivation.
    pub entity: Option<String>,
}

impl PipelineConfig {
    /// Sensible defaults: 4 workers, ordered output, channel depth 256.
    pub fn new(
        source_path: impl Into<String>,
        schema_path: impl Into<String>,
        target_schema_path: Option<impl Into<String>>,
        spec_path: impl Into<String>,
        out_path: impl Into<String>,
    ) -> Self {
        Self {
            source_path: source_path.into(),
            source_format: None,
            schema_path: schema_path.into(),
            target_schema_path: target_schema_path.map(Into::into),
            spec_paths: vec![spec_path.into()],
            emit_spec: None,
            out_path: out_path.into(),
            out_format: None,
            source_class: None,
            workers: 4,
            ordered: true,
            channel_depth: 256,
            write_options: WriteOptions::default(),
            strict: false,
            unrestricted_eval: false,
            rust_extensions: false,
            entity: None,
        }
    }
}

/// Statistics from a completed pipeline run.
#[derive(Debug, Clone)]
pub struct PipelineStats {
    pub rows_in: usize,
    pub rows_out: usize,
    pub elapsed: Duration,
    /// rows / second throughput
    pub rows_per_sec: f64,
}

// ── Compiled plan ─────────────────────────────────────────────────────────────

/// Immutable, `Send + Sync` plan built once before processing.
///
/// Holds the parsed spec and both providers.  Shared via `Arc` across worker
/// threads — zero per-row schema/spec parsing overhead.
///
/// **Expr AST cache**: `compiled_exprs` holds every slot/enum `expr:` parsed
/// once at [`CompiledPlan::load`].  The per-row transformer is built
/// `with_compiled_exprs(&self.compiled_exprs)`, so no expr string is re-parsed
/// per row — the dominant per-row cost on expr-heavy specs.
pub struct CompiledPlan {
    spec: TransformationSpecification,
    /// Source schema provider — either a real `SchemaViewProvider` or a
    /// tolerant `InMemorySchema` fallback for schemas with unresolvable CURIE maps.
    source_provider: Box<dyn SchemaProvider>,
    /// Target schema provider (same tolerance).
    target_provider: Option<Box<dyn SchemaProvider>>,
    /// Pre-parsed `expr:` ASTs, shared (by borrow) into every per-row engine.
    compiled_exprs: CompiledExprs,
    /// Target-schema lookups (slot datatypes, enum indices and the enum
    /// warn-once state), resolved once and shared (by borrow) into every
    /// per-row engine. `None` without a target schema.
    target_coercions: Option<TargetCoercions>,
    /// Class derivations resolved (and `is_a` / `mixins` merged) once per source
    /// type, shared (by borrow) into every per-row engine.
    resolved_derivations: ResolvedDerivations,
    /// The slots each source class declares, resolved once and shared (by borrow)
    /// into every per-row engine: an `expr:` reads a declared slot the row lacks
    /// as null.
    source_slots: SourceSlots,
    /// Strict mode, applied to every per-row engine. See [`PipelineConfig::strict`].
    strict: bool,
    /// Unrestricted evaluation, applied to every per-row engine. See
    /// [`PipelineConfig::unrestricted_eval`].
    unrestricted_eval: bool,
    /// The port's own extensions, applied to every per-row engine (and to the spec
    /// load). See [`PipelineConfig::rust_extensions`].
    rust_extensions: bool,
    /// The names the lax evaluator has warned about as unbound, shared by every per-row
    /// engine: upstream's one `ObjectTransformer` warns once per name and run.
    warned_unbound: Arc<linkml_map_core::expr::WarnedUnbound>,
    /// Resolved source class name (empty string = let engine decide per row).
    source_class: Option<String>,
    /// Cross-table join lookup index, built once when the pipeline runs in
    /// directory mode (secondary tables loaded from sibling files). `None` in
    /// single-file mode — the historical behavior. Shared (`Arc`) into every
    /// per-row engine so lock-free join resolution runs across worker threads.
    lookup_index: Option<Arc<LookupIndex>>,
    /// Every class derivation as upstream `transform_spec` sees it: `is_a` /
    /// `mixins` ancestors merged, classified as a constants-only block or not.
    /// Built once at [`CompiledPlan::load`]; the engine itself never sees it.
    blocks: Vec<Block>,
    /// The explicit source class (`--source-class`), if one was given. Upstream
    /// passes it as `source_type` to `transform_spec`, which uses it for
    /// constant blocks (`source_type or class_deriv.name`).
    source_class_hint: Option<String>,
    /// Content-id synthesiser for identifier slots the spec doesn't derive
    /// (upstream #342), built once from the target schema and borrowed by every
    /// per-row engine. `None` without a target schema.
    content_ids: Option<ContentIds>,
    /// Emit records whose identifier is neither derived nor minted instead of
    /// failing (`--continue-on-error`; see [`CompiledPlan::missing_identifiers`]).
    emit_without_identifiers: bool,
    /// Why upstream's `derived_specification` fails for this spec (`induce_missing_values` or
    /// join synthesis), when the plan was loaded to raise it where upstream first reads the
    /// derived spec (see [`CompiledPlan::check_derived_specification`]).
    derived_spec_error: Option<String>,
    /// Upstream's `tr.specification`: the spec as loaded and normalised, `--entity` applied,
    /// before `derived_specification` (`induce_missing_values`, join synthesis) runs on a copy.
    specification: TransformationSpecification,
}

/// Upstream's `Transformer.derived_specification` failed: `induce_missing_values` or join
/// synthesis rejected the spec.
///
/// PARITY: it is raised outside the per-row error handling (`_slot_error_context` wraps only slot
/// derivations), and it is a `ValueError` (or `SyntaxError`), not the `TransformationError` that
/// `--continue-on-error` catches (cli.py L401-407, engine.py `_map_rows`), so it ends the run.
#[derive(Debug)]
pub struct DerivedSpecFailure(String);

impl std::fmt::Display for DerivedSpecFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DerivedSpecFailure {}

/// A `--continue-on-error` run that reported this many errors (row errors and
/// identifier problems) on stderr as they happened, and so ends with a non-zero
/// status: upstream's `click.echo(f"\n{error_count} transformation error(s)")` and
/// `SystemExit(1)`. Its `Display` is that line, without the blank line before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransformationErrorCount(pub usize);

impl std::fmt::Display for TransformationErrorCount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} transformation error(s)", self.0)
    }
}

impl std::error::Error for TransformationErrorCount {}

/// A `--continue-on-error` run on single-object input whose one object failed with a
/// `TransformationError`: upstream's `_map_data_single` (cli.py L401-408) prints
/// `\n1 transformation error:` and `  - {err}` on stderr and exits with status 1. Its
/// `Display` is `str(err)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleObjectTransformationError(pub String);

impl std::fmt::Display for SingleObjectTransformationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SingleObjectTransformationError {}

/// The last line of the traceback upstream prints for `err`: `Type: str(exc)` of
/// the innermost error, without the Rust context prefixes (`compiling plan: ...`,
/// `writing output to -: ...`).
///
/// A [`linkml_map_core::error::Error`] or [`linkml_map_schemaview::ImportError`]
/// gives its `py_line`, a [`linkml_map_core::inference::MetamodelError`] from loading an
/// import its exception class (the one a failed fetch carries, else
/// `schema::imports::exception_class`); any other error its text, which carries the `Type: ` prefix
/// when it mirrors a Python exception.
// gate:internal — CLI error reporting, not part of the binding-consumed surface.
pub fn upstream_error_message(err: &anyhow::Error) -> String {
    let root = err.root_cause();
    if let Some(core) = root.downcast_ref::<linkml_map_core::error::Error>() {
        return core.py_line();
    }
    if let Some(import) = root.downcast_ref::<linkml_map_schemaview::ImportError>() {
        return import.py_line();
    }
    if let Some(merge) = root.downcast_ref::<spec_merge::SpecMergeError>() {
        // PARITY: the traceback names a class outside `builtins` by its module.
        return format!("linkml_map.utils.spec_merge.SpecMergeError: {merge}");
    }
    if let Some(missing) = root.downcast_ref::<spec_merge::SpecPathNotFound>() {
        return format!("FileNotFoundError: {missing}");
    }
    // `derive-schema` and `invert` load the imports closure through the inference `SchemaView`.
    if let Some(metamodel) = root.downcast_ref::<linkml_map_core::inference::MetamodelError>()
        && let Some(class) = metamodel
            .1
            .or_else(|| linkml_map_core::schema::imports::exception_class(&metamodel.0))
            .or_else(|| metamodel_builtin_class(&metamodel.0))
    {
        return format!("{class}: {}", metamodel.0);
    }
    root.to_string()
}

/// The builtin exception whose `str` the metamodel's message reproduces: attribute access
/// on the wrong object (`'NoneType' object has no attribute 'is_a'`) is an `AttributeError`.
fn metamodel_builtin_class(message: &str) -> Option<&'static str> {
    let rest = message.strip_prefix('\'')?;
    let (_, rest) = rest.split_once("' object has no ")?;
    rest.contains("attribute '").then_some("AttributeError")
}

/// Whether any slot derivation of `cd` (nested class derivations included) has a
/// dotted `expr:` or `populated_from:`.
fn class_derivation_reads_dotted_path(cd: &linkml_map_core::datamodel::ClassDerivation) -> bool {
    cd.slot_derivations
        .iter()
        .flat_map(|sds| sds.values())
        .any(|sd| {
            let dotted = |text: &Option<String>| text.as_deref().is_some_and(|t| t.contains('.'));
            dotted(&sd.expr)
                || dotted(&sd.populated_from)
                || sd
                    .class_derivations
                    .iter()
                    .flatten()
                    .any(class_derivation_reads_dotted_path)
        })
}

/// Whether `cd` (or a nested derivation of it) evaluates an expression: an `expr:` or an
/// `expression_mappings` entry.
fn class_derivation_has_expression(cd: &linkml_map_core::datamodel::ClassDerivation) -> bool {
    cd.slot_derivations
        .iter()
        .flat_map(|sds| sds.values())
        .any(|sd| {
            sd.expr.is_some()
                || sd
                    .expression_mappings
                    .as_ref()
                    .is_some_and(|m| !m.is_empty())
                || sd
                    .class_derivations
                    .iter()
                    .flatten()
                    .any(class_derivation_has_expression)
        })
}

impl CompiledPlan {
    /// Number of `expr:` derivations in the spec (slots with an `expr:`).
    /// Benchmarks use this to confirm the fixture actually exercises the cache.
    pub fn expr_slot_count(&self) -> usize {
        self.spec
            .class_derivations
            .as_ref()
            .map(|cds| {
                cds.iter()
                    .filter_map(|cd| cd.slot_derivations.as_ref())
                    .flat_map(|sds| sds.values())
                    .filter(|sd| sd.expr.is_some())
                    .count()
            })
            .unwrap_or(0)
    }

    /// Precompute CSV/TSV numeric column hints from the source schema already
    /// loaded into this plan. The loader reuses these hints across every row and
    /// never reopens or reparses the schema file.
    ///
    /// Mirrors `data_loaders._numeric_slots_for`: a slot is numeric when its
    /// range is a type whose `typeof` ancestors include `integer`, `float`,
    /// `double` or `decimal`.
    ///
    /// Only a CSV or TSV file is read with them (`DataLoader` hands `schemaview` and
    /// `target_class` to those loaders alone), so no other `format` looks at the schema.
    ///
    /// # Errors
    /// The `ValueError` of [`checked_type_ancestors`] for a slot range whose `typeof`
    /// chain names a type the source schema lacks, and that of `class_induced_slots` for
    /// a class the source schema lacks (see below).
    fn numeric_column_hints_for_class(
        &self,
        class_name: Option<&str>,
        format: Format,
    ) -> Result<NumericColumnHints> {
        let Some(class_name) = class_name.filter(|_| matches!(format, Format::Csv | Format::Tsv))
        else {
            return Ok(NumericColumnHints::new());
        };
        // PARITY: `_numeric_slots_for` starts with `schemaview.class_induced_slots(target_class)`,
        // whose `class_ancestors` walk looks every class up with `get_class(strict=True)`: a
        // class the schema lacks (the table a file holds, named after a class that is not
        // there) raises `ValueError: No such class: "<name>"` when the file is opened, before
        // any row reaches a derivation (`loaders/data_loaders.py` L57, linkml_runtime
        // `schemaview.py` L869-871).
        linkml_map_core::validate::check_class_ancestors(self.source_provider.as_ref(), class_name)
            .map_err(anyhow::Error::new)?;
        // A class whose slots cannot be induced keeps the historical all-string behaviour.
        let Ok(slots) = self.source_provider.induced_slots(class_name) else {
            return Ok(NumericColumnHints::new());
        };
        let mut hints = NumericColumnHints::new();
        for slot in slots {
            // Enums and strings intentionally remain lexical, even where their
            // concrete values happen to look numeric.
            let RangeKind::Type(range) = &slot.range else {
                continue;
            };
            // PARITY: `_numeric_slots_for` reads `type_ancestors(slot.range)` for every
            // slot whose range is in `all_types()`, so a `typeof` chain naming a type the
            // schema lacks raises (`ValueError: No such type: ...`) when the file is opened.
            if self.source_provider.has_type(range)
                && checked_type_ancestors(self.source_provider.as_ref(), range)?
                    .iter()
                    .any(|ancestor| is_numeric_type_name(ancestor))
            {
                hints.insert(slot.name);
            }
        }
        Ok(hints)
    }

    /// Load spec + schemas from disk; resolve source class.
    pub fn load(
        spec_path: &Path,
        schema_path: &Path,
        target_schema_path: Option<&Path>,
        source_class_hint: Option<&str>,
    ) -> Result<Self> {
        Self::load_with(
            &[spec_path.to_string_lossy().into_owned()],
            schema_path,
            target_schema_path,
            source_class_hint,
            false,
            false,
            None,
        )
    }

    /// [`Self::load`] with the port's own extensions on (see
    /// [`PipelineConfig::rust_extensions`]): the spec may set their fields, and every
    /// per-row engine applies them.
    // gate:internal — pipeline entry, not part of the binding-consumed surface.
    pub fn load_with_rust_extensions(
        spec_path: &Path,
        schema_path: &Path,
        target_schema_path: Option<&Path>,
        source_class_hint: Option<&str>,
    ) -> Result<Self> {
        Self::load_with(
            &[spec_path.to_string_lossy().into_owned()],
            schema_path,
            target_schema_path,
            source_class_hint,
            false,
            true,
            None,
        )
    }

    /// [`Self::load`]; with `lazy` (the CLI's `map-data`), upstream's pre-flight check runs
    /// first ([`pre_flight_validate`]) and a failure of the derived specification is kept for
    /// [`Self::check_derived_specification`] instead of failing the load; with
    /// `rust_extensions`, the spec is loaded and run with the port's own extensions.
    /// `entity` is the CLI's `--entity` (see [`filter_spec_to_entity`]).
    fn load_with(
        spec_paths: &[String],
        schema_path: &Path,
        target_schema_path: Option<&Path>,
        source_class_hint: Option<&str>,
        lazy: bool,
        rust_extensions: bool,
        entity: Option<&str>,
    ) -> Result<Self> {
        // Load + normalise the transformation spec first so we can extract
        // source_schema_patches before loading the source schema.
        let spec_label = spec_paths.join(", ");
        let (mut spec, spec_messages) =
            match load_transform_specs_scanned(spec_paths, rust_extensions) {
                Ok(loaded) => loaded,
                Err(e) => {
                    // PARITY: cli.py builds `SchemaView(schema)` (L379, L494), which reads the
                    // schema file, before `_load_specs`; its imports are read later. So a schema
                    // file that cannot be loaded is the error, not the spec.
                    if let Err(schema_error) = load_schema(schema_path, None)
                        && !schema_error
                            .chain()
                            .any(|c| c.is::<linkml_map_schemaview::ImportError>())
                    {
                        return Err(schema_error).with_context(|| {
                            format!("loading source schema {}", schema_path.display())
                        });
                    }
                    return Err(e).with_context(|| format!("loading spec {spec_label}"));
                }
            };

        // Load source schema, applying any source_schema_patches from the spec
        // (e.g. FK range augmentation). `SchemaViewProvider` now resolves builtin
        // CURIE maps / `linkml:` import prefixes itself, so no fallback is needed.
        let source_provider: Box<dyn SchemaProvider> = Box::new(
            load_schema(schema_path, spec.source_schema_patches.as_ref())
                .with_context(|| format!("loading source schema {}", schema_path.display()))?,
        );

        // Load the target schema when one was given. Upstream leaves
        // `target_schemaview` as None otherwise; it does not fall back to the
        // source schema.
        let target_provider = target_schema_path
            .map(|path| -> Result<Box<dyn SchemaProvider>> {
                Ok(Box::new(load_schema(path, None).with_context(|| {
                    format!("loading target schema {}", path.display())
                })?))
            })
            .transpose()?;

        // PARITY: cli.py `_map_data_single` / `_map_data_streaming` (L384, L499) run
        // `_pre_flight_validate` once the source, spec and target schema are loaded, on the
        // whole spec, before anything else.
        let pre_flight_derived = lazy
            && pre_flight_validate(
                &spec,
                spec_messages,
                source_provider.as_ref(),
                target_provider.as_deref(),
            )?;

        // PARITY: cli.py `_map_data_single` / `_map_data_streaming` (L385, L500) run
        // `_filter_spec_to_entity` next, and it resets `_derived_specification`, so everything
        // after it (the derived spec, the identifier check, `map_object` and `transform_spec`)
        // sees only the kept derivations. The filter is applied here, before the derived spec
        // is built.
        filter_spec_to_entity(&mut spec, entity).map_err(anyhow::Error::msg)?;
        // Upstream's `tr.specification`: the loaded spec once `--entity` has filtered it.
        // `derived_specification` works on a deep copy, so this is what `--emit-spec` writes.
        let specification = spec.clone();

        // PARITY: `Transformer.derived_specification` (transformer.py L316-338) runs
        // `induce_missing_values`, whose range inference raises `ValueError` for a slot
        // derivation whose `populated_from` names no slot of its block's source class, then
        // synthesizes implicit cross-table joins: every `{Table.col}` reference becomes an
        // explicit join (synthesis walks `all_classes()`, so it cannot run at raw spec-parse
        // time), and an un-keyable / un-hostable reference or an expression that does not parse
        // fails loud rather than resolving to null at runtime. Synthesis runs ONCE, here, and the
        // per-row engines share the derived spec.
        // PARITY: the property is lazy and is not cached when it fails, and `_pre_flight_validate`
        // only reports its error. `map_data` first reads it when `transform_spec` starts (table
        // or directory input, engine.py L138) or when `map_object` looks a derivation up
        // (single-object input, object_transformer.py L398-430), so a lazy plan keeps the failure
        // for the pipeline to raise there.
        let derived_spec_error = {
            match linkml_map_core::normalize::check_induced_ranges(&spec, source_provider.as_ref())
                .map_err(anyhow::Error::from)
                .and_then(|()| {
                    let mut synthesize = || {
                        linkml_map_core::normalize::synthesize_implicit_joins(
                            &mut spec,
                            source_provider.as_ref(),
                        )
                    };
                    // PARITY: the pre-flight's derived spec is cached (`_derived_specification`)
                    // unless it failed or `--entity` reset it, so only then does upstream parse
                    // the expressions (and print their `SyntaxWarning`s) again.
                    if pre_flight_derived && entity.is_none_or(str::is_empty) {
                        linkml_map_core::expr::pywarn::muted(synthesize)
                    } else {
                        synthesize()
                    }
                    .with_context(|| format!("synthesizing implicit joins for spec {}", spec_label))
                }) {
                Ok(()) => None,
                Err(e) if lazy => Some(upstream_error_message(&e)),
                Err(e) => return Err(e),
            }
        };

        // Content-id synthesis needs the target schema, so it is built once here
        // and only when a target is present.
        let content_ids = target_provider
            .as_deref()
            .map(|target| ContentIds::for_spec(target, &spec));

        // Parse every expr: ONCE into a reusable AST cache. Malformed exprs
        // surface here at plan-build time rather than per row.
        // PARITY: upstream parses an expression only while it reads the derived spec (synthesis)
        // or maps a row, both after a failed derived spec has been raised, so a plan that keeps
        // that failure has no expression to compile.
        let compiled_exprs = match CompiledExprs::build(&spec) {
            Ok(compiled) => compiled,
            Err(_) if derived_spec_error.is_some() => CompiledExprs::default(),
            Err(e) => {
                return Err(anyhow::anyhow!("compiling expr ASTs: {e}"))
                    .with_context(|| format!("compiling exprs from spec {spec_label}"));
            }
        };

        // Resolve every target slot's coercion datatype ONCE (no target schema,
        // no target-driven coercion).
        let target_coercions = target_provider
            .as_deref()
            .map(|target| TargetCoercions::build(&spec, target));

        let source_classes: BTreeSet<String> =
            source_provider.all_class_names().into_iter().collect();

        // Resolve each source type's class derivation (with its `is_a` /
        // `mixins` ancestors merged) ONCE, so the per-row engines only look it up.
        let resolved_derivations = ResolvedDerivations::build(&spec, &source_classes);

        // Resolve the slots each source class declares ONCE, for the `expr:`
        // bindings (upstream `Bindings._schema_slots`).
        let source_slots = SourceSlots::build(source_provider.as_ref());

        // Classify every block once, as upstream `transform_spec` does before it
        // streams anything: merge `is_a`/`mixins`, then tell constants-only
        // blocks (emitted once, reading no input) from row blocks.
        let blocks = classify_blocks(&spec, &source_classes)
            .with_context(|| format!("resolving is_a/mixins in spec {spec_label}"))?;

        // Resolve the source class once, for single-object input (YAML / JSON /
        // JSONL), which has one class and so one derivation: the explicit hint,
        // else the first row block (a block that reads a table, and is not merely
        // a parent template for another block). Tabular and directory input never
        // use it: every block streams its own table (see `plan_steps`).
        let source_class = source_class_hint
            .map(str::to_owned)
            .or_else(|| {
                row_block_candidates(&blocks)
                    .next()
                    .map(|block| block.table().to_owned())
            })
            .or_else(|| {
                // No row block (a constants-only spec): keep the historical
                // default of the first class_derivation's populated_from / name.
                spec.class_derivations.as_ref().and_then(|cds| {
                    cds.first()
                        .map(|cd| cd.populated_from.clone().unwrap_or_else(|| cd.name.clone()))
                })
            });

        Ok(Self {
            spec,
            source_provider,
            target_provider,
            compiled_exprs,
            target_coercions,
            resolved_derivations,
            source_slots,
            strict: false,
            unrestricted_eval: false,
            rust_extensions,
            warned_unbound: Arc::default(),
            source_class,
            lookup_index: None,
            blocks,
            source_class_hint: source_class_hint.map(str::to_owned),
            content_ids,
            emit_without_identifiers: false,
            derived_spec_error,
            specification,
        })
    }

    /// Upstream's `tr.specification`: the spec as loaded, `--entity` applied, not derived.
    // gate:internal — pipeline entry, not part of the binding-consumed surface.
    pub fn specification(&self) -> &TransformationSpecification {
        &self.specification
    }

    /// Fail as upstream's `Transformer.derived_specification` does for this spec, if it does.
    /// Table and directory input read it once `transform_spec` starts, after the identifier,
    /// input-path and output checks (see [`run_pipeline_with_options`]).
    ///
    /// # Errors
    /// The failure, as a [`DerivedSpecFailure`] (fatal even with `--continue-on-error`).
    // gate:internal — pipeline entry, not part of the binding-consumed surface.
    pub fn check_derived_specification(&self) -> Result<()> {
        match &self.derived_spec_error {
            Some(message) => Err(DerivedSpecFailure(message.clone()).into()),
            None => Ok(()),
        }
    }

    /// [`Self::check_derived_specification`] for single-object input, which reads the derived
    /// spec only when `map_object(row, source_type)` does (see
    /// [`ObjectTransformer::reaches_derived_specification`]).
    fn check_derived_specification_for(
        &self,
        engine: &ObjectTransformer<'_>,
        row: &Value,
        source_type: Option<&str>,
    ) -> Result<()> {
        if self.derived_spec_error.is_none()
            || !engine.reaches_derived_specification(row, source_type)?
        {
            return Ok(());
        }
        self.check_derived_specification()
    }

    /// Whether the spec has any block that reads a table. A spec made only of
    /// constants-only blocks (and templates) needs no input data at all.
    ///
    /// Mirrors upstream `tables = {cd.populated_from or cd.name for cd, constant
    /// in blocks if not constant}` being non-empty.
    fn has_row_blocks(&self) -> bool {
        self.blocks.iter().any(|b| !b.constant)
    }

    /// The tables every row block reads, sorted (upstream's `tables`).
    fn row_tables(&self) -> BTreeSet<String> {
        self.blocks
            .iter()
            .filter(|b| !b.constant)
            .map(|b| b.table().to_owned())
            .collect()
    }

    /// Build every constants-only block's object once, each from one empty row.
    ///
    /// Mirrors upstream `transform_spec`:
    /// `yield from _map_rows(transformer, [{}], source_type or cd.name, cd, on_error)`.
    /// The engine stays a pure per-object function; "exactly once" is a property
    /// of this driver-side call, made before any worker is spawned. The driver
    /// then emits each object at its block's position.
    ///
    /// With `continue_on_error` a failing block is reported on stderr and
    /// counted in [`ConstantBlocks::failed`]; otherwise it fails the run before
    /// any row streams.
    fn constant_block_values(&self, continue_on_error: bool) -> Result<ConstantBlocks> {
        let mut out = ConstantBlocks {
            values: vec![None; self.blocks.len()],
            failed: 0,
        };
        if !self.blocks.iter().any(|b| b.constant) {
            return Ok(out);
        }
        let engine = self.row_engine(None);
        let empty_row = Value::Map(indexmap::IndexMap::new());
        for (i, block) in self.blocks.iter().enumerate().filter(|(_, b)| b.constant) {
            let cd = &block.class_derivation;
            let source_type = self.source_class_hint.as_deref().unwrap_or(&cd.name);
            match engine.map_object_with_derivation(&empty_row, Some(source_type), cd) {
                Ok(v) => out.values[i] = Some(v),
                Err(e) => {
                    let e = anyhow::Error::from(e);
                    // PARITY: transform_spec routes a `TransformationError` to `on_error`
                    // with `row_index = 0` and the class derivation's name (engine.py
                    // L164, L86-93); any other exception ends the run.
                    match driver::transformation_error(&e).filter(|_| continue_on_error) {
                        Some(mut te) => {
                            te.row_index = Some(0);
                            if te
                                .class_derivation_name
                                .as_deref()
                                .is_none_or(str::is_empty)
                            {
                                te.class_derivation_name = Some(cd.name.clone());
                            }
                            eprintln!("  - {te}");
                            out.failed += 1;
                        }
                        None => {
                            return Err(e.context(format!(
                                "transform error in constant block '{}'",
                                cd.name
                            )));
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Match every block to its data, in spec order, as `transform_spec` does.
    ///
    /// - A constants-only block is a [`Step::Constant`].
    /// - Any other block reads the table `populated_from or name`; when the
    ///   loader has no data for it the block is skipped ("Skipping
    ///   class_derivation …: no data found"), otherwise it is a [`Step::Rows`]
    ///   over the file the loader resolves, with source type
    ///   `source_type or table`.
    ///
    /// # Errors
    /// Upstream's `FileNotFoundError` when there are row blocks and none of their
    /// tables has data: `No input data for any class derivation: expected one of
    /// [...], found [...]`. Also an undetectable file format.
    fn plan_steps(
        &self,
        loader: &DataLoader,
        source_type: Option<&str>,
        format_override: Option<Format>,
    ) -> Result<Vec<Step>> {
        let tables = self.row_tables();
        if !tables.is_empty() && !tables.iter().any(|table| loader.contains(table)) {
            // PARITY: engine.py `transform_spec` L148-152 raises this as `FileNotFoundError`.
            anyhow::bail!(
                "FileNotFoundError: No input data for any class derivation: expected one of {}, found {}",
                py_str_list(tables.iter()),
                py_str_list(loader.describe_available()?.iter()),
            );
        }
        let mut steps = Vec::with_capacity(self.blocks.len());
        for (i, block) in self.blocks.iter().enumerate() {
            if block.constant {
                steps.push(Step::Constant(i));
                continue;
            }
            let table = block.table();
            let Some(file) = loader.find(table) else {
                continue;
            };
            let format = format_override
                .map(Ok)
                .unwrap_or_else(|| Format::from_path(&file))
                .with_context(|| format!("detecting source format for {}", file.display()))?;
            steps.push(Step::Rows(Arc::new(RowSegment {
                block: Some(i),
                table: Some(table.to_owned()),
                source_type: Some(source_type.unwrap_or(table).to_owned()),
                file,
                format,
            })));
        }
        Ok(steps)
    }

    /// A per-row engine over the shared plan: borrowed spec, cached `expr:` ASTs,
    /// plan-wide settings and the join index (the block's own, else the plan's).
    fn row_engine<'a>(&'a self, lookup: Option<&Arc<LookupIndex>>) -> ObjectTransformer<'a> {
        let engine = ObjectTransformer::new_borrowed(
            &self.spec,
            Some(self.source_provider.as_ref()),
            self.target_provider.as_deref(),
        )
        .with_compiled_exprs(&self.compiled_exprs);
        let mut engine = self.configure(engine);
        if let Some(li) = lookup.or(self.lookup_index.as_ref()) {
            engine = engine.with_lookup_index(Arc::clone(li));
        }
        engine
    }

    /// Transform one row of a block through that block's class derivation
    /// (`map_object(row, source_type, class_derivation=cd)`), or — for
    /// single-object input — through the derivation found by source class.
    /// `prejoined` is whether upstream's set-based join engine reads the block
    /// (see [`JoinEngine`](join_order::JoinEngine)): its joins are resolved up front.
    fn transform_segment(
        &self,
        seg: &RowSegment,
        row: Value,
        lookup: Option<&Arc<LookupIndex>>,
        prejoined: bool,
    ) -> Result<Value> {
        let engine = self.row_engine(lookup).with_prejoined_joins(prejoined);
        match seg.block {
            Some(b) => engine.map_object_with_derivation(
                &row,
                seg.source_type.as_deref(),
                &self.blocks[b].class_derivation,
            ),
            // PARITY: single-object input is indexed (`tr.index(...)`) before it is mapped,
            // which rejects a key the schema does not know even if the spec reads no reference.
            None => {
                let source_type = self.single_object_type();
                engine.check_indexable(&row, self.source_class_hint.as_deref())?;
                self.check_derived_specification_for(&engine, &row, source_type.as_deref())?;
                engine.map_object(&row, source_type.as_deref())
            }
        }
        .map_err(anyhow::Error::from)
    }

    /// The source type of single-object input: upstream's `map_object(input_obj, source_type)`
    /// with the CLI's `--source-type`, else resolved from the schema's tree-root class
    /// (`_resolve_source_type`). `None` when neither exists, which the engine resolves itself.
    fn single_object_type(&self) -> Option<String> {
        self.source_class_hint
            .clone()
            .or_else(|| self.source_provider.tree_root_class())
    }

    /// [`CompiledPlan::transform_segment`] with a pre-built [`ObjectIndex`] (FK).
    fn transform_segment_with_index(
        &self,
        seg: &RowSegment,
        row: &Value,
        index: &ObjectIndex,
        lookup: Option<&Arc<LookupIndex>>,
        prejoined: bool,
    ) -> Result<Value> {
        let engine = self.row_engine(lookup).with_prejoined_joins(prejoined);
        match seg.block {
            Some(b) => engine.map_object_with_derivation_and_index(
                row,
                seg.source_type.as_deref(),
                &self.blocks[b].class_derivation,
                index,
            ),
            None => {
                let source_type = self.single_object_type();
                engine.check_indexable(row, self.source_class_hint.as_deref())?;
                self.check_derived_specification_for(&engine, row, source_type.as_deref())?;
                engine.map_object_with_index(row, source_type.as_deref(), index)
            }
        }
        .map_err(anyhow::Error::from)
    }

    /// Apply the plan-wide engine settings (shared content-id synthesiser,
    /// identifier policy) to a per-row engine.
    fn configure<'a>(&'a self, mut engine: ObjectTransformer<'a>) -> ObjectTransformer<'a> {
        if let Some(coercions) = &self.target_coercions {
            engine = engine.with_target_coercions(coercions);
        }
        engine = engine
            .with_resolved_derivations(&self.resolved_derivations)
            .with_source_slots(&self.source_slots)
            .with_strict_exprs(self.strict)
            .with_unrestricted_eval(self.unrestricted_eval)
            .with_rust_extensions(self.rust_extensions)
            .with_warned_unbound(&self.warned_unbound);
        if let Some(ids) = &self.content_ids {
            engine = engine.with_content_ids(ids);
        }
        engine.with_emit_without_identifiers(self.emit_without_identifiers)
    }

    /// Describe every class derivation that would emit records without their
    /// identifier (neither derived nor minted). Empty without a target schema.
    /// Mirrors upstream `ObjectTransformer.missing_identifiers`.
    pub fn missing_identifiers(&self) -> Result<Vec<String>> {
        self.configure(ObjectTransformer::new_borrowed(
            &self.spec,
            Some(self.source_provider.as_ref()),
            self.target_provider.as_deref(),
        ))
        .missing_identifiers()
        .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Let per-row engines emit records without their identifier instead of
    /// failing; set after the caller has reported
    /// [`CompiledPlan::missing_identifiers`] (`--continue-on-error`).
    pub fn set_emit_without_identifiers(&mut self, emit: bool) {
        self.emit_without_identifiers = emit;
    }

    /// Set strict mode for every per-row engine (see [`PipelineConfig::strict`]).
    pub fn set_strict(&mut self, strict: bool) {
        self.strict = strict;
    }

    /// Set unrestricted evaluation for every per-row engine (see
    /// [`PipelineConfig::unrestricted_eval`]).
    pub fn set_unrestricted_eval(&mut self, unrestricted: bool) {
        self.unrestricted_eval = unrestricted;
    }

    /// Attach a pre-built cross-table [`LookupIndex`] (directory mode).
    ///
    /// The pipeline builds one index from the secondary-table files, wraps it in
    /// `Arc`, and calls this once before wrapping the plan in `Arc<CompiledPlan>`.
    /// Every per-row engine then borrows a clone of the `Arc` via
    /// [`ObjectTransformer::with_lookup_index`], so join resolution is lock-free
    /// across worker threads.
    pub fn attach_lookup_index(&mut self, index: Arc<LookupIndex>) {
        self.lookup_index = Some(index);
    }

    /// Returns `true` when the spec has any `expr:` that contains a `.`
    /// attribute access AND the source schema has at least one slot whose
    /// range is a class — meaning FK dereference is likely needed.
    ///
    /// This is a conservative over-approximation: it may return `true` when
    /// the dot-access is on an inlined object (not an FK), but that is safe
    /// (the FK pipeline buffering path degrades gracefully: the index just
    /// won't be consulted for inlined objects). It never returns `false` when
    /// FK resolution is actually needed.
    ///
    /// When `true`, [`run_pipeline`] will buffer the full dataset, build one
    /// `ObjectIndex`, and fan out per-row transforms sharing `Arc<ObjectIndex>`.
    /// When `false`, the streaming non-FK path is used unchanged.
    pub fn requires_object_index(&self) -> bool {
        // Fast path: no dotted `expr:` or `populated_from:` → no FK access possible
        // (`populated_from: org_id.name` reads through the index like `{org_id.name}`).
        let has_dot_expr = self
            .spec
            .class_derivations
            .as_deref()
            .is_some_and(|cds| cds.iter().any(class_derivation_reads_dotted_path));

        if !has_dot_expr {
            return false;
        }

        // A dotted expr needs the ObjectIndex only for a genuine cross-row
        // foreign key: a class-range slot that is NOT inlined (so the value is
        // an id, not a nested object) AND whose range class has an identifier
        // (so it can be referenced by id). In-row nested access — an inlined
        // slot, or a range class with no identifier (implicitly inlined) — is
        // resolved within the row and must stay on the fast streaming path.
        let source: &dyn SchemaProvider = self.source_provider.as_ref();
        source.all_class_names().iter().any(|class_name| {
            source
                .induced_slots(class_name)
                .unwrap_or_default()
                .iter()
                .any(|s| match s.range_class() {
                    Some(rc) => {
                        let inlined = s.inlined || s.inlined_as_list;
                        let range_has_id = source.identifier_slot(rc).ok().flatten().is_some();
                        !inlined && range_has_id
                    }
                    None => false,
                })
        })
    }

    /// Whether single-object input is transformed through an [`ObjectIndex`]: when it
    /// [requires one](Self::requires_object_index) for a foreign key, or when the spec evaluates
    /// an expression at all.
    ///
    /// PARITY: upstream indexes every single-object input (`cli.py::_map_data_single`), after
    /// which `Bindings` binds the slots an expression reads through a `ProxyObject`: a reference
    /// or an inlined object is a proxy (`{boss} == "B"` is false), and so is `src` of a statement
    /// block (`str(src)` is `ProxyFor: {...}`). Without an expression the index is never read.
    pub fn reads_through_object_index(&self) -> bool {
        self.requires_object_index()
            || self
                .spec
                .class_derivations
                .as_deref()
                .is_some_and(|cds| cds.iter().any(class_derivation_has_expression))
    }

    /// The [`ObjectIndex`] over a single-object input (upstream's `tr.index(input_obj,
    /// source_type)`), followed as far as this spec's expressions reach.
    pub(crate) fn build_object_index(
        &self,
        container: &Value,
        source_type: Option<&str>,
    ) -> ObjectIndex {
        self.row_engine(None).build_index(container, source_type)
    }

    /// Transform one row using a pre-built [`ObjectIndex`].
    ///
    /// The FK pipeline builds the index ONCE, wraps it in `Arc`, and passes
    /// a reference to each parallel worker — zero per-row index rebuild.
    pub fn transform_with_index(&self, row: Value, index: &ObjectIndex) -> Result<Value> {
        self.row_engine(None)
            .map_object_with_index(&row, self.source_class.as_deref(), index)
            .map_err(|e| anyhow::anyhow!("transform error: {e}"))
    }

    /// Transform one row.  Called from rayon worker threads.
    ///
    /// Public so benchmarks can isolate per-row transform throughput from the
    /// reader/writer I/O path.
    pub fn transform(&self, row: Value) -> Result<Value> {
        // Borrows the spec (no per-row deep clone) and the pre-parsed expr cache.
        self.row_engine(None)
            .map_object(&row, self.source_class.as_deref())
            .map_err(|e| anyhow::anyhow!("transform error: {e}"))
    }

    /// Transform one row WITHOUT the cached-AST fast path (re-parses each
    /// `expr:` string per call). Benchmark-only: used to measure the BEFORE
    /// (string-parse) baseline against [`CompiledPlan::transform`] in-process.
    /// Still borrows the spec, so the only difference is expr parsing.
    pub fn transform_uncached(&self, row: Value) -> Result<Value> {
        let engine = ObjectTransformer::new_borrowed(
            &self.spec,
            Some(self.source_provider.as_ref()),
            self.target_provider.as_deref(),
        );
        self.configure(engine)
            .map_object(&row, self.source_class.as_deref())
            .map_err(|e| anyhow::anyhow!("transform error: {e}"))
    }
}

/// Whether `path` names a tabular file (`.tsv` / `.csv`), the condition under
/// which upstream `map_data` takes the streaming `transform_spec` route.
fn is_tabular_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv") || e.eq_ignore_ascii_case("csv"))
}

/// Row blocks that can stand for the source class of single-object input, in spec
/// order: blocks that read a table and that no other block inherits from, then the
/// inherited-from ones. Picking the first block blindly would take a parent
/// template (or a constants-only block) for the source class.
fn row_block_candidates(blocks: &[Block]) -> impl Iterator<Item = &Block> {
    let rows = || blocks.iter().filter(|b| !b.constant);
    rows()
        .filter(|b| !b.is_parent)
        .chain(rows().filter(|b| b.is_parent))
}

// ── Core pipeline ─────────────────────────────────────────────────────────────

/// Run the full transform pipeline end-to-end.
///
/// 1. Parse spec + schemas once into an `Arc<CompiledPlan>`.
/// 2. Stream source rows from `source_path` through a bounded tokio channel.
/// 3. Each row is dispatched to a rayon threadpool (via `spawn_blocking`) with
///    the shared `Arc<CompiledPlan>` — no per-row schema/spec parsing.
/// 4. Results (optionally reordered) are written to `out_path`.
pub async fn run_pipeline(config: PipelineConfig) -> Result<PipelineStats> {
    run_pipeline_with_options(config, false).await
}

/// Run the pipeline, optionally keeping processing after row-level transform
/// failures.
///
/// # Blocks (upstream `transform_spec`)
///
/// For tabular (`.tsv`/`.csv`) or directory input every class derivation is a
/// *block*, visited in spec order, exactly as upstream's `transform_spec` does
/// (see the `driver` module):
///
/// - a block built only from constants is emitted **once**, at its position, and
///   reads no input; a spec made only of such blocks needs no data;
/// - every other block streams the rows of its own table (`populated_from`, else
///   its name), matched like upstream's `DataLoader`: for a directory the file
///   whose stem is the table name (`.tsv`, `.csv`, `.yaml`, `.yml`, `.json`, then
///   Rust's `.jsonl`); for a single file only the table named by `--source-type`
///   (`source_class`) or, failing that, the file stem. A block with no table is
///   skipped; if no block has one the run fails with upstream's "No input data
///   for any class derivation" error.
///
/// Blocks run one after another, so output is in spec order, each block's rows in
/// input order when `ordered`; within a block the rows are transformed by the
/// rayon workers. Row errors under `continue_on_error` are reported with the
/// block's row index and class derivation, and `rows_in`/`rows_out` count rows
/// across blocks (constant objects count towards `rows_out` only).
///
/// PARITY: engine.py::transform_spec passes `source_type or table_name` to every
/// block, so `--source-type` overrides the source type of every block, not just
/// the one reading the file it names. Rust follows.
///
/// PARITY: cli.py::map_data — any other input (a YAML / JSON / JSONL file) is
/// single-object input, upstream's `_map_data_single`: one source class, one
/// derivation looked up by it, no constant-block handling. With
/// [`PipelineConfig::rust_extensions`], JSONL input is streamed on that route instead.
///
/// When `continue_on_error` is enabled, every failed row is reported to stderr
/// as soon as the collector observes it.  A clean run that saw any such errors
/// still returns an error after output has been flushed.  Crucially, writer
/// errors are returned unchanged: already-emitted row diagnostics remain
/// visible rather than being deferred until a point a writer failure may never
/// reach.
pub async fn run_pipeline_with_options(
    config: PipelineConfig,
    continue_on_error: bool,
) -> Result<PipelineStats> {
    let start = Instant::now();

    // Build rayon thread pool if a non-default worker count was requested.
    let _pool_guard: Option<rayon::ThreadPool> = if config.workers > 0 {
        Some(
            rayon::ThreadPoolBuilder::new()
                .num_threads(config.workers)
                .build()
                .context("building rayon thread pool")?,
        )
    } else {
        None
    };

    // PARITY: cli.py::map_data — only tabular (`.tsv`/`.csv`) input or a directory streams
    // (`_map_data_streaming`); any other input is single-object input (`_map_data_single`).
    let source_is_dir = Path::new(&config.source_path).is_dir();
    let streaming_input = source_is_dir || is_tabular_path(&config.source_path);

    // ── 1. Compile plan (once) ────────────────────────────────────────────────
    //
    // The plan keeps a failure of the derived specification for the points where
    // upstream reads it (see `CompiledPlan::check_derived_specification`).
    let mut plan = CompiledPlan::load_with(
        &config.spec_paths,
        Path::new(&config.schema_path),
        config.target_schema_path.as_deref().map(Path::new),
        config.source_class.as_deref(),
        true,
        config.rust_extensions,
        config.entity.as_deref(),
    )
    .context("compiling plan")?;
    plan.set_strict(config.strict);
    plan.set_unrestricted_eval(config.unrestricted_eval);

    // ── 1a. Identifier slots must be derived or minted (upstream
    // `cli._require_identifiers`), checked before any output is opened. Without
    // `--continue-on-error` a problem refuses the run; with it each problem is
    // reported once, records are emitted without ids, and the run ends non-zero.
    let identifier_problems = plan.missing_identifiers()?;
    if !identifier_problems.is_empty() && !continue_on_error {
        anyhow::bail!("{}", identifier_problems.join("\n"));
    }
    for problem in &identifier_problems {
        eprintln!("  - {problem}");
    }
    plan.set_emit_without_identifiers(!identifier_problems.is_empty());
    let identifier_errors = identifier_problems.len();

    // PARITY: cli.py `_map_data_streaming` / `_map_data_single` (L502-503, L387-388) write
    // `--emit-spec` once `_require_identifiers` has passed, before the input is opened, so
    // the file is written even when the input then fails. `_emit_spec_to_file` (L354-360)
    // opens the path itself: a missing directory is `FileNotFoundError`.
    if let Some(path) = &config.emit_spec {
        let text = dump_specification_yaml(plan.specification());
        std::fs::write(path, text).map_err(|e| py_open_error(&e, path))?;
        log::info!("Wrote resolved spec to {path}");
    }

    // PARITY: cli.py `_map_data_single` L391 opens the input with `open(input_data)` next, so
    // a file that cannot be opened is that `OSError` (`DataLoader` raises its own for table
    // and directory input, below).
    if !streaming_input && let Err(e) = std::fs::File::open(&config.source_path) {
        return Err(py_open_error(&e, &config.source_path));
    }

    // PARITY: cli.py::_map_data_streaming — `DataLoader(input_path, ...)` follows
    // `_require_identifiers` and raises `Path not found` before any output check, whether or
    // not a block reads a table.
    let loader = streaming_input
        .then(|| DataLoader::new(&config.source_path, config.source_class.as_deref()))
        .transpose()?
        .map(|loader| loader.with_jsonl_tables(config.rust_extensions));

    // PARITY: cli.py::map_data — with no `--output-format`, the format comes from the
    // output extension and falls back to YAML for an unknown extension or for stdout
    // (`EXTENSION_FORMAT_MAP.get(ext, OutputFormat.YAML)`).
    let out_format = config.out_format.unwrap_or_else(|| {
        if config.out_path == "-" {
            Format::Yaml
        } else {
            Format::from_output_path(&config.out_path).unwrap_or(Format::Yaml)
        }
    });

    // PARITY: cli.py::map_data L230-245 — `_map_data_single` reads any extension (`.jsonl`,
    // `.txt`, none, `.tab`) with `yaml.safe_load`, then `json.loads` (cli.py L389-396), and
    // writes the one object with `dump_output`, which ignores `-O`. With `--rust-extensions`
    // (or `--input-format jsonl`), `.jsonl`/`.ndjson` is instead streamed line by line, with
    // the stream writers and `-O`.
    let single_format = (!streaming_input).then(|| {
        config
            .source_format
            .unwrap_or_else(|| match Format::from_path(&config.source_path) {
                Ok(Format::Jsonl) if config.rust_extensions => Format::Jsonl,
                Ok(Format::Json) => Format::Json,
                _ => Format::Yaml,
            })
    });
    let single_object = matches!(single_format, Some(Format::Yaml | Format::Json));

    // PARITY: cli.py::map_data — Parquet/DuckDB are binary artifacts built from a
    // staged file, so they cannot go to stdout. `_map_data_streaming` refuses that before
    // anything is read; `_map_data_single` only once the object is mapped (`_dump_columnar`),
    // which the single-object writer does after draining its one value.
    if out_format.is_columnar() && config.out_path == "-" && !single_object {
        anyhow::bail!(linkml_map_io::columnar_needs_file(out_format));
    }
    let write_options = WriteOptions {
        single_object,
        ..config.write_options.clone()
    };
    if !single_object {
        let primary = (config.out_path != "-").then(|| Path::new(&config.out_path));
        validate_additional_outputs(primary, &write_options)?;
    }

    // ── 1b. The derived specification.
    //
    // PARITY: cli.py::_map_data_streaming L520-546 — `transform_spec` is a generator, so
    // `derived_specification` (`induce_missing_values`, join synthesis) is first read when
    // the writer pulls the first chunk (engine.py L138): after the identifier, input-path and
    // output checks above, and before "No input data", any constants-only block or any row.
    // Single-object input reads it per object (see `CompiledPlan::transform_segment`).
    //
    // PARITY: `chunked(transform_iter, n)` with `n <= 0` never pulls the generator
    // (`--chunk-size 0` yields no chunk; a negative size fails in `islice` first), so
    // nothing past this point runs: no derived specification, no "No input data", no
    // block. The writer opens each output and writes its empty framing, or fails.
    if streaming_input && config.write_options.chunk_size.is_some_and(|n| n <= 0) {
        let nothing = futures::stream::empty::<Result<Value>>();
        // No context: upstream's `ValueError` from `islice` is the whole message.
        write_stream_to_output(&config.out_path, out_format, &write_options, nothing).await?;
        if identifier_errors > 0 {
            anyhow::bail!("{identifier_errors} transformation error(s)");
        }
        return Ok(PipelineStats {
            rows_in: 0,
            rows_out: 0,
            elapsed: start.elapsed(),
            rows_per_sec: 0.0,
        });
    }
    // PARITY: the writer has opened (and created) every output when the generator's first
    // pull raises, so a failure up to the first block leaves them empty (and a columnar
    // output's staging file behind).
    if streaming_input && let Err(e) = plan.check_derived_specification() {
        return fail_after_opening_outputs(&config, out_format, &write_options, e).await;
    }

    // ── 2. Plan the steps: which block reads which file ──────────────────────
    //
    // Tabular / directory input: every block, matched to its table the way
    // upstream's `DataLoader` does ("No input data" when no row block has one).
    // Any other input is one source class read from the one file.
    let steps = match (&loader, single_format) {
        (Some(loader), _) => {
            match plan.plan_steps(loader, config.source_class.as_deref(), config.source_format) {
                Ok(steps) => steps,
                Err(e) => {
                    let e = e.context(format!("loading source {}", config.source_path));
                    return fail_after_opening_outputs(&config, out_format, &write_options, e)
                        .await;
                }
            }
        }
        (None, format) => vec![Step::Rows(Arc::new(RowSegment {
            block: None,
            table: plan.source_class.clone(),
            source_type: plan.source_class.clone(),
            file: PathBuf::from(&config.source_path),
            format: format.unwrap_or(Format::Yaml),
        }))],
    };

    // ── 2a. Constants-only blocks (upstream `1323cc8`).
    //
    // Upstream applies the "emit once, read no input" rule only in
    // `transform_spec`, which `map_data` uses for tabular (`.tsv`/`.csv`) input
    // or a directory; single-object input goes through `_map_data_single`.
    // `transform_spec` reaches the blocks after its "No input data" check.
    // They are built here, on this thread, before any worker starts, so each
    // appears exactly once whatever the worker count, chunking or ordering.
    let constants = if streaming_input {
        match plan.constant_block_values(continue_on_error) {
            Ok(constants) => constants,
            Err(e) => {
                return fail_after_opening_outputs(&config, out_format, &write_options, e).await;
            }
        }
    } else {
        ConstantBlocks::default()
    };
    let (constants_ok, constants_failed) = (constants.emitted(), constants.failed);

    // A spec made only of constants-only blocks reads nothing: no source file is
    // opened or format-detected.
    if streaming_input && !plan.has_row_blocks() {
        let n_out = constants_ok;
        let stream = futures::stream::iter(
            constants
                .values
                .into_iter()
                .flatten()
                .map(Ok::<_, anyhow::Error>),
        );
        write_stream_to_output(&config.out_path, out_format, &write_options, stream)
            .await
            .with_context(|| format!("writing output to {}", config.out_path))?;
        // PARITY: cli.py L507 starts the error count at the identifier problems
        // reported, and L548-552 fails a completed run on any.
        if constants_failed + identifier_errors > 0 {
            return Err(TransformationErrorCount(constants_failed + identifier_errors).into());
        }
        let elapsed = start.elapsed();
        return Ok(PipelineStats {
            rows_in: 0,
            rows_out: n_out,
            elapsed,
            rows_per_sec: if elapsed.as_secs_f64() > 0.0 {
                n_out as f64 / elapsed.as_secs_f64()
            } else {
                f64::INFINITY
            },
        });
    }

    // The JSONL fast paths bypass the stream writers, so they cannot fan out to `-O`, nor
    // write single-object input, whose one value goes to `dump_output` (a list one item per
    // line, `None` an error, and nothing at all for a failed object).
    let fast_paths_ok = !single_object && write_options.additional_outputs.is_empty();

    // ── 3. Run ───────────────────────────────────────────────────────────────
    //
    // FK specs need the whole block in memory to build one `ObjectIndex`
    // (referenced objects may appear after the referencing rows); the others
    // stream. JSONL output from JSONL input (or from an FK block) skips the
    // serial reader/writer for raw-line byte appends — only possible when every
    // block can take it, as the output is then one buffer. See `driver`.
    let bytes_mode = out_format == Format::Jsonl
        && fast_paths_ok
        && steps.iter().all(|step| match step {
            Step::Constant(_) => true,
            Step::Rows(seg) => seg.is_indexed(&plan) || seg.format == Format::Jsonl,
        });

    let input = DriveInput {
        pool: build_rayon_pool(config.workers)?,
        plan: Arc::new(plan),
        steps,
        constants,
        loader,
        workers: config.workers,
        ordered: config.ordered,
        channel_depth: config.channel_depth,
        continue_on_error,
    };

    let stats = if bytes_mode {
        let (stats, text) = driver::drive(input, Sink::Jsonl(String::new())).await?;
        let text = text.unwrap_or_default();
        write_bytes_to_output(&config.out_path, text.as_bytes(), "JSONL output")
            .await
            .with_context(|| format!("writing JSONL output to {}", config.out_path))?;
        stats
    } else {
        // The driver feeds a bounded channel that the writer drains, so memory
        // stays bounded to the channel depth (+ the reorder window in ordered
        // mode: at most workers + channel depth rows, see `stream_segment`).
        let (out_tx, out_rx) = mpsc::channel::<Result<Value>>(config.channel_depth);
        let driver = tokio::spawn(driver::drive(input, Sink::Values(out_tx)));
        let out_stream = futures::stream::unfold(out_rx, |mut rx| async move {
            rx.recv().await.map(|result| (result, rx))
        })
        .boxed();
        write_stream_to_output(&config.out_path, out_format, &write_options, out_stream)
            .await
            .with_context(|| format!("writing output to {}", config.out_path))?;
        let (stats, _) = driver.await.context("driver task")??;
        stats
    };
    let DriveStats { rows_in, rows_out } = stats;

    // Constant objects are not input rows, so they must not mask failed rows.
    let rows_failed = rows_in.saturating_sub(rows_out) + constants_failed;
    // PARITY: cli.py `_map_data_streaming` L548-552 — the identifier problems reported up
    // front and every row error reported as it happened make one count.
    if rows_failed + identifier_errors > 0 {
        return Err(TransformationErrorCount(rows_failed + identifier_errors).into());
    }
    let rows_out = rows_out + constants_ok;

    let elapsed = start.elapsed();
    let rows_per_sec = if elapsed.as_secs_f64() > 0.0 {
        rows_out as f64 / elapsed.as_secs_f64()
    } else {
        f64::INFINITY
    };

    Ok(PipelineStats {
        rows_in,
        rows_out,
        elapsed,
        rows_per_sec,
    })
}

/// Build a rayon pool sized to `workers` (0 → use the global pool ≈ num CPUs).
fn build_rayon_pool(workers: usize) -> Result<Arc<Option<rayon::ThreadPool>>> {
    let pool = if workers > 0 {
        Some(
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .map_err(|e| anyhow::anyhow!("building rayon pool: {e}"))?,
        )
    } else {
        None
    };
    Ok(Arc::new(pool))
}

// ── Output writing helpers (file vs stdout) ───────────────────────────────────

/// Write a raw byte buffer to the output destination.
///
/// When `out_path` is `"-"` the data is written to stdout; BrokenPipe is
/// treated as normal termination (downstream pipe closed).
async fn write_bytes_to_output(out_path: &str, buf: &[u8], label: &str) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    if out_path == "-" {
        let mut stdout = tokio::io::stdout();
        if let Err(e) = stdout.write_all(buf).await {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return Ok(()); // normal: downstream closed
            }
            return Err(e).with_context(|| format!("writing {} to stdout", label));
        }
        if let Err(e) = stdout.flush().await {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(e).with_context(|| format!("flushing {} to stdout", label));
        }
    } else {
        let file = tokio::fs::File::create(out_path)
            .await
            .with_context(|| format!("creating {} {}", label, out_path))?;
        let mut writer = tokio::io::BufWriter::with_capacity(1 << 20, file);
        writer.write_all(buf).await?;
        writer.flush().await?;
    }
    Ok(())
}

/// Write a [`Value`] stream to the output destination.
///
/// When `out_path` is `"-"` the stream is written to stdout via
/// [`write_all_writer`]; BrokenPipe is treated as normal termination.
async fn write_stream_to_output<S>(
    out_path: &str,
    out_format: Format,
    options: &WriteOptions,
    stream: S,
) -> Result<()>
where
    S: futures::Stream<Item = Result<Value>> + Unpin,
{
    if out_path == "-" {
        match write_all_writer_with(tokio::io::stdout(), out_format, options, stream).await {
            Ok(()) => Ok(()),
            Err(e) => {
                if e.downcast_ref::<std::io::Error>()
                    .map(|io| io.kind() == std::io::ErrorKind::BrokenPipe)
                    .unwrap_or(false)
                {
                    return Ok(());
                }
                Err(e)
            }
        }
    } else {
        write_all_with(out_path, out_format, options, stream).await
    }
}

/// Fail with `error` as upstream's writer does when the transform generator raises on its
/// first pull: every output is opened (created empty) first.
async fn fail_after_opening_outputs(
    config: &PipelineConfig,
    out_format: Format,
    options: &WriteOptions,
    error: anyhow::Error,
) -> Result<PipelineStats> {
    let failing = futures::stream::once(async move { Err::<Value, _>(error) });
    write_stream_to_output(&config.out_path, out_format, options, Box::pin(failing)).await?;
    anyhow::bail!("internal error: a failing stream was written")
}

// ── Helpers shared with the driver ───────────────────────────────────────────

/// Format names as a Python list repr (`['a', 'b']`), as upstream's f-string of
/// a `list[str]` renders them.
fn py_str_list<'a>(items: impl Iterator<Item = &'a String>) -> String {
    let inner = items
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

// ── Schema loader ────────────────────────────────────────────────────────────
//
// `SchemaViewProvider` resolves builtin CURIE maps (`default_curi_maps:
// [semweb_context]`) and builtin `linkml:` import prefixes before `add_schema`
// (see `linkml-map-schemaview`'s `resolve_default_curi_maps`), so schemas that
// used to need an in-memory YAML fallback now load through the strict backend
// directly.

/// `_NUMERIC_TYPE_NAMES` (`data_loaders.py`, `delimited_file_loader.py`). Custom
/// scalar types are numeric only through their `typeof` chain, so a ZIP-code
/// type derived from `string` stays lexical.
fn is_numeric_type_name(name: &str) -> bool {
    matches!(name, "integer" | "float" | "double" | "decimal")
}

/// Load a source/target schema through `SchemaViewProvider`, applying any
/// `source_schema_patches` (FK range augmentation etc.) before indexing.
fn load_schema(path: &Path, patch: Option<&serde_json::Value>) -> Result<SchemaViewProvider> {
    // A string `SchemaView` takes for the schema document, or for a URL, is not opened.
    let source = path.to_string_lossy();
    if !linkml_map_schemaview::is_schema_text(&source)
        && !linkml_map_schemaview::is_schema_url(&source)
    {
        check_schema_readable(path)?;
    }
    SchemaViewProvider::load_from_path_with_patch(path, patch)
        .with_context(|| format!("loading schema: {}", path.display()))
}

// ── Transform spec loader (mirrors linkml-map-conformance) ────────────────────

/// Restrict `spec.class_derivations` to those named `entity`: upstream's
/// `cli._filter_spec_to_entity`. A no-op when `entity` is `None` or empty.
///
/// Only a derivation's `name` is compared, never its `populated_from`; every
/// derivation with that name is kept (a list-form spec may repeat a name). Templates
/// (`is_a` / `mixins` parents), constant blocks, joins and nested derivations get no
/// special treatment: a kept derivation whose parent was dropped no longer inherits
/// from it, as upstream.
///
/// # Errors
/// When nothing matches, upstream's `click.ClickException` text:
/// `--entity 'X' did not match any class_derivation. Available: A, B` (`(none)` when
/// the spec has no class derivation); the spec is then left unchanged.
// PARITY: cli.py `_filter_spec_to_entity` (L311-330).
pub fn filter_spec_to_entity(
    spec: &mut TransformationSpecification,
    entity: Option<&str>,
) -> std::result::Result<(), String> {
    let Some(entity) = entity.filter(|e| !e.is_empty()) else {
        return Ok(());
    };
    let derivations = spec.class_derivations.as_deref().unwrap_or_default();
    if !derivations.iter().any(|cd| cd.name == entity) {
        let names: Vec<&str> = derivations.iter().map(|cd| cd.name.as_str()).collect();
        let names = if names.is_empty() {
            "(none)".to_owned()
        } else {
            names.join(", ")
        };
        return Err(format!(
            "--entity {} did not match any class_derivation. Available: {names}",
            linkml_map_core::pyfmt::py_repr_str(entity)
        ));
    }
    if let Some(derivations) = spec.class_derivations.as_mut() {
        derivations.retain(|cd| cd.name == entity);
    }
    Ok(())
}

/// `linkml_runtime.dumpers.yaml_dumper.dumps(spec)` of a `TransformationSpecification`:
/// `model_dump()`, `remove_empty_items` (no `None`, empty list or empty dict), then
/// `yaml.dump(..., SafeDumper, sort_keys=False, allow_unicode=True)`. The keys of every
/// model are in pydantic's field order ([`pydantic_field_order`]).
///
/// `publication_date` is a `datetime.date` upstream, written unquoted; the datamodel keeps its
/// text, so a text pydantic reads as a date is written as that date here ([`pydantic_date`]).
// gate:internal — CLI output, not part of the binding-consumed surface.
pub fn dump_specification_yaml(spec: &TransformationSpecification) -> String {
    use serde_json::{Map, Value as Json};
    fn strip(v: Json) -> Option<Json> {
        match v {
            Json::Null => None,
            Json::Array(items) => {
                let items: Vec<Json> = items.into_iter().filter_map(strip).collect();
                (!items.is_empty()).then_some(Json::Array(items))
            }
            Json::Object(map) => {
                let map: Map<String, Json> = map
                    .into_iter()
                    .filter_map(|(k, v)| strip(v).map(|v| (k, v)))
                    .collect();
                (!map.is_empty()).then_some(Json::Object(map))
            }
            other => Some(other),
        }
    }
    let json = serde_json::to_value(spec).unwrap_or(Json::Null);
    let mut json = strip(json).unwrap_or_else(|| Json::Object(Map::new()));
    pydantic_field_order(&mut json, "TransformationSpecification");
    let mut value = Value::from(&json);
    if let Value::Map(root) = &mut value
        && let Some(date) = root.get_mut("publication_date")
        && let Value::Str(text) = date
        && let Some(parsed) = pydantic_date(text)
    {
        *date = Value::Temporal(parsed);
    }
    linkml_map_io::pyyaml::dump_yaml(
        &value,
        linkml_map_io::pyyaml::DumpOptions {
            sort_keys: false,
            ..Default::default()
        },
    )
}

/// The `datetime.date` pydantic's lax `date` validation makes of `text`: an ISO `YYYY-MM-DD`
/// date, alone or followed by a time of day that is midnight (`date_from_datetime_inexact`
/// refuses any other). `None` for text it refuses, which the port keeps as text.
// PARITY: pydantic-core `date` from `str` (speedate): the date part, then `T`, `t`, `_` or a
// space, then `HH:MM[:SS[.ffffff]]` and an optional `Z` or `±HH:MM` offset.
fn pydantic_date(text: &str) -> Option<linkml_map_core::temporal::Temporal> {
    let bytes = text.as_bytes();
    let date_part = text.get(..10)?;
    let is_iso_date = bytes.len() >= 10
        && date_part.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !is_iso_date {
        return None;
    }
    let date = linkml_map_core::temporal::Temporal::from_yaml_timestamp(date_part).ok()?;
    let rest = &text[10..];
    if rest.is_empty() {
        return Some(date);
    }
    let time = rest.strip_prefix(['T', 't', '_', ' '])?;
    let (clock, offset) = match time.find(['Z', 'z', '+', '-']) {
        Some(i) => time.split_at(i),
        None => (time, ""),
    };
    let offset_ok = matches!(offset, "" | "Z" | "z")
        || (offset.len() == 6
            && offset[1..].bytes().enumerate().all(|(i, b)| {
                if i == 2 {
                    b == b':'
                } else {
                    b.is_ascii_digit()
                }
            }));
    let midnight = match clock.as_bytes() {
        [b'0', b'0', b':', b'0', b'0'] => true,
        [b'0', b'0', b':', b'0', b'0', b':', b'0', b'0', frac @ ..] => match frac {
            [] => true,
            [b'.', digits @ ..] => !digits.is_empty() && digits.iter().all(|&d| d == b'0'),
            _ => false,
        },
        _ => false,
    };
    (offset_ok && midnight).then_some(date)
}

/// The fields every element derivation has (`SpecificationComponent`, then `ElementDerivation`),
/// in `transformer_model.py`'s order.
const ELEMENT_DERIVATION_FIELDS: [&str; 13] = [
    "description",
    "implements",
    "comments",
    "name",
    "copy_directives",
    "overrides",
    "is_a",
    "mixins",
    "value_mappings",
    "expression_mappings",
    "expression_to_value_mappings",
    "expression_to_expression_mappings",
    "mirror_source",
];

/// How a field holds instances of a model: one, a list of them, or a dict of them by name.
#[derive(Clone, Copy)]
enum Holds {
    One(&'static str),
    List(&'static str),
    Dict(&'static str),
}

/// A model's own fields after [`ELEMENT_DERIVATION_FIELDS`] (or all of them), in pydantic's
/// order (`Model.model_fields`), and the fields that hold other models.
fn model_fields(
    model: &str,
) -> (
    bool,
    &'static [&'static str],
    &'static [(&'static str, Holds)],
) {
    const MAPPINGS: [(&str, Holds); 5] = [
        ("copy_directives", Holds::Dict("CopyDirective")),
        ("value_mappings", Holds::Dict("KeyVal")),
        ("expression_mappings", Holds::Dict("KeyVal")),
        ("expression_to_value_mappings", Holds::Dict("KeyVal")),
        ("expression_to_expression_mappings", Holds::Dict("KeyVal")),
    ];
    match model {
        "TransformationSpecification" => (
            false,
            &[
                "description",
                "implements",
                "comments",
                "id",
                "title",
                "publication_date",
                "license",
                "version",
                "prefixes",
                "copy_directives",
                "source_schema",
                "target_schema",
                "source_schema_patches",
                "creator",
                "author",
                "reviewer",
                "mapping_method",
                "documentation",
                "content_url",
                "mint_ids",
                "class_defaults",
                "class_derivations",
                "enum_derivations",
                "slot_derivations",
            ],
            &[
                ("prefixes", Holds::Dict("KeyVal")),
                ("copy_directives", Holds::Dict("CopyDirective")),
                ("creator", Holds::List("Agent")),
                ("author", Holds::List("Agent")),
                ("reviewer", Holds::List("Agent")),
                ("source_schema", Holds::One("SchemaReference")),
                ("target_schema", Holds::One("SchemaReference")),
                ("class_defaults", Holds::Dict("ClassDefault")),
                ("class_derivations", Holds::List("ClassDerivation")),
                ("enum_derivations", Holds::Dict("EnumDerivation")),
                ("slot_derivations", Holds::Dict("SlotDerivation")),
            ],
        ),
        "ClassDerivation" => (
            true,
            &[
                "populated_from",
                "sources",
                "joins",
                "slot_derivations",
                "target_definition",
                "pivot_operation",
                "mint_ids",
            ],
            &[
                MAPPINGS[0],
                MAPPINGS[1],
                MAPPINGS[2],
                MAPPINGS[3],
                MAPPINGS[4],
                ("joins", Holds::Dict("AliasedClass")),
                ("slot_derivations", Holds::Dict("SlotDerivation")),
                ("pivot_operation", Holds::One("PivotOperation")),
            ],
        ),
        "SlotDerivation" => (
            true,
            &[
                "populated_from",
                "sources",
                "class_derivations",
                "object_derivations",
                "derived_from",
                "expr",
                "value",
                "missing_values",
                "range",
                "unit_conversion",
                "inverse_of",
                "hide",
                "type_designator",
                "target_definition",
                "cast_collection_as",
                "dictionary_key",
                "stringification",
                "aggregation_operation",
                "pivot_operation",
                "offset",
            ],
            &[
                MAPPINGS[0],
                MAPPINGS[1],
                MAPPINGS[2],
                MAPPINGS[3],
                MAPPINGS[4],
                ("class_derivations", Holds::List("ClassDerivation")),
                ("object_derivations", Holds::List("ObjectDerivation")),
                ("unit_conversion", Holds::One("UnitConversionConfiguration")),
                ("inverse_of", Holds::One("Inverse")),
                (
                    "stringification",
                    Holds::One("StringificationConfiguration"),
                ),
                ("aggregation_operation", Holds::One("AggregationOperation")),
                ("pivot_operation", Holds::One("PivotOperation")),
                ("offset", Holds::One("Offset")),
            ],
        ),
        "EnumDerivation" => (
            true,
            &[
                "populated_from",
                "sources",
                "expr",
                "hide",
                "permissible_value_derivations",
            ],
            &[
                MAPPINGS[0],
                MAPPINGS[1],
                MAPPINGS[2],
                MAPPINGS[3],
                MAPPINGS[4],
                (
                    "permissible_value_derivations",
                    Holds::Dict("PermissibleValueDerivation"),
                ),
            ],
        ),
        "PermissibleValueDerivation" => (
            true,
            &["expr", "populated_from", "sources", "hide"],
            &MAPPINGS,
        ),
        "ObjectDerivation" => (
            true,
            &["class_derivations"],
            &[
                MAPPINGS[0],
                MAPPINGS[1],
                MAPPINGS[2],
                MAPPINGS[3],
                MAPPINGS[4],
                ("class_derivations", Holds::Dict("ClassDerivation")),
            ],
        ),
        "CopyDirective" => (
            false,
            &[
                "element_name",
                "copy_all",
                "exclude_all",
                "exclude",
                "include",
                "add",
            ],
            &[],
        ),
        "AliasedClass" => (
            false,
            &[
                "alias",
                "class_named",
                "source_key",
                "lookup_key",
                "join_on",
            ],
            &[],
        ),
        "PivotOperation" => (
            false,
            &[
                "direction",
                "variable_slot",
                "value_slot",
                "unmelt_to_class",
                "unmelt_to_slots",
                "unit_slot",
                "slot_name_template",
                "source_slots",
                "id_slots",
            ],
            &[],
        ),
        "UnitConversionConfiguration" => (
            false,
            &[
                "target_unit",
                "target_unit_scheme",
                "source_unit",
                "source_unit_scheme",
                "source_unit_slot",
                "source_magnitude_slot",
                "target_unit_slot",
                "target_magnitude_slot",
                "none_if_non_numeric",
            ],
            &[],
        ),
        "StringificationConfiguration" => (
            false,
            &["delimiter", "reversed", "over_slots", "syntax"],
            &[],
        ),
        "AggregationOperation" => (
            false,
            &["operator", "null_handling", "invalid_value_handling"],
            &[],
        ),
        "KeyVal" => (false, &["key", "value"], &[]),
        "Person" => (false, &["id", "name", "type", "orcid", "affiliation"], &[]),
        "Organization" => (false, &["id", "name", "type", "ror_id", "url"], &[]),
        "Software" => (
            false,
            &["id", "name", "type", "version", "repository_url"],
            &[],
        ),
        "SchemaReference" => (
            false,
            &["name", "version", "schema_uri", "source_file"],
            &[],
        ),
        "ClassDefault" => (false, &["name", "mint_ids"], &[]),
        "Inverse" => (false, &["slot_name", "class_name"], &[]),
        "Offset" => (
            false,
            &["offset_value", "offset_field", "offset_reverse"],
            &[],
        ),
        _ => (false, &[], &[]),
    }
}

/// Put the keys of `value`, a `model_dump()` of `model`, in pydantic's field order (a key the
/// model does not declare keeps its place after them), and do the same for the models it holds.
fn pydantic_field_order(value: &mut serde_json::Value, model: &str) {
    use serde_json::{Map, Value as Json};
    let Json::Object(map) = value else {
        return;
    };
    // An agent's model is its `type` (`Union[Person, Organization, Software]`).
    let model = match (model, map.get("type").and_then(Json::as_str)) {
        ("Agent", Some(kind)) => kind,
        _ => model,
    };
    let (element, own, nested) = model_fields(model);
    let inherited: &[&str] = if element {
        &ELEMENT_DERIVATION_FIELDS
    } else {
        &[]
    };
    let order = inherited.iter().chain(own);
    let mut out = Map::new();
    for key in order {
        if let Some(v) = map.shift_remove(*key) {
            out.insert((*key).to_owned(), v);
        }
    }
    out.extend(std::mem::take(map));
    for (field, holds) in nested {
        let Some(v) = out.get_mut(*field) else {
            continue;
        };
        match (holds, v) {
            (Holds::One(m), v) => pydantic_field_order(v, m),
            (Holds::List(m), Json::Array(items)) => {
                items.iter_mut().for_each(|i| pydantic_field_order(i, m));
            }
            (Holds::Dict(m), Json::Object(items)) => {
                items.values_mut().for_each(|i| pydantic_field_order(i, m));
            }
            _ => {}
        }
    }
    *map = out;
}

/// The `OSError` Python's `open(path)` raises, as the last line of its traceback.
// gate:internal — CLI error text, not part of the binding-consumed surface.
pub fn py_open_error(e: &std::io::Error, path: &str) -> anyhow::Error {
    let (class, text) = py_os_error(e, path);
    anyhow::anyhow!("{class}: {text}")
}

/// The class and `str()` of the `OSError` Python's `open(path)` raises.
fn py_os_error(e: &std::io::Error, path: &str) -> (&'static str, String) {
    let class = match e.kind() {
        std::io::ErrorKind::NotFound => "FileNotFoundError",
        std::io::ErrorKind::PermissionDenied => "PermissionError",
        std::io::ErrorKind::IsADirectory => "IsADirectoryError",
        _ => "OSError",
    };
    let errno = e.raw_os_error().unwrap_or(0);
    let text = e.to_string();
    let reason = text.split(" (os error").next().unwrap_or(&text);
    (
        class,
        format!(
            "[Errno {errno}] {reason}: {}",
            linkml_map_core::pyfmt::py_repr_str(path)
        ),
    )
}

/// The `OSError` of `SchemaView(path)` for a schema file that cannot be read: linkml_runtime
/// opens it by its absolute path (`os.path.abspath`), so that is the path it names.
fn schema_os_error(path: &Path) -> Option<(&'static str, String)> {
    let e = std::fs::read(path).err()?;
    let abs = linkml_map_core::schema::imports::abspath(&path.to_string_lossy());
    Some(py_os_error(&e, &abs))
}

/// [`schema_os_error`] as the error that ends the command.
///
/// # Errors
/// The schema file cannot be read.
// gate:internal — CLI error text, not part of the binding-consumed surface.
pub fn check_schema_readable(path: &Path) -> Result<()> {
    // An `http(s)` URL is fetched, not opened (see `SchemaViewProvider::load_from_path`).
    let location = path.to_string_lossy();
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(());
    }
    match schema_os_error(path) {
        Some((class, text)) => Err(anyhow::anyhow!("{class}: {text}")),
        None => Ok(()),
    }
}

/// `SchemaView(source)` for `derive-schema` and `invert` as far as linkml-runtime's loader
/// goes (`YAMLLoader().load(source, target_class=SchemaDefinition)`): the schema document and
/// its `source_file` (see [`linkml_map_schemaview::read_schema_source`]), for the commands'
/// own schema view (`linkml_map_core::inference::SchemaView`) to read.
///
/// # Errors
/// The exception upstream raises: the document cannot be read, is not YAML linkml-runtime
/// loads, or is not a `SchemaDefinition` it builds.
// gate:internal — CLI error text, not part of the binding-consumed surface.
pub fn read_loadable_schema(source: &str) -> Result<(String, Option<String>)> {
    if linkml_map_core::schema::imports::uri_to_local(source).is_none()
        && !linkml_map_schemaview::is_schema_text(source)
        && !linkml_map_schemaview::is_schema_url(source)
    {
        check_schema_readable(Path::new(source))?;
    }
    let (text, source_file) =
        linkml_map_schemaview::read_schema_source(source).map_err(|e| anyhow::anyhow!(e.0))?;
    // The YAML marks name the stream after the file's base name, `<file>` for a document
    // given in place of a location.
    let name = source_file
        .as_deref()
        .map_or("<file>", |s| s.rsplit('/').next().unwrap_or(s));
    match linkml_map_schemaview::schema_document_error(&text, name) {
        Some(error) => Err(anyhow::anyhow!(error)),
        None => Ok((text, source_file)),
    }
}

/// Load and normalise a transformation spec YAML (map → list for class_derivations), as
/// upstream's model does.
pub fn load_transform_spec(path: &Path) -> Result<TransformationSpecification> {
    load_transform_spec_with(path, false)
}

/// [`load_transform_spec`]; with `rust_extensions`, the spec may also set the port's own
/// fields (see [`linkml_map_core::datamodel::mark_rust_extension_fields`]).
// gate:internal — pipeline entry, not part of the binding-consumed surface.
pub fn load_transform_spec_with(
    path: &Path,
    rust_extensions: bool,
) -> Result<TransformationSpecification> {
    load_transform_specs_with(&[path.to_string_lossy()], rust_extensions)
}

/// Load the `-T` specification files and directories as one spec: upstream's
/// `cli.py::_load_specs`, i.e. `Transformer.load_transformer_specifications` (transformer.py
/// L276-290): [`spec_merge::load_and_merge_specs`], `normalize_spec`, then
/// `TransformationSpecification(**obj)`. Every CLI command that takes `-T` goes through it,
/// so even a single file may be a YAML list of partial specs, and an empty one is a
/// `SpecMergeError`.
///
/// With `rust_extensions`, the spec may also set the port's own fields (see
/// [`linkml_map_core::datamodel::mark_rust_extension_fields`]).
///
/// # Errors
/// A path that does not exist, a merge failure, a file that is not YAML, an ambiguous
/// combination of deprecated fields (`SpecificationError`), or a spec the datamodel rejects.
// gate:internal — pipeline entry, not part of the binding-consumed surface.
pub fn load_transform_specs_with(
    paths: &[impl AsRef<str>],
    rust_extensions: bool,
) -> Result<TransformationSpecification> {
    load_transform_specs_scanned(paths, rust_extensions).map(|(spec, _)| spec)
}

/// [`load_transform_specs_with`], also returning the findings of the deprecated-field scan
/// that upstream's loader keeps as `Transformer.spec_messages` for the CLI pre-flight. They
/// are computed from the merged, not yet normalised, spec, as upstream's are.
///
/// # Errors
/// As [`load_transform_specs_with`].
// gate:internal — CLI pre-flight, not part of the binding-consumed surface.
pub fn load_transform_specs_scanned(
    paths: &[impl AsRef<str>],
    rust_extensions: bool,
) -> Result<(TransformationSpecification, Vec<ValidationMessage>)> {
    let label = paths
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(", ");
    let obj = serde_json::Value::Object(spec_merge::load_and_merge_specs(paths)?);
    spec_from_merged_json(obj, rust_extensions).with_context(|| format!("parsing spec {label}"))
}

/// `normalize_spec(obj)` and `TransformationSpecification(**obj)` of a loaded (merged) spec
/// dict, with the scan's findings.
fn spec_from_merged_json(
    mut obj: serde_json::Value,
    rust_extensions: bool,
) -> Result<(TransformationSpecification, Vec<ValidationMessage>)> {
    linkml_map_core::datamodel::check_keyval_mappings(&obj).map_err(anyhow::Error::msg)?;
    // PARITY: `ReferenceValidator` (spec_normalizer.py L80) checks `publication_date` with
    // `XSDDate`, which raises a `TypeError` for a value that is not a string or date.
    linkml_map_core::datamodel::reference_validate_publication_date(&mut obj)
        .map_err(|e| anyhow::anyhow!("TypeError: {e}"))?;
    // PARITY: and shapes the `Agent` lists, which can raise (see `reference_validate_agents`).
    linkml_map_core::datamodel::reference_validate_agents(&mut obj).map_err(anyhow::Error::msg)?;
    // PARITY: `spec_normalizer.normalize_spec` scans the shaped dict and, unless `silent`,
    // raises `SpecificationError("; ".join(...))` for its errors (spec_normalizer.py L83-86).
    let messages = check_deprecated_fields(&obj);
    let errors: Vec<&str> = messages
        .iter()
        .filter(|m| m.severity == Severity::Error)
        .map(|m| m.message.as_str())
        .collect();
    if !errors.is_empty() {
        anyhow::bail!(
            "linkml_map.transformer.errors.SpecificationError: {}",
            errors.join("; ")
        );
    }
    linkml_map_core::datamodel::normalise_spec_json(&mut obj);
    if rust_extensions {
        linkml_map_core::datamodel::mark_rust_extension_fields(&mut obj);
    }
    let spec = match serde_json::from_value::<TransformationSpecification>(obj.clone()) {
        // PARITY: pydantic rejects some specs serde takes: it parses `publication_date` as a
        // `date` (the port holds a string), and checks the `[None]` `ReferenceValidator` makes
        // of a list field's `null` (see `pydantic_validation_error`).
        Ok(spec) => match (!rust_extensions)
            .then(|| linkml_map_core::datamodel::pydantic_validation_error(&obj))
            .flatten()
        {
            Some(text) => anyhow::bail!("pydantic_core._pydantic_core.ValidationError: {text}"),
            None => spec,
        },
        // PARITY: `TransformationSpecification(**obj)` raises pydantic's `ValidationError`,
        // whose `str` lists every error (see `pydantic_validation_error`). The port's own
        // fields are not in upstream's model, so a spec using them keeps serde's message.
        Err(e) => match (!rust_extensions)
            .then(|| linkml_map_core::datamodel::pydantic_validation_error(&obj))
            .flatten()
        {
            Some(text) => anyhow::bail!("pydantic_core._pydantic_core.ValidationError: {text}"),
            None => {
                return Err(e.into());
            }
        },
    };
    Ok((spec, messages))
}

/// `SchemaView(path)` as upstream's CLI builds it before it loads the specs: the schema file
/// itself is read, its imports only later.
///
/// # Errors
/// The schema file cannot be read or parsed; an import that cannot be loaded is not an error
/// here.
// gate:internal — CLI step ordering, not part of the binding-consumed surface.
pub fn check_schema_file(path: &Path) -> Result<()> {
    match load_schema(path, None) {
        Err(e)
            if !e
                .chain()
                .any(|c| c.is::<linkml_map_schemaview::ImportError>()) =>
        {
            Err(e).with_context(|| format!("loading source schema {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// `cli.py::compile` (L584-588) once the source schema is open: `_load_specs`, the pre-flight
/// check against that schema ([`pre_flight_validate`], findings to stderr), then
/// `tr.derived_specification`, which is what is compiled. Returns it with the source schema,
/// `source_schema_patches` applied as `Transformer._apply_source_schema_patches` applies them
/// to the same `SchemaView`.
///
/// # Errors
/// A spec that cannot be loaded, a schema whose imports cannot be loaded, what pre-flight
/// raises, and a derived specification that cannot be built (raised here, as the property is
/// read again after pre-flight only reported it).
// gate:internal — CLI `compile`, not part of the binding-consumed surface.
pub fn load_derived_specification(
    spec_paths: &[String],
    schema_path: &Path,
) -> Result<(TransformationSpecification, SchemaViewProvider)> {
    let label = spec_paths.join(", ");
    let (spec, messages) = load_transform_specs_scanned(spec_paths, false)
        .with_context(|| format!("loading spec {label}"))?;
    let source = load_schema(schema_path, spec.source_schema_patches.as_ref())
        .with_context(|| format!("loading source schema {}", schema_path.display()))?;
    let derive = || linkml_map_core::normalize::derived_specification(&spec, &source);
    // PARITY: a derived spec the pre-flight built is cached, so its expressions are not
    // parsed (nor their `SyntaxWarning`s printed) again.
    let derived = if pre_flight_validate(&spec, messages, &source, None)? {
        linkml_map_core::expr::pywarn::muted(derive)
    } else {
        derive()
    }?;
    Ok((derived, source))
}

/// `validator._resolve_schema_path` (validator.py L397-445): an explicit path wins; else the
/// spec's `source_file or name` as a path relative to the spec's directory, as given, or a
/// URL. Identifier-style names are not auto-resolved.
///
/// PARITY: `locator` is `spec_value.get("source_file") or spec_value.get("name")`, so an
/// empty `source_file` falls back to `name`, and an empty `name` is still a locator:
/// `base_path / ""` is the spec's directory, which exists (and then fails to load).
///
/// # Errors
/// What `Path.exists()` raises (see [`py_path_exists`]).
fn resolve_schema_path(
    spec_value: Option<&SchemaReference>,
    explicit: Option<&str>,
    base_path: Option<&Path>,
) -> Result<Option<(String, bool)>> {
    if let Some(explicit) = explicit {
        return Ok(Some((explicit.to_owned(), true)));
    }
    let Some(spec_value) = spec_value else {
        return Ok(None);
    };
    let Some(locator) = spec_value
        .source_file
        .as_deref()
        .filter(|f| !f.is_empty())
        .or(spec_value.name.as_deref())
    else {
        return Ok(None);
    };
    if let Some(base) = base_path {
        // `str(base_path / locator)`.
        let candidate = base.join(locator);
        if py_path_exists(&candidate)? {
            return Ok(Some((spec_merge::py_path_str(&candidate), false)));
        }
    }
    if py_path_exists(Path::new(locator))? || locator.contains("://") {
        return Ok(Some((locator.to_owned(), false)));
    }
    Ok(None)
}

/// `pathlib.Path.exists()` (Python 3.12 `pathlib.py`): `False` when `stat` fails with
/// `ENOENT`, `ENOTDIR`, `EBADF` or `ELOOP` (`_ignore_error`), or the path holds a NUL
/// (`ValueError`); any other `OSError` (a name too long, a directory that cannot be searched)
/// is raised.
///
/// # Errors
/// That `OSError`, as the last line of its traceback.
fn py_path_exists(path: &Path) -> Result<bool> {
    match std::fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(e) => match e.raw_os_error() {
            None => Ok(false),
            // ENOENT, EBADF, ENOTDIR, ELOOP (Linux numbering).
            Some(2 | 9 | 20 | 40) => Ok(false),
            Some(_) => Err(py_open_error(&e, &spec_merge::py_path_str(path))),
        },
    }
}

/// `validator._resolve_schemaview`: load the schema, recording a failure as an error
/// (explicit path) or a warning (auto-detected), labelled `label`.
///
/// # Errors
/// An [`ImportError`](linkml_map_schemaview::ImportError), which upstream raises later,
/// outside the `try`: `SchemaView(path)` reads only the root file, and the imports are loaded
/// the first time the closure is read.
// gate:internal — CLI pre-flight and `validate-spec`, not part of the binding-consumed surface.
pub fn resolve_schemaview(
    spec_value: Option<&SchemaReference>,
    explicit: Option<&str>,
    base_path: Option<&Path>,
    label: &str,
    messages: &mut Vec<ValidationMessage>,
) -> Result<Option<SchemaViewProvider>> {
    let Some((path, explicit_provided)) =
        resolve_schema_path(spec_value, explicit, base_path)?.filter(|(path, _)| !path.is_empty())
    else {
        return Ok(None);
    };
    // PARITY: the message is `str(exc)`; for a file that cannot be read, the `OSError`'s.
    if !path.contains("://")
        && !linkml_map_schemaview::is_schema_text(&path)
        && let Some((_, text)) = schema_os_error(Path::new(&path))
    {
        messages.push(ValidationMessage::new(
            if explicit_provided {
                Severity::Error
            } else {
                Severity::Warning
            },
            label,
            format!(
                "Could not load {} '{path}': {text}",
                label.replace('_', " ")
            ),
        ));
        return Ok(None);
    }
    match SchemaViewProvider::load_from_path(Path::new(&path)) {
        Ok(sv) => Ok(Some(sv)),
        Err(exc)
            if exc
                .downcast_ref::<linkml_map_schemaview::ImportError>()
                .is_some() =>
        {
            Err(exc)
        }
        Err(exc) => {
            // PARITY: the finding quotes `str(exc)`; a YAML error is PyYAML's own exception.
            messages.push(ValidationMessage::new(
                if explicit_provided {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                label,
                format!(
                    "Could not load {} '{path}': {}",
                    label.replace('_', " "),
                    schema_load_exc_str(&exc)
                ),
            ));
            Ok(None)
        }
    }
}

/// `str(exc)` of a schema that could not be loaded: an exception of upstream's own (a YAML
/// error, a `SchemaDefinition` that cannot be built) is printed as Python prints it.
fn schema_load_exc_str(exc: &anyhow::Error) -> String {
    let root = exc.root_cause();
    if let Some(e) = root.downcast_ref::<linkml_map_schemaview::SchemaPyError>() {
        return linkml_map_schemaview::py_exception_str(&e.0).to_owned();
    }
    if let Some(e) = root.downcast_ref::<linkml_map_schemaview::SchemaYamlError>() {
        return linkml_map_schemaview::py_exception_str(&e.0).to_owned();
    }
    exc.to_string()
}

/// Upstream's `cli.py::_pre_flight_validate` (L253-308) for `map-data`: print every finding
/// of the static spec checks to stderr, as `path: [severity] message`.
///
/// The findings are the load-time scan's (`spec_messages`), then a failure of the derived
/// specification, then the semantic validator's over the derived specification (the spec as
/// loaded when deriving it failed), against the loaded source and target schemas. They do not
/// gate the run: strictness is the validator's default whatever `--strict` says.
///
/// # Errors
/// An exception upstream does not catch here: deriving the specification fails with anything
/// but a `ValueError` or `SyntaxError` (a `KeyError` for an `is_a` naming no class
/// derivation), or the validator reads a class whose ancestry names a class the schema lacks.
/// Returns whether the derived specification was built (upstream then caches it).
fn pre_flight_validate(
    spec: &TransformationSpecification,
    mut messages: Vec<ValidationMessage>,
    source: &dyn SchemaProvider,
    target: Option<&dyn SchemaProvider>,
) -> Result<bool> {
    // `_pre_flight_validate` imports `linkml_map.validator` (cli.py L274).
    linkml_map_schemaview::note_rawloader_imported();
    let derived = match linkml_map_core::normalize::derived_specification(spec, source) {
        Ok(derived) => Some(derived),
        Err(err)
            if matches!(
                err.py_class().as_deref(),
                None | Some("ValueError" | "SyntaxError" | "IndentationError" | "TabError")
            ) =>
        {
            messages.push(ValidationMessage::new(
                Severity::Error,
                "",
                err.py_message(),
            ));
            None
        }
        Err(err) => return Err(err.into()),
    };
    let spec = derived.as_ref().unwrap_or(spec);
    // PARITY: with no `target_schemaview` (no `--target-schema`), `validate_spec_semantics`
    // resolves the spec's own `target_schema` (relative to the working directory: no
    // `spec_base_path`); one it cannot load is a warning.
    let auto_target = match target {
        Some(_) => None,
        None => resolve_schemaview(
            spec.target_schema.as_ref(),
            None,
            None,
            "target_schema",
            &mut messages,
        )?,
    };
    let target = target.or(auto_target.as_ref().map(|p| p as &dyn SchemaProvider));
    messages.extend(validate_spec_semantics(spec, Some(source), target, false)?);
    for message in &messages {
        eprintln!("{message}");
    }
    Ok(derived.is_some())
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use linkml_map_core::value::Value;
    use linkml_map_io::{Format, write_vec};
    use std::collections::HashMap;

    // ── Helpers ───────────────────────────────────────────────────────────────

    fn measurements_fixture_dir() -> std::path::PathBuf {
        // Relative to workspace root: tests/examples/measurements/
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        std::path::PathBuf::from(&manifest)
            .parent() // crates/
            .unwrap()
            .parent() // workspace root
            .unwrap()
            .join("tests/examples/measurements")
    }

    fn make_map_val(pairs: &[(&str, Value)]) -> Value {
        // Build via serde_json round-trip using the Value's own serde impl
        let obj = serde_json::Value::Object(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), serde_json::to_value(v).unwrap()))
                .collect(),
        );
        serde_json::from_value(obj).unwrap()
    }

    // ── E2E test: measurements PASSing fixture ────────────────────────────────

    /// End-to-end pipeline over the measurements/PersonQuantityValue-001 fixture.
    /// This fixture PASS in the conformance report.
    #[tokio::test]
    async fn test_pipeline_e2e_measurements_001() {
        let fixture = measurements_fixture_dir();
        let tmp = tempfile::tempdir().unwrap();
        let out_path = tmp.path().join("out.jsonl");

        let cfg = PipelineConfig {
            source_path: fixture
                .join("data/PersonQuantityValue-001.yaml")
                .to_str()
                .unwrap()
                .to_owned(),
            source_format: Some(Format::Yaml),
            schema_path: fixture
                .join("source/quantity_value.yaml")
                .to_str()
                .unwrap()
                .to_owned(),
            target_schema_path: Some(
                fixture
                    .join("target/quantity_value_flat.yaml")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ),
            spec_paths: vec![
                fixture
                    .join("transform/qv-to-scalar.transform.yaml")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ],
            emit_spec: None,
            out_path: out_path.to_str().unwrap().to_owned(),
            out_format: Some(Format::Jsonl),
            source_class: Some("Person".to_owned()),
            workers: 2,
            ordered: true,
            channel_depth: 64,
            write_options: Default::default(),
            strict: false,
            unrestricted_eval: false,
            rust_extensions: false,
            entity: None,
        };

        let stats = run_pipeline(cfg).await.expect("pipeline failed");

        assert_eq!(stats.rows_in, 1, "expected 1 row in");
        assert_eq!(stats.rows_out, 1, "expected 1 row out");

        // Read the output and verify it matches expected
        let loaded = linkml_map_io::load_all(&out_path, Format::Jsonl)
            .await
            .unwrap();
        assert_eq!(loaded.len(), 1);

        // Expected: {id: "P:1", height_in_cm: 172.0}
        if let Value::Map(m) = &loaded[0] {
            assert_eq!(m.get("id"), Some(&Value::Str("P:1".into())));
            // height_in_cm should be 172.0 (float or int depending on parsing)
            let h = m.get("height_in_cm").expect("height_in_cm missing");
            match h {
                Value::Float(f) => assert!((f - 172.0).abs() < 0.001),
                Value::Int(i) => assert_eq!(*i, 172),
                other => panic!("unexpected height_in_cm type: {other:?}"),
            }
        } else {
            panic!("expected Map, got {:?}", loaded[0]);
        }
    }

    // ── Implicit-join synthesis is wired into the real load path ──────────────

    /// Minimal LinkML source schema with two tables sharing a non-identifier
    /// `subject_id` column, so an implicit `{Reading.score}` reference can be
    /// keyed on `subject_id`.
    fn write_join_schema(dir: &std::path::Path) -> std::path::PathBuf {
        let p = dir.join("schema.yaml");
        std::fs::write(
            &p,
            r#"id: https://example.org/join-test
name: join_test
prefixes:
  linkml: https://w3id.org/linkml/
default_range: string
imports:
  - linkml:types
classes:
  Measurement:
    attributes:
      id:
        identifier: true
      subject_id: {}
      method: {}
  Reading:
    attributes:
      id:
        identifier: true
      subject_id: {}
      score:
        range: float
"#,
        )
        .unwrap();
        p
    }

    /// `CompiledPlan::load` — the shared CLI/pipeline build-once entry — runs
    /// implicit-join synthesis, so an implicit `{Reading.score}` expression
    /// reference is rewritten into an explicit join on the hosting class
    /// derivation. Proves `synthesize_implicit_joins` is wired into the real
    /// path a CLI/pipeline user hits, not just reachable from its own unit test.
    #[test]
    fn compiled_plan_load_synthesizes_implicit_expr_join() {
        let tmp = tempfile::tempdir().unwrap();
        let schema = write_join_schema(tmp.path());
        let spec = tmp.path().join("spec.yaml");
        std::fs::write(
            &spec,
            r#"id: https://example.org/join-transform
title: implicit expr join
class_derivations:
  Result:
    populated_from: Measurement
    slot_derivations:
      id:
        populated_from: id
      reading_score:
        expr: "{Reading.score}"
"#,
        )
        .unwrap();

        let plan = CompiledPlan::load(&spec, &schema, Some(&schema), Some("Measurement"))
            .expect("plan load (with join synthesis) failed");

        let cd = &plan.spec.class_derivations.as_ref().unwrap()[0];
        let join = cd
            .joins
            .as_ref()
            .expect("synthesis should have added a joins block")
            .get("Reading")
            .expect("synthesis should have added a Reading join");
        assert_eq!(join.join_on.as_deref(), Some("subject_id"));
    }

    /// A cross-table reference in a TOP-LEVEL `slot_derivations` entry has no
    /// class_derivation to host a join, so synthesis fails loud. Proves the
    /// reject path — the reason the top-level `slot_derivations` field was added
    /// — runs through the real `CompiledPlan::load` entry, surfacing as a hard
    /// load error instead of a silent null at runtime.
    #[test]
    fn compiled_plan_load_rejects_unhostable_cross_table_ref() {
        let tmp = tempfile::tempdir().unwrap();
        let schema = write_join_schema(tmp.path());
        let spec = tmp.path().join("spec.yaml");
        std::fs::write(
            &spec,
            r#"id: https://example.org/unhostable-transform
title: unhostable top-level slot
slot_derivations:
  bad:
    expr: "{Reading.score}"
class_derivations:
  Result:
    populated_from: Measurement
    slot_derivations:
      id:
        populated_from: id
"#,
        )
        .unwrap();

        let err = match CompiledPlan::load(&spec, &schema, Some(&schema), Some("Measurement")) {
            Ok(_) => panic!("unhostable cross-table ref should fail loud at load"),
            Err(e) => e,
        };
        let full = format!("{err:#}");
        assert!(
            full.contains("only class_derivations can host joins"),
            "expected unhostable-join error, got: {full}"
        );
    }

    // ── Directory-mode join RESOLVES end-to-end (not just declared) ───────────

    /// Minimal target schema defining the `Result` class the join spec derives:
    /// `id` (identifier) + `reading_score` (float, populated from the joined
    /// `Reading` table).
    fn write_join_target_schema(dir: &std::path::Path) -> std::path::PathBuf {
        let p = dir.join("target.yaml");
        std::fs::write(
            &p,
            r#"id: https://example.org/join-target
name: join_target
prefixes:
  linkml: https://w3id.org/linkml/
default_range: string
imports:
  - linkml:types
classes:
  Result:
    attributes:
      id:
        identifier: true
      reading_score:
        range: float
"#,
        )
        .unwrap();
        p
    }

    /// End-to-end proof that an implicit-join-via-expression spec run through the
    /// REAL `run_pipeline` (directory-source mode) produces output whose joined
    /// value is actually populated — not null.
    ///
    /// This is the gap the prior pass left: synthesis *declares* the join, but
    /// nothing in the production pipeline loaded the joined table's data or
    /// attached a `LookupIndex`, so `{Reading.score}` silently resolved to null.
    /// Directory mode loads `Reading.jsonl` into the index and the reference
    /// resolves.
    #[tokio::test]
    async fn test_pipeline_directory_join_resolves_value() {
        let tmp = tempfile::tempdir().unwrap();
        let schema = write_join_schema(tmp.path());
        let target = write_join_target_schema(tmp.path());

        // Implicit cross-table reference: reading_score := {Reading.score}.
        // Measurement and Reading share the non-identifier `subject_id` column,
        // so synthesis infers a join keyed on subject_id.
        let spec = tmp.path().join("spec.yaml");
        std::fs::write(
            &spec,
            r#"id: https://example.org/join-transform
title: implicit expr join
class_derivations:
  Result:
    populated_from: Measurement
    slot_derivations:
      id:
        populated_from: id
      reading_score:
        expr: "{Reading.score}"
"#,
        )
        .unwrap();

        // Directory of source tables, matched by filename stem to class name.
        let data_dir = tmp.path().join("data");
        std::fs::create_dir(&data_dir).unwrap();
        std::fs::write(
            data_dir.join("Measurement.jsonl"),
            "{\"id\":\"M:1\",\"subject_id\":\"S:1\",\"method\":\"m1\"}\n",
        )
        .unwrap();
        std::fs::write(
            data_dir.join("Reading.jsonl"),
            "{\"id\":\"R:1\",\"subject_id\":\"S:1\",\"score\":9.5}\n",
        )
        .unwrap();

        let out_path = tmp.path().join("out.jsonl");
        let cfg = PipelineConfig {
            // Source path is the DIRECTORY — triggers multi-table mode.
            source_path: data_dir.to_str().unwrap().to_owned(),
            source_format: None,
            schema_path: schema.to_str().unwrap().to_owned(),
            target_schema_path: Some(target.to_str().unwrap().to_owned()),
            spec_paths: vec![spec.to_str().unwrap().to_owned()],
            emit_spec: None,
            out_path: out_path.to_str().unwrap().to_owned(),
            out_format: Some(Format::Jsonl),
            source_class: Some("Measurement".to_owned()),
            workers: 2,
            ordered: true,
            channel_depth: 64,
            write_options: Default::default(),
            strict: false,
            unrestricted_eval: false,
            // `.jsonl` tables are the port's extension.
            rust_extensions: true,
            entity: None,
        };

        let stats = run_pipeline(cfg)
            .await
            .expect("directory-mode pipeline failed");
        assert_eq!(stats.rows_in, 1, "expected 1 primary (Measurement) row in");
        assert_eq!(stats.rows_out, 1, "expected 1 row out");

        let loaded = linkml_map_io::load_all(&out_path, Format::Jsonl)
            .await
            .unwrap();
        assert_eq!(loaded.len(), 1);

        let m = match &loaded[0] {
            Value::Map(m) => m,
            other => panic!("expected Map, got {other:?}"),
        };
        assert_eq!(m.get("id"), Some(&Value::Str("M:1".into())));

        // The whole point: the joined value is populated, NOT null.
        let score = m
            .get("reading_score")
            .expect("reading_score missing from output");
        assert_ne!(
            score,
            &Value::Null,
            "joined value must resolve, not collapse to null: {loaded:?}"
        );
        match score {
            Value::Float(f) => assert!((f - 9.5).abs() < 1e-9, "reading_score = {f}, want 9.5"),
            Value::Int(i) => assert_eq!(*i, 9, "reading_score = {i}, want 9.5"),
            other => panic!("unexpected reading_score type: {other:?}"),
        }
    }

    /// The SAME implicit-join spec run against a single FILE (not a directory)
    /// builds no `LookupIndex` — single-file mode is untouched by directory mode.
    /// With the `Reading` alias unbound, the engine's existing unknown-root guard
    /// makes the `{Reading.score}` expression fail loud rather than silently
    /// null. This is pre-existing engine behavior (unchanged by this crate's
    /// work); the test pins it as the backward-compat contract: single-file mode
    /// neither scans a directory nor resolves cross-table joins.
    #[tokio::test]
    async fn test_pipeline_single_file_join_is_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let schema = write_join_schema(tmp.path());
        let target = write_join_target_schema(tmp.path());
        let spec = tmp.path().join("spec.yaml");
        std::fs::write(
            &spec,
            r#"id: https://example.org/join-transform
title: implicit expr join
class_derivations:
  Result:
    populated_from: Measurement
    slot_derivations:
      id:
        populated_from: id
      reading_score:
        expr: "{Reading.score}"
"#,
        )
        .unwrap();

        // Single FILE source (not a directory) → no LookupIndex is built.
        let src = tmp.path().join("Measurement.jsonl");
        std::fs::write(
            &src,
            "{\"id\":\"M:1\",\"subject_id\":\"S:1\",\"method\":\"m1\"}\n",
        )
        .unwrap();

        let out_path = tmp.path().join("out.jsonl");
        let cfg = PipelineConfig {
            source_path: src.to_str().unwrap().to_owned(),
            source_format: Some(Format::Jsonl),
            schema_path: schema.to_str().unwrap().to_owned(),
            target_schema_path: Some(target.to_str().unwrap().to_owned()),
            spec_paths: vec![spec.to_str().unwrap().to_owned()],
            emit_spec: None,
            out_path: out_path.to_str().unwrap().to_owned(),
            out_format: Some(Format::Jsonl),
            source_class: Some("Measurement".to_owned()),
            workers: 2,
            ordered: true,
            channel_depth: 64,
            write_options: Default::default(),
            strict: false,
            unrestricted_eval: false,
            rust_extensions: false,
            entity: None,
        };

        // No directory ⇒ no lookup index ⇒ the unbound join reference surfaces as
        // a hard transform error (the row fails, so run_pipeline returns Err).
        let err = run_pipeline(cfg)
            .await
            .expect_err("single-file join without data should not silently succeed");
        // Single-object input reads through the object index, which stops at the first failed
        // row (fail-fast), with upstream's `ValueError` from `_resolve_joined_row`.
        let full = format!("{err:#}");
        assert!(
            full.contains("transform error at row 0")
                && full.contains("lookup_index has not been initialized"),
            "expected a transform failure in single-file join mode, got: {full}"
        );
    }

    // ── Concurrency test: 1000+ rows ──────────────────────────────────────────

    /// Synthesize 1000 rows and run through the pipeline at workers=4.
    /// Verifies rows_out == rows_in and all IDs are present.
    #[tokio::test]
    async fn test_pipeline_concurrent_1000_rows() {
        let fixture = measurements_fixture_dir();
        let tmp = tempfile::tempdir().unwrap();

        // Build 1000 source rows: {id: "P:N", height: {value: N.0, unit: cm}}
        let rows: Vec<Value> = (0..1000)
            .map(|i| {
                // Nested map for height
                let height = make_map_val(&[
                    ("value", Value::Float(150.0 + i as f64)),
                    ("unit", Value::Str("cm".into())),
                ]);
                make_map_val(&[("id", Value::Str(format!("P:{i}"))), ("height", height)])
            })
            .collect();

        let src_path = tmp.path().join("source.jsonl");
        write_vec(&src_path, Format::Jsonl, rows.clone())
            .await
            .unwrap();

        let out_path = tmp.path().join("out.jsonl");

        let cfg = PipelineConfig {
            source_path: src_path.to_str().unwrap().to_owned(),
            source_format: Some(Format::Jsonl),
            schema_path: fixture
                .join("source/quantity_value.yaml")
                .to_str()
                .unwrap()
                .to_owned(),
            target_schema_path: Some(
                fixture
                    .join("target/quantity_value_flat.yaml")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ),
            spec_paths: vec![
                fixture
                    .join("transform/qv-to-scalar.transform.yaml")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ],
            emit_spec: None,
            out_path: out_path.to_str().unwrap().to_owned(),
            out_format: Some(Format::Jsonl),
            source_class: Some("Person".to_owned()),
            workers: 4,
            ordered: true,
            channel_depth: 256,
            write_options: Default::default(),
            strict: false,
            unrestricted_eval: false,
            rust_extensions: false,
            entity: None,
        };

        let stats = run_pipeline(cfg).await.expect("pipeline failed");

        assert_eq!(stats.rows_in, 1000, "rows_in mismatch");
        assert_eq!(stats.rows_out, 1000, "rows_out mismatch");

        // Read back and verify all IDs present
        let loaded = linkml_map_io::load_all(&out_path, Format::Jsonl)
            .await
            .unwrap();
        assert_eq!(loaded.len(), 1000);

        let mut seen_ids: HashMap<String, bool> = HashMap::new();
        for row in &loaded {
            if let Value::Map(m) = row
                && let Some(Value::Str(id)) = m.get("id")
            {
                seen_ids.insert(id.clone(), true);
            }
        }
        assert_eq!(seen_ids.len(), 1000, "not all IDs present in output");

        // Verify content: id P:0 → height_in_cm = 150.0
        let first = loaded
            .iter()
            .find(|v| {
                if let Value::Map(m) = v {
                    m.get("id") == Some(&Value::Str("P:0".into()))
                } else {
                    false
                }
            })
            .expect("P:0 not found");

        if let Value::Map(m) = first {
            let h = m.get("height_in_cm").expect("height_in_cm missing");
            match h {
                Value::Float(f) => assert!((f - 150.0).abs() < 0.001),
                Value::Int(i) => assert_eq!(*i, 150),
                other => panic!("unexpected type: {other:?}"),
            }
        }
    }

    // ── Single-object input reads through upstream's index ─────────────────────

    const PERSON_SCHEMA: &str = "id: https://example.org/src
name: src
prefixes: {linkml: https://w3id.org/linkml/, ex: https://example.org/}
default_prefix: ex
imports: [linkml:types]
classes:
  Person:
    tree_root: true
    attributes:
      id: {range: string, identifier: true}
      name: {range: string}
";

    /// Run `spec` over the single `Person` `{id: A, name: ann}` (YAML in, YAML out).
    async fn run_on_one_person(spec: &str, unrestricted_eval: bool) -> Result<String> {
        let tmp = tempfile::tempdir().unwrap();
        let path = |name: &str, text: &str| {
            let p = tmp.path().join(name);
            std::fs::write(&p, text).unwrap();
            p.to_str().unwrap().to_owned()
        };
        let out_path = tmp.path().join("out.yaml");
        let cfg = PipelineConfig {
            source_path: path("data.yaml", "id: A\nname: ann\n"),
            source_format: Some(Format::Yaml),
            schema_path: path("schema.yaml", PERSON_SCHEMA),
            target_schema_path: None,
            spec_paths: vec![path("spec.yaml", spec)],
            emit_spec: None,
            out_path: out_path.to_str().unwrap().to_owned(),
            out_format: Some(Format::Yaml),
            source_class: Some("Person".to_owned()),
            workers: 1,
            ordered: true,
            channel_depth: 64,
            write_options: Default::default(),
            strict: false,
            unrestricted_eval,
            rust_extensions: false,
            entity: None,
        };
        run_pipeline(cfg).await?;
        Ok(std::fs::read_to_string(&out_path).unwrap())
    }

    // PARITY: `cli.py::_map_data_single` indexes the input, so `src` of a statement block is the
    // row's `ProxyObject`, even when no slot of the schema is a reference.
    #[tokio::test]
    async fn single_object_src_is_a_proxy() {
        let spec = "class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      x: {expr: 'target = str(src)'}
";
        let out = run_on_one_person(spec, true).await.unwrap();
        assert_eq!(out, "x: 'ProxyFor: {''id'': ''A'', ''name'': ''ann''}'\n");
    }

    // PARITY: `inference.py::induce_missing_values` (run by `derived_specification`) raises for
    // a bare slot derivation the source class lacks, before any row (corpus case 008987290990).
    #[tokio::test]
    async fn bare_slot_the_source_class_lacks_fails_the_spec() {
        let spec = "class_derivations:
  Agent:
    populated_from: Person
    slot_derivations:
      src_0: {}
";
        let err = run_on_one_person(spec, false).await.unwrap_err();
        assert_eq!(
            err.root_cause().to_string(),
            "ValueError: No such slot src_0 as an attribute of Person ancestors or as a slot \
             definition in the schema"
        );
    }

    // ── FK pipeline: flattening golden fixture ─────────────────────────────────

    fn flattening_fixture_dir() -> std::path::PathBuf {
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        std::path::PathBuf::from(&manifest)
            .parent() // crates/
            .unwrap()
            .parent() // workspace root
            .unwrap()
            .join("tests/examples/flattening")
    }

    /// Run the flattening/MappingSet-001 fixture through `run_pipeline` (FK mode)
    /// and assert the output matches the golden expected output.
    ///
    /// This fixture PASSES via `map_container` in the conformance runner.
    /// The pipeline should produce the same result via the FK buffering path.
    #[tokio::test]
    async fn test_pipeline_fk_flattening_golden() {
        let fixture = flattening_fixture_dir();
        let tmp = tempfile::tempdir().unwrap();
        let out_path = tmp.path().join("out.yaml");

        let cfg = PipelineConfig {
            source_path: fixture
                .join("data/MappingSet-001.yaml")
                .to_str()
                .unwrap()
                .to_owned(),
            source_format: Some(Format::Yaml),
            schema_path: fixture
                .join("source/normalized.yaml")
                .to_str()
                .unwrap()
                .to_owned(),
            target_schema_path: Some(
                fixture
                    .join("target/denormalized.yaml")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ),
            spec_paths: vec![
                fixture
                    .join("transform/denormalize.transform.yaml")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ],
            emit_spec: None,
            out_path: out_path.to_str().unwrap().to_owned(),
            out_format: Some(Format::Yaml),
            source_class: Some("MappingSet".to_owned()),
            workers: 2,
            ordered: true,
            channel_depth: 64,
            write_options: Default::default(),
            strict: false,
            unrestricted_eval: false,
            rust_extensions: false,
            entity: None,
        };

        // Verify the plan detects FK need.
        let plan = CompiledPlan::load(
            std::path::Path::new(&cfg.spec_paths[0]),
            std::path::Path::new(&cfg.schema_path),
            cfg.target_schema_path.as_deref().map(std::path::Path::new),
            cfg.source_class.as_deref(),
        )
        .expect("plan load failed");
        assert!(
            plan.requires_object_index(),
            "flattening spec should require FK index"
        );

        let stats = run_pipeline(cfg).await.expect("FK pipeline failed");
        assert_eq!(stats.rows_in, 1, "expected 1 container row in");
        assert_eq!(stats.rows_out, 1, "expected 1 container row out");

        // Read the output back and compare against golden.
        let output_rows = linkml_map_io::load_all(&out_path, Format::Yaml)
            .await
            .expect("reading output failed");
        assert_eq!(output_rows.len(), 1, "expected 1 output row");

        let output_text =
            std::fs::read_to_string(&out_path).expect("reading raw YAML output failed");
        let output_yaml: serde_json::Value =
            serde_yaml_ng::from_str(&output_text).expect("parsing raw YAML output failed");
        assert!(
            output_yaml.is_object(),
            "single transformed container should serialize as a top-level YAML object"
        );

        let expected_path = fixture.join("output/MappingSet-001.transformed.yaml");
        let expected_text =
            std::fs::read_to_string(&expected_path).expect("reading golden YAML output failed");
        let expected_yaml: serde_json::Value =
            serde_yaml_ng::from_str(&expected_text).expect("parsing golden YAML output failed");
        assert_eq!(
            output_yaml, expected_yaml,
            "raw YAML object shape should match the golden fixture"
        );

        // The output should be a MappingSet with a mappings list.
        let out_map = match &output_rows[0] {
            Value::Map(m) => m,
            other => panic!("expected Map, got {:?}", other),
        };

        let mappings = out_map.get("mappings").expect("output has no 'mappings'");
        let mapping_list = match mappings {
            Value::List(l) => l,
            other => panic!("'mappings' should be a List, got {:?}", other),
        };
        assert_eq!(mapping_list.len(), 1, "expected 1 mapping in output");

        let m = match &mapping_list[0] {
            Value::Map(m) => m,
            other => panic!("mapping should be a Map, got {:?}", other),
        };

        // Verify FK-resolved fields are present and correct.
        assert_eq!(
            m.get("subject_id"),
            Some(&Value::Str("X:1".into())),
            "subject_id mismatch"
        );
        assert_eq!(
            m.get("subject_name"),
            Some(&Value::Str("x1".into())),
            "subject_name mismatch — FK not resolved"
        );
        assert_eq!(
            m.get("object_id"),
            Some(&Value::Str("Y:1".into())),
            "object_id mismatch"
        );
        assert_eq!(
            m.get("object_name"),
            Some(&Value::Str("y1".into())),
            "object_name mismatch — FK not resolved"
        );
        assert_eq!(
            m.get("predicate_id"),
            Some(&Value::Str("P:1".into())),
            "predicate_id mismatch"
        );
    }

    /// Parallel FK test: synthesize N entity objects + M mappings, run
    /// through the FK pipeline at workers=4, assert all rows resolve their
    /// FKs and rows_out is correct.
    ///
    /// Note: we use the engine directly (not run_pipeline) because run_pipeline
    /// reads from a file and the synthetic FK container is built in memory.
    /// This tests Arc<ObjectIndex> sharing across parallel workers.
    #[tokio::test]
    async fn test_pipeline_fk_parallel_resolution() {
        use indexmap::IndexMap;
        use linkml_map_core::{
            datamodel::{ClassDerivation, SlotDerivation, TransformationSpecification},
            engine::{CompiledExprs, ObjectIndex},
            schema::{ClassDef, InMemorySchemaBuilder, RangeKind, SlotDef},
        };

        // ── Build a schema: Container { mappings: [Mapping], entities: {Entity} }
        //                               Mapping { subject: Entity, predicate: string }
        //                               Entity  { id: string (identifier), name: string }
        let schema = InMemorySchemaBuilder::new()
            .add_type("string")
            .add_class(ClassDef {
                name: "Container".into(),
                tree_root: true,
                is_a: None,
                mixins: vec![],
            })
            .add_slot(
                "Container",
                SlotDef {
                    name: "mappings".into(),
                    range: RangeKind::Class("Mapping".into()),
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
            .add_slot(
                "Container",
                SlotDef {
                    name: "entities".into(),
                    range: RangeKind::Class("Entity".into()),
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
                name: "Mapping".into(),
                tree_root: false,
                is_a: None,
                mixins: vec![],
            })
            .add_slot(
                "Mapping",
                SlotDef {
                    name: "subject".into(),
                    range: RangeKind::Class("Entity".into()),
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
                "Mapping",
                SlotDef {
                    name: "predicate".into(),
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
            .add_class(ClassDef {
                name: "Entity".into(),
                tree_root: false,
                is_a: None,
                mixins: vec![],
            })
            .add_slot(
                "Entity",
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
                "Entity",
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
            .build();

        // ── Build spec: Container→Container, Mapping→FlatMapping (subject.id, subject.name)
        let mut container_slots: IndexMap<String, SlotDerivation> = IndexMap::new();
        container_slots.insert(
            "mappings".into(),
            SlotDerivation {
                name: "mappings".into(),
                populated_from: Some("mappings".into()),
                ..Default::default()
            },
        );

        let mut mapping_slots: IndexMap<String, SlotDerivation> = IndexMap::new();
        mapping_slots.insert(
            "subject_id".into(),
            SlotDerivation {
                name: "subject_id".into(),
                expr: Some("subject.id".into()),
                ..Default::default()
            },
        );
        mapping_slots.insert(
            "subject_name".into(),
            SlotDerivation {
                name: "subject_name".into(),
                expr: Some("subject.name".into()),
                ..Default::default()
            },
        );
        mapping_slots.insert(
            "predicate_id".into(),
            SlotDerivation {
                name: "predicate_id".into(),
                populated_from: Some("predicate".into()),
                ..Default::default()
            },
        );

        let spec = TransformationSpecification {
            class_derivations: Some(vec![
                ClassDerivation {
                    name: "Container".into(),
                    populated_from: Some("Container".into()),
                    slot_derivations: Some(container_slots),
                    ..Default::default()
                },
                ClassDerivation {
                    name: "Mapping".into(),
                    populated_from: Some("Mapping".into()),
                    slot_derivations: Some(mapping_slots),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        };

        let compiled_exprs = CompiledExprs::build(&spec).expect("compile exprs");

        // ── Synthesize N=20 Entity objects + M=50 Mapping rows
        const N_ENTITIES: usize = 20;
        const M_MAPPINGS: usize = 50;

        // Build entity dict: { "E:0": {name: "entity_0"}, ... }
        let entities_json: serde_json::Value = {
            let mut obj = serde_json::Map::new();
            for i in 0..N_ENTITIES {
                let key = format!("E:{i}");
                obj.insert(key, serde_json::json!({ "name": format!("entity_{i}") }));
            }
            serde_json::Value::Object(obj)
        };

        // Build mapping list: [{ subject: "E:i%N", predicate: "P:j" }, ...]
        let mappings_json: serde_json::Value = serde_json::Value::Array(
            (0..M_MAPPINGS)
                .map(|j| {
                    serde_json::json!({
                        "subject": format!("E:{}", j % N_ENTITIES),
                        "predicate": format!("P:{j}"),
                    })
                })
                .collect(),
        );

        // The container holds both collections.
        let container_json = serde_json::json!({
            "mappings": mappings_json,
            "entities": entities_json,
        });
        let container: Value = serde_json::from_value(container_json).unwrap();

        // Build the ObjectIndex ONCE from the container.
        let index = Arc::new(ObjectIndex::build(
            &container,
            Some("Container"),
            Some(&schema as &dyn linkml_map_core::schema::SchemaProvider),
        ));
        assert_eq!(index.len(), N_ENTITIES, "index should hold all entities");

        // Fan out: 4 parallel workers each sharing Arc<ObjectIndex> + Arc<spec>.
        let spec = Arc::new(spec);
        let compiled_exprs = Arc::new(compiled_exprs);
        let schema = Arc::new(schema);

        // Simulate M mapping rows through the engine with the shared index.
        let mappings = match &container {
            Value::Map(m) => match m.get("mappings") {
                Some(Value::List(l)) => l.clone(),
                _ => panic!("expected mappings list"),
            },
            _ => panic!("expected container map"),
        };

        let results: Vec<Value> = {
            use rayon::prelude::*;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(4)
                .build()
                .unwrap();
            pool.install(|| {
                mappings
                    .par_iter()
                    .map(|row| {
                        use linkml_map_core::engine::ObjectTransformer;
                        use linkml_map_core::schema::SchemaProvider;
                        let engine = ObjectTransformer::new_borrowed(
                            &spec,
                            Some(schema.as_ref() as &dyn SchemaProvider),
                            None,
                        )
                        .with_compiled_exprs(&compiled_exprs);
                        engine
                            .map_object_with_index(row, Some("Mapping"), &index)
                            .expect("transform failed")
                    })
                    .collect()
            })
        };

        assert_eq!(results.len(), M_MAPPINGS, "all mappings should transform");

        // Verify FK resolution: each result should have subject_id + subject_name.
        for (j, result) in results.iter().enumerate() {
            let m = match result {
                Value::Map(m) => m,
                other => panic!("expected Map at row {j}, got {other:?}"),
            };
            let expected_entity_idx = j % N_ENTITIES;
            let expected_subject_id = format!("E:{expected_entity_idx}");
            let expected_subject_name = format!("entity_{expected_entity_idx}");

            assert_eq!(
                m.get("subject_id"),
                Some(&Value::Str(expected_subject_id.clone())),
                "FK subject_id mismatch at row {j}"
            );
            assert_eq!(
                m.get("subject_name"),
                Some(&Value::Str(expected_subject_name.clone())),
                "FK subject_name mismatch at row {j} (FK not resolved)"
            );
            assert_eq!(
                m.get("predicate_id"),
                Some(&Value::Str(format!("P:{j}"))),
                "predicate_id mismatch at row {j}"
            );
        }
    }

    // ── CompiledPlan: spec shared via Arc, no per-row reload ──────────────────

    #[tokio::test]
    async fn test_compiled_plan_shared_arc() {
        let fixture = measurements_fixture_dir();
        let plan = Arc::new(
            CompiledPlan::load(
                &fixture.join("transform/qv-to-scalar.transform.yaml"),
                &fixture.join("source/quantity_value.yaml"),
                Some(&fixture.join("target/quantity_value_flat.yaml")),
                Some("Person"),
            )
            .unwrap(),
        );

        // Multiple Arc clones should all share the same plan
        let plan2 = Arc::clone(&plan);
        let plan3 = Arc::clone(&plan);

        assert!(Arc::ptr_eq(&plan, &plan2));
        assert!(Arc::ptr_eq(&plan, &plan3));

        // Each can independently transform
        let row = make_map_val(&[
            ("id", Value::Str("P:99".into())),
            (
                "height",
                make_map_val(&[
                    ("value", Value::Float(180.0)),
                    ("unit", Value::Str("cm".into())),
                ]),
            ),
        ]);

        let result = plan.transform(row).unwrap();
        if let Value::Map(m) = result {
            assert_eq!(m.get("id"), Some(&Value::Str("P:99".into())));
        } else {
            panic!("expected map");
        }
    }
}
