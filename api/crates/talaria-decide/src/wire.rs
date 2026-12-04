// THE FOUR WIRE SHAPES — one pure builder and one pure reader each, so the
// envelope a service actually speaks is pinned by a test rather than by
// whichever dispatch branch was copied last. That discipline is the rerank
// crate's and it is here for the same reason: these are other people's
// protocols, and the only honest record of what they return is a recorded
// reply with an assertion next to it.
//
//   systemone  POST {host's route}        state + named questions → named
//              answers. With `decisions`, the wires that answer several
//              questions in one round trip with probabilities the model
//              itself was trained to calibrate.
//   decisions  POST {host's route}        OpenAI's Decisions shape: `input`
//              and an ordered `questions` array (predicate, choice, score) →
//              `answers` in that same order. Named for the shape, not the
//              route: `/v1/decisions` at Perplexity takes the System One body.
//   predict    POST {url}/predict         a classification head. One forward
//              pass per question; a Choice batches its options into one call.
//              Probabilities are a real softmax, over labels rather than over
//              our question.
//   chat       POST {base}/chat/completions   an ordinary text model, pinned
//              to a one-token answer and read through `logprobs`.
//
// WHY THE CHAT WIRE ASKS FOR ONE TOKEN AND NOT FOR JSON. The obvious design —
// `response_format` with a schema, parse the object — gets an answer and no
// number: the probabilities that matter are buried among the logprobs of `{`,
// `"`, `verdict` and the rest of the syntax, and picking the answer's token
// out of that stream means reimplementing the model's own tokenizer against
// every provider's slightly different streaming shape. Asking instead for
// exactly one word, letter or digit makes `content[0]` THE answer, so its
// `top_logprobs` are the distribution, directly. A model that ignores the
// instruction and writes prose simply fails to match and the judgment is
// dropped, which is the correct outcome.
//
// AND WHEN THERE ARE NO LOGPROBS the answer still comes back — read off the
// text — with `calibrated: false`. That is the whole reason `calibrated` is a
// field: an endpoint that does not serve logprobs is common, its answers are
// still useful, and the one thing we must never do is invent a confidence for
// them.
//
// EVERY READER HERE READS A SHAPE A HOST WAS SEEN SENDING. The fixtures under
// `tests/fixtures/` are the hosts' own documents and replies, each listed in
// `sources.rs` with the public URL it was captured from; a shape nobody was
// observed sending has no reader, because a reader for an imagined reply is
// how the Score distribution came to be read as a bare array no host sends —
// and every Jev Score answer came back uncalibrated. The `decisions` reader
// is the one exception, said out loud: no host answers it without a key, so
// it reads exactly the replies OpenAI and Vercel document (`sources.rs`
// marks them unobserved) and nothing beyond them.
//
// CREDENTIALS DO NOT LEAVE THIS PROCESS HERE EITHER. These calls go straight
// to the endpoint rather than through the gateway's relay, so they skip the
// relay's seal; `outbound` applies the same one (`talaria_gateway::vault`) to
// every body before any wire sends it.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talaria_gateway::upstream::deep_merge;
use talaria_gateway::vault::{SecretVault, seal_content};
use talaria_retrieval_http::HttpFetch;
use talaria_state::AppState;

use crate::config::{WIRE_CHAT, WIRE_DECISIONS, WIRE_PREDICT, WIRE_SYSTEMONE};
use crate::hosts::Target;
use crate::{Answer, Ask, Judgment, NoAnswer, Opt, Question};

/// The chat wire's `top_logprobs` ceiling where no host documents a lower one.
pub(crate) const DEFAULT_LOGPROB_CEILING: usize = 20;

/// The single-token alphabet the chat wire offers a Choice. 26 options is well
/// past what any call site in this repo asks, and a letter is one token in
/// every tokenizer we are likely to meet — which is the whole requirement.
const LETTERS: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z",
];

// ── Dispatch ─────────────────────────────────────────────────────────────────

/// One graded answer plus whether a real distribution stood behind it.
type Read = (Answer, bool);

pub(crate) async fn dispatch(
    state: &AppState,
    http: &HttpFetch,
    t: &Target,
    ask: &Ask,
) -> Result<BTreeMap<String, Judgment>, NoAnswer> {
    let wire = t.wire;
    let (url, key, model, timeout) = (&t.url, &t.key, &t.model, t.timeout_ms);
    // Built, sealed and shaped for this target before anything is sent — see
    // `outbound` and `outbound_for`.
    let mut requests = outbound_for(t, ask).ok_or(NoAnswer::Unreadable)?;
    // AN ENDPOINT-FORM PICK (or a chat host borrowing an endpoint's key at
    // that endpoint's own base) CALLS ONE OF THE GATEWAY'S OWN ENDPOINTS, and
    // the gateway already knows which parameters it rejects: the learned
    // store (`gateway_unsupported_params`) is pre-stripped here exactly as the
    // relay pre-strips it, and a new rejection is remembered below. A model
    // that rejects `logprobs` then answers uncalibrated — honest — rather
    // than 400 on every decision. A borrowing host anywhere else is not that
    // endpoint (`EndpointCall::at_base`): it neither reads the store nor
    // teaches it, so another service's 400 never strips a parameter from the
    // relay's calls.
    let learned = t.endpoint.as_ref().filter(|ep| ep.at_base);
    if let (Some(ep), Some(m)) = (learned, model.as_deref()) {
        for req in requests.iter_mut() {
            if let Some(obj) = req.body.as_object_mut() {
                talaria_gateway::params::prestrip_learned(&state.pg, &ep.name, m, obj).await;
            }
        }
    }

    // THE FIRST REFUSAL IS KEPT. The chat wire makes one call per question,
    // and a config that is wrong is wrong for all of them — so when nothing
    // comes back, the reason reported is the endpoint's own words from the
    // first attempt rather than a generic "no answers". On the single-request
    // wires it is simply the one refusal there was. `decide` discards it; the
    // panel does not.
    let mut refused: Option<NoAnswer> = None;
    // Questions the model answered with a refusal of its own — documented,
    // and not a fault. Reported only when nothing else came back.
    let mut declined: Option<String> = None;
    // Each answer, with the request it came from (an index into `spent`).
    let mut reads: BTreeMap<String, (Read, usize)> = BTreeMap::new();
    // EACH REQUEST'S OWN ACCOUNT — the provider's report of what it billed
    // and which model answered, and how long it took. Per request, never
    // summed over the ask: a chat host asked three questions makes three
    // requests, and each answer is the cost and the time of its own.
    let mut spent: Vec<(Reported, u64)> = Vec::new();
    // What the requests carried, sealed exactly as they were sent — which no
    // field of a ledger row may repeat (`meter::Said`).
    let said = crate::meter::Said::of(&sealed(ask));
    for req in &requests {
        let sent = std::time::Instant::now();
        let reply = match send(http, "POST", url, Some(&req.body), key.as_deref(), timeout).await {
            Ok(v) => v,
            Err(e) => {
                if let (
                    Some(ep),
                    Some(m),
                    NoAnswer::Refused {
                        status: 400,
                        message,
                    },
                ) = (learned, model.as_deref(), &e)
                    && let Some(param) = talaria_gateway::params::rejected_param(message)
                {
                    talaria_gateway::params::remember_param(&state.pg, &ep.name, m, &param);
                }
                // NO REPLY, NOTHING BOOKED: unreachable, timed out, or a
                // non-2xx whose body carries no usage on any host observed.
                refused = refused.or(Some(e));
                continue;
            }
        };
        let took = millis(sent.elapsed());
        // The provider's account of THIS request. A failed generation can
        // still have been billed, so this is read before the body is judged.
        let this = reported(&reply);
        let refusal = refusal_in_body(&reply, key.as_deref());
        // ONE LEDGER ROW PER REQUEST THAT CAME BACK — a refusal in a 2xx only
        // when its body says it was billed (`meter::books`).
        if crate::meter::books(&reply, refusal.is_some()) {
            crate::meter::book(
                &state.pg,
                crate::meter::row(t, ask.site, &reply, model.as_deref(), took, &said),
            );
        }
        let at = spent.len();
        spent.push((this, took));
        // A 2xx that is a failure in its own words.
        if let Some(e) = refusal {
            tracing::warn!("decide: {url} answered 2xx with an error: {}", e.sentence());
            refused = refused.or(Some(e));
            continue;
        }
        match req.question.as_deref() {
            // Every question in one round trip: systemone and decisions, each
            // read by its own shape's reader.
            None => {
                let (answers, refused_ids) = match wire {
                    WIRE_DECISIONS => (
                        decisions_answers(&reply, ask),
                        decisions_declined(&reply, ask),
                    ),
                    _ => (
                        systemone_answers(&reply, ask),
                        systemone_declined(&reply, ask),
                    ),
                };
                reads.extend(answers.into_iter().map(|(id, r)| (id, (r, at))));
                if declined.is_none() && !refused_ids.is_empty() {
                    // Neither shape's refusal carries words of its own.
                    declined = Some(String::new());
                }
            }
            Some(id) => {
                let Some(question) = ask.questions.get(id) else {
                    continue;
                };
                let read = match wire {
                    WIRE_PREDICT => predict_answer(&reply, question),
                    _ => {
                        if let Some(words) = chat_refusal(&reply) {
                            declined = declined.or(Some(words));
                            continue;
                        }
                        chat_answer(&reply, question)
                    }
                };
                if let Some(r) = read {
                    reads.insert(id.to_string(), (r, at));
                }
            }
        }
    }
    // A PARTIAL ANSWER IS AN ANSWER: the questions that came back are
    // returned and the rest are absent. Only when nothing came back does the
    // reason matter — and a refusal (a config to fix) outranks a decline (a
    // judgment the model would not make).
    if reads.is_empty() {
        if let Some(e) = refused {
            return Err(e);
        }
        if let Some(words) = declined {
            return Err(NoAnswer::Declined(words));
        }
    }
    Ok(judgments(t, model.as_deref(), reads, &spent))
}

/// A duration in whole milliseconds.
fn millis(d: std::time::Duration) -> u64 {
    d.as_millis().min(u128::from(u64::MAX)) as u64
}

/// EACH ANSWER WITH THE ACCOUNT OF THE REQUEST IT CAME FROM — pure.
///
/// A request's usage and time ride every answer it produced: the request is
/// what was billed and timed, and splitting either per question would invent
/// a number, so `fanned` says how many answers shared it. Where the wire made
/// one request per question, each answer's figures are its own request's.
fn judgments(
    t: &Target,
    requested: Option<&str>,
    reads: BTreeMap<String, (Read, usize)>,
    spent: &[(Reported, u64)],
) -> BTreeMap<String, Judgment> {
    let mut shared = vec![0u32; spent.len()];
    for (_, at) in reads.values() {
        shared[*at] = shared[*at].saturating_add(1);
    }
    // The model a reply named, falling back to the first any reply named and
    // then to the one we asked for — never the other way round.
    let any_named = spent.iter().find_map(|(r, _)| r.model.clone());
    reads
        .into_iter()
        .map(|(id, ((answer, calibrated), at))| {
            let (report, took) = &spent[at];
            (
                id,
                Judgment {
                    answer,
                    calibrated,
                    provider: t.preset.clone(),
                    model: report
                        .model
                        .clone()
                        .or_else(|| any_named.clone())
                        .or_else(|| requested.map(str::to_string)),
                    latency_ms: *took,
                    tokens_in: report.tokens_in,
                    tokens_out: report.tokens_out,
                    fanned: shared[at],
                },
            )
        })
        .collect()
}

// ── What leaves this process ─────────────────────────────────────────────────

/// One request an ask becomes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Outbound {
    /// The one question this request answers, or None when it carries every
    /// question in one round trip (systemone).
    pub question: Option<String>,
    pub body: Value,
}

/// EVERY BODY THIS ASK BECOMES ON `wire`, built from the SEALED ask — the one
/// place a request body is assembled, so no wire can send one the seal
/// skipped. None when the wire cannot carry the ask at all (a Score on
/// `predict`, which `servable` refuses before this is reached).
///
///   systemone  one body, every question
///   decisions  one body, every question, in the ask's order
///   predict    one body, the one question its sheet allows
///   chat       one body per question — see the header for why
pub(crate) fn outbound(wire: &str, model: Option<&str>, ask: &Ask) -> Option<Vec<Outbound>> {
    let ask = sealed(ask);
    match wire {
        WIRE_SYSTEMONE => Some(vec![Outbound {
            question: None,
            body: systemone_request(model, &ask),
        }]),
        WIRE_DECISIONS => Some(vec![Outbound {
            question: None,
            body: decisions_request(model, &ask),
        }]),
        WIRE_PREDICT => {
            // `fans_out: false` holds this to one question; `try_decide`
            // already refused anything more.
            let (id, question) = ask.questions.iter().next()?;
            Some(vec![Outbound {
                question: Some(id.clone()),
                body: predict_request(&ask.state, question)?,
            }])
        }
        WIRE_CHAT => Some(
            ask.questions
                .iter()
                .map(|(id, question)| Outbound {
                    question: Some(id.clone()),
                    body: chat_request(model, &ask.state, question),
                })
                .collect(),
        ),
        _ => None,
    }
}

/// EVERY BODY THIS ASK BECOMES FOR THIS TARGET: `outbound`'s bodies, shaped
/// by what the target is.
///
///   chat       the host's documented `top_logprobs` ceiling, on every pick.
///              An endpoint-form pick, and a chat host that borrows an
///              endpoint's key, also get that endpoint's request
///              defaults merged UNDER the body (decide's keys win) with the
///              relay's own `deep_merge` — so a nested `provider` keeps the
///              no-train toggle (`data_collection: deny`, the live US pool)
///              beside anything decide adds — and, on OpenRouter,
///              `provider.require_parameters`, without which OpenRouter
///              silently drops a parameter its routed provider does not take
///              and `logprobs` vanishes with no error. A legacy (v1) pick
///              sends exactly the bytes it always sent, ceiling aside.
///   systemone  a host that borrows an OpenRouter endpoint's key carries that
///              endpoint's `provider` preferences in the request's own
///              `provider` field, so its no-train toggle reaches decisions
///              too.
pub(crate) fn outbound_for(t: &Target, ask: &Ask) -> Option<Vec<Outbound>> {
    let mut requests = if t.wire == WIRE_CHAT && t.ceiling != DEFAULT_LOGPROB_CEILING {
        let ask = sealed(ask);
        ask.questions
            .iter()
            .map(|(id, question)| Outbound {
                question: Some(id.clone()),
                body: chat_request_capped(t.model.as_deref(), &ask.state, question, t.ceiling),
            })
            .collect()
    } else {
        outbound(t.wire, t.model.as_deref(), ask)?
    };
    for req in requests.iter_mut() {
        if t.wire == WIRE_CHAT
            && let Some(ep) = &t.endpoint
        {
            let mut body = deep_merge(&ep.defaults, &req.body);
            if ep.openrouter {
                body = deep_merge(&body, &json!({"provider": {"require_parameters": true}}));
            }
            req.body = body;
        }
        if t.wire == WIRE_SYSTEMONE
            && let Some(prefs) = &t.provider_prefs
            && let Some(obj) = req.body.as_object_mut()
        {
            obj.insert("provider".into(), prefs.clone());
        }
    }
    Some(requests)
}

