use lustrum_model::{ModelCall, ModelCallKind, Outcome, Timestamp, Tokens, Tool, ToolCall, ToolResult, ToolStart};

use crate::{
    ids, names,
    project::Workspace,
    proportions::{self, TokenCurves, ToolProfile},
    sample::{self, Rng},
};

#[derive(Clone, Copy)]
pub enum Cache {
    Opening(u64),
    Grown(u64),
}

pub struct Usage {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub thinking: u64,
}

impl Usage {
    pub fn draw(rng: &mut Rng, curves: &TokenCurves, cache: Cache) -> Self {
        let input = if rng.chance(curves.input_of_four) { 4 } else { 2 };
        let (cache_read, cache_write) = match cache {
            Cache::Opening(context) => {
                let rest = context.saturating_sub(input);
                let read = (rest as f64 * (0.2 + 0.6 * rng.unit())) as u64;
                (read, rest - read)
            }
            Cache::Grown(read) => {
                let read = read.min(proportions::MOST_CONTEXT - 4);
                let written = rng.draw(curves.cache_write);
                let written = written.min(proportions::MOST_CONTEXT - read - input);
                let missed = if rng.chance(curves.expired_cache) {
                    read * 19 / 20
                } else {
                    0
                };
                (read - missed, written + missed)
            }
        };
        let unit = rng.unit();
        let output = sample::quantile(curves.output, unit);
        let thinking_unit = if rng.chance(0.8) { unit } else { rng.unit() };
        let thinking = sample::quantile(curves.thinking, thinking_unit).min(output * 19 / 20);
        Self {
            input,
            cache_read,
            cache_write,
            output,
            thinking,
        }
    }

    pub fn context(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }

    fn tokens(&self, is_subagent: bool) -> Tokens {
        let (cache_write_5m, cache_write_1h) = if is_subagent {
            (self.cache_write, 0)
        } else {
            (0, self.cache_write)
        };
        Tokens {
            input: self.input,
            output: self.output,
            thinking: Some(self.thinking),
            cache_read: self.cache_read,
            cache_write_5m,
            cache_write_1h,
        }
    }
}

fn step(rng: &mut Rng, model: &str, tokens: Tokens) -> ModelCall {
    ModelCall {
        kind: ModelCallKind::Message,
        model: Some(model.to_owned()),
        speed: rng.chance(proportions::FAST_CALLS).then(|| "fast".to_owned()),
        inference_region: rng.chance(proportions::REGIONAL_CALLS).then(|| "us".to_owned()),
        web_searches: if rng.chance(proportions::CALLS_WITH_WEB_SEARCHES) {
            rng.between(1, 3)
        } else {
            0
        },
        tokens,
    }
}

pub fn model_calls(rng: &mut Rng, model: &str, usage: &Usage, is_subagent: bool) -> Vec<ModelCall> {
    if rng.chance(proportions::MESSAGES_WITHOUT_USAGE) {
        return Vec::new();
    }
    let model = if rng.chance(proportions::UNPRICED_MESSAGES) {
        proportions::UNPRICED_MODEL
    } else {
        model
    };
    let only = step(rng, model, usage.tokens(is_subagent));
    if rng.chance(proportions::ADVISOR_SHARE) {
        consult(rng, only)
    } else {
        vec![only]
    }
}

pub fn consult(rng: &mut Rng, mut second: ModelCall) -> Vec<ModelCall> {
    let mut first = second.clone();
    first.web_searches = 0;
    first.tokens.output /= 3;
    first.tokens.thinking = first.tokens.thinking.map(|thinking| thinking / 3);
    first.tokens.cache_read = second.tokens.cache_read * 19 / 20;
    second.tokens.output -= first.tokens.output;
    second.tokens.thinking = second
        .tokens
        .thinking
        .zip(first.tokens.thinking)
        .map(|(all, first)| all - first);
    let advisor = ModelCall {
        kind: ModelCallKind::Advisor,
        model: Some(proportions::ADVISOR_MODEL.to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: Tokens {
            input: rng.draw(proportions::ADVISOR_INPUT),
            output: rng.draw(proportions::ADVISOR_OUTPUT),
            thinking: Some(0),
            ..Tokens::default()
        },
    };
    vec![first, advisor, second]
}

pub struct Invocation {
    pub call: ToolCall,
    pub start: Option<ToolStart>,
    pub result: Option<ToolResult>,
}

fn profile(rng: &mut Rng, is_subagent: bool) -> Option<&'static ToolProfile> {
    let weight = |tool: &ToolProfile| match tool.name {
        "AskUserQuestion" if is_subagent => 0.0,
        "AskUserQuestion" => tool.calls * proportions::MAIN_ASKS_MORE,
        _ => tool.calls,
    };
    let total: f64 = proportions::TOOLS.iter().map(weight).sum();
    let mut left = rng.unit() * total;
    proportions::TOOLS.iter().find(|tool| {
        left -= weight(tool);
        left < 0.0
    })
}

fn descriptor(rng: &mut Rng, profile: &ToolProfile, workspace: &mut Workspace) -> Option<String> {
    match profile.name {
        "Bash" => Some(names::program(rng)),
        "Read" | "Edit" | "Write" => Some(workspace.file_path(rng)),
        "Skill" => rng.weighted(proportions::SKILLS).map(|&skill| skill.to_owned()),
        "Agent" => rng.weighted(proportions::SUBAGENT_TYPES).map(|&kind| kind.to_owned()),
        "WebFetch" => Some(format!("docs.{}.example.com", names::word(rng))),
        _ => None,
    }
}

pub fn invocation(
    rng: &mut Rng,
    workspace: &mut Workspace,
    position: u64,
    called_at: Timestamp,
    is_subagent: bool,
) -> Invocation {
    let profile = profile(rng, is_subagent).unwrap_or(&proportions::SHELL);
    let id = ids::tool_call(rng);
    let mut tool = Tool {
        name: profile.name.to_owned(),
        kind: profile.kind,
        mcp_server: None,
    };
    let mut described = descriptor(rng, profile, workspace);
    if profile.name == "mcp" {
        let (server, name) = names::mcp_tool(rng);
        tool.name = format!("mcp__{server}__{name}");
        tool.mcp_server = Some(server.to_owned());
        described = Some(format!("{server} {name}"));
    }
    let input_bytes = Some(rng.draw(profile.input_bytes));
    let exact_start = rng
        .chance(profile.exact_percent / 100.0)
        .then(|| called_at + rng.spread(10.0, 800.0) as i64);
    let duration = rng.draw(profile.milliseconds) as i64;
    let outcome = if !rng.chance(profile.failure_percent / 100.0) {
        Outcome::Succeeded
    } else if rng.chance(proportions::DENIED_SHARE_OF_ERRORS) {
        Outcome::Denied
    } else {
        Outcome::Failed
    };
    // A start is only recorded once permission has been given.
    let started_at = exact_start.filter(|_| outcome != Outcome::Denied);
    let result = (!rng.chance(proportions::UNFINISHED_CALLS)).then(|| ToolResult {
        tool_call: id.clone(),
        ended_at: started_at.unwrap_or(called_at) + duration,
        outcome,
        result_bytes: Some(rng.draw(profile.result_bytes)),
    });
    Invocation {
        start: started_at.map(|started_at| ToolStart {
            tool_call: id.clone(),
            started_at,
        }),
        result,
        call: ToolCall {
            id,
            position,
            called_at,
            tool,
            descriptor: described,
            input_bytes,
        },
    }
}
