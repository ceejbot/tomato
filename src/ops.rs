//! The document engine: get, set, remove, append, and list values within a parsed
//! document. Everything here operates on validated [`Keyspec`] paths and
//! `toml_edit` types, and never touches a file; reading and writing are in
//! [`crate::file`]. The CLI layer in `main.rs` is a thin shell around both.

use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};

use crate::decor;
use crate::errors::TomatoError;
use crate::parser::{KeySegment, Keyspec, resolve_negative_index};

/// Turn the index the user wrote into a position in the array at `node`, which may
/// be an array of values or an array of tables. Errors if the node is neither, or
/// the index is outside it.
fn resolve_index(idx: isize, node: &Item) -> Result<usize, TomatoError> {
    let array_len = match node {
        Item::ArrayOfTables(tables) => tables.len(),
        Item::Value(Value::Array(array)) => array.len(),
        _ => {
            let (_, value_type) = node_type_info(node);
            return Err(TomatoError::CannotIndexIntoNonArray {
                key: format!("[{}]", idx),
                value_type,
            });
        }
    };

    resolve_negative_index(idx, array_len).ok_or_else(|| {
        let plural = if array_len == 1 { "" } else { "s" };
        let valid_range = if array_len > 0 {
            format!("0 to {}", array_len - 1)
        } else {
            "none (empty array)".to_string()
        };
        TomatoError::ArrayIndexOutOfBounds {
            index: idx,
            length: array_len,
            valid_range,
            plural: plural.to_string(),
        }
    })
}

/// Find the child of `node` that the key segment names, without modifying anything.
/// Returns `None` when a named key is absent.
fn child<'a>(key: &KeySegment, node: &'a Item) -> Result<Option<&'a Item>, TomatoError> {
    match key {
        KeySegment::Name(n) => Ok(node.get(n.as_str())),
        KeySegment::Index(idx) => Ok(node.get(resolve_index(*idx, node)?)),
    }
}

/// Find the child of `node` that the key segment names, creating an empty slot for a
/// named key that is absent. `toml_edit`'s `get_mut` inserts into tables and turns an
/// empty slot into an inline table, so reaching through this function writes structure
/// into the document. Only `set` and `append`, which mean to create, may use it on a
/// path that might not exist.
fn child_or_create<'a>(key: &KeySegment, node: &'a mut Item) -> Result<Option<&'a mut Item>, TomatoError> {
    match key {
        KeySegment::Name(n) => Ok(node.get_mut(n.as_str())),
        KeySegment::Index(idx) => {
            let resolved = resolve_index(*idx, node)?;
            Ok(node.get_mut(resolved))
        }
    }
}

/// Whether the node is a value with no named properties, and what to call its
/// type in an error message.
fn node_type_info(node: &Item) -> (bool, String) {
    let (is_primitive, type_name) = match node {
        Item::Value(Value::InlineTable(_)) => (false, "inline table"),
        Item::Value(Value::String(_)) => (true, "string"),
        Item::Value(Value::Integer(_)) => (true, "integer"),
        Item::Value(Value::Float(_)) => (true, "float"),
        Item::Value(Value::Boolean(_)) => (true, "boolean"),
        Item::Value(Value::Datetime(_)) => (true, "date-time"),
        Item::Value(Value::Array(_)) => (true, "array"),
        Item::Table(_) => (false, "table"),
        Item::ArrayOfTables(_) => (false, "array of tables"),
        Item::None => (false, "null"),
    };
    (is_primitive, type_name.to_string())
}

/// The error for a key segment that names nothing in `parent`: asking a primitive
/// for a named property gets its own message, and anything else is a missing key.
fn missing_key(key: &KeySegment, parent: &Item, dotted_key: &Keyspec) -> TomatoError {
    let (is_primitive, value_type) = node_type_info(parent);
    match key {
        KeySegment::Name(name) if is_primitive => TomatoError::PropertyOnPrimitive {
            property: name.clone(),
            value_type,
        },
        _ => TomatoError::KeyNotFound {
            key: dotted_key.to_string(),
        },
    }
}

