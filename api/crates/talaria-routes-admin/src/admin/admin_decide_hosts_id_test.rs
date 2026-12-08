// /api/admin/decide/hosts/{id}/test. POST { model?, endpoint? } → ask one
// host the fixed probe questions, one per primitive its wire serves (a duplicate
// charge someone wants refunded today: does it ask for money back, which team
// takes it, how upset is the writer), answering {ok, model, latencyMs,
// outcomes: {noul?, choice?, score?}, refusal?: {kind, status?, message}} — a
// refusal in the host's own words, quoted with any key struck. An answered
// outcome's latencyMs is the time of the request that answered it, and its
// fanned how many answers that one request gave (a chat host asks one per
// request; a System One host all three in one). Each request the Test makes is
// booked in the token ledger as a Test (Observability › Cost, Decisions),
// counted against no budget. On the built-in
// host (`providers`) `model` is required: with `endpoint`, the Language-models
// endpoint and its model, whole; without one, a pick saved before hosts
// (`endpoint:model` or a bare id), resolved as a decision call resolves it.
// Elsewhere `endpoint` is refused. The Test is the SERVER'S:
// it runs as its own task and is kept under `decide_probe` (running first,
// then the result), so a refresh or a dropped connection does not cancel it
// and GET /api/admin/decide shows it — `interrupted` if the api restarted
// under it. An id that is not a host's slug, or names no host, is a 404.
// Admins only.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use talaria_api_facades::decide::{self, BUILTIN_HOST, Pick};
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{optional_uuid_member, parse, present_nullable_max_string_member};
use talaria_error::{house_error, object_or_400};
use talaria_session::{actor_of, require_admin};
use talaria_state::AppState;

use super::admin_decide_hosts::{path_host, trimmed};

/// A 400 with this route's own sentence.
fn bad(msg: &str) -> Response {
    house_error(StatusCode::BAD_REQUEST, msg)
}

pub async fn post(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let Some(id) = path_host(&id).map(String::from) else {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    };
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let model = match present_nullable_max_string_member(obj, "model", 200).map(trimmed) {
        Ok(v) => v.flatten(),
        Err(msg) => return Ok(bad(&msg)),
    };
    let endpoint = match optional_uuid_member(obj, "endpoint") {
        Ok(v) => v.map(|e| e.to_ascii_lowercase()),
        Err(msg) => return Ok(bad(&msg)),
    };
    let s = decide::get_state(&state.pg).await;
    if id != BUILTIN_HOST && !s.hosts.contains_key(&id) {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    }
    // A PICK SAVED BEFORE HOSTS names no endpoint: a v1 gateway row upgrades
    // to `{host: providers, model: "endpoint:model"}`, the decision call
    // resolves it, and so does its Test (`probe::run` → `target`), under the
    // key the tab looks it up by.
    if id == BUILTIN_HOST && model.is_none() {
        return Ok(bad("Name the model (model) to test."));
    }
    if id != BUILTIN_HOST && endpoint.is_some() {
        return Ok(bad(
            "Only a model on Your language models names an endpoint.",
        ));
    }
    let pick = Pick {
        host: id.clone(),
        endpoint,
        model,
    };
    let key = decide::probe::probe_key(&pick);
    decide::probe::mark_running(&state.pg, &key, decide::probe::budget_ms(&s)).await;
    let started = talaria_api_facades::gateway::params::now_ms();
    let actor = actor_of(&user);
    // THE TASK OWNS THE TEST. This handler only waits for it: a client that
    // goes away drops the wait, and the task still writes its result.
    let task = {
        let state = state.clone();
        tokio::spawn(async move {
            let http = talaria_api_facades::retrieval::real_http();
            let result = decide::probe::run(&state, &http, &s, &pick).await;
            decide::probe::finish(&state.pg, &key, started, &result).await;
            log_audit(
                &state.pg,
                AuditEntry {
                    actor: &actor,
                    action: "settings.decide.test",
                    target_type: "settings",
                    target_id: Some(&pick.host),
                    target_label: pick.model.as_deref(),
                    before: None,
                    after: Some(json!({
                        "host": pick.host,
                        "endpoint": pick.endpoint,
                        "model": pick.model,
                        "answered": result["ok"],
                    })),
                },
            )
            .await;
            result
        })
    };
    match task.await {
        Ok(result) => Ok(Json(result).into_response()),
        Err(e) => Ok(talaria_error::internal(
            "[admin] decide test task failed",
            e,
        )),
    }
}
