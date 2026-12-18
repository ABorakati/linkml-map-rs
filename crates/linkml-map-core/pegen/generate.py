#!/usr/bin/env python3
"""Generate `src/expr/pegen/parser.rs` from CPython's PEG grammar.

This is CPython's own parser generator (`Tools/peg_generator/pegen`) with its
C back end (`c_generator.py`) retargeted to Rust: the same rule functions,
artificial `_loop`/`_gather`/`_tmp` rules, memoisation, left recursion, cut,
forced tokens, lookaheads and `invalid_*` gating, in the same order, so the
generated parser fails, backtracks and raises exactly where `Parser/parser.c`
does. The grammar actions (C expressions) are translated to calls into
`src/expr/pegen/actions.rs`, the port of `Parser/action_helpers.c`.

Usage (from the crate directory, with a CPython checkout at tag v3.12.3):

    python3 pegen/generate.py /path/to/cpython src/expr/pegen/parser.rs

then `rustfmt --edition 2024 src/expr/pegen/parser.rs`.
"""

from __future__ import annotations

import ast
import re
import sys
import tokenize
from typing import Any, Dict, List, Optional, Tuple

CPYTHON = sys.argv[1]
OUT = sys.argv[2]
sys.path.insert(0, f"{CPYTHON}/Tools/peg_generator")
sys.path.insert(0, f"{CPYTHON}/Parser")

import asdl  # noqa: E402
from pegen.build import generate_token_definitions  # noqa: E402
from pegen.c_generator import CParserGenerator, NodeTypes  # noqa: E402
from pegen.grammar import (  # noqa: E402
    Alt,
    Cut,
    Forced,
    Group,
    Leaf,
    NamedItem,
    NegativeLookahead,
    Opt,
    PositiveLookahead,
    Rhs,
    Rule,
)
from pegen.grammar_parser import GeneratedParser  # noqa: E402
from pegen.tokenizer import Tokenizer  # noqa: E402

RUST_KEYWORDS = {
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod",
    "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait",
    "true", "try", "type", "unsafe", "use", "where", "while", "yield", "box", "priv",
}


def rs_var(name: str) -> str:
    return f"r#{name}" if name in RUST_KEYWORDS else name


# ---------------------------------------------------------------------------
# C action expressions -> Rust

TOKEN_RE = re.compile(
    r'\s*(?:(?P<str>"(?:[^"\\]|\\.)*")|(?P<num>\d+)|(?P<id>[A-Za-z_]\w*\*?)|(?P<op>->|==|[?:(),.\[\]\-*]))'
)

# `ast` enumerations used as action arguments.
ENUMS = {
    "Load", "Store", "Del", "And", "Or", "Add", "Sub", "Mult", "MatMult", "Div", "Mod", "Pow",
    "LShift", "RShift", "BitOr", "BitXor", "BitAnd", "FloorDiv", "Invert", "Not", "UAdd",
    "USub", "Eq", "NotEq", "Lt", "LtE", "Gt", "GtE", "Is", "IsNot", "In", "NotIn",
    "STAR_TARGETS", "DEL_TARGETS", "FOR_TARGETS",
}
CONSTS = {"Py_None": "None", "Py_True": "True", "Py_False": "False", "Py_Ellipsis": "Ellipsis"}


def c_tokens(text: str) -> List[Tuple[str, str]]:
    out = []
    pos = 0
    text = text.strip()
    while pos < len(text):
        m = TOKEN_RE.match(text, pos)
        if not m or m.end() == pos:
            raise ValueError(f"cannot tokenize action at {pos}: {text!r}")
        pos = m.end()
        for kind in ("str", "num", "id", "op"):
            if m.group(kind) is not None:
                out.append((kind, m.group(kind)))
                break
    return out


def is_type_name(tok: str) -> bool:
    return tok.endswith("*") or tok.endswith("_ty") or tok in {"void", "AugOperator"}


