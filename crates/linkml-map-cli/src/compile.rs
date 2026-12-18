//! `linkml-tr-rs compile`: upstream `cli.py::compile` (L555-590) and the two compilers it can
//! reach, `compiler/python_compiler.py` (`PythonCompiler`) and `compiler/markdown_compiler.py`
//! (`MarkdownCompiler`, a `J2BasedCompiler` over `templates/markdown.j2`).
//!
//! Upstream renders both with Jinja2; this port renders the same templates with MiniJinja,
//! set up to print values as Jinja2 does (see [`py_formatter`]). The Python compiler's template
//! is `CD_TEMPLATE` (python_compiler.py L12-70), copied below; `markdown.j2` is vendored in
//! `src/templates/` (Apache-2.0, see the `NOTICE` there).
//!
//! `compiler/graphviz_compiler.py` and `compiler/sql_compiler.py` are not reachable from the
//! CLI (any `--target` but `python` and `markdown` is `NotImplementedError`), so they are not
//! ported.

use std::path::Path;

use anyhow::Result;
use linkml_map_core::datamodel::TransformationSpecification;
use linkml_map_core::pyfmt::py_repr_str;
use linkml_map_core::schema::SchemaProvider;
use minijinja::value::{Serde, Value, ValueKind};
use minijinja::{AutoEscape, Environment, Error, Output, State};
use serde_json::{Map, Value as Json};

/// The `compile` options (upstream's click options).
#[derive(Debug, Clone, Default)]
pub struct CompileOptions {
    /// `-T/--transformer-specification` (repeatable).
    pub spec_files: Vec<String>,
    /// `-s/--schema`: the source schema.
    pub schema: Option<String>,
    /// `--target` (default `python`).
    pub target: String,
}

/// `cli.py::compile` up to `dump_output`: the compiled text.
///
/// # Errors
/// What upstream raises, in its order: `SchemaView(None)` without `-s`, a schema file that
/// cannot be read, an unknown `--target` (`NotImplementedError`), a spec that cannot be loaded,
/// a derived specification that cannot be built, and a failure while rendering.
pub fn run_compile(opts: &CompileOptions) -> Result<String> {
    // PARITY: `SchemaView(schema)` (cli.py L575) runs first and reads the schema file.
    let Some(schema) = opts.schema.as_deref() else {
        anyhow::bail!("AttributeError: 'NoneType' object has no attribute 'name'");
    };
    let schema = Path::new(schema);
    linkml_map_pipeline::check_schema_file(schema)?;
    // PARITY: the compiler is chosen (cli.py L577-583) before the specs are loaded.
    let markdown = match opts.target.as_str() {
        "python" => false,
        "markdown" => true,
        other => anyhow::bail!("NotImplementedError: Compiler {other} not implemented"),
    };
    let (derived, source) =
        linkml_map_pipeline::load_derived_specification(&opts.spec_files, schema)?;
    if markdown {
        compile_markdown(&derived)
    } else {
        compile_python(&derived, &source)
    }
}

// ── Rendering ────────────────────────────────────────────────────────────────

/// `python_compiler.py` `CD_TEMPLATE`, verbatim. Upstream builds it with `jinja2.Template`, so
/// the default environment: no autoescaping, and the final newline of the source dropped.
const CD_TEMPLATE: &str = r#"
{% macro gen_slot_derivation_value(sd, var) -%}
{%- if sd.range -%}
derive_{{ sd.range }}({{ var }})
{%- else -%}
{%- if var is not none -%}
{{ var }}
{%- else -%}
None
{%- endif -%}
{%- endif -%}
{%- endmacro %}
{% macro gen_slot_derivation(sd, force_singlevalued=False) -%}
{%- if not force_singlevalued and sd.populated_from and induced_slots[sd.populated_from].multivalued -%}
 [ {{ gen_slot_derivation_value(sd, "x") }} for x in {{ gen_slot_derivation(sd, force_singlevalued=True) }} ]
{%- else -%}
 {%- if sd.populated_from -%}
  source_object.{{ sd.populated_from }}
 {%- elif sd.expr -%}
  {%- if '\n' in sd.expr -%}
 gen_{{ sd.name }}(source_object)
  {%- elif '{' in sd.expr and '}' in sd.expr -%}
  {{ sd.expr|replace('{', '')|replace('}', '') }}
  {%- else -%}
  {{ sd.expr }}
  {%- endif -%}
 {%- else -%}
  None
 {%- endif -%}
{%- endif -%}
{%- endmacro %}
{% macro gen_slot_derivation_defs(sd) -%}
{% if sd.expr and '\n' in sd.expr %}

    def gen_{{ sd.name }}(src):
        target = None
   {%- for line in sd.expr.split('\n') %}
        {{ line }}
   {%- endfor -%}
        return target
{% endif %}
{%- endmacro %}
def derive_{{ cd.name }}(
        source_object: {{ source_module }}.{{ cd.populated_from }}
    ) -> {{ target_module }}.{{ cd.name }}:
    # assign slots
{%- for slot in source_slots %}
    {{ slot.name }} = source_object.{{ slot.name }}
{%- endfor %}
{%-  for sd in cd.slot_derivations.values() if not sd.hide -%}
    {{  gen_slot_derivation_defs(sd) }}
{%-  endfor %}

    return tgt.{{ cd.name }}(
        {%- for sd in cd.slot_derivations.values() if not sd.hide %}
        {{ sd.name }}={{ gen_slot_derivation(sd) }},
        {%- endfor %}
    )
