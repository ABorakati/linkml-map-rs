category: rust-gap (DuckDB's "Did you mean" suggestion for a missing table)

The join reads the table `org`, which is not registered, so `SELECT * FROM org WHERE ... LIMIT 1` fails. DuckDB adds
`Did you mean "pragma_database_list"?` from its own catalog (views and table functions), and the Rust engine prints the Catalog Error
with the `LINE 1:` text and caret but no suggestion. Upstream's choice for `org` is `pragma_database_list`.

Probing DuckDB 1.5.6 (`duckdb` in the frozen venv) shows the suggestion is not the nearest name under Levenshtein,
Jaro-Winkler, longest common subsequence or bigram Dice over the catalog names, so the choice rule is not ported.
The rest of the message (class, text, `LINE 1:` and caret) matches. Delete this file once the suggestion is ported.
