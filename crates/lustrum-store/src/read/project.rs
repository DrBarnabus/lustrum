use lustrum_model::Project;

use super::Snapshot;
use crate::ReadError;

impl Snapshot<'_> {
    /// Every project that a session belongs to, by name whatever its case, then path and host.
    pub fn projects(&self) -> Result<Vec<Project>, ReadError> {
        let mut statement = self.transaction.prepare_cached(
            "SELECT root_path, host, display_name FROM project
             WHERE id IN (SELECT project_id FROM session)",
        )?;
        let rows = statement.query_map([], |row| {
            let host: String = row.get("host")?;
            Ok(Project {
                root_path: row.get("root_path")?,
                host: (!host.is_empty()).then_some(host),
                display_name: row.get("display_name")?,
            })
        })?;
        let mut projects = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        // SQLite can only lower the case of ASCII letters.
        projects.sort_by_cached_key(|project| {
            let name = project.display_name.to_lowercase();
            (name, project.root_path.clone(), project.host.clone())
        });
        Ok(projects)
    }
}
