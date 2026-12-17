//! Table matching for the streaming driver.
//!
//! Port of the lookup half of upstream `loaders/data_loaders.py::DataLoader`:
//! which table a `class_derivation` reads, and which file holds it. Parsing the
//! files stays with `linkml-map-io`; this type only answers "is there data for
//! this table, and where".
//!
//! - **Single-file mode** (`base_path` is a file): the file holds exactly one
//!   table, named by `identifier` (`--source-type`) or, failing that, the file
//!   stem. [`DataLoader::contains`] is true only for that name.
//! - **Directory mode**: a table is the file whose name stem equals the table
//!   name, found by trying the extensions in [`DataLoader::EXTENSIONS`] in order
//!   (and then `.jsonl`, with [`DataLoader::with_jsonl_tables`]).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

/// Resolves `populated_from` table names to data files.
#[derive(Debug, Clone)]
pub struct DataLoader {
    base_path: PathBuf,
    /// Single-file mode only: the source class the file's rows belong to.
    identifier: String,
    /// Whether a `.jsonl` file is a table too (`--rust-extensions`).
    jsonl_tables: bool,
}

impl DataLoader {
    /// Extensions searched for a table file, in order of preference: upstream's
    /// `_find_file` (`data_loaders.py` L311) and `get_available_identifiers` (L393).
    pub const EXTENSIONS: [&'static str; 5] = ["tsv", "csv", "yaml", "yml", "json"];

    /// The extension [`Self::with_jsonl_tables`] adds, after [`Self::EXTENSIONS`], so it
    /// never shadows a table upstream would have found.
    pub const JSONL_EXTENSION: &'static str = "jsonl";

    /// Open `base_path`, a data file or a directory of tables.
    ///
    /// `identifier` is single-file mode only: the source class the file's rows
    /// belong to, defaulting to the file stem (upstream `DataLoader.__init__`).
    ///
    /// # Errors
    /// `Path not found: …` when `base_path` does not exist, as upstream's
    /// `FileNotFoundError`.
    pub fn new(base_path: impl Into<PathBuf>, identifier: Option<&str>) -> Result<Self> {
        let base_path = base_path.into();
        if !base_path.exists() {
            anyhow::bail!("Path not found: {}", base_path.display());
        }
        let identifier = identifier.map(str::to_owned).unwrap_or_else(|| {
            base_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        Ok(Self {
            base_path,
            identifier,
            jsonl_tables: false,
        })
    }

    /// With `enabled` (`--rust-extensions`), a `.jsonl` file in the directory is a table
    /// too, found after every extension upstream tries.
    ///
    /// PARITY: upstream has no JSONL loader, so by default a `.jsonl` file is neither found
    /// nor listed as available (`data_loaders.py` L311, L393).
    #[must_use]
    pub fn with_jsonl_tables(mut self, enabled: bool) -> Self {
        self.jsonl_tables = enabled;
        self
    }

    /// The extensions this loader reads, in order of preference.
    fn extensions(&self) -> impl Iterator<Item = &'static str> {
        Self::EXTENSIONS
            .into_iter()
            .chain(self.jsonl_tables.then_some(Self::JSONL_EXTENSION))
    }

    /// Whether the loader is configured for single-file mode.
    pub fn is_single_file(&self) -> bool {
        self.base_path.is_file()
    }

    /// Single-file mode: the table the file holds.
    pub fn identifier(&self) -> &str {
        &self.identifier
    }

    /// Whether data exists for `identifier` (upstream `__contains__`).
    pub fn contains(&self, identifier: &str) -> bool {
        if self.is_single_file() {
            return identifier == self.identifier;
        }
        self.find_file(identifier).is_some()
    }

    /// The data file for `identifier`: the file itself in single-file mode when
    /// the name matches, else the directory file found by stem. `None` when
    /// there is none. Upstream `__getitem__` / `get_path`.
    pub fn find(&self, identifier: &str) -> Option<PathBuf> {
        if self.is_single_file() {
            return (identifier == self.identifier).then(|| self.base_path.clone());
        }
        self.find_file(identifier)
    }

    /// Upstream `_find_file`: `<dir>/<identifier>.<ext>` for the first extension
    /// that exists. Matching is case-sensitive on the extension, as upstream's.
    fn find_file(&self, identifier: &str) -> Option<PathBuf> {
        self.extensions()
            .map(|ext| self.base_path.join(format!("{identifier}.{ext}")))
            .find(|path| path.is_file())
    }

    /// Sorted, de-duplicated stems of the supported files in the directory
    /// (upstream `get_available_identifiers`). Empty in single-file mode. The
    /// extension test is case-insensitive, as upstream's `suffix.lower()`.
    ///
    /// # Errors
    /// The directory cannot be read.
    pub fn get_available_identifiers(&self) -> Result<Vec<String>> {
        if self.is_single_file() {
            return Ok(Vec::new());
        }
        let mut names = BTreeSet::new();
        for entry in std::fs::read_dir(&self.base_path)
            .with_context(|| format!("reading source directory {}", self.base_path.display()))?
        {
            let path = entry
                .with_context(|| format!("reading entry in {}", self.base_path.display()))?
                .path();
            if self.is_supported_extension(&path)
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                names.insert(stem.to_owned());
            }
        }
        Ok(names.into_iter().collect())
    }

    /// What the loader has, for the "No input data" message: the single file's
    /// identifier, or the directory's available identifiers.
    ///
    /// # Errors
    /// The directory cannot be read.
    pub fn describe_available(&self) -> Result<Vec<String>> {
        if self.is_single_file() {
            Ok(vec![self.identifier.clone()])
        } else {
            self.get_available_identifiers()
        }
    }
}

impl DataLoader {
    fn is_supported_extension(&self, path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            let e = e.to_ascii_lowercase();
            self.extensions().any(|ext| ext == e)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_with(files: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for f in files {
            std::fs::write(tmp.path().join(f), "").unwrap();
        }
        tmp
    }

    /// `test_data_loaders.py` single-file mode: the identifier defaults to the
    /// stem, `--source-type` overrides it, and only that name is contained.
    #[test]
    fn single_file_identifier_is_the_stem_or_the_override() {
        let tmp = dir_with(&["people.tsv"]);
        let file = tmp.path().join("people.tsv");
        let loader = DataLoader::new(&file, None).unwrap();
        assert!(loader.is_single_file());
        assert!(loader.contains("people") && !loader.contains("Person"));
        assert_eq!(loader.find("people"), Some(file.clone()));
        assert_eq!(loader.find("Person"), None);
        assert_eq!(loader.describe_available().unwrap(), ["people"]);

        let loader = DataLoader::new(&file, Some("Person")).unwrap();
        assert!(loader.contains("Person") && !loader.contains("people"));
        assert_eq!(loader.find("Person"), Some(file));
    }

    /// `_find_file`: `.tsv` beats `.csv` beats `.yaml` …; unknown extensions and
    /// differently-cased extensions are not tables.
    #[test]
    fn directory_prefers_extensions_in_upstream_order() {
        let tmp = dir_with(&[
            "A.json", "A.yaml", "A.csv", "B.txt", "C.TSV", "D.jsonl", "D.json",
        ]);
        let loader = DataLoader::new(tmp.path(), None).unwrap();
        assert!(!loader.is_single_file());
        assert_eq!(loader.find("A"), Some(tmp.path().join("A.csv")));
        assert_eq!(loader.find("D"), Some(tmp.path().join("D.json")));
        assert!(!loader.contains("B"), "unsupported extension");
        assert!(!loader.contains("C"), "extension match is case-sensitive");
        assert!(!loader.contains("nope"));
    }

    /// `get_available_identifiers`: sorted, de-duplicated stems of supported
    /// files; the extension test ignores case (so `C.TSV` is listed, not found).
    #[test]
    fn available_identifiers_are_sorted_stems() {
        let tmp = dir_with(&["b.tsv", "a.csv", "a.json", "c.TSV", "x.txt"]);
        let loader = DataLoader::new(tmp.path(), None).unwrap();
        assert_eq!(loader.get_available_identifiers().unwrap(), ["a", "b", "c"]);
    }

    /// Upstream has no JSONL loader: a `.jsonl` file is neither found nor listed, unless
    /// the port's extensions are on, when it is found after every upstream extension.
    #[test]
    fn jsonl_tables_only_with_the_extensions() {
        let tmp = dir_with(&["E.jsonl", "D.jsonl", "D.json", "F.JSONL"]);
        let loader = DataLoader::new(tmp.path(), None).unwrap();
        assert!(!loader.contains("E"));
        assert_eq!(loader.find("D"), Some(tmp.path().join("D.json")));
        assert_eq!(loader.get_available_identifiers().unwrap(), ["D"]);

        let loader = loader.with_jsonl_tables(true);
        assert_eq!(loader.find("E"), Some(tmp.path().join("E.jsonl")));
        assert_eq!(loader.find("D"), Some(tmp.path().join("D.json")));
        assert!(!loader.contains("F"), "extension match is case-sensitive");
        assert_eq!(loader.get_available_identifiers().unwrap(), ["D", "E", "F"]);
    }

    #[test]
    fn missing_path_is_reported_like_upstream() {
        let err = DataLoader::new("/definitely/not/here.tsv", None).unwrap_err();
        assert_eq!(err.to_string(), "Path not found: /definitely/not/here.tsv");
    }
}
