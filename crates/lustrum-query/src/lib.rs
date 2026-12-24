use duckdb as _;

#[cfg(test)]
mod tests {
    use duckdb::{Connection, Result};

    #[test]
    fn named_time_zone_follows_clock_changes() -> Result<()> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(
            "SET TimeZone = 'UTC';
             SET autoinstall_known_extensions = false;
             SET autoload_known_extensions = false;",
        )?;

        let local_times = connection
            .prepare(
                "SELECT strftime(timezone('Europe/London', instant), '%Y-%m-%d %H:%M')
                 FROM (VALUES
                     (TIMESTAMPTZ '2026-03-28 23:30:00+00'),
                     (TIMESTAMPTZ '2026-03-29 23:30:00+00'),
                     (TIMESTAMPTZ '2026-10-24 23:30:00+00'),
                     (TIMESTAMPTZ '2026-10-25 23:30:00+00')
                 ) AS events(instant)
                 ORDER BY instant",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>>>()?;

        assert_eq!(
            local_times,
            [
                "2026-03-28 23:30",
                "2026-03-30 00:30",
                "2026-10-25 00:30",
                "2026-10-25 23:30",
            ]
        );
        Ok(())
    }
}
