//! Reading a TOML document from a file or stdin, and writing one back to the
//! file it came from.

use std::fs::{File, OpenOptions};
use std::io::prelude::*;
use std::io::{BufReader, ErrorKind};
use std::path::Path;

use tempfile::NamedTempFile;
use toml_edit::DocumentMut;

use crate::errors::TomatoError;

/// Read the toml file and parse it. Respond with an error that gets propagated up
/// if the file is not valid toml.
pub(crate) fn parse_file(maybepath: Option<&String>) -> Result<DocumentMut, TomatoError> {
    let mut data = String::new();
    if let Some(ref fpath) = maybepath {
        let file = File::open(fpath)?;
        let mut reader = BufReader::new(file);
        reader.read_to_string(&mut data)?;
    } else {
        let mut reader = BufReader::new(std::io::stdin());
        reader.read_to_string(&mut data)?;
    }

    Ok(data.parse::<DocumentMut>()?)
}

/// Write the document back to the file it was read from, optionally keeping a copy
/// of the previous version at `<fpath>.bak`.
///
/// The file is replaced in one step: the new contents go to a temporary file beside
/// it, which is then renamed over it. A crash or a full disk partway through leaves
/// the original intact, and anything reading the file sees the old version or the
/// new one, never a truncated mix.
pub(crate) fn write_file(toml: &DocumentMut, fpath: &str, backup: bool) -> Result<(), TomatoError> {
    if backup {
        std::fs::copy(fpath, format!("{}.bak", fpath))?;
    }

    // Follow symlinks first. The file to replace is the one the path leads to, so
    // a symlinked config file stays a symlink.
    let target = std::fs::canonicalize(fpath)?;
    // Renaming needs write permission on the directory, not the file, so check the
    // file ourselves: a read-only file should stay unmodified.
    OpenOptions::new().write(true).open(&target)?;

    let contents = toml.to_string();
    match replace_file(&target, &contents) {
        // No permission to create or rename a file in this directory, though the
        // file itself is writable. Overwriting in place is not atomic, but it is
        // the only write this directory allows.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Ok(std::fs::write(&target, contents)?),
        other => Ok(other?),
    }
}

/// Replace `target` with a new file holding `contents`, keeping its permissions.
fn replace_file(target: &Path, contents: &str) -> std::io::Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| std::io::Error::other("the file to write has no parent directory"))?;

    // The temporary file must be in the same directory: a rename is only atomic
    // within one filesystem. It is removed when dropped if we fail before the rename.
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(contents.as_bytes())?;
    temp.as_file()
        .set_permissions(std::fs::metadata(target)?.permissions())?;
    temp.as_file().sync_all()?;
    temp.persist(target).map_err(|e| e.error)?;
    Ok(())
}
