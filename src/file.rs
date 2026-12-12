//! Reading a TOML document from a file or stdin, and writing one back to the
//! file it came from.

use std::fs::{File, OpenOptions};
use std::io::prelude::*;
use std::io::{BufReader, ErrorKind};
use std::path::Path;

use tempfile::NamedTempFile;
use toml_edit::DocumentMut;

use crate::errors::TomatoError;

/// A document as it was read, before anything was done to it.
pub(crate) struct Source {
    text: String,
}

impl Source {
    /// Read all of the file at `path`, or all of stdin when there is no path.
    pub(crate) fn read(path: Option<&str>) -> Result<Self, TomatoError> {
        let mut text = String::new();
        match path {
            Some(path) => BufReader::new(File::open(path)?).read_to_string(&mut text)?,
            None => BufReader::new(std::io::stdin()).read_to_string(&mut text)?,
        };
        Ok(Source { text })
    }

    /// Parse what was read. Responds with an error that gets propagated up if
    /// it is not valid toml.
    pub(crate) fn parse(&self) -> Result<DocumentMut, TomatoError> {
        Ok(self.text.parse::<DocumentMut>()?)
    }

    /// The text to write out for `doc`, or `None` when `doc` is still the
    /// document that was read.
    ///
    /// The comparison is between two renderings, not against the text that was
    /// read: `toml_edit` does not reproduce every input byte for byte, and a
    /// command that changed nothing should write nothing.
    pub(crate) fn changed(&self, doc: &DocumentMut) -> Option<String> {
        let rendered = doc.to_string();
        let as_read = self.parse().ok().map(|untouched| untouched.to_string());
        (as_read.as_deref() != Some(rendered.as_str())).then(|| self.in_the_style_read(rendered))
    }

    /// All of `doc` as text: what was read, byte for byte, when `doc` is still
    /// that document.
    pub(crate) fn render(&self, doc: &DocumentMut) -> String {
        self.changed(doc).unwrap_or_else(|| self.text.clone())
    }

    /// Put back the things about the text that `toml_edit` does not keep: it
    /// drops a byte-order mark, writes `\n` for every line ending, and ends the
    /// last line whether or not it was ended before.
    fn in_the_style_read(&self, mut rendered: String) -> String {
        const BYTE_ORDER_MARK: char = '\u{feff}';
        let body = self.text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(&self.text);

        if !body.is_empty() && !body.ends_with('\n') && rendered.ends_with('\n') {
            rendered.pop();
        }
        // A file with both kinds of line ending gets the kind it has more of.
        let crlf = body.matches("\r\n").count();
        let lf = body.matches('\n').count() - crlf;
        if crlf > lf {
            rendered = rendered.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        if body.len() != self.text.len() {
            rendered.insert(0, BYTE_ORDER_MARK);
        }
        rendered
    }
}

/// Replace the contents of the file at `fpath`, optionally keeping a copy of the
/// previous version at `<fpath>.bak`.
///
/// The file is replaced in one step: the new contents go to a temporary file beside
/// it, which is then renamed over it. A crash or a full disk partway through leaves
/// the original intact, and anything reading the file sees the old version or the
/// new one, never a truncated mix.
pub(crate) fn write_file(fpath: &str, contents: &str, backup: bool) -> Result<(), TomatoError> {
    // Follow symlinks first. The file to replace is the one the path leads to, so
    // a symlinked config file stays a symlink.
    let target = std::fs::canonicalize(fpath)?;
    // Renaming needs write permission on the directory, not the file, so check the
    // file ourselves: a read-only file should stay unmodified.
    OpenOptions::new().write(true).open(&target)?;

    // Only now, when the write is known to be allowed, give up the last backup.
    if backup {
        std::fs::copy(fpath, format!("{}.bak", fpath))?;
    }

    match replace_file(&target, contents) {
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
