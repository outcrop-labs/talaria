// HOSTS AT DISPATCH — where a pick's request goes, which key it carries, and
// what a host's card says about that key.
//
// A KEY GOES ONLY TO THE HOST IT WAS SAVED FOR. A host's own key is sealed
// under its own id, deleted with it, and dropped when an edit moves the host
// to another origin (`config::repoint`). A borrowed key is resolved by the
// lending endpoint's uuid at every dispatch, through the gateway's own
// resolution (`resolve_endpoint_key`: the sealed key, then the endpoint's key
// env), and only while that endpoint still falls under the host's borrow rule
// — an endpoint whose base URL moved to another origin stops lending here the
// moment it moves. A catalog cannot send a key elsewhere either: a route it
// states at another origin is ignored. The one exception is said out loud on
// the card: a key an upgraded v1 classifier or custom row carried is still
// sent to that row's URL, as v1 sent it, until the operator replaces or
// removes it, or moves the host (`legacyKey`).
//
// THE BUILT-IN HOST IS EVERY ENDPOINT ON LANGUAGE MODELS. A pick there names
// the endpoint by uuid and the model whole (the endpoint form), or — written
// by v1 — `endpoint:model` or a bare id, resolved exactly as v1 resolved it
// (the legacy form). The endpoint form gets the endpoint's request defaults
// and OpenRouter's `require_parameters`; the legacy form keeps the bytes it
// has always sent (`wire.rs` pins them).
//
// A BORROWED KEY BRINGS ITS ENDPOINT'S RULES WITH IT. A host that borrows an
// endpoint's key calls that endpoint's host, so it gets what every relay call
// to that endpoint gets: on the chat wire the endpoint's request defaults
// (the no-train toggle among them) and, on OpenRouter, `require_parameters`,
// exactly as the endpoint form; on System One, OpenRouter's `provider`
// preferences in the request's own `provider` field.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use talaria_gateway::provider::{
    Borrow, OPENROUTER_BORROW, endpoint_base, endpoint_by_id, endpoint_host, endpoint_origin,
    lends_under, resolve_endpoint_key, url_host, url_origin, url_under,
};
use talaria_gateway::registry::{LlmEndpoint, list_endpoints};
use talaria_gateway::upstream::endpoint_defaults;
use talaria_gateway::usage::DECISION_PREFIX;
use talaria_state::AppState;

use crate::NoAnswer;
use crate::config::{
    BUILTIN_HOST, CatalogRead, DecideProviderMeta, DecideState, Host, KeyNeed, Pick, WIRE_CHAT,
    WIRE_SYSTEMONE, host_wire, meta_of, pick_needs_model, update_state, wire_path,
};

/// The sentence a pick on a removed host answers with.
pub const HOST_REMOVED: &str = "The host this decision model runs on was removed. Pick another model, or switch decisions off.";

/// The sentence a pick on a Language-models endpoint that is gone answers
/// with.
pub const ENDPOINT_GONE: &str = "The Language-models endpoint this pick runs on is gone. Pick another model, or switch decisions off.";

/// The sentence a host whose lending endpoint is gone answers with.
pub const BORROW_GONE: &str = "The key this host borrows from Language models is gone. Add a key here or pick another provider.";

// ── Borrowing ────────────────────────────────────────────────────────────────

/// MAY THIS ENDPOINT LEND ITS KEY TO THIS HOST? Under the preset's rule: a
/// provider slug it names (only for an endpoint with no base URL of its own,
/// whose calls go to that provider's native base), or an endpoint whose base
/// URL is at this host's own ORIGIN — scheme, host and port — where the host
/// is the preset's fixed base or the operator's URL. Nothing else, and never a
/// hostname alone, so a key never reaches a host its endpoint does not already
/// call: not another service on the same machine (TEI on :8080 next to a
/// LiteLLM proxy on :4000), and not plain http when the endpoint calls over
/// https. A provider added on Language models as a custom endpoint — DeepInfra
/// at `https://api.deepinfra.com/v1/openai` — lends to the decision host at
/// that origin (`https://api.deepinfra.com`) this way.
pub fn may_lend(meta: &DecideProviderMeta, host: &Host, ep: &LlmEndpoint) -> bool {
    let rule = Borrow {
        provider_slugs: meta.borrow_slugs,
        hosts: &[],
    };
    if lends_under(ep, &rule) {
        return true;
    }
    meta.borrow_by_origin
        && host_base(meta, host)
            .and_then(url_origin)
            .is_some_and(|o| endpoint_origin(ep) == Some(o))
}

/// Where a host's requests go: its preset's fixed base, else the operator's
/// URL.
pub fn host_base<'a>(meta: &'a DecideProviderMeta, host: &'a Host) -> Option<&'a str> {
    meta.base
        .or_else(|| host.url.as_deref().filter(|u| !u.trim().is_empty()))
}

/// Is this endpoint OpenRouter — by its provider slug, as the relay reads it,
/// or by a base URL on openrouter.ai? Then a decision call through it gets
/// `require_parameters`, and a System One host borrowing its key its
/// `provider` preferences.
pub fn speaks_openrouter(ep: &LlmEndpoint) -> bool {
    ep.provider.eq_ignore_ascii_case("openrouter")
        || endpoint_host(ep).is_some_and(|h| OPENROUTER_BORROW.hosts.contains(&h.as_str()))
}

/// The endpoints that may lend this host their key, in the registry's order —
/// what the add-host flow offers.
pub fn lenders<'a>(
    meta: &DecideProviderMeta,
    host: &Host,
    eps: &'a [LlmEndpoint],
) -> Vec<&'a LlmEndpoint> {
    eps.iter().filter(|ep| may_lend(meta, host, ep)).collect()
}

/// The Language-models endpoints as one request sees them, read once: the
/// list, and which endpoints a host borrows from would lend a key right now
/// (the gateway's own resolution, so an env key behind a removed one counts
/// exactly as the relay counts it).
pub struct Endpoints {
    pub list: Vec<LlmEndpoint>,
    pub lending: BTreeSet<String>,
}

impl Endpoints {
    pub fn by_id(&self, id: &str) -> Option<&LlmEndpoint> {
        self.list.iter().find(|e| e.id == id)
    }
}

pub async fn endpoints(state: &AppState, s: &DecideState) -> Endpoints {
    let list = list_endpoints(&state.pg).await.unwrap_or_default();
    let mut lending = BTreeSet::new();
    for id in s.hosts.values().filter_map(|h| h.key_from.as_deref()) {
        if let Some(ep) = list.iter().find(|e| e.id == id)
            && resolve_endpoint_key(state, ep).await.is_some()
        {
            lending.insert(ep.id.clone());
        }
    }
    Endpoints { list, lending }
}

// ── What a host's card says ──────────────────────────────────────────────────

/// A host's key, as a status dot and a word — never a chip. `state` is the
/// dot (`ok`, `warn`, `idle`); `note` says why when the word alone cannot.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyStatus {
    pub state: &'static str,
    pub word: &'static str,
    pub note: Option<String>,
}

fn status(state: &'static str, word: &'static str, note: Option<String>) -> KeyStatus {
    KeyStatus { state, word, note }
}

/// WHAT THIS HOST WILL AUTHENTICATE WITH, read off the state and the
/// endpoints. An emptied seal is no key; a borrowed key counts only while its
/// endpoint exists, still points where this host does, and has a key to lend.
pub fn key_status(s: &DecideState, id: &str, host: &Host, eps: &Endpoints) -> KeyStatus {
    let Some(meta) = meta_of(&host.preset) else {
        return status("warn", "Needs a key", None);
    };
    if s.has_key(id) {
        return status("ok", "Key stored", None);
    }
    if let Some(from) = host.key_from.as_deref() {
        let Some(ep) = eps.by_id(from) else {
            return status("warn", "Needs a key", Some(BORROW_GONE.into()));
        };
        if !may_lend(meta, host, ep) {
            return status(
                "warn",
                "Needs a key",
                Some(format!(
                    "{} on Language models no longer points at this host, so its key is not sent here.",
                    ep.name
                )),
            );
        }
        if !eps.lending.contains(&ep.id) {
            return status(
                "warn",
                "Needs a key",
                Some(format!(
                    "{} on Language models has no key to lend.",
                    ep.name
                )),
            );
        }
        return status("ok", "Key from Language models", None);
    }
    match meta.key {
        KeyNeed::Required => status("warn", "Needs a key", None),
        _ => status("idle", "No key required", None),
    }
}

/// THE HOSTS AS A CLIENT SEES THEM — every one of them, the built-in host
/// last, and NO SEAL ANYWHERE: a key is `hasKey` and nothing more, a borrowed
/// one is the lending endpoint's id, name and whether it still lends.
pub fn hosts_public(s: &DecideState, eps: &Endpoints) -> Vec<Value> {
    let in_use = |id: &str| s.pick.as_ref().is_some_and(|p| p.host == id);
    let mut out: Vec<Value> = s
        .hosts_in_order()
        .into_iter()
        .map(|(id, h)| {
            let st = key_status(s, id, h, eps);
            let key_from = h.key_from.as_deref().map(|from| {
                let ep = eps.by_id(from);
                json!({
                    "id": from,
                    "name": ep.map(|e| e.name.clone()),
                    "exists": ep.is_some(),
                    "lends": ep.is_some_and(|e| eps.lending.contains(&e.id)),
                })
            });
            let meta = meta_of(&h.preset);
            let route = meta.and_then(|m| {
                let wire = host_wire(h, m)?;
                let base = m.base.map(String::from).or_else(|| h.url.clone())?;
                Some(join(&base, &route_of(h, m, wire)))
            });
            json!({
                "id": id,
                "preset": h.preset,
                "label": h.label,
                "url": h.url,
                "wire": h.wire,
                "path": h.path,
                "hasKey": s.has_key(id),
                "keyFrom": key_from,
                "legacyKey": h.legacy_key,
                "status": {"state": st.state, "word": st.word, "note": st.note},
                "route": route,
                "inUse": in_use(id),
                "builtin": false,
            })
        })
        .collect();
    out.push(json!({
        "id": BUILTIN_HOST,
        "preset": BUILTIN_HOST,
        "label": meta_of(BUILTIN_HOST).map(|m| m.label).unwrap_or("Your language models"),
        "hasKey": false,
        "legacyKey": false,
        "status": {"state": "idle", "word": "Each provider's key", "note": null},
        "inUse": in_use(BUILTIN_HOST),
        "builtin": true,
    }));
    out
}

