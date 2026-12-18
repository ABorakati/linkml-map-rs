//! `ast.parse(text, mode="exec")` outcomes, as CPython 3.12.3 gives them
//! (expected values from running it). The table holds, for each class of
//! error the heuristic reporter this parser replaced got wrong in the
//! differential fuzzing, its shortest sample.

use super::{ErrKind, parse_error};
use crate::expr::python_syntax_error;

/// A source and the class, `msg` and `lineno` of its exception (`None`: it
/// parses).
type Case<'a> = (&'a str, Option<(&'a str, &'a str, Option<u32>)>);

fn check(cases: &[Case]) {
    for (text, want) in cases {
        let got = python_syntax_error(text);
        let got = got.as_ref().map(|e| (e.class, e.msg.as_str(), e.lineno));
        let shown: String = text.chars().take(80).collect();
        assert_eq!(got, *want, "{shown:?}");
    }
}

#[test]
fn errors_match_cpython() {
    check(&[
        ("f(**)", Some(("SyntaxError", "invalid syntax", Some(1)))),
        (
            "[x y]",
            Some((
                "SyntaxError",
                "invalid syntax. Perhaps you forgot a comma?",
                Some(1),
            )),
        ),
        (
            "(**",
            Some(("SyntaxError", "'(' was never closed", Some(1))),
        ),
        (
            "{1,_ 2",
            Some(("SyntaxError", "'{' was never closed", Some(1))),
        ),
        (
            "yield ={   ",
            Some((
                "SyntaxError",
                "assignment to yield expression not possible",
                Some(1),
            )),
        ),
        (
            "del 0 ** as import return ",
            Some(("SyntaxError", "cannot delete literal", Some(1))),
        ),
        (
            "name{ *import ",
            Some(("SyntaxError", "Invalid star expression", Some(1))),
        ),
        (
            "0 := 1",
            Some((
                "SyntaxError",
                "cannot use assignment expressions with literal",
                Some(1),
            )),
        ),
        (
            "x[:2[]",
            Some(("SyntaxError", "'[' was never closed", Some(1))),
        ),
        (
            "a \\ b",
            Some((
                "SyntaxError",
                "unexpected character after line continuation character",
                Some(1),
            )),
        ),
        (
            "\n \\not !x ",
            Some((
                "SyntaxError",
                "unexpected character after line continuation character",
                Some(2),
            )),
        ),
        (
            "x = 1_",
            Some(("SyntaxError", "invalid decimal literal", Some(1))),
        ),
        (
            "f'{**x}'",
            Some((
                "SyntaxError",
                "f-string: expecting a valid expression after '{'",
                Some(1),
            )),
        ),
        (
            "f'{x)}'",
            Some(("SyntaxError", "f-string: unmatched ')'", Some(1))),
        ),
        (
            "f'{}'",
            Some((
                "SyntaxError",
                "f-string: valid expression required before '}'",
                Some(1),
            )),
        ),
        (
            "a if b",
            Some((
                "SyntaxError",
                "expected 'else' after 'if' expression",
                Some(1),
            )),
        ),
        (
            "f'{(x}'",
            Some((
                "SyntaxError",
                "closing parenthesis '}' does not match opening parenthesis '('",
                Some(1),
            )),
        ),
        (
            "a, b: int",
            Some((
                "SyntaxError",
                "only single target (not tuple) can be annotated",
                Some(1),
            )),
        ),
        (
            "f'{x-{@y}'",
            Some((
                "SyntaxError",
                "f-string: expecting '=', or '!', or ':', or '}'",
                Some(1),
            )),
        ),
        (
            "if { x} > 1:\n    target = 1\nelse:\n    targ{Perso{n.age}et = 2",
            Some((
                "SyntaxError",
                "invalid syntax. Perhaps you forgot a comma?",
                Some(4),
            )),
        ),
        (
            "if {x} > 1:\n    (target = 1\nelse:\n    target = 2",
            Some(("SyntaxError", "'(' was never closed", Some(2))),
        ),
        (
            "f'{!r}'",
            Some((
                "SyntaxError",
                "f-string: valid expression required before '!'",
                Some(1),
            )),
        ),
        (
            "f'{=}'",
            Some((
                "SyntaxError",
                "f-string: valid expression required before '='",
                Some(1),
            )),
        ),
        (
            "f'{'",
            Some(("SyntaxError", "f-string: expecting '}'", Some(1))),
        ),
        (
            "f'{x\"}-{y}'",
            Some((
                "SyntaxError",
                "unterminated string literal (detected at line 1)",
                Some(1),
            )),
        ),
        (
            "{x} is no:=t None",
            Some((
                "SyntaxError",
                "cannot use assignment expressions with comparison",
                Some(1),
            )),
        ),
        (
            "F'\\}\"'",
            Some((
                "SyntaxError",
                "f-string: single '}' is not allowed",
                Some(1),
            )),
        ),
        (
            "str\n({age}) if {age} else N:=one",
            Some((
                "SyntaxError",
                "cannot use assignment expressions with conditional expression",
                Some(2),
            )),
        ),
        (
            "Rf''' {f()]",
            Some(("SyntaxError", "f-string: unmatched ']'", Some(1))),
        ),
        (
            "if {x} > 1:\n    tar[get = 1\nelse\n    targe,t = 2",
            Some(("SyntaxError", "'[' was never closed", Some(2))),
        ),
        (
            "f'{x}-{y[}'",
            Some((
                "SyntaxError",
                "closing parenthesis '}' does not match opening parenthesis '['",
                Some(1),
            )),
        ),
        ("*a", None),
        (
            "n\not {x\nwith ",
            Some(("SyntaxError", "'{' was never closed", Some(2))),
        ),
        (
            "del{x} is not one",
            Some(("SyntaxError", "cannot delete comparison", Some(1))),
        ),
        (
            "lambda v: v:= + 1",
            Some((
                "SyntaxError",
                "cannot use assignment expressions with lambda",
                Some(1),
            )),
        ),
        (
            "for *'a' // , \nlambd v: v +* 1\n    [x *2 for x in {ite$ms!}]",
            Some(("SyntaxError", "cannot assign to literal", Some(1))),
        ),
        (
            "ta-rget = {x} * \n  != { len( and< \n{def ",
            Some((
                "SyntaxError",
                "cannot assign to expression here. Maybe you meant '==' instead of '='?",
                Some(1),
            )),
        ),
        (
            "f\"\"\"-\"\"\"\nf\"\"\"\\x4{a b= !} \"\"\"",
            Some((
                "SyntaxError",
                "invalid syntax. Perhaps you forgot a comma?",
                Some(2),
            )),
        ),
        (
            "\nf'{x}-{len(y}'",
            Some((
                "SyntaxError",
                "closing parenthesis '}' does not match opening parenthesis '('",
                Some(2),
            )),
        ),
        (
            "{a}.upp:(er()\n\nf'{-{y}'\n  is True| 0x = ",
            Some(("SyntaxError", "f-string: expecting '}'", Some(3))),
        ),
        (
            "F'''\"\nb\"#\\{{{\"",
            Some((
                "SyntaxError",
                "unterminated string literal (detected at line 2)",
                Some(2),
            )),
        ),
        (
            "uud5('ns',{id}) \\\n{'k': }[{,x}]",
            Some((
                "SyntaxError",
                "expression expected after dictionary key and ':'",
                Some(2),
            )),
        ),
        (
            "{name} + ' ': + {age} \\\n|\n  x[1isa:2]",
            Some(("SyntaxError", "illegal target for annotation", Some(1))),
        ),
        (
            "{name} case(  \\\n* -  \\\n. , [, await ",
            Some(("SyntaxError", "Invalid star expression", Some(3))),
        ),
        (
            "rf\"{0x = !ä\"",
            Some(("SyntaxError", "invalid hexadecimal literal", Some(1))),
        ),
        (
            "x[x=1 + {1: x:  ",
            Some((
                "SyntaxError",
                "invalid syntax. Maybe you meant '==' or ':=' instead of '='?",
                Some(1),
            )),
        ),
        (
            "taret = {x} (* 2\n\n[x * 2 for x in {i tems}] \\\n** )-1e3",
            Some(("SyntaxError", "invalid syntax", Some(3))),
        ),
        (
            "{Person.age} ++ 1\n'a' = case( {in $ or",
            Some((
                "SyntaxError",
                "cannot assign to literal here. Maybe you meant '==' instead of '='?",
                Some(2),
            )),
        ),
        (
            "nt  {x\n\nxTrue \\age str( \n    ano {x}",
            Some((
                "SyntaxError",
                "unexpected character after line continuation character",
                Some(3),
            )),
        ),
        (
            "[x *2 for x in {items}\ncase( \\ and\n{x} ** 2",
            Some(("SyntaxError", "invalid syntax", Some(2))),
        ),
        (
            "await True:={Person.age} <",
            Some((
                "SyntaxError",
                "cannot use assignment expressions with await expression",
                Some(1),
            )),
        ),
        (
            "del{name} //   if with+",
            Some(("SyntaxError", "cannot delete set display", Some(1))),
        ),
        (
            "del None ( ; ",
            Some(("SyntaxError", "cannot delete None", Some(1))),
        ),
        (
            "if {x} > 1:\n    target = 1\nes{e:\n    target = 2",
            Some(("SyntaxError", "'{' was never closed", Some(3))),
        ),
        (
            "\"a'not=:.2f{w}\\x}\" r\"\"\"{f()=!x)  \"\"\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 13-14: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "fr\"a {f''\"'''= )\"\nF'\\n\n",
            Some((
                "SyntaxError",
                "unterminated f-string literal (detected at line 2)",
                Some(2),
            )),
        ),
        (
            "Rf\" {x=1!a}\"",
            Some((
                "SyntaxError",
                "f-string: expecting '!', or ':', or '}'",
                Some(1),
            )),
        ),
        (
            "f'{#c\n!} '",
            Some((
                "SyntaxError",
                "f-string: valid expression required before '!'",
                Some(2),
            )),
        ),
        (
            "f\"\"\"{(x if y{)!r=]\"\"\"",
            Some((
                "SyntaxError",
                "closing parenthesis ')' does not match opening parenthesis '{'",
                Some(1),
            )),
        ),
        (
            "f'''{x[0]:)-'''",
            Some((
                "SyntaxError",
                "f-string: expecting '}', or format specs",
                Some(1),
            )),
        ),
        (
            "f'{x!r z}'",
            Some(("SyntaxError", "f-string: expecting ':' or '}'", Some(1))),
        ),
        (
            "[Rf'{u'''\n!r}'",
            Some((
                "SyntaxError",
                "unterminated triple-quoted string literal (detected at line 2)",
                Some(1),
            )),
        ),
        (
            "f'{f\"\"\"\"\"\"!rr}- '",
            Some((
                "SyntaxError",
                "f-string: invalid conversion character 'rr': expected 's', 'r', or 'a'",
                Some(1),
            )),
        ),
        (
            "f'{lambda: 1}'",
            Some((
                "SyntaxError",
                "f-string: lambda expressions are not allowed without parentheses",
                Some(1),
            )),
        ),
        (
            "b'\\x1'",
            Some((
                "SyntaxError",
                "(value error) invalid \\x escape at position 0",
                Some(1),
            )),
        ),
        (
            "f'{x! r}'",
            Some((
                "SyntaxError",
                "f-string: conversion type must come right after the exclamanation mark",
                Some(1),
            )),
        ),
        (
            "f'-\\U0001F6\\00a'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-8: truncated \\UXXXXXXXX escape",
                Some(1),
            )),
        ),
        (
            "((((*y]}]}\n",
            Some((
                "SyntaxError",
                "closing parenthesis ']' does not match opening parenthesis '('",
                Some(1),
            )),
        ),
        (
            "'\\N{}'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-2: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "f\"- \\{:\"",
            Some((
                "SyntaxError",
                "f-string: valid expression required before ':'",
                Some(1),
            )),
        ),
        (
            "'''a\\N{'''",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-3: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "F\"\"\" \"\"\" + {a, b\n{1: *y if c else ",
            Some((
                "SyntaxError",
                "cannot use a starred expression in a dictionary value",
                Some(2),
            )),
        ),
        (
            "f\"a\\N \"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-2: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "f\"{({x]}) ()}!r ]",
            Some((
                "SyntaxError",
                "closing parenthesis ']' does not match opening parenthesis '{'",
                Some(1),
            )),
        ),
        (
            "f'-{None=!rr:]\n + f''''''",
            Some((
                "SyntaxError",
                "f-string: expecting '}', or format specs",
                Some(2),
            )),
        ),
        (
            "F\"{( )= !ä}\"",
            Some((
                "SyntaxError",
                "f-string: invalid conversion character 'ä': expected 's', 'r', or 'a'",
                Some(1),
            )),
        ),
        (
            "f'#\\u12'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-4: truncated \\uXXXX escape",
                Some(1),
            )),
        ),
        (
            "f'{(([])[)(! r}{not}'",
            Some((
                "SyntaxError",
                "closing parenthesis ')' does not match opening parenthesis '['",
                Some(1),
            )),
        ),
        (
            "f'{x:\\x}'",
            Some((
                "UnicodeDecodeError",
                "'unicodeescape' codec can't decode bytes in position 0-1: truncated \\xXX escape",
                None,
            )),
        ),
        (
            "u\"-\\x\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-2: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "b'ä'",
            Some((
                "SyntaxError",
                "bytes can only contain ASCII literal characters",
                Some(1),
            )),
        ),
        (
            "F\"\"\"a\"{1: {1: {1: *y:::\nx[x[[x=1 + f(f(f(f(rf''' \"''',,,\n",
            Some((
                "SyntaxError",
                "unterminated triple-quoted f-string literal (detected at line 2)",
                Some(1),
            )),
        ),
        (
            "Rf'''\\U11111111{#c\n)({a b}{)!x}\n",
            Some(("SyntaxError", "f-string: unmatched ')'", Some(2))),
        ),
        (
            "f'{x!}'",
            Some((
                "SyntaxError",
                "f-string: missing conversion character",
                Some(1),
            )),
        ),
        (
            "f' {\n=\\u12'",
            Some((
                "SyntaxError",
                "f-string: valid expression required before '='",
                Some(2),
            )),
        ),
        (
            "F\" {fr'''\\\n-'''=]\"\"",
            Some(("SyntaxError", "f-string: unmatched ']'", Some(2))),
        ),
        (
            "'{1e=!r :={x:{y}}}\\N{'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 17-19: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "f\"\"\"{lambda: 1= !s)-.rf'''\\U11111111",
            Some((
                "SyntaxError",
                "unterminated triple-quoted f-string literal (detected at line 1)",
                Some(1),
            )),
        ),
        (
            "rf'''\n={1: lambda: 0\n  [[[[lambda: 0,,,{{:::, ",
            Some((
                "SyntaxError",
                "f-string: expecting a valid expression after '{'",
                Some(3),
            )),
        ),
        (
            "f'''a\n.{1: {1: {1: {1: )])])]",
            Some((
                "SyntaxError",
                "f-string: expressions nested too deeply",
                Some(2),
            )),
        ),
        (
            "fr\"\"\"-\n [[[[x=1\n{1: {1: {1: {: 1 if c else f(f(r'''''']], ",
            Some((
                "SyntaxError",
                "f-string: expressions nested too deeply",
                Some(3),
            )),
        ),
        (
            "fr\"{x#c\n( = !x:>10!r}}\"",
            Some((
                "SyntaxError",
                "f-string: expecting '=', or '!', or ':', or '}'",
                Some(2),
            )),
        ),
        (
            "'\\U11111111'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-9: illegal Unicode character",
                Some(1),
            )),
        ),
        (
            "Rf'''{[\n)] for fR\"\"\"'\"\"\".\n)= :}'''",
            Some((
                "SyntaxError",
                "closing parenthesis ')' does not match opening parenthesis '[' on line 1",
                Some(2),
            )),
        ),
        (
            "F'\\{'''",
            Some((
                "SyntaxError",
                "unterminated triple-quoted string literal (detected at line 1)",
                Some(1),
            )),
        ),
        (
            "u'{(lambda x: x)=!=:>10}{rb\"\\Na\"\"=!r=:=}-'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 26-27: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "F\"\"\"}}'.{1: {1: {1: fR'{{\\x{...}'\nx[x[x[x[lambda: 0}} + ",
            Some((
                "SyntaxError",
                "f-string: expressions nested too deeply",
                Some(1),
            )),
        ),
        (
            "f\"\"\" {''=!x}\"\"\"",
            Some((
                "SyntaxError",
                "f-string: invalid conversion character 'x': expected 's', 'r', or 'a'",
                Some(1),
            )),
        ),
        (
            "r\"{rb\"-\"!s)\\N\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 3-4: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "f'''{x#c\n= !r }}a'''",
            Some((
                "SyntaxError",
                "f-string: single '}' is not allowed",
                Some(2),
            )),
        ),
        (
            "f\"{(*x).[]})!a}ä-> if ",
            Some(("SyntaxError", "cannot use starred expression here", Some(1))),
        ),
        (
            "fR'{[\n] = !rr-'",
            Some(("SyntaxError", "f-string: expecting ':' or '}'", Some(2))),
        ),
        (
            "b'''a{#c\n{[(x,)] = }'''f\"\"\"-{lambda x: x!r:=\\N{BEL} -\"\"\"",
            Some((
                "SyntaxError",
                "f-string: lambda expressions are not allowed without parentheses",
                Some(2),
            )),
        ),
        (
            "f\"\"\"\"\"\"\nf'''{+= !ä}a\" '''",
            Some((
                "SyntaxError",
                "f-string: expecting a valid expression after '{'",
                Some(2),
            )),
        ),
        (
            "f'{[[x for x in y] for {lambda x: x}] for {}}[!r=:!r}",
            Some(("SyntaxError", "cannot assign to set display", Some(1))),
        ),
        (
            "'\\x1'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-2: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "f'''{\n'''",
            Some(("SyntaxError", "f-string: expecting '}'", Some(2))),
        ),
        (
            "\"\\u#12\" fr\"\"\" \"\"\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-1: truncated \\uXXXX escape",
                Some(1),
            )),
        ),
        (
            "f\"\"\"'\\U000\\1F600\\x41\"\"\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-5: truncated \\UXXXXXXXX escape",
                Some(1),
            )),
        ),
        (
            "f['a\\{\\U11111111'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 3-12: illegal Unicode character",
                Some(1),
            )),
        ),
        (
            "f'\\\\a\\U1111111'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 3-11: truncated \\UXXXXXXXX escape",
                Some(1),
            )),
        ),
        (
            "f\"\\N{-\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-3: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "f(x=[1 + x[x[x[*y]]] + {{{{fr'''a\n]\n{a, b]}\n",
            Some(("SyntaxError", "f-string: unmatched ']'", Some(3))),
        ),
        (
            "[[a, b\n{x((x=1:::, f(f(Rf'{1 = !rr:\\x>10}'\n",
            Some((
                "SyntaxError",
                "invalid syntax. Maybe you meant '==' or ':=' instead of '='?",
                Some(2),
            )),
        ),
        (
            "u' \\N{foo}'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-7: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "f'''-\\N{\"'''",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-4: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "{{k: v, x[x[x[x[a, b:\n  f(k: v::, ",
            Some(("SyntaxError", "':' expected after dictionary key", Some(1))),
        ),
        (
            "Rf'{x#c\n = ! r:\\N{BEL}x}}a'",
            Some((
                "SyntaxError",
                "f-string: conversion type must come right after the exclamanation mark",
                Some(2),
            )),
        ),
        (
            "u\"\\N\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-1: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "b'''\\N{BEL}\\x4'''inmport ",
            Some((
                "SyntaxError",
                "(value error) invalid \\x escape at position 7",
                Some(1),
            )),
        ),
        (
            "'-\\8\\x' '''--'''",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 3-4: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "b'-' \nf'{x=1}'",
            Some((
                "SyntaxError",
                "f-string: expecting '!', or ':', or '}'",
                Some(2),
            )),
        ),
        (
            "rf'''\nf(f(f(a, b,,,{1: 1)]\n  ",
            Some((
                "SyntaxError",
                "unterminated triple-quoted f-string literal (detected at line 3)",
                Some(1),
            )),
        ),
        (
            "F''' \\U11111111'''fR\"{u''{f''!rr:=}\\{':{x:{y}}{x!r}-{x[0]=:{.2f}\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-10: illegal Unicode character",
                Some(1),
            )),
        ),
        (
            "\"\"\"\\U001F600\"\"\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-8: truncated \\UXXXXXXXX escape",
                Some(1),
            )),
        ),
        (
            "fR'''{(fR'''\\x'))[x if y else z!ä:{\n}{\"aä{f\"-\"[{=!=}\"= )'''",
            Some((
                "SyntaxError",
                "f-string: valid expression required before '}'",
                Some(2),
            )),
        ),
        (
            "f'-{rb\"\\\"a'\"= !r}{(f()((**x)))!ä:{x:{y}}>10}'",
            Some((
                "SyntaxError",
                "cannot use double starred expression here",
                Some(1),
            )),
        ),
        (
            "f\"{rf'\\\n-'=!ä}aa\"",
            Some((
                "SyntaxError",
                "f-string: invalid conversion character 'ä': expected 's', 'r', or 'a'",
                Some(2),
            )),
        ),
        (
            "F\" -\\x4\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 2-4: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "b\"\"\"-\"\"\"\nrf\"\"\"{(1[) = !r )\"",
            Some((
                "SyntaxError",
                "closing parenthesis ')' does not match opening parenthesis '['",
                Some(2),
            )),
        ),
        (
            "'''{1e ({[await x]}) = !s)''' + u'{x=1):}}\\u12'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 8-11: truncated \\uXXXX escape",
                Some(1),
            )),
        ),
        (
            "f'''\\N{foo}'''",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-6: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "F\"\"\"{(x.y) = !s:>10{x:{y}}]\\N{\"\"\"\nF'''",
            Some((
                "UnicodeDecodeError",
                "'unicodeescape' codec can't decode bytes in position 1-3: malformed \\N character escape",
                None,
            )),
        ),
        (
            "((((x=1\n  {{{x))f(f(f(f(\n{{1], ",
            Some((
                "SyntaxError",
                "closing parenthesis ')' does not match opening parenthesis '{'",
                Some(2),
            )),
        ),
        (
            "b'\\\n:\\x'",
            Some((
                "SyntaxError",
                "(value error) invalid \\x escape at position 3",
                Some(1),
            )),
        ),
        (
            "u\"{{\\N{BEL}\\U1111111\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 9-17: truncated \\UXXXXXXXX escape",
                Some(1),
            )),
        ),
        (
            "f' -\\N{foo}'\nf\"\"\"\"\"\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 2-8: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "\"{((x:=1))! r:\\N{BEL!}>10}\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 13-20: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "f\" {fR\"\\{\"[r'-\\N}}''(!rr}}\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 4-5: malformed \\N character escape",
                Some(1),
            )),
        ),
        (
            "f\"\"\"\"\"\" := name is2.5 ",
            Some((
                "SyntaxError",
                "cannot use assignment expressions with f-string expression",
                Some(1),
            )),
        ),
        (
            "u'''\\N{fo}{x if y else z!s:}''' **forandin ",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-5: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "f\"{x.y![ä]-\"\nfor ;if ",
            Some((
                "SyntaxError",
                "f-string: invalid conversion character",
                Some(1),
            )),
        ),
        (
            "F\"\\U0001F600\"\n[[1,,,\n[[[*y:\n  x[x[x[rf\"-{not= !r=:)\")) + ",
            Some((
                "SyntaxError",
                "closing parenthesis ')' does not match opening parenthesis '{'",
                Some(4),
            )),
        ),
        (
            "'\\N{{[f\"\"\"\"\"\"}])!r}{a b!s}'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-12: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "Rf'''-\"'''\n'''''\\U11111111'''",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 2-11: illegal Unicode character",
                Some(2),
            )),
        ),
        (
            "f'''\\U0001F600{[{[#c\n]{}]= !='''",
            Some((
                "SyntaxError",
                "closing parenthesis ']' does not match opening parenthesis '{' on line 1",
                Some(2),
            )),
        ),
        (
            "f\"\"\"\nf(f(f{(a for a in b]]]], f(f(f(a, b))))))",
            Some((
                "SyntaxError",
                "closing parenthesis ']' does not match opening parenthesis '('",
                Some(2),
            )),
        ),
        (
            "f'''\n[[*y}}\n{{{1))) + {1: {1: a, b,,, + ",
            Some(("SyntaxError", "f-string: unmatched ')'", Some(3))),
        ),
        (
            "b'{(yield))!rr)\\x4'",
            Some((
                "SyntaxError",
                "(value error) invalid \\x escape at position 13",
                Some(1),
            )),
        ),
        (
            "\"\"\"{[([(1_000)])]= !r :!r\\x}\\u12\"\"\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 22-23: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "fr'''a{({[x for x in y]} \n)!rr}'''\"\"\"\"\"\"",
            Some((
                "SyntaxError",
                "f-string: invalid conversion character 'rr': expected 's', 'r', or 'a'",
                Some(2),
            )),
        ),
        (
            "f'''a\\\n{x#c\n!=}'''",
            Some((
                "SyntaxError",
                "f-string: expecting '=', or '!', or ':', or '}'",
                Some(3),
            )),
        ),
        (
            "f\"\"\" \\N{=!=:}!r>1}}\"\"\"",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-8: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "f'{r\"\\x\"=}'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 2-3: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "Rf'''\\{F'''\"a\\u12''', (x:=1)]{!x:}''' f''''''",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 2-5: truncated \\uXXXX escape",
                Some(1),
            )),
        ),
        (
            "'\"\\x4' + 2.5   1 -> ",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 1-3: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "[a]: int",
            Some((
                "SyntaxError",
                "only single target (not list) can be annotated",
                Some(1),
            )),
        ),
        (
            "f'{x!z}'",
            Some((
                "SyntaxError",
                "f-string: invalid conversion character 'z': expected 's', 'r', or 'a'",
                Some(1),
            )),
        ),
        (
            "f'{x:{y=}}'",
            Some(("ValueError", "field 'value' is required for Constant", None)),
        ),
        (
            "x = 1\n  y = 2",
            Some(("IndentationError", "unexpected indent", Some(2))),
        ),
        (
            "if x:\n\ty\n        z",
            Some((
                "TabError",
                "inconsistent use of tabs and spaces in indentation",
                Some(3),
            )),
        ),
        (
            "x = 0777",
            Some((
                "SyntaxError",
                "leading zeros in decimal integer literals are not permitted; use an 0o prefix for octal integers",
                Some(1),
            )),
        ),
        (
            "'ä\\x'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 10-11: truncated \\xXX escape",
                Some(1),
            )),
        ),
        (
            "'\\N{latinsmalllettera}'",
            Some((
                "SyntaxError",
                "(unicode error) 'unicodeescape' codec can't decode bytes in position 0-20: unknown Unicode character name",
                Some(1),
            )),
        ),
        (
            "'a' b'b'",
            Some((
                "SyntaxError",
                "cannot mix bytes and nonbytes literals",
                Some(1),
            )),
        ),
        (
            "a\0b",
            Some((
                "SyntaxError",
                "source code string cannot contain null bytes",
                None,
            )),
        ),
        (
            "f() = 1",
            Some((
                "SyntaxError",
                "cannot assign to function call here. Maybe you meant '==' instead of '='?",
                Some(1),
            )),
        ),
        (
            "del f()",
            Some(("SyntaxError", "cannot delete function call", Some(1))),
        ),
        (
            "x + 1 += 2",
            Some((
                "SyntaxError",
                "'expression' is an illegal expression for augmented assignment",
                Some(1),
            )),
        ),
        (
            "(a, f()) = 1",
            Some(("SyntaxError", "cannot assign to function call", Some(1))),
        ),
        (
            "f(x for x in y, 1)",
            Some((
                "SyntaxError",
                "Generator expression must be parenthesized",
                Some(1),
            )),
        ),
        (
            "f(a=1, b)",
            Some((
                "SyntaxError",
                "positional argument follows keyword argument",
                Some(1),
            )),
        ),
        (
            "f(**k, a)",
            Some((
                "SyntaxError",
                "positional argument follows keyword argument unpacking",
                Some(1),
            )),
        ),
        (
            "print 'x'",
            Some((
                "SyntaxError",
                "Missing parentheses in call to 'print'. Did you mean print(...)?",
                Some(1),
            )),
        ),
        (
            "if x:\npass",
            Some((
                "IndentationError",
                "expected an indented block after 'if' statement on line 1",
                Some(2),
            )),
        ),
        (
            "def f(x=1, y): pass",
            Some((
                "SyntaxError",
                "parameter without a default follows parameter with a default",
                Some(1),
            )),
        ),
        (
            "class A:",
            Some((
                "IndentationError",
                "expected an indented block after class definition on line 1",
                Some(1),
            )),
        ),
    ]);
}

