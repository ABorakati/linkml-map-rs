//! Single source of truth for where expressions live in a transformation spec,
//! and for extracting the cross-table references they contain.
//!
//! Native port of Python `linkml_map.utils.expression_locations`. Cross-table
//! references (`{Table.col}`) can appear in *any* expression — not just
//! `SlotDerivation.expr`, but also enum / permissible-value `expr` and the
//! `expression*` mapping tables inherited from `ElementDerivation`. The join
//! normalizer must scan every one of these, so this module enumerates them in
//! one place: [`ExpressionBearing::expressions`] yields every expression string
//! a derivation carries, and [`extract_table_references`] /
//! [`extract_braced_reference_roots`] pull the references out of one expression.

use std::collections::BTreeSet;

use indexmap::IndexMap;

use crate::datamodel::{
    ClassDerivation, EnumDerivation, KeyVal, PermissibleValueDerivation, SlotDerivation,
};
use crate::expr::{Ast, ExprResult, expression_asts};

// ── expression enumeration ──────────────────────────────────────────────────

/// One entry `iter_expressions` yields: an expression string, or a truthy
/// mapping value that is no `str` (a number, a boolean, a list), on which
/// `ast.parse` raises `TypeError` when the normalizer reads it.
pub type Expression = std::result::Result<String, NonStrExpression>;

/// A truthy `expression*` mapping value that is no string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonStrExpression;

impl NonStrExpression {
    /// The `TypeError` `ast.parse` (`compile`) raises for it.
    pub const MESSAGE: &'static str =
        "TypeError: compile() arg 1 must be a string, bytes or AST object";
}

impl From<NonStrExpression> for crate::error::Error {
    fn from(_: NonStrExpression) -> Self {
        crate::error::Error::Python(NonStrExpression::MESSAGE.to_owned())
    }
}

/// A `*Derivation` that carries expression strings the join normalizer must
/// scan. Mirrors the field set of Python `expression_locations.iter_expressions`
/// (`SELF_EXPR_FIELDS` = `expr`; `MAPPING_EXPR_FIELDS` = `expression_mappings`
/// values, `expression_to_value_mappings` keys, `expression_to_expression_mappings`
/// both sides), which every `ElementDerivation` carries.
pub trait ExpressionBearing {
    /// Every truthy expression carried directly by this derivation, in
    /// `iter_expressions` order. Does not recurse into nested derivations —
    /// callers walk the tree.
    fn expressions(&self) -> Vec<Expression>;
}

/// Push `expr` if present and non-empty (a `SELF_EXPR_FIELDS` field).
fn push_self_expr(out: &mut Vec<Expression>, expr: &Option<String>) {
    if let Some(e) = expr
        && !e.is_empty()
    {
        out.push(Ok(e.clone()));
    }
}

/// Push the expressions of one `MAPPING_EXPR_FIELDS` table, entry by entry:
/// the truthy key when `keys`, then the truthy `entry.value` when `values`.
///
/// PARITY: `iter_expressions` yields `entry.value` on its truthiness alone, so a
/// truthy non-`str` value (`5`, `true`, `[1]`) is yielded too, and the
/// normalizer's `ast.parse` raises `TypeError` on it before any row is read.
fn push_mapping(
    out: &mut Vec<Expression>,
    mapping: &Option<IndexMap<String, KeyVal>>,
    keys: bool,
    values: bool,
) {
    for (key, entry) in mapping.iter().flatten() {
        if keys && !key.is_empty() {
            out.push(Ok(key.clone()));
        }
        if values && let Some(value) = &entry.value {
            match value {
                serde_json::Value::String(s) if !s.is_empty() => out.push(Ok(s.clone())),
                v if crate::validate::py_truthy(v) && !v.is_string() => {
                    out.push(Err(NonStrExpression));
                }
                _ => {}
            }
        }
    }
}

