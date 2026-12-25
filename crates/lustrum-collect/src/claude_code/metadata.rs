use std::borrow::Cow;

use lustrum_model::{Thread, ThreadId, ThreadKey};
use serde::Deserialize;

use super::{
    json::{Object, text},
    report::RecordError,
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Metadata<'a> {
    #[serde(borrow, deserialize_with = "text")]
    agent_type: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    spawned_agent_type: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    task_kind: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    team_name: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    model: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    effort: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    parent_agent_id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    tool_use_id: Option<Cow<'a, str>>,
    spawn_depth: Option<u32>,
}

/// The agent type of a team member is free text, so it must never be used.
const TEAM_MEMBER: &str = "teammate";

pub fn describe(key: ThreadKey, json: &[u8]) -> Result<Thread, RecordError> {
    let Object(metadata): Object<Metadata<'_>> = serde_json::from_slice(json)?;
    let is_team_member =
        metadata.team_name.is_some() || metadata.task_kind.is_some_and(|kind| kind == "in_process_teammate");
    let subagent_type = if is_team_member {
        Some(metadata.spawned_agent_type.unwrap_or(Cow::Borrowed(TEAM_MEMBER)))
    } else {
        metadata.agent_type
    };
    Ok(Thread {
        key,
        subagent_type: subagent_type.map(Cow::into_owned),
        model: metadata.model.map(Cow::into_owned),
        effort: metadata.effort.map(Cow::into_owned),
        depth: metadata.spawn_depth,
        // One started by the main thread is only known as such from the main thread's own file.
        parent: metadata.parent_agent_id.map(|id| ThreadId::Subagent(id.into_owned())),
        spawning_tool_call: metadata.tool_use_id.map(Cow::into_owned),
    })
}
