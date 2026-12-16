//! What a TOML file holds that this version of the mod doesn't know.

use std::collections::BTreeMap;

use toml::{Table, Value};

/// The fields of a read table that this version doesn't know, and those of the tables in it: put
/// back with [`Unknown::add_to`] when the table is written again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unknown {
    /// The unknown fields, whole.
    fields: BTreeMap<String, Value>,
    /// What tables this version knows hold besides, by name.
    within: BTreeMap<String, Unknown>,
}

impl Unknown {
    /// Nothing unknown.
    pub const fn new() -> Self {
        Self {
            fields: BTreeMap::new(),
            within: BTreeMap::new(),
        }
    }

    /// What `read` holds besides `known`, which is the same table as this version writes it right
    /// after reading it.
    pub fn of(read: &Table, known: &Table) -> Self {
        let mut unknown = Self::new();
        for (key, value) in read {
            match (value, known.get(key)) {
                (_, None) => {
                    unknown.fields.insert(key.clone(), value.clone());
                }
                (Value::Table(read), Some(Value::Table(known))) => {
                    let within = Self::of(read, known);
                    if !within.is_empty() {
                        unknown.within.insert(key.clone(), within);
                    }
                }
                // A value this version knows (arrays too: what's in them is its own).
                (_, Some(_)) => {}
            }
        }
        unknown
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.within.is_empty()
    }

    /// Puts the unknown fields back into `table`, about to be written. What `table` has wins, and
    /// what belonged to a table it no longer has (a vehicle that's gone) is dropped.
    pub fn add_to(&self, table: &mut Table) {
        for (key, value) in &self.fields {
            add_missing(table, key, value);
        }
        for (key, within) in &self.within {
            if let Some(Value::Table(table)) = table.get_mut(key) {
                within.add_to(table);
            }
        }
    }
}

/// Adds `value` to `table` as `key`, or, if both are tables, the fields `table`'s lacks.
fn add_missing(table: &mut Table, key: &str, value: &Value) {
    match (table.get_mut(key), value) {
        (None, _) => {
            table.insert(key.to_owned(), value.clone());
        }
        (Some(Value::Table(known)), Value::Table(fields)) => {
            for (key, value) in fields {
                add_missing(known, key, value);
            }
        }
        (Some(_), _) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        text.parse().unwrap()
    }

    fn added(unknown: &Unknown, text: &str) -> Table {
        let mut table = table(text);
        unknown.add_to(&mut table);
        table
    }

    #[test]
    fn nothing_unknown() {
        let read = table("a = 1\n[t]\nb = 2\n");
        let unknown = Unknown::of(&read, &read);
        assert!(unknown.is_empty());
        assert_eq!(added(&unknown, "a = 5\n"), table("a = 5\n"));
        assert_eq!(unknown, Unknown::new());
    }

    #[test]
    fn unknown_fields_and_tables_come_back() {
        let read = table("a = 1\nnew = [1, 2]\n[t]\nb = 2\nc = \"x\"\n[other]\nd = 1979-05-27\n");
        let unknown = Unknown::of(&read, &table("a = 1\n[t]\nb = 2\n"));
        assert_eq!(
            added(&unknown, "a = 7\n[t]\nb = 8\n"),
            table("a = 7\nnew = [1, 2]\n[t]\nb = 8\nc = \"x\"\n[other]\nd = 1979-05-27\n")
        );
    }

    #[test]
    fn what_is_written_wins() {
        // Skipped when read (it was the default), then set.
        let unknown = Unknown::of(&table("pinned = false\n"), &Table::new());
        assert_eq!(added(&unknown, "pinned = true\n"), table("pinned = true\n"));
    }

    #[test]
    fn fields_of_a_table_that_is_gone_are_dropped() {
        let unknown = Unknown::of(
            &table("[v.1]\na = 1\nnew = 2\n[v.2]\nnew = 3\n"),
            &table("[v.1]\na = 1\n"),
        );
        // The first was known and is gone; this version never knew the second.
        assert_eq!(added(&unknown, "[v]\n"), table("[v.2]\nnew = 3\n"));
        // It knows the second now, which keeps its fields.
        assert_eq!(
            added(&unknown, "[v.2]\na = 4\n"),
            table("[v.2]\na = 4\nnew = 3\n")
        );
    }

    #[test]
    fn a_field_of_another_type_is_left_as_written() {
        let unknown = Unknown::of(&table("[t]\na = 1\nnew = 2\n"), &table("[t]\na = 1\n"));
        assert_eq!(added(&unknown, "t = 3\n"), table("t = 3\n"));
    }
}
