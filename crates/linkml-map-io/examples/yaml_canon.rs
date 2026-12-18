//! Scratch differential harness: load each file given and print a canonical form.
use linkml_map_core::pyfmt::py_float_repr;
use linkml_map_core::pyyaml::LoadError;
use linkml_map_core::value::Value;

fn s(out: &mut String, t: &str) {
    out.push('"');
    for c in t.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut u = [0u16; 2];
                for x in c.encode_utf16(&mut u) {
                    out.push_str(&format!("\\u{x:04x}"));
                }
            }
        }
    }
    out.push('"');
}
fn canon(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::BigInt(n) => out.push_str(&n.to_string()),
        Value::Complex(z) => out.push_str(&linkml_map_core::pynum::complex::repr(**z)),
        Value::Float(f) => out.push_str(&py_float_repr(*f)),
        Value::Decimal(d) => out.push_str(&d.to_sci_string()),
        Value::Temporal(t) => {
            out.push('D');
            s(out, &t.to_string())
        }
        Value::Str(x) => s(out, x),
        // Never loaded from YAML.
        Value::Proxy(p) => s(out, &p.python_str_lossy()),
        Value::Opaque(o) => s(out, &o.str_lossy()),
        Value::List(l) => {
            out.push('[');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canon(out, x)
            }
            out.push(']')
        }
        Value::Map(m) => {
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                s(out, k);
                out.push(':');
                canon(out, x)
            }
            out.push('}')
        }
        // The loader builds none of these; spelled out for completeness.
        Value::Tuple(l) => {
            out.push('T');
            canon(out, &Value::List(l.clone()))
        }
        Value::Set(set) => {
            out.push('S');
            canon(out, &Value::List(set.to_vec()))
        }
        Value::Dict(d) => {
            out.push('M');
            for (k, x) in d.iter() {
                canon(out, k);
                out.push(':');
                canon(out, x);
                out.push(',');
            }
        }
    }
}
fn main() {
    for p in std::env::args().skip(1) {
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(_) => {
                println!("ERR_READ");
                continue;
            }
        };
        // `yaml.safe_load_all(open(p))`: marks name the path as given.
        let messages = std::env::var_os("YAML_CANON_MESSAGES").is_some();
        // `YAML_CANON_STR`: `yaml.safe_load_all(open(p).read())`, a `str` (`<unicode string>`,
        // marks with snippets).
        let loaded = if std::env::var_os("YAML_CANON_STR").is_some() {
            linkml_map_io::yaml_load::safe_load_all(&text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            linkml_map_io::yaml_load::safe_load_all_file(&text, &p)
        };
        match loaded {
            Ok(docs) => {
                let mut out = String::new();
                for (i, d) in docs.iter().enumerate() {
                    if i > 0 {
                        out.push_str(" || ");
                    }
                    canon(&mut out, d);
                }
                if docs.is_empty() {
                    out.push_str("null");
                }
                println!("{out}");
            }
            Err(LoadError::Yaml(m)) if messages => {
                let mut out = String::from("ERR_YAML ");
                s(&mut out, &m);
                println!("{out}");
            }
            Err(LoadError::Value(m)) if messages => {
                let mut out = String::from("ERR_VALUE ");
                s(&mut out, &m);
                println!("{out}");
            }
            Err(LoadError::Yaml(_)) => println!("ERR_YAML"),
            Err(LoadError::Value(_)) => println!("ERR_VALUE"),
        }
    }
}
