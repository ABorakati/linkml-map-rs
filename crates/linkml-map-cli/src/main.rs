//! `linkml-tr-rs` — LinkML transformation engine CLI (Rust port of `linkml-tr`).
//!
//! # Subcommands
//!
//! - `map-data` — run the concurrent pipeline over a source data file.
//! - `derive-schema` — derive a target schema from a transformation spec.
//! - `invert` — invert a transformation spec (upstream `linkml-map invert`).
//! - `validate-spec` — read-only check of spec files, structurally and
//!   against their source/target schemas (no transform is run); upstream's `validate-spec`.

mod click_params;
mod click_parser;

use std::path::PathBuf;

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use click_params::{Check, Param};
use linkml_map_cli::compile::{CompileOptions, run_compile};
use linkml_map_cli::invert::{InvertOptions, run_invert};
use linkml_map_cli::validate_spec::{ValidateSpecOptions, run_validate_spec};
use linkml_map_cli::{MapDataConfig, parse_format_str, run_map_data_config_with_options};
use linkml_map_core::inference::SchemaMapper;
use linkml_map_io::WriteOptions;
use linkml_map_pipeline::load_transform_specs_scanned;

// ── Top-level CLI ─────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
// PARITY: upstream's group has no `--version` (cli.py L57 comments out `click.version_option`),
// so it is an unknown option (see `click_parser`).
#[command(
    name = "linkml-tr-rs",
    about = "LinkML transformation engine (Rust port of linkml-tr)",
    long_about = None,
)]
struct Cli {
    /// Suppress warnings; only report errors.
    #[arg(short = 'q', long = "quiet", action = clap::ArgAction::SetTrue)]
    quiet: bool,

    /// Increase log verbosity; repeat for debug.
    #[arg(short = 'v', long = "verbose", action = clap::ArgAction::Count)]
    verbose: u8,

    #[command(subcommand)]
    command: Commands,
}

// ── Logging ──────────────────────────────────────────────────────────────────
//
// PARITY: upstream `src/linkml_map/cli/cli.py` (commit `c69db3e0fe`) declares
// `-v/--verbose` (count) and `-q/--quiet` (is_flag) as group-level options, so
// they precede the subcommand; after it click refuses them (`No such option '-v'`,
// exit status 2), so they are not `global` in clap either. The resolved root
// level ladder is: (none) -> WARNING, -q -> ERROR, -v -> INFO, -vv -> DEBUG.
// Upstream's `main()` body sets the verbose level first, then overrides to
// ERROR when `quiet` is truthy, so `-q` wins when both flags are passed. We
// mirror that precedence exactly in `resolve_log_level` below.

/// Resolve the global `log::LevelFilter` from the CLI verbosity flags.
fn resolve_log_level(verbose: u8, quiet: bool) -> log::LevelFilter {
    let level = match verbose {
        0 => log::LevelFilter::Warn,
        1 => log::LevelFilter::Info,
        _ => log::LevelFilter::Debug,
    };
    if quiet {
        log::LevelFilter::Error
    } else {
        level
    }
}

/// Minimal `log::Log` implementation for the CLI: Python's `logging.lastResort`.
///
/// PARITY: upstream's `main()` sets the root logger's level but installs no handler
/// (cli.py L59-69), so a record that passes the level goes to `logging.lastResort`, a
/// `StreamHandler` on stderr at level `WARNING` with the default `%(message)s` format: a
/// warning or error is its bare message, and an info or debug record is never printed,
/// whatever `-v` says. `-q` (root level `ERROR`) still hides warnings, through the global
/// `log::set_max_level` set in `main`. Writing to stderr keeps log output off the `-o -`
/// stdout data path.
struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        // A row mapped on a worker holds its records back, to be replayed in input order.
        if self.enabled(record.metadata()) && !linkml_map_core::log_capture::try_capture(record) {
            eprintln!("{}", record.args());
        }
    }

    fn flush(&self) {}
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Transform a source data file using a LinkML transformation spec.
    MapData(Box<MapDataArgs>),
    /// Derive a target schema from a transformation spec.
    DeriveSchema(DeriveSchemaArgs),
    /// Compiles a schema to another representation (upstream `linkml-map compile`).
    Compile(CompileArgs),
    /// Invert a transformation specification (upstream `linkml-map invert`).
    Invert(InvertArgs),
    /// Validate transformation specification YAML files.
    ///
    /// Checks each file against the TransformationSpecification model and, when a source
    /// and/or target schema is given or detectable from the spec, that class names, slot
    /// names and populated_from references resolve against them. Exits with code 1 if
    /// any file has validation errors.
    // PARITY: click knows the command only as `validate-spec`; `validate` is
    // `No such command 'validate'.` (cli.py L657).
    #[command(name = "validate-spec")]
    Validate(ValidateArgs),
}

