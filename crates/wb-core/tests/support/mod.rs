use std::path::{Path, PathBuf};

pub const PRIVATE_FIXTURES: &str = "GAW_FFIX_FIXTURES";

pub fn fixture(key: &str) -> PathBuf {
    let manifest = std::env::var_os(PRIVATE_FIXTURES)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("Set {PRIVATE_FIXTURES} to a local fixture manifest to run private FFIX tests"));
    let bytes = std::fs::read(&manifest)
        .unwrap_or_else(|error| panic!("Read fixture manifest {}: {error}", manifest.display()));
    let entries: serde_json::Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("Parse fixture manifest {}: {error}", manifest.display()));
    let value = entries[key]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("Fixture manifest {} needs a path for {key}", manifest.display()));
    let path = manifest.parent().unwrap_or(Path::new("")).join(value);
    let metadata = path.metadata()
        .unwrap_or_else(|error| panic!("Read fixture {key} at {}: {error}", path.display()));
    assert!(if key == "zidane_parts" { metadata.is_dir() } else { metadata.is_file() },
        "Wrong path type for fixture {key}: {}", path.display());
    path
}
