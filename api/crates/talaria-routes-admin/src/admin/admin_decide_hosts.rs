// /api/admin/decide/hosts. POST { preset, label?, url?, wire?, path?, apiKey?,
// keyFrom? } → add a decision host made from a preset, answering {host} — the
// host as GET /api/admin/decide lists it, its key redacted to `hasKey`.
// `label` defaults to the preset's and becomes the host's id as a slug (a
// taken slug gets `-2`, `-3`…); a label another host already has is a 400.
// `url` is required for a preset with no fixed base and refused for one with
// one; `wire` is a custom endpoint's own declaration — systemone, decisions
// (OpenAI's Decisions shape), chat or predict — and `path` its decide route
// when it is not the wire's. A key is
// either sealed here (`apiKey`, never shown again) or borrowed from an
// endpoint on Language models by its id (`keyFrom`) — only one whose provider
// or base URL falls under the preset's borrow rule, so a key never reaches a
// host its endpoint does not already call. Adding a host never turns
// decisions on. Admins only.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use talaria_api_facades::decide::config::{
    DecideProviderMeta, MAX_HOSTS, addable_presets, fresh_id, label_taken, meta_of, valid_host_id,
};
use talaria_api_facades::decide::hosts::{endpoints, host_public, may_lend};
use talaria_api_facades::decide::{self, ALL_WIRES, BUILTIN_HOST, Host};
use talaria_api_facades::gateway::provider::url_host;
use talaria_api_facades::gateway::registry::{LlmEndpoint, list_endpoints};
use talaria_api_facades::gateway::settings::UpdateError;
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    enum_member, optional_enum_member, optional_uuid_member, parse,
    present_nullable_max_string_member,
};
use talaria_error::{house_error, object_or_400};
use talaria_session::{actor_of, require_admin};
use talaria_state::AppState;

/// A 400 with this route's own sentence.
fn bad(msg: &str) -> Response {
    house_error(StatusCode::BAD_REQUEST, msg)
}

/// A host id a path can name: an added host's slug, or the built-in host.
/// Anything else is a 404 before any read.
pub(crate) fn path_host(id: &str) -> Option<&str> {
    (valid_host_id(id) || id == BUILTIN_HOST).then_some(id)
}

/// An operator's base URL: http or https, with a host. Kept as typed, minus a
/// trailing slash.
pub(crate) fn http_url(raw: &str) -> Result<String, String> {
    let u = raw.trim();
    let scheme_ok = u.starts_with("http://") || u.starts_with("https://");
    if !scheme_ok || url_host(u).is_none() {
        return Err("The URL must be an http:// or https:// address.".into());
    }
    Ok(u.trim_end_matches('/').to_string())
}

/// A present-nullable string member as these routes read it: trimmed, and an
/// empty string read as null (`present_nullable_max_string_member` keeps the
/// three states apart).
pub(crate) fn trimmed(v: Option<Option<String>>) -> Option<Option<String>> {
    v.map(|s| s.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()))
}

/// A decide route: one that starts with a slash.
pub(crate) fn route_path(raw: Option<String>) -> Result<Option<String>, String> {
    match raw {
        Some(p) if !p.starts_with('/') => {
            Err("path must start with a slash, like /v1/decisions".into())
        }
        other => Ok(other),
    }
}

/// MAY THIS HOST BORROW THAT ENDPOINT'S KEY? Only from an endpoint that
/// exists and falls under the preset's borrow rule for this host as it now
/// stands. A sentence when not.
pub(crate) fn check_borrow(
    meta: &DecideProviderMeta,
    host: &Host,
    key_from: &str,
    eps: &[LlmEndpoint],
) -> Result<(), String> {
    let Some(ep) = eps.iter().find(|e| e.id == key_from) else {
        return Err(format!(
            "No Language-models endpoint has the id \"{key_from}\"."
        ));
    };
    if !meta.borrows() || !may_lend(meta, host, ep) {
        return Err(format!(
            "{} on Language models does not point at this host, so its key cannot be borrowed here.",
            ep.name
        ));
    }
    Ok(())
}

