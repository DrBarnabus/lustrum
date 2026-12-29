use serde::{Deserialize, Serialize};

/// The models, branches and worktrees that a [`Filter`](crate::Filter) can name, each once.
///
/// A branch or worktree stays in it even if nothing counts for it any more, for example because what was recorded there
/// has since been corrected. A filter for it then finds nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterOptions {
    /// Those that were called, by name whatever its case.
    pub models: Vec<String>,
    /// By name, whatever its case. A filter for a branch matches it in every project.
    pub branches: Vec<String>,
    /// By path, whatever its case, and then by host.
    pub worktrees: Vec<WorktreeOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeOption {
    pub path: String,
    /// `None` for this machine. A filter for a worktree matches its path on every host.
    pub host: Option<String>,
}
