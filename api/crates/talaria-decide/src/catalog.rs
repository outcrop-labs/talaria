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
// refresh keeps the last good list beside the note.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use talaria_gateway::params::now_ms;
use talaria_gateway::provider::{CatalogModel, quote_refusal};
use talaria_gateway::registry::list_endpoints;
use talaria_gateway::settings::{get_setting, get_setting_hot, update_setting_locked};
use talaria_retrieval_http::HttpFetch;
use talaria_state::AppState;

use crate::config::{
    BUILTIN_HOST, CatalogAuth, CatalogFilter, CatalogRead, CatalogSpec, CatalogUrl, Container,
    DecideProviderMeta, DecideState, Host, WIRE_CHAT, WIRE_PREDICT, WIRE_SYSTEMONE, host_wire,
    meta_of,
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
/// System One's `/v1/models` (`models` or `data`); chat's `/models`; a
/// classifier's `/info`.
pub fn custom_specs(wire: &str) -> Vec<CatalogSpec> {
    let list = |path: &'static str, fixture: &'static str| CatalogSpec {
        url: CatalogUrl::Relative(path),
        auth: CatalogAuth::Public,
        read: CatalogRead::List {
            container: Container::Any,
            id_field: None,
            filter: None,
            route_field: None,
        },
        fixture,
    };
    match wire {
        WIRE_SYSTEMONE => vec![list("/v1/models", "tests/fixtures/typesafe-openapi.json")],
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

fn passes(row: &Value, id: &str, filter: CatalogFilter) -> bool {
    match filter {
        CatalogFilter::ArrayContains(field, want) => row
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(want))),
        CatalogFilter::FieldEq(field, want) => row.get(field).and_then(Value::as_str) == Some(want),
        CatalogFilter::IdPrefix(prefix) => id.starts_with(prefix),
    }
}

/// A per-model route a catalog states: a string, or — where it lists several
/// endpoints — the one that names decisions, never simply the first.
fn route_in(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .find(|r| r.contains("decision"))
            .map(str::to_string),
        _ => None,
    }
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
    let member = |o: &Map<String, Value>, k: &str| -> Vec<Value> {
        o.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let rows: Vec<Value> = match (container, v) {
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
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for row in &rows {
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
        if let Some(f) = filter
            && !passes(row, &id, f)
        {
            continue;
        }
        seen.insert(id.clone());
        out.push(row_json(
            &id,
            text(row, "name").filter(|n| *n != id),
            text(row, "description"),
            text(row, "release_date").or_else(|| text(row, "created_at")),
            route_field.and_then(|f| route_in(row.get(f))),
            json!({}),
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

/// Read a reply by a spec.
pub fn read(spec: &CatalogSpec, v: &Value) -> Vec<Value> {
    match spec.read {
        CatalogRead::List {
            container,
            id_field,
            filter,
            route_field,
        } => read_list(v, container, id_field, filter, route_field),
        CatalogRead::TeiInfo => read_tei_info(v),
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
    for k in ["note", "reader", "fallbackSource"] {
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
        Ok((models, reader)) => json!({
            "at": now,
            "source": "live",
            "models": models,
            "reader": reader,
        }),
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

/// Ask the host. Ok: the rows and which reader answered. Err: the note —
/// already quoted, redacted and with the key struck, ready to be cached.
async fn fetch_live(
    state: &AppState,
    http: &HttpFetch,
    s: &DecideState,
    id: &str,
    host: &Host,
    meta: &DecideProviderMeta,
) -> Result<(Vec<Value>, String), String> {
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
    let mut last: Option<String> = None;
    for spec in specs {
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
                let rows = read(&spec, &v);
                if !rows.is_empty() {
                    return Ok((rows, path));
                }
                last = Some(format!(
                    "The catalog at {path} lists no decision models this host serves."
                ));
            }
            Err(e) => last = Some(e.sentence()),
        }
    }
    Err(quote_refusal(&last.unwrap_or_default(), key.as_deref()))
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
    use crate::sources::tests::fixture;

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
        let got = read(&spec, &json!({ "models": list }));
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
            ids(&read(&custom[0], &json!({ "models": list }))),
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
        let got = read(&custom_specs(WIRE_CHAT)[0], &catalog);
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
        // fixture it names — never an imagined reply.
        let sample = |spec: &CatalogSpec| -> Value {
            let doc = fixture(spec.fixture);
            match spec.fixture {
                "tests/fixtures/typesafe-openapi.json" => json!({
                    "models": doc["components"]["schemas"]["ModelMetadataList"]["properties"]["models"]["examples"][0]
                }),
                "tests/fixtures/tei-openapi.json" => tei_info(None),
                _ => doc,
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
            assert!(!read(&spec, &sample(&spec)).is_empty(), "{}", spec.fixture);
        }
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
