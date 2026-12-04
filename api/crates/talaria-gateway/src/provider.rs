// Provider keys and catalogs: the native bases, the env-name gate, key
// resolution (sealed DB key first, env/fleet-.env fallback), and the live
// model-catalog fetchers that fill the stored catalog the effort ladder reads.

use regex::Regex;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use talaria_agent_auth::now_ms;
use talaria_body::percent_encode;
use talaria_state::AppState;

pub fn native_base(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "anthropic" => "https://api.anthropic.com/v1",
        "openai" => "https://api.openai.com/v1",
        "openrouter" => "https://openrouter.ai/api/v1",
        "deepseek" => "https://api.deepseek.com/v1",
        "x-ai" => "https://api.x.ai/v1",
        _ => return None,
    })
}

/// THE ANTHROPIC-PROTOCOL REFERENCE TABLE: providers with a KNOWN,
/// fixed Anthropic-compatible surface, addressed by provider slug. This is
/// the no-network answer for "where does this provider speak /v1/messages"
/// — the harness auth plane reads it to arm Claude Code without a probe.
/// Providers NOT here may still speak the protocol (a custom LiteLLM/vLLM
/// gateway at any base_url often does); `anthropic_surface` derives a
/// candidate from the endpoint's own base URL, verifies it once, and caches
/// the verdict on the row — so this table is the fast path, never the only
/// one. Add a row the day a provider ships a fixed Anthropic surface.
pub fn anthropic_base(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "anthropic" => "https://api.anthropic.com",
        // OpenRouter ships a first-party Anthropic-compatible surface —
        // their Claude Code integration doc points ANTHROPIC_BASE_URL at
        // /api/anthropic (NOT the OpenAI /api/v1).
        "openrouter" => "https://openrouter.ai/api/anthropic",
        // DeepSeek's own docs ("Using the Anthropic API") map the Anthropic
        // format at /anthropic beside the OpenAI /v1.
        "deepseek" => "https://api.deepseek.com/anthropic",
        // x-ai advertises Anthropic-SDK compatibility off the same base as
        // its OpenAI surface; the origin form feeds the probe, which
        // verifies before anything is cached.
        "x-ai" => "https://api.x.ai",
        _ => return None,
    })
}

pub fn default_key_env(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "anthropic" => "ANTHROPIC_API_KEY",
        "openai" => "OPENAI_API_KEY",
        "openrouter" => "OPENROUTER_API_KEY",
        "deepseek" => "DEEPSEEK_API_KEY",
        "x-ai" => "XAI_API_KEY",
        _ => return None,
    })
}

/// Env names the key resolver may read. Only provider-key-shaped vars — an
/// endpoint pairs an admin-chosen env name with an admin-chosen base URL, so
/// without this gate an admin could exfiltrate ANY env value (GH_TOKEN,
/// HERMES_KEY_*, LITELLM_MASTER_KEY) to an arbitrary host. Cross-provider
/// key-to-wrong-host remains possible for *_API_KEY names — that's the same
/// residual class as agent-config rendering and is part of the admin trust
/// model; everything else is refused here.
pub fn key_env_allowed(env_var: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(LLM_API_KEY|[A-Z][A-Z0-9_]*_API_KEY)$").unwrap())
        .is_match(env_var)
}

/// FLEET_DIR — the render output tree whose fleet.json is the transport table
/// of where each agent's gateway lives. The path rule lives in fleet_layout
/// now that the write plane resolves through it too; this is the read side's
/// alias for the same one definition.
pub fn fleet_dir() -> std::path::PathBuf {
    talaria_fleet_layout::fleet_dir()
}

fn fleet_env_path() -> std::path::PathBuf {
    fleet_dir().join(".env")
}

/// Resolve a key from the server env or the fleet .env — values never leave
/// the server.
pub async fn resolve_key(env_var: Option<&str>) -> Option<String> {
    let env_var = env_var?;
    if !key_env_allowed(env_var) {
        return None;
    }
    // An env var set but EMPTY falls through to the fleet .env.
    if let Ok(v) = std::env::var(env_var)
        && !v.is_empty()
    {
        return Some(v.trim().to_string());
    }
    let env = tokio::fs::read_to_string(fleet_env_path())
        .await
        .unwrap_or_default();
    let prefix = format!("{env_var}=");
    let line = env.lines().find(|l| l.starts_with(&prefix))?;
    let v = line[prefix.len()..].trim().to_string();
    // A bare `FOO=` line yields empty — and empty IS "no
    // key" at every call site.
    (!v.is_empty()).then_some(v)
}

/// The resolved key — cipher decrypt or env fallback, whichever won — is
/// served from a 60s window keyed by endpoint id: this used to be a
/// checkout AND a secretbox open on every completion, for a value that
/// changes only by admin rotation. The plaintext it guards already lives in
/// memory for the length of every upstream call and, on the env-fallback
/// path, in the environment forever — the cache extends its residence, not
/// its exposure. Key writes invalidate (see `invalidate_endpoint_key`).
const ENDPOINT_KEY_TTL: Duration = Duration::from_secs(60);

fn endpoint_key_cache()
-> &'static Mutex<std::collections::HashMap<String, (std::time::Instant, Option<String>)>> {
    static CACHE: OnceLock<
        Mutex<std::collections::HashMap<String, (std::time::Instant, Option<String>)>>,
    > = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// The provider's API key: the sealed key stored in the DB is the source of
/// truth (encrypted at rest, entered via /models — never in a config file).
/// An env var / fleet .env of the endpoint's api_key_env is a fallback for
/// ops overrides and pre-migration deployments.
pub async fn resolve_endpoint_key(
    state: &AppState,
    ep: &crate::registry::LlmEndpoint,
) -> Option<String> {
    {
        let c = endpoint_key_cache().lock().expect("endpoint key cache");
        if let Some((at, hit)) = c.get(&ep.id)
            && at.elapsed() < ENDPOINT_KEY_TTL
        {
            return hit.clone();
        }
    }
    let cipher: Option<String> =
        sqlx::query_scalar("select api_key_cipher from llm_endpoints where id::text = $1")
            .bind(&ep.id)
            .fetch_optional(&state.pg)
            .await
            .ok()
            .flatten();
    let resolved = if let Some(token) = cipher
        && let Ok(sb) = state.secretbox().await
        && let Ok(key) = sb.open(&token)
    {
        Some(key)
    } else {
        // tampered/old key material — fall through to env
        let env_name = ep
            .api_key_env
            .as_deref()
            .or_else(|| default_key_env(&ep.provider));
        resolve_key(env_name).await
    };
    endpoint_key_cache()
        .lock()
        .expect("endpoint key cache")
        .insert(ep.id.clone(), (std::time::Instant::now(), resolved.clone()));
    resolved
}

// ── Lending an endpoint's key outside the relay ──────────────────────────────

/// WHICH LANGUAGE-MODELS ENDPOINTS MAY LEND THEIR KEY to a caller that talks
/// to a provider directly (the reranker, a decision host): an endpoint whose
/// base URL's host is one of `hosts`, or — with no base URL of its own, so
/// its provider's native base is where it calls — whose provider slug is one
/// of `provider_slugs`. A key goes only where the endpoint it was saved for
/// already sends it — never to a host its endpoint does not point at, so an
/// `openrouter` endpoint routed through a proxy lends nothing to OpenRouter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Borrow<'a> {
    pub provider_slugs: &'a [&'a str],
    pub hosts: &'a [&'a str],
}

/// OpenRouter's rule: the provider slug, or a base URL on openrouter.ai.
pub const OPENROUTER_BORROW: Borrow<'static> = Borrow {
    provider_slugs: &["openrouter"],
    hosts: &["openrouter.ai"],
};

/// The host part of a URL, lowercased; None for anything that does not parse
/// as an absolute URL with a host.
pub fn url_host(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    parsed.host_str().map(|h| h.to_ascii_lowercase())
}

/// A URL's ORIGIN — scheme, lowercased host and effective port (the scheme's
/// default when none is written) — or None for anything that does not parse
/// as an absolute URL with a host. Two URLs on one machine at different
/// ports, or one over http and one over https, are different origins: a key
/// saved for one is not sent to the other.
pub fn url_origin(raw: &str) -> Option<(String, String, u16)> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let port = parsed.port_or_known_default()?;
    Some((parsed.scheme().to_string(), host, port))
}

/// Is `target` under `base` — the same origin, and a path at or below the
/// base's own? `https://h/api/v1/chat/completions` is under
/// `https://h/api/v1/`; `https://h/other` and `https://h:8443/api/v1/x` are
/// not.
pub fn url_under(target: &str, base: &str) -> bool {
    let (Ok(u), Ok(b)) = (url::Url::parse(target.trim()), url::Url::parse(base.trim())) else {
        return false;
    };
    if url_origin(u.as_str()).is_none() || url_origin(u.as_str()) != url_origin(b.as_str()) {
        return false;
    }
    let bp = b.path().trim_end_matches('/');
    let up = u.path();
    up == bp || up.starts_with(&format!("{bp}/"))
}

/// Where an endpoint's calls go: its own base URL, else its provider's native
/// base — the same order the relay builds the request in.
pub fn endpoint_base(ep: &crate::registry::LlmEndpoint) -> Option<&str> {
    ep.base_url
        .as_deref()
        .filter(|b| !b.trim().is_empty())
        .or_else(|| native_base(&ep.provider))
}

/// The host an endpoint's calls go to (`endpoint_base`'s host).
pub fn endpoint_host(ep: &crate::registry::LlmEndpoint) -> Option<String> {
    url_host(endpoint_base(ep)?)
}

/// The origin an endpoint's calls go to (`endpoint_base`'s origin).
pub fn endpoint_origin(ep: &crate::registry::LlmEndpoint) -> Option<(String, String, u16)> {
    url_origin(endpoint_base(ep)?)
}

