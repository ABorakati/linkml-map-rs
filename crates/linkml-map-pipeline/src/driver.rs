//! The multi-block streaming driver.
//!
//! Port of upstream `transformer/engine.py::transform_spec`: every class
//! derivation is a *block*, visited in spec order. A constants-only block yields
//! its one object at its position; every other block streams the rows of its own
//! table through the engine, and is skipped when that table has no data. See
//! [`CompiledPlan::plan_steps`] for the block-to-table matching.
//!
//! Blocks run **one after another**, so the output order is upstream's: spec
//! order, each block's rows in input order (`ordered`) or first-finished-first
//! (`unordered`). Within a block the rows fan out over the rayon workers exactly
//! as a single-block run always did.
//!
//! # Strategies
//!
//! A row block is run by one of four strategies, chosen once per run from the
//! output sink and the spec ([`drive`]):
//!
//! | sink        | spec            | strategy                                          |
//! |-------------|-----------------|---------------------------------------------------|
//! | values      | no FK           | [`stream_segment`]: reader → workers → collector  |
//! | values      | FK (see below)  | [`fk_values_segment`]: buffer, index once         |
//! | JSONL bytes | FK              | [`fk_jsonl_segment`]                              |
//! | JSONL bytes | no FK, JSONL in | [`jsonl_segment`]: raw lines, parallel serialise  |
//!
//! FK: single-object input (a YAML / JSON file) of a plan that reads through an
//! [`ObjectIndex`] ([`CompiledPlan::reads_through_object_index`]); see [`RowSegment::is_indexed`].
//! A table or directory never is, as upstream's streaming path builds no index.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

use anyhow::{Context, Result};
use futures::{StreamExt, TryStreamExt};
use linkml_map_core::log_capture::{CapturedLogs, capture};
use linkml_map_core::{
    datamodel::ClassDerivation,
    engine::{LookupIndex, ObjectIndex},
    normalize::join_conflicts::{self, check_block_joins},
    value::Value,
};
use linkml_map_io::{
    Format, jsonl_line, load_all_single_object, load_all_with_numeric_hints,
    load_stream_single_object, load_stream_with_numeric_hints, parse_numeric,
};
use linkml_map_verified::ordered_run::{
    CompleteRefusal, DispatchRefusal, EndOfStreamError, OrderedRun,
};
use tokio::{
    sync::{Semaphore, mpsc},
    task::JoinHandle,
};

use crate::{CompiledPlan, DataLoader, duckdb_csv, join_order::JoinEngine, join_rows};

// ── Steps ─────────────────────────────────────────────────────────────────────

/// One row block to stream: which derivation, which file, which source type.
#[derive(Debug, Clone)]
pub(crate) struct RowSegment {
    /// Index into [`CompiledPlan::blocks`] of the derivation to apply. `None`
    /// for single-object input (YAML / JSON / JSONL file), which upstream routes
    /// through `_map_data_single` and so looks the derivation up by source class.
    pub block: Option<usize>,
    /// The table the block reads; keys the numeric column hints.
    pub table: Option<String>,
    /// The `source_type` handed to the engine: `source_type or table_name`.
    pub source_type: Option<String>,
    /// The file holding the table.
    pub file: PathBuf,
    pub format: Format,
}

/// Open a segment's rows. Single-object input (`block: None`, a `.yaml` / `.json`
/// file) is read as `cli.py::_map_data_single` does (`yaml.safe_load`, then
/// `json.loads`); a table is read as `DataLoader` does (per-format loaders,
/// schema-aware numeric CSV/TSV columns).
async fn open_stream(
    plan: &CompiledPlan,
    seg: &RowSegment,
) -> Result<futures::stream::BoxStream<'static, Result<Value>>> {
    if seg.block.is_none() {
        load_stream_single_object(&seg.file, seg.format).await
    } else {
        load_stream_with_numeric_hints(
            &seg.file,
            seg.format,
            plan.numeric_column_hints_for_class(seg.table.as_deref(), seg.format)?,
        )
        .await
    }
}

/// [`open_stream`], collected.
async fn open_all(plan: &CompiledPlan, seg: &RowSegment) -> Result<Vec<Value>> {
    if seg.block.is_none() {
        load_all_single_object(&seg.file, seg.format).await
    } else {
        load_all_with_numeric_hints(
            &seg.file,
            seg.format,
            plan.numeric_column_hints_for_class(seg.table.as_deref(), seg.format)?,
        )
        .await
    }
}

impl RowSegment {
    /// Whether the segment is transformed through an [`ObjectIndex`] (foreign keys
    /// dereferenced): single-object input of a plan that reads through one.
    ///
    /// PARITY: only `cli.py::_map_data_single` calls `tr.index(...)`. The streaming path
    /// (`_map_data_streaming`, a table or directory) never does, so there a foreign key
    /// stays its bare identifier: `{boss.label}` raises `'str' object has no attribute
    /// 'label'` and `populated_from: boss.label` yields null (with a warning).
    pub(crate) fn is_indexed(&self, plan: &CompiledPlan) -> bool {
        self.block.is_none() && plan.reads_through_object_index()
    }

    /// The error context for a failed row that ends the run (logged at `-v`; the last
    /// line upstream prints is the root cause's, see `upstream_error_message`).
    fn error_context(&self, plan: &CompiledPlan, row: usize) -> String {
        match self.block {
            Some(b) => format!(
                "transform error at row {row}; class_derivation={}",
                plan.blocks[b].class_derivation.name
            ),
            None => format!("transform error at row {row}"),
        }
    }

    /// Handle a row that failed: `Ok` when it was reported and the run goes on, `Err` with
    /// the error that ends the run.
    ///
    /// PARITY: without `--continue-on-error` the first failed row ends the run. With it,
    /// engine.py `_map_rows` (L86-93) and join_engine.py `transform_block_via_join`
    /// (L286-295) catch only a `TransformationError`: they set its `row_index` to the row's
    /// position in the block's rows (a constants-only block's one row is `0`), fill in
    /// `class_derivation_name` when it is unset, and hand it to cli.py `report_error`
    /// (L512-515), which prints `  - {err}`. Any other exception escapes the callback and
    /// ends the run, as do a worker panic and a failed derived specification.
    /// Single-object input (`_map_data_single`, L401-408) has no row index and ends the run
    /// on its one error: see [`crate::SingleObjectTransformationError`].
    fn handle_row_error(
        &self,
        plan: &CompiledPlan,
        row: usize,
        error: anyhow::Error,
        continue_on_error: bool,
    ) -> Result<()> {
        if row_error_is_fatal(&error, continue_on_error) {
            return Err(error.context(self.error_context(plan, row)));
        }
        let Some(mut te) = transformation_error(&error) else {
            return Err(error.context(self.error_context(plan, row)));
        };
        // A `.jsonl` file streamed one record per line (`--rust-extensions`) has rows
        // but no block; report each as a table row.
        if self.block.is_none() && self.format != Format::Jsonl {
            return Err(crate::SingleObjectTransformationError(te.to_string()).into());
        }
        te.row_index = Some(row);
        if let Some(b) = self.block
            && te
                .class_derivation_name
                .as_deref()
                .is_none_or(str::is_empty)
        {
            te.class_derivation_name = Some(plan.blocks[b].class_derivation.name.clone());
        }
        eprintln!("  - {te}");
        Ok(())
    }
}

