//! Scratch differential harness: print what linkml-runtime's schema loader
//! (`yaml.load(StringIO(text), DupCheckYamlLoader)`) raises for each file given, one JSON
//! string per line (`null` when it loads). See `tests/input_e2e/yaml_fuzz/README.md`.
fn main() {
    for p in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let name = p.rsplit('/').next().unwrap_or(&p);
        let out = linkml_map_schemaview::schema_yaml_error(&text, name);
        println!("{}", serde_json::to_string(&out).unwrap());
    }
}
