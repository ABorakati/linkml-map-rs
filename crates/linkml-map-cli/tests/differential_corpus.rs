//! Replays the differential-testing corpus (`tests/differential/corpus/<hash>/`) without Python.
//!
//! Each case directory holds a schema, a spec, optional target schema, input data and, per output format, the bytes
//! upstream Python `linkml-map` produced (`expected/<fmt>.out`) or the fact that it failed
//! (`expected/<fmt>.error`).  The corpus is written by `tests/differential/fuzz.py` (shrunk Hypothesis
//! counterexamples) and `tests/differential/examples_sweep.py`; see `tests/differential/README.md`.
//!
//! * [`corpus_matches_upstream`] must pass: every case without an `expected_divergence.md` has to reproduce
//!   upstream byte for byte, or, where upstream failed, exit non-zero with a final `Error:` block equal to
//!   upstream's: `Error: <class>: <message>` with the whole message, every line of it (a DuckDB error's
//!   `Did you mean` and `LINE 1:` lines included), and the class as upstream names it (`yaml.scanner.ScannerError`,
//!   not `ScannerError`).
//! * [`validate_spec_corpus_matches_upstream`] replays the `validate-spec` cases under
//!   `tests/differential/corpus-validate-spec/<hash>/` (written by
//!   `tests/differential/record_validate_spec_cases.py`): stdout, stderr and the exit code must be
//!   upstream's, with the case directory read as `/tmp/dfz-case`.
//! * Cases carrying `expected_divergence.md` are *known* divergences (parity gaps or in-flight ports).  They are
//!   listed with their reason on every run, and [`known_divergences_now_match`] (ignored by default) asserts that
//!   they match, so `cargo test -p linkml-map-cli --test differential_corpus -- --ignored` shows what is still open
//!   and which markers can be deleted.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const FORMATS: [&str; 5] = ["yaml", "json", "jsonl", "tsv", "csv"];

fn corpus_dir() -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    PathBuf::from(manifest)
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .join("tests/differential/corpus")
}

/// All case directories, sorted, with their divergence note (if any).
fn cases() -> Vec<(PathBuf, Option<String>)> {
    let Ok(rd) = fs::read_dir(corpus_dir()) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("case.json").is_file())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .map(|d| {
            let note = fs::read_to_string(d.join("expected_divergence.md")).ok();
            (d, note)
        })
        .collect()
}