/// The `TransformationError` a failed row raised upstream, if it raised one.
pub(crate) fn transformation_error(
    error: &anyhow::Error,
) -> Option<linkml_map_core::error::TransformationError> {
    use linkml_map_core::error::{Error, TransformationError};
    let core = error.chain().find_map(|e| e.downcast_ref::<Error>())?;
    match core {
        Error::Transformation(te) => Some((**te).clone()),
        Error::MissingIdentifier {
            message,
            class_derivation_name,
            class_populated_from,
        } => Some(TransformationError {
            message: message.clone(),
            class_derivation_name: Some(class_derivation_name.clone()),
            class_populated_from: class_populated_from.clone(),
            ..TransformationError::default()
        }),
        Error::InlinePath {
            message,
            slot_derivation_name,
            slot_populated_from,
        } => Some(TransformationError {
            message: message.clone(),
            slot_derivation_name: Some(slot_derivation_name.clone()),
            slot_populated_from: Some(slot_populated_from.clone()),
            ..TransformationError::default()
        }),
        _ => None,
    }
}

/// One step of the run, in spec order.
#[derive(Debug, Clone)]
pub(crate) enum Step {
    /// A constants-only block: the object built once before the run (index into
    /// [`CompiledPlan::blocks`]).
    Constant(usize),
    /// A block that streams a table.
    Rows(Arc<RowSegment>),
}

/// Objects built by the constants-only blocks, by block index.
#[derive(Debug, Default)]
pub(crate) struct ConstantBlocks {
    pub values: Vec<Option<Value>>,
    /// Blocks whose transform failed under `continue_on_error`.
    pub failed: usize,
}

impl ConstantBlocks {
    /// Objects that will be emitted.
    pub fn emitted(&self) -> usize {
        self.values.iter().flatten().count()
    }
}

// ── Sinks ─────────────────────────────────────────────────────────────────────

/// Where the driver puts what it produces.
pub(crate) enum Sink {
    /// Values for a stream writer, through a bounded channel (backpressure).
    Values(mpsc::Sender<Result<Value>>),
    /// JSONL text accumulated for one bulk write (the raw-byte fast paths).
    Jsonl(String),
}

impl Sink {
    /// Emit one value. `false` when the writer has gone away.
    async fn push(&mut self, value: Value) -> bool {
        match self {
            Sink::Values(tx) => tx.send(Ok(value)).await.is_ok(),
            Sink::Jsonl(buf) => {
                match jsonl_line(&value) {
                    Ok(line) => {
                        buf.push_str(&line);
                        buf.push('\n');
                    }
                    // Not JSON serialisable (a set): the row is dropped with the
                    // error logged, as a row that fails to transform is.
                    Err(e) => eprintln!("cannot write the row as JSON: {e}"),
                }
                true
            }
        }
    }

    /// End the run with a fatal error: in-band for a stream writer (which then
    /// fails with it), returned for the bulk-write sink.
    async fn fail(self, error: anyhow::Error, stats: DriveStats) -> Result<Driven> {
        match self {
            Sink::Values(tx) => {
                let _ = tx.send(Err(error)).await;
                Ok((stats, None))
            }
            Sink::Jsonl(_) => Err(error),
        }
    }

    /// Finish the run, closing a values channel (which ends the writer's stream)
    /// and handing back the accumulated JSONL text, if that is the sink.
    fn finish(self, stats: DriveStats) -> Driven {
        match self {
            Sink::Values(_) => (stats, None),
            Sink::Jsonl(buf) => (stats, Some(buf)),
        }
    }
}

/// What [`drive`] returns: the row counts, and the JSONL text for the bulk sink.
pub(crate) type Driven = (DriveStats, Option<String>);

/// Row counts of a driven run. Constant objects are not input rows and are
/// counted by [`ConstantBlocks`].
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct DriveStats {
    pub rows_in: usize,
    pub rows_out: usize,
}

/// What one row block did.
#[derive(Debug, Default)]
struct SegmentStats {
    rows_in: usize,
    rows_out: usize,
    /// The writer went away: stop.
    closed: bool,
}

/// Everything the driver needs that is not the sink.
pub(crate) struct DriveInput {
    pub plan: Arc<CompiledPlan>,
    pub steps: Vec<Step>,
    pub constants: ConstantBlocks,
    /// Directory mode: where the join tables are.
    pub loader: Option<DataLoader>,
    pub workers: usize,
    pub ordered: bool,
    pub channel_depth: usize,
    pub continue_on_error: bool,
    pub pool: Arc<Option<rayon::ThreadPool>>,
}

// ── Join tables ───────────────────────────────────────────────────────────────

/// The join tables of a block: `{join name: lookup_key}` over the joins of a class
/// derivation and of its nested descendants, as upstream's `engine._collect_all_joins`
/// (see [`linkml_map_core::normalize::join_conflicts::collect_all_joins`]).
///
/// PARITY: the key is the join name (the `joins:` mapping key), which is the name
/// the engine looks the table up under at runtime and the file stem used to find
/// its data. `class_named` plays no part in it: upstream's `_resolve_joined_row`
/// calls `lookup_row(table_name=<join name>)`, `transform_spec` registers
/// `if join_name in data_loader`, and `_collect_joins` of the join engine reads
/// `data_loader` under the same name. So `joins: {org: {class_named: Org}}` reads
/// `org.tsv`, not `Org.tsv`, and with no `org` table fails with DuckDB's
/// `CatalogException` at the first row that has a key; two join names over one
/// `class_named` are two tables, with no conflict. Suggested upstream issue: a
/// join's `class_named` names the schema class of the joined table but is never
/// used to find its data, which is surprising; either read the table under
/// `class_named` or document that the join name must be the file stem.
///
/// # Errors
/// As upstream's `ValueError`: a join with neither `join_on` nor both of
/// `source_key` / `lookup_key`, or one join name with different keys.
pub(crate) fn collect_all_joins(class_deriv: &ClassDerivation) -> Result<BTreeMap<String, String>> {
    Ok(join_conflicts::collect_all_joins(class_deriv)?
        .into_iter()
        .map(|(name, (_source_key, lookup_key))| (name.to_owned(), lookup_key.to_owned()))
        .collect())
}

