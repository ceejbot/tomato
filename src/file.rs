//! Reading a TOML document from a file or stdin, and writing one back to the
//! file it came from.

use std::fs::{File, Metadata, OpenOptions};
use std::io::prelude::*;
use std::io::{BufReader, ErrorKind, IsTerminal};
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
            Some(path) => File::open(path)
                .and_then(|file| BufReader::new(file).read_to_string(&mut text))
                .map_err(failed_to("read", path))?,
            None => {
                let stdin = std::io::stdin();
                // Nobody types a document at a prompt. A terminal here means the
                // file argument was forgotten, and reading would wait forever.
                if stdin.is_terminal() {
                    return Err(TomatoError::NoInput);
                }
                BufReader::new(stdin).read_to_string(&mut text)?
            }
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
    pub(crate) fn changed(&self, doc: &DocumentMut) -> Result<Option<String>, TomatoError> {
        let rendered = doc.to_string();
        let as_read = self.parse().ok().map(|untouched| untouched.to_string());
        if as_read.as_deref() == Some(rendered.as_str()) {
            return Ok(None);
        }
        // An edit can build something the parser will not take back: a key path
        // a hundred segments deep nests inline tables past its recursion limit.
        // Writing that would leave a file no later command could open.
        if let Err(unreadable) = rendered.parse::<DocumentMut>() {
            return Err(TomatoError::UnreadableResult {
                reason: unreadable.message().to_string(),
            });
        }
        Ok(Some(self.in_the_style_read(rendered)))
    }

    /// All of `doc` as text: what was read, byte for byte, when `doc` is still
    /// that document.
    pub(crate) fn render(&self, doc: &DocumentMut) -> Result<String, TomatoError> {
        Ok(self.changed(doc)?.unwrap_or_else(|| self.text.clone()))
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
            rendered = with_crlf_line_endings(&rendered);
        }
        if body.len() != self.text.len() {
            rendered.insert(0, BYTE_ORDER_MARK);
        }
        rendered
    }
}

/// `rendered`, a valid TOML document, with each of its line endings written as
/// CRLF. A newline inside a string is part of a value, not a line ending, and
/// is left exactly as it is: changing it would change the value.
fn with_crlf_line_endings(rendered: &str) -> String {
    let mut out = String::with_capacity(rendered.len() + rendered.len() / 16);
    let mut rest = rendered;
    while let Some(next) = rest.chars().next() {
        let taken = match next {
            // A comment runs to the end of its line, and a quote inside one
            // starts nothing.
            '#' => {
                let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
                let comment = line.strip_suffix('\r').unwrap_or(line);
                out.push_str(comment);
                comment.len()
            }
            '"' | '\'' => {
                let literal = &rest[..string_literal_len(rest, next)];
                out.push_str(literal);
                literal.len()
            }
            '\r' if rest[1..].starts_with('\n') => {
                out.push_str("\r\n");
                2
            }
            '\n' => {
                out.push_str("\r\n");
                1
            }
            other => {
                out.push(other);
                other.len_utf8()
            }
        };
        rest = &rest[taken..];
    }
    out
}

/// The length in bytes of the string literal that `text` starts with, quotes
/// included. `quote` is its first character.
fn string_literal_len(text: &str, quote: char) -> usize {
    // Double-quoted strings have backslash escapes; single-quoted ones do not.
    let escapes = quote == '"';
    let multi_line = text.chars().take(3).filter(|c| *c == quote).count() == 3;
    let mut at = if multi_line { 3 } else { 1 };
    while let Some(next) = text[at..].chars().next() {
        if escapes && next == '\\' {
            // Skip the escaped character, which may be a quote.
            at += 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8);
        } else if next == quote {
            if !multi_line {
                return at + 1;
            }
            // Up to two quotes may sit directly against the closing three, as
            // content. So a run of three or more ends the string at its end.
            let run = text[at..].chars().take_while(|c| *c == quote).count();
            at += run;
            if run >= 3 {
                return at;
            }
        } else {
            at += next.len_utf8();
        }
    }
    text.len()
}

