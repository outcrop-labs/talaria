// /api/fleet/endpoints/{id}. PUT → edit an endpoint (class, key, pricing,
// model catalog): a non-empty apiKey replaces the sealed key, removeKey:true
// clears it, and an empty or absent apiKey keeps it. Removing catalog models
// that agents use returns 409 with the blast radius; retry with force:true
// to cascade (agents get new versions with the tier stripped). DELETE →
// remove the endpoint, same double-opt-in flow (?force=1). An agent's MAIN
// model is never cascaded — reassign it first. The DELETE's 409 also carries
// `decide: {pick, hosts, pickHost}` when the decision model runs on this
// endpoint or a decision host borrows its key (`pickHost` names the borrowing
// host the decision model runs on); force turns a pick on this endpoint off,
// and each borrowing host then needs a key of its own (a pick on one stays,
// answering nothing until it has one). An id that names no endpoint is a 404
// on both: a PUT to nothing wrote nothing, and a DELETE of nothing removed
// nothing.

use crate::fleet::fleet_endpoints::price_record;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talaria_api_facades::fleet::cascade::{ModelUsage, cascade_removal, model_usage};
use talaria_api_facades::gateway::registry::{
    EndpointPatch, LlmEndpoint, delete_endpoint, list_endpoints, update_endpoint,
};
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    optional_boolean_member, optional_string_array_member, parse,
    present_nullable_max_string_member,
};
use talaria_error::{house_error, internal, object_or_400};
use talaria_price_oracle::kick_auto_prices;
use talaria_session::{actor_of, require_admin, secretbox_or_500};
use talaria_state::AppState;

/// The 409's blast radius — four keys in a fixed order.
fn summarize(usage: &[ModelUsage]) -> Vec<Value> {
    usage
        .iter()
        .map(|u| {
            json!({
                "slug": u.slug,
                "asMain": u.as_main,
                "aliases": u.aliases,
                "fallbacks": u.fallbacks,
            })
        })
        .collect()
}