/// Upstream refuses a block that joins one name two ways when `transform_spec` reaches it
/// (`join_engine._collect_joins`, `engine._collect_all_joins`), whether or not the table has rows.
///
/// A block takes the `_collect_joins` route when `can_use_join_engine` gets as far as calling it:
/// its primary table is a CSV, TSV or JSON file and a class of the source schema.
fn check_joins(plan: &CompiledPlan, block: usize, seg: &RowSegment) -> Result<()> {
    let engine_candidate = matches!(seg.format, Format::Csv | Format::Tsv | Format::Json)
        && seg.table.as_deref().is_some_and(|table| {
            plan.source_provider
                .all_class_names()
                .iter()
                .any(|class| class == table)
        });
    check_block_joins(&plan.blocks[block].class_derivation, engine_candidate)?;
    Ok(())
}

/// The last block's joins and the index built for them.
type JoinCache = (BTreeMap<String, String>, bool, Option<Arc<LookupIndex>>);

/// The join tables a block needs, loaded into one shared [`LookupIndex`].
///
/// Mirrors the registration in `transform_spec`: every table of
/// [`collect_all_joins`] that has data is registered, and a join whose table has
/// none is skipped: a reference then fails for a row with a join key value (the engine
/// raises, as DuckDB does upstream) and is null for one without. A YAML table cannot be
/// registered (upstream's `LookupIndex` reads CSV, TSV and JSON). Upstream registers them for
/// the block and drops them when it is done; here the index lives until the next
/// block needs a different one, so consecutive blocks with the same joins share
/// it. `None` when the block joins nothing.
async fn lookup_index_for(
    plan: &CompiledPlan,
    loader: Option<&DataLoader>,
    seg: &RowSegment,
    cache: &mut Option<JoinCache>,
) -> Result<Option<Arc<LookupIndex>>> {
    if let Some(block) = seg.block {
        check_joins(plan, block, seg)?;
    }
    let (Some(block), Some(loader)) = (seg.block, loader) else {
        return Ok(plan.lookup_index.clone());
    };
    let joins = collect_all_joins(&plan.blocks[block].class_derivation)?;
    // Whether upstream runs this block's joins in the set-based engine (see `join_rows`).
    let engine = matches!(seg.format, Format::Csv | Format::Tsv | Format::Json);
    // PARITY: join_engine.py `_build_join_sql` binds a `DESCRIBE` over the primary table and
    // each joined one (`_readable_columns`, L174) before its query reads any of them, so a file
    // DuckDB cannot sniff fails the block first, quoting the `DESCRIBE`.
    let engine_block = JoinEngine::for_segment_with(plan, Some(loader), seg, |table| {
        joins.contains_key(table) && loader.find(table).is_some()
    });
    if let Some(engine_block) = &engine_block {
        engine_block.describe_tables(loader, seg).await?;
    }
    if let Some((key, engine_key, index)) = cache
        && *key == joins
        && *engine_key == engine
    {
        // PARITY: upstream registers the tables again for each block; the files read as they
        // did for the last one, but its statements may not have been `LookupIndex`'s.
        if engine_block.is_none() {
            let class_derivation = &plan.blocks[block].class_derivation;
            for (table, (_source_key, lookup_key)) in
                join_conflicts::collect_all_joins(class_derivation)?
            {
                let Some(fmt) = loader
                    .find(table)
                    .and_then(|file| Format::from_path(&file).ok())
                else {
                    continue;
                };
                duckdb_csv::validate_identifier(table)?;
                duckdb_csv::validate_identifier(lookup_key)?;
                if matches!(fmt, Format::Csv | Format::Tsv | Format::Json) {
                    duckdb_csv::check_create_table(table, fmt)?;
                    duckdb_csv::check_create_index(table, lookup_key)?;
                }
            }
        }
        return Ok(index.clone());
    }
    let mut index = LookupIndex::new();
    // PARITY: `transform_spec` registers the tables in the order `_collect_all_joins` gives them.
    let class_derivation = &plan.blocks[block].class_derivation;
    for (table, (_source_key, lookup_key)) in join_conflicts::collect_all_joins(class_derivation)? {
        // PARITY: engine.py::transform_spec — `if join_name in data_loader`.
        let Some(file) = loader.find(table) else {
            continue;
        };
        let per_row = engine_block.is_none();
        if per_row {
            duckdb_csv::validate_identifier(table)?;
            duckdb_csv::validate_identifier(lookup_key)?;
        }
        let fmt = Format::from_path(&file)
            .with_context(|| format!("detecting format of joined table file {}", file.display()))?;
        // PARITY: `lookup_index._duckdb_read_expr` reads CSV, TSV and JSON only and raises
        // `NotImplementedError("LookupIndex does not yet support 'yaml' files")` for a YAML
        // table, when the block registers its joins (so even with no rows to look up).
        // JSONL tables are a Rust extension (upstream's loader never finds them).
        if fmt == Format::Yaml {
            anyhow::bail!("NotImplementedError: LookupIndex does not yet support 'yaml' files");
        }
        let lookup_index_reads = per_row && matches!(fmt, Format::Csv | Format::Tsv | Format::Json);
        if lookup_index_reads {
            duckdb_csv::check_create_table(table, fmt)?;
        }
        // PARITY: `LookupIndex` reads a CSV/TSV table as all-varchar text and runs
        // `_parse_numeric` over *every* cell of a returned row, whatever the schema
        // says about the column (`"007"` reads as 7); the key itself is matched as
        // text. A JSON table keeps the types the loader gives it.
        if matches!(fmt, Format::Csv | Format::Tsv) {
            // PARITY: DuckDB's `read_csv_auto` (lookup_index.py L141-145) sniffs the table's
            // quote, escape, comment and header (see `duckdb_csv`), in the join engine's query
            // or in `LookupIndex.register_table`'s `CREATE OR REPLACE TABLE` (L206-209).
            let statement = if engine_block.is_some() {
                duckdb_csv::Statement::Describe
            } else {
                duckdb_csv::Statement::CreateTable(table)
            };
            let path = duckdb_csv::upstream_path(loader, &file);
            let rows = duckdb_csv::load_table(&file, fmt, &path, &statement)
                .await
                .with_context(|| {
                    format!("loading joined table {table:?} from {}", file.display())
                })?;
            let coerce = |cell: &Value| match cell {
                Value::Str(text) => parse_numeric(text),
                other => other.clone(),
            };
            if lookup_index_reads {
                duckdb_csv::check_create_index(table, lookup_key)?;
            }
            if engine {
                // PARITY: the engine joins on the keys' text, but the primary row it hands
                // the transformer has had `_parse_numeric` run over its key cell.
                index.register_table_with_parsed_keys(table, &rows, lookup_key, coerce);
            } else {
                index.register_table_with(table, &rows, lookup_key, coerce);
            }
            continue;
        }
        let rows = load_all_with_numeric_hints(
            &file,
            fmt,
            plan.numeric_column_hints_for_class(Some(table), fmt)?,
        )
        .await
        .with_context(|| format!("loading joined table {table:?} from {}", file.display()))?;
        // PARITY: `LookupIndex` and the join engine read a JSON table with every column cast
        // to `VARCHAR` and run `_parse_numeric` over each cell (see `join_rows`).
        let rows = if fmt == Format::Json {
            join_rows::json_rows(rows)
                .with_context(|| format!("reading joined table {table:?} with DuckDB"))?
        } else {
            rows
        };
        if lookup_index_reads {
            duckdb_csv::check_create_index(table, lookup_key)?;
        }
        index.register_table(table, &rows, lookup_key);
    }
    // PARITY: `transform_spec` creates the `LookupIndex` for any block that is not run by the
    // join engine, so a join whose table has no file reaches DuckDB (a `CatalogException`)
    // rather than finding no index at all (a `ValueError`).
    let index = (!joins.is_empty()).then(|| Arc::new(index));
    // PARITY: in single-file mode a join named like the file's table is "in the loader", so
    // the per-row path's `data_loader.get_path(join_name)` runs and `_find_file` raises
    // `ValueError`; the join engine reads the file itself (`_table_path` uses `base_path`),
    // so only a block it cannot take fails.
    if loader.is_single_file()
        && joins.contains_key(loader.identifier())
        && JoinEngine::for_segment(plan, Some(loader), seg, index.as_ref()).is_none()
    {
        anyhow::bail!("ValueError: Cannot search for files when loader is in single-file mode.");
    }
    *cache = Some((joins, engine, index.clone()));
    Ok(index)
}