class CExpr:
    """A tiny parser for the C expressions pegen actions are made of."""

    def __init__(self, text: str):
        self.toks = c_tokens(text)
        self.i = 0

    def peek(self, k: int = 0) -> Tuple[str, str]:
        j = self.i + k
        return self.toks[j] if j < len(self.toks) else ("eof", "")

    def take(self, val: Optional[str] = None) -> Tuple[str, str]:
        t = self.peek()
        if val is not None and t[1] != val:
            raise ValueError(f"expected {val!r}, found {t!r} in {self.toks!r}")
        self.i += 1
        return t

    def parse(self) -> Any:
        e = self.ternary()
        if self.peek()[0] != "eof":
            raise ValueError(f"trailing tokens {self.toks[self.i:]!r}")
        return e

    def ternary(self) -> Any:
        c = self.equality()
        if self.peek()[1] == "?":
            self.take("?")
            a = self.ternary()
            self.take(":")
            b = self.ternary()
            return ("?:", c, a, b)
        return c

    def equality(self) -> Any:
        a = self.additive()
        while self.peek()[1] == "==":
            self.take()
            a = ("==", a, self.additive())
        return a

    def additive(self) -> Any:
        a = self.unary()
        while self.peek()[1] == "-":
            self.take()
            a = ("-", a, self.unary())
        return a

    def unary(self) -> Any:
        t = self.peek()
        if t[1] == "-":
            self.take()
            return ("neg", self.unary())
        if t[1] == "(" and is_type_name(self.peek(1)[1]) and self.peek(2)[1] == ")":
            self.take("(")
            self.take()
            self.take(")")
            return self.unary()  # a cast
        return self.postfix()

    def postfix(self) -> Any:
        e = self.primary()
        while True:
            t = self.peek()
            if t[1] == "(":
                self.take("(")
                args = []
                if self.peek()[1] != ")":
                    while True:
                        if is_type_name(self.peek()[1]) and self.peek(1)[1] == ",":
                            args.append(("type", self.take()[1]))
                        else:
                            args.append(self.ternary())
                        if self.peek()[1] == ",":
                            self.take(",")
                            continue
                        break
                self.take(")")
                e = ("call", e, args)
            elif t[1] == "->":
                self.take()
                name = self.take()[1]
                path = [name]
                while self.peek()[1] == ".":
                    self.take()
                    path.append(self.take()[1])
                e = ("->", e, path)
            elif t[1] == "[":
                self.take("[")
                idx = self.ternary()
                self.take("]")
                e = ("[]", e, idx)
            else:
                return e

    def primary(self) -> Any:
        kind, val = self.take()
        if kind == "num":
            return ("num", int(val))
        if kind == "str":
            return ("str", val)
        if kind == "id":
            return ("id", val)
        if val == "(":
            e = self.ternary()
            self.take(")")
            return e
        raise ValueError(f"unexpected {val!r} in {self.toks!r}")


