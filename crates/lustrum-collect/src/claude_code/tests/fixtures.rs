//! Made-up records with the fields, order, types and quirks of real ones.

/// Stands in every field that holds content, so no test may ever find it in what the parser returns.
pub const CONTENT: &str = "Zebra: \\\"do not keep\\\"\\nthis";
/// The part of it that every way of reading it leaves in one piece.
pub const MARKER: &str = "Zebra";

pub const SESSION: &str = "5e550000-0000-4000-8000-000000000001";
pub const AGENT: &str = "a0b1c2d3e4f5a6b7c";
pub const OTHER_AGENT: &str = "a9081726354f5e6d7";

/// The free-text name of a team member, which is also its agent type and part of its ID.
pub const MEMBER_NAME: &str = "pear-picker";
pub const MEMBER: &str = "apear-picker-4d5e6f708192a3b4";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writer {
    Main,
    Subagent,
    Member,
}

pub use Writer::{Main, Member, Subagent};

/// A time on the day that the fixtures play on.
pub fn at(second: u32) -> String {
    format!("2026-03-02T10:{:02}:{:02}.250Z", second / 60, second % 60)
}

pub fn uuid(second: u32) -> String {
    format!("00000000-0000-4000-8000-{second:012}")
}

pub fn usage(input: u64, output: u64, cache_read: u64, written_5m: u64, written_1h: u64, thinking: u64) -> String {
    let written = written_5m + written_1h;
    let step = step(input, output, cache_read, written_5m, written_1h);
    format!(
        r#"{{"input_tokens":{input},"cache_creation_input_tokens":{written},"cache_read_input_tokens":{cache_read},"output_tokens":{output},"output_tokens_details":{{"thinking_tokens":{thinking}}},"server_tool_use":{{"web_search_requests":0,"web_fetch_requests":0}},"service_tier":"standard","cache_creation":{{"ephemeral_1h_input_tokens":{written_1h},"ephemeral_5m_input_tokens":{written_5m}}},"inference_geo":"global","iterations":[{step}],"speed":"standard","fallback_credit":null}}"#
    )
}

fn step(input: u64, output: u64, cache_read: u64, written_5m: u64, written_1h: u64) -> String {
    let written = written_5m + written_1h;
    format!(
        r#"{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":{cache_read},"cache_creation_input_tokens":{written},"cache_creation":{{"ephemeral_5m_input_tokens":{written_5m},"ephemeral_1h_input_tokens":{written_1h}}},"type":"message"}}"#
    )
}

/// Two steps with an advisor call between them. As in real records, the split of the cache writes at the top is only
/// that of the first step.
pub fn advised_usage() -> String {
    let first = step(10, 100, 5_000, 0, 700);
    let last = step(20, 300, 5_700, 40, 0);
    let advisor = r#"{"input_tokens":6000,"output_tokens":900,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0},"type":"advisor_message","model":"claude-larch-9"}"#;
    format!(
        r#"{{"input_tokens":30,"cache_creation_input_tokens":740,"cache_read_input_tokens":10700,"output_tokens":400,"output_tokens_details":{{"thinking_tokens":150}},"server_tool_use":{{"web_search_requests":0,"web_fetch_requests":0}},"service_tier":"standard","cache_creation":{{"ephemeral_1h_input_tokens":700,"ephemeral_5m_input_tokens":0}},"inference_geo":"global","iterations":[{first},{advisor},{last}],"speed":"standard","fallback_credit":null}}"#
    )
}

