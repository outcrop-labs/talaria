// /api/mcp/library/repo.
// POST → admin: read a repository link and answer the shelf entry that
// installs it (`talaria_mcp_source`). `url` is a repository (or a folder in
// one — `…/tree/<ref>/<folder>`), as a browser, a README or `owner/repo`
// spells it; `ref` a branch, tag or commit that wins over one the link
// names. The repository is fetched at that ref — through the registered git
// host's read login when it is private — and asked how it runs: its
// server.json, else an npm or PyPI package that points back to it, else its
// Dockerfile, else a Node or Python container built from source. Answers
// `{repo: {url, ref, sha, path, how, notes}, entry}`: `entry` is the
// library's own server shape, installed through POST /api/mcp/servers like
// any marketplace entry (a built image carries `package.build`). Nothing is
// stored and nothing runs; a 400 is the reason in git's or the repository's
// own words.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use talaria_api_facades::mcp::source::{LiveRegistries, PlatformCredentials, resolve};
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
    Ok(Json(json!({
        "repo": {
            "url": found.link.src.url,
            "ref": found.link.git_ref,
            "sha": found.sha,
            "path": found.link.path,
            "how": found.how.as_str(),
            "notes": found.notes,
        },
        "entry": found.entry,
    }))
    .into_response())
}