// ── map-data ──────────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
#[command(args_override_self = true)]
struct MapDataArgs {
    /// Path to transformer specification file or directory. Can be repeated: the files are
    /// merged into one specification (class derivations appended in order, enum, slot and
    /// class-default derivations united by name), as upstream's `_load_specs`.
    // PARITY: click declares only the names upstream gives each option (cli.py L72-143);
    // any other spelling is `No such option`.
    #[arg(
        short = 'T',
        long = "transformer-specification",
        value_name = "SPEC",
        action = clap::ArgAction::Append
    )]
    spec: Vec<String>,

    /// Path to source schema.
    #[arg(short = 's', long = "schema", value_name = "SCHEMA")]
    source_schema: Option<String>,

    /// Path to target schema (required for nested object_derivations). When omitted no
    /// target schema is used (as upstream).
    #[arg(long = "target-schema", value_name = "TARGET_YAML")]
    target_schema: Option<String>,

    /// Output file. Omit it, or pass `-`, to write to stdout (YAML unless
    /// --output-format says otherwise).
    #[arg(short = 'o', long = "output", value_name = "OUT_FILE")]
    output: Option<String>,

    /// Source type/class name for the input data.
    /// For a single tabular file: the table the file holds (default: its file stem);
    /// only class derivations reading that table stream it. For a directory: the
    /// source type used for every class derivation (default: each one's own table).
    /// For YAML/JSON input, when omitted the engine resolves it from the first
    /// class_derivation.
    #[arg(long = "source-type", value_name = "CLASS")]
    source_class: Option<String>,

    /// Input format override (a flag of this port only; upstream has none).
    /// One of: auto, csv, tsv, json, jsonl, yaml.
    /// `auto` (the default) reads input as upstream: a `.tsv`/`.csv` table, a directory
    /// of tables, or else one YAML/JSON object (`.jsonl` included, unless
    /// --rust-extensions). `jsonl` streams the file one record per line.
    #[arg(long = "input-format", value_name = "FMT", default_value = "auto")]
    input_format: String,

    /// Output format: yaml, json, jsonl, tsv, csv, parquet or duckdb (the last two need a
    /// build with `--features columnar` and an output file). Defaults to yaml for single
    /// objects, or inferred from the output file extension.
    // PARITY: a `click.Choice` (case-sensitive): any other value is a usage error, checked
    // in `check_click_params`.
    #[arg(short = 'f', long = "output-format", value_name = "FMT")]
    output_format: Option<String>,

    /// Number of records to process per chunk (for streaming output).
    // PARITY: click's `INT` is Python's `int(value)` (whitespace, `+`, `_` between digits
    // and any Unicode decimal digits accepted; checked in `check_click_params`); `0` and
    // negative sizes reach `more_itertools.chunked` (see `MultiStreamWriter::write_all`).
    #[arg(
        long = "chunk-size",
        value_name = "N",
        default_value = "1000",
        allow_negative_numbers = true
    )]
    chunk_size: String,

    /// Table name for DuckDB output. Defaults to the output file's stem.
    #[arg(long = "table-name", value_name = "NAME")]
    table_name: Option<String>,

    /// Additional output files. Format inferred from extension. Can be repeated.
    /// Ignored for single YAML/JSON object input, as upstream.
    #[arg(short = 'O', long = "additional-output", value_name = "FILE", action = clap::ArgAction::Append)]
    additional_output: Vec<String>,

    /// Number of rayon worker threads.
    /// 0 (default) uses the rayon global pool size (≈ number of logical CPUs).
    #[arg(long = "workers", value_name = "N", default_value_t = 0)]
    workers: usize,

    /// Write output rows in the same order as the input (default: ordered).
    /// Pass --unordered for maximum throughput (output order undefined).
    #[arg(long = "unordered", default_value_t = false)]
    unordered: bool,

    /// Continue after row-level transformation errors. Each error is reported
    /// immediately; a clean run with any failed rows exits non-zero.
    #[arg(long = "continue-on-error", default_value_t = false)]
    continue_on_error: bool,

    /// Write the resolved (merged + filtered) spec to this file path as a side-effect.
    #[arg(long = "emit-spec", value_name = "PATH")]
    emit_spec: Option<String>,

    /// Python file containing functions tagged with `@safe_function` (upstream; repeatable).
    /// This port cannot run Python, so a run that names one fails once the files are
    /// checked.
    #[arg(short = 'F', long = "functions", value_name = "PATH", action = clap::ArgAction::Append)]
    functions: Vec<String>,

    /// Raise an error when an expression references a name that is not a slot
    /// on the source class, or a value for an enum-ranged target slot matches no
    /// permissible value, or more than one. Recommended for real data transforms;
    /// the default warns and carries on for backward compatibility.
    #[arg(long = "strict", default_value_t = false, overrides_with = "no_strict")]
    strict: bool,

    /// Disable strict mode (the default).
    #[arg(long = "no-strict", overrides_with = "strict")]
    no_strict: bool,

    /// Allow unrestricted evaluation of expressions: `expr:` blocks of Python
    /// statements run with the source object as `src`, and an expression the
    /// safe evaluator rejects yields null instead of an error. Only use this with
    /// trusted specifications. The default is the restricted evaluator.
    #[arg(
        long = "unrestricted-eval",
        default_value_t = false,
        overrides_with = "no_unrestricted_eval"
    )]
    unrestricted_eval: bool,

    /// Use the restricted evaluator (the default).
    #[arg(long = "no-unrestricted-eval", overrides_with = "unrestricted_eval")]
    no_unrestricted_eval: bool,

    /// Enable this port's extensions, which upstream linkml-map does not have:
    /// `aggregation_operation` on a slot derivation, the `_source_class` virtual slot
    /// and `expr:` binding, `molecular_weight` / `valence` in a `unit_conversion`,
    /// `.jsonl`/`.ndjson` input streamed one record per line, and `.jsonl` tables in an
    /// input directory. Off by default: everything behaves as upstream.
    #[arg(long = "rust-extensions", default_value_t = false)]
    rust_extensions: bool,
    /// Only process class_derivations matching this class name.
    ///
    /// The derivation's `name` is matched, not its `populated_from`. A name that
    /// matches no class derivation is an error.
    #[arg(long = "entity", value_name = "NAME")]
    entity: Option<String>,

    /// Input data file, or a directory of tables for multi-table joins.
    ///
    /// A single file (default) is transformed row-by-row. A *directory* enables
    /// multi-table mode: each file is a named table matched by filename stem, every
    /// class derivation streams its own table in spec order (one with no file is
    /// skipped), and every table referenced by a spec `joins:` block is loaded into
    /// a lookup index (CSV, TSV or JSON tables only, as upstream) so `{Table.col}` join
    /// references resolve. A row whose join key has a value fails when the joined table
    /// has no file, as upstream; a row with no key value resolves to null.
    // PARITY: click reports a missing argument itself (`check_click_params`).
    #[arg(value_name = "INPUT_DATA")]
    input: Option<String>,
}

