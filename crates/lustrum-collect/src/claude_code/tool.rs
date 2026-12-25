use lustrum_model::{Tool, ToolKind};
use serde_json::value::RawValue;

/// The tool, and the descriptor of a call to it. Nothing else may keep any part of a call's input.
pub fn describe(name: &str, _input: Option<&RawValue>) -> (Tool, Option<String>) {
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
    (tool, None)
}

fn mcp_server(name: &str) -> Option<&str> {
    let (server, _) = name.strip_prefix("mcp__")?.split_once("__")?;
    (!server.is_empty()).then_some(server)
}

fn built_in_kind(name: &str) -> ToolKind {
    match name {
        "Bash" | "PowerShell" => ToolKind::Shell,
        "Edit" | "NotebookEdit" | "Read" | "Write" => ToolKind::File,
        "Glob" | "Grep" => ToolKind::Search,
        "WebFetch" | "WebSearch" => ToolKind::Web,
        "AskUserQuestion" | "ExitPlanMode" => ToolKind::Question,
        "Agent" | "Task" | "Workflow" => ToolKind::Subagent,
        _ => ToolKind::Other,
    }
}

/// Whether the result of a call to the tool can name a subagent or a workflow run that it started.
pub fn starts_agents(name: &str) -> bool {
    matches!(name, "Agent" | "Skill" | "Task" | "Workflow")
}
