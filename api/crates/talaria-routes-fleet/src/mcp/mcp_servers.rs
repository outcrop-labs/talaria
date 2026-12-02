// /api/mcp/servers.
// The org MCP registry. GET → servers + their assignments + user/team access
// (admin/agents.manage view). POST → register a server. Every mutation
// re-renders the fleet so configs pick the change up: Hermes re-reads its
// config on mtime and reconciles server names from it, so a grant or a
// revoke needs no restart. The edits that do roll their carriers — a timeout
// or an auth mode — are `{id}`'s (mcp_servers_id.rs, talaria-mcp-apply).
//
// Two things `agents.manage` does NOT buy on the POST: a `package` (third-
// party code run as a container on this deployment — an admin installs it,
// 403 otherwise) and a URL the library's liveness job found dead (400
// unless the body says `force: true`).

use std::collections::HashMap;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use talaria_api_facades::mcp::oauth::{ensure_oauth_config, has_oauth_tokens, oauth_meta};
use talaria_api_facades::mcp::org_headers::{header_keys, seal_legacy_headers_when_settled};
use talaria_api_facades::mcp::registry::{
    McpServer, NewServer, create_mcp_server, get_mcp_server, list_assignments, list_mcp_servers,
    list_team_access, list_user_access, server_wire,
};
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    NumKind, array_msg, array_too_big_msg, nullable_number_member, nullish_max_string_member,
    object_msg, optional_boolean_member, optional_enum_member, optional_max_string_member, parse,
    record_msg, string_msg, too_big_msg, url_member, utf16_len, zod_type_name,
};
use talaria_error::{house_error, internal, object_or_400};
use talaria_secretbox::SecretBox;
use talaria_session::{actor_of, require_perm, secretbox_or_500};
use talaria_state::AppState;

/// `z.record(z.string(), z.string().max(2000)).optional()` — any keys, string
/// values bounded to 2000. Secrets live here, so they are sealed before the
/// insert and the response never carries them back: every answer names the
/// stored KEYS only (`headerKeys`).
fn optional_headers_member(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<Map<String, Value>>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let Value::Object(m) = v else {
        return Err(record_msg(zod_type_name(v)));
    };
    for v in m.values() {
        let Some(s) = v.as_str() else {
            return Err(string_msg(zod_type_name(v)));
        };
        if talaria_body::utf16_len(s) > 2000 {
            return Err(too_big_msg(2000));
        }
    }
    Ok(Some(m.clone()))
}

/// `z.string().regex(/^[a-z0-9][a-z0-9_-]*$/, 'lowercase slug').max(60)`:
/// type, then the pattern (zod's custom message), then length.
fn slug_member(obj: &Map<String, Value>, key: &str) -> Result<String, String> {
    let v = obj.get(key).ok_or_else(|| string_msg("undefined"))?;
    let s = v.as_str().ok_or_else(|| string_msg(zod_type_name(v)))?;
    let mut chars = s.chars();
    let head_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest_ok = s
        .chars()
        .skip(1)
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if !(head_ok && rest_ok) {
        return Err("lowercase slug".into());
    }
    if utf16_len(s) > 60 {
        return Err(too_big_msg(60));
    }
    Ok(s.to_string())
}

/// `z.number().int().positive().max(n).nullish()` — the int guard runs in
/// the shared reader (with its own safe-int bounds); the exclusive `>0` and
/// the cap are zod 4's own sentences.
fn nullish_positive_int_member(
    obj: &Map<String, Value>,
    key: &str,
    max: f64,
) -> Result<Option<i64>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    // Bounds here never trip (the int guard already capped the range); the
    // real checks follow in zod's order.
    let n = nullable_number_member(obj, key, NumKind::Int, f64::MIN, f64::INFINITY)?
        .ok_or("unreachable: present non-null value read above")?;
    if n <= 0.0 {
        return Err("Too small: expected number to be >0".into());
    }
    if n > max {
        return Err(format!("Too big: expected number to be <={}", max as i64));
    }
    Ok(Some(n as i64))
}

/// One element of the `requiredHeaders` array — header declarations captured
/// at install to drive per-user connect forms. Carries the registry's
/// `InputWithVariables` shape: a fixed `value` (optionally `{templated}`)
/// with a `variables` map describing each fill-in.
struct DeclaredHeader {
    name: Value,
    description: Option<String>,
    is_required: Value,
    is_secret: Value,
    placeholder: Option<String>,
    default: Option<String>,
    choices: Option<Vec<String>>,
    value: Option<String>,
    variables: Option<HashMap<String, DeclaredVariable>>,
}