// ── derive-schema ─────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
#[command(args_override_self = true)]
struct DeriveSchemaArgs {
    /// Path to transformer specification file or directory. Can be repeated.
    #[arg(
        short = 'T',
        long = "transformer-specification",
        value_name = "SPEC",
        action = clap::ArgAction::Append
    )]
    spec: Vec<String>,

    /// The source schema (upstream's positional `SCHEMA`).
    // PARITY: click reports a missing argument itself (`check_click_params`); upstream
    // has no `-s` for it (cli.py L590-600).
    #[arg(value_name = "SCHEMA")]
    schema: Option<String>,

    /// Output file. Defaults to stdout.
    #[arg(short = 'o', long = "output", value_name = "OUT_YAML")]
    output: Option<String>,
}

// ── compile ───────────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
#[command(args_override_self = true)]
struct CompileArgs {
    /// Output file. Defaults to stdout.
    #[arg(short = 'o', long = "output", value_name = "OUTPUT")]
    output: Option<String>,

    /// Path to transformer specification file or directory. Can be repeated.
    #[arg(
        short = 'T',
        long = "transformer-specification",
        value_name = "SPEC",
        action = clap::ArgAction::Append
    )]
    spec: Vec<String>,

    /// Path to source schema.
    #[arg(short = 's', long = "schema", value_name = "SCHEMA")]
    schema: Option<String>,

    /// Target representation: `python` (the default) or `markdown`.
    #[arg(long = "target", value_name = "TARGET", default_value = "python")]
    target: String,
}

// ── invert ────────────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
#[command(args_override_self = true)]
struct InvertArgs {
    /// Transformation specification file or directory (-T; repeatable, as upstream).
    #[arg(
        short = 'T',
        long = "transformer-specification",
        value_name = "SPEC",
        action = clap::ArgAction::Append
    )]
    spec: Vec<String>,

    /// Source LinkML schema (upstream's positional `SCHEMA`).
    // PARITY: click reports a missing argument itself (`check_click_params`); upstream
    // has no `-s` for it (cli.py L625-640).
    #[arg(value_name = "SCHEMA")]
    schema: Option<String>,

    /// Output file. Defaults to stdout.
    #[arg(short = 'o', long = "output", value_name = "OUT_YAML")]
    output: Option<String>,

    /// Strict mode: refuse a slot derivation whose expression is not a bare slot name
    /// (the default); `--no-strict` drops it instead.
    #[arg(long = "strict", overrides_with = "no_strict")]
    _strict: bool,

    #[arg(long = "no-strict", overrides_with = "_strict", hide = true)]
    no_strict: bool,
}

// ── validate ──────────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
#[command(args_override_self = true)]
struct ValidateArgs {
    /// Transformation specification YAML files or directories of them (as upstream:
    /// `validate-spec SPEC_FILES...`). Each is validated on its own; with --merge they
    /// are merged into one spec first.
    // PARITY: click reports a missing argument itself (`check_click_params`).
    #[arg(value_name = "SPEC_FILES")]
    spec_files: Vec<String>,

    /// Source LinkML schema YAML file. Overrides the spec's own `source_schema`
    /// (auto-detected from paths and URLs only). Validation can run source-only,
    /// target-only, or both.
    // PARITY: no `-s` upstream (cli.py L668).
    #[arg(long = "source-schema", value_name = "SCHEMA_YAML")]
    source_schema: Option<String>,

