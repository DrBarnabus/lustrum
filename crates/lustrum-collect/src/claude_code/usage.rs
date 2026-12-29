use lustrum_model::{ModelCall, ModelCallKind, RecordedUsage, Tokens};
use serde_json::value::RawValue;

use super::{
    json::{MAX_COUNT, Object},
    record::{ModelUsage, Record, Usage, UsageByModel},
    report::RecordError,
};

pub const STEP: &str = "message";
pub const ADVISOR: &str = "advisor_message";

pub struct Calls {
    /// In the order they were made.
    pub calls: Vec<ModelCall>,
    pub context_tokens: u64,
}

impl Calls {
    /// The usage of a message is the sum of its steps, and leaves out its advisor calls.
    pub fn of(usage: &Usage<'_>, model: Option<&str>) -> Result<Self, RecordError> {
        let entries = usage.iterations.as_deref().unwrap_or_default();
        let steps = || {
            entries
                .iter()
                .map(|Object(entry)| entry)
                .filter(|entry| entry.kind.as_deref() == Some(STEP))
        };
        let has_every_step = steps().next().is_some() && sums(steps()) == sums([usage]);

        let mut calls = Vec::with_capacity(entries.len().max(1));
        if !has_every_step {
            calls.push(call(ModelCallKind::Message, usage, model));
        }
        for Object(entry) in entries {
            match entry.kind.as_deref() {
                Some(STEP) if has_every_step => calls.push(call(ModelCallKind::Message, entry, model)),
                Some(ADVISOR) => calls.push(call(ModelCallKind::Advisor, entry, entry.model.as_deref())),
                _ => {}
            }
        }
        share_out(&mut calls, usage);

        let mut context_tokens = 0;
        for call in &calls {
            let context = context_of(&call.tokens)?;
            if call.kind == ModelCallKind::Message {
                context_tokens = context;
            }
        }
        Ok(Self { calls, context_tokens })
    }
}

fn sums<'u>(usages: impl IntoIterator<Item = &'u Usage<'u>>) -> [u64; 4] {
    usages
        .into_iter()
        .fold([0; 4], |[input, output, read, written], usage| {
            [
                input.saturating_add(usage.input_tokens),
                output.saturating_add(usage.output_tokens),
                read.saturating_add(usage.cache_read_input_tokens),
                written.saturating_add(usage.cache_creation_input_tokens),
            ]
        })
}

fn call(kind: ModelCallKind, usage: &Usage<'_>, model: Option<&str>) -> ModelCall {
    ModelCall {
        kind,
        model: model.map(str::to_owned),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: tokens(usage),
    }
}

/// Cache writes of an unknown lifetime count as the shortest, which is the default.
fn tokens(usage: &Usage<'_>) -> Tokens {
    let (written_5m, written_1h) = usage.cache_creation.as_ref().map_or((0, 0), |Object(written)| {
        (written.ephemeral_5m_input_tokens, written.ephemeral_1h_input_tokens)
    });
    let unknown = usage
        .cache_creation_input_tokens
        .saturating_sub(written_5m.saturating_add(written_1h));
    Tokens {
        input: usage.input_tokens,
        output: usage.output_tokens,
        thinking: None,
        cache_read: usage.cache_read_input_tokens,
        cache_write_5m: written_5m + unknown,
        cache_write_1h: written_1h,
    }
}

/// Speed, region, thinking and web searches are only recorded for the whole message. Its steps share a model, so the
/// totals are right however the last two are shared out, as long as no step thinks more than it puts out.
fn share_out(calls: &mut [ModelCall], usage: &Usage<'_>) {
    let mut thinking = usage
        .output_tokens_details
        .as_ref()
        .and_then(|Object(of)| of.thinking_tokens);
    let mut web_searches = usage
        .server_tool_use
        .as_ref()
        .map_or(0, |Object(of)| of.web_search_requests);
    for call in calls.iter_mut().filter(|call| call.kind == ModelCallKind::Message) {
        call.speed = named_unless(usage.speed.as_deref(), &["standard"]);
        call.inference_region = named_unless(usage.inference_geo.as_deref(), &["global", "not_available"]);
        call.web_searches = std::mem::take(&mut web_searches);
        if let Some(left) = &mut thinking {
            let here = call.tokens.output.min(*left);
            *left -= here;
            call.tokens.thinking = Some(here);
        }
    }
}

fn named_unless(name: Option<&str>, unnamed: &[&str]) -> Option<String> {
    name.filter(|name| !unnamed.contains(name)).map(str::to_owned)
}

fn context_of(tokens: &Tokens) -> Result<u64, RecordError> {
    let context = [tokens.cache_read, tokens.cache_write_5m, tokens.cache_write_1h]
        .into_iter()
        .try_fold(tokens.input, u64::checked_add);
    context
        .filter(|context| {
            context
                .checked_add(tokens.output)
                .is_some_and(|total| total <= MAX_COUNT)
        })
        .ok_or(RecordError::UnexpectedValue)
}

/// Leaves out every cost if the record says that it lacks that of a model.
pub fn recorded(record: &Record<'_>) -> Result<Vec<RecordedUsage>, RecordError> {
    let mut usage = usage_and_cost(record)?;
    if parse(record.has_unknown_model_cost)? == Some(true) {
        for usage in &mut usage {
            usage.cost_nanodollars = None;
        }
    }
    Ok(usage)
}

fn usage_and_cost(record: &Record<'_>) -> Result<Vec<RecordedUsage>, RecordError> {
    let by_model: Option<UsageByModel> = parse(record.model_usage)?;
    let total_cost: Option<f64> = parse(record.total_cost_usd)?;
    if by_model.is_none() && total_cost.is_none() {
        return Err(RecordError::MissingValue);
    }
    let by_model = by_model.unwrap_or_default();
    if by_model.is_empty() {
        let total = ModelUsage {
            cost_usd: total_cost,
            ..ModelUsage::default()
        };
        return Ok(vec![recorded_for(None, &total)?]);
    }
    by_model
        .into_iter()
        .map(|(model, Object(usage))| recorded_for(Some(model).filter(|model| !model.is_empty()), &usage))
        .collect()
}

pub fn parse<'a, T: serde::Deserialize<'a>>(value: Option<&'a RawValue>) -> Result<Option<T>, RecordError> {
    Ok(value.map(|value| serde_json::from_str(value.get())).transpose()?)
}

fn recorded_for(model: Option<String>, usage: &ModelUsage) -> Result<RecordedUsage, RecordError> {
    Ok(RecordedUsage {
        model,
        web_searches: usage.web_search_requests,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        thinking_tokens: usage.thinking_tokens,
        cache_read_tokens: usage.cache_read_input_tokens,
        cache_write_tokens: usage.cache_creation_input_tokens,
        cache_write_5m_tokens: usage.cache_creation_5m_input_tokens,
        cache_write_1h_tokens: usage.cache_creation_1h_input_tokens,
        cost_nanodollars: usage.cost_usd.map(nanodollars).transpose()?,
    })
}

fn nanodollars(dollars: f64) -> Result<u64, RecordError> {
    let nanodollars = (dollars * 1e9).round();
    if (0.0..MAX_COUNT as f64).contains(&nanodollars) {
        Ok(nanodollars as u64)
    } else {
        Err(RecordError::UnexpectedValue)
    }
}
