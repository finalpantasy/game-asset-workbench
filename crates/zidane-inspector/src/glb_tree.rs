use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub struct ScanError {
    pub path: String,
    pub error: String,
    #[serde(skip)]
    pub relative: PathBuf,
}

// Windows junctions can point outside the tree even when their file type is a directory.
fn linked_directory(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

pub(crate) fn relative_name(path: &Path, root: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    if relative.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        relative.display().to_string()
    }
}

pub(crate) fn record_error(
    errors: &mut Vec<ScanError>,
    path: &Path,
    root: &Path,
    error: impl ToString,
) {
    errors.push(ScanError {
        path: relative_name(path, root),
        error: error.to_string(),
        relative: path.strip_prefix(root).unwrap_or(path).into(),
    });
}

pub fn scan(root: &Path, flat: bool) -> (Vec<PathBuf>, Vec<ScanError>) {
    let mut dirs = vec![root.to_owned()];
    let mut paths = Vec::new();
    let mut errors = Vec::new();
    while let Some(dir) = dirs.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                record_error(&mut errors, &dir, root, e);
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    record_error(&mut errors, &dir, root, e);
                    continue;
                }
            };
            let path = entry.path();
            match entry.metadata() {
                Ok(meta) if meta.is_dir() && !flat && !linked_directory(&meta) => dirs.push(path),
                Ok(meta)
                    if meta.is_file()
                        && path
                            .extension()
                            .is_some_and(|s| s.eq_ignore_ascii_case("glb")) =>
                {
                    paths.push(path)
                }
                Ok(_) => (),
                Err(e) => record_error(&mut errors, &path, root, e),
            }
        }
    }
    paths.sort();
    errors.sort_by(|a, b| a.path.cmp(&b.path).then(a.error.cmp(&b.error)));
    (paths, errors)
}
