// EACH HOST'S LIVE CATALOG — asked of the host itself, with the rule its
// preset states (`CatalogSpec`: where, with or without a key, which member
// holds the rows, which field is the id, which rows are decision models), and
// cached a day under `app_settings.decide_catalog` so the page reads it without
// a live call.
//
// DETECTED, NOT ENUMERATED. A list we maintain goes stale the week a host
// ships a model; the host's own catalog does not. Where a host publishes none,
// its documented ids are offered instead, with the page that documents them.
// A catalog may say yes, never no: a model it does not list can still be
// typed and used, because hosts serve more than their catalogs say.
//
// A FAILED READ IS A NOTE IN THE HOST'S OWN WORDS, quoted through the
// gateway's one quote (`quote_refusal`: key-shaped spans redacted before the
// 300-character clip, and the key this read sent struck by value) before it is
// cached — the cache is a durable row, and an error can echo a key. A failed
// refresh keeps the last good list beside the note. A 404 keeps one next step
// after the quote, because "Not Found" alone does not say what to do: the host
// publishes no catalog at that path, and its model ids come from its docs.
//
// A CATALOG THAT CARRIES NO MARKER AT ALL IS LISTED WHOLE, WITH A CAVEAT. A
// filter reads a member the host was seen setting (Ollama's `capabilities`,
// LM Studio's `type`); where no row carries that member, the catalog said
// nothing about which models decide, and filtering it would read as "this
// server has no decision models". Every row is listed instead, and the reply's
// `caveat` says why.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use talaria_gateway::params::now_ms;
use talaria_gateway::provider::{CatalogModel, quote_refusal};
use talaria_gateway::registry::list_endpoints;
use talaria_gateway::settings::{get_setting, get_setting_hot, update_setting_locked};
use talaria_retrieval_http::HttpFetch;
use talaria_state::AppState;

use crate::NoAnswer;
use crate::config::{
    BUILTIN_HOST, CatalogAuth, CatalogFilter, CatalogRead, CatalogSpec, CatalogUrl, Container,
    DecideProviderMeta, DecideState, Host, WIRE_CHAT, WIRE_DECISIONS, WIRE_PREDICT, WIRE_SYSTEMONE,
    host_wire, meta_of,
};
use crate::hosts::{host_key, join};
use crate::wire;

pub const CATALOG_KEY: &str = "decide_catalog";

/// A day: hosts add models continuously and change one almost never.
pub const CATALOG_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// At most this many models per host (DeepInfra's full list is ~480 KB; the
/// rows that are decision models are a handful).
pub const MAX_MODELS: usize = 500;

/// THE CUSTOM ENDPOINT'S READERS, by the wire it declares — the documented
/// catalog of that wire, tried in order, and the reply says which answered.
/// System One's `/v1/models` (`models` or `data`); OpenAI Decisions'
/// `/v1/models` (OpenAI's list format, the one Vercel's gateway serves); chat's
/// `/models`; a classifier's `/info`. A custom endpoint's list is read whole:
/// nothing about an unknown server says which field would mark a decision
/// model.
pub fn custom_specs(wire: &str) -> Vec<CatalogSpec> {
    let list = |path: &'static str, fixture: &'static str| CatalogSpec {
        url: CatalogUrl::Relative(path),
        auth: CatalogAuth::Public,
        read: CatalogRead::List {
            container: Container::Any,
            id_field: None,
            filter: None,
            route_field: None,
            facts: &[],
        },
        fixture,
    };
    match wire {
        WIRE_SYSTEMONE => vec![list("/v1/models", "tests/fixtures/typesafe-openapi.json")],
        WIRE_DECISIONS => vec![list(
            "/v1/models",
            "tests/fixtures/catalog/vercel-models.json",
        )],
        WIRE_CHAT => vec![list("/models", "tests/fixtures/catalog/openrouter.json")],
        WIRE_PREDICT => vec![CatalogSpec {
            url: CatalogUrl::Relative("/info"),
            auth: CatalogAuth::Public,
            read: CatalogRead::TeiInfo,
            fixture: "tests/fixtures/tei-openapi.json",
        }],
        _ => Vec::new(),
    }
}

// ── Reading a reply ──────────────────────────────────────────────────────────

fn text(row: &Value, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn passes(row: &Value, id: &str, route: Option<&str>, filter: CatalogFilter) -> bool {
    match filter {
        CatalogFilter::ArrayContains(field, want) => row
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(want))),
        CatalogFilter::FieldEq(field, want) => row.get(field).and_then(Value::as_str) == Some(want),
        CatalogFilter::IdPrefix(prefix) => id.starts_with(prefix),
        CatalogFilter::RouteStated => route.is_some(),
    }
}

/// The member a filter reads off a row as its marker, where it reads one: a
/// catalog in which no row carries it has said nothing either way.
fn marker(filter: CatalogFilter) -> Option<&'static str> {
    match filter {
        CatalogFilter::ArrayContains(field, _) | CatalogFilter::FieldEq(field, _) => Some(field),
        CatalogFilter::IdPrefix(_) | CatalogFilter::RouteStated => None,
    }
}

/// The facts a host states about one model, by the members its spec names:
/// only where it states them (a null, an empty string, an empty list says
/// nothing).
fn facts_of(row: &Value, members: &[&str]) -> Value {
    let mut m = Map::new();
    for k in members {
        let Some(v) = row.get(*k) else { continue };
        if says_something(v) {
            m.insert((*k).to_string(), v.clone());
        }
    }
    Value::Object(m)
}

/// Whether a member states anything: a null, an empty string and an empty
/// list say nothing. One rule for a fact and for a filter's marker, so a
/// catalog whose every `capabilities` is `[]` (or `type` is `""`) is listed
/// whole with the caveat, not filtered to no models.
fn says_something(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => true,
    }
}

/// A per-model route a catalog states: a string, or — where it lists several
/// endpoints — the decisions route, never simply the first. That is exactly
/// the documented route (`DECISIONS_ROUTE`), not any entry that merely
/// mentions the word or ends in it: `/api/alpha/decisions-preview` or an
/// `/api/v1/decisions` of another shape would be a route nobody validated
/// the System One body against.
fn route_in(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .find(|r| is_decisions_route(r))
            .map(str::to_string),
        _ => None,
    }
}

