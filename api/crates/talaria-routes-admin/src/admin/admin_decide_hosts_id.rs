// /api/admin/decide/hosts/{id}. PUT { label?, url?, wire?, path?, apiKey?,
// removeKey?: true, keyFrom?: uuid | null } → edit one decision host,
// answering {host}. A non-empty `apiKey` replaces the sealed key; an empty or
// absent one keeps it; `removeKey: true` clears it (and is refused beside a
// new key). `keyFrom` borrows the key of an endpoint on Language models that
// falls under the host's borrow rule (a host has one key: borrowing drops its
// own, and saving one stops the borrowing); null stops borrowing. A URL at
// another origin (scheme, host or port) drops the host's own key unless the
// same PUT carries a new one, and stops a borrowing whose endpoint is not at
// that origin: a key goes only where it was saved for. An edit to the URL,
// wire, path or key forgets the host's cached catalog and Test results, which
// were read from what it was.
// DELETE ?force=1 → remove the host and its key, answering {ok}: the host the
// decision model runs on is a 409 {error, needsForce} without force, and with
// it decisions turn off. The built-in host (`providers`) is every endpoint on
// Language models and is edited there, so both verbs refuse it with a 400; an
// id that is not a host's slug, or names no host, is a 404. Admins only.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use talaria_api_facades::decide::config::{IN_USE, label_taken, meta_of, remove_host, repoint};
use talaria_api_facades::decide::hosts::{endpoints, host_public, may_lend};
use talaria_api_facades::decide::{self, ALL_WIRES, BUILTIN_HOST};
use talaria_api_facades::gateway::registry::list_endpoints;
use talaria_api_facades::gateway::settings::UpdateError;
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    optional_boolean_member, optional_enum_member, parse, present_nullable_max_string_member,
};
use talaria_error::{house_error, object_or_400};
use talaria_session::{actor_of, require_admin};
use talaria_state::AppState;

use super::admin_decide_hosts::{
    audit_view, check_borrow, http_url, path_host, route_path, trimmed,
};

/// The fold's word for "no such host" — answered as the 404, not a 400.
const MISSING: &str = "not found";

const BUILT_IN: &str =
    "Your language models is built in: its endpoints and their keys are edited on Language models.";

/// A 400 with this route's own sentence.
fn bad(msg: &str) -> Response {
    house_error(StatusCode::BAD_REQUEST, msg)
}

