// /api/admin/decide. The decision-model port's one config row (admin).
// GET → the presets hosts are made from (in the registry's pinned order, none
// recommended), the hosts (every key redacted to `hasKey`, a borrowed one to
// its endpoint's id and name), the pick (`use`, null = Off) and its status
// (`useStatus`: off, ready, unusable or host-removed, with the reason), the
// time budget, the cached catalogs and Test results (no live call is made),
// and the SITE CENSUS (every place in Talaria that asks a decision model
// anything, with each site's cost, the models that answered it, and the rooms
// behind the per-channel gate). GET ?view=pick → only {use, useStatus,
// hostLabel, endpointName}: the pick in words, for a tile that must not run
// the census's ledger aggregate. PUT { use: {host, endpoint?, model?} | null,
// timeoutMs?: int | null } → set the pick (null = Off) and the budget (null =
// the default), answering {use, timeoutMs, useStatus}; a host or endpoint that
// names nothing is a 400 sentence, and a body with neither is a 400. PUT
// { site: { id, on?, floor? } } switches one site over and sets the certainty
// it acts at — handled on its own and answering {sites}, because "which
// model" and "which of our judgments run on it" are different writes and
// should not share an audit entry. A site whose switch lives on another
// surface (the guardrail rule toggles, the rerank provider picker) is refused
// there with the sentence naming where it is. POST { action: "rows", site,
// limit? } → the ledger rows behind one site's percentage, disagreements
// first; readable whatever the config says, because an operator who just
// switched decisions off is exactly the person who needs to read why. Hosts
// are added, edited, listed and tested under /api/admin/decide/hosts, and the
// Language-models endpoints that may lend one a key are listed by
// /api/admin/decide/lenders.
//
// AND THE SENTENCE IS THE PROVIDER'S OWN. The first real configuration of the
// decision model failed on a `model` of `jev` instead of `jev-latest`: a
// free-text field whose shortest plausible value is wrong, a Test button that
// answered with our generic "did not answer, or answered in a shape we do not
// recognize", and a `400 Unknown model: jev` sitting unread in the response
// body. A host's catalog is read so the pick is a list rather than a guess,
// and its Test renders every refusal verbatim.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use talaria_api_facades::decide::config::meta_of;
use talaria_api_facades::decide::hosts::{Endpoints, endpoints, hosts_public, pick_status};
use talaria_api_facades::decide::{self, BUILTIN_HOST, DecideState, Pick, shadow, sites};
use talaria_api_facades::gateway::settings::UpdateError;
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{NumKind, enum_member, optional_number_member, parse};
use talaria_error::{house_error, object_or_400};
use talaria_session::{actor_of, require_admin};
use talaria_state::AppState;

