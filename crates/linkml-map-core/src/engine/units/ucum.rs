//! `PintUcumRegistry.from_ucum` (ucumvert 0.3.2): the UCUM grammar as lark
//! 1.3 parses it, and `UcumToPintTransformer`'s pint quantity for the tree.
//!
//! # Parsing
//! ucumvert gives its grammar to lark's Earley parser with the dynamic lexer.
//! At each position the parser expects some terminals; each terminal matches
//! there at most once, its longest spelling (lark orders the alternatives of a
//! terminal longest first, and Python's `re` takes the first that matches).
//! [`recognise`] is an Earley recogniser over those matches, so it accepts
//! exactly what lark accepts. When lark fails, the position it reports is the
//! furthest any token reached (`UnexpectedCharacters` there, or
//! `UnexpectedEOF` when every character was consumed), and `parse_ucum` turns
//! it into the `InvalidUcumError` message, which [`invalid_ucum`] reproduces.
//!
//! An ambiguous code (`(m)` is a parenthesised `main_term`, `term` or
//! `component`) resolves to the alternative written first in the grammar, as
//! lark's forest resolution orders derivations by `rule.order`.
//!
//! # Transforming
//! `simple_unit` gives the quantity `ureg(...)` builds for an atom, which the
//! generated [`tables::SIMPLE_UNITS`] holds for every atom and prefixed atom;
//! a factor is `Quantity(int)`. An annotation is the Python `int` 1 where a
//! term multiplies or divides by it, and a bare annotation is the token itself
//! (`str()` of which is the code, as `normalize_unit` then reports it). The
//! other callbacks multiply, divide and raise quantities as pint does, a
//! number with a quantity as `Quantity._mul_div` or `Quantity.__rtruediv__`
//! does, and an exception in a callback reaches upstream as lark's
//! `VisitError`.

use super::num::{Num, PyErr, PyResult};
use super::registry::{
    Container, RegKind, Registry, SimpleUnit, format_units, offset_error_message,
};
use super::tables;
use crate::pyfmt::py_repr_str;

/// A terminal of the grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum T {
    Divide,
    Operator,
    Annotation,
    Exponent,
    Factor,
    PrefixShort,
    PrefixLong,
    UnitMetric,
    UnitNonMetric,
    LPar,
    RPar,
}

const TERMINALS: usize = 11;

impl T {
    fn index(self) -> usize {
        self as usize
    }
}

/// A rule's left-hand side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum N {
    MainTerm,
    Term,
    Component,
    Annotatable,
    SimpleUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum S {
    T(T),
    N(N),
}

struct Rule {
    lhs: N,
    rhs: &'static [S],
}

/// The grammar, each rule's alternatives in the order the grammar file gives
/// them (lark's `rule.order`).
static RULES: [Rule; 17] = [
    Rule {
        lhs: N::MainTerm,
        rhs: &[S::T(T::Divide), S::N(N::Term)],
    },
    Rule {
        lhs: N::MainTerm,
        rhs: &[S::N(N::Term)],
    },
    Rule {
        lhs: N::Term,
        rhs: &[S::N(N::Term), S::T(T::Operator), S::N(N::Component)],
    },
    Rule {
        lhs: N::Term,
        rhs: &[S::N(N::Component)],
    },
    Rule {
        lhs: N::Component,
        rhs: &[S::N(N::Annotatable), S::T(T::Annotation)],
    },
    Rule {
        lhs: N::Component,
        rhs: &[S::N(N::Annotatable)],
    },
    Rule {
        lhs: N::Annotatable,
        rhs: &[S::N(N::SimpleUnit), S::T(T::Exponent)],
    },
    Rule {
        lhs: N::Annotatable,
        rhs: &[S::T(T::Annotation)],
    },
    Rule {
        lhs: N::Annotatable,
        rhs: &[S::N(N::SimpleUnit)],
    },
    Rule {
        lhs: N::Annotatable,
        rhs: &[S::T(T::LPar), S::N(N::MainTerm), S::T(T::RPar)],
    },
    Rule {
        lhs: N::Annotatable,
        rhs: &[S::T(T::LPar), S::N(N::Term), S::T(T::RPar)],
    },
    Rule {
        lhs: N::Annotatable,
        rhs: &[S::T(T::LPar), S::N(N::Component), S::T(T::RPar)],
    },
    Rule {
        lhs: N::SimpleUnit,
        rhs: &[S::T(T::UnitMetric)],
    },
    Rule {
        lhs: N::SimpleUnit,
        rhs: &[S::T(T::PrefixShort), S::T(T::UnitMetric)],
    },
    Rule {
        lhs: N::SimpleUnit,
        rhs: &[S::T(T::PrefixLong), S::T(T::UnitMetric)],
    },
    Rule {
        lhs: N::SimpleUnit,
        rhs: &[S::T(T::UnitNonMetric)],
    },
    Rule {
        lhs: N::SimpleUnit,
        rhs: &[S::T(T::Factor)],
    },
];