pub async fn put(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let Some(id) = path_host(&id).map(String::from) else {
        return Ok(house_error(StatusCode::NOT_FOUND, MISSING));
    };
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    if id == BUILTIN_HOST {
        return Ok(bad(BUILT_IN));
    }
    let label = match present_nullable_max_string_member(obj, "label", 60).map(trimmed) {
        Ok(v) => v.flatten(),
        Err(msg) => return Ok(bad(&msg)),
    };
    let url = match present_nullable_max_string_member(obj, "url", 500).map(trimmed) {
        Ok(Some(Some(u))) => match http_url(&u) {
            Ok(u) => Some(u),
            Err(msg) => return Ok(bad(&msg)),
        },
        Ok(Some(None)) => return Ok(bad("A host's URL can be changed, not removed.")),
        Ok(None) => None,
        Err(msg) => return Ok(bad(&msg)),
    };
    let wire = match optional_enum_member(obj, "wire", &ALL_WIRES) {
        Ok(v) => v,
        Err(msg) => return Ok(bad(&msg)),
    };
    let path = match present_nullable_max_string_member(obj, "path", 200).map(trimmed) {
        Ok(Some(p)) => match route_path(p) {
            Ok(p) => Some(p),
            Err(msg) => return Ok(bad(&msg)),
        },
        Ok(None) => None,
        Err(msg) => return Ok(bad(&msg)),
    };
    // An empty key is the masked field coming back untouched: it keeps.
    let api_key = match present_nullable_max_string_member(obj, "apiKey", 500).map(trimmed) {
        Ok(v) => v.flatten(),
        Err(msg) => return Ok(bad(&msg)),
    };
    let remove_key = match optional_boolean_member(obj, "removeKey") {
        Ok(v) => v.unwrap_or(false),
        Err(msg) => return Ok(bad(&msg)),
    };
    let key_from: Option<Option<String>> = match obj.get("keyFrom") {
        None => None,
        Some(serde_json::Value::Null) => Some(None),
        Some(_) => match talaria_body::optional_uuid_member(obj, "keyFrom") {
            Ok(v) => Some(v.map(|k| k.to_ascii_lowercase())),
            Err(msg) => return Ok(bad(&msg)),
        },
    };
    if remove_key && api_key.is_some() {
        return Ok(bad("Send apiKey or removeKey, not both."));
    }
    if api_key.is_some() && matches!(key_from, Some(Some(_))) {
        return Ok(bad("Send apiKey or keyFrom, not both: a host has one key."));
    }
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
    let eps = list_endpoints(&state.pg).await.unwrap_or_default();
    let written = decide::update_state(&state.pg, |s| {
        let Some(mut h) = s.hosts.get(&id).cloned() else {
            return Err(MISSING.into());
        };
        let Some(meta) = meta_of(&h.preset) else {
            return Err("This build does not know this host's preset.".into());
        };
        if let Some(l) = &label {
            if label_taken(s, l, Some(&id)) {
                return Err(format!("A decision host is already called \"{l}\"."));
            }
            h.label = l.clone();
        }
        // A KEY WAS SAVED FOR THE ORIGIN THE HOST POINTED AT: a URL at
        // another one drops it (a key in this same PUT is written below).
        let mut key_dropped = false;
        if let Some(u) = &url {
            if !meta.needs_url() {
                return Err(format!("{}'s address is fixed.", meta.label));
            }
            key_dropped = repoint(s, &id, &mut h, Some(u.clone()));
        }
        if (wire.is_some() || path.is_some()) && !meta.needs_wire {
            return Err("Only a custom endpoint declares its wire and path.".into());
        }
        if let Some(w) = &wire {
            h.wire = Some(w.clone());
        }
        if let Some(p) = &path {
            h.path = p.clone();
        }
        // A key that changes hands stops being the v1 one.
        if let Some(c) = &sealed {
            s.keys.insert(id.clone(), c.clone());
            h.key_from = None;
            h.legacy_key = false;
        }
        if remove_key {
            s.keys.remove(&id);
            h.legacy_key = false;
        }
        match &key_from {
            Some(Some(from)) => {
                check_borrow(meta, &h, from, &eps)?;
                h.key_from = Some(from.clone());
                s.keys.remove(&id);
                h.legacy_key = false;
            }
            Some(None) => h.key_from = None,
            None => {
                // A URL that moved the host off its lending endpoint's origin
                // ends the borrowing: the key was saved for that origin.
                if let Some(from) = h.key_from.clone()
                    && !eps
                        .iter()
                        .find(|e| e.id == from)
                        .is_some_and(|e| may_lend(meta, &h, e))
                    && url.is_some()
                {
                    h.key_from = None;
                    key_dropped = true;
                }
            }
        }
        let audit = audit_view(&h, s.has_key(&id));
        s.hosts.insert(id.clone(), h);
        Ok((audit, key_dropped))
    })
    .await;
    let ((audit, key_dropped), s) = match written {
        Ok(done) => done,
        Err(UpdateError::Refused(msg)) if msg == MISSING => {
            return Ok(house_error(StatusCode::NOT_FOUND, MISSING));
        }
        Err(UpdateError::Refused(msg)) => return Ok(bad(&msg)),
        Err(UpdateError::Db(e)) => {
            return Ok(talaria_error::internal(
                "[admin] decide host write failed",
                e,
            ));
        }
    };
    // WHAT WAS READ FROM THE HOST AS IT WAS is not its answer now: a Test
    // result and a catalog measured at another URL, wire, path or key would
    // read as current (and a catalog-stated route would keep routing by the
    // old one), so they go. A label alone keeps both.
    let key_changed = sealed.is_some() || remove_key || key_from.is_some() || key_dropped;
    if url.is_some() || wire.is_some() || path.is_some() || key_changed {
        decide::catalog::forget_host(&state.pg, &id).await;
        decide::probe::forget_host(&state.pg, &id).await;
    }
    let host_label = s
        .hosts
        .get(&id)
        .map(|h| h.label.clone())
        .unwrap_or_default();
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "settings.decide.host.update",
            target_type: "settings",
            target_id: Some(&id),
            target_label: Some(&host_label),
            before: None,
            after: Some(json!({
                "host": audit,
                "keyChanged": key_changed,
            })),
        },
    )
    .await;
    let eps = endpoints(&state, &s).await;
    Ok(Json(json!({ "host": host_public(&s, &id, &eps) })).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let Some(id) = path_host(&id).map(String::from) else {
        return Ok(house_error(StatusCode::NOT_FOUND, MISSING));
    };
    if id == BUILTIN_HOST {
        return Ok(house_error(StatusCode::BAD_REQUEST, BUILT_IN));
    }
    let force = uri
        .query()
        .map(|q| q.split('&').any(|pair| pair == "force=1"))
        .unwrap_or(false);
    let written = decide::update_state(&state.pg, |s| {
        let label = s.hosts.get(&id).map(|h| h.label.clone());
        if remove_host(s, &id, force)? {
            Ok(label.unwrap_or_default())
        } else {
            Err(MISSING.into())
        }
    })
    .await;
    let label = match written {
        Ok((label, _)) => label,
        Err(UpdateError::Refused(msg)) if msg == MISSING => {
            return Ok(house_error(StatusCode::NOT_FOUND, MISSING));
        }
        Err(UpdateError::Refused(msg)) if msg == IN_USE => {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({ "error": msg, "needsForce": true })),
            )
                .into_response());
        }
        Err(UpdateError::Refused(msg)) => {
            return Ok(house_error(StatusCode::BAD_REQUEST, &msg));
        }
        Err(UpdateError::Db(e)) => {
            return Ok(talaria_error::internal(
                "[admin] decide host delete failed",
                e,
            ));
        }
    };
    // What was this host's alone goes with it: its cached catalog and its
    // kept Test results.
    decide::catalog::forget_host(&state.pg, &id).await;
    decide::probe::forget_host(&state.pg, &id).await;
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "settings.decide.host.delete",
            target_type: "settings",
            target_id: Some(&id),
            target_label: Some(&label),
            before: None,
            after: Some(json!({ "forced": force })),
        },
    )
    .await;
    Ok(Json(json!({ "ok": true })).into_response())
}
