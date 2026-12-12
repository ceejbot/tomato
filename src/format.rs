//! Output formatting. The [`Format`] enum selects how a `toml_edit` item is
//! rendered; `raw` and `toml` rendering live here, while the `json` and `bash`
//! renderers live in the sibling [`crate::json`] and [`crate::bash`] modules.

use std::str::FromStr;

use toml_edit::{DocumentMut, Item, Value};

use crate::bash::{format_bash, shell_quote};
use crate::errors::TomatoError;
use crate::json::{self, format_json};

#[derive(Clone, Copy, Debug)]
/// How to format the output of more complex data structures.
pub(crate) enum Format {
    /// Strings are not quoted; suitable for primitive data types; default
    Raw,
    /// Suitable for dropping into bash for eval; nested structures arrive as JSON strings
    Bash,
    /// Output valid JSON
    Json,
    /// Output valid TOML
    Toml,
}

impl FromStr for Format {
    type Err = TomatoError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.to_lowercase().as_str() {
            "raw" => Ok(Format::Raw),
            "bash" => Ok(Format::Bash),
            "json" => Ok(Format::Json),
            "toml" => Ok(Format::Toml),
            _ => Err(TomatoError::UnsupportedOutputType {
                format: input.to_string(),
            }),
        }
    }
}

/// Format the given toml_edit item for the desired kind of output.
pub(crate) fn format_item(item: &Item, output: Format) -> String {
    match output {
        Format::Raw => format_raw(item),
        Format::Bash => format_bash(item),
        Format::Json => format_json(item),
        Format::Toml => format_toml(item),
    }
}

/// Collect a list of keys into a `toml_edit` array, shared by the json and toml outputs.
fn keys_to_array(keys: &[String]) -> toml_edit::Array {
    keys.iter().map(|k| toml_edit::Value::from(k.as_str())).collect()
}

/// Format a list of keys according to the output format
pub(crate) fn format_keys(keys: &[String], output: Format) -> String {
    match output {
        Format::Raw => keys.join("\n"),
        Format::Json => format_json(&Item::Value(Value::Array(keys_to_array(keys)))),
        Format::Bash => {
            let quoted_keys: Vec<String> = keys.iter().map(|k| shell_quote(k)).collect();
            format!("( {} )", quoted_keys.join(" "))
        }
        Format::Toml => keys_to_array(keys).to_string().trim().to_string(),
    }
}

/// Format the item as toml that can be parsed again on its own.
///
/// `Item`'s own `Display` is not enough for that. It prints a value with its decor,
/// which is the whitespace and comments around it in the file, and it prints a
/// table's direct keys without any of the tables nested inside it.
pub(crate) fn format_toml(item: &Item) -> String {
    match item {
        Item::None => String::new(),
        Item::Value(value) => {
            let mut value = value.clone();
            value.decor_mut().clear();
            value.to_string()
        }
        // Only a document renders sub-tables, so make the table the root of one.
        // Headers come out relative to it: `[sect.sub]` is `[sub]` in `get sect`.
        Item::Table(table) => {
            let mut doc = DocumentMut::new();
            *doc.as_table_mut() = table.clone();
            // The comment above the table's header is its surroundings, as a
            // value's decor is.
            doc.as_table_mut().decor_mut().clear();
            // A table written with dotted keys (`a.b = 1`) is flagged to render
            // as part of its parent's lines. As the root it has no parent, and
            // would print nothing.
            doc.as_table_mut().set_dotted(false);
            doc.as_table_mut().set_implicit(false);
            doc.to_string().trim().to_string()
        }
        // Without a key to hang `[[headers]]` on, this renders as an array of
        // inline tables, which is complete and is a valid value.
        Item::ArrayOfTables(_) => item.to_string().trim().to_string(),
    }
}

/// Format the item as a primitive type ready to use in bash. Falls back to
/// json format for complex items, which might not be what you want.
pub(crate) fn format_raw(item: &Item) -> String {
    match item {
        Item::None => "".to_string(),
        Item::Value(v) => format_raw_value(v.clone()),
        Item::Table(_) => format_json(item),
        Item::ArrayOfTables(_) => format_json(item),
    }
}

