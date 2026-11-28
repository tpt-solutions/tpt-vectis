// SPDX-License-Identifier: MIT OR Apache-2.0
//! Importer trait. Format handling lives in importers, not in the core (DESIGN.md, section 5.1).

use std::fmt;

/// An importer failed to process its input.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("import failed for `{path}`: {reason}")]
pub struct ImportError {
    /// Source path that failed.
    pub path: String,
    /// Why it failed.
    pub reason: String,
}

/// Turns raw source bytes into a runtime-ready form.
pub trait Importer: Send + Sync {
    /// Unique importer name, recorded in build nodes.
    fn name(&self) -> &str;

    /// Whether this importer handles files with the given lowercase extension (without the dot).
    fn accepts(&self, extension: &str) -> bool;

    /// Convert `bytes` from `path`. Must be deterministic: the same input must give the same output.
    fn import(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError>;
}

/// Identity importer for formats that need no conversion. Each extension is listed explicitly.
#[derive(Debug, Clone)]
pub struct RawImporter {
    name: String,
    extensions: Vec<String>,
}

impl RawImporter {
    /// Create an identity importer for the given lowercase extensions.
    pub fn new(name: impl Into<String>, extensions: &[&str]) -> Self {
        Self {
            name: name.into(),
            extensions: extensions
                .iter()
                .map(|e| (*e).to_ascii_lowercase())
                .collect(),
        }
    }
}

impl Importer for RawImporter {
    fn name(&self) -> &str {
        &self.name
    }

    fn accepts(&self, extension: &str) -> bool {
        self.extensions.iter().any(|e| e == extension)
    }

    fn import(&self, _path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
        Ok(bytes.to_vec())
    }
}

/// Error returned when two importers would share a name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("an importer named `{0}` is already registered")]
pub struct DuplicateImporter(pub String);

/// The set of importers available to a build, searched in registration order.
#[derive(Default)]
pub struct ImporterRegistry {
    importers: Vec<Box<dyn Importer>>,
}

impl fmt::Debug for ImporterRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.names()).finish()
    }
}

impl ImporterRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an importer. Names must be unique.
    pub fn register(&mut self, importer: Box<dyn Importer>) -> Result<(), DuplicateImporter> {
        if self.importers.iter().any(|i| i.name() == importer.name()) {
            return Err(DuplicateImporter(importer.name().to_owned()));
        }
        self.importers.push(importer);
        Ok(())
    }

    /// The first importer that accepts `path`'s extension. Matching is case-insensitive.
    pub fn find(&self, path: &str) -> Option<&dyn Importer> {
        let ext = std::path::Path::new(path)
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase();
        self.importers
            .iter()
            .find(|i| i.accepts(&ext))
            .map(AsRef::as_ref)
    }

    /// Names of all registered importers, in order.
    pub fn names(&self) -> Vec<&str> {
        self.importers.iter().map(|i| i.name()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_extension_case_insensitively() {
        let mut reg = ImporterRegistry::new();
        reg.register(Box::new(RawImporter::new("raw", &["png", "txt"])))
            .unwrap();
        assert_eq!(reg.find("art/Rock.PNG").unwrap().name(), "raw");
        assert!(reg.find("art/model.gltf").is_none());
        assert!(reg.find("no_extension").is_none());
    }

    #[test]
    fn duplicate_names_are_rejected() {
        let mut reg = ImporterRegistry::new();
        reg.register(Box::new(RawImporter::new("raw", &["a"])))
            .unwrap();
        assert_eq!(
            reg.register(Box::new(RawImporter::new("raw", &["b"]))),
            Err(DuplicateImporter("raw".into()))
        );
    }
}