// ── The driver ────────────────────────────────────────────────────────────────

/// Run every step in order into `sink`. Mirrors `transform_spec`'s
/// `for class_deriv, constant in blocks`.
///
/// A fatal error ends the run: with a values sink it is sent through the channel
/// (the writer fails with it) and the stats so far are returned; with the
/// JSONL-bytes sink it is returned.
pub(crate) async fn drive(mut input: DriveInput, mut sink: Sink) -> Result<Driven> {
    let mut stats = DriveStats::default();
    let mut join_cache = None;
    let steps = std::mem::take(&mut input.steps);
    for step in steps {
        match step {
            Step::Constant(block) => {
                if let Some(value) = input.constants.values[block].take()
                    && !sink.push(value).await
                {
                    break;
                }
            }
            Step::Rows(seg) => {
                let fk = seg.is_indexed(&input.plan);
                let lookup = match lookup_index_for(
                    &input.plan,
                    input.loader.as_ref(),
                    &seg,
                    &mut join_cache,
                )
                .await
                {
                    Ok(lookup) => lookup,
                    Err(e) => return sink.fail(e, stats).await,
                };
                let done = match (&sink, fk) {
                    (Sink::Values(tx), false) => stream_segment(&input, &seg, lookup, tx).await,
                    (Sink::Values(_), true) => {
                        fk_values_segment(&input, &seg, lookup, &mut sink).await
                    }
                    (Sink::Jsonl(_), true) => {
                        fk_jsonl_segment(&input, &seg, lookup, &mut sink).await
                    }
                    (Sink::Jsonl(_), false) => jsonl_segment(&input, &seg, lookup, &mut sink).await,
                };
                match done {
                    Ok(s) => {
                        stats.rows_in += s.rows_in;
                        stats.rows_out += s.rows_out;
                        if s.closed {
                            break;
                        }
                    }
                    Err(e) => return sink.fail(e, stats).await,
                }
            }
        }
    }
    Ok(sink.finish(stats))
}

// ── Strategy: streaming (reader → workers → collector) ───────────────────────