/// Run one case in every format it lists; return one message per mismatching format.
fn replay(dir: &Path) -> Vec<String> {
    let meta: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("case.json")).expect("case.json"))
            .expect("case.json is valid JSON");
    let get = |k: &str| meta.get(k).and_then(Value::as_str).map(str::to_owned);
    let schema = dir.join(get("schema").expect("schema"));
    let spec = dir.join(get("spec").expect("spec"));
    let input = dir.join(get("input").expect("input"));
    let target = get("target_schema").map(|t| dir.join(t));
    let source_type = get("source_type");
    // Further `-T` files or directories, merged after `spec` (`case.json` `more_specs`).
    let more_specs: Vec<PathBuf> = meta
        .get("more_specs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|p| dir.join(p))
                .collect()
        })
        .unwrap_or_default();
    let flags: Vec<String> = meta
        .get("flags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let formats: Vec<String> = meta
        .get("formats")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_else(|| FORMATS.iter().map(|s| (*s).to_owned()).collect());

    let mut problems = Vec::new();
    for fmt in formats {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"));
        cmd.arg("map-data").arg("-T").arg(&spec);
        for more in &more_specs {
            cmd.arg("-T").arg(more);
        }
        cmd.arg("-s").arg(&schema);
        if let Some(t) = &target {
            cmd.arg("--target-schema").arg(t);
        }
        if let Some(st) = &source_type {
            cmd.arg("--source-type").arg(st);
        }
        cmd.arg("-f").arg(&fmt).args(&flags).arg(&input);
        cmd.env("RUST_BACKTRACE", "0");
        let out = cmd.output().expect("spawn linkml-tr-rs");
        let code = out.status.code();
        let stderr = String::from_utf8_lossy(&out.stderr);
        let expected_out = dir.join("expected").join(format!("{fmt}.out"));
        let expected_err = dir.join("expected").join(format!("{fmt}.error"));
        if expected_out.is_file() {
            let want = fs::read(&expected_out).expect("read expected");
            if code != Some(0) {
                problems.push(format!(
                    "{fmt}: upstream succeeded but Rust exited {code:?}: {}",
                    stderr.lines().last().unwrap_or("")
                ));
            } else if out.stdout != want {
                problems.push(format!(
                    "{fmt}: output differs from upstream\n--- upstream ---\n{}\n--- rust ---\n{}",
                    String::from_utf8_lossy(&want),
                    String::from_utf8_lossy(&out.stdout)
                ));
            }
        } else if expected_err.is_file() {
            let info = fs::read_to_string(&expected_err).unwrap_or_default();
            if code == Some(0) {
                problems.push(format!(
                    "{fmt}: upstream failed ({}) but Rust succeeded",
                    info.replace('\n', " ")
                ));
            } else if code == Some(101) || stderr.contains("panicked at") {
                problems.push(format!("{fmt}: Rust panicked: {stderr}"));
            } else if let Some(problem) = error_block_mismatch(&info, &stderr, dir) {
                problems.push(format!("{fmt}: {problem}"));
            }
        } else {
            problems.push(format!("{fmt}: case has no expected/{fmt}.out or .error"));
        }
    }
    problems
}

/// Why Rust's final error block differs from upstream's `expected/<fmt>.error`, if it does.
///
/// The block is upstream's `Error: <class>: <message>` (click's `Error: <message>`, for a `ClickException`)
/// with the whole multi-line message, so a DuckDB error's `Did you mean`, `LINE 1:` and caret lines count.
/// The case directory reads as `/tmp/dfz-case`, as upstream recorded it. A `SystemExit` prints no error.
fn error_block_mismatch(info: &str, stderr: &str, dir: &Path) -> Option<String> {
    let expected: Value = serde_json::from_str(info).ok()?;
    let class = expected.get("class")?.as_str()?;
    let message = expected.get("message")?.as_str()?;
    if matches!(class, "" | "SystemExit") {
        return None;
    }
    // Both sides lose their trailing newlines: upstream's `print` adds one after a message that may end in one.
    let want = if class == "ClickException" {
        format!("Error: {message}")
    } else {
        format!("Error: {class}: {message}")
    };
    let want = want.trim_end_matches('\n');
    let stderr = stderr.replace(&dir.display().to_string(), "/tmp/dfz-case");
    let got = final_error_block(&stderr);
    (got != want).then(|| format!("upstream's final error is {want:?}, Rust's is {got:?}"))
}

/// The stderr from its last line that starts `Error: ` (the block the CLI ends with), without the final
/// newline; the whole text when no line starts so.
fn final_error_block(stderr: &str) -> &str {
    let bytes = stderr.as_bytes();
    let start = (0..stderr.len())
        .rev()
        .find(|&i| bytes[i..].starts_with(b"Error: ") && (i == 0 || bytes[i - 1] == b'\n'))
        .unwrap_or(0);
    stderr[start..].trim_end_matches('\n')
}

fn reason(note: &str) -> String {
    note.lines().next().unwrap_or("").trim().to_owned()
}

