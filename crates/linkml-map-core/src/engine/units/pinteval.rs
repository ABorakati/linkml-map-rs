//! pint's unit-expression parser: `util.string_preprocessor`,
//! `pint_eval.plain_tokenizer` and `build_eval_tree`, evaluated with
//! `ParserHelper` operands as `ParserHelper.from_string` does (pint 0.25.3).

use super::num::{Num, PyErr, PyResult};
use super::tokenize::{Kind, TokError, Token, tokenize};
use crate::expr::pystr::in_ranges;
use crate::expr::pytables::{ALPHA, DECIMAL_DIGITS, DIGIT, NUMERIC, PY_SPACE};

/// `str.isspace()` / `\s` in a `str` pattern.
pub(super) fn is_space(c: char) -> bool {
    in_ranges(PY_SPACE, c as u32)
}

/// `\w` in a `str` pattern: `str.isalnum()` or `_`.
fn is_word(c: char) -> bool {
    let cp = c as u32;
    c == '_'
        || in_ranges(ALPHA, cp)
        || in_ranges(DECIMAL_DIGITS, cp)
        || in_ranges(DIGIT, cp)
        || in_ranges(NUMERIC, cp)
}

/// Python's `str.strip()`.
pub(super) fn py_strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// The registry's preprocessors, in order: `×` to `*`, `‰` to ` permille `,
/// `%` to ` percent `.
pub(super) fn apply_preprocessors(s: &str) -> String {
    s.replace('×', "*")
        .replace('‰', " permille ")
        .replace('%', " percent ")
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}

fn is_ident_char(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}

/// End of the identifier `[_a-zA-Z][_a-zA-Z0-9]*` starting at `i`.
fn ident_end(chars: &[char], i: usize) -> Option<usize> {
    if i < chars.len() && is_ident_start(chars[i]) {
        let mut j = i + 1;
        while j < chars.len() && is_ident_char(chars[j]) {
            j += 1;
        }
        Some(j)
    } else {
        None
    }
}

fn starts_with_at(chars: &[char], i: usize, lit: &str) -> bool {
    let mut rest = chars.get(i..).unwrap_or(&[]).iter();
    lit.chars().all(|c| rest.next() == Some(&c))
}