/// THE ASK AS IT LEAVES THIS PROCESS. Every string leaf of the state — a
/// ticket's text, a message, a finding — and every sentence a question says
/// goes through the gateway's own seal (`talaria_gateway::vault`), the one
/// the relay applies to every message it forwards: a credential becomes an
/// opaque `«secret:N»` handle before any decision host sees it.
///
/// WHY THIS LOSES NOTHING. A judgment about a ticket that pastes a key is the
/// same judgment over a handle — "is this urgent" does not turn on the key's
/// characters. And nothing is unsealed on the way back, because nothing in a
/// reply is text we pass on: answers are numbers and the ids we offered.
///
/// Ids are never touched. A Choice's option ids are what code switches on and
/// what the reader matches the reply against; they are ours, not a person's.
pub(crate) fn sealed(ask: &Ask) -> Ask {
    // ONE VAULT FOR THE WHOLE ASK, so a key quoted in the state and again in a
    // question is one handle, and the model reads one consistent thing.
    let mut vault = SecretVault::default();
    let state = seal_leaves(&ask.state, &mut vault);
    let mut text = |t: &String| seal_text_leaf(t, &mut vault);
    let questions = ask
        .questions
        .iter()
        .map(|(id, q)| {
            let q = match q {
                Question::Noul {
                    instructions,
                    yes_no,
                } => Question::Noul {
                    instructions: text(instructions),
                    yes_no: yes_no.as_ref().map(|(y, n)| (text(y), text(n))),
                },
                Question::Choice {
                    instructions,
                    options,
                } => Question::Choice {
                    instructions: text(instructions),
                    options: options
                        .iter()
                        .map(|o| Opt {
                            id: o.id.clone(),
                            description: text(&o.description),
                        })
                        .collect(),
                },
                Question::Score {
                    instructions,
                    levels,
                } => Question::Score {
                    instructions: text(instructions),
                    levels: levels.iter().map(&mut text).collect(),
                },
            };
            (id.clone(), q)
        })
        .collect();
    Ask {
        state,
        questions,
        // Never sent — the ledger's, not the host's.
        site: ask.site,
    }
}