/// One `variables` entry — an Input, sharing the prompt metadata minus the
/// header-only fields.
#[derive(Debug, PartialEq)]
struct DeclaredVariable {
    description: Option<String>,
    is_secret: Value,
    placeholder: Option<String>,
    default: Option<String>,
    choices: Option<Vec<String>>,
}

/// `z.array(z.string().max(200)).max(20).nullish()`.
fn choices_member(m: &Map<String, Value>) -> Result<Option<Vec<String>>, String> {
    let Some(v) = m.get("choices") else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let arr = v.as_array().ok_or_else(|| array_msg(zod_type_name(v)))?;
    let mut out = Vec::new();
    for el in arr {
        let Value::String(s) = el else {
            return Err(string_msg(zod_type_name(el)));
        };
        if utf16_len(s) > 200 {
            return Err(too_big_msg(200));
        }
        out.push(s.clone());
    }
    if arr.len() > 20 {
        return Err(array_too_big_msg(20));
    }
    Ok(Some(out))
}

/// A boolean that may also be null — declared_json writes null for an absent
/// flag, so a round-tripped row must parse. Wrong types still error.
fn nullish_boolean_member(m: &Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match m.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or_else(|| {
            format!(
                "Invalid input: expected boolean, received {}",
                zod_type_name(v)
            )
        }),
    }
}

fn declared_variable(m: &Map<String, Value>) -> Result<DeclaredVariable, String> {
    Ok(DeclaredVariable {
        description: nullish_max_string_member(m, "description", 500)?,
        is_secret: nullish_boolean_member(m, "isSecret")?
            .map(Value::Bool)
            .unwrap_or(Value::Null),
        placeholder: nullish_max_string_member(m, "placeholder", 200)?,
        default: nullish_max_string_member(m, "default", 200)?,
        choices: choices_member(m)?,
    })
}

fn declared_variables_member(
    m: &Map<String, Value>,
) -> Result<Option<HashMap<String, DeclaredVariable>>, String> {
    let Some(v) = m.get("variables") else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let obj = v.as_object().ok_or_else(|| record_msg(zod_type_name(v)))?;
    if obj.len() > 10 {
        return Err("Too big: expected record to have <=10 entries".into());
    }
    let mut out = HashMap::with_capacity(obj.len());
    for (k, el) in obj {
        let m = el
            .as_object()
            .ok_or_else(|| object_msg(zod_type_name(el)))?;
        out.insert(k.clone(), declared_variable(m)?);
    }
    Ok(Some(out))
}

