//! The options that choose what is counted, which every command that adds numbers up shares.

use std::{
    env,
    path::{Path, PathBuf},
};

use clap::{Args, builder::NonEmptyStringValueParser};
use jiff::Timestamp;
use lustrum_model::{DateRange, Filter, Project, ProjectKey};
use lustrum_protocol::{Client, ClientError};

use crate::{
    connection,
    dates::{self, DateArgument, LocalZone},
    failure::Failure,
    output,
    paths::{self, Spelling},
};

/// An option that is given more than once matches any of its values. An empty one matches what has none, or whose isn't
/// known.
#[derive(Debug, Args)]
pub struct FilterArguments {
    /// The first day: today, 7d, 30d, all or YYYY-MM-DD.
    #[arg(long, value_name = "DATE", default_value = "30d")]
    since: DateArgument,
    /// The last day, written like --since. 7d and 30d name the same day as there, the first of that many days.
    #[arg(long, value_name = "DATE", default_value = "today")]
    until: DateArgument,
    /// Only this project, by its name or its path.
    #[arg(long, value_name = "NAME|PATH")]
    project: Vec<String>,
    /// Only work on this branch.
    #[arg(long, value_name = "BRANCH")]
    branch: Vec<String>,
    /// Only work in the worktree at this path.
    #[arg(long, value_name = "PATH")]
    worktree: Vec<String>,
    /// Only calls to this model.
    #[arg(long, value_name = "MODEL")]
    model: Vec<String>,
    /// Only what was collected from this source.
    #[arg(long, value_name = "NAME", value_parser = NonEmptyStringValueParser::new())]
    source: Vec<String>,
}

/// What the arguments mean.
#[derive(Debug)]
pub struct Chosen {
    pub filter: Filter,
    /// Those that `filter` has the keys of.
    pub projects: Vec<Project>,
    /// Those that were named, each in one spelling, with an empty one for none.
    pub worktrees: Vec<String>,
    /// Says what a value of `--project` meant, if that may not be what was expected.
    pub notes: Vec<String>,
}

/// A period that leaves out less than the one that was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WiderPeriod {
    AllTime,
    WithoutUntil,
}

impl WiderPeriod {
    /// What to try, as a hint words it.
    pub fn options(self) -> &'static str {
        match self {
            Self::AllTime => "--since all",
            Self::WithoutUntil => "without --until",
        }
    }
}

/// The answer to a question about what the arguments chose.
pub struct Answered<T> {
    pub chosen: Chosen,
    pub answer: T,
    /// The names of the sources that are configured, if [`FilterArguments::check_sources`] needs them.
    configured: Option<Vec<String>>,
}

impl<T> Answered<T> {
    pub fn configured(&mut self) -> Option<Vec<String>> {
        self.configured.take()
    }
}

impl FilterArguments {
    /// Asks the service about what the arguments mean, and warns where that may not be what was expected.
    pub fn ask<T>(
        &self,
        zone: &LocalZone,
        question: impl Fn(&Client, Filter) -> Result<T, ClientError>,
    ) -> Result<Answered<T>, Failure> {
        let now = Timestamp::now();
        let answered = connection::ask(|client| {
            let projects: Vec<Project> = if self.needs_projects() {
                client.projects(None)?.wait()?.value
            } else {
                Vec::new()
            };
            let chosen = match self.choose(&projects, zone, now) {
                Ok(chosen) => chosen,
                Err(failure) => return Ok(Err(failure)),
            };
            let answer = question(client, chosen.filter.clone())?;
            let configured = if self.needs_sources() {
                let status = client.status()?.wait()?.value;
                Some(status.sources.into_iter().map(|source| source.name).collect())
            } else {
                None
            };
            Ok(Ok(Answered {
                chosen,
                answer,
                configured,
            }))
        })??;
        for note in &answered.chosen.notes {
            output::warn(note);
        }
        Ok(answered)
    }

    /// Warns of a named source that isn't configured, or fails if nothing was collected under such a name either.
    pub fn check_sources(&self, configured: Option<Vec<String>>, is_empty: bool) -> Result<(), Failure> {
        let Some(configured) = configured else {
            return Ok(());
        };
        let unknown = self.unknown_sources(&configured);
        if unknown.is_empty() {
            return Ok(());
        }
        if is_empty {
            return Err(nothing_from(&unknown, &configured, self.wider_period()));
        }
        output::warn(&format!(
            "no source named {} is configured, so only what was collected under that name before counts",
            unknown.join(" or ")
        ));
        Ok(())
    }

