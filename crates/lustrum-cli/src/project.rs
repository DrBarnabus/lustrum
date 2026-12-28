//! A project as output has it.

use lustrum_model as model;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub name: String,
    pub path: String,
    /// `None` for this machine.
    pub host: Option<String>,
}

impl Project {
    pub fn of(project: &model::Project) -> Self {
        Self {
            name: project.display_name.clone(),
            path: project.root_path.clone(),
            host: project.host.clone(),
        }
    }

    /// Its name, with the host if that isn't this machine.
    pub fn label(&self) -> String {
        match &self.host {
            Some(host) => format!("{} on {host}", self.name),
            None => self.name.clone(),
        }
    }
}