/// Does this endpoint fall under `rule`? By where it calls: a base on one of
/// the rule's hosts, or no base of its own and a provider slug the rule
/// names (the native base is then where its key goes). A slug alone never
/// lends a key whose endpoint is pointed somewhere else.
pub fn lends_under(ep: &crate::registry::LlmEndpoint, rule: &Borrow<'_>) -> bool {
    let own_base = ep.base_url.as_deref().is_some_and(|b| !b.trim().is_empty());
    let by_slug = !own_base
        && rule
            .provider_slugs
            .iter()
            .any(|s| ep.provider.eq_ignore_ascii_case(s));
    by_slug
        || endpoint_host(ep).is_some_and(|h| rule.hosts.iter().any(|r| r.eq_ignore_ascii_case(&h)))
}

/// Every registered endpoint under `rule`, in the registry's own order (local
/// first, then by name) — the order a "first one that matches" caller has
/// always used.
pub async fn endpoints_matching(
    pg: &sqlx::PgPool,
    rule: &Borrow<'_>,
) -> Vec<crate::registry::LlmEndpoint> {
    crate::registry::list_endpoints(pg)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|ep| lends_under(ep, rule))
        .collect()
}

/// One endpoint by its id (the registry's lowercase, hyphenated spelling,
/// which is how every borrower stores it).
pub async fn endpoint_by_id(pg: &sqlx::PgPool, id: &str) -> Option<crate::registry::LlmEndpoint> {
    let key = id.trim().to_ascii_lowercase();
    crate::registry::list_endpoints(pg)
        .await
        .ok()?
        .into_iter()
        .find(|ep| ep.id == key)
}

/// The key the relay would send for this endpoint — `resolve_endpoint_key`
/// exactly, sealed key first and then the endpoint's key env, so a borrower
/// sends what the endpoint's own calls send and nothing else. An endpoint
/// that is gone lends nothing, and so does one whose key was removed with no
/// env key behind it.
pub async fn endpoint_key(state: &AppState, id: &str) -> Option<String> {
    let ep = endpoint_by_id(&state.pg, id).await?;
    resolve_endpoint_key(state, &ep).await
}

/// Open one endpoint's provider key for a background fetch (activity, generation
/// backfill). Sealed DB key first, then the endpoint's env fallback.
pub async fn open_stored_key(
    state: &AppState,
    endpoint_id: &str,
    provider: &str,
    api_key_env: Option<&str>,
) -> Option<String> {
    let cipher: Option<String> =
        sqlx::query_scalar("select api_key_cipher from llm_endpoints where id::text = $1")
            .bind(endpoint_id)
            .fetch_optional(&state.pg)
            .await
            .ok()
            .flatten();
    if let Some(token) = cipher
        && let Ok(sb) = state.secretbox().await
        && let Ok(key) = sb.open(&token)
    {
        return Some(key);
    }
    resolve_key(api_key_env.or_else(|| default_key_env(provider))).await
}

/// Drop an endpoint's key entry — or, with no id, the whole map (the boot
/// migration's shape). Every writer of `api_key_cipher` calls this: the
/// admin key write in registry.rs, `migrate_env_keys_to_cipher` here, and
/// secret_health's clear.
pub fn invalidate_endpoint_key(id: Option<&str>) {
    let mut c = endpoint_key_cache().lock().expect("endpoint key cache");
    match id {
        Some(id) => {
            c.remove(id);
        }
        None => c.clear(),
    }
}

/// One-time migration: seal any provider key that still lives only in the env
/// / fleet .env into the DB, so keys stop depending on config files.
/// Idempotent — only touches endpoints with no sealed key yet. Safe to call
/// on every boot (the endpoint list calls it on every read). Answers how many
/// keys it sealed.
///
/// A row whose key an admin REMOVED (`key_removed_at`, stamped by the
/// registry's key write) is skipped: it has no sealed key because someone
/// decided so, and sealing the env key back in undid Remove key on the very
/// next list read. A key that went missing any other way (secret_health
/// clearing one it cannot open) is still filled from the env.
pub async fn migrate_env_keys_to_cipher(state: &AppState) -> Result<usize, sqlx::Error> {
    let eps: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "select id::text, provider, api_key_env from llm_endpoints \
         where api_key_cipher is null and key_removed_at is null",
    )
    .fetch_all(&state.pg)
    .await?;
    let Ok(sb) = state.secretbox().await else {
        return Ok(0);
    };
    let mut sealed = 0;
    for (id, provider, api_key_env) in eps {
        let env_name = api_key_env
            .as_deref()
            .or_else(|| default_key_env(&provider));
        let Some(key) = resolve_key(env_name).await else {
            continue;
        };
        // The select's condition again: a key saved or removed while the env
        // was being read is the admin's, and wins.
        if let Ok(cipher) = sb.seal(&key)
            && sqlx::query(
                "update llm_endpoints set api_key_cipher = $2, updated_at = now() \
                 where id = $1::uuid and api_key_cipher is null and key_removed_at is null",
            )
            .bind(&id)
            .bind(cipher)
            .execute(&state.pg)
            .await
            .is_ok_and(|done| done.rows_affected() == 1)
        {
            sealed += 1;
        }
    }
    invalidate_endpoint_key(None);
    Ok(sealed)
}

struct UsPoolCache {
    at: u64,
    failed_at: Option<u64>,
    slugs: Vec<String>,
}

const US_POOL_TTL_MS: u64 = 15 * 60_000;
const US_POOL_FAILURE_BACKOFF_MS: u64 = 60_000;

/// Serve the cache as-is, or go fetch. Pure so the window arithmetic is
/// testable without the network.
fn us_pool_decision(at: u64, failed_at: Option<u64>, now: u64) -> UsPoolDecision {
    if now.saturating_sub(at) < US_POOL_TTL_MS {
        return UsPoolDecision::Serve;
    }
    if failed_at.is_some_and(|f| now.saturating_sub(f) < US_POOL_FAILURE_BACKOFF_MS) {
        return UsPoolDecision::Serve;
    }
    UsPoolDecision::Fetch
}

#[derive(Debug, PartialEq, Eq)]
enum UsPoolDecision {
    Serve,
    Fetch,
}

fn us_pool_flight() -> &'static tokio::sync::Mutex<()> {
    static F: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    F.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// OpenRouter's live US provider pool for no-train routing: every provider
/// whose datacenters include the US (or, when datacenters are unreported, is
/// US-headquartered). Fetched fresh — never a maintained list — and cached
/// briefly; a failed fetch serves the last good pool. ONE flight: at a TTL
/// lapse under N concurrent completions, the first fetcher refreshes and the
/// rest join its result instead of each hanging on its own 10s call.
pub async fn openrouter_us_pool() -> Option<Vec<String>> {
    {
        let cache = us_pool().lock().ok()?;
        if let Some(c) = cache.as_ref()
            && us_pool_decision(c.at, c.failed_at, now_ms() as u64) == UsPoolDecision::Serve
        {
            return (!c.slugs.is_empty()).then(|| c.slugs.clone());
        }
    }
    let _held = us_pool_flight().lock().await;
    // Re-check inside the gate: whoever finished first refreshed the window
    // (or stamped a failure), and everyone queued behind them stands down.
    {
        let cache = us_pool().lock().ok()?;
        if let Some(c) = cache.as_ref()
            && us_pool_decision(c.at, c.failed_at, now_ms() as u64) == UsPoolDecision::Serve
        {
            return (!c.slugs.is_empty()).then(|| c.slugs.clone());
        }
    }
    let fetch = async {
        let client = http();
        let r = client
            .get("https://openrouter.ai/api/v1/providers")
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .ok()?;
        if !r.status().is_success() {
            return None;
        }
        let j: serde_json::Value = r.json().await.ok()?;
        let data = j.get("data")?.as_array()?;
        let mut slugs: Vec<String> = data
            .iter()
            .filter(|p| {
                let slug = p.get("slug").and_then(|s| s.as_str());
                if slug.is_none() {
                    return false;
                }
                let dcs = p.get("datacenters").and_then(|d| d.as_array());
                match dcs {
                    Some(dcs) if !dcs.is_empty() => dcs.iter().any(|d| d.as_str() == Some("US")),
                    _ => p.get("headquarters").and_then(|h| h.as_str()) == Some("US"),
                }
            })
            .filter_map(|p| p.get("slug").and_then(|s| s.as_str()).map(String::from))
            .collect();
        slugs.sort();
        (!slugs.is_empty()).then_some(slugs)
    };
    match fetch.await {
        Some(slugs) => {
            if let Ok(mut cache) = us_pool().lock() {
                *cache = Some(UsPoolCache {
                    at: now_ms() as u64,
                    failed_at: None,
                    slugs: slugs.clone(),
                });
            }
            Some(slugs)
        }
        None => {
            // Stamp the failure, keep the last good pool serving.
            if let Ok(mut cache) = us_pool().lock()
                && let Some(c) = cache.as_mut()
            {
                c.failed_at = Some(now_ms() as u64);
            }
            us_pool()
                .lock()
                .ok()
                .and_then(|c| c.as_ref().map(|c| c.slugs.clone()))
        }
    }
}

fn us_pool() -> &'static Mutex<Option<UsPoolCache>> {
    static CACHE: OnceLock<Mutex<Option<UsPoolCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

// ── Live model catalogs ───────────────────────────────────────────────────────

/// USD per token parsed to per-MILLION tokens — the way everything else in
/// Talaria quotes a price. Each half independently absent.
pub struct CatalogPricing {
    pub in_per_m_tok: Option<f64>,
    pub out_per_m_tok: Option<f64>,
}

