use std::{collections::HashMap, path::Path};

use rusqlite::{Connection, OpenFlags, types::Value};

/// What decides how rows are combined counts too, but not where a collector has got to.
const NOT_FACTS: [&str; 3] = ["id", "change_number", "checkpoint"];

/// Only what refers to one counts, because a row stays when what it was stored for turned out to be something else.
const LOOKUPS: [&str; 4] = ["descriptor", "location", "model", "tool"];

/// Random, or only about the database itself.
const NOT_COMPARED: [&str; 2] = ["meta", "write_run"];

struct Database(Connection);

impl Database {
    fn open(path: &Path) -> Self {
        Self(Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap())
    }

    fn column(&self, query: &str) -> Vec<String> {
        let mut statement = self.0.prepare(query).unwrap();
        let rows = statement.query_map([], |row| row.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn tables(&self) -> Vec<String> {
        self.column("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
    }

    fn rows(&self, table: &str) -> Vec<Vec<(String, Value)>> {
        let mut statement = self.0.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns: Vec<_> = statement.column_names().map(str::to_owned).collect();
        let rows = statement.query_map([], |row| {
            let columns = columns.iter().enumerate();
            columns
                .map(|(index, name)| Ok((name.clone(), row.get(index)?)))
                .collect()
        });
        rows.unwrap().map(Result::unwrap).collect()
    }

    /// The table that each column refers to.
    fn references(&self, table: &str) -> HashMap<String, String> {
        let query = format!(r#"SELECT "from" || ' ' || "table" FROM pragma_foreign_key_list('{table}')"#);
        let pairs = self.column(&query);
        pairs
            .iter()
            .map(|pair| pair.split_once(' ').unwrap())
            .map(|(column, table)| (column.to_owned(), table.to_owned()))
            .collect()
    }

    /// The columns that say which row it is, and for a lookup everything else that it says.
    fn description(&self, table: &str) -> Vec<String> {
        if LOOKUPS.contains(&table) {
            let columns = self.column(&format!("SELECT name FROM pragma_table_info('{table}')"));
            let columns = columns.into_iter();
            return columns.filter(|column| !NOT_FACTS.contains(&column.as_str())).collect();
        }
        self.column(&format!(
            "SELECT columns.name FROM pragma_index_list('{table}') AS keys, pragma_index_info(keys.name) AS columns
             WHERE keys.origin = 'u'"
        ))
    }
}

/// Every row of every table, with its change number but without its checkpoint.
pub fn contents(path: &Path) -> Vec<String> {
    let database = Database::open(path);
    let mut contents = Vec::new();
    for table in database.tables().into_iter().filter(|table| table != "write_run") {
        for mut row in database.rows(&table) {
            row.retain(|(column, _)| column != "checkpoint");
            contents.push(format!("{table} {row:?}"));
        }
    }
    contents
}

/// Every row, with natural keys in place of row IDs, so that the order in which it was stored makes no difference.
pub fn facts(path: &Path) -> Vec<String> {
    let database = Database::open(path);
    let mut names = HashMap::new();
    let mut facts = Vec::new();
    for table in database.tables() {
        if NOT_COMPARED.contains(&table.as_str()) || LOOKUPS.contains(&table.as_str()) {
            continue;
        }
        let references = database.references(&table);
        for row in database.rows(&table) {
            if row.contains(&("withdrawn".to_owned(), Value::Integer(1))) {
                continue;
            }
            let described = row
                .iter()
                .filter(|(column, _)| !NOT_FACTS.contains(&column.as_str()))
                .map(|(column, value)| {
                    let value = name(&database, &mut names, references.get(column), value);
                    format!("{column}: {value}")
                });
            facts.push(format!("{table} {}", described.collect::<Vec<_>>().join(", ")));
        }
    }
    facts.sort();
    facts
}

type Names = HashMap<(String, i64), String>;

fn name(database: &Database, names: &mut Names, table: Option<&String>, value: &Value) -> String {
    let (Some(table), Value::Integer(id)) = (table, value) else {
        return format!("{value:?}");
    };
    if let Some(name) = names.get(&(table.clone(), *id)) {
        return name.clone();
    }
    let key = database.description(table);
    let references = database.references(table);
    for row in database.rows(table) {
        let row: HashMap<_, _> = row.into_iter().collect();
        let Value::Integer(row_id) = row["id"] else {
            panic!("{table} has no ID");
        };
        let parts = key.iter();
        let parts: Vec<_> = parts
            .map(|column| name(database, names, references.get(column), &row[column]))
            .collect();
        names.insert((table.clone(), row_id), format!("{table}({})", parts.join(", ")));
    }
    names[&(table.clone(), *id)].clone()
}
