// /api/admin/decide. The decision-model port's one config row (admin).
// GET → the presets hosts are made from, the hosts (every key redacted to
// `hasKey`, a borrowed one to its endpoint's id and name), the pick (`use`,
// null = Off) and its status, the time budget, the cached catalogs and Test
// results (no live call is made), and the SITE CENSUS (every place in Talaria
// that asks a decision model anything, with each site's cost, the models that
// answered it, and the rooms behind the per-channel gate). It also serves the
// v1 `providers` and `config` the Decision models panel still reads, until the
// hosts page replaces it. PUT { use: {host, endpoint?, model?} | null,
// timeoutMs?: int | null } → set the pick (null = Off) and the budget (null =
// the default), answering `{use, timeoutMs, configured, config}`; a host or
// endpoint that names nothing is a 400 sentence. The v1 body (provider, url,
// model, wire, apiKey, timeoutMs) still works and is folded onto the hosts.
// PUT { site: { id, on?, floor? } } switches one site over and sets the
// certainty it acts at — handled on its own and answering `{sites}`, because
// "which model" and "which of our judgments run on it" are different writes
// and should not share an audit entry. A site whose switch lives on another
// surface (the guardrail rule toggles, the rerank provider picker) is refused
// there with the sentence naming where it is. POST { action: "test" } → put
// one real question through the pick and report exactly what came back.
// POST { action: "models" } → the picked host's catalog. POST
// { action: "rows", site, limit? } → the ledger rows behind one site's
// percentage, disagreements first; readable whatever the config says, because
// an operator who just switched decisions off is exactly the person who
// needs to read why. Hosts are added, edited, listed and tested under
// /api/admin/decide/hosts.
//
// AND THE SENTENCE IS THE PROVIDER'S OWN. The first real configuration of this
// panel failed on a `model` of `jev` instead of `jev-latest`: a free-text field
// whose shortest plausible value is wrong, a Test button that answered with our
// generic "did not answer, or answered in a shape we do not recognize", and a
// `400 Unknown model: jev` sitting unread in the response body. The refusal is
// rendered verbatim, and a host's catalog is read so the field can be a list
// rather than a guess.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use talaria_api_facades::decide::config::legacy_view;
use talaria_api_facades::decide::hosts::{Endpoints, endpoints, hosts_public, pick_status};
use talaria_api_facades::decide::{
    self, ALL_WIRES, BUILTIN_HOST, DecidePatch, DecideState, NoAnswer, Pick, Question,
    providers_public, shadow, sites,
};
use talaria_api_facades::gateway::settings::UpdateError;
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    NumKind, optional_enum_member, optional_number_member, parse,
    present_nullable_max_string_member,
};
use talaria_error::{house_error, object_or_400};
use talaria_session::{actor_of, require_admin};
use talaria_state::AppState;

/// Can the pick be asked as it stands? The Test action refuses with the
/// sentence `pick_status` gives when it cannot.
fn ready(s: &DecideState, eps: &Endpoints) -> bool {
    pick_status(s, eps)["state"] == "ready"
}

/// THE V1 `configured`, which the PR-2 panel enables Test and Detect on: v1's
/// own rule — a pick on Your language models needs only a model named — and
/// readiness for every other host. v1 never asked whether `endpoint:model`
/// resolves before Test, and Test is where the answer is a sentence ("No
/// registered endpoint matches …"); a `configured: false` there disabled the
/// button that says why. `useStatus` is the whole answer.
fn configured(s: &DecideState, eps: &Endpoints) -> bool {
    match &s.pick {
        Some(p) if p.host == BUILTIN_HOST => {
            p.model.as_deref().is_some_and(|m| !m.trim().is_empty())
        }
        Some(_) => ready(s, eps),
        None => false,
    }
}

/// The v1 `config`, with an endpoint-form pick spelled `name:model`.
fn legacy_config(s: &DecideState, eps: &Endpoints) -> Value {
    legacy_view(s, |id| eps.by_id(id).map(|e| e.name.clone()))
}

