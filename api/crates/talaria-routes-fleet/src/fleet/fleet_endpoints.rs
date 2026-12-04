// /api/fleet/endpoints. The model-backend registry (Models tab). GET → all
// endpoints. POST → add one.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talaria_api_facades::gateway::provider::migrate_env_keys_to_cipher;
use talaria_api_facades::gateway::registry::{create_endpoint, list_endpoints_wire};
use talaria_api_facades::gateway::usage::DECISION_PREFIX;
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    js_numberify, optional_max_string_member, optional_string_array_member, parse, string_member,
};
use talaria_error::{house_error, internal, object_or_400};
use talaria_price_oracle::{kick_auto_prices, maybe_refresh_auto_prices};
use talaria_session::{actor_of, require_admin, secretbox_or_500};
use talaria_state::AppState;

pub async fn get(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let listed = list_endpoints_wire(&state.pg).await;
    maybe_refresh_auto_prices(&state.pg); // background; persisted rates show on the next load
    // one-time: seal any config-only keys into the DB (fire-and-forget). A
    // row whose key an admin removed is skipped, so Remove key stays removed.
    tokio::spawn(async move {
        let _ = migrate_env_keys_to_cipher(&state).await;
    });
    Ok(match listed {
        Ok(endpoints) => {
            let mut body = json!({ "endpoints": endpoints });
            js_numberify(&mut body);
            Json(body).into_response()
        }
        Err(e) => internal("[fleet] fleet_endpoints failed", e),
    })
}

pub async fn post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let parsed = match validate(obj) {
        Ok(b) => b,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let sb = secretbox_or_500(&state, "[fleet] secretbox failed").await?;
    Ok(
        match create_endpoint(
            &state.pg,
            &sb,
            &parsed.name,
            &parsed.provider,
            parsed.base_url.as_deref(),
            &parsed.class,
            parsed.api_key_env.as_deref(),
            parsed.api_key.as_deref(),
            &parsed.models,
            &parsed.model_prices,
        )
        .await
        {
            Ok(id) => {
                let actor = actor_of(&user);
                let after = json!({
                    "provider": parsed.provider,
                    "class": parsed.class,
                });
                let label = parsed.name.clone();
                let pg = state.pg.clone();
                tokio::spawn(async move {
                    log_audit(
                        &pg,
                        AuditEntry {
                            actor: &actor,
                            action: "endpoint.create",
                            target_type: "endpoint",
                            target_id: None,
                            target_label: Some(&label),
                            before: None,
                            after: Some(after),
                        },
                    )
                    .await;
                });
                // Price the new provider's models in the background — never block
                // an interactive save on a fetch to openrouter.ai (15s worst case
                // offline).
                kick_auto_prices(&state.pg);
                Json(json!({ "ok": true, "id": id })).into_response()
            }
            Err(e) => {
                let message = if e.to_string().contains("duplicate") {
                    "an endpoint with that name exists".to_string()
                } else {
                    e.to_string()
                };
                house_error(StatusCode::BAD_REQUEST, &message)
            }
        },
    )
}

struct Validated {
    name: String,
    provider: String,
    base_url: Option<String>,
    class: String,
    api_key_env: Option<String>,
    api_key: Option<String>,
    models: Vec<String>,
    model_prices: Value,
}