/// The `MAPPING_EXPR_FIELDS` of an `ElementDerivation`, in their declared order.
fn push_mappings(
    out: &mut Vec<Expression>,
    expression_mappings: &Option<IndexMap<String, KeyVal>>,
    expression_to_value_mappings: &Option<IndexMap<String, KeyVal>>,
    expression_to_expression_mappings: &Option<IndexMap<String, KeyVal>>,
) {
    push_mapping(out, expression_mappings, false, true);
    push_mapping(out, expression_to_value_mappings, true, false);
    push_mapping(out, expression_to_expression_mappings, true, true);
}

impl ExpressionBearing for SlotDerivation {
    fn expressions(&self) -> Vec<Expression> {
        let mut out = Vec::new();
        push_self_expr(&mut out, &self.expr);
        push_mappings(
            &mut out,
            &self.expression_mappings,
            &self.expression_to_value_mappings,
            &self.expression_to_expression_mappings,
        );
        out
    }
}

impl ExpressionBearing for EnumDerivation {
    fn expressions(&self) -> Vec<Expression> {
        let mut out = Vec::new();
        push_self_expr(&mut out, &self.expr);
        push_mappings(
            &mut out,
            &self.expression_mappings,
            &self.expression_to_value_mappings,
            &self.expression_to_expression_mappings,
        );
        out
    }
}

impl ExpressionBearing for PermissibleValueDerivation {
    fn expressions(&self) -> Vec<Expression> {
        let mut out = Vec::new();
        push_self_expr(&mut out, &self.expr);
        push_mappings(
            &mut out,
            &self.expression_mappings,
            &self.expression_to_value_mappings,
            &self.expression_to_expression_mappings,
        );
        out
    }
}

impl ExpressionBearing for ClassDerivation {
    fn expressions(&self) -> Vec<Expression> {
        // A ClassDerivation has no `expr` of its own (`getattr(..., None)`), only
        // the mapping tables inherited from ElementDerivation.
        let mut out = Vec::new();
        push_mappings(
            &mut out,
            &self.expression_mappings,
            &self.expression_to_value_mappings,
            &self.expression_to_expression_mappings,
        );
        out
    }
}

// ── reference extraction ────────────────────────────────────────────────────

/// Visit every node in `node`, invoking `visit` on each (pre-order).
fn walk_ast<F: FnMut(&Ast)>(node: &Ast, visit: &mut F) {
    visit(node);
    node.for_each_child(&mut |child| walk_ast(child, visit));
}

/// Return the tables referenced as `{Table.col}` in `expression`.
///
/// The expression is parsed and every attribute access `Table.col` whose root
/// is a bare name matching a known table is collected; bare column names
/// (`{col}`) and attribute access on non-tables are ignored. Mirrors Python
/// `expression_locations.extract_table_references` (which walks an exec-mode
/// parse and matches any `ast.Attribute` on a `ast.Name` root in `table_names`).
///
/// # Errors
/// Propagates a parse error for a malformed expression (surfaced here rather
/// than masked, mirroring upstream's `SyntaxError`).
pub fn extract_table_references(
    expression: &str,
    table_names: &BTreeSet<String>,
) -> ExprResult<BTreeSet<String>> {
    let mut refs = BTreeSet::new();
    for ast in expression_asts(expression)? {
        walk_ast(&ast, &mut |node| {
            if let Ast::Attribute { value, .. } = node
                && let Ast::Name(root) = value.as_ref()
                && table_names.contains(root)
            {
                refs.insert(root.clone());
            }
        });
    }
    Ok(refs)
}

