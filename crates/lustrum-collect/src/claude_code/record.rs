use std::{borrow::Cow, collections::BTreeMap, fmt};

use lustrum_model::Timestamp;
use serde::{
    Deserialize, Deserializer,
    de::{Error, IgnoredAny, SeqAccess, Visitor},
};
use serde_json::value::RawValue;

use super::json::{Object, count, lenient, optional_count, text, time};

/// The fields of every type of record that is used. What only some types hold is parsed once the type is known, so a
/// strange value in a record that isn't used does no harm.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Record<'a> {
    #[serde(borrow, rename = "type", deserialize_with = "text")]
    pub kind: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub subtype: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub uuid: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "time")]
    pub timestamp: Option<Timestamp>,
    #[serde(borrow, deserialize_with = "text")]
    pub cwd: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub git_branch: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub version: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub entrypoint: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub message: Option<&'a RawValue>,

    #[serde(borrow, deserialize_with = "text")]
    pub effort: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub attribution_skill: Option<Cow<'a, str>>,

    #[serde(borrow, deserialize_with = "text")]
    pub prompt_id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub turn_origin: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub origin: Option<Object<Origin<'a>>>,
    #[serde(borrow, deserialize_with = "text")]
    pub prompt_source: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub row_source: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "lenient")]
    pub turn_companion: Option<bool>,
    #[serde(deserialize_with = "lenient")]
    pub is_compact_summary: Option<bool>,
    pub tool_denial_kind: Option<IgnoredAny>,
    #[serde(deserialize_with = "lenient")]
    pub tool_ends_turn: Option<bool>,
    #[serde(borrow)]
    pub tool_use_result: Option<&'a RawValue>,

    #[serde(borrow, deserialize_with = "text")]
    pub tool_use_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub duration_ms: Option<&'a RawValue>,
    #[serde(borrow)]
    pub compact_metadata: Option<&'a RawValue>,
    #[serde(borrow, rename = "totalCostUSD")]
    pub total_cost_usd: Option<&'a RawValue>,
    #[serde(borrow)]
    pub model_usage: Option<&'a RawValue>,
    /// In milliseconds, unlike every other time.
    #[serde(borrow)]
    pub start_time: Option<&'a RawValue>,
    #[serde(borrow)]
    pub has_unknown_model_cost: Option<&'a RawValue>,
    #[serde(borrow, deserialize_with = "text")]
    pub ai_title: Option<Cow<'a, str>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Origin<'a> {
    #[serde(borrow, deserialize_with = "text")]
    pub kind: Option<Cow<'a, str>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Message<'a> {
    #[serde(borrow, deserialize_with = "text")]
    pub id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub model: Option<Cow<'a, str>>,
    #[serde(borrow)]
    content: Option<Content<'a>>,
    #[serde(borrow, deserialize_with = "text")]
    pub stop_reason: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub usage: Option<Object<Usage<'a>>>,
}

impl<'a> Message<'a> {
    pub fn blocks(&self, kind: &str) -> impl Iterator<Item = &Block<'a>> {
        let blocks = self
            .content
            .iter()
            .flat_map(|Content(blocks)| blocks)
            .map(|Object(block)| block);
        blocks.filter(move |block| block.kind.as_deref() == Some(kind))
    }
}

/// Empty if the content is only text.
struct Content<'a>(Vec<Object<Block<'a>>>);

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Block<'a> {
    #[serde(borrow, rename = "type", deserialize_with = "text")]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub input: Option<&'a RawValue>,
    #[serde(borrow, deserialize_with = "text")]
    pub tool_use_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub content: Option<&'a RawValue>,
    pub is_error: Option<bool>,
}

/// The usage of a message, or of one entry in its `iterations`.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Usage<'a> {
    #[serde(borrow, rename = "type", deserialize_with = "text")]
    pub kind: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub model: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "count")]
    pub input_tokens: u64,
    #[serde(deserialize_with = "count")]
    pub output_tokens: u64,
    #[serde(deserialize_with = "count")]
    pub cache_read_input_tokens: u64,
    #[serde(deserialize_with = "count")]
    pub cache_creation_input_tokens: u64,
    pub cache_creation: Option<Object<CacheCreation>>,
    pub output_tokens_details: Option<Object<OutputDetails>>,
    pub server_tool_use: Option<Object<ServerToolUse>>,
    #[serde(borrow, deserialize_with = "text")]
    pub speed: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub inference_geo: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub iterations: Option<Vec<Object<Usage<'a>>>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct CacheCreation {
    #[serde(deserialize_with = "count")]
    pub ephemeral_5m_input_tokens: u64,
    #[serde(deserialize_with = "count")]
    pub ephemeral_1h_input_tokens: u64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct OutputDetails {
    #[serde(deserialize_with = "optional_count")]
    pub thinking_tokens: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct ServerToolUse {
    #[serde(deserialize_with = "count")]
    pub web_search_requests: u64,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CompactMetadata<'a> {
    #[serde(borrow, deserialize_with = "text")]
    pub trigger: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "optional_count")]
    pub pre_tokens: Option<u64>,
    #[serde(deserialize_with = "optional_count")]
    pub post_tokens: Option<u64>,
    #[serde(deserialize_with = "optional_count")]
    pub duration_ms: Option<u64>,
}

pub type UsageByModel = BTreeMap<String, Object<ModelUsage>>;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelUsage {
    #[serde(deserialize_with = "count")]
    pub input_tokens: u64,
    #[serde(deserialize_with = "count")]
    pub output_tokens: u64,
    #[serde(deserialize_with = "optional_count")]
    pub thinking_tokens: Option<u64>,
    #[serde(deserialize_with = "count")]
    pub cache_read_input_tokens: u64,
    #[serde(deserialize_with = "count")]
    pub cache_creation_input_tokens: u64,
    #[serde(rename = "cacheCreationEphemeral5mInputTokens", deserialize_with = "optional_count")]
    pub cache_creation_5m_input_tokens: Option<u64>,
    #[serde(rename = "cacheCreationEphemeral1hInputTokens", deserialize_with = "optional_count")]
    pub cache_creation_1h_input_tokens: Option<u64>,
    #[serde(deserialize_with = "count")]
    pub web_search_requests: u64,
    #[serde(rename = "costUSD")]
    pub cost_usd: Option<f64>,
}

/// What the result of a call says about the subagents it started.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Started<'a> {
    #[serde(borrow, deserialize_with = "text")]
    pub agent_id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub run_id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    pub status: Option<Cow<'a, str>>,
}

/// One block in the content of a tool result.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct ResultBlock<'a> {
    #[serde(borrow)]
    pub text: Option<&'a RawValue>,
    #[serde(borrow, deserialize_with = "lenient")]
    pub source: Option<Object<EncodedData<'a>>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct EncodedData<'a> {
    #[serde(borrow)]
    pub data: Option<&'a RawValue>,
}

impl<'de: 'a, 'a> Deserialize<'de> for Content<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Blocks;

        impl<'de> Visitor<'de> for Blocks {
            type Value = Content<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("text or a list of blocks")
            }

            fn visit_bytes<E: Error>(self, _: &[u8]) -> Result<Self::Value, E> {
                Ok(Content(Vec::new()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
                let mut blocks = Vec::with_capacity(1);
                while let Some(block) = items.next_element()? {
                    blocks.push(block);
                }
                Ok(Content(blocks))
            }
        }

        // Text cut off inside a surrogate pair is an error when it is read as a string.
        deserializer.deserialize_bytes(Blocks)
    }
}
