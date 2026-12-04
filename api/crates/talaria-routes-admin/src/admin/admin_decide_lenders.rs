// /api/admin/decide/lenders. GET ?preset=<id>&url=<url> → {lenders: [{id,
// name}]}: the endpoints on Language models that may lend their key to a
// decision host made from that preset — by the preset's borrow rule (its
// provider slug, or an endpoint whose base URL is at the host's own origin:
// the preset's fixed base, or `url` for a preset that takes one). In the
// registry's order. Ids and names only: whether a key is behind one, and the
// key itself, are never said here. What the add-host flow and a host's key
// section offer as "Use the key saved for … on Language models"; the host
// routes check the same rule again on save. `url` is read only for a preset
// that takes one, and a preset that takes one with no `url` yet has no
// lenders by origin. An unknown or built-in preset, or a `url` that is not an
// http(s) address, is a 400. Admins only.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use talaria_api_facades::decide::Host;
use talaria_api_facades::decide::config::{DecideProviderMeta, addable_presets, meta_of};
use talaria_api_facades::decide::hosts::lenders;
use talaria_api_facades::gateway::registry::{LlmEndpoint, list_endpoints};
use talaria_error::house_error;
use talaria_session::require_admin;
use talaria_state::AppState;

use super::admin_decide_hosts::http_url;

/// THE LENDERS FOR A HOST NOT MADE YET — pure: the preset's borrow rule over
/// the endpoints, for a host at `url` (ignored where the preset's base is
/// fixed). Ids and names, nothing else.
pub(crate) fn lenders_of(
    meta: &DecideProviderMeta,
    url: Option<String>,
    eps: &[LlmEndpoint],
) -> Value {
    if !meta.borrows() {
        return json!([]);
    }
    let host = Host {
        preset: meta.id.to_string(),
        url: url.filter(|_| meta.needs_url()),
        ..Default::default()
    };
    json!(
        lenders(meta, &host, eps)
            .into_iter()
            .map(|e| json!({ "id": e.id, "name": e.name }))
            .collect::<Vec<_>>()
    )
}

/// Read the query: an addable preset, and an http(s) URL when one is sent. A
/// sentence when not.
pub(crate) fn read_query(
    q: &HashMap<String, String>,
) -> Result<(&'static DecideProviderMeta, Option<String>), String> {
    let preset = q.get("preset").map(|p| p.trim()).unwrap_or_default();
    let addable = addable_presets();
    let Some(meta) = addable
        .iter()
        .find(|p| **p == preset)
        .and_then(|p| meta_of(p))
    else {
        return Err(format!("preset must be one of: {}", addable.join(", ")));
    };
    let url = match q.get("url").map(|u| u.trim()).filter(|u| !u.is_empty()) {
        Some(u) => Some(http_url(u)?),
        None => None,
    };
    Ok((meta, url))
}

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let (meta, url) = match read_query(&q) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let eps = list_endpoints(&state.pg).await.unwrap_or_default();
    Ok(Json(json!({ "lenders": lenders_of(meta, url, &eps) })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(id: &str, provider: &str, base: Option<&str>) -> LlmEndpoint {
        LlmEndpoint {
            id: id.into(),
            name: format!("ep-{id}"),
            provider: provider.into(),
            base_url: base.map(String::from),
            class: "cloud".into(),
            api_key_env: Some("SOME_KEY_ENV".into()),
            context_length: None,
            models: vec![],
            price_in_per_mtok: None,
            price_out_per_mtok: None,
            model_prices: Value::Null,
            auto_prices: Value::Null,
            request_defaults: Value::Null,
            model_efforts: Value::Null,
        }
    }

    fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn eps() -> Vec<LlmEndpoint> {
        vec![
            ep("or", "openrouter", None),
            ep("di", "custom", Some("https://api.deepinfra.com/v1/openai")),
            ep("lab", "custom", Some("http://10.0.0.5:11434/v1")),
            ep("lab-other-port", "custom", Some("http://10.0.0.5:4000/v1")),
        ]
    }

    #[test]
    fn a_fixed_base_preset_lists_the_endpoints_its_rule_names_and_no_other() {
        let all = eps();
        let lent = |preset: &str, url: Option<&str>| {
            lenders_of(meta_of(preset).unwrap(), url.map(String::from), &all)
        };
        assert_eq!(
            lent("openrouter", None),
            json!([{"id": "or", "name": "ep-or"}])
        );
        assert_eq!(
            lent("deepinfra", None),
            json!([{"id": "di", "name": "ep-di"}])
        );
        // A fixed base ignores a URL: it cannot steer the borrow.
        assert_eq!(
            lent("deepinfra", Some("http://10.0.0.5:11434")),
            json!([{"id": "di", "name": "ep-di"}])
        );
        // TypeSafe borrows from nobody.
        assert_eq!(lent("typesafe", None), json!([]));
    }

    #[test]
    fn a_preset_that_takes_a_url_lends_by_that_origin_and_by_nothing_before_one() {
        let all = eps();
        let ollama = meta_of("ollama").unwrap();
        assert_eq!(
            lenders_of(ollama, Some("http://10.0.0.5:11434".into()), &all),
            json!([{"id": "lab", "name": "ep-lab"}]),
            "the same origin, never another port on the same machine"
        );
        assert_eq!(lenders_of(ollama, None, &all), json!([]));
    }

    #[test]
    fn the_answer_carries_ids_and_names_and_nothing_about_a_key() {
        let all = eps();
        let got = lenders_of(meta_of("openrouter").unwrap(), None, &all);
        for row in got.as_array().unwrap() {
            let keys: Vec<&String> = row.as_object().unwrap().keys().collect();
            assert_eq!(keys, vec!["id", "name"], "{row}");
        }
        assert!(!got.to_string().contains("SOME_KEY_ENV"));
    }

    #[test]
    fn the_query_names_an_addable_preset_and_an_http_url_or_says_what_is_wrong() {
        assert!(read_query(&q(&[("preset", "ollama"), ("url", "http://h:11434/")])).is_ok());
        let (_, url) = read_query(&q(&[("preset", "ollama"), ("url", "http://h:11434/")])).unwrap();
        assert_eq!(url.as_deref(), Some("http://h:11434"));
        assert!(read_query(&q(&[("preset", "openrouter")])).is_ok());
        for bad in [
            q(&[]),
            q(&[("preset", "off")]),
            q(&[("preset", "providers")]),
            q(&[("preset", "nope")]),
        ] {
            // The preset has no Debug, so the refusal is taken by pattern.
            let Err(err) = read_query(&bad) else {
                panic!("not a preset a host is made from");
            };
            assert!(err.starts_with("preset must be one of"), "{err}");
        }
        let Err(err) = read_query(&q(&[("preset", "ollama"), ("url", "ftp://h")])) else {
            panic!("an ftp URL is refused");
        };
        assert!(err.contains("http"), "{err}");
    }
}