/// Replace the contents of the file at `fpath`, optionally keeping a copy of the
/// previous version at `<fpath>.bak`.
///
/// When it can be done without changing anything else about the file, the file is
/// replaced in one step: the new contents go to a temporary file beside it, which
/// is then renamed over it. A crash or a full disk partway through leaves the
/// original intact, and anything reading the file sees the old version or the new
/// one, never a truncated mix.
///
/// When it cannot, the new contents are written over the old ones. That write is
/// not atomic, but the file stays the file it was.
pub(crate) fn write_file(fpath: &str, contents: &str, backup: bool) -> Result<(), TomatoError> {
    // Follow symlinks first. The file to replace is the one the path leads to, so
    // a symlinked config file stays a symlink.
    let target = std::fs::canonicalize(fpath).map_err(failed_to("write", fpath))?;
    // Renaming needs write permission on the directory, not the file, so check the
    // file ourselves: a read-only file should stay unmodified.
    OpenOptions::new()
        .write(true)
        .open(&target)
        .map_err(failed_to("write", fpath))?;

    // Only now, when the write is known to be allowed, give up the last backup.
    if backup {
        std::fs::copy(fpath, format!("{}.bak", fpath)).map_err(failed_to("back up", fpath))?;
    }

    let replaced = match replace_file(&target, contents) {
        // No permission to create or rename a file in this directory, though the
        // file itself is writable.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => false,
        other => other.map_err(failed_to("write", fpath))?,
    };
    if !replaced {
        std::fs::write(&target, contents).map_err(failed_to("write", fpath))?;
    }
    Ok(())
}

/// An error that says which file could not be read or written. The operating
/// system's own message names the problem and leaves out the path.
fn failed_to<'a>(action: &'static str, path: &'a str) -> impl FnOnce(std::io::Error) -> TomatoError + 'a {
    move |cause| TomatoError::File {
        action,
        path: path.to_string(),
        cause,
    }
}

/// Replace `target` with a new file holding `contents`, if a new file can stand
/// in for the old one. Returns false, with `target` untouched, if it cannot.
///
/// Renaming a new file over `target` gives the path a new inode, and a new inode
/// has only what is put on it. Whatever the old one had that the new one cannot
/// be given would be lost without a word, so in that case the answer is no.
fn replace_file(target: &Path, contents: &str) -> std::io::Result<bool> {
    let dir = target
        .parent()
        .ok_or_else(|| std::io::Error::other("the file to write has no parent directory"))?;
    let original = std::fs::metadata(target)?;

    // Any other name for this file would go on naming the old contents.
    if has_other_links(&original) {
        return Ok(false);
    }

    // The temporary file must be in the same directory: a rename is only atomic
    // within one filesystem. It is removed when dropped if we fail before the rename.
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(contents.as_bytes())?;
    // A new file belongs to whoever made it: under `sudo` that is root, and its
    // group may be the directory's instead of the file's. Ownership goes first,
    // because changing it can clear permission bits.
    if !give_owner_of(&original, temp.as_file()) || !give_attributes_of(target, temp.as_file()) {
        return Ok(false);
    }
    temp.as_file().set_permissions(original.permissions())?;
    temp.as_file().sync_all()?;
    temp.persist(target).map_err(|e| e.error)?;
    Ok(true)
}

#[cfg(unix)]
fn has_other_links(file: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.nlink() > 1
}

#[cfg(not(unix))]
fn has_other_links(_file: &Metadata) -> bool {
    false
}

/// Give `temp` the owner and group of `original`. False if that is not allowed:
/// only root can give a file away, and a group can only be one the caller is in.
#[cfg(unix)]
fn give_owner_of(original: &Metadata, temp: &File) -> bool {
    use std::os::unix::fs::{MetadataExt, fchown};

    let Ok(new) = temp.metadata() else {
        return false;
    };
    if (new.uid(), new.gid()) == (original.uid(), original.gid()) {
        return true;
    }
    fchown(temp, Some(original.uid()), Some(original.gid())).is_ok()
}