#[test]
fn starred_expression_in_an_fstring_parses() {
    // `f'{*x}'` is accepted by the 3.12 grammar (`fstring_replacement_field`
    // takes `star_expressions`).
    check(&[
        ("f'{*x}'", None),
        ("f'{*x, *y}'", None),
        ("f'{x}-{*y}'", None),
    ]);
}

#[test]
fn parser_stack_overflows_at_cpythons_depth() {
    let overflow = Some((
        "MemoryError",
        "Parser stack overflowed - Python source too complex to parse",
        None,
    ));
    let minus = |n| format!("{}1", "-".repeat(n));
    let lambdas = |n| format!("{}1", "lambda:".repeat(n));
    // A name is one level shallower than a number in the rules below `not`.
    let nots = |n, atom| format!("{}{atom}", "not ".repeat(n));
    check(&[
        (&minus(5968), None),
        (&minus(5969), overflow),
        (&lambdas(2984), None),
        (&lambdas(2985), overflow),
        (&nots(5969, "x"), None),
        (&nots(5970, "x"), overflow),
        (&nots(5968, "1"), None),
        (&nots(5969, "1"), overflow),
    ]);
}

#[test]
fn null_bytes_have_no_location() {
    let e = python_syntax_error("a\0b").expect("rejected");
    assert_eq!(e.class, "SyntaxError");
    assert_eq!(e.lineno, None);
    assert_eq!(e.str(), "source code string cannot contain null bytes");
}