/// Format the value in a way useful immediately in bash scripts. This option
/// falls back to json for anything that doesn't make sense in that context,
/// such as toml tables.
pub(crate) fn format_raw_value(v: Value) -> String {
    match v {
        Value::String(s) => s.into_value(),
        Value::Integer(i) => i.into_value().to_string(),
        Value::Float(f) => f.into_value().to_string(),
        Value::Boolean(b) => match b.into_value() {
            true => "1".to_string(),
            false => "0".to_string(),
        },
        Value::Datetime(dt) => dt.into_value().to_string(),
        Value::Array(array) => array
            .iter()
            .map(|xs| format_raw_value(xs.clone()))
            .collect::<Vec<String>>()
            .join("\n"),
        Value::InlineTable(_) => json::value_to_json(v).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;
    use crate::ops::get_key;
    use crate::parser::Keyspec;

    #[test]
    fn toml_output() {
        let toml = include_str!("../fixtures/sample.toml");
        let doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.hashes.mats").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.hashes.mats");
        let formatted = format_toml(&item);
        assert_eq!(formatted, r#"[ "potatoes", "salt", "oil", "frying" ]"#);

        let key = Keyspec::from_str("testcases.numbers").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.numbers");
        let formatted = format_toml(&item);
        assert_eq!(formatted, r#"[1, 3, 5, 7, 11, 13, 17, 23]"#);

        let key = Keyspec::from_str("testcases.hashes.color").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.numbers");
        let formatted = format_toml(&item);
        assert_eq!(formatted, r#""brown""#);

        let key = Keyspec::from_str("testcases.are_passing").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.are_passing");
        let formatted = format_toml(&item);
        assert_eq!(formatted, r#"true"#);

        let key = Keyspec::from_str("testcases.are_complete").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.are_complete");
        let formatted = format_toml(&item);
        assert_eq!(formatted, r#"false"#);
    }

    /// Parse a document and render the item at `key` as toml.
    fn toml_for(toml: &str, key: &str) -> String {
        let doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");
        let key = Keyspec::from_str(key).expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to find the test key");
        format_toml(&item)
    }

    #[test]
    fn toml_output_of_a_table_includes_its_sub_tables() {
        let toml = r#"
# about sect
[sect]
k = 1

[sect.sub]
j = 2

[[sect.list]]
n = 1

[only.subs.here]
x = 1
"#;
        let rendered = toml_for(toml, "sect");
        assert_eq!(rendered, "k = 1\n\n[sub]\nj = 2\n\n[[list]]\nn = 1");

        // What comes out is a document holding the same data as the table.
        let reparsed = rendered.parse::<DocumentMut>().expect("output should be valid toml");
        let key = Keyspec::from_str("sect").expect("test key should be valid");
        let original = get_key(&toml.parse::<DocumentMut>().expect("valid"), &key).expect("sect exists");
        assert_eq!(format_json(reparsed.as_item()), format_json(&original));

        // Neither is one written with dotted keys.
        assert_eq!(toml_for("a.b.c = 1\na.d = 2\n", "a"), "b.c = 1\nd = 2");

        // A table holding nothing but other tables is not empty.
        assert_eq!(toml_for(toml, "only"), "[subs.here]\nx = 1");
        assert_eq!(toml_for(toml, "sect.list"), "[{ n = 1 }]");
    }

    #[test]
    fn toml_output_of_a_value_leaves_its_surroundings_behind() {
        let toml = r#"
v = 1 # the answer
multi = [
    "first",   # c1
    "second",  # c2
]
inline = { a = 1, b = { c = 2 } } # trailing
"#;
        assert_eq!(toml_for(toml, "v"), "1");
        assert_eq!(toml_for(toml, "multi[1]"), r#""second""#);
        assert_eq!(toml_for(toml, "inline"), "{ a = 1, b = { c = 2 } }");
        // Comments inside an array are part of the array.
        assert_eq!(
            toml_for(toml, "multi"),
            "[\n    \"first\",   # c1\n    \"second\",  # c2\n]"
        );
    }
}
