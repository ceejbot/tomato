//! Keeping comments with the things they describe when an edit removes or adds
//! an element.
//!
//! `toml_edit` attaches the text between two elements to the one that follows.
//! In
//!
//! ```toml
//! list = [
//!     "first",   # c1
//!     "second",  # c2
//! ]
//! ```
//!
//! `# c1` is stored in the prefix of `"second"`, and `# c2` in the array's
//! trailing text. Take an element out with its prefix and you take its
//! neighbour's comment and leave its own behind. The same holds for the keys of
//! a table: a comment at the top of the file is stored with the first key.
//!
//! The functions here decide ownership by where text sits on the page. Text that
//! finishes a line belongs to the element that line ends with. A run of comment
//! lines directly above an element belongs to that element. Comments set apart
//! by a blank line belong to nobody and outlive whatever follows them.

use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value};

/// The prefix a value gets when it has none of its own: nothing for the first
/// in a list, one space for the rest.
fn default_prefix(index: usize) -> &'static str {
    if index == 0 { "" } else { " " }
}

/// The part of `text` that finishes the line it starts on, newline included.
/// Empty when `text` holds no newline.
fn line_end(text: &str) -> &str {
    text.find('\n').map_or("", |at| &text[..=at])
}

/// The part of `text` after the line it starts on. All of it when `text` holds
/// no newline.
fn after_line_end(text: &str) -> &str {
    text.find('\n').map_or(text, |at| &text[at + 1..])
}

/// What should sit where a removed element was.
///
/// `removed` is the text that came before the element. `next` is the text that
/// came after it: the following element's prefix, or what precedes the closing
/// bracket when it was the last one.
fn close_gap(removed: &str, next: &str, was_first: bool, has_successor: bool) -> String {
    match (removed.contains('\n'), next.contains('\n')) {
        // It had its lines to itself. They go, along with the comments above it
        // and the one beside it. The comment that ended the line before stays.
        (true, true) => format!("{}{}", line_end(removed), after_line_end(next)),
        // It ended a line it shared with the opening bracket.
        (false, true) if was_first => removed.to_string(),
        // It ended a line it shared with earlier elements. The line is still
        // there, and keeps its comment.
        (false, true) => next.to_string(),
        // Something followed it on its line, and moves into its place.
        (_, false) if has_successor => removed.to_string(),
        // It was last, with the closing bracket on its line. Keep a comment
        // that ended the line before.
        (true, false) if line_end(removed).contains('#') => format!("{}{next}", line_end(removed)),
        (_, false) => next.to_string(),
    }
}

fn value_prefix(value: &Value, index: usize) -> String {
    let prefix = value.decor().prefix().and_then(|raw| raw.as_str());
    prefix.unwrap_or(default_prefix(index)).to_string()
}

fn value_suffix(value: &Value) -> String {
    let suffix = value.decor().suffix().and_then(|raw| raw.as_str());
    suffix.unwrap_or_default().to_string()
}

/// Remove the element at `index`, leaving every surviving comment beside the
/// element it was written for. The caller has checked that `index` is in bounds.
pub(crate) fn remove_from_array(array: &mut Array, index: usize) -> Value {
    let removed = array.remove(index);
    let before = value_prefix(&removed, index);

    if let Some(successor) = array.get_mut(index) {
        let next = value_prefix(successor, index + 1);
        successor
            .decor_mut()
            .set_prefix(close_gap(&before, &next, index == 0, true));
        return removed;
    }

    // It was the last element. What followed it is the array's trailing text if
    // a comma came between them, and its own suffix if not.
    let had_comma = array.trailing_comma();
    let next = if had_comma {
        array.trailing().as_str().unwrap_or_default().to_string()
    } else {
        value_suffix(&removed)
    };
    let closing = close_gap(&before, &next, index == 0, false);

    match index.checked_sub(1).and_then(|last| array.get_mut(last)) {
        Some(_) if had_comma => array.set_trailing(closing),
        Some(last) => {
            let suffix = value_suffix(last);
            last.decor_mut().set_suffix(format!("{suffix}{closing}"));
        }
        // The array is empty now, and there is nothing for a comma to follow.
        None => {
            array.set_trailing_comma(false);
            array.set_trailing(if closing.contains('\n') { closing.as_str() } else { "" });
        }
    }
    removed
}