/// Stream one table through the rayon workers into the values channel.
///
/// Reader → bounded channel → `spawn_blocking` workers (capped by a semaphore)
/// → results channel → collector, which restores input order when `ordered` and
/// forwards to `out_tx`.
///
/// When `ordered`, the verified [`OrderedRun`] makes every decision about
/// sequence numbers: the dispatcher takes each row's number from
/// [`OrderedRun::dispatch`], the collector hands results to
/// [`OrderedRun::complete`] and forwards what [`OrderedRun::drain`] releases,
/// in order, and [`OrderedRun::finish`] decides at the end whether every row
/// read was written. A second semaphore of [`OrderedRun::window`] permits makes
/// the dispatcher wait while the window is full instead of being refused: it
/// takes one permit per dispatched row and the collector returns one per
/// drained row, so a slow row holds back at most a window of finished rows.
///
/// Every row read is accounted for: a worker that panics is reported as a fatal
/// error for its row (`--continue-on-error` covers row errors, not bugs), a
/// panic in any task of the segment is fatal, and the segment fails if any row
/// read was neither emitted nor reported.
async fn stream_segment(
    input: &DriveInput,
    seg: &Arc<RowSegment>,
    lookup: Option<Arc<LookupIndex>>,
    out_tx: &mpsc::Sender<Result<Value>>,
) -> Result<SegmentStats> {
    let plan = &input.plan;
    // PARITY: a block with joins over CSV/TSV/JSON tables is run by upstream's set-based
    // join engine, which reads the primary table through DuckDB (see `join_rows`) and whose
    // query returns the primary rows in DuckDB's probe order.
    let engine = JoinEngine::for_segment(plan, input.loader.as_ref(), seg, lookup.as_ref());
    let prejoined = engine.is_some();
    let mut source_stream = match &engine {
        Some(engine) => engine.primary_stream(seg).await,
        None => open_stream(plan, seg).await,
    }
    .with_context(|| format!("opening source stream {}", seg.file.display()))?;
    if let (Some(engine), Some(index)) = (engine, lookup.as_ref()) {
        source_stream = engine.reorder_stream(source_stream, Arc::clone(index));
    }

    let (work_tx, mut work_rx) = mpsc::channel::<(usize, Value)>(input.channel_depth);
    let (res_tx, mut res_rx) =
        mpsc::channel::<(usize, (Result<Value>, CapturedLogs))>(input.channel_depth);

    // Reader: feeds (row index, row) into the work channel. A read error ends the
    // block's input; it is raised once the rows read before it have been handled.
    let reader_handle = tokio::spawn(async move {
        let mut seq = 0usize;
        while let Some(item) = source_stream.next().await {
            match item {
                Ok(val) => {
                    if work_tx.send((seq, val)).await.is_err() {
                        break; // downstream dropped
                    }
                    seq += 1;
                }
                Err(e) => return (seq, Some(e)),
            }
        }
        (seq, None) // total rows read
    });

    // Dispatcher: hands each row to the blocking pool. In-flight workers are
    // capped by a semaphore so a slow transform cannot make it spawn an
    // unbounded number of tasks. Each worker owns a `res_tx` clone, so the
    // results channel closes once the last in-flight worker finishes.
    let res_tx2 = res_tx.clone();
    let plan2 = Arc::clone(plan);
    let seg2 = Arc::clone(seg);
    let max_inflight = if input.workers > 0 {
        input.workers
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8)
    };
    let sem = Arc::new(Semaphore::new(max_inflight));
    // Ordered output: the run's window bounds the rows dispatched but not yet
    // emitted, and the window semaphore has exactly that many permits.
    let run = input.ordered.then(|| {
        Arc::new(Mutex::new(OrderedRun::new(
            max_inflight
                .saturating_add(input.channel_depth)
                .min(Semaphore::MAX_PERMITS),
        )))
    });
    let window = Arc::new(Semaphore::new(
        run.as_ref().map_or(0, |run| lock(run).window()),
    ));
    let window_d = Arc::clone(&window);
    let run_d = run.clone();
    let dispatcher_handle = tokio::spawn(async move {
        while let Some((index, row)) = work_rx.recv().await {
            let plan3 = Arc::clone(&plan2);
            let seg3 = Arc::clone(&seg2);
            let lookup3 = lookup.clone();
            let res_tx3 = res_tx2.clone();
            let seq = match &run_d {
                Some(run) => match window_d.acquire().await {
                    Ok(reserved) => {
                        reserved.forget();
                        let seq = lock(run).dispatch().map_err(dispatch_refusal)?;
                        debug_assert_eq!(seq, index, "rows are dispatched in read order");
                        seq
                    }
                    // The collector closes the window when it stops; rows read
                    // after that are transformed and dropped, as before the
                    // window existed.
                    Err(_) => index,
                },
                None => index,
            };
            // Back-pressure the dispatcher when all worker slots are busy.
            let permit = Arc::clone(&sem).acquire_owned().await.unwrap();
            tokio::task::spawn_blocking(move || {
                let result = capture(|| {
                    catch_worker_panic(|| {
                        plan3.transform_segment(&seg3, row, lookup3.as_ref(), prejoined)
                    })
                });
                // Best-effort send; if the receiver dropped, ignore.
                let _ = res_tx3.blocking_send((seq, result));
                drop(permit); // free the slot when this row is done
            });
        }
        drop(res_tx2);
        Ok::<(), anyhow::Error>(())
    });
    drop(res_tx);

    // Collector: reports row errors against this block's row index and forwards
    // finished rows. Without `--continue-on-error` the first error is fatal.
    let continue_on_error = input.continue_on_error;
    let out_tx = out_tx.clone();
    let seg_c = Arc::clone(seg);
    let plan_c = Arc::clone(plan);
    let run_c = run.clone();
    let collector = tokio::spawn(async move {
        let mut count = 0usize;
        let mut fatal = None;
        let mut closed = false;
        // Rows emitted or reported when unordered; an ordered run counts its own.
        let mut finished = 0usize;
        if let Some(run) = run_c {
            let mut ready = Vec::new();
            'recv: while let Some((seq, result)) = res_rx.recv().await {
                // Every row now in order, lowest first (errors advance past gaps).
                let drained = {
                    let mut run = lock(&run);
                    if let Err(refusal) = run.complete(seq, result) {
                        fatal = Some(complete_refusal(seq, refusal));
                        break;
                    }
                    run.drain(&mut ready)
                };
                window.add_permits(drained);
                for (emitted_seq, (result, logs)) in ready.drain(..) {
                    logs.replay();
                    match result {
                        Ok(v) => {
                            if out_tx.send(Ok(v)).await.is_err() {
                                closed = true;
                                break 'recv;
                            }
                            count += 1;
                        }
                        Err(e) => {
                            if let Err(e) =
                                seg_c.handle_row_error(&plan_c, emitted_seq, e, continue_on_error)
                            {
                                fatal = Some(e);
                                break 'recv;
                            }
                        }
                    }
                }
            }
            // Rows read after this point are dropped, so let the dispatcher run on.
            window.close();
        } else {
            // Unordered: forward as they arrive (maximum throughput).
            while let Some((seq, (result, logs))) = res_rx.recv().await {
                finished += 1;
                logs.replay();
                match result {
                    Ok(v) => {
                        if out_tx.send(Ok(v)).await.is_err() {
                            closed = true;
                            break;
                        }
                        count += 1;
                    }
                    Err(e) => {
                        if let Err(e) = seg_c.handle_row_error(&plan_c, seq, e, continue_on_error) {
                            fatal = Some(e);
                            break;
                        }
                    }
                }
            }
        }
        (count, finished, fatal, closed)
    });

    let (rows_out, finished, fatal, closed) = join_task(collector, "collector").await?;
    if let Some(e) = fatal {
        reader_handle.abort();
        dispatcher_handle.abort();
        return Err(e);
    }
    let (rows_in, read_error) = join_task(reader_handle, "reader").await?;
    join_task(dispatcher_handle, "dispatcher").await??;
    // PARITY: the loader's exception (`UnicodeDecodeError`, `_csv.Error`) propagates out of
    // `_map_data_streaming` after the rows `csv.DictReader` yielded before it were mapped.
    if let Some(e) = read_error
        && !closed
    {
        return Err(e.context(format!("reading row {rows_in} of {}", seg.file.display())));
    }
    if !closed {
        let end = match &run {
            Some(run) => lock(run).finish(rows_in),
            None if finished == rows_in => Ok(()),
            None => Err(EndOfStreamError::RowCountMismatch {
                read: rows_in,
                finished,
            }),
        };
        end.map_err(|e| end_of_stream_error(e, &seg.file))?;
    }
    Ok(SegmentStats {
        rows_in,
        rows_out,
        closed,
    })
}