pub async fn put(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let patch = match validate_patch(obj) {
        Ok(p) => p,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let eps = match list_endpoints(&state.pg).await {
        Ok(e) => e,
        Err(e) => return Ok(internal("[fleet] list_endpoints failed", e)),
    };
    let Some(ep) = endpoint_named(&eps, &id) else {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    };
    // The row's own id from here: the writes and the audit name it as the
    // registry does, whatever spelling the path used.
    let id = ep.id.clone();

    // One batched cascade: one new version per agent, one render, one apply
    // wave (a running agent rolls, a stopped one stays stopped) — decided by
    // the CATALOG delta before anything is written.
    let mut cascade: (Vec<String>, Option<String>) = (Vec::new(), None);
    if let Some(models) = &patch.models {
        let removed: Vec<String> = ep
            .models
            .iter()
            .filter(|m| !models.contains(m))
            .cloned()
            .collect();
        let usage = if removed.is_empty() {
            Vec::new()
        } else {
            match model_usage(&state.pg, &ep.name, Some(&removed)).await {
                Ok(u) => u,
                Err(e) => return Ok(internal("[fleet] model_usage failed", e)),
            }
        };
        let mains: Vec<&ModelUsage> = usage.iter().filter(|u| u.as_main).collect();
        if !mains.is_empty() {
            // dedupe by slug, then join with ', '
            let mut seen: Vec<&str> = Vec::new();
            for m in &mains {
                if !seen.contains(&m.slug.as_str()) {
                    seen.push(&m.slug);
                }
            }
            return Ok(house_error(
                StatusCode::BAD_REQUEST,
                &format!(
                    "main model for: {} — reassign before removing",
                    seen.join(", ")
                ),
            ));
        }
        if !usage.is_empty() && !patch.force {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({ "needsForce": true, "affected": summarize(&usage) })),
            )
                .into_response());
        }
        if !usage.is_empty() {
            let sb = secretbox_or_500(&state, "[fleet] secretbox failed").await?;
            let actor = user
                .email
                .clone()
                .or_else(|| user.name.clone())
                .unwrap_or_else(|| "admin".into());
            match cascade_removal(&state.pg, &sb, &ep.name, Some(&removed), &actor).await {
                Ok(r) => cascade = (r.changed, r.render_error),
                Err(e) => return Ok(internal("[fleet] cascade_removal failed", e)),
            }
        }
    }

    let sb = secretbox_or_500(&state, "[fleet] secretbox failed").await?;
    if let Err(e) = update_endpoint(&state.pg, &sb, &id, &patch.endpoint).await {
        return Ok(internal("[fleet] update_endpoint failed", e));
    }
    let actor = actor_of(&user);
    let mut after = serde_json::Map::new();
    if patch.rotates_key {
        after.insert("apiKeyRotated".into(), json!(true));
    }
    if patch.removes_key {
        after.insert("apiKeyRemoved".into(), json!(true));
    }
    if let Some(models) = &patch.models {
        after.insert("models".into(), json!(models.len()));
    }
    let after = Value::Object(after);
    let after_copy = after.clone();
    let id_for_audit = id.clone();
    let pg = state.pg.clone();
    tokio::spawn(async move {
        log_audit(
            &pg,
            AuditEntry {
                actor: &actor,
                action: "endpoint.update",
                target_type: "endpoint",
                target_id: Some(&id_for_audit),
                target_label: None,
                before: None,
                after: Some(after_copy),
            },
        )
        .await;
    });
    // New catalog models get auto-priced in the background (never block an
    // interactive save on the external catalog fetch).
    if patch.models.is_some() {
        kick_auto_prices(&state.pg);
    }
    Ok(Json(cascade_body(true, &cascade)).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let force = uri
        .query()
        .map(|q| q.split('&').any(|pair| pair == "force=1"))
        .unwrap_or(false);
    let eps = match list_endpoints(&state.pg).await {
        Ok(e) => e,
        Err(e) => return Ok(internal("[fleet] list_endpoints failed", e)),
    };
    let Some(ep) = endpoint_named(&eps, &id) else {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    };
    let id = ep.id.clone();

    let usage = match model_usage(&state.pg, &ep.name, None).await {
        Ok(u) => u,
        Err(e) => return Ok(internal("[fleet] model_usage failed", e)),
    };
    let mains: Vec<&ModelUsage> = usage.iter().filter(|u| u.as_main).collect();
    if !mains.is_empty() {
        let slugs: Vec<&str> = mains.iter().map(|m| m.slug.as_str()).collect();
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            &format!(
                "main model for: {} — reassign before deleting",
                slugs.join(", ")
            ),
        ));
    }
    // THE DECISION PORT LEANS ON ENDPOINTS TOO: the pick can run on one, and
    // a decision host can borrow one's key. Both are named in the 409, so the
    // confirm says what turns off; neither blocks a forced delete.
    let decide_use = talaria_api_facades::decide::endpoint_in_use(&state, ep).await;
    if (!usage.is_empty() || decide_use.any()) && !force {
        let mut body = json!({ "needsForce": true, "affected": summarize(&usage) });
        if decide_use.any() {
            body["decide"] = decide_use.to_json();
        }
        return Ok((StatusCode::CONFLICT, Json(body)).into_response());
    }
    let mut cascade: (Vec<String>, Option<String>) = (Vec::new(), None);
    if !usage.is_empty() {
        let sb = secretbox_or_500(&state, "[fleet] secretbox failed").await?;
        let actor = user
            .email
            .clone()
            .or_else(|| user.name.clone())
            .unwrap_or_else(|| "admin".into());
        match cascade_removal(&state.pg, &sb, &ep.name, None, &actor).await {
            Ok(r) => cascade = (r.changed, r.render_error),
            Err(e) => return Ok(internal("[fleet] cascade_removal failed", e)),
        }
    }
    let deleted = match delete_endpoint(&state.pg, &id).await {
        Ok(d) => d,
        Err(e) => return Ok(internal("[fleet] delete_endpoint failed", e)),
    };
    if !deleted.0 {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            &format!("still in use by: {}", deleted.1.join(", ")),
        ));
    }
    // Only once the endpoint is gone: a refused delete leaves decisions as
    // they were.
    let released = if decide_use.any() {
        match talaria_api_facades::decide::release_endpoint(&state, ep, &eps).await {
            Ok(r) => Some(r),
            Err(e) => return Ok(internal("[fleet] releasing the decision port failed", e)),
        }
    } else {
        None
    };
    let actor = actor_of(&user);
    let label = ep.name.clone();
    let id_for_audit = id.clone();
    let pg = state.pg.clone();
    tokio::spawn(async move {
        log_audit(
            &pg,
            AuditEntry {
                actor: &actor,
                action: "endpoint.delete",
                target_type: "endpoint",
                target_id: Some(&id_for_audit),
                target_label: Some(&label),
                before: None,
                after: released.map(|r| r.audit_value()),
            },
        )
        .await;
    });
    Ok(Json(cascade_body(true, &cascade)).into_response())
}

