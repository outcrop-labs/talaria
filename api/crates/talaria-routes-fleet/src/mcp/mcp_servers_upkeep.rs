// /api/mcp/servers/{id}/update, …/update/check, …/update/preview,
// …/rebuild, …/rollback — keeping an installed package server current
// (talaria-mcp `upkeep`).
//
// Admin only, like the install: a package is third-party code run on this
// deployment, and what it runs next is an admin's call too.
//
//   POST …/update/check    → 200 {upkeep}: ask the source now, keep the answer
//   POST …/update/preview  {ref?} → 200 {from, to, upToDate, compareUrl, how,
//                           howChanged, notes, needsEnv, tracks}; nothing runs
//   POST …/update          {ref?, env?} → 202 {upkeep}: the run starts
//   POST …/rebuild         → 202 {upkeep}
//   POST …/rollback        → 202 {upkeep}
//
// A run is the api's own, in the row (`upkeep.run`): the answer is its
// claim, the card follows its phases, and a bell notice says how it ended.
// 409 when a run is already in flight on the server.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use talaria_api_facades::mcp::registry::{McpServer, get_mcp_server};
use talaria_api_facades::mcp::upkeep::{self, Actor, RunKind, RunRequest, StartError};
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{optional_max_string_member, parse, record_msg, string_msg, zod_type_name};
use talaria_error::{house_error, internal, object_or_400};
use talaria_session::{SessionUser, actor_of, require_admin, secretbox_or_500};
use talaria_state::AppState;

/// The package server `id` names (by id or name), or the answer that says
/// why not.
async fn package_server(state: &AppState, id: &str) -> Result<McpServer, Response> {
    match get_mcp_server(&state.pg, id).await {
        Ok(Some(s)) if s.is_package() => Ok(s),
        Ok(Some(_)) => Err(house_error(
            StatusCode::BAD_REQUEST,
            "this is not a package server; a hosted server updates itself",
        )),
        Ok(None) => Err(house_error(StatusCode::NOT_FOUND, "not found")),
        Err(e) => Err(internal("[mcp] server read failed", e)),
    }
}

/// The body as an object; an empty body reads as `{}`. The Err is the
/// response to send (as `object_or_400`'s is).
#[allow(clippy::result_large_err)]
fn body_object(parsed: &Value) -> Result<Map<String, Value>, Response> {
    if parsed.is_null() {
        return Ok(Map::new());
    }
    object_or_400(parsed).cloned()
}

/// `ref`: a branch, tag or commit to follow from now on (trimmed; empty =
/// none).
fn ref_member(obj: &Map<String, Value>) -> Result<Option<String>, String> {
    Ok(optional_max_string_member(obj, "ref", 200)?
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty()))
}

/// `env`: credentials the new version asks for — `{NAME: "value"}`, at most
/// 32, values up to 2000. Sealed with the rest before it starts.
fn env_member(obj: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let Some(v) = obj.get("env") else {
        return Ok(Map::new());
    };
    let Value::Object(m) = v else {
        return Err(record_msg(zod_type_name(v)));
    };
    if m.len() > 32 {
        return Err("Too big: expected record to have <=32 entries".into());
    }
    for (name, value) in m {
        if !upkeep::env_name_ok(name) {
            return Err(format!(
                "\"{name}\" is not an environment variable name (letters, digits and _, not starting with a digit)"
            ));
        }
        let Some(s) = value.as_str() else {
            return Err(string_msg(zod_type_name(value)));
        };
        if talaria_body::utf16_len(s) > 2000 {
            return Err(talaria_body::too_big_msg(2000));
        }
    }
    Ok(m.clone())
}

fn start_refusal(e: StartError) -> Response {
    match e {
        StartError::NotFound => house_error(StatusCode::NOT_FOUND, "not found"),
        StartError::Busy => house_error(StatusCode::CONFLICT, &StartError::Busy.message()),
        StartError::Refused(m) => house_error(StatusCode::BAD_REQUEST, &m),
        StartError::Failed(m) => internal("[mcp] upkeep run did not start", m),
    }
}

/// The audit row a run's request writes — what it ran, what was asked for,
/// and the credential NAMES added (never a value).
async fn audit_run(
    state: &AppState,
    user: &SessionUser,
    server: &McpServer,
    action: &str,
    after: Value,
) {
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(user),
            action,
            target_type: "mcp-server",
            target_id: Some(&server.id),
            target_label: Some(&server.name),
            before: Some(json!({
                "runs": upkeep::package_label(server.package.as_ref().unwrap_or(&Value::Null)),
            })),
            after: Some(after),
        },
    )
    .await;
}

