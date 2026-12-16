//! Regression tests for historical CI fuzz crashes and timeouts.

use std::time::Instant;

use linkml_map_core::datamodel::{TransformationSpecification, normalise_spec_json};
use linkml_map_core::engine::CompiledExprs;
use linkml_map_core::expr::lexer::lex;
use linkml_map_core::expr::parser::parse;
use linkml_map_core::expr::stmt::parse_program;
use linkml_map_core::expr::{
    Bindings, EvalMode, eval_enum_parsed, eval_expr_with_mapping, eval_expr_with_mapping_strict,
    eval_parsed_gated, expression_asts, parse_expr,
};
use linkml_map_core::value::Value;

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Float(x), Value::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Value::Map(x), Value::Map(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

fn exercise_expr(src: &str) {
    let vars = Bindings::new();
    let _ = lex(src);
    let _ = parse(src);
    let _ = parse_program(src);
    let _ = expression_asts(src);
    if let Ok(parsed) = parse_expr(src) {
        let enum_src = Value::Map(vars.clone());
        for strict in [false, true] {
            for unrestricted in [false, true] {
                let mode = EvalMode {
                    strict,
                    unrestricted,
                };
                let a = eval_parsed_gated(&parsed, &vars, mode);
                let b = eval_parsed_gated(&parsed, &vars, mode);
                match (&a, &b) {
                    (Ok(x), Ok(y)) => assert!(same(x, y)),
                    (Err(x), Err(y)) => assert_eq!(format!("{x:?}"), format!("{y:?}")),
                    _ => panic!("non-deterministic eval for {src:?}"),
                }
                let _ = eval_enum_parsed(&parsed, &vars, &enum_src, mode);
            }
        }
    }
    let lax = eval_expr_with_mapping(src, &vars);
    let strict = eval_expr_with_mapping_strict(src, &vars);
    if let (Ok(a), Ok(b)) = (&lax, &strict) {
        assert!(same(a, b));
    }
}

#[test]
fn historical_expr_fuzz_crashes_do_not_panic() {
    // Reproducers from weekly CI fuzz runs (Nov–Dec 2026): unmatched closing
    // brackets inside f-string replacement fields previously underflowed
    // `Lexer::level`.
    for src in [
        "f'{ta(=mVo})\n",
        "{,:=+an}\t\t\tf\"src.age is None els{kjkeU' }UUUUUU')b'\n",
        "'[0,2]{p'Mr(Fr'None{p.f(4}),2]]\n",
        "st33|=333333333333333)))))))))))\t\t\t\t\t\t\tf'rle-=n({na)))))))))))$})\n",
        "f'zoo{krank} 4{{am{Oountooooooooooooooooooooo\nooooo.ioooup)@\noo||oooooo\r",
        "{f\"\"\"\"\"{f\"\"\"{fa]\ng} o''''",
    ] {
        exercise_expr(src);
    }
}

#[test]
fn historical_expr_fuzz_bigint_pow_completes_quickly() {
    // Reproducer from run 43706538555 (timeout-df0992bf...): `(-8) ** 1333352`
    // produces a ~4M-bit BigInt. Comparing via structural `same()` rather than
    // `format!("{:?}")` avoids 12x base-10 decimal conversions (>30s timeout).
    let start = Instant::now();
    exercise_expr("(-8) ** 1333352");
    assert!(
        start.elapsed().as_secs() < 10,
        "(-8) ** 1333352 took {:?}",
        start.elapsed()
    );
}

#[test]
fn historical_spec_fuzz_crashes_do_not_panic() {
    let spec_yaml = r#"id: qv-to-scalhr
class_derivations:
  person:
    populated_from: PerPer.oh
    slot_derivations:
      height_in_cm:
        expr: 'i(f"case( ({heig]t.}unit" == ''cm'', {heht}.lambdav)'
"#;
    if let Ok(mut json) = serde_yaml_ng::from_str::<serde_json::Value>(spec_yaml) {
        normalise_spec_json(&mut json);
        if let Ok(spec) = serde_json::from_value::<TransformationSpecification>(json) {
            let _ = CompiledExprs::build(&spec);
        }
    }
}