/// Where a new last element goes, given the text that closes the list now and
/// the prefix of the element before it. Returns the new element's prefix and
/// the text that closes the list after it.
fn open_gap(closing: &str, last_prefix: &str, last_index: usize, indent: impl FnOnce() -> String) -> (String, String) {
    if closing.contains('\n') {
        // One element per line. The rest of the last line stays with the last
        // element; anything between there and the bracket stays above the bracket.
        (
            format!("{}{}", line_end(closing), indent()),
            format!("\n{}", after_line_end(closing)),
        )
    } else {
        // The bracket closes the last element's line. Space the new element the
        // way the last one is spaced, on a new line if the last one began one.
        let spacing = match last_prefix.rfind('\n') {
            Some(at) => format!("\n{}", &last_prefix[at + 1..]),
            None if last_index == 0 => " ".to_string(),
            None => last_prefix.to_string(),
        };
        (spacing, closing.to_string())
    }
}

/// The indentation the elements of a multi-line array are written with: the
/// whitespace that starts the line of the last element to begin one.
fn element_indent(array: &Array) -> String {
    (0..array.len())
        .rev()
        .find_map(|index| {
            let prefix = value_prefix(array.get(index)?, index);
            prefix.rfind('\n').map(|at| prefix[at + 1..].to_string())
        })
        .filter(|indent| indent.chars().all(char::is_whitespace))
        .unwrap_or_else(|| "    ".to_string())
}

/// Append `value`, laid out the way the array already is. In an array whose
/// closing bracket has a line to itself the new element gets a line too, and
/// the last element keeps the comment beside it.
pub(crate) fn append_to_array(array: &mut Array, mut value: Value) {
    let Some(last_index) = array.len().checked_sub(1) else {
        // An empty array has only the text between its brackets to go by.
        let inside = array.trailing().as_str().unwrap_or_default().to_string();
        if inside.contains('\n') {
            value.decor_mut().set_prefix(format!("{}    ", line_end(&inside)));
            array.set_trailing(format!("\n{}", after_line_end(&inside)));
        } else {
            value.decor_mut().set_prefix("");
            array.set_trailing("");
        }
        value.decor_mut().set_suffix("");
        array.push_formatted(value);
        return;
    };

    // The text between the last element and the closing bracket: the array's
    // trailing text if a comma comes between them, the element's suffix if not.
    let has_comma = array.trailing_comma();
    let last_prefix = array.get(last_index).map(|last| value_prefix(last, last_index));
    let last_prefix = last_prefix.unwrap_or_default();
    let closing = if has_comma {
        array.trailing().as_str().unwrap_or_default().to_string()
    } else {
        array.get(last_index).map(value_suffix).unwrap_or_default()
    };

    let (prefix, new_closing) = open_gap(&closing, &last_prefix, last_index, || element_indent(array));

    value.decor_mut().set_prefix(prefix);
    if has_comma {
        value.decor_mut().set_suffix("");
        array.set_trailing(new_closing);
    } else {
        if let Some(last) = array.get_mut(last_index) {
            last.decor_mut().set_suffix("");
        }
        value.decor_mut().set_suffix(new_closing);
    }
    array.push_formatted(value);
}

/// Remove `name` from an inline table, leaving every surviving comment beside
/// the entry it was written for. An inline table can span lines and carry
/// comments exactly as an array can; the text before an entry belongs to its
/// key, and the text after it to its value.
pub(crate) fn remove_from_inline_table(table: &mut InlineTable, name: &str) -> Option<Value> {
    let index = table.iter().position(|(key, _)| key == name)?;
    let successor = table.iter().nth(index + 1).map(|(key, _)| key.to_string());
    let predecessor = index
        .checked_sub(1)
        .and_then(|at| table.iter().nth(at))
        .map(|(key, _)| key.to_string());

    let (key, removed) = table.remove_entry(name)?;
    let key_prefix = |key: &toml_edit::Key, index: usize| {
        let prefix = key.leaf_decor().prefix().and_then(|raw| raw.as_str());
        prefix.unwrap_or(default_prefix(index)).to_string()
    };
    let before = key_prefix(&key, index);

    if let Some(mut next_key) = successor.as_deref().and_then(|name| table.key_mut(name)) {
        let next = next_key.leaf_decor().prefix().and_then(|raw| raw.as_str());
        let next = next.unwrap_or(default_prefix(index + 1)).to_string();
        next_key
            .leaf_decor_mut()
            .set_prefix(close_gap(&before, &next, index == 0, true));
        return Some(removed);
    }

    let had_comma = table.trailing_comma();
    let next = if had_comma {
        table.trailing().as_str().unwrap_or_default().to_string()
    } else {
        value_suffix(&removed)
    };
    let closing = close_gap(&before, &next, index == 0, false);

    match predecessor.as_deref().and_then(|name| table.get_mut(name)) {
        Some(_) if had_comma => table.set_trailing(closing),
        Some(last) => {
            let suffix = value_suffix(last);
            last.decor_mut().set_suffix(format!("{suffix}{closing}"));
        }
        None => {
            table.set_trailing_comma(false);
            table.set_trailing(if closing.contains('\n') { closing.as_str() } else { "" });
        }
    }
    Some(removed)
}

