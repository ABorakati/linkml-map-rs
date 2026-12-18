//! Differential helper: reads JSON-encoded strings, one per line, and prints
//! for each the `ast.parse(text, mode="exec")` error the port predicts, as a
//! JSON string `"Class: str(exc)"` (or `null` when the text parses).
//!
//! `cargo run -p linkml-map-core --example syntax_error < cases.jsonl`

use std::io::{BufRead, Write};

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.expect("read stdin");
        let text: String = serde_json::from_str(&line).expect("JSON string");
        let r = linkml_map_core::expr::python_syntax_error(&text)
            .map(|e| format!("{}: {}", e.class, e.str()));
        writeln!(out, "{}", serde_json::to_string(&r).expect("encode")).expect("write");
    }
}