pub async fn get(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let s = decide::get_state(&state.pg).await;
    let eps = endpoints(&state, &s).await;
    Ok(Json(json!({
        "presets": decide::presets_public(),
        "wires": ALL_WIRES,
        "hosts": hosts_public(&s, &eps),
        "use": s.pick,
        "useStatus": pick_status(&s, &eps),
        "timeoutMs": s.timeout_ms,
        "defaultTimeoutMs": decide::config::DEFAULT_TIMEOUT_MS,
        // Whether the panel may try the pick — v1's rule, computed from the
        // registry; `useStatus` says whether it can be asked and why not.
        "configured": configured(&s, &eps),
        // Cached only: the GET never asks a host anything.
        "catalogs": Value::Object(decide::catalog::cached(&state.pg).await),
        "probes": decide::probe::read_public(&state.pg).await,
        // THE V1 VIEW, for the panel that still reads it: the old five
        // providers, and the pick spelled as a v1 config.
        "providers": providers_public(),
        "config": legacy_config(&s, &eps),
        // THE MEASUREMENT, per wired site. Empty until a site has run
        // comparisons, which is every install by default — a model being
        // picked is not the same as a site being switched over, and this
        // block is the evidence a person reads before switching one.
        "shadow": shadow::shadow_value(shadow::shadow_report(&state.pg).await),
        // THE CENSUS. Every place in Talaria that asks a decision model
        // anything, what it does with the answer, where it is switched on, and
        // the floor it acts at - so "where is this being used" has one
        // complete answer rather than a grep.
        "sites": sites::sites_public(&state.pg).await,
        // THE ROOMS BEHIND `channel-speech`. Its second gate is per-channel by
        // necessity — a room where unprompted agent speech is wrong has to be
        // able to opt out without the capability coming off everywhere — but
        // that made it the one control an admin could not SEE from here, and
        // "which rooms would start talking if I flip this" is the question
        // somebody asks immediately before flipping it. Read-only: the switch
        // itself stays in the room's own settings, because two spellings of one
        // switch is how they come to disagree.
        "speechRooms": speech_rooms(&state.pg).await,
    }))
    .into_response())
}

/// The channels whose own switch would let an agent speak unprompted, with
/// whether they have an agent to do it. Read-only, and capped: this answers
/// "how many and which" at a glance, not "browse every room".
async fn speech_rooms(pg: &sqlx::PgPool) -> serde_json::Value {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "select c.id::text, c.name, count(a.agent_model)::bigint \
           from channels c \
           left join channel_agents a on a.channel_id = c.id \
          where c.agent_initiative and c.archived_at is null and c.kind <> 'dm' \
          group by c.id, c.name \
          order by count(a.agent_model) desc, c.name \
          limit 50",
    )
    .fetch_all(pg)
    .await
    .unwrap_or_default();
    json!(
        rows.iter()
            .map(|(id, name, agents)| json!({
                "id": id,
                "name": name,
                // A room with no agents cannot speak however its switch reads,
                // so the count is what makes the list honest rather than
                // alarming.
                "agents": agents,
            }))
            .collect::<Vec<_>>()
    )
}

/// The v1 provider ids the legacy PUT takes, `off` first.
const LEGACY_IDS: [&str; 5] = ["off", "jev", "tei", "gateway", "custom"];

/// READ THE PICK A PUT NAMES: null (Off) or `{host, endpoint?, model?}`.
fn parse_use(v: &Value) -> Result<Option<Pick>, String> {
    let o = match v {
        Value::Null => return Ok(None),
        Value::Object(o) => o,
        _ => return Err("use must be an object, or null to switch decisions off".into()),
    };
    let host = talaria_body::string_member(o, "host", 1, 40)?;
    let endpoint =
        talaria_body::optional_uuid_member(o, "endpoint")?.map(|e| e.to_ascii_lowercase());
    let model = match o.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) if m.chars().count() <= 200 => {
            Some(m.trim().to_string()).filter(|m| !m.is_empty())
        }
        Some(_) => return Err("model must be a model id of at most 200 characters".into()),
    };
    Ok(Some(Pick {
        host,
        endpoint,
        model,
    }))
}

