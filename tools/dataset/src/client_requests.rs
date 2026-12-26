use lustrum_model::{ClientRequest, ModelCall, ModelCallKind, RequestPurpose, ThreadKey, Timestamp, Tokens};

use crate::{
    ids,
    proportions::{self, RequestProfile},
    sample::Rng,
    thread::Step,
};

/// What the client of a session asked for itself on the main thread, in the order that the answers came. All of them
/// came before the end of the thread's last message.
pub fn client_requests(
    rng: &mut Rng,
    thread: &ThreadKey,
    model: &str,
    effort: &str,
    main: &[Step],
) -> Vec<ClientRequest> {
    let latest = main.iter().map(|step| step.message.ended_at).max().unwrap_or_default();
    if !rng.chance(proportions::SESSIONS_WITH_CLIENT_REQUESTS) {
        return Vec::new();
    }
    let mut requests: Vec<_> = (0..rng.draw(proportions::CLIENT_REQUESTS))
        .filter_map(|_| {
            let (purpose, profile) = rng.weighted(proportions::REQUEST_PROFILES)?;
            let after = &main.get(rng.below(main.len()))?.message;
            Some(ClientRequest {
                id: ids::request(rng),
                thread: thread.clone(),
                purpose: *purpose,
                position: 0,
                started_at: after.ended_at,
                ended_at: latest.min(after.ended_at + rng.draw(profile.milliseconds) as Timestamp),
                turn: after.turn.clone(),
                location: after.location.clone(),
                effort: Some(effort.to_owned()),
                model_calls: model_calls(rng, profile, *purpose, model),
            })
        })
        .collect();
    requests.sort_by_key(|request| request.ended_at);
    let mut position = 0;
    for request in &mut requests {
        position += rng.between(4_000, 40_000);
        request.position = position;
    }
    requests
}

/// A search takes one step to ask and another to read what was found.
fn model_calls(rng: &mut Rng, profile: &RequestProfile, purpose: RequestPurpose, model: &str) -> Vec<ModelCall> {
    let searches = match purpose {
        RequestPurpose::WebSearch => [1, 0].as_slice(),
        _ => &[0],
    };
    let step = |&web_searches: &u64| {
        let output = rng.draw(profile.output);
        ModelCall {
            kind: ModelCallKind::Message,
            model: Some(profile.model.unwrap_or(model).to_owned()),
            speed: None,
            inference_region: None,
            web_searches,
            tokens: Tokens {
                input: rng.draw(profile.input),
                output,
                thinking: Some(rng.draw(profile.thinking).min(output)),
                cache_read: rng.draw(profile.cache_read),
                ..Tokens::default()
            },
        }
    };
    searches.iter().map(step).collect()
}