/// THE PICK IN WORDS — pure: what it is, whether it can be asked (and why
/// not), and the names a person reads it by. The host's label (the built-in
/// host's for a pick on Your language models), and the Language-models
/// endpoint's name for a pick that names one. A host that is gone has no
/// label; `useStatus` says it was removed.
pub(crate) fn pick_view(s: &DecideState, eps: &Endpoints) -> Value {
    let label = s.pick.as_ref().and_then(|p| {
        if p.host == BUILTIN_HOST {
            meta_of(BUILTIN_HOST).map(|m| m.label.to_string())
        } else {
            s.hosts.get(&p.host).map(|h| h.label.clone())
        }
    });
    let endpoint = s
        .pick
        .as_ref()
        .filter(|p| p.host == BUILTIN_HOST)
        .and_then(|p| p.endpoint.as_deref())
        .and_then(|id| eps.by_id(id))
        .map(|e| e.name.clone());
    json!({
        "use": s.pick,
        "useStatus": pick_status(s, eps),
        "hostLabel": label,
        "endpointName": endpoint,
    })
}

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let s = decide::get_state(&state.pg).await;
    let eps = endpoints(&state, &s).await;
    // THE LIGHT READ. The overview's Models tile says which decision model
    // answers; it must not pay for the census below (a GROUP BY over the
    // shadow ledger) on every overview load.
    if q.get("view").map(String::as_str) == Some("pick") {
        return Ok(Json(pick_view(&s, &eps)).into_response());
    }
    Ok(Json(json!({
        // In the registry's pinned order: Off, Cloud A–Z, Self-hosted A–Z,
        // Custom, the built-in host. Nothing is ordered or flagged as
        // recommended.
        "presets": decide::presets_public(),
        "wires": decide::ALL_WIRES,
        "hosts": hosts_public(&s, &eps),
        "use": s.pick,
        "useStatus": pick_status(&s, &eps),
        "timeoutMs": s.timeout_ms,
        "defaultTimeoutMs": decide::config::DEFAULT_TIMEOUT_MS,
        // Cached only: the GET never asks a host anything.
        "catalogs": Value::Object(decide::catalog::cached(&state.pg).await),
        "probes": decide::probe::read_public(&state.pg).await,
        // THE MEASUREMENT, per wired site. Empty until a site has run
        // comparisons, which is every install by default — a model being
        // picked is not the same as a site being switched over, and this
        // block is the evidence a person reads before switching one.
        "shadow": shadow::shadow_value(shadow::shadow_report(&state.pg).await),
        // THE CENSUS. Every place in Talaria that asks a decision model
        // anything, what it does with the answer, where it is switched on, and
        // the floor it acts at - so "where is this being used" has one
        // complete answer rather than a grep.
        "sites": sites::sites_public(&state.pg).await,
        // THE ROOMS BEHIND `channel-speech`. Its second gate is per-channel by
        // necessity — a room where unprompted agent speech is wrong has to be
        // able to opt out without the capability coming off everywhere — but
        // that made it the one control an admin could not SEE from here, and
        // "which rooms would start talking if I flip this" is the question
        // somebody asks immediately before flipping it. Read-only: the switch
        // itself stays in the room's own settings, because two spellings of one
        // switch is how they come to disagree.
        "speechRooms": speech_rooms(&state.pg).await,
    }))
    .into_response())
}

/// The channels whose own switch would let an agent speak unprompted, with
/// whether they have an agent to do it. Read-only, and capped: this answers
/// "how many and which" at a glance, not "browse every room".
async fn speech_rooms(pg: &sqlx::PgPool) -> serde_json::Value {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "select c.id::text, c.name, count(a.agent_model)::bigint \
           from channels c \
           left join channel_agents a on a.channel_id = c.id \
          where c.agent_initiative and c.archived_at is null and c.kind <> 'dm' \
          group by c.id, c.name \
          order by count(a.agent_model) desc, c.name \
          limit 50",
    )
    .fetch_all(pg)
    .await
    .unwrap_or_default();
    json!(
        rows.iter()
            .map(|(id, name, agents)| json!({
                "id": id,
                "name": name,
                // A room with no agents cannot speak however its switch reads,
                // so the count is what makes the list honest rather than
                // alarming.
                "agents": agents,
            }))
            .collect::<Vec<_>>()
    )
}

/// READ THE PICK A PUT NAMES: null (Off) or `{host, endpoint?, model?}`.
fn parse_use(v: &Value) -> Result<Option<Pick>, String> {
    let o = match v {
        Value::Null => return Ok(None),
        Value::Object(o) => o,
        _ => return Err("use must be an object, or null to switch decisions off".into()),
    };
    let host = talaria_body::string_member(o, "host", 1, 40)?;
    let endpoint =
        talaria_body::optional_uuid_member(o, "endpoint")?.map(|e| e.to_ascii_lowercase());
    let model = match o.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) if m.chars().count() <= 200 => {
            Some(m.trim().to_string()).filter(|m| !m.is_empty())
        }
        Some(_) => return Err("model must be a model id of at most 200 characters".into()),
    };
    Ok(Some(Pick {
        host,
        endpoint,
        model,
    }))
}

/// DOES THE PICK NAME SOMETHING? A host that exists (or the built-in one),
/// and — on the built-in host — an endpoint that exists. A sentence when not.
pub(crate) fn check_pick(s: &DecideState, p: &Pick, endpoint_ids: &[String]) -> Result<(), String> {
    if p.host == BUILTIN_HOST {
        if let Some(e) = &p.endpoint
            && !endpoint_ids.contains(e)
        {
            return Err(format!(
                "No Language-models endpoint has the id \"{e}\". Pick one of the endpoints on Language models."
            ));
        }
        return Ok(());
    }
    if p.endpoint.is_some() {
        return Err("Only a model on Your language models names an endpoint.".into());
    }
    if !s.hosts.contains_key(&p.host) {
        return Err(format!(
            "No decision host is called \"{}\". Add it first, or pick a model on one of the hosts you have.",
            p.host
        ));
    }
    Ok(())
}