/// The audit's view of a host: its shape, never a seal.
pub(crate) fn audit_view(h: &Host, has_key: bool) -> Value {
    json!({
        "preset": h.preset,
        "url": h.url,
        "wire": h.wire,
        "path": h.path,
        "hasKey": has_key,
        "keyFrom": h.key_from,
    })
}

/// CHECK A NEW HOST — pure: the preset's own rules for URL, wire, path and
/// key. Answers the host to add.
#[allow(clippy::too_many_arguments)] // each argument is one member of the body
pub(crate) fn new_host(
    meta: &DecideProviderMeta,
    label: String,
    url: Option<String>,
    wire: Option<String>,
    path: Option<String>,
    has_key: bool,
    key_from: Option<String>,
    eps: &[LlmEndpoint],
) -> Result<Host, String> {
    if has_key && key_from.is_some() {
        return Err("Send apiKey or keyFrom, not both: a host has one key.".into());
    }
    let url = match (meta.needs_url(), url) {
        (true, None) => return Err(format!("A {} host needs a URL.", meta.label)),
        (true, Some(u)) => Some(http_url(&u)?),
        (false, Some(_)) => {
            return Err(format!("{}'s address is fixed; send no url.", meta.label));
        }
        (false, None) => None,
    };
    if !meta.needs_wire && (wire.is_some() || path.is_some()) {
        return Err("Only a custom endpoint declares its wire and path.".into());
    }
    if meta.needs_wire && wire.is_none() {
        return Err(format!(
            "Choose which wire this endpoint speaks: {}.",
            ALL_WIRES.join(", ")
        ));
    }
    let host = Host {
        preset: meta.id.to_string(),
        label,
        url,
        wire,
        path: route_path(path)?,
        key_from: None,
        legacy_key: false,
    };
    if let Some(from) = &key_from {
        check_borrow(meta, &host, from, eps)?;
    }
    Ok(Host { key_from, ..host })
}