class ActionTranslator:
    def __init__(self, local_vars: List[str], asdl_kinds: Dict[str, List[str]]):
        self.local_vars = set(local_vars)
        self.kinds = asdl_kinds
        self.uses_extra = False

    def tr(self, e: Any) -> str:
        op = e[0]
        if op == "num":
            return f"int({e[1]})"
        if op == "str":
            return f"s({e[1]})"
        if op == "neg":
            inner = e[1]
            if inner[0] == "num":
                return f"int(-{inner[1]})"
            raise ValueError(f"negation of {inner!r}")
        if op == "id":
            name = e[1]
            if name in self.local_vars:
                return f"{rs_var(name)}.clone()"
            if name == "NULL":
                return "None"
            if name in ENUMS:
                return f'en("{name}")'
            if name.endswith("_kind"):
                return f'en("{name[:-5]}")'
            if name in CONSTS:
                return f"cnst(Const::{CONSTS[name]})"
            raise ValueError(f"unknown identifier {name!r}")
        if op == "?:":
            return (
                f"{{ let c = {self.tr(e[1])}; if truthy(&c) {{ {self.tr(e[2])} }} "
                f"else {{ {self.tr(e[3])} }} }}"
            )
        if op == "==":
            return f"{{ let x = {self.tr(e[1])}; let y = {self.tr(e[2])}; eq(&x, &y) }}"
        if op == "-":
            return f"{{ let x = {self.tr(e[1])}; let y = {self.tr(e[2])}; sub(&x, &y) }}"
        if op == "->":
            return self.member(e[1], e[2])
        if op == "[]":
            raise ValueError(f"bare index {e!r}")
        if op == "call":
            return self.call(e[1], e[2])
        raise ValueError(f"cannot translate {e!r}")

    def member(self, base: Any, path: List[str]) -> str:
        # p -> tokens [ i ] -> level
        if base[0] == "[]" and base[1] == ("->", ("id", "p"), ["tokens"]) and path == ["level"]:
            return f"{{ let i = {self.tr(base[2])}; tok_level(p, &i) }}"
        if base == ("id", "p"):
            if path == ["mark"]:
                return "int(p.mark as i64)"
            raise ValueError(f"p -> {path!r}")
        b = self.tr(base)
        if len(path) == 3 and path[0] == "v":
            kind, field = path[1], path[2]
            idx = self.kinds[kind].index(field)
            return f'{{ let b = {b}; fld(&b, "{kind}", {idx}) }}'
        if len(path) == 1:
            name = path[0]
            if name in {"lineno", "col_offset", "end_lineno", "end_col_offset"}:
                return f"{{ let b = {b}; int(loc_of(p, &b).{name} as i64) }}"
            if name == "kind":
                return f"{{ let b = {b}; kind_of(&b) }}"
            if name == "bytes":
                return f"{{ let b = {b}; tok_bytes(p, &b) }}"
            if name in {"key", "value"}:
                idx = ["key", "value"].index(name)
                return f'{{ let b = {b}; fld(&b, "KeyValuePair", {idx}) }}'
        raise ValueError(f"member {path!r}")

    def args_code(self, args: List[Any]) -> Tuple[List[str], List[str]]:
        """Bind each argument to a temporary (C evaluates all arguments
        before the call): `let` lines and the names."""
        lets, names = [], []
        for k, a in enumerate(args):
            if a == ("id", "EXTRA"):
                self.uses_extra = True
                names.append("_extra")
                continue
            n = f"a{k}"
            lets.append(f"let {n} = {self.tr(a)};")
            names.append(n)
        return lets, names

    def call(self, fn: Any, args: List[Any]) -> str:
        if fn[0] != "id":
            raise ValueError(f"call of {fn!r}")
        name = fn[1]
        # Drop the leading `p` of helpers.
        if args and args[0] == ("id", "p"):
            args = args[1:]
        if name in {"CHECK", "CHECK_NULL_ALLOWED"}:
            assert args[0][0] == "type"
            inner = self.tr(args[1])
            f = "check" if name == "CHECK" else "check_null_allowed"
            return f"{{ let r = {inner}; {f}(p, r) }}"
        if name == "CHECK_VERSION":
            assert args[0][0] == "type"
            return f"{{ let r = {self.tr(args[3])}; check_version(p, r) }}"
        if name in {"PyPegen_first_item", "PyPegen_last_item"}:
            f = "seq_first_item" if "first" in name else "seq_last_item"
            return f"{{ let s = {self.tr(args[0])}; {f}(&s) }}"
        if name == "asdl_seq_LEN":
            return f"{{ let s = {self.tr(args[0])}; seq_len(&s) }}"
        if name == "asdl_seq_GET":
            return f"{{ let s = {self.tr(args[0])}; let i = {self.tr(args[1])}; seq_get(&s, &i) }}"
        if name == "PyErr_Occurred":
            return "int(p.err.is_some() as i64)"
        if name == "PyBytes_AS_STRING":
            return self.tr(args[0])
        if name == "NEW_TYPE_COMMENT":
            return f"{{ let t = {self.tr(args[0])}; new_type_comment(p, t) }}"
        raises = {
            "RAISE_SYNTAX_ERROR": ("raise_error(p, ErrKind::Syntax, false", 0),
            "RAISE_INDENTATION_ERROR": ("raise_error(p, ErrKind::Indentation, false", 0),
            "RAISE_SYNTAX_ERROR_ON_NEXT_TOKEN": ("raise_error(p, ErrKind::Syntax, true", 0),
            "RAISE_SYNTAX_ERROR_KNOWN_LOCATION": ("raise_known_location(p", 1),
            "RAISE_SYNTAX_ERROR_KNOWN_RANGE": ("raise_known_range(p", 2),
            "RAISE_SYNTAX_ERROR_STARTING_FROM": ("raise_starting_from(p", 1),
        }
        if name in raises:
            head, n_nodes = raises[name]
            lets, names = self.args_code(args)
            nodes = names[:n_nodes]
            msg = names[n_nodes]
            fmt_args = names[n_nodes + 1:]
            parts = [head] + nodes + [msg, f"vec![{', '.join(fmt_args)}]"]
            return f"{{ {' '.join(lets)} {', '.join(parts)}) }}"
        if name == "RAISE_SYNTAX_ERROR_INVALID_TARGET":
            lets, names = self.args_code(args)
            return f"{{ {' '.join(lets)} raise_invalid_target(p, {names[0]}, {names[1]}) }}"
        if name == "RAISE_ERROR_KNOWN_LOCATION":
            assert args[0] == ("id", "PyExc_SyntaxError")
            lets, names = self.args_code(args[1:])
            return (
                f"{{ {' '.join(lets)} raise_error_known_location(p, ErrKind::Syntax, "
                f"{', '.join(names[:5])}, vec![{', '.join(names[5:])}]) }}"
            )
        if name.startswith("_PyAST_"):
            kind = name[len("_PyAST_"):]
            args = [a for a in args if a != ("->", ("id", "p"), ["arena"])]
            has_loc = ("id", "EXTRA") in args
            fields = [a for a in args if a != ("id", "EXTRA")]
            if kind not in self.kinds:
                raise ValueError(f"unknown AST kind {kind}")
            if len(fields) != len(self.kinds[kind]):
                raise ValueError(f"{kind}: {len(fields)} args for fields {self.kinds[kind]}")
            lets, names = self.args_code(fields)
            loc = "_extra" if has_loc else "NO_LOC"
            if has_loc:
                self.uses_extra = True
            return f'{{ {" ".join(lets)} mk(p, "{kind}", vec![{", ".join(names)}], {loc}) }}'
        if name.startswith("_PyPegen_"):
            helper = name[len("_PyPegen_"):]
            lets, names = self.args_code(args)
            return f"{{ {' '.join(lets)} {helper}(p{''.join(', ' + n for n in names)}) }}"
        raise ValueError(f"unknown function {name}")