/// The decisions route OpenRouter's catalog names in a row's `endpoints`
/// (or-submit-a-decisions-request.md; every row of the committed capture that
/// serves decisions lists it). The only catalog that states a per-model route
/// today: another host's would be named here, from its docs, before a row of
/// it could route anywhere.
pub const DECISIONS_ROUTE: &str = "/api/alpha/decisions";

fn is_decisions_route(route: &str) -> bool {
    route.trim().trim_end_matches('/') == DECISIONS_ROUTE
}

/// One catalog row as a client sees it: `id` always, the rest only where the
/// host said it.
fn row_json(
    id: &str,
    name: Option<String>,
    description: Option<String>,
    released: Option<String>,
    route: Option<String>,
    facts: Value,
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    for (k, v) in [
        ("name", name),
        ("description", description),
        ("released", released),
        ("route", route),
    ] {
        if let Some(v) = v {
            m.insert(k.into(), json!(v));
        }
    }
    m.insert("facts".into(), facts);
    Value::Object(m)
}

/// The rows of a list reply, from the member its container names.
fn rows_of(v: &Value, container: Container) -> Vec<Value> {
    let member = |o: &Map<String, Value>, k: &str| -> Vec<Value> {
        o.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    match (container, v) {
        (Container::BareArray | Container::Any, Value::Array(a)) => a.clone(),
        (Container::Models, Value::Object(o)) => member(o, "models"),
        (Container::Data, Value::Object(o)) => member(o, "data"),
        (Container::Any, Value::Object(o)) => {
            let models = member(o, "models");
            if models.is_empty() {
                member(o, "data")
            } else {
                models
            }
        }
        _ => Vec::new(),
    }
}

/// READ A LIST CATALOG by its spec. The container and the id field vary
/// independently across hosts, so each is stated rather than guessed; `id`
/// before `name` where the spec leaves it open, because where a catalog
/// carries both, `name` is a display name and a request naming it is refused.
/// A bare list of strings is a legitimate answer for a custom endpoint.
/// Duplicates collapse, first spelling wins.
pub fn read_list(
    v: &Value,
    container: Container,
    id_field: Option<&str>,
    filter: Option<CatalogFilter>,
    route_field: Option<&str>,
) -> Vec<Value> {
    read_rows(&rows_of(v, container), id_field, filter, route_field, &[])
}

fn read_rows(
    rows: &[Value],
    id_field: Option<&str>,
    filter: Option<CatalogFilter>,
    route_field: Option<&str>,
    facts: &[&str],
) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for row in rows {
        let id = match row {
            Value::String(s) => s.trim().to_string(),
            Value::Object(_) => match id_field {
                Some(f) => text(row, f),
                None => text(row, "id").or_else(|| text(row, "name")),
            }
            .unwrap_or_default(),
            _ => String::new(),
        };
        if id.is_empty() || seen.contains(&id) {
            continue;
        }
        let route = route_field.and_then(|f| route_in(row.get(f)));
        if let Some(f) = filter
            && !passes(row, &id, route.as_deref(), f)
        {
            continue;
        }
        seen.insert(id.clone());
        out.push(row_json(
            &id,
            text(row, "name").filter(|n| *n != id),
            text(row, "description"),
            text(row, "release_date").or_else(|| text(row, "created_at")),
            route,
            facts_of(row, facts),
        ));
        if out.len() >= MAX_MODELS {
            break;
        }
    }
    out
}

/// READ TEI'S `/info`: the one model the server was started with, what kind
/// of head it is, its labels in id order, and whether the predict wire reads
/// them (`wire::reads_labels`) — said before anyone picks a classifier whose
/// every answer would come back unreadable.
pub fn read_tei_info(v: &Value) -> Vec<Value> {
    let Some(id) = text(v, "model_id") else {
        return Vec::new();
    };
    let model_type = v.get("model_type").and_then(Value::as_object);
    let kind = model_type.and_then(|o| o.keys().next().cloned());
    let mut labels: Vec<(u64, String)> = model_type
        .and_then(|o| o.values().next())
        .and_then(|head| head.get("id2label"))
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, l)| Some((k.trim().parse().ok()?, l.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    labels.sort();
    let labels: Vec<String> = labels.into_iter().map(|(_, l)| l).collect();
    let facts = json!({
        "modelType": kind,
        "labels": labels,
        "readsLabels": wire::reads_labels(&labels),
    });
    vec![row_json(&id, None, None, None, None, facts)]
}

/// What a catalog reply reads as: its decision models, and — where the reply
/// carried no marker for its spec's filter to read — the sentence saying every
/// row is listed and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub rows: Vec<Value>,
    pub caveat: Option<String>,
}

/// The caveat a catalog with no decision marker is listed with.
pub fn unmarked_caveat(field: &str) -> String {
    format!(
        "This server's catalog does not mark which models are decision models (no row carries `{field}`), so every model it lists is shown. A model that is not a decision model will fail its Test."
    )
}

/// Read a reply by a spec.
pub fn read(spec: &CatalogSpec, v: &Value) -> Listing {
    match spec.read {
        CatalogRead::List {
            container,
            id_field,
            filter,
            route_field,
            facts,
        } => {
            let rows = rows_of(v, container);
            // A marker no row carries said nothing: list every row, and say so.
            let unmarked = filter.and_then(marker).filter(|field| {
                !rows
                    .iter()
                    .any(|r| r.get(*field).is_some_and(says_something))
            });
            let filter = if unmarked.is_some() { None } else { filter };
            let listed = read_rows(&rows, id_field, filter, route_field, facts);
            let caveat = unmarked.filter(|_| !listed.is_empty()).map(unmarked_caveat);
            Listing {
                rows: listed,
                caveat,
            }
        }
        CatalogRead::TeiInfo => Listing {
            rows: read_tei_info(v),
            caveat: None,
        },
    }
}

// ── The cache ────────────────────────────────────────────────────────────────

