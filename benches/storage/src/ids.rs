use std::{fs, path::Path};

use duckdb::{Config, Connection};

use crate::{
    dataset::empty_folder,
    error::Error,
    home::{Home, Saved},
    output::{mebibytes, print_table},
};

/// What every table calls the agent's own ID.
const COLUMN: &str = "external_id";

/// Writes each table that has IDs to a file of its own, once with them and once without.
pub fn print(home: &Home, scratch: &Path) -> Result<(), Error> {
    empty_folder(scratch)?;
    let connection = Connection::open_in_memory_with_flags(Config::default().enable_autoload_extension(false)?)?;
    let copy = home.saved_copy(Saved::Dataset);
    connection.execute_batch(&format!("ATTACH '{}' AS copy (READ_ONLY)", quoted(&copy)))?;
    let mut tables = connection.prepare(
        "SELECT table_name FROM duckdb_columns() WHERE database_name = 'copy' AND column_name = ? ORDER BY 1",
    )?;
    let tables = tables
        .query_map([COLUMN], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;

    let mut rows = Vec::new();
    let mut total = 0;
    for table in &tables {
        let size = |columns: &str| {
            let file = scratch.join("table.duckdb");
            connection.execute_batch(&format!(
                "ATTACH '{}' AS only_table;
                 CREATE TABLE only_table.{table} AS SELECT {columns} FROM copy.{table};
                 CHECKPOINT only_table;
                 DETACH only_table;",
                quoted(&file)
            ))?;
            let size = fs::metadata(&file)?.len();
            fs::remove_file(&file)?;
            Ok::<_, Error>(size)
        };
        let ids = size("*")?.saturating_sub(size(&format!("* EXCLUDE ({COLUMN})"))?);
        let count: i64 = connection.query_row(&format!("SELECT count(*) FROM copy.{table}"), [], |row| row.get(0))?;
        total += ids;
        rows.push(vec![table.clone(), count.to_string(), mebibytes(ids)]);
    }
    rows.push(vec!["together".to_owned(), String::new(), mebibytes(total)]);

    println!("## IDs in the copy\n");
    println!(
        "What the agent's own IDs add to the copy, in MiB: how much larger a file with only that table is than one \
         without its IDs. DuckDB's files grow by 0.25 MiB at a time.\n"
    );
    print_table(1, &["Table", "Rows", "IDs"], rows);
    Ok(())
}

fn quoted(path: &Path) -> String {
    path.display().to_string().replace('\'', "''")
}
