//! Which of the running sessions the filter lets through. Nothing is asked of the service for that.

use lustrum_format::exact_count;
use lustrum_model::{LivePicture, LiveSession, ProjectKey};

use crate::data::Chosen;

/// By its project and its sources, because all other conditions are about the past.
pub fn passes(chosen: &Chosen, session: &LiveSession) -> bool {
    let project = session.project.as_ref().map(|project| ProjectKey {
        root_path: project.root_path.clone(),
        host: project.host.clone(),
    });
    let sources = &chosen.sources;
    (chosen.projects.is_empty() || chosen.projects.contains(&project))
        && (sources.is_empty() || session.sources.iter().any(|source| sources.contains(source)))
}

/// How many are running, and how many of them pass if not all do.
pub fn count(chosen: &Chosen, picture: &LivePicture) -> String {
    let sessions = picture.sessions.values();
    let passing = sessions.filter(|session| passes(chosen, &session.summary)).count();
    let all = picture.sessions.len();
    if passing == all {
        format!("{} running", exact_count(all as u64))
    } else {
        format!("{} of {} running", exact_count(passing as u64), exact_count(all as u64))
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{LiveSessionUpdate, LiveUpdate, Project};

    use super::{super::testing::session, *};

    fn runs(id: &str, project: Option<&str>, sources: &[&str]) -> LiveSession {
        LiveSession {
            project: project.map(|name| Project {
                root_path: format!("/work/{name}"),
                host: None,
                display_name: name.to_owned(),
            }),
            sources: sources.iter().map(|source| (*source).to_owned()).collect(),
            ..session(id, None, 0)
        }
    }

    fn of_project(name: &str) -> Option<ProjectKey> {
        Some(ProjectKey {
            root_path: format!("/work/{name}"),
            host: None,
        })
    }

    #[test]
    fn both_conditions_have_to_hold_and_the_others_do_not_count() {
        let chosen = Chosen {
            projects: vec![of_project("tidewater"), None],
            sources: vec!["wsl".to_owned()],
            models: vec![Some("claude-opus-5-6".to_owned())],
            ..Chosen::default()
        };
        assert!(passes(&chosen, &runs("a", Some("tidewater"), &["windows", "wsl"])));
        assert!(passes(&chosen, &runs("a", None, &["wsl"])));
        assert!(!passes(&chosen, &runs("a", Some("tidewater"), &["windows"])));
        assert!(!passes(&chosen, &runs("a", Some("lantern-api"), &["wsl"])));
        assert!(!passes(&chosen, &runs("a", Some("tidewater"), &[])));

        let elsewhere = Project {
            root_path: "/work/tidewater".to_owned(),
            host: Some("quay".to_owned()),
            display_name: "tidewater".to_owned(),
        };
        let elsewhere = LiveSession {
            project: Some(elsewhere),
            ..runs("a", None, &["wsl"])
        };
        assert!(!passes(&chosen, &elsewhere));
    }

    #[test]
    fn the_count_only_names_all_of_them_if_some_are_left_out() {
        let mut picture = LivePicture::default();
        let chosen = Chosen {
            projects: vec![of_project("tidewater")],
            ..Chosen::default()
        };
        assert_eq!(count(&chosen, &picture), "0 running");

        let sessions = [
            runs("a", Some("tidewater"), &[]),
            runs("b", Some("tidewater"), &[]),
            runs("c", None, &[]),
        ];
        picture.apply(LiveUpdate {
            sessions: sessions
                .map(|summary| LiveSessionUpdate {
                    summary,
                    events: Vec::new(),
                    replaces_events: true,
                })
                .to_vec(),
            ended: Vec::new(),
        });
        assert_eq!(count(&Chosen::default(), &picture), "3 running");
        assert_eq!(count(&chosen, &picture), "2 of 3 running");
    }
}
