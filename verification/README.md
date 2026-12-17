# LinkML-Map Formal Verification Suite

`linkml-map-rs` uses [Verus](https://github.com/verus-lang/verus) in a **two-tier
formal verification architecture** enforced by CI
([`.github/workflows/verus.yml`](../.github/workflows/verus.yml)). Both tiers
are required to pass with **0 errors** and no trusted escape hatches (`admit()`,
`assume(...)`, `external_body`, `#[verifier::external]`, `assume_specification`).

## Two-Tier Architecture

### Tier 1 — Directly-Verified Production Crate (`crates/linkml-map-verified`)

[`crates/linkml-map-verified`](../crates/linkml-map-verified) is a
**zero-dependency** Rust crate that closes the model-to-code gap: the exact
same `.rs` source files are:

1. **Compiled directly into `linkml-map-core` and `linkml-map-pipeline` by `cargo`** (with zero runtime
   overhead and zero external dependencies), and
2. **Formally verified directly by Verus** via
   `verus --crate-type=lib crates/linkml-map-verified/src/lib.rs`.

Dual compilation is achieved with `#[cfg_attr(verus_keep_ghost, verus_verify)]`
and `#[cfg_attr(verus_keep_ghost, verus_spec(...))]` on production types and
functions, plus the crate's `verus_only!` macro for ghost specifications and
proof lemmas (which expands to nothing under Cargo and to `vstd::prelude::verus!`
under Verus).

Each row below names only the kernel items `linkml-map-core` / `linkml-map-pipeline`
actually call (directly, or through another kernel in the table), what Verus
proves about them, and what it does **not** prove.
The rows between the `production-claims` markers are checked by
[`check_claims.py`](check_claims.py) in CI: every verified item they cite in
backticks must be referenced from production source, or from the executable
code of a verified module that production uses.

A proof is only as good as its statement. Several kernels are decision tables
whose `ensures` restate the function body (`res == spec_f(args)` with `spec_f`
written from the same code); for those, Verus proves panic-freedom and totality,
but agreement with upstream Python rests on the unit tests and the differential
suite (`tests/differential/`), not on the proof.

<!-- production-claims:start -->
| Module | Called from | Proved | Not proved (covered by tests, or open) |
| --- | --- | --- | --- |
| [`lexer_brackets.rs`](../crates/linkml-map-verified/src/lexer_brackets.rs) | [`expr/lexer.rs`](../crates/linkml-map-core/src/expr/lexer.rs) | `BracketTracker`: `bracket_floor <= level <= MAX_BRACKET_LEVEL` and `fstring_level <= 150` after every operation; no overflow or underflow; `enter_fstring_field` fails without changing state at either limit; `exit_fstring_field` restores the saved `level` and `bracket_floor`. | That the lexer pairs every enter with its own exit (it does, by recursion). `BracketSave` fields are private, so a save can only come from `enter_fstring_field`. |
| [`parser_depth.rs`](../crates/linkml-map-verified/src/parser_depth.rs) | [`expr/parser.rs`](../crates/linkml-map-core/src/expr/parser.rs), [`expr/asteval/parse.rs`](../crates/linkml-map-core/src/expr/asteval/parse.rs) | `DepthTracker`: `depth <= max_depth` always; `enter` succeeds iff `depth < max_depth` and then adds exactly 1, and a refused `enter` changes nothing (so a nesting error inside the asteval parser's backtracking probes does not shorten the limit for the retry); `exit` subtracts 1, saturating at 0. | That each parser pairs `enter` and `exit`: every call site (2 in `parser.rs`, 7 in `asteval/parse.rs`) is the three-line pattern `enter()?; let r = inner(); exit(); r`, which exits on both `Ok` and `Err`. Checked by reading, not proved: the parsers themselves are outside Verus. |
| [`slot_precedence.rs`](../crates/linkml-map-verified/src/slot_precedence.rs) | [`engine/sources.rs`](../crates/linkml-map-core/src/engine/sources.rs) | `resolve_single_source_index` equals the shared model's `_resolve_sources` (`model::resolve_source_cells`) under the engine's ambiguity policy. Hence `Ok(None)` iff every cell is missing, `Ok(Some(i))` iff exactly one cell is present, a lone ambiguous cell gives `Ambiguous(i)` and never `Ok` (`_AMBIGUOUS` non-leakage), and two or more non-missing cells give `Multiple` (`lemma_resolution_properties`). | Core filters nulls before building cells, so the `Missing` cases never arise on the production path. |
| [`decimal_exp.rs`](../crates/linkml-map-verified/src/decimal_exp.rs) | [`decimal.rs`](../crates/linkml-map-core/src/decimal.rs) | `Decimal` holds its coefficient digits and exponent in a `DecimalDigits`, whose fields are private and whose `#[verifier::type_invariant]` is Python's construction range, `MIN_ETINY <= exp` and `exp + len - 1 <= MAX_EMAX` with `len` the length of the stored digits, together with the coefficient spelt as `str(int)` (ASCII digits, no leading zero unless it is `0`; `canonical_digits`). Every `DecimalDigits` comes from a verified constructor, so every `Decimal` satisfies the invariant and the former `expect` calls are gone. `DecimalDigits::parse` (`Decimal(str)`): `Some` exactly when the digits are ASCII digits and `raw_exp - frac_len` is in range for `spec_significant_len` coefficient digits (`len(str(int(digits)))`), with the leading zeros dropped. `DecimalDigits::from_u64` (`Decimal(int)`): the digits spell the integer (`spec_digits_value`), exponent 0, at most 20 digits. `DecimalDigits::trimmed`: drops exactly the trailing zeros, adds their count to the exponent, and turns `0` into `0E0`. `DecimalDigits::context_round` (`normalize()` before trimming): `None` (`decimal.Overflow`) exactly when the adjusted exponent is above the default context's `Emax`, before or after rounding; otherwise the coefficient's value is `spec_round_half_even` of the old value to a unit of `10 ** spec_normalize_drop` (the quotient, plus one when the remainder is above half a unit or exactly half with an odd quotient) and the exponent grows by the drop. The digit-level rounding (carry included) is proved equal to that arithmetic statement (`lemma_round_half_even_digits`, `lemma_canonical_ndigits`). `DecimalDigits::adjusted`, `DecimalDigits::point`, `DecimalDigits::exp`: exact and within `MIN_ETINY ..= MAX_EMAX + 1`. `checked_shift_exp_range` (used for the fixed-point length limit): no `i64` overflow for any input, result equal to the mathematical integer arithmetic, range check exact. | `spec_normalize_drop` and the order of the two `Emax` checks transcribe libmpdec's default-context `normalize()` (`prec = 28`, `Etiny`, `Emax`); agreement with CPython rests on the unit tests, not on libmpdec source. Core still reads the literal (sign, `.`, exponent digits, the `str.isspace()` / `_` / Unicode-digit preprocessing) before `parse`, and builds the spellings (`str()`, `format(d, 'f')`), the numeric order and the hash from the digits and the verified `exp` / `adjusted` / `point`: slicing the digits by byte offset relies on them being ASCII, which the invariant guarantees but core does not re-prove. vstd's trusted specifications of `str::is_ascii`, `str::as_bytes`, `str::len` and `String::push` are assumed. |
| [`inheritance.rs`](../crates/linkml-map-verified/src/inheritance.rs) | [`normalize/inheritance.rs`](../crates/linkml-map-core/src/normalize/inheritance.rs) | `resolve_ancestors_by_name` takes the class derivations by name (`DeclNames`: the name, `mixins` and `is_a` as written) plus the root, interns every name with `Interner` (the derivations' own names first, so the `i`-th derivation's id is at most `i` and below the list's length, as the id-level kernel requires; then their parents; then the root's names), and runs the id-level kernel. Proved: there are distinct names and an interning of the list and the root under them (every id is the index of its name, so two ids are equal exactly when the strings are; an `is_a` of `""` is no parent, as upstream's `if cd.is_a`; an empty mixin name is kept, and is missing) such that the result is upstream's on that list, against `named_ancestors`, a transcription of upstream `Transformer._class_derivation_ancestors` together with `_find_class_derivation_by_name` (`find_first`, proved to be the first match): the walk starts from the root it is handed, every parent name (the root's own name included) is looked up in the list, first match, and dict keys are names. It returns `Ok(order)` exactly when upstream returns a dict whose keys are the names of `order`, in that order, with each value the first derivation of that name; `MissingParent(name)` exactly when upstream raises `KeyError` for the parent named `name` (the id is mapped back through the interner, in range because a `KeyError` only ever names a parent of the root or of a derivation); and `Cycle(c)` exactly when upstream raises `RecursionError` at every recursion limit, with `c` the index of a derivation that is its own ancestor by name. Upstream's outcomes exclude one another (`lemma_named_outcome_unique`). Inside, the first-match table and the graph (the root as an extra node no edge reaches) are built by verified code, and `lemma_simulates_ancestors` proves the graph walk matches the name walk call for call; the graph DFS `resolve_ancestors` is proved against `upstream_ancestors` (on `Ok` the order is duplicate-free, holds exactly the root's proper ancestors, and none lies on a cycle). The DFS runs upstream's recursion on an explicit stack of frames (one per active call: the derivation, how many mixins it has handled, whether it has handled `is_a`), not on the Rust call stack; the loop invariant `stack_inv` ties each frame to upstream's loop over that call's parents (`frame_top`) and to the call above it (`frame_link`). So stack use does not grow with the depth of the hierarchy: a 100 000-deep `is_a` chain, mixin chain or cycle resolves on a 2 MiB test thread, where the earlier recursive DFS overflowed and aborted the process. Terminates (by unvisited nodes, then parents left on the stack, then stack height); O(V + E); indexing stays in bounds. Example lemmas: diamond, mixin before `is_a`, missing parent, self-cycle, a cycle hiding a missing parent, a root that shares its name with an earlier derivation. | The core glue is unverified and trivially small: `decl_names` borrows each `ClassDerivation`'s fields (unset `mixins` as empty), `Cycle(c)` becomes `CyclicInheritance(all[c].name)`, `MissingParent(name)` becomes `NoClassDerivation(name)`, and the `Ok` loop inserts `all[idx].name -> &all[idx]` (each key new, since the kernel's indices are duplicate-free and first of their name). That the walk over interned ids is the walk over the strings is argued, not proved by a string-level transcription: upstream only ever compares names for equality, and ids are equal exactly when names are (proved). Upstream raises `RecursionError` on acyclic chains about 1000 deep where Rust returns `Ok`: a deliberate divergence, as upstream's limit depends on how deep its caller already is. Which derivation `Cycle(c)` names has nothing upstream to match: upstream's `RecursionError` names no class, and core reports its own `CyclicInheritance` error, whose message names derivation `c` (proved to be on a cycle). Cost: each call interns the whole list and builds the whole graph (expected O(n) with hashing), and core resolves each class derivation separately, so loading n derivations is O(n²) (about 4 to 5 s for 5 000 in a release build, unchanged by interning through `Interner`). |
| [`interner.rs`](../crates/linkml-map-verified/src/interner.rs) | [`inheritance.rs`](../crates/linkml-map-verified/src/inheritance.rs) | `Interner`: `intern` returns the id a name already has, or the next unused id when it is new; `name` returns the name with an id. Proved: the names interned so far, in id order, are distinct, and `intern` appends exactly the names not yet there. So equal strings get equal ids and different strings different ids, and the first `k` distinct names get the ids `0..k`. Lookups go through `std::collections::HashMap` as vstd specifies it (`String` keys, looked up by `str`). | vstd's hash-table model is trusted: that `String` and `str` obey its key model, `RandomState` builds valid hashers, and `HashMap` behaves as its specification says, as `Vec` is trusted elsewhere. Expected O(1) per lookup is a property of the hash table, not proved. Each distinct name is copied into the map, as vstd models `String` and `str` keys but not references. |
| [`schema_rules.rs`](../crates/linkml-map-verified/src/schema_rules.rs) | [`inference/schema_mapper.rs`](../crates/linkml-map-core/src/inference/schema_mapper.rs) | `copy_dict` is proved against `py_copy_dict`, a transcription of upstream `SchemaMapper._copy_dict` (its four loops, each a fold) over the insertion-ordered dict model of [`pydict.rs`](../crates/linkml-map-verified/src/pydict.rs): a dict is a `Seq<(K, V)>` with distinct keys, `d[k] = v` keeps an existing key's place and appends a new one, `del` removes. Keys are named by position (`CopyKey`): `Ok(items)` exactly when upstream returns, and then `items` is upstream's target dict item for item (its keys, their order, and for each value whether it is the source's or the target's own); `Err(j)` exactly when upstream raises `KeyError`, on the source's `j`-th key (the first excluded source key the target lacks). An `include` name the source lacks may stand for any such name (`lemma_include_absent_names`). Linear in the sizes of the two dicts. `copy_list` is proved against `py_copy_list`, the transcription of `_copy_list` (append if absent, `list.remove` of the first occurrence, `clear`, append if in the source and absent), element for element. `derive_slot_cardinality`: `inlined` / `inlined_as_list` for each cast. | The glue around the two kernels is unverified: naming dict keys by position (`get_index_of`), interning list elements (equal strings, equal ids; a non-string element gets an id of its own), Python's `in` and iteration over a `str` / `list` / `dict` `exclude` or `include`, and rebuilding the `IndexMap` / `Vec` from the kernel's result. It is covered by an `IndexMap` round-trip test, proptests against a line-for-line port of both upstream functions, and a one-off run of 600 random cases (string, list and dict directives) against the 0.6.0 wheel with no mismatch. The `KeyError` text is tested, not proved. On a raise the target is left as it was where upstream has partly changed it; `derive_schema` stops there, so nothing reads it. `_copy_list` stays quadratic, as upstream's `in` and `remove` are. Production ignores the derived `multivalued` flag (parity). |
| [`collection_cast.rs`](../crates/linkml-map-verified/src/collection_cast.rs) | [`engine/mod.rs`](../crates/linkml-map-core/src/engine/mod.rs) | Each kernel equals a transcription of the upstream code it ports (same branches, same comparisons, named after the Python function): `should_coerce_to_multivalued` / `should_coerce_to_singlevalued` equal `_is_coerce_to_multivalued` / `_is_coerce_to_singlevalued` (`transformer.py`), the former's list literal `[MultiValued, MultiValuedDict, MultiValuedDict]` kept verbatim, so `MultiValuedList` never forces a wrap (`lemma_multivalued_dict_typo`); `stringification` with `reversed` unset counts as forward. `plan_cardinality_coercion` equals `_coerce_cardinality`, `plan_multivalued_to_singlevalued` the no-`stringification` tail of `_multivalued_to_singlevalued` (`None` for 0 items, `vs[0]` for 1, `ValueError` for more), and `plan_reshape` the branches of `_reshape_collection`, including the truthiness of `dictionary_key` (an empty key keeps the list). `list_shape` classifies a length. | The reduction of a `Value` to `ValueShape` and of `CollectionType` to `CastTarget`, the target-slot lookup, and the reshape itself (keying, unkeying, the error raised for a missing key or a non-dict item, where Rust keys by `""` or skips the item) are unverified glue. The stringification paths of `_multivalued_to_singlevalued` / `_singlevalued_to_multivalued` are not kernels. |
| [`merged_row.rs`](../crates/linkml-map-verified/src/merged_row.rs) | [`engine/merged_row.rs`](../crates/linkml-map-core/src/engine/merged_row.rs) | `plan_merge` is proved against `py_merge_rows`, a transcription of upstream `ObjectTransformer._merge_rows` (the `ambiguous` set and the two loops) over the `pydict` dict model, with columns named by position (`MergeKey`). For every upstream parent row that core's parent stands for (its non-`_AMBIGUOUS` items are core's parent map, in order; its `_AMBIGUOUS` items are the inherited ambiguous names) and every join key that equals the parent's column `i` exactly when core's `k == join_key` said so, the plan's map is upstream's merged dict without its `_AMBIGUOUS` items, in order, each key with its own column's value, and its ambiguous list holds exactly the keys upstream maps to `_AMBIGUOUS`, each once (`represents`). The result stands for upstream's merged row in the same sense, so a merge inside a merge is covered at any depth. `lemma_merge_hypotheses_hold` shows the hypotheses can be met (the guarantee is not vacuous). Each column's fate goes through `merge_optional_column` / `merge_column_origin` / `lookup_unqualified`: ambiguity is absorbing, a column from two distinct tables becomes ambiguous (never silently overwritten), merging the same table is idempotent. Linear in the number of columns. | The glue is unverified: looking each name up by position (`get_index_of`, `== join_key`) and rebuilding the `IndexMap` and the name list from the plan. A proptest compares two nested merges with a line-for-line port of `_merge_rows`. The order of the ambiguous names is not compared (only membership is read), nor is the debug log line (upstream logs only the new names, sorted). `rows_by_table` is not in the kernel. |
| [`inverter_rules.rs`](../crates/linkml-map-verified/src/inverter_rules.rs) | [`inference/inverter.rs`](../crates/linkml-map-core/src/inference/inverter.rs) | Each kernel equals a transcription of the part of `inverter.py` it ports: `decide_expr_inversion` the `if sd.expr:` block of `invert_slot_derivation` (word expression becomes the source; otherwise `None` when not strict, else raise); `derive_inverted_cast` its `cast_collection_as` block, with the class-range and identifier tests as separate inputs; `invert_stringification_reversed` `reversed = not reversed` (`None` inverts to `True`); `is_pv_source_count_invertible` the `len(pv_deriv.populated_from or [pv_deriv.name]) > 1` check of `invert_enum_derivation`; `swap_slot_pair` / `invert_mapping_pairs` the `name=<source>, populated_from=<name>` construction of every inverse, the permissible values in order (inverting twice is the identity). | The truthiness tests, `re.match(r"^\w+$")` (`is_word_string`), the schema lookups and the dict inserts are unverified glue covered by the inversion tests (`tests/invert/`). `invert_mapping_pairs` does no injectivity check (matching upstream's silent dict overwrite). |
| [`expr_gate.rs`](../crates/linkml-map-verified/src/expr_gate.rs) | [`expr/eval.rs`](../crates/linkml-map-core/src/expr/eval.rs), [`expr/syntax.rs`](../crates/linkml-map-core/src/expr/syntax.rs), [`expr/gate.rs`](../crates/linkml-map-core/src/expr/gate.rs), [`expr/error.rs`](../crates/linkml-map-core/src/expr/error.rs) | `PublicAttr::new` refuses exactly the attribute names whose first code point is `_` (upstream `_distributed_getattr`'s `attr.startswith("_")`: dunders and `_x` alike; `x_`, `é` and the empty name are allowed). It decides on the first UTF-8 byte, which `lemma_private_iff_first_byte` proves equivalent. Every `PublicAttr` carries that as a type invariant, and the restricted evaluator's attribute reads and method calls take a `PublicAttr`, so a lookup cannot skip the check. `gate_mode_from_bool`, `slot_pre_dispatch`, `fallback_action`, and the fallback decision inside `on_eval_error`: evaluation falls back to the unrestricted evaluator iff the mode is unrestricted **and** the error is a restricted-mode rejection; in restricted mode a rejection is always final. Error classification: `is_restricted_rejection` (which `ExprError::is_restricted_rejection` calls on `ExprError::kind`) is true for an `ExprErrorKind` iff upstream's `except (InvalidExpression, TypeError, ValueError)` catches every Python exception that kind stands for, and false iff it catches none (each kind is one or the other: only `Eval` is caught). `on_eval_error`, which both gates call, falls back exactly when the transcribed handlers of `_eval_expr` (L705-709) and `transform_enum` (L1355-1358) call `_unrestricted_eval`, for every exception the kind stands for. `PrivateAttr::error_kind` is the kind of the private-name `NameError` and is never caught, so unrestricted mode never falls back on it. | Which Python exceptions each `ExprError` variant stands for (`raised_as`) is the documented contract of the variants, not derived from the evaluator: each construction site choosing the right variant is covered by the expression tests and the differential fuzzer. `ExprError::kind` / `with_kind` (one kind per variant) and the error text are unit-tested, not proved; the Display text is unchanged. The asteval interpreter (`expr/asteval/`) has its own unverified rule, which allows `src._x` as upstream does. `str.format` field attributes are outside the rule; Rust resolves only scalar data attributes there, a deliberate divergence from an upstream hole (see `pymethods.rs::format_getattr`). |
| [`ordered_run.rs`](../crates/linkml-map-verified/src/ordered_run.rs) | [`pipeline/src/driver.rs`](../crates/linkml-map-pipeline/src/driver.rs) | `OrderedRun` makes every sequence-number decision of the ordered collector. `dispatch` hands out `0, 1, 2, ...` and refuses, changing nothing, exactly when the window is full or `usize::MAX` rows were dispatched (`DispatchRefusal`), so rows in flight (dispatched, not yet emitted) never exceed `window`, which is the window semaphore's permit count. `complete` accepts a row only under a sequence number that was dispatched, is not yet emitted and has no row yet, and otherwise refuses with its reason (`CompleteRefusal`) without changing anything, so a completed row is never replaced. `drain` hands out `emitted, emitted + 1, ...`, each with the row completed under it, stops only at a sequence number with no row, and returns how many (the permits to give back). Over a whole run, against ghost records of the completed rows and of every pair handed out: the pairs emitted so far are always exactly `(0, completed[0]), ..., (emitted - 1, completed[emitted - 1])`, so each sequence number is emitted at most once, in increasing order, with no gap. `finish` is `Ok` iff `emitted == dispatched == rows_read`, and then the run emitted `(i, completed[i])` for exactly the `i` in `0..rows_read`; otherwise `EndOfStreamError` names the first unfinished row, or the two counts. | The async plumbing in `stream_segment` is unverified glue: the reader's row count handed to `finish`; the dispatcher taking a window permit before `dispatch` (so a refusal is an internal error, never a wait) and the collector returning one permit per drained row; forwarding the drained rows to the writer (a plain loop, in order); sharing the run between the two tasks behind a `Mutex`; `catch_unwind` turning a worker panic into a `WorkerPanic` row error, which `row_error_is_fatal` makes fatal even under `--continue-on-error`; and `join_task` making a panic in any task, a poisoned lock included, fatal. These are covered by the driver unit tests and the pipeline proptests (ordered and unordered output, channel depth 1 to 256, several worker counts). The unordered collector checks its own row count. |
| [`reorder_buffer.rs`](../crates/linkml-map-verified/src/reorder_buffer.rs) | [`ordered_run.rs`](../crates/linkml-map-verified/src/ordered_run.rs) | `ReorderBuffer` holds the completed rows of an `OrderedRun` until their turn. `insert` never overwrites: it refuses a stale, duplicate, out-of-window or `usize::MAX` sequence number with its reason and leaves the buffer unchanged. `drain_ready` emits `next_seq, next_seq + 1, ...` in order, each with the row stored under it, and stops only at a missing row, so a row whose predecessors have all arrived is emitted by the next drain. Nothing is pending below `next_seq`, so no row is emitted twice. | Nothing beyond the `ordered_run.rs` row: that `OrderedRun` keeps every completed row inside the window, so `insert` refuses only a duplicate or an emitted row, is proved there. |
| [`temporal_calendar.rs`](../crates/linkml-map-verified/src/temporal_calendar.rs) | [`temporal.rs`](../crates/linkml-map-core/src/temporal.rs) | `is_leap_year` (4/100/400) and `is_valid_date` / `is_valid_time` / `is_valid_tz_offset_minutes`: exact ranges, no overflow. `cmp_ymd` is a total order (`Equal` iff equal, antisymmetric, transitive). `ordinal_days` is defined exactly on valid dates. | Splitting the text into fields is the `yaml_timestamp.rs` row. Which check fails first, and the error text, are in core and unit-tested. |
| [`yaml_timestamp.rs`](../crates/linkml-map-verified/src/yaml_timestamp.rs) | [`temporal.rs`](../crates/linkml-map-core/src/temporal.rs) | `scan_timestamp` is proved against `timestamp_matches`, a group-by-group transcription of PyYAML 6.0.3's `SafeConstructor.timestamp_regexp` over the match's group spans, which is what upstream parses dates with (it never calls `fromisoformat` or `strptime`). The transcription covers 4-digit year, 1-2 digit month, day and hour, `T`, `t` or a run of blanks as separator, any number of fraction digits, optional blanks before `Z` or `±H[H][:MM]`, and Python's `$` (end of text, or before one final `\n`). It returns `Some` exactly when the text has a match. The fields it returns are then what PyYAML's timestamp constructor computes from the groups of every match: `int(group)`, the microsecond as `fraction[:6]` right-padded to six digits, and the offset as `±(60 * tz_hour + tz_minute)` minutes (`TzText`), with `Z` giving UTC and no `tz` group a naive value. Every match gives the same fields. All indexing is in bounds and no arithmetic overflows. | The kernel reads UTF-8 bytes where the regex reads code points; they agree because the pattern only matches ASCII (argued in the module documentation, not proved). The resolver's pattern, which decides which plain scalars are timestamps, is not covered. In core, `from_yaml_timestamp` does the range checks and orders the errors as upstream does: no match first, then the offset (the `timezone` is built before `datetime(...)` is called), then the date, then the time, all with CPython 3.13's messages. That order is unit-tested, not proved. The transcription itself was checked against Python's `re` on 300,000 random strings, but that check is not part of CI. |
| [`unit_dimensions.rs`](../crates/linkml-map-verified/src/unit_dimensions.rs) | [`engine/units.rs`](../crates/linkml-map-core/src/engine/units.rs) | `make_ratio_dim`, `check_conversion_with_bridge` (with its private helper `dims_compatible`): a conversion is accepted only between equal dimensions or through an authorised molecular-weight / valence bridge; anything else is rejected. | Conversion factors, temperature offsets and the numeric result. There is no dimension arithmetic in the module. |
| [`enum_coerce.rs`](../crates/linkml-map-verified/src/enum_coerce.rs) | [`enum_index.rs`](../crates/linkml-map-core/src/enum_index.rs), [`engine/coerce.rs`](../crates/linkml-map-core/src/engine/coerce.rs) | Each kernel equals a transcription of the upstream code it ports: `select_tier_resolution` equals `EnumIndex.match` (the first of the key, meaning, title, alias tiers that has the spelling decides, even when ambiguous) and `resolve_match_count` `EnumIndex.resolve` (`len(keys) == 1`, else non-empty, else none). `plan_scalar_coerce` equals the scalar part of `_coerce_datatype` with `_to_decimal` and `_to_bool` (`decimal` and `boolean` first, then `cmap.get`, `isinstance(v, cls)`, `cls(v)`; `isinstance(True, int)` keeps a bool for `integer`), and `plan_map_object_coerce` the type branch of `map_object` (no `isinstance` test, so `int(True)` is `1`). The leaves `int(v)`, `float(v)`, `str(v)` name the core routine for the input's kind (`py_int`, `py_float`, `py_str`). | The string comparisons that pick a `TargetTypeKind`, the `Value` to `InputValKind` reduction, the list / dict recursion, and the routines themselves (number parsing, `str()`, the boolean literal table, the problem strings) are unverified, covered by unit tests and the compliance suite. |
| [`pyset_probe.rs`](../crates/linkml-map-verified/src/pyset_probe.rs) | [`pyset_table.rs`](../crates/linkml-map-verified/src/pyset_table.rs) | `probe`, the probe loop of `SlotTable` lookups, adds and clean inserts, terminates and returns CPython's answer, given a closure that is true to one fixed table (the ghost `table`) of power-of-two size with at least one unused slot (`probe_table_ok`): every answer `reports` the slot's state, an unused slot or a dummy as such and an active entry as holding the key (`Match`) or not (`Other`). Which of the two is the closure's answer at each visit; nothing requires it to repeat itself when a slot is visited twice, as CPython calls `__eq__` afresh. It returns the first position of CPython's probe sequence whose slot is unused or was answered `Match`, over the answers recorded at each position (`answered`, `probed_past`), and on a miss the last dummy met before the unused slot (`last_dummy_before`); for a closure that answers exactly the table, that is the first slot that is unused or holds the key (`lemma_exact_answers`). The sequence is stated as modular arithmetic: window `t` starts at `hash mod cap`, then at `(5i + 1 + perturb) mod cap` with `perturb` divided by 32 per window, and also covers the next nine slots (CPython's linear probes) when they fit. Termination: `lemma_lcg_full_period` proves that for every power-of-two capacity, `i -> (5i + 1) mod cap` reaches every slot from any start within `cap` steps (Hull–Dobell for this map, proved constructively), and the loop decreases `(perturb, steps left to an unused slot)`. The step helpers it calls (`probe_index`, and the crate-private `next_perturb`, `next_probe` and `probe_end`) equal CPython's 64-bit wrapping formulas and these modular forms, on 32- and 64-bit targets. `probe_index` and `next_finger` (used by `pop`) stay within `mask`; `needs_grow` returning false implies `fill < cap`; `next_capacity` is the smallest power of two (at least `MIN_SIZE`) above `cap`, as CPython's resize loop computes it; no overflow. | CPython 3.13 `setobject.c` `set_add_entry` (L174-176) sets `freeslot = entry` at every dummy it passes, so the *last* dummy met is the one reused; the `pyset` scenario tests check this against CPython. The table invariant `probe` needs is proved in the `pyset_table.rs` row. |
| [`pyset_table.rs`](../crates/linkml-map-verified/src/pyset_table.rs) | [`pyset.rs`](../crates/linkml-map-core/src/pyset.rs) | `SlotTable` holds CPython's set table (the slots, `fill`, `used`, the `pop` finger) and does everything that reads or changes them; `pyset.rs` passes Python's `==` in as a closure. **Invariant** (`wf`): `fill` counts exactly the non-empty slots, `used` exactly the active ones, `fill < slots.len()`, and the size is a power of two at least `MIN_SIZE`. `new` establishes it and every operation keeps it (fields are private), so `probe`'s precondition (`probe_table_ok`) holds by construction rather than by assumption: only an add into an unused slot raises `fill`, and it resizes as CPython does once `fill * 5 >= mask * 3`, which leaves `fill = used` below the new size; a resize whose capacity would not fit a `usize` is refused (`CapacityOverflow`) before anything changes. **Behaviour**, each against `setobject.c`: `add` (set_add_entry) returns `false` with nothing changed when the probe met an entry `eq` called equal (`lookup_found`), and otherwise puts the key in the last dummy met before the first unused slot, or in that slot when no dummy was met (`lookup_missed`, `added_to`), then, after a fresh slot only and once `fill * 5 >= mask * 3` (`grows`), resizes for `used*4` (`used*2` above 50000, `spec_minused`); a resize (`resized_from`) goes to the smallest power of two at least `MIN_SIZE` above `minused` (`resize_capacity`, CPython's loop), keeps the small table unchanged when it has no dummies, and otherwise reinserts the active entries in slot order, each at the first empty slot of its probe sequence (`clean_layout`, `full_entries`, `first_empty`). `discard` turns the entry found into a dummy; `contains` answers as the probe found; `pop` takes the first active slot at or after `finger & mask`, wrapping (`pops_at`), leaves a dummy and sets the finger past it; `reserve_for` (set_merge / set_update_dict's up-front resize) and `drop_dummies` (set_difference_update_internal's "more than 1/4th are dummies") resize under CPython's conditions and sizes; `merge` (set_merge) copies `other`'s slots when this table is empty, the same size and `other` has no dummies, inserts them clean in slot order when it is only empty, and otherwise adds each entry in slot order (`added_each`); `map_keys` and the table's `Clone` keep the layout (`same_shape`). As sets iterate their slots in order, these fix the iteration order. **No purity assumption**: the probe closure reads the slots through a shared borrow, so whether each slot is unused, a dummy or active is fixed for the probe (the ghost table is `kinds` of that one slot vector); whether an active entry holds the key is whatever `eq` answered at that visit (`eq_answer`, `eq_answers`), with `eq` called only on equal hashes, as CPython does. | Python's semantics (`py_hash`, `set_eq`, the insertion-ordered fallback for randomised hashes) and the set operators' choices (which set is walked, copied or probed, in `pyset.rs`) are unverified glue, covered by the `pyset` scenario tests and the differential tests. Keys copied by `merge` and `Clone` are clones: the specs fix their slots and hashes, not that `Clone` copies faithfully. `CapacityOverflow` cannot occur (a table of more than `usize::MAX / 2 + 1` slots cannot be allocated); `pyset.rs` turns it into a panic where CPython would raise `MemoryError`. The comparison closure must be callable (`callable`), which every Rust closure is. That CPython reuses the *last* dummy is cited from `setobject.c` in the `pyset_probe.rs` row. |
<!-- production-claims:end -->

#### Verified but not on the production path

These kernels verify, but no production code calls them, so their proofs say
nothing about `linkml-map-rs` behaviour today. Wire them in (and move the claim
into the table above) or delete them.

| Module | Items |
| --- | --- |
| `model.rs`, `model_twins.rs` | `select_branch` (`model.rs`) and `mapping_step`, `offset_step`, `dotted_route`, `join_step`, `post_pipeline`, `cast_step`, `cardinality_step`, `datatype_source`, `enum_source`, `reshape_step`, `nested_plan`, `melt_slots`, `melt_keeps`, `melt_copies_id`, `unit_system`, `unit_step`: the executable twins of the model's decisions, each proved equal to the spec function the model is built from. Only the link tests ([`tests/slot_precedence_link.rs`](../crates/linkml-map-core/tests/slot_precedence_link.rs), [`tests/slot_model_link.rs`](../crates/linkml-map-core/tests/slot_model_link.rs)) call them, to compare the engine with the model; `enum_source`, `reshape_step` (beyond `Keep`) and `unit_system` are not driven through the engine there. |
| `slot_precedence.rs` | `classify_slot_strategy`: the shared model's branch, restricted to value / expr / populated_from / sources (`Omit` is the implicit copy of an absent column). The engine dispatches through its own `if` chain; [`tests/slot_precedence_link.rs`](../crates/linkml-map-core/tests/slot_precedence_link.rs) runs the engine on all 32 combinations against it, and on all 256 field/row combinations against the model's executable twin. |

### Shared semantic model (`crates/linkml-map-verified/src/model.rs`)

One spec-level statement of upstream `ObjectTransformer._derive_slot` for a
single slot, written from `reference/upstream-python/` with an `// UPSTREAM:`
citation on every rule. Both the Tier 1 kernel specs in `slot_precedence.rs`
and the Tier 2 file `verification/verus/slot_precedence.rs` are stated over it,
so the two tiers cannot disagree on what it covers.

- **What it states.** The branch order, and the value of every branch:
  - `value`; `expr` (evaluation abstract);
  - `populated_from`: a plain name, or a dotted path in upstream's order (a join
    of the class derivation, a table of a merged row, `SourceClass.field`, an
    inlined path, a foreign key, else the `ValueError`), each join path of
    `_perform_join_resolution` (pre-joined row, `join_keys` failure, no key, no
    lookup index, unknown table, miss, match); then `missing_values`,
    `value_mappings` before `expression_mappings` (hit, miss, and an expression
    mapping whose value is `None`, which raises), then `offset` (skipped for
    `None`, kept for an absent field, a `TypeError` for an ambiguous one, add or
    subtract);
  - `sources`, and the implicit copy;
  - `unit_conversion`: which unit and unit system are used (UCUM unless the
    schema unit says otherwise), when it is null, skipped or fails, and the
    structured-value checks; the numbers are not modelled (`convert_units` is
    uninterpreted);
  - slot-level `pivot_operation`: which slots `perform_melt` melts, which cells
    give a record and which id slots are copied;
  - nested `class_derivations`: which recursive `map_object` calls are made, in
    order, with which row, source type and target type, which results are kept,
    and how the target slot shapes the result (`theorem_nested_calls_in_order`).
- **Post-processing.** Which pipeline runs (keyed on the source slot and the
  `value` / `expr` fields, not the branch: `theorem_pipeline_follows_the_fields`),
  its steps in upstream's order, `_coerce_cardinality` in full (`cast_collection_as`,
  `stringification` by delimiter, JSON, YAML, another syntax or neither, and the
  target slot probes), the cast of `map_object`'s type branch (`str`, `int`,
  `float`, and CURIE expansion and compression only for exactly `uri` and
  `curie`), which range the datatype and enum steps read, and the reshaping.
- **What stays abstract.** Library calls are uninterpreted and named where they
  are declared: expression evaluation, Python arithmetic, `str` / `int` /
  `float`, the CURIE converter, `str.split` / `str.join`, JSON and YAML,
  `_coerce_datatype`, enum resolution, unit conversion, the recursive
  `map_object`, the DuckDB lookup, the inlined-path and foreign-key walks. Python
  truthiness and the shape of a value are facts of the context.
- **Known divergences are parameters.** Upstream's `_AMBIGUOUS` leak and the
  engine's refusal are the two values of `AmbiguousSourcePolicy`;
  `theorem_policies_differ_only_on_a_lone_ambiguous_source` proves that is the
  only difference. The engine's `aggregation_operation` branch (absent from
  upstream 0.6.0), its `_source_class` virtual column and its
  `molecular_weight` / `valence` unit bridging are outside the model.
- **Validated against the engine.** Every decision has an executable twin
  proved equal to its spec function (table above): `select_branch` in
  `model.rs`, the rest in `model_twins.rs`, which `model.rs` does not include, so
  the Tier 2 file does not compile them. `tests/slot_precedence_link.rs`
  checks branch selection on all 256 field/row combinations;
  `tests/slot_model_link.rs` drives the engine down every path of the mappings
  (32 combinations), the offset (16), the post-processing pipelines, the type
  cast, the cardinality coercion (all 1,440 combinations of cast, stringification,
  `reversed`, target slot and value shape, less those the reshaping changes),
  the datatype range, the join steps short of a pre-joined row, three dotted
  routes, the nested plans, the melt and the unit-conversion decisions. Where
  the engine and the model disagreed, the released `linkml-map` 0.6.0 wheel
  decided which was right; each time it was the model. This found and fixed: `value_mappings: {}` nulling the value; CURIE expansion applied after
  post-processing (to `uriorcurie`, `value` / `expr` and hidden slots, keeping
  what it could not rewrite, ignoring the specification's prefixes); spec and
  structured units converted outside UCUM; an expression mapping whose value is
  `None` giving null instead of raising; a join with only one of `source_key` /
  `lookup_key` resolving instead of raising; YAML stringification passing a
  non-string through; and the texts of the unit-conversion errors and of
  `Unknown syntax`.
- **Not linked to the engine:** the pre-joined join paths, the inlined-path and
  foreign-key routes, the ambiguous-cell paths of the offset (the engine raises
  as upstream does) and of the melt (the engine drops an ambiguous column from a
  merged row and so leaves it out of the melt, where upstream emits a record
  holding the sentinel: a known divergence), the enum range, and the reshaping
  beyond `Keep`.

### Tier 2 — Standalone Idealised LinkML-Map Spec Proofs (`verification/verus/*.rs`)

Self-contained Verus files formalising the broader **Idealised LinkML-Map**
semantics and end-to-end properties that span schema derivation, inheritance
normalisation, and data transformation.

Except for `slot_precedence.rs`, these are hand-written models: no production
code refers to them, so their theorems are statements about the model, not about
`linkml-map-rs`, and they share no definitions with Tier 1 (for example,
`schema_soundness.rs` models a single-mode copy directive, while
`schema_rules.rs` implements the four-phase rule). `slot_precedence.rs` is
stated over the shared model below; the others should move onto it as it
grows.

| File | Scope & Proved Properties |
| --- | --- |
| [`schema_soundness.rs`](verus/schema_soundness.rs) | **Idealised LinkML schema & `derive_schema` ↔ `map_object` type soundness**: well-typed source instances transform into target instances conforming to the derived schema; proves `copy_directive` preservation, cardinality casts (single ↔ multivalued), and enum / `value_mappings` preservation. |
| [`spec_inheritance.rs`](verus/spec_inheritance.rs) | **`is_a` + `mixins` specification normalisation**: cycle-safe termination over arbitrary class-derivation inheritance graphs, preservation of explicit slot derivations over inherited ones, absence of duplicate slot derivations, and idempotence of normalisation. |
| [`slot_precedence.rs`](verus/slot_precedence.rs) | **Stated over the shared [`model.rs`](../crates/linkml-map-verified/src/model.rs)** (included with `#[path]`): precedence `value > unit_conversion > pivot > expr > populated_from > sources > class_derivations > implicit copy` and the truthiness of empty fields; `populated_from` refuses `_AMBIGUOUS`; no sentinel leakage under the engine's policy, while a lone ambiguous source leaks under upstream's; two or more candidates, sentinel included, give `Multiple sources`; single-source success and all-missing to null. Includes the model itself, so its theorems on the mappings, offset, dotted routes, joins, pipelines, casts, cardinality, units and nested plans are re-checked here. Also merge-cell algebra and injective ID minting. |
| [`expr_decimal_kernels.rs`](verus/expr_decimal_kernels.rs) | **Core pure kernels** (mirroring `expr/parser.rs`, `decimal.rs`, and `value.rs`): bounded-depth recursive-descent expression parser termination and depth restoration, checked `i64` decimal exponent arithmetic with canonical zero preservation, and Python-compatible `Value::py_eq` algebraic laws (symmetry, non-NaN reflexivity, NaN irreflexivity, `Bool`/`Int`/`Float` coherence). |
| [`lexer_brackets.rs`](verus/lexer_brackets.rs) | **F-string & bracket nesting state machine** (standalone model of `crates/linkml-map-core/src/expr/lexer.rs`): panic-freedom (no integer overflow/underflow), bracket floor invariant (`bracket_floor <= level <= MAX_BRACKET_LEVEL`), exact state restoration on both `Ok` and `Err`, and guaranteed termination. |

## Running Verus Locally

### Prerequisites

CI is pinned to Verus release `release/0.2026.12.13.c2ee748` and Rust toolchain
`1.100.1-x86_64-unknown-linux-gnu`:

```bash
# 1. Install the Rust toolchain required by the pinned Verus binary
rustup toolchain install 1.100.1-x86_64-unknown-linux-gnu --profile minimal

# 2. Download and unpack Verus (Linux x86_64)
mkdir -p ~/.verus
curl -fsSL \
  https://github.com/verus-lang/verus/releases/download/release/0.2026.12.13.c2ee748/verus-0.2026.12.13.c2ee748-x86-linux.zip \
  -o /tmp/verus.zip
unzip -q -o /tmp/verus.zip -d ~/.verus
export PATH="$HOME/.verus/verus-x86-linux:$PATH"
```

### Verify Tier 1 (Production Crate)

```bash
# Verify the entire production crate directly with Verus
verus --crate-type=lib crates/linkml-map-verified/src/lib.rs

# Or verify a single module
verus --crate-type=lib --verify-module lexer_brackets crates/linkml-map-verified/src/lib.rs

# Build and run unit tests under Cargo (with warnings denied)
RUSTFLAGS="-D warnings" cargo test -p linkml-map-verified
```

### Verify Tier 2 (Standalone Spec Proofs)

```bash
# Verify a single proof file
verus verification/verus/schema_soundness.rs

# Verify all standalone proof files
for f in verification/verus/*.rs; do
  echo "=== $f ==="
  verus "$f"
done
```

### Mutation testing (do the specs notice a wrong body?)

A proof is only as strong as its `ensures`. [`mutate.py`](mutate.py) makes
small changes to the executable code of each verified function (swapped
comparisons, `&&`/`||`, `+`/`-`, constants, enum variants, swapped `if` arms,
deleted state updates) and re-runs Verus on each one. A mutant that still
verifies has *survived*: the spec could not tell the wrong code from the right
one. Ghost code (specs, lemmas, invariants, `proof!` blocks) is never mutated.

```bash
VERUS=~/.verus/verus-x86-linux/verus python3 verification/mutate.py --jobs 4
python3 verification/mutate.py --module pyset_probe   # one module
python3 verification/mutate.py --list                 # show mutants, run nothing
```

The run fails if a survivor lies in a function the production-claims table
cites. Some survivors cannot change behaviour (for example `<=` to `<` against
a bound that a power of two never equals); after review these are recorded with
their reason in [`mutants-equivalent.txt`](mutants-equivalent.txt), reported
separately and not counted as failures. CI runs it weekly and on manual
dispatch (the `mutation` job), since a full run takes several hundred Verus
invocations.

## Idealised Spec (Verus) vs Upstream Python Parity (`tests/differential/`)

`linkml-map-rs` maintains two complementary correctness layers:

1. **Upstream Python Parity (`tests/differential/`)** ensures byte-identical
   output against the pinned upstream Python `linkml-map` implementation,
   including reproducing upstream quirks where safe and documenting deliberate
   divergences in `tests/differential/corpus/<hash>/expected_divergence.md`.
2. **Idealised Spec (`verification/verus/`)** formalises the *clean, sound*
   semantics of LinkML-Map — proving invariants that a sound engine must uphold
   and intentionally rejecting known upstream bugs that violate type safety,
   determinism, or serialization soundness.

| Area | Idealised Spec (Verus) | Upstream Python Parity (`tests/differential/`) |
| --- | --- | --- |
| **Join `_AMBIGUOUS` sentinel leakage** | [`slot_precedence.rs`](verus/slot_precedence.rs) proves, over the shared model, that `populated_from` fails with `AmbiguousColumn` on an ambiguous cell; `sources` does so for a lone ambiguous candidate under the engine's policy and gives `Multiple sources` when two or more candidates hold something. `theorem_policies_differ_only_on_a_lone_ambiguous_source` proves that is the only place upstream and the engine differ in this slice. | Upstream `_resolve_sources` fails to check `_AMBIGUOUS`, leaking `!!python/object/apply:..._AmbiguousType []` in YAML, `<AMBIGUOUS>` in CSV/TSV, and `TypeError` in JSON. Rust deliberately refuses it; tracked in [`tests/differential/corpus/fa1c0134ade9/`](../tests/differential/corpus/fa1c0134ade9/expected_divergence.md). |
| **Bound Python method leakage** | [`schema_soundness.rs`](verus/schema_soundness.rs) & [`expr_decimal_kernels.rs`](verus/expr_decimal_kernels.rs) restrict values to closed, serializable scalar/collection domains; unrepresentable callables cannot be produced as slot values. | Unrestricted `asteval` can return Python bound methods (e.g. `src.order_ref.count`), emitting non-deterministic pointer addresses in CSV/TSV and `!!python/name:None.count ''` in YAML. Rust fails cleanly; tracked in [`tests/differential/corpus/4e8eaa56153c/`](../tests/differential/corpus/4e8eaa56153c/expected_divergence.md). |
| **PyYAML `\\\n` folding & YAML 1.1 quirks** | The idealised model operates on abstract typed values and schemas, independent of YAML emitter quirks, preserving exact string values across transformations. | PyYAML misreads double-quoted scalars folded across lines with `\` at a line end and cannot round-trip U+0085 (documented in [`docs/suggested-upstream-issues.md`](../docs/suggested-upstream-issues.md)); `linkml-map-rs` tracks emitter parity separately via `tests/differential/`. |
| **Purpose & Gate** | Mathematical proof over *all* inputs (unbounded cases, zero `admit()` / `assume(false)`), enforced by [`.github/workflows/verus.yml`](../.github/workflows/verus.yml). | Concrete regression & Hypothesis differential fuzzing against pinned upstream Python, enforced by `differential` and `upstream-drift` CI jobs. |
