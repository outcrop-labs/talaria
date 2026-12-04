// THE THREE WIRE SHAPES — one pure builder and one pure reader each, so the
// envelope a service actually speaks is pinned by a test rather than by
// whichever dispatch branch was copied last. That discipline is the rerank
// crate's and it is here for the same reason: these are other people's
// protocols, and the only honest record of what they return is a recorded
// reply with an assertion next to it.
//
//   systemone  POST {base}/v1/systemone   state + named questions → named
//              answers. The only wire that answers several questions in one
//              round trip, and the only one whose probabilities the model
//              itself was trained to calibrate.
//   predict    POST {base}/predict        a classification head. One forward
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
// and every Jev Score answer came back uncalibrated.
//
// CREDENTIALS DO NOT LEAVE THIS PROCESS HERE EITHER. These calls go straight
// to the endpoint rather than through the gateway's relay, so they skip the
// relay's seal; `outbound` applies the same one (`talaria_gateway::vault`) to
// every body before any wire sends it.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talaria_gateway::vault::{SecretVault, seal_content};
use talaria_retrieval_http::HttpFetch;
use talaria_state::AppState;

use crate::config::{
    DecideConfig, DecideProviderMeta, WIRE_CHAT, WIRE_PREDICT, WIRE_SYSTEMONE, configured,
};
use crate::{Answer, Ask, Judgment, NoAnswer, Opt, Question};