/// Lay out the entry `set` just added to the end of an inline table the way the
/// entries before it are laid out, so that it does not land between the last
/// entry and the comment beside it.
pub(crate) fn settle_new_inline_entry(table: &mut InlineTable, name: &str) {
    let names: Vec<String> = table.iter().map(|(key, _)| key.to_string()).collect();
    let Some((last_index, last_name)) = names.len().checked_sub(2).map(|at| (at, names[at].as_str())) else {
        return;
    };
    if names.last().map(String::as_str) != Some(name) {
        return;
    }
    let key_prefix = |table: &InlineTable, name: &str, index: usize| {
        let prefix = table.key(name).and_then(|key| key.leaf_decor().prefix());
        let prefix = prefix.and_then(|raw| raw.as_str());
        prefix.unwrap_or(default_prefix(index)).to_string()
    };

    let has_comma = table.trailing_comma();
    let last_prefix = key_prefix(table, last_name, last_index);
    let closing = if has_comma {
        table.trailing().as_str().unwrap_or_default().to_string()
    } else {
        table.get(last_name).map(value_suffix).unwrap_or_default()
    };
    let (prefix, new_closing) = open_gap(&closing, &last_prefix, last_index, || {
        // The whitespace that starts the line of the last entry to begin one.
        names[..=last_index]
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, name)| {
                let prefix = key_prefix(table, name, index);
                prefix.rfind('\n').map(|at| prefix[at + 1..].to_string())
            })
            .filter(|indent| indent.chars().all(char::is_whitespace))
            .unwrap_or_else(|| "    ".to_string())
    });

    if let Some(mut key) = table.key_mut(name) {
        key.leaf_decor_mut().set_prefix(prefix);
    }
    if has_comma {
        table.set_trailing(new_closing);
        if let Some(new) = table.get_mut(name) {
            new.decor_mut().set_suffix("");
        }
    } else {
        if let Some(last) = table.get_mut(last_name) {
            last.decor_mut().set_suffix("");
        }
        if let Some(new) = table.get_mut(name) {
            new.decor_mut().set_suffix(new_closing);
        }
    }
}

/// A table with a header was just replaced by a value under the same key. The
/// key was written as `[name]` and is now the start of a `name = value` line:
/// give it the spacing of one, and the comments that sat above the header.
pub(crate) fn settle_value_that_replaced_a_table(table: &mut Table, name: &str, replaced: &Item) {
    if is_body_line(replaced) || replaced.is_none() {
        return;
    }
    let above = match replaced {
        Item::Table(inner) => inner.decor().prefix().and_then(|raw| raw.as_str()),
        Item::ArrayOfTables(tables) => tables
            .get(0)
            .and_then(|first| first.decor().prefix())
            .and_then(|raw| raw.as_str()),
        _ => None,
    };
    // A header usually has a blank line above it. The first line of a body
    // should not.
    let is_first_line = table
        .iter()
        .find(|(_, item)| is_body_line(item))
        .is_some_and(|(key, _)| key == name);
    let above = above.unwrap_or_default();
    let above = if is_first_line { above.trim_start() } else { above };
    if let Some(mut key) = table.key_mut(name) {
        key.leaf_decor_mut().clear();
        key.leaf_decor_mut().set_prefix(above);
    }
}

/// The comments in `prefix` that are set apart from what follows them by a
/// blank line, if there are any. They describe a stretch of the file, not the
/// one thing below them, so they should survive its removal.
fn detached_comments(prefix: &str) -> Option<&str> {
    // Comment lines directly above something are attached to it. Everything
    // before the last blank line is not.
    let mut line_start = 0;
    let mut last_blank_line = None;
    for line in prefix.split_inclusive('\n') {
        if line.ends_with('\n') && line.trim().is_empty() {
            last_blank_line = Some(line_start);
        }
        line_start += line.len();
    }
    let detached = prefix[..last_blank_line?].trim_end();
    detached.contains('#').then_some(detached)
}