/// The POST body: name 2–60, provider 2–40, baseUrl url-or-null, class
/// enum, apiKeyEnv provider-key-shaped, apiKey raw, models ≤100 ids,
/// modelPrices an {in,out} record.
fn validate(obj: &serde_json::Map<String, Value>) -> Result<Validated, String> {
    let name = string_member(obj, "name", 2, 60)?;
    // The ledger books a decision host's calls under `decide:<host>`; an
    // endpoint named into that space would have its own calls read as a
    // decision host's — never priceable, and out of the unpriced alert.
    if name.starts_with(DECISION_PREFIX) {
        return Err(format!(
            "A provider's name cannot start with \"{DECISION_PREFIX}\": usage records decision hosts under it."
        ));
    }
    let provider = string_member(obj, "provider", 2, 40)?;
    // baseUrl — url, ≤300, nullish: absent and null both map to null.
    let base_url = match obj.get("baseUrl") {
        None | Some(Value::Null) => None,
        Some(_) => Some(talaria_body::url_member(obj, "baseUrl", 300)?),
    };
    let class = talaria_body::enum_member(obj, "class", &["local", "cloud"])?;
    // Provider-key-shaped names only (see talaria-gateway key_env_allowed) — the
    // catalog fetch sends this var's VALUE to the endpoint's base URL.
    let api_key_env = nullish_key_env(obj, "apiKeyEnv")?;
    // Raw provider API key — sealed (secretbox) server-side, never stored or
    // returned in the clear.
    let api_key = optional_max_string_member(obj, "apiKey", 400)?;
    let models = optional_string_array_member(obj, "models", 1, 120, 100)?.unwrap_or_default();
    if let Some(v) = obj.get("modelPrices") {
        let _ = price_record(v, 120)?;
    }
    Ok(Validated {
        name,
        provider,
        base_url,
        class,
        api_key_env,
        api_key,
        models,
        model_prices: json!({}),
    })
}

/// Nullish key-env name — `LLM_API_KEY` or `[A-Z][A-Z0-9_]*_API_KEY`, ≤80.
fn nullish_key_env(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| talaria_body::string_msg(talaria_body::zod_type_name(v)))?;
            if !talaria_api_facades::gateway::provider::key_env_allowed(s) {
                return Err(
                    "Invalid string: must match pattern /^(LLM_API_KEY|[A-Z][A-Z0-9_]*_API_KEY)$/"
                        .to_string(),
                );
            }
            if talaria_body::utf16_len(s) > 80 {
                return Err(talaria_body::too_big_msg(80));
            }
            Ok(Some(s.to_string()))
        }
    }
}

pub(crate) fn price_record(v: &Value, key_max: usize) -> Result<Value, String> {
    let map = v
        .as_object()
        .ok_or_else(|| talaria_body::record_msg("object"))?;
    let mut out = serde_json::Map::new();
    for (k, val) in map {
        if talaria_body::utf16_len(k) > key_max {
            return Err(talaria_body::too_big_msg(key_max));
        }
        let entry = val.as_object().ok_or_else(|| {
            "Invalid input: expected object, received ".to_string()
                + talaria_body::zod_type_name(val)
        })?;
        let mut shaped = serde_json::Map::new();
        for field in ["in", "out"] {
            match entry.get(field) {
                None => {}
                Some(Value::Null) => {
                    return Err(format!(
                        "Invalid input: expected number, received null at \"{k}.{field}\""
                    ));
                }
                Some(n @ Value::Number(_)) => {
                    let f = n.as_f64().unwrap_or(0.0);
                    if f < 0.0 {
                        return Err(talaria_body::too_small_msg(0));
                    }
                    shaped.insert(field.into(), json!(f));
                }
                Some(other) => {
                    return Err(format!(
                        "Invalid input: expected number, received {}",
                        talaria_body::zod_type_name(other)
                    ));
                }
            }
        }
        out.insert(k.clone(), Value::Object(shaped));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_named_into_the_decision_hosts_ledger_space_is_refused() {
        let body = |name: &str| json!({"name": name, "provider": "custom", "class": "cloud"});
        let refused = validate(body("decide:lab").as_object().unwrap()).err();
        assert!(
            refused
                .as_deref()
                .is_some_and(|e| e.contains("\"decide:\"")),
            "{refused:?}"
        );
        // Only the ledger's own prefix: a name that merely starts alike is fine.
        assert!(validate(body("decider lab").as_object().unwrap()).is_ok());
        assert!(validate(body("Decide: lab").as_object().unwrap()).is_ok());
    }
}
