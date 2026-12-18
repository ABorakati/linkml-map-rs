//! Async streaming loaders that produce [`Value`] items from files.
//!
//! # Format behaviour
//!
//! | Format | Streaming | Item shape |
//! |--------|-----------|-----------|
//! | CSV    | ✓ row-by-row | `Value::Map` keyed by header column names, read as upstream's `CsvLoader` does (`delimited.rs`); text unless hinted numeric |
//! | TSV    | ✓ row-by-row | same as CSV |
//! | JSONL  | ✓ line-by-line | one `Value` per line |
//! | JSON   | whole-file | array → one `Value` per element; object → single `Value` |
//! | YAML   | whole-file | PyYAML `safe_load` semantics (YAML 1.1 scalars); array → one `Value` per element |
//!
//! [`load_stream`] does no type coercion. The schema-aware entry points accept
//! precomputed numeric column hints, which lets CSV/TSV inputs coerce exactly
//! the numeric-ranged columns, as upstream does through its source schema
//! (and consequently preserves e.g. ZIP codes and enum values).

use std::collections::{HashSet, VecDeque};
use std::path::Path;

use anyhow::{Context, Result};
use futures::stream::{self, BoxStream, StreamExt};
use linkml_map_core::pyyaml::LoadError;
use linkml_map_core::value::Value;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use crate::delimited::{CsvError, CsvReader, DictReader, NewlineTranslator};
use crate::format::Format;
use crate::yaml_load::{safe_load, safe_load_file};

// ─── Public API ─────────────────────────────────────────────────────────────

/// Open *path* and return a boxed `Stream<Item = Result<Value>>`.
///
/// For streaming formats (CSV, TSV, JSONL) the file is read incrementally.
/// For whole-file formats (JSON, YAML) the file is read in one shot and the
/// results are returned as a stream of owned `Value`s.
pub async fn load_stream(
    path: impl AsRef<Path>,
    format: Format,
) -> Result<BoxStream<'static, Result<Value>>> {
    let path = path.as_ref().to_owned();
    match format {
        Format::Csv => Ok(delimited_stream(path, ',', NumericColumnHints::new())),
        Format::Tsv => Ok(delimited_stream(path, '\t', NumericColumnHints::new())),
        Format::Jsonl => jsonl_stream(path).await,
        Format::Json => json_stream(path).await,
        Format::Yaml => yaml_stream(path).await,
        Format::Parquet | Format::DuckDb => {
            anyhow::bail!("{} is an output-only format", format.extension())
        }
    }
}

/// Names of the columns upstream coerces to numbers: the slots of the source
/// class whose range is (a subtype of) `integer`, `float`, `double` or
/// `decimal` (`data_loaders._numeric_slots_for`).
///
/// Callers build this once from their already-loaded source schema, then reuse
/// it for every row. This avoids reparsing a source schema for each input file.
/// Every named column goes through `_parse_numeric` (`int`, then `float`, else
/// the text), whichever numeric range it declares; every other column is text.
pub type NumericColumnHints = HashSet<String>;

/// Like [`load_stream`], but applies precomputed source-schema numeric hints to
/// CSV and TSV columns. Other formats are unchanged.
pub async fn load_stream_with_numeric_hints(
    path: impl AsRef<Path>,
    format: Format,
    numeric_hints: NumericColumnHints,
) -> Result<BoxStream<'static, Result<Value>>> {
    let path = path.as_ref().to_owned();
    match format {
        Format::Csv => Ok(delimited_stream(path, ',', numeric_hints)),
        Format::Tsv => Ok(delimited_stream(path, '\t', numeric_hints)),
        Format::Jsonl => jsonl_stream(path).await,
        Format::Json => json_stream(path).await,
        Format::Yaml => yaml_stream(path).await,
        Format::Parquet | Format::DuckDb => {
            anyhow::bail!("{} is an output-only format", format.extension())
        }
    }
}

/// Convenience: detect format from extension then call [`load_stream`].
pub async fn load_stream_auto(path: impl AsRef<Path>) -> Result<BoxStream<'static, Result<Value>>> {
    let path = path.as_ref();
    let fmt = Format::from_path(path)?;
    load_stream(path, fmt).await
}

/// Collect all items from a stream into a `Vec<Value>`.
pub async fn load_all(path: impl AsRef<Path>, format: Format) -> Result<Vec<Value>> {
    let mut stream = load_stream(path, format).await?;
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        out.push(item?);
    }
    Ok(out)
}