/// One host as a client sees it.
pub fn host_public(s: &DecideState, id: &str, eps: &Endpoints) -> Value {
    hosts_public(s, eps)
        .into_iter()
        .find(|h| h["id"] == id)
        .unwrap_or(Value::Null)
}

/// What the pick is, as a word: `off`, `host-removed`, `unusable` (with the
/// sentence) or `ready`. Ready means the request can be built — whether the
/// host answers is what Test says.
pub fn pick_status(s: &DecideState, eps: &Endpoints) -> Value {
    let Some(pick) = &s.pick else {
        return json!({"state": "off"});
    };
    if pick.host == BUILTIN_HOST {
        let model = pick.model.as_deref().filter(|m| !m.trim().is_empty());
        let reason = match (&pick.endpoint, model) {
            (_, None) => Some("No model is named.".to_string()),
            (Some(id), Some(_)) if eps.by_id(id).is_none() => Some(ENDPOINT_GONE.to_string()),
            (None, Some(m)) => legacy_endpoint(&eps.list, m).err().map(|e| e.sentence()),
            _ => None,
        };
        return match reason {
            Some(r) => json!({"state": "unusable", "reason": r}),
            None => json!({"state": "ready"}),
        };
    }
    let Some(host) = s.hosts.get(&pick.host) else {
        return json!({"state": "host-removed", "reason": HOST_REMOVED});
    };
    let Some(meta) = meta_of(&host.preset) else {
        return json!({"state": "unusable", "reason": "This build does not know this host's preset."});
    };
    let reason = if host_wire(host, meta).is_none() {
        Some("Choose which wire this endpoint speaks.".to_string())
    } else if meta.base.is_none() && host.url.as_deref().is_none_or(|u| u.trim().is_empty()) {
        Some("This host has no URL.".to_string())
    } else if pick_needs_model(host, meta)
        && pick.model.as_deref().is_none_or(|m| m.trim().is_empty())
    {
        Some("No model is named.".to_string())
    } else {
        let st = key_status(s, &pick.host, host, eps);
        (st.word == "Needs a key").then(|| {
            st.note
                .unwrap_or_else(|| format!("{} needs a key.", host.label))
        })
    };
    match reason {
        Some(r) => json!({"state": "unusable", "reason": r}),
        None => json!({"state": "ready"}),
    }
}

// ── Where the request goes ───────────────────────────────────────────────────

/// `base` + `path`, with exactly one slash between them.
pub fn join(base: &str, path: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if path.is_empty() {
        return base.to_string();
    }
    if path.starts_with('/') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

/// The decide route for a host: a custom host's own path, else the preset's,
/// else the wire's.
pub fn route_of(host: &Host, meta: &DecideProviderMeta, wire: &str) -> String {
    if let Some(p) = host.path.as_deref().filter(|p| !p.trim().is_empty())
        && meta.needs_wire
    {
        return p.trim().to_string();
    }
    if meta.needs_wire || meta.path.is_empty() {
        return wire_path(wire).to_string();
    }
    meta.path.to_string()
}

/// The member a preset's catalog names a per-model route in, if it names one.
pub fn catalog_route_field(meta: &DecideProviderMeta) -> Option<&'static str> {
    match meta.catalog?.read {
        CatalogRead::List { route_field, .. } => route_field,
        CatalogRead::TeiInfo => None,
    }
}

/// A catalog-stated route, against the host's base: a path against the
/// base's ORIGIN (OpenRouter states `/api/alpha/decisions` while its chat
/// base is `/api/v1`), or an absolute URL at that same origin. An absolute
/// URL anywhere else is None: the catalog is a remote reply, cached a day,
/// and it does not get to decide where this host's key is sent — the
/// preset's own route is used instead.
pub fn resolve_route(base: &str, route: &str) -> Option<String> {
    let route = route.trim();
    if route.starts_with("http://") || route.starts_with("https://") {
        let same = url_origin(route).is_some_and(|o| url_origin(base) == Some(o));
        return same.then(|| route.to_string());
    }
    let base = base.trim();
    let origin = match base.find("://") {
        Some(i) => match base[i + 3..].find('/') {
            Some(j) => &base[..i + 3 + j],
            None => base,
        },
        None => base,
    };
    // The joined URL is held to the base's origin too: a catalog-supplied
    // reference (`//other.host/…`, a stray `@`) must never carry the key
    // anywhere the host does not already call, whatever `join` does with it.
    let joined = join(origin, route);
    let same = url_origin(&joined).is_some_and(|o| url_origin(base) == Some(o));
    same.then_some(joined)
}

/// WHERE A HOST'S REQUEST FOR ONE MODEL GOES — pure. The route the host's
/// catalog states for that model (OpenRouter's `endpoints` entry that names
/// decisions), resolved against the host's origin and ignored at any other;
/// otherwise the host's own route under its base.
pub fn request_url(
    base: &str,
    host: &Host,
    meta: &DecideProviderMeta,
    wire: &str,
    stated: Option<&str>,
) -> String {
    stated
        .and_then(|route| resolve_route(base, route))
        .unwrap_or_else(|| join(base, &route_of(host, meta, wire)))
}

/// THE DOCUMENTED `top_logprobs` CEILINGS, by the host a chat request goes
/// to. Each one prevents a documented refusal, so it applies to every pick,
/// legacy rows included: Hugging Face's router and Fireworks (its deployment
/// default) take at most 5. Everything else keeps the 20 the chat wire always
/// asked for at most. Not a list of hosts that refuse logprobs — that is
/// measured (Test quotes the 400, and the gateway's learned-parameter store
/// remembers it).
pub fn logprob_ceiling(url: &str) -> usize {
    match url_host(url).as_deref() {
        Some("router.huggingface.co") | Some("api.fireworks.ai") => 5,
        _ => 20,
    }
}

/// The chat-wire extras an endpoint-form pick carries: the endpoint's own
/// request defaults (the no-train toggle among them), merged under the
/// decision body, and whether it is OpenRouter (which then gets
/// `require_parameters`).
#[derive(Debug, Clone, PartialEq)]
pub struct EndpointCall {
    /// The endpoint's name — the gateway's learned-parameter store is keyed
    /// by it.
    pub name: String,
    pub defaults: Value,
    pub openrouter: bool,
    /// DOES THE REQUEST GO UNDER THIS ENDPOINT'S OWN BASE URL — is it that
    /// endpoint being called? Always for an endpoint-form pick; for a host
    /// borrowing the key, only when the host's URL is under the endpoint's
    /// base. Only then does the gateway's learned-parameter store apply: its
    /// pre-strip, and a 400 remembered under the endpoint's name, which the
    /// relay then strips from every agent call to that endpoint. A host at
    /// another path is not the endpoint, and its 400s are not the
    /// endpoint's.
    pub at_base: bool,
}

/// One resolved request target.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// The host id, `providers` for the built-in host.
    pub host: String,
    /// The preset — what a ledger row records as its provider.
    pub preset: String,
    pub label: String,
    pub wire: &'static str,
    pub url: String,
    pub key: Option<String>,
    pub model: Option<String>,
    pub timeout_ms: u64,
    /// The documented `top_logprobs` ceiling for `url`.
    pub ceiling: usize,
    /// Set for an endpoint-form pick on the built-in host, and for a chat
    /// host that borrows an endpoint's key.
    pub endpoint: Option<EndpointCall>,
    /// The OpenRouter `provider` preferences of the endpoint a host borrows
    /// its key from — its no-train toggle and the live US pool — carried into
    /// a System One request's own `provider` field, as the relay carries them
    /// into every chat call to that endpoint.
    pub provider_prefs: Option<Value>,
    /// WHAT THE TOKEN LEDGER BOOKS THIS TARGET'S REQUESTS UNDER (`meter.rs`):
    /// `decide:<host id>` for an added host, and the Language-models
    /// endpoint's own name for a pick on Your language models — whose calls
    /// are that endpoint's chat calls, priced as its chat calls are.
    pub books_as: String,
    /// Where it runs, as the ledger prices it: `local` ($0) or `cloud`. An
    /// added host's preset decides when it says (Cloud, or self-hosted
    /// software), else its URL does (`infer_class`); a Language-models
    /// endpoint's own class decides for the built-in host.
    pub class: &'static str,
}