pub fn thinking() -> String {
    format!(r#"{{"type":"thinking","thinking":"{CONTENT}","signature":"{CONTENT}"}}"#)
}

pub fn text() -> String {
    format!(r#"{{"type":"text","text":"{CONTENT}"}}"#)
}

pub fn advisor_call() -> String {
    r#"{"type":"server_tool_use","id":"srvtoolu_01","name":"advisor","input":{},"caller":{"type":"direct"}}"#.to_owned()
}

pub fn tool_use(id: &str, name: &str, input: &str) -> String {
    format!(r#"{{"type":"tool_use","id":"{id}","name":"{name}","input":{input},"caller":{{"type":"direct"}}}}"#)
}

pub fn shell_input() -> String {
    format!(r#"{{"command":"{CONTENT}","description":"{CONTENT}"}}"#)
}

/// A call to every tool that has a descriptor. Its input holds content wherever the descriptor may not come from.
pub fn described_calls() -> Vec<(&'static str, String)> {
    let shell = format!(
        r#"{{"command":"cd orchard && PEARS='{CONTENT}' git commit -m '{CONTENT}'","description":"{CONTENT}","timeout":60000}}"#
    );
    vec![
        ("Bash", shell.clone()),
        ("PowerShell", shell),
        (
            "Read",
            r#"{"file_path":"/srv/orchard/pears.rs","offset":10,"limit":20}"#.to_owned(),
        ),
        (
            "Edit",
            format!(
                r#"{{"replace_all":false,"file_path":"/srv/orchard/pears.rs","old_string":"{CONTENT}","new_string":"{CONTENT}"}}"#
            ),
        ),
        (
            "Write",
            format!(r#"{{"file_path":"/srv/orchard/pears.rs","content":"{CONTENT}"}}"#),
        ),
        (
            "Agent",
            format!(
                r#"{{"description":"{CONTENT}","model":"alder","subagent_type":"general-purpose","effort":"medium","prompt":"{CONTENT}"}}"#
            ),
        ),
        (
            "Skill",
            format!(r#"{{"skill":"orchard:prune-trees","args":"{CONTENT}"}}"#),
        ),
        (
            "WebFetch",
            format!(r#"{{"url":"https://example.com:8443/{MARKER}?q={MARKER}#{MARKER}","prompt":"{CONTENT}"}}"#),
        ),
    ]
}

impl Writer {
    fn sidechain(self) -> &'static str {
        match self {
            Main => r#""isSidechain":false"#,
            Subagent | Member => r#""isSidechain":true"#,
        }
    }

    fn agent_id(self) -> String {
        match self {
            Main => String::new(),
            Subagent => format!(r#""agentId":"{AGENT}","#),
            Member => format!(r#""agentId":"{MEMBER}","#),
        }
    }

    fn ending(self) -> String {
        format!(
            r#""userType":"external","entrypoint":"cli","cwd":"C:\\dev\\orchard","sessionId":"{SESSION}","version":"9.1.4","gitBranch":"feature/pears""#
        )
    }

    pub fn reply(self, second: u32, message: &str, block: &str) -> String {
        self.reply_with(second, message, block, &usage(12, 340, 5_600, 78, 900, 150))
    }

    pub fn reply_with(self, second: u32, message: &str, block: &str, usage: &str) -> String {
        let agent_id = self.agent_id();
        format!(
            r#"{{"parentUuid":"{parent}",{sidechain},{agent_id}"message":{{"model":"claude-alder-9","id":"{message}","type":"message","role":"assistant","content":[{block}],"container":null,"stop_reason":"tool_use","stop_sequence":null,"stop_details":null,"usage":{usage},"input_transformations":[],"diagnostics":null,"context_management":null}},"serverClassifierRequest":"{CONTENT}","apiBlockIndex":0,"requestId":"req_01","requestRef":"r1","requestedModel":"claude-alder-9","promptCacheRequested":"1h","type":"assistant","attributionSkill":"prune-trees","uuid":"{uuid}","timestamp":"{time}","advisorModel":"claude-larch-9","effort":"high","perTurnEffort":"high","madeBy":"{CONTENT}",{ending}}}"#,
            parent = uuid(second.saturating_sub(1)),
            sidechain = self.sidechain(),
            uuid = uuid(second),
            time = at(second),
            ending = self.ending(),
        )
    }

    /// `details` are the fields between the time and the ones that end every record, each followed by a comma.
    pub fn user(self, second: u32, prompt: &str, details: &str) -> String {
        self.user_with(second, prompt, &format!(r#""{CONTENT}""#), details)
    }

    fn user_with(self, second: u32, prompt: &str, content: &str, details: &str) -> String {
        format!(
            r#"{{"parentUuid":"{parent}",{sidechain},"promptId":"{prompt}",{agent_id}"type":"user","message":{{"role":"user","content":{content}}},"uuid":"{uuid}","timestamp":"{time}",{details}{ending}}}"#,
            parent = uuid(second.saturating_sub(1)),
            sidechain = self.sidechain(),
            agent_id = self.agent_id(),
            uuid = uuid(second),
            time = at(second),
            ending = self.ending(),
        )
    }

    pub fn prompt(self, second: u32, prompt: &str) -> String {
        let details = format!(
            r#""permissionMode":"auto","origin":{{"kind":"human"}},"promptSource":"typed","turnOrigin":"human","turnPromptId":"{CONTENT}","turnPosition":{{"promptIndex":0,"turnIndex":0}},"#
        );
        self.user(second, prompt, &details)
    }

    /// `content` is written as it is in the record, and `details` as in [`Self::user`].
    pub fn result(self, second: u32, prompt: &str, call: &str, content: &str, details: &str) -> String {
        let block = format!(r#"[{{"tool_use_id":"{call}","type":"tool_result","content":{content}}}]"#);
        self.user_with(second, prompt, &block, details)
    }

    pub fn shell_result(self, second: u32, prompt: &str, call: &str) -> String {
        let block =
            format!(r#"[{{"tool_use_id":"{call}","type":"tool_result","content":"{CONTENT}","is_error":false}}]"#);
        let details = format!(
            r#""toolUseResult":{{"stdout":"{CONTENT}","stderr":"","interrupted":false,"isImage":false,"noOutputExpected":false}},"sandboxed":false,"sourceToolAssistantUUID":"{}","toolResultScreened":false,"permissionDecision":{{"decision":"accept","source":"config","reasonType":"classifier"}},"#,
            uuid(second.saturating_sub(1))
        );
        self.user_with(second, prompt, &block, &details)
    }

    /// `denial` is empty, or the field followed by a comma.
    pub fn failed_result(self, second: u32, prompt: &str, call: &str, denial: &str) -> String {
        let block =
            format!(r#"[{{"type":"tool_result","content":"{CONTENT}","is_error":true,"tool_use_id":"{call}"}}]"#);
        let details = format!(
            r#""toolUseResult":"{CONTENT}",{denial}"sourceToolAssistantUUID":"{}","#,
            uuid(second.saturating_sub(1))
        );
        self.user_with(second, prompt, &block, &details)
    }

    pub fn spawn_result(self, second: u32, prompt: &str, call: &str, result: &str) -> String {
        let content = format!(r#"[{{"type":"text","text":"{CONTENT}"}}]"#);
        self.result(second, prompt, call, &content, &format!(r#""toolUseResult":{result},"#))
    }

    /// The result of the call with which a subagent ends its work.
    pub fn last_result(self, second: u32, prompt: &str, call: &str) -> String {
        let content = format!(r#"[{{"type":"text","text":"{CONTENT}"}}]"#);
        let details = format!(
            r#""toolUseResult":{{"success":true,"message":"{CONTENT}"}},"toolEndsTurn":true,"sourceToolAssistantUUID":"{}","toolResultScreened":false,"permissionDecision":{{"decision":"accept","source":"config","reasonType":"other"}},"#,
            uuid(second.saturating_sub(1))
        );
        self.result(second, prompt, call, &content, &details)
    }

    pub fn compaction(self, second: u32) -> String {
        format!(
            r#"{{"parentUuid":null,"logicalParentUuid":"{parent}",{sidechain},{agent_id}"type":"system","subtype":"compact_boundary","content":"{CONTENT}","level":"info","compactMetadata":{{"trigger":"auto","preTokens":160000,"postTokens":9000,"cumulativeDroppedTokens":151000,"durationMs":42000,"precomputed":true,"preCompactDiscoveredTools":["{CONTENT}"],"preservedSegment":{{"headUuid":"{parent}","anchorUuid":"{parent}","tailUuid":"{parent}"}},"preCompactOrganizations":["{CONTENT}"],"preCompactOrganizationsCoverStart":true}},"uuid":"{uuid}","timestamp":"{time}",{ending},"slug":"{CONTENT}"}}"#,
            parent = uuid(second.saturating_sub(1)),
            sidechain = self.sidechain(),
            agent_id = self.agent_id(),
            uuid = uuid(second),
            time = at(second),
            ending = self.ending(),
        )
    }
}

pub fn async_agent(agent: &str) -> String {
    format!(
        r#"{{"isAsync":true,"status":"async_launched","agentId":"{agent}","description":"{CONTENT}","resolvedModel":"claude-alder-9","prompt":"{CONTENT}","outputFile":"{CONTENT}","canReadOutputFile":true,"canContinueAgent":true}}"#
    )
}

/// The input of a call that spawns a team member. `subagent_type` is empty, or the field followed by a comma.
pub fn member_input(subagent_type: &str) -> String {
    format!(
        r#"{{"description":"{CONTENT}","name":"{MEMBER_NAME}","model":"alder","effort":"medium",{subagent_type}"prompt":"{CONTENT}","run_in_background":true}}"#
    )
}

/// `agent_type` is empty, or the field followed by a comma.
pub fn spawned_member(agent_type: &str) -> String {
    format!(
        r#"{{"status":"teammate_spawned","prompt":"{CONTENT}","agentId":"{MEMBER}","resolvedModel":"claude-alder-9","teammate_id":"{MEMBER_NAME}@session-5e550000","agent_id":"{MEMBER}",{agent_type}"model":"alder","name":"{MEMBER_NAME}","color":"blue","tmux_session_name":"in-process","tmux_window_name":"in-process","tmux_pane_id":"in-process","team_name":"session-5e550000","is_splitpane":false,"plan_mode_required":false,"outputFile":"{CONTENT}"}}"#
    )
}

pub fn forked_skill(agent: &str) -> String {
    format!(
        r#"{{"success":true,"commandName":"prune-trees","status":"forked","background":true,"agentId":"{agent}","result":"{CONTENT}"}}"#
    )
}

pub fn workflow(run: &str) -> String {
    format!(
        r#"{{"status":"async_launched","taskId":"w1","taskType":"local_workflow","workflowName":"{CONTENT}","runId":"{run}","summary":"{CONTENT}","transcriptDir":"{CONTENT}","scriptPath":"{CONTENT}"}}"#
    )
}

pub fn call_started(second: u32, call: &str) -> String {
    format!(
        r#"{{"type":"call-started","sessionId":"{SESSION}","timestamp":"{time}","toolUseId":"{call}","name":"Bash","input":{input},"promptUuid":"{uuid}","lastRowUuid":"{uuid}"}}"#,
        time = at(second),
        input = shell_input(),
        uuid = uuid(second),
    )
}

pub fn turn_duration(second: u32, milliseconds: u64) -> String {
    format!(
        r#"{{"parentUuid":"{parent}","isSidechain":false,"type":"system","subtype":"turn_duration","durationMs":{milliseconds},"messageCount":9,"timestamp":"{time}","uuid":"{uuid}","isMeta":false,{ending}}}"#,
        parent = uuid(second.saturating_sub(1)),
        time = at(second),
        uuid = uuid(second),
        ending = Main.ending(),
    )
}

pub fn title(title: &str) -> String {
    format!(r#"{{"type":"ai-title","aiTitle":"{title}","sessionId":"{SESSION}"}}"#)
}

pub fn cost_state() -> String {
    format!(
        r#"{{"type":"cost-state","sessionId":"{SESSION}","totalCostUSD":1.7500000004,"totalAPIDuration":90000,"totalAPIDurationWithoutRetries":89000,"totalToolDuration":4000,"totalLinesAdded":12,"totalLinesRemoved":3,"totalDuration":400000,"startTime":1772445600000,"modelUsage":{{"claude-larch-9":{{"inputTokens":6000,"outputTokens":900,"thinkingTokens":0,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"cacheCreationEphemeral5mInputTokens":0,"cacheCreationEphemeral1hInputTokens":0,"webSearchRequests":2,"costUSD":0.25}},"claude-alder-9":{{"inputTokens":42,"outputTokens":740,"thinkingTokens":300,"cacheReadInputTokens":16300,"cacheCreationInputTokens":1718,"webSearchRequests":0,"costUSD":1.5000000004}}}},"hasUnknownModelCost":false}}"#
    )
}

pub fn empty_cost_state() -> String {
    format!(
        r#"{{"type":"cost-state","sessionId":"{SESSION}","totalCostUSD":0,"totalAPIDuration":0,"totalAPIDurationWithoutRetries":0,"totalToolDuration":0,"totalLinesAdded":0,"totalLinesRemoved":0,"totalDuration":900,"startTime":1772445600000,"modelUsage":{{}},"hasUnknownModelCost":false}}"#
    )
}

pub fn synthetic_reply(second: u32) -> String {
    format!(
        r#"{{"parentUuid":"{parent}","isSidechain":false,"type":"assistant","uuid":"{uuid}","timestamp":"{time}","message":{{"diagnostics":null,"id":"{uuid}","container":null,"model":"<synthetic>","role":"assistant","stop_details":null,"stop_reason":"stop_sequence","stop_sequence":"","type":"message","usage":{{"output_tokens_details":null,"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"server_tool_use":{{"web_search_requests":0,"web_fetch_requests":0}},"service_tier":null,"cache_creation":{{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":0}},"inference_geo":null,"iterations":null,"speed":null,"fallback_credit":null}},"content":[{block}],"context_management":null}},"error":"{CONTENT}","isApiErrorMessage":true,"perTurnEffort":"high","failedResponseHadNoToolCall":true,"madeBy":"{CONTENT}",{ending}}}"#,
        parent = uuid(second.saturating_sub(1)),
        uuid = uuid(second),
        time = at(second),
        block = text(),
        ending = Main.ending(),
    )
}

/// Records of types that aren't used.
pub fn unused(second: u32) -> Vec<String> {
    let time = at(second);
    let uuid = uuid(second);
    let ending = Main.ending();
    vec![
        format!(r#"{{"type":"last-prompt","lastPrompt":"{CONTENT}","leafUuid":"{uuid}","sessionId":"{SESSION}"}}"#),
        format!(
            r#"{{"type":"queue-operation","operation":"enqueue","timestamp":"{time}","sessionId":"{SESSION}","content":"{CONTENT}"}}"#
        ),
        format!(
            r#"{{"parentUuid":"{uuid}","isSidechain":false,"attachment":{{"type":"auto_mode_rules","text":"{CONTENT}"}},"type":"attachment","uuid":"{uuid}","timestamp":"{time}",{ending}}}"#
        ),
        format!(
            r#"{{"type":"api-request-blob","sessionId":"{SESSION}","hash":"9f","message":{{"role":"user","content":[{{"type":"text","text":"{CONTENT}"}}]}}}}"#
        ),
        format!(
            r#"{{"type":"file-history-snapshot","messageId":"{uuid}","snapshot":{{"messageId":"{uuid}","trackedFileBackups":{{}},"timestamp":"{time}"}},"isSnapshotUpdate":false}}"#
        ),
        format!(r#"{{"type":"custom-title","customTitle":"{CONTENT}","sessionId":"{SESSION}"}}"#),
        format!(
            r#"{{"parentUuid":"{uuid}","isSidechain":false,"type":"system","subtype":"local_command","content":"{CONTENT}","level":"info","timestamp":"{time}","uuid":"{uuid}","isMeta":false,"commandRun":{{"command":"{CONTENT}","args":""}},{ending}}}"#
        ),
    ]
}

/// At least one of every kind, in the order of their times.
pub fn every_record(writer: Writer) -> Vec<String> {
    let mut lines = vec![
        writer.prompt(1, "p1"),
        writer.reply(2, "msg_1", &thinking()),
        writer.reply_with(3, "msg_1", &advisor_call(), &advised_usage()),
        writer.reply(4, "msg_1", &text()),
        writer.reply(5, "msg_1", &tool_use("toolu_1", "Bash", &shell_input())),
        call_started(6, "toolu_1"),
        writer.shell_result(7, "p1", "toolu_1"),
        writer.reply(8, "msg_2", &tool_use("toolu_2", "mcp__fruit__pick", &shell_input())),
        writer.failed_result(9, "p1", "toolu_2", r#""toolDenialKind":"user-rejected","#),
        writer.reply(10, "msg_3", &tool_use("toolu_3", "Agent", &shell_input())),
        writer.spawn_result(11, "p1", "toolu_3", &async_agent(OTHER_AGENT)),
        writer.reply(12, "msg_4", &tool_use("toolu_4", "Workflow", &shell_input())),
        writer.spawn_result(13, "p1", "toolu_4", &workflow("wf_1")),
        writer.reply(14, "msg_5", &tool_use("toolu_5", "Skill", &shell_input())),
        writer.spawn_result(15, "p1", "toolu_5", &forked_skill(OTHER_AGENT)),
        writer.reply(16, "msg_6", &tool_use("toolu_6", "Agent", &member_input(""))),
        writer.spawn_result(17, "p1", "toolu_6", &spawned_member("")),
        writer.compaction(18),
        turn_duration(19, 2_000),
        synthetic_reply(20),
        title("Pears"),
        cost_state(),
        format!(r#"{{"type":"fruit-basket","content":"{CONTENT}","message":"{CONTENT}"}}"#),
        format!(r#"{{"type":"{CONTENT}"}}"#),
        format!(r#"{{"type":"system","subtype":"{CONTENT}"}}"#),
    ];
    lines.extend(unused(21));
    for (second, (name, input)) in (30..).zip(described_calls()) {
        let call = tool_use(&format!("toolu_{second}"), name, &input);
        lines.push(writer.reply(second, &format!("msg_{second}"), &call));
    }
    lines
}

/// The start of a compaction, with the threads whose records it is made from. `None` is the main one.
pub fn compaction_sent(second: u32, threads: &[Option<&str>]) -> String {
    let run = |agent: Option<&str>, first: u32, last: u32, count: u32| {
        let agent_id = agent.map_or_else(String::new, |agent| format!(r#""agentId":"{agent}","#));
        format!(
            r#"{{{agent_id}"first":"{}","last":"{}","count":{count}}}"#,
            uuid(first),
            uuid(last)
        )
    };
    let mut runs: Vec<_> = threads.iter().map(|thread| run(*thread, 0, 1, 40)).collect();
    runs.push(run(Some("model-calls"), 1, 1, 1));
    let details = format!(
        r#""thinking":{{"type":"adaptive","display":"omitted"}},"output_config":{{"effort":"high"}},"betas":["{CONTENT}"],"turns":[{{"role":"user","uuid":"{}"}}],"from":{{"runs":[{}],"edited":[]}}"#,
        uuid(1),
        runs.join(",")
    );
    sent(second, "compact", &details)
}

/// The start of a request that the client makes for itself. `source` says what for. A compaction is that of a subagent.
pub fn request_sent(second: u32, source: &str) -> String {
    let details = match source {
        "compact" => return compaction_sent(second, &[Some(AGENT)]),
        "WebSearch" => format!(
            r#""output_config":{{"effort":"high"}},"tool_choice":{{"type":"auto"}},"betas":["{CONTENT}"],"tools":[{{"type":"web_search_20250305","name":"web_search","max_uses":8,"search_profile":"{CONTENT}"}}],"turns":[{{"role":"prompt"}},{{"role":"user"}}]"#
        ),
        _ => format!(
            r#""output_config":{{"effort":"high"}},"betas":["{CONTENT}"],"tools":[],"turns":[{{"role":"prompt"}},{{"role":"user"}}]"#
        ),
    };
    sent(second, source, &details)
}

fn sent(second: u32, source: &str, details: &str) -> String {
    let sent = format!(r#""sent":{{"model":"claude-alder-9","max_tokens":32000,{details},"digest":"{CONTENT}"}}"#);
    request_attachment(second, "null", source, &sent)
}

/// `parent` is the second of the record before it in the same request.
pub fn request_prompt(second: u32, parent: u32, prompt: &str) -> String {
    format!(
        r#"{{"parentUuid":"{parent}","isSidechain":true,"promptId":"{prompt}","agentId":"model-calls","type":"user","message":{{"role":"user","content":[{block}]}},"isMeta":true,"uuid":"{uuid}","timestamp":"{time}",{ending}}}"#,
        parent = uuid(parent),
        block = text(),
        uuid = uuid(second),
        time = at(second),
        ending = Main.ending(),
    )
}

/// `parent` is as in [`request_prompt`].
pub fn request_answer(second: u32, parent: u32, source: &str, request: &str, usage: &str) -> String {
    let came = format!(
        r#""came":{{"requestId":"{request}","isAborted":false,"isAnswered":true,"stop_reason":"end_turn","usage":{usage}}}"#
    );
    request_attachment(second, &format!(r#""{}""#, uuid(parent)), source, &came)
}

pub fn request_aborted(second: u32, parent: u32, source: &str) -> String {
    let came = r#""came":{"isAborted":true,"isAnswered":false}"#;
    request_attachment(second, &format!(r#""{}""#, uuid(parent)), source, came)
}

fn request_attachment(second: u32, parent: &str, source: &str, details: &str) -> String {
    format!(
        r#"{{"parentUuid":{parent},"isSidechain":true,"agentId":"model-calls","attachment":{{"type":"model_call","source":"{source}",{details}}},"type":"attachment","uuid":"{uuid}","timestamp":"{time}",{ending}}}"#,
        uuid = uuid(second),
        time = at(second),
        ending = Main.ending(),
    )
}

/// Usage with a second step, as when the client searches the web.
pub fn usage_in_two_steps() -> String {
    let steps = [step(10, 100, 0, 0, 0), step(20, 300, 50, 0, 0)].join(",");
    let whole = usage(30, 400, 50, 0, 0, 0);
    let start = whole.split(r#""iterations":"#).next().unwrap_or_default();
    format!(r#"{start}"iterations":[{steps}],"speed":"standard","fallback_credit":null}}"#)
}

/// Every kind of request, two of them at the same time and one aborted.
pub fn every_request_record() -> Vec<String> {
    vec![
        request_sent(1, "WebFetch"),
        request_prompt(2, 1, "p1"),
        request_sent(3, "WebSearch"),
        request_prompt(4, 3, "p1"),
        request_answer(5, 2, "WebFetch", "req_1", &usage(12, 340, 0, 0, 0, 0)),
        request_answer(6, 4, "WebSearch", "req_2", &usage_in_two_steps()),
        request_sent(7, "compact"),
        request_prompt(8, 7, "p2"),
        request_prompt(9, 8, "p2"),
        request_answer(10, 9, "compact", "req_3", &usage(12, 340, 5_600, 78, 900, 150)),
        request_sent(11, "WebFetch"),
        request_prompt(12, 11, "p2"),
        request_aborted(13, 12, "WebFetch"),
        compaction_sent(14, &[None]),
        request_prompt(15, 14, "p3"),
        request_answer(16, 15, "compact", "req_4", &usage(12, 340, 5_600, 78, 900, 150)),
    ]
}

pub fn agent_metadata() -> String {
    format!(
        r#"{{"agentType":"general-purpose","isBuiltIn":true,"launchedOnNamedModel":true,"description":"{CONTENT}","toolUseId":"toolu_spawn","spawnDepth":1,"requestShape":"background","requestNonInteractive":true,"model":"claude-alder-9","effort":"medium","pickedEffortModel":"claude-alder-9","finished":true}}"#
    )
}

pub fn nested_agent_metadata() -> String {
    format!(
        r#"{{"agentType":"Explore","isBuiltIn":true,"description":"{CONTENT}","toolUseId":"toolu_nested","parentAgentId":"{OTHER_AGENT}","spawnDepth":1,"requestShape":"foreground","requestNonInteractive":true,"model":"claude-alder-9","pickedEffortModel":"claude-alder-9","modelNotNamed":true,"finished":true}}"#
    )
}

pub fn workflow_metadata() -> String {
    format!(
        r#"{{"agentType":"general-purpose","isBuiltIn":true,"description":"{CONTENT}","workflowPhase":"{CONTENT}","spawnDepth":1,"requestShape":"foreground","requestNonInteractive":false,"model":"claude-alder-9","modelNotNamed":true,"pickedEffortModel":"claude-alder-9","inWorkflowRun":true}}"#
    )
}

/// `spawned_type` is empty, or the field followed by a comma.
pub fn team_member_metadata(spawned_type: &str) -> String {
    format!(
        r#"{{"agentType":"{MEMBER_NAME}","isBuiltIn":false,"description":"{CONTENT}","name":"{MEMBER_NAME}","spawnDepth":0,"requestShape":"background","requestNonInteractive":true,"model":"claude-alder-9","effort":"medium","pickedEffortModel":"claude-alder-9","taskKind":"in_process_teammate","teamName":"session-5e550000","color":"blue","planModeRequired":false,{spawned_type}"permissionMode":"auto"}}"#
    )
}

/// What Claude Code keeps for each of its processes, for as long as a session is open in it. Unlike a transcript, it has no
/// line ending.
#[derive(Debug, Clone, Copy)]
pub struct OpenSession<'a> {
    pub process: u32,
    pub session: &'a str,
    pub status: &'a str,
    /// In milliseconds since the Unix epoch.
    pub started_at: i64,
    /// Its `pidDomain`, such as `win32:orchard`.
    pub domain: &'a str,
}

impl OpenSession<'_> {
    pub fn path(&self) -> String {
        format!("sessions/{}.json", self.process)
    }

    pub fn json(&self) -> String {
        let Self {
            process,
            session,
            status,
            started_at,
            domain,
        } = self;
        let later = started_at + 90_000;
        format!(
            r#"{{"pid":{process},"sessionId":"{session}","cwd":"C:\\dev\\{MARKER}","startedAt":{started_at},"procStart":"134100000000000000","version":"9.1.4","peerProtocol":1,"peerFeatures":["{CONTENT}","{CONTENT}"],"kind":"interactive","entrypoint":"cli","pidDomain":"{domain}","asksForConvertedSkills":true,"messagingSocketPath":"\\\\.\\pipe\\{MARKER}","name":"{CONTENT}","nameSource":"user","nameSince":{later},"status":"{status}","updatedAt":{later},"statusUpdatedAt":{later},"bridgeSessionId":"{MARKER}","promptedAt":{later},"formerNames":[{{"name":"{CONTENT}","until":{later},"sessionId":"{SESSION}"}}]}}"#
        )
    }
}

pub trait But {
    /// Replaces a part that must be there exactly once.
    fn but(&self, part: &str, other: &str) -> String;
}

impl But for str {
    fn but(&self, part: &str, other: &str) -> String {
        assert_eq!(self.matches(part).count(), 1, "{part} in {self}");
        self.replace(part, other)
    }
}
