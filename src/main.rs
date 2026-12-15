use std::io::{ErrorKind, Write};
use std::str::FromStr;

use clap::builder::Styles;
use clap::builder::styling::AnsiColor;
use clap::{Parser, Subcommand};
use clap_complete::{Shell, generate};
use toml_edit::{DocumentMut, Item, Value};

use crate::errors::TomatoError;
use crate::file::{Source, write_file};
use crate::format::{Format, format_item, format_keys};
use crate::ops::{append_value, get_key, list_keys, remove_key, set_key};
use crate::parser::Keyspec;

mod bash;
mod decor;
mod errors;
mod file;
mod format;
mod json;
mod ops;
mod parser;

#[derive(Parser, Debug)]
#[clap(name = "🍅 tomato", version, styles = v3_styles(), max_term_width=100)]
/// A command-line tool to get and set values in toml files while preserving comments and
/// formatting.
///
/// Keys are written using `.` to separate path segments. You can use `array[idx]` syntax to index
/// into arrays if you want to. For example, to get the name of the current crate you're working on,
/// you'd run `tomato get package.name Cargo.toml`.
///
/// By default tomato emits data in a form suitable for immediate use in bash scripts if they are
/// primitive values: strings are unquoted, for instance. If you want to use more complex data
/// types, consider one of the other output formats.
///
/// To read from stdin instead of a file, omit the file argument. Operating on stdin changes
/// the behavior of set, rm, and append somewhat, under the assumption that you are using this
/// tool in a shell script. If you read from stdin, normal output (the old value) is suppressed.
/// Instead the modified file is written to stdout in json if you requested json, toml otherwise.
/// The 'bash' format option is ignored.
struct Args {
    /// How to format the output: json, toml, bash, or raw
    #[clap(short, long, global = true, value_enum, ignore_case = true, default_value_t = Format::Raw)]
    format: Format,
    /// Back up the file to `<filepath>.bak` if we write a new version. This option
    /// is ignored when we're operating on stdin.
    #[clap(long, short, global = true)]
    backup: bool,
    #[clap(subcommand)]
    cmd: Command,
}

#[derive(Clone, Debug, Subcommand)]
enum Command {
    /// Get the value of a key from the given file
    #[clap(display_order = 1)]
    Get {
        /// The key to look for. Use dots as path separators.
        #[clap(allow_negative_numbers = true)]
        key: String,
        /// The toml file to read from. Omit to read from stdin.
        file: Option<String>,
    },
    /// Set a key to the given value, returning the previous value if one existed.
    #[clap(display_order = 2)]
    Set {
        /// The key to set a value for. Use dots as path separators.
        #[clap(allow_negative_numbers = true)]
        key: String,
        /// The new value. What TOML reads as a boolean, a number, a date or time, an array, or
        /// an inline table is written as one. Anything else is a string, and so is anything
        /// in quotes: `'"true"'` and `'"[]"'` are strings.
        #[clap(allow_negative_numbers = true)]
        value: TomlVal,
        /// The toml file to read from. Omit to read from stdin. If you read from stdin,
        /// the normal output of the old value is suppressed. Instead the modified file is written
        /// to stdout in json if you requested json, toml otherwise.
        file: Option<String>,
    },
    /// Delete a key from the given file, returning the previous value if one existed
    #[clap(aliases = &["del", "delete", "delet", "forget", "regret", "remove", "unset", "yank", "yeet"], display_order=3)]
    Rm {
        /// The key to remove from the file. Use dots as path separators.
        #[clap(allow_negative_numbers = true)]
        key: String,
        /// The toml file to read from. Omit to read from stdin. If you read from stdin,
        /// the normal output of the old value is suppressed. Instead the modified file is written
        /// to stdout in json if you requested json, toml otherwise.
        file: Option<String>,
    },
    /// Append the given value to an array, returning the previous array if one existed.
    #[clap(display_order = 4)]
    Append {
        /// The full key path of the array you want to append to.
        #[clap(allow_negative_numbers = true)]
        key: String,
        /// The value to append to the array. Typed the same way as for `set`.
        #[clap(allow_negative_numbers = true)]
        value: TomlVal,
        /// The toml file to modify. Omit to read from stdin.
        file: Option<String>,
    },
    /// Exit with status 0 if the key exists in the input file and 1 if it does not.
    ///
    /// Nothing is printed for either answer. If the question cannot be answered,
    /// because the file is missing or is not valid toml or the key is malformed,
    /// the error is reported and the status is 2.
    #[clap(display_order = 5)]
    Exists {
        /// The key to check the existence of.
        #[clap(allow_negative_numbers = true)]
        key: String,
        /// The toml file to read from. Omit to read from stdin.
        file: Option<String>,
    },
    /// List all keys at a given path, if the value type has sub-keys.
    #[clap(display_order = 6)]
    Keys {
        /// The key to list subkeys for.
        #[clap(allow_negative_numbers = true)]
        key: String,
        /// The toml file to read from. Omit to read from stdin.
        file: Option<String>,
    },
    /// Generate completions for the named shell.
    Completions {
        #[clap(value_enum)]
        shell: Shell,
    },
}