/// `orphan` followed by a blank line and then `prefix`: the text that puts a
/// detached comment in front of something new without attaching it.
fn adopt(orphan: &str, prefix: &str) -> String {
    let gap = if prefix.starts_with('\n') || prefix.starts_with("\r\n") {
        "\n"
    } else {
        "\n\n"
    };
    format!("{orphan}{gap}{prefix}")
}

/// Whether `item` is written as a line in its parent's body: a key with a
/// value, or a table spelled out with dotted keys (`a.b = 1`). A table with a
/// header is written elsewhere, after all of those lines.
fn is_body_line(item: &Item) -> bool {
    match item {
        Item::Value(_) => true,
        Item::Table(table) => table.is_dotted(),
        _ => false,
    }
}

/// The text in front of `item` in the file. It is stored with the key for a
/// line in a table's body, with the first of its lines for a table spelled out
/// with dotted keys, and with the table itself for one that has a header.
fn text_before<'a>(key: &'a toml_edit::Key, item: &'a Item) -> Option<&'a str> {
    match item {
        Item::Table(table) if table.is_dotted() => {
            let (name, first) = table.iter().next()?;
            text_before(table.key(name)?, first)
        }
        Item::Table(table) => table.decor().prefix()?.as_str(),
        Item::ArrayOfTables(tables) => tables.get(0)?.decor().prefix()?.as_str(),
        _ => key.leaf_decor().prefix()?.as_str(),
    }
}

/// Put `orphan` in front of the body line that `name` is written on, set apart
/// from it by a blank line. False if there was no such line to take it.
fn adopt_into_line(table: &mut Table, name: &str, orphan: &str) -> bool {
    if let Some(Item::Table(inner)) = table.get_mut(name)
        && inner.is_dotted()
    {
        let first = inner.iter().next().map(|(key, _)| key.to_string());
        return first.is_some_and(|first| adopt_into_line(inner, &first, orphan));
    }
    let Some(mut key) = table.key_mut(name) else {
        return false;
    };
    let prefix = key.leaf_decor().prefix().and_then(|raw| raw.as_str());
    let adopted = adopt(orphan, prefix.unwrap_or_default());
    key.leaf_decor_mut().set_prefix(adopted);
    true
}

/// Put `orphan` in front of the first body line after `name` in `table`. False
/// if nothing follows `name` there.
pub(crate) fn adopt_after(table: &mut Table, name: &str, orphan: &str) -> bool {
    let successor = table
        .iter()
        .skip_while(|(key, _)| *key != name)
        .skip(1)
        .find(|(_, item)| is_body_line(item))
        .map(|(key, _)| key.to_string());
    successor.is_some_and(|successor| adopt_into_line(table, &successor, orphan))
}

/// Remove `name` from a table. Comments set apart above it by a blank line stay
/// in the document: they move to the next line of the table's body, and the
/// caller gets back any that found no home there.
///
/// Returns the removed item and those leftover comments.
pub(crate) fn remove_from_table(table: &mut Table, name: &str) -> Option<(Item, Option<String>)> {
    let successor = table
        .iter()
        .skip_while(|(key, _)| *key != name)
        .skip(1)
        .find(|(_, item)| is_body_line(item))
        .map(|(key, _)| key.to_string());

    let (key, removed) = table.remove_entry(name)?;
    let Some(orphan) = text_before(&key, &removed).and_then(detached_comments) else {
        return Some((removed, None));
    };
    let orphan = orphan.to_string();

    // A removed table had a header of its own, so what followed it on the page
    // is another header, not one of this table's lines.
    if is_body_line(&removed)
        && let Some(successor) = successor
        && adopt_into_line(table, &successor, &orphan)
    {
        return Some((removed, None));
    }
    Some((removed, Some(orphan)))
}

/// Remove the table at `index` from an array of tables, handing back any
/// comments set apart above its header.
pub(crate) fn remove_from_array_of_tables(tables: &mut ArrayOfTables, index: usize) -> (Table, Option<String>) {
    let removed = tables.remove(index);
    let orphan = removed
        .decor()
        .prefix()
        .and_then(|raw| raw.as_str())
        .and_then(detached_comments)
        .map(str::to_string);
    (removed, orphan)
}

/// Where a table's header sits in the file, for the tables that have one.
pub(crate) fn header_position(table: &Table) -> Option<isize> {
    if table.is_dotted() || table.is_implicit() {
        return None;
    }
    table.position()
}

