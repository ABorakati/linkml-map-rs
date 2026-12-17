//! Zero-dependency formally verified kernels for `linkml-map-rs`.
//!
//! Every module in this crate is **both**:
//! 1. Compiled directly into `linkml-map-core` by `cargo` with zero external dependencies, and
//! 2. Formally verified directly on the exact same Rust source by Verus:
//!    ```bash
//!    verus --crate-type=lib crates/linkml-map-verified/src/lib.rs
//!    ```
//!
//! Dual compilation uses `#[cfg_attr(verus_keep_ghost, verus_verify)]` and
//! `#[cfg_attr(verus_keep_ghost, verus_spec(...))]` on production types and functions,
//! plus the [`verus_only!`] macro for ghost specs and proof lemmas.
//! Loops whose invariants mention ghost state carry the same `verus_spec`
//! attribute, which needs `proc_macro_hygiene` under Verus only.

#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(not(verus_keep_ghost))]
#[macro_export]
macro_rules! verus_only {
    ($($tt:tt)*) => {};
}

#[cfg(verus_keep_ghost)]
#[macro_export]
macro_rules! verus_only {
    ($($tt:tt)*) => {
        ::vstd::prelude::verus! { $($tt)* }
    };
}

/// A closure with a Verus specification: `spec_closure!([ret => requires ..,
/// ensures ..] |args| -> T { body })`. Under Cargo it is the plain closure;
/// under Verus the specification is attached to it (an attribute on an
/// expression, which stable Rust does not accept). Verus checks the body
/// against it like any function body.
#[cfg(not(verus_keep_ghost))]
#[macro_export]
macro_rules! spec_closure {
    ([$($spec:tt)*] $closure:expr) => {
        $closure
    };
}

#[cfg(verus_keep_ghost)]
#[macro_export]
macro_rules! spec_closure {
    ([$($spec:tt)*] $closure:expr) => {
        #[verus_spec($($spec)*)]
        $closure
    };
}

pub mod collection_cast;
pub mod decimal_exp;
pub mod enum_coerce;
pub mod expr_gate;
pub mod inherit_merge;
pub mod inheritance;
pub mod interner;
pub mod inverter_rules;
pub mod lexer_brackets;
pub mod merged_row;
pub mod model;
pub mod model_twins;
pub mod ordered_run;
pub mod parser_depth;
pub mod pydict;
pub mod pyset_probe;
pub mod pyset_table;
pub mod reorder_buffer;
pub mod schema_rules;
pub mod slot_precedence;
pub mod temporal_calendar;
pub mod unit_dimensions;
pub mod yaml_timestamp;