#[cfg(not(unix))]
fn give_owner_of(_original: &Metadata, _temp: &File) -> bool {
    true
}

/// Copy the extended attributes of the file at `target` onto `temp`. False if
/// any of them cannot be copied.
#[cfg(unix)]
fn give_attributes_of(target: &Path, temp: &File) -> bool {
    use xattr::FileExt;

    let names = match xattr::list(target) {
        Ok(names) => names,
        // A filesystem without extended attributes has none to lose.
        Err(e) if e.kind() == ErrorKind::Unsupported => return true,
        Err(_) => return false,
    };
    for name in names {
        let Ok(Some(value)) = xattr::get(target, &name) else {
            return false;
        };
        // The system labels every new file with some attributes of its own, and
        // may refuse to let anyone else set them. One that already matches is done.
        let already = temp.get_xattr(&name).ok().flatten();
        if already.as_deref() != Some(value.as_slice()) && temp.set_xattr(&name, &value).is_err() {
            return false;
        }
    }
    true
}

#[cfg(not(unix))]
fn give_attributes_of(_target: &Path, _temp: &File) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_goes_on_line_endings_and_not_into_strings() {
        // (document with unix line endings, the same document with CRLF)
        let cases = [
            ("a = 1\nb = 2\n", "a = 1\r\nb = 2\r\n"),
            // Already CRLF: nothing doubles.
            ("a = 1\r\nb = 2\n", "a = 1\r\nb = 2\r\n"),
            // A newline inside a multi-line string is data.
            (
                "s = \"\"\"one\ntwo\"\"\"\nb = 2\n",
                "s = \"\"\"one\ntwo\"\"\"\r\nb = 2\r\n",
            ),
            ("s = '''one\ntwo'''\nb = 2\n", "s = '''one\ntwo'''\r\nb = 2\r\n"),
            // So is a CRLF that was already in one.
            ("s = \"\"\"one\r\ntwo\"\"\"\n", "s = \"\"\"one\r\ntwo\"\"\"\r\n"),
            // Quotes inside a multi-line string do not end it: an escaped one,
            // a pair, and up to two against the closing three.
            (
                "s = \"\"\"a\\\"\"\"\nb\"\"\nc\"\"\"\"\"\nk = 1\n",
                "s = \"\"\"a\\\"\"\"\nb\"\"\nc\"\"\"\"\"\r\nk = 1\r\n",
            ),
            // A quote in a comment starts nothing, and a `#` in a string is not a comment.
            ("a = 1 # it's \"fine\nb = 2\n", "a = 1 # it's \"fine\r\nb = 2\r\n"),
            (
                "a = \"# not a comment\"\nb = 'it\\'\n",
                "a = \"# not a comment\"\r\nb = 'it\\'\r\n",
            ),
            // Quoted keys are strings too.
            (
                "\"a # b\" = 1\n'c' = \"x\\\"y\"\n",
                "\"a # b\" = 1\r\n'c' = \"x\\\"y\"\r\n",
            ),
            ("[t] # header\nk = \"é\"\n", "[t] # header\r\nk = \"é\"\r\n"),
        ];
        for (unix, crlf) in cases {
            let before = unix
                .parse::<DocumentMut>()
                .unwrap_or_else(|e| panic!("test case is not valid toml: {e}\n{unix}"));
            assert_eq!(with_crlf_line_endings(unix), crlf, "{unix:?}");
            // The point of the exercise: the document still says the same thing.
            let after = crlf.parse::<DocumentMut>().expect("still valid toml");
            assert_eq!(
                crate::json::format_json(after.as_item()),
                crate::json::format_json(before.as_item())
            );
            // Converting what is already converted changes nothing.
            assert_eq!(with_crlf_line_endings(crlf), crlf, "{crlf:?}");
        }
    }
}