    /// Target LinkML schema YAML file. Overrides the spec's own `target_schema`.
    #[arg(long = "target-schema", value_name = "TARGET_YAML")]
    target_schema: Option<String>,

    /// Treat warnings as errors (and unresolved expression references as errors).
    #[arg(long = "strict", default_value_t = false)]
    strict: bool,

    /// Suppress warning output.
    #[arg(long = "no-warnings", default_value_t = false)]
    no_warnings: bool,

    /// Merge all spec files into one before validating. Supports directories.
    #[arg(long = "merge", default_value_t = false)]
    merge: bool,

    /// With --merge, validate only this class derivation.
    #[arg(long = "entity", value_name = "NAME")]
    entity: Option<String>,

    /// With --merge, write the resolved (merged and filtered) spec to this path;
    /// `-` for stdout.
    #[arg(long = "emit-spec", value_name = "FILE")]
    emit_spec: Option<String>,

    /// Print the class_derivation names of the merged spec (sorted, one per line) and
    /// exit, skipping schema-binding validation.
    #[arg(long = "list-entities", default_value_t = false)]
    list_entities: bool,
}

// ── Subcommand dispatch ───────────────────────────────────────────────────────

/// Upstream's `-f/--output-format` choices (`click.Choice`, case-sensitive).
const OUTPUT_FORMATS: &[&str] = &["yaml", "json", "jsonl", "tsv", "csv", "parquet", "duckdb"];

/// `map-data`'s click checks, in declaration order (cli.py L72-143).
const MAP_DATA_PARAMS: &[Param] = &[
    Param {
        ids: &["output_format"],
        hint: "'--output-format' / '-f'",
        argument: false,
        required: false,
        check: Check::Choice(OUTPUT_FORMATS),
    },
    Param {
        ids: &["chunk_size"],
        hint: "'--chunk-size'",
        argument: false,
        required: false,
        check: Check::Int,
    },
    Param {
        ids: &["emit_spec"],
        hint: "'--emit-spec'",
        argument: false,
        required: false,
        check: Check::Path {
            exists: false,
            dir_okay: false,
            writable: true,
        },
    },
    Param {
        ids: &["functions"],
        hint: "'-F' / '--functions'",
        argument: false,
        required: false,
        check: Check::Path {
            exists: true,
            dir_okay: false,
            writable: false,
        },
    },
    Param {
        ids: &["input"],
        hint: "'INPUT_DATA'",
        argument: true,
        required: true,
        check: Check::None,
    },
];

/// `derive-schema`'s and `invert`'s positional `SCHEMA` (cli.py L596, L631); `-s` is the
/// port's spelling of it.
const SCHEMA_ARGUMENT: &[Param] = &[Param {
    ids: &["schema"],
    hint: "'SCHEMA'",
    argument: true,
    required: true,
    check: Check::None,
}];

/// `validate-spec`'s click checks, in declaration order (cli.py L657-693).
const VALIDATE_SPEC_PARAMS: &[Param] = &[
    Param {
        ids: &["emit_spec"],
        hint: "'--emit-spec'",
        argument: false,
        required: false,
        check: Check::Path {
            exists: false,
            dir_okay: false,
            writable: false,
        },
    },
    Param {
        ids: &["source_schema"],
        hint: "'--source-schema'",
        argument: false,
        required: false,
        check: Check::Path {
            exists: true,
            dir_okay: true,
            writable: false,
        },
    },
    Param {
        ids: &["target_schema"],
        hint: "'--target-schema'",
        argument: false,
        required: false,
        check: Check::Path {
            exists: true,
            dir_okay: true,
            writable: false,
        },
    },
    Param {
        ids: &["spec_files"],
        hint: "'SPEC_FILES...'",
        argument: true,
        required: true,
        check: Check::Path {
            exists: true,
            dir_okay: true,
            writable: false,
        },
    },
];

/// The `--chunk-size` click's `INT` has accepted, clamped to an `i64` (a size beyond that
/// never ends a chunk either way).
fn chunk_size(text: &str) -> i64 {
    use linkml_map_core::value::Value;
    match linkml_map_core::expr::python_int_value(text) {
        Some(Value::Int(n)) => n,
        Some(Value::BigInt(_)) if text.trim_start().starts_with('-') => i64::MIN,
        _ => i64::MAX,
    }
}