/// The endpoint a path id names: the registry's row whose id is the path's,
/// in any spelling Postgres' uuid input takes. None for an id no endpoint
/// has, a malformed one included (whose `::uuid` cast in the writes below
/// would otherwise have been a 500).
fn endpoint_named<'a>(eps: &'a [LlmEndpoint], id: &str) -> Option<&'a LlmEndpoint> {
    let key = talaria_params::uuid_canonical(id)?;
    eps.iter().find(|e| e.id == key)
}

/// `{ok, cascaded, error?}` — the error key rides last, only on a render
/// failure.
fn cascade_body(ok: bool, cascade: &(Vec<String>, Option<String>)) -> Value {
    let mut body = json!({
        "ok": ok,
        "cascaded": cascade.0,
    });
    if let Some(render_error) = &cascade.1 {
        body["error"] = json!(format!(
            "agents reconfigured but re-render failed ({render_error}) — fix and re-render from /agents"
        ));
    }
    body
}

struct ValidatedPatch {
    endpoint: EndpointPatch,
    models: Option<Vec<String>>,
    force: bool,
    rotates_key: bool,
    removes_key: bool,
}

/// The PUT patch: every member optional. Price fields are ignored — spend
/// comes from the provider, not an admin-typed rate card.
fn validate_patch(obj: &serde_json::Map<String, Value>) -> Result<ValidatedPatch, String> {
    let class = talaria_body::optional_enum_member(obj, "class", &["local", "cloud"])?;
    let _ = nullish_nonneg(obj, "priceInPerMtok")?;
    let _ = nullish_nonneg(obj, "priceOutPerMtok")?;
    let models = optional_string_array_member(obj, "models", 1, 120, 100)?;
    if let Some(v) = obj.get("modelPrices") {
        let _ = price_record(v, 120)?;
    }
    // Admin-declared effort ladders for models whose catalog publishes none
    // (or publishes wrong ones). Levels are the provider's own spellings,
    // sent verbatim — the picker must never rename a level into one the model
    // rejects, so no enum here.
    let model_efforts = match obj.get("modelEfforts") {
        None => None,
        Some(v) => Some(effort_record(v, 120)?),
    };
    // Extra request-body defaults for the LLM gateway (deep-merged under the
    // client body). Admin-only, so a permissive record is acceptable here.
    let request_defaults = match obj.get("requestDefaults") {
        None => None,
        Some(Value::Object(m)) => Some(Value::Object(m.clone())),
        Some(v) => {
            return Err(talaria_body::record_msg(talaria_body::zod_type_name(v)));
        }
    };
    // Empty string = an untouched masked field round-tripping — keep the
    // stored key. Only a non-empty value rotates it. A present NULL round-
    // trips the same way: `apiKey` can only ROTATE a key, never clear one;
    // clearing is `removeKey`, below, and nothing else.
    let api_key_raw = present_nullable_max_string_member(obj, "apiKey", 400)?;
    let rotates = api_key_raw
        .as_ref()
        .and_then(|o| o.as_deref())
        .is_some_and(|k| !k.trim().is_empty());
    // true clears the sealed key, and no env key is sealed back in on a list read; calls still
    // fall back to the key env, as for an endpoint never given a key. Absent or false keeps it.
    let removes_key = optional_boolean_member(obj, "removeKey")?.unwrap_or(false);
    if removes_key && rotates {
        return Err("send apiKey or removeKey, not both".to_string());
    }
    let api_key = if rotates {
        api_key_raw.flatten()
    } else if removes_key {
        // The registry reads a present empty key as "clear".
        Some(String::new())
    } else {
        None
    };
    let rotates_key = rotates;
    let force = optional_boolean_member(obj, "force")?.unwrap_or(false);
    Ok(ValidatedPatch {
        endpoint: EndpointPatch {
            class,
            price_in_per_mtok: None,
            price_out_per_mtok: None,
            models: models.clone(),
            model_prices: None,
            model_efforts,
            request_defaults,
            api_key,
        },
        models,
        force,
        rotates_key,
        removes_key,
    })
}