/// Every string leaf, through `seal_content`. Keys are left alone: they are
/// the field names a call site chose (`ticket`, `findings`), and a question
/// refers to them by name.
fn seal_leaves(v: &Value, vault: &mut SecretVault) -> Value {
    match v {
        Value::String(_) => seal_content(v, vault),
        Value::Array(items) => Value::Array(items.iter().map(|i| seal_leaves(i, vault)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), seal_leaves(x, vault)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn seal_text_leaf(text: &str, vault: &mut SecretVault) -> String {
    match seal_content(&Value::String(text.to_string()), vault) {
        Value::String(s) => s,
        // `seal_content` maps a string to a string; anything else would be a
        // change in the gateway this crate should hear about loudly.
        other => other.to_string(),
    }
}

fn bearer(key: Option<&str>) -> Vec<(String, String)> {
    match key {
        Some(k) => vec![("authorization".into(), format!("Bearer {k}"))],
        None => Vec::new(),
    }
}

/// One round trip, with the endpoint's own refusal kept rather than logged
/// away. `decide` throws the reason out one frame later; the admin panel is
/// why it is carried that far at all.
async fn send(
    http: &HttpFetch,
    method: &str,
    url: &str,
    body: Option<&Value>,
    key: Option<&str>,
    timeout_ms: u64,
) -> Result<Value, NoAnswer> {
    let headers = bearer(key);
    let hdrs: Vec<(&str, &str)> = headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (status, text) = (http)(method, url, body, &hdrs, timeout_ms)
        .await
        .map_err(NoAnswer::Unreachable)?;
    if !(200..300).contains(&status) {
        // The provider's own words, with the key this request carried struck
        // from them: the message is logged and shown on the admin panel.
        let message = talaria_gateway::provider::quote_refusal(&text, key);
        // Still logged — a call site that fell back silently leaves this as
        // the only trace that it did.
        tracing::warn!("decide: {url} answered {status}: {message}");
        return Err(NoAnswer::Refused { status, message });
    }
    serde_json::from_str(&text).map_err(|_| NoAnswer::Unreadable)
}

/// A GET of a JSON document — a catalog, TEI's `/info` — through the same
/// door as every request: the key struck from any refusal it quotes.
pub(crate) async fn get_json(
    http: &HttpFetch,
    url: &str,
    key: Option<&str>,
    timeout_ms: u64,
) -> Result<Value, NoAnswer> {
    send(http, "GET", url, None, key, timeout_ms).await
}

/// A 2xx THAT IS A FAILURE IN ITS OWN WORDS.
///
/// OpenRouter documents it (its "Errors and Debugging" page, a fixture in
/// `sources.rs`): once a provider has sent headers the status is already
/// 200, so a failure after that arrives in the body — `{"error":{"code",
/// "message"}}` on its own with no `choices` (and, for a decision, no
/// `answers`), or on a chat choice beside partial content. Read as a refusal,
/// quoting the error's message, because that is what it is: a reply with
/// nothing to read is "the provider said why", not "a shape we do not
/// recognize".
///
/// `status` is the error's own `code` where it is an HTTP status (OpenRouter
/// "will have the same status code as error.code"), and 200 — what actually
/// arrived — where it is not.
pub(crate) fn refusal_in_body(reply: &Value, sent_key: Option<&str>) -> Option<NoAnswer> {
    // An error member that says something: `null`, `{}` and `""` do not.
    fn present(e: &Value) -> bool {
        match e {
            Value::Object(o) => !o.is_empty(),
            Value::String(s) => !s.trim().is_empty(),
            _ => false,
        }
    }
    // A top-level error beside answers is not documented anywhere; the
    // answers win, because a partial answer is an answer.
    let error = reply
        .get("error")
        .filter(|e| present(e) && reply.get("answers").is_none())
        .or_else(|| {
            reply
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|c| c.first())
                .and_then(|c| c.get("error"))
                .filter(|e| present(e))
        })?;
    let status = error
        .get("code")
        .and_then(Value::as_u64)
        .and_then(|c| u16::try_from(c).ok())
        .filter(|c| (100..600).contains(c))
        .unwrap_or(200);
    Some(NoAnswer::Refused {
        status,
        message: talaria_gateway::provider::quote_refusal(
            &json!({ "error": error }).to_string(),
            sent_key,
        ),
    })
}

// ── What the reply says about itself ─────────────────────────────────────────

/// Usage and the answering model, read off a reply. Both are the PROVIDER'S
/// account of the request, not ours.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Reported {
    pub tokens_in: Option<u32>,
    pub tokens_out: Option<u32>,
    /// The model the reply names. `jev-latest` is an alias and TypeSafe's own
    /// response documents this as "may differ from the alias supplied", so the
    /// requested id is a question and this is the answer.
    pub model: Option<String>,
}

/// Read a reply's self-report, in whichever of the two spellings came back.
///
/// Both observed rather than assumed: TypeSafe's `SystemOneResponse` carries
/// `{model, usage: {input_tokens, output_tokens}}` from its own OpenAPI
/// document — and OpenAI's and Vercel's Decisions replies document the same
/// spelling — and every OpenAI-compatible endpoint the chat wire talks to
/// carries `{model, usage: {prompt_tokens, completion_tokens}}`. A wire that
/// reports neither — the classifier's `/predict` — answers an empty report
/// rather than a zero, because "not reported" and "cost nothing" are
/// different facts and a zero would make a site look free.
pub(crate) fn reported(reply: &Value) -> Reported {
    let count = |owner: Option<&Value>, a: &str, b: &str| -> Option<u32> {
        let o = owner?;
        o.get(a)
            .or_else(|| o.get(b))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    };
    let usage = reply.get("usage");
    Reported {
        tokens_in: count(usage, "input_tokens", "prompt_tokens"),
        tokens_out: count(usage, "output_tokens", "completion_tokens"),
        model: reply
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
    }
}

// ── Shared numeric helpers ───────────────────────────────────────────────────

/// Normalize non-negative weights into a distribution. None when nothing is
/// positive — an all-zero reply is not a uniform belief, it is no answer, and
/// a non-finite weight is dropped rather than poisoning the sum.
fn normalize(weights: &[f64]) -> Option<Vec<f64>> {
    let usable = |w: f64| if w.is_finite() && w > 0.0 { w } else { 0.0 };
    let total: f64 = weights.iter().copied().map(usable).sum();
    // Not finite covers the overflow case too: weights that sum past f64 would
    // divide every share to zero, which is not a distribution.
    if total <= 0.0 || !total.is_finite() {
        return None;
    }
    Some(weights.iter().copied().map(|w| usable(w) / total).collect())
}

/// The probability-weighted position over levels, 0-indexed.
///
/// COMPUTED HERE RATHER THAN READ OFF THE REPLY, so the position is always
/// the distribution it came with. The index is not a guess: TypeSafe's own
/// OpenAPI document says of a Score's levels "Each description's position
/// determines its score, starting at zero", its `score` is "the
/// probability-weighted average of the rubric levels", and the documented
/// examples bear it out (TypeSafe's `{"0":0.1,"1":0.1,"2":0.8}` with score
/// 1.7; Requesty's Luna answer with score 3.1).
fn weighted_position(probabilities: &[f64]) -> f64 {
    probabilities
        .iter()
        .enumerate()
        .map(|(i, p)| i as f64 * p)
        .sum()
}

/// How concentrated a distribution is, as the top probability. Used only when
/// a provider gives probabilities and no confidence of its own.
fn concentration(probabilities: &[f64]) -> f64 {
    probabilities.iter().copied().fold(0.0, f64::max)
}

/// The state as one block of text, for the wires that take a single string.
fn state_text(state: &Value) -> String {
    match state {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|i| match i {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

// ── systemone ────────────────────────────────────────────────────────────────

pub(crate) fn systemone_request(model: Option<&str>, ask: &Ask) -> Value {
    let mut questions = serde_json::Map::new();
    for (id, q) in &ask.questions {
        let body = match q {
            Question::Noul {
                instructions,
                yes_no,
            } => {
                let mut m = json!({"type": "noul", "instructions": instructions});
                if let Some((yes, no)) = yes_no {
                    m["criteria"] = json!({"true": yes, "false": no});
                }
                m
            }
            Question::Choice {
                instructions,
                options,
            } => {
                let criteria: serde_json::Map<String, Value> = options
                    .iter()
                    .map(|o| (o.id.clone(), json!(o.description)))
                    .collect();
                json!({"type": "choice", "instructions": instructions, "criteria": criteria})
            }
            Question::Score {
                instructions,
                levels,
            } => json!({"type": "score", "instructions": instructions, "criteria": levels}),
        };
        questions.insert(id.clone(), body);
    }
    let mut req = json!({"state": ask.state, "questions": questions});
    if let Some(m) = model {
        req["model"] = json!(m);
    }
    req
}

pub(crate) fn systemone_answers(reply: &Value, ask: &Ask) -> BTreeMap<String, Read> {
    let Some(answers) = reply.get("answers").and_then(|a| a.as_object()) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (id, question) in &ask.questions {
        let Some(a) = answers.get(id) else { continue };
        // A partial answer IS an answer: an id the provider skipped is simply
        // absent, and the caller falls back for that one id alone.
        if let Some(read) = systemone_one(a, question) {
            out.insert(id.clone(), read);
        }
    }
    out
}

/// The asked questions the model DECLINED. Documented by every System One
/// host that says anything about it — OpenRouter's `DecisionsRefusalAnswer`
/// ("The provider declined to answer this question; no value or
/// probabilities are returned"), Requesty's "check `type` before reading the
/// value" with `{"type": "refusal"}` as its example — and carrying no words.
pub(crate) fn systemone_declined(reply: &Value, ask: &Ask) -> Vec<String> {
    let Some(answers) = reply.get("answers").and_then(|a| a.as_object()) else {
        return Vec::new();
    };
    ask.questions
        .keys()
        .filter(|id| {
            answers
                .get(id.as_str())
                .and_then(|a| a.get("type"))
                .and_then(Value::as_str)
                == Some("refusal")
        })
        .cloned()
        .collect()
}

fn systemone_one(a: &Value, question: &Question) -> Option<Read> {
    // A refusal is not an answer of any type, whatever else it carries.
    if a.get("type").and_then(Value::as_str) == Some("refusal") {
        return None;
    }
    let conf = a.get("confidence").and_then(|c| c.as_f64());
    match question {
        Question::Noul { .. } => {
            let p = a.get("noul")?.as_f64()?;
            // The model's own calibrated probability — nothing to derive.
            Some((Answer::Noul(p.clamp(0.0, 1.0)), true))
        }
        Question::Choice { options, .. } => {
            let chosen = a.get("choice")?.as_str()?;
            // AN ANSWER OUTSIDE THE OFFERED IDS IS NOT AN ANSWER. The wire
            // guarantees the schema, not that we and the provider agree about
            // what was asked; a call site switching on an id it never offered
            // is the one failure this port must not pass through.
            let opt = options.iter().find(|o| o.id == chosen)?;
            let probabilities = probs_by_id(a.get("probabilities"), options);
            let confidence = conf.or_else(|| {
                let ps: Vec<f64> = probabilities.values().copied().collect();
                (!ps.is_empty()).then(|| concentration(&ps))
            });
            Some((
                Answer::Choice {
                    id: opt.id.clone(),
                    probabilities,
                    confidence: confidence.unwrap_or(0.0).clamp(0.0, 1.0),
                },
                confidence.is_some(),
            ))
        }
        Question::Score { levels, .. } => score_from(a, levels.len(), conf),
    }
}

/// A Score answer, on either decision wire: the position derived from the
/// per-level distribution where one came back (`level_distribution`), else
/// the provider's stated `score`, uncalibrated.
fn score_from(a: &Value, levels: usize, conf: Option<f64>) -> Option<Read> {
    if let Some(probabilities) = level_distribution(a.get("probabilities"), levels) {
        let confidence = conf.unwrap_or_else(|| concentration(&probabilities));
        return Some((
            Answer::Score {
                position: weighted_position(&probabilities),
                probabilities,
                confidence: confidence.clamp(0.0, 1.0),
            },
            true,
        ));
    }
    // No usable distribution: take the position the provider states, mapped
    // into our 0-indexed range, and say the number is not one we can stand
    // behind.
    let score = a.get("score")?.as_f64()?;
    let span = levels.saturating_sub(1) as f64;
    Some((
        Answer::Score {
            position: score.clamp(0.0, span),
            probabilities: Vec::new(),
            confidence: conf.unwrap_or(0.0).clamp(0.0, 1.0),
        },
        false,
    ))
}

/// A Score's per-level distribution, lowest level first, in the two shapes
/// hosts were seen sending — and no other:
///
///   `{"0": p, "1": p, …}`             keyed by level index. TypeSafe's
///                                     `ScoreAnswer` and OpenRouter's
///                                     `DecisionsScoreAnswer`, both with a
///                                     documented example.
///   `[{"value": i, "probability": p}]` Requesty's documented answer from
///                                     `openai/gpt-6-luna` — and, with each
///                                     level's `label` beside it, the
///                                     `decisions` wire's Score as OpenAI and
///                                     Vercel document it ("the level
///                                     indexes, starting at 0").
///
/// A bare array of numbers is NOT read. No host was seen sending one; this
/// reader once expected exactly that, and so read every Jev Score answer as
/// having no distribution at all.
///
/// A level the reply leaves out weighs zero. A level we did not ask for — an
/// index past the end, or a key that is not an index — means the reply and
/// the question disagree about the scale, and nothing is read rather than a
/// distribution over the wrong levels.
fn level_distribution(raw: Option<&Value>, levels: usize) -> Option<Vec<f64>> {
    let index = |k: &Value| -> Option<usize> {
        let i = match k {
            Value::String(s) => s.trim().parse::<usize>().ok()?,
            Value::Number(n) => {
                let f = n.as_f64()?;
                if f < 0.0 || f.fract() != 0.0 {
                    return None;
                }
                f as usize
            }
            _ => return None,
        };
        (i < levels).then_some(i)
    };
    let mut weights = vec![0.0; levels];
    let mut seen = 0usize;
    match raw? {
        Value::Object(by_level) => {
            for (k, p) in by_level {
                weights[index(&Value::String(k.clone()))?] = p.as_f64()?;
                seen += 1;
            }
        }
        Value::Array(pairs) => {
            for pair in pairs {
                weights[index(pair.get("value")?)?] = pair.get("probability")?.as_f64()?;
                seen += 1;
            }
        }
        _ => return None,
    }
    if seen == 0 {
        return None;
    }
    normalize(&weights)
}

/// `probabilities` keyed by option id, keeping only ids we offered and
/// renormalizing over them.
fn probs_by_id(raw: Option<&Value>, options: &[Opt]) -> BTreeMap<String, f64> {
    let Some(obj) = raw.and_then(|p| p.as_object()) else {
        return BTreeMap::new();
    };
    let weights: Vec<f64> = options
        .iter()
        .map(|o| obj.get(&o.id).and_then(|v| v.as_f64()).unwrap_or(0.0))
        .collect();
    match normalize(&weights) {
        Some(ps) => options.iter().map(|o| o.id.clone()).zip(ps).collect(),
        None => BTreeMap::new(),
    }
}

// ── decisions ────────────────────────────────────────────────────────────────

/// THE OPENAI DECISIONS REQUEST: `model`, `input`, and `questions` as one
/// array in the ask's order, each named by its id so its answer can be told
/// from its neighbours'. The shape is OpenAI's create reference; how each
/// primitive becomes a question is the mapping Vercel documents for a System
/// One request moved onto it (`docs/vercel-decision.txt`):
///
///   Noul    `predicate`, its yes and no meanings — which the shape has no
///           field for — written into its instructions
///   Choice  `choice`, `choices: [{value: id, description}]`
///   Score   `score`, `levels: [{label}]`, lowest first
pub(crate) fn decisions_request(model: Option<&str>, ask: &Ask) -> Value {
    let questions: Vec<Value> = ask
        .questions
        .iter()
        .map(|(id, q)| match q {
            Question::Noul {
                instructions,
                yes_no,
            } => json!({
                "type": "predicate",
                "name": id,
                "instructions": predicate_instructions(instructions, yes_no.as_ref()),
            }),
            Question::Choice {
                instructions,
                options,
            } => json!({
                "type": "choice",
                "name": id,
                "instructions": instructions,
                "choices": options
                    .iter()
                    .map(|o| json!({"value": o.id, "description": o.description}))
                    .collect::<Vec<_>>(),
            }),
            Question::Score {
                instructions,
                levels,
            } => json!({
                "type": "score",
                "name": id,
                "instructions": instructions,
                "levels": levels.iter().map(|l| json!({"label": l})).collect::<Vec<_>>(),
            }),
        })
        .collect();
    let mut req = serde_json::Map::new();
    // Always Some here: `model` is required on this wire, and a pick naming
    // none is refused before a body is built (`pick_needs_model`).
    if let Some(m) = model {
        req.insert("model".into(), json!(m));
    }
    req.insert("input".into(), decisions_input(&ask.state));
    req.insert("questions".into(), Value::Array(questions));
    Value::Object(req)
}

/// A Noul's instructions as a predicate carries them. The shape has no
/// criteria member; Vercel's mapping writes a boolean's `{true, false}`
/// criteria "into `instructions`", and this is that sentence.
fn predicate_instructions(instructions: &str, yes_no: Option<&(String, String)>) -> String {
    match yes_no {
        None => instructions.to_string(),
        Some((yes, no)) => format!("{instructions}\nTrue: {yes}\nFalse: {no}"),
    }
}

/// THE STATE AS `input`, by the mapping Vercel documents: a string is the
/// input as it is; an object, or a non-empty array of objects, is one user
/// message carrying it as an `input_json` part (OpenAI: "A JSON object or an
/// array of objects rendered as text"); any other value — an array of
/// strings, a number — is its JSON text.
fn decisions_input(state: &Value) -> Value {
    let structured = match state {
        Value::Object(_) => true,
        Value::Array(items) => !items.is_empty() && items.iter().all(Value::is_object),
        _ => false,
    };
    match state {
        Value::String(s) => json!(s),
        _ if structured => json!([
            {"role": "user", "content": [{"type": "input_json", "data": state}]}
        ]),
        other => json!(other.to_string()),
    }
}

/// EACH ASKED QUESTION WITH THE ANSWER THAT IS ITS OWN. Answers come back "in
/// question order" (OpenAI's reference), each carrying its question's `name`
/// — which this wire always sends — so the name decides: the answer at the
/// question's position when it names that question, else the answer that
/// does, else an unnamed one at its position. A reply that drops one answer
/// from the middle still pairs every other answer with its own question, and
/// never with its neighbour's. That last fallback holds only while the
/// positions line up — one answer for every question asked: a reply both
/// short and unnamed cannot say which question it dropped, so its unnamed
/// answers pair with none rather than with a neighbour.
fn decisions_paired<'a>(
    reply: &'a Value,
    ask: &'a Ask,
) -> Vec<(&'a String, &'a Question, &'a Value)> {
    let Some(answers) = reply.get("answers").and_then(Value::as_array) else {
        return Vec::new();
    };
    let aligned = answers.len() == ask.questions.len();
    ask.questions
        .iter()
        .enumerate()
        .filter_map(|(i, (id, q))| {
            let names = |a: &&Value| a.get("name").and_then(Value::as_str) == Some(id.as_str());
            let unnamed = |a: &&Value| aligned && a.get("name").is_none_or(Value::is_null);
            let at = answers.get(i);
            let a = at
                .filter(names)
                .or_else(|| answers.iter().find(names))
                .or_else(|| at.filter(unnamed))?;
            Some((id, q, a))
        })
        .collect()
}

/// The answers a `decisions` reply carries, by question id. A PARTIAL ANSWER
/// IS AN ANSWER: a question with no answer of its own, a refusal, or an
/// answer of another type than was asked is simply absent.
pub(crate) fn decisions_answers(reply: &Value, ask: &Ask) -> BTreeMap<String, Read> {
    decisions_paired(reply, ask)
        .into_iter()
        .filter_map(|(id, q, a)| decisions_one(a, q).map(|r| (id.clone(), r)))
        .collect()
}

/// The asked questions the model DECLINED: "Any question can return a
/// refusal instead of an answer; other questions can still receive answers"
/// — `{"type": "refusal", "name": …}` in that question's position, with no
/// words of the model's own.
pub(crate) fn decisions_declined(reply: &Value, ask: &Ask) -> Vec<String> {
    decisions_paired(reply, ask)
        .into_iter()
        .filter(|(_, _, a)| a.get("type").and_then(Value::as_str) == Some("refusal"))
        .map(|(id, _, _)| id.clone())
        .collect()
}

fn decisions_one(a: &Value, question: &Question) -> Option<Read> {
    let asked = match question {
        Question::Noul { .. } => "predicate",
        Question::Choice { .. } => "choice",
        Question::Score { .. } => "score",
    };
    // A refusal is not an answer, and an answer of another type than the
    // question asked means the reply and the question disagree.
    if a.get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t != asked)
    {
        return None;
    }
    let conf = a.get("confidence").and_then(Value::as_f64);
    match question {
        Question::Noul { .. } => {
            let p = a.get("probability")?.as_f64()?;
            // The model's own probability that the predicate holds.
            Some((Answer::Noul(p.clamp(0.0, 1.0)), true))
        }
        Question::Choice { options, .. } => {
            // VALUES ARE TYPED: a boolean `true` is not the string id "true",
            // and every id we offer is a string. An answer outside the
            // offered ids is not an answer.
            let chosen = a.get("choice")?.as_str()?;
            let opt = options.iter().find(|o| o.id == chosen)?;
            let probabilities = probs_by_value(a.get("probabilities"), options);
            let confidence = conf.or_else(|| {
                let ps: Vec<f64> = probabilities.values().copied().collect();
                (!ps.is_empty()).then(|| concentration(&ps))
            });
            Some((
                Answer::Choice {
                    id: opt.id.clone(),
                    probabilities,
                    confidence: confidence.unwrap_or(0.0).clamp(0.0, 1.0),
                },
                confidence.is_some(),
            ))
        }
        Question::Score { levels, .. } => score_from(a, levels.len(), conf),
    }
}

/// A Choice's `[{value, probability}]` keyed by the option ids we offered,
/// renormalized over them. A value we did not offer — a boolean among them —
/// weighs nothing; the first entry for an id is its weight.
fn probs_by_value(raw: Option<&Value>, options: &[Opt]) -> BTreeMap<String, f64> {
    let Some(pairs) = raw.and_then(Value::as_array) else {
        return BTreeMap::new();
    };
    let weights: Vec<f64> = options
        .iter()
        .map(|o| {
            pairs
                .iter()
                .find(|p| p.get("value").and_then(Value::as_str) == Some(o.id.as_str()))
                .and_then(|p| p.get("probability"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
        })
        .collect();
    match normalize(&weights) {
        Some(ps) => options.iter().map(|o| o.id.clone()).zip(ps).collect(),
        None => BTreeMap::new(),
    }
}

// ── predict ──────────────────────────────────────────────────────────────────

/// TEI's `/predict` takes pairs. A Noul asks one: does the state entail the
/// condition? A Choice asks one per option, batched into a single call, and
/// the winner is the option the classifier scores highest.
pub(crate) fn predict_request(state: &Value, question: &Question) -> Option<Value> {
    let text = state_text(state);
    let pairs: Vec<Value> = match question {
        Question::Noul { instructions, .. } => {
            vec![json!([text, instructions])]
        }
        Question::Choice { options, .. } => options
            .iter()
            .map(|o| json!([text.clone(), o.description.clone()]))
            .collect(),
        // Declared unserved in the registry; unreachable through `decide`.
        Question::Score { .. } => return None,
    };
    Some(json!({"inputs": pairs, "truncate": true}))
}

/// The labels `predict_yes` reads as yes, and as no — lowercased.
pub(crate) const YES_LABELS: [&str; 5] = ["entailment", "yes", "true", "label_1", "positive"];
pub(crate) const NO_LABELS: [&str; 5] = ["contradiction", "no", "false", "label_0", "negative"];

/// WILL THE PREDICT WIRE READ THIS HEAD'S ANSWERS? Only a head with a label
/// it reads as yes: a sentiment or topic classifier answers labels like
/// `admiration` or `sports`, and every question asked of it would come back
/// unreadable. Read off TEI's `/info` before anyone picks it.
pub(crate) fn reads_labels(labels: &[String]) -> bool {
    labels
        .iter()
        .any(|l| YES_LABELS.contains(&l.trim().to_lowercase().as_str()))
}

/// p(yes) out of one classification head's label set.
///
/// THREE LABEL VOCABULARIES, because that is what is actually deployed: an NLI
/// model answers entailment/neutral/contradiction, a fine-tune answers
/// yes/no or true/false, and an untouched binary head answers LABEL_1/LABEL_0.
/// Neutral is deliberately EXCLUDED from the denominator for NLI: "the state
/// neither entails nor contradicts this" is not evidence for no, and folding
/// it in drags every answer toward 0.5.
fn predict_yes(labels: &[(String, f64)]) -> Option<f64> {
    let find = |names: &[&str]| -> Option<f64> {
        labels
            .iter()
            .find(|(l, _)| names.contains(&l.trim().to_lowercase().as_str()))
            .map(|(_, s)| *s)
    };
    let yes = find(&YES_LABELS);
    let no = find(&NO_LABELS);
    match (yes, no) {
        (Some(y), Some(n)) => normalize(&[y, n]).map(|ps| ps[0]),
        // A single-label head reports only the positive score; it is already a
        // probability.
        (Some(y), None) if (0.0..=1.0).contains(&y) => Some(y),
        _ => None,
    }
}

fn label_scores(entry: &Value) -> Vec<(String, f64)> {
    entry
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    Some((
                        e.get("label")?.as_str()?.to_string(),
                        e.get("score")?.as_f64()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn predict_answer(reply: &Value, question: &Question) -> Option<Read> {
    let rows = reply.as_array()?;
    match question {
        Question::Noul { .. } => {
            let p = predict_yes(&label_scores(rows.first()?))?;
            Some((Answer::Noul(p.clamp(0.0, 1.0)), true))
        }
        Question::Choice { options, .. } => {
            if rows.len() != options.len() {
                return None;
            }
            let weights: Vec<f64> = rows
                .iter()
                .map(|r| predict_yes(&label_scores(r)).unwrap_or(0.0))
                .collect();
            let probabilities = normalize(&weights)?;
            let (top, _) =
                probabilities
                    .iter()
                    .enumerate()
                    .fold(
                        (0usize, f64::MIN),
                        |(bi, bp), (i, p)| {
                            if *p > bp { (i, *p) } else { (bi, bp) }
                        },
                    );
            Some((
                Answer::Choice {
                    id: options[top].id.clone(),
                    probabilities: options
                        .iter()
                        .map(|o| o.id.clone())
                        .zip(probabilities.iter().copied())
                        .collect(),
                    confidence: concentration(&probabilities),
                },
                true,
            ))
        }
        Question::Score { .. } => None,
    }
}

// ── chat ─────────────────────────────────────────────────────────────────────

/// The one-token alphabet a question offers, paired with what each token
/// means. Shared by the builder and the reader so the prompt and the parse
/// cannot disagree about which letter was which option.
fn chat_alphabet(question: &Question) -> Vec<(String, String)> {
    match question {
        Question::Noul { yes_no, .. } => {
            let (yes, no) = yes_no
                .clone()
                .unwrap_or_else(|| ("the condition holds".into(), "it does not".into()));
            vec![("YES".into(), yes), ("NO".into(), no)]
        }
        Question::Choice { options, .. } => options
            .iter()
            .take(LETTERS.len())
            .enumerate()
            .map(|(i, o)| (LETTERS[i].to_string(), o.description.clone()))
            .collect(),
        Question::Score { levels, .. } => levels
            .iter()
            .enumerate()
            .map(|(i, l)| ((i + 1).to_string(), l.clone()))
            .collect(),
    }
}

pub(crate) fn chat_request(model: Option<&str>, state: &Value, question: &Question) -> Value {
    chat_request_capped(model, state, question, DEFAULT_LOGPROB_CEILING)
}

/// `chat_request` under a host's documented `top_logprobs` ceiling.
pub(crate) fn chat_request_capped(
    model: Option<&str>,
    state: &Value,
    question: &Question,
    ceiling: usize,
) -> Value {
    let alphabet = chat_alphabet(question);
    let instructions = match question {
        Question::Noul { instructions, .. }
        | Question::Choice { instructions, .. }
        | Question::Score { instructions, .. } => instructions,
    };
    let tokens: Vec<&str> = alphabet.iter().map(|(t, _)| t.as_str()).collect();
    let menu: Vec<String> = alphabet
        .iter()
        .map(|(t, meaning)| format!("{t} = {meaning}"))
        .collect();
    let system = [
        "You answer a single question about the material below with exactly one token and nothing else.".to_string(),
        format!("THE QUESTION: {instructions}"),
        format!("ANSWER WITH EXACTLY ONE OF: {}", tokens.join(" ")),
        menu.join("\n"),
        "Reply with that one token only. No punctuation, no explanation, no quotes.".to_string(),
    ]
    .join("\n");
    let mut req = json!({
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": state_text(state)},
        ],
        // A decision that answers differently on a re-read is not a decision.
        "temperature": 0,
        // One token is the answer; the allowance is for a model that emits a
        // leading space or a stray newline.
        "max_tokens": 4,
        "logprobs": true,
        // Enough of the distribution to cover every token we offered, within
        // the ceiling the host documents.
        "top_logprobs": ceiling.min(tokens.len().max(2) * 2),
        "stream": false,
    });
    if let Some(m) = model {
        req["model"] = json!(m);
    }
    req
}

/// The reply's first content token and, when the endpoint served them, the
/// alternatives it was weighed against.
fn chat_first_token(reply: &Value) -> Option<(String, Vec<(String, f64)>)> {
    let choice = reply.get("choices")?.as_array()?.first()?;
    let text = choice
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or_default()
        .to_string();
    let alternatives = choice
        .get("logprobs")
        .and_then(|l| l.get("content"))
        .and_then(|c| c.as_array())
        .and_then(|c| c.first())
        .and_then(|first| first.get("top_logprobs"))
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    Some((
                        e.get("token")?.as_str()?.to_string(),
                        e.get("logprob")?.as_f64()?,
                    ))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some((text, alternatives))
}

/// A chat model's own refusal — `message.refusal`, which OpenRouter's errors
/// page documents ("Chat Completions returns `message.refusal` with
/// `finish_reason: "content_filter"`") and which is the OpenAI chat
/// message's own field. A documented answer meaning "I will not judge
/// this", with the model's words in it; redacted like any quoted text.
pub(crate) fn chat_refusal(reply: &Value) -> Option<String> {
    let words = reply
        .get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("refusal")?
        .as_str()?
        .trim();
    if words.is_empty() {
        return None;
    }
    Some(talaria_gateway::guard::redact_secrets(words, None).0)
}

/// Does this token name this answer? Tokens arrive with leading spaces and in
/// whatever case the model felt like, and `"A"` must not match the `A` inside
/// `"ANSWER"` — so the comparison is on the trimmed, case-folded whole token.
fn token_is(token: &str, want: &str) -> bool {
    token
        .trim()
        .trim_matches(['"', '\'', '.', ','])
        .eq_ignore_ascii_case(want)
}

pub(crate) fn chat_answer(reply: &Value, question: &Question) -> Option<Read> {
    let alphabet = chat_alphabet(question);
    let (text, alternatives) = chat_first_token(reply)?;

    // The distribution, when the endpoint served logprobs: one weight per
    // token we offered, summing each token's alternatives.
    let weights: Vec<f64> = alphabet
        .iter()
        .map(|(tok, _)| {
            alternatives
                .iter()
                .filter(|(t, _)| token_is(t, tok))
                .map(|(_, lp)| lp.exp())
                .sum::<f64>()
        })
        .collect();
    let distribution = normalize(&weights).filter(|_| !alternatives.is_empty());

    // The answer itself. The text is authoritative — it is what the model
    // actually emitted — and the distribution only says how sure it was.
    let said = text.trim();
    let picked = alphabet
        .iter()
        .position(|(tok, _)| {
            said.split_whitespace()
                .next()
                .is_some_and(|w| token_is(w, tok))
        })
        .or_else(|| {
            // No parseable text, but a distribution: take its argmax rather
            // than throwing away a usable call.
            distribution.as_ref().map(|ps| {
                ps.iter()
                    .enumerate()
                    .fold(
                        (0usize, f64::MIN),
                        |(bi, bp), (i, p)| {
                            if *p > bp { (i, *p) } else { (bi, bp) }
                        },
                    )
                    .0
            })
        })?;

    let calibrated = distribution.is_some();
    let ps = distribution.unwrap_or_default();
    match question {
        Question::Noul { .. } => {
            // Index 0 is YES by construction in `chat_alphabet`.
            let p = ps
                .first()
                .copied()
                .unwrap_or(if picked == 0 { 1.0 } else { 0.0 });
            Some((Answer::Noul(p.clamp(0.0, 1.0)), calibrated))
        }
        Question::Choice { options, .. } => {
            let id = options.get(picked)?.id.clone();
            let probabilities = if ps.is_empty() {
                BTreeMap::new()
            } else {
                options
                    .iter()
                    .map(|o| o.id.clone())
                    .zip(ps.iter().copied())
                    .collect()
            };
            let confidence = if ps.is_empty() {
                0.0
            } else {
                concentration(&ps)
            };
            Some((
                Answer::Choice {
                    id,
                    probabilities,
                    confidence,
                },
                calibrated,
            ))
        }
        Question::Score { levels, .. } => {
            if ps.len() == levels.len() {
                return Some((
                    Answer::Score {
                        position: weighted_position(&ps),
                        probabilities: ps.clone(),
                        confidence: concentration(&ps),
                    },
                    calibrated,
                ));
            }
            Some((
                Answer::Score {
                    position: picked as f64,
                    probabilities: Vec::new(),
                    confidence: 0.0,
                },
                false,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::fixture;

    fn opts() -> Vec<Opt> {
        vec![
            Opt::new("billing", "payment or subscription issues"),
            Opt::new("technical", "bugs or integration problems"),
            Opt::new("sales", "pricing or account questions"),
        ]
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    // ── systemone ────────────────────────────────────────────────────────────

    #[test]
    fn the_systemone_request_is_state_plus_named_questions_in_the_documented_shape() {
        let ask = Ask::new(json!({"message": "my card was charged twice"}))
            .q(
                "refund",
                Question::noul("Does the customer request a refund?"),
            )
            .q(
                "team",
                Question::choice("Which team should handle this", opts()),
            )
            .q(
                "anger",
                Question::score(
                    "How frustrated the customer appears",
                    vec![
                        "calm".into(),
                        "frustrated but civil".into(),
                        "very angry".into(),
                    ],
                ),
            );
        let req = systemone_request(Some("jev-latest"), &ask);
        assert_eq!(req["model"], json!("jev-latest"));
        assert_eq!(req["state"]["message"], json!("my card was charged twice"));
        assert_eq!(req["questions"]["refund"]["type"], json!("noul"));
        assert!(req["questions"]["refund"].get("criteria").is_none());
        // A choice's criteria is a MAP of option id → description…
        assert_eq!(
            req["questions"]["team"]["criteria"]["billing"],
            json!("payment or subscription issues")
        );
        // …and a score's is an ORDERED ARRAY of level descriptions.
        assert_eq!(
            req["questions"]["anger"]["criteria"],
            json!(["calm", "frustrated but civil", "very angry"])
        );
    }

    #[test]
    fn a_nouls_yes_and_no_meanings_ride_as_the_documented_true_false_criteria() {
        let ask = Ask::new(json!("x")).q(
            "q",
            Question::noul_meaning("is it urgent", "someone is blocked now", "it can wait"),
        );
        let req = systemone_request(None, &ask);
        assert_eq!(
            req["questions"]["q"]["criteria"],
            json!({"true": "someone is blocked now", "false": "it can wait"})
        );
        assert!(req.get("model").is_none(), "no model, no key in the body");
    }

    #[test]
    fn a_noul_answer_is_the_probability_itself_and_is_calibrated_by_construction() {
        let ask = Ask::new(json!("x")).q("q", Question::noul("is it raining"));
        let reply = json!({"answers": {"q": {"type": "noul", "noul": 0.87}}});
        let got = systemone_answers(&reply, &ask);
        assert_eq!(got["q"], (Answer::Noul(0.87), true));
    }

    #[test]
    fn a_choice_answer_keeps_the_offered_ids_and_renormalizes_over_them() {
        let ask = Ask::new(json!("x")).q("q", Question::choice("which team", opts()));
        let reply = json!({"answers": {"q": {
            "type": "choice",
            "choice": "technical",
            "probabilities": {"billing": 0.1, "technical": 0.8, "sales": 0.1},
            "confidence": 0.8,
        }}});
        let (answer, calibrated) = systemone_answers(&reply, &ask)
            .remove("q")
            .expect("answered");
        assert!(calibrated);
        match answer {
            Answer::Choice {
                id,
                probabilities,
                confidence,
            } => {
                assert_eq!(id, "technical");
                assert!(close(confidence, 0.8));
                assert!(close(probabilities["technical"], 0.8));
                assert_eq!(probabilities.len(), 3);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_choice_outside_the_offered_ids_is_dropped_rather_than_handed_to_a_call_site() {
        // THE ONE FAILURE THIS PORT MUST NOT PASS THROUGH: a call site
        // switching on an id it never offered.
        let ask = Ask::new(json!("x")).q("q", Question::choice("which team", opts()));
        let reply = json!({"answers": {"q": {
            "type": "choice", "choice": "legal", "confidence": 0.99,
        }}});
        assert!(systemone_answers(&reply, &ask).is_empty());
    }

    #[test]
    fn a_score_position_is_derived_from_the_distribution_not_read_off_the_reply() {
        // The reply says 2.0; the distribution says 1.0. We take the
        // distribution, so the position and the probabilities beside it can
        // never disagree.
        let ask = Ask::new(json!("x")).q(
            "q",
            Question::score(
                "how angry",
                vec!["calm".into(), "cross".into(), "furious".into()],
            ),
        );
        let reply = json!({"answers": {"q": {
            "type": "score", "score": 2.0,
            "probabilities": {"0": 0.0, "1": 1.0, "2": 0.0}, "confidence": 0.9,
        }}});
        let (answer, calibrated) = systemone_answers(&reply, &ask)
            .remove("q")
            .expect("answered");
        assert!(calibrated);
        match answer {
            Answer::Score {
                position,
                confidence,
                ..
            } => {
                assert!(close(position, 1.0), "weighted over 0-indexed levels");
                assert!(close(confidence, 0.9));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_score_with_no_usable_distribution_still_answers_but_says_it_is_uncalibrated() {
        let ask = Ask::new(json!("x")).q(
            "q",
            Question::score(
                "how angry",
                vec!["calm".into(), "cross".into(), "furious".into()],
            ),
        );
        let reply = json!({"answers": {"q": {"type": "score", "score": 1.5}}});
        let (answer, calibrated) = systemone_answers(&reply, &ask)
            .remove("q")
            .expect("answered");
        assert!(
            !calibrated,
            "no distribution means no number to stand behind"
        );
        assert_eq!(answer.position(), Some(1.5));
    }

    #[test]
    fn a_partial_answer_set_returns_what_came_back_and_omits_what_did_not() {
        let ask = Ask::new(json!("x"))
            .q("a", Question::noul("one"))
            .q("b", Question::noul("two"));
        let reply = json!({"answers": {"a": {"type": "noul", "noul": 0.6}}});
        let got = systemone_answers(&reply, &ask);
        assert_eq!(
            got.len(),
            1,
            "four good answers are never binned over one bad"
        );
        assert!(got.contains_key("a"));
        assert!(!got.contains_key("b"));
    }

    #[test]
    fn a_reply_with_no_answers_object_yields_nothing_rather_than_a_default() {
        let ask = Ask::new(json!("x")).q("q", Question::noul("one"));
        assert!(systemone_answers(&json!({"error": "nope"}), &ask).is_empty());
        assert!(systemone_answers(&json!({"answers": 7}), &ask).is_empty());
    }

    // ── predict ──────────────────────────────────────────────────────────────

    #[test]
    fn a_noul_predict_request_is_one_premise_hypothesis_pair() {
        let req = predict_request(
            &json!("the deploy is failing"),
            &Question::noul("is this urgent"),
        )
        .expect("built");
        assert_eq!(
            req["inputs"],
            json!([["the deploy is failing", "is this urgent"]])
        );
    }

    #[test]
    fn a_choice_predict_request_batches_one_pair_per_option_in_offer_order() {
        let req = predict_request(&json!("help"), &Question::choice("which team", opts()))
            .expect("built");
        let rows = req["inputs"].as_array().expect("an array");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1][1], json!("bugs or integration problems"));
    }

    #[test]
    fn a_score_is_refused_by_the_predict_wire_because_the_registry_never_offers_it() {
        assert!(
            predict_request(
                &json!("x"),
                &Question::score("how much", vec!["a".into(), "b".into()])
            )
            .is_none()
        );
    }

    #[test]
    fn nli_labels_read_entailment_against_contradiction_and_ignore_neutral() {
        // NEUTRAL IS EXCLUDED ON PURPOSE: "neither entails nor contradicts" is
        // not evidence for no, and including it drags every answer to 0.5.
        let reply = json!([[
            {"label": "entailment", "score": 0.6},
            {"label": "neutral", "score": 0.3},
            {"label": "contradiction", "score": 0.2},
        ]]);
        let (answer, calibrated) =
            predict_answer(&reply, &Question::noul("is it urgent")).expect("answered");
        assert!(calibrated);
        assert!(close(answer.probability().expect("a noul"), 0.75)); // 0.6/(0.6+0.2)
    }

    #[test]
    fn the_three_deployed_label_vocabularies_all_read() {
        for (yes, no) in [
            ("entailment", "contradiction"),
            ("yes", "no"),
            ("LABEL_1", "LABEL_0"),
        ] {
            let reply = json!([[{"label": yes, "score": 0.9}, {"label": no, "score": 0.1}]]);
            let (answer, _) = predict_answer(&reply, &Question::noul("q")).expect("answered");
            assert!(
                close(answer.probability().expect("a noul"), 0.9),
                "{yes}/{no}"
            );
        }
    }

    #[test]
    fn an_unrecognized_label_set_answers_nothing_rather_than_guessing() {
        let reply =
            json!([[{"label": "sports", "score": 0.9}, {"label": "politics", "score": 0.1}]]);
        assert!(predict_answer(&reply, &Question::noul("q")).is_none());
    }

    #[test]
    fn a_choice_predict_reply_picks_the_top_option_and_normalizes_across_them() {
        let row = |s: f64| json!([{"label": "entailment", "score": s}, {"label": "contradiction", "score": 1.0 - s}]);
        let reply = json!([row(0.2), row(0.8), row(0.2)]);
        let (answer, calibrated) =
            predict_answer(&reply, &Question::choice("which team", opts())).expect("answered");
        assert!(calibrated);
        assert_eq!(answer.chosen(), Some("technical"));
    }

    #[test]
    fn a_choice_predict_reply_of_the_wrong_length_is_refused_not_aligned_by_guesswork() {
        let reply = json!([[{"label": "entailment", "score": 0.9}]]);
        assert!(predict_answer(&reply, &Question::choice("which team", opts())).is_none());
    }

    // ── chat ─────────────────────────────────────────────────────────────────

    #[test]
    fn the_chat_request_pins_a_one_token_answer_and_asks_for_logprobs() {
        let req = chat_request(
            Some("gpt-x"),
            &json!("the deploy is failing"),
            &Question::noul("is this urgent"),
        );
        assert_eq!(req["model"], json!("gpt-x"));
        assert_eq!(req["temperature"], json!(0));
        assert_eq!(req["logprobs"], json!(true));
        assert!(req["top_logprobs"].as_u64().expect("a number") >= 2);
        let system = req["messages"][0]["content"].as_str().expect("a string");
        assert!(system.contains("EXACTLY ONE OF: YES NO"), "{system}");
        assert!(system.contains("is this urgent"), "{system}");
        // The state is the USER turn, kept apart from the rubric.
        assert_eq!(
            req["messages"][1]["content"],
            json!("the deploy is failing")
        );
    }

    #[test]
    fn a_choice_chat_request_offers_letters_and_the_reader_maps_them_back_to_ids() {
        let q = Question::choice("which team", opts());
        let req = chat_request(None, &json!("help"), &q);
        let system = req["messages"][0]["content"].as_str().expect("a string");
        assert!(system.contains("EXACTLY ONE OF: A B C"), "{system}");
        assert!(
            system.contains("B = bugs or integration problems"),
            "{system}"
        );

        let reply = json!({"choices": [{
            "message": {"content": "B"},
            "logprobs": {"content": [{"top_logprobs": [
                {"token": "B", "logprob": -0.1},
                {"token": "A", "logprob": -2.5},
                {"token": "C", "logprob": -3.0},
            ]}]},
        }]});
        let (answer, calibrated) = chat_answer(&reply, &q).expect("answered");
        assert!(calibrated);
        assert_eq!(answer.chosen(), Some("technical"));
        assert!(answer.certainty() > 0.8);
    }

    #[test]
    fn a_noul_chat_answer_reads_its_probability_out_of_the_first_tokens_alternatives() {
        let q = Question::noul("is this urgent");
        let reply = json!({"choices": [{
            "message": {"content": "YES"},
            "logprobs": {"content": [{"top_logprobs": [
                // exp(0) = 1 vs exp(ln 1/3) — a 75/25 split.
                {"token": " YES", "logprob": 0.0},
                {"token": "NO", "logprob": -1.0986122886681098},
            ]}]},
        }]});
        let (answer, calibrated) = chat_answer(&reply, &q).expect("answered");
        assert!(calibrated);
        assert!(
            close(answer.probability().expect("a noul"), 0.75),
            "{answer:?}"
        );
    }

    #[test]
    fn a_chat_reply_with_no_logprobs_still_answers_but_is_never_calibrated() {
        // THE WHOLE REASON `calibrated` IS A FIELD. The answer is usable; the
        // confidence does not exist, and inventing one would make a guess look
        // like evidence.
        let q = Question::noul("is this urgent");
        let reply = json!({"choices": [{"message": {"content": "NO"}}]});
        let (answer, calibrated) = chat_answer(&reply, &q).expect("answered");
        assert!(!calibrated);
        assert_eq!(answer.probability(), Some(0.0));
        // And the gate refuses it, however extreme the number looks.
        assert!(
            crate::gated(
                Some(Judgment {
                    answer,
                    calibrated,
                    provider: "gateway".into(),
                    model: None,
                    latency_ms: 1,
                    tokens_in: None,
                    tokens_out: None,
                    fanned: 1,
                }),
                0.1,
            )
            .is_none()
        );
    }

    #[test]
    fn a_token_matches_only_as_a_whole_word_so_a_prose_reply_does_not_read_as_an_answer() {
        assert!(token_is(" YES", "YES"));
        assert!(token_is("\"B\"", "B"));
        assert!(token_is("yes", "YES"));
        assert!(!token_is("YESTERDAY", "YES"));
        // A model that ignored the instruction and wrote a sentence: the first
        // word is not one of the tokens, and with no logprobs there is nothing
        // to fall back to, so the judgment is dropped.
        let reply = json!({"choices": [{"message": {"content": "Answering your question: it is urgent."}}]});
        assert!(chat_answer(&reply, &Question::noul("is this urgent")).is_none());
    }

    #[test]
    fn an_empty_reply_with_a_distribution_falls_back_to_the_argmax_rather_than_wasting_the_call() {
        let q = Question::noul("is this urgent");
        let reply = json!({"choices": [{
            "message": {"content": ""},
            "logprobs": {"content": [{"top_logprobs": [
                {"token": "NO", "logprob": -0.05},
                {"token": "YES", "logprob": -3.0},
            ]}]},
        }]});
        let (answer, calibrated) = chat_answer(&reply, &q).expect("answered");
        assert!(calibrated);
        assert!(answer.probability().expect("a noul") < 0.2);
    }

    #[test]
    fn a_score_chat_request_offers_digits_from_one_and_reads_a_zero_indexed_position() {
        let q = Question::score(
            "how angry",
            vec!["calm".into(), "cross".into(), "furious".into()],
        );
        let req = chat_request(None, &json!("x"), &q);
        let system = req["messages"][0]["content"].as_str().expect("a string");
        assert!(system.contains("EXACTLY ONE OF: 1 2 3"), "{system}");
        assert!(system.contains("1 = calm"), "{system}");

        let reply = json!({"choices": [{
            "message": {"content": "2"},
            "logprobs": {"content": [{"top_logprobs": [
                {"token": "2", "logprob": 0.0},
                {"token": "1", "logprob": -50.0},
                {"token": "3", "logprob": -50.0},
            ]}]},
        }]});
        let (answer, calibrated) = chat_answer(&reply, &q).expect("answered");
        assert!(calibrated);
        // Offered as "2", returned as position 1.0 — 0-indexed, as the port's
        // own contract promises.
        assert!(
            close(answer.position().expect("a score"), 1.0),
            "{answer:?}"
        );
    }

    // ── the numeric helpers ──────────────────────────────────────────────────

    #[test]
    fn normalize_refuses_an_all_zero_reply_because_that_is_no_answer_not_a_uniform_one() {
        assert!(normalize(&[0.0, 0.0]).is_none());
        assert!(normalize(&[]).is_none());
        assert!(normalize(&[-1.0, -2.0]).is_none());
        assert!(normalize(&[f64::NAN]).is_none());
        let ps = normalize(&[1.0, 3.0]).expect("normalized");
        assert!(close(ps[0], 0.25) && close(ps[1], 0.75));
    }

    #[test]
    fn a_weighted_position_is_zero_indexed_and_may_land_between_levels() {
        assert!(close(weighted_position(&[1.0, 0.0, 0.0]), 0.0));
        assert!(close(weighted_position(&[0.0, 0.0, 1.0]), 2.0));
        assert!(close(weighted_position(&[0.0, 0.5, 0.5]), 1.5));
    }

    #[tokio::test]
    async fn a_host_past_the_time_budget_says_so_in_the_budgets_terms() {
        // A server that takes the connection and never answers — the live
        // case read "The endpoint could not be reached: error sending request
        // for url (…)", as if the address were wrong. Through the real edge,
        // so reqwest's own `is_timeout` is what is read. The listener is
        // never accepted from: the kernel completes the handshake, and the
        // request waits on a reply that does not come.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let url = format!("http://{}/v1/models", silent.local_addr().unwrap());
        let http = talaria_retrieval_http::real_http();
        let err = get_json(&http, &url, None, 150)
            .await
            .expect_err("nothing answers");
        assert_eq!(err.kind(), "unreachable");
        assert_eq!(err.sentence(), "No answer within 150 ms (the timeout).");
        // Any other transport failure keeps the sentence it had.
        assert_eq!(
            NoAnswer::Unreachable("error trying to connect: dns error".into()).sentence(),
            "The endpoint could not be reached: error trying to connect: dns error"
        );
        drop(silent);
    }

    #[tokio::test]
    async fn a_refusal_that_echoes_the_bearer_never_carries_the_key() {
        // An endpoint that echoes the bearer it was sent, as a hand-rolled
        // proxy can. The refusal is logged and carried to the admin panel, so
        // it quotes the endpoint's words with the key struck from them.
        let http: HttpFetch = std::sync::Arc::new(
            |_m: &str, _u: &str, _b: Option<&Value>, h: &[(&str, &str)], _t: u64| {
                let auth = h
                    .iter()
                    .find(|(k, _)| *k == "authorization")
                    .map(|(_, v)| v.to_string())
                    .unwrap_or_default();
                Box::pin(async move {
                    Ok::<(u16, String), String>((
                        401,
                        format!(r#"{{"error":{{"message":"rejected {auth}"}}}}"#),
                    ))
                })
                    as std::pin::Pin<
                        Box<dyn std::future::Future<Output = Result<(u16, String), String>> + Send>,
                    >
            },
        );
        let key = "sk-decide-not-a-real-key-0123456789";
        let Err(NoAnswer::Refused { status, message }) = send(
            &http,
            "POST",
            "http://127.0.0.1:9/v1/systemone",
            Some(&json!({})),
            Some(key),
            1_000,
        )
        .await
        else {
            panic!("a 401 is a refusal");
        };
        assert_eq!(status, 401);
        assert_eq!(message, "rejected Bearer [redacted key]");
    }

    #[tokio::test]
    async fn typesafes_own_refusal_is_quoted_word_for_word() {
        // The body TypeSafe answers a request with no key, captured: its
        // `detail.message` is the whole refusal, and nothing of ours replaces
        // it.
        let body = fixture("tests/fixtures/answers/typesafe-models-403.json").to_string();
        let http: HttpFetch = std::sync::Arc::new(
            move |_m: &str, _u: &str, _b: Option<&Value>, _h: &[(&str, &str)], _t: u64| {
                let body = body.clone();
                Box::pin(async move { Ok::<(u16, String), String>((403, body)) })
                    as std::pin::Pin<
                        Box<dyn std::future::Future<Output = Result<(u16, String), String>> + Send>,
                    >
            },
        );
        let got = get_json(&http, "https://api.typesafe.ai/v1/models", None, 1_000).await;
        assert_eq!(
            got,
            Err(NoAnswer::Refused {
                status: 403,
                message: "Must supply an API key! Check your request and try again.".into(),
            })
        );
    }

    #[test]
    fn the_state_flattens_to_text_for_the_wires_that_take_one_string() {
        assert_eq!(state_text(&json!("plain")), "plain");
        assert_eq!(state_text(&json!(["a", "b"])), "a\nb");
        assert!(state_text(&json!({"k": "v"})).contains("\"k\""));
    }

    // ── What hosts actually send ─────────────────────────────────────────────

    fn score(levels: &[&str]) -> Question {
        Question::score("how urgent", levels.iter().map(|l| l.to_string()).collect())
    }

    fn score_read(reply: &Value, id: &str, q: Question) -> (Answer, bool) {
        let ask = Ask::new(json!("x")).q(id, q);
        systemone_answers(reply, &ask)
            .remove(id)
            .expect("the score was answered")
    }

    fn probabilities(a: &Answer) -> Vec<f64> {
        match a {
            Answer::Score { probabilities, .. } => probabilities.clone(),
            other => panic!("not a score: {other:?}"),
        }
    }

    #[test]
    fn score_reads_the_index_keyed_object_typesafe_documents() {
        // TypeSafe's `ScoreAnswer`, assembled from its own property examples:
        // score 1.7, confidence 0.9, probabilities keyed "0".."2". The
        // position we derive is the score they state — 0·0.1 + 1·0.1 + 2·0.8.
        let doc = fixture("tests/fixtures/typesafe-openapi.json");
        let props = &doc["components"]["schemas"]["ScoreAnswer"]["properties"];
        let example = |k: &str| props[k]["examples"][0].clone();
        let answer = json!({
            "type": example("type"),
            "score": example("score"),
            "confidence": example("confidence"),
            "legend": example("legend"),
            "probabilities": example("probabilities"),
        });
        assert_eq!(
            answer["probabilities"],
            json!({"0": 0.1, "1": 0.1, "2": 0.8})
        );
        let reply = json!({"answers": {"urgency": answer}});
        let (a, calibrated) = score_read(&reply, "urgency", score(&["wait", "week", "today"]));
        assert!(
            calibrated,
            "a real distribution, so the answer is calibrated"
        );
        assert!(close(a.position().expect("a score"), 1.7), "{a:?}");
        let ps = probabilities(&a);
        assert!(
            close(ps[0], 0.1) && close(ps[1], 0.1) && close(ps[2], 0.8),
            "{ps:?}"
        );
        assert!(close(a.certainty(), 0.9), "the provider's own confidence");
    }

    #[test]
    fn an_openrouter_decision_reads_every_answer_and_names_the_model_that_gave_it() {
        // OpenRouter's documented 200 for POST /api/alpha/decisions: a Noul,
        // a Choice, and a Score keyed "0".."2" — all three primitives, from
        // one fixture.
        let reply = fixture("tests/fixtures/answers/openrouter-decisions-200.json");
        let ask = Ask::new(json!("x"))
            .q("is_bug", Question::noul("is it a bug"))
            .q(
                "team",
                Question::choice(
                    "which team",
                    vec![
                        Opt::new("account", "a"),
                        Opt::new("frontend", "f"),
                        Opt::new("payments", "p"),
                    ],
                ),
            )
            .q("urgency", score(&["wait", "week", "now"]));
        let got = systemone_answers(&reply, &ask);
        assert_eq!(got.len(), 3);
        assert_eq!(got["is_bug"], (Answer::Noul(0.96), true));
        assert_eq!(got["team"].0.chosen(), Some("payments"));
        assert!(got["team"].1);
        let (urgency, calibrated) = &got["urgency"];
        assert!(*calibrated);
        assert!(
            close(urgency.position().expect("a score"), 1.99),
            "{urgency:?}"
        );
        // The reply's own account: the dated model behind the alias, and the
        // usage it billed.
        let r = reported(&reply);
        assert_eq!(r.model.as_deref(), Some("typesafe/jev-1.13-20260917"));
        assert_eq!((r.tokens_in, r.tokens_out), (Some(476), Some(70)));
    }

    #[test]
    fn score_reads_the_value_probability_pairs_requesty_documents() {
        // Requesty's documented answer from openai/gpt-6-luna:
        // [{value, probability}] over five levels, score 3.1 —
        // 0·0.01 + 3·0.86 + 4·0.13.
        let reply = fixture("tests/fixtures/answers/requesty-luna-200.json");
        let (a, calibrated) = score_read(&reply, "rating", score(&["0", "1", "2", "3", "4"]));
        assert!(calibrated);
        assert!(close(a.position().expect("a score"), 3.1), "{a:?}");
        assert!(close(a.certainty(), 0.87));
        // The same reply's Noul and Choice read as they always did.
        let ask = Ask::new(json!("x"))
            .q("positive", Question::noul("positive"))
            .q(
                "genre",
                Question::choice(
                    "genre",
                    vec![
                        Opt::new("fantasy", "f"),
                        Opt::new("mystery", "m"),
                        Opt::new("romance", "r"),
                    ],
                ),
            );
        let got = systemone_answers(&reply, &ask);
        assert_eq!(got["positive"], (Answer::Noul(0.73), true));
        assert_eq!(got["genre"].0.chosen(), Some("fantasy"));
        assert_eq!(reported(&reply).model.as_deref(), Some("gpt-6-luna"));
    }

    #[test]
    fn a_bare_array_of_numbers_is_not_a_distribution_because_no_host_sends_one() {
        // The shape this reader used to expect. Nobody was seen sending it,
        // and reading it would mean guessing which index is which level — so
        // it is read as no distribution, and the stated `score` stands in,
        // uncalibrated.
        let reply = json!({"answers": {"q": {
            "type": "score", "score": 1.0,
            "probabilities": [0.0, 1.0, 0.0], "confidence": 0.9,
        }}});
        let (a, calibrated) = score_read(&reply, "q", score(&["a", "b", "c"]));
        assert!(!calibrated);
        assert_eq!(a.position(), Some(1.0));
        assert!(probabilities(&a).is_empty());
    }

    #[test]
    fn a_distribution_over_levels_we_did_not_ask_for_is_not_read() {
        // A level past the end, or a key that is not a level, means the reply
        // and the question disagree about the scale. Reading it would hand a
        // call site a distribution over the wrong levels.
        for probabilities in [
            json!({"0": 0.2, "1": 0.3, "3": 0.5}),
            json!({"0": 0.5, "low": 0.5}),
            json!([{"value": 0, "probability": 0.5}, {"value": 7, "probability": 0.5}]),
            json!([{"value": 0.5, "probability": 1.0}]),
            json!({}),
            json!({"0": 0.0, "1": 0.0, "2": 0.0}),
        ] {
            let reply = json!({"answers": {"q": {
                "type": "score", "score": 1.0, "probabilities": probabilities,
            }}});
            let (_, calibrated) = score_read(&reply, "q", score(&["a", "b", "c"]));
            assert!(!calibrated, "{probabilities}");
        }
        // A level the reply leaves out weighs zero — the rest is still a
        // distribution over the levels we asked.
        let reply = json!({"answers": {"q": {
            "type": "score", "score": 2.0, "probabilities": {"0": 0.25, "2": 0.75},
        }}});
        let (a, calibrated) = score_read(&reply, "q", score(&["a", "b", "c"]));
        assert!(calibrated);
        assert_eq!(probabilities(&a).len(), 3);
        assert!(close(a.position().expect("a score"), 1.5));
    }

    #[test]
    fn a_refusal_answer_is_declined_not_misread_and_its_neighbours_still_answer() {
        // Requesty's documented refusal: the one question answered
        // `{"type": "refusal"}`.
        let reply = fixture("tests/fixtures/answers/requesty-refusal-200.json");
        let ask = Ask::new(json!("x")).q("positive", Question::noul("positive"));
        assert!(systemone_answers(&reply, &ask).is_empty());
        assert_eq!(
            systemone_declined(&reply, &ask),
            vec!["positive".to_string()]
        );
        // "Other questions in the same request can still have answers"
        // (OpenRouter's DecisionsRefusalAnswer): a partial answer is an
        // answer, and only the refused id is missing from it.
        let mixed = json!({"answers": {
            "a": {"type": "noul", "noul": 0.9},
            "b": {"type": "refusal"},
        }});
        let ask = Ask::new(json!("x"))
            .q("a", Question::noul("one"))
            .q("b", Question::noul("two"));
        let got = systemone_answers(&mixed, &ask);
        assert_eq!(got.len(), 1);
        assert!(got.contains_key("a"));
        assert_eq!(systemone_declined(&mixed, &ask), vec!["b".to_string()]);
        // An id we never asked is not reported as declined.
        let stray = json!({"answers": {"zzz": {"type": "refusal"}}});
        assert!(systemone_declined(&stray, &ask).is_empty());
    }

    #[test]
    fn an_openrouter_200_carrying_only_an_error_is_refused_in_its_own_words() {
        // The decision route's documented 502 body, which OpenRouter's errors
        // page says arrives as a 200 once a provider has sent headers.
        let body = fixture("tests/fixtures/answers/openrouter-200-error.json");
        assert_eq!(
            refusal_in_body(&body, None),
            Some(NoAnswer::Refused {
                status: 502,
                message: "Provider returned error".into(),
            })
        );
        // And the reader finds no answers in it, which is what used to make
        // this read as "a shape we do not recognize".
        let ask = Ask::new(json!("x")).q("q", Question::noul("one"));
        assert!(systemone_answers(&body, &ask).is_empty());
    }

    #[test]
    fn a_chat_200_whose_choice_carries_the_error_is_refused_too() {
        // The chat wire's half of the same rule — OpenRouter's documented
        // non-streaming body, the error on the first choice beside partial
        // content. The content is not read as an answer.
        let body = fixture("tests/fixtures/answers/openrouter-chat-choice-error-200.json");
        assert_eq!(
            refusal_in_body(&body, None),
            Some(NoAnswer::Refused {
                status: 502,
                message: "Provider disconnected mid-stream".into(),
            })
        );
        // Top-level, with no choices, on the chat wire as on System One.
        assert_eq!(
            refusal_in_body(
                &json!({"id": "gen-1", "error": {"code": 429, "message": "Rate limit exceeded"}}),
                None
            ),
            Some(NoAnswer::Refused {
                status: 429,
                message: "Rate limit exceeded".into(),
            })
        );
    }

    #[test]
    fn a_200_error_whose_code_is_not_a_status_keeps_the_status_that_arrived() {
        let got = refusal_in_body(
            &json!({"error": {"code": "invalid_api_key", "message": "missing API key"}}),
            None,
        );
        assert_eq!(
            got,
            Some(NoAnswer::Refused {
                status: 200,
                message: "missing API key".into(),
            })
        );
        // A bare string error is still the endpoint's sentence.
        assert_eq!(
            refusal_in_body(&json!({"error": "Unauthorized"}), None),
            Some(NoAnswer::Refused {
                status: 200,
                message: "Unauthorized".into(),
            })
        );
    }

    #[test]
    fn a_working_reply_is_never_mistaken_for_a_refusal() {
        // Answers beside an error: the answers win, because a partial answer
        // is an answer.
        assert_eq!(
            refusal_in_body(
                &json!({"answers": {"q": {"type": "noul", "noul": 0.5}}, "error": {"message": "x"}}),
                None
            ),
            None
        );
        assert_eq!(
            refusal_in_body(
                &fixture("tests/fixtures/answers/openrouter-decisions-200.json"),
                None
            ),
            None
        );
        assert_eq!(
            refusal_in_body(
                &json!({"choices": [{"message": {"content": "YES"}}], "error": null}),
                None
            ),
            None
        );
        assert_eq!(refusal_in_body(&json!({"error": {}}), None), None);
        // A classifier's reply is an array; it has no error member at all.
        assert_eq!(
            refusal_in_body(&json!([[{"label": "yes", "score": 0.9}]]), None),
            None
        );
    }

    #[test]
    fn a_chat_models_own_refusal_is_quoted_as_a_decline() {
        // OpenRouter's errors page: a refusal the model produces as its own
        // output "returns `message.refusal` with `finish_reason:
        // "content_filter"`". It is the model's sentence, and it is not an
        // answer.
        let reply = json!({"choices": [{
            "message": {"role": "assistant", "content": null, "refusal": "I can't help with that."},
            "finish_reason": "content_filter",
        }]});
        assert_eq!(
            chat_refusal(&reply).as_deref(),
            Some("I can't help with that.")
        );
        assert!(chat_answer(&reply, &Question::noul("q")).is_none());
        // Null or empty is no refusal.
        assert_eq!(
            chat_refusal(&json!({"choices": [{"message": {"content": "YES", "refusal": null}}]})),
            None
        );
        assert_eq!(
            chat_refusal(&json!({"choices": [{"message": {"content": "YES", "refusal": "  "}}]})),
            None
        );
    }

    #[test]
    fn quoted_text_keeps_the_endpoints_words_and_drops_a_key_it_echoed() {
        // Built at run time so no key-shaped literal sits in the source.
        let key = format!("sk-proj-{}", "Q".repeat(32));
        let body = json!({"error": {"message": format!("Incorrect API key provided: {key}.")}})
            .to_string();
        let said = talaria_gateway::provider::quote_refusal(&body, None);
        assert!(!said.contains(&key), "{said}");
        assert!(
            said.starts_with("Incorrect API key provided: [redacted"),
            "{said}"
        );
        // A sentence with nothing secret in it is untouched, word for word.
        assert_eq!(
            talaria_gateway::provider::quote_refusal(
                r#"{"detail":{"error_type":"authentication_error","message":"Must supply an API key! Check your request and try again."}}"#,
                None
            ),
            "Must supply an API key! Check your request and try again."
        );
        // The 200-with-error path quotes through the same door.
        let echoed = json!({"error": {"code": 401, "message": format!("bad key {key}")}});
        match refusal_in_body(&echoed, None) {
            Some(NoAnswer::Refused { message, .. }) => {
                assert!(!message.contains(&key), "{message}")
            }
            other => panic!("{other:?}"),
        }
        // A host's own key matches no vault pattern; the key the call sent is
        // struck by value, on the 2xx path as on a non-2xx one.
        let host_key = format!("hostkey{}", "7".repeat(24));
        let echoed = json!({"error": {"code": 401, "message": format!("unknown key {host_key}")}});
        match refusal_in_body(&echoed, Some(&host_key)) {
            Some(NoAnswer::Refused { message, .. }) => {
                assert_eq!(message, "unknown key [redacted key]")
            }
            other => panic!("{other:?}"),
        }
        // And a chat refusal that quotes one.
        let refusal = json!({"choices": [{"message": {"refusal": format!("I won't use {key}")}}]});
        assert!(!chat_refusal(&refusal).expect("a refusal").contains(&key));
    }

    #[test]
    fn a_key_straddling_the_clip_is_redacted_before_it_is_cut() {
        // A body nobody's envelope matches is quoted clipped at 300 UTF-16
        // units. Clipped first, a key across the cut would be too short for
        // its pattern and leave nearly whole; redacted first, none of it does.
        let token = format!("ghp_{}", "A1".repeat(18));
        let tail = "A1A1A1";
        // Plain text: the token starts at 281 and the cut falls inside it.
        let plain = format!("{} {token} and more after it", "e".repeat(280));
        // JSON in an envelope the reader does not know: the same cut, the
        // same fallback.
        let unknown = json!({"trace": format!("{}{token}", "e ".repeat(140))}).to_string();
        for body in [plain, unknown] {
            assert!(
                body.find(&token)
                    .is_some_and(|at| at < 300 && at + token.len() > 300)
            );
            let said = talaria_gateway::provider::quote_refusal(&body, None);
            assert!(!said.contains("ghp_") && !said.contains(tail), "{said}");
            assert!(said.contains("[redacted"), "{said}");
            assert!(said.encode_utf16().count() <= 300, "still clipped");
        }
    }

    // ── What leaves this process ─────────────────────────────────────────────

    #[test]
    fn the_systemone_request_is_the_body_openrouter_documents() {
        // OpenRouter's own request example for POST /api/alpha/decisions,
        // built here from the same Ask a call site would write. Same body,
        // key for key — so the request side is pinned to a documented shape
        // as the readers are.
        let documented = fixture("tests/fixtures/requests/openrouter-decisions.json");
        let ask = Ask::new(documented["state"].clone())
            .q(
                "is_bug",
                Question::noul_meaning(
                    "Is the customer reporting a software defect?",
                    "The customer describes broken or unexpected product behavior.",
                    "The customer is asking a question or requesting a feature.",
                ),
            )
            .q(
                "team",
                Question::choice(
                    "Which team should own this ticket?",
                    vec![
                        Opt::new("account", "Login, permissions, or profile issues."),
                        Opt::new(
                            "frontend",
                            "Rendering, layout, or browser compatibility issues.",
                        ),
                        Opt::new(
                            "payments",
                            "Checkout, billing, or payment processing issues.",
                        ),
                    ],
                ),
            )
            .q(
                "urgency",
                Question::score(
                    "How urgent is this ticket?",
                    vec![
                        "Can wait for the next release".into(),
                        "Should be fixed this week".into(),
                        "Blocking revenue right now".into(),
                    ],
                ),
            );
        let sent = outbound(WIRE_SYSTEMONE, Some("typesafe/jev-1.13"), &ask).expect("one body");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].question, None, "every question in one round trip");
        assert_eq!(sent[0].body, documented);
    }

    fn secret() -> String {
        // A GitHub-token shape, built at run time so no key-shaped literal
        // sits in the source.
        format!("ghp_{}", "A1b2C3d4E5".repeat(4))
    }

    /// An ask with the secret in every place a state can hide a string —
    /// top level, nested object, array of strings, array of objects — and in
    /// a question's own text.
    fn ask_holding(secret: &str, q: Question) -> Ask {
        Ask::new(json!({
            "ticket": format!("deploy fails; token is {secret}"),
            "thread": {"latest": {"body": format!("try {secret} again")}},
            "findings": [format!("note: {secret}"), "clean"],
            "recent": [{"text": secret, "n": 3, "ok": true}],
        }))
        .q("q", q)
    }

    #[test]
    fn a_secret_in_the_state_never_reaches_a_request_body_on_any_wire() {
        // EVERY WIRE, not a sample — the seal sits in `outbound`, the one
        // place a body is built, so this is the whole of what is sent.
        let secret = secret();
        let cases: [(&str, Question); 3] = [
            (
                WIRE_SYSTEMONE,
                Question::choice(
                    format!("which team handles {secret}"),
                    vec![
                        Opt::new("billing", format!("anything with {secret}")),
                        Opt::new("other", "the rest"),
                    ],
                ),
            ),
            (
                WIRE_PREDICT,
                Question::noul_meaning(format!("is {secret} leaked"), "yes", "no"),
            ),
            (
                WIRE_CHAT,
                Question::score(
                    format!("how bad is {secret}"),
                    vec!["fine".into(), format!("{secret} is out")],
                ),
            ),
        ];
        for (wire, question) in cases.into_iter().chain([(
            WIRE_DECISIONS,
            // A predicate's meanings ride inside its instructions on this
            // wire, so they are text that leaves too.
            Question::noul_meaning(
                format!("is {secret} leaked"),
                format!("{secret} appears in the ticket"),
                "it does not",
            ),
        )]) {
            let ask = ask_holding(&secret, question);
            let sent = outbound(wire, Some("m"), &ask).expect("a body");
            assert!(!sent.is_empty(), "{wire}");
            for req in &sent {
                let bytes = req.body.to_string();
                assert!(!bytes.contains(&secret), "{wire} sent the secret: {bytes}");
                assert!(
                    !bytes.contains("A1b2C3d4E5"),
                    "{wire} sent part of it: {bytes}"
                );
                // The judgment still has something to read: the handle.
                assert!(bytes.contains("«secret:1»"), "{wire}: {bytes}");
            }
        }
    }

    #[test]
    fn the_seal_keeps_every_id_and_every_non_secret_value_as_it_was() {
        let secret = secret();
        let ask = ask_holding(
            &secret,
            Question::choice(
                "which",
                vec![
                    Opt::new("billing", format!("has {secret}")),
                    Opt::new("other", "rest"),
                ],
            ),
        );
        let s = sealed(&ask);
        // ONE handle for one value, wherever it appears — state and question.
        assert_eq!(
            s.state["ticket"],
            json!("deploy fails; token is «secret:1»")
        );
        assert_eq!(
            s.state["thread"]["latest"]["body"],
            json!("try «secret:1» again")
        );
        assert_eq!(s.state["findings"], json!(["note: «secret:1»", "clean"]));
        // Numbers and booleans are not text and pass as they were; keys are
        // the call site's names and are never touched.
        assert_eq!(
            s.state["recent"],
            json!([{"text": "«secret:1»", "n": 3, "ok": true}])
        );
        let Question::Choice { options, .. } = &s.questions["q"] else {
            panic!("a choice");
        };
        // Option ids are what code switches on and what the reply is matched
        // against; only the description is text a person wrote.
        assert_eq!(options[0].id, "billing");
        assert_eq!(options[0].description, "has «secret:1»");
        assert_eq!(s.questions.keys().collect::<Vec<_>>(), vec!["q"]);
        // A state with nothing secret in it is byte-identical after the seal.
        let plain = Ask::new(json!({"ask": "is pg17 faster", "depth": "brief"}))
            .q("crisp", Question::noul("crisp"));
        assert_eq!(sealed(&plain).state, plain.state);
        assert_eq!(sealed(&plain).questions, plain.questions);
    }

    fn target(wire: &'static str, url: &str) -> Target {
        Target {
            host: "h".into(),
            preset: "custom".into(),
            label: "H".into(),
            wire,
            url: url.into(),
            key: None,
            model: Some("m".into()),
            timeout_ms: 4_000,
            ceiling: crate::hosts::logprob_ceiling(url),
            endpoint: None,
            provider_prefs: None,
            books_as: "decide:h".into(),
            class: crate::hosts::infer_class(url),
        }
    }

    fn spent(tokens_in: u32, model: Option<&str>, took: u64) -> (Reported, u64) {
        (
            Reported {
                tokens_in: Some(tokens_in),
                tokens_out: Some(1),
                model: model.map(String::from),
            },
            took,
        )
    }

    fn read_from(at: usize) -> (Read, usize) {
        ((Answer::Noul(0.9), true), at)
    }

    #[test]
    fn each_answer_carries_its_own_requests_time_and_usage() {
        // THE BUG THIS PINS, found by hand: the chat wire asks one question
        // per request, and every answer carried the WHOLE ask's time — a
        // 3-question Test of a 20 s model read "60009 ms" on each answer —
        // and the three requests' usage summed onto each.
        let t = target(WIRE_CHAT, "http://127.0.0.1:9/v1/chat/completions");
        let reads = BTreeMap::from([
            ("choice".to_string(), read_from(0)),
            ("noul".to_string(), read_from(1)),
            ("score".to_string(), read_from(2)),
        ]);
        let per = [
            spent(60, Some("m-2026"), 20_003),
            spent(61, None, 20_001),
            spent(62, None, 20_005),
        ];
        let j = judgments(&t, Some("m"), reads, &per);
        assert_eq!(j["choice"].latency_ms, 20_003);
        assert_eq!(j["noul"].latency_ms, 20_001);
        assert_eq!(j["score"].latency_ms, 20_005);
        assert_eq!(
            (j["noul"].tokens_in, j["noul"].tokens_out),
            (Some(61), Some(1)),
            "its own request's usage, not the three summed"
        );
        for id in ["choice", "noul", "score"] {
            assert_eq!(j[id].fanned, 1, "{id}: one request, one answer");
            // A reply that named no model takes the one another reply named,
            // then the one asked for.
            assert_eq!(j[id].model.as_deref(), Some("m-2026"), "{id}");
        }
    }

    #[test]
    fn answers_one_request_gave_share_its_time_and_say_how_many_shared_it() {
        // System One: three answers in ONE request. Each keeps that request's
        // time and usage — splitting either would invent a number — and
        // `fanned` says three shared them.
        let t = target(WIRE_SYSTEMONE, "http://127.0.0.1:9/v1/systemone");
        let reads = BTreeMap::from([
            ("choice".to_string(), read_from(0)),
            ("noul".to_string(), read_from(0)),
            ("score".to_string(), read_from(0)),
        ]);
        let j = judgments(
            &t,
            Some("jev-latest"),
            reads,
            &[spent(476, Some("jev-1.13"), 812)],
        );
        for id in ["choice", "noul", "score"] {
            assert_eq!(j[id].latency_ms, 812, "{id}");
            assert_eq!(j[id].fanned, 3, "{id}");
            assert_eq!(j[id].tokens_in, Some(476), "{id}");
            assert_eq!(j[id].model.as_deref(), Some("jev-1.13"), "{id}");
        }
        // A request that gave no readable answer still counted for nothing:
        // the answers that did come back are their own requests' alone.
        let reads = BTreeMap::from([("noul".to_string(), read_from(1))]);
        let j = judgments(
            &t,
            None,
            reads,
            &[spent(9, None, 4_000), spent(40, None, 300)],
        );
        assert_eq!((j["noul"].latency_ms, j["noul"].fanned), (300, 1));
        assert_eq!(j["noul"].tokens_in, Some(40));
    }

    #[test]
    fn a_legacy_built_in_pick_sends_todays_exact_body() {
        // PINNED BYTE FOR BYTE. A v1 `gateway` row (`endpoint:model`, no
        // endpoint id) gets none of the endpoint form's extras: the body is the
        // one this wire has always sent, key order included.
        let t = target(WIRE_CHAT, "https://api.openai.com/v1/chat/completions");
        let ask = Ask::new(json!("the deploy is failing")).q("q", Question::noul("is this urgent"));
        let sent = outbound_for(&t, &ask).expect("a body");
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].body.to_string(),
            r#"{"messages":[{"role":"system","content":"You answer a single question about the material below with exactly one token and nothing else.\nTHE QUESTION: is this urgent\nANSWER WITH EXACTLY ONE OF: YES NO\nYES = the condition holds\nNO = it does not\nReply with that one token only. No punctuation, no explanation, no quotes."},{"role":"user","content":"the deploy is failing"}],"temperature":0,"max_tokens":4,"logprobs":true,"top_logprobs":4,"stream":false,"model":"m"}"#
        );
        // The same ask through `outbound` — the bytes `decide` built before
        // hosts existed.
        assert_eq!(
            sent[0].body,
            outbound(WIRE_CHAT, Some("m"), &ask).expect("a body")[0].body
        );
    }

    #[test]
    fn top_logprobs_never_exceeds_the_hosts_documented_ceiling() {
        let ten: Vec<String> = (0..10).map(|i| format!("level {i}")).collect();
        let ask = Ask::new(json!("x"))
            .q("c", Question::choice("which team", opts()))
            .q("s", Question::score("how much", ten));
        let asked = |url: &str| -> Vec<u64> {
            outbound_for(&target(WIRE_CHAT, url), &ask)
                .expect("bodies")
                .iter()
                .map(|r| r.body["top_logprobs"].as_u64().expect("a number"))
                .collect()
        };
        // Three options ask 6 and ten levels 20; Hugging Face's router and
        // Fireworks document 5.
        assert_eq!(
            asked("https://openrouter.ai/api/v1/chat/completions"),
            vec![6, 20]
        );
        assert_eq!(
            asked("https://router.huggingface.co/v1/chat/completions"),
            vec![5, 5]
        );
        assert_eq!(
            asked("https://api.fireworks.ai/inference/v1/chat/completions"),
            vec![5, 5]
        );
    }

    #[test]
    fn require_parameters_and_request_defaults_ride_only_the_endpoint_form() {
        let ask = Ask::new(json!("x")).q("q", Question::noul("is this urgent"));
        // The endpoint's defaults as the no-train toggle writes them, the live
        // US pool injected, and a default decide overrides.
        let defaults = json!({
            "provider": {"data_collection": "deny", "allow_fallbacks": true, "only": ["us-a", "us-b"]},
            "temperature": 0.7,
            "transforms": ["middle-out"],
        });
        let mut t = target(WIRE_CHAT, "https://openrouter.ai/api/v1/chat/completions");
        t.endpoint = Some(crate::hosts::EndpointCall {
            name: "openrouter".into(),
            defaults: defaults.clone(),
            openrouter: true,
            at_base: true,
        });
        let body = &outbound_for(&t, &ask).expect("a body")[0].body;
        // THE NO-TRAIN RULE SURVIVES the require_parameters merge, key for key.
        assert_eq!(
            body["provider"],
            json!({"data_collection": "deny", "allow_fallbacks": true, "only": ["us-a", "us-b"], "require_parameters": true})
        );
        assert_eq!(body["transforms"], json!(["middle-out"]));
        // Decide's own keys win: a decision is asked at temperature 0.
        assert_eq!(body["temperature"], json!(0));
        assert_eq!(body["logprobs"], json!(true));
        // Not OpenRouter: the defaults, and no require_parameters.
        t.endpoint = Some(crate::hosts::EndpointCall {
            name: "ollama".into(),
            defaults: json!({"provider": {"data_collection": "deny"}}),
            openrouter: false,
            at_base: true,
        });
        let body = &outbound_for(&t, &ask).expect("a body")[0].body;
        assert_eq!(body["provider"], json!({"data_collection": "deny"}));
        // The legacy form: none of it.
        t.endpoint = None;
        let body = &outbound_for(&t, &ask).expect("a body")[0].body;
        assert!(body.get("provider").is_none());
        assert!(body.get("transforms").is_none());
    }

    #[test]
    fn a_system_one_request_through_a_borrowed_openrouter_key_carries_its_no_train_preferences() {
        let ask = Ask::new(json!("x")).q("q", Question::noul("is this urgent"));
        let mut t = target(WIRE_SYSTEMONE, "https://openrouter.ai/api/alpha/decisions");
        let plain = &outbound_for(&t, &ask).expect("a body")[0].body;
        assert!(
            plain.get("provider").is_none(),
            "nothing borrowed, nothing added"
        );
        t.provider_prefs = Some(json!({"data_collection": "deny", "only": ["us-a"]}));
        let body = &outbound_for(&t, &ask).expect("a body")[0].body;
        assert_eq!(
            body["provider"],
            json!({"data_collection": "deny", "only": ["us-a"]})
        );
        assert_eq!(
            body["questions"], plain["questions"],
            "the question is untouched"
        );
    }

    #[test]
    fn a_head_is_readable_only_when_it_answers_a_label_read_as_yes() {
        let labels = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(reads_labels(&labels(&[
            "ENTAILMENT",
            "neutral",
            "contradiction"
        ])));
        assert!(reads_labels(&labels(&["LABEL_0", "LABEL_1"])));
        // TEI's own documented example head, and a topic classifier.
        assert!(!reads_labels(&labels(&["LABEL"])));
        assert!(!reads_labels(&labels(&["sports", "politics"])));
    }

    #[test]
    fn each_wire_becomes_the_requests_its_sheet_says_it_makes() {
        let ask = Ask::new(json!("x"))
            .q("a", Question::noul("one"))
            .q("b", Question::noul("two"));
        // systemone: one body, both questions.
        let one = outbound(WIRE_SYSTEMONE, Some("m"), &ask).expect("built");
        assert_eq!(one.len(), 1);
        assert_eq!(
            one[0].body["questions"].as_object().map(|q| q.len()),
            Some(2)
        );
        // chat: one body per question, each naming the one it answers.
        let chat = outbound(WIRE_CHAT, Some("m"), &ask).expect("built");
        let answers: Vec<_> = chat.iter().map(|r| r.question.clone()).collect();
        assert_eq!(answers, vec![Some("a".to_string()), Some("b".to_string())]);
        // predict: the one question its sheet allows; a Score has no body.
        let single = Ask::new(json!("x")).q("a", Question::noul("one"));
        assert_eq!(
            outbound(WIRE_PREDICT, None, &single).map(|r| r.len()),
            Some(1)
        );
        let scored = Ask::new(json!("x")).q("s", score(&["a", "b"]));
        assert_eq!(outbound(WIRE_PREDICT, None, &scored), None);
        // decisions: one body, both questions, as an array in the ask's order.
        let one = outbound(WIRE_DECISIONS, Some("m"), &ask).expect("built");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].question, None);
        let names: Vec<&str> = one[0].body["questions"]
            .as_array()
            .expect("an array")
            .iter()
            .filter_map(|q| q["name"].as_str())
            .collect();
        assert_eq!(names, vec!["a", "b"]);
        // And the routes they post to.
        assert_eq!(crate::config::wire_path(WIRE_SYSTEMONE), "/v1/systemone");
        assert_eq!(crate::config::wire_path(WIRE_DECISIONS), "/v1/decisions");
        assert_eq!(crate::config::wire_path(WIRE_PREDICT), "/predict");
        assert_eq!(crate::config::wire_path(WIRE_CHAT), "/chat/completions");
    }

    // ── decisions ────────────────────────────────────────────────────────────

    /// The ask Vercel's documented request is: one text input, a predicate, a
    /// two-way choice and a three-level score.
    fn vercel_ask() -> Ask {
        Ask::new(json!(
            "The package arrived with a broken screen. I want my money back."
        ))
        .q(
            "damaged",
            Question::noul("Does the customer report a damaged item?"),
        )
        .q(
            "queue",
            Question::choice(
                "Which team should handle this ticket?",
                vec![
                    Opt::new("billing", "Refunds and payments"),
                    Opt::new("shipping", "Delivery and damaged items"),
                ],
            ),
        )
        .q(
            "urgency",
            Question::score(
                "How urgent is this ticket?",
                vec!["low".into(), "medium".into(), "high".into()],
            ),
        )
    }

    #[test]
    fn the_decisions_request_is_the_body_vercel_and_openai_document() {
        // Vercel's cURL example, built from the Ask a call site would write:
        // the same body, key for key, its questions in the documented order.
        let documented = fixture("tests/fixtures/requests/vercel-decisions.json");
        let sent = outbound(
            WIRE_DECISIONS,
            Some("openai/gpt-6-luna-decisions"),
            &vercel_ask(),
        )
        .expect("one body");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].question, None, "every question in one round trip");
        assert_eq!(sent[0].body, documented);
        // OpenAI's own example: one predicate, the one documented model.
        let documented = fixture("tests/fixtures/requests/openai-decisions.json");
        let ask = Ask::new(json!("The package arrived with a broken screen.")).q(
            "damaged",
            Question::noul("Does the customer report a damaged item?"),
        );
        let sent = outbound(WIRE_DECISIONS, Some("gpt-6-luna"), &ask).expect("one body");
        assert_eq!(sent[0].body, documented);
        // Every request on this wire names its model: a pick without one is
        // refused before it is built ("No model is named." — pinned in
        // hosts.rs), custom endpoints included.
        assert!(crate::config::sheet(WIRE_DECISIONS).model_required);
    }

    #[test]
    fn the_state_becomes_input_by_the_mapping_vercel_documents() {
        // The table on Vercel's decision page, read out of the committed page.
        let page = crate::sources::tests::fixture_text("tests/fixtures/docs/vercel-decision.txt");
        for row in [
            "| `state: 'text'` | `input: 'text'` |",
            "| `state` as an object or an array of objects | `input: [{ role: 'user', content: [{ type: 'input_json', data: state }] }]` |",
            "| `state` as any other JSON value | `input: JSON.stringify(state)` |",
            "| `boolean` with `criteria: { true, false }` | `predicate` with the criteria written into `instructions` |",
        ] {
            assert!(page.contains(row), "the page no longer says: {row}");
        }
        let input = |state: Value| decisions_input(&state);
        assert_eq!(input(json!("text")), json!("text"));
        let object = json!({"ticket": {"title": "checkout is down"}});
        assert_eq!(
            input(object.clone()),
            json!([{"role": "user", "content": [{"type": "input_json", "data": object}]}])
        );
        let objects = json!([{"n": 1}, {"n": 2}]);
        assert_eq!(
            input(objects.clone()),
            json!([{"role": "user", "content": [{"type": "input_json", "data": objects}]}])
        );
        // Anything else is its JSON text: strings in an array, a mixed
        // array, an empty one, a number.
        assert_eq!(input(json!(["a", "b"])), json!(r#"["a","b"]"#));
        assert_eq!(input(json!([{"n": 1}, "b"])), json!(r#"[{"n":1},"b"]"#));
        assert_eq!(input(json!([])), json!("[]"));
        assert_eq!(input(json!(7)), json!("7"));
        // A Noul's yes and no meanings are written into the predicate.
        let ask = Ask::new(json!("x")).q(
            "q",
            Question::noul_meaning("Is it urgent?", "someone is blocked now", "it can wait"),
        );
        assert_eq!(
            decisions_request(None, &ask)["questions"][0],
            json!({"type": "predicate", "name": "q",
                   "instructions": "Is it urgent?\nTrue: someone is blocked now\nFalse: it can wait"})
        );
    }

    #[test]
    fn a_decisions_reply_reads_every_kind_in_question_order_with_its_usage() {
        // Vercel's documented answers to its own request: a predicate, a
        // choice as [{value, probability}], a score as [{value, label,
        // probability}] — every primitive, in the order asked.
        let reply = fixture("tests/fixtures/answers/vercel-decisions-200.json");
        let ask = vercel_ask();
        assert_eq!(refusal_in_body(&reply, None), None);
        let got = decisions_answers(&reply, &ask);
        assert_eq!(got.len(), 3);
        assert_eq!(got["damaged"], (Answer::Noul(0.95), true));
        let (queue, calibrated) = &got["queue"];
        assert!(*calibrated);
        match queue {
            Answer::Choice {
                id,
                probabilities,
                confidence,
            } => {
                assert_eq!(id, "shipping");
                assert!(close(*confidence, 0.81));
                assert!(close(probabilities["billing"], 0.19));
                assert!(close(probabilities["shipping"], 0.81));
            }
            other => panic!("{other:?}"),
        }
        // The position is the distribution's — 0·0.08 + 1·0.54 + 2·0.38 —
        // which is the score the reply states.
        let (urgency, calibrated) = &got["urgency"];
        assert!(*calibrated);
        assert!(
            close(urgency.position().expect("a score"), 1.3),
            "{urgency:?}"
        );
        let ps = probabilities(urgency);
        assert_eq!(ps.len(), 3);
        for (got, want) in ps.iter().zip([0.08, 0.54, 0.38]) {
            assert!(close(*got, want), "{ps:?}");
        }
        assert!(close(urgency.certainty(), 0.62));
        assert!(decisions_declined(&reply, &ask).is_empty());
        // The reply's own account: the model that ran and the tokens billed.
        let r = reported(&reply);
        assert_eq!(r.model.as_deref(), Some("openai/gpt-6-luna-decisions"));
        assert_eq!((r.tokens_in, r.tokens_out), (Some(96), Some(0)));
        // OpenAI's documented reply to its one-predicate example.
        let reply = fixture("tests/fixtures/answers/openai-decisions-200.json");
        let ask = Ask::new(json!("x")).q("damaged", Question::noul("damaged?"));
        assert_eq!(
            decisions_answers(&reply, &ask)["damaged"],
            (Answer::Noul(0.95), true)
        );
        let r = reported(&reply);
        assert_eq!(r.model.as_deref(), Some("gpt-6-luna"));
        assert_eq!((r.tokens_in, r.tokens_out), (Some(42), Some(0)));
        // The System One reader finds nothing in this shape, and this reader
        // nothing in that one: one reader per shape.
        assert!(
            systemone_answers(
                &fixture("tests/fixtures/answers/vercel-decisions-200.json"),
                &vercel_ask()
            )
            .is_empty()
        );
        assert!(
            decisions_answers(
                &fixture("tests/fixtures/answers/openrouter-decisions-200.json"),
                &vercel_ask()
            )
            .is_empty()
        );
    }

    #[test]
    fn each_decisions_answer_is_its_own_questions_whatever_order_it_arrives_in() {
        let ask = vercel_ask();
        let damaged = json!({"type": "predicate", "name": "damaged", "probability": 0.9});
        let queue = json!({"type": "choice", "name": "queue", "choice": "billing", "confidence": 0.7,
                           "probabilities": [{"value": "billing", "probability": 0.7}, {"value": "shipping", "probability": 0.3}]});
        let urgency = json!({"type": "score", "name": "urgency", "score": 2.0, "confidence": 0.9,
                             "probabilities": [{"value": 2, "label": "high", "probability": 1.0}]});
        // Out of order, each named: each read as its own.
        let reply = json!({"answers": [urgency, damaged, queue]});
        let got = decisions_answers(&reply, &ask);
        assert_eq!(got["damaged"], (Answer::Noul(0.9), true));
        assert_eq!(got["queue"].0.chosen(), Some("billing"));
        assert_eq!(got["urgency"].0.position(), Some(2.0));
        // A PARTIAL REPLY IS AN ANSWER: the middle one missing, the other two
        // still read as their own, never shifted onto a neighbour.
        let partial = json!({"answers": [damaged, urgency]});
        let got = decisions_answers(&partial, &ask);
        assert_eq!(got.len(), 2);
        assert!(got.contains_key("damaged") && got.contains_key("urgency"));
        assert!(!got.contains_key("queue"));
        // Unnamed answers are read by position, as the reference orders them.
        let strip = |mut a: Value| {
            a["name"] = Value::Null;
            a
        };
        let unnamed = json!({"answers": [strip(damaged.clone()), strip(queue.clone()), strip(urgency.clone())]});
        assert_eq!(decisions_answers(&unnamed, &ask).len(), 3);
        // Short AND unnamed: which question was dropped cannot be told, so no
        // unnamed answer is placed — never a neighbour's answer read as its
        // own. A named answer in the same reply still is.
        let other_noul = json!({"type": "predicate", "name": null, "probability": 0.2});
        let short = json!({"answers": [other_noul, strip(urgency.clone())]});
        assert!(decisions_answers(&short, &ask).is_empty());
        let short = json!({"answers": [strip(damaged.clone()), urgency.clone()]});
        let got = decisions_answers(&short, &ask);
        assert_eq!(got.keys().collect::<Vec<_>>(), vec!["urgency"]);
        // An answer that names a question we did not ask is nobody's.
        let stray =
            json!({"answers": [{"type": "predicate", "name": "other", "probability": 0.9}]});
        assert!(decisions_answers(&stray, &ask).is_empty());
        // No answers array, no answers — an object keyed by id is System
        // One's shape, not this one.
        assert!(decisions_answers(&json!({"answers": {"damaged": damaged}}), &ask).is_empty());
        assert!(decisions_answers(&json!({"model": "m"}), &ask).is_empty());
    }

    #[test]
    fn a_decisions_answer_of_another_kind_or_value_than_was_asked_is_not_read() {
        let ask = vercel_ask();
        let read = |answers: Value| decisions_answers(&json!({ "answers": answers }), &ask);
        // A predicate where a choice was asked, a choice where a score was.
        let swapped = read(json!([
            {"type": "predicate", "name": "damaged", "probability": 0.8},
            {"type": "predicate", "name": "queue", "probability": 0.8},
            {"type": "choice", "name": "urgency", "choice": "high", "confidence": 0.9},
        ]));
        assert_eq!(swapped.keys().collect::<Vec<_>>(), vec!["damaged"]);
        // VALUES ARE TYPED: a boolean is not the string id, and an id we did
        // not offer is not an answer.
        for choice in [json!(true), json!("legal")] {
            let got = read(json!([
                {"type": "predicate", "name": "damaged", "probability": 0.8},
                {"type": "choice", "name": "queue", "choice": choice, "confidence": 0.9},
            ]));
            assert!(!got.contains_key("queue"), "{choice}");
        }
        // A probability over a value we did not offer weighs nothing; the
        // rest renormalize over the offered ids.
        let got = read(json!([
            {"type": "predicate", "name": "damaged", "probability": 0.8},
            {"type": "choice", "name": "queue", "choice": "billing", "confidence": 0.5,
             "probabilities": [{"value": "billing", "probability": 0.5}, {"value": true, "probability": 0.25},
                               {"value": "shipping", "probability": 0.25}]},
        ]));
        match &got["queue"].0 {
            Answer::Choice { probabilities, .. } => {
                assert!(
                    close(probabilities["billing"], 2.0 / 3.0),
                    "{probabilities:?}"
                );
                assert_eq!(probabilities.len(), 2);
            }
            other => panic!("{other:?}"),
        }
        // A score whose levels are not ours, or with none at all, keeps the
        // stated score and says it is uncalibrated.
        for probabilities in [
            json!([{"value": 5, "label": "x", "probability": 1.0}]),
            Value::Null,
        ] {
            let got = read(json!([
                {"type": "score", "name": "urgency", "score": 1.0, "probabilities": probabilities},
            ]));
            // Positional pairing never moves the score onto the predicate.
            assert!(!got.contains_key("damaged"));
            let (a, calibrated) = &got["urgency"];
            assert!(!calibrated, "{probabilities}");
            assert_eq!(a.position(), Some(1.0));
        }
    }

    #[test]
    fn a_decisions_refusal_is_declined_and_its_neighbours_still_answer() {
        // "A refusal has `type: "refusal"` and the question's `name`" — and
        // the page committed as evidence says so.
        let page =
            crate::sources::tests::fixture_text("tests/fixtures/docs/openai-decisions-create.txt");
        assert!(page.contains("Any question can return a refusal instead of an answer"));
        let ask = vercel_ask();
        let reply = json!({"answers": [
            {"type": "predicate", "name": "damaged", "probability": 0.95},
            {"type": "refusal", "name": "queue"},
            {"type": "refusal", "name": null},
        ]});
        let got = decisions_answers(&reply, &ask);
        assert_eq!(got.keys().collect::<Vec<_>>(), vec!["damaged"]);
        assert_eq!(
            decisions_declined(&reply, &ask),
            vec!["queue".to_string(), "urgency".to_string()]
        );
        // Every question refused: nothing to read, and every one declined.
        let all = json!({"answers": [
            {"type": "refusal", "name": "damaged"},
            {"type": "refusal", "name": "queue"},
            {"type": "refusal", "name": "urgency"},
        ]});
        assert!(decisions_answers(&all, &ask).is_empty());
        assert_eq!(decisions_declined(&all, &ask).len(), 3);
    }

    #[test]
    fn a_decisions_2xx_carrying_an_error_is_refused_and_a_4xx_is_quoted_word_for_word() {
        // The OpenAI error format Vercel documents for this route, arriving
        // with a 2xx and no answers: the host's sentence, not "unreadable".
        let body = json!({"error": {
            "message": "Images must be base64-encoded image data URLs. External URLs and file IDs are not supported.",
            "type": "invalid_request_error",
            "param": "input[0].content[1].image_url",
            "code": "invalid_request_error",
        }});
        assert_eq!(
            refusal_in_body(&body, None),
            Some(NoAnswer::Refused {
                status: 200,
                message: "Images must be base64-encoded image data URLs. External URLs and file IDs are not supported.".into(),
            })
        );
        assert!(decisions_answers(&body, &vercel_ask()).is_empty());
        // Answers beside an error: the answers win.
        assert_eq!(
            refusal_in_body(
                &json!({"answers": [{"type": "predicate", "name": "damaged", "probability": 0.5}], "error": {"message": "x"}}),
                None
            ),
            None
        );
    }

    #[tokio::test]
    async fn vercels_own_refusal_of_a_system_one_body_is_quoted_word_for_word() {
        // Observed: the gateway's /v1/decisions answered a System One body
        // (no `input`) with this 400. Its message is the whole refusal.
        let body =
            crate::sources::tests::fixture_text("tests/fixtures/answers/vercel-decisions-400.json");
        let http: HttpFetch = std::sync::Arc::new(
            move |_m: &str, _u: &str, _b: Option<&Value>, _h: &[(&str, &str)], _t: u64| {
                let body = body.clone();
                Box::pin(async move { Ok::<(u16, String), String>((400, body)) })
                    as std::pin::Pin<
                        Box<dyn std::future::Future<Output = Result<(u16, String), String>> + Send>,
                    >
            },
        );
        let got = send(
            &http,
            "POST",
            "https://ai-gateway.vercel.sh/v1/decisions",
            Some(&json!({})),
            None,
            1_000,
        )
        .await;
        assert_eq!(
            got,
            Err(NoAnswer::Refused {
                status: 400,
                message: "input: Invalid input: expected string, received undefined".into(),
            })
        );
    }
}