async fn dispatch_map_data(args: MapDataArgs) -> Result<()> {
    // `SchemaView(schema)` reads the imports closure in `_pre_flight_validate`.
    linkml_map_schemaview::note_imports_load_after_rawloader();
    // PARITY: cli.py `map_data` L190-195 loads `-F` modules first, by importing them. This
    // port cannot run Python, so a run that names one stops here, after click's checks.
    if let Some(path) = args.functions.first() {
        anyhow::bail!(
            "--functions is not supported: linkml-tr-rs cannot load the Python extension \
             module {path}"
        );
    }
    // PARITY: `SchemaView(None)` (cli.py L379, L494) fails before the specs are loaded.
    let Some(source_schema) = args.source_schema else {
        anyhow::bail!("AttributeError: 'NoneType' object has no attribute 'name'");
    };
    // Validate format strings early (before building config) so we get a
    // clean error message rather than a confusing anyhow chain.
    parse_format_str(&args.input_format)?;
    let output_format = args.output_format.unwrap_or_else(|| "auto".to_owned());
    parse_format_str(&output_format)?;

    let cfg = MapDataConfig {
        specs: args.spec,
        source_schema,
        target_schema: args.target_schema,
        output: args.output.unwrap_or_else(|| "-".to_owned()),
        source_class: args.source_class,
        input_format: args.input_format,
        output_format,
        workers: args.workers,
        unordered: args.unordered,
        // `check_click_params` has refused a run without it.
        input: args.input.unwrap_or_default(),
        write_options: WriteOptions {
            table_name: args.table_name,
            chunk_size: Some(chunk_size(&args.chunk_size)),
            additional_outputs: args.additional_output.iter().map(PathBuf::from).collect(),
            ..WriteOptions::default()
        },
        strict: args.strict,
        unrestricted_eval: args.unrestricted_eval,
        rust_extensions: args.rust_extensions,
        entity: args.entity,
        emit_spec: args.emit_spec,
    };

    run_map_data_config_with_options(cfg, args.continue_on_error).await?;
    Ok(())
}

/// `compile`: upstream `cli.py::compile` (L555-590). `dump_output(text, None, output)` writes
/// the text as it is, to stdout when no (or an empty) output path is given.
fn dispatch_compile(args: CompileArgs) -> Result<()> {
    // `SchemaView(schema)` reads the imports closure in `_pre_flight_validate`.
    linkml_map_schemaview::note_imports_load_after_rawloader();
    let text = run_compile(&CompileOptions {
        spec_files: args.spec,
        schema: args.schema,
        target: args.target,
    })?;
    write_output(args.output.as_deref(), &text)
}

/// `dump_output`'s last step: `sys.stdout.write(text)` without a file path, else
/// `open(file_path, "w")` and write.
fn write_output(output: Option<&str>, text: &str) -> Result<()> {
    match output.filter(|p| !p.is_empty()) {
        None => {
            use std::io::Write as _;
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(text.as_bytes())?;
            stdout.flush()?;
        }
        Some(path) => {
            std::fs::write(path, text).map_err(|e| linkml_map_pipeline::py_open_error(&e, path))?
        }
    }
    Ok(())
}

/// `derive-schema`: upstream `cli.py::derive_schema` (L593-624).
fn dispatch_derive_schema(args: DeriveSchemaArgs) -> Result<()> {
    // `_load_specs`, `_pre_flight_validate`, then `SchemaView(schema)`: a spec that cannot be
    // loaded fails first.
    let (spec, messages) = load_transform_specs_scanned(&args.spec, false)?;
    // `check_click_params` has refused a run without a schema.
    let schema = args.schema.unwrap_or_default();
    linkml_map_cli::validate_spec::pre_flight_validate(&spec, messages, &schema)?;
    let (text, source_file) = linkml_map_pipeline::read_loadable_schema(&schema)?;
    // PARITY: cli.py `derive_schema` builds `SchemaMapper` over a plain
    // `SchemaView(schema)`; `source_schema_patches` are not applied to it.
    let mut mapper = SchemaMapper::new(linkml_map_core::inference::SchemaView::from_yaml_str(
        &text,
        source_file.as_deref(),
    )?);
    let schema_doc = mapper.derive_schema(&spec)?;
    // PARITY: cli.py `derive-schema` writes `yaml_dumper.dumps(schema)`, i.e.
    // `yaml.dump(..., Dumper=SafeDumper, sort_keys=False, allow_unicode=True)`.
    let yaml = linkml_map_io::pyyaml::dump_yaml(
        &schema_doc,
        linkml_map_io::pyyaml::DumpOptions {
            sort_keys: false,
            ..Default::default()
        },
    );

    if let Some(output) = &args.output {
        std::fs::write(output, yaml)?;
    } else {
        print!("{yaml}");
    }
    Ok(())
}

/// `invert`: upstream `cli.py::invert`. An exception upstream does not catch is a
/// traceback and exit status 1; the message goes to stderr.
fn dispatch_invert(args: InvertArgs) -> Result<()> {
    let opts = InvertOptions {
        spec_files: args.spec,
        schema: args.schema.unwrap_or_default(),
        output: args.output,
        strict: !args.no_strict,
    };
    match run_invert(&opts) {
        Ok(yaml) => {
            match &opts.output {
                Some(path) => std::fs::write(path, yaml)?,
                None => print!("{yaml}"),
            }
            Ok(())
        }
        Err(message) => {
            // PARITY: upstream dies with the traceback whose last line this is, as every
            // other command's error (see `report_error`).
            eprintln!("Error: {message}");
            std::process::exit(1);
        }
    }
}