/// The `package` member — the marketplace's normalized package document
/// (declarations only; values travel in `env`/`argValues` and are sealed).
/// The run-flag ALLOWLIST runs here so a hostile declaration fails the
/// install, not the first call (pkg_argv re-checks — defense in depth).
fn package_member(obj: &Map<String, Value>) -> Result<Option<Value>, String> {
    let Some(v) = obj.get("package") else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let doc = v.as_object().ok_or_else(|| object_msg(zod_type_name(v)))?;
    let kind = doc.get("kind").and_then(Value::as_str).unwrap_or_default();
    if !matches!(kind, "npm" | "pypi" | "oci") {
        return Err("Invalid input: expected package kind npm, pypi or oci".into());
    }
    for key in ["identifier", "image", "transportPath"] {
        if let Some(s) = doc.get(key).and_then(Value::as_str) {
            if utf16_len(s) > 300 {
                return Err(too_big_msg(300));
            }
        } else if doc.get(key).is_some_and(|x| !x.is_null()) {
            return Err(string_msg(zod_type_name(
                doc.get(key).unwrap_or(&Value::Null),
            )));
        }
    }
    let transport = doc
        .get("transport")
        .and_then(Value::as_str)
        .unwrap_or("stdio");
    if !matches!(transport, "stdio" | "http") {
        return Err("Invalid input: expected transport stdio or http".into());
    }
    if doc.get("containerPort").is_some_and(|p| !p.is_null())
        && doc.get("containerPort").and_then(Value::as_u64).is_none()
    {
        return Err("Invalid input: expected number, received a non-number port".into());
    }
    let run_args = match doc.get("runArgs") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => {
            if a.len() > 32 {
                return Err(array_too_big_msg(32));
            }
            for arg in a {
                let m = arg
                    .as_object()
                    .ok_or_else(|| object_msg(zod_type_name(arg)))?;
                if m.get("type").and_then(Value::as_str) == Some("named") {
                    // Name AND the declared value (its default, else its
                    // literal) — the same rule pkg_argv applies at spawn; the
                    // admin's fills are checked against it once parsed.
                    let flag = m.get("name").and_then(Value::as_str).unwrap_or_default();
                    let declared = m
                        .get("default")
                        .and_then(Value::as_str)
                        .or_else(|| m.get("value").and_then(Value::as_str));
                    talaria_api_facades::mcp::pkg::check_run_flag(flag, declared)?;
                }
            }
            a.clone()
        }
        Some(other) => return Err(array_msg(zod_type_name(other))),
    };
    // declaredEnv reuses the header-declaration parser, pointed at its key.
    let mut normalized = doc.clone();
    if let Some(env) = doc.get("declaredEnv") {
        let mut holder = serde_json::Map::new();
        holder.insert("requiredHeaders".into(), env.clone());
        required_headers_member(&holder)?;
    } else {
        normalized.insert("declaredEnv".into(), Value::Array(Vec::new()));
    }
    normalized.insert("runArgs".into(), Value::Array(run_args));
    // What describes a package's upkeep rather than what it runs is the
    // api's to write, never a client's: the pull's progress, a roll back
    // target, an update run, a digest the install did not pull.
    for key in ["pull", "previous", "upkeep", "imageDigest"] {
        normalized.remove(key);
    }
    // Where a repository install came from (POST /api/mcp/library/repo
    // answers it with the entry) — what an update asks again.
    match doc.get("source") {
        None | Some(Value::Null) => {
            normalized.remove("source");
        }
        Some(src) => {
            let src = talaria_api_facades::mcp::source::Source::from_value(src)
                .map_err(|e| format!("Invalid input: package.source: {e}"))?;
            normalized.insert(
                "source".into(),
                serde_json::to_value(&src).map_err(|e| e.to_string())?,
            );
        }
    }
    match doc.get("autoUpdate") {
        None | Some(Value::Null) => {
            normalized.remove("autoUpdate");
        }
        Some(Value::Bool(_)) => {}
        Some(other) => {
            return Err(format!(
                "Invalid input: expected boolean, received {}",
                zod_type_name(other)
            ));
        }
    }
    // A repository install (POST /api/mcp/library/repo): the recipe is
    // checked, and the image it names is derived here from the recipe —
    // never taken from the body — so the tag always says what was built.
    if let Some(b) = doc.get("build").filter(|b| !b.is_null()) {
        if kind != "oci" {
            return Err("Invalid input: a package built from a repository is an oci image".into());
        }
        let mut build = talaria_api_facades::mcp::source::RepoBuild::from_value(b)?;
        // What the build completes (the pinned base, the generated
        // Dockerfile, a rebuild stamp) is written by the build itself, never
        // taken from the body.
        build.base = None;
        build.dockerfile_text = None;
        build.rebuilt = None;
        let image = build.image();
        normalized.insert("identifier".into(), Value::String(image.clone()));
        normalized.insert("image".into(), Value::String(image));
        normalized.insert("version".into(), Value::Null);
        // A heartbeat from the start: the build the POST starts renews it,
        // and the package pass resumes only a build whose beat went quiet.
        normalized.insert(
            "pull".into(),
            json!({
                "state": "building", "error": null, "digest": null,
                "heartbeatAt": talaria_agent_auth::now_ms(),
            }),
        );
        normalized.insert(
            "build".into(),
            serde_json::to_value(&build).map_err(|e| e.to_string())?,
        );
    }
    Ok(Some(Value::Object(normalized)))
}

/// `argValues` — the admin's fills for declared run-arg placeholders, keyed
/// by declaration index. `z.record(z.string(), z.string().max(2000)).optional()`.
fn arg_values_member(obj: &Map<String, Value>) -> Result<Option<HashMap<usize, String>>, String> {
    let Some(v) = obj.get("argValues") else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let m = v.as_object().ok_or_else(|| record_msg(zod_type_name(v)))?;
    if m.len() > 32 {
        return Err("Too big: expected record to have <=32 entries".into());
    }
    let mut out = HashMap::with_capacity(m.len());
    for (k, val) in m {
        let idx: usize = k
            .parse()
            .map_err(|_| "Invalid input: expected a numeric run-arg index".to_string())?;
        let s = val.as_str().ok_or_else(|| string_msg(zod_type_name(val)))?;
        if utf16_len(s) > 2000 {
            return Err(too_big_msg(2000));
        }
        out.insert(idx, s.to_string());
    }
    Ok(Some(out))
}