    /// Whether [`Self::choose`] needs to know the projects.
    pub fn needs_projects(&self) -> bool {
        self.project.iter().any(|project| !project.is_empty())
    }

    /// Whether [`Self::unknown_sources`] needs to know the sources.
    pub fn needs_sources(&self) -> bool {
        !self.source.is_empty()
    }

    /// The sources that were named and aren't among those that are configured. What was collected under such a name stays.
    pub fn unknown_sources(&self, configured: &[String]) -> Vec<String> {
        let unknown = self.source.iter().filter(|source| !configured.contains(source));
        unknown.cloned().collect()
    }

    /// `projects` are all that are known, if [`Self::needs_projects`], and otherwise aren't looked at.
    pub fn choose(&self, projects: &[Project], zone: &LocalZone, now: Timestamp) -> Result<Chosen, Failure> {
        let today = dates::today_in(&zone.zone, now);
        let dates = DateRange {
            first: self.since.day(today),
            last: self.until.day(today),
        };
        if let (Some(first), Some(last)) = (dates.first, dates.last)
            && first > last
        {
            return Err(Failure::invalid(
                format!("the first day, {first} from --since, is after the last, {last} from --until"),
                "--since is 30d unless given, so give one that isn't after --until.",
            ));
        }
        let current = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut filter = Filter::new(zone.name.clone(), dates);
        let mut chosen = Vec::new();
        let mut notes = Vec::new();
        for value in &self.project {
            if value.is_empty() {
                filter.projects.push(None);
                continue;
            }
            let (matches, meant) = matching(value, projects, &current)?;
            let new: Vec<_> = matches.iter().filter(|project| !chosen.contains(**project)).collect();
            if new.is_empty() {
                continue;
            }
            let places: Vec<_> = matches.iter().map(|project| place(project)).collect();
            let places = places.join(", ");
            let count = matches.len();
            match meant {
                Meant::Inside => notes.push(format!("{value} is inside {places}, so that counts")),
                Meant::Name if count > 1 => {
                    notes.push(format!(
                        "{count} projects are named {value}, and all of them count: {places}"
                    ));
                }
                Meant::Path if count > 1 => {
                    notes.push(format!(
                        "{count} projects are at {value}, and all of them count: {places}"
                    ));
                }
                Meant::Name | Meant::Path => {}
            }
            chosen.extend(new.into_iter().map(|&project| project.clone()));
        }
        filter.projects.extend(chosen.iter().map(|project| {
            Some(ProjectKey {
                root_path: project.root_path.clone(),
                host: project.host.clone(),
            })
        }));
        filter.branches = named(&self.branch);
        let mut worktrees = Vec::new();
        for value in &self.worktree {
            if value.is_empty() {
                filter.worktrees.push(None);
                worktrees.push(String::new());
                continue;
            }
            let full = paths::full(value, &current);
            let full = paths::checkout_around(&full).unwrap_or(full);
            let spellings = paths::spellings(&full);
            worktrees.extend(spellings.first().map(|spelling| spelling.path.clone()));
            filter
                .worktrees
                .extend(spellings.into_iter().map(|spelling| Some(spelling.path)));
        }
        filter.models = named(&self.model);
        filter.sources.clone_from(&self.source);
        Ok(Chosen {
            filter,
            projects: chosen,
            worktrees,
            notes,
        })
    }

    /// What to try for a period that leaves out less, if this one leaves out anything.
    pub fn wider_period(&self) -> Option<WiderPeriod> {
        if self.since != DateArgument::All {
            Some(WiderPeriod::AllTime)
        } else {
            self.is_limited().then_some(WiderPeriod::WithoutUntil)
        }
    }

    /// Whether the period leaves out anything that was collected.
    pub fn is_limited(&self) -> bool {
        self.since != DateArgument::All || !matches!(self.until, DateArgument::All | DateArgument::Last(1))
    }