pub async fn put(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;

    // -- THE SITE SWITCH ----------------------------------------------------
    //
    // Handled first and RETURNED from, because the two are different writes:
    // `decide_config` says which model, `decide_sites` says which of Talaria's
    // own judgments run on it and at what certainty. A single body setting
    // both would make "switch this site on" and "change model" the same audit
    // entry.
    if let Some(site) = obj.get("site") {
        let Some(site) = site.as_object() else {
            return Ok(house_error(
                StatusCode::BAD_REQUEST,
                "site must be an object",
            ));
        };
        let id = match talaria_body::string_member(site, "id", 1, 80) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        let on = match site.get("on") {
            Some(_) => match talaria_body::boolean_member(site, "on") {
                Ok(v) => Some(v),
                Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
            },
            None => None,
        };
        let floor = match optional_number_member(site, "floor", NumKind::Float, 0.0, 1.0) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        };
        // A site whose switch lives on another surface refuses HERE with the
        // sentence naming where it is - a second spelling of one switch is how
        // the two come to disagree.
        if let Err(msg) = sites::set_site(&state.pg, &id, on, floor).await {
            return Ok(house_error(StatusCode::BAD_REQUEST, &msg));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor_of(&user),
                action: "settings.decide.site",
                target_type: "settings",
                target_id: Some("decide"),
                target_label: Some(&id),
                before: None,
                after: Some(json!({ "on": on, "floor": floor })),
            },
        )
        .await;
        return Ok(Json(json!({ "sites": sites::sites_public(&state.pg).await })).into_response());
    }

    // -- THE PICK AND THE BUDGET --------------------------------------------
    //
    // Nothing else is written here: a host's URL, wire and key are its own
    // (/api/admin/decide/hosts/{id}). A body naming neither is refused rather
    // than written — a save is what writes an upgraded v1 row, and an empty
    // one must not.
    if !obj.contains_key("use") && !obj.contains_key("timeoutMs") {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            "Send use (the pick, or null for Off), timeoutMs, or site.",
        ));
    }
    let pick = match obj.get("use") {
        None => None,
        Some(v) => match parse_use(v) {
            Ok(p) => Some(p),
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        },
    };
    // null asks for the default (G8); a number is the budget.
    let timeout_ms: Option<Option<i64>> = match obj.get("timeoutMs") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => match optional_number_member(obj, "timeoutMs", NumKind::Int, 250.0, 60_000.0) {
            Ok(v) => v.map(|t| Some(t as i64)),
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        },
    };
    let endpoint_ids: Vec<String> =
        talaria_api_facades::gateway::registry::list_endpoints(&state.pg)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.id)
            .collect();
    let written = decide::update_state(&state.pg, |s| {
        if let Some(p) = pick {
            if let Some(p) = &p {
                check_pick(s, p, &endpoint_ids)?;
            }
            s.pick = p;
        }
        if let Some(t) = timeout_ms {
            s.timeout_ms = t;
        }
        Ok(())
    })
    .await;
    let s = match written {
        Ok(((), s)) => s,
        Err(UpdateError::Refused(msg)) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        Err(UpdateError::Db(e)) => {
            return Ok(talaria_error::internal(
                "[admin] decide config write failed",
                e,
            ));
        }
    };

    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "settings.decide",
            target_type: "settings",
            target_id: Some("decide"),
            target_label: None,
            before: None,
            after: Some(json!({
                "use": s.pick,
                "timeoutMs": s.timeout_ms,
            })),
        },
    )
    .await;

    let eps = endpoints(&state, &s).await;
    Ok(Json(json!({
        "use": s.pick,
        "timeoutMs": s.timeout_ms,
        "useStatus": pick_status(&s, &eps),
    }))
    .into_response())
}