/// LOCAL OR CLOUD BY ADDRESS — the rule Language models infers an
/// endpoint's class by (`inferClass`, ui/src/lib/models.ts), so a host and
/// the provider at the same address are filed alike. Your own network is an
/// address that cannot be anyone else's: a loopback, private, link-local or
/// shared (100.64.0.0/10, a tailnet's) IP literal, `localhost`, a name under a suffix reserved for private use
/// (`.localhost`, `.local`, `.internal`, `.home.arpa`), or a bare name with
/// no dot. Anything else is a cloud — `10.0.0.5.example.com` is a public
/// name whatever it starts with. Pure.
pub fn infer_class(url: &str) -> &'static str {
    // A scheme and a host name are case-blind: `HTTPS://Host` is https://host.
    let url = url.trim().to_ascii_lowercase();
    let url = url.as_str();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    // An IPv6 literal is bracketed; any other host ends at its port.
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    if own_network(host.trim_end_matches('.')) {
        "local"
    } else {
        "cloud"
    }
}

/// The suffixes reserved for names that resolve only inside a network:
/// RFC 6761 `.localhost`, mDNS `.local` (RFC 6762), ICANN's `.internal`, and
/// RFC 8375 `.home.arpa`.
const PRIVATE_SUFFIXES: [&str; 4] = [".localhost", ".local", ".internal", ".home.arpa"];

fn own_network(host: &str) -> bool {
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        // 100.64.0.0/10, the shared space a tailnet (Tailscale) or a
        // carrier's NAT hands out, is reachable only from inside it.
        let [a, b, ..] = ip.octets();
        let shared = a == 100 && (64..=127).contains(&b);
        return ip.is_loopback() || ip.is_private() || ip.is_link_local() || shared;
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        let first = ip.segments()[0];
        // Loopback, unique-local (fc00::/7) or link-local (fe80::/10).
        return ip.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80;
    }
    host == "localhost"
        || PRIVATE_SUFFIXES.iter().any(|s| host.ends_with(s))
        || (!host.is_empty() && !host.contains('.'))
}

/// An added host's class, AS THE LEDGER PRICES IT: a Cloud preset is a cloud
/// wherever it points, and a self-hosted preset (LM Studio: software you run,
/// which never bills a token) is $0 wherever it points — at a LAN name, at
/// `host.docker.internal`, behind a tunnel. Only a preset that could be
/// either (Ollama, TEI, a custom endpoint) takes the class of the address its
/// requests go to. This is the price, not the egress: the Decision models
/// tab still files a self-hosted preset at a public address under Cloud and
/// says the text leaves the instance (`hostClass`, decision.ts), because it
/// does.
pub fn host_class(hosting: crate::config::Hosting, url: &str) -> &'static str {
    match hosting {
        crate::config::Hosting::Cloud => "cloud",
        crate::config::Hosting::SelfHosted => "local",
        crate::config::Hosting::Inferred => infer_class(url),
    }
}

/// A Language-models endpoint's class, as the ledger books it.
fn endpoint_class(ep: &LlmEndpoint) -> &'static str {
    if ep.class == "local" {
        "local"
    } else {
        "cloud"
    }
}

/// WHERE THIS PICK'S REQUEST GOES. Every refusal is a sentence for the Test
/// panel; `decide` folds them all into "run your own path".
pub async fn target(state: &AppState, s: &DecideState, pick: &Pick) -> Result<Target, NoAnswer> {
    if pick.host == BUILTIN_HOST {
        return builtin_target(state, s, pick).await;
    }
    let Some(host) = s.hosts.get(&pick.host) else {
        return Err(NoAnswer::Unusable(HOST_REMOVED.into()));
    };
    let Some(meta) = meta_of(&host.preset).filter(|m| !m.builtin) else {
        return Err(NoAnswer::Unusable(format!(
            "{} was made from a preset this build does not know (\"{}\").",
            host.label, host.preset
        )));
    };
    let wire = host_wire(host, meta).ok_or(NoAnswer::NotConfigured)?;
    let base = match meta.base {
        Some(b) => b.to_string(),
        None => host
            .url
            .clone()
            .filter(|u| !u.trim().is_empty())
            .ok_or(NoAnswer::NotConfigured)?,
    };
    let model = pick.model.clone().filter(|m| !m.trim().is_empty());
    if pick_needs_model(host, meta) && model.is_none() {
        return Err(NoAnswer::NotConfigured);
    }
    // A ROUTE THE CATALOG STATES FOR THIS MODEL wins over the preset's: a
    // router can serve one model on one route and the next on another. Read
    // only for a preset whose catalog states routes at all.
    let stated = match (catalog_route_field(meta), model.as_deref()) {
        (Some(_), Some(m)) => crate::catalog::cached_route(&state.pg, &pick.host, m).await,
        _ => None,
    };
    let url = request_url(&base, host, meta, wire, stated.as_deref());
    let (key, lender) = host_key(state, s, &pick.host, host, meta, &url).await?;
    let (endpoint, provider_prefs) = lender_rules(wire, lender);
    if key.is_none() && meta.key == KeyNeed::Required {
        return Err(NoAnswer::Unusable(format!(
            "{} needs a key: add one to the host, or borrow one from Language models.",
            host.label
        )));
    }
    Ok(Target {
        host: pick.host.clone(),
        preset: meta.id.to_string(),
        label: host.label.clone(),
        wire,
        ceiling: logprob_ceiling(&url),
        books_as: format!("{DECISION_PREFIX}{}", pick.host),
        class: host_class(meta.hosting, &url),
        url,
        key,
        model,
        timeout_ms: s.timeout(),
        endpoint,
        provider_prefs,
    })
}

/// WHAT A BORROWED KEY'S ENDPOINT ADDS, by wire — pure. Chat: the endpoint's
/// defaults and OpenRouter flag, merged by `wire::outbound_for` as for an
/// endpoint-form pick. System One: OpenRouter's `provider` preferences. A
/// classifier's `/predict`, or a key of the host's own, adds nothing.
pub fn lender_rules(
    wire: &str,
    lender: Option<EndpointCall>,
) -> (Option<EndpointCall>, Option<Value>) {
    match (wire, lender) {
        (WIRE_CHAT, Some(l)) => (Some(l), None),
        (WIRE_SYSTEMONE, Some(l)) if l.openrouter => (
            None,
            l.defaults
                .get("provider")
                .filter(|p| p.is_object())
                .cloned(),
        ),
        _ => (None, None),
    }
}

/// The key a host authenticates with, opened — and, when it is borrowed, the
/// lending endpoint's name, request defaults (as the relay builds them, the
/// live US pool included), whether it is OpenRouter, and whether `url` (where
/// the request goes) is under that endpoint's own base. Refuses only a borrow
/// that cannot be honoured (the endpoint gone, moved, or with nothing to
/// lend); a host with no key at all answers None, and whether it needs one is
/// the caller's question.
pub(crate) async fn host_key(
    state: &AppState,
    s: &DecideState,
    id: &str,
    host: &Host,
    meta: &DecideProviderMeta,
    url: &str,
) -> Result<(Option<String>, Option<EndpointCall>), NoAnswer> {
    let mut lender = None;
    let key = if let Some(sealed) = s.keys.get(id).filter(|k| !k.is_empty()) {
        // A seal that no longer opens is no key: the host refuses below if
        // it needs one, and the secrets page lists it as unreadable.
        match state.secretbox().await {
            Ok(sb) => sb.open(sealed).ok(),
            Err(_) => None,
        }
    } else if let Some(from) = host.key_from.as_deref() {
        let ep = endpoint_by_id(&state.pg, from)
            .await
            .ok_or_else(|| NoAnswer::Unusable(BORROW_GONE.into()))?;
        if !may_lend(meta, host, &ep) {
            return Err(NoAnswer::Unusable(format!(
                "{} on Language models no longer points at this host, so its key is not sent here. Add a key here, or borrow another.",
                ep.name
            )));
        }
        let key = resolve_endpoint_key(state, &ep).await;
        if key.is_none() {
            return Err(NoAnswer::Unusable(format!(
                "{} on Language models has no key to lend. Add a key there, or one here.",
                ep.name
            )));
        }
        lender = Some(EndpointCall {
            name: ep.name.clone(),
            defaults: endpoint_defaults(&ep).await,
            openrouter: speaks_openrouter(&ep),
            at_base: endpoint_base(&ep).is_some_and(|b| url_under(url, b)),
        });
        key
    } else {
        None
    };
    Ok((key, lender))
}

/// An endpoint's base: its own, else its provider's native one.
fn base_of(ep: &LlmEndpoint) -> Result<String, NoAnswer> {
    endpoint_base(ep).map(String::from).ok_or_else(|| {
        NoAnswer::Unusable(format!(
            "The endpoint \"{}\" has no base URL and none is known for the {} provider.",
            ep.name, ep.provider
        ))
    })
}

async fn builtin_target(
    state: &AppState,
    s: &DecideState,
    pick: &Pick,
) -> Result<Target, NoAnswer> {
    let model = pick
        .model
        .clone()
        .filter(|m| !m.trim().is_empty())
        .ok_or(NoAnswer::NotConfigured)?;
    let label = meta_of(BUILTIN_HOST)
        .map(|m| m.label)
        .unwrap_or("Your language models")
        .to_string();
    if let Some(eid) = pick.endpoint.as_deref() {
        // THE ENDPOINT FORM: the model id is the endpoint's, whole.
        let ep = endpoint_by_id(&state.pg, eid)
            .await
            .ok_or_else(|| NoAnswer::Unusable(ENDPOINT_GONE.into()))?;
        let key = resolve_endpoint_key(state, &ep).await;
        let defaults = endpoint_defaults(&ep).await;
        return endpoint_form_target(label, &ep, model, key, defaults, s.timeout());
    }
    // THE LEGACY FORM, resolved as v1 resolved it.
    let eps = list_endpoints(&state.pg)
        .await
        .map_err(|e| NoAnswer::Unusable(format!("The endpoint list could not be read: {e}")))?;
    let (ep, upstream) = legacy_endpoint(&eps, &model)?;
    let url = join(&base_of(ep)?, "/chat/completions");
    let key = resolve_endpoint_key(state, ep).await;
    Ok(Target {
        host: BUILTIN_HOST.into(),
        preset: BUILTIN_HOST.into(),
        label,
        wire: WIRE_CHAT,
        ceiling: logprob_ceiling(&url),
        url,
        key,
        model: Some(upstream.to_string()),
        timeout_ms: s.timeout(),
        endpoint: None,
        provider_prefs: None,
        books_as: ep.name.clone(),
        class: endpoint_class(ep),
    })
}