/// DOES THE PICK NAME SOMETHING? A host that exists (or the built-in one),
/// and — on the built-in host — an endpoint that exists. A sentence when not.
pub(crate) fn check_pick(s: &DecideState, p: &Pick, endpoint_ids: &[String]) -> Result<(), String> {
    if p.host == BUILTIN_HOST {
        if let Some(e) = &p.endpoint
            && !endpoint_ids.contains(e)
        {
            return Err(format!(
                "No Language-models endpoint has the id \"{e}\". Pick one of the endpoints on Language models."
            ));
        }
        return Ok(());
    }
    if p.endpoint.is_some() {
        return Err("Only a model on Your language models names an endpoint.".into());
    }
    if !s.hosts.contains_key(&p.host) {
        return Err(format!(
            "No decision host is called \"{}\". Add it first, or pick a model on one of the hosts you have.",
            p.host
        ));
    }
    Ok(())
}

pub async fn put(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;

    // -- THE SITE SWITCH ----------------------------------------------------
    //
    // Handled first and RETURNED from, because the two are different writes:
    // `decide_config` says which model, `decide_sites` says which of Talaria's
    // own judgments run on it and at what certainty. A single body setting
    // both would make "switch this site on" and "change model" the same audit
    // entry.
    if let Some(site) = obj.get("site") {
        let Some(site) = site.as_object() else {
            return Ok(house_error(
                StatusCode::BAD_REQUEST,
                "site must be an object",
            ));
        };
        let id = match talaria_body::string_member(site, "id", 1, 80) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        let on = match site.get("on") {
            Some(_) => match talaria_body::boolean_member(site, "on") {
                Ok(v) => Some(v),
                Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
            },
            None => None,
        };
        let floor = match optional_number_member(site, "floor", NumKind::Float, 0.0, 1.0) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        // A site whose switch lives on another surface refuses HERE with the
        // sentence naming where it is - a second spelling of one switch is how
        // the two come to disagree.
        if let Err(msg) = sites::set_site(&state.pg, &id, on, floor).await {
            return Ok(house_error(StatusCode::BAD_REQUEST, &msg));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor_of(&user),
                action: "settings.decide.site",
                target_type: "settings",
                target_id: Some("decide"),
                target_label: Some(&id),
                before: None,
                after: Some(json!({ "on": on, "floor": floor })),
            },
        )
        .await;
        return Ok(Json(json!({ "sites": sites::sites_public(&state.pg).await })).into_response());
    }

    // -- THE PICK AND THE BUDGET --------------------------------------------
    let has_use = obj.contains_key("use");
    let legacy = ["provider", "url", "model", "wire", "apiKey"]
        .iter()
        .any(|k| obj.contains_key(*k));
    if has_use && legacy {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            "Send use, or the provider fields, not both.",
        ));
    }
    let pick = if has_use {
        match parse_use(obj.get("use").unwrap_or(&Value::Null)) {
            Ok(p) => Some(p),
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        }
    } else {
        None
    };
    // null asks for the default (G8); a number is the budget.
    let timeout_ms: Option<Option<i64>> = match obj.get("timeoutMs") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => match optional_number_member(obj, "timeoutMs", NumKind::Int, 250.0, 60_000.0) {
            Ok(v) => v.map(|t| Some(t as i64)),
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        },
    };
    // THE V1 BODY, folded onto the hosts — the panel on Decision models still
    // sends it. `apiKey: null` keeps v1's meaning: clear the key.
    let legacy_patch = if legacy {
        let provider = match optional_enum_member(obj, "provider", &LEGACY_IDS) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        let url = match present_nullable_max_string_member(obj, "url", 500) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        let model = match present_nullable_max_string_member(obj, "model", 200) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        // A wire is a protocol we speak or it is a 400 — a host naming one we
        // do not would read as usable and then fail on every call.
        let wire = match obj.get("wire") {
            Some(Value::Null) => Some(None),
            Some(_) => match optional_enum_member(obj, "wire", &ALL_WIRES) {
                Ok(v) => Some(v),
                Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
            },
            None => None,
        };
        let api_key = match present_nullable_max_string_member(obj, "apiKey", 500) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        Some(DecidePatch {
            provider,
            url,
            model,
            wire,
            api_key,
            timeout_ms,
        })
    } else {
        None
    };
    // Seal BEFORE the row is touched — a broken box must not leave a
    // half-written config behind.
    let sealed: Option<Option<String>> = match legacy_patch.as_ref().and_then(|p| p.api_key.clone())
    {
        Some(Some(plaintext)) => {
            let sb = match state.secretbox().await {
                Ok(sb) => sb,
                Err(e) => return Ok(talaria_error::internal("[admin] secretbox failed", e)),
            };
            match sb.seal(&plaintext) {
                Ok(c) => Some(Some(c)),
                Err(e) => return Ok(talaria_error::internal("[admin] seal failed", e)),
            }
        }
        Some(None) => Some(None),
        None => None,
    };
    let key_changed = sealed.is_some();
    // Does the v1 body change what the picked host IS — its URL, wire or
    // key? (A provider switch's nulls leave each host's own as it was.)
    let edits_host = legacy_patch.as_ref().is_some_and(|p| {
        let set = |f: &Option<Option<String>>| {
            f.as_ref()
                .is_some_and(|v| v.is_some() || p.provider.is_none())
        };
        p.api_key.is_some() || set(&p.url) || set(&p.wire)
    });
    let endpoint_ids: Vec<String> =
        talaria_api_facades::gateway::registry::list_endpoints(&state.pg)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.id)
            .collect();
    let written = decide::update_state(&state.pg, |s| {
        if let Some(p) = pick {
            if let Some(p) = &p {
                check_pick(s, p, &endpoint_ids)?;
            }
            s.pick = p;
        }
        match legacy_patch {
            Some(patch) => decide::config::apply_legacy_patch(s, patch, sealed)?,
            None => {
                if let Some(t) = timeout_ms {
                    s.timeout_ms = t;
                }
            }
        }
        Ok(())
    })
    .await;
    let s = match written {
        Ok(((), s)) => s,
        Err(UpdateError::Refused(msg)) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        Err(UpdateError::Db(e)) => {
            return Ok(talaria_error::internal(
                "[admin] decide config write failed",
                e,
            ));
        }
    };
    // What was read from the picked host as it was — its catalog and kept
    // Test results — is not its answer now, as on the hosts route's PUT.
    if edits_host
        && let Some(host) = s.pick.as_ref().map(|p| p.host.clone())
        && host != BUILTIN_HOST
    {
        decide::catalog::forget_host(&state.pg, &host).await;
        decide::probe::forget_host(&state.pg, &host).await;
    }

    // The audit carries the shape, never the secret.
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "settings.decide",
            target_type: "settings",
            target_id: Some("decide"),
            target_label: None,
            before: None,
            after: Some(json!({
                "use": s.pick,
                "timeoutMs": s.timeout_ms,
                "keyChanged": key_changed,
            })),
        },
    )
    .await;

    let eps = endpoints(&state, &s).await;
    Ok(Json(json!({
        "use": s.pick,
        "timeoutMs": s.timeout_ms,
        "configured": configured(&s, &eps),
        "config": legacy_config(&s, &eps),
    }))
    .into_response())
}