/// Walk a key path from `start_node` and return the node it ends at. Read-only: a
/// missing key is an error, and the document is never modified.
fn find<'a>(start_node: &'a Item, key_path: &[KeySegment], dotted_key: &Keyspec) -> Result<&'a Item, TomatoError> {
    let mut node = start_node;
    for k in key_path {
        node = child(k, node)?.ok_or_else(|| missing_key(k, node, dotted_key))?;
    }
    Ok(node)
}

/// Walk a key path from `start_node`, creating empty slots for named keys that are
/// missing along the way, and return the node it ends at. See [`child_or_create`]
/// for why read paths must not come through here.
fn find_or_create<'a>(
    start_node: &'a mut Item,
    key_path: &[KeySegment],
    dotted_key: &Keyspec,
) -> Result<&'a mut Item, TomatoError> {
    let mut node = start_node;
    for k in key_path {
        // Build the error before the mutable borrow; it is only used on a miss.
        let missing = missing_key(k, node, dotted_key);
        node = child_or_create(k, node)?.ok_or(missing)?;
    }
    Ok(node)
}

/// Given a full dotted-form key from the command-line, find the matching value
/// in the given document. Returns an error if not found.
pub(crate) fn get_key(toml: &DocumentMut, dotted_key: &Keyspec) -> Result<Item, TomatoError> {
    find(toml.as_item(), &dotted_key.subkeys, dotted_key).cloned()
}

/// Remove the node corresponding to the given key. If the key is a valid path that
/// points to something that's already gone, we treat that as a non-error: running
/// this is idempotent. A path that could never name anything is still an error:
/// one that indexes past the end of an array, indexes into a non-array, or asks
/// a primitive for a property.
pub(crate) fn remove_key(toml: &mut DocumentMut, dotted_key: &Keyspec) -> Result<Item, TomatoError> {
    // The key parser never produces an empty path. If one arrives anyway, it
    // names nothing, and there is nothing to remove.
    let Some((last, parent_path)) = dotted_key.subkeys.split_last() else {
        return Ok(Item::None);
    };

    // Look before touching anything. An absent key, at any depth, means there is
    // nothing to remove. Every other lookup failure is the caller's mistake, and
    // `get` on the same path would report it, so we do too.
    match find(toml.as_item(), &dotted_key.subkeys, dotted_key) {
        Ok(_) => {}
        Err(TomatoError::KeyNotFound { .. }) => return Ok(Item::None),
        Err(other) => return Err(other),
    }
    let under = enclosing_header(toml.as_item(), parent_path);

    if let Some((table, entry)) = written_inline_entry(toml.as_item_mut(), &dotted_key.subkeys) {
        let removed = decor::remove_from_inline_table(table, &entry);
        return Ok(removed.map_or(Item::None, Item::Value));
    }

    // Every segment of the path exists, so the creating traversal finds each one
    // and creates nothing.
    let parent = find_or_create(toml.as_item_mut(), parent_path, dotted_key)?;
    let (removed, orphan) = match last {
        KeySegment::Index(idx) => {
            let index = resolve_index(*idx, parent)?;
            match parent {
                Item::ArrayOfTables(tables) => {
                    let (table, orphan) = decor::remove_from_array_of_tables(tables, index);
                    (Item::Table(table), orphan)
                }
                Item::Value(Value::Array(array)) => (Item::Value(decor::remove_from_array(array, index)), None),
                _ => (Item::None, None),
            }
        }
        KeySegment::Name(name) => match parent {
            Item::Table(table) => decor::remove_from_table(table, name).unwrap_or((Item::None, None)),
            _ => (Item::None, None),
        },
    };

    // Comments that were set apart above the removed thing go in front of
    // whatever follows it in the file now.
    if let Some(orphan) = orphan
        && !adopt_past_dotted_parents(toml, parent_path, &orphan)
    {
        let own_header = decor::first_header_position(&removed);
        decor::rehome_comments(toml, &orphan, own_header.unwrap_or(under));
    }
    Ok(removed)
}