/// THE ENDPOINT FORM'S TARGET, pure: the endpoint's own chat route, its key
/// (resolved by the caller), and the model id WHOLE — `llama3:8b` is sent as
/// `llama3:8b`, never split at its colon the way a v1 `endpoint:model` is —
/// with the endpoint's request defaults and OpenRouter flag for the wire to
/// merge, and the gateway's learned-parameter store in play (the request is
/// that endpoint's own).
pub fn endpoint_form_target(
    label: String,
    ep: &LlmEndpoint,
    model: String,
    key: Option<String>,
    defaults: Value,
    timeout_ms: u64,
) -> Result<Target, NoAnswer> {
    let url = join(&base_of(ep)?, "/chat/completions");
    Ok(Target {
        host: BUILTIN_HOST.into(),
        preset: BUILTIN_HOST.into(),
        label,
        wire: WIRE_CHAT,
        ceiling: logprob_ceiling(&url),
        url,
        key,
        model: Some(model),
        timeout_ms,
        endpoint: Some(EndpointCall {
            name: ep.name.clone(),
            defaults,
            openrouter: speaks_openrouter(ep),
            at_base: true,
        }),
        provider_prefs: None,
        books_as: ep.name.clone(),
        class: endpoint_class(ep),
    })
}

/// A v1 `model` on the built-in host — `endpoint:model` or a bare id — split
/// once, so a model id containing a colon still resolves by its endpoint
/// hint, and the endpoint it names. A model id no registered endpoint serves
/// looks exactly like a working config until the first call, so its failure
/// is spelled out.
pub fn legacy_endpoint<'a, 'm>(
    eps: &'a [LlmEndpoint],
    spec: &'m str,
) -> Result<(&'a LlmEndpoint, &'m str), NoAnswer> {
    let (hint, model) = match spec.split_once(':') {
        Some((ep, m)) => (Some(ep), m),
        None => (None, spec),
    };
    eps.iter()
        .find(|e| match hint {
            Some(h) => e.id == h || e.name == h || e.provider == h,
            None => e.models.iter().any(|m| m == model),
        })
        .map(|e| (e, model))
        .ok_or_else(|| match hint {
            Some(h) => NoAnswer::Unusable(format!(
                "No registered endpoint matches \"{h}\". Use the endpoint's name, id or provider."
            )),
            None => NoAnswer::Unusable(format!(
                "No registered endpoint serves \"{model}\". Name one as endpoint:model, or refresh that endpoint's catalog on /models."
            )),
        })
}

// ── A Language-models endpoint going away ────────────────────────────────────

/// What on the decision port leans on one Language-models endpoint: the pick,
/// when it runs there, and the hosts that borrow its key (by label).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EndpointUse {
    /// The pick runs on this endpoint (the built-in host): removing it turns
    /// decisions off.
    pub pick: bool,
    pub hosts: Vec<String>,
    /// THE BORROWING HOST THE PICK RUNS ON, by label. Removing the endpoint
    /// leaves that host needing a key, and the pick stays — on and failing,
    /// its sites recording their silences — so decisions stop answering
    /// until the host has a key of its own. The confirm says so.
    pub pick_host: Option<String>,
}

impl EndpointUse {
    pub fn any(&self) -> bool {
        self.pick || !self.hosts.is_empty()
    }

    /// The 409's `decide` member.
    pub fn to_json(&self) -> Value {
        json!({"pick": self.pick, "hosts": self.hosts, "pickHost": self.pick_host})
    }

    /// The `endpoint.delete` audit row's `after`: what the removal released.
    pub fn audit_value(&self) -> Value {
        json!({"decide": self.to_json()})
    }
}

/// What leans on `ep`, read off the state — pure.
pub fn endpoint_use(s: &DecideState, ep: &LlmEndpoint, eps: &[LlmEndpoint]) -> EndpointUse {
    let pick = s.pick.as_ref().is_some_and(|p| {
        p.host == BUILTIN_HOST
            && match p.endpoint.as_deref() {
                Some(id) => id == ep.id,
                None => p
                    .model
                    .as_deref()
                    .and_then(|m| legacy_endpoint(eps, m).ok())
                    .is_some_and(|(e, _)| e.id == ep.id),
            }
    });
    let borrows = |h: &Host| h.key_from.as_deref() == Some(ep.id.as_str());
    let hosts = s
        .hosts_in_order()
        .into_iter()
        .filter(|(_, h)| borrows(h))
        .map(|(_, h)| h.label.clone())
        .collect();
    let pick_host = s
        .pick
        .as_ref()
        .filter(|p| !s.has_key(&p.host))
        .and_then(|p| s.hosts.get(&p.host))
        .filter(|h| borrows(h))
        .map(|h| h.label.clone());
    EndpointUse {
        pick,
        hosts,
        pick_host,
    }
}

/// Let go of `ep`: a pick that runs on it turns decisions off. Pure.
///
/// A HOST THAT BORROWS ITS KEY KEEPS `keyFrom`, naming an endpoint that is
/// gone — which is exactly what makes it read "Needs a key" with the
/// sentence saying why (`BORROW_GONE`), and refuse at dispatch so a pick on
/// it stays on and failing. Dropping the borrow instead would leave a custom
/// or classifier host (whose key is optional) reading "No key required" and
/// sending its decisions with no key at all.
pub fn release(s: &mut DecideState, ep: &LlmEndpoint, eps: &[LlmEndpoint]) -> EndpointUse {
    let used = endpoint_use(s, ep, eps);
    if used.pick {
        s.pick = None;
    }
    used
}

/// What leans on this endpoint now.
pub async fn endpoint_in_use(state: &AppState, ep: &LlmEndpoint) -> EndpointUse {
    let s = crate::config::get_state(&state.pg).await;
    let eps = list_endpoints(&state.pg).await.unwrap_or_default();
    endpoint_use(&s, ep, &eps)
}