pub async fn post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    require_admin(&state, &headers).await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    // One action. A host is tested at /api/admin/decide/hosts/{id}/test and
    // its models read at …/models.
    if let Err(msg) = enum_member(obj, "action", &["rows"]) {
        return Ok(house_error(StatusCode::BAD_REQUEST, &msg));
    }

    // READ THE LEDGER WHATEVER THE CONFIG SAYS. An operator who turned the
    // provider off after a bad week is exactly the person who needs to read
    // why — gating this on the pick would hide the evidence behind the switch
    // the evidence is about.
    let site = match talaria_body::string_member(obj, "site", 1, 80) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    if sites::def_of(&site).is_none() {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            &format!("\"{site}\" is not a decision site"),
        ));
    }
    let limit = match optional_number_member(obj, "limit", NumKind::Int, 1.0, 200.0) {
        Ok(v) => v.unwrap_or(25.0),
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    Ok(Json(json!({
        "ok": true,
        "site": site,
        "rows": shadow::site_rows(&state.pg, &site, limit as i64).await,
    }))
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use talaria_api_facades::decide::NoAnswer;
    use talaria_api_facades::gateway::registry::LlmEndpoint;

    #[test]
    fn a_refusal_carries_the_providers_own_words_and_a_tag_the_panel_can_branch_on() {
        // The sentence a person reads has to be the ENDPOINT'S. This is the
        // literal case that produced the fix: `model` was `jev`, TypeSafe
        // answered 400 with `Unknown model: jev`, and the panel said nothing
        // about it.
        let refused = NoAnswer::Refused {
            status: 400,
            message: "Unknown model: jev".into(),
        };
        assert_eq!(refused.kind(), "refused");
        let sentence = refused.sentence();
        assert!(sentence.contains("Unknown model: jev"), "{sentence}");
        assert!(
            sentence.contains("400"),
            "the status is context: {sentence}"
        );

        // And every kind is a distinct tag — the panel styles an unreachable
        // host differently from a refusal, and matching on prose would break
        // the moment a sentence is reworded.
        let kinds = [
            NoAnswer::NotConfigured.kind(),
            NoAnswer::Unusable("x".into()).kind(),
            NoAnswer::Unreachable("x".into()).kind(),
            refused.kind(),
            NoAnswer::Declined(String::new()).kind(),
            NoAnswer::Unreadable.kind(),
        ];
        let mut sorted = kinds.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), kinds.len(), "two kinds share a tag");
        for k in kinds {
            assert!(!k.is_empty());
        }
        // The not-configured sentence is the one the route sends before it
        // ever dispatches, so it must stand on its own.
        assert!(
            NoAnswer::NotConfigured
                .sentence()
                .contains("No decision model"),
        );
    }

    #[test]
    fn the_census_covers_every_site_the_panel_can_switch_and_names_where_the_others_live() {
        // The panel renders a checkbox for a site it can switch and a sentence
        // for one it cannot. A site that is neither would render a dead
        // control, so every entry must answer the question one way.
        let mut switchable = 0;
        for s in sites::DECIDE_SITES {
            match s.switch_lives_at {
                None => switchable += 1,
                Some(w) => assert!(
                    !w.trim().is_empty(),
                    "{} says its switch is elsewhere without saying where",
                    s.id
                ),
            }
        }
        assert!(
            switchable >= 3,
            "the panel owns at least the three wired sites"
        );
        // And `set_site` refuses the ones it does not own rather than writing a
        // second switch beside the real one.
        for s in sites::DECIDE_SITES
            .iter()
            .filter(|s| s.switch_lives_at.is_some())
        {
            assert!(
                sites::def_of(s.id).is_some_and(|d| d.switch_lives_at.is_some()),
                "{} must stay refused by set_site",
                s.id
            );
        }
    }

    fn state_with(hosts: &[(&str, &str)]) -> DecideState {
        let mut s = DecideState::default();
        for (id, preset) in hosts {
            s.hosts.insert(
                id.to_string(),
                decide::Host {
                    preset: preset.to_string(),
                    label: id.to_string(),
                    ..Default::default()
                },
            );
        }
        s
    }

    #[test]
    fn a_pick_that_names_nothing_is_a_sentence_and_one_that_names_something_passes() {
        let s = state_with(&[("typesafe", "typesafe")]);
        let eps = vec!["0b4f3c1e-0000-4000-8000-000000000001".to_string()];
        let pick = |host: &str, endpoint: Option<&str>| Pick {
            host: host.into(),
            endpoint: endpoint.map(String::from),
            model: Some("m".into()),
        };
        assert_eq!(check_pick(&s, &pick("typesafe", None), &eps), Ok(()));
        assert_eq!(check_pick(&s, &pick(BUILTIN_HOST, None), &eps), Ok(()));
        assert_eq!(
            check_pick(&s, &pick(BUILTIN_HOST, Some(&eps[0])), &eps),
            Ok(())
        );
        let no_host = check_pick(&s, &pick("lab", None), &eps).unwrap_err();
        assert!(
            no_host.contains("No decision host is called \"lab\""),
            "{no_host}"
        );
        let no_ep = check_pick(
            &s,
            &pick(BUILTIN_HOST, Some("0b4f3c1e-0000-4000-8000-0000000000ff")),
            &eps,
        )
        .unwrap_err();
        assert!(no_ep.contains("No Language-models endpoint"), "{no_ep}");
        assert!(check_pick(&s, &pick("typesafe", Some(&eps[0])), &eps).is_err());
    }

    #[test]
    fn the_put_reads_use_as_a_pick_or_null_and_refuses_anything_else() {
        assert_eq!(parse_use(&json!(null)), Ok(None));
        assert_eq!(
            parse_use(
                &json!({"host": "providers", "endpoint": "0B4F3C1E-0000-4000-8000-000000000001", "model": " llama3:8b "})
            ),
            Ok(Some(Pick {
                host: "providers".into(),
                endpoint: Some("0b4f3c1e-0000-4000-8000-000000000001".into()),
                model: Some("llama3:8b".into()),
            }))
        );
        assert!(parse_use(&json!("typesafe")).is_err());
        assert!(
            parse_use(&json!({"model": "m"})).is_err(),
            "a host is required"
        );
        assert!(parse_use(&json!({"host": "t", "endpoint": "not-a-uuid"})).is_err());
        assert!(parse_use(&json!({"host": "t", "model": 7})).is_err());
    }

    fn ep(id: &str, name: &str) -> LlmEndpoint {
        LlmEndpoint {
            id: id.into(),
            name: name.into(),
            provider: "custom".into(),
            base_url: Some("http://o:11434/v1".into()),
            class: "local".into(),
            api_key_env: None,
            context_length: None,
            models: vec!["llama3:8b".into()],
            price_in_per_mtok: None,
            price_out_per_mtok: None,
            model_prices: Value::Null,
            auto_prices: Value::Null,
            request_defaults: Value::Null,
            model_efforts: Value::Null,
        }
    }

    #[test]
    fn the_pick_view_names_the_host_and_endpoint_and_says_nothing_else() {
        let e1 = "0b4f3c1e-0000-4000-8000-000000000001";
        let eps = Endpoints {
            list: vec![ep(e1, "ollama")],
            lending: Default::default(),
        };
        // Off: no pick, no names.
        let off = pick_view(&DecideState::default(), &eps);
        assert_eq!(
            off,
            json!({"use": null, "useStatus": {"state": "off"}, "hostLabel": null, "endpointName": null})
        );
        // A host an operator added: its label.
        let mut s = state_with(&[("lab", "custom")]);
        s.hosts.get_mut("lab").unwrap().label = "Lab Ollama".into();
        s.pick = Some(Pick {
            host: "lab".into(),
            endpoint: None,
            model: Some("clef:27b".into()),
        });
        let lab = pick_view(&s, &eps);
        assert_eq!(lab["hostLabel"], json!("Lab Ollama"));
        assert_eq!(lab["endpointName"], Value::Null);
        assert_eq!(lab["use"]["model"], json!("clef:27b"));
        // Your language models, endpoint form: the built-in label and the
        // endpoint's name.
        s.pick = Some(Pick {
            host: BUILTIN_HOST.into(),
            endpoint: Some(e1.into()),
            model: Some("llama3:8b".into()),
        });
        let builtin = pick_view(&s, &eps);
        assert_eq!(builtin["hostLabel"], json!("Your language models"));
        assert_eq!(builtin["endpointName"], json!("ollama"));
        assert_eq!(builtin["useStatus"], json!({"state": "ready"}));
        // A removed host: no label, and the status says so.
        s.pick = Some(Pick {
            host: "gone".into(),
            endpoint: None,
            model: Some("m".into()),
        });
        let gone = pick_view(&s, &eps);
        assert_eq!(gone["hostLabel"], Value::Null);
        assert_eq!(gone["useStatus"]["state"], json!("host-removed"));
        // Exactly these four members: the tile's read carries no census.
        assert_eq!(gone.as_object().map(|o| o.len()), Some(4), "{gone}");
    }
}