/// ONE MODEL AS THE PROVIDER DESCRIBES IT — the fields every OpenAI-compatible
/// catalog that publishes them agrees on, normalized.
///
/// WHY THIS TYPE EXISTS AT ALL: `string[]` ids once threw away OpenRouter's
/// `context_length`, `architecture.input_modalities`, `supported_parameters`
/// and `pricing`, and the cost was not abstract — the fitness page reported
/// "nothing advertises a context window" for a model whose catalog entry says
/// 1,048,576, and `tools`/`json`/`json-strict`/`vision` sat unmeasured on the
/// matrix while the provider had already answered all four for free.
///
/// EVERY FIELD IS ABSENT-BY-DEFAULT AND MEANS "THE PROVIDER DID NOT SAY".
/// Never "no" — see `capabilities_from_catalog` for why that distinction is
/// load-bearing rather than pedantic. All keys always serialize, so a stored
/// row written by this build can be told from a pre-feature one by the
/// `efforts` key being present (null included) — the backfill keys off that.
pub struct CatalogModel {
    pub id: String,
    pub name: Option<String>,
    pub context_length: Option<f64>,
    pub input_modalities: Option<Vec<String>>,
    pub supported_parameters: Option<Vec<String>>,
    /// The reasoning-effort levels this model accepts, exactly as the provider
    /// spells them. Absent when unpublished: a model with no list is a model
    /// nobody has vouched for, not a model that was refused.
    pub efforts: Option<Vec<String>>,
    pub pricing: Option<CatalogPricing>,
}

/// Integral numbers serialize without a decimal (`1048576`, not
/// `1048576.0`) — the integral range goes out as integers.
fn number_json(n: f64) -> serde_json::Value {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        serde_json::Value::Number((n as i64).into())
    } else {
        serde_json::Number::from_f64(n)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null)
    }
}

impl CatalogModel {
    /// The stored/wire shape, every key always, in declaration order.
    pub fn to_json(&self) -> serde_json::Value {
        let mut o = serde_json::Map::new();
        o.insert("id".into(), serde_json::Value::String(self.id.clone()));
        o.insert(
            "name".into(),
            self.name
                .clone()
                .map(serde_json::Value::String)
                .unwrap_or(serde_json::Value::Null),
        );
        o.insert(
            "contextLength".into(),
            self.context_length
                .map(number_json)
                .unwrap_or(serde_json::Value::Null),
        );
        o.insert(
            "inputModalities".into(),
            str_list_json(self.input_modalities.as_deref()),
        );
        o.insert(
            "supportedParameters".into(),
            str_list_json(self.supported_parameters.as_deref()),
        );
        o.insert("efforts".into(), str_list_json(self.efforts.as_deref()));
        let pricing = match &self.pricing {
            None => serde_json::Value::Null,
            Some(p) => {
                let mut po = serde_json::Map::new();
                po.insert(
                    "inPerMTok".into(),
                    p.in_per_m_tok
                        .map(number_json)
                        .unwrap_or(serde_json::Value::Null),
                );
                po.insert(
                    "outPerMTok".into(),
                    p.out_per_m_tok
                        .map(number_json)
                        .unwrap_or(serde_json::Value::Null),
                );
                serde_json::Value::Object(po)
            }
        };
        o.insert("pricing".into(), pricing);
        serde_json::Value::Object(o)
    }

    /// Read one back from the stored catalog. `model_catalog` is JSON that
    /// outlives the build that wrote it — anything off-shape is skipped, never
    /// a panic.
    pub fn from_json(v: &serde_json::Value) -> Option<CatalogModel> {
        let o = v.as_object()?;
        let id = o.get("id")?.as_str()?;
        if id.is_empty() {
            return None;
        }
        let list = |k: &str| -> Option<Option<Vec<String>>> {
            match o.get(k) {
                None => Some(None), // a pre-feature row: key absent
                Some(serde_json::Value::Null) => Some(None),
                Some(serde_json::Value::Array(a)) => {
                    let mut out = Vec::with_capacity(a.len());
                    for x in a {
                        out.push(x.as_str()?.to_string());
                    }
                    Some(Some(out))
                }
                Some(_) => None, // wrong shape: not a model row we can read
            }
        };
        Some(CatalogModel {
            id: id.to_string(),
            name: o.get("name").and_then(|n| n.as_str()).map(String::from),
            context_length: o.get("contextLength").and_then(|n| n.as_f64()),
            input_modalities: list("inputModalities")?,
            supported_parameters: list("supportedParameters")?,
            efforts: list("efforts")?,
            pricing: match o.get("pricing") {
                Some(serde_json::Value::Object(p)) => Some(CatalogPricing {
                    in_per_m_tok: p.get("inPerMTok").and_then(|n| n.as_f64()),
                    out_per_m_tok: p.get("outPerMTok").and_then(|n| n.as_f64()),
                }),
                _ => None,
            },
        })
    }
}

fn str_list_json(list: Option<&[String]>) -> serde_json::Value {
    match list {
        None => serde_json::Value::Null,
        Some(v) => serde_json::Value::Array(
            v.iter()
                .map(|s| serde_json::Value::String(s.clone()))
                .collect(),
        ),
    }
}

/// A JSON number where it is one; a numeric string parsed (trimmed;
/// empty/whitespace → 0); null for everything else. Hex strings are null,
/// not parsed — no provider prices in hex.
fn js_num(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok()
            }
        }
        _ => None,
    }
}

/// An array whose every element is a string, else null. An empty
/// array is a valid answer (explicitly no modalities), distinct from null.
fn js_strings(v: &serde_json::Value) -> Option<Vec<String>> {
    let a = v.as_array()?;
    let mut out = Vec::with_capacity(a.len());
    for x in a {
        out.push(x.as_str()?.to_string());
    }
    Some(out)
}

/// THE SMALLER OF THE WINDOWS OPENROUTER PUBLISHES. `context_length` is the
/// model's own; `top_provider.context_length` is what the endpoint it routes
/// to will actually accept, and it is routinely lower. A claim has to hold
/// for the request that gets made, not for the spec sheet.
fn window_of(m: &serde_json::Value) -> Option<f64> {
    let mut best: Option<f64> = None;
    for raw in [
        m.get("context_length"),
        m.get("top_provider").and_then(|t| t.get("context_length")),
        m.get("max_context_length"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(n) = js_num(raw)
            && n > 0.0
            && best.is_none_or(|b| n < b)
        {
            best = Some(n);
        }
    }
    best
}

/// `gemini` normalizes `models/`-prefixed ids to the bare id
/// its chat API is documented with.
fn to_catalog_model(raw: &serde_json::Value, gemini: bool) -> Option<CatalogModel> {
    // id falls back to name only when absent/null — a present-but-empty id
    // rejects the model without consulting name.
    let id = match raw.get("id") {
        Some(serde_json::Value::Null) | None => raw
            .get("name")
            .and_then(|n| n.as_str())
            .filter(|s| !s.is_empty())?,
        Some(v) => v.as_str().filter(|s| !s.is_empty())?,
    };
    let id = if gemini {
        id.strip_prefix("models/").unwrap_or(id)
    } else {
        id
    };
    // `modality: 'text+image->text'` is the older spelling, still served by
    // some entries. Split it rather than ignore it — it is the only vision
    // signal those rows carry. For a string modality the answer is always an
    // array (possibly empty), never null.
    let arch = raw.get("architecture").and_then(|a| a.as_object());
    let modalities = match arch.and_then(|a| a.get("input_modalities")) {
        Some(v) => js_strings(v),
        None => arch
            .and_then(|a| a.get("modality"))
            .and_then(|m| m.as_str())
            .map(|m| {
                m.split("->")
                    .next()
                    .unwrap_or("")
                    .split('+')
                    .filter(|p| !p.is_empty())
                    .map(String::from)
                    .collect::<Vec<_>>()
            }),
    };
    let in_tok = raw
        .get("pricing")
        .and_then(|p| p.get("prompt"))
        .and_then(js_num);
    let out_tok = raw
        .get("pricing")
        .and_then(|p| p.get("completion"))
        .and_then(js_num);
    let efforts = raw
        .get("reasoning")
        .and_then(|r| r.get("supported_efforts"))
        .and_then(js_strings)
        // An empty list means "not vouched for", never "cannot".
        .filter(|l| !l.is_empty());
    Some(CatalogModel {
        id: id.to_string(),
        name: raw.get("name").and_then(|n| n.as_str()).map(String::from),
        context_length: window_of(raw),
        input_modalities: modalities,
        supported_parameters: raw.get("supported_parameters").and_then(js_strings),
        efforts,
        pricing: match (in_tok, out_tok) {
            (None, None) => None,
            (in_per_m_tok, out_per_m_tok) => Some(CatalogPricing {
                in_per_m_tok: in_per_m_tok.map(|n| n * 1e6),
                out_per_m_tok: out_per_m_tok.map(|n| n * 1e6),
            }),
        },
    })
}

async fn perplexity_models() -> Result<Vec<String>, String> {
    let r = http()
        .get("https://docs.perplexity.ai/docs/sonar/models.md")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!(
            "the Perplexity docs answered {}",
            r.status().as_u16()
        ));
    }
    let text = r.text().await.map_err(|e| e.to_string())?;
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"/docs/sonar/models/([a-z0-9][a-z0-9.-]*)").unwrap());
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for cap in re.captures_iter(&text) {
        let id = cap[1].to_string();
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err(
            "could not read the model list from the Perplexity docs. Type an id manually."
                .to_string(),
        );
    }
    Ok(ids)
}

/// The localhost spelling of a docker-internal base URL, when the host is a
/// bare name (`inference-router` — no dot, not localhost): docker-internal
/// hostnames don't resolve from the host, and the compose stacks publish
/// their ports there. None when the fallback doesn't apply.
fn localhost_spelling(base: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^(https?)://([^/:]+)(:\d+)?(/.*)?$").unwrap());
    let m = re.captures(base)?;
    let host = m.get(2)?.as_str();
    if host.is_empty() || host.contains('.') || host == "localhost" {
        return None;
    }
    let port = m.get(3).map(|p| p.as_str()).unwrap_or("");
    let path = m.get(4).map(|p| p.as_str()).unwrap_or("");
    Some(format!("{}://localhost{port}{path}", m[1].to_lowercase()))
}