/// Visit every table under `table`, in no particular order.
fn each_table_mut(table: &mut Table, visit: &mut dyn FnMut(&mut Table)) {
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(inner) => {
                visit(inner);
                each_table_mut(inner, visit);
            }
            Item::ArrayOfTables(tables) => {
                for inner in tables.iter_mut() {
                    visit(inner);
                    each_table_mut(inner, visit);
                }
            }
            _ => {}
        }
    }
}

/// Put comments orphaned by a removal back into the document, in front of
/// whatever now follows the place they were. `after` is the position of the
/// header the removed thing sat under, or was. With no header left below that
/// point, the comments go to the end of the file, which is where they were.
pub(crate) fn rehome_comments(doc: &mut DocumentMut, orphan: &str, after: isize) {
    let mut next_header: Option<isize> = None;
    each_table_mut(doc.as_table_mut(), &mut |table| {
        if let Some(position) = header_position(table).filter(|position| *position > after) {
            next_header = Some(next_header.map_or(position, |found| found.min(position)));
        }
    });

    let Some(target) = next_header else {
        let trailing = doc.trailing().as_str().unwrap_or_default().to_string();
        // The trailing text starts on a line of its own, so the comment needs
        // its newline and nothing more.
        doc.set_trailing(format!("{orphan}\n{trailing}"));
        return;
    };
    each_table_mut(doc.as_table_mut(), &mut |table| {
        if header_position(table) == Some(target) {
            let prefix = table.decor().prefix().and_then(|raw| raw.as_str());
            let adopted = adopt(orphan, prefix.unwrap_or_default());
            table.decor_mut().set_prefix(adopted);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use toml_edit::DocumentMut;

    use super::*;
    use crate::json::format_json;
    use crate::ops::{append_value, remove_key};
    use crate::parser::Keyspec;

    /// One way of laying out an array on the page.
    #[derive(Clone, Copy, Debug)]
    struct Layout {
        count: usize,
        one_per_line: bool,
        trailing_comma: bool,
        comments_beside: bool,
        comments_above: bool,
        bracket_on_own_line: bool,
    }

    impl Layout {
        /// Every layout worth telling apart, for arrays of up to four elements.
        fn all() -> Vec<Layout> {
            let mut layouts = Vec::new();
            for count in 1..=4 {
                for flags in 0..32u8 {
                    let on = |bit: u8| flags & (1 << bit) != 0;
                    let layout = Layout {
                        count,
                        one_per_line: on(0),
                        trailing_comma: on(1),
                        comments_beside: on(2),
                        comments_above: on(3),
                        bracket_on_own_line: on(4),
                    };
                    // Comments need lines to end, and a comment beside the last
                    // element pushes the bracket onto a line of its own.
                    let has_comments = layout.comments_beside || layout.comments_above;
                    if has_comments && !(layout.one_per_line && layout.bracket_on_own_line) {
                        continue;
                    }
                    if layout.bracket_on_own_line && !layout.one_per_line {
                        continue;
                    }
                    layouts.push(layout);
                }
            }
            layouts
        }

        fn render(&self) -> String {
            let mut text = String::from("list = [");
            for n in 0..self.count {
                let last = n + 1 == self.count;
                if self.one_per_line {
                    text.push('\n');
                    if self.comments_above {
                        text.push_str(&format!("    # above {n}\n"));
                    }
                    text.push_str("    ");
                } else if n > 0 {
                    text.push(' ');
                }
                text.push_str(&format!("\"v{n}\""));
                if !last || self.trailing_comma {
                    text.push(',');
                }
                if self.comments_beside {
                    text.push_str(&format!(" # beside {n}"));
                }
            }
            if self.bracket_on_own_line {
                text.push('\n');
            }
            text.push_str("]\nafter = true\n");
            text
        }
    }

    /// The comments each element has in `text`: the one on its own line and the
    /// one on the line above, keyed by the element.
    fn comments_by_element(text: &str) -> Vec<(String, Option<String>, Option<String>)> {
        let lines: Vec<&str> = text.lines().collect();
        let comment = |line: &str| line.split_once('#').map(|(_, note)| note.trim().to_string());
        let mut found = Vec::new();
        for (at, line) in lines.iter().enumerate() {
            let Some(start) = line.find("\"v") else { continue };
            if line.matches("\"v").count() != 1 {
                continue;
            }
            let element = line[start..].split('"').nth(1).unwrap_or_default().to_string();
            let above = at
                .checked_sub(1)
                .map(|prev| lines[prev])
                .filter(|prev| prev.trim_start().starts_with('#'))
                .and_then(comment);
            found.push((element, comment(line), above));
        }
        found
    }

    fn values_of(text: &str) -> String {
        let doc = text
            .parse::<DocumentMut>()
            .unwrap_or_else(|e| panic!("not valid toml: {e}\n{text}"));
        format_json(doc.as_item())
    }

    #[test]
    fn removing_an_element_leaves_every_other_comment_where_it_was() {
        for layout in Layout::all() {
            let before = layout.render();
            for index in 0..layout.count {
                let mut doc = before.parse::<DocumentMut>().expect("layout should be valid toml");
                let key = Keyspec::from_str(&format!("list[{index}]")).expect("test key should be valid");
                remove_key(&mut doc, &key).expect("the element exists");
                let after = doc.to_string();
                let context = format!("{layout:?}, removing {index}\n--- before\n{before}--- after\n{after}");

                // The result is valid, and holds every element but the one removed.
                let survivors: Vec<String> = (0..layout.count)
                    .filter(|n| *n != index)
                    .map(|n| format!("\"v{n}\""))
                    .collect();
                let expected = format!(r#"{{"after":true,"list":[{}]}}"#, survivors.join(","));
                assert_eq!(values_of(&after), expected, "{context}");

                // Each survivor has exactly the comments it had before, and the
                // removed element's comments went with it.
                let removed = format!("v{index}");
                let expected: Vec<_> = comments_by_element(&before)
                    .into_iter()
                    .filter(|(element, ..)| *element != removed)
                    .collect();
                if layout.one_per_line {
                    assert_eq!(comments_by_element(&after), expected, "{context}");
                }
                assert!(!after.contains(&format!("beside {index}")), "{context}");
                assert!(!after.contains(&format!("above {index}")), "{context}");

                // Nothing outside the array moved.
                assert!(after.ends_with("]\nafter = true\n"), "{context}");
                if layout.bracket_on_own_line {
                    assert!(after.contains("\n]\n"), "{context}");
                }
            }
        }
    }

    #[test]
    fn appending_an_element_follows_the_layout_and_moves_no_comment() {
        for layout in Layout::all() {
            let before = layout.render();
            let mut doc = before.parse::<DocumentMut>().expect("layout should be valid toml");
            let key = Keyspec::from_str("list").expect("test key should be valid");
            append_value(&mut doc, &key, &Value::from("new")).expect("list is an array");
            let after = doc.to_string();
            let context = format!("{layout:?}\n--- before\n{before}--- after\n{after}");

            let mut elements: Vec<String> = (0..layout.count).map(|n| format!("\"v{n}\"")).collect();
            elements.push("\"new\"".to_string());
            let expected = format!(r#"{{"after":true,"list":[{}]}}"#, elements.join(","));
            assert_eq!(values_of(&after), expected, "{context}");

            assert_eq!(after.matches("\"v").count(), layout.count, "{context}");
            if layout.one_per_line {
                assert_eq!(comments_by_element(&after), comments_by_element(&before), "{context}");
                // The new element has a line of its own, indented like the rest.
                let has_comma = if layout.trailing_comma { "," } else { "" };
                let closing = if layout.bracket_on_own_line { "\n]" } else { "]" };
                assert!(
                    after.contains(&format!("\n    \"new\"{has_comma}{closing}")),
                    "{context}"
                );
            } else {
                assert!(
                    after.contains(&format!("\"v{}\", \"new\"", layout.count - 1)),
                    "{context}"
                );
            }
            assert_eq!(
                layout.trailing_comma,
                after.contains(",\n]") || after.contains(",]"),
                "{context}"
            );
            assert!(after.ends_with("]\nafter = true\n"), "{context}");
        }
    }

    #[test]
    fn layouts_are_what_they_claim_to_be() {
        // Guard the generator: a few layouts, spelled out.
        let layout = Layout {
            count: 2,
            one_per_line: true,
            trailing_comma: true,
            comments_beside: true,
            comments_above: true,
            bracket_on_own_line: true,
        };
        assert_eq!(
            layout.render(),
            "list = [\n    # above 0\n    \"v0\", # beside 0\n    # above 1\n    \"v1\", # beside 1\n]\nafter = true\n"
        );
        let layout = Layout {
            count: 2,
            one_per_line: false,
            trailing_comma: false,
            comments_beside: false,
            comments_above: false,
            bracket_on_own_line: false,
        };
        assert_eq!(layout.render(), "list = [\"v0\", \"v1\"]\nafter = true\n");
        assert!(Layout::all().len() > 30);
    }

    /// The whole document after removing `key` from `toml`.
    fn after_removing(toml: &str, key: &str) -> String {
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");
        let key = Keyspec::from_str(key).expect("test key should be valid");
        remove_key(&mut doc, &key).expect("the key exists");
        let after = doc.to_string();
        after
            .parse::<DocumentMut>()
            .unwrap_or_else(|e| panic!("not valid toml: {e}\n{after}"));
        after
    }

    #[test]
    fn a_file_header_survives_the_removal_of_what_is_below_it() {
        let header = "# Managed by ops. See docs/config.md\n\n";

        // It moves to the next line of the table's body,
        let toml = format!("{header}first = 1\nsecond = 2\n");
        assert_eq!(after_removing(&toml, "first"), format!("{header}second = 2\n"));
        // or to the next header when the body is empty,
        let toml = format!("{header}first = 1\n\n[table]\nk = 1\n");
        assert_eq!(after_removing(&toml, "first"), format!("{header}[table]\nk = 1\n"));
        // or stays where it is when the file has nothing else.
        let toml = format!("{header}first = 1\n");
        assert_eq!(after_removing(&toml, "first"), "# Managed by ops. See docs/config.md\n");

        // The same goes for a table, an array of tables, and one entry of an array.
        let toml = format!("{header}# about pkg\n[pkg]\nname = \"x\"\n\n[other]\nk = 1\n");
        assert_eq!(after_removing(&toml, "pkg"), format!("{header}[other]\nk = 1\n"));
        let toml = format!("{header}[[s]]\nn = 1\n\n[[s]]\nn = 2\n\n[other]\nk = 1\n");
        assert_eq!(after_removing(&toml, "s"), format!("{header}[other]\nk = 1\n"));
        assert_eq!(
            after_removing(&toml, "s[0]"),
            format!("{header}[[s]]\nn = 2\n\n[other]\nk = 1\n")
        );

        // And for keys spelled with dots, which are lines in the enclosing body.
        let toml = format!("{header}a.b = 1\na.c = 2\nz = 3\n");
        assert_eq!(after_removing(&toml, "a.b"), format!("{header}a.c = 2\nz = 3\n"));
        assert_eq!(after_removing(&toml, "a"), format!("{header}z = 3\n"));
        let toml = format!("{header}a.b.c = 1\nz = 3\n");
        assert_eq!(after_removing(&toml, "a.b.c"), format!("{header}z = 3\n"));
    }

    #[test]
    fn comments_attached_to_a_removed_key_go_with_it() {
        let toml = "# header\n\n# about first\nfirst = 1 # beside first\n# about second\nsecond = 2\n";
        assert_eq!(
            after_removing(toml, "first"),
            "# header\n\n# about second\nsecond = 2\n"
        );

        // A section comment in the middle of a table stays in the middle.
        let toml = "[a]\nx = 1\n\n# section\n\ny = 2\nz = 3\n\n[b]\nk = 1\n";
        assert_eq!(
            after_removing(toml, "a.y"),
            "[a]\nx = 1\n\n# section\n\nz = 3\n\n[b]\nk = 1\n"
        );
        assert_eq!(
            after_removing(&after_removing(toml, "a.y"), "a.z"),
            "[a]\nx = 1\n\n# section\n\n[b]\nk = 1\n"
        );

        // Blank lines alone are spacing, and are not carried anywhere.
        assert_eq!(after_removing("a = 1\n\nb = 2\n\nc = 3\n", "b"), "a = 1\n\nc = 3\n");
    }

    #[test]
    fn removing_from_an_inline_table_leaves_every_other_comment_where_it_was() {
        let toml = "t = {\n    a = 1, # ca\n    b = 2, # cb\n    c = 3, # cc\n}\n";
        assert_eq!(
            after_removing(toml, "t.a"),
            "t = {\n    b = 2, # cb\n    c = 3, # cc\n}\n"
        );
        assert_eq!(
            after_removing(toml, "t.b"),
            "t = {\n    a = 1, # ca\n    c = 3, # cc\n}\n"
        );
        assert_eq!(
            after_removing(toml, "t.c"),
            "t = {\n    a = 1, # ca\n    b = 2, # cb\n}\n"
        );

        let toml = "t = { a = 1, b = 2, c = 3 }\n";
        assert_eq!(after_removing(toml, "t.a"), "t = { b = 2, c = 3 }\n");
        assert_eq!(after_removing(toml, "t.b"), "t = { a = 1, c = 3 }\n");
        assert_eq!(after_removing(toml, "t.c"), "t = { a = 1, b = 2 }\n");
        assert_eq!(after_removing("t = { a = 1 }\n", "t.a"), "t = {}\n");
    }

    /// The whole document after setting `key` to the integer 5 in `toml`.
    fn after_setting(toml: &str, key: &str) -> String {
        let mut doc = toml.parse::<DocumentMut>().expect("test doc should be valid toml");
        let key = Keyspec::from_str(key).expect("test key should be valid");
        crate::ops::set_key(&mut doc, &key, &Value::from(5)).expect("the key can be set");
        let after = doc.to_string();
        after
            .parse::<DocumentMut>()
            .unwrap_or_else(|e| panic!("not valid toml: {e}\n{after}"));
        after
    }

    #[test]
    fn a_key_added_to_an_inline_table_follows_its_layout() {
        assert_eq!(
            after_setting("t = {\n    a = 1, # ca\n    b = 2, # cb\n}\n", "t.c"),
            "t = {\n    a = 1, # ca\n    b = 2, # cb\n    c = 5,\n}\n"
        );
        assert_eq!(
            after_setting("t = {\n    a = 1, # ca\n    b = 2 # cb\n}\n", "t.c"),
            "t = {\n    a = 1, # ca\n    b = 2, # cb\n    c = 5\n}\n"
        );
        assert_eq!(
            after_setting("t = { a = 1, b = 2 }\n", "t.c"),
            "t = { a = 1, b = 2, c = 5 }\n"
        );
        assert_eq!(after_setting("t = {a = 1}\n", "t.c"), "t = {a = 1, c = 5}\n");
        assert_eq!(after_setting("t = {}\n", "t.c"), "t = { c = 5 }\n");
        // Setting a key that is already there moves nothing.
        assert_eq!(
            after_setting("t = {\n    a = 1, # ca\n    b = 2, # cb\n}\n", "t.a"),
            "t = {\n    a = 5, # ca\n    b = 2, # cb\n}\n"
        );
    }

    #[test]
    fn a_value_that_replaces_a_table_reads_as_a_key_line() {
        // It used to come out as `t= 5`, without the comment.
        assert_eq!(
            after_setting("a = 1\n\n# about t\n[t]\nk = 1\n\n[u]\nj = 2\n", "t"),
            "a = 1\n\n# about t\nt = 5\n\n[u]\nj = 2\n"
        );
        assert_eq!(
            after_setting("# file header\n\n# about t\n[t]\nk = 1\n\n[u]\nj = 2\n", "t"),
            "# file header\n\n# about t\nt = 5\n\n[u]\nj = 2\n"
        );
        assert_eq!(
            after_setting("\n[t]\nk = 1\n\n[u]\nj = 2\n", "t"),
            "t = 5\n\n[u]\nj = 2\n"
        );
        assert_eq!(after_setting("[[s]]\nn = 1\n\n[[s]]\nn = 2\n", "s"), "s = 5\n");
    }

    #[test]
    fn removing_the_only_element_leaves_a_valid_empty_array() {
        // Blanking the element in place used to write `a = [, # only`.
        assert_eq!(after_removing("a = [\n    \"x\", # only\n]\n", "a[0]"), "a = [\n]\n");
        assert_eq!(after_removing("a = [ \"x\" ]\n", "a[0]"), "a = []\n");
        assert_eq!(after_removing("a = [\"x\",]\n", "a[0]"), "a = []\n");
    }

    #[test]
    fn comments_set_apart_by_a_blank_line_are_detached() {
        assert_eq!(detached_comments("# header\n\n"), Some("# header"));
        assert_eq!(detached_comments("# header\n\n# about it\n"), Some("# header"));
        assert_eq!(detached_comments("\n# section\n\n  "), Some("\n# section"));
        assert_eq!(detached_comments("# header\r\n\r\n"), Some("# header"));
        // Attached comments, blank lines alone, and indentation are not.
        assert_eq!(detached_comments("# about it\n"), None);
        assert_eq!(detached_comments("\n\n"), None);
        assert_eq!(detached_comments("\n# about it\n"), None);
        assert_eq!(detached_comments("    "), None);
        assert_eq!(detached_comments(""), None);
    }
}