    /// The conditions other than the dates, or `None` if there are none. Projects and worktrees are those that are
    /// counted, whatever was typed to mean them.
    pub fn describe(&self, chosen: &Chosen) -> Option<String> {
        let no_project = self.project.iter().filter(|value| value.is_empty()).map(String::clone);
        let projects: Vec<_> = no_project
            .chain(
                chosen
                    .projects
                    .iter()
                    .map(|project| format!("{} ({})", project.display_name, place(project))),
            )
            .collect();
        let conditions: Vec<_> = [
            ("project", &projects),
            ("branch", &self.branch),
            ("worktree", &chosen.worktrees),
            ("model", &self.model),
            ("source", &self.source),
        ]
        .into_iter()
        .filter(|(_, values)| !values.is_empty())
        .map(|(name, values)| {
            let values: Vec<_> = values
                .iter()
                .map(|value| if value.is_empty() { "(none)" } else { value })
                .collect();
            format!("{name} {}", values.join(" or "))
        })
        .collect();
        (!conditions.is_empty()).then(|| conditions.join("; "))
    }
}

fn nothing_from(unknown: &[String], configured: &[String], wider_period: Option<WiderPeriod>) -> Failure {
    let (in_this_period, try_wider) = match wider_period {
        Some(WiderPeriod::AllTime) => (" in this period", "Try --since all, without --until. "),
        Some(WiderPeriod::WithoutUntil) => (" in this period", "Try without --until. "),
        None => ("", ""),
    };
    let sources = if configured.is_empty() {
        "No source is configured.".to_owned()
    } else {
        format!("The sources are: {}", configured.join(", "))
    };
    Failure::not_found(
        format!(
            "no source named {} is configured, and nothing that matches was collected from it{in_this_period}",
            unknown.join(" or ")
        ),
        format!("{try_wider}{sources}"),
    )
}

fn named(values: &[String]) -> Vec<Option<String>> {
    values
        .iter()
        .map(|value| (!value.is_empty()).then(|| value.clone()))
        .collect()
}

fn place(project: &Project) -> String {
    match &project.host {
        Some(host) => format!("{} on {host}", project.root_path),
        None => project.root_path.clone(),
    }
}

/// How a value of `--project` meant what it matched.
enum Meant {
    Name,
    Path,
    Inside,
}

/// Those of this name, or else those at this path, or else the innermost ones that the folder is in.
fn matching<'a>(value: &str, projects: &'a [Project], current: &Path) -> Result<(Vec<&'a Project>, Meant), Failure> {
    let name = value.to_lowercase();
    let of_name: Vec<_> = projects
        .iter()
        .filter(|project| project.display_name.to_lowercase() == name)
        .collect();
    if !of_name.is_empty() {
        return Ok((of_name, Meant::Name));
    }
    let is_path = value.starts_with('.') || value.contains(['/', '\\']) || paths::is_windows(value);
    if is_path {
        let spellings = paths::spellings(&paths::full(value, current));
        let is_on_its_host =
            |spelling: &Spelling, project: &Project| spelling.host.is_none() || spelling.host == project.host;
        let at_path: Vec<_> = projects
            .iter()
            .filter(|project| {
                spellings
                    .iter()
                    .any(|spelling| is_on_its_host(spelling, project) && is_same_path(project, &spelling.path))
            })
            .collect();
        if !at_path.is_empty() {
            return Ok((at_path, Meant::Path));
        }
        let around: Vec<_> = projects
            .iter()
            .filter(|project| {
                spellings
                    .iter()
                    .any(|spelling| is_on_its_host(spelling, project) && is_folder_of(spelling, project))
            })
            .collect();
        let depth = |project: &Project| comparable(project, &project.root_path).len();
        if let Some(innermost) = around.iter().map(|project| depth(project)).max() {
            let innermost = around.into_iter().filter(|project| depth(project) == innermost);
            return Ok((innermost.collect(), Meant::Inside));
        }
    }
    Err(Failure::not_found(
        format!("there is no project with the name or path {value}"),
        "`lustrum report --by project --since all` lists the projects.",
    ))
}

/// Whether it is a folder that exists, inside the project, and not in another repository that is inside it. A worktree has
/// a file called `.git`, and a repository of its own a folder.
fn is_folder_of(spelling: &Spelling, project: &Project) -> bool {
    let Some(folder) = spelling.folder.as_deref().filter(|folder| folder.is_dir()) else {
        return false;
    };
    let names = |path: &str| path.split(['/', '\\']).filter(|name| !name.is_empty()).count();
    let below_the_root = names(&spelling.path).saturating_sub(names(&project.root_path));
    is_inside(&spelling.path, project)
        && !folder
            .ancestors()
            .take(below_the_root)
            .any(|between| between.join(".git").is_dir())
}