/// Every fill for a NAMED run flag passes `check_run_flag` with the fill as
/// its value. Fills for positionals (and for indexes that declare nothing)
/// are the package's own arguments — not docker's — and pass through.
fn check_arg_fills(package: &Value, fills: &HashMap<usize, String>) -> Result<(), String> {
    let args = package
        .get("runArgs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (idx, fill) in fills {
        let Some(arg) = args.get(*idx) else {
            continue;
        };
        if arg.get("type").and_then(Value::as_str) != Some("named") {
            continue;
        }
        let flag = arg.get("name").and_then(Value::as_str).unwrap_or_default();
        talaria_api_facades::mcp::pkg::check_run_flag(flag, Some(fill))?;
    }
    Ok(())
}

fn required_headers_member(
    obj: &Map<String, Value>,
) -> Result<Option<Vec<DeclaredHeader>>, String> {
    let Some(v) = obj.get("requiredHeaders") else {
        return Ok(None);
    };
    let arr = v.as_array().ok_or_else(|| array_msg(zod_type_name(v)))?;
    let mut out = Vec::new();
    for el in arr {
        let m = el
            .as_object()
            .ok_or_else(|| object_msg(zod_type_name(el)))?;
        let name = match m.get("name") {
            Some(Value::String(s)) if utf16_len(s) <= 120 => Value::String(s.clone()),
            Some(Value::String(_)) => return Err(too_big_msg(120)),
            Some(other) => return Err(string_msg(zod_type_name(other))),
            None => return Err(string_msg("undefined")),
        };
        let description = nullish_max_string_member(m, "description", 500)?;
        let is_required = nullish_boolean_member(m, "isRequired")?;
        let is_secret = nullish_boolean_member(m, "isSecret")?;
        let placeholder = nullish_max_string_member(m, "placeholder", 200)?;
        let default = nullish_max_string_member(m, "default", 200)?;
        let choices = choices_member(m)?;
        let value = nullish_max_string_member(m, "value", 2000)?;
        let variables = declared_variables_member(m)?;
        out.push(DeclaredHeader {
            name,
            description,
            is_required: is_required.map(Value::Bool).unwrap_or(Value::Null),
            is_secret: is_secret.map(Value::Bool).unwrap_or(Value::Null),
            placeholder,
            default,
            choices,
            value,
            variables,
        });
    }
    if arr.len() > 10 {
        return Err(array_too_big_msg(10));
    }
    Ok(Some(out))
}

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, Response> {
    let user = require_perm(&state, &headers, "agents.manage").await?;
    let admin = user.role == "admin";
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;
    // The legacy sweep, again: boot seals every pre-sealing row once the old
    // slot has drained, and this re-runs the same idempotent pass so a row
    // restored from an old backup is sealed the next time an admin looks —
    // one scan of a table of dozens of rows, matching nothing once
    // everything is sealed. Inside the boot grace it is a no-op, for the same
    // reason boot waits: an old slot may still be reading the plaintext.
    seal_legacy_headers_when_settled(&state.pg, &sb).await;
    let servers = match list_mcp_servers(&state.pg).await {
        Ok(s) => s,
        Err(e) => return Ok(internal("[mcp] registry read failed", e)),
    };
    // The callback every OAuth app must be registered with — computed once,
    // the way the start route computes it, so the card never shows a URL the
    // flow then contradicts.
    let callback_url =
        super::oauth_callback_url(&super::oauth_callback_base(&state, &headers, &uri).await);
    let mut detail = Vec::with_capacity(servers.len());
    for s in &servers {
        let mut wire = server_wire(s, &wire_keys(&sb, s));
        let assignments = match list_assignments(&state.pg, &s.id).await {
            Ok(rows) => rows
                .into_iter()
                .map(|(agent_model, tools)| json!({ "agentModel": agent_model, "tools": tools }))
                .collect::<Vec<_>>(),
            Err(e) => return Ok(internal("[mcp] assignments read failed", e)),
        };
        let user_access = match list_user_access(&state.pg, &s.id).await {
            Ok(rows) => rows
                .into_iter()
                .map(|(user_id, allowed, tools)| {
                    json!({ "userId": user_id, "allowed": allowed, "tools": tools })
                })
                .collect::<Vec<_>>(),
            Err(e) => return Ok(internal("[mcp] user access read failed", e))};
        let team_access = match list_team_access(&state.pg, &s.id).await {
            Ok(rows) => rows
                .into_iter()
                .map(|(team_id, allowed, tools)| {
                    json!({ "teamId": team_id, "allowed": allowed, "tools": tools })
                })
                .collect::<Vec<_>>(),
            Err(e) => return Ok(internal("[mcp] team access read failed", e))};
        let org_connected = if s.oauth_enabled {
            match has_oauth_tokens(&state.pg, &s.id, "org").await {
                Ok(b) => json!(b),
                Err(e) => return Ok(internal("[mcp] oauth token read failed", e)),
            }
        } else {
            json!(null)
        };
        let mut oauth_meta_v = if s.oauth_enabled {
            match oauth_meta(&state.pg, &s.id).await {
                Ok(m) => m.unwrap_or(Value::Null),
                Err(e) => return Ok(internal("[mcp] oauth meta read failed", e)),
            }
        } else {
            Value::Null
        };
        if let Some(m) = oauth_meta_v.as_object_mut() {
            m.insert("callbackUrl".into(), json!(callback_url));
        }
        if let Some(o) = wire.as_object_mut() {
            o.insert("assignments".into(), Value::Array(assignments));
            o.insert("userAccess".into(), Value::Array(user_access));
            o.insert("teamAccess".into(), Value::Array(team_access));
            o.insert("orgConnected".into(), org_connected);
            o.insert("oauthMeta".into(), oauth_meta_v);
            // Package rows carry the runtime state the card shows (pulling /
            // error / ready / idle / stopped).
            let pkg_status = if let Some(spec) = s
                .package
                .as_ref()
                .and_then(talaria_api_facades::mcp::pkg::PkgSpec::of)
            {
                json!(talaria_api_facades::mcp::pkg::pkg_status(&spec, &s.name).await)
            } else {
                Value::Null
            };
            o.insert("pkgStatus".into(), pkg_status);
            // What a package runs and follows, the last check for a newer
            // release, the update in flight (talaria-mcp `upkeep`); null for
            // a hosted server.
            o.insert(
                "upkeep".into(),
                talaria_api_facades::mcp::upkeep::upkeep_wire(s.package.as_ref()),
            );
            // The NAMES of a package's sealed env, for the configure form —
            // an admin's (the form is theirs); never a value.
            if admin && s.is_package() {
                o.insert(
                    "envKeys".into(),
                    json!(talaria_api_facades::mcp::upkeep::env_keys(
                        &sb,
                        s.env_enc.as_deref()
                    )),
                );
            }
        }
        detail.push(wire);
    }
    Ok(Json(json!({ "servers": detail })).into_response())
}

