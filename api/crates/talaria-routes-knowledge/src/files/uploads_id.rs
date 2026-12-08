// /api/uploads/{id}.
// GET → serve an attachment's bytes: signed-in users, or fleet agents (agent
// key) pulling ticket/chat attachments they were handed. The inline/download
// decision lives in serve_upload — one allowlist, no route widens it on its
// own.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;

use talaria_agent_auth::agent_caller;
use talaria_error::internal;
use talaria_session::{require_user, who_of};
use talaria_state::AppState;
use talaria_uploads::{
    UploadViewer, can_access_upload, get_upload, serve_upload, upload_not_found,
};

/// May this caller read upload `id`? Only through something they can already
/// read — never by id alone. An agent key reads what its agent was handed; a
/// signed-in user what they can reach. Shared with the text read
/// (uploads_id_text), so the bytes and the words answer to one rule.
pub(crate) async fn may_read_upload(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
) -> Result<bool, Response> {
    let caller = agent_caller(&state.pg, headers).await?;
    let allowed = if let Some(caller) = caller {
        can_access_upload(
            &state.pg,
            id,
            UploadViewer::Agent {
                model: &caller.model,
            },
        )
        .await
    } else {
        let user = require_user(state, headers).await?;
        can_access_upload(
            &state.pg,
            id,
            UploadViewer::Human {
                user_id: &user.id,
                who: who_of(&user).as_deref(),
                is_admin: user.role == "admin",
            },
        )
        .await
    };
    // An admin passes the access check without a read, so a mangled id
    // reached the blob read's `$1::uuid` cast and answered 500: it names no
    // upload, the same miss as one that is gone.
    Ok(allowed && talaria_params::uuid_shaped(id))
}

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    if !may_read_upload(&state, &headers, &id).await? {
        return Ok(upload_not_found());
    }
    let sb = state.secretbox().await.unwrap_or_default();
    let found = match get_upload(&state.pg, &sb, &id).await {
        Ok(f) => f,
        Err(e) => return Ok(internal("[uploads] blob read failed", e)),
    };
    let Some((bytes, mime, filename)) = found else {
        return Ok(upload_not_found());
    };
    Ok(serve_upload(
        bytes,
        &mime,
        &filename,
        "private, max-age=86400",
    ))
}