/// `validate-spec`: upstream `cli.py::validate_spec_cmd` (see `linkml_map_cli::validate_spec`).
fn dispatch_validate(args: ValidateArgs) -> Result<()> {
    let opts = ValidateSpecOptions {
        spec_files: args.spec_files,
        source_schema: args.source_schema,
        target_schema: args.target_schema,
        strict: args.strict,
        no_warnings: args.no_warnings,
        merge: args.merge,
        entity: args.entity,
        emit_spec: args.emit_spec,
        list_entities: args.list_entities,
    };
    let code = run_validate_spec(
        &opts,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    );
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// click's checks for the subcommand in `matches` (a usage error and exit status 2).
fn check_click_params(matches: &clap::ArgMatches) {
    match matches.subcommand() {
        Some(("map-data", m)) => {
            click_params::check_or_exit("map-data", "INPUT_DATA", m, MAP_DATA_PARAMS)
        }
        Some(("derive-schema", m)) => {
            click_params::check_or_exit("derive-schema", "SCHEMA", m, SCHEMA_ARGUMENT);
        }
        Some(("invert", m)) => click_params::check_or_exit("invert", "SCHEMA", m, SCHEMA_ARGUMENT),
        Some(("validate-spec", m)) => {
            click_params::check_or_exit("validate-spec", "SPEC_FILES...", m, VALIDATE_SPEC_PARAMS)
        }
        _ => {}
    }
}

// ── Entry point ───────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() {
    // The schema loaders of `linkml-map-core` read a schema document as linkml-runtime does,
    // with its errors (libyaml's, and those of building the `SchemaDefinition`).
    linkml_map_core::schema::imports::set_schema_loader(
        linkml_map_schemaview::schema_document_json,
    );
    // PARITY: click parses the whole command line (unknown options, a missing option value)
    // before it checks any parameter, and refuses extra positionals after those checks.
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let lossy: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let parsed = click_parser::parse(&Cli::command(), &lossy).unwrap_or_else(|e| {
        eprintln!("{}", e.text());
        std::process::exit(2);
    });
    let kept = args
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !parsed.drop.contains(i))
        .map(|(_, a)| a);
    let matches = Cli::command().get_matches_from(kept);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    check_click_params(&matches);
    if let Some(extra) = parsed.extra {
        eprintln!("{}", extra.text());
        std::process::exit(2);
    }

    // Install the logger and apply the verbosity flags before dispatch.
    let filter = resolve_log_level(cli.verbose, cli.quiet);
    // `set_logger` returns `Err` if a logger is already installed (e.g. a test
    // process invoking `main` more than once); ignore that and just apply the
    // level filter for this invocation.
    let _ = log::set_logger(&StderrLogger);
    log::set_max_level(filter);

    let result = match cli.command {
        Commands::MapData(args) => dispatch_map_data(*args).await,
        Commands::Compile(args) => dispatch_compile(args),
        Commands::DeriveSchema(args) => dispatch_derive_schema(args),
        Commands::Invert(args) => dispatch_invert(args),
        Commands::Validate(args) => dispatch_validate(args),
    };
    if let Err(err) = result {
        report_error(&err);
        std::process::exit(1);
    }
}