# ---------------------------------------------------------------------------
# Rust generator mirroring c_generator.CParserGenerator


class RustParserGenerator(CParserGenerator):
    def __init__(self, grammar, tokens, exact_tokens, non_exact_tokens, file, asdl_kinds):
        super().__init__(grammar, tokens, exact_tokens, non_exact_tokens, file)
        self.token_numbers = {name: num for num, name in tokens.items()}
        self.asdl_kinds = asdl_kinds

    # -- items --------------------------------------------------------------

    def tok_num(self, arg: Any) -> str:
        if isinstance(arg, int):
            return str(arg)
        return str(self.token_numbers[arg])

    def call_code(self, call) -> str:
        """The Rust for a `FunctionCall` from `CCallMakerVisitor` (without
        its assignment)."""
        f, args = call.function, call.arguments
        if f == "_PyPegen_expect_token":
            return f"p.expect_token({self.tok_num(args[1])})"
        if f == "_PyPegen_expect_soft_keyword":
            return f"p.expect_soft_keyword({args[1]})"
        if f in {"_PyPegen_name_token", "_PyPegen_number_token", "_PyPegen_string_token",
                 "_PyPegen_soft_keyword_token"}:
            return f"p.{f[len('_PyPegen_'):]}()"
        if f == "_PyPegen_expect_forced_token":
            return f"p.expect_forced_token({self.tok_num(args[1])}, {args[2]})"
        if f.endswith("_rule"):
            return f"{f}(p)"
        raise ValueError(f"call {call}")

    def item_code(self, item: NamedItem) -> Tuple[Optional[str], str, str]:
        """(variable, Rust expression, success test) for one item of an alt:
        the generated `if (... && ...)` conjunct."""
        node = item.item
        call = self.callmakervisitor.generate_call(item)
        var = call.assigned_variable
        if isinstance(node, (PositiveLookahead, NegativeLookahead)):
            inner = self.callmakervisitor.generate_call(node.node)
            positive = "true" if isinstance(node, PositiveLookahead) else "false"
            return None, f"p.lookahead({positive}, |p| {self.call_code(inner)}.is_some())", "LOOK"
        if isinstance(node, Cut):
            return var, "true", "CUT"
        if isinstance(node, Forced):
            if isinstance(node.node, Leaf):
                return var, self.call_code(call), "VALUE"
            # A forced group (`&&(...)`, `_PyPegen_expect_forced_result`):
            # 3.12's grammar has none, so the runtime has no helper for it.
            raise NotImplementedError(f"forced group {node}")
        if isinstance(node, Opt):
            return var, self.call_code(call), "OPT"
        return var, self.call_code(call), "VALUE"

    # -- rules --------------------------------------------------------------

    def cleanup(self) -> str:
        return " ".join(self.cleanup_statements) + " p.level -= 1;"

    def ret(self, val: str) -> str:
        return f"{{ {self.cleanup()} return {val}; }}"

    def generate(self, filename: str) -> None:
        self.collect_rules()
        self.print("// @generated by crates/linkml-map-core/pegen/generate.py from CPython v3.12.3")
        self.print("// Grammar/python.gram; do not edit. See the generator's docstring.")
        self.print("#![allow(unused_variables, unused_mut, unused_braces, unused_labels)]")
        self.print("#![allow(non_snake_case, clippy::all, clippy::pedantic)]")
        self.print()
        self.print("use super::actions::*;")
        self.print("use super::ast::*;")
        self.print("use super::runtime::Parser;")
        self.print()
        for name, num in sorted(self.token_numbers.items(), key=lambda kv: kv[1]):
            self.print(f"pub(crate) const {name}: i32 = {num};")
        self.print()
        self.print("/// The grammar's reserved keywords and their token types.")
        self.print("pub(crate) static KEYWORDS: &[(&str, i32)] = &[")
        for kw, num in sorted(self.keywords.items(), key=lambda kv: kv[1]):
            self.print(f'    ("{kw}", {num}),')
        self.print("];")
        self.print("/// The grammar's soft keywords.")
        self.print("pub(crate) static SOFT_KEYWORDS: &[&str] = &[")
        for kw in sorted(self.soft_keywords):
            self.print(f'    "{kw}",')
        self.print("];")
        self.print()
        self.print("/// The fields of each `ast` node class and of the parser's helper structs, in")
        self.print("/// constructor order (`Parser/Python.asdl`, `Parser/pegen.h`).")
        self.print("pub(crate) static FIELDS: &[(&str, &[&str])] = &[")
        for kind, fields in self.asdl_kinds.items():
            self.print(f'    ("{kind}", &[{", ".join(chr(34) + f + chr(34) for f in fields)}]),')
        self.print("];")
        self.print()
        self.print("/// The fields an `ast` constructor (`Python/Python-ast.c`) requires: neither")
        self.print("/// optional, sequences nor `int`s; `NULL` there raises `ValueError`.")
        self.print("pub(crate) fn required_fields(kind: &str) -> &'static [(usize, &'static str)] {")
        self.print("    match kind {")
        for kind, req in REQUIRED.items():
            if req:
                items = ", ".join(f'({i}, "{n}")' for i, n in req)
                self.print(f'        "{kind}" => &[{items}],')
        self.print("        _ => &[],")
        self.print("    }")
        self.print("}")
        self.print()
        self.rule_types = {}
        for i, (rulename, rule) in enumerate(self.all_rules.items(), 1000):
            self.rule_types[rulename] = i
        for rulename, rule in list(self.all_rules.items()):
            self.print()
            self.visit(rule)

    def visit_Rule(self, node: Rule) -> None:
        is_loop = node.is_loop()
        rhs = node.flatten()
        for line in str(node).splitlines():
            self.print(f"// {line}")
        rtype = self.rule_types[node.name]
        if node.left_recursive and node.leader:
            self.print(f"pub(crate) fn {node.name}_rule(p: &mut Parser) -> V {{")
            with self.indent():
                self.print("p.level_up();")
                self.print(f"if let Some(r) = p.is_memoized({rtype}) {{ p.level -= 1; return r; }}")
                self.print("let mark = p.mark;")
                self.print("let mut resmark = p.mark;")
                self.print("let mut res: V = None;")
                self.print("loop {")
                with self.indent():
                    self.print(f"p.update_memo(mark, {rtype}, res.clone());")
                    self.print("p.mark = mark;")
                    self.print(f"let raw = {node.name}_raw(p);")
                    self.print("if p.error_indicator { p.level -= 1; return None; }")
                    self.print("if raw.is_none() || p.mark <= resmark { break; }")
                    self.print("resmark = p.mark;")
                    self.print("res = raw;")
                self.print("}")
                self.print("p.mark = resmark;")
                self.print("p.level -= 1;")
                self.print("res")
            self.print("}")
            fname = f"{node.name}_raw"
        else:
            fname = f"{node.name}_rule"
        self.print(f"pub(crate) fn {fname}(p: &mut Parser) -> V {{")
        with self.indent():
            if node.name.endswith("without_invalid"):
                self.print("let prev_call_invalid = p.call_invalid_rules;")
                self.print("p.call_invalid_rules = false;")
                self.cleanup_statements.append("p.call_invalid_rules = prev_call_invalid;")
            if is_loop:
                self.loop_body(node, rhs, rtype)
            else:
                self.default_body(node, rhs, rtype)
            if node.name.endswith("without_invalid"):
                self.cleanup_statements.pop()
        self.print("}")

    def extra_start(self, rhs: Rhs) -> None:
        if any(alt.action and "EXTRA" in alt.action for alt in rhs.alts):
            self.print("if p.mark == p.fill() && !p.fill_token() {")
            with self.indent():
                self.print("p.error_indicator = true;")
                self.print(f"{self.cleanup()} return None;")
            self.print("}")
            self.print("let start_lineno = p.tokens[mark].lineno;")
            self.print("let start_col_offset = p.tokens[mark].col_offset;")

    def default_body(self, node: Rule, rhs: Rhs, rtype: int) -> None:
        memoize = self._should_memoize(node)
        self.print("p.level_up();")
        self.print(f"if p.error_indicator {self.ret('None')}")
        if memoize:
            self.print(f"if let Some(r) = p.is_memoized({rtype}) {self.ret('r')}")
        self.print("let mark = p.mark;")
        self.extra_start(rhs)
        self.print("let res: V = 'done: {")
        with self.indent():
            for alt in rhs.alts:
                self.visit(alt, is_loop=False, is_gather=node.is_gather(), rulename=node.name)
            self.print("None")
        self.print("};")
        if memoize:
            self.print(f"p.insert_memo(mark, {rtype}, res.clone());")
        self.print(f"{self.cleanup()}")
        self.print("res")

    def loop_body(self, node: Rule, rhs: Rhs, rtype: int) -> None:
        memoize = self._should_memoize(node)
        assert not memoize
        is_repeat1 = node.name.startswith("_loop1")
        self.print("p.level_up();")
        self.print(f"if p.error_indicator {self.ret('None')}")
        self.print("let mut mark = p.mark;")
        self.print("let mut children: Vec<V> = Vec::new();")
        self.extra_start(rhs)
        assert len(rhs.alts) == 1
        self.visit(rhs.alts[0], is_loop=True, is_gather=node.is_gather(), rulename=node.name)
        if is_repeat1:
            self.print(f"if children.is_empty() || p.error_indicator {self.ret('None')}")
        self.print(f"{self.cleanup()}")
        self.print("seq(children)")

    def visit_Alt(self, node: Alt, is_loop: bool, is_gather: bool, rulename: Optional[str]) -> None:
        if len(node.items) == 1 and str(node.items[0]).startswith("invalid_"):
            self.print(f"if p.call_invalid_rules {{ // {node}")
        else:
            self.print(f"{{ // {node}")
        with self.indent():
            self.print(f"if p.error_indicator {self.ret('None')}")
            with self.local_variable_context():
                items = []
                has_cut = False
                for item in node.items:
                    var, code, test = self.item_code(item)
                    if var is not None:
                        var = self.dedupe(var)
                    items.append((var, code, test))
                    has_cut |= test == "CUT"
                local_names = list(self.local_variable_names)
                if has_cut:
                    self.print("let mut cut = false;")
                if is_loop:
                    self.loop_alt(node, items, local_names, is_gather)
                else:
                    self.normal_alt(node, items, local_names, is_gather)
            self.print("p.mark = mark;")
            if has_cut:
                self.print(f"if cut {self.ret('None')}")
        self.print("}")

    def conditions(self, items, brk: str) -> None:
        for var, code, test in items:
            if test == "LOOK":
                self.print(f"if !{code} {{ {brk} }}")
            elif test == "CUT":
                self.print("cut = true;")
            elif test == "OPT":
                self.print(f"let {rs_var(var)}: V = {code};")
                self.print(f"if p.error_indicator {{ {brk} }}")
            else:
                self.print(f"let {rs_var(var)}: V = {code};")
                self.print(f"if {rs_var(var)}.is_none() {{ {brk} }}")

    def action_code(self, node: Alt, local_names: List[str], is_gather: bool) -> Tuple[str, bool]:
        """The Rust of the alternative's action (or default action) and
        whether it is a real action (whose NULL result with an exception set
        is an error)."""
        if node.action:
            tr = ActionTranslator(local_names, self.asdl_kinds)
            try:
                code = tr.tr(CExpr(node.action).parse())
            except Exception as e:
                raise ValueError(f"action {node.action!r}: {e}") from e
            return code, True
        if len(local_names) > 1:
            if is_gather:
                assert len(local_names) == 2
                return (
                    f"seq_insert_in_front(p, {rs_var(local_names[0])}.clone(), "
                    f"{rs_var(local_names[1])}.clone())",
                    False,
                )
            return "dummy_name(p)", False
        return f"{rs_var(local_names[0])}.clone()", False

    def extra_end(self, node: Alt) -> None:
        if node.action and "EXTRA" in node.action:
            self.print("let Some(_end_tok) = p.last_nonwhitespace_token() else {")
            with self.indent():
                self.print(f"{self.cleanup()} return None;")
            self.print("};")
            self.print("let _extra = Loc {")
            self.print("    lineno: start_lineno,")
            self.print("    col_offset: start_col_offset,")
            self.print("    end_lineno: p.tokens[_end_tok].end_lineno,")
            self.print("    end_col_offset: p.tokens[_end_tok].end_col_offset,")
            self.print("};")

    def normal_alt(self, node: Alt, items, local_names, is_gather) -> None:
        self.print("'alt: {")
        with self.indent():
            self.conditions(items, "break 'alt;")
            self.extra_end(node)
            code, is_action = self.action_code(node, local_names, is_gather)
            self.print(f"let res: V = {code};")
            if is_action:
                self.print(f"if res.is_none() && p.err.is_some() {{ p.error_indicator = true; {self.cleanup()} return None; }}")
            self.print("break 'done res;")
        self.print("}")

    def loop_alt(self, node: Alt, items, local_names, is_gather) -> None:
        self.print("loop {")
        with self.indent():
            self.conditions(items, "break;")
            self.extra_end(node)
            code, is_action = self.action_code(node, local_names, is_gather)
            self.print(f"let res: V = {code};")
            if is_action:
                self.print(f"if res.is_none() && p.err.is_some() {{ p.error_indicator = true; {self.cleanup()} return None; }}")
            self.print("children.push(res);")
            self.print("mark = p.mark;")
        self.print("}")


