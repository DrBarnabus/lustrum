use lustrum_model::{Location, Project};

use crate::{names, proportions, sample::Rng};

const PROJECTS: u64 = 3;
const SHARED_FILES: usize = 60;
pub const LOCAL_SOURCE: &str = "claude";
pub const SECOND_SOURCE: &str = "devbox";

#[derive(Clone)]
pub struct Workspace {
    pub project: Project,
    /// The first is the project's root. Each has its worktree, if it is in one.
    directories: Vec<(String, Option<String>)>,
    branches: Vec<String>,
    shared_files: Vec<String>,
    seen_files: Vec<String>,
    separator: &'static str,
}

impl Workspace {
    pub fn new(seed: u64, rng: &mut Rng, size: f64) -> Self {
        let host = rng
            .chance(proportions::SECOND_SOURCE_SESSIONS)
            .then(|| SECOND_SOURCE.to_owned());
        let choices: Vec<_> = (0..).zip(proportions::PROJECT_WEIGHTS.iter().copied()).collect();
        let number: u64 = rng.weighted(&choices).copied().unwrap_or(0);
        let shared = &mut Rng::new(seed, PROJECTS, number + u64::from(host.is_some()) * 1_000);
        let name = names::pair(shared);
        let (base, separator) = match host {
            Some(_) => ("/home/sam/code", "/"),
            None => ("C:\\dev\\repos", "\\"),
        };
        let root_path = format!("{base}{separator}{name}");
        let shared_files = (0..SHARED_FILES).map(|_| names::file(shared)).collect();
        let subdirectories: Vec<_> = (0..24)
            .map(|_| format!("crates{separator}{}", names::word(shared)))
            .collect();

        let mut drawn = |curve| {
            let rank = if rng.chance(proportions::FOLLOWS_SIZE) {
                size
            } else {
                rng.unit()
            };
            crate::sample::quantile(curve, rank).max(1)
        };
        let (directory_count, branch_count) = (drawn(proportions::DIRECTORIES), drawn(proportions::BRANCHES));

        let mut directories = vec![(root_path.clone(), None)];
        for _ in 1..directory_count {
            directories.push(if rng.chance(0.5) {
                let worktree = [&root_path, ".claude", "worktrees", &names::pair(rng)].join(separator);
                (worktree.clone(), Some(worktree))
            } else {
                let under = subdirectories.get(rng.below(subdirectories.len()));
                let under = under.map_or("docs", String::as_str);
                (format!("{root_path}{separator}{under}"), None)
            });
        }
        let branches = (0..branch_count)
            .map(|index| {
                if index == 0 && rng.chance(0.6) {
                    "main".to_owned()
                } else if rng.chance(0.02) {
                    "HEAD".to_owned()
                } else {
                    names::branch(rng)
                }
            })
            .collect();
        Self {
            project: Project {
                root_path,
                host,
                display_name: name,
            },
            directories,
            branches,
            shared_files,
            seen_files: Vec::new(),
            separator,
        }
    }

    pub fn source(&self) -> &'static str {
        match self.project.host {
            Some(_) => SECOND_SOURCE,
            None => LOCAL_SOURCE,
        }
    }

    pub fn root(&self) -> &str {
        &self.project.root_path
    }

    pub fn directory_count(&self) -> usize {
        self.directories.len()
    }

    pub fn branch_count(&self) -> usize {
        self.branches.len()
    }

    pub fn location(&self, directory: usize, branch: usize) -> Option<Location> {
        let (directory, worktree) = self.directories.get(directory % self.directories.len().max(1))?;
        Some(Location {
            host: self.project.host.clone(),
            directory: directory.clone(),
            branch: self.branches.get(branch % self.branches.len().max(1)).cloned(),
            worktree: worktree.clone(),
            guessed_worktree: None,
        })
    }

    pub fn file_path(&mut self, rng: &mut Rng) -> String {
        if !self.seen_files.is_empty() && rng.chance(proportions::PATH_SEEN_IN_SESSION) {
            let seen = self.seen_files.get(rng.skewed_below(self.seen_files.len()));
            if let Some(path) = seen {
                return path.clone();
            }
        }
        let file = match self.shared_files.get(rng.skewed_below(self.shared_files.len())) {
            Some(file) if rng.chance(proportions::PATH_SHARED_BETWEEN_SESSIONS) => file.clone(),
            _ => names::file(rng),
        };
        let path = format!(
            "{}{}{}",
            self.project.root_path,
            self.separator,
            file.replace('/', self.separator)
        );
        self.seen_files.push(path.clone());
        path
    }
}