/// End a failed run the way upstream's CLI does: one `Error: <message>` line. A
/// `click.ClickException` prints exactly this line; any other exception ends its
/// traceback with `Type: str(exc)`, which is the message here (`Error: ValueError:
/// ...`).
fn report_error(err: &anyhow::Error) {
    // PARITY: cli.py `_map_data_streaming` / `_map_data_single` end a run whose errors were
    // reported as they happened with `click.echo(f"\n{n} transformation error(s)")` and
    // `SystemExit(1)`: no `Error:` prefix.
    if let Some(count) = err.downcast_ref::<linkml_map_pipeline::TransformationErrorCount>() {
        eprintln!("\n{count}");
        return;
    }
    // PARITY: cli.py `_map_data_single` L404-408: under `--continue-on-error` the object's
    // `TransformationError` is reported as the one error, then `SystemExit(1)`.
    if let Some(error) = err.downcast_ref::<linkml_map_pipeline::SingleObjectTransformationError>()
    {
        eprintln!("\n1 transformation error:\n  - {error}");
        return;
    }
    eprintln!(
        "Error: {}",
        linkml_map_pipeline::upstream_error_message(err)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// The command is `validate-spec` only, as upstream's click group knows it.
    #[test]
    fn test_validate_spec_is_the_only_name() {
        let cli = Cli::try_parse_from(["linkml-tr-rs", "validate-spec", "spec.yaml"]).unwrap();
        assert!(matches!(cli.command, Commands::Validate(_)));
        assert!(Cli::try_parse_from(["linkml-tr-rs", "validate", "spec.yaml"]).is_err());
    }

    /// `validate-spec`'s schema options are long-only and the specs are positional.
    #[test]
    fn test_validate_spec_full_flags() {
        let args = Cli::try_parse_from([
            "linkml-tr-rs",
            "validate-spec",
            "spec.yaml",
            "--source-schema",
            "source.yaml",
            "--target-schema",
            "target.yaml",
            "--strict",
        ]);
        assert!(args.is_ok(), "{args:?}");
        let cli = args.unwrap();
        match cli.command {
            Commands::Validate(v) => {
                assert_eq!(v.spec_files, ["spec.yaml"]);
                assert_eq!(v.source_schema.unwrap(), "source.yaml");
                assert_eq!(v.target_schema.unwrap(), "target.yaml");
                assert!(v.strict);
            }
            _ => panic!("expected Validate, got something else"),
        }
        for flag in ["-s", "-T", "--specification"] {
            assert!(
                Cli::try_parse_from(["linkml-tr-rs", "validate-spec", flag, "x.yaml"]).is_err(),
                "{flag}"
            );
        }
    }

    /// Upstream's `validate-spec SPEC_FILES... [options]`: positional files (several),
    /// the merge options and the warning switches.
    #[test]
    fn test_validate_spec_upstream_surface() {
        let args = Cli::try_parse_from([
            "linkml-tr-rs",
            "validate-spec",
            "a.yaml",
            "dir/",
            "--merge",
            "--entity",
            "Person",
            "--emit-spec",
            "-",
            "--no-warnings",
            "--list-entities",
            "--source-schema",
            "s.yaml",
        ])
        .unwrap();
        match args.command {
            Commands::Validate(v) => {
                assert_eq!(v.spec_files, ["a.yaml", "dir/"]);
                assert!(v.merge && v.no_warnings && v.list_entities && !v.strict);
                assert_eq!(v.entity.as_deref(), Some("Person"));
                assert_eq!(v.emit_spec.as_deref(), Some("-"));
            }
            _ => panic!("expected Validate"),
        }
        // A missing `SPEC_FILES` is click's usage error, given by `check_click_params`.
        assert!(Cli::try_parse_from(["linkml-tr-rs", "validate-spec"]).is_ok());
    }

    /// Each of `-q`, `--quiet`, `-v`, `--verbose` placed BEFORE a subcommand
    /// parses successfully and does NOT consume the subcommand. This pins the
    /// upstream bug fixed in `c69db3e0fe` (a value-taking `-q` swallowed the
    /// subcommand and printed group help instead of running).
    #[test]
    fn test_logging_flags_do_not_consume_subcommand() {
        for flag in ["-q", "--quiet", "-v", "--verbose"] {
            let args = Cli::try_parse_from(["linkml-tr-rs", flag, "validate-spec", "spec.yaml"]);
            assert!(
                args.is_ok(),
                "{flag} before a subcommand should parse: {args:?}"
            );
            let cli = args.unwrap();
            assert!(
                matches!(cli.command, Commands::Validate(_)),
                "{flag} swallowed the subcommand"
            );
        }
    }

    /// `--strict/--no-strict` and `--unrestricted-eval/--no-unrestricted-eval`
    /// parse as upstream's click flag pairs: the last one given wins.
    #[test]
    fn test_map_data_flag_pairs() {
        let base = [
            "linkml-tr-rs",
            "map-data",
            "-T",
            "s.yaml",
            "-s",
            "src.yaml",
            "in.tsv",
        ];
        let parse = |extra: &[&str]| {
            let argv: Vec<&str> = base.iter().chain(extra).copied().collect();
            match Cli::try_parse_from(argv)
                .expect("map-data should parse")
                .command
            {
                Commands::MapData(m) => *m,
                _ => panic!("expected MapData"),
            }
        };
        assert!(!parse(&[]).strict);
        assert!(parse(&["--strict"]).strict);
        assert!(!parse(&["--strict", "--no-strict"]).strict);
        assert!(parse(&["--no-strict", "--strict"]).strict);
        assert!(
            !parse(&[]).unrestricted_eval,
            "restricted is the upstream default"
        );
        assert!(parse(&["--unrestricted-eval"]).unrestricted_eval);
        assert!(!parse(&["--unrestricted-eval", "--no-unrestricted-eval"]).unrestricted_eval);
        assert!(parse(&["--no-unrestricted-eval", "--unrestricted-eval"]).unrestricted_eval);
        assert!(
            !parse(&[]).rust_extensions,
            "upstream behaviour is the default"
        );
        assert!(parse(&["--rust-extensions"]).rust_extensions);
    }

    /// `-v` accumulates: `-vv` yields `verbose == 2`.
    #[test]
    fn test_verbose_counts() {
        let cli = Cli::try_parse_from(["linkml-tr-rs", "-vv", "validate-spec", "spec.yaml"])
            .expect("-vv should parse");
        assert_eq!(cli.verbose, 2);
        assert!(!cli.quiet);
    }

    /// The flag -> level ladder pins upstream's exact mapping:
    /// (none) -> WARN, -q -> ERROR, -v -> INFO, -vv -> DEBUG, and -q wins
    /// over -v when both are passed.
    #[test]
    fn test_resolve_log_level_ladder() {
        use log::LevelFilter;
        assert_eq!(resolve_log_level(0, false), LevelFilter::Warn);
        assert_eq!(resolve_log_level(0, true), LevelFilter::Error);
        assert_eq!(resolve_log_level(1, false), LevelFilter::Info);
        assert_eq!(resolve_log_level(2, false), LevelFilter::Debug);
        // Quiet wins over verbose when both are passed (upstream applies the
        // quiet override after the verbose ladder).
        assert_eq!(resolve_log_level(2, true), LevelFilter::Error);
    }

    fn parse_map_data(extra: &[&str]) -> MapDataArgs {
        let mut argv = vec!["linkml-tr-rs", "map-data", "-T", "t.yaml", "-s", "s.yaml"];
        argv.extend_from_slice(extra);
        argv.push("input.tsv");
        match Cli::try_parse_from(argv)
            .expect("map-data args should parse")
            .command
        {
            Commands::MapData(args) => *args,
            other => panic!("expected MapData, got {other:?}"),
        }
    }

    /// Upstream's `map-data -T` is repeatable (`multiple=True`), its long name is
    /// `--transformer-specification` and the schema option is `-s/--schema`; no other
    /// spelling parses. `--emit-spec` and `-F/--functions` (repeatable) parse.
    #[test]
    fn test_map_data_upstream_option_names() {
        let args = parse_map_data(&[
            "--transformer-specification",
            "b.yaml",
            "-T",
            "dir/",
            "--emit-spec",
            "out.yaml",
            "-F",
            "f.py",
            "--functions",
            "g.py",
        ]);
        assert_eq!(args.spec, ["t.yaml", "b.yaml", "dir/"]);
        assert_eq!(args.emit_spec.as_deref(), Some("out.yaml"));
        assert_eq!(args.functions, ["f.py", "g.py"]);
        for flag in ["-s", "--schema"] {
            let cli = Cli::try_parse_from(["linkml-tr-rs", "map-data", flag, "x.yaml", "in.tsv"])
                .unwrap();
            match cli.command {
                Commands::MapData(m) => assert_eq!(m.source_schema.as_deref(), Some("x.yaml")),
                _ => panic!("expected MapData"),
            }
        }
        for flag in ["--source-schema", "--specification", "--source-class"] {
            assert!(
                Cli::try_parse_from(["linkml-tr-rs", "map-data", flag, "x", "in.tsv"]).is_err(),
                "{flag}"
            );
        }
        // As click, an option given twice keeps its last value.
        let args = parse_map_data(&["-f", "json", "-f", "csv"]);
        assert_eq!(args.output_format.as_deref(), Some("csv"));
    }

    /// `-v`/`-q` belong to the group, as upstream's click group options: after the
    /// subcommand they are unknown options.
    #[test]
    fn test_logging_flags_after_subcommand_are_refused() {
        for flag in ["-v", "-q"] {
            let err = Cli::try_parse_from(["linkml-tr-rs", "validate-spec", flag, "spec.yaml"])
                .unwrap_err();
            assert_eq!(err.exit_code(), 2, "{flag}");
        }
    }

    /// `derive-schema` and `invert` take the schema as upstream's positional `SCHEMA` only.
    #[test]
    fn test_derive_schema_positional_schema() {
        let cli = Cli::try_parse_from([
            "linkml-tr-rs",
            "derive-schema",
            "-T",
            "a.yaml",
            "-T",
            "b.yaml",
            "s.yaml",
        ])
        .unwrap();
        match cli.command {
            Commands::DeriveSchema(d) => {
                assert_eq!(d.spec, ["a.yaml", "b.yaml"]);
                assert_eq!(d.schema.as_deref(), Some("s.yaml"));
            }
            _ => panic!("expected DeriveSchema"),
        }
        for command in ["derive-schema", "invert"] {
            for flag in ["-s", "--source-schema", "--specification"] {
                assert!(
                    Cli::try_parse_from(["linkml-tr-rs", command, "-T", "a.yaml", flag, "s.yaml"])
                        .is_err(),
                    "{command} {flag}"
                );
            }
        }
    }

    /// Upstream names the flag `--source-type`.
    /// Port of the flag used throughout upstream `tests/test_cli/test_cli_tabular.py`.
    #[test]
    fn test_source_type_parses() {
        let args = parse_map_data(&["--source-type", "Person"]);
        assert_eq!(args.source_class.as_deref(), Some("Person"));
        assert_eq!(parse_map_data(&[]).source_class, None);
    }

    /// Upstream `map-data` options: `-o` optional, `-f`, `--chunk-size`, repeatable `-O`.
    #[test]
    fn test_output_options_match_upstream() {
        let args = parse_map_data(&[]);
        assert_eq!(args.output, None, "-o is optional (stdout)");
        assert_eq!(chunk_size(&args.chunk_size), 1000);
        assert_eq!(args.output_format, None);
        assert!(args.additional_output.is_empty());

        let args = parse_map_data(&[
            "-o",
            "out.jsonl",
            "-f",
            "csv",
            "--chunk-size",
            "7",
            "-O",
            "a.tsv",
            "-O",
            "b.json",
        ]);
        assert_eq!(args.output.as_deref(), Some("out.jsonl"));
        assert_eq!(args.output_format.as_deref(), Some("csv"));
        assert_eq!(chunk_size(&args.chunk_size), 7);
        assert_eq!(chunk_size(" +1_0 "), 10);
        assert_eq!(chunk_size("-99999999999999999999999"), i64::MIN);
        assert_eq!(args.additional_output, ["a.tsv", "b.json"]);
    }
}
