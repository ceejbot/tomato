/// Implement serialization into strings that can be eval-ed in bash.
use toml_edit::{Item, Value};

use crate::json::format_json;

/// Quote a string so it is safe to `eval` in bash: wrap it in single quotes and
/// escape any embedded single quote with the `'\''` idiom. Single-quoted strings
/// undergo no expansion in bash, so `$(...)`, backticks, and `$VAR` stay inert.
pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Format a toml_edit::Item as eval-able bash.
///
/// Bash arrays and associative arrays hold one level of plain words; they cannot
/// hold each other. So the item itself becomes a bash word, array, or associative
/// array, and any array or table nested inside it becomes a single-quoted JSON
/// string that a script can hand to `jq`. The output always evals. The one thing
/// it cannot carry is a table entry whose key is the empty string, which TOML
/// allows and bash does not; that entry is left out, with a comment in its place.
pub fn format_bash(item: &Item) -> String {
    match item {
        Item::None => "".to_string(),
        Item::Value(Value::Array(array)) => bash_array(array.iter().map(|v| bash_member(&Item::Value(v.clone())))),
        Item::ArrayOfTables(tables) => bash_array(tables.iter().map(|t| bash_member(&Item::Table(t.clone())))),
        Item::Value(Value::InlineTable(table)) => {
            bash_assoc(table.iter().map(|(k, v)| (k, bash_member(&Item::Value(v.clone())))))
        }
        Item::Table(table) => bash_assoc(table.iter().map(|(k, v)| (k, bash_member(v)))),
        Item::Value(v) => bash_word(v).unwrap_or_default(),
    }
}

/// A bash array literal, to be assigned by the caller: `( word word )`.
fn bash_array(members: impl Iterator<Item = String>) -> String {
    let output = members.collect::<Vec<String>>().join(" ");
    format!("( {output} )")
}

/// A bash associative array, always named `bashval`, one assignment per line.
///
/// `declare -A` does not empty an array that already exists, so a script that
/// evaluates two tables would see the first one's keys in the second. The
/// `unset` makes each evaluation start clean.
fn bash_assoc<'a>(members: impl Iterator<Item = (&'a str, String)>) -> String {
    let mut lines = vec!["unset bashval".to_string(), "declare -A bashval".to_string()];
    lines.extend(members.map(|(k, word)| {
        if k.is_empty() {
            // Nothing from the document goes into this line: a comment ends at a
            // newline, and a value can hold one.
            "# tomato: left out the entry with the empty key, which bash cannot use as a subscript".to_string()
        } else {
            format!("bashval[{}]={}", shell_quote(k), word)
        }
    }));
    lines.join("\n")
}

/// One member of a bash array or associative array: a plain word if the item
/// is a scalar, otherwise its JSON in single quotes.
fn bash_member(item: &Item) -> String {
    item.as_value()
        .and_then(bash_word)
        .unwrap_or_else(|| shell_quote(&format_json(item)))
}