"#;

/// `templates/markdown.j2`, vendored unchanged.
const MARKDOWN_TEMPLATE: &str = include_str!("templates/markdown.j2");

/// A MiniJinja environment that behaves as Jinja2's for these templates: Python's methods on
/// strings and dicts (`.values()`, `.split()`), values printed as Python's `str` does, and
/// markupsafe's escaping where the template autoescapes.
fn environment(autoescape: bool) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_unknown_method_callback(minijinja_contrib::pycompat::unknown_method_callback);
    env.set_auto_escape_callback(move |_| {
        if autoescape {
            AutoEscape::Html
        } else {
            AutoEscape::None
        }
    });
    env.set_formatter(py_formatter);
    env
}

/// Print a value as Jinja2 does: `str(value)`, an undefined value as nothing, and with
/// autoescaping markupsafe's `escape` of a value that is not already markup.
fn py_formatter(out: &mut Output, state: &mut State, value: &Value) -> Result<(), Error> {
    let text = match value.kind() {
        ValueKind::Undefined => return Ok(()),
        ValueKind::None => "None".to_owned(),
        ValueKind::Bool if value.is_true() => "True".to_owned(),
        ValueKind::Bool => "False".to_owned(),
        _ => value.to_string(),
    };
    let escape = matches!(state.auto_escape(), AutoEscape::Html) && !value.is_safe();
    let written = if escape {
        out.write_str(&markupsafe_escape(&text))
    } else {
        out.write_str(&text)
    };
    written.map_err(Error::from)
}

/// markupsafe's `escape`: `&`, `<`, `>`, `"` and `'` as entities.
fn markupsafe_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A rendering failure, as the last line of upstream's traceback. Only the `UndefinedError`s
/// below can occur for a specification upstream loads; anything else is MiniJinja's own text.
fn render_error(e: &Error) -> anyhow::Error {
    anyhow::anyhow!("jinja2.exceptions.TemplateError: {e}")
}