/// A table spelled with dotted keys (`a.b = 1`) has its lines in the body of
/// the table around it. So when the removed key was the last line of such a
/// table, what follows it on the page is the next line of the enclosing table.
/// Climb out through the dotted tables at the end of `parent_path` looking for
/// that line, and give it `orphan`. False if there is no such line.
fn adopt_past_dotted_parents(toml: &mut DocumentMut, parent_path: &[KeySegment], orphan: &str) -> bool {
    let mut depth = parent_path.len();
    while let Some((KeySegment::Name(name), enclosing_path)) = parent_path[..depth].split_last() {
        let mut node = toml.as_item_mut();
        for key in enclosing_path {
            let Ok(Some(next)) = child_or_create(key, node) else {
                return false;
            };
            node = next;
        }
        let Item::Table(enclosing) = node else { return false };
        if !enclosing
            .get(name)
            .and_then(Item::as_table)
            .is_some_and(Table::is_dotted)
        {
            return false;
        }
        if decor::adopt_after(enclosing, name, orphan) {
            return true;
        }
        depth -= 1;
    }
    false
}

/// Walk `path` from `root` without modifying anything. `None` if it leads nowhere.
fn walk<'a>(root: &'a Item, path: &[KeySegment]) -> Option<&'a Item> {
    path.iter().try_fold(root, |node, key| child(key, node).ok().flatten())
}

/// For a key inside an inline table: the inline table its entry is written in,
/// and the keys from there to it. `None` for a key anywhere else.
///
/// These are not always the key's parent and its last segment. An entry spelled
/// with dots, as `a.b = 1` is inside `t = { a.b = 1 }`, is one entry of `t`.
/// The table `a` that holds `b` has no braces, and none of the text.
fn written_inline_entry<'a>(root: &'a mut Item, path: &[KeySegment]) -> Option<(&'a mut InlineTable, Vec<String>)> {
    // Climb from the key's parent past every table spelled with dots.
    let mut depth = path.len().checked_sub(1)?;
    loop {
        match walk(root, &path[..depth])? {
            Item::Value(Value::InlineTable(table)) if table.is_dotted() => depth = depth.checked_sub(1)?,
            Item::Value(Value::InlineTable(_)) => break,
            _ => return None,
        }
    }
    let entry = path[depth..]
        .iter()
        .map(|key| match key {
            KeySegment::Name(name) => Some(name.clone()),
            KeySegment::Index(_) => None,
        })
        .collect::<Option<Vec<String>>>()?;

    // Everything on the way exists, so the creating traversal creates nothing.
    let mut node = root;
    for key in &path[..depth] {
        node = child_or_create(key, node).ok().flatten()?;
    }
    node.as_inline_table_mut().map(|table| (table, entry))
}

/// The index of the first segment of `path` that names nothing yet, which is
/// where `set` or `append` will start creating. `None` if all of it exists.
fn first_missing(root: &Item, path: &[KeySegment]) -> Option<usize> {
    (0..path.len()).find(|&end| walk(root, &path[..=end]).is_none())
}

/// Lay out what `set` or `append` created at `created`, an index into `path`
/// from [`first_missing`], if it was created inside an inline table.
fn settle_created(root: &mut Item, path: &[KeySegment], created: Option<usize>) {
    if let Some(created) = created
        && let Some((table, entry)) = written_inline_entry(root, &path[..=created])
    {
        decor::settle_new_inline_entry(table, &entry);
    }
}

/// The position in the file of the header that the keys at `path` are written
/// under. Keys of the root table, and of tables spelled with dotted keys from
/// the root, come before every header.
fn enclosing_header(root: &Item, path: &[KeySegment]) -> isize {
    let mut position = isize::MIN;
    let mut node = root;
    for key in path {
        let Ok(Some(next)) = child(key, node) else { break };
        node = next;
        if let Some(header) = node.as_table().and_then(decor::header_position) {
            position = header;
        }
    }
    position
}