/// A scalar as a single bash word, or `None` for arrays and inline tables.
fn bash_word(v: &Value) -> Option<String> {
    match v {
        // Strings are single-quoted so they are safe to eval even when they
        // contain shell metacharacters. Numbers and booleans are bare literals.
        Value::String(s) => Some(shell_quote(s.value())),
        Value::Integer(i) => Some(i.value().to_string()),
        Value::Float(f) => Some(f.value().to_string()),
        Value::Boolean(b) => Some(if *b.value() { "1" } else { "0" }.to_string()),
        Value::Datetime(dt) => Some(dt.value().to_string()),
        Value::Array(_) | Value::InlineTable(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use toml_edit::DocumentMut;

    use super::*;
    use crate::{Keyspec, get_key};

    #[test]
    fn bash_output() {
        let toml = include_str!("../fixtures/sample.toml");
        let doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.hashes.mats").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.hashes.mats");
        let formatted = format_bash(&item);
        assert_eq!(formatted, "( 'potatoes' 'salt' 'oil' 'frying' )");

        let key = Keyspec::from_str("testcases.numbers").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.numbers");
        let formatted = format_bash(&item);
        assert_eq!(formatted, r#"( 1 3 5 7 11 13 17 23 )"#);

        let key = Keyspec::from_str("testcases.hashes.color").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.numbers");
        let formatted = format_bash(&item);
        assert_eq!(formatted, "'brown'");

        let key = Keyspec::from_str("testcases.are_passing").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.are_passing");
        let formatted = format_bash(&item);
        assert_eq!(formatted, r#"1"#);

        let key = Keyspec::from_str("testcases.are_complete").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to find key testcases.are_complete");
        let formatted = format_bash(&item);
        assert_eq!(formatted, r#"0"#);
    }

    #[test]
    fn bash_assoc_array() {
        let toml = r#"
name = "testtable"
inline_table = { catname = "Kitsune", fruit = "kumquat", "safe_pet" = true, class = "Archaeologist" }"#;
        let expected = r#"unset bashval
declare -A bashval
bashval['catname']='Kitsune'
bashval['fruit']='kumquat'
bashval['safe_pet']=1
bashval['class']='Archaeologist'"#;

        let doc = toml.parse::<DocumentMut>().expect("test string should be valid toml");

        let key = Keyspec::from_str("inline_table").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to get key 'inline_table'");
        let bashified = format_bash(&item);
        assert_eq!(bashified, expected);
    }

    /// Parse a document and render the item at `key` as bash.
    fn bash_for(toml: &str, key: &str) -> String {
        let doc = toml.parse::<DocumentMut>().expect("test string should be valid toml");
        let key = Keyspec::from_str(key).expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to find the test key");
        format_bash(&item)
    }

    #[test]
    fn nested_values_in_arrays_become_json_strings() {
        let toml = r#"mixed = [{ a = 1 }, 2, [3, 4], "x", { s = "it's" }]"#;
        assert_eq!(
            bash_for(toml, "mixed"),
            r#"( '{"a":1}' 2 '[3,4]' 'x' '{"s":"it'\''s"}' )"#
        );
    }

    #[test]
    fn nested_values_in_tables_become_json_strings() {
        let toml = r#"
[t]
s = "str"
arr = [1, 2]
inner = { a = 1, deeper = { b = true } }

[t.sub]
k = "v"
"#;
        let expected = r#"unset bashval
declare -A bashval
bashval['s']='str'
bashval['arr']='[1,2]'
bashval['inner']='{"a":1,"deeper":{"b":true}}'
bashval['sub']='{"k":"v"}'"#;
        assert_eq!(bash_for(toml, "t"), expected);

        // An inline table follows the same rule as a table.
        let expected = r#"unset bashval
declare -A bashval
bashval['a']=1
bashval['deeper']='{"b":true}'"#;
        assert_eq!(bash_for(toml, "t.inner"), expected);
    }

    #[test]
    fn arrays_of_tables_become_arrays_of_json_strings() {
        let toml = r#"
[[servers]]
name = "alpha"

[[servers]]
name = "beta"
"#;
        assert_eq!(bash_for(toml, "servers"), r#"( '{"name":"alpha"}' '{"name":"beta"}' )"#);
    }

    #[test]
    fn bash_output_is_eval_safe() {
        // A string with shell metacharacters must come out single-quoted and inert.
        let toml = r#"danger = "$(touch pwned)""#;
        let doc = toml.parse::<DocumentMut>().expect("test string should be valid toml");
        let key = Keyspec::from_str("danger").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to get key 'danger'");
        assert_eq!(format_bash(&item), r#"'$(touch pwned)'"#);

        // An embedded single quote is escaped with the '\'' idiom.
        let toml = r#"q = "a'b""#;
        let doc = toml.parse::<DocumentMut>().expect("test string should be valid toml");
        let key = Keyspec::from_str("q").expect("test keyspec expected to be valid");
        let item = get_key(&doc, &key).expect("expected to get key 'q'");
        assert_eq!(format_bash(&item), r#"'a'\''b'"#);
    }
}