fn actor(user: &SessionUser) -> Actor {
    Actor {
        label: actor_of(user),
        user_id: Some(user.id.clone()),
    }
}

pub async fn check(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let _user = require_admin(&state, &headers).await?;
    let server = package_server(&state, &id).await?;
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;
    match upkeep::check(&state.pg, &sb, &server.id).await {
        Ok(doc) => Ok(Json(json!({ "upkeep": upkeep::upkeep_wire(Some(&doc)) })).into_response()),
        Err(e) => Ok(internal("[mcp] update check failed", e)),
    }
}

pub async fn preview(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let server = package_server(&state, &id).await?;
    let obj = body_object(&parse(&body))?;
    let git_ref = match ref_member(&obj) {
        Ok(r) => r,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;
    match upkeep::preview(
        &state.pg,
        &sb,
        &server,
        git_ref.as_deref(),
        &actor_of(&user),
    )
    .await
    {
        Ok(answer) => Ok(Json(answer).into_response()),
        Err(msg) => Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    }
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let server = package_server(&state, &id).await?;
    let obj = body_object(&parse(&body))?;
    let git_ref = match ref_member(&obj) {
        Ok(r) => r,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let env = match env_member(&obj) {
        Ok(e) => e,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;
    let env_names: Vec<String> = env.keys().cloned().collect();
    let req = RunRequest {
        git_ref: git_ref.clone(),
        env,
    };
    match upkeep::start(
        &state.pg,
        &sb,
        &server.id,
        RunKind::Update,
        req,
        actor(&user),
    )
    .await
    {
        Ok(wire) => {
            audit_run(
                &state,
                &user,
                &server,
                "mcp.package_update",
                json!({ "to": wire.pointer("/run/target"), "ref": git_ref, "envSet": env_names }),
            )
            .await;
            Ok((StatusCode::ACCEPTED, Json(json!({ "upkeep": wire }))).into_response())
        }
        Err(e) => Ok(start_refusal(e)),
    }
}

pub async fn rebuild(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let server = package_server(&state, &id).await?;
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;
    match upkeep::start(
        &state.pg,
        &sb,
        &server.id,
        RunKind::Rebuild,
        RunRequest::default(),
        actor(&user),
    )
    .await
    {
        Ok(wire) => {
            audit_run(&state, &user, &server, "mcp.package_rebuild", json!({})).await;
            Ok((StatusCode::ACCEPTED, Json(json!({ "upkeep": wire }))).into_response())
        }
        Err(e) => Ok(start_refusal(e)),
    }
}

pub async fn rollback(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let server = package_server(&state, &id).await?;
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;
    match upkeep::start(
        &state.pg,
        &sb,
        &server.id,
        RunKind::Rollback,
        RunRequest::default(),
        actor(&user),
    )
    .await
    {
        Ok(wire) => {
            audit_run(
                &state,
                &user,
                &server,
                "mcp.package_rollback",
                json!({ "to": wire.pointer("/run/target") }),
            )
            .await;
            Ok((StatusCode::ACCEPTED, Json(json!({ "upkeep": wire }))).into_response())
        }
        Err(e) => Ok(start_refusal(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_versions_credentials_are_named_like_env_and_bounded() {
        let ok = json!({ "env": { "GITHUB_TOKEN": "x" } });
        assert_eq!(env_member(ok.as_object().unwrap()).unwrap().len(), 1);
        let empty = json!({});
        assert!(env_member(empty.as_object().unwrap()).unwrap().is_empty());
        for bad in [
            json!({ "env": { "1X": "x" } }),
            json!({ "env": { "A": 7 } }),
            json!({ "env": { "A": null } }),
            json!({ "env": ["A"] }),
            json!({ "env": { "A": "v".repeat(2001) } }),
        ] {
            assert!(env_member(bad.as_object().unwrap()).is_err(), "{bad}");
        }
        let r = json!({ "ref": "  v2.0.0 " });
        assert_eq!(
            ref_member(r.as_object().unwrap()).unwrap().as_deref(),
            Some("v2.0.0")
        );
        let blank = json!({ "ref": "  " });
        assert_eq!(ref_member(blank.as_object().unwrap()).unwrap(), None);
        assert!(body_object(&Value::Null).unwrap().is_empty());
    }
}