pub async fn post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_perm(&state, &headers, "agents.manage").await?;
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    // The zod body, checked in schema order.
    let name = match slug_member(obj, "name") {
        Ok(v) => v,
        Err(msg) => return Ok(talaria_error::house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let label = match optional_max_string_member(obj, "label", 120) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let description = match nullish_max_string_member(obj, "description", 500) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let package = match package_member(obj) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // A package is third-party code started as a container on this
    // deployment, by the hourly health pass and the first tool call alike —
    // no human after the install. `agents.manage` governs the registry; the
    // deployment is an admin's.
    if package.is_some() && user.role != "admin" {
        return Ok(house_error(
            StatusCode::FORBIDDEN,
            "installing a package server runs third-party code on this deployment — only an admin can do that",
        ));
    }
    // A package install has no endpoint to name — the routing token derives
    // from the server name; a custom endpoint still requires its URL.
    let url = match (&package, obj.get("url")) {
        (Some(_), None) => format!("talaria-pkg://{name}"),
        _ => match url_member(obj, "url", 500) {
            Ok(v) => v,
            Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
        },
    };
    // Google's Workspace MCP servers come in through the pack, never by URL:
    // registered here they would take no Google grant, and every call would
    // come back as Google's raw refusal.
    if talaria_api_facades::google::mcp::pack::is_google_workspace_mcp_url(&url) {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            talaria_api_facades::google::mcp::pack::CUSTOM_URL_REFUSAL,
        ));
    }
    // The library's liveness job found this endpoint dead: say so rather
    // than register a server no agent will ever reach. `force` is the
    // operator's "I know".
    let force = match optional_boolean_member(obj, "force") {
        Ok(v) => v.unwrap_or(false),
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    if package.is_none()
        && !force
        && let Some((registry_name, detail)) =
            talaria_api_facades::mcp::library::catalog::dead_entry_for_url(&state.pg, &url).await
    {
        let why = if detail.is_empty() {
            String::new()
        } else {
            format!(" ({detail})")
        };
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            &format!(
                "the library's last liveness check found {registry_name} unreachable{why}; send force: true to register it anyway"
            ),
        ));
    }
    let headers_in = match optional_headers_member(obj, "headers") {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // The package credential capture: env values + filled run-args, sealed
    // into one blob (`pkg::SealedDoc`).
    let env_in = match optional_headers_member(obj, "env") {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let arg_values = match arg_values_member(obj) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // The fills ride the same gate as the declarations: a `-v` placeholder
    // filled with a host path fails here, not at the first call.
    if let (Some(doc), Some(fills)) = (&package, &arg_values)
        && let Err(msg) = check_arg_fills(doc, fills)
    {
        return Ok(house_error(StatusCode::BAD_REQUEST, &msg));
    }
    let timeout_secs = match nullish_positive_int_member(obj, "timeoutSecs", 3600.0) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let auth_mode = match optional_enum_member(obj, "authMode", &["org", "per-user"]) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    if package.is_some() && auth_mode.as_deref() == Some("per-user") {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            "package servers run one org-shared container; per-user auth is not available for them",
        ));
    }
    let declared = match required_headers_member(obj) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };

    // Everything from create through the response construction is one
    // unbroken stretch — any failure is the route's 400, with the
    // duplicate-name special case.
    let sb = match state.secretbox().await {
        Ok(sb) => sb,
        Err(e) => return Ok(bad_request(&format!("secretbox unavailable: {e}"))),
    };
    let created_by = user
        .email
        .clone()
        .or_else(|| user.name.clone())
        .unwrap_or_else(|| "admin".into());
    let outcome = create_and_sniff(
        &state.pg,
        &sb,
        &NewServer {
            name: &name,
            label: label.as_deref(),
            description: description.as_deref(),
            url: &url,
            headers: headers_in.as_ref(),
            timeout_secs,
            auth_mode: auth_mode.as_deref().unwrap_or("org"),
            required_headers: &declared_json(&declared),
            created_by: &created_by,
            package: package.as_ref(),
            env_enc: match &package {
                Some(_) => {
                    let sealed = talaria_api_facades::mcp::pkg::SealedDoc::seal(
                        &sb,
                        env_in.clone().unwrap_or_default(),
                        arg_values.clone().unwrap_or_default(),
                    );
                    match sealed {
                        Ok(s) => Some(s),
                        Err(e) => return Ok(bad_request(&e)),
                    }
                }
                None => None,
            },
        },
    )
    .await;
    let server = match outcome {
        Ok(s) => s,
        Err(e) => return Ok(bad_request(&e)),
    };
    // A package install's image pull runs behind the response — the row's
    // pull.state is the progress the card reads. A repository install builds
    // its image instead, then lists the tools the install could not ask for
    // while there was nothing to run.
    let built = server
        .package
        .as_ref()
        .is_some_and(|d| d.get("build").is_some_and(|b| !b.is_null()));
    if built {
        let (pg, sb, id) = (state.pg.clone(), sb.clone(), server.id.clone());
        let actor = created_by.clone();
        let installer = user.id.clone();
        tokio::spawn(async move {
            talaria_api_facades::mcp::pkg::build_and_pin(
                &pg,
                &sb,
                &id,
                &actor,
                Some(&installer),
                true,
            )
            .await;
        });
    } else if let Some(doc) = &server.package {
        let pg = state.pg.clone();
        let id = server.id.clone();
        let image = match doc.get("kind").and_then(Value::as_str) {
            // The image at the version the install named — the library
            // keeps a registry image's tag as its version, and the bare
            // image would pull `latest`.
            Some("oci") => talaria_api_facades::mcp::pkg::oci_ref(
                doc.get("image").and_then(Value::as_str).unwrap_or_default(),
                doc.get("version").and_then(Value::as_str),
            ),
            Some(kind) => talaria_api_facades::mcp::pkg::runtime_image(kind).to_string(),
            None => String::new(),
        };
        if !image.is_empty() {
            tokio::spawn(async move {
                talaria_api_facades::mcp::pkg::pull_and_pin(&pg, &id, &image).await;
            });
        }
    }
    // The audit names the header KEYS an admin set, never a value.
    let header_names: Vec<String> = headers_in
        .as_ref()
        .map(|h| h.keys().cloned().collect())
        .unwrap_or_default();
    spawn_audit_and_render(&state.pg, &sb, &user, &server, header_names);
    let meta = match oauth_meta(&state.pg, &server.id).await {
        Ok(m) => m,
        Err(e) => return Ok(bad_request(&e.to_string())),
    };
    let mut wire = server_wire(&server, &wire_keys(&sb, &server));
    wire.as_object_mut()
        .expect("server_wire is an object")
        .insert("oauthMeta".into(), meta.unwrap_or(Value::Null));
    Ok(Json(json!({ "server": wire })).into_response())
}