/// Release this endpoint, under the row lock. `eps` is the endpoint list as
/// it stood before the endpoint went — a v1 pick names its endpoint by name
/// or by a model only that list can resolve. Written only when the pick ran
/// on it, so an endpoint whose removal changes nothing here never writes the
/// row (and never writes a v1 row's upgrade).
pub async fn release_endpoint(
    state: &AppState,
    ep: &LlmEndpoint,
    eps: &[LlmEndpoint],
) -> Result<EndpointUse, String> {
    let s = crate::config::get_state(&state.pg).await;
    let used = endpoint_use(&s, ep, eps);
    if !used.pick {
        return Ok(used);
    }
    update_state(&state.pg, |s| Ok(release(s, ep, eps)))
        .await
        .map(|(used, _)| used)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{TYPESAFE_BASE, WIRE_DECISIONS, WIRE_PREDICT, WIRE_SYSTEMONE};

    fn ep(
        id: &str,
        name: &str,
        provider: &str,
        base: Option<&str>,
        models: &[&str],
    ) -> LlmEndpoint {
        LlmEndpoint {
            id: id.into(),
            name: name.into(),
            provider: provider.into(),
            base_url: base.map(String::from),
            class: "cloud".into(),
            api_key_env: None,
            context_length: None,
            models: models.iter().map(|m| m.to_string()).collect(),
            price_in_per_mtok: None,
            price_out_per_mtok: None,
            model_prices: Value::Null,
            auto_prices: Value::Null,
            request_defaults: Value::Null,
            model_efforts: Value::Null,
        }
    }

    fn host(preset: &str, url: Option<&str>) -> Host {
        Host {
            preset: preset.into(),
            label: preset.into(),
            url: url.map(String::from),
            ..Default::default()
        }
    }

    #[test]
    fn routes_per_preset_and_per_host_with_one_slash_between() {
        let typesafe = meta_of("typesafe").unwrap();
        let tei = meta_of("tei").unwrap();
        let custom = meta_of("custom").unwrap();
        let ts = host("typesafe", None);
        assert_eq!(
            join(TYPESAFE_BASE, &route_of(&ts, typesafe, WIRE_SYSTEMONE)),
            "https://api.typesafe.ai/v1/systemone"
        );
        let t = host("tei", Some("http://tei.internal:80/"));
        assert_eq!(
            join(t.url.as_deref().unwrap(), &route_of(&t, tei, WIRE_PREDICT)),
            "http://tei.internal:80/predict"
        );
        // custom: the wire's own route, or the operator's path.
        let mut c = host("custom", Some("https://router.example//"));
        for (wire, want) in [
            ("systemone", "https://router.example/v1/systemone"),
            ("chat", "https://router.example/chat/completions"),
            ("predict", "https://router.example/predict"),
        ] {
            assert_eq!(
                join(c.url.as_deref().unwrap(), &route_of(&c, custom, wire)),
                want
            );
        }
        c.path = Some("/v1/decisions".into());
        assert_eq!(
            join(
                c.url.as_deref().unwrap(),
                &route_of(&c, custom, "systemone")
            ),
            "https://router.example/v1/decisions"
        );
        c.path = Some("api/alpha/decisions".into());
        assert_eq!(
            join("https://openrouter.ai", &route_of(&c, custom, "systemone")),
            "https://openrouter.ai/api/alpha/decisions"
        );
        // A path on a preset that is not custom is not honoured.
        let mut ts2 = ts.clone();
        ts2.path = Some("/elsewhere".into());
        assert_eq!(route_of(&ts2, typesafe, WIRE_SYSTEMONE), "/v1/systemone");
    }

    #[test]
    fn a_route_the_catalog_states_is_resolved_against_the_hosts_origin() {
        for (base, route, want) in [
            (
                "https://openrouter.ai/api/v1",
                "/api/alpha/decisions",
                "https://openrouter.ai/api/alpha/decisions",
            ),
            (
                "https://openrouter.ai",
                "/api/alpha/decisions",
                "https://openrouter.ai/api/alpha/decisions",
            ),
            (
                "http://127.0.0.1:8080/v1/",
                "v1/decisions",
                "http://127.0.0.1:8080/v1/decisions",
            ),
            (
                "https://a.example/v1",
                "https://a.example:443/v2/decide",
                "https://a.example:443/v2/decide",
            ),
        ] {
            assert_eq!(
                resolve_route(base, route).as_deref(),
                Some(want),
                "{base} + {route}"
            );
        }
        // A CATALOG DOES NOT GET TO SEND THE KEY ELSEWHERE: an absolute route
        // at another host, port or scheme is ignored, and the preset's own
        // route is used.
        for (base, route) in [
            ("https://a.example", "https://b.example/x"),
            ("https://a.example", "https://a.example:8443/x"),
            ("https://a.example", "http://a.example/x"),
            ("https://a.example", "https://"),
        ] {
            assert_eq!(resolve_route(base, route), None, "{base} + {route}");
        }
        // Nor does a relative reference: whatever it resolves to is held to
        // the base's origin, as reqwest would parse it.
        for route in [
            "//evil.example/api/alpha/decisions",
            "@evil.example/api/alpha/decisions",
            "\\\\evil.example/api/alpha/decisions",
            ":8443/api/alpha/decisions",
        ] {
            let base = "https://openrouter.ai";
            if let Some(url) = resolve_route(base, route) {
                assert_eq!(
                    url_origin(&url),
                    url_origin(base),
                    "{route} resolved to {url}"
                );
            }
        }
        // Only OpenRouter's catalog states routes; the field is read only
        // where one does.
        for p in crate::config::DECIDE_PROVIDERS {
            let want = (p.id == "openrouter").then_some("endpoints");
            assert_eq!(catalog_route_field(p), want, "{}", p.id);
        }
    }

    // ── The router presets ───────────────────────────────────────────────────

    #[test]
    fn every_router_preset_routes_to_its_documented_address() {
        // EVERY preset this registry gained, each at the address its own
        // documentation gives — and at an operator's URL for the ones that
        // run wherever they are put.
        for (id, url, want) in [
            ("openrouter", None, "https://openrouter.ai/api/v1/systemone"),
            ("requesty", None, "https://router.requesty.ai/v1/systemone"),
            ("deepinfra", None, "https://api.deepinfra.com/v1/systemone"),
            (
                "fireworks",
                None,
                "https://api.fireworks.ai/inference/v1/systemone",
            ),
            ("baseten", None, "https://inference.baseten.co/v1/systemone"),
            ("perplexity", None, "https://api.perplexity.ai/v1/decisions"),
            ("openai", None, "https://api.openai.com/v1/decisions"),
            ("vercel", None, "https://ai-gateway.vercel.sh/v1/decisions"),
            (
                "ollama",
                Some("http://localhost:11434/"),
                "http://localhost:11434/v1/systemone",
            ),
            (
                "ollama",
                Some("https://ollama.com"),
                "https://ollama.com/v1/systemone",
            ),
            (
                "lmstudio",
                Some("http://localhost:1234"),
                "http://localhost:1234/v1/systemone",
            ),
            (
                "vllm",
                Some("http://10.0.0.5:8000"),
                "http://10.0.0.5:8000/v1/systemone",
            ),
        ] {
            let meta = meta_of(id).unwrap();
            let h = host(id, url);
            let base = host_base(meta, &h).expect("a base");
            assert_eq!(
                request_url(base, &h, meta, meta.wire, None),
                want,
                "{id} at {url:?}"
            );
            // The body is the shape the host's own documentation gives —
            // Perplexity's `/v1/decisions` included, which takes System One's.
            let shape = if ["openai", "vercel"].contains(&id) {
                WIRE_DECISIONS
            } else {
                WIRE_SYSTEMONE
            };
            assert_eq!(meta.wire, shape, "{id}");
        }
        // A configurable preset with no URL has nowhere to send anything.
        for id in ["ollama", "lmstudio", "vllm"] {
            assert_eq!(host_base(meta_of(id).unwrap(), &host(id, None)), None);
        }
        // The fallback-only and docs-sourced hosts' addresses are the ones
        // their pages give, read out of the pages committed as evidence.
        let page = crate::sources::tests::fixture_text;
        assert!(
            page("tests/fixtures/docs/fireworks-post-systemone.txt")
                .contains("POST https://api.fireworks.ai/inference/v1/systemone")
        );
        assert!(
            page("tests/fixtures/docs/baseten-decision-models.txt")
                .contains("https://inference.baseten.co/v1/systemone")
        );
        let pplx = page("tests/fixtures/docs/perplexity-decisions-post.txt");
        assert!(pplx.contains("  - url: https://api.perplexity.ai\n"));
        assert!(pplx.contains("````yaml post /v1/decisions"));
        // OpenAI's and Vercel's, read out of theirs.
        assert!(
            page("tests/fixtures/docs/openai-decisions-create.txt")
                .contains("curl https://api.openai.com/v1/decisions")
        );
        let vercel = page("tests/fixtures/docs/vercel-openai-decisions.txt");
        assert!(vercel.contains("https://ai-gateway.vercel.sh/v1\n"));
        assert!(vercel.contains("POST /decisions\n"));
    }

    #[test]
    fn openrouter_routes_each_model_to_the_decisions_entry_its_catalog_names() {
        let meta = meta_of("openrouter").unwrap();
        let h = host("openrouter", None);
        let base = host_base(meta, &h).unwrap();
        // What the catalog read caches for each model — the route dispatch
        // reads back (`catalog::cached_route`).
        let listing = crate::catalog::read(
            &meta.catalog.expect("a catalog"),
            &crate::sources::tests::fixture("tests/fixtures/catalog/openrouter.json"),
        );
        let route = |id: &str| {
            listing
                .rows
                .iter()
                .find(|m| m["id"] == id)
                .and_then(|m| m["route"].as_str())
        };
        // Jev, and models that list extractions beside decisions.
        for id in [
            "typesafe/jev-1.14",
            "liquid/d1.2",
            "~perplexity/pplx-decider-latest:free",
        ] {
            assert_eq!(
                request_url(base, &h, meta, meta.wire, route(id)),
                "https://openrouter.ai/api/alpha/decisions",
                "{id}"
            );
        }
        // A model the catalog does not route — not offered, or typed — goes
        // to the route OpenRouter documents for System One models.
        assert_eq!(route("cloudflare/clairic"), None);
        assert_eq!(
            request_url(base, &h, meta, meta.wire, None),
            "https://openrouter.ai/api/v1/systemone"
        );
        // A route at another origin never moves the key there.
        assert_eq!(
            request_url(
                base,
                &h,
                meta,
                meta.wire,
                Some("https://elsewhere.example/api/alpha/decisions")
            ),
            "https://openrouter.ai/api/v1/systemone"
        );
    }

    #[test]
    fn a_router_preset_borrows_from_its_language_models_row_by_origin_and_never_by_hostname() {
        // Each provider as the Language models page adds it
        // (`ui/src/lib/models.ts`): OpenRouter by its slug with no base URL of
        // its own; DeepInfra, Fireworks and Perplexity as CUSTOM endpoints
        // with a base URL; the rest as custom endpoints an operator points.
        let all = [
            ep("or", "openrouter", "openrouter", None, &[]),
            ep(
                "di",
                "deepinfra",
                "custom",
                Some("https://api.deepinfra.com/v1/openai"),
                &[],
            ),
            ep(
                "fw",
                "fireworks",
                "custom",
                Some("https://api.fireworks.ai/inference/v1"),
                &[],
            ),
            ep(
                "px",
                "perplexity",
                "custom",
                Some("https://api.perplexity.ai"),
                &[],
            ),
            ep(
                "rq",
                "requesty",
                "custom",
                Some("https://router.requesty.ai/v1"),
                &[],
            ),
            ep(
                "bt",
                "baseten",
                "custom",
                Some("https://inference.baseten.co/v1"),
                &[],
            ),
            ep(
                "ol",
                "ollama",
                "custom",
                Some("http://localhost:11434/v1"),
                &[],
            ),
            ep(
                "lm",
                "lmstudio",
                "custom",
                Some("http://localhost:1234/v1"),
                &[],
            ),
            ep(
                "vl",
                "vllm",
                "custom",
                Some("http://localhost:8000/v1"),
                &[],
            ),
            // OpenAI by its own provider, with no base URL of its own; Vercel
            // AI Gateway, which Language models has no provider for, as a
            // custom endpoint at its OpenAI-compatible base.
            ep("oa", "openai", "openai", None, &[]),
            ep(
                "vc",
                "vercel",
                "custom",
                Some("https://ai-gateway.vercel.sh/v1"),
                &[],
            ),
        ];
        for (preset, url, lender) in [
            ("openrouter", None, "or"),
            ("deepinfra", None, "di"),
            ("fireworks", None, "fw"),
            ("perplexity", None, "px"),
            ("requesty", None, "rq"),
            ("baseten", None, "bt"),
            ("openai", None, "oa"),
            ("vercel", None, "vc"),
            ("ollama", Some("http://localhost:11434"), "ol"),
            ("lmstudio", Some("http://localhost:1234"), "lm"),
            ("vllm", Some("http://localhost:8000"), "vl"),
        ] {
            let meta = meta_of(preset).unwrap();
            assert!(meta.borrows(), "{preset}");
            let got: Vec<&str> = lenders(meta, &host(preset, url), &all)
                .iter()
                .map(|e| e.id.as_str())
                .collect();
            assert_eq!(
                got,
                vec![lender],
                "{preset}: its own row lends, and only it"
            );
        }
        // THE ORIGIN, NOT THE HOSTNAME: plain http, another port, another
        // host and a lookalike all lend nothing; the default port written
        // out is the same origin.
        let deepinfra = meta_of("deepinfra").unwrap();
        let h = host("deepinfra", None);
        let at = |base: &str| ep("x", "x", "custom", Some(base), &[]);
        for (base, why) in [
            ("http://api.deepinfra.com/v1/openai", "plain http"),
            ("https://api.deepinfra.com:8443/v1/openai", "another port"),
            ("https://deepinfra.com/v1/openai", "another host"),
            (
                "https://api.deepinfra.com.proxy.example/v1/openai",
                "a lookalike",
            ),
        ] {
            assert!(!may_lend(deepinfra, &h, &at(base)), "{why}");
        }
        assert!(may_lend(
            deepinfra,
            &h,
            &at("https://api.deepinfra.com:443/v1/openai")
        ));
        // A custom endpoint whose slug claims a provider lends by where it
        // calls, not by what it is called.
        assert!(!may_lend(
            deepinfra,
            &h,
            &ep(
                "y",
                "y",
                "deepinfra",
                Some("https://proxy.corp.example/v1"),
                &[]
            )
        ));
        // OpenRouter: by its slug with no base of its own, or by origin —
        // never through a proxy, whatever the slug says.
        let openrouter = meta_of("openrouter").unwrap();
        let orh = host("openrouter", None);
        for (provider, base, lends) in [
            ("openrouter", None, true),
            ("openrouter", Some("https://openrouter.ai/api/v1"), true),
            ("custom", Some("https://openrouter.ai/api/v1"), true),
            (
                "openrouter",
                Some("https://proxy.corp.example/api/v1"),
                false,
            ),
            ("custom", Some("http://openrouter.ai/api/v1"), false),
        ] {
            assert_eq!(
                may_lend(openrouter, &orh, &ep("e", "e", provider, base, &[])),
                lends,
                "{provider} at {base:?}"
            );
        }
        // An operator-URL preset with no URL yet borrows from nobody.
        assert!(!may_lend(
            meta_of("ollama").unwrap(),
            &host("ollama", None),
            &all[6]
        ));
        // OpenAI: by its slug with no base of its own, or by origin — a
        // custom endpoint at api.openai.com lends too — and never through a
        // proxy whatever the slug says, nor over plain http.
        let openai = meta_of("openai").unwrap();
        let oah = host("openai", None);
        for (provider, base, lends) in [
            ("openai", None, true),
            ("openai", Some("https://api.openai.com/v1"), true),
            ("custom", Some("https://api.openai.com/v1"), true),
            ("openai", Some("https://proxy.corp.example/v1"), false),
            ("custom", Some("http://api.openai.com/v1"), false),
            ("openrouter", None, false),
        ] {
            assert_eq!(
                may_lend(openai, &oah, &ep("e", "e", provider, base, &[])),
                lends,
                "{provider} at {base:?}"
            );
        }
        // Vercel: only by origin. A slug names no Vercel provider, and the
        // gateway's other hosts (vercel.com) are not this origin.
        let vercel = meta_of("vercel").unwrap();
        let vch = host("vercel", None);
        for (provider, base, lends) in [
            ("custom", Some("https://ai-gateway.vercel.sh/v1"), true),
            ("custom", Some("https://ai-gateway.vercel.sh"), true),
            ("vercel", None, false),
            ("custom", Some("https://vercel.com/v1"), false),
            ("custom", Some("http://ai-gateway.vercel.sh/v1"), false),
        ] {
            assert_eq!(
                may_lend(vercel, &vch, &ep("e", "e", provider, base, &[])),
                lends,
                "{provider} at {base:?}"
            );
        }
    }

    #[test]
    fn the_openrouter_preset_borrowing_an_openrouter_key_carries_its_no_train_preferences() {
        // THE SAME PATH a borrowing System One host takes (`target`): the
        // route from the catalog, the lender's rules by wire, and the body.
        let meta = meta_of("openrouter").unwrap();
        let mut lending = ep("or", "openrouter", "openrouter", None, &[]);
        lending.request_defaults = json!({"provider": {"data_collection": "deny"}});
        let h = Host {
            key_from: Some(lending.id.clone()),
            ..host("openrouter", None)
        };
        assert!(may_lend(meta, &h, &lending));
        let listing = crate::catalog::read(
            &meta.catalog.expect("a catalog"),
            &crate::sources::tests::fixture("tests/fixtures/catalog/openrouter.json"),
        );
        let stated = listing
            .rows
            .iter()
            .find(|m| m["id"] == "typesafe/jev-1.14")
            .and_then(|m| m["route"].as_str());
        let url = request_url(host_base(meta, &h).unwrap(), &h, meta, meta.wire, stated);
        assert_eq!(url, "https://openrouter.ai/api/alpha/decisions");
        // The lender as `host_key` builds it: the endpoint's defaults as the
        // relay builds them (`endpoint_defaults` adds the live US pool to a
        // no-train OpenRouter endpoint; the pool here stands in for it).
        let lender = EndpointCall {
            name: lending.name.clone(),
            defaults: json!({"provider": {"data_collection": "deny", "only": ["us-a", "us-b"]}}),
            openrouter: speaks_openrouter(&lending),
            at_base: endpoint_base(&lending).is_some_and(|b| url_under(&url, b)),
        };
        assert!(lender.openrouter);
        assert!(!lender.at_base, "the decisions route is not under /api/v1");
        let (endpoint, provider_prefs) = lender_rules(meta.wire, Some(lender));
        assert_eq!(endpoint, None, "System One takes no chat extras");
        let t = Target {
            host: "openrouter".into(),
            preset: meta.id.into(),
            label: meta.label.into(),
            wire: meta.wire,
            ceiling: logprob_ceiling(&url),
            url,
            key: Some("or-key".into()),
            model: Some("typesafe/jev-1.14".into()),
            timeout_ms: 4_000,
            endpoint,
            provider_prefs,
            books_as: "decide:openrouter".into(),
            class: "cloud",
        };
        let ask = crate::Ask::new(json!({"ticket": "checkout is down"}))
            .q("q", crate::Question::noul("Is this urgent?"));
        let body = &crate::wire::outbound_for(&t, &ask).expect("a body")[0].body;
        assert_eq!(
            body["provider"],
            json!({"data_collection": "deny", "only": ["us-a", "us-b"]})
        );
        assert_eq!(body["model"], json!("typesafe/jev-1.14"));
        // A key of the host's own brings no endpoint's rules.
        assert_eq!(lender_rules(meta.wire, None), (None, None));
    }

    #[test]
    fn a_borrowed_key_brings_its_endpoints_rules_to_every_wire_that_takes_them() {
        let lender = |openrouter: bool| EndpointCall {
            name: "or".into(),
            defaults: json!({"provider": {"data_collection": "deny", "only": ["us-a"]}, "transforms": []}),
            openrouter,
            at_base: true,
        };
        // Chat: the whole call, merged by the wire as for an endpoint-form
        // pick — require_parameters included on OpenRouter.
        assert_eq!(
            lender_rules("chat", Some(lender(true))),
            (Some(lender(true)), None)
        );
        assert_eq!(
            lender_rules("chat", Some(lender(false))),
            (Some(lender(false)), None)
        );
        // System One: OpenRouter's provider preferences, and nobody else's.
        assert_eq!(
            lender_rules("systemone", Some(lender(true))),
            (
                None,
                Some(json!({"data_collection": "deny", "only": ["us-a"]}))
            )
        );
        assert_eq!(lender_rules("systemone", Some(lender(false))), (None, None));
        // A classifier, or no lender at all: nothing.
        assert_eq!(lender_rules("predict", Some(lender(true))), (None, None));
        assert_eq!(lender_rules("chat", None), (None, None));
    }

    #[test]
    fn top_logprobs_respects_each_documented_ceiling() {
        assert_eq!(
            logprob_ceiling("https://router.huggingface.co/v1/chat/completions"),
            5
        );
        assert_eq!(
            logprob_ceiling("https://api.fireworks.ai/inference/v1/chat/completions"),
            5
        );
        for other in [
            "https://openrouter.ai/api/v1/chat/completions",
            "http://localhost:11434/v1/chat/completions",
            "not a url",
        ] {
            assert_eq!(logprob_ceiling(other), 20, "{other}");
        }
    }

    #[test]
    fn a_key_is_lent_only_by_an_endpoint_on_the_hosts_own_host() {
        let custom = meta_of("custom").unwrap();
        let typesafe = meta_of("typesafe").unwrap();
        let or = ep("e1", "openrouter", "openrouter", None, &[]);
        let lab = ep("e2", "lab", "custom", Some("http://10.0.0.5:8080/v1"), &[]);
        let h = host("custom", Some("https://openrouter.ai"));
        // The native base counts as the endpoint's host.
        assert!(may_lend(custom, &h, &or));
        assert!(!may_lend(custom, &h, &lab));
        let h2 = host("custom", Some("http://10.0.0.5:8080"));
        assert!(may_lend(custom, &h2, &lab));
        assert!(!may_lend(custom, &h2, &or));
        // No URL, no borrowing by URL; and TypeSafe borrows from nobody.
        assert!(!may_lend(custom, &host("custom", None), &lab));
        assert!(!may_lend(typesafe, &host("typesafe", None), &or));
        // THE SAME MACHINE IS NOT THE SAME SERVICE: another port, or plain
        // http where the endpoint calls over https, borrows nothing.
        let tei = meta_of("tei").unwrap();
        let litellm = ep("e3", "litellm", "custom", Some("http://10.0.0.5:4000"), &[]);
        assert!(!may_lend(
            tei,
            &host("tei", Some("http://10.0.0.5:8080")),
            &litellm
        ));
        assert!(may_lend(
            tei,
            &host("tei", Some("http://10.0.0.5:4000/")),
            &litellm
        ));
        let openai = ep("e4", "openai", "openai", None, &[]);
        assert!(!may_lend(
            custom,
            &host("custom", Some("http://api.openai.com")),
            &openai
        ));
        assert!(may_lend(
            custom,
            &host("custom", Some("https://api.openai.com:443")),
            &openai
        ));
        // An OpenRouter-slugged endpoint pointed at a proxy is the proxy's.
        let proxied = ep(
            "e5",
            "or-proxy",
            "openrouter",
            Some("https://proxy.corp.example/api/v1"),
            &[],
        );
        assert!(!speaks_openrouter(&ep(
            "e6",
            "x",
            "custom",
            Some("https://proxy.corp.example"),
            &[]
        )));
        assert!(
            speaks_openrouter(&proxied),
            "the relay still treats it as OpenRouter"
        );
        assert!(!may_lend(custom, &h, &proxied));
        let both = [or.clone(), lab.clone()];
        assert_eq!(
            lenders(custom, &h2, &both)
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            vec!["e2"]
        );
    }

    fn eps_of(list: Vec<LlmEndpoint>, lending: &[&str]) -> Endpoints {
        Endpoints {
            list,
            lending: lending.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_hosts_key_status_for_every_key_state() {
        let mut s = DecideState::default();
        let lab = ep("e2", "lab", "custom", Some("http://10.0.0.5:8080"), &[]);
        let eps = eps_of(vec![lab.clone()], &["e2"]);
        let none_lend = eps_of(vec![lab.clone()], &[]);
        let gone = eps_of(vec![], &[]);
        // Stored, and an emptied seal that is not.
        s.hosts.insert("t".into(), host("typesafe", None));
        s.keys.insert("t".into(), "seal".into());
        assert_eq!(key_status(&s, "t", &s.hosts["t"], &eps).word, "Key stored");
        s.keys.insert("t".into(), String::new());
        assert_eq!(key_status(&s, "t", &s.hosts["t"], &eps).word, "Needs a key");
        // Optional with none.
        s.hosts
            .insert("c".into(), host("custom", Some("http://10.0.0.5:8080")));
        assert_eq!(
            key_status(&s, "c", &s.hosts["c"], &eps).word,
            "No key required"
        );
        // Borrowed: lending, gone, not lending, moved elsewhere.
        s.hosts.get_mut("c").unwrap().key_from = Some("e2".into());
        let c = s.hosts["c"].clone();
        assert_eq!(
            key_status(&s, "c", &c, &eps).word,
            "Key from Language models"
        );
        let st = key_status(&s, "c", &c, &gone);
        assert_eq!(
            (st.word, st.note.as_deref()),
            ("Needs a key", Some(BORROW_GONE))
        );
        assert!(
            key_status(&s, "c", &c, &none_lend)
                .note
                .is_some_and(|n| n.contains("no key to lend"))
        );
        let moved = eps_of(
            vec![ep("e2", "lab", "custom", Some("http://10.9.9.9"), &[])],
            &["e2"],
        );
        assert!(
            key_status(&s, "c", &c, &moved)
                .note
                .is_some_and(|n| n.contains("no longer points at this host"))
        );
        // The public view says all of it and carries no seal.
        s.keys.insert("t".into(), "SEALED-BYTES".into());
        s.hosts.get_mut("t").unwrap().legacy_key = true;
        let public = hosts_public(&s, &eps);
        let text = serde_json::to_string(&public).unwrap();
        assert!(!text.contains("SEALED-BYTES"), "{text}");
        let t = public.iter().find(|h| h["id"] == "t").unwrap();
        assert_eq!(t["hasKey"], json!(true));
        assert_eq!(t["legacyKey"], json!(true));
        let c = public.iter().find(|h| h["id"] == "c").unwrap();
        assert_eq!(
            c["keyFrom"],
            json!({"id": "e2", "name": "lab", "exists": true, "lends": true})
        );
        assert_eq!(
            c["route"],
            json!(null),
            "custom with no wire has no route yet"
        );
        assert_eq!(public.last().unwrap()["id"], json!(BUILTIN_HOST));
    }

    #[test]
    fn the_pick_reads_off_ready_removed_or_unusable_with_its_reason() {
        let eps = eps_of(
            vec![ep(
                "e1",
                "ollama",
                "custom",
                Some("http://o:11434/v1"),
                &["llama3:8b"],
            )],
            &[],
        );
        let mut s = DecideState::default();
        assert_eq!(pick_status(&s, &eps)["state"], "off");
        s.pick = Some(Pick {
            host: "gone".into(),
            ..Default::default()
        });
        assert_eq!(pick_status(&s, &eps)["state"], "host-removed");
        s.hosts.insert("t".into(), host("typesafe", None));
        s.pick = Some(Pick {
            host: "t".into(),
            endpoint: None,
            model: Some("jev-latest".into()),
        });
        assert_eq!(pick_status(&s, &eps)["state"], "unusable", "no key");
        s.keys.insert("t".into(), "seal".into());
        assert_eq!(pick_status(&s, &eps)["state"], "ready");
        // The built-in host: endpoint form, legacy form, nothing named.
        for (endpoint, model, want) in [
            (Some("e1"), Some("llama3:8b"), "ready"),
            (Some("e9"), Some("llama3:8b"), "unusable"),
            (None, Some("ollama:llama3:8b"), "ready"),
            // v1's own rule: a bare id with a colon is read as endpoint:model.
            (None, Some("llama3:8b"), "unusable"),
            (None, Some("nobody-serves-this"), "unusable"),
            (None, None, "unusable"),
        ] {
            s.pick = Some(Pick {
                host: BUILTIN_HOST.into(),
                endpoint: endpoint.map(String::from),
                model: model.map(String::from),
            });
            assert_eq!(
                pick_status(&s, &eps)["state"],
                want,
                "{endpoint:?} {model:?}"
            );
        }
    }

    #[test]
    fn a_custom_endpoint_on_the_decisions_wire_is_never_picked_without_a_model() {
        // OpenAI Decisions takes no request without `model`, whoever hosts
        // it; the other wires a custom endpoint can declare may serve the
        // one model they were started with, so the host alone is a pick.
        let eps = eps_of(vec![], &[]);
        for (wire, needs) in [
            (WIRE_DECISIONS, true),
            (WIRE_SYSTEMONE, false),
            (WIRE_CHAT, false),
            (WIRE_PREDICT, false),
        ] {
            let mut h = host("custom", Some("http://127.0.0.1:9/"));
            h.wire = Some(wire.into());
            let meta = meta_of("custom").unwrap();
            assert_eq!(pick_needs_model(&h, meta), needs, "{wire}");
            let mut s = DecideState::default();
            s.hosts.insert("c".into(), h);
            s.pick = Some(Pick {
                host: "c".into(),
                ..Default::default()
            });
            let st = pick_status(&s, &eps);
            if needs {
                assert_eq!(
                    st,
                    json!({"state": "unusable", "reason": "No model is named."}),
                    "{wire}"
                );
            } else {
                assert_eq!(st, json!({"state": "ready"}), "{wire}");
            }
            // A blank model is no model.
            s.pick = Some(Pick {
                host: "c".into(),
                endpoint: None,
                model: Some("  ".into()),
            });
            assert_eq!(pick_status(&s, &eps)["state"] == "ready", !needs, "{wire}");
            // Named, it is ready on every wire.
            s.pick = Some(Pick {
                host: "c".into(),
                endpoint: None,
                model: Some("m".into()),
            });
            assert_eq!(pick_status(&s, &eps), json!({"state": "ready"}), "{wire}");
        }
        // A preset that needs a model still needs one, whatever its wire.
        let typesafe = host("typesafe", None);
        assert!(pick_needs_model(&typesafe, meta_of("typesafe").unwrap()));
        // A custom endpoint that has not declared a wire is refused for that,
        // before any model is asked for.
        assert!(!pick_needs_model(
            &host("custom", None),
            meta_of("custom").unwrap()
        ));
    }

    #[test]
    fn the_legacy_form_splits_once_and_the_endpoint_form_keeps_colon_ids_whole() {
        let list = vec![
            ep(
                "e1",
                "ollama",
                "custom",
                Some("http://o:11434/v1"),
                &["llama3:8b"],
            ),
            ep("e2", "openai", "openai", None, &["gpt-x"]),
        ];
        // endpoint:model splits ONCE, at the first colon.
        let (e, m) = legacy_endpoint(&list, "ollama:llama3:8b").unwrap();
        assert_eq!((e.id.as_str(), m), ("e1", "llama3:8b"));
        // A bare id resolves by catalog, and a bare id with a colon is read as
        // endpoint:model — the v1 rule, which is exactly why the endpoint form
        // exists.
        assert_eq!(legacy_endpoint(&list, "gpt-x").unwrap().0.id, "e2");
        assert!(legacy_endpoint(&list, "llama3:8b").is_err());
        let s = DecideState {
            pick: Some(Pick {
                host: BUILTIN_HOST.into(),
                endpoint: Some("e1".into()),
                model: Some("llama3:8b".into()),
            }),
            ..Default::default()
        };
        assert!(endpoint_use(&s, &list[0], &list).pick);
        assert!(!endpoint_use(&s, &list[1], &list).pick);
    }

    #[test]
    fn the_endpoint_form_sends_the_model_whole_to_its_endpoints_own_route() {
        let mut ollama = ep(
            "e1",
            "ollama",
            "custom",
            Some("http://o:11434/v1/"),
            &["llama3:8b"],
        );
        let defaults = json!({"provider": {"data_collection": "deny"}});
        let t = endpoint_form_target(
            "Your language models".into(),
            &ollama,
            "llama3:8b".into(),
            Some("k".into()),
            defaults.clone(),
            4_000,
        )
        .unwrap();
        // WHAT IS STORED IS WHAT IS SENT: the id is never split at its colon.
        assert_eq!(t.model.as_deref(), Some("llama3:8b"));
        assert_eq!(t.url, "http://o:11434/v1/chat/completions");
        assert_eq!(t.key.as_deref(), Some("k"));
        assert_eq!(t.wire, WIRE_CHAT);
        assert_eq!(
            t.endpoint,
            Some(EndpointCall {
                name: "ollama".into(),
                defaults: defaults.clone(),
                openrouter: false,
                at_base: true,
            })
        );
        // And on the wire, the body carries it whole, with the defaults.
        let ask = crate::Ask::new(json!("x")).q("q", crate::Question::noul("urgent?"));
        let body = &crate::wire::outbound_for(&t, &ask).expect("a body")[0].body;
        assert_eq!(body["model"], json!("llama3:8b"));
        assert_eq!(body["provider"]["data_collection"], json!("deny"));
        // A native base when the endpoint has none of its own; OpenRouter by
        // its slug.
        let or = ep("e2", "openrouter", "openrouter", None, &[]);
        let t = endpoint_form_target("L".into(), &or, "a/b:free".into(), None, json!({}), 4_000)
            .unwrap();
        assert_eq!(t.url, "https://openrouter.ai/api/v1/chat/completions");
        assert_eq!(t.model.as_deref(), Some("a/b:free"));
        assert!(t.endpoint.unwrap().openrouter);
        // No base at all is a sentence, not a guess.
        ollama.base_url = None;
        assert!(matches!(
            endpoint_form_target("L".into(), &ollama, "m".into(), None, json!({}), 4_000),
            Err(NoAnswer::Unusable(_))
        ));
    }

    #[test]
    fn letting_go_of_an_endpoint_turns_its_pick_off_and_leaves_its_borrowers_needing_a_key() {
        let list = vec![
            ep(
                "e1",
                "ollama",
                "custom",
                Some("http://o:11434/v1"),
                &["llama3:8b"],
            ),
            ep("e2", "lab", "custom", Some("http://10.0.0.5:8080"), &[]),
        ];
        let mut s = DecideState::default();
        let mut lab = host("custom", Some("http://10.0.0.5:8080"));
        lab.label = "Lab".into();
        lab.key_from = Some("e2".into());
        s.hosts.insert("lab".into(), lab);
        s.pick = Some(Pick {
            host: BUILTIN_HOST.into(),
            endpoint: None,
            model: Some("ollama:llama3:8b".into()),
        });
        // e1 runs the pick (legacy form); e2 lends Lab its key.
        assert_eq!(
            endpoint_use(&s, &list[0], &list),
            EndpointUse {
                pick: true,
                hosts: vec![],
                pick_host: None,
            }
        );
        let used = release(&mut s, &list[1], &list);
        assert_eq!(
            used,
            EndpointUse {
                pick: false,
                hosts: vec!["Lab".into()],
                pick_host: None,
            }
        );
        assert!(s.pick.is_some(), "the pick did not run on e2");
        // THE BORROW STAYS, naming an endpoint that is gone — so a host whose
        // key is optional reads "Needs a key" and says why, rather than "No
        // key required".
        assert_eq!(s.hosts["lab"].key_from.as_deref(), Some("e2"));
        let after = eps_of(vec![list[0].clone()], &[]);
        let st = key_status(&s, "lab", &s.hosts["lab"], &after);
        assert_eq!(
            (st.word, st.note.as_deref()),
            ("Needs a key", Some(BORROW_GONE))
        );
        let used = release(&mut s, &list[0], &list);
        assert!(used.pick);
        assert_eq!(s.pick, None);
        assert_eq!(
            used.to_json(),
            json!({"pick": true, "hosts": [], "pickHost": null})
        );
        assert_eq!(used.audit_value()["decide"], used.to_json());
    }

    #[test]
    fn a_pick_on_a_borrowing_host_is_named_and_stays_on_and_failing() {
        let list = vec![ep("e2", "lab", "custom", Some("http://10.0.0.5:8080"), &[])];
        let mut s = DecideState::default();
        let mut lab = host("custom", Some("http://10.0.0.5:8080"));
        lab.label = "Lab".into();
        lab.wire = Some("chat".into());
        lab.key_from = Some("e2".into());
        s.hosts.insert("lab".into(), lab);
        s.pick = Some(Pick {
            host: "lab".into(),
            endpoint: None,
            model: Some("m".into()),
        });
        let used = release(&mut s, &list[0], &list);
        assert_eq!(
            used,
            EndpointUse {
                pick: false,
                hosts: vec!["Lab".into()],
                pick_host: Some("Lab".into()),
            }
        );
        assert!(used.any());
        // The pick stays — the port is on — and it cannot be asked.
        assert!(!crate::config::port_off(&s));
        let st = pick_status(&s, &eps_of(vec![], &[]));
        assert_eq!(st["state"], json!("unusable"));
        assert_eq!(st["reason"], json!(BORROW_GONE));
        // A host with a key of its own is not left without one.
        s.keys.insert("lab".into(), "seal".into());
        assert_eq!(endpoint_use(&s, &list[0], &list).pick_host, None);
    }

    #[test]
    fn a_host_is_local_or_cloud_by_the_rule_language_models_files_an_endpoint_by() {
        // inferClass (ui/src/lib/models.ts) holds the same table: your own
        // network is $0 in the ledger; anything else is a cloud a price must
        // come from.
        for local in [
            "http://localhost:1234/v1/systemone",
            "http://127.0.0.1:8080/predict",
            "http://10.0.0.5/v1",
            "http://192.168.1.20:1234",
            "http://172.16.0.2/v1",
            "http://172.31.255.1/v1",
            "http://169.254.10.1/v1",
            "http://tei:8080/predict",
            "http://gpu-box.local:8000/v1",
            "http://host.docker.internal:1234",
            "http://nas.home.arpa/v1",
            "http://studio.localhost:1234",
            "http://[::1]:1234/v1",
            "http://[fd12:3456::1]/v1",
            "http://[fe80::1]/v1",
            "http://user:pw@192.168.1.2/v1",
            "http://GPU-BOX.LOCAL./v1",
            "HTTP://LOCALHOST:1234/v1",
            "http://100.101.102.103:11434",
        ] {
            assert_eq!(infer_class(local), "local", "{local}");
        }
        for cloud in [
            "https://openrouter.ai/api/alpha/decisions",
            "https://lmstudio.example.com/api/v1",
            "http://172.32.0.1/v1",
            "http://8.8.8.8/v1",
            // Public names that only look private at the front.
            "http://10.0.0.5.example.com/v1",
            "http://127.evil.example/v1",
            "http://localhost.example.com/v1",
            "http://192.168.1.300/v1",
            "http://010.0.0.5/v1",
            "http://192.168.001.2/v1",
            "http://[2001:db8::1]/v1",
            "http://192.168.1.2@decide.example.com/v1",
            "HTTPS://provider.example/v1",
            "http://100.128.0.1/v1",
            "http://100.63.255.255/v1",
        ] {
            assert_eq!(infer_class(cloud), "cloud", "{cloud}");
        }
        // A Cloud preset is a cloud wherever it points, and a self-hosted
        // preset is $0 wherever it points — LM Studio never bills a token,
        // and no price could be set for it if it were filed a cloud. Only a
        // preset that could be either takes its address's class.
        use crate::config::Hosting;
        assert_eq!(host_class(Hosting::Cloud, "http://127.0.0.1:9"), "cloud");
        for url in [
            "https://lmstudio.example.com",
            "http://host.docker.internal:1234",
            "http://localhost:1234",
        ] {
            assert_eq!(host_class(Hosting::SelfHosted, url), "local", "{url}");
        }
        assert_eq!(host_class(Hosting::Inferred, "http://192.168.1.2"), "local");
        assert_eq!(
            host_class(Hosting::Inferred, "https://ollama.com/api"),
            "cloud"
        );
        // The one self-hosted preset there is, filed so.
        let lmstudio = crate::config::meta_of("lmstudio").expect("the LM Studio preset");
        assert_eq!(lmstudio.hosting, Hosting::SelfHosted);
    }
}