/// The longest of `alternatives` that `text[i..]` starts with.
fn longest_literal(text: &[char], i: usize, alternatives: &[&str]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for alt in alternatives {
        let len = alt.chars().count();
        if best.is_some_and(|b| b >= len) || i + len > text.len() {
            continue;
        }
        if alt.chars().zip(&text[i..]).all(|(a, &b)| a == b) {
            best = Some(len);
        }
    }
    best.map(|len| i + len)
}

fn digits_from(text: &[char], i: usize) -> Option<usize> {
    if !matches!(text.get(i), Some('1'..='9')) {
        return None;
    }
    let mut j = i + 1;
    while matches!(text.get(j), Some('0'..='9')) {
        j += 1;
    }
    Some(j)
}

/// Where terminal `t` matched at `i` ends.
fn match_terminal(t: T, text: &[char], i: usize) -> Option<usize> {
    let c = *text.get(i)?;
    match t {
        T::Divide => (c == '/').then_some(i + 1),
        T::Operator => matches!(c, '.' | '/').then_some(i + 1),
        T::LPar => (c == '(').then_some(i + 1),
        T::RPar => (c == ')').then_some(i + 1),
        T::Annotation => {
            if c != '{' {
                return None;
            }
            let mut j = i + 1;
            while matches!(text.get(j), Some('!'..='z' | '|' | '~')) {
                j += 1;
            }
            (text.get(j) == Some(&'}')).then_some(j + 1)
        }
        T::Exponent => {
            let start = if matches!(c, '+' | '-') { i + 1 } else { i };
            digits_from(text, start)
        }
        T::Factor => digits_from(text, i),
        T::PrefixShort => longest_literal(text, i, &tables::PREFIX_SHORT),
        T::PrefixLong => longest_literal(text, i, &tables::PREFIX_LONG),
        T::UnitMetric => longest_literal(text, i, &tables::UNIT_METRIC),
        T::UnitNonMetric => longest_literal(text, i, &tables::UNIT_NON_METRIC),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Item {
    rule: u8,
    dot: u8,
    origin: u32,
}

/// What the recogniser found: the terminals' matches, the complete
/// constituents, and how far tokens reached.
struct Chart {
    text: Vec<char>,
    /// `(terminal, position)` → end, for every terminal tried.
    tokens: Vec<[Option<Option<usize>>; TERMINALS]>,
    complete: std::collections::HashSet<(N, usize, usize)>,
    furthest: usize,
}

impl Chart {
    fn token(&self, t: T, i: usize) -> Option<usize> {
        self.tokens.get(i).and_then(|row| row[t.index()]).flatten()
    }
}

fn add(column: &mut Vec<Item>, item: Item) {
    if !column.contains(&item) {
        column.push(item);
    }
}

/// lark's Earley parse of `text`, as far as acceptance and the error position
/// go.
fn recognise(text: &str) -> Chart {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut columns: Vec<Vec<Item>> = vec![Vec::new(); n + 1];
    let mut chart = Chart {
        tokens: vec![[None; TERMINALS]; n + 1],
        complete: std::collections::HashSet::new(),
        furthest: 0,
        text: chars,
    };
    for (r, rule) in RULES.iter().enumerate() {
        if rule.lhs == N::MainTerm {
            add(
                &mut columns[0],
                Item {
                    rule: r as u8,
                    dot: 0,
                    origin: 0,
                },
            );
        }
    }
    for i in 0..=n {
        if i > chart.furthest {
            break;
        }
        let mut k = 0;
        while k < columns[i].len() {
            let item = columns[i][k];
            k += 1;
            let rule = &RULES[usize::from(item.rule)];
            match rule.rhs.get(usize::from(item.dot)) {
                None => {
                    let origin = item.origin as usize;
                    chart.complete.insert((rule.lhs, origin, i));
                    let waiting: Vec<Item> = columns[origin]
                        .iter()
                        .filter(|w| {
                            RULES[usize::from(w.rule)].rhs.get(usize::from(w.dot))
                                == Some(&S::N(rule.lhs))
                        })
                        .copied()
                        .collect();
                    for w in waiting {
                        add(
                            &mut columns[i],
                            Item {
                                dot: w.dot + 1,
                                ..w
                            },
                        );
                    }
                }
                Some(S::N(nt)) => {
                    for (r, candidate) in RULES.iter().enumerate() {
                        if candidate.lhs == *nt {
                            add(
                                &mut columns[i],
                                Item {
                                    rule: r as u8,
                                    dot: 0,
                                    origin: i as u32,
                                },
                            );
                        }
                    }
                }
                Some(S::T(t)) => {
                    let slot = &mut chart.tokens[i][t.index()];
                    let end = *slot.get_or_insert_with(|| match_terminal(*t, &chart.text, i));
                    if let Some(end) = end {
                        chart.furthest = chart.furthest.max(end);
                        add(
                            &mut columns[end],
                            Item {
                                dot: item.dot + 1,
                                ..item
                            },
                        );
                    }
                }
            }
        }
    }
    chart
}

/// A node of the parse tree as the transformer sees it: `?` rules with one
/// child are replaced by it, and `(`, `)` are dropped.
#[derive(Debug)]
enum Node {
    Token(T, String),
    Tree(N, Vec<Node>),
}

/// The derivation of `nt` over `start..end` lark keeps: the first rule (in
/// grammar order) that derives it.
fn derive(chart: &Chart, nt: N, start: usize, end: usize) -> Option<Node> {
    for rule in RULES.iter().filter(|r| r.lhs == nt) {
        let mut parts = Vec::new();
        if split(chart, rule.rhs, start, end, &mut parts) {
            let mut kids = Vec::new();
            for (sym, a, b) in parts {
                match sym {
                    S::T(T::LPar | T::RPar) => {}
                    S::T(t) => kids.push(Node::Token(t, chart.text[a..b].iter().collect())),
                    S::N(sub) => kids.push(derive(chart, sub, a, b)?),
                }
            }
            let inline = matches!(nt, N::Term | N::Component | N::Annotatable);
            if inline && kids.len() == 1 {
                return kids.pop();
            }
            return Some(Node::Tree(nt, kids));
        }
    }
    None
}

/// Positions splitting `start..end` among `rhs`.
fn split(
    chart: &Chart,
    rhs: &[S],
    start: usize,
    end: usize,
    out: &mut Vec<(S, usize, usize)>,
) -> bool {
    let Some((first, rest)) = rhs.split_first() else {
        return start == end;
    };
    let ends: Vec<usize> = match first {
        S::T(t) => chart.token(*t, start).into_iter().collect(),
        S::N(nt) => (start + 1..=end)
            .filter(|&b| chart.complete.contains(&(*nt, start, b)))
            .collect(),
    };
    for b in ends {
        if b > end {
            continue;
        }
        out.push((*first, start, b));
        if split(chart, rest, b, end, out) {
            return true;
        }
        out.pop();
    }
    false
}

/// Python's `text[a:b]` on characters, with negative indices.
fn py_slice(text: &[char], a: isize, b: isize) -> String {
    let len = text.len() as isize;
    let fix = |x: isize| {
        let x = if x < 0 { x + len } else { x };
        x.clamp(0, len) as usize
    };
    let (a, b) = (fix(a), fix(b));
    if a >= b {
        String::new()
    } else {
        text[a..b].iter().collect()
    }
}

/// `str.expandtabs()` width.
fn expanded_width(s: &str) -> usize {
    let mut col = 0;
    for c in s.chars() {
        match c {
            '\t' => col += 8 - col % 8,
            '\n' | '\r' => col = 0,
            _ => col += 1,
        }
    }
    col
}

/// The `InvalidUcumError` message for a failure at `pos` (`None`: lark's
/// `UnexpectedEOF`, whose position is -1).
fn invalid_ucum(code: &str, pos: Option<usize>) -> String {
    let text: Vec<char> = code.chars().collect();
    let p = pos.map_or(-1, |p| p as isize);
    let detail = match pos {
        Some(p) if p < text.len() => {
            let column = p - text[..p]
                .iter()
                .rposition(|&c| c == '\n')
                .map_or(0, |nl| nl + 1)
                + 1;
            format!(
                "unexpected character {} at column {column}",
                py_repr_str(&text[p].to_string())
            )
        }
        _ => "unexpected end of input".to_string(),
    };
    let before_all = py_slice(&text, (p - 40).max(0), p);
    let before = before_all.rsplit('\n').next().unwrap_or("").to_string();
    let after_all = py_slice(&text, p, p + 40);
    let after = after_all.split('\n').next().unwrap_or("");
    let context = format!(
        "{before}{after}\n{}^\n",
        " ".repeat(expanded_width(&before))
    );
    format!(
        "{} is not a valid UCUM unit: {detail}.\n{}",
        py_repr_str(code),
        context.trim_end_matches('\n')
    )
}

/// Parse `code` into the transformer's tree, or the `InvalidUcumError`
/// message.
fn parse(code: &str) -> Result<Node, String> {
    let chart = recognise(code);
    let n = chart.text.len();
    if chart.furthest < n {
        return Err(invalid_ucum(code, Some(chart.furthest)));
    }
    if !chart.complete.contains(&(N::MainTerm, 0, n)) {
        return Err(invalid_ucum(code, None));
    }
    derive(&chart, N::MainTerm, 0, n).ok_or_else(|| invalid_ucum(code, None))
}

/// A pint `Quantity` of the UCUM registry.
#[derive(Debug, Clone)]
pub(super) struct Quantity {
    pub magnitude: Num,
    pub units: Container,
}

impl Quantity {
    /// `str(quantity)`.
    pub fn to_str(&self) -> PyResult<String> {
        let m = self.magnitude.to_str()?;
        let u = format_units(&self.units.0, true)?;
        Ok(match u.strip_prefix("1 / ") {
            Some(rest) => format!("{m} / {rest}"),
            None => format!("{m} {u}"),
        })
    }
}

/// A transformed node.
enum Val {
    /// An `ANNOTATION` token, with its text.
    Ann(String),
    /// Any other token.
    Tok(String),
    /// A Python `int` or `float`: an annotation in a term, or a term of two of
    /// them.
    Num(Num),
    Q(Quantity),
}

/// `getattr(value, "type", None)` is "ANNOTATION": a quantity answers by
/// formatting its magnitude into an `AttributeError`, which fails for an `int`
/// of more than 4300 digits.
fn is_annotation(v: &Val) -> PyResult<bool> {
    match v {
        Val::Ann(_) => Ok(true),
        Val::Q(q) => {
            if let Num::Int(_) | Num::Huge(_) = q.magnitude {
                q.magnitude.to_str()?;
            }
            Ok(false)
        }
        Val::Tok(_) | Val::Num(_) => Ok(false),
    }
}

/// `1 if args[i].type == "ANNOTATION" else args[i]`, as `term` replaces an
/// annotation operand by the `int` 1.
fn annotation_as_one(v: Val) -> PyResult<Val> {
    if is_annotation(&v)? {
        Ok(Val::Num(Num::int(1)))
    } else {
        Ok(v)
    }
}

/// `Quantity._mul_div(number, ...)`: a unit with an offset is refused, and a
/// quotient of an `int` magnitude is computed as floats.
fn mul_div_number(reg: &Registry, q: &Quantity, n: &Num, divide: bool) -> PyResult<Quantity> {
    if reg.non_multiplicative(&q.units)? {
        return Err(offset(&[&q.units])?);
    }
    let magnitude = if divide {
        match &q.magnitude {
            Num::Int(_) | Num::Huge(_) => Num::Float(q.magnitude.to_f64()?).truediv(n)?,
            _ => q.magnitude.truediv(n)?,
        }
    } else {
        q.magnitude.mul(n)?
    };
    Ok(Quantity {
        magnitude,
        units: q.units.clone(),
    })
}

/// `number / Quantity` (`Quantity.__rtruediv__`): exact for an `int` number and
/// magnitude, and the reciprocal units.
fn number_over(reg: &Registry, n: &Num, q: &Quantity) -> PyResult<Quantity> {
    if reg.non_multiplicative(&q.units)? {
        return Err(offset(&[&q.units])?);
    }
    Ok(Quantity {
        magnitude: n.truediv(&q.magnitude)?,
        units: Container::default().combine(&q.units, true)?,
    })
}

/// `a * b` or `a / b` for the operands of a term, as Python evaluates them.
fn arith(reg: &Registry, a: Val, b: Val, divide: bool) -> PyResult<Val> {
    match (a, b) {
        (Val::Num(a), Val::Num(b)) => {
            Ok(Val::Num(if divide { a.truediv(&b)? } else { a.mul(&b)? }))
        }
        (Val::Q(a), Val::Num(b)) => mul_div_number(reg, &a, &b, divide).map(Val::Q),
        (Val::Num(a), Val::Q(b)) => {
            if divide {
                number_over(reg, &a, &b).map(Val::Q)
            } else {
                mul_div_number(reg, &b, &a, false).map(Val::Q)
            }
        }
        (Val::Q(a), Val::Q(b)) => mul_div(reg, &a, &b, divide).map(Val::Q),
        _ => Err(PyErr::new(
            "TypeError",
            "unsupported operand type for a UCUM term",
        )),
    }
}

/// `a * b` or `a / b` (`Quantity._mul_div`).
fn mul_div(reg: &Registry, a: &Quantity, b: &Quantity, divide: bool) -> PyResult<Quantity> {
    if reg.non_multiplicative(&a.units)? {
        return Err(offset(&[&a.units, &b.units])?);
    }
    if reg.non_multiplicative(&b.units)? {
        return Err(offset(&[&a.units, &b.units])?);
    }
    let magnitude = if divide {
        match (&a.magnitude, &b.magnitude) {
            (Num::Int(_) | Num::Huge(_), Num::Int(_) | Num::Huge(_)) => {
                Num::Float(a.magnitude.to_f64()?).truediv(&Num::Float(b.magnitude.to_f64()?))?
            }
            _ => a.magnitude.truediv(&b.magnitude)?,
        }
    } else {
        a.magnitude.mul(&b.magnitude)?
    };
    let units = a.units.combine(&b.units, divide)?;
    Ok(Quantity { magnitude, units })
}

/// `OffsetUnitCalculusError(units1, units2)`: an empty second container is
/// left out.
fn offset(units: &[&Container]) -> PyResult<PyErr> {
    let mut parts = vec![units[0].to_str()?];
    for u in &units[1..] {
        if !u.is_empty() {
            parts.push(u.to_str()?);
        }
    }
    Ok(PyErr::new(
        "OffsetUnitCalculusError",
        offset_error_message(&parts),
    ))
}

/// `int(text)` for an `EXPONENT` token.
fn parse_exponent(text: &str) -> PyResult<Num> {
    let digits = text.trim_start_matches(['+', '-']).len();
    if digits > 4300 {
        return Err(PyErr::new(
            "ValueError",
            format!(
                "Exceeds the limit (4300 digits) for integer string conversion: value has \
                 {digits} digits; use sys.set_int_max_str_digits() to increase the limit"
            ),
        ));
    }
    let n: num_bigint::BigInt = text.trim_start_matches('+').parse().map_err(|_| {
        PyErr::new(
            "ValueError",
            format!("invalid literal for int() with base 10: '{text}'"),
        )
    })?;
    Ok(Num::Int(n))
}

/// `ureg("123")` for a `FACTOR`: an `int`, or a `float` past 4300 digits.
fn factor(text: &str) -> Num {
    if text.len() > 4300 {
        Num::Float(text.parse::<f64>().unwrap_or(f64::INFINITY))
    } else {
        Num::Int(text.parse().unwrap_or_default())
    }
}

fn visit_error(rule: &str, e: PyErr) -> PyErr {
    PyErr::new(
        "VisitError",
        format!("Error trying to process rule \"{rule}\":\n\n{}", e.msg),
    )
}

/// `Quantity ** n` (`n` is never 0: an exponent has no leading zero).
fn power(reg: &Registry, q: Quantity, n: &Num) -> PyResult<Quantity> {
    if n.is_one() {
        return Ok(q);
    }
    if reg.non_multiplicative(&q.units)? {
        return Err(offset(&[&q.units])?);
    }
    let units = q.units.pow(n)?;
    let magnitude = q.magnitude.pow(n)?;
    Ok(Quantity { magnitude, units })
}

/// The prefixed atoms `MAPPINGS_UCUM_PREFIXED_TO_PINT` maps without reading
/// the atom (`dB[V]` is `decibel_volt`).
fn maps_as_prefixed(prefix: &str, atom: &str) -> bool {
    prefix == "d"
        && matches!(
            atom,
            "B" | "B[SPL]" | "B[V]" | "B[mV]" | "B[uV]" | "B[10.nV]" | "B[W]" | "B[kW]"
        )
}

fn simple_unit(reg: &mut Registry, kids: &[Node]) -> PyResult<Quantity> {
    let text = |k: &Node| match k {
        Node::Token(_, s) => s.clone(),
        Node::Tree(..) => String::new(),
    };
    let (prefix, atom) = match kids {
        [Node::Token(T::Factor, s)] => {
            return Ok(Quantity {
                magnitude: factor(s),
                units: Container::default(),
            });
        }
        [a] => (String::new(), text(a)),
        [p, a] => (text(p), text(a)),
        _ => (String::new(), String::new()),
    };
    if !prefix.is_empty() && !maps_as_prefixed(&prefix, &atom) {
        // PARITY: `simple_unit` first reads `self.ureg(args[1])`, which defines
        // the atom's own prefixed unit (`picohour` for `ph`) in the application
        // registry before the prefixed name is made; an undefined atom is
        // suppressed there.
        match reg.get_name(&atom) {
            Ok(_) => {}
            Err(e) if e.class == "UndefinedUnitError" => {}
            Err(e) => return Err(e),
        }
    }
    match Registry::simple_unit(&prefix, &atom) {
        Some(SimpleUnit::Quantity(m, units)) => {
            let mut c = Container::default();
            for (name, e) in *units {
                // Defines a prefixed unit as `ureg(...)` did.
                reg.get_name(name)?;
                c.0.push(((*name).to_string(), e.num()));
            }
            Ok(Quantity {
                magnitude: m.num(),
                units: c,
            })
        }
        Some(SimpleUnit::Raises(class, msg)) => Err(PyErr::new(class, *msg)),
        None => Err(PyErr::new(
            "KeyError",
            py_repr_str(&format!("{prefix}{atom}")),
        )),
    }
}

/// `UcumToPintTransformer().transform(tree)`: children first, left to right.
fn transform(reg: &mut Registry, node: Node) -> PyResult<Val> {
    let (nt, kids) = match node {
        Node::Token(T::Annotation, text) => return Ok(Val::Ann(text)),
        Node::Token(_, s) => return Ok(Val::Tok(s)),
        Node::Tree(nt, kids) => (nt, kids),
    };
    if nt == N::SimpleUnit {
        return simple_unit(reg, &kids)
            .map(Val::Q)
            .map_err(|e| visit_error("simple_unit", e));
    }
    let mut args = Vec::with_capacity(kids.len());
    for k in kids {
        args.push(transform(reg, k)?);
    }
    let (rule, result) = match nt {
        N::MainTerm => ("main_term", main_term(reg, args)),
        N::Term => ("term", term(reg, args)),
        N::Component => ("component", Ok(args.swap_remove(0))),
        N::Annotatable => ("annotatable", annotatable(reg, args)),
        N::SimpleUnit => unreachable!("handled above"),
    };
    result.map_err(|e| visit_error(rule, e))
}

/// `UcumToPintTransformer.main_term`: `/x` is `1 / x`, and a bare `/{...}` is
/// the dimensionless `ureg("")`.
fn main_term(reg: &Registry, mut args: Vec<Val>) -> PyResult<Val> {
    if args.len() == 2 {
        let b = args.pop().unwrap_or(Val::Ann(String::new()));
        if matches!(b, Val::Ann(_) | Val::Tok(_)) {
            return Ok(Val::Q(Quantity {
                magnitude: Num::int(1),
                units: Container::default(),
            }));
        }
        is_annotation(&b)?;
        return match b {
            Val::Num(n) => Num::int(1).truediv(&n).map(Val::Num),
            Val::Q(q) => number_over(reg, &Num::int(1), &q).map(Val::Q),
            _ => unreachable!("an annotation or token is handled above"),
        };
    }
    Ok(args.pop().unwrap_or(Val::Ann(String::new())))
}

/// `UcumToPintTransformer.term`: `a.b` and `a/b`, an annotation operand being
/// the `int` 1.
fn term(reg: &Registry, args: Vec<Val>) -> PyResult<Val> {
    let mut it = args.into_iter();
    let (a, op, b) = match (it.next(), it.next(), it.next()) {
        (Some(a), Some(op), Some(b)) => (a, op, b),
        (Some(a), ..) => return Ok(a),
        _ => return Ok(Val::Ann(String::new())),
    };
    let a = annotation_as_one(a)?;
    let b = annotation_as_one(b)?;
    let divide = !matches!(&op, Val::Tok(s) if s == ".");
    arith(reg, a, b, divide)
}

/// `UcumToPintTransformer.annotatable`: `base ** int(exponent)`.
fn annotatable(reg: &Registry, mut args: Vec<Val>) -> PyResult<Val> {
    if args.len() != 2 {
        return Ok(args.into_iter().next().unwrap_or(Val::Ann(String::new())));
    }
    let exponent = match args.pop() {
        Some(Val::Tok(s)) => parse_exponent(&s)?,
        _ => return Ok(Val::Ann(String::new())),
    };
    let base = match args.pop() {
        Some(Val::Q(q)) => q,
        _ => return Ok(Val::Ann(String::new())),
    };
    power(reg, base, &exponent).map(Val::Q)
}

/// Why `from_ucum` failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UcumError {
    /// `InvalidUcumError`, with its message.
    Invalid(String),
    /// The exception a callback raised, as lark's `VisitError`.
    Raised(PyErr),
}

/// `str(reg.from_ucum(code))`: the quantity's text, or the text of the token or
/// number the transformer returned for a code without a unit. The transformer
/// builds its quantities in pint's application registry, not in `reg`.
pub(super) fn from_ucum(code: &str) -> Result<String, UcumError> {
    let tree = parse(code).map_err(UcumError::Invalid)?;
    let mut app = Registry::lock(RegKind::UcumApp);
    let value = transform(&mut app, tree).map_err(UcumError::Raised)?;
    match value {
        Val::Ann(text) | Val::Tok(text) => Ok(text),
        Val::Num(n) => n.to_str().map_err(UcumError::Raised),
        Val::Q(q) => q.to_str().map_err(UcumError::Raised),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_codes_report_like_lark() {
        assert_eq!(
            invalid_ucum("m0", Some(1)),
            "'m0' is not a valid UCUM unit: unexpected character '0' at column 2.\nm0\n ^"
        );
        assert_eq!(
            invalid_ucum("", None),
            "'' is not a valid UCUM unit: unexpected end of input.\n\n^"
        );
        assert_eq!(parse("m0").unwrap_err(), invalid_ucum("m0", Some(1)));
        assert!(parse("mmol/L").is_ok());
        assert!(parse("m.s-1").is_ok());
        assert!(parse("(m)").is_ok());
    }

    /// `str(PintUcumRegistry().from_ucum(code))` under ucumvert 0.3.2.
    #[test]
    fn from_ucum_text_matches_ucumvert_0_3_2() {
        let text = |code: &str| from_ucum(code).unwrap_or_else(|_| panic!("{code}"));
        // A bare annotation is the token, not a unit.
        assert_eq!(text("{Cre}"), "{Cre}");
        // An annotation as a term operand is the int 1, so a term of two of
        // them is a number: a float when divided, an int when multiplied.
        assert_eq!(text("{a}/{b}"), "1.0");
        assert_eq!(text("{a}.{b}"), "1");
        assert_eq!(text("/{a}/{b}"), "1.0");
        assert_eq!(text("m.{a}/{b}"), "1.0 meter");
        assert_eq!(text("/{a}.m"), "1.0 / meter");
        assert_eq!(text("m/{a}"), "1.0 meter");
        assert_eq!(text("m{a}"), "1 meter");
        assert_eq!(text("/{a}"), "1 dimensionless");
        // Offset units are refused on the number path too.
        assert!(matches!(from_ucum("/[degF]"), Err(UcumError::Raised(_))));
        assert!(matches!(from_ucum("{a}.Cel"), Err(UcumError::Raised(_))));
        assert!(matches!(from_ucum("1/Cel"), Err(UcumError::Raised(_))));
        // Atoms of 0.3.2: `ph` is the mapped phot, `aph` reads `ph` as
        // picohour (defined in the application registry) and prefixes it.
        assert_eq!(text("ph"), "1 phot");
        assert_eq!(text("aph"), "1 attopicohour");
        // The arbitrary-unit and calorie atoms that 0.4.0 changed.
        assert_eq!(text("/[ly]/cal"), "1.0 calorie / light_year");
        assert_eq!(text("GiB[uV]"), "1 gibibyte * microvolt");
        // `Cal` is not an atom of 0.3.2.
        assert!(matches!(from_ucum("Cal"), Err(UcumError::Invalid(_))));
    }
}
