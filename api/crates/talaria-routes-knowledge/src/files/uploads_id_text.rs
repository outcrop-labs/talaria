// /api/uploads/{id}/text.
// GET ?offset= → one page of an attachment's text: a text file decoded, an
// Office file's extracted words. The read behind a clipped preview — a chat
// turn inlines only a file's opening, and its marker sends the agent here
// (through the toolkit's fetch_attachment) for the rest. Same access rule as
// the bytes (uploads_id::may_read_upload); the decode is the one the preview
// used, so the pages continue the words the agent already saw.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use talaria_error::{house_error, internal};
use talaria_state::AppState;
use talaria_uploads::{TextRead, Undecodable, read_text_page, upload_not_found};

use super::uploads_id::may_read_upload;

#[derive(Deserialize)]
pub struct TextQuery {
    offset: Option<String>,
}

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<TextQuery>,
) -> Result<Response, Response> {
    if !may_read_upload(&state, &headers, &id).await? {
        return Ok(upload_not_found());
    }
    // Parsed here rather than by the extractor, so a bad offset answers the
    // house error shape instead of axum's plain-text rejection.
    let offset = match query.offset.as_deref() {
        None | Some("") => 0,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) => n,
            Err(_) => {
                return Ok(house_error(
                    StatusCode::BAD_REQUEST,
                    "offset must be a whole number of characters — a nextOffset from the previous page",
                ));
            }
        },
    };
    let sb = state.secretbox().await.unwrap_or_default();
    Ok(match read_text_page(&state.pg, &sb, &id, offset).await {
        Err(e) => internal("[uploads] text read failed", e),
        Ok(TextRead::Missing) => upload_not_found(),
        Ok(TextRead::Undecodable(Undecodable::NotText)) => house_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            &format!("this file is not text — its bytes are at /api/uploads/{id}"),
        ),
        Ok(TextRead::Undecodable(Undecodable::Office(ext))) => house_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("this file could not be read as {ext}"),
        ),
        Ok(TextRead::Page(page)) => Json(page).into_response(),
    })
}
