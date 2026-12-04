// /api/admin/rag/rerank. Models › Retrieval models. GET → the reranker's
// providers and config, plus what the embedding service serves: one probe of
// the served model (its own /info and a live dimension), never the vector
// store, so the tab loads while Qdrant is down. Writes stay on
// /api/admin/rag, whose GET Knowledge search reads. Admins only.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use talaria_api_facades::retrieval::embed::{self, EmbedInfo};
use talaria_api_facades::retrieval::rerank::{self, providers_public};
use talaria_session::require_admin;
use talaria_state::AppState;

pub async fn get(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let ed = embed::real_deps();
    let (config, probe) = tokio::join!(
        rerank::rerank_config_public(&state.pg),
        embed::probe_info(&ed)
    );
    Ok(Json(json!({
        "rerank": { "providers": providers_public(), "config": config },
        "embed": embed_view(probe),
    }))
    .into_response())
}

/// The embedding model as the tab shows it: `{modelId, dim}` when the
/// service answered, `{error}` with its own sentence when it did not. The
/// sentence is never reworded — the tab quotes it.
fn embed_view(probe: Result<EmbedInfo, String>) -> Value {
    match probe {
        Ok(info) => json!({ "modelId": info.model_id, "dim": info.dim }),
        Err(error) => json!({ "error": error }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedding_model_is_what_the_probe_said_or_its_words_when_it_failed() {
        assert_eq!(
            embed_view(Ok(EmbedInfo {
                model_id: "BAAI/bge-small-en-v1.5".into(),
                dim: 384
            })),
            json!({ "modelId": "BAAI/bge-small-en-v1.5", "dim": 384 })
        );
        let words = "error sending request for url (http://127.0.0.1:8055/info)";
        assert_eq!(embed_view(Err(words.into())), json!({ "error": words }));
    }
}