#[test]
fn huge_decimal_literals_exceed_the_digit_limit() {
    let digits = "1".repeat(4301);
    check(&[
        (&"1".repeat(4300), None),
        (
            &digits,
            Some((
                "SyntaxError",
                "Exceeds the limit (4300 digits) for integer string conversion: value has 4301 \
                 digits; use sys.set_int_max_str_digits() to increase the limit - Consider \
                 hexadecimal for huge integer literals to avoid decimal conversion limits.",
                Some(1),
            )),
        ),
        (&format!("0x{}", "f".repeat(5000)), None),
    ]);
}

#[test]
fn format_spec_and_nested_debug_errors_escape_as_cpython_raises_them() {
    check(&[
        (
            "f'{x:\\x}'",
            Some((
                "UnicodeDecodeError",
                "'unicodeescape' codec can't decode bytes in position 0-1: truncated \\xXX escape",
                None,
            )),
        ),
        (
            "f'{x:{y=}}'",
            Some(("ValueError", "field 'value' is required for Constant", None)),
        ),
    ]);
    let e = parse_error("f'{x:{y=}}'").expect("rejected");
    assert_eq!(e.kind, ErrKind::Value);
}

#[test]
fn async_and_await_are_keywords() {
    check(&[
        ("async def f(): await x", None),
        ("x = await y", None),
        (
            "async = 1",
            Some(("SyntaxError", "invalid syntax", Some(1))),
        ),
        (
            "await = 1",
            Some(("SyntaxError", "invalid syntax", Some(1))),
        ),
    ]);
}

