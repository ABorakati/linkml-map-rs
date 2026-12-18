//! In-memory cross-table lookup index for join resolution.
//!
//! Mirrors Python's `LookupIndex` but works entirely in-memory with
//! [`Value`] rows instead of DuckDB-backed file loading.  Each registered
//! table is indexed on a single key column for fast O(1) lookup.
//!
//! # Usage
//!
//! Build a [`LookupIndex`], register secondary tables, attach it to
//! [`ObjectTransformer`] via [`ObjectTransformer::with_lookup_index`], then
//! call `map_object`.  The engine resolves `populated_from: "table.field"`
//! and `expr: "{table.field}"` references through the index.
//!
//! Multi-row aggregation (`aggregation_operation` + join) uses
//! [`LookupIndex::lookup_rows`] to collect all matching rows before
//! reducing with the aggregation operator.

use std::collections::HashMap;
use std::sync::Arc;

use indexmap::IndexMap;

use crate::value::Value;

// ── key coercion ──────────────────────────────────────────────────────────────

/// Coerce a [`Value`] to a string suitable for use as a HashMap key.
fn value_to_key(v: &Value) -> String {
    match v {
        Value::Str(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(n) => n.to_string(),
        Value::Complex(z) => crate::pynum::complex::repr(**z),
        Value::Float(f) => f.to_string(),
        Value::Decimal(d) => d.to_sci_string(),
        Value::Temporal(t) => t.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        Value::List(_)
        | Value::Map(_)
        | Value::Tuple(_)
        | Value::Set(_)
        | Value::Dict(_)
        | Value::Proxy(_)
        | Value::Opaque(_) => {
            format!("{v:?}")
        }
    }
}

// ── LookupIndex ───────────────────────────────────────────────────────────────

/// An in-memory cross-table lookup index for join resolution.
///
/// Populated from `Value` objects (lists of row maps).  Supports both
/// single-row (`LIMIT 1`) and multi-row access so that aggregation over
/// joined tables can collect all matching rows.
///
/// `LookupIndex` is `Send + Sync` — it contains only `String` and
/// [`Value`], so a built index wrapped in [`Arc`] can be shared across
/// rayon / tokio worker threads with zero per-row cloning.
/// Rows of one table grouped under a key string.
type RowsByKey = HashMap<String, Vec<IndexMap<String, Value>>>;

#[derive(Debug, Default, Clone)]
pub struct LookupIndex {
    /// table_name → (key_column, key_value_string → rows)
    tables: HashMap<String, (String, RowsByKey)>,
    /// table_name → rows again, under the key as `_parse_numeric` reads it (`"007"` → `7`),
    /// for a probe whose key has been parsed already. Consulted only after an exact miss.
    parsed_keys: HashMap<String, RowsByKey>,
}

impl LookupIndex {
    /// Create an empty index.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a table from a slice of `Value::Map` rows, indexed on `key_column`.
    ///
    /// Rows that are not `Value::Map` or that lack `key_column` are silently
    /// skipped.  Calling again with the same name replaces the existing table.
    pub fn register_table(&mut self, name: &str, rows: &[Value], key_column: &str) {
        self.register_table_with(name, rows, key_column, Value::clone);
    }

    /// [`register_table`](Self::register_table), storing each cell as
    /// `coerce(cell)` while the key is still matched on the cell as given.
    ///
    /// Upstream's `LookupIndex` reads a CSV/TSV table as text, finds a row by the
    /// key's text (`WHERE key = '007'`) and only then runs `_parse_numeric` over
    /// every cell of the row it returns, so `"007"` matches `007` and reads as 7.
    pub fn register_table_with(
        &mut self,
        name: &str,
        rows: &[Value],
        key_column: &str,
        coerce: impl Fn(&Value) -> Value,
    ) {
        self.register(name, rows, key_column, coerce, false);
    }

    /// [`register_table_with`](Self::register_table_with), also finding a row by its key as
    /// `coerce` reads it, for a probe that has been through `_parse_numeric` too.
    ///
    /// Upstream's set-based join engine matches the primary row's key *text* against the
    /// joined table's, in SQL; the primary row then carries the parsed cell (`"007"` is `7`)
    /// and a lookup by that cell must still find the row the text found.
    pub fn register_table_with_parsed_keys(
        &mut self,
        name: &str,
        rows: &[Value],
        key_column: &str,
        coerce: impl Fn(&Value) -> Value,
    ) {
        self.register(name, rows, key_column, coerce, true);
    }

    fn register(
        &mut self,
        name: &str,
        rows: &[Value],
        key_column: &str,
        coerce: impl Fn(&Value) -> Value,
        parsed_keys: bool,
    ) {
        let mut index: RowsByKey = HashMap::new();
        let mut parsed: RowsByKey = HashMap::new();
        for row in rows {
            // PARITY: lookup_index.py `lookup_row` and the join engine's `LEFT JOIN ... ON`
            // compare keys in SQL, where a `NULL` key (an empty CSV cell) matches nothing.
            if let Value::Map(m) = row
                && let Some(key_val) = m.get(key_column)
                && !matches!(key_val, Value::Null)
            {
                let key_str = value_to_key(key_val);
                let stored: IndexMap<String, Value> =
                    m.iter().map(|(k, v)| (k.clone(), coerce(v))).collect();
                if parsed_keys {
                    let alias = value_to_key(&coerce(key_val));
                    if alias != key_str {
                        parsed.entry(alias).or_default().push(stored.clone());
                    }
                }
                index.entry(key_str).or_default().push(stored);
            }
        }
        self.tables
            .insert(name.to_string(), (key_column.to_string(), index));
        self.parsed_keys.insert(name.to_string(), parsed);
    }

    /// Return the **first** row where the registered key column equals `key_val`.
    ///
    /// Mirrors Python `LookupIndex.lookup_row()` (`LIMIT 1` semantics).
    /// Returns `None` when the table is unregistered or no row matches.
    pub fn lookup_row(&self, table: &str, key_val: &str) -> Option<&IndexMap<String, Value>> {
        self.lookup_rows(table, key_val).first()
    }

    /// Return **all** rows where the registered key column equals `key_val`.
    ///
    /// Used for multi-row aggregation (e.g. COUNT / SUM over joined rows).
    /// Returns an empty slice when the table is unregistered or no rows match.
    pub fn lookup_rows(&self, table: &str, key_val: &str) -> &[IndexMap<String, Value>] {
        self.tables
            .get(table)
            .and_then(|(_, idx)| idx.get(key_val))
            .or_else(|| self.parsed_keys.get(table)?.get(key_val))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// True when `table` has been registered.
    pub fn is_registered(&self, table: &str) -> bool {
        self.tables.contains_key(table)
    }

    /// Drop a registered table, releasing its memory.
    pub fn drop_table(&mut self, table: &str) {
        self.tables.remove(table);
        self.parsed_keys.remove(table);
    }
}

// Compile-time Send + Sync proof (same pattern as ObjectIndex).
const _: () = {
    fn _assert_send_sync<T: Send + Sync>() {}
    fn _check() {
        _assert_send_sync::<LookupIndex>();
    }
};

// ── LookupIndexRef ────────────────────────────────────────────────────────────

/// A shareable reference to a [`LookupIndex`].
///
/// Wrapping in `Arc` lets a single built index be shared across parallel
/// workers without cloning.
pub type LookupIndexRef = Arc<LookupIndex>;

#[cfg(test)]
mod tests {
    use super::*;

    /// `WHERE key = ?` never matches a `NULL` key, not even with the empty string.
    #[test]
    fn a_null_key_never_matches() {
        let mut index = LookupIndex::new();
        let row = |key: Value| {
            Value::Map(IndexMap::from([
                ("id".to_owned(), key),
                ("name".to_owned(), Value::Str("x".into())),
            ]))
        };
        index.register_table(
            "t",
            &[row(Value::Null), row(Value::Str(String::new()))],
            "id",
        );
        assert_eq!(index.lookup_rows("t", "").len(), 1);
        index.register_table("u", &[row(Value::Null)], "id");
        assert!(index.lookup_row("u", "").is_none());
    }
}