/// THE V1 `models` ANSWER — the picked host's catalog as the panel reads it,
/// `{ok, models: [{name, description?, released?}]}`, or why there is none.
/// A pick on Your language models lists the endpoint it resolves to, spelled
/// `endpoint:model` as the v1 field wants it.
async fn legacy_models(
    state: &AppState,
    http: &talaria_api_facades::retrieval::HttpFetch,
    s: &DecideState,
    eps: &Endpoints,
) -> Value {
    let Some(pick) = &s.pick else {
        return json!({"ok": false, "kind": NoAnswer::NotConfigured.kind(), "reason": NoAnswer::NotConfigured.sentence()});
    };
    if pick.host == BUILTIN_HOST {
        return legacy_builtin_models(pick, eps);
    }
    let listed = decide::catalog::host_models(state, http, s, &pick.host, false).await;
    if let Some(reason) = legacy_catalog_refusal(&listed) {
        return json!({"ok": false, "kind": "unreadable", "reason": reason});
    }
    let names: Vec<Value> = listed["models"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    let mut m = serde_json::Map::new();
                    m.insert("name".into(), r["id"].clone());
                    for k in ["description", "released"] {
                        if let Some(v) = r.get(k) {
                            m.insert(k.into(), v.clone());
                        }
                    }
                    Value::Object(m)
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"ok": true, "models": names})
}

