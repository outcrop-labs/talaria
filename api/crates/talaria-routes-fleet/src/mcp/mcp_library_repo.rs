// /api/mcp/library/repo.
// POST → admin: read a repository link and answer the shelf entry that
// installs it (`talaria_mcp_source`). `url` is a repository (or a folder in
// one — `…/tree/<ref>/<folder>`), as a browser, a README or `owner/repo`
// spells it; `ref` a branch, tag or commit that wins over one the link
// names. The repository is fetched at that ref — through the registered git
// host's read login when it is private — and asked how it runs: its
// server.json, else an npm or PyPI package that points back to it, else its
// Dockerfile, else a Node or Python container built from source. Answers
// `{repo: {url, ref, sha, path, how, notes, exposes}, entry, alternatives,
// installed}`: `entry` is the library's own server shape, installed through
// POST /api/mcp/servers like any marketplace entry (a built image carries
// `package.build`, every package its `package.source`), with `verified:
// false` only when it is a registry package nothing ties to the repository;
// `alternatives` are other ways to run it the dialog may offer, each with
// its warning; `installed` is the server already installed from this
// repository and folder, if any, so the dialog offers its update instead.
// Nothing runs; the read is audited (it may spend the registered git host's
// login); a 400 is the reason in git's or the repository's own words.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use talaria_api_facades::mcp::source::{LiveRegistries, PlatformCredentials, resolve};
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{optional_max_string_member, parse, trimmed_string_member};
use talaria_error::{house_error, object_or_400};
use talaria_session::{actor_of, require_admin};
use talaria_state::AppState;

pub async fn post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let url = match trimmed_string_member(obj, "url", 1, 500) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let git_ref = match optional_max_string_member(obj, "ref", 200) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let sb = match state.secretbox().await {
        Ok(sb) => sb,
        Err(e) => {
            return Ok(house_error(
                StatusCode::BAD_REQUEST,
                &format!("secretbox unavailable: {e}"),
            ));
        }
    };
    let actor = actor_of(&user);
    let creds = PlatformCredentials {
        pg: &state.pg,
        sb: &sb,
        actor: &actor,
    };
    let found = match resolve(&creds, &LiveRegistries, &url, git_ref.as_deref()).await {
        Ok(f) => f,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor,
            action: "mcp.repo_read",
            target_type: "mcp-repository",
            target_id: None,
            target_label: Some(&found.link.src.url),
            before: None,
            after: Some(json!({
                "ref": found.link.git_ref,
                "path": found.link.path,
                "sha": found.sha,
                "how": found.how.as_str(),
            })),
        },
    )
    .await;
    let installed = installed_from(
        &state.pg,
        &found.source.url,
        &found.link.src.url,
        &found.link.path,
    )
    .await;
    let mut entry = serde_json::to_value(&found.entry).unwrap_or(Value::Null);
    if !found.verified
        && let Some(e) = entry.as_object_mut()
    {
        e.insert("verified".into(), Value::Bool(false));
    }
    let alternatives: Vec<Value> = found
        .alternatives
        .iter()
        .map(|a| {
            json!({
                "how": a.how.as_str(),
                "label": a.label,
                "warning": a.warning,
                "entry": a.entry,
            })
        })
        .collect();
    Ok(Json(json!({
        "repo": {
            "url": found.link.src.url,
            "ref": found.link.git_ref,
            "sha": found.sha,
            "path": found.link.path,
            "how": found.how.as_str(),
            "notes": found.notes,
            "exposes": found.exposes,
        },
        "entry": entry,
        "alternatives": alternatives,
        "installed": installed,
    }))
    .into_response())
}

/// The package server already installed from this repository and folder —
/// its recorded source, or the recipe of a build from before sources were
/// recorded — as `{id, name, label, current}`, or null.
async fn installed_from(pg: &PgPool, source_url: &str, build_url: &str, path: &str) -> Value {
    let row: Option<(String, String, String, Option<Value>)> = sqlx::query_as(
        "select id::text, name, label, package from mcp_servers \
          where package is not null and ( \
            (package->'source'->>'url' = $1 and coalesce(package->'source'->>'path', '') = $2) \
            or (package->'build'->>'url' = $3 and coalesce(package->'build'->>'path', '') = $2)) \
          order by created_at limit 1",
    )
    .bind(source_url)
    .bind(path)
    .bind(build_url)
    .fetch_optional(pg)
    .await
    .unwrap_or_else(|e| {
        tracing::warn!("[mcp] installed-from read failed: {e}");
        None
    });
    match row {
        Some((id, name, label, package)) => json!({
            "id": id,
            "name": name,
            "label": label,
            "current": package
                .as_ref()
                .map(talaria_api_facades::mcp::upkeep::package_label),
        }),
        None => Value::Null,
    }
}