/// Lock a block's [`OrderedRun`]. Its operations do not panic, so the lock is
/// poisoned only after a panic elsewhere in a task holding it; panicking again
/// fails this task too, which [`join_task`] makes fatal.
fn lock<T>(run: &Mutex<T>) -> MutexGuard<'_, T> {
    run.lock().expect("ordered run lock poisoned")
}

/// Wait for one of a segment's tasks. A panic in it is a fatal error for the
/// block, never a silent zero or a skipped check.
async fn join_task<T>(task: JoinHandle<T>, name: &str) -> Result<T> {
    task.await.with_context(|| format!("{name} task"))
}

/// A transform worker panicked. Always fatal: `--continue-on-error` skips rows
/// the engine rejects, not engine bugs.
#[derive(Debug)]
struct WorkerPanic(String);

impl WorkerPanic {
    fn from_payload(payload: &(dyn std::any::Any + Send)) -> Self {
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".to_owned());
        Self(message)
    }
}

impl std::fmt::Display for WorkerPanic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "transform worker panicked: {}", self.0)
    }
}

impl std::error::Error for WorkerPanic {}

/// Run one row's transform, turning a panic into a [`WorkerPanic`] error so the
/// row still reaches the collector instead of leaving a gap.
fn catch_worker_panic(transform: impl FnOnce() -> Result<Value>) -> Result<Value> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(transform))
        .unwrap_or_else(|payload| Err(WorkerPanic::from_payload(payload.as_ref()).into()))
}

/// Whether a row's error ends the run: always for a worker panic or a failed
/// derived specification, otherwise unless `--continue-on-error` asked to skip
/// failed rows.
///
/// PARITY: `derived_specification`'s `ValueError` (read by `map_object` for
/// single-object input) is not a `TransformationError`, which is all
/// `_map_data_single` catches under `--continue-on-error` (cli.py L401-407).
fn row_error_is_fatal(error: &anyhow::Error, continue_on_error: bool) -> bool {
    !continue_on_error || error.is::<WorkerPanic>() || error.is::<crate::DerivedSpecFailure>()
}

/// The dispatcher waits for a window permit before asking for a sequence
/// number, so a refusal means the bookkeeping broke: fail rather than run
/// past the window.
fn dispatch_refusal(refusal: DispatchRefusal) -> anyhow::Error {
    match refusal {
        DispatchRefusal::SeqOverflow => {
            anyhow::anyhow!("internal error: row sequence number overflowed usize")
        }
        DispatchRefusal::WindowFull => {
            anyhow::anyhow!("internal error: a row was dispatched with the reorder window full")
        }
    }
}

/// Each worker reports the sequence number it was dispatched under, once, so a
/// refusal means that bookkeeping broke: fail rather than drop or overwrite a
/// row.
fn complete_refusal(seq: usize, refusal: CompleteRefusal) -> anyhow::Error {
    anyhow::anyhow!("internal error: reorder buffer refused row {seq}: {refusal:?}")
}

/// A block ended with rows read but not written.
fn end_of_stream_error(error: EndOfStreamError, file: &Path) -> anyhow::Error {
    match error {
        EndOfStreamError::Unfinished { seq } => anyhow::anyhow!(
            "internal error: row {seq} never finished, so later rows of the block were not written"
        ),
        EndOfStreamError::RowCountMismatch { read, finished } => anyhow::anyhow!(
            "internal error: {read} rows read from {} but {finished} finished",
            file.display()
        ),
    }
}

// ── Strategy: FK (buffer every row, one shared ObjectIndex) ──────────────────

/// What an FK block needs once its rows are buffered.
struct FkBlock {
    rows: Vec<Value>,
    index: Arc<ObjectIndex>,
    /// Whether upstream's set-based join engine reads the block (see [`JoinEngine`]).
    prejoined: bool,
}

/// FK resolution is NOT row-streamable: the referenced collection may appear
/// after the referencing rows, so every row of the block is buffered (memory
/// O(N)) and ONE [`ObjectIndex`] is built over them, then shared by every
/// parallel worker. For a single container object the index is built from it;
/// for several rows from a synthetic container holding them all, which lets the
/// index find referenced objects inlined within individual rows.
async fn load_fk_block(
    input: &DriveInput,
    seg: &RowSegment,
    lookup: Option<&Arc<LookupIndex>>,
) -> Result<FkBlock> {
    let plan = &input.plan;
    let rows = open_all(plan, seg)
        .await
        .with_context(|| format!("loading source file for FK mode: {}", seg.file.display()))?;

    let container_val = if rows.len() == 1 {
        rows[0].clone()
    } else {
        // serde_json round-trip builds the Map without a direct indexmap dependency.
        let json_list: serde_json::Value =
            serde_json::to_value(&rows).unwrap_or(serde_json::Value::Array(vec![]));
        let json_container = serde_json::json!({ "items": json_list });
        serde_json::from_value::<Value>(json_container).unwrap_or(Value::Null)
    };
    let index = Arc::new(plan.build_object_index(&container_val, seg.source_type.as_deref()));
    // PARITY: as in `stream_segment`, upstream's set-based join engine returns the rows of a
    // block with joins in DuckDB's probe order, whether or not a foreign key is also followed.
    let engine = JoinEngine::for_segment(plan, input.loader.as_ref(), seg, lookup);
    let prejoined = engine.is_some();
    let rows = match (engine, lookup) {
        (Some(engine), Some(lookup)) => {
            let rows = engine.primary_stream(seg).await?;
            engine
                .reorder_stream(rows, Arc::clone(lookup))
                .try_collect()
                .await?
        }
        _ => rows,
    };
    Ok(FkBlock {
        rows,
        index,
        prejoined,
    })
}