#[test]
fn str_omits_a_missing_location() {
    let e = python_syntax_error("name +").expect("rejected");
    assert_eq!(e.str(), "invalid syntax (<unknown>, line 1)");
}

#[test]
fn identifier_characters_match_cpython_3_12() {
    // Outcomes of CPython 3.12.3 (Unicode 15.0) `compile()` for each character
    // at the start (`c = 1`) and after an `a` (`ac = 1`). The Unicode 15.1
    // additions (U+2EBF0, U+2EE5D, U+31EF, U+2FFC, U+2FFF) are unassigned in
    // 3.12, so they are non-printable errors.
    check(&[
        // Continue-only characters: `XID_Continue` but not `XID_Start`.
        (
            "\u{b7} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{b7}' (U+00B7)",
                Some(1),
            )),
        ),
        ("a\u{b7} = 1", None),
        (
            "\u{387} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{387}' (U+0387)",
                Some(1),
            )),
        ),
        ("a\u{387} = 1", None),
        (
            "\u{1369} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{1369}' (U+1369)",
                Some(1),
            )),
        ),
        ("a\u{1369} = 1", None),
        (
            "\u{203f} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{203f}' (U+203F)",
                Some(1),
            )),
        ),
        ("a\u{203f} = 1", None),
        (
            "\u{fe4f} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{fe4f}' (U+FE4F)",
                Some(1),
            )),
        ),
        ("a\u{fe4f} = 1", None),
        (
            "\u{ff3f} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{ff3f}' (U+FF3F)",
                Some(1),
            )),
        ),
        ("a\u{ff3f} = 1", None),
        // Neither start nor continue, though NFKC maps them to identifier
        // characters: the raw character is checked, before normalisation.
        (
            "\u{2f00} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{2f00}' (U+2F00)",
                Some(1),
            )),
        ),
        (
            "a\u{2f00} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{2f00}' (U+2F00)",
                Some(1),
            )),
        ),
        (
            "\u{e33} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{e33}' (U+0E33)",
                Some(1),
            )),
        ),
        ("a\u{e33} = 1", None),
        // Characters that are identifiers, including ones NFKC changes.
        ("\u{fb01} = 1", None),
        ("\u{2160} = 1", None),
        ("\u{ff41} = 1", None),
        ("\u{1d413} = 1", None),
        ("\u{2126} = 1", None),
        ("\u{aa} = 1", None),
        ("\u{4e00} = 1", None),
        // Not identifier characters at all.
        (
            "\u{b2} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{b2}' (U+00B2)",
                Some(1),
            )),
        ),
        (
            "\u{37a} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{37a}' (U+037A)",
                Some(1),
            )),
        ),
        (
            "\u{309b} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{309b}' (U+309B)",
                Some(1),
            )),
        ),
        (
            "\u{1f600} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{1f600}' (U+1F600)",
                Some(1),
            )),
        ),
        (
            "a\u{d7} = 1",
            Some((
                "SyntaxError",
                "invalid character '\u{d7}' (U+00D7)",
                Some(1),
            )),
        ),
        // Unicode 15.1 additions are unassigned in CPython 3.12.
        (
            "\u{2ebf0} = 1",
            Some((
                "SyntaxError",
                "invalid non-printable character U+2EBF0",
                Some(1),
            )),
        ),
        (
            "a\u{2ebf0} = 1",
            Some((
                "SyntaxError",
                "invalid non-printable character U+2EBF0",
                Some(1),
            )),
        ),
        (
            "\u{2ee5d} = 1",
            Some((
                "SyntaxError",
                "invalid non-printable character U+2EE5D",
                Some(1),
            )),
        ),
        (
            "\u{31ef} = 1",
            Some((
                "SyntaxError",
                "invalid non-printable character U+31EF",
                Some(1),
            )),
        ),
        (
            "\u{2ffc} = 1",
            Some((
                "SyntaxError",
                "invalid non-printable character U+2FFC",
                Some(1),
            )),
        ),
        (
            "\u{2fff} = 1",
            Some((
                "SyntaxError",
                "invalid non-printable character U+2FFF",
                Some(1),
            )),
        ),
    ]);
}