#[test]
fn corpus_matches_upstream() {
    let all = cases();
    assert!(
        !all.is_empty(),
        "no corpus cases under {}",
        corpus_dir().display()
    );
    let (known, regular): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, note)| note.is_some());

    let mut failures = Vec::new();
    for (dir, _) in &regular {
        let problems = replay(dir);
        if !problems.is_empty() {
            failures.push(format!("{}:\n  {}", dir.display(), problems.join("\n  ")));
        }
    }

    for (dir, note) in &known {
        let name = dir.file_name().unwrap().to_string_lossy();
        let note = note.as_deref().unwrap_or("");
        if replay(dir).is_empty() {
            eprintln!(
                "NOTE {name}: now matches upstream; delete expected_divergence.md ({})",
                reason(note)
            );
        } else {
            eprintln!(
                "SKIP {name}: known divergence from upstream ({})",
                reason(note)
            );
        }
    }
    eprintln!(
        "differential corpus: {} replayed, {} known divergences skipped",
        regular.len(),
        known.len()
    );
    assert!(
        failures.is_empty(),
        "differential regressions:\n{}",
        failures.join("\n")
    );
}

#[test]
#[ignore = "divergence: cases with tests/differential/corpus/*/expected_divergence.md still differ from upstream"]
fn known_divergences_now_match() {
    let mut failures = Vec::new();
    for (dir, note) in cases().into_iter().filter(|(_, n)| n.is_some()) {
        let problems = replay(&dir);
        if !problems.is_empty() {
            failures.push(format!(
                "{} [{}]:\n  {}",
                dir.display(),
                reason(note.as_deref().unwrap_or("")),
                problems.join("\n  ")
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} divergent case(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ── validate-spec ────────────────────────────────────────────────────────────

/// The `validate-spec` case directories, sorted.
fn validate_spec_cases() -> Vec<PathBuf> {
    let root = corpus_dir().with_file_name("corpus-validate-spec");
    let Ok(rd) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("case.json").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// Run `validate-spec` on one case; describe how it differs from `expected.json`, if it does.
fn replay_validate_spec(dir: &Path) -> Option<String> {
    let expected: Value = serde_json::from_str(
        &fs::read_to_string(dir.join("expected.json")).expect("expected.json"),
    )
    .expect("expected.json is valid JSON");
    let text = |k: &str| expected.get(k).and_then(Value::as_str).unwrap_or("");
    let out = Command::new(env!("CARGO_BIN_EXE_linkml-tr-rs"))
        .arg("validate-spec")
        .arg(dir.join("spec.yaml"))
        .env("RUST_BACKTRACE", "0")
        .output()
        .expect("spawn linkml-tr-rs");
    let dir_text = dir.display().to_string();
    let mask = |b: &[u8]| String::from_utf8_lossy(b).replace(&dir_text, "/tmp/dfz-case");
    let (stdout, stderr) = (mask(&out.stdout), mask(&out.stderr));
    // An exception that escapes the command: upstream's traceback ends with
    // `Type: str(exc)`, which the Rust CLI prints as its `Error:` line.
    let want_stderr = match expected.get("exception").and_then(Value::as_str) {
        Some(exception) => format!("{}{exception}\n", text("stderr")),
        None => text("stderr").to_owned(),
    };
    let want_code = expected.get("exit_code").and_then(Value::as_i64);
    let code = out.status.code().map(i64::from);
    (code != want_code || stdout != text("stdout") || stderr != want_stderr).then(|| {
        format!(
            "--- upstream (exit {want_code:?}) ---\n{}{want_stderr}--- rust (exit {code:?}) ---\n{stdout}{stderr}",
            text("stdout")
        )
    })
}

#[test]
fn validate_spec_corpus_matches_upstream() {
    let all = validate_spec_cases();
    assert!(!all.is_empty(), "no validate-spec corpus cases");
    let failures: Vec<String> = all
        .iter()
        .filter_map(|dir| replay_validate_spec(dir).map(|d| format!("{}:\n{d}", dir.display())))
        .collect();
    eprintln!("validate-spec corpus: {} replayed", all.len());
    assert!(
        failures.is_empty(),
        "validate-spec regressions:\n{}",
        failures.join("\n")
    );
}