/// A field and its pydantic default.
type FieldDefault = (&'static str, fn() -> Json);

/// The fields of `model` the templates read, with pydantic's defaults where the datamodel
/// leaves them out (an unset optional field is `None`, a list or dict field is empty).
fn pydantic_view(json: &mut Json, model: &str) {
    let Json::Object(map) = json else {
        return;
    };
    let defaults: &[FieldDefault] = match model {
        "TransformationSpecification" => &[
            ("title", || Json::Null),
            ("class_derivations", || Json::Array(Vec::new())),
            ("enum_derivations", || Json::Object(Map::new())),
        ],
        "ClassDerivation" => &[
            ("populated_from", || Json::Null),
            ("slot_derivations", || Json::Object(Map::new())),
        ],
        "SlotDerivation" => &[
            ("populated_from", || Json::Null),
            ("expr", || Json::Null),
            ("range", || Json::Null),
            ("hide", || Json::Null),
        ],
        "EnumDerivation" => &[("permissible_value_derivations", || Json::Object(Map::new()))],
        "PermissibleValueDerivation" => &[
            ("populated_from", || Json::Array(Vec::new())),
            ("hide", || Json::Null),
        ],
        _ => &[],
    };
    for (field, default) in defaults {
        map.entry(*field).or_insert_with(default);
    }
    let nested: &[(&str, &str)] = match model {
        "TransformationSpecification" => &[
            ("class_derivations", "ClassDerivation"),
            ("enum_derivations", "EnumDerivation"),
        ],
        "ClassDerivation" => &[("slot_derivations", "SlotDerivation")],
        "EnumDerivation" => &[(
            "permissible_value_derivations",
            "PermissibleValueDerivation",
        )],
        _ => &[],
    };
    for (field, inner) in nested {
        match map.get_mut(*field) {
            Some(Json::Array(items)) => items.iter_mut().for_each(|i| pydantic_view(i, inner)),
            Some(Json::Object(items)) => items.values_mut().for_each(|i| pydantic_view(i, inner)),
            _ => {}
        }
    }
}

/// The derived specification as the templates see the pydantic model.
fn spec_view(spec: &TransformationSpecification) -> Json {
    let mut json = serde_json::to_value(spec).unwrap_or(Json::Null);
    pydantic_view(&mut json, "TransformationSpecification");
    json
}

/// `MarkdownCompiler.compile`: `markdown.j2` rendered with `spec` (an autoescaping
/// `Environment`, j2_based_compiler.py L29-37).
fn compile_markdown(spec: &TransformationSpecification) -> Result<String> {
    let env = environment(true);
    let template = env
        .template_from_str(MARKDOWN_TEMPLATE)
        .map_err(|e| render_error(&e))?;
    template
        .render(minijinja::context! { spec => Value::from(Serde(spec_view(spec))) })
        .map_err(|e| render_error(&e))
}

/// `PythonCompiler.compile`: the header (no source or target module is set, so only
/// `NULL = None`), then `CD_TEMPLATE` rendered for each class derivation whose source class
/// (its `populated_from`, else its name) is in the schema.
fn compile_python(spec: &TransformationSpecification, sv: &dyn SchemaProvider) -> Result<String> {
    let env = environment(false);
    let template = env
        .template_from_str(CD_TEMPLATE)
        .map_err(|e| render_error(&e))?;
    let classes = sv.all_class_names();
    let view = spec_view(spec);
    let views = view
        .get("class_derivations")
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = String::from("\nNULL = None\n\n");
    for (cd, cd_view) in spec.class_derivations.iter().flatten().zip(views) {
        let populated_from = cd
            .populated_from
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or(&cd.name);
        if !classes.iter().any(|c| c == populated_from) {
            continue;
        }
        let slots = sv
            .induced_slots(populated_from)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        // PARITY: `induced_slots[sd.populated_from].multivalued` (CD_TEMPLATE L25) reads a
        // dict; a `populated_from` that names no induced slot is Jinja2's `Undefined`, and
        // reading an attribute of it raises.
        if let Some(missing) = cd
            .slot_derivations
            .iter()
            .flat_map(|sds| sds.values())
            .filter(|sd| sd.hide != Some(true))
            .filter_map(|sd| sd.populated_from.as_deref().filter(|p| !p.is_empty()))
            .find(|pf| !slots.iter().any(|s| s.name == *pf))
        {
            anyhow::bail!(
                "jinja2.exceptions.UndefinedError: 'dict object' has no attribute {}",
                py_repr_str(missing)
            );
        }
        let induced: Map<String, Json> = slots
            .iter()
            .map(|s| {
                let mut slot = Map::new();
                slot.insert("name".into(), Json::String(s.name.clone()));
                slot.insert("multivalued".into(), Json::Bool(s.multivalued));
                (s.name.clone(), Json::Object(slot))
            })
            .collect();
        let source_slots: Vec<Json> = slots
            .iter()
            .map(|s| serde_json::json!({ "name": s.name, "multivalued": s.multivalued }))
            .collect();
        let rendered = template
            .render(minijinja::context! {
                cd => Value::from(Serde(cd_view)),
                source_module => "src",
                target_module => "tgt",
                induced_slots => Value::from(Serde(induced)),
                source_slots => Value::from(Serde(source_slots)),
            })
            .map_err(|e| render_error(&e))?;
        out.push_str(&rendered);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatter_prints_values_as_jinja2() {
        let env = environment(false);
        let out = env
            .render_str(
                "{{ a }}|{{ b }}|{{ c }}|{{ d }}|{{ e }}",
                minijinja::context! { a => (), b => true, c => false, d => "x<y" },
            )
            .unwrap();
        assert_eq!(out, "None|True|False|x<y|");
        let env = environment(true);
        let out = env
            .render_str("{{ a }}", minijinja::context! { a => "a&b<c>\"d'" })
            .unwrap();
        assert_eq!(out, "a&amp;b&lt;c&gt;&#34;d&#39;");
    }

    #[test]
    fn pycompat_methods_are_available() {
        let env = environment(false);
        let out = env
            .render_str(
                "{% for v in m.values() %}{{ v }};{% endfor %}{% for l in s.split('\\n') %}[{{ l }}]{% endfor %}",
                minijinja::context! { m => Value::from(Serde(serde_json::json!({"a": 1, "b": 2}))), s => "x\ny" },
            )
            .unwrap();
        assert_eq!(out, "1;2;[x][y]");
    }
}