// A wrapper around toml_edit values, so that clap can turn a command-line
// argument into one: `true` into a boolean and `"true"` into a string, `[]`
// into an array and `"[]"` into a string.
#[derive(Debug, Clone)]
struct TomlVal {
    inner: Value,
}

impl FromStr for TomlVal {
    type Err = TomatoError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // A matching pair of surrounding quotes needs at least two characters; a lone
        // `"` or `'` is not a quoted-empty-string, it's a literal one-character value.
        // Guarding on the length keeps the `s[1..s.len() - 1]` slice below from panicking.
        let is_quoted = |q: char| s.len() >= 2 && s.starts_with(q) && s.ends_with(q);
        let inner = if is_quoted('"') || is_quoted('\'') {
            // Extract quoted string content
            let content = &s[1..s.len() - 1];
            content.into()
        } else {
            toml_value(s).unwrap_or_else(|| s.into())
        };

        Ok(TomlVal { inner })
    }
}

/// The value that TOML itself reads `s` as, if it reads it as one: a boolean, a
/// number, a date or time, an array, or an inline table.
///
/// TOML's grammar decides, not Rust's: Rust's number parsers accept `02134`, `.5`,
/// `infinity`, and `1e400`, none of which is a TOML number, and re-rendering what
/// they return turns `3.10` into `3.1`. The parsed value keeps the text it came
/// from, so the file gets the value as it was typed, spacing inside an array
/// included.
fn toml_value(s: &str) -> Option<Value> {
    // The value parser allows whitespace around a value. An argument that has any
    // was quoted on purpose, and stays a string.
    if s != s.trim() {
        return None;
    }
    match s.parse::<Value>() {
        // TOML writes a string in quotes, and an argument in quotes never gets
        // here: the caller takes the quotes off and keeps the rest as it is.
        Ok(Value::String(_)) | Err(_) => None,
        Ok(value) => Some(value),
    }
}

fn v3_styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::Yellow.on_default())
        .usage(AnsiColor::Green.on_default())
        .literal(AnsiColor::Green.on_default())
        .placeholder(AnsiColor::Green.on_default())
}

/// Write `text` and a newline to stdout.
fn say(text: &str) -> Result<(), TomatoError> {
    write_out(format!("{text}\n").as_bytes())
}

/// Write to stdout. A reader that has stopped listening is not an error: `head`
/// and `grep -q` close the pipe as soon as they have what they need, and by then
/// any change to a file has already been made. `println!` panics on a closed pipe.
fn write_out(bytes: &[u8]) -> Result<(), TomatoError> {
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(bytes).and_then(|()| stdout.flush()) {
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        other => Ok(other?),
    }
}

/// Emit the result of a mutating command (set/rm/append). When reading from stdin
/// (`file` is `None`) we print the whole modified document so it can be piped onward;
/// when writing to a file we persist it (optionally backing it up first) and print the
/// previous value instead. A command that changed nothing writes nothing.
fn emit(
    source: &Source,
    toml: &DocumentMut,
    original: &Item,
    file: Option<String>,
    format: Format,
    backup: bool,
) -> Result<(), TomatoError> {
    match file {
        None => match format {
            Format::Json => say(&format_item(toml.as_item(), format))?,
            // The document ends its own last line, so nothing is added to it.
            _ => write_out(source.render(toml)?.as_bytes())?,
        },
        Some(filepath) => {
            if let Some(contents) = source.changed(toml)? {
                write_file(&filepath, &contents, backup)?;
            }
            say(&format_item(original, format))?;
        }
    }
    Ok(())
}

