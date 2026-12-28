mod folder;
mod git;
mod machine;
#[cfg(test)]
pub(crate) mod tests;

use std::{
    collections::{HashMap, hash_map::Entry},
    path::Path,
};

use lustrum_model::{Batch, Project};

use folder::Folder;
use git::{Repository, Unreadable};
use machine::Located;
pub(crate) use machine::Machine;
pub use machine::{UnreachableSource, wsl_recorded};

/// Finds the projects and worktrees of one source's directories, from Git's files and without running Git.
///
/// It looks each directory up once if a repository is certain, and otherwise once for each batch, so that one made since
/// is noticed. Use the same one for a source throughout: where case doesn't matter, it gives every spelling of a deleted
/// folder the one it saw first.
#[derive(Debug)]
pub struct Resolver {
    machine: Machine,
    worktree_folder: &'static [&'static str],
    answers: HashMap<String, Option<Answer>>,
    repositories: HashMap<Folder, Result<Option<Repository>, Unreadable>>,
    spellings: HashMap<String, Folder>,
}

#[derive(Debug, Clone)]
struct Answer {
    project: Project,
    worktree: Option<String>,
    is_guess: bool,
}

/// Where an agent's own layout says that a directory belongs.
struct Layout {
    main: Folder,
    worktree: Folder,
}