pub async fn post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;

    let presets = addable_presets();
    let preset = match enum_member(obj, "preset", &presets) {
        Ok(v) => v,
        Err(msg) => return Ok(bad(&msg)),
    };
    let Some(meta) = meta_of(&preset) else {
        return Ok(bad("unknown preset"));
    };
    let label = match present_nullable_max_string_member(obj, "label", 60).map(trimmed) {
        Ok(v) => v.flatten().unwrap_or_else(|| meta.label.to_string()),
        Err(msg) => return Ok(bad(&msg)),
    };
    let url = match present_nullable_max_string_member(obj, "url", 500).map(trimmed) {
        Ok(v) => v.flatten(),
        Err(msg) => return Ok(bad(&msg)),
    };
    let wire = match optional_enum_member(obj, "wire", &ALL_WIRES) {
        Ok(v) => v,
        Err(msg) => return Ok(bad(&msg)),
    };
    let path = match present_nullable_max_string_member(obj, "path", 200).map(trimmed) {
        Ok(v) => v.flatten(),
        Err(msg) => return Ok(bad(&msg)),
    };
    let api_key = match present_nullable_max_string_member(obj, "apiKey", 500).map(trimmed) {
        Ok(v) => v.flatten(),
        Err(msg) => return Ok(bad(&msg)),
    };
    let key_from = match optional_uuid_member(obj, "keyFrom") {
        Ok(v) => v.map(|k| k.to_ascii_lowercase()),
        Err(msg) => return Ok(bad(&msg)),
    };
    let eps = list_endpoints(&state.pg).await.unwrap_or_default();
    let host = match new_host(
        meta,
        label.clone(),
        url,
        wire,
        path,
        api_key.is_some(),
        key_from,
        &eps,
    ) {
        Ok(h) => h,
        Err(msg) => return Ok(bad(&msg)),
    };
    // Seal BEFORE the row is touched.
    let sealed = match &api_key {
        Some(plaintext) => {
            let sb = match state.secretbox().await {
                Ok(sb) => sb,
                Err(e) => return Ok(talaria_error::internal("[admin] secretbox failed", e)),
            };
            match sb.seal(plaintext) {
                Ok(c) => Some(c),
                Err(e) => return Ok(talaria_error::internal("[admin] seal failed", e)),
            }
        }
        None => None,
    };
    let has_key = sealed.is_some();
    let audit = audit_view(&host, has_key);
    let written = decide::update_state(&state.pg, |s| {
        if label_taken(s, &label, None) {
            return Err(format!(
                "A decision host is already called \"{}\".",
                label.trim()
            ));
        }
        if s.hosts.len() >= MAX_HOSTS {
            return Err(format!("At most {MAX_HOSTS} decision hosts."));
        }
        let id = fresh_id(s, &label);
        s.hosts.insert(id.clone(), host);
        if let Some(c) = sealed {
            s.keys.insert(id.clone(), c);
        }
        Ok(id)
    })
    .await;
    let (id, s) = match written {
        Ok(done) => done,
        Err(UpdateError::Refused(msg)) => return Ok(bad(&msg)),
        Err(UpdateError::Db(e)) => {
            return Ok(talaria_error::internal(
                "[admin] decide host write failed",
                e,
            ));
        }
    };
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "settings.decide.host.create",
            target_type: "settings",
            target_id: Some(&id),
            target_label: Some(&label),
            before: None,
            after: Some(audit),
        },
    )
    .await;
    let eps = endpoints(&state, &s).await;
    Ok(Json(json!({ "host": host_public(&s, &id, &eps) })).into_response())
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
            api_key_env: None,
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

    #[test]
    fn every_preset_an_operator_can_add_is_creatable_with_what_it_needs() {
        // EVERY addable preset, not a sample, with exactly what it asks for.
        for preset in addable_presets() {
            let meta = meta_of(preset).unwrap();
            let url = meta
                .needs_url()
                .then(|| "http://10.0.0.5:8080/".to_string());
            let wire = meta.needs_wire.then(|| "systemone".to_string());
            let host = new_host(meta, "H".into(), url, wire, None, false, None, &[])
                .unwrap_or_else(|e| panic!("{preset}: {e}"));
            assert_eq!(host.preset, preset);
            if meta.needs_url() {
                assert_eq!(host.url.as_deref(), Some("http://10.0.0.5:8080"));
            }
        }
        // A custom endpoint declaring each wire this build speaks, OpenAI's
        // Decisions shape among them.
        let custom = meta_of("custom").unwrap();
        for wire in ALL_WIRES {
            let host = new_host(
                custom,
                "C".into(),
                Some("http://10.0.0.5:8080".into()),
                Some(wire.to_string()),
                None,
                false,
                None,
                &[],
            )
            .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(host.wire.as_deref(), Some(wire));
        }
        assert!(ALL_WIRES.contains(&"decisions"));
    }

    #[test]
    fn a_new_host_follows_its_presets_rules_and_says_which_it_broke() {
        let tei = meta_of("tei").unwrap();
        let typesafe = meta_of("typesafe").unwrap();
        let custom = meta_of("custom").unwrap();
        let no = |r: Result<Host, String>| r.expect_err("refused");
        assert!(
            no(new_host(
                tei,
                "T".into(),
                None,
                None,
                None,
                false,
                None,
                &[]
            ))
            .contains("needs a URL")
        );
        assert!(
            no(new_host(
                typesafe,
                "T".into(),
                Some("https://x.example".into()),
                None,
                None,
                false,
                None,
                &[]
            ))
            .contains("fixed")
        );
        assert!(
            no(new_host(
                tei,
                "T".into(),
                Some("ftp://x".into()),
                None,
                None,
                false,
                None,
                &[]
            ))
            .contains("http")
        );
        assert!(
            no(new_host(
                custom,
                "C".into(),
                Some("https://c.example".into()),
                None,
                None,
                false,
                None,
                &[]
            ))
            .contains("wire")
        );
        assert!(
            no(new_host(
                typesafe,
                "T".into(),
                None,
                Some("chat".into()),
                None,
                false,
                None,
                &[]
            ))
            .contains("Only a custom")
        );
        assert!(
            no(new_host(
                custom,
                "C".into(),
                Some("https://c.example".into()),
                Some("systemone".into()),
                Some("v1/x".into()),
                false,
                None,
                &[]
            ))
            .contains("slash")
        );
        let lab = ep("e1", "custom", Some("https://c.example/v1"));
        assert!(
            no(new_host(
                custom,
                "C".into(),
                Some("https://c.example".into()),
                Some("chat".into()),
                None,
                true,
                Some("e1".into()),
                &[lab]
            ))
            .contains("not both")
        );
    }

    #[test]
    fn a_key_is_borrowed_only_from_an_endpoint_on_the_hosts_own_host() {
        let custom = meta_of("custom").unwrap();
        let typesafe = meta_of("typesafe").unwrap();
        let same = ep("e1", "custom", Some("https://c.example/v1"));
        let other = ep("e2", "openrouter", None);
        let eps = [same, other];
        let made = new_host(
            custom,
            "C".into(),
            Some("https://c.example".into()),
            Some("chat".into()),
            None,
            false,
            Some("e1".into()),
            &eps,
        )
        .expect("the endpoint is on the host's own host");
        assert_eq!(made.key_from.as_deref(), Some("e1"));
        let refused = new_host(
            custom,
            "C".into(),
            Some("https://c.example".into()),
            Some("chat".into()),
            None,
            false,
            Some("e2".into()),
            &eps,
        )
        .expect_err("OpenRouter's key is not this host's");
        assert!(refused.contains("does not point at this host"), "{refused}");
        assert!(
            new_host(
                typesafe,
                "T".into(),
                None,
                None,
                None,
                false,
                Some("e2".into()),
                &eps
            )
            .is_err(),
            "TypeSafe borrows from nobody"
        );
        assert!(
            new_host(
                custom,
                "C".into(),
                Some("https://c.example".into()),
                Some("chat".into()),
                None,
                false,
                Some("e9".into()),
                &eps
            )
            .expect_err("gone")
            .contains("No Language-models endpoint")
        );
    }

    #[test]
    fn a_router_preset_borrows_from_its_language_models_row_by_origin_and_from_no_other() {
        // DeepInfra, Fireworks and Perplexity are added on Language models as
        // CUSTOM endpoints with a base URL (ui/src/lib/models.ts), OpenRouter
        // by its slug with none: each lends its key to the decision preset at
        // its own origin, and every other endpoint is refused with the
        // sentence.
        let eps = [
            ep("di", "custom", Some("https://api.deepinfra.com/v1/openai")),
            ep(
                "fw",
                "custom",
                Some("https://api.fireworks.ai/inference/v1"),
            ),
            ep("px", "custom", Some("https://api.perplexity.ai")),
            ep("or", "openrouter", None),
            // OpenAI by its own provider; Vercel AI Gateway, which has no
            // provider on Language models, as a custom endpoint at its base.
            ep("oa", "openai", None),
            ep("vc", "custom", Some("https://ai-gateway.vercel.sh/v1")),
        ];
        for (preset, lender) in [
            ("deepinfra", "di"),
            ("fireworks", "fw"),
            ("perplexity", "px"),
            ("openrouter", "or"),
            ("openai", "oa"),
            ("vercel", "vc"),
        ] {
            let meta = meta_of(preset).unwrap();
            for e in &eps {
                let made = new_host(
                    meta,
                    "H".into(),
                    None,
                    None,
                    None,
                    false,
                    Some(e.id.clone()),
                    &eps,
                );
                if e.id == lender {
                    let host = made.unwrap_or_else(|err| panic!("{preset}: {err}"));
                    assert_eq!(host.key_from.as_deref(), Some(lender));
                } else {
                    let err = made.expect_err(preset);
                    assert!(
                        err.contains("does not point at this host"),
                        "{preset}: {err}"
                    );
                }
            }
        }
        // A fixed-base preset takes no URL, so a borrow cannot be steered by
        // one.
        let deepinfra = meta_of("deepinfra").unwrap();
        assert!(
            new_host(
                deepinfra,
                "D".into(),
                Some("https://evil.example".into()),
                None,
                None,
                false,
                Some("di".into()),
                &eps
            )
            .expect_err("fixed")
            .contains("fixed")
        );
    }

    #[test]
    fn a_path_id_is_a_slug_or_the_built_in_host_and_nothing_else() {
        for ok in ["typesafe", "lab-ollama", BUILTIN_HOST] {
            assert_eq!(path_host(ok), Some(ok));
        }
        for bad in ["", "off", "Not A Slug", "a:b", "urn:uuid:x", "a.b", "-x"] {
            assert_eq!(path_host(bad), None, "{bad}");
        }
    }
}
