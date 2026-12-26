mod options;
mod secret;
mod shell;

use std::borrow::Cow;

use lustrum_model::{Tool, ToolKind};
use serde::Deserialize;
use serde_json::value::RawValue;
use url::Url;

use super::json::{Object, text};
use secret::looks_like_secret;
use shell::Shell;

/// The only parts of an input that a descriptor may be taken from.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Input<'a> {
    #[serde(borrow, deserialize_with = "text")]
    command: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    file_path: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    notebook_path: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    skill: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    subagent_type: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    url: Option<Cow<'a, str>>,
}

/// The tool, and the descriptor of a call to it. Nothing else may keep any part of a call's input.
pub fn describe(name: &str, input: Option<&RawValue>) -> (Tool, Option<String>) {
    let mcp_server = mcp_server(name);
    let tool = Tool {
        name: name.to_owned(),
        kind: if mcp_server.is_some() {
            ToolKind::Mcp
        } else {
            built_in_kind(name)
        },
        mcp_server: mcp_server.map(str::to_owned),
    };
    (tool, input.and_then(|input| descriptor(name, input)))
}

fn mcp_server(name: &str) -> Option<&str> {
    let (server, _) = name.strip_prefix("mcp__")?.split_once("__")?;
    (!server.is_empty()).then_some(server)
}

fn built_in_kind(name: &str) -> ToolKind {
    match name {
        "Bash" | "PowerShell" => ToolKind::Shell,
        "Read" => ToolKind::FileRead,
        "Edit" | "NotebookEdit" | "Write" => ToolKind::FileEdit,
        "Glob" | "Grep" => ToolKind::Search,
        "WebFetch" | "WebSearch" => ToolKind::Web,
        "AskUserQuestion" | "ExitPlanMode" => ToolKind::Question,
        "Agent" | "Task" | "Workflow" => ToolKind::Subagent,
        _ => ToolKind::Other,
    }
}

fn descriptor(name: &str, input: &RawValue) -> Option<String> {
    let describe: fn(Input<'_>) -> Option<String> = match name {
        "Bash" => |input| Some(Shell::Bash.describe(&input.command?)),
        "PowerShell" => |input| Some(Shell::PowerShell.describe(&input.command?)),
        "Edit" | "Read" | "Write" => |input| path(input.file_path?),
        "NotebookEdit" => |input| path(input.notebook_path?),
        "Skill" => |input| label(input.skill?),
        "Agent" | "Task" => |input| label(input.subagent_type?),
        "WebFetch" => |input| host(&input.url?),
        _ => return None,
    };
    let Object(input) = serde_json::from_str(input.get()).ok()?;
    describe(input)
}

fn path(path: Cow<'_, str>) -> Option<String> {
    let is_plausible = path.len() <= 4096 && !path.contains(char::is_control);
    is_plausible.then(|| path.into_owned())
}

/// The name of a skill or of a type of subagent, which may start with that of a plugin or folder.
fn label(name: Cow<'_, str>) -> Option<String> {
    let is_plausible = name.len() <= 128
        && (name.chars()).all(|character| character.is_alphanumeric() || "-_.:/".contains(character))
        && !name.split([':', '/']).any(looks_like_secret);
    is_plausible.then(|| name.into_owned())
}

/// A user name or password that isn't escaped can be taken for the host. Gives up if the URL shows that, which it doesn't
/// if that part looks like a host itself.
fn host(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    let host = url.host_str().filter(|host| host.contains('.') && host.len() <= 253)?;
    let has_credentials = !url.username().is_empty() || url.password().is_some();
    let (_, address) = text.split_once("://")?;
    let is_as_written = address
        .get(..host.len())
        .is_some_and(|written| written.eq_ignore_ascii_case(host));
    (matches!(url.scheme(), "http" | "https") && !has_credentials && is_as_written).then(|| host.to_owned())
}

/// Whether the result of a call to the tool can name a subagent or a workflow run that it started.
pub fn starts_agents(name: &str) -> bool {
    matches!(name, "Agent" | "Skill" | "Task" | "Workflow")
}