/// Collect all values from [`load_stream_with_numeric_hints`].
pub async fn load_all_with_numeric_hints(
    path: impl AsRef<Path>,
    format: Format,
    numeric_hints: NumericColumnHints,
) -> Result<Vec<Value>> {
    let mut stream = load_stream_with_numeric_hints(path, format, numeric_hints).await?;
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        out.push(item?);
    }
    Ok(out)
}

// ─── CSV / TSV ───────────────────────────────────────────────────────────────

/// Bytes read from the file per round trip.
const READ_BYTES: usize = 64 * 1024;

/// `TextIOWrapper._CHUNK_SIZE`: `open(source)` decodes the file 8192 bytes at a time, and a
/// `UnicodeDecodeError` reports its position within the bytes of that one `decode` call.
const DECODE_CHUNK: usize = 8192;

/// Streaming state for [`delimited_stream`].
struct DelimitedState {
    path: std::path::PathBuf,
    file: Option<File>,
    /// Bytes read from the file and not yet decoded.
    raw: Vec<u8>,
    /// The file has no more bytes.
    file_done: bool,
    /// Undecoded bytes: the tail of the previous chunk that ends mid-character.
    pending: Vec<u8>,
    newlines: NewlineTranslator,
    reader: CsvReader,
    dict: DictReader,
    ready: VecDeque<Value>,
    done: bool,
    /// The error that ends the stream once the rows queued before it are yielded.
    failed: Option<anyhow::Error>,
    /// A `_csv.Error` raised part-way through a line: it is raised once the rest of that line
    /// has been decoded, as `csv.reader` parses only whole lines.
    csv_error: Option<CsvError>,
}

impl DelimitedState {
    /// The next chunk `TextIOWrapper` decodes: 8192 bytes, fewer at the end of the file, and
    /// then none.
    async fn next_chunk(&mut self) -> Result<Vec<u8>> {
        if self.file.is_none() {
            let file = File::open(&self.path)
                .await
                .with_context(|| format!("failed to open {:?}", self.path))?;
            self.file = Some(file);
        }
        while self.raw.len() < DECODE_CHUNK && !self.file_done {
            let Some(file) = self.file.as_mut() else {
                break;
            };
            let mut buf = vec![0u8; READ_BYTES];
            let n = file.read(&mut buf).await?;
            self.file_done = n == 0;
            self.raw.extend_from_slice(&buf[..n]);
        }
        let take = self.raw.len().min(DECODE_CHUNK);
        Ok(self.raw.drain(..take).collect())
    }

    /// Decode and parse one more chunk, queueing any finished rows. An error ends the stream:
    /// the rows queued before it are still yielded, as `csv.DictReader` yielded them before
    /// the exception.
    async fn fill(&mut self) -> Result<()> {
        let chunk = self.next_chunk().await?;
        let at_eof = chunk.is_empty();
        self.pending.extend_from_slice(&chunk);

        // `open(source)` decodes strictly; a multi-byte character may straddle
        // two chunks.
        let valid = match std::str::from_utf8(&self.pending) {
            Ok(text) => text.len(),
            Err(e) if e.error_len().is_none() && !at_eof => e.valid_up_to(),
            // PARITY: the whole `decode` call fails, so none of this chunk's text is read.
            Err(e) => {
                return Err(anyhow::anyhow!(unicode_decode_error(&self.pending, e)))
                    .with_context(|| format!("reading {:?}", self.path));
            }
        };
        let mut text = String::with_capacity(valid + 1);
        let decoded = std::str::from_utf8(&self.pending[..valid])?;
        self.newlines.translate(decoded, &mut text);
        self.pending.drain(..valid);
        if at_eof {
            self.newlines.finish(&mut text);
        }

        // Whether the line the `_csv.Error` arose on has been read to its end.
        let mut line_read = false;
        for c in text.chars() {
            if self.csv_error.is_none()
                && let Err(e) = self.reader.feed(c)
            {
                self.csv_error = Some(e);
            }
            if self.csv_error.is_some() {
                if c == '\n' {
                    line_read = true;
                    break;
                }
                continue;
            }
            if c == '\n'
                && let Some(record) = self.reader.end_of_line()
            {
                self.ready.extend(self.dict.push_record(record));
            }
        }
        if (line_read || at_eof)
            && let Some(e) = self.csv_error.take()
        {
            return Err(anyhow::Error::from(e)).with_context(|| format!("reading {:?}", self.path));
        }
        if at_eof {
            if let Some(record) = self.reader.finish() {
                self.ready.extend(self.dict.push_record(record));
            }
            self.done = true;
        }
        Ok(())
    }
}