/// Tri-state, nonnegative: absent = don't touch, null = clear, number = set.
fn nullish_nonneg(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<f64>>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v @ Value::Number(_)) => {
            let f = v.as_f64().unwrap_or(0.0);
            if f < 0.0 {
                return Err(talaria_body::too_small_msg(0));
            }
            Ok(Some(Some(f)))
        }
        Some(v) => Err(format!(
            "Invalid input: expected number, received {}",
            talaria_body::zod_type_name(v)
        )),
    }
}

/// A record of model → effort ladder: keys ≤ key_max, 1..12 entries, each
/// a 1..24-char string.
fn effort_record(v: &Value, key_max: usize) -> Result<Value, String> {
    let map = v
        .as_object()
        .ok_or_else(|| talaria_body::record_msg("object"))?;
    let mut out = serde_json::Map::new();
    for (k, val) in map {
        if talaria_body::utf16_len(k) > key_max {
            return Err(talaria_body::too_big_msg(key_max));
        }
        let arr = val.as_array().ok_or_else(|| {
            format!(
                "Invalid input: expected array, received {}",
                talaria_body::zod_type_name(val)
            )
        })?;
        if arr.is_empty() {
            return Err(talaria_body::array_too_small_msg(1));
        }
        if arr.len() > 12 {
            return Err(talaria_body::array_too_big_msg(12));
        }
        let mut ladder = Vec::with_capacity(arr.len());
        for el in arr {
            let s = el
                .as_str()
                .ok_or_else(|| talaria_body::string_msg(talaria_body::zod_type_name(el)))?;
            let n = talaria_body::utf16_len(s);
            if n < 1 {
                return Err(talaria_body::too_small_msg(1));
            }
            if n > 24 {
                return Err(talaria_body::too_big_msg(24));
            }
            ladder.push(s.to_string());
        }
        out.insert(k.clone(), json!(ladder));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(body: Value) -> Result<ValidatedPatch, String> {
        validate_patch(body.as_object().expect("an object"))
    }

    #[test]
    fn remove_key_clears_and_nothing_else_does() {
        // `removeKey: true` is the one way to clear: the registry reads a
        // present empty key as "clear the cipher".
        let p = patch(json!({ "removeKey": true })).unwrap();
        assert_eq!(p.endpoint.api_key.as_deref(), Some(""));
        assert!(p.removes_key && !p.rotates_key);
        // The masked field round-tripping beside it changes nothing.
        let p = patch(json!({ "removeKey": true, "apiKey": "" })).unwrap();
        assert_eq!(p.endpoint.api_key.as_deref(), Some(""));
        assert!(p.removes_key);

        // An absent, empty or null apiKey KEEPS the key. 'Remove key' sent
        // `apiKey: ''` once and nothing was removed: that answer stands, and
        // the button no longer sends it.
        for keeps in [
            json!({}),
            json!({ "apiKey": "" }),
            json!({ "apiKey": "   " }),
            json!({ "apiKey": null }),
            json!({ "removeKey": false }),
            json!({ "class": "cloud" }),
        ] {
            let p = patch(keeps.clone()).unwrap();
            assert_eq!(p.endpoint.api_key, None, "{keeps}");
            assert!(!p.removes_key && !p.rotates_key, "{keeps}");
        }

        // A non-empty key rotates.
        let p = patch(json!({ "apiKey": "sk-new" })).unwrap();
        assert_eq!(p.endpoint.api_key.as_deref(), Some("sk-new"));
        assert!(p.rotates_key && !p.removes_key);
    }

    #[test]
    fn remove_key_refuses_a_new_key_beside_it_and_a_non_boolean() {
        assert_eq!(
            patch(json!({ "removeKey": true, "apiKey": "sk-new" }))
                .err()
                .as_deref(),
            Some("send apiKey or removeKey, not both")
        );
        assert!(patch(json!({ "removeKey": "yes" })).is_err());
        assert!(patch(json!({ "removeKey": 1 })).is_err());
    }
}
