// /api/admin/decide/hosts/{id}/models. GET ?refresh=1 → one host's decision
// models: {models: [{id, name?, description?, released?, route?, facts}],
// source ("live", "documented" or "endpoints"), fetchedAt, note?, caveat?,
// reader?}. Read from the host's own catalog by its preset's rule and cached
// a day; `refresh=1` asks the host live. A public catalog is read before any
// key is saved. `route` is the decision route the catalog names for that
// model (OpenRouter's); `facts` are what the host states about it (Requesty's
// `geolocation`, DeepInfra's `zdr`). A catalog that marks no model as a
// decision model at all is listed whole, and `caveat` says so. A failed read
// is a 200 whose `note` is the host's own words (quoted, with any key struck;
// after a 404, with the next step), beside the last good list or the
// documented ids. The built-in host (`providers`) lists the models chosen on
// each Language-models endpoint, with whether its catalog lists `logprobs`
// and whether the gateway learned it rejects them. An id that is not a host's
// slug, or names no host, is a 404. Admins only.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use talaria_api_facades::decide::{self, BUILTIN_HOST};
use talaria_error::house_error;
use talaria_session::require_admin;
use talaria_state::AppState;

use super::admin_decide_hosts::path_host;

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let Some(id) = path_host(&id).map(String::from) else {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    };
    let s = decide::get_state(&state.pg).await;
    if id != BUILTIN_HOST && !s.hosts.contains_key(&id) {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    }
    let refresh = uri
        .query()
        .map(|q| q.split('&').any(|pair| pair == "refresh=1"))
        .unwrap_or(false);
    let http = talaria_api_facades::retrieval::real_http();
    Ok(Json(decide::catalog::host_models(&state, &http, &s, &id, refresh).await).into_response())
}