/// `f` of every row of an indexed block, in row order.
///
/// PARITY: upstream maps the indexed input in one `map_object` call, row after row, and an
/// unrestricted statement block can assign to an object of the shared index
/// (`ProxyObject.__setattr__`), which every later row then reads. With unrestricted evaluation
/// the rows are mapped one after another so that the output does not depend on scheduling;
/// otherwise nothing can write to the index and they are mapped in parallel.
fn map_indexed_rows<T: Send>(
    plan: &CompiledPlan,
    rows: &[Value],
    f: impl Fn(&Value) -> T + Sync + Send,
) -> Vec<T> {
    use rayon::prelude::*;
    if plan.unrestricted_eval {
        rows.iter().map(f).collect()
    } else {
        rows.par_iter().map(f).collect()
    }
}

/// Run `work` on the sized rayon pool when there is one, else the global pool.
fn install<R: Send>(pool: &Option<rayon::ThreadPool>, work: impl FnOnce() -> R + Send) -> R {
    match pool {
        Some(p) => p.install(work),
        None => work(),
    }
}

/// FK block into a values sink: parallel transform into a `Vec`, then forwarded
/// in input order. A failed row is reported and dropped (counted as failed).
async fn fk_values_segment(
    input: &DriveInput,
    seg: &Arc<RowSegment>,
    lookup: Option<Arc<LookupIndex>>,
    sink: &mut Sink,
) -> Result<SegmentStats> {
    let FkBlock {
        rows,
        index,
        prejoined,
    } = load_fk_block(input, seg, lookup.as_ref()).await?;
    let rows_in = rows.len();
    let (plan, seg2, pool) = (
        Arc::clone(&input.plan),
        Arc::clone(seg),
        Arc::clone(&input.pool),
    );
    let results: Vec<(Result<Value>, CapturedLogs)> = tokio::task::spawn_blocking(move || {
        install(&pool, || {
            map_indexed_rows(&plan, &rows, |row| {
                capture(|| {
                    plan.transform_segment_with_index(
                        &seg2,
                        row,
                        &index,
                        lookup.as_ref(),
                        prejoined,
                    )
                })
            })
        })
    })
    .await
    .context("FK transform task")?;

    let mut rows_out = 0;
    for (i, (result, logs)) in results.into_iter().enumerate() {
        logs.replay();
        match result {
            Ok(v) => {
                if !sink.push(v).await {
                    return Ok(SegmentStats {
                        rows_in,
                        rows_out,
                        closed: true,
                    });
                }
                rows_out += 1;
            }
            Err(e) => {
                // Without `--continue-on-error` the first failed row ends the run, as on the
                // streaming path.
                seg.handle_row_error(&input.plan, i, e, input.continue_on_error)?;
            }
        }
    }
    Ok(SegmentStats {
        rows_in,
        rows_out,
        closed: false,
    })
}

/// FK block into the JSONL-bytes sink: transform AND serialise in parallel, then
/// one bulk append (serial per-row serialisation was the writer wall).
async fn fk_jsonl_segment(
    input: &DriveInput,
    seg: &Arc<RowSegment>,
    lookup: Option<Arc<LookupIndex>>,
    sink: &mut Sink,
) -> Result<SegmentStats> {
    let Sink::Jsonl(buf) = sink else {
        anyhow::bail!("internal error: JSONL strategy without a JSONL sink");
    };
    let FkBlock {
        rows,
        index,
        prejoined,
    } = load_fk_block(input, seg, lookup.as_ref()).await?;
    let rows_in = rows.len();
    let (plan, seg2, pool) = (
        Arc::clone(&input.plan),
        Arc::clone(seg),
        Arc::clone(&input.pool),
    );
    let continue_on_error = input.continue_on_error;
    let mut out = std::mem::take(buf);
    let (out, rows_out, fatal) = tokio::task::spawn_blocking(move || {
        let outs: Vec<(Result<Option<String>>, CapturedLogs)> = install(&pool, || {
            map_indexed_rows(&plan, &rows, |row| {
                capture(|| {
                    plan.transform_segment_with_index(
                        &seg2,
                        row,
                        &index,
                        lookup.as_ref(),
                        prejoined,
                    )
                    .map(|v| jsonl_line(&v).map_err(|e| eprintln!("{e}")).ok())
                })
            })
        });
        let mut n = 0usize;
        out.reserve(outs.len() * 64);
        for (i, (o, logs)) in outs.into_iter().enumerate() {
            logs.replay();
            match o {
                Ok(Some(line)) => {
                    out.push_str(&line);
                    out.push('\n');
                    n += 1;
                }
                Ok(None) => {}
                Err(e) => {
                    // Without `--continue-on-error` the first failed row ends the run.
                    if let Err(e) = seg2.handle_row_error(&plan, i, e, continue_on_error) {
                        return (out, n, Some(e));
                    }
                }
            }
        }
        (out, n, None)
    })
    .await
    .context("FK transform task")?;
    *buf = out;
    if let Some(e) = fatal {
        return Err(e);
    }
    Ok(SegmentStats {
        rows_in,
        rows_out,
        closed: false,
    })
}

// ── Strategy: JSONL in, JSONL out (raw lines, parallel parse + serialise) ────