async fn fetch_models(
    base: &str,
    headers: &[(String, String)],
    qs: &str,
) -> Result<reqwest::Response, String> {
    let attempt = |url: String| async move {
        let mut req = http().get(&url).timeout(Duration::from_secs(10));
        for (k, v) in headers {
            req = req.header(k, v);
        }
        // Transport failures surface as undici-style bare messages — this
        // string rides the `available` route's note verbatim (byte-stable).
        req.send()
            .await
            .map_err(|e| talaria_undici::undici_message(&e))
    };
    let direct = attempt(format!("{base}/models{qs}")).await;
    match direct {
        Ok(r) => Ok(r),
        Err(err) => match localhost_spelling(base) {
            Some(local) => attempt(format!("{local}/models{qs}")).await,
            None => Err(err),
        },
    }
}

// ── What a provider said when it refused ─────────────────────────────────────

/// Pull the provider's OWN sentence out of an error body. Seven envelopes, each
/// one observed rather than guessed at:
///
///   `{"detail":{"error_type":…,"message":"…"}}`  TypeSafe's auth and model
///                                                refusals
///   `{"detail":[{"loc":…,"msg":"…"}]}`           FastAPI request validation
///   `{"detail":"Not Found"}`                     a bare route miss (Cerebras,
///                                                Mistral, Nebius, DeepInfra
///                                                and Replicate say their auth
///                                                refusals this way too)
///   `{"error":{"message":"…"}}`                  every OpenAI-compatible
///                                                endpoint, Anthropic included
///   `{"error":"…"}`                              Baseten, Hugging Face,
///                                                ollama.com
///   `{"errors":[{"code":…,"message":"…"}]}`      Cloudflare's v4 envelope
///   `{"message":"…"}`                            Cerebras chat, Novita
///
/// Anything else falls back to the body itself, clipped: bytes we cannot parse
/// are still the most informative thing we have, and a message of our own
/// invention is the failure this whole function exists to undo. Shared by the
/// decision wires (talaria-decide) and the model catalogs below, so a refusal
/// reads the same wherever the operator meets it.
///
/// KEY-SHAPED SPANS ARE REDACTED (`guard::redact_secrets`, the vault's
/// patterns): the quote goes on to a log line and an admin's browser, and an
/// error body can echo the credential it rejected. The fallback is redacted
/// BEFORE it is clipped — a key across the cut would otherwise be shortened
/// below its pattern's minimum length (a GitHub token cut at 35 of its 36
/// characters matches nothing) and go out nearly whole.
///
/// AN HTML PAGE IS QUOTED BY ITS HEADLINE, NOT ITS MARKUP. A web server's
/// error page (a 404 from a plain web server, seen live on the decision
/// port; Apache's and nginx's stock pages, captured) clipped to 300
/// characters is a doctype, a `<head>` and nothing anyone can read. The
/// page's `<title>` — else its first `<h1>`, else its visible text — is what
/// it says, tag-stripped and whitespace-collapsed (`html_heading`). Only a
/// page with none of those (a head cut off before its title) falls back to
/// the bytes. Redaction runs before the clip here too.
pub fn quote_error(text: &str) -> String {
    quote_error_typed(text, None)
}

/// `quote_error` with the server's `Content-Type`, where the caller has it:
/// `text/html` marks a page whatever it opens with, unless it opens as JSON.
/// Without one, the markup decides (`is_html_page`).
pub fn quote_error_typed(text: &str, content_type: Option<&str>) -> String {
    let page = text.trim();
    if !page.is_empty() && is_html_page(content_type, page) {
        let said = html_heading(page)
            .or_else(|| html_text(page))
            .unwrap_or_else(|| page.to_string());
        let whole = crate::guard::redact_secrets(&said, None).0;
        return talaria_body::truncate_utf16(&whole, 300).to_string();
    }
    let clipped = || {
        let whole = crate::guard::redact_secrets(text.trim(), None).0;
        talaria_body::truncate_utf16(&whole, 300).to_string()
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return clipped();
    };
    let one = |x: &serde_json::Value| -> Option<String> {
        x.get("message")
            .or_else(|| x.get("msg"))
            .and_then(serde_json::Value::as_str)
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
    };
    let from = |field: &str| -> Option<String> {
        match v.get(field)? {
            serde_json::Value::String(m) if !m.trim().is_empty() => Some(m.trim().to_string()),
            serde_json::Value::Object(_) => one(v.get(field)?),
            // Several validation complaints join, because the one that matters
            // is as likely to be the second as the first.
            serde_json::Value::Array(a) => {
                let msgs: Vec<String> = a.iter().filter_map(one).collect();
                if msgs.is_empty() {
                    None
                } else {
                    Some(msgs.join("; "))
                }
            }
            _ => None,
        }
    };
    from("detail")
        .or_else(|| from("error"))
        .or_else(|| from("errors"))
        .or_else(|| one(&v))
        .map(|said| crate::guard::redact_secrets(&said, None).0)
        .unwrap_or_else(clipped)
}

/// `quote_error` for a refusal to a request that carried a key: THE KEY IS
/// NEVER QUOTED BACK. A provider that echoes the bearer in its refusal (a
/// hand-rolled proxy, a debug build) would otherwise put the plaintext key in
/// an admin's browser and in the log. Every caller that sent a key quotes
/// through this, the catalogs below and the decision wires alike.
///
/// The key is struck from the body BEFORE the quote is clipped (so a key cut
/// at the 300th character leaves no prefix behind) and again after it is
/// parsed (so a key JSON escaped on the wire cannot come back out unescaped).
/// A key shorter than eight characters is left alone: it is too short to tell
/// apart from ordinary words, and too short to be worth hiding.
pub fn quote_refusal(text: &str, sent_key: Option<&str>) -> String {
    let strike = |t: &str| match sent_key.map(str::trim).filter(|k| k.len() >= 8) {
        Some(key) => t.replace(key, "[redacted key]"),
        None => t.to_string(),
    };
    strike(&quote_error(&strike(text)))
}

/// THE HEADLINE OF AN HTML PAGE — what a person sees in the tab or at the
/// top of the page: its `<title>`, else its first `<h1>`, with any tags
/// inside stripped, the common entities decoded and whitespace collapsed.
/// None when the page has neither, or both say nothing.
pub fn html_heading(page: &str) -> Option<String> {
    element_text(page, "title").or_else(|| element_text(page, "h1"))
}

/// The text inside a page's first `<name …>…</name>`, cleaned. The tag name
/// is matched without regard to ASCII case, and only as a whole name:
/// `<titlebar>` is not `<title>`. An element that is never closed (a page
/// cut off inside it) says nothing.
fn element_text(page: &str, name: &str) -> Option<String> {
    // ASCII lowercasing keeps every byte offset, so an index found in
    // `lower` slices `page` on the same character boundary.
    let lower = page.to_ascii_lowercase();
    let open = format!("<{name}");
    let close = format!("</{name}");
    let mut from = 0;
    while let Some(i) = lower[from..].find(&open) {
        let after = from + i + open.len();
        if !matches!(
            lower.as_bytes().get(after),
            Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')
        ) {
            from = after;
            continue;
        }
        let start = after + lower[after..].find('>')? + 1;
        let end = start + lower[start..].find(&close)?;
        let text = clean_html(&page[start..end]);
        return (!text.is_empty()).then_some(text);
    }
    None
}

/// What a page shows when it has no headline: its text, with its scripts and
/// styles dropped and every tag stripped. None when nothing is left.
fn html_text(page: &str) -> Option<String> {
    let mut rest = page.to_string();
    for name in ["script", "style"] {
        loop {
            let lower = rest.to_ascii_lowercase();
            let Some(at) = lower.find(&format!("<{name}")) else {
                break;
            };
            let end = lower[at..]
                .find(&format!("</{name}>"))
                .map(|e| at + e + name.len() + 3)
                .unwrap_or(rest.len());
            rest.replace_range(at..end, " ");
        }
    }
    let text = clean_html(&rest);
    (!text.is_empty()).then_some(text)
}