/// THE V1 `models` ANSWER FOR A PICK ON YOUR LANGUAGE MODELS, pure: the
/// models of the endpoint the pick resolves to, spelled `endpoint:model` as
/// the v1 field wants them — or, as v1 answered, why there are none: a pick
/// naming no model is not configured, and one whose endpoint is gone or does
/// not resolve says so ("No registered endpoint matches …"). An empty list
/// read as a detection would tell the panel every model is refused.
fn legacy_builtin_models(pick: &Pick, eps: &Endpoints) -> Value {
    let model = pick.model.as_deref().filter(|m| !m.trim().is_empty());
    let ep = match (&pick.endpoint, model) {
        (Some(id), _) => eps
            .by_id(id)
            .ok_or_else(|| NoAnswer::Unusable(decide::hosts::ENDPOINT_GONE.into())),
        (None, Some(m)) => decide::hosts::legacy_endpoint(&eps.list, m).map(|(e, _)| e),
        (None, None) => Err(NoAnswer::NotConfigured),
    };
    match ep {
        Ok(e) => json!({
            "ok": true,
            "models": e
                .models
                .iter()
                .map(|m| json!({"name": format!("{}:{m}", e.name)}))
                .collect::<Vec<_>>(),
        }),
        Err(e) => json!({"ok": false, "kind": e.kind(), "reason": e.sentence()}),
    }
}

/// WHEN THE V1 `models` ANSWER IS A REFUSAL: anything but a clean live read.
/// The panel reads `ok: true` as "this endpoint accepts these models" and
/// warns that a configured model outside them will be refused — so the
/// preset's documented ids, or a kept list beside the host's refusal, are
/// not a detection. The host's own words (the cached note) are the reason,
/// as v1 said them.
fn legacy_catalog_refusal(listed: &Value) -> Option<String> {
    let note = listed["note"].as_str().filter(|n| !n.is_empty());
    let live = listed["source"].as_str() == Some("live");
    let empty = listed["models"].as_array().is_none_or(|a| a.is_empty());
    (note.is_some() || !live || empty).then(|| {
        note.unwrap_or("The endpoint did not list its models.")
            .to_string()
    })
}

/// The probe question. Deliberately one a PERSON can check at a glance: the
/// state says the deploy is broken and nobody can ship, and the question asks
/// whether that is urgent. A provider answering near 1 is wired up correctly;
/// one answering near 0 is answering a different question than we think we are
/// asking, which is exactly the misconfiguration a 200 would otherwise hide.
fn probe() -> (serde_json::Value, Question) {
    (
        json!({
            "report": "The production deploy is failing and nobody on the team can ship.",
        }),
        Question::noul_meaning(
            "Does the report below describe something urgent?",
            "work is blocked or something is broken right now",
            "it can wait until later",
        ),
    )
}