/// Return the bare-name roots of braced `{Name.attr}` references in `expression`.
///
/// Only braced references (`{x.y}` — the LinkML reference syntax) are inspected,
/// so lambda params, comprehension targets, and raw attribute access are not
/// treated as references. Each braced `{x.y}` contributes its root `x`; a bare
/// `{col}` contributes nothing. Mirrors Python
/// `expression_locations.extract_braced_reference_roots` (which inspects
/// `ast.Set` displays).
///
/// # Errors
/// Propagates a parse error for a malformed expression.
pub fn extract_braced_reference_roots(expression: &str) -> ExprResult<BTreeSet<String>> {
    let mut roots = BTreeSet::new();
    for ast in expression_asts(expression)? {
        walk_ast(&ast, &mut |node| {
            // Every element of every set display, as upstream's `ast.Set` walk:
            // the one-element `{x.y}` reference form and genuine sets alike.
            let elts = match node {
                Ast::Brace(inner) => std::slice::from_ref(inner.as_ref()),
                Ast::Set(elts) => elts.as_slice(),
                _ => return,
            };
            for elt in elts {
                if let Ast::Attribute { value, .. } = elt
                    && let Ast::Name(root) = value.as_ref()
                {
                    roots.insert(root.clone());
                }
            }
        });
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> BTreeSet<String> {
        ["Reading", "Measurement", "pht003099"]
            .into_iter()
            .map(String::from)
            .collect()
    }

    fn kv(key: &str, value: &str) -> KeyVal {
        KeyVal {
            key: key.to_string(),
            value: Some(serde_json::Value::String(value.to_string())),
        }
    }

    fn map1(key: &str, value: KeyVal) -> IndexMap<String, KeyVal> {
        let mut m = IndexMap::new();
        m.insert(key.to_string(), value);
        m
    }

    fn texts<D: ExpressionBearing>(d: &D) -> Vec<String> {
        d.expressions().into_iter().map(Result::unwrap).collect()
    }

    // ── iter_expressions equivalent (ExpressionBearing::expressions) ─────────

    /// PARITY: `iter_expressions` yields every truthy `entry.value`; one that is
    /// no `str` is yielded too (and `ast.parse` then raises `TypeError`), a falsy
    /// one is skipped. Every derivation kind carries `expression_mappings`.
    #[test]
    fn truthy_non_str_mapping_values_are_yielded() {
        let value = |v: serde_json::Value| KeyVal {
            key: "k".into(),
            value: Some(v),
        };
        for (v, want) in [
            (serde_json::json!(5), vec![Err(NonStrExpression)]),
            (serde_json::json!(true), vec![Err(NonStrExpression)]),
            (serde_json::json!([1]), vec![Err(NonStrExpression)]),
            (serde_json::json!(0), vec![]),
            (serde_json::json!(false), vec![]),
            (serde_json::json!(""), vec![]),
            (serde_json::Value::Null, vec![]),
        ] {
            let sd = SlotDerivation {
                name: "x".into(),
                expression_mappings: Some(map1("k", value(v.clone()))),
                ..Default::default()
            };
            assert_eq!(sd.expressions(), want, "{v}");
        }
        let cd = ClassDerivation {
            name: "c".into(),
            expression_mappings: Some(map1("k", kv("k", "{A.col}"))),
            ..Default::default()
        };
        assert_eq!(texts(&cd), vec!["{A.col}".to_string()]);
    }

    #[test]
    fn self_expr_on_slot() {
        let sd = SlotDerivation {
            name: "x".into(),
            expr: Some("{A.col}".into()),
            ..Default::default()
        };
        assert_eq!(texts(&sd), vec!["{A.col}".to_string()]);
    }

    #[test]
    fn self_expr_on_enum_and_pv() {
        let ed = EnumDerivation {
            name: "e".into(),
            expr: Some("{B.col}".into()),
            ..Default::default()
        };
        assert_eq!(texts(&ed), vec!["{B.col}".to_string()]);
        let pv = PermissibleValueDerivation {
            name: "pv".into(),
            expr: Some("{C.col}".into()),
            ..Default::default()
        };
        assert_eq!(texts(&pv), vec!["{C.col}".to_string()]);
    }

    #[test]
    fn expression_mappings_values_are_exprs() {
        let sd = SlotDerivation {
            name: "x".into(),
            expression_mappings: Some(map1("k", kv("k", "{A.col}"))),
            ..Default::default()
        };
        assert_eq!(texts(&sd), vec!["{A.col}".to_string()]);
    }

    #[test]
    fn expression_to_value_mappings_keys_are_exprs() {
        let sd = SlotDerivation {
            name: "x".into(),
            expression_to_value_mappings: Some(map1("{A.col} == 1", kv("{A.col} == 1", "literal"))),
            ..Default::default()
        };
        assert_eq!(texts(&sd), vec!["{A.col} == 1".to_string()]);
    }

    #[test]
    fn expression_to_expression_mappings_both_sides() {
        let sd = SlotDerivation {
            name: "x".into(),
            expression_to_expression_mappings: Some(map1("{A.k}", kv("{A.k}", "{B.v}"))),
            ..Default::default()
        };
        assert_eq!(texts(&sd), vec!["{A.k}".to_string(), "{B.v}".to_string()]);
    }

    #[test]
    fn value_mappings_are_not_expressions() {
        // Literal value_mappings must not be treated as expressions.
        let sd = SlotDerivation {
            name: "x".into(),
            value_mappings: Some(map1("F", kv("F", "Female"))),
            ..Default::default()
        };
        assert!(sd.expressions().is_empty());
    }

    #[test]
    fn empty_derivation_yields_nothing() {
        let sd = SlotDerivation {
            name: "x".into(),
            ..Default::default()
        };
        assert!(sd.expressions().is_empty());
    }

    // ── extract_table_references ─────────────────────────────────────────────

    #[test]
    fn extract_dotted_table_reference() {
        assert_eq!(
            extract_table_references("{Reading.score}", &tables()).unwrap(),
            ["Reading"].into_iter().map(String::from).collect()
        );
    }

    #[test]
    fn extract_ignores_bare_column() {
        assert!(
            extract_table_references("{score}", &tables())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn extract_ignores_attribute_on_non_table() {
        assert!(
            extract_table_references("{notatable.x}", &tables())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn extract_multiple_tables_in_one_expression() {
        let expr = "{Reading.id} + \"_\" + {Measurement.id}";
        assert_eq!(
            extract_table_references(expr, &tables()).unwrap(),
            ["Reading", "Measurement"]
                .into_iter()
                .map(String::from)
                .collect()
        );
    }

    #[test]
    fn extract_from_realistic_case_expression() {
        let expr = "case(({phv00254011} == 1, {pht003099.phv00177946} * 365), (True, 0))";
        assert_eq!(
            extract_table_references(expr, &tables()).unwrap(),
            ["pht003099"].into_iter().map(String::from).collect()
        );
    }

    #[test]
    fn extract_malformed_expression_raises() {
        assert!(extract_table_references("{Reading.", &tables()).is_err());
    }

    // ── extract_braced_reference_roots ───────────────────────────────────────

    #[test]
    fn braced_roots_pick_up_attribute_roots_only() {
        assert_eq!(
            extract_braced_reference_roots("{Reading.score}").unwrap(),
            ["Reading"].into_iter().map(String::from).collect()
        );
        // A bare braced reference has no attribute root.
        assert!(
            extract_braced_reference_roots("{score}")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn braced_roots_see_into_the_new_syntax() {
        // Every element of every set display counts, as upstream's `ast.Set` walk.
        let roots = |e: &str| extract_braced_reference_roots(e).unwrap();
        let set = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|n| (*n).to_string()).collect()
        };
        assert_eq!(
            roots("{'k': {A.x}} if {B.y} else dict(c={C.z})"),
            set(&["A", "B", "C"])
        );
        assert_eq!(roots("{D.x, E.y}"), set(&["D", "E"]));
        assert_eq!(roots("[{F.x} for v in xs if {G.y}]"), set(&["F", "G"]));
        // A dict display is not a reference.
        assert!(roots("{'a': H.x}").is_empty());
    }
}