/// Markup to words: tags out (each leaves a space, so `404<br>Not Found`
/// stays two words), entities decoded, runs of whitespace one space.
fn clean_html(markup: &str) -> String {
    let mut text = String::with_capacity(markup.len());
    let mut in_tag = false;
    for c in markup.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    decode_entities(&text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The entities an error page's headline uses: the five XML ones, `&nbsp;`,
/// and numeric references. Anything else is left as written.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let entity = tail
            .find(';')
            .filter(|end| *end <= 10)
            .map(|end| &tail[1..end]);
        let decoded = entity.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => e
                .strip_prefix("#x")
                .or_else(|| e.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| e.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        });
        match (decoded, entity) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &tail[e.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The note a failed catalog read carries: the status, then the provider's
/// own words (`quote_refusal`), never a sentence of ours in their place. Only
/// a 404 keeps a next step after the quote, because "Not Found" alone does not
/// say what to do: most often the provider publishes no catalog at all.
///
/// An empty body has nothing to quote. An HTML page is a website's error page
/// (observed: Together's Next.js 404, Hugging Face's 401, Apache's and
/// nginx's stock 404s): the note names it as one and quotes its headline
/// (`html_heading`) — never its markup, which would bury the status — and a
/// page whose headline was cut off is named alone.
fn catalog_refusal(
    status: u16,
    content_type: Option<&str>,
    body: &str,
    sent_key: Option<&str>,
) -> String {
    let trimmed = body.trim_start();
    let html = !trimmed.is_empty() && is_html_page(content_type, trimmed);
    let quote = if trimmed.is_empty() {
        String::new()
    } else if html {
        html_heading(trimmed)
            .map(|h| quote_refusal(&h, sent_key))
            .unwrap_or_default()
    } else {
        quote_refusal(body, sent_key)
    };
    let mut note = format!("provider answered {status}");
    if html {
        note.push_str(" with an HTML page");
    }
    if !quote.is_empty() {
        note.push_str(": ");
        note.push_str(&quote);
    }
    if status == 404 {
        note.push_str(
            " — this provider doesn't publish a model catalog; type model ids from its docs",
        );
    }
    note
}

/// Whether a refusal is a web page rather than an API's answer. A body that
/// opens as JSON (`{` or `[`) is an API's answer whatever type it was sent
/// under — no page opens that way, and a framework that labels its JSON
/// errors `text/html` would otherwise lose the message inside the envelope.
/// Then the server's own `Content-Type` decides: every page observed was
/// served as `text/html`, and every API answer as something else (a JSON body
/// sent as `text/plain` included). The markup itself is the fallback for a
/// server that names no type: a doctype of any spelling (Apache's stock pages
/// open `<!DOCTYPE HTML PUBLIC "-//IETF//DTD HTML 2.0//EN">`) or a bare
/// `<html`.
fn is_html_page(content_type: Option<&str>, body: &str) -> bool {
    if body.starts_with(['{', '[']) {
        return false;
    }
    let media = content_type
        .and_then(|ct| ct.split(';').next())
        .map(str::trim);
    if media.is_some_and(|m| m.eq_ignore_ascii_case("text/html")) {
        return true;
    }
    let opens = |prefix: &str| {
        body.get(..prefix.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(prefix))
    };
    opens("<!doctype html") || opens("<html")
}

/// The models a provider reports right now, WITH everything it says about
/// them. Err carries the human message (logged inside
/// the refresh result; a failed fetch keeps the old entry).
pub async fn catalog_models(
    state: &AppState,
    ep: &crate::registry::LlmEndpoint,
) -> Result<Vec<CatalogModel>, String> {
    let base = match ep.base_url.as_deref().or_else(|| native_base(&ep.provider)) {
        Some(b) => b,
        None => return Err("no API base known for this provider".to_string()),
    };
    // Strip exactly ONE trailing slash.
    let base = base.strip_suffix('/').unwrap_or(base);
    // Perplexity has no catalog API; its docs give ids and nothing else, so
    // every descriptive field is honestly absent rather than guessed at.
    if base.contains("api.perplexity.ai") {
        return perplexity_models().await.map(|ids| {
            ids.into_iter()
                .map(|id| CatalogModel {
                    id,
                    name: None,
                    context_length: None,
                    input_modalities: None,
                    supported_parameters: None,
                    efforts: None,
                    pricing: None,
                })
                .collect()
        });
    }
    let key_env_name = ep
        .api_key_env
        .clone()
        .or_else(|| default_key_env(&ep.provider).map(String::from))
        .unwrap_or_else(|| "ANTHROPIC_API_KEY".to_string());
    let key = resolve_endpoint_key(state, ep).await;
    // Kept for one job: striking it from a refusal the provider echoes it in.
    let sent_key = key.clone();

    let mut headers: Vec<(String, String)> = Vec::new();
    if ep.provider == "anthropic" {
        let Some(key) = key else {
            return Err(format!(
                "add the API key for this provider (or set {key_env_name})"
            ));
        };
        headers.push(("x-api-key".into(), key));
        headers.push(("anthropic-version".into(), "2023-06-01".into()));
    } else if let Some(key) = key {
        headers.push(("Authorization".into(), format!("Bearer {key}")));
    }

    // Gemini's OpenAI-compat layer reports ids as "models/gemini-" while its
    // chat API is documented with the bare id.
    let gemini = base.contains("generativelanguage.googleapis.com");

    // Follow pagination where the provider pages (Anthropic defaults to 20
    // per page); OpenAI-compatible catalogs return everything in one response.
    // The provider's own ordering is preserved — OpenRouter lists newest
    // first, and first-wins dedupe depends on it.
    let mut out: Vec<CatalogModel> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let anthropic = ep.provider == "anthropic";
    let mut qs = if anthropic {
        "?limit=1000".to_string()
    } else {
        String::new()
    };
    for _page in 0..20 {
        let r = fetch_models(base, &headers, &qs).await?;
        if !r.status().is_success() {
            let status = r.status().as_u16();
            let content_type = r
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            // An unreadable body is an empty one: the status still stands.
            let body = r.text().await.unwrap_or_default();
            return Err(catalog_refusal(
                status,
                content_type.as_deref(),
                &body,
                sent_key.as_deref(),
            ));
        }
        let j: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
        let list: Vec<&serde_json::Value> = match &j {
            serde_json::Value::Array(a) => a.iter().collect(), // Together: bare array
            serde_json::Value::Object(o) => o
                .get("data")
                .or_else(|| o.get("models"))
                .and_then(|v| v.as_array())
                .map(|a| a.iter().collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        for raw in list {
            let Some(m) = to_catalog_model(raw, gemini) else {
                continue;
            };
            // First entry wins — the provider's own ordering puts the
            // canonical row first.
            if seen.insert(m.id.clone()) {
                out.push(m);
            }
        }
        let last_id = match &j {
            serde_json::Value::Object(o) => o.get("last_id").and_then(|v| v.as_str()),
            _ => None,
        };
        let has_more = match &j {
            serde_json::Value::Object(o) => o.get("has_more").and_then(|v| v.as_bool()),
            _ => None,
        };
        if has_more != Some(true) || last_id.is_none() {
            break;
        }
        let last_id = last_id.unwrap_or_default();
        if last_id.is_empty() {
            break;
        }
        qs = format!(
            "{}after_id={}",
            if anthropic { "?limit=1000&" } else { "?" },
            percent_encode(last_id)
        );
    }
    Ok(out)
}

/// The shared outbound client. Loopback and provider hosts, rustls, HTTP/2 —
/// one pool, no per-request client construction.
pub fn http() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                // Only the CONNECT phase is bounded here: the per-request
                // timeouts own the rest (600s for a chat turn, 10s for
                // catalogs), and a provider that accepts TCP then stalls
                // must not hold an unstarted turn forever.
                .connect_timeout(Duration::from_secs(10))
                .build()
                .expect("reqwest client builds")
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(provider: &str, base: Option<&str>) -> crate::registry::LlmEndpoint {
        crate::registry::LlmEndpoint {
            id: "e1".into(),
            name: "e".into(),
            provider: provider.into(),
            base_url: base.map(String::from),
            class: "cloud".into(),
            api_key_env: None,
            context_length: None,
            models: Vec::new(),
            price_in_per_mtok: None,
            price_out_per_mtok: None,
            model_prices: serde_json::Value::Null,
            auto_prices: serde_json::Value::Null,
            request_defaults: serde_json::Value::Null,
            model_efforts: serde_json::Value::Null,
        }
    }

    #[test]
    fn a_key_is_lent_only_where_its_endpoint_already_calls() {
        // The slug with no base of its own: the native base is OpenRouter's.
        assert!(lends_under(
            &endpoint("openrouter", None),
            &OPENROUTER_BORROW
        ));
        assert!(lends_under(
            &endpoint("openrouter", Some("")),
            &OPENROUTER_BORROW
        ));
        // A base on openrouter.ai lends whatever the slug says.
        assert!(lends_under(
            &endpoint("openrouter", Some("https://openrouter.ai/api/v1")),
            &OPENROUTER_BORROW
        ));
        assert!(lends_under(
            &endpoint("custom", Some("https://OpenRouter.ai/api/v1")),
            &OPENROUTER_BORROW
        ));
        // AN OPENROUTER ENDPOINT ROUTED THROUGH A PROXY sends its key to the
        // proxy, so it lends nothing to openrouter.ai.
        assert!(!lends_under(
            &endpoint("openrouter", Some("https://proxy.corp.example/api/v1")),
            &OPENROUTER_BORROW
        ));
        // A slug-only rule lends only from a row with no base of its own.
        let slug_only = Borrow {
            provider_slugs: &["openai"],
            hosts: &[],
        };
        assert!(lends_under(&endpoint("openai", None), &slug_only));
        assert!(!lends_under(
            &endpoint("openai", Some("https://api.openai.com/v1")),
            &slug_only
        ));
        assert!(!lends_under(
            &endpoint("anthropic", None),
            &OPENROUTER_BORROW
        ));
    }

    #[test]
    fn an_origin_is_scheme_host_and_effective_port() {
        assert_eq!(
            url_origin("https://API.example.com/v1"),
            Some(("https".into(), "api.example.com".into(), 443))
        );
        assert_eq!(
            url_origin("https://api.example.com:443/x"),
            url_origin("https://api.example.com/v1")
        );
        assert_ne!(
            url_origin("http://api.example.com"),
            url_origin("https://api.example.com")
        );
        assert_ne!(
            url_origin("http://10.0.0.5:4000"),
            url_origin("http://10.0.0.5:8080")
        );
        assert_eq!(url_origin("not a url"), None);
        // Under a base: the same origin and a path at or below it.
        assert!(url_under(
            "https://h.example/api/v1/chat/completions",
            "https://h.example/api/v1/"
        ));
        assert!(url_under("http://h:4000/chat/completions", "http://h:4000"));
        assert!(!url_under(
            "https://h.example/other",
            "https://h.example/api/v1"
        ));
        assert!(!url_under(
            "https://h.example/api/v10/x",
            "https://h.example/api/v1"
        ));
        assert!(!url_under(
            "https://h.example:8443/api/v1/x",
            "https://h.example/api/v1"
        ));
        assert!(!url_under(
            "http://h.example/api/v1/x",
            "https://h.example/api/v1"
        ));
        assert_eq!(
            endpoint_origin(&endpoint("openrouter", None)),
            Some(("https".into(), "openrouter.ai".into(), 443))
        );
    }

    #[test]
    fn the_anthropic_reference_table_answers_the_known_providers() {
        assert_eq!(
            anthropic_base("anthropic"),
            Some("https://api.anthropic.com")
        );
        assert_eq!(
            anthropic_base("openrouter"),
            Some("https://openrouter.ai/api/anthropic")
        );
        assert_eq!(
            anthropic_base("deepseek"),
            Some("https://api.deepseek.com/anthropic")
        );
        // Unknown providers answer None — the probe and cache own the custom
        // gateways; the table never guesses.
        assert_eq!(anthropic_base("custom"), None);
        assert_eq!(anthropic_base(""), None);
    }

    #[test]
    fn env_gate_admits_only_provider_key_shapes() {
        assert!(key_env_allowed("LLM_API_KEY"));
        assert!(key_env_allowed("ANTHROPIC_API_KEY"));
        assert!(key_env_allowed("SOMETHING_V2_API_KEY"));
        // The exfiltration shapes the gate exists to refuse.
        assert!(!key_env_allowed("GH_TOKEN"));
        assert!(!key_env_allowed("HERMES_KEY_MAIN"));
        assert!(!key_env_allowed("LITELLM_MASTER_KEY"));
        assert!(!key_env_allowed("PATH"));
        assert!(!key_env_allowed("API_KEY_LOWERCASE"));
    }

    #[test]
    fn the_us_pool_window_serves_fresh_backs_off_failure_refetches_after() {
        use UsPoolDecision::{Fetch, Serve};
        let now = 1_000_000_u64;
        // Fresh: any stamp inside 15 minutes serves.
        assert_eq!(us_pool_decision(now - 1, None, now), Serve);
        assert_eq!(us_pool_decision(now - US_POOL_TTL_MS + 1, None, now), Serve);
        // Stale with no failure on record: fetch.
        assert_eq!(us_pool_decision(now - US_POOL_TTL_MS, None, now), Fetch);
        // Stale with a recent failure: serve (stale) — one retry per minute
        // while OpenRouter is dark, not one per completion.
        assert_eq!(
            us_pool_decision(now - US_POOL_TTL_MS, Some(now - 1), now),
            Serve
        );
        assert_eq!(
            us_pool_decision(
                now - US_POOL_TTL_MS,
                Some(now - US_POOL_FAILURE_BACKOFF_MS + 1),
                now
            ),
            Serve
        );
        // The backoff lapses: fetch again.
        assert_eq!(
            us_pool_decision(
                now - US_POOL_TTL_MS,
                Some(now - US_POOL_FAILURE_BACKOFF_MS),
                now
            ),
            Fetch
        );
        // A clock that went backwards saturates rather than panics.
        assert_eq!(us_pool_decision(now + 1_000, Some(now + 2_000), now), Serve);
    }

    // ── What the provider said when it refused ───────────────────────────────
    //
    // Moved here from talaria-decide's wire.rs with `quote_error` itself: the
    // decision wires and the model catalogs quote a refusal the same way.

    #[test]
    fn quote_error_reads_every_envelope_these_endpoints_actually_send() {
        // CAPTURED, not imagined — these three are verbatim what
        // api.typesafe.ai answered to a real unauthenticated GET, a real bad
        // bearer, and a real unknown path.
        assert_eq!(
            quote_error(
                r#"{"detail":{"error_type":"authentication_error","message":"Must supply an API key! Check your request and try again."}}"#
            ),
            "Must supply an API key! Check your request and try again."
        );
        assert_eq!(
            quote_error(
                r#"{"detail":{"error_type":"authentication_error","message":"Cannot authenticate with the server. Please check your API key and try again."}}"#
            ),
            "Cannot authenticate with the server. Please check your API key and try again."
        );
        assert_eq!(quote_error(r#"{"detail":"Not Found"}"#), "Not Found");

        // FastAPI's validation shape, which the same service answers 422 with.
        // Both complaints join: the one that matters is as likely to be the
        // second.
        assert_eq!(
            quote_error(
                r#"{"detail":[{"loc":["body","model"],"msg":"field required"},{"loc":["body","state"],"msg":"not a valid dict"}]}"#
            ),
            "field required; not a valid dict"
        );

        // The OpenAI envelope — every endpoint the chat wire talks to.
        assert_eq!(
            quote_error(
                r#"{"error":{"message":"model not found","type":"invalid_request_error"}}"#
            ),
            "model not found"
        );
        // A top-level message is the simplest thing a custom endpoint sends.
        assert_eq!(quote_error(r#"{"message":"nope"}"#), "nope");
    }

    #[test]
    fn an_unparseable_or_empty_refusal_falls_back_to_the_bytes_rather_than_to_a_sentence_of_ours() {
        // The whole point: never substitute our guess for the endpoint's
        // answer. Bytes we cannot parse are still the most informative thing
        // available.
        assert_eq!(quote_error("  502 Bad Gateway\n"), "502 Bad Gateway");
        // A page with no headline is quoted by the words it shows.
        assert_eq!(quote_error("<html>nginx</html>"), "nginx");
        // An envelope present but empty is not a message.
        assert_eq!(quote_error(r#"{"detail":"   "}"#), r#"{"detail":"   "}"#);
        assert_eq!(quote_error(r#"{"detail":[]}"#), r#"{"detail":[]}"#);
        // And it is clipped, so a megabyte of HTML cannot become a panel.
        let long = format!("x{}", "y".repeat(1_000));
        assert!(quote_error(&long).chars().count() <= 310, "clipped");
    }

    // ── Every refusal on record ──────────────────────────────────────────────
    //
    // CAPTURED, not imagined. Each body below is what its URL answered to curl
    // with no key (the two rows marked "a made-up key" sent a made-up `hf_…`
    // bearer; a POST sent a JSON body, `{}` or a near-empty one), captured on
    // 2026-12-04 (UTC): every body in the series' errors-observed list, the
    // catalog URLs Models › Language models reads, and the stock 404 pages of
    // Apache and nginx. A long web page keeps only its head, because the head
    // is all the decision reads.
    //
    // A request whose body matched a row's byte for byte is not repeated:
    // OpenRouter's POST /api/v1/systemone and /api/alpha/decisions (as its
    // chat completions), TypeSafe's POST /v1/systemone (as its /v1/models),
    // DeepInfra's POST /v1/decisions and /v1/systemone (as its
    // /typesafe/v1/models), Requesty's POST /v1/systemone (as its chat
    // completions), TypeSafe's GET /v1/no-such/models and Requesty's GET
    // /v1/no-such/models (as their POST /v1/no-such-route). Together's POST
    // /v1/decisions answered a page whose head is the row's from GET
    // /no-such/models.
    //
    // Each row: the request, its status and Content-Type, the body, and the
    // provider's words `quote_error` must find in it (None: a web page, which
    // a catalog note names and never quotes).

    type Seen = (
        &'static str,
        u16,
        &'static str,
        &'static str,
        Option<&'static str>,
    );

    const SEEN: &[Seen] = &[
        (
            "GET https://api.groq.com/openai/v1/models",
            401,
            "application/json",
            "{\"error\":{\"message\":\"Invalid API Key\",\"type\":\"invalid_request_error\",\"code\":\"invalid_api_key\"}}\n",
            Some("Invalid API Key"),
        ),
        (
            "GET https://api.openai.com/v1/models",
            401,
            "application/json",
            "{\n  \"error\": {\n    \"message\": \"Missing bearer authentication in header\",\n    \"type\": \"invalid_request_error\",\n    \"param\": null,\n    \"code\": null\n  }\n}",
            Some("Missing bearer authentication in header"),
        ),
        (
            "GET https://api.anthropic.com/v1/models",
            401,
            "application/json",
            r#"{"type":"error","error":{"type":"authentication_error","message":"x-api-key header is required"},"request_id":"req_011Chg1zSs4DRQwmHosnuXHs"}"#,
            Some("x-api-key header is required"),
        ),
        (
            "GET https://api.typesafe.ai/v1/models",
            403,
            "application/json",
            r#"{"detail":{"error_type":"authentication_error","message":"Must supply an API key! Check your request and try again."}}"#,
            Some("Must supply an API key! Check your request and try again."),
        ),
        (
            "GET https://api.cerebras.ai/v1/models",
            403,
            "application/json",
            r#"{"detail":"Not authenticated"}"#,
            Some("Not authenticated"),
        ),
        (
            "GET https://api.mistral.ai/v1/models",
            401,
            "application/json",
            "{\"detail\":\"Missing or unsupported credentials\"}\n",
            Some("Missing or unsupported credentials"),
        ),
        (
            "GET https://api.studio.nebius.com/v1/models",
            401,
            "application/json",
            r#"{"detail":"Couldn't authenticate. Reason: token is not present"}"#,
            Some("Couldn't authenticate. Reason: token is not present"),
        ),
        (
            "GET https://api.fireworks.ai/inference/v1/models",
            401,
            "application/json",
            r#"{"error":{"message":"You must provide an API key. See https://docs.fireworks.ai/api-reference/introduction#authentication for more information.","param":null,"code":"UNAUTHORIZED","type":"error"},"request_id":"8a874b94-b48e-4e44-a216-f927078413f4"}"#,
            Some(
                "You must provide an API key. See https://docs.fireworks.ai/api-reference/introduction#authentication for more information.",
            ),
        ),
        (
            "GET https://api.together.xyz/v1/models",
            401,
            "text/plain; charset=utf-8",
            "Missing API key",
            Some("Missing API key"),
        ),
        (
            "GET https://inference.baseten.co/v1/models",
            401,
            "text/plain; charset=utf-8",
            "No Authorization header provided\n",
            Some("No Authorization header provided"),
        ),
        (
            "GET https://api.hyperbolic.xyz/v1/models",
            401,
            "application/json",
            r#"{"detail":"Not authenticated"}"#,
            Some("Not authenticated"),
        ),
        (
            "GET https://api.replicate.com/v1/models",
            401,
            "application/problem+json",
            "{\"title\":\"Unauthenticated\",\"detail\":\"You did not pass an authentication token\",\"status\":401}\n",
            Some("You did not pass an authentication token"),
        ),
        (
            "GET https://api.deepinfra.com/typesafe/v1/models",
            401,
            "application/json",
            r#"{"detail":"User is not authorized to access this resource"}"#,
            Some("User is not authorized to access this resource"),
        ),
        (
            "GET https://api.deepinfra.com/typesafe/v1/systemone",
            405,
            "application/json",
            r#"{"detail":"Method Not Allowed"}"#,
            Some("Method Not Allowed"),
        ),
        (
            "POST https://api.deepinfra.com/v1/openai/chat/completions",
            401,
            "application/json",
            r#"{"error":{"message":"missing API key","type":"invalid_request_error","param":null,"code":"invalid_api_key"}}"#,
            Some("missing API key"),
        ),
        (
            "GET https://openrouter.ai/api/v1/models/does-not/exist/endpoints",
            404,
            "application/json",
            r#"{"error":{"message":"Not Found","code":404}}"#,
            Some("Not Found"),
        ),
        (
            "POST https://openrouter.ai/api/v1/chat/completions",
            401,
            "application/json",
            r#"{"error":{"message":"No cookie auth credentials found","code":401}}"#,
            Some("No cookie auth credentials found"),
        ),
        (
            "POST https://api.typesafe.ai/v1/no-such-route",
            404,
            "application/json",
            r#"{"detail":"Not Found"}"#,
            Some("Not Found"),
        ),
        (
            "POST https://api.together.xyz/v1/chat/completions",
            401,
            "application/json; charset=utf-8",
            "{\n  \"id\": \"pBru1ma-2kFHot-a647e62d0d59fa0d\",\n  \"error\": {\n    \"message\": \"Missing API key. You need to provide your API key in an Authorization header using Bearer auth (i.e. Authorization: Bearer YOUR_KEY) You can find your API key at https://api.together.ai/settings/api-keys.\",\n    \"type\": \"invalid_request_error\",\n    \"param\": null,\n    \"code\": \"missing_api_key\"\n  }\n}",
            Some(
                "Missing API key. You need to provide your API key in an Authorization header using Bearer auth (i.e. Authorization: Bearer YOUR_KEY) You can find your API key at https://api.together.ai/settings/api-keys.",
            ),
        ),
        (
            "POST https://api.fireworks.ai/inference/v1/systemone",
            422,
            "application/json",
            r#"{"error":{"message":"model is required","param":null,"code":"UNPROCESSABLE_ENTITY","type":"error"},"request_id":"a489fdfd-218d-4550-95e3-c62b447d6fcc"}"#,
            Some("model is required"),
        ),
        (
            "POST https://api.cerebras.ai/v1/chat/completions",
            401,
            "application/json",
            r#"{"message":"Wrong API Key","type":"invalid_request_error","param":"api_key","code":"wrong_api_key"}"#,
            Some("Wrong API Key"),
        ),
        (
            "POST https://inference.baseten.co/v1/decisions",
            401,
            "application/json",
            r#"{"error":"Authentication required."}"#,
            Some("Authentication required."),
        ),
        (
            "POST https://inference.baseten.co/v1/anything",
            400,
            "application/json",
            "{\"error\":\"Invalid request body\"}\n",
            Some("Invalid request body"),
        ),
        (
            "POST https://router.huggingface.co/v1/chat/completions (a made-up key)",
            401,
            "application/json; charset=utf-8",
            r#"{"error":"Invalid username or password."}"#,
            Some("Invalid username or password."),
        ),
        (
            "POST https://router.huggingface.co/v1/systemone (a made-up key)",
            404,
            "text/plain; charset=utf-8",
            "Not Found",
            Some("Not Found"),
        ),
        (
            "POST https://ai-gateway.vercel.sh/v1/decisions",
            400,
            "application/json",
            r#"{"error":{"message":"model: Invalid input: expected string, received undefined","type":"invalid_request_error","param":"model","code":"invalid_request_error"}}"#,
            Some("model: Invalid input: expected string, received undefined"),
        ),
        (
            "POST https://ai-gateway.vercel.sh/v1/systemone",
            404,
            "application/json",
            r#"{"error":{"message":"The requested resource was not found: /v1/systemone","type":"not_found_error","param":null,"code":"not_found_error"}}"#,
            Some("The requested resource was not found: /v1/systemone"),
        ),
        (
            "POST https://router.requesty.ai/v1/chat/completions",
            401,
            "application/json",
            "{\"error\":{\"origin\":\"router\",\"message\":\"Unauthorized\"}}\n",
            Some("Unauthorized"),
        ),
        (
            "POST https://router.requesty.ai/v1/no-such-route",
            404,
            "text/plain",
            "404 page not found",
            Some("404 page not found"),
        ),
        (
            "POST https://api.novita.ai/openai/v1/chat/completions",
            403,
            "application/json",
            "{\"code\":403,\"reason\":\"INVALID_API_KEY\",\"message\":\"invalid API key\",\"metadata\":{}}\n",
            Some("invalid API key"),
        ),
        (
            "POST https://api.sambanova.ai/v1/chat/completions",
            400,
            "application/json",
            "{\"error\":{\"code\":null,\"message\":\"you must provide a model parameter\",\"param\":null,\"type\":\"invalid_request_error\"},\"request_id\":\"0f5d9567\"}\n",
            Some("you must provide a model parameter"),
        ),
        (
            "POST https://api.openai.com/v1/decisions",
            401,
            "text/plain",
            "{\n  \"error\": {\n    \"message\": \"Invalid runtime agent assertion.\",\n    \"type\": null,\n    \"code\": \"invalid_agent_instance_assertion\",\n    \"param\": null\n  },\n  \"status\": 401\n}",
            Some("Invalid runtime agent assertion."),
        ),
        (
            "POST https://integrate.api.nvidia.com/v1/chat/completions",
            400,
            "text/plain; charset=utf-8",
            "{\"error\":{\"message\":\"model field is required\",\"type\":\"invalid_request_error\",\"param\":null,\"code\":\"missing_required_field\"}}\n",
            Some("model field is required"),
        ),
        (
            "POST https://api.aimlapi.com/v1/systemone",
            401,
            "application/problem+json; charset=utf-8",
            r#"{"title":"Unauthorized","status":401,"message":"You provided an empty string instead of valid API key. You can create a new API key on the Billing page: https://aimlapi.com/app/keys","instance":"/v1/systemone","requestId":"vXVRfgsOpBDwUqiC4oNq0","timestamp":"2026-12-04T03:59:38.960Z","error":{"name":"UnauthorizedException","message":"You provided an empty string instead of valid API key. You can create a new API key on the Billing page: https://aimlapi.com/app/keys"}}"#,
            Some(
                "You provided an empty string instead of valid API key. You can create a new API key on the Billing page: https://aimlapi.com/app/keys",
            ),
        ),
        (
            "POST https://api.cloudflare.com/client/v4/accounts/x/ai/v1/decisions",
            404,
            "application/json",
            r#"{"result":null,"success":false,"errors":[{"code":7003,"message":"Could not route to /client/v4/accounts/x/ai/v1/decisions, perhaps your object identifier is invalid?"}],"messages":[]}"#,
            Some(
                "Could not route to /client/v4/accounts/x/ai/v1/decisions, perhaps your object identifier is invalid?",
            ),
        ),
        (
            "POST https://ollama.com/v1/systemone",
            401,
            "application/json",
            "{\"error\":\"Unauthorized\"}\n",
            Some("Unauthorized"),
        ),
        (
            "GET https://api.perplexity.ai/models",
            404,
            "text/plain; charset=utf-8",
            "",
            Some(""),
        ),
        (
            "GET https://api.together.xyz/no-such/models",
            404,
            "text/html; charset=utf-8",
            r#"<!DOCTYPE html><html lang="en" translate="no" class="__variable_b297e4 __variable_f9c3d4"><head>"#,
            None,
        ),
        (
            "POST https://router.huggingface.co/v1/chat/completions (no key)",
            401,
            "text/html",
            "<!DOCTYPE html>\n<html class=\"\" lang=\"en\">\n<head>",
            None,
        ),
        (
            "GET https://archive.apache.org/talaria-no-such-page",
            404,
            "text/html; charset=iso-8859-1",
            "<!DOCTYPE HTML PUBLIC \"-//IETF//DTD HTML 2.0//EN\">\n<html><head>\n<title>404 Not Found</title>\n</head><body>\n<h1>Not Found</h1>\n<p>The requested URL was not found on this server.</p>\n</body></html>\n",
            None,
        ),
        (
            "GET https://www.kernel.org/talaria-no-such-page",
            404,
            "text/html; charset=utf-8",
            "<html>\n<head><title>404 Not Found</title></head>\n<body>\n<center><h1>404 Not Found</h1></center>\n<hr><center>nginx</center>\n</body>\n</html>\n",
            None,
        ),
    ];

    const NO_CATALOG: &str =
        " — this provider doesn't publish a model catalog; type model ids from its docs";

    #[test]
    fn every_refusal_on_record_reads_as_the_provider_said_it() {
        for (request, status, content_type, body, says) in SEEN {
            let note = catalog_refusal(*status, Some(*content_type), body, None);
            let next = if *status == 404 { NO_CATALOG } else { "" };
            match says {
                Some(says) => {
                    assert_eq!(quote_error(body), *says, "{request}");
                    let quoted = if says.is_empty() {
                        String::new()
                    } else {
                        format!(": {says}")
                    };
                    assert_eq!(
                        note,
                        format!("provider answered {status}{quoted}{next}"),
                        "{request}"
                    );
                }
                None => {
                    // A web page: named, and quoted by its headline where
                    // the capture kept one — never by its markup.
                    let headline = html_heading(body)
                        .map(|h| format!(": {h}"))
                        .unwrap_or_default();
                    assert_eq!(
                        note,
                        format!("provider answered {status} with an HTML page{headline}{next}"),
                        "{request}"
                    );
                    // A page with a headline is quoted by it; a head cut
                    // off before one (Together's, Hugging Face's captures)
                    // keeps its bytes, as before.
                    if let Some(h) = html_heading(body) {
                        assert_eq!(quote_error(body), h, "{request}");
                    }
                }
            }
            // A server that names no Content-Type gets the same reading: no
            // API answer above opens like markup, and every page does.
            assert_eq!(
                catalog_refusal(*status, None, body, None),
                note,
                "{request} without its Content-Type"
            );
            // The sentence this replaced guessed at the cause; the provider
            // says it.
            assert!(!note.contains("check the API key env"), "{note}");
        }
    }

    #[test]
    fn cloudflare_says_its_refusal_in_an_errors_list_and_every_entry_is_read() {
        // The v4 envelope carries a list, like FastAPI's `detail`; several
        // entries join the same way. Only the one-entry body was observed;
        // the join is the `detail[]` rule, applied to the same shape.
        assert_eq!(
            quote_error(
                r#"{"result":null,"success":false,"errors":[{"code":7003,"message":"one"},{"code":7000,"message":"two"}],"messages":[]}"#
            ),
            "one; two"
        );
        // An empty list says nothing; the body is the most there is.
        let empty = r#"{"result":null,"success":false,"errors":[],"messages":[]}"#;
        assert_eq!(quote_error(empty), empty);
    }

    #[test]
    fn a_catalog_404_keeps_its_next_step_and_a_web_page_is_named_by_its_headline() {
        let json = Some("application/json");
        assert_eq!(
            catalog_refusal(404, json, r#"{"detail":"Not Found"}"#, None),
            format!("provider answered 404: Not Found{NO_CATALOG}")
        );
        // A website's error page says nothing three hundred characters of its
        // markup could: the status and the next step stand alone. Apache's
        // stock page, its doctype carrying a public identifier, is the one
        // the first prefix test let through; with no Content-Type to go on,
        // the markup still decides.
        let apache = "<!DOCTYPE HTML PUBLIC \"-//IETF//DTD HTML 2.0//EN\">\n<html><head>\n<title>404 Not Found</title>";
        assert_eq!(
            catalog_refusal(404, None, apache, None),
            format!("provider answered 404 with an HTML page: 404 Not Found{NO_CATALOG}")
        );
        // A head cut off before its title closes says nothing more than that
        // it is a page.
        assert_eq!(
            catalog_refusal(404, None, "<!DOCTYPE html><html><head><title>404 Not", None),
            format!("provider answered 404 with an HTML page{NO_CATALOG}")
        );
        for page in [
            "<!doctype html>",
            "<!DOCTYPE html >",
            "\n  <HTML><body>Unauthorized</body></HTML>",
        ] {
            assert_eq!(
                catalog_refusal(401, None, page, None),
                "provider answered 401 with an HTML page",
                "{page}"
            );
        }
        // A page that opens with something other than its doctype (a BOM, a
        // comment) is still named by the type its server gave it.
        assert_eq!(
            catalog_refusal(
                403,
                Some("Text/HTML; charset=utf-8"),
                "<!-- edge --><p>Forbidden</p>",
                None
            ),
            "provider answered 403 with an HTML page"
        );
        // An empty body has nothing to quote, and is no page whatever its type.
        assert_eq!(
            catalog_refusal(404, Some("text/html"), "", None),
            format!("provider answered 404{NO_CATALOG}")
        );
        assert_eq!(
            catalog_refusal(502, None, "  \n", None),
            "provider answered 502"
        );
    }

    #[test]
    fn an_html_error_page_is_quoted_by_its_title_never_by_its_markup() {
        // Captured 2026-12-04 (UTC), the stock 404 pages of Apache
        // (archive.apache.org) and nginx (www.kernel.org): the rows of SEEN.
        let apache = "<!DOCTYPE HTML PUBLIC \"-//IETF//DTD HTML 2.0//EN\">\n<html><head>\n<title>404 Not Found</title>\n</head><body>\n<h1>Not Found</h1>\n<p>The requested URL was not found on this server.</p>\n</body></html>\n";
        let nginx = "<html>\n<head><title>404 Not Found</title></head>\n<body>\n<center><h1>404 Not Found</h1></center>\n<hr><center>nginx</center>\n</body>\n</html>\n";
        for page in [apache, nginx] {
            assert_eq!(quote_error(page), "404 Not Found", "{page}");
            assert_eq!(quote_refusal(page, None), "404 Not Found", "{page}");
            assert_eq!(html_heading(page).as_deref(), Some("404 Not Found"));
        }
        // The server's Content-Type marks a page whatever it opens with.
        assert_eq!(
            quote_error_typed(
                "<!-- edge --><title>Forbidden</title>",
                Some("text/html; charset=utf-8")
            ),
            "Forbidden"
        );
        // An API's answer is read as one, whatever its body holds.
        assert_eq!(
            quote_error_typed(
                r#"{"error":{"message":"<title>x</title>"}}"#,
                Some("application/json")
            ),
            "<title>x</title>"
        );
        // And whatever type it was sent under: JSON labelled text/html is
        // still the envelope's message, never the raw braces or a "page".
        let json = r#" {"error":{"message":"Invalid API key"}}"#;
        for ct in ["text/html", "text/html; charset=utf-8"] {
            assert_eq!(quote_error_typed(json, Some(ct)), "Invalid API key", "{ct}");
            assert_eq!(
                catalog_refusal(400, Some(ct), json, None),
                "provider answered 400: Invalid API key",
                "{ct}"
            );
        }
        assert_eq!(
            catalog_refusal(422, Some("text/html"), r#"[{"message":"one"}]"#, None),
            r#"provider answered 422: [{"message":"one"}]"#
        );
    }

    #[test]
    fn a_headline_is_the_title_else_the_first_h1_cleaned_of_tags_and_entities() {
        // No title: the first h1, its inline tags stripped.
        assert_eq!(
            html_heading("<html><body><h1 class=\"x\">Service <em>Unavailable</em></h1><h1>two</h1></body></html>")
                .as_deref(),
            Some("Service Unavailable")
        );
        // Case, attributes, entities and whitespace.
        assert_eq!(
            html_heading("<HTML><HEAD><TITLE lang=\"en\">\n  Bad &amp; Gateway&nbsp;&#8212; &#x41;&lt;b&gt;\n</TITLE>")
                .as_deref(),
            Some("Bad & Gateway — A<b>")
        );
        // A line break inside keeps two words apart.
        assert_eq!(
            html_heading("<h1>404<br>Not Found</h1>").as_deref(),
            Some("404 Not Found")
        );
        // Only the whole tag name: <titlebar> is not a title. An empty title
        // gives way to the h1, and a page with neither has no headline.
        assert_eq!(
            html_heading("<titlebar>no</titlebar><title> </title><h1>yes</h1>").as_deref(),
            Some("yes")
        );
        assert_eq!(
            html_heading("<html><body><p>Forbidden</p></body></html>"),
            None
        );
        assert_eq!(html_heading("<title>never closed"), None);
        // An entity this does not know, or a bare ampersand, is left as written.
        assert_eq!(
            html_heading("<title>R&D &copy; &x</title>").as_deref(),
            Some("R&D &copy; &x")
        );
    }

    #[test]
    fn a_page_with_no_headline_is_quoted_by_its_text_and_one_with_none_by_its_bytes() {
        assert_eq!(
            quote_error(
                "<!doctype html><html><head><style>p{color:red}</style><script>var k=1</script></head><body><p>Bad   Gateway</p></body></html>"
            ),
            "Bad Gateway"
        );
        // A head cut off before anything visible: the bytes, clipped, as before.
        let head = "<!DOCTYPE html>\n<html class=\"\" lang=\"en\">\n<head>";
        assert_eq!(quote_error(head), head);
    }

    #[test]
    fn a_key_in_a_pages_title_is_redacted_before_the_title_is_clipped() {
        let token = format!("ghp_{}", "A1".repeat(18));
        let page = format!("<html><title>{} {token}</title></html>", "e".repeat(280));
        let said = quote_error(&page);
        assert!(!said.contains("ghp_") && !said.contains("A1A1A1"), "{said}");
        assert!(said.contains("[redacted"), "{said}");
        assert!(said.encode_utf16().count() <= 300, "clipped");
        // And a key the request sent is struck from a page's title too.
        let key = "hostkey-not-a-real-one-0123456789";
        assert_eq!(
            quote_refusal(
                &format!("<html><title>rejected {key}</title></html>"),
                Some(key)
            ),
            "rejected [redacted key]"
        );
        assert_eq!(
            catalog_refusal(
                401,
                Some("text/html"),
                &format!("<title>rejected {key}</title>"),
                Some(key)
            ),
            "provider answered 401 with an HTML page: rejected [redacted key]"
        );
    }

    #[test]
    fn a_catalog_refusal_never_quotes_back_the_key_it_was_sent() {
        let key = "sk-talaria-not-a-real-key-0123456789";
        // OpenAI masks the key itself; its own words, mask included, stand.
        // Captured 2026-12-04 (UTC): GET https://api.openai.com/v1/models
        // with this bearer, 401 application/json.
        let openai = "{\n  \"error\": {\n    \"message\": \"Incorrect API key provided: sk-talar************************6789. You can find your API key at https://platform.openai.com/account/api-keys.\",\n    \"type\": \"invalid_request_error\",\n    \"param\": null,\n    \"code\": \"invalid_api_key\"\n  }\n}";
        assert_eq!(
            catalog_refusal(401, Some("application/json"), openai, Some(key)),
            "provider answered 401: Incorrect API key provided: sk-talar************************6789. You can find your API key at https://platform.openai.com/account/api-keys."
        );

        // The defence, for an endpoint that echoes the bearer whole (no
        // captured provider does; a hand-rolled proxy can).
        assert_eq!(
            catalog_refusal(
                401,
                None,
                &format!(r#"{{"error":{{"message":"bad key {key}"}}}}"#),
                Some(key)
            ),
            "provider answered 401: bad key [redacted key]"
        );
        // Cut at the quote's 300th character, a key would leave its prefix
        // behind if it were struck only after the clip.
        let padded = format!("{}{key} rejected", "x".repeat(290));
        let note = catalog_refusal(401, None, &padded, Some(key));
        assert!(!note.contains("sk-talaria"), "{note}");
        // A key JSON escapes on the wire comes back out unescaped.
        let slashed = "abc/def/ghi/jkl/mno";
        let note = catalog_refusal(
            401,
            None,
            r#"{"error":{"message":"bad key abc\/def\/ghi\/jkl\/mno"}}"#,
            Some(slashed),
        );
        assert_eq!(note, "provider answered 401: bad key [redacted key]");
        // With no key sent there is nothing to strike: the quote is the quote.
        assert_eq!(
            quote_refusal(r#"{"detail":"Not authenticated"}"#, None),
            quote_error(r#"{"detail":"Not authenticated"}"#)
        );
        // Too short to tell from a word, and too short to be worth hiding.
        assert_eq!(
            catalog_refusal(401, None, "test failed", Some("test")),
            "provider answered 401: test failed"
        );
    }
}