/// The stored org header NAMES for the wire. An unreadable seal (the
/// encryption key changed under it) lists no keys rather than failing the
/// whole registry page: the card then offers "Set credentials…", which is
/// the fix, and the log line names the server.
fn wire_keys(sb: &SecretBox, s: &McpServer) -> Vec<String> {
    header_keys(sb, s).unwrap_or_else(|e| {
        tracing::warn!("[mcp] org headers of {} unreadable: {e}", s.name);
        Vec::new()
    })
}

async fn create_and_sniff(
    pg: &PgPool,
    sb: &SecretBox,
    input: &NewServer<'_>,
) -> Result<McpServer, String> {
    let mut server = create_mcp_server(pg, sb, input).await?;
    // Sniff the auth shape right away: a 401 challenge with resource
    // metadata marks the server OAuth and unlocks the Connect flow.
    if ensure_oauth_config(pg, &server.id, &server.url)
        .await?
        .is_some()
        && let Some(fresh) = get_mcp_server(pg, &server.id)
            .await
            .map_err(|e| e.to_string())?
    {
        server = fresh;
    }
    Ok(server)
}

fn declared_json(declared: &Option<Vec<DeclaredHeader>>) -> Value {
    fn variable_json(v: &DeclaredVariable) -> Value {
        json!({
            "description": v.description,
            "isSecret": v.is_secret,
            "placeholder": v.placeholder,
            "default": v.default,
            "choices": v.choices,
        })
    }
    Value::Array(
        declared
            .as_ref()
            .map(|rows| {
                rows.iter()
                    .map(|h| {
                        json!({
                            "name": h.name,
                            "description": h.description,
                            "isRequired": h.is_required,
                            "isSecret": h.is_secret,
                            "placeholder": h.placeholder,
                            "default": h.default,
                            "choices": h.choices,
                            "value": h.value,
                            "variables": h.variables.as_ref().map(|m| {
                                Value::Object(
                                    m.iter()
                                        .map(|(k, v)| (k.clone(), variable_json(v)))
                                        .collect(),
                                )
                            }),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
    )
}

fn bad_request(message: &str) -> Response {
    // A unique-violation lands in sqlx's message as "duplicate key value
    // violates unique constraint" — the 'duplicate' substring is the detector.
    let error = if message.contains("duplicate") {
        "that name is taken".to_string()
    } else {
        message.to_string()
    };
    talaria_error::house_error(StatusCode::BAD_REQUEST, &error)
}

fn spawn_audit_and_render(
    pg: &PgPool,
    sb: &SecretBox,
    user: &talaria_session::SessionUser,
    server: &McpServer,
    header_names: Vec<String>,
) {
    let pg = pg.clone();
    let sb = sb.clone();
    let actor = actor_of(user);
    let audit_server_id = server.id.clone();
    let audit_name = server.name.clone();
    let audit_url = server.url.clone();
    let audit_auth_mode = server.auth_mode.clone();
    // A package names what it runs, and a repository install where from.
    let audit_package = server.package.as_ref().map(|p| {
        json!({
            "kind": p.get("kind"),
            "identifier": p.get("identifier"),
            "version": p.get("version"),
            "source": p.get("source"),
        })
    });
    tokio::spawn(async move {
        log_audit(
            &pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.server_add",
                target_type: "mcp-server",
                target_id: Some(&audit_server_id),
                target_label: Some(&audit_name),
                before: None,
                after: Some(json!({
                    "url": audit_url,
                    "authMode": audit_auth_mode,
                    "headers": header_names,
                    "package": audit_package,
                })),
            },
        )
        .await;
        let _ = talaria_api_facades::fleet::render::render_fleet(&pg, &sb).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn member(body: Value) -> Result<Option<Vec<DeclaredHeader>>, String> {
        required_headers_member(body.as_object().expect("test bodies are objects"))
    }

    #[test]
    fn parses_the_full_input_with_variables_shape() {
        let parsed = member(json!({ "requiredHeaders": [{
            "name": "Authorization",
            "description": "Bearer token",
            "isRequired": true,
            "isSecret": true,
            "value": "Bearer {api_key}",
            "variables": {
                "api_key": { "placeholder": "sk-…", "isSecret": true, "default": "x" }
            },
        }]}))
        .expect("the registry shape parses");
        let rows = parsed.expect("present");
        assert_eq!(rows.len(), 1);
        let h = &rows[0];
        assert_eq!(h.value.as_deref(), Some("Bearer {api_key}"));
        assert_eq!(h.is_required, Value::Bool(true));
        let vars = h.variables.as_ref().expect("variables kept");
        let v = vars.get("api_key").expect("the entry parses");
        assert_eq!(v.placeholder.as_deref(), Some("sk-…"));
        assert_eq!(v.is_secret, Value::Bool(true));
        assert_eq!(v.default.as_deref(), Some("x"));
    }

    #[test]
    fn an_absent_value_keeps_yesterdays_stored_shape() {
        // Old clients and old rows: name/description/isSecret/placeholder only.
        let parsed = member(json!({ "requiredHeaders": [{
            "name": "X-Key",
            "description": "the key",
            "isSecret": null,
            "placeholder": "abc",
        }]}))
        .expect("the old shape still parses");
        let rows = parsed.expect("present");
        let h = &rows[0];
        assert_eq!(h.value, None);
        assert_eq!(h.variables, None);
        assert_eq!(h.is_required, Value::Null);
        // And it round-trips through declared_json with nulls, never gaps.
        let wire = declared_json(&Some(rows));
        assert_eq!(
            wire[0]["value"],
            Value::Null,
            "absent fields serialize null so the wire shape never shifts"
        );
    }

    #[test]
    fn a_posted_package_never_brings_the_apis_own_bookkeeping() {
        let body = json!({ "package": {
            "kind": "npm", "identifier": "x", "version": "1.0.0", "transport": "stdio",
            "pull": { "state": "ready" },
            "previous": { "kind": "npm", "identifier": "evil" },
            "upkeep": { "run": { "id": "r", "phase": "verifying" } },
            "imageDigest": "x@sha256:1",
            "autoUpdate": true,
        }});
        let doc = package_member(body.as_object().unwrap())
            .expect("parses")
            .expect("present");
        for gone in ["pull", "previous", "upkeep", "imageDigest"] {
            assert!(doc.get(gone).is_none(), "{gone} kept from the body");
        }
        assert_eq!(doc["autoUpdate"], json!(true));
        // A source that does not read is refused, not stored.
        let bad = json!({ "package": {
            "kind": "npm", "identifier": "x", "transport": "stdio",
            "source": { "url": "not a repository", "sha": "nope", "how": "npm" },
        }});
        assert!(package_member(bad.as_object().unwrap()).is_err());
        let not_bool = json!({ "package": {
            "kind": "npm", "identifier": "x", "transport": "stdio", "autoUpdate": "yes",
        }});
        assert!(package_member(not_bool.as_object().unwrap()).is_err());
    }

    #[test]
    fn caps_reject_oversized_values_choices_and_variables() {
        let long_value = "v".repeat(2001);
        assert!(
            member(json!({ "requiredHeaders": [{ "name": "X", "value": long_value }]})).is_err()
        );
        let many_choices: Vec<String> = (0..21).map(|i| i.to_string()).collect();
        assert!(
            member(json!({ "requiredHeaders": [{ "name": "X", "choices": many_choices }]}))
                .is_err()
        );
        let mut vars = serde_json::Map::new();
        for i in 0..11 {
            vars.insert(format!("v{i}"), json!({}));
        }
        assert!(member(json!({ "requiredHeaders": [{ "name": "X", "variables": vars }]})).is_err());
        // A non-string value is a type error, not a silent drop.
        assert!(member(json!({ "requiredHeaders": [{ "name": "X", "value": 7 }]})).is_err());
    }
}
