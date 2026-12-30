//! How the page names a tool and what it was called with.

use std::borrow::Cow;

use lustrum_format::one_line;
use lustrum_model::{DescriptorChoice, Tool, ToolKind};

use crate::tool_rows;

/// What a call was made with, as far as it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Descriptor {
    /// A file, and the folder that it is in.
    File {
        name: String,
        folder: Option<String>,
    },
    Other(String),
    /// A shell command whose program isn't certain has the name of the shell as its descriptor.
    CommandNotKnown,
    NotRecorded,
}

impl Descriptor {
    pub fn of(tool: &Tool, descriptor: Option<&str>) -> Self {
        let line = |text: &str| one_line(text).into_owned();
        match (descriptor, tool.kind) {
            (None, _) => Self::NotRecorded,
            (Some(descriptor), ToolKind::Shell) if descriptor == tool.name => Self::CommandNotKnown,
            (Some(path), ToolKind::FileRead | ToolKind::FileEdit) => {
                let (folder, name) = split(path);
                Self::File {
                    name: line(name),
                    folder: folder.map(line),
                }
            }
            (Some(descriptor), _) => Self::Other(line(descriptor)),
        }
    }

    pub fn is_known(&self) -> bool {
        matches!(self, Self::File { .. } | Self::Other(_))
    }

    /// `kind` is what the descriptors of the tool are, as in [`kind`].
    pub fn name(&self, kind: &str) -> String {
        match self {
            Self::File { name, .. } | Self::Other(name) => name.clone(),
            Self::CommandNotKnown => "Command not known".to_owned(),
            Self::NotRecorded => format!("No {} recorded", in_a_sentence(kind)),
        }
    }

    /// Where it is clear what isn't known.
    pub fn short_name(&self) -> String {
        match self {
            Self::File { name, .. } | Self::Other(name) => name.clone(),
            Self::CommandNotKnown => "Not known".to_owned(),
            Self::NotRecorded => "Not recorded".to_owned(),
        }
    }
}

/// Splits at both separators, because a session of another machine can be read.
fn split(path: &str) -> (Option<&str>, &str) {
    match path.rsplit_once(['/', '\\']) {
        Some((folder, name)) if !name.is_empty() => (Some(folder).filter(|folder| !folder.is_empty()), name),
        _ => (None, path),
    }
}

/// What the descriptors of a tool are. Of one whose kind says nothing about that, they are named after the tool, as the
/// skills are.
pub fn kind(tool: &Tool) -> Cow<'_, str> {
    match tool.kind {
        ToolKind::Shell => "Command".into(),
        ToolKind::FileRead | ToolKind::FileEdit => "File".into(),
        ToolKind::Subagent => "Subagent type".into(),
        ToolKind::Web => "Host".into(),
        ToolKind::Search | ToolKind::Mcp | ToolKind::Question | ToolKind::Other => one_line(&tool.name),
    }
}

fn in_a_sentence(kind: &str) -> String {
    let mut letters = kind.chars();
    let first = letters.next().map(|first| first.to_lowercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// What the numbers of a choice are of, for a sentence.
pub fn subject(tool: &Tool, chosen: &DescriptorChoice) -> String {
    let (name, _) = tool_rows::name(tool);
    let descriptor = match chosen {
        DescriptorChoice::Any => return name,
        DescriptorChoice::Without => Descriptor::NotRecorded,
        DescriptorChoice::Only(descriptor) => Descriptor::of(tool, Some(descriptor)),
    };
    let words = descriptor.name(&kind(tool));
    match (descriptor.is_known(), tool.kind) {
        (true, ToolKind::Shell) => words,
        (true, _) => format!("{name} ({words})"),
        (false, _) => format!("{name} ({})", in_a_sentence(&words)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, kind: ToolKind) -> Tool {
        Tool {
            name: name.to_owned(),
            kind,
            mcp_server: None,
        }
    }

    fn only(descriptor: &str) -> DescriptorChoice {
        DescriptorChoice::Only(descriptor.to_owned())
    }

    #[test]
    fn a_command_that_is_not_known_is_told_from_none() {
        let shell = tool("PowerShell", ToolKind::Shell);
        let name = |descriptor| {
            let descriptor = Descriptor::of(&shell, descriptor);
            [descriptor.name(&kind(&shell)), descriptor.short_name()]
        };
        assert_eq!(name(Some("PowerShell")), ["Command not known", "Not known"]);
        assert_eq!(name(None), ["No command recorded", "Not recorded"]);
        assert_eq!(name(Some("cargo\ntest")), ["cargo test"; 2]);
        assert_eq!(subject(&shell, &only("PowerShell")), "PowerShell (command not known)");
        assert_eq!(
            subject(&shell, &DescriptorChoice::Without),
            "PowerShell (no command recorded)"
        );
        assert_eq!(subject(&shell, &only("git push")), "git push");
        assert_eq!(subject(&shell, &DescriptorChoice::Any), "PowerShell");
        let read = tool("Read", ToolKind::FileRead);
        assert_eq!(subject(&read, &only("/home/sam/pears/tree.rs")), "Read (tree.rs)");
    }

    #[test]
    fn a_name_like_that_of_the_tool_only_means_nothing_for_a_shell() {
        let agent = tool("Agent", ToolKind::Subagent);
        assert_eq!(
            Descriptor::of(&agent, Some("Agent")),
            Descriptor::Other("Agent".to_owned())
        );
    }

    #[test]
    fn files_have_their_folder_apart_on_every_system() {
        let read = tool("Read", ToolKind::FileRead);
        let parts = |path| match Descriptor::of(&read, Some(path)) {
            Descriptor::File { name, folder } => (name, folder),
            other => panic!("{other:?} isn't a file"),
        };
        let file = |name: &str, folder: Option<&str>| (name.to_owned(), folder.map(str::to_owned));
        assert_eq!(
            parts("/home/sam/pears/tree.rs"),
            file("tree.rs", Some("/home/sam/pears"))
        );
        assert_eq!(parts(r"C:\work\pears\tree.rs"), file("tree.rs", Some(r"C:\work\pears")));
        assert_eq!(parts("tree.rs"), file("tree.rs", None));
        assert_eq!(parts("/tree.rs"), file("tree.rs", None));
        assert_eq!(parts("/home/sam/"), file("/home/sam/", None));
    }

    #[test]
    fn descriptors_are_called_what_they_are() {
        let called = |name, of| kind(&tool(name, of)).into_owned();
        assert_eq!(called("Bash", ToolKind::Shell), "Command");
        assert_eq!(called("Write", ToolKind::FileEdit), "File");
        assert_eq!(called("Agent", ToolKind::Subagent), "Subagent type");
        assert_eq!(called("WebFetch", ToolKind::Web), "Host");
        assert_eq!(called("Skill", ToolKind::Other), "Skill");
    }
}