/// The generic streaming path parses every record in the serial reader and
/// serialises every record in the serial writer, making tiny-per-row JSONL jobs
/// I/O/serde-bound. Here the whole file is read at once, workers parse +
/// transform + serialise in parallel, and the output is appended as raw bytes.
///
/// ponytail: reads the whole file into memory (O(file_size)). For inputs larger
/// than RAM, switch to a block-streaming reader (fixed-size byte blocks, lines
/// split across block boundaries) — not needed for typical ETL.
async fn jsonl_segment(
    input: &DriveInput,
    seg: &Arc<RowSegment>,
    lookup: Option<Arc<LookupIndex>>,
    sink: &mut Sink,
) -> Result<SegmentStats> {
    let Sink::Jsonl(buf) = sink else {
        anyhow::bail!("internal error: JSONL strategy without a JSONL sink");
    };
    let dbg = std::env::var("PIPELINE_PHASE_TIMING").is_ok();
    let t0 = Instant::now();
    let data = tokio::fs::read_to_string(&seg.file)
        .await
        .with_context(|| format!("reading JSONL source {}", seg.file.display()))?;
    let t_read = t0.elapsed();

    let t1 = Instant::now();
    let (plan, seg2, pool) = (
        Arc::clone(&input.plan),
        Arc::clone(seg),
        Arc::clone(&input.pool),
    );
    let continue_on_error = input.continue_on_error;
    let mut out = std::mem::take(buf);
    let (out, rows_in, rows_out, fatal) = tokio::task::spawn_blocking(move || {
        use rayon::prelude::*;
        let lines: Vec<&str> = data.lines().filter(|l| !l.trim().is_empty()).collect();
        let n_in = lines.len();
        let outs: Vec<(Result<Option<String>>, CapturedLogs)> = install(&pool, || {
            lines
                .par_iter()
                .map(|l| capture(|| parse_transform_serialize(&plan, &seg2, lookup.as_ref(), l)))
                .collect()
        });
        out.reserve(outs.len() * 64);
        let mut n_out = 0usize;
        for (i, (o, logs)) in outs.into_iter().enumerate() {
            logs.replay();
            match o {
                Ok(Some(line)) => {
                    out.push_str(&line);
                    out.push('\n');
                    n_out += 1;
                }
                Ok(None) => {}
                Err(e) => {
                    // PARITY: cli.py::map_data — without `--continue-on-error` the first
                    // failed row ends the run (as on every other strategy); with it the
                    // row is reported and skipped. The rows before it are still written.
                    if let Err(e) = seg2.handle_row_error(&plan, i, e, continue_on_error) {
                        return (out, n_in, n_out, Some(e));
                    }
                }
            }
        }
        (out, n_in, n_out, None)
    })
    .await
    .context("transform task")?;
    *buf = out;
    if let Some(e) = fatal {
        return Err(e);
    }
    if dbg {
        eprintln!(
            "[phase] read={:.3}s transform+serialise={:.3}s (workers={})",
            t_read.as_secs_f64(),
            t1.elapsed().as_secs_f64(),
            input.workers
        );
    }
    Ok(SegmentStats {
        rows_in,
        rows_out,
        closed: false,
    })
}

/// Parse one JSONL line → transform → serialise back to a JSON string.
///
/// `Ok(None)` drops the row (a block that emits nothing, or a record the JSON
/// writer cannot hold, which is logged). A line that is not JSON, or a row whose
/// transform fails, is the row's error, for the caller to apply
/// `--continue-on-error` to.
fn parse_transform_serialize(
    plan: &CompiledPlan,
    seg: &RowSegment,
    lookup: Option<&Arc<LookupIndex>>,
    line: &str,
) -> Result<Option<String>> {
    let v: Value = linkml_map_core::value::parse_json(line.trim())
        .map_err(|e| anyhow::anyhow!("JSONL parse error: {e}: {}", line.trim()))?;
    // A JSONL table is never read by the set-based join engine.
    let out = plan.transform_segment(seg, v, lookup, false)?;
    Ok(jsonl_line(&out).map_err(|e| eprintln!("{e}")).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_panic_becomes_a_recognisable_error() {
        let err = catch_worker_panic(|| panic!("row exploded")).unwrap_err();
        assert!(err.is::<WorkerPanic>());
        assert_eq!(err.to_string(), "transform worker panicked: row exploded");

        let formatted = catch_worker_panic(|| panic!("row {}", 7)).unwrap_err();
        assert_eq!(formatted.to_string(), "transform worker panicked: row 7");

        let ok = catch_worker_panic(|| Ok(Value::Null)).unwrap();
        assert_eq!(ok, Value::Null);
    }

    #[test]
    fn a_failed_derived_spec_is_fatal_even_when_continuing_on_error() {
        let failed = anyhow::Error::new(crate::DerivedSpecFailure("ValueError: x".to_owned()))
            .context("transform error at row 0");
        assert!(row_error_is_fatal(&failed, true));
        assert!(row_error_is_fatal(&failed, false));
    }

    #[test]
    fn a_worker_panic_is_fatal_even_when_continuing_on_error() {
        let panicked = catch_worker_panic(|| panic!("row exploded")).unwrap_err();
        assert!(row_error_is_fatal(&panicked, true));
        assert!(row_error_is_fatal(&panicked, false));

        // Context added for the report does not hide the panic.
        let with_context = catch_worker_panic(|| panic!("row exploded"))
            .unwrap_err()
            .context("row 3");
        assert!(row_error_is_fatal(&with_context, true));

        let rejected = anyhow::anyhow!("not a number");
        assert!(!row_error_is_fatal(&rejected, true));
        assert!(row_error_is_fatal(&rejected, false));
    }

    #[tokio::test]
    async fn a_panicking_task_is_a_fatal_error() {
        let task = tokio::spawn(async { panic!("reader exploded") });
        let err = join_task::<usize>(task, "reader").await.unwrap_err();
        assert_eq!(err.to_string(), "reader task");
        assert!(format!("{err:#}").contains("reader exploded"));

        let fine = tokio::spawn(async { 7usize });
        assert_eq!(join_task(fine, "reader").await.unwrap(), 7);
    }

    #[test]
    fn a_poisoned_run_lock_panics_rather_than_continuing() {
        let run = Arc::new(Mutex::new(OrderedRun::<()>::new(1)));
        let poisoner = Arc::clone(&run);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        let locked = std::panic::catch_unwind(|| lock(&run).window());
        assert!(locked.is_err());
    }

    #[test]
    fn reorder_refusals_are_internal_errors() {
        assert_eq!(
            dispatch_refusal(DispatchRefusal::SeqOverflow).to_string(),
            "internal error: row sequence number overflowed usize"
        );
        assert_eq!(
            dispatch_refusal(DispatchRefusal::WindowFull).to_string(),
            "internal error: a row was dispatched with the reorder window full"
        );
        assert_eq!(
            complete_refusal(3, CompleteRefusal::Duplicate).to_string(),
            "internal error: reorder buffer refused row 3: Duplicate"
        );
        assert_eq!(
            complete_refusal(2, CompleteRefusal::Stale).to_string(),
            "internal error: reorder buffer refused row 2: Stale"
        );
        assert_eq!(
            complete_refusal(9, CompleteRefusal::NotDispatched).to_string(),
            "internal error: reorder buffer refused row 9: NotDispatched"
        );
    }

    #[test]
    fn rows_read_but_not_written_are_internal_errors() {
        let file = Path::new("rows.tsv");
        assert_eq!(
            end_of_stream_error(EndOfStreamError::Unfinished { seq: 4 }, file).to_string(),
            "internal error: row 4 never finished, so later rows of the block were not written"
        );
        assert_eq!(
            end_of_stream_error(
                EndOfStreamError::RowCountMismatch {
                    read: 5,
                    finished: 4
                },
                file
            )
            .to_string(),
            "internal error: 5 rows read from rows.tsv but 4 finished"
        );
    }
}