pub async fn post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let action = match optional_enum_member(obj, "action", &["test", "models", "rows"]) {
        Ok(v) => v.unwrap_or_else(|| "test".to_string()),
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };

    // READ THE LEDGER WHATEVER THE CONFIG SAYS. An operator who turned the
    // provider off after a bad week is exactly the person who needs to read
    // why — gating this on `configured` would hide the evidence behind the
    // switch the evidence is about.
    if action == "rows" {
        let site = match talaria_body::string_member(obj, "site", 1, 80) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        if sites::def_of(&site).is_none() {
            return Ok(house_error(
                StatusCode::BAD_REQUEST,
                &format!("\"{site}\" is not a decision site"),
            ));
        }
        let limit = match optional_number_member(obj, "limit", NumKind::Int, 1.0, 200.0) {
            Ok(v) => v.unwrap_or(25.0),
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        return Ok(Json(json!({
            "ok": true,
            "site": site,
            "rows": shadow::site_rows(&state.pg, &site, limit as i64).await,
        }))
        .into_response());
    }

    let s = decide::get_state(&state.pg).await;
    let eps = endpoints(&state, &s).await;
    let http = talaria_api_facades::retrieval::real_http();

    // The catalog read is not audited: it names no model, changes nothing, and
    // an admin pressing it twice is how they check whether a key works. It
    // needs a host, not a finished pick — the list is how a model gets chosen.
    if action == "models" {
        return Ok(Json(legacy_models(&state, &http, &s, &eps).await).into_response());
    }

    if !ready(&s, &eps) {
        // Not a 400: the body was fine, the instance is not configured, and
        // the panel wants to say so in its own words rather than render an
        // error envelope.
        let why = pick_status(&s, &eps)["reason"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| NoAnswer::NotConfigured.sentence());
        return Ok(Json(json!({
            "ok": false,
            "kind": NoAnswer::NotConfigured.kind(),
            "reason": why,
        }))
        .into_response());
    }

    let (subject, question) = probe();
    let ask = decide::Ask::new(subject).q("q", question);
    // A 2xx that carried no answer for the one id we asked under is the
    // `Unreadable` case — the same thing a wire not recognizing the body is.
    let answered = decide::try_decide(&state, &http, &ask)
        .await
        .and_then(|mut m| m.remove("q").ok_or(NoAnswer::Unreadable));

    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "settings.decide.test",
            target_type: "settings",
            target_id: Some("decide"),
            target_label: None,
            before: None,
            after: Some(json!({ "answered": answered.is_ok() })),
        },
    )
    .await;

    Ok(Json(match answered {
        Ok(j) => json!({
            "ok": true,
            "provider": j.provider,
            "model": j.model,
            // The probability for the probe's own question — near 1 is the
            // right answer, and the panel says so beside it.
            "probability": j.answer.probability(),
            "certainty": j.certainty(),
            // THE FIELD AN OPERATOR MOST NEEDS TO SEE. A `false` here means
            // the port works and every confidence-gated call site will still
            // fall back, because there is no real number behind the answer.
            "calibrated": j.calibrated,
            "latencyMs": j.latency_ms,
        }),
        // THE PROVIDER'S OWN WORDS, not ours. `kind` is the stable tag so the
        // panel can style a refusal differently from an unreachable host
        // without matching on prose.
        Err(e) => json!({
            "ok": false,
            "kind": e.kind(),
            "reason": e.sentence(),
        }),
    })
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_question_is_a_noul_whose_right_answer_a_person_can_check() {
        let (subject, question) = probe();
        assert_eq!(question.primitive(), "noul");
        // Both halves must carry meaning: the chat wire builds its YES/NO menu
        // out of `yes_no`, so a probe without one would be testing a different
        // prompt than production sends.
        let Question::Noul { yes_no, .. } = question else {
            panic!("the probe is a noul");
        };
        let (yes, no) = yes_no.expect("the probe spells out yes and no");
        assert!(yes.contains("blocked"), "{yes}");
        assert!(!no.is_empty());
        assert!(
            subject["report"]
                .as_str()
                .expect("a report")
                .contains("failing"),
            "the state has to actually describe the thing being judged"
        );
    }

    #[test]
    fn a_refusal_carries_the_providers_own_words_and_a_tag_the_panel_can_branch_on() {
        // The sentence a person reads has to be the ENDPOINT'S. This is the
        // literal case that produced the fix: `model` was `jev`, TypeSafe
        // answered 400 with `Unknown model: jev`, and the panel said nothing
        // about it.
        let refused = NoAnswer::Refused {
            status: 400,
            message: "Unknown model: jev".into(),
        };
        assert_eq!(refused.kind(), "refused");
        let sentence = refused.sentence();
        assert!(sentence.contains("Unknown model: jev"), "{sentence}");
        assert!(
            sentence.contains("400"),
            "the status is context: {sentence}"
        );

        // And every kind is a distinct tag — the panel styles an unreachable
        // host differently from a refusal, and matching on prose would break
        // the moment a sentence is reworded.
        let kinds = [
            NoAnswer::NotConfigured.kind(),
            NoAnswer::Unusable("x".into()).kind(),
            NoAnswer::Unreachable("x".into()).kind(),
            refused.kind(),
            NoAnswer::Declined(String::new()).kind(),
            NoAnswer::Unreadable.kind(),
        ];
        let mut sorted = kinds.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), kinds.len(), "two kinds share a tag");
        for k in kinds {
            assert!(!k.is_empty());
        }
        // The not-configured sentence is the one the route sends before it
        // ever dispatches, so it must stand on its own.
        assert!(
            NoAnswer::NotConfigured
                .sentence()
                .contains("No decision model"),
        );
    }

    #[test]
    fn the_census_covers_every_site_the_panel_can_switch_and_names_where_the_others_live() {
        // The panel renders a checkbox for a site it can switch and a sentence
        // for one it cannot. A site that is neither would render a dead
        // control, so every entry must answer the question one way.
        let mut switchable = 0;
        for s in sites::DECIDE_SITES {
            match s.switch_lives_at {
                None => switchable += 1,
                Some(w) => assert!(
                    !w.trim().is_empty(),
                    "{} says its switch is elsewhere without saying where",
                    s.id
                ),
            }
        }
        assert!(
            switchable >= 3,
            "the panel owns at least the three wired sites"
        );
        // And `set_site` refuses the ones it does not own rather than writing a
        // second switch beside the real one.
        for s in sites::DECIDE_SITES
            .iter()
            .filter(|s| s.switch_lives_at.is_some())
        {
            assert!(
                sites::def_of(s.id).is_some_and(|d| d.switch_lives_at.is_some()),
                "{} must stay refused by set_site",
                s.id
            );
        }
    }

    #[test]
    fn every_provider_id_is_offered_to_the_put_so_the_panel_cannot_send_an_unsettable_one() {
        assert_eq!(LEGACY_IDS[0], "off", "the off switch is the first option");
        for p in providers_public() {
            assert!(
                LEGACY_IDS.contains(&p.id),
                "{} is shown but not settable",
                p.id
            );
        }
    }

    #[test]
    fn the_v1_models_answer_is_a_detection_only_when_the_host_listed_its_models() {
        let live = json!({"models": [{"id": "jev-latest"}], "source": "live", "fetchedAt": 1});
        assert_eq!(legacy_catalog_refusal(&live), None);
        // The documented ids when the read failed: the host's words, not a
        // list the panel would warn against.
        let documented = json!({"models": [{"id": "jev-latest"}, {"id": "jev-preview"}],
            "source": "documented", "note": "403: Must supply an API key!"});
        assert_eq!(
            legacy_catalog_refusal(&documented).as_deref(),
            Some("403: Must supply an API key!")
        );
        // The last good list kept beside a refusal: the refusal.
        let kept = json!({"models": [{"id": "m"}], "source": "live", "note": "the host timed out"});
        assert_eq!(
            legacy_catalog_refusal(&kept).as_deref(),
            Some("the host timed out")
        );
        // Nothing listed at all.
        assert_eq!(
            legacy_catalog_refusal(&json!({"models": [], "source": "live"})).as_deref(),
            Some("The endpoint did not list its models.")
        );
        assert!(legacy_catalog_refusal(&json!({"models": [], "source": null})).is_some());
    }

    #[test]
    fn the_v1_models_answer_on_your_language_models_says_why_when_nothing_resolves() {
        let ep = decide::hosts::Endpoints {
            list: vec![talaria_api_facades::gateway::registry::LlmEndpoint {
                id: "0b4f3c1e-0000-4000-8000-000000000001".into(),
                name: "ollama".into(),
                provider: "custom".into(),
                base_url: Some("http://o:11434/v1".into()),
                class: "local".into(),
                api_key_env: None,
                context_length: None,
                models: vec!["llama3:8b".into()],
                price_in_per_mtok: None,
                price_out_per_mtok: None,
                model_prices: Value::Null,
                auto_prices: Value::Null,
                request_defaults: Value::Null,
                model_efforts: Value::Null,
            }],
            lending: Default::default(),
        };
        let pick = |endpoint: Option<&str>, model: Option<&str>| Pick {
            host: BUILTIN_HOST.into(),
            endpoint: endpoint.map(String::from),
            model: model.map(String::from),
        };
        let listed = json!({"ok": true, "models": [{"name": "ollama:llama3:8b"}]});
        // The legacy form and the endpoint form, resolved: the endpoint's ids.
        assert_eq!(
            legacy_builtin_models(&pick(None, Some("ollama:llama3:8b")), &ep),
            listed
        );
        assert_eq!(
            legacy_builtin_models(
                &pick(Some("0b4f3c1e-0000-4000-8000-000000000001"), None),
                &ep
            ),
            listed
        );
        // Unresolvable, gone, or nothing named: a refusal with v1's words,
        // never an empty list read as a detection.
        let unresolved = legacy_builtin_models(&pick(None, Some("gone:judge")), &ep);
        assert_eq!(unresolved["ok"], json!(false));
        assert!(
            unresolved["reason"]
                .as_str()
                .is_some_and(|r| r.contains("No registered endpoint matches \"gone\"")),
            "{unresolved}"
        );
        let gone = legacy_builtin_models(
            &pick(Some("0b4f3c1e-0000-4000-8000-00000000dead"), None),
            &ep,
        );
        assert_eq!(gone["reason"], json!(decide::hosts::ENDPOINT_GONE));
        let none = legacy_builtin_models(&pick(None, None), &ep);
        assert_eq!(none["kind"], json!(NoAnswer::NotConfigured.kind()));
    }

    #[test]
    fn the_v1_configured_follows_v1s_rule_so_test_can_say_why() {
        let eps = Endpoints {
            list: Vec::new(),
            lending: Default::default(),
        };
        let mut s = DecideState::default();
        assert!(!configured(&s, &eps), "off");
        // A v1 gateway pick naming an endpoint nobody has: configured (Test
        // then says "No registered endpoint matches …"), though not ready.
        s.pick = Some(Pick {
            host: BUILTIN_HOST.into(),
            endpoint: None,
            model: Some("gone:judge".into()),
        });
        assert!(configured(&s, &eps));
        assert!(!ready(&s, &eps));
        s.pick.as_mut().unwrap().model = Some(" ".into());
        assert!(!configured(&s, &eps), "no model named");
        // Any other host: readiness — a TypeSafe pick with no key is not.
        let mut s = state_with(&[("typesafe", "typesafe")]);
        s.pick = Some(Pick {
            host: "typesafe".into(),
            endpoint: None,
            model: Some("jev-latest".into()),
        });
        assert!(!configured(&s, &eps));
        s.keys.insert("typesafe".into(), "seal".into());
        assert!(configured(&s, &eps));
    }

    fn state_with(hosts: &[(&str, &str)]) -> DecideState {
        let mut s = DecideState::default();
        for (id, preset) in hosts {
            s.hosts.insert(
                id.to_string(),
                decide::Host {
                    preset: preset.to_string(),
                    label: id.to_string(),
                    ..Default::default()
                },
            );
        }
        s
    }

    #[test]
    fn a_pick_that_names_nothing_is_a_sentence_and_one_that_names_something_passes() {
        let s = state_with(&[("typesafe", "typesafe")]);
        let eps = vec!["0b4f3c1e-0000-4000-8000-000000000001".to_string()];
        let pick = |host: &str, endpoint: Option<&str>| Pick {
            host: host.into(),
            endpoint: endpoint.map(String::from),
            model: Some("m".into()),
        };
        assert_eq!(check_pick(&s, &pick("typesafe", None), &eps), Ok(()));
        assert_eq!(check_pick(&s, &pick(BUILTIN_HOST, None), &eps), Ok(()));
        assert_eq!(
            check_pick(&s, &pick(BUILTIN_HOST, Some(&eps[0])), &eps),
            Ok(())
        );
        let no_host = check_pick(&s, &pick("lab", None), &eps).unwrap_err();
        assert!(
            no_host.contains("No decision host is called \"lab\""),
            "{no_host}"
        );
        let no_ep = check_pick(
            &s,
            &pick(BUILTIN_HOST, Some("0b4f3c1e-0000-4000-8000-0000000000ff")),
            &eps,
        )
        .unwrap_err();
        assert!(no_ep.contains("No Language-models endpoint"), "{no_ep}");
        assert!(check_pick(&s, &pick("typesafe", Some(&eps[0])), &eps).is_err());
    }

    #[test]
    fn the_put_reads_use_as_a_pick_or_null_and_refuses_anything_else() {
        assert_eq!(parse_use(&json!(null)), Ok(None));
        assert_eq!(
            parse_use(
                &json!({"host": "providers", "endpoint": "0B4F3C1E-0000-4000-8000-000000000001", "model": " llama3:8b "})
            ),
            Ok(Some(Pick {
                host: "providers".into(),
                endpoint: Some("0b4f3c1e-0000-4000-8000-000000000001".into()),
                model: Some("llama3:8b".into()),
            }))
        );
        assert!(parse_use(&json!("typesafe")).is_err());
        assert!(
            parse_use(&json!({"model": "m"})).is_err(),
            "a host is required"
        );
        assert!(parse_use(&json!({"host": "t", "endpoint": "not-a-uuid"})).is_err());
        assert!(parse_use(&json!({"host": "t", "model": 7})).is_err());
    }
}
