use std::io;

use super::*;
use file::Obstacle;

fn source(name: &str, path: &str) -> Source {
    Source {
        name: name.to_owned(),
        path: path.to_owned(),
    }
}

fn sources() -> Vec<Source> {
    vec![source("home", "/home/me/.claude"), source("shed", "/srv/shed")]
}

fn names(chosen: Result<Vec<Source>, Failure>) -> Vec<String> {
    chosen.unwrap().into_iter().map(|source| source.name).collect()
}

#[test]
fn a_name_chooses_one_source_and_none_chooses_all() {
    assert_eq!(names(chosen(None, sources())), ["home", "shed"]);
    assert_eq!(names(chosen(Some("shed"), sources())), ["shed"]);
}

#[test]
fn an_unknown_source_and_no_source_say_what_there_is() {
    for (named, sources, expected) in [
        (Some("barn"), sources(), "no source named barn"),
        (Some("barn"), Vec::new(), "no source named barn"),
        (None, Vec::new(), "no source is configured"),
    ] {
        let failure = format!("{:?}", chosen(named, sources).err().unwrap());

        assert!(failure.contains("code: 4") && failure.contains(expected), "{failure}");
    }
}

#[test]
fn every_outcome_has_a_line_and_a_name() {
    let root = if cfg!(windows) { r"C:\made\up" } else { "/made/up" };
    let file = file::path_in(Path::new(root));
    let shown = file.display();
    for (result, name, expected) in [
        (Ok(Outcome::Installed), "installed", format!("home: installed, {shown}")),
        (Ok(Outcome::Updated), "updated", format!("home: updated, {shown}")),
        (
            Ok(Outcome::UpToDate),
            "up_to_date",
            format!("home: up to date, {shown}"),
        ),
        (Ok(Outcome::Removed), "removed", format!("home: removed, {shown}")),
        (
            Ok(Outcome::NotInstalled),
            "not_installed",
            format!("home: not installed, {shown}"),
        ),
        (
            Err(Problem::InTheWay(file.clone(), Obstacle::NotOwnOrEdited)),
            "failed",
            format!(
                "home: failed. {shown} wasn't written by Lustrum, or was edited since, so it was left as it is. Move it \
                 away or delete it, then run this again."
            ),
        ),
    ] {
        let has_failed = result.is_err();

        let change = Change::new(source("home", root), result);

        let Block::Line(tone, line) = change.line() else {
            panic!("it isn't a line");
        };
        assert_eq!((change.outcome, line), (name, expected));
        assert_eq!((change.problem.is_some(), tone == Tone::Bad), (has_failed, has_failed));
    }
}

#[test]
fn a_failure_names_every_source_that_failed() {
    let denied = || Problem::Source("/srv".into(), io::ErrorKind::PermissionDenied.into());
    let changes = |results: Vec<Result<Outcome, Problem>>| Changes {
        sources: results
            .into_iter()
            .zip(["home", "shed", "barn"])
            .map(|(result, name)| Change::new(source(name, "/srv"), result))
            .collect(),
    };

    assert!(
        result_of(
            &changes(vec![Ok(Outcome::Installed), Ok(Outcome::UpToDate)]),
            "installed"
        )
        .is_ok()
    );

    let failed = result_of(
        &changes(vec![Err(denied()), Ok(Outcome::Installed), Err(denied())]),
        "installed",
    );
    let failure = format!("{:?}", failed.unwrap_err());
    assert!(
        failure.contains("code: 1") && failure.contains("couldn't be installed for home, barn"),
        "{failure}"
    );
}