impl Resolver {
    /// `worktree_folder` is where in a repository the agent keeps its worktrees, such as
    /// [`crate::claude_code::WORKTREE_FOLDER`].
    pub fn new(source: &Path, worktree_folder: &'static [&'static str]) -> Result<Self, UnreachableSource> {
        Ok(Self::on(Machine::of_source(source)?, worktree_folder))
    }

    fn on(machine: Machine, worktree_folder: &'static [&'static str]) -> Self {
        Self {
            machine,
            worktree_folder,
            answers: HashMap::new(),
            repositories: HashMap::new(),
            spellings: HashMap::new(),
        }
    }

    pub fn resolve(&mut self, batch: &mut Batch) {
        for session in &mut batch.sessions {
            let Some(answer) = session.start_directory.as_deref().and_then(|path| self.answer(path)) else {
                continue;
            };
            let project = Some(answer.project);
            if answer.is_guess {
                session.guessed_project = project;
            } else {
                session.project = project;
            }
        }
        let of_messages = batch.messages.iter_mut().map(|message| &mut message.location);
        let of_requests = batch.client_requests.iter_mut().map(|request| &mut request.location);
        for location in of_messages.chain(of_requests).flatten() {
            location.host = self.machine.host().map(str::to_owned);
            let Some(answer) = self.answer(&location.directory) else {
                continue;
            };
            if answer.is_guess {
                location.guessed_worktree = answer.worktree;
            } else {
                location.worktree = answer.worktree;
            }
        }
        self.forget_guesses();
    }

    fn forget_guesses(&mut self) {
        self.answers
            .retain(|_, answer| answer.as_ref().is_some_and(|answer| !answer.is_guess));
        self.repositories
            .retain(|_, found| matches!(found, Ok(Some(repository)) if repository.is_confirmed));
    }

    fn answer(&mut self, directory: &str) -> Option<Answer> {
        if let Some(answer) = self.answers.get(directory) {
            return answer.clone();
        }
        let answer = self.machine.read(directory).map(|directory| self.look_up(&directory));
        self.answers.insert(directory.to_owned(), answer.clone());
        answer
    }

    fn look_up(&mut self, directory: &Folder) -> Answer {
        let located = self.machine.locate(directory);
        let exists = located.exists();
        let layout = self.layout_of(directory);
        let found = self.search(directory, &located, layout.as_ref());
        match (found, layout) {
            (Ok(Some(repository)), _) if repository.is_confirmed => self.describe(&repository, !exists),
            (_, Some(layout)) => {
                let main = self.machine.locate(&layout.main).folder;
                let root = match self.repository_at(&main) {
                    Ok(Some(repository)) => repository.root,
                    Ok(None) | Err(Unreadable) => main,
                };
                let worktree = Some(self.machine.locate(&layout.worktree).folder);
                self.describe(&unconfirmed(root, worktree), true)
            }
            (Ok(Some(repository)), None) => self.describe(&repository, true),
            (Ok(None) | Err(Unreadable), None) => self.describe(&unconfirmed(located.folder, None), true),
        }
    }

    /// Looks upwards from the directory, or from its nearest parent that exists. One in the agent's layout is looked for
    /// no higher than its worktree, because anything found above it need not be the repository that the layout names.
    fn search(
        &mut self,
        directory: &Folder,
        located: &Located,
        layout: Option<&Layout>,
    ) -> Result<Option<Repository>, Unreadable> {
        let Some(start) = &located.nearest_existing else {
            return Ok(None);
        };
        let mut top = None;
        if let Some(Layout { worktree, .. }) = layout {
            if directory.names.len() - located.missing < worktree.names.len() {
                return Ok(None);
            }
            top = Some(self.machine.locate(worktree).folder).filter(|worktree| start.is_in(worktree));
        }
        for folder in start.ancestors() {
            if top.as_ref().is_some_and(|top| !folder.is_in(top)) {
                break;
            }
            if let Some(repository) = self.repository_at(&folder)? {
                return Ok(Some(repository));
            }
        }
        Ok(None)
    }

    fn repository_at(&mut self, folder: &Folder) -> Result<Option<Repository>, Unreadable> {
        match self.repositories.entry(folder.clone()) {
            Entry::Occupied(known) => known.get().clone(),
            Entry::Vacant(unknown) => unknown.insert(git::repository_at(&self.machine, folder)).clone(),
        }
    }

    /// A worktree can be made from another one, so the main repository is above the first and the worktree is the last.
    fn layout_of(&self, directory: &Folder) -> Option<Layout> {
        let length = self.worktree_folder.len();
        let ignores_case = self.machine.ignores_case(directory);
        let mut starts = directory
            .names
            .windows(length + 1)
            .enumerate()
            .filter(|(_, names)| {
                names
                    .iter()
                    .zip(self.worktree_folder)
                    .all(|(name, known)| name == known || (ignores_case && name.eq_ignore_ascii_case(known)))
            })
            .map(|(start, _)| start);
        let first = starts.next()?;
        let last = starts.next_back().unwrap_or(first);
        let up_to = |count| Folder {
            root: directory.root.clone(),
            names: directory.names.iter().take(count).cloned().collect(),
        };
        Some(Layout {
            main: up_to(first),
            worktree: up_to(last + length + 1),
        })
    }

    fn describe(&mut self, repository: &Repository, is_guess: bool) -> Answer {
        let root = self.spell(&repository.root, is_guess);
        let worktree = repository.worktree.as_ref();
        let root_path = root.to_string();
        let name = root.name().unwrap_or(&root_path);
        let name = name
            .strip_suffix(".git")
            .filter(|name| !name.is_empty())
            .unwrap_or(name);
        Answer {
            project: Project {
                host: self.machine.host().map(str::to_owned),
                display_name: name.to_owned(),
                root_path,
            },
            worktree: worktree.map(|worktree| self.spell(worktree, is_guess).to_string()),
            is_guess,
        }
    }

    fn spell(&mut self, folder: &Folder, is_guess: bool) -> Folder {
        if !self.machine.ignores_case(folder) {
            return folder.clone();
        }
        let known = self.spellings.entry(folder.to_string().to_lowercase());
        if is_guess {
            return known.or_insert_with(|| folder.clone()).clone();
        }
        known.insert_entry(folder.clone()).get().clone()
    }
}

fn unconfirmed(root: Folder, worktree: Option<Folder>) -> Repository {
    Repository {
        root,
        worktree,
        is_confirmed: false,
    }
}
