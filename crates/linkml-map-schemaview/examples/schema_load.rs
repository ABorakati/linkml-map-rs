//! Load schema files as linkml-runtime's `YAMLLoader` does, one JSON line per file and
//! `rawloader` setting: `{"file", "rawloader", "error"}` or `{"file", "rawloader", "schema"}`
//! (see `tests/differential/schema_load_fuzz.py`).

fn main() {
    for path in std::env::args().skip(1) {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                println!("{}", serde_json::json!({"file": path, "io": e.to_string()}));
                continue;
            }
        };
        let name = path.rsplit('/').next().unwrap_or(&path);
        for rawloader in [false, true] {
            let line = match linkml_map_schemaview::load_schema_canonical(&text, name, rawloader) {
                Ok(schema) => {
                    serde_json::json!({"file": path, "rawloader": rawloader, "schema": schema})
                }
                Err(error) => {
                    serde_json::json!({"file": path, "rawloader": rawloader, "error": error})
                }
            };
            println!("{line}");
        }
    }
}
