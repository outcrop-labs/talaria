// /api/admin/judge. The automated QA judge config (admin). GET → current +
// available models. PUT → enable/disable, the stance, and the judge model.
// The model is picked on Models › Roles › Judging, which writes the same
// row, so a PUT without `model` keeps it: Quality review's switch never
// clears that pick.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use talaria_api_facades::model::access::gateway_models;
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    boolean_member, optional_enum_member, parse, present_nullable_max_string_member,
};
use talaria_error::{house_error, object_or_400};
use talaria_judge::{get_judge_config, set_judge_config};
use talaria_session::{actor_of, require_admin};
use talaria_state::AppState;

pub async fn get(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let config = get_judge_config(&state.pg).await;
    // A gateway read failure is an empty model list, never a 500.
    let models: Vec<String> = gateway_models(&state.pg)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.id)
        .collect();
    Ok(Json(serde_json::json!({ "config": config, "models": models })).into_response())
}

pub async fn put(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let put = match parse_put(obj) {
        Ok(p) => p,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let config = next_config(&get_judge_config(&state.pg).await, put);
    set_judge_config(&state.pg, &config).await;
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "settings.judge",
            target_type: "settings",
            target_id: None,
            target_label: None,
            before: None,
            after: Some(config.clone()),
        },
    )
    .await;
    Ok(Json(serde_json::json!({ "config": config })).into_response())
}

/// A PUT body, validated. `model` is three-way: absent keeps the stored pick,
/// null clears it, a string sets it.
#[derive(Debug, PartialEq)]
struct JudgePut {
    enabled: bool,
    model: Option<Option<String>>,
    mode: String,
}

fn parse_put(obj: &serde_json::Map<String, serde_json::Value>) -> Result<JudgePut, String> {
    // Keys in schema order, each rejection in the schema's own words:
    // enabled (bool), model (string max 200, nullable, optional), mode (enum
    // advisory|enforcing, optional).
    let enabled = boolean_member(obj, "enabled")?;
    // Absent = keep the stored pick (Roles › Judging's); null or blank = clear.
    let model = present_nullable_max_string_member(obj, "model", 200)?;
    // mode defaults to 'enforcing'
    let mode = optional_enum_member(obj, "mode", &["advisory", "enforcing"])?
        .unwrap_or_else(|| "enforcing".to_string());
    Ok(JudgePut {
        enabled,
        model,
        mode,
    })
}

/// The row a PUT writes over the stored one (`get_judge_config`'s shape). A
/// blank model string clears the pick, as null does.
fn next_config(stored: &serde_json::Value, put: JudgePut) -> serde_json::Value {
    let model = match put.model {
        None => stored
            .get("model")
            .filter(|m| m.is_string())
            .cloned()
            .unwrap_or(serde_json::Value::Null),
        Some(m) => m
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(|m| serde_json::Value::String(m.to_string()))
            .unwrap_or(serde_json::Value::Null),
    };
    serde_json::json!({
        "enabled": put.enabled,
        "model": model,
        "mode": put.mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn put(body: serde_json::Value) -> JudgePut {
        parse_put(body.as_object().expect("the fixture is an object")).expect("a valid body")
    }

    #[test]
    fn switching_quality_review_keeps_the_judge_model_roles_picked() {
        // Roles › Judging wrote the model; Quality review sends no model.
        let stored =
            json!({ "enabled": false, "model": "anthropic/claude-x", "mode": "enforcing" });
        assert_eq!(
            next_config(&stored, put(json!({ "enabled": true, "mode": "advisory" }))),
            json!({ "enabled": true, "model": "anthropic/claude-x", "mode": "advisory" })
        );
        // Nothing picked stays nothing picked.
        let unset = json!({ "enabled": true, "model": null, "mode": "enforcing" });
        assert_eq!(
            next_config(&unset, put(json!({ "enabled": false }))),
            json!({ "enabled": false, "model": null, "mode": "enforcing" })
        );
    }

    #[test]
    fn a_present_model_sets_or_clears_the_pick() {
        let stored = json!({ "enabled": true, "model": "anthropic/claude-x", "mode": "enforcing" });
        let model_of = |body: serde_json::Value| next_config(&stored, put(body))["model"].clone();
        assert_eq!(
            model_of(json!({ "enabled": true, "model": " openai/gpt-y " })),
            json!("openai/gpt-y")
        );
        assert_eq!(
            model_of(json!({ "enabled": true, "model": null })),
            json!(null)
        );
        assert_eq!(
            model_of(json!({ "enabled": true, "model": "  " })),
            json!(null)
        );
    }

    #[test]
    fn a_body_is_refused_in_the_schema_order_and_words() {
        let refused = |body: serde_json::Value| parse_put(body.as_object().unwrap()).unwrap_err();
        assert_eq!(
            refused(json!({ "model": 1 })),
            "Invalid input: expected boolean, received undefined"
        );
        assert_eq!(
            refused(json!({ "enabled": true, "model": 1 })),
            "Invalid input: expected string, received number"
        );
        assert_eq!(
            refused(json!({ "enabled": true, "model": "x".repeat(201) })),
            "Too big: expected string to have <=200 characters"
        );
        assert!(refused(json!({ "enabled": true, "mode": "loud" })).starts_with("Invalid option"));
    }
}
