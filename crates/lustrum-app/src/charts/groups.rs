use std::collections::HashMap;

use lustrum_format::{branch_name, one_line};
use lustrum_model::{Group, Project};

pub fn names_of<'a>(groups: impl Iterator<Item = &'a Group> + Clone) -> Vec<String> {
    let mut projects: HashMap<&str, &Project> = HashMap::new();
    let mut shared = Vec::new();
    for group in groups.clone() {
        if let Group::Project(Some(project)) = group {
            let first = *projects.entry(&project.display_name).or_insert(project);
            if first != project {
                shared.push(&project.display_name);
            }
        }
    }
    let name = |group: &Group| match group {
        Group::Model(model) => model.clone().unwrap_or_else(|| "Model not known".to_owned()),
        Group::Project(Some(project)) if shared.contains(&&project.display_name) => {
            let Project {
                root_path,
                host,
                display_name,
            } = project;
            match host {
                Some(host) => format!("{display_name} ({root_path} on {host})"),
                None => format!("{display_name} ({root_path})"),
            }
        }
        Group::Project(Some(project)) => project.display_name.clone(),
        Group::Project(None) => "Project not known".to_owned(),
        Group::Branch { branch, .. } => branch.as_deref().map_or("Branch not known", branch_name).to_owned(),
        Group::MainThread => "Main thread".to_owned(),
        Group::SubagentType(kind) => kind.clone().unwrap_or_else(|| "Type not known".to_owned()),
        Group::Day(_) | Group::Skill(_) => "Not known".to_owned(),
    };
    let names = groups.map(name);
    names.map(|name| one_line(&name).into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_of_the_same_name_say_where_they_are() {
        let project = |root_path: &str, host: Option<&str>, display_name: &str| {
            Group::Project(Some(Project {
                root_path: root_path.to_owned(),
                host: host.map(str::to_owned),
                display_name: display_name.to_owned(),
            }))
        };
        let groups = [
            project("/home/sam/tidewater", None, "tidewater"),
            project("/srv/api", None, "api"),
            project("/home/sam/api", Some("buoy"), "api"),
            Group::Project(None),
        ];
        assert_eq!(
            names_of(groups.iter()),
            [
                "tidewater",
                "api (/srv/api)",
                "api (/home/sam/api on buoy)",
                "Project not known"
            ]
        );
        let unknown = [
            Group::Model(None),
            Group::Branch {
                project: None,
                branch: None,
            },
            Group::SubagentType(None),
        ];
        assert_eq!(
            names_of(unknown.iter()),
            ["Model not known", "Branch not known", "Type not known"]
        );
    }

    #[test]
    fn a_name_is_on_one_line() {
        let branch = Group::Branch {
            project: None,
            branch: Some("fix\nthe \u{202e}pairing".to_owned()),
        };
        assert_eq!(names_of([branch].iter()), ["fix the pairing"]);
    }

    #[test]
    fn a_detached_checkout_is_not_called_by_the_name_of_a_branch() {
        let detached = Group::Branch {
            project: None,
            branch: Some("HEAD".to_owned()),
        };
        assert_eq!(names_of([detached].iter()), ["detached"]);
    }
}