/// CPython's `UnicodeDecodeError` text for the bytes of one failed `decode` call: the
/// offending byte or bytes (positions within `input`) and the UTF-8 decoder's reason.
fn unicode_decode_error(input: &[u8], e: std::str::Utf8Error) -> String {
    let start = e.valid_up_to();
    let (len, reason) = match e.error_len() {
        None => (input.len() - start, "unexpected end of data"),
        // A byte that cannot begin a character: a continuation byte, an overlong lead
        // (`0xc0`, `0xc1`) or a lead beyond U+10FFFF (`0xf5`..).
        Some(1) if matches!(input[start], 0x80..=0xc1 | 0xf5..=0xff) => (1, "invalid start byte"),
        Some(n) => (n, "invalid continuation byte"),
    };
    let what = if len == 1 {
        format!("byte 0x{:02x} in position {start}", input[start])
    } else {
        format!("bytes in position {start}-{}", start + len - 1)
    };
    format!("UnicodeDecodeError: 'utf-8' codec can't decode {what}: {reason}")
}

/// Stream the rows of a CSV/TSV file exactly as upstream's `TsvLoader` /
/// `CsvLoader` yield them (see `delimited.rs`). The file is opened and
/// read lazily, one chunk at a time.
///
/// `numeric_hints` is upstream's `_numeric_slots` for a schema-aware load: only
/// those columns are coerced.
fn delimited_stream(
    path: std::path::PathBuf,
    delimiter: char,
    numeric_hints: NumericColumnHints,
) -> BoxStream<'static, Result<Value>> {
    let state = DelimitedState {
        path,
        file: None,
        raw: Vec::new(),
        file_done: false,
        pending: Vec::new(),
        newlines: NewlineTranslator::default(),
        reader: CsvReader::new(delimiter),
        dict: DictReader::new(Some(numeric_hints)),
        ready: VecDeque::new(),
        done: false,
        failed: None,
        csv_error: None,
    };
    stream::unfold(state, |mut state| async move {
        loop {
            if let Some(row) = state.ready.pop_front() {
                return Some((Ok(row), state));
            }
            if let Some(e) = state.failed.take() {
                return Some((Err(e), state));
            }
            if state.done {
                return None;
            }
            if let Err(e) = state.fill().await {
                // The error ends the stream once the rows read before it are yielded.
                state.done = true;
                state.failed = Some(e);
            }
        }
    })
    .boxed()
}

// ─── JSONL ────────────────────────────────────────────────────────────────────

async fn jsonl_stream(path: impl AsRef<Path>) -> Result<BoxStream<'static, Result<Value>>> {
    let file = File::open(&path)
        .await
        .with_context(|| format!("opening {:?}", path.as_ref()))?;

    let reader = BufReader::new(file);
    let lines = reader.lines();

    let s = stream::unfold(lines, |mut lines| async move {
        loop {
            match lines.next_line().await {
                Err(e) => return Some((Err(anyhow::Error::from(e)), lines)),
                Ok(None) => return None, // EOF
                Ok(Some(line)) => {
                    let trimmed = line.trim().to_owned();
                    if trimmed.is_empty() {
                        continue; // skip blank lines
                    }
                    let val: Result<Value> = linkml_map_core::value::parse_json(&trimmed)
                        .map_err(|e| anyhow::anyhow!("JSONL parse error: {}: {}", e, trimmed));
                    return Some((val, lines));
                }
            }
        }
    });

    Ok(s.boxed())
}

// ─── JSON (whole-file) ────────────────────────────────────────────────────────

/// The records of a JSON table file, as upstream's `JsonFileLoader.iter_instances` reads them:
/// `json.load(open(path))`, then each item of a list, or the value itself.
///
/// PARITY: loaders/data_loaders.py L114-121. `json.load` reads the whole text (universal
/// newlines) and raises `JSONDecodeError`, or `ValueError` for an integer of more than 4300
/// digits; the traceback names the former by its module.
async fn json_stream(path: impl AsRef<Path>) -> Result<BoxStream<'static, Result<Value>>> {
    let text = read_text(path.as_ref()).await?;
    let text = universal_newlines(&text);
    let val = linkml_map_core::value::parse_json(&text).map_err(|e| {
        match linkml_map_core::value::json_decode_error(&text) {
            Some(message) => anyhow::anyhow!("json.decoder.JSONDecodeError: {message}"),
            None => anyhow::anyhow!("ValueError: {e}"),
        }
    })?;

    let items = values_of(val);
    Ok(stream::iter(items.into_iter().map(Ok)).boxed())
}