/// `re.sub(r"({id}) <word>", r"\1**N", s)` (`squared`, `cubed`).
fn sub_suffix(s: &str, word: &str, power: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let lit = format!(" {word}");
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = ident_end(&chars, i)
            && starts_with_at(&chars, end, &lit)
        {
            out.extend(&chars[i..end]);
            out.push_str(power);
            i = end + lit.chars().count();
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `re.sub(r"<word> ({id})", r"\1**N", s)` (`cubic`, `square`, `sq`).
fn sub_prefix(s: &str, word: &str, power: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let lit = format!("{word} ");
    let n = lit.chars().count();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if starts_with_at(&chars, i, &lit)
            && let Some(end) = ident_end(&chars, i + n)
        {
            out.extend(&chars[i + n..end]);
            out.push_str(power);
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `re.sub(r"([\w\.\-\+\*\\\^])\s+", r"\1 ", s)`.
fn merge_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let in_class = is_word(c) || matches!(c, '.' | '-' | '+' | '*' | '\\' | '^');
        if in_class && i + 1 < chars.len() && is_space(chars[i + 1]) {
            let mut j = i + 1;
            while j < chars.len() && is_space(chars[j]) {
                j += 1;
            }
            out.push(c);
            out.push(' ');
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `re.sub(r"\b([0-9]+\.?[0-9]*)(?=[e|E][a-zA-Z]|[a-df-zA-DF-Z])", r"\1*", s)`.
fn split_number_letter(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let boundary = i == 0 || !is_word(chars[i - 1]);
        if boundary && chars[i].is_ascii_digit() {
            // The longest match is the only one whose lookahead can succeed:
            // every shorter one is followed by a digit or a point.
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j < chars.len() && chars[j] == '.' {
                j += 1;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
            }
            let next = chars.get(j).copied();
            let after = chars.get(j + 1).copied();
            let look = match next {
                Some('e' | 'E' | '|') if after.is_some_and(|c| c.is_ascii_alphabetic()) => true,
                Some(c) => c.is_ascii_alphabetic() && c != 'e' && c != 'E',
                None => false,
            };
            if look {
                out.extend(&chars[i..j]);
                out.push('*');
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `re.sub(r"([\w\.\)])\s+(?=[\w\(])", r"\1*", s)`: a space between two
/// terms is a product.
fn multiply_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if (is_word(c) || c == '.' || c == ')') && i + 1 < chars.len() && is_space(chars[i + 1]) {
            let mut j = i + 1;
            while j < chars.len() && is_space(chars[j]) {
                j += 1;
            }
            if j < chars.len() && (is_word(chars[j]) || chars[j] == '(') {
                out.push(c);
                out.push('*');
                i = j;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

const SUPERSCRIPTS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];

fn superscript_digit(c: char) -> Option<char> {
    SUPERSCRIPTS
        .iter()
        .position(|&d| d == c)
        .map(|i| char::from(b'0' + i as u8))
}

/// `_pretty_exp_re.sub(r"**(\1)", s)` then `_pretty_table`:
/// `⁻?[⁰-⁹]+(?:\.[⁰-⁹]*)?` becomes `**(…)` with ASCII digits and `-`, and a
/// `⁻` that starts no exponent becomes `-`.
fn pretty_exponents(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let digits_from = |k: usize| {
        let mut j = k;
        while j < chars.len() && superscript_digit(chars[j]).is_some() {
            j += 1;
        }
        j
    };
    while i < chars.len() {
        let mut j = i;
        if chars[j] == '⁻' {
            j += 1;
        }
        let d_end = digits_from(j);
        if d_end > j {
            let mut end = d_end;
            if end < chars.len() && chars[end] == '.' {
                end = digits_from(end + 1);
            }
            let text: String = chars[i..end]
                .iter()
                .map(|&c| match c {
                    '⁻' => '-',
                    c => superscript_digit(c).unwrap_or(c),
                })
                .collect();
            out.push_str("**(");
            out.push_str(&text);
            out.push(')');
            i = end;
            continue;
        }
        out.push(if chars[i] == '⁻' { '-' } else { chars[i] });
        i += 1;
    }
    out
}

/// pint's `util.string_preprocessor`.
pub(super) fn string_preprocessor(input: &str) -> String {
    let mut s = input.replace(',', "").replace(" per ", "/");
    s = s.replace('°', "degree");
    s = merge_spaces(&s);
    s = sub_suffix(&s, "squared", "**2");
    s = sub_suffix(&s, "cubed", "**3");
    s = sub_prefix(&s, "cubic", "**3");
    s = sub_prefix(&s, "square", "**2");
    s = sub_prefix(&s, "sq", "**2");
    s = split_number_letter(&s);
    s = multiply_spaces(&s);
    s = pretty_exponents(&s);
    s = s.replace('·', "*");
    s.replace('^', "**")
}

/// A token as `build_eval_tree` sees it.
#[derive(Debug, Clone)]
struct Tok {
    kind: Kind,
    text: String,
    info: Token,
}

/// `pint_eval.plain_tokenizer`: the tokens of `tokenize`, as they come.
fn plain_tokenizer(tokens: Vec<Token>) -> Vec<Tok> {
    tokens
        .into_iter()
        .map(|t| Tok {
            kind: t.kind,
            text: t.text.clone(),
            info: t,
        })
        .collect()
}

fn priority(op: &str) -> Option<i32> {
    Some(match op {
        "+/-" => 4,
        "**" | "^" => 3,
        "unary" => 2,
        "*" | "" | "//" | "/" | "%" => 1,
        "+" | "-" => 0,
        _ => return None,
    })
}

fn syntax(msg: impl Into<String>) -> PyErr {
    PyErr::new("DefinitionSyntaxError", msg)
}

/// An `EvalTreeNode`.
#[derive(Debug)]
enum Node {
    Leaf(usize),
    Unary(usize, Box<Node>),
    /// Left, operator token (`None` for an implicit product), right.
    Binary(Box<Node>, Option<usize>, Box<Node>),
}

/// Python frames `_build_eval_tree` may use before CPython's recursion limit:
/// beyond it the parse is not followed.
const MAX_FRAMES: usize = 900;

struct Builder<'a> {
    toks: &'a [Tok],
    frames: usize,
}

impl Builder<'_> {
    /// `_build_eval_tree(tokens, op_priority, index, depth, prev_op)`.
    fn build(&mut self, mut index: usize, depth: usize, prev_op: &str) -> PyResult<(Node, isize)> {
        self.frames += 1;
        if self.frames > MAX_FRAMES {
            return Err(PyErr::new(
                "RecursionError",
                "maximum recursion depth exceeded",
            ));
        }
        let result = self.build_inner(&mut index, depth, prev_op);
        self.frames -= 1;
        result
    }

    fn build_inner(
        &mut self,
        index: &mut usize,
        depth: usize,
        prev_op: &str,
    ) -> PyResult<(Node, isize)> {
        let prev_priority = priority(prev_op).unwrap_or(-1);
        let mut result: Option<Node> = None;
        loop {
            let tok = &self.toks[*index];
            match tok.kind {
                Kind::Op => {
                    let text = tok.text.as_str();
                    if text == ")" {
                        if prev_op == "<none>" {
                            return Err(syntax(format!(
                                "unopened parentheses in tokens: {}",
                                tok.info.repr()
                            )));
                        }
                        let Some(r) = result else {
                            return Err(PyErr::new("AssertionError", ""));
                        };
                        if prev_op == "(" {
                            return Ok((r, *index as isize));
                        }
                        return Ok((r, *index as isize - 1));
                    } else if text == "(" {
                        let (right, next) = self.build(*index + 1, 0, "(")?;
                        *index = next as usize;
                        if self.toks[*index].text != ")" {
                            return Err(syntax("weird exit from parentheses"));
                        }
                        result = Some(match result {
                            Some(left) => Node::Binary(Box::new(left), None, Box::new(right)),
                            None => right,
                        });
                    } else if let Some(p) = priority(text) {
                        let op_index = *index;
                        match result {
                            Some(left) => {
                                if p <= prev_priority && text != "**" && text != "^" {
                                    return Ok((left, *index as isize - 1));
                                }
                                let (right, next) = self.build(*index + 1, depth + 1, text)?;
                                *index = next as usize;
                                result = Some(Node::Binary(
                                    Box::new(left),
                                    Some(op_index),
                                    Box::new(right),
                                ));
                            }
                            None => {
                                let (right, next) = self.build(*index + 1, depth + 1, "unary")?;
                                *index = next as usize;
                                result = Some(Node::Unary(op_index, Box::new(right)));
                            }
                        }
                    }
                }
                Kind::Number | Kind::Name => match result {
                    Some(left) => {
                        if 1 <= prev_priority {
                            return Ok((left, *index as isize - 1));
                        }
                        let (right, next) = self.build(*index, depth + 1, "")?;
                        *index = next as usize;
                        result = Some(Node::Binary(Box::new(left), None, Box::new(right)));
                    }
                    None => result = Some(Node::Leaf(*index)),
                },
                _ => {}
            }
            if self.toks[*index].kind == Kind::EndMarker {
                if prev_op == "(" {
                    return Err(syntax("unclosed parentheses in tokens"));
                }
                // `assert result is not None` in 0.25.3.
                let Some(r) = result else {
                    return Err(PyErr::new("AssertionError", ""));
                };
                // `prev_op` is never empty here ("<none>" at the top level).
                return Ok((r, *index as isize));
            }
            if *index + 1 >= self.toks.len() {
                return Err(syntax("unexpected end to tokens"));
            }
            *index += 1;
        }
    }
}

/// A `ParserHelper`: a scale and the units with their exponents, in
/// insertion order.
#[derive(Debug, Clone)]
pub(super) struct Helper {
    pub scale: Num,
    pub units: Vec<(String, Num)>,
}

impl Helper {
    fn word(name: &str) -> Self {
        Self {
            scale: Num::int(1),
            units: vec![(name.to_string(), Num::int(1))],
        }
    }

    /// `UnitsContainer.__init__`'s check of the exponents: a `complex` is
    /// converted to `float`, which raises.
    fn checked(self) -> PyResult<Self> {
        for (_, v) in &self.units {
            if let Num::Complex(_) = v {
                v.to_f64()?;
            }
        }
        Ok(self)
    }

    /// `operate(items, op)`: combine exponents, dropping those that become 0.
    fn operate(&self, other: &Helper, subtract: bool) -> PyResult<Helper> {
        let mut units = self.units.clone();
        for (k, v) in &other.units {
            match units.iter_mut().find(|(n, _)| n == k) {
                Some(entry) => {
                    entry.1 = if subtract {
                        entry.1.sub(v)?
                    } else {
                        entry.1.add(v)?
                    };
                }
                None => {
                    let zero = Num::int(0);
                    units.push((
                        k.clone(),
                        if subtract { zero.sub(v)? } else { zero.add(v)? },
                    ));
                }
            }
        }
        units.retain(|(_, v)| !v.is_zero());
        Helper {
            scale: self.scale.clone(),
            units,
        }
        .checked()
    }
}

/// An operand of the expression.
#[derive(Debug, Clone)]
enum Val {
    Num(Num),
    Helper(Helper),
}

impl Val {
    fn type_name(&self) -> &'static str {
        match self {
            Val::Num(n) => n.type_name(),
            Val::Helper(_) => "ParserHelper",
        }
    }
}

fn unsupported(op: &str, a: &Val, b: &Val) -> PyErr {
    PyErr::new(
        "TypeError",
        format!(
            "unsupported operand type(s) for {op}: '{}' and '{}'",
            a.type_name(),
            b.type_name()
        ),
    )
}

fn helper_mul_num(h: &Helper, n: &Num) -> PyResult<Val> {
    Ok(Val::Helper(Helper {
        scale: h.scale.mul(n)?,
        units: h.units.clone(),
    }))
}

fn mul(a: Val, b: Val) -> PyResult<Val> {
    match (&a, &b) {
        (Val::Num(x), Val::Num(y)) => Ok(Val::Num(x.mul(y)?)),
        (Val::Helper(h), Val::Num(n)) | (Val::Num(n), Val::Helper(h)) => helper_mul_num(h, n),
        (Val::Helper(x), Val::Helper(y)) => {
            let mut new = x.operate(y, false)?;
            new.scale = new.scale.mul(&y.scale)?;
            Ok(Val::Helper(new))
        }
    }
}

fn truediv(a: Val, b: Val) -> PyResult<Val> {
    match (&a, &b) {
        (Val::Num(x), Val::Num(y)) => Ok(Val::Num(x.truediv(y)?)),
        (Val::Helper(h), Val::Num(n)) => Ok(Val::Helper(Helper {
            scale: h.scale.truediv(n)?,
            units: h.units.clone(),
        })),
        (Val::Num(n), Val::Helper(h)) => {
            // `__rtruediv__`: `self ** -1`, then the scale times the number.
            let inv = helper_pow(h, &Num::int(-1))?;
            Ok(Val::Helper(Helper {
                scale: inv.scale.mul(n)?,
                units: inv.units,
            }))
        }
        (Val::Helper(x), Val::Helper(y)) => {
            let mut new = x.operate(y, true)?;
            new.scale = new.scale.truediv(&y.scale)?;
            Ok(Val::Helper(new))
        }
    }
}

fn helper_pow(h: &Helper, n: &Num) -> PyResult<Helper> {
    let mut units = Vec::with_capacity(h.units.len());
    for (k, v) in &h.units {
        units.push((k.clone(), v.mul(n)?));
    }
    let scale = h.scale.pow(n)?;
    Helper { scale, units }.checked()
}

fn pow(a: Val, b: Val) -> PyResult<Val> {
    match (&a, &b) {
        (Val::Num(x), Val::Num(y)) => Ok(Val::Num(x.pow(y)?)),
        (Val::Helper(h), Val::Num(n)) => Ok(Val::Helper(helper_pow(h, n)?)),
        (Val::Helper(h), Val::Helper(_)) => {
            // Each exponent times a ParserHelper is a ParserHelper; then the
            // scale to the power of one raises.
            Err(unsupported("** or pow()", &Val::Num(h.scale.clone()), &b))
        }
        (Val::Num(_), Val::Helper(_)) => Err(unsupported("** or pow()", &a, &b)),
    }
}

fn floordiv(a: Val, b: Val) -> PyResult<Val> {
    match (&a, &b) {
        (Val::Num(x), Val::Num(y)) => Ok(Val::Num(x.floordiv(y)?)),
        (Val::Helper(_), _) => truediv(a, b),
        (Val::Num(_), Val::Helper(_)) => Err(unsupported("//", &a, &b)),
    }
}

fn additive(a: Val, b: Val, subtract: bool) -> PyResult<Val> {
    match (&a, &b) {
        (Val::Num(x), Val::Num(y)) => Ok(Val::Num(if subtract { x.sub(y)? } else { x.add(y)? })),
        // `ParserHelper` defines no `__add__`/`__sub__` in pint 0.25.3.
        _ => Err(unsupported(if subtract { "-" } else { "+" }, &a, &b)),
    }
}

fn modulo(a: Val, b: Val) -> PyResult<Val> {
    match (&a, &b) {
        (Val::Num(x), Val::Num(y)) => match (x, y) {
            (Num::Int(_), Num::Int(_)) | (Num::Float(_), _) | (_, Num::Float(_)) => {
                // `x - (x // y) * y` has Python's sign convention.
                let q = x.floordiv(y).map_err(|e| {
                    if e.class == "ZeroDivisionError" {
                        PyErr::new(
                            "ZeroDivisionError",
                            if matches!((x, y), (Num::Int(_), Num::Int(_))) {
                                "integer modulo by zero"
                            } else {
                                // CPython 3.12's message (3.13 adds "by zero").
                                "float modulo"
                            },
                        )
                    } else {
                        e
                    }
                })?;
                Ok(Val::Num(x.sub(&q.mul(y)?)?))
            }
            _ => Err(unsupported("%", &a, &b)),
        },
        _ => Err(unsupported("%", &a, &b)),
    }
}

struct Evaluator<'a> {
    toks: &'a [Tok],
    frames: usize,
}

impl Evaluator<'_> {
    fn eval(&mut self, node: &Node) -> PyResult<Val> {
        self.frames += 1;
        if self.frames > MAX_FRAMES {
            return Err(PyErr::new(
                "RecursionError",
                "maximum recursion depth exceeded",
            ));
        }
        let r = self.eval_inner(node);
        self.frames -= 1;
        r
    }

    fn eval_inner(&mut self, node: &Node) -> PyResult<Val> {
        match node {
            Node::Leaf(i) => {
                let t = &self.toks[*i];
                match t.kind {
                    Kind::Number => Ok(Val::Num(super::num::eval_number(&t.text)?)),
                    _ => Ok(Val::Helper(Helper::word(&t.text))),
                }
            }
            Node::Unary(op, child) => {
                let op = self.toks[*op].text.as_str();
                match op {
                    "+" => self.eval(child),
                    "-" => {
                        let v = self.eval(child)?;
                        mul(v, Val::Num(Num::int(-1)))
                    }
                    _ => Err(syntax(format!("missing unary operator '{op}'"))),
                }
            }
            Node::Binary(left, op, right) => {
                let op = op.map_or("", |i| self.toks[i].text.as_str());
                let f: fn(Val, Val) -> PyResult<Val> = match op {
                    "**" => pow,
                    "*" | "" => mul,
                    "/" => truediv,
                    "+" => |a, b| additive(a, b, false),
                    "-" => |a, b| additive(a, b, true),
                    "%" => modulo,
                    "//" => floordiv,
                    "+/-" => {
                        return Err(PyErr::new(
                            "TypeError",
                            "Please install the uncertainties package to be able to parse \
                             quantities with uncertainty.",
                        ));
                    }
                    _ => return Err(syntax(format!("missing binary operator '{op}'"))),
                };
                let l = self.eval(left)?;
                let r = self.eval(right)?;
                f(l, r)
            }
        }
    }
}

/// Why a unit expression could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ParseError {
    Raised(PyErr),
    /// Input this port does not follow (see [`super::tokenize`]).
    Unsupported,
}

impl From<PyErr> for ParseError {
    fn from(e: PyErr) -> Self {
        ParseError::Raised(e)
    }
}

/// `ParserHelper.from_string(input_string)` (`input_string` already stripped
/// by the caller).
pub(super) fn helper_from_string(input: &str) -> Result<Helper, ParseError> {
    if input.is_empty() {
        return Ok(Helper {
            scale: Num::int(1),
            units: Vec::new(),
        });
    }
    let mut s = string_preprocessor(input);
    let reps = s.contains('[');
    if reps {
        s = s.replace('[', "__obra__").replace(']', "__cbra__");
    }
    let tokens = match tokenize(&s) {
        Ok(t) => t,
        Err(TokError::Raised(class, msg)) => return Err(PyErr::new(class, msg).into()),
        Err(TokError::Unsupported) => return Err(ParseError::Unsupported),
    };
    let toks = plain_tokenizer(tokens);
    let mut builder = Builder {
        toks: &toks,
        frames: 0,
    };
    let (tree, _) = builder.build(0, 0, "<none>")?;
    let mut ev = Evaluator {
        toks: &toks,
        frames: 0,
    };
    let mut ret = match ev.eval(&tree)? {
        Val::Num(n) => {
            return Ok(Helper {
                scale: n,
                units: Vec::new(),
            });
        }
        Val::Helper(h) => h,
    };
    if reps {
        let mut units: Vec<(String, Num)> = Vec::with_capacity(ret.units.len());
        for (k, v) in ret.units {
            let k = k.replace("__obra__", "[").replace("__cbra__", "]");
            match units.iter_mut().find(|(n, _)| *n == k) {
                Some(entry) => entry.1 = v,
                None => units.push((k, v)),
            }
        }
        ret.units = units;
    }
    let before = ret.units.len();
    ret.units.retain(|(k, _)| !k.eq_ignore_ascii_case("nan"));
    if ret.units.len() != before {
        ret.scale = Num::Float(f64::NAN);
    }
    Ok(ret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocessor_matches_pint() {
        // `util.string_preprocessor` of pint 0.25.3, as the frozen oracle runs it.
        for (input, want) in [
            ("m squared", "m**2"),
            ("cubic m", "m**3"),
            ("1.5m", "1.5*m"),
            ("3e-5m", "3e-5*m"),
            ("12e5", "12e5"),
            ("3em", "3*em"),
            ("m  /  s", "m /  s"),
            ("a  b", "a*b"),
            ("m²", "m**(2)"),
            ("m⁻¹·s", "m**(-1)*s"),
            ("kg per m^3", "kg/m**3"),
            ("1,000 m", "1000*m"),
            ("°C", "degreeC"),
            ("m ⁻", "m -"),
            ("m⁻", "m-"),
            ("2 m", "2*m"),
            ("m⋅s", "m⋅s"),
            ("m⁰⋅³³³", "m**(0)⋅**(333)"),
            ("m¹⸍³", "m**(1)⸍**(3)"),
            ("m⁻¹.", "m**(-1.)"),
            ("m ²", "m***(2)"),
            ("3 m s", "3*m*s"),
            ("a b c", "a*b*c"),
            ("m!", "m!"),
            ("sq m", "m**2"),
            ("1.5e3 kg", "1.5e3*kg"),
            ("x2.5y", "x2.5*y"),
            ("m (s)", "m*(s)"),
            ("(m) s", "(m)*s"),
            ("m[in]", "m[in]"),
            ("kg·m^2/s^2", "kg*m**2/s**2"),
            ("1 m⁻¹⁰", "1*m**(-10)"),
        ] {
            assert_eq!(string_preprocessor(input), want, "{input}");
        }
    }
}