/// Set the given key to the new value, and respond with the original value.
/// Replaces null nodes if the parent was found, adding a new key to the
/// document. Responds with an error if the key included an index into an
/// array for a non-array node in the document.
pub(crate) fn set_key(toml: &mut DocumentMut, dotted_key: &Keyspec, value: &Value) -> Result<Item, TomatoError> {
    let created = first_missing(toml.as_item(), &dotted_key.subkeys);
    let node = find_or_create(toml.as_item_mut(), &dotted_key.subkeys, dotted_key)?;

    // Indexing only ever lands on a table when the parent is an array of tables.
    // Putting a value there would silently drop the entry when the file is written.
    if matches!(dotted_key.subkeys.last(), Some(KeySegment::Index(_))) && node.is_table() {
        return Err(TomatoError::CannotSetTableArrayEntry {
            key: dotted_key.to_string(),
        });
    }

    let original = node.clone();
    let existing: &mut Item = &mut *node;

    // Straight outta cargo-edit
    let existing_decor = existing.as_value().map(|v| v.decor().clone()).unwrap_or_default();
    let mut new_value: Value = value.into();
    *new_value.decor_mut() = existing_decor;
    *existing = toml_edit::Item::Value(new_value);

    // The value is in place. What is left is the text around it, which is
    // stored with the table that holds the key.
    settle_created(toml.as_item_mut(), &dotted_key.subkeys, created);
    if let Some((KeySegment::Name(name), parent_path)) = dotted_key.subkeys.split_last()
        && let Item::Table(table) = find_or_create(toml.as_item_mut(), parent_path, dotted_key)?
    {
        decor::settle_value_that_replaced_a_table(table, name, &original);
    }

    Ok(original)
}

/// Append the given value to the array at the given key and respond with
/// the original array value.
/// Replaces null nodes if the parent was found, adding a new key to the
/// document. Responds with an error if the key exists and is not an array
/// or if the key included an index into an array for a non-array node in
/// the document.
pub(crate) fn append_value(toml: &mut DocumentMut, dotted_key: &Keyspec, value: &Value) -> Result<Item, TomatoError> {
    let created = first_missing(toml.as_item(), &dotted_key.subkeys);
    let node = find_or_create(toml.as_item_mut(), &dotted_key.subkeys, dotted_key)?;

    let original = node.clone();

    // Get type info before mutable operations using consistent helper
    let (_, value_type) = node_type_info(&original);

    let array = node
        .or_insert(Item::Value(Value::Array(toml_edit::Array::new())))
        .as_array_mut()
        .ok_or_else(|| TomatoError::CannotAppendToNonArray {
            key: dotted_key.to_string(),
            value_type,
        })?;
    decor::append_to_array(array, value.clone());
    settle_created(toml.as_item_mut(), &dotted_key.subkeys, created);

    Ok(original)
}