#: For each `ast` class, the (index, name) of the fields its constructor
#: checks for `NULL` (`asdl_c.py`: not `opt`, not `seq`, not `int`).
REQUIRED: Dict[str, List[Tuple[int, str]]] = {}


def required(fields) -> List[Tuple[int, str]]:
    return [
        (i, f.name)
        for i, f in enumerate(fields)
        if not f.opt and not f.seq and str(f.type) != "int"
    ]


def asdl_fields() -> Dict[str, List[str]]:
    mod = asdl.parse(f"{CPYTHON}/Parser/Python.asdl")
    kinds: Dict[str, List[str]] = {}
    for dfn in mod.dfns:
        v = dfn.value
        if isinstance(v, asdl.Sum):
            for c in v.types:
                kinds[c.name] = [f.name for f in c.fields]
                REQUIRED[c.name] = required(c.fields)
        else:
            kinds[dfn.name] = [f.name for f in v.fields]
            REQUIRED[dfn.name] = required(v.fields)
    # The parser's helper structs (`Parser/pegen.h`).
    kinds.update({
        "CmpopExprPair": ["cmpop", "expr"],
        "KeyValuePair": ["key", "value"],
        "KeyPatternPair": ["key", "pattern"],
        "NameDefaultPair": ["arg", "value"],
        "SlashWithDefault": ["plain_names", "names_with_defaults"],
        "StarEtc": ["vararg", "kwonlyargs", "kwarg"],
        "AugOperator": ["kind"],
        "KeywordOrStarred": ["element", "is_keyword"],
        "ResultTokenWithMetadata": ["result", "metadata"],
    })
    return kinds


def main() -> None:
    with open(f"{CPYTHON}/Grammar/python.gram") as f:
        grammar = GeneratedParser(Tokenizer(tokenize.generate_tokens(f.readline))).start()
    with open(f"{CPYTHON}/Grammar/Tokens") as f:
        all_tokens, exact_tokens, non_exact_tokens = generate_token_definitions(f)
    with open(OUT, "w") as out:
        gen = RustParserGenerator(
            grammar, all_tokens, exact_tokens, non_exact_tokens, out, asdl_fields()
        )
        gen.generate(OUT)


if __name__ == "__main__":
    main()