/// TypeSafe's documented base. Only the `jev` provider uses it; `custom`
/// speaking the same wire brings its own URL.
const JEV_BASE: &str = "https://api.typesafe.ai";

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
    cfg: &DecideConfig,
    meta: &'static DecideProviderMeta,
    ask: &Ask,
) -> Result<BTreeMap<String, Judgment>, NoAnswer> {
    if !configured(cfg) {
        return Err(NoAnswer::NotConfigured);
    }
    // `configured` already demanded a known wire, so this is belt and braces
    // rather than a reachable branch.
    let wire = cfg.wire_of(meta).ok_or(NoAnswer::NotConfigured)?;
    let started = std::time::Instant::now();
    let (base, key, model) = target(state, cfg, meta).await?;
    let timeout = cfg.timeout();
    let url = format!("{}{}", base.trim_end_matches('/'), path_of(wire));
    // Built, sealed, before anything is sent — see `outbound`.
    let requests = outbound(wire, model.as_deref(), ask).ok_or(NoAnswer::Unreadable)?;

    // The provider's own account of the request — tokens billed and which
    // model actually answered. A wire that reports nothing leaves it empty
    // rather than zero.
    let mut report = Reported::default();
    let mut reads: BTreeMap<String, Read> = BTreeMap::new();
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
    for req in &requests {
        let reply = match send(http, "POST", &url, Some(&req.body), key.as_deref(), timeout).await {
            Ok(v) => v,
            Err(e) => {
                refused = refused.or(Some(e));
                continue;
            }
        };
        // ONE CALL PER QUESTION on the chat wire, so usage ACCUMULATES rather
        // than being overwritten — the alternative reports a five-question
        // fan-out as the cost of its last call. A failed generation can still
        // have been billed, so this is read before the body is judged.
        let this = reported(&reply);
        report.tokens_in = add(report.tokens_in, this.tokens_in);
        report.tokens_out = add(report.tokens_out, this.tokens_out);
        report.model = report.model.or(this.model);
        // A 2xx that is a failure in its own words.
        if let Some(e) = refusal_in_body(&reply) {
            tracing::warn!("decide: {url} answered 2xx with an error: {}", e.sentence());
            refused = refused.or(Some(e));
            continue;
        }
        match req.question.as_deref() {
            // Every question in one round trip: systemone.
            None => {
                reads.extend(systemone_answers(&reply, ask));
                if declined.is_none() && !systemone_declined(&reply, ask).is_empty() {
                    // A System One refusal carries no words of its own.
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
                    reads.insert(id.to_string(), r);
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

    let latency_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    // THE REQUEST'S USAGE RIDES EVERY ANSWER IT PRODUCED. The request is what
    // was billed; splitting it per question would invent a number, so `fanned`
    // says how many shared it and a reader divides.
    let fanned = u32::try_from(reads.len()).unwrap_or(u32::MAX);
    // The model the reply named, falling back to the one we asked for on a
    // wire that reports none — never the other way round.
    let answered_by = report.model.clone().or_else(|| model.clone());
    Ok(reads
        .into_iter()
        .map(|(id, (answer, calibrated))| {
            (
                id,
                Judgment {
                    answer,
                    calibrated,
                    provider: meta.id.to_string(),
                    model: answered_by.clone(),
                    latency_ms,
                    tokens_in: report.tokens_in,
                    tokens_out: report.tokens_out,
                    fanned,
                },
            )
        })
        .collect())
}

/// The route each wire posts to, appended to the endpoint's base.
fn path_of(wire: &str) -> &'static str {
    match wire {
        WIRE_PREDICT => "/predict",
        WIRE_CHAT => "/chat/completions",
        _ => "/v1/systemone",
    }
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
///   predict    one body, the one question its sheet allows
///   chat       one body per question — see the header for why
pub(crate) fn outbound(wire: &str, model: Option<&str>, ask: &Ask) -> Option<Vec<Outbound>> {
    let ask = sealed(ask);
    match wire {
        WIRE_SYSTEMONE => Some(vec![Outbound {
            question: None,
            body: systemone_request(model, &ask),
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
    Ask { state, questions }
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

/// Sum two optional counts, keeping "not reported" distinct from zero: a
/// present count plus an absent one is the present count, and two absent ones
/// stay absent.
fn add(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (None, None) => None,
        (x, y) => Some(x.unwrap_or(0).saturating_add(y.unwrap_or(0))),
    }
}

/// Where to send the request, what to authenticate with, and which model to
/// name — resolved per provider, because the three answers come from three
/// different places: a documented base, an operator's URL, or an endpoint row
/// the operator already filled in on /models.
async fn target(
    state: &AppState,
    cfg: &DecideConfig,
    meta: &'static DecideProviderMeta,
) -> Result<(String, Option<String>, Option<String>), NoAnswer> {
    match meta.id {
        "jev" => Ok((
            JEV_BASE.to_string(),
            open_key(state, cfg).await,
            cfg.model.clone(),
        )),
        "tei" | "custom" => Ok((
            cfg.url.clone().ok_or(NoAnswer::NotConfigured)?,
            open_key(state, cfg).await,
            cfg.model.clone(),
        )),
        // REUSE THE ENDPOINT, DO NOT RE-ASK FOR ITS KEY. The operator already
        // registered this model with a sealed key on /models; asking for it a
        // second time here would be a second copy of the same secret to
        // rotate.
        "gateway" => {
            let ep = gateway_endpoint(state, cfg).await?;
            let model = gateway_spec(cfg)?.1.to_string();
            let base = ep
                .base_url
                .clone()
                .or_else(|| {
                    talaria_gateway::provider::native_base(&ep.provider).map(String::from)
                })
                .ok_or_else(|| {
                    NoAnswer::Unusable(format!(
                        "The endpoint \"{}\" has no base URL and none is known for the {} provider.",
                        ep.name, ep.provider
                    ))
                })?;
            let key = talaria_gateway::provider::resolve_endpoint_key(state, &ep).await;
            Ok((base, key, Some(model)))
        }
        _ => Err(NoAnswer::NotConfigured),
    }
}

/// `model` on the `gateway` provider is `endpoint:model` or a bare model id —
/// split once, so a model id containing a colon still resolves by its
/// endpoint hint.
fn gateway_spec(cfg: &DecideConfig) -> Result<(Option<&str>, &str), NoAnswer> {
    let spec = cfg.model.as_deref().ok_or(NoAnswer::NotConfigured)?;
    Ok(match spec.split_once(':') {
        Some((ep, m)) => (Some(ep), m),
        None => (None, spec),
    })
}

/// The registered endpoint this config names. Its failure is the one an
/// operator most needs spelled out: a model id that no registered endpoint
/// serves looks exactly like a working config until the first call.
async fn gateway_endpoint(
    state: &AppState,
    cfg: &DecideConfig,
) -> Result<talaria_gateway::registry::LlmEndpoint, NoAnswer> {
    let (ep_hint, model) = gateway_spec(cfg)?;
    let eps = talaria_gateway::registry::list_endpoints(&state.pg)
        .await
        .map_err(|e| NoAnswer::Unusable(format!("The endpoint list could not be read: {e}")))?;
    eps.into_iter()
        .find(|e| match ep_hint {
            Some(h) => e.id == h || e.name == h || e.provider == h,
            None => e.models.iter().any(|m| m == model),
        })
        .ok_or_else(|| match ep_hint {
            Some(h) => NoAnswer::Unusable(format!(
                "No registered endpoint matches \"{h}\". Use the endpoint's name, id or provider."
            )),
            None => NoAnswer::Unusable(format!(
                "No registered endpoint serves \"{model}\". Name one as endpoint:model, or refresh that endpoint's catalog on /models."
            )),
        })
}

async fn open_key(state: &AppState, cfg: &DecideConfig) -> Option<String> {
    let sealed = cfg.key_sealed.as_deref()?;
    state.secretbox().await.ok()?.open(sealed).ok()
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
        let message = quoted(&text);
        // Still logged — a call site that fell back silently leaves this as
        // the only trace that it did.
        tracing::warn!("decide: {url} answered {status}: {message}");
        return Err(NoAnswer::Refused { status, message });
    }
    serde_json::from_str(&text).map_err(|_| NoAnswer::Unreadable)
}

/// The endpoint's own sentence, with any credential in it redacted. QUOTED,
/// NOT PARAPHRASED — but an error body can echo the key it rejected, and the
/// sentence travels on to a log line and to the admin panel, so a key-shaped
/// span is replaced by the gateway's own redaction marker
/// (`[redacted OpenAI key]`) before it goes anywhere. Every other word stays
/// the endpoint's.
fn quoted(text: &str) -> String {
    talaria_gateway::guard::redact_secrets(&upstream_message(text), None).0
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
pub(crate) fn refusal_in_body(reply: &Value) -> Option<NoAnswer> {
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
        message: quoted(&json!({ "error": error }).to_string()),
    })
}

/// Pull the endpoint's OWN sentence out of an error body. Four envelopes, each
/// one observed rather than guessed at:
///
///   `{"detail":{"error_type":…,"message":"…"}}`  TypeSafe's auth and model
///                                                refusals
///   `{"detail":[{"loc":…,"msg":"…"}]}`           FastAPI request validation
///   `{"detail":"Not Found"}`                     a bare route miss
///   `{"error":{"message":"…"}}`                  every OpenAI-compatible
///                                                endpoint the chat wire talks to
///
/// Anything else falls back to the body itself, clipped: bytes we cannot parse
/// are still the most informative thing we have, and a message of our own
/// invention is the failure this whole function exists to undo.
///
/// THE FALLBACK IS REDACTED BEFORE IT IS CLIPPED. A key that straddles the cut
/// would otherwise be shortened below its pattern's minimum length — a GitHub
/// token cut at 35 of its 36 characters matches nothing — and go out nearly
/// whole. A sentence pulled out of an envelope is never clipped, and `quoted`
/// redacts it.
fn upstream_message(text: &str) -> String {
    let clipped = || {
        let whole = talaria_gateway::guard::redact_secrets(text.trim(), None).0;
        talaria_body::truncate_utf16(&whole, 300).to_string()
    };
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return clipped();
    };
    let one = |x: &Value| -> Option<String> {
        x.get("message")
            .or_else(|| x.get("msg"))
            .and_then(Value::as_str)
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
    };
    let from = |field: &str| -> Option<String> {
        match v.get(field)? {
            Value::String(m) if !m.trim().is_empty() => Some(m.trim().to_string()),
            Value::Object(_) => one(v.get(field)?),
            // Several validation complaints join, because the one that matters
            // is as likely to be the second as the first.
            Value::Array(a) => {
                let msgs: Vec<String> = a.iter().filter_map(one).collect();
                if msgs.is_empty() {
                    None
                } else {
                    Some(msgs.join("; "))
                }
            }
            _ => None,
        }
    };
    from("detail")
        .or_else(|| from("error"))
        .or_else(|| one(&v))
        .unwrap_or_else(clipped)
}

// ── Asking the endpoint which models it accepts ──────────────────────────────

/// One model an endpoint says it will take in `model`.
///
/// WHY THIS IS DETECTED RATHER THAN TYPED. The registry carries each
/// provider's documented ids as a fallback, and a `<datalist>` offers them —
/// but a datalist suggests, it does not constrain, and the shortest thing to
/// type for TypeSafe's Jev is `jev`, which is not a model id. The endpoint
/// knows the answer; asking it is strictly better than any list we maintain,
/// and it keeps working when a provider ships a model after we shipped.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// YYYY-MM-DD where the provider publishes it. Useful on a list of
    /// aliases: it is how you tell which one `-latest` currently points at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
}

/// What this configuration's endpoint says it accepts.
///
/// Per wire, and the differences are not cosmetic:
///
///   systemone  `GET {base}/v1/models` → `{"models":[{name,description,
///              release_date}]}`. Those field names are TypeSafe's own, from
///              its OpenAPI document — NOT the OpenAI convention, so a reader
///              that looked for `data[].id` would have found an empty list and
///              reported "no models" against a working endpoint.
///   chat       `GET {base}/models` → the OpenAI catalog shape, with the same
///              three containers `talaria_gateway` already tolerates in the
///              field (`data`, `models`, or a bare array — Together returns
///              the last one).
///   predict    nothing is asked. A classifier sidecar serves the single model
///              it was started with and `needs_model` is false for it, so
///              there is no field to fill and nothing to detect; inventing a
///              `/info` read we have never seen a reply from would be exactly
///              the guess this function exists to replace.
///
/// And the `gateway` provider is answered WITHOUT A REQUEST: the operator
/// already registered that endpoint and refreshed its catalog on /models, so
/// that row IS the detection. Asking the endpoint again would be a second
/// source of truth for one answer, and the two would disagree the first time a
/// refresh failed.
pub(crate) async fn list_models(
    state: &AppState,
    http: &HttpFetch,
    cfg: &DecideConfig,
    meta: &'static DecideProviderMeta,
) -> Result<Vec<ModelInfo>, NoAnswer> {
    if !configured(cfg) {
        return Err(NoAnswer::NotConfigured);
    }
    if meta.id == "gateway" {
        let ep = gateway_endpoint(state, cfg).await?;
        return Ok(ep
            .models
            .iter()
            .map(|m| ModelInfo {
                // Spelled the way the config field wants it, so the panel can
                // offer the value verbatim instead of the operator having to
                // know the convention.
                name: format!("{}:{}", ep.name, m),
                description: None,
                released: None,
            })
            .collect());
    }
    let wire = cfg.wire_of(meta).ok_or(NoAnswer::NotConfigured)?;
    if wire == WIRE_PREDICT {
        return Err(NoAnswer::Unusable(
            "This endpoint serves one model, chosen when it was started — there is no model id to detect or to set.".into(),
        ));
    }
    let (base, key, _) = target(state, cfg, meta).await?;
    let base = base.trim_end_matches('/');
    let url = match wire {
        WIRE_SYSTEMONE => format!("{base}/v1/models"),
        WIRE_CHAT => format!("{base}/models"),
        _ => return Err(NoAnswer::NotConfigured),
    };
    let reply = send(http, "GET", &url, None, key.as_deref(), cfg.timeout()).await?;
    let models = read_models(&reply);
    if models.is_empty() {
        return Err(NoAnswer::Unreadable);
    }
    Ok(models)
}

/// Read a model catalog out of whatever of the known shapes came back. One
/// reader for both wires on purpose: the container (`models`, `data`, or the
/// bare array) and the name key (`id` or `name`) vary independently across the
/// services this port is pointed at, and a reader per vendor is how the two
/// come to disagree.
///
/// `id` BEFORE `name`, because where a catalog carries both, `name` is a
/// DISPLAY name. OpenRouter's decision catalog lists `typesafe/jev-1.14` as
/// `{"id":"typesafe/jev-1.14","name":"TypeSafe: Jev 1.14"}`, and a request
/// naming "TypeSafe: Jev 1.14" is refused. TypeSafe's own catalog has only
/// `name`, which is its request id — so it still reads.
fn read_models(v: &Value) -> Vec<ModelInfo> {
    let rows: &[Value] = match v {
        Value::Array(a) => a,
        Value::Object(o) => match o
            .get("models")
            .or_else(|| o.get("data"))
            .and_then(Value::as_array)
        {
            Some(a) => a,
            None => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    let mut out: Vec<ModelInfo> = Vec::new();
    for row in rows {
        // A bare list of strings is a legitimate answer and the simplest thing
        // a custom endpoint is likely to return.
        let name = match row {
            Value::String(s) => s.trim().to_string(),
            Value::Object(_) => row
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .or_else(|| row.get("name").and_then(Value::as_str))
                .unwrap_or_default()
                .trim()
                .to_string(),
            _ => String::new(),
        };
        if name.is_empty() || out.iter().any(|m| m.name == name) {
            continue;
        }
        let text = |k: &str| {
            row.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        out.push(ModelInfo {
            name,
            description: text("description"),
            released: text("release_date").or_else(|| text("created_at")),
        });
    }
    out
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
/// document, and every OpenAI-compatible endpoint the chat wire talks to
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
        Question::Score { levels, .. } => {
            if let Some(probabilities) = level_distribution(a.get("probabilities"), levels.len()) {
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
            // No usable distribution: take the position the provider states,
            // mapped into our 0-indexed range, and say the number is not one
            // we can stand behind.
            let score = a.get("score")?.as_f64()?;
            let span = (levels.len() - 1) as f64;
            Some((
                Answer::Score {
                    position: score.clamp(0.0, span),
                    probabilities: Vec::new(),
                    confidence: conf.unwrap_or(0.0).clamp(0.0, 1.0),
                },
                false,
            ))
        }
    }
}

/// A Score's per-level distribution, lowest level first, in the two shapes
/// hosts were seen sending — and no other:
///
///   `{"0": p, "1": p, …}`             keyed by level index. TypeSafe's
///                                     `ScoreAnswer` and OpenRouter's
///                                     `DecisionsScoreAnswer`, both with a
///                                     documented example.
///   `[{"value": i, "probability": p}]` Requesty's documented answer from
///                                     `openai/gpt-6-luna`.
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
    let yes = find(&["entailment", "yes", "true", "label_1", "positive"]);
    let no = find(&["contradiction", "no", "false", "label_0", "negative"]);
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
        // the ceiling providers commonly impose.
        "top_logprobs": 20usize.min(tokens.len().max(2) * 2),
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

    #[test]
    fn the_state_flattens_to_text_for_the_wires_that_take_one_string() {
        assert_eq!(state_text(&json!("plain")), "plain");
        assert_eq!(state_text(&json!(["a", "b"])), "a\nb");
        assert!(state_text(&json!({"k": "v"})).contains("\"k\""));
    }

    // ── What the provider said when it refused ───────────────────────────────

    #[test]
    fn the_refusal_body_is_read_in_every_envelope_these_endpoints_actually_send() {
        // CAPTURED, not imagined — these three are verbatim what
        // api.typesafe.ai answered to a real unauthenticated GET, a real bad
        // bearer, and a real unknown path.
        assert_eq!(
            upstream_message(
                r#"{"detail":{"error_type":"authentication_error","message":"Must supply an API key! Check your request and try again."}}"#
            ),
            "Must supply an API key! Check your request and try again."
        );
        assert_eq!(
            upstream_message(
                r#"{"detail":{"error_type":"authentication_error","message":"Cannot authenticate with the server. Please check your API key and try again."}}"#
            ),
            "Cannot authenticate with the server. Please check your API key and try again."
        );
        assert_eq!(upstream_message(r#"{"detail":"Not Found"}"#), "Not Found");

        // FastAPI's validation shape, which the same service answers 422 with.
        // Both complaints join: the one that matters is as likely to be the
        // second.
        assert_eq!(
            upstream_message(
                r#"{"detail":[{"loc":["body","model"],"msg":"field required"},{"loc":["body","state"],"msg":"not a valid dict"}]}"#
            ),
            "field required; not a valid dict"
        );

        // The OpenAI envelope — every endpoint the chat wire talks to.
        assert_eq!(
            upstream_message(
                r#"{"error":{"message":"model not found","type":"invalid_request_error"}}"#
            ),
            "model not found"
        );
        // A top-level message is the simplest thing a custom endpoint sends.
        assert_eq!(upstream_message(r#"{"message":"nope"}"#), "nope");
    }

    #[test]
    fn an_unparseable_or_empty_refusal_falls_back_to_the_bytes_rather_than_to_a_sentence_of_ours() {
        // The whole point: never substitute our guess for the endpoint's
        // answer. Bytes we cannot parse are still the most informative thing
        // available.
        assert_eq!(upstream_message("  502 Bad Gateway\n"), "502 Bad Gateway");
        assert_eq!(upstream_message("<html>nginx</html>"), "<html>nginx</html>");
        // An envelope present but empty is not a message.
        assert_eq!(
            upstream_message(r#"{"detail":"   "}"#),
            r#"{"detail":"   "}"#
        );
        assert_eq!(upstream_message(r#"{"detail":[]}"#), r#"{"detail":[]}"#);
        // And it is clipped, so a megabyte of HTML cannot become a panel.
        let long = format!("x{}", "y".repeat(1_000));
        assert!(upstream_message(&long).chars().count() <= 310, "clipped");
    }

    // ── The catalog ──────────────────────────────────────────────────────────

    #[test]
    fn the_systemone_catalog_is_read_by_typesafes_own_field_names_not_openais() {
        // `ModelMetadataList`'s own example, out of TypeSafe's OpenAPI
        // document. `models[].name`, NOT `data[].id`: a reader written to the
        // OpenAI convention alone finds nothing here and reports "no models"
        // against an endpoint that works.
        let doc = fixture("tests/fixtures/typesafe-openapi.json");
        let list = &doc["components"]["schemas"]["ModelMetadataList"]["properties"]["models"]["examples"]
            [0];
        assert!(list.is_array(), "the documented example is where it was");
        let got = read_models(&json!({ "models": list }));
        assert_eq!(
            got,
            vec![ModelInfo {
                name: "jev-latest".into(),
                description: Some("General-purpose system one model.".into()),
                released: Some("2026-09-15".into()),
            }]
        );
    }

    #[test]
    fn a_catalog_id_is_the_request_id_and_a_display_name_never_stands_in_for_it() {
        // OpenRouter's public decision catalog, verbatim. Every row carries
        // BOTH an `id` (what a request must name) and a `name` (what a person
        // reads). Reading `name` first offered "TypeSafe: Jev 1.14" as a
        // model id, which no request accepts.
        let catalog = fixture("tests/fixtures/catalog/openrouter.json");
        let rows = catalog["data"].as_array().expect("a data array");
        let got = read_models(&catalog);
        // EVERY ROW, not a sample: each reads as its own id.
        assert_eq!(got.len(), rows.len());
        for (m, row) in got.iter().zip(rows) {
            assert_eq!(Some(m.name.as_str()), row["id"].as_str());
            assert_ne!(Some(m.name.as_str()), row["name"].as_str());
        }
        let jev = got
            .iter()
            .find(|m| m.name == "typesafe/jev-1.14")
            .expect("Jev 1.14 is in the captured catalog");
        assert!(jev.description.is_some(), "its description rides along");
        assert!(!got.iter().any(|m| m.name == "TypeSafe: Jev 1.14"));
        // A blank id is no id: the name is the next best thing, as before.
        let fallback = read_models(&json!({"data": [{"id": "  ", "name": "only-a-name"}]}));
        assert_eq!(fallback[0].name, "only-a-name");
    }

    #[test]
    fn the_chat_catalog_is_read_in_all_three_containers_the_gateway_already_meets() {
        // `data` — OpenAI, and every compatible endpoint.
        let openai = read_models(&json!({"data": [{"id": "gpt-4o-mini", "object": "model"}]}));
        assert_eq!(openai.len(), 1);
        assert_eq!(openai[0].name, "gpt-4o-mini");
        assert_eq!(openai[0].description, None, "it publishes none");

        // A bare array of objects — Together's shape, which
        // talaria_gateway::provider already tolerates for the same reason.
        let together = read_models(&json!([{"id": "a/b-7b"}, {"id": "a/c-13b"}]));
        assert_eq!(
            together.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            vec!["a/b-7b", "a/c-13b"]
        );

        // A bare array of strings — the simplest thing a custom endpoint is
        // likely to return, and no reason to refuse it.
        let plain = read_models(&json!(["one", "two"]));
        assert_eq!(plain.len(), 2);
        assert_eq!(plain[1].name, "two");
    }

    #[test]
    fn a_catalog_with_nothing_usable_in_it_reads_as_empty_rather_than_as_blank_rows() {
        // Empty reads become `Unreadable` one frame up, which is the honest
        // answer: the call succeeded and told us nothing we can put in a
        // field. A blank row in a model picker is worse than no picker.
        assert!(read_models(&json!({"data": []})).is_empty());
        assert!(read_models(&json!({"object": "list"})).is_empty());
        assert!(read_models(&json!("models")).is_empty());
        assert!(read_models(&json!({"models": [{"id": "   "}, {}, 7]})).is_empty());
        // Duplicates collapse, first spelling wins — a catalog that lists an
        // alias twice must not offer it twice.
        let dup =
            read_models(&json!({"models": [{"name": "x", "description": "first"}, {"name": "x"}]}));
        assert_eq!(dup.len(), 1);
        assert_eq!(dup[0].description, Some("first".into()));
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
            refusal_in_body(&body),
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
            refusal_in_body(&body),
            Some(NoAnswer::Refused {
                status: 502,
                message: "Provider disconnected mid-stream".into(),
            })
        );
        // Top-level, with no choices, on the chat wire as on System One.
        assert_eq!(
            refusal_in_body(
                &json!({"id": "gen-1", "error": {"code": 429, "message": "Rate limit exceeded"}})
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
            refusal_in_body(&json!({"error": "Unauthorized"})),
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
                &json!({"answers": {"q": {"type": "noul", "noul": 0.5}}, "error": {"message": "x"}})
            ),
            None
        );
        assert_eq!(
            refusal_in_body(&fixture(
                "tests/fixtures/answers/openrouter-decisions-200.json"
            )),
            None
        );
        assert_eq!(
            refusal_in_body(&json!({"choices": [{"message": {"content": "YES"}}], "error": null})),
            None
        );
        assert_eq!(refusal_in_body(&json!({"error": {}})), None);
        // A classifier's reply is an array; it has no error member at all.
        assert_eq!(
            refusal_in_body(&json!([[{"label": "yes", "score": 0.9}]])),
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
        let said = quoted(&body);
        assert!(!said.contains(&key), "{said}");
        assert!(
            said.starts_with("Incorrect API key provided: [redacted"),
            "{said}"
        );
        // A sentence with nothing secret in it is untouched, word for word.
        assert_eq!(
            quoted(
                r#"{"detail":{"error_type":"authentication_error","message":"Must supply an API key! Check your request and try again."}}"#
            ),
            "Must supply an API key! Check your request and try again."
        );
        // The 200-with-error path quotes through the same door.
        let echoed = json!({"error": {"code": 401, "message": format!("bad key {key}")}});
        match refusal_in_body(&echoed) {
            Some(NoAnswer::Refused { message, .. }) => {
                assert!(!message.contains(&key), "{message}")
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
            let said = quoted(&body);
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
        for (wire, question) in cases {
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
        // And the routes they post to.
        assert_eq!(path_of(WIRE_SYSTEMONE), "/v1/systemone");
        assert_eq!(path_of(WIRE_PREDICT), "/predict");
        assert_eq!(path_of(WIRE_CHAT), "/chat/completions");
    }
}
