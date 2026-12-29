use std::collections::HashMap;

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
        _ => "Not known".to_owned(),
    };
    groups.map(name).collect()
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
        assert_eq!(names_of([Group::Model(None)].iter()), ["Model not known"]);
    }
}