// ─── YAML (whole-file) ────────────────────────────────────────────────────────

/// Read a whole file as text the way `open(path).read()` does: strict UTF-8, decoded in one
/// call, so a `UnicodeDecodeError` gives positions within the file.
async fn read_text(path: &Path) -> Result<String> {
    let bytes = tokio::fs::read(path)
        .await
        .with_context(|| format!("opening {path:?}"))?;
    String::from_utf8(bytes).map_err(|e| {
        anyhow::anyhow!(unicode_decode_error(e.as_bytes(), e.utf8_error()))
            .context(format!("reading {path:?}"))
    })
}

/// The records of a YAML table file, as upstream's `YamlFileLoader.iter_instances`
/// reads them: `yaml.safe_load` of the whole file, then each item of a list, or
/// the value itself.
///
/// PARITY: loaders/data_loaders.py::YamlFileLoader.iter_instances calls
/// `yaml.safe_load`, so a multi-document stream (including what upstream's own
/// `YAMLStreamWriter` emits) is PyYAML's `ComposerError: expected a single
/// document in the stream`, as it is for single-object input.
///
/// `name` is `str(self.source)`, which PyYAML's error marks print (`in "<name>", line N`).
fn yaml_documents(text: &str, name: &str) -> std::result::Result<Vec<Value>, LoadError> {
    Ok(values_of(safe_load_file(text, name)?))
}

async fn yaml_stream(path: impl AsRef<Path>) -> Result<BoxStream<'static, Result<Value>>> {
    let path = path.as_ref();
    let text = read_text(path).await?;
    // The error is upstream's last traceback line, `Type: str(exc)`.
    let items = yaml_documents(&text, &py_path_str(path)).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(stream::iter(items.into_iter().map(Ok)).boxed())
}

// ─── Single-object input (`map-data FILE.yaml|FILE.json`) ─────────────────────

/// Open a single-object input file the way `cli.py::_map_data_single` does:
/// `yaml.safe_load` first, then `json.loads` when PyYAML raises a
/// `yaml.YAMLError`. The stream holds exactly one item, the loaded value as it
/// is, which `map_object` then receives whole.
///
/// PARITY: a top-level list is that one value, not one item per element: upstream
/// hands the list itself to `map_object`, which returns it unchanged. A second
/// YAML document is `safe_load`'s `ComposerError`, so a multi-document file is
/// read as JSON and fails there (`JSONDecodeError`); an empty file, a null
/// document or one of comments is `None`.
///
/// JSON therefore goes through the YAML 1.1 loader whenever PyYAML accepts it,
/// which changes some values: `1e5` and `1E+5` (an exponent with no `.`) are
/// the *strings* `"1e5"`, `"1E+5"`; `0123`-style octals cannot occur in JSON.
/// A plain Python exception from the constructors (an impossible date such as
/// `2024-13-45`) is *not* a `YAMLError` and ends the run.
///
/// Directory and tabular input does not take this path: `DataLoader` reads
/// `.json` with `json.load` and `.yaml` with `yaml.safe_load`
/// ([`load_stream_with_numeric_hints`]). Neither does `.jsonl`, which is
/// streamed line by line (a Rust extension): only YAML and JSON are read here.
pub async fn load_stream_single_object(
    path: impl AsRef<Path>,
    format: Format,
) -> Result<BoxStream<'static, Result<Value>>> {
    let path = path.as_ref();
    if !matches!(format, Format::Yaml | Format::Json) {
        return load_stream_with_numeric_hints(path, format, NumericColumnHints::new()).await;
    }
    let text = read_text(path).await?;
    // `file.read()` hands `yaml.safe_load` the text with universal newlines.
    let value = match safe_load(&universal_newlines(&text)) {
        Ok(value) => value,
        // A plain Python exception from a constructor ends the run as it is.
        Err(LoadError::Value(msg)) => anyhow::bail!("{msg}"),
        Err(LoadError::Yaml(yaml_error)) => {
            linkml_map_core::value::parse_json(&text).map_err(|json_error| {
                // PARITY: cli.py `_map_data_single` L391-398 — the `json.loads` failure is what
                // ends the run (`JSONDecodeError`), read from `open()`'s universal newlines.
                match linkml_map_core::value::json_decode_error(&universal_newlines(&text)) {
                    Some(message) => anyhow::anyhow!("json.decoder.JSONDecodeError: {message}"),
                    None => anyhow::anyhow!("{path:?}: {yaml_error}; as JSON: {json_error}"),
                }
            })?
        }
    };
    Ok(stream::iter([Ok(value)]).boxed())
}

