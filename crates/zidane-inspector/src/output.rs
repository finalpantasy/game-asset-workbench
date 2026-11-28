use std::io::{self, Read, Write};
use std::path::Path;

pub fn check_new(out: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(out) {
        Ok(_) => Err(format!("{} already exists; choose a new path", out.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", out.display())),
    }
}

/// Publish the complete byte stream under a new name, including when two jobs race.
pub fn write_new(out: &Path, reader: impl Read, length: u64) -> Result<(), String> {
    create_new(out, |file| {
        let copied = io::copy(&mut reader.take(length), file).map_err(|e| e.to_string())?;
        if copied != length {
            return Err(format!("expected {length} bytes, read {copied}"));
        }
        Ok(())
    })
}

pub fn create_new(
    out: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<(), String>,
) -> Result<(), String> {
    check_new(out)?;
    publish(out, write, false)
}

pub fn replace(out: &Path, bytes: &[u8]) -> Result<(), String> {
    publish(out, |file| file.write_all(bytes).map_err(|e| e.to_string()), true)
}

fn publish(
    out: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<(), String>,
    replace: bool,
) -> Result<(), String> {
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let write_err = |e: io::Error| format!("{}: {e}", out.display());
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(write_err)?;
    write(staged.as_file_mut()).map_err(|e| format!("{}: {e}", out.display()))?;
    staged.flush().map_err(write_err)?;
    if replace {
        staged.persist(out)
    } else {
        staged.persist_noclobber(out)
    }.map_err(|e| write_err(e.error))?;
    Ok(())
}