/// Parse command-line args and do whatever our user wants!
fn main() -> miette::Result<()> {
    let args = Args::parse();

    match args.cmd {
        Command::Get { key, file } => {
            let key: Keyspec = key.parse()?;
            let toml = Source::read(file.as_deref())?.parse()?;
            let item = get_key(&toml, &key)?;
            say(&format_item(&item, args.format))?;
        }
        Command::Rm { key, file } => {
            let key: Keyspec = key.parse()?;
            let source = Source::read(file.as_deref())?;
            let mut toml = source.parse()?;
            let original = remove_key(&mut toml, &key)?;
            emit(&source, &toml, &original, file, args.format, args.backup)?;
        }
        Command::Set { key, value, file } => {
            let key: Keyspec = key.parse()?;
            let source = Source::read(file.as_deref())?;
            let mut toml = source.parse()?;
            let original = set_key(&mut toml, &key, &value.inner)?;
            emit(&source, &toml, &original, file, args.format, args.backup)?;
        }
        Command::Append { key, value, file } => {
            let key: Keyspec = key.parse()?;
            let source = Source::read(file.as_deref())?;
            let mut toml = source.parse()?;
            let original = append_value(&mut toml, &key, &value.inner)?;
            emit(&source, &toml, &original, file, args.format, args.backup)?;
        }
        Command::Exists { key, file } => {
            // Three answers, so that `exists || set default` cannot mistake a file
            // it could not read for a key that is not there: 0 for yes, 1 for no,
            // and 2, with the usual report, when the question has no answer.
            let found = Keyspec::from_str(&key).and_then(|key| {
                let toml = Source::read(file.as_deref())?.parse()?;
                // Every way a lookup can fail means the path names nothing here.
                Ok(get_key(&toml, &key).is_ok())
            });
            match found {
                Ok(true) => {}
                Ok(false) => std::process::exit(1),
                Err(e) => {
                    eprintln!("Error: {:?}", miette::Report::new(e));
                    std::process::exit(2);
                }
            }
        }
        Command::Keys { key, file } => {
            let key: Keyspec = key.parse()?;
            let toml = Source::read(file.as_deref())?.parse()?;
            let parent = get_key(&toml, &key)?;
            let keys = list_keys(&parent, &key)?;
            say(&format_keys(&keys, args.format))?;
        }
        Command::Completions { shell } => {
            use clap::CommandFactory;
            let mut app = Args::command();
            // `generate` panics if its writer fails, so it gets one that cannot.
            let mut script = Vec::new();
            generate(shell, &mut app, "tomato", &mut script);
            write_out(&script)?;
        }
    };

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_cli() {
        use clap::CommandFactory;
        Args::command().debug_assert();
    }

    #[test]
    fn tomlval_parser_handles_booleans() {
        let quoted = r#""false""#;
        let tval = TomlVal::from_str(quoted).expect("conversion should work");
        match tval.inner {
            Value::String(s) => {
                assert_eq!(*s.value(), "false");
            }
            _ => {
                eprintln!("{:?}", tval.inner);
                unreachable!("should have been a string");
            }
        }

        let singlequoted = "'true'";
        let tval = TomlVal::from_str(singlequoted).expect("conversion should work");
        match tval.inner {
            Value::String(s) => {
                assert_eq!(*s.value(), "true");
            }
            _ => {
                eprintln!("{:?}", tval.inner);
                unreachable!("should have been a string");
            }
        }

        let unquoted = "false";
        let tval2 = TomlVal::from_str(unquoted).expect("conversion should work");
        match tval2.inner {
            Value::Boolean(b) => {
                assert!(!*b.value());
            }
            _ => {
                eprintln!("{:?}", tval2.inner);
                unreachable!("should have been a boolean");
            }
        }
    }

    #[test]
    fn tomlval_parser_handles_numbers() {
        let quoted = r#""1""#;
        let tval = TomlVal::from_str(quoted).expect("conversion should work");
        match tval.inner {
            Value::String(s) => {
                assert_eq!(*s.value(), "1");
            }
            _ => {
                eprintln!("{:?}", tval.inner);
                unreachable!("should have been a string");
            }
        }

        let inty = "1";
        let tval2 = TomlVal::from_str(inty).expect("conversion should work");
        match tval2.inner {
            Value::Integer(n) => {
                assert_eq!(*n.value(), 1);
            }
            _ => {
                eprintln!("{:?}", tval2.inner);
                unreachable!("should have been an integer");
            }
        }

        let floaty = "1.5";
        let floatyval = TomlVal::from_str(floaty).expect("conversion should work");
        match floatyval.inner {
            Value::Float(n) => {
                assert_eq!(*n.value(), 1.5);
            }
            _ => {
                eprintln!("{:?}", floatyval.inner);
                unreachable!("should have been an integer");
            }
        }
    }

    #[test]
    fn tomlval_parser_keeps_numbers_as_typed() {
        // What TOML reads as a number goes into the file exactly as typed.
        for typed in [
            "3.10", "1e3", "+7", "-0", "1_000", "0xFF", "0o17", "0b101", "-2.50", "inf", "-inf", "nan",
        ] {
            let tval = TomlVal::from_str(typed).expect("conversion should work");
            assert!(
                matches!(tval.inner, Value::Integer(_) | Value::Float(_)),
                "{typed} should be a number, got {:?}",
                tval.inner
            );
            assert_eq!(tval.inner.to_string(), typed);
        }
    }

    #[test]
    fn tomlval_parser_leaves_what_toml_would_not_read_as_a_number() {
        // Rust would parse every one of these. TOML reads none of them as a number,
        // so each stays the string that was typed.
        for typed in [
            "02134",
            "007",
            "9223372036854775808",
            ".5",
            "5.",
            "infinity",
            "NaN",
            "INF",
            " 5",
            "5 ",
            "1__0",
            "TRUE",
        ] {
            let tval = TomlVal::from_str(typed).expect("conversion should work");
            match tval.inner {
                Value::String(s) => assert_eq!(*s.value(), typed),
                other => unreachable!("{typed} should be a string, got {other:?}"),
            }
        }
    }

    #[test]
    fn tomlval_parser_reads_every_kind_of_toml_value() {
        // What TOML reads as a value goes into the file as that value, as typed.
        for (typed, kind) in [
            ("2024-01-01", "datetime"),
            ("10:30", "datetime"),
            ("07:32:00.5", "datetime"),
            ("2024-01-01T10:00:00Z", "datetime"),
            ("1979-05-27 07:32:00", "datetime"),
            ("[]", "array"),
            ("[1, 2]", "array"),
            ("[ \"a\", 'b' ]", "array"),
            ("[[1], [2]]", "array"),
            ("[1,\n  2,\n]", "array"),
            ("{}", "inline table"),
            ("{ a = 1 }", "inline table"),
            ("{ a.b = \"c\" }", "inline table"),
        ] {
            let tval = TomlVal::from_str(typed).expect("conversion should work");
            assert_eq!(tval.inner.type_name(), kind, "{typed}");
            assert_eq!(tval.inner.to_string(), typed);
        }
    }

    #[test]
    fn tomlval_parser_leaves_what_toml_would_not_read_as_a_value() {
        // Each of these looks like something, and is not valid TOML for it.
        for typed in [
            "1.2.3",
            "2024-01",
            "2024-13-01",
            "25:00:00",
            "[skip ci]",
            "[a, b]",
            "{{ var }}",
            "{ a }",
            "1 # one",
            "[1] # why",
            "[1, 2] ",
            "a = 1",
            "null",
        ] {
            let tval = TomlVal::from_str(typed).expect("conversion should work");
            match tval.inner {
                Value::String(s) => assert_eq!(*s.value(), typed),
                other => unreachable!("{typed} should be a string, got {other:?}"),
            }
        }
    }

    #[test]
    fn tomlval_parser_takes_quotes_to_mean_a_string() {
        // The outermost pair of quotes comes off and the rest is the string,
        // whatever it looks like and whatever backslashes it holds.
        for (typed, value) in [
            ("\"[]\"", "[]"),
            ("'{}'", "{}"),
            ("\"2024-01-01\"", "2024-01-01"),
            ("'10:30'", "10:30"),
            ("\"true\"", "true"),
            ("\"a\\tb\"", "a\\tb"),
            ("\"C:\\temp\"", "C:\\temp"),
            ("\"\"\"x\"\"\"", "\"\"x\"\""),
        ] {
            let tval = TomlVal::from_str(typed).expect("conversion should work");
            match tval.inner {
                Value::String(s) => assert_eq!(*s.value(), value, "{typed}"),
                other => unreachable!("{typed} should be a string, got {other:?}"),
            }
        }
    }

    #[test]
    fn tomlval_parser_handles_lone_quotes() {
        // A single quote character must not be mistaken for an empty quoted string:
        // it should round-trip as a literal one-character value, and must never panic.
        for lone in ["\"", "'"] {
            let tval = TomlVal::from_str(lone).expect("a lone quote should parse as a literal string");
            match tval.inner {
                Value::String(s) => assert_eq!(*s.value(), lone),
                _ => unreachable!("a lone quote should be a string, got {:?}", tval.inner),
            }
        }
    }
}