/// Extract keys from a TOML item if it's a table or inline table
/// Returns an error if the item is not a table type
pub(crate) fn list_keys(item: &Item, key_path: &Keyspec) -> Result<Vec<String>, TomatoError> {
    match item {
        Item::Table(table) => {
            let mut keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
            keys.sort();
            Ok(keys)
        }
        Item::Value(Value::InlineTable(inline_table)) => {
            let mut keys: Vec<String> = inline_table.iter().map(|(k, _)| k.to_string()).collect();
            keys.sort();
            Ok(keys)
        }
        _ => {
            let (_, value_type) = node_type_info(item);
            Err(TomatoError::CannotListKeysOnNonTable {
                key: key_path.to_string(),
                value_type,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;
    use crate::format::{Format, format_item, format_toml};

    #[test]
    fn get() {
        let toml = include_str!("../fixtures/sample.toml");
        let doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.hashes.color").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to get key 'hashes.color'");
        assert_eq!("brown", format_item(&item, Format::Raw));
        assert_eq!("\"brown\"", format_item(&item, Format::Toml));

        let key = Keyspec::from_str("testcases.hashes.mats[1]").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected this key to be valid");
        assert_eq!("salt", format_item(&item, Format::Raw));
    }

    #[test]
    fn get_key_errs_correctly() {
        let toml = include_str!("../fixtures/sample.toml");
        let doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let no_exists = Keyspec::from_str("cats").expect("test key should be valid");
        let maybe_cats = get_key(&doc, &no_exists);
        assert!(maybe_cats.is_err());
    }

    #[test]
    fn set() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.hashes.color").expect("test key should be valid");
        let taupe = Value::from("taupe");
        let item = set_key(&mut doc, &key, &taupe).expect("expected to find key 'hashes.color'");
        assert_eq!("brown", format_item(&item, Format::Raw));
        assert!(doc.to_string().contains("color = \"taupe\""));

        let key = Keyspec::from_str("testcases.hashes.mats[3]").expect("expected this key to be valid");
        let bacon = Value::from("bacon");
        let item = set_key(&mut doc, &key, &bacon).expect("could not find this key");
        assert_eq!("frying", format_item(&item, Format::Raw));
        assert!(doc.to_string().contains("bacon"));
    }

    #[test]
    fn append() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.fruits").expect("test key should be valid");
        let item =
            append_value(&mut doc, &key, &Value::from("orange")).expect("expected to be able to insert value 'orange'");
        let formatted = format_toml(&item);
        assert_eq!(formatted, r#"[ "tomato", "plum", "pluot", "kumquat", "persimmon" ]"#);
        assert!(
            doc.to_string()
                .contains(r#"fruits = [ "tomato", "plum", "pluot", "kumquat", "persimmon", "orange" ]"#)
        );

        // The appended value keeps its type.
        let key = Keyspec::from_str("testcases.numbers").expect("test key should be valid");
        append_value(&mut doc, &key, &Value::from(29)).expect("expected to be able to append an integer");
        assert!(doc.to_string().contains("numbers = [1, 3, 5, 7, 11, 13, 17, 23, 29]"));
    }

    #[test]
    fn append_to_non_existing_key_creates_array() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.these.are.not.fruits").expect("test key should be valid");
        let item =
            append_value(&mut doc, &key, &Value::from("leek")).expect("expected to be able to insert value 'leek'");
        assert!(item.is_none());
        assert!(
            doc.to_string()
                .contains(r#"these = { are = { not = { fruits = ["leek"] } } }"#)
        );

        let item = append_value(&mut doc, &key, &Value::from("artichoke"))
            .expect("expected to be able to insert value 'artichoke'");
        assert_eq!(format_toml(&item), r#"["leek"]"#);
        assert!(
            doc.to_string()
                .contains(r#"these = { are = { not = { fruits = ["leek", "artichoke"] } } }"#)
        );

        let key = Keyspec::from_str("testcases.these.are.maybe.fruits").expect("test key should be valid");
        let item =
            append_value(&mut doc, &key, &Value::from("banana")).expect("expected to be able to insert value 'banana'");
        assert!(item.is_none());
        assert!(doc.to_string().contains(
            r#"these = { are = { not = { fruits = ["leek", "artichoke"] }, maybe = { fruits = ["banana"] } } }"#
        ));
    }

    #[test]
    fn yeet() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.hashes.color").expect("test key should be valid");
        let item = remove_key(&mut doc, &key).expect("expected to find key 'hashes.color'");
        assert_eq!("brown", format_item(&item, Format::Raw));
        assert!(!doc.to_string().contains("color = \"brown\""));

        let key = Keyspec::from_str("testcases.hashes.mats[1]").expect("test key should be valid");
        let item = remove_key(&mut doc, &key).expect("expected to find key testcases.hashes.mats[1]");
        assert_eq!("salt", format_item(&item, Format::Raw));
        assert!(doc.to_string().contains(r#"mats = [ "potatoes", "oil", "frying" ]"#));
    }

    #[test]
    fn removing_a_missing_key_leaves_the_document_untouched() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        for missing in [
            "cats",
            "packge.typo",
            "does.not.exist",
            "testcases.nope.deeper",
            "testcases.hashes.nope.deeper.still",
        ] {
            let key = Keyspec::from_str(missing).expect("test key should be valid");
            let item = remove_key(&mut doc, &key).expect("removing a missing key is not an error");
            assert!(item.is_none(), "rm {missing} should report nothing removed");
            assert_eq!(doc.to_string(), toml, "rm {missing} must not modify the document");
        }
    }

    #[test]
    fn removing_through_an_invalid_path_is_an_error() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        // An out-of-bounds index is an error wherever it appears in the path.
        let key = Keyspec::from_str("testcases.numbers[99]").expect("test key should be valid");
        assert!(matches!(
            remove_key(&mut doc, &key),
            Err(TomatoError::ArrayIndexOutOfBounds { .. })
        ));
        let key = Keyspec::from_str("testcases.numbers[99].deeper").expect("test key should be valid");
        assert!(matches!(
            remove_key(&mut doc, &key),
            Err(TomatoError::ArrayIndexOutOfBounds { .. })
        ));

        // So is asking a string for a property, at any depth.
        let key = Keyspec::from_str("testcases.hashes.color.shade").expect("test key should be valid");
        assert!(matches!(
            remove_key(&mut doc, &key),
            Err(TomatoError::PropertyOnPrimitive { .. })
        ));
        let key = Keyspec::from_str("testcases.hashes.color.shade.deeper").expect("test key should be valid");
        assert!(matches!(
            remove_key(&mut doc, &key),
            Err(TomatoError::PropertyOnPrimitive { .. })
        ));

        // So is indexing into something that is not an array.
        let key = Keyspec::from_str("testcases.hashes[0].deeper").expect("test key should be valid");
        assert!(matches!(
            remove_key(&mut doc, &key),
            Err(TomatoError::CannotIndexIntoNonArray { .. })
        ));

        assert_eq!(doc.to_string(), toml, "a failed rm must not modify the document");
    }

    #[test]
    fn arrays_of_tables_can_be_indexed() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("nested[0].entry").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected to index into an array of tables");
        assert_eq!("one", format_item(&item, Format::Raw));

        let key = Keyspec::from_str("nested[-1].entry").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected negative indexes to work too");
        assert_eq!("two", format_item(&item, Format::Raw));

        let key = Keyspec::from_str("nested[2].entry").expect("test key should be valid");
        assert!(matches!(
            get_key(&doc, &key),
            Err(TomatoError::ArrayIndexOutOfBounds { length: 2, .. })
        ));

        let key = Keyspec::from_str("nested[1].entry").expect("test key should be valid");
        let previous = set_key(&mut doc, &key, &Value::from("deux")).expect("expected to set inside a table entry");
        assert_eq!("two", format_item(&previous, Format::Raw));
        let rendered = doc.to_string();
        assert!(rendered.contains("[[nested]]\nentry = \"one\"\n\n[[nested]]\nentry = \"deux\"\n"));
    }

    #[test]
    fn an_array_of_tables_entry_cannot_become_a_value() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("nested[0]").expect("test key should be valid");
        assert!(matches!(
            set_key(&mut doc, &key, &Value::from(5)),
            Err(TomatoError::CannotSetTableArrayEntry { .. })
        ));
        assert_eq!(doc.to_string(), toml, "a refused set must not modify the document");
    }

    #[test]
    fn removing_an_array_of_tables_entry() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("nested[0]").expect("test key should be valid");
        let removed = remove_key(&mut doc, &key).expect("expected to remove the first table");
        assert_eq!(r#"{"entry":"one"}"#, format_item(&removed, Format::Json));

        let rendered = doc.to_string();
        assert_eq!(rendered.matches("[[nested]]").count(), 1);
        assert!(rendered.contains("entry = \"two\""));
        assert!(!rendered.contains("entry = \"one\""));

        // What was the second entry is now the only one.
        let key = Keyspec::from_str("nested[0].entry").expect("test key should be valid");
        let item = get_key(&doc, &key).expect("expected the remaining table at index 0");
        assert_eq!("two", format_item(&item, Format::Raw));
        let key = Keyspec::from_str("nested[1]").expect("test key should be valid");
        assert!(matches!(
            remove_key(&mut doc, &key),
            Err(TomatoError::ArrayIndexOutOfBounds { length: 1, .. })
        ));
    }

    #[test]
    fn can_set_booleans() {
        let toml = include_str!("../fixtures/sample.toml");
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");

        let key = Keyspec::from_str("testcases.are_passing").expect("test key should be valid");
        let newval = Value::from(false);
        let previous = set_key(&mut doc, &key, &newval).expect("test fixture known to contain the test key");
        let prevval = previous
            .as_value()
            .expect("the previous value should be a valid toml value");
        match prevval {
            Value::Boolean(b) => {
                assert!(*b.value());
            }
            _ => panic!("fetched value was supposed to be a boolean!"),
        }

        let current = get_key(&doc, &key).expect("test fixture known to contain the test key");
        let curval = current.as_value().expect("the new value should be a valid toml value");
        match curval {
            Value::Boolean(b) => {
                assert!(!*b.value());
            }
            _ => panic!("fetched value was supposed to be a boolean!"),
        }
    }
}