/// Every host's cached catalog, by host id.
pub async fn cached(pg: &sqlx::PgPool) -> Map<String, Value> {
    match get_setting(pg, CATALOG_KEY, json!({})).await {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// THE ROUTE A HOST'S CACHED CATALOG STATES FOR ONE MODEL, read on the
/// dispatch path — through the settings serve window, which every writer of
/// this row drops (`update_setting_locked`).
pub async fn cached_route(pg: &sqlx::PgPool, host: &str, model: &str) -> Option<String> {
    get_setting_hot(pg, CATALOG_KEY, json!({}))
        .await
        .get(host)?
        .get("models")?
        .as_array()?
        .iter()
        .find(|m| m.get("id").and_then(Value::as_str) == Some(model))?
        .get("route")?
        .as_str()
        .map(String::from)
}

async fn write_entry(pg: &sqlx::PgPool, id: &str, entry: Option<Value>) {
    let result = update_setting_locked(pg, CATALOG_KEY, json!({}), |v| {
        if !v.is_object() {
            *v = json!({});
        }
        if let Some(o) = v.as_object_mut() {
            match &entry {
                Some(e) => {
                    o.insert(id.to_string(), e.clone());
                }
                None => {
                    o.remove(id);
                }
            }
        }
        Ok(())
    })
    .await;
    if let Err(e) = result {
        tracing::warn!("decide: the catalog cache for {id} was not written: {e}");
    }
}

/// Drop a removed host's cached catalog.
pub async fn forget_host(pg: &sqlx::PgPool, id: &str) {
    write_entry(pg, id, None).await;
}

/// The cached entry as the route answers it.
fn reply(entry: &Value) -> Value {
    let mut m = Map::new();
    m.insert(
        "models".into(),
        entry.get("models").cloned().unwrap_or_else(|| json!([])),
    );
    m.insert(
        "source".into(),
        entry.get("source").cloned().unwrap_or(Value::Null),
    );
    m.insert(
        "fetchedAt".into(),
        entry.get("at").cloned().unwrap_or(Value::Null),
    );
    for k in ["note", "caveat", "reader", "fallbackSource"] {
        if let Some(v) = entry.get(k).filter(|v| !v.is_null()) {
            m.insert(k.into(), v.clone());
        }
    }
    Value::Object(m)
}

/// The documented ids, when the live catalog cannot be read.
fn documented(meta: &DecideProviderMeta, at: i64, note: String) -> Value {
    let models: Vec<Value> = meta
        .fallback_models
        .iter()
        .map(|id| row_json(id, None, None, None, None, json!({})))
        .collect();
    json!({
        "at": at,
        "source": "documented",
        "models": models,
        "note": note,
        "fallbackSource": meta.fallback_source,
    })
}

fn fresh(entry: &Value, now: i64) -> bool {
    entry
        .get("at")
        .and_then(Value::as_i64)
        .is_some_and(|at| now - at < CATALOG_TTL_MS)
        && entry.get("note").is_none_or(Value::is_null)
}

// ── Asking ───────────────────────────────────────────────────────────────────

/// ONE HOST'S MODELS: the cached list while it is a day old or younger and
/// was read cleanly, else the host asked live (always, with `refresh`). The
/// cache write is spawned: a slow database never holds the page.
pub async fn host_models(
    state: &AppState,
    http: &HttpFetch,
    s: &DecideState,
    id: &str,
    refresh: bool,
) -> Value {
    if id == BUILTIN_HOST {
        return builtin_models(state).await;
    }
    let (Some(host), Some(meta)) = (
        s.hosts.get(id),
        s.hosts.get(id).and_then(|h| meta_of(&h.preset)),
    ) else {
        return json!({"models": [], "source": null, "fetchedAt": null});
    };
    let cache = cached(&state.pg).await.get(id).cloned();
    let now = now_ms();
    if !refresh
        && let Some(c) = &cache
        && fresh(c, now)
    {
        return reply(c);
    }
    let entry = match fetch_live(state, http, s, id, host, meta).await {
        Ok((listing, reader)) => {
            let mut e = json!({
                "at": now,
                "source": "live",
                "models": listing.rows,
                "reader": reader,
            });
            if let Some(c) = listing.caveat {
                e["caveat"] = json!(c);
            }
            e
        }
        Err(note) => match cache.filter(|c| {
            c.get("source").and_then(Value::as_str) == Some("live")
                && c.get("models")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
        }) {
            // THE LAST GOOD LIST STAYS, with the host's words beside it.
            Some(mut kept) => {
                kept["note"] = json!(note);
                kept
            }
            None => documented(meta, now, note),
        },
    };
    let (pg, id_owned, to_write) = (state.pg.clone(), id.to_string(), entry.clone());
    tokio::spawn(async move { write_entry(&pg, &id_owned, Some(to_write)).await });
    reply(&entry)
}

/// Ask the host. Ok: what its catalog read as, and which reader answered.
/// Err: the note — already quoted, redacted and with the key struck, ready to
/// be cached.
async fn fetch_live(
    state: &AppState,
    http: &HttpFetch,
    s: &DecideState,
    id: &str,
    host: &Host,
    meta: &DecideProviderMeta,
) -> Result<(Listing, String), String> {
    let specs: Vec<CatalogSpec> = if meta.needs_wire {
        match host_wire(host, meta) {
            Some(wire) => custom_specs(wire),
            None => {
                return Err("Choose which wire this endpoint speaks to read its catalog.".into());
            }
        }
    } else {
        meta.catalog.into_iter().collect()
    };
    if specs.is_empty() {
        return Err("This host publishes no decision catalog.".into());
    }
    let Some(base) = meta
        .base
        .map(String::from)
        .or_else(|| host.url.clone().filter(|u| !u.trim().is_empty()))
    else {
        return Err("This host has no URL.".into());
    };
    // A borrow that cannot be honoured reads a public catalog keyless.
    let key = host_key(state, s, id, host, meta, &base)
        .await
        .ok()
        .and_then(|(k, _)| k);
    let one = serves_one(host, meta);
    let mut last: Option<String> = None;
    let mut not_found = false;
    for spec in specs {
        not_found = false;
        if spec.auth == CatalogAuth::WithKey && key.is_none() {
            last = Some("Add a key to read this host's catalog.".into());
            continue;
        }
        let (url, path) = match spec.url {
            CatalogUrl::Relative(p) => (join(&base, p), p.to_string()),
            CatalogUrl::Absolute(u) => (u.to_string(), u.to_string()),
        };
        match wire::get_json(http, &url, key.as_deref(), s.timeout().max(5_000)).await {
            Ok(v) => {
                let listing = read(&spec, &v);
                if !listing.rows.is_empty() {
                    return Ok((listing, path));
                }
                last = Some(format!(
                    "The catalog at {path} lists no decision models this host serves."
                ));
            }
            Err(e) => {
                not_found = matches!(e, NoAnswer::Refused { status: 404, .. });
                last = Some(e.sentence());
            }
        }
    }
    Err(failed_read_note(
        &last.unwrap_or_default(),
        not_found.then(|| after_404(one)),
        key.as_deref(),
    ))
}

/// The next step a 404 on a catalog keeps after the quote.
pub const NO_CATALOG_AT_PATH: &str =
    " — this host publishes no model catalog at that path; type model ids from its docs.";

/// The next step a 404 on a classifier's `/info` keeps instead. A classifier
/// takes no model id — it answers with the one model it was started with —
/// so there is no id to type: the host itself is the pick.
pub const NO_SERVED_MODEL_AT_PATH: &str = " — this classifier does not say at that path which model it serves. It answers with the one it was started with: pick the host itself, and Test it.";

/// DOES THIS HOST SERVE ONE MODEL AND TAKE NO ID? A classifier — TEI, or a
/// custom endpoint declaring the classifier wire — answers with the model it
/// was started with, and its pick names the host alone. The tab's `servesOne`
/// is the same rule.
pub fn serves_one(host: &Host, meta: &DecideProviderMeta) -> bool {
    !meta.needs_model && host_wire(host, meta) == Some(WIRE_PREDICT)
}

/// The step a 404 leaves a person with: model ids to type from the host's
/// docs, or — on a host that serves one model — the host to pick.
pub fn after_404(serves_one: bool) -> &'static str {
    if serves_one {
        NO_SERVED_MODEL_AT_PATH
    } else {
        NO_CATALOG_AT_PATH
    }
}

/// THE NOTE A FAILED READ IS CACHED WITH: the sentence quoted (the key it
/// sent struck, key-shaped spans redacted, clipped), and — after a 404 — the
/// next step, appended AFTER the clip so a long quoted body never cuts it off.
pub fn failed_read_note(sentence: &str, next: Option<&str>, sent_key: Option<&str>) -> String {
    let mut note = quote_refusal(sentence, sent_key);
    if let Some(step) = next {
        note.push_str(step);
    }
    note
}

/// THE BUILT-IN HOST'S MODELS: every model chosen on every Language-models
/// endpoint, with what is known about its confidence — the provider's catalog
/// listing `logprobs` (a yes, never a no), and the gateway's learned store
/// recording that the endpoint rejected it (a measured no). Nothing is asked
/// live: those endpoints are refreshed on Language models.
pub async fn builtin_models(state: &AppState) -> Value {
    let eps = list_endpoints(&state.pg).await.unwrap_or_default();
    let store = get_setting(&state.pg, "model_catalog", json!({})).await;
    let confidence = ["logprobs", "top_logprobs"];
    let mut models = Vec::new();
    for ep in &eps {
        let listed = store
            .get(&ep.name)
            .and_then(|e| e.get("models"))
            .and_then(Value::as_array);
        for m in &ep.models {
            let mut facts = Map::new();
            let says = listed
                .and_then(|rows| {
                    rows.iter()
                        .filter_map(CatalogModel::from_json)
                        .find(|c| c.id == *m)
                })
                .and_then(|c| c.supported_parameters)
                .is_some_and(|ps| ps.iter().any(|p| confidence.contains(&p.as_str())));
            if says {
                facts.insert("logprobs".into(), json!("listed"));
            }
            let learned = talaria_gateway::params::learned_params_for(&state.pg, &ep.name, m).await;
            if learned.iter().any(|p| confidence.contains(&p.as_str())) {
                facts.insert("noLogprobs".into(), json!(true));
            }
            let mut row = Map::new();
            row.insert("id".into(), json!(m));
            row.insert("endpoint".into(), json!(ep.id));
            row.insert("endpointName".into(), json!(ep.name));
            row.insert("facts".into(), Value::Object(facts));
            models.push(Value::Object(row));
        }
    }
    json!({"models": models, "source": "endpoints", "fetchedAt": null})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::{fixture, fixture_text};

    fn ids(rows: &[Value]) -> Vec<&str> {
        rows.iter().filter_map(|r| r["id"].as_str()).collect()
    }

    #[test]
    fn typesafes_catalog_reads_by_its_own_field_names_with_its_date() {
        // `ModelMetadataList`'s own example, out of TypeSafe's OpenAPI
        // document: `models[].name`, NOT `data[].id`.
        let doc = fixture("tests/fixtures/typesafe-openapi.json");
        let list = &doc["components"]["schemas"]["ModelMetadataList"]["properties"]["models"]["examples"]
            [0];
        assert!(list.is_array(), "the documented example is where it was");
        let spec = meta_of("typesafe").unwrap().catalog.expect("a catalog");
        let got = read(&spec, &json!({ "models": list })).rows;
        assert_eq!(
            got,
            vec![json!({
                "id": "jev-latest",
                "description": "General-purpose system one model.",
                "released": "2026-09-15",
                "facts": {},
            })]
        );
        // The custom endpoint's System One reader reads the same reply.
        let custom = custom_specs(WIRE_SYSTEMONE);
        assert_eq!(
            ids(&read(&custom[0], &json!({ "models": list })).rows),
            vec!["jev-latest"]
        );
        // And every documented fallback id is one TypeSafe's document names.
        let text = doc.to_string();
        for id in meta_of("typesafe").unwrap().fallback_models {
            assert!(text.contains(id), "{id} is not in the document it cites");
        }
    }

    #[test]
    fn a_catalog_id_is_the_request_id_and_a_display_name_never_stands_in_for_it() {
        // OpenRouter's public decision catalog, verbatim: every row carries an
        // `id` (what a request must name) and a `name` (what a person reads).
        let catalog = fixture("tests/fixtures/catalog/openrouter.json");
        let rows = catalog["data"].as_array().expect("a data array");
        let got = read(&custom_specs(WIRE_CHAT)[0], &catalog).rows;
        assert_eq!(got.len(), rows.len(), "every row, not a sample");
        for (m, row) in got.iter().zip(rows) {
            assert_eq!(m["id"], row["id"]);
            assert_eq!(m["name"], row["name"], "the display name rides beside it");
        }
        let jev = got
            .iter()
            .find(|m| m["id"] == "typesafe/jev-1.14")
            .expect("Jev 1.14 is in the captured catalog");
        assert!(jev.get("description").is_some());
        assert!(!got.iter().any(|m| m["id"] == "TypeSafe: Jev 1.14"));
        // A blank id is no id: the name is the next best thing.
        let fallback = read_list(
            &json!({"data": [{"id": "  ", "name": "only-a-name"}]}),
            Container::Any,
            None,
            None,
            None,
        );
        assert_eq!(ids(&fallback), vec!["only-a-name"]);
    }

    #[test]
    fn every_container_reads_only_where_its_spec_says() {
        let any = |v: Value| read_list(&v, Container::Any, None, None, None);
        assert_eq!(ids(&any(json!({"data": [{"id": "gpt-x"}]}))), vec!["gpt-x"]);
        assert_eq!(
            ids(&any(json!([{"id": "a/b-7b"}, {"id": "a/c-13b"}]))),
            vec!["a/b-7b", "a/c-13b"]
        );
        assert_eq!(ids(&any(json!(["one", "two"]))), vec!["one", "two"]);
        // A stated container reads that member and no other.
        let v = json!({"models": [{"name": "m"}], "data": [{"id": "d"}]});
        assert!(read_list(&v, Container::Data, None, None, None).len() == 1);
        assert_eq!(
            ids(&read_list(&v, Container::Models, Some("name"), None, None)),
            vec!["m"]
        );
        assert!(read_list(&json!([{"id": "x"}]), Container::Models, None, None, None).is_empty());
        // Nothing usable reads as empty, never as blank rows.
        assert!(any(json!({"data": []})).is_empty());
        assert!(any(json!({"object": "list"})).is_empty());
        assert!(any(json!("models")).is_empty());
        assert!(any(json!({"models": [{"id": "   "}, {}, 7]})).is_empty());
        let dup = any(json!({"models": [{"name": "x", "description": "first"}, {"name": "x"}]}));
        assert_eq!(dup.len(), 1);
        assert_eq!(dup[0]["description"], json!("first"));
    }

    #[test]
    fn a_filter_keeps_only_decision_models_and_a_route_is_the_one_that_names_decisions() {
        let v = json!({"data": [
            {"id": "a", "type": "decision", "capabilities": ["decision"], "endpoints": ["/api/alpha/decisions"]},
            {"id": "b", "type": "chat", "capabilities": ["completion"], "endpoints": ["/api/alpha/extractions", "/api/alpha/decisions"]},
            {"id": "decision-models/c", "endpoints": ["/api/alpha/extractions"]},
        ]});
        let only = |f| ids(&read_list(&v, Container::Data, Some("id"), Some(f), None)).len();
        assert_eq!(only(CatalogFilter::FieldEq("type", "decision")), 1);
        assert_eq!(
            only(CatalogFilter::ArrayContains("capabilities", "decision")),
            1
        );
        assert_eq!(only(CatalogFilter::IdPrefix("decision-models/")), 1);
        let routed = read_list(&v, Container::Data, Some("id"), None, Some("endpoints"));
        assert_eq!(routed[0]["route"], json!("/api/alpha/decisions"));
        assert_eq!(
            routed[1]["route"],
            json!("/api/alpha/decisions"),
            "never index 0"
        );
        assert!(
            routed[2].get("route").is_none(),
            "no decisions route, none stated"
        );
        // A route that only mentions the word, or ends in it with another
        // shape behind it, is not the decisions route.
        let near = json!({"data": [
            {"id": "p", "endpoints": ["/api/alpha/decisions-preview", "/api/alpha/nondecisions", "/api/v1/decisions", "//evil.example/api/alpha/decisions"]},
            {"id": "q", "endpoints": ["/api/alpha/decisions-preview", "/api/alpha/decisions/"]},
        ]});
        let routed = read_list(&near, Container::Data, Some("id"), None, Some("endpoints"));
        assert!(routed[0].get("route").is_none(), "{routed:?}");
        assert_eq!(routed[1]["route"], json!("/api/alpha/decisions/"));
        assert_eq!(
            ids(&read_list(
                &near,
                Container::Data,
                Some("id"),
                Some(CatalogFilter::RouteStated),
                Some("endpoints")
            )),
            vec!["q"]
        );
    }

    /// TEI's `Info` as its OpenAPI document gives it, assembled from each
    /// property's own `example` (the document has no whole-reply example).
    fn tei_info(labels: Option<Value>) -> Value {
        let doc = fixture("tests/fixtures/tei-openapi.json");
        let props = doc["components"]["schemas"]["Info"]["properties"]
            .as_object()
            .expect("Info's properties");
        let mut info = Map::new();
        for (k, p) in props {
            if let Some(e) = p.get("example") {
                info.insert(k.clone(), e.clone());
            }
        }
        let classifier = &doc["components"]["schemas"]["ClassifierModel"]["properties"];
        let id2label = labels.unwrap_or_else(|| classifier["id2label"]["example"].clone());
        info.insert(
            "model_type".into(),
            json!({"classifier": {"id2label": id2label, "label2id": classifier["label2id"]["example"]}}),
        );
        Value::Object(info)
    }

    #[test]
    fn teis_info_is_one_model_with_its_labels_and_whether_they_are_read() {
        // The document's own example head answers "LABEL", which the predict
        // wire does not read as yes — so it is offered, and said to be
        // unreadable, before anyone picks it.
        let got = read_tei_info(&tei_info(None));
        assert_eq!(ids(&got), vec!["thenlper/gte-base"]);
        assert_eq!(
            got[0]["facts"],
            json!({"modelType": "classifier", "labels": ["LABEL"], "readsLabels": false})
        );
        // An NLI head, labels out of order in the map, read in id order.
        let nli = read_tei_info(&tei_info(Some(
            json!({"2": "contradiction", "0": "entailment", "1": "neutral"}),
        )));
        assert_eq!(
            nli[0]["facts"]["labels"],
            json!(["entailment", "neutral", "contradiction"])
        );
        assert_eq!(nli[0]["facts"]["readsLabels"], json!(true));
        // No model id, no model.
        assert!(read_tei_info(&json!({"model_type": {"embedding": {}}})).is_empty());
        // The preset and the custom predict reader both use this reader.
        let spec = meta_of("tei").unwrap().catalog.expect("a catalog");
        assert_eq!(spec.read, CatalogRead::TeiInfo);
        assert_eq!(custom_specs(WIRE_PREDICT)[0].read, CatalogRead::TeiInfo);
    }

    #[test]
    fn every_catalog_spec_reads_at_least_one_id_from_its_own_fixture() {
        // Each spec a preset or the custom endpoint carries, against the
        // fixture it names — never an imagined reply. Where the fixture is
        // documentation with no decision row in it, the sample is assembled
        // from what that documentation states, and the per-preset test below
        // says how. Ollama's documented local tags carry no marker at all, so
        // they are read whole, with the caveat that says so.
        let sample = |spec: &CatalogSpec| -> Value {
            match spec.fixture {
                "tests/fixtures/typesafe-openapi.json" => json!({
                    "models": fixture(spec.fixture)["components"]["schemas"]["ModelMetadataList"]["properties"]["models"]["examples"][0]
                }),
                "tests/fixtures/tei-openapi.json" => tei_info(None),
                "tests/fixtures/docs/baseten-decision-models.txt" => baseten_list(),
                "tests/fixtures/catalog/lmstudio-models.json" => lmstudio_with_a_decision_row(),
                _ => fixture(spec.fixture),
            }
        };
        let mut specs: Vec<CatalogSpec> = crate::config::DECIDE_PROVIDERS
            .iter()
            .filter_map(|p| p.catalog)
            .collect();
        for w in crate::config::ALL_WIRES {
            specs.extend(custom_specs(w));
        }
        for spec in specs {
            let got = read(&spec, &sample(&spec));
            assert!(!got.rows.is_empty(), "{}", spec.fixture);
            let unmarked = (spec.fixture == "tests/fixtures/catalog/ollama-local-tags.json")
                .then(|| unmarked_caveat("capabilities"));
            assert_eq!(got.caveat, unmarked, "{}: its marker is read", spec.fixture);
        }
    }

    // ── The router presets' catalogs, every one ─────────────────────────────

    fn spec_of(id: &str) -> CatalogSpec {
        meta_of(id)
            .and_then(|m| m.catalog)
            .unwrap_or_else(|| panic!("{id} reads a catalog"))
    }

    #[test]
    fn openrouters_catalog_keeps_only_rows_naming_a_decisions_route_and_routes_each_to_that_entry()
    {
        let catalog = fixture("tests/fixtures/catalog/openrouter.json");
        let rows = catalog["data"].as_array().expect("a data array");
        assert_eq!(rows.len(), 48, "the committed capture");
        let got = read(&spec_of("openrouter"), &catalog);
        assert_eq!(got.caveat, None);
        // 47 of the 48: cloudflare/clairic is listed under decisions but
        // names only the extractions route, so nothing can be asked of it.
        assert_eq!(got.rows.len(), 47);
        let clairic = rows
            .iter()
            .find(|r| r["id"] == "cloudflare/clairic")
            .expect("in the capture");
        assert_eq!(clairic["endpoints"], json!(["/api/alpha/extractions"]));
        assert!(!got.rows.iter().any(|m| m["id"] == "cloudflare/clairic"));
        // Every row kept is routed to the decisions entry, the 8 that list
        // extractions beside it included.
        let mut beside = 0;
        for m in &got.rows {
            assert_eq!(m["route"], json!("/api/alpha/decisions"), "{}", m["id"]);
            let row = rows.iter().find(|r| r["id"] == m["id"]).expect("a row");
            if row["endpoints"].as_array().is_some_and(|e| e.len() > 1) {
                beside += 1;
            }
        }
        assert_eq!(beside, 8);
        // NEVER INDEX 0: the capture lists decisions first, so a row listing
        // extractions first proves the entry is chosen by what it names.
        let reordered = json!({"data": [
            {"id": "a/b", "endpoints": ["/api/alpha/extractions", "/api/alpha/decisions"]},
        ]});
        assert_eq!(
            read(&spec_of("openrouter"), &reordered).rows[0]["route"],
            json!("/api/alpha/decisions")
        );
        // Ids are request ids, names ride beside them.
        let jev = got
            .rows
            .iter()
            .find(|m| m["id"] == "typesafe/jev-1.14")
            .expect("Jev 1.14");
        assert_eq!(jev["name"], json!("TypeSafe: Jev 1.14"));
    }

    #[test]
    fn requestys_decision_catalog_reads_every_row_with_where_it_runs() {
        let catalog = fixture("tests/fixtures/catalog/requesty-decision.json");
        let rows = catalog["data"].as_array().expect("a data array");
        assert!(
            rows.iter().all(|r| r["api"] == "decision"),
            "the URL filters"
        );
        let got = read(&spec_of("requesty"), &catalog);
        assert_eq!(got.rows.len(), 13);
        let want: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
        assert_eq!(ids(&got.rows), want);
        let jev = got
            .rows
            .iter()
            .find(|m| m["id"] == "typesafe/jev-1.14.0")
            .expect("Jev on Requesty");
        assert_eq!(
            jev["facts"],
            json!({"geolocation": "global", "data_retention": true})
        );
        let clef = got.rows.iter().find(|m| m["id"] == "melious/clef").unwrap();
        assert_eq!(
            clef["facts"],
            json!({"geolocation": "eu", "data_retention": false})
        );
        // An empty geolocation says nothing, so none is stated.
        let cf = got
            .rows
            .iter()
            .find(|m| m["id"] == "cloudflare/clef")
            .unwrap();
        assert_eq!(cf["facts"], json!({"data_retention": false}));
    }

    #[test]
    fn deepinfras_public_list_reads_its_six_decision_models_by_type_with_zdr() {
        let list = fixture("tests/fixtures/catalog/deepinfra-models-list.json");
        let rows = list.as_array().expect("a bare array");
        let got = read(&spec_of("deepinfra"), &list);
        assert_eq!(got.caveat, None);
        let want: Vec<&str> = rows
            .iter()
            .filter(|r| r["type"] == "decision")
            .filter_map(|r| r["model_name"].as_str())
            .collect();
        assert_eq!(want.len(), 6);
        assert_eq!(ids(&got.rows), want);
        for m in &got.rows {
            assert_eq!(m["facts"], json!({"zdr": true}), "{}", m["id"]);
            assert!(m.get("description").is_some(), "{}", m["id"]);
        }
        // By `type`, not `reported_type`: Drex v1.5 reports "custom".
        let v15 = rows
            .iter()
            .find(|r| r["model_name"] == "nace-ai/drex-v1.5")
            .unwrap();
        assert_eq!(v15["reported_type"], json!("custom"));
        assert!(ids(&got.rows).contains(&"nace-ai/drex-v1.5"));
        // Every other kind of model the list carries is left out.
        assert_eq!(rows.len() - got.rows.len(), 9);
    }

    #[test]
    fn ollamas_cloud_tags_offer_only_the_decision_capable_model() {
        // The only /api/tags reply observed. The preset's spec names the
        // documented local tags (its URL is prefilled with a local server),
        // so this is the test that pins its filter against a real reply.
        let tags = fixture("tests/fixtures/catalog/ollama-cloud-tags.json");
        assert_eq!(tags["models"].as_array().map(Vec::len), Some(27));
        let got = read(&spec_of("ollama"), &tags);
        assert_eq!(ids(&got.rows), vec!["clef:27b"]);
        assert_eq!(got.caveat, None);
    }

    #[test]
    fn a_local_ollama_whose_tags_carry_no_capabilities_lists_every_tag_with_a_caveat() {
        // Ollama's own OpenAPI example of a local server's /api/tags — the
        // local shape is UNOBSERVED (sources.rs), and its schema has no
        // `capabilities`. Filtering on a marker nobody set would read as "no
        // decision models here".
        let tags = fixture("tests/fixtures/catalog/ollama-local-tags.json");
        assert!(tags["models"][0].get("capabilities").is_none());
        let got = read(&spec_of("ollama"), &tags);
        assert_eq!(ids(&got.rows), vec!["gemma4"]);
        assert_eq!(got.caveat, Some(unmarked_caveat("capabilities")));
        // A null marker is no marker either.
        let null = json!({"models": [{"name": "a", "capabilities": null}, {"name": "b"}]});
        let got = read(&spec_of("ollama"), &null);
        assert_eq!(ids(&got.rows), vec!["a", "b"]);
        assert!(got.caveat.is_some());
        // Nor is an empty one: every row's `capabilities` is `[]`, or every
        // LM Studio `type` is "" — listed whole with the caveat, not filtered
        // to no models.
        let empty = json!({"models": [{"name": "a", "capabilities": []}, {"name": "b", "capabilities": []}]});
        let got = read(&spec_of("ollama"), &empty);
        assert_eq!(ids(&got.rows), vec!["a", "b"]);
        assert_eq!(got.caveat, Some(unmarked_caveat("capabilities")));
        let blank = json!({"models": [{"key": "a", "type": ""}, {"key": "b", "type": " "}]});
        let got = read(&spec_of("lmstudio"), &blank);
        assert_eq!(ids(&got.rows), vec!["a", "b"]);
        assert_eq!(got.caveat, Some(unmarked_caveat("type")));
        // But a list that carries the marker is filtered by it — a row
        // without it is not a decision model.
        let marked = json!({"models": [
            {"name": "c"},
            {"name": "d", "capabilities": ["completion"]},
            {"name": "e", "capabilities": ["decision"]},
        ]});
        let got = read(&spec_of("ollama"), &marked);
        assert_eq!(ids(&got.rows), vec!["e"]);
        assert_eq!(got.caveat, None);
        // And a list that is empty says nothing to caveat.
        assert_eq!(
            read(&spec_of("ollama"), &json!({"models": []})),
            Listing {
                rows: vec![],
                caveat: None
            }
        );
    }

    /// LM Studio's documented example with its DeepSeek row marked a decision
    /// model — the `type` value its field table documents. The example itself
    /// lists no decision model.
    fn lmstudio_with_a_decision_row() -> Value {
        let mut doc = fixture("tests/fixtures/catalog/lmstudio-models.json");
        assert_eq!(doc["models"][1]["key"], json!("deepseek-r1"));
        doc["models"][1]["type"] = json!("decision");
        doc
    }

    #[test]
    fn lm_studios_models_keep_only_type_decision_read_by_key() {
        // DOCS-SOURCED: two LLMs and an embedding model, none a decision
        // model — so nothing is offered, and nothing is caveated (every row
        // carries `type`).
        let doc = fixture("tests/fixtures/catalog/lmstudio-models.json");
        let got = read(&spec_of("lmstudio"), &doc);
        assert!(got.rows.is_empty());
        assert_eq!(got.caveat, None);
        // A row of the documented decision type is offered by its `key`.
        let got = read(&spec_of("lmstudio"), &lmstudio_with_a_decision_row());
        assert_eq!(ids(&got.rows), vec!["deepseek-r1"]);
    }

    #[test]
    fn vllms_models_read_every_served_id() {
        // DOCS-SOURCED: OpenAI's list format, which vLLM documents it serves.
        // Nothing marks a decision model; every model it serves can be asked.
        let got = read(
            &spec_of("vllm"),
            &fixture("tests/fixtures/catalog/vllm-models.json"),
        );
        assert_eq!(
            ids(&got.rows),
            vec!["model-id-0", "model-id-1", "model-id-2"]
        );
        assert_eq!(got.caveat, None);
    }

    /// The slugs Baseten's decision-models page lists under "Supported
    /// models", in its order.
    fn baseten_slugs() -> Vec<String> {
        let page = fixture_text("tests/fixtures/docs/baseten-decision-models.txt");
        let table = page
            .split("## Supported models")
            .nth(1)
            .and_then(|t| t.split("\n## ").next())
            .expect("the Supported models table");
        table
            .lines()
            .filter_map(|l| l.split('`').nth(1))
            .filter(|cell| cell.starts_with("decision-models/"))
            .map(String::from)
            .collect()
    }

    /// A Baseten catalog ASSEMBLED from its documentation: OpenAI's list
    /// format (Baseten's Model APIs are OpenAI-compatible; no reply was
    /// observed), holding the documented decision slugs and a language model.
    fn baseten_list() -> Value {
        let mut data: Vec<Value> = baseten_slugs()
            .iter()
            .map(|s| json!({"id": s, "object": "model"}))
            .collect();
        data.push(json!({"id": "zai-org/GLM-5.3", "object": "model"}));
        json!({"object": "list", "data": data})
    }

    #[test]
    fn basetens_catalog_keeps_only_decision_model_slugs_and_documents_the_same_ones() {
        let slugs = baseten_slugs();
        assert_eq!(slugs.len(), 5);
        // The documented fallback IS the page's table.
        assert_eq!(
            meta_of("baseten").unwrap().fallback_models,
            slugs
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice()
        );
        let got = read(&spec_of("baseten"), &baseten_list());
        assert_eq!(ids(&got.rows), slugs);
        // Whatever list member the reply carries them under.
        let models = json!({"models": [{"id": slugs[0]}, {"id": "zai-org/GLM-5.3"}]});
        assert_eq!(
            ids(&read(&spec_of("baseten"), &models).rows),
            vec![slugs[0].as_str()]
        );
    }

    #[test]
    fn a_404_on_a_catalog_quotes_the_host_and_keeps_the_next_step() {
        // Bodies observed on 2026-12-03 for a route a host does not have:
        // TypeSafe's JSON and Requesty's plain text.
        for (body, said) in [
            (r#"{"detail":"Not Found"}"#, "Not Found"),
            ("404 page not found", "404 page not found"),
        ] {
            let refused = NoAnswer::Refused {
                status: 404,
                message: quote_refusal(body, None),
            };
            assert_eq!(
                failed_read_note(&refused.sentence(), Some(after_404(false)), None),
                format!("The provider refused (404): {said}{NO_CATALOG_AT_PATH}")
            );
        }
        // A long body is clipped; the next step never is.
        let long = NoAnswer::Refused {
            status: 404,
            message: quote_refusal(&"x".repeat(1_000), None),
        };
        let note = failed_read_note(&long.sentence(), Some(after_404(false)), None);
        assert!(note.ends_with(NO_CATALOG_AT_PATH), "{note}");
        // Any other refusal is the quote alone.
        let other = NoAnswer::Refused {
            status: 401,
            message: "Unauthorized".into(),
        };
        assert_eq!(
            failed_read_note(&other.sentence(), None, None),
            "The provider refused (401): Unauthorized"
        );
        // The key the read sent is struck from the note.
        let key = "sk-test-0123456789abcdefghij";
        let note = failed_read_note(
            &format!("The provider refused (404): bad key {key}"),
            Some(after_404(false)),
            Some(key),
        );
        assert!(!note.contains(key), "{note}");
    }

    #[test]
    fn a_classifier_whose_info_cannot_be_read_is_never_told_to_type_a_model_id() {
        // A classifier takes no model id — its pick is the host — so a 404
        // on its `/info` names the host as the pick, not ids to type.
        let host = |preset: &str, wire: Option<&str>| Host {
            preset: preset.into(),
            label: preset.into(),
            url: Some("http://10.0.0.5:8080".into()),
            wire: wire.map(String::from),
            ..Default::default()
        };
        let one = |h: &Host| serves_one(h, meta_of(&h.preset).expect("a preset"));
        // TEI, and a custom endpoint declaring the classifier wire.
        assert!(one(&host("tei", None)));
        assert!(one(&host("custom", Some("predict"))));
        // Every other wire takes a model id, a custom one's included.
        for wire in ["systemone", "decisions", "chat"] {
            assert!(!one(&host("custom", Some(wire))), "{wire}");
        }
        for preset in ["typesafe", "vllm", "openai", "vercel"] {
            assert!(!one(&host(preset, None)), "{preset}");
        }
        assert!(!one(&host("custom", None)), "no wire declared yet");
        let refused = NoAnswer::Refused {
            status: 404,
            message: quote_refusal("Not Found", None),
        };
        let note = failed_read_note(&refused.sentence(), Some(after_404(true)), None);
        assert_eq!(
            note,
            format!("The provider refused (404): Not Found{NO_SERVED_MODEL_AT_PATH}")
        );
        assert!(!note.contains("type model ids"), "{note}");
        assert!(note.contains("pick the host itself"), "{note}");
        // A host that takes ids keeps the step it had.
        assert!(after_404(false).contains("type model ids from its docs"));
    }

    #[test]
    fn vercels_catalog_reads_its_decision_models_by_type_with_where_they_run() {
        // The captured public list: 27 rows of `type` "evaluation" (Vercel's
        // word for a decision model) among one of every other type.
        let catalog = fixture("tests/fixtures/catalog/vercel-models.json");
        let rows = catalog["data"].as_array().expect("a data array");
        let got = read(&spec_of("vercel"), &catalog);
        assert_eq!(got.caveat, None, "every row carries `type`");
        let want: Vec<&str> = rows
            .iter()
            .filter(|r| r["type"] == "evaluation")
            .filter_map(|r| r["id"].as_str())
            .collect();
        assert_eq!(want.len(), 27);
        assert_eq!(ids(&got.rows), want, "every decision row, in order");
        assert_eq!(rows.len() - got.rows.len(), 9, "no other kind of model");
        // Jev, by its request id, with its display name beside it and what
        // the row states: its regions, retention and training.
        let jev = got
            .rows
            .iter()
            .find(|m| m["id"] == "typesafe-ai/jev-1.14.0")
            .expect("Jev 1.14 on Vercel");
        assert_eq!(jev["name"], json!("Jev 1.14.0"));
        assert!(jev.get("description").is_some());
        assert_eq!(
            jev["facts"],
            json!({"regions": ["us"], "zdr": "all", "no_training": "all"})
        );
        // A null `regions` says nothing, so none is stated.
        let mo = got.rows.iter().find(|m| m["id"] == "modaic/mo").unwrap();
        assert_eq!(mo["facts"], json!({"zdr": "none", "no_training": "none"}));
        // OpenAI's own model, as the gateway names it.
        assert!(ids(&got.rows).contains(&"openai/gpt-6-luna-decisions"));
        // A custom endpoint speaking this wire reads the same list whole.
        let custom = custom_specs(WIRE_DECISIONS);
        assert_eq!(read(&custom[0], &catalog).rows.len(), rows.len());
    }

    #[test]
    fn a_cached_list_is_fresh_for_a_day_and_never_while_it_carries_a_note() {
        let now = 10 * CATALOG_TTL_MS;
        assert!(fresh(&json!({"at": now - 1000, "models": []}), now));
        assert!(!fresh(
            &json!({"at": now - CATALOG_TTL_MS, "models": []}),
            now
        ));
        assert!(!fresh(&json!({"at": now, "note": "refused"}), now));
        assert!(!fresh(&json!({"models": []}), now));
        // The reply names what it is.
        let r = reply(&documented(
            meta_of("typesafe").unwrap(),
            5,
            "no key".into(),
        ));
        assert_eq!(r["source"], json!("documented"));
        assert_eq!(
            ids(r["models"].as_array().unwrap()),
            vec!["jev-latest", "jev-preview"]
        );
        assert_eq!(r["note"], json!("no key"));
        assert_eq!(
            r["fallbackSource"],
            json!("https://api.typesafe.ai/openapi.json")
        );
    }
}