/// `str(pathlib.Path(p))`: no leading `./`, no repeated or trailing separators.
// gate:internal — path text in upstream's messages, not part of the binding-consumed surface.
pub fn py_path_str(path: &Path) -> String {
    use std::path::Component;
    let parts: Vec<String> = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| match c {
            Component::RootDir => String::new(),
            other => other.as_os_str().to_string_lossy().into_owned(),
        })
        .collect();
    match parts.as_slice() {
        [] => ".".to_owned(),
        [root] if root.is_empty() => "/".to_owned(),
        _ => parts.join("/").replacen("//", "/", 1),
    }
}

/// Text as `open()` in text mode hands it over: `\r\n` and a lone `\r` become `\n`.
fn universal_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n").into()
    } else {
        text.into()
    }
}

/// Collect [`load_stream_single_object`].
pub async fn load_all_single_object(path: impl AsRef<Path>, format: Format) -> Result<Vec<Value>> {
    let mut stream = load_stream_single_object(path, format).await?;
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        out.push(item?);
    }
    Ok(out)
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// A loaded document as items: arrays are expanded, anything else is one item.
fn values_of(v: Value) -> Vec<Value> {
    match v {
        Value::List(items) => items,
        other => vec![other],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn csv_keeps_the_bom_and_skips_initial_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.csv");
        std::fs::write(&path, "\u{feff}id,note\na,  x \n").unwrap();
        // upstream's own loader keeps the BOM in the header and skips the spaces
        let rows = load_all(&path, Format::Csv).await.unwrap();
        let Value::Map(row) = &rows[0] else {
            panic!("map")
        };
        assert_eq!(row["note"], Value::Str("x ".into()));
        assert!(row.contains_key("\u{feff}id"));
    }

    /// `id\tname` then rows `0\tabcdefghij` .. `1999\tabcdefghij`: 33 397 bytes.
    fn numbered_rows() -> Vec<u8> {
        let mut body = b"id\tname\n".to_vec();
        for i in 0..2000 {
            body.extend_from_slice(format!("{i}\tabcdefghij\n").as_bytes());
        }
        body
    }

    /// The rows streamed before the error, and the error's root cause.
    async fn read_until_error(bytes: &[u8]) -> (usize, Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.tsv");
        std::fs::write(&path, bytes).unwrap();
        let mut stream = load_stream(&path, Format::Tsv).await.unwrap();
        let mut rows = 0;
        while let Some(item) = stream.next().await {
            match item {
                Ok(_) => rows += 1,
                Err(e) => {
                    assert!(stream.next().await.is_none(), "the error ends the stream");
                    return (rows, Some(e.root_cause().to_string()));
                }
            }
        }
        (rows, None)
    }

    /// Each expectation is what `csv.DictReader(open(path))` yields and raises (upstream's
    /// `TsvLoader`): `TextIOWrapper` decodes 8192 bytes at a time, positions are within one
    /// `decode` call (the undecoded tail of the previous chunk first), and the rows are those
    /// of the lines read before the failing chunk.
    #[tokio::test]
    async fn decode_errors_are_pythons_after_the_rows_before_them() {
        let start_byte = |at: usize| {
            format!(
                "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position {at}: invalid start byte"
            )
        };
        // (bytes to patch, rows read, error)
        type DecodeCase = (Vec<(usize, u8)>, usize, String);
        let cases: Vec<DecodeCase> = vec![
            (vec![(10, 0xff)], 0, start_byte(10)),
            (vec![(8191, 0xff)], 0, start_byte(8191)),
            (vec![(8192, 0xff)], 552, start_byte(0)),
            (vec![(9000, 0xff)], 552, start_byte(808)),
            (vec![(20000, 0xff)], 1092, start_byte(3616)),
            (vec![(30000, 0xff)], 1604, start_byte(5424)),
            // A character straddling a chunk boundary is carried into the next call.
            (
                vec![(8191, 0xe2), (8192, 0x41)],
                552,
                "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xe2 in position 0: \
                 invalid continuation byte"
                    .into(),
            ),
            (
                vec![(8190, 0xe2), (8191, 0x82), (8192, 0x41)],
                552,
                "UnicodeDecodeError: 'utf-8' codec can't decode bytes in position 0-1: \
                 invalid continuation byte"
                    .into(),
            ),
            (
                vec![(100, 0xe0), (101, 0x80)],
                0,
                "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xe0 in position 100: \
                 invalid continuation byte"
                    .into(),
            ),
            (
                vec![(100, 0xf0), (101, 0x9f), (102, 0x41)],
                0,
                "UnicodeDecodeError: 'utf-8' codec can't decode bytes in position 100-101: \
                 invalid continuation byte"
                    .into(),
            ),
            (
                vec![(100, 0xc0)],
                0,
                "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xc0 in position 100: \
                 invalid start byte"
                    .into(),
            ),
        ];
        for (patches, rows, message) in cases {
            let mut bytes = numbered_rows();
            for &(at, byte) in &patches {
                bytes[at] = byte;
            }
            assert_eq!(
                read_until_error(&bytes).await,
                (rows, Some(message)),
                "{patches:?}"
            );
        }
        // A character cut off by the end of the file: the final `decode(b"", final=True)`.
        let mut bytes = numbered_rows();
        bytes.extend_from_slice(b"\xe2\x82");
        assert_eq!(
            read_until_error(&bytes).await,
            (
                2000,
                Some(
                    "UnicodeDecodeError: 'utf-8' codec can't decode bytes in position 0-1: \
                     unexpected end of data"
                        .into()
                )
            )
        );
    }

    /// `_csv.Error` is raised on the line it arises on, once that whole line has been read:
    /// a decode error later on the same line comes first. The limit counts characters.
    #[tokio::test]
    async fn field_limit_errors_are_pythons_after_the_rows_before_them() {
        let too_large = "_csv.Error: field larger than field limit (131072)".to_owned();
        let rows_with = |row5: Vec<u8>| {
            let mut bytes = b"id\tname\n".to_vec();
            for i in 0..10 {
                if i == 5 {
                    bytes.extend_from_slice(&row5);
                } else {
                    bytes.extend_from_slice(format!("{i}\tabc\n").as_bytes());
                }
            }
            bytes
        };
        let field = |text: &str| [b"5\t".as_slice(), text.as_bytes(), b"\n"].concat();
        assert_eq!(
            read_until_error(&rows_with(field(&"x".repeat(140_000)))).await,
            (5, Some(too_large.clone()))
        );
        // 70 000 two-byte characters: 140 000 bytes, within the limit.
        assert_eq!(
            read_until_error(&rows_with(field(&"\u{e9}".repeat(70_000)))).await,
            (10, None)
        );
        assert_eq!(
            read_until_error(&rows_with(field(&"\u{e9}".repeat(131_073)))).await,
            (5, Some(too_large.clone()))
        );
        let mut bad_tail = b"5\t".to_vec();
        bad_tail.extend_from_slice(&[b'x'; 140_000]);
        bad_tail.extend_from_slice(b"\xff\n");
        let (rows, error) = read_until_error(&rows_with(bad_tail)).await;
        assert_eq!(rows, 5);
        assert!(error.unwrap().starts_with("UnicodeDecodeError: "));
        // The last line, with no newline: raised at the end of the file.
        let mut last = b"id\tname\n1\tabc\n2\t".to_vec();
        last.extend_from_slice(&[b'y'; 140_000]);
        assert_eq!(read_until_error(&last).await, (1, Some(too_large)));
    }

    #[test]
    fn unicode_decode_error_text() {
        let err = |bytes: &[u8]| {
            let e = std::str::from_utf8(bytes).unwrap_err();
            unicode_decode_error(bytes, e)
        };
        assert_eq!(
            err(b"ab\x80"),
            "UnicodeDecodeError: 'utf-8' codec can't decode byte 0x80 in position 2: invalid \
             start byte"
        );
        assert_eq!(
            err(b"\xf5\x80"),
            "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xf5 in position 0: invalid \
             start byte"
        );
        assert_eq!(
            err(b"\xed\xa0\x80"),
            "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xed in position 0: invalid \
             continuation byte"
        );
        assert_eq!(
            err(b"a\xf0\x9f\x98"),
            "UnicodeDecodeError: 'utf-8' codec can't decode bytes in position 1-3: unexpected \
             end of data"
        );
    }
}