/// Windows takes either slash and any case. So does macOS for case, for its own folders.
fn comparable(project: &Project, path: &str) -> String {
    let root = &project.root_path;
    let is_windows = paths::is_windows(root);
    let ignores_case = is_windows || (cfg!(target_os = "macos") && project.host.is_none());
    let path = if is_windows {
        path.replace('/', r"\").trim_end_matches('\\').to_owned()
    } else {
        path.trim_end_matches('/').to_owned()
    };
    if ignores_case { path.to_lowercase() } else { path }
}

fn is_same_path(project: &Project, path: &str) -> bool {
    comparable(project, &project.root_path) == comparable(project, path)
}

fn is_inside(path: &str, project: &Project) -> bool {
    let root = comparable(project, &project.root_path);
    let rest = comparable(project, path);
    rest.strip_prefix(&root)
        .is_some_and(|rest| rest.starts_with(['/', '\\']))
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use jiff::tz::TimeZone;

    use super::*;

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        filters: FilterArguments,
    }

    fn filters(arguments: &[&str]) -> FilterArguments {
        Command::parse_from([&["command"], arguments].concat()).filters
    }

    fn project(name: &str, root_path: &str, host: Option<&str>) -> Project {
        Project {
            root_path: root_path.to_owned(),
            host: host.map(str::to_owned),
            display_name: name.to_owned(),
        }
    }

    fn choose(arguments: &[&str], projects: &[Project]) -> Result<Chosen, Failure> {
        let zone = LocalZone {
            zone: TimeZone::UTC,
            name: "UTC".to_owned(),
        };
        filters(arguments).choose(projects, &zone, "2026-12-28T12:00:00Z".parse().unwrap())
    }

    fn paths(arguments: &[&str], projects: &[Project]) -> Vec<String> {
        let chosen = choose(arguments, projects).unwrap();
        chosen.projects.iter().map(place).collect()
    }

    #[test]
    fn the_period_is_the_last_30_days_unless_it_is_given() {
        for (arguments, first, last) in [
            (&[][..], Some("2026-11-29"), Some("2026-12-28")),
            (&["--since", "today"], Some("2026-12-28"), Some("2026-12-28")),
            (&["--since", "all", "--until", "all"], None, None),
            (
                &["--since", "2026-01-02", "--until", "7d"],
                Some("2026-01-02"),
                Some("2026-12-22"),
            ),
        ] {
            let dates = choose(arguments, &[]).unwrap().filter.dates;

            assert_eq!(
                dates.first.map(|day| day.to_string()).as_deref(),
                first,
                "{arguments:?}"
            );
            assert_eq!(dates.last.map(|day| day.to_string()).as_deref(), last, "{arguments:?}");
        }
    }

    #[test]
    fn every_value_of_an_option_matches_and_an_empty_one_matches_what_has_none() {
        let filter = choose(
            &[
                "--branch",
                "main",
                "--branch",
                "",
                "--worktree",
                "",
                "--model",
                "a",
                "--model",
                "b",
                "--source",
                "home",
                "--project",
                "",
            ],
            &[],
        )
        .unwrap()
        .filter;

        assert_eq!(filter.branches, [Some("main".to_owned()), None]);
        assert_eq!(filter.worktrees, [None]);
        assert_eq!(filter.models, [Some("a".to_owned()), Some("b".to_owned())]);
        assert_eq!(filter.sources, ["home"]);
        assert_eq!(filter.projects, [None]);
    }

    #[test]
    fn a_name_matches_whatever_its_case_and_every_project_that_has_it() {
        let projects = [
            project("Orchard", "/srv/a/Orchard", None),
            project("orchard", "/home/me/orchard", Some("shed")),
            project("barn", "/srv/barn", None),
        ];

        let chosen = choose(&["--project", "ORCHARD", "--project", "orchard"], &projects).unwrap();

        assert_eq!(chosen.projects, projects.get(..2).unwrap());
        assert_eq!(chosen.notes.len(), 1);
        assert_eq!(chosen.filter.projects.len(), 2);
        assert_eq!(
            chosen.notes.first().unwrap(),
            "2 projects are named ORCHARD, and all of them count: /srv/a/Orchard, /home/me/orchard on shed"
        );
        assert!(choose(&["--project", "barn"], &projects).unwrap().notes.is_empty());
    }

    #[test]
    fn a_path_of_windows_matches_in_any_spelling_that_windows_takes() {
        let projects = [project("orchard", r"C:\dev\Orchard", None)];

        for given in [r"C:\dev\Orchard", "c:/dev/orchard/", r"C:\DEV\ORCHARD\"] {
            assert_eq!(paths(&["--project", given], &projects).len(), 1, "{given}");
        }
    }

    #[test]
    fn a_path_keeps_its_case_except_on_windows_and_for_the_own_folders_of_macos() {
        for host in [Some("shed"), None] {
            let projects = [project("orchard", "/lustrum-made-up/Orchard", host)];
            let in_other_case = choose(&["--project", "/lustrum-made-up/orchard"], &projects);

            assert_eq!(paths(&["--project", "/lustrum-made-up/Orchard/"], &projects).len(), 1);
            assert_eq!(
                in_other_case.is_ok(),
                cfg!(target_os = "macos") && host.is_none(),
                "{host:?}"
            );
        }
    }

    #[test]
    fn a_path_means_every_project_at_it_and_that_is_said() {
        let path = "/lustrum-made-up/orchard";
        let projects = [project("orchard", path, None), project("pears", path, Some("shed"))];

        let chosen = choose(&["--project", path], &projects).unwrap();

        assert_eq!(chosen.projects, projects);
        assert_eq!(
            chosen.notes,
            [format!(
                "2 projects are at {path}, and all of them count: {path}, {path} on shed"
            )]
        );
        assert!(choose(&["--project", path], &projects[..1]).unwrap().notes.is_empty());
    }

    #[test]
    fn a_relative_path_is_one_from_the_current_folder() {
        let here = paths::on_disk(&env::current_dir().unwrap().display().to_string());
        let projects = [project("orchard", &here, None)];

        for given in [".", "./src", "src/../."] {
            assert_eq!(paths(&["--project", given], &projects), [here.as_str()], "{given}");
        }
    }

    /// A folder that projects and folders inside them can be made in.
    struct Disk {
        _folder: tempfile::TempDir,
        top: String,
    }

    impl Disk {
        fn new(folders: &[&str]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let top = paths::on_disk(&folder.path().display().to_string());
            let disk = Self { _folder: folder, top };
            for folder in folders {
                std::fs::create_dir_all(disk.at(folder)).unwrap();
            }
            disk
        }

        fn at(&self, path: &str) -> String {
            paths::full(path, Path::new(&self.top))
        }
    }

    #[test]
    fn a_folder_inside_projects_means_the_innermost_one() {
        let disk = Disk::new(&[
            "home/orchard/src",
            "home/orchard/.claude/worktrees/pears",
            "home/orchards",
        ]);
        let projects = [
            project("home", &disk.at("home"), None),
            project("orchard", &disk.at("home/orchard"), None),
        ];

        for (given, root) in [
            ("home/orchard/src", "home/orchard"),
            ("home/orchard/.claude/worktrees/pears", "home/orchard"),
            ("home/orchards", "home"),
        ] {
            let given = disk.at(given);

            let chosen = choose(&["--project", &given], &projects).unwrap();

            let chosen_roots: Vec<_> = chosen.projects.iter().map(place).collect();
            assert_eq!(chosen_roots, [disk.at(root)], "{given}");
            assert_eq!(
                chosen.notes,
                [format!("{given} is inside {}, so that counts", disk.at(root))]
            );
        }
        assert!(choose(&["--project", &disk.top], &projects).is_err());
    }

    #[test]
    fn what_is_no_folder_that_exists_is_not_inside_a_project() {
        let disk = Disk::new(&["made-up/a/orchard"]);
        std::fs::write(disk.at("made-up/a/orchard/notes"), "made up\n").unwrap();
        let projects = [
            project("made-up", &disk.at("made-up"), None),
            project("orchard", &disk.at("made-up/a/orchard"), None),
        ];
        let current = disk.at("made-up/a/orchard");

        for given in [
            "owner/repo",
            "~/dev/shed",
            "./no-such-folder",
            r"no\such",
            "./notes",
            &disk.at("made-up/a/orchart"),
            "/lustrum-made-up/shed",
        ] {
            assert!(matching(given, &projects, Path::new(&current)).is_err(), "{given}");
        }
    }

    #[test]
    fn a_folder_of_another_repository_is_not_inside_the_project_around_it() {
        let disk = Disk::new(&["orchard/barn/.git", "orchard/barn/src", "orchard/pears/src"]);
        std::fs::write(disk.at("orchard/pears/.git"), "made up\n").unwrap();
        let projects = [project("orchard", &disk.at("orchard"), None)];

        for given in ["orchard/barn", "orchard/barn/src"] {
            assert!(choose(&["--project", &disk.at(given)], &projects).is_err(), "{given}");
        }
        assert_eq!(paths(&["--project", &disk.at("orchard/pears/src")], &projects).len(), 1);
    }

    #[test]
    fn a_folder_of_wsl_means_the_project_on_that_host() {
        let projects = [
            project("orchard", "/home/me/orchard", Some("ubuntu (WSL)")),
            project("orchard-too", "/home/me/orchard", None),
        ];
        let current = Path::new(r"\\wsl.localhost\Ubuntu\home\me\orchard");

        for given in [".", r"\\wsl$\Ubuntu\home\me\orchard"] {
            let (matches, _) = matching(given, &projects, current).unwrap();

            let hosts: Vec<_> = matches.iter().map(|project| project.host.as_deref()).collect();
            assert_eq!(hosts, [Some("ubuntu (WSL)")], "{given}");
        }
        let worktrees = choose(&["--worktree", r"\\wsl.localhost\Ubuntu\srv\pears"], &[]).unwrap();
        assert_eq!(worktrees.filter.worktrees, [Some("/srv/pears".to_owned())]);
    }

    #[test]
    fn a_folder_inside_a_worktree_means_the_worktree() {
        let disk = Disk::new(&["orchard/trees/pears/src"]);
        std::fs::write(disk.at("orchard/trees/pears/.git"), "made up\n").unwrap();

        let chosen = choose(&["--worktree", &disk.at("orchard/trees/pears/src")], &[]).unwrap();

        assert_eq!(chosen.filter.worktrees, [Some(disk.at("orchard/trees/pears"))]);
        assert_eq!(chosen.worktrees, [disk.at("orchard/trees/pears")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_worktree_is_asked_for_in_both_of_its_spellings() {
        let disk = Disk::new(&["real"]);
        std::os::unix::fs::symlink(disk.at("real"), disk.at("link")).unwrap();

        let chosen = choose(&["--worktree", &disk.at("link")], &[]).unwrap();

        assert_eq!(chosen.filter.worktrees, [Some(disk.at("real")), Some(disk.at("link"))]);
    }

    #[test]
    fn a_worktree_is_written_as_it_is_stored() {
        let worktrees = |given: &str| choose(&["--worktree", given], &[]).unwrap().filter.worktrees;

        for given in ["C:/lustrum-made-up/pears/", r"c:\lustrum-made-up\barn\..\pears"] {
            assert_eq!(
                worktrees(given),
                [Some(r"C:\lustrum-made-up\pears".to_owned())],
                "{given}"
            );
        }
        assert_eq!(worktrees("/srv/barn/../pears/"), [Some("/srv/pears".to_owned())]);
    }

    #[test]
    fn a_first_day_after_the_last_is_refused_with_both_dates() {
        let failure = choose(&["--until", "2026-11-10"], &[]).unwrap_err();

        let text = format!("{failure:?}");
        assert!(text.contains("2026-11-29") && text.contains("2026-11-10"), "{text}");
    }

    #[test]
    fn a_project_that_is_not_known_is_not_found() {
        assert!(choose(&["--project", "barn"], &[]).is_err());
    }

    #[test]
    fn only_conditions_that_were_given_are_described() {
        let projects = [project("orchard", "/srv/orchard", None)];
        let described = |arguments: &[&str]| filters(arguments).describe(&choose(arguments, &projects).unwrap());

        assert_eq!(described(&["--since", "7d"]), None);
        assert_eq!(
            described(&["--project", "ORCHARD", "--project", "", "--model", "b", "--model", ""]).as_deref(),
            Some("project (none) or orchard (/srv/orchard); model b or (none)")
        );
    }
}
