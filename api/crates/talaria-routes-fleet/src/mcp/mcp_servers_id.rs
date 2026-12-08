// /api/mcp/servers/{id}.
// One registry server: PUT patches config / credentials (`mergeHeaders`: set
// keys, null removes, the rest kept) / a package's sealed `env` and
// `argValues` (the same merge) and `autoUpdate` (admin) / assignment / user
// access / team access
// / tool refresh / OAuth client (`oauthClient` with optional `scopes`) /
// `redetectAuth` (re-run OAuth discovery against the live server) in one
// idempotent surface; DELETE unregisters (assignments, user access, and
// connected accounts cascade). Fleet re-renders after mutations. A `url`
// that moves to another host drops every credential the old host was
// trusted with (org headers, OAuth discovery, every connected account) and
// re-discovers against the new one.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use talaria_api_facades::mcp::apply::{
    apply_agent_for_model, apply_agent_for_user, apply_agents_for_server, bump_tool_lists,
    carriers_for_server, enqueue_applies, roll_agents_for_server,
};
use talaria_api_facades::mcp::oauth::{
    ManualClient, ensure_oauth_config, redetect_oauth_config, set_manual_oauth_client,
};
use talaria_api_facades::mcp::registry::{
    ServerPatch, WORKBENCH_SERVER, delete_mcp_server, get_mcp_server, pack_patch_refusal,
    refresh_mcp_tools, remove_assignment, set_assignment, set_team_access, set_user_access,
    update_mcp_server, url_host_changed,
};
use talaria_audit::{AuditEntry, log_audit};
use talaria_body::{
    array_msg, optional_boolean_member, optional_enum_member, optional_max_string_member,
    optional_string_array_member, optional_url_member, parse, string_msg, uuid_member,
    zod_type_name,
};
use talaria_error::{house_error, internal, object_or_400};
use talaria_session::{actor_of, require_perm, secretbox_or_500};
use talaria_state::AppState;

pub async fn put(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_perm(&state, &headers, "agents.manage").await?;
    let server = match get_mcp_server(&state.pg, &id).await {
        Ok(s) => s,
        Err(e) => return Ok(internal("[mcp] server read failed", e)),
    };
    let Some(server) = server else {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    };
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let actor = actor_of(&user);
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;

    let patch = match parse_patch(obj) {
        Ok(p) => p,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // An explicit re-detect replaces the stored discovery (keeping a client);
    // otherwise the self-heal re-probes only a never/half-discovered row.
    // Neither applies to the in-process rows (toolkit, workbench, packages,
    // apps): there is no upstream to ask.
    // A Google Workspace MCP server (the pack) keeps its address, credentials
    // and auth mode; no other server is pointed at Google's or made one.
    let google = server.auth_mode == talaria_api_facades::mcp::google::AUTH_MODE;
    if let Some(refusal) = pack_patch_refusal(
        &server.auth_mode,
        &ServerPatch {
            url: patch.url.clone(),
            headers: patch.headers.clone(),
            merge_headers: patch.merge_headers.clone(),
            auth_mode: patch.auth_mode.clone(),
            ..ServerPatch::default()
        },
    ) {
        return Ok(house_error(StatusCode::BAD_REQUEST, refusal));
    }
    if google && (patch.oauth_client.is_some() || patch.redetect_auth) {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            "a Google Workspace MCP server acts with each agent's own Google connection; it takes no OAuth client of its own",
        ));
    }
    let discoverable = !server.builtin
        && !google
        && server.app_slug.is_none()
        && server.package.is_none()
        && server.url.starts_with("http");
    if discoverable && patch.redetect_auth {
        if let Err(e) = redetect_oauth_config(&state.pg, &server.id, &server.url).await {
            return Ok(house_error(
                StatusCode::BAD_GATEWAY,
                &format!("auth detection failed: {e}"),
            ));
        }
    } else if discoverable
        && let Err(e) = ensure_oauth_config(&state.pg, &server.id, &server.url).await
    {
        // a self-heal throw is the route's 500, not a 400.
        return Ok(internal("[mcp] oauth self-heal failed", e));
    }
    // Who may use the Workbench is each agent's Developer Agent switch, not a
    // registry grant. A row written here would be ignored, so refuse it
    // rather than let the page look like it did something.
    if server.name == WORKBENCH_SERVER
        && (patch.assign.is_some()
            || patch.unassign.is_some()
            || patch.team_access.is_some()
            || patch.user_access.is_some()
            || patch.all_agents.is_some())
    {
        return Ok(house_error(
            StatusCode::BAD_REQUEST,
            "the Workbench is granted by the Developer Agent switch on each agent's settings, not here",
        ));
    }
    if let Some(oauth_client) = &patch.oauth_client {
        // The callback this instance registers with the provider — the ONE
        // spelling the start route and the card share (super::
        // oauth_callback_base), so what the admin registered on the
        // provider's dashboard is what the authorize request then names.
        let callback =
            super::oauth_callback_url(&super::oauth_callback_base(&state, &headers, &uri).await);
        if let Err(e) = set_manual_oauth_client(
            &state.pg,
            &sb,
            &server.id,
            &server.url,
            &ManualClient {
                client_id: &oauth_client.client_id,
                client_secret: oauth_client.client_secret.as_deref(),
                redirect_uri: &callback,
                scopes: oauth_client.scopes.as_deref(),
            },
        )
        .await
        {
            return Ok(house_error(StatusCode::BAD_REQUEST, &e));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.oauth_client",
                target_type: "mcp-server",
                target_id: Some(&server.id),
                target_label: Some(&server.name),
                before: None,
                after: None,
            },
        )
        .await;
    }

    // A package server's sealed env and run-argument fills, and whether it
    // updates on its own (talaria-mcp `upkeep::configure`): an admin's, like
    // the install. A changed credential restarts the server here, and on
    // every other api at its next call.
    if patch.env.is_some() || patch.arg_values.is_some() || patch.auto_update.is_some() {
        if user.role != "admin" {
            return Ok(house_error(
                StatusCode::FORBIDDEN,
                "a package server's credentials and updates are an admin's to change",
            ));
        }
        if !server.is_package() {
            return Ok(house_error(
                StatusCode::BAD_REQUEST,
                "env, argValues and autoUpdate belong to package servers; a hosted server's credentials are its headers",
            ));
        }
        let change = talaria_api_facades::mcp::upkeep::Configure {
            env: patch.env.clone(),
            args: patch.arg_values.clone(),
            auto_update: patch.auto_update,
        };
        if let Err(e) =
            talaria_api_facades::mcp::upkeep::configure(&state.pg, &sb, &server, &change).await
        {
            return Ok(house_error(StatusCode::BAD_REQUEST, &e));
        }
        // Names and indexes only, never a value — and which way each went.
        let names = |m: &Option<Map<String, Value>>, set: bool| -> Vec<Value> {
            m.iter()
                .flatten()
                .filter(|(_, v)| v.is_string() == set)
                .map(|(k, _)| Value::String(k.clone()))
                .collect()
        };
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.package_configure",
                target_type: "mcp-server",
                target_id: Some(&server.id),
                target_label: Some(&server.name),
                before: None,
                after: Some(json!({
                    "envSet": names(&patch.env, true),
                    "envRemoved": names(&patch.env, false),
                    "argsSet": names(&patch.arg_values, true),
                    "argsRemoved": names(&patch.arg_values, false),
                    "autoUpdate": patch.auto_update,
                })),
            },
        )
        .await;
    }

    let mut audit_after = Map::new(); // `{...config, headers: keys?}` in schema order
    let mut repointed_tools: Option<Vec<Value>> = None;
    let config_touched = patch.label.is_some()
        || patch.description.is_some()
        || patch.url.is_some()
        || patch.headers.is_some()
        || patch.merge_headers.is_some()
        || patch.timeout_secs.is_some()
        || patch.enabled.is_some()
        || patch.all_agents.is_some()
        || patch.auth_mode.is_some();
    if config_touched {
        // An omitted headers field keeps the stored secrets; sending {} clears.
        if let Err(e) = update_mcp_server(
            &state.pg,
            &sb,
            &server.id,
            &ServerPatch {
                label: patch.label.clone(),
                description: patch.description.clone(),
                url: patch.url.clone(),
                headers: patch.headers.clone(),
                timeout_secs: patch.timeout_secs,
                enabled: patch.enabled,
                all_agents: patch.all_agents,
                auth_mode: patch.auth_mode.clone(),
                merge_headers: patch.merge_headers.clone(),
            },
        )
        .await
        {
            // A guard's refusal and a DB failure alike are the route's 500 —
            // nothing catches this call.
            return Ok(internal("[mcp] server update failed", e));
        }
        // A disabled package server stops running — its container exists to
        // serve, and an idle one still holds sealed credentials in its env.
        if patch.enabled == Some(false) && server.package.is_some() {
            talaria_api_facades::mcp::pkg::stop_pkg(&server.name).await;
        }
        // A repointed server (the registry dropped its tokens, discovery
        // and org headers under us) is a new server from here: ask the new
        // host what auth it wants and what tools it has, now, so the card
        // and the not-connected answer never read an empty catalog as
        // "every assigned tool is missing". Best-effort — the URL is saved
        // either way, and an unreachable host is the card's problem to show.
        if let Some(new_url) = &patch.url
            && discoverable
            && new_url.starts_with("http")
            && url_host_changed(&server.url, new_url)
        {
            if let Err(e) = ensure_oauth_config(&state.pg, &server.id, new_url).await {
                tracing::warn!(
                    "[mcp] {}: auth discovery at the new host failed: {e}",
                    server.name
                );
            }
            match refresh_mcp_tools(&state.pg, &sb, &server.id).await {
                Ok(list) => repointed_tools = Some(list),
                Err(e) => tracing::warn!(
                    "[mcp] {}: tool discovery at the new host failed: {e}",
                    server.name
                ),
            }
        }
        if let Some(label) = &patch.label {
            audit_after.insert("label".into(), json!(label));
        }
        if let Some(description) = &patch.description {
            audit_after.insert(
                "description".into(),
                description
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
        }
        if let Some(url) = &patch.url {
            audit_after.insert("url".into(), json!(url));
        }
        if let Some(h) = &patch.headers {
            audit_after.insert(
                "headers".into(),
                Value::Array(h.keys().map(|k| Value::String(k.clone())).collect()),
            );
        }
        if let Some(h) = &patch.merge_headers {
            // Keys only, never values — and which way each went.
            audit_after.insert(
                "headersSet".into(),
                Value::Array(
                    h.iter()
                        .filter(|(_, v)| v.is_string())
                        .map(|(k, _)| Value::String(k.clone()))
                        .collect(),
                ),
            );
            audit_after.insert(
                "headersRemoved".into(),
                Value::Array(
                    h.iter()
                        .filter(|(_, v)| v.is_null())
                        .map(|(k, _)| Value::String(k.clone()))
                        .collect(),
                ),
            );
        }
        if let Some(timeout) = &patch.timeout_secs {
            audit_after.insert(
                "timeoutSecs".into(),
                timeout
                    .map(|t| Value::Number(talaria_body::js_num(t as f64)))
                    .unwrap_or(Value::Null),
            );
        }
        if let Some(enabled) = patch.enabled {
            audit_after.insert("enabled".into(), json!(enabled));
        }
        if let Some(all_agents) = patch.all_agents {
            audit_after.insert("allAgents".into(), json!(all_agents));
        }
        if let Some(auth_mode) = &patch.auth_mode {
            audit_after.insert("authMode".into(), json!(auth_mode));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.server_update",
                target_type: "mcp-server",
                target_id: Some(&server.id),
                target_label: Some(&server.name),
                before: None,
                after: Some(Value::Object(audit_after)),
            },
        )
        .await;
    }
    if let Some(assign) = &patch.assign {
        if let Err(e) = set_assignment(
            &state.pg,
            &server.id,
            &assign.agent_model,
            assign.tools.as_deref(),
        )
        .await
        {
            return Ok(internal("[mcp] assign failed", e));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.assign",
                target_type: "mcp-server",
                target_id: Some(&server.id),
                target_label: Some(&server.name),
                before: None,
                after: Some(json!({ "agentModel": assign.agent_model, "tools": assign.tools })),
            },
        )
        .await;
    }
    if let Some(unassign) = &patch.unassign {
        if let Err(e) = remove_assignment(&state.pg, &server.id, unassign).await {
            return Ok(internal("[mcp] unassign failed", e));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.unassign",
                target_type: "mcp-server",
                target_id: Some(&server.id),
                target_label: Some(&server.name),
                before: None,
                after: Some(json!({ "agentModel": unassign })),
            },
        )
        .await;
    }
    if let Some(user_access) = &patch.user_access {
        if let Err(e) = set_user_access(
            &state.pg,
            &server.id,
            &user_access.user_id,
            user_access.allowed,
            user_access.tools.as_deref(),
        )
        .await
        {
            return Ok(internal("[mcp] user access failed", e));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.user_access",
                target_type: "mcp-server",
                target_id: Some(&server.id),
                target_label: Some(&server.name),
                before: None,
                after: Some(json!({
                    "userId": user_access.user_id,
                    "allowed": user_access.allowed,
                    "tools": user_access.tools,
                })),
            },
        )
        .await;
    }
    if let Some(team_access) = &patch.team_access {
        if let Err(e) = set_team_access(
            &state.pg,
            &server.id,
            &team_access.team_id,
            team_access.allowed,
            team_access.tools.as_deref(),
        )
        .await
        {
            return Ok(internal("[mcp] team access failed", e));
        }
        log_audit(
            &state.pg,
            AuditEntry {
                actor: &actor,
                action: "mcp.team_access",
                target_type: "mcp-server",
                target_id: Some(&server.id),
                target_label: Some(&server.name),
                before: None,
                after: Some(json!({
                    "teamId": team_access.team_id,
                    "allowed": team_access.allowed,
                    "tools": team_access.tools,
                })),
            },
        )
        .await;
    }
    let mut tools: Option<Vec<Value>> = repointed_tools;
    if patch.refresh_tools {
        match refresh_mcp_tools(&state.pg, &sb, &server.id).await {
            Ok(list) => tools = Some(list),
            Err(e) => {
                return Ok(house_error(
                    StatusCode::BAD_GATEWAY,
                    &format!("tool discovery failed: {e}"),
                ));
            }
        }
    }
    spawn_render(&state.pg, &sb);
    // Getting the change to the agents it touches (talaria-mcp-apply). The
    // render above rewrites their config.yaml in place and a running Hermes
    // reconciles `mcp_servers` by name about once a minute, which covers a
    // server granted, revoked, enabled or disabled; a tool list that changes
    // under a name an agent keeps (a subset, a grant, a refreshed catalog)
    // reaches it as the gateway's list-changed notice on its next keepalive,
    // which the count below arms. Those carriers APPLY — render, restart
    // only a container that moved. A changed timeout or auth mode is
    // neither: Hermes does not reconnect a server whose entry changed under
    // the same name, and a session minted under the old credentials stays
    // the old session, so those carriers still ROLL. Fire-and-forget —
    // never awaited, never the caller's problem.
    bump_tool_lists(&state.pg, std::slice::from_ref(&server.name)).await;
    let reconnects = patch.auth_mode.is_some() || patch.timeout_secs.is_some();
    let touched_grant = patch.enabled.is_some() || patch.all_agents.is_some();
    if reconnects {
        let (pg, sb_, id) = (state.pg.clone(), sb.clone(), server.id.clone());
        spawn_roll(async move {
            roll_agents_for_server(&pg, &sb_, &id).await;
        });
    } else if touched_grant {
        let (pg, sb_, id) = (state.pg.clone(), sb.clone(), server.id.clone());
        spawn_roll(async move {
            apply_agents_for_server(&pg, &sb_, &id).await;
        });
    } else if let Some(assign) = &patch.assign {
        let (pg, sb_, model) = (state.pg.clone(), sb.clone(), assign.agent_model.clone());
        spawn_roll(async move {
            apply_agent_for_model(&pg, &sb_, &model).await;
        });
    } else if let Some(unassign) = patch.unassign.clone() {
        let (pg, sb_) = (state.pg.clone(), sb.clone());
        spawn_roll(async move {
            apply_agent_for_model(&pg, &sb_, &unassign).await;
        });
    } else if let Some(user_access) = &patch.user_access {
        let (pg, sb_, user_id) = (state.pg.clone(), sb.clone(), user_access.user_id.clone());
        spawn_roll(async move {
            apply_agent_for_user(&pg, &sb_, &user_id).await;
        });
    } else if let Some(team_access) = &patch.team_access {
        let (pg, sb_, team_id) = (state.pg.clone(), sb.clone(), team_access.team_id.clone());
        spawn_roll(async move {
            let rows: Vec<(String,)> = sqlx::query_as(
                "select distinct d.department from agent_defs d \
                 where d.managed and d.enabled and ( \
                   exists (select 1 from team_agents ta where ta.team_id = $1::uuid and ta.agent_model = d.model) \
                   or exists (select 1 from team_members tm where tm.team_id = $1::uuid and tm.user_id = d.owner_user_id) \
                 )",
            )
            .bind(&team_id)
            .fetch_all(&pg)
            .await
            .unwrap_or_default();
            let departments = rows.into_iter().map(|(d,)| d).collect::<Vec<_>>();
            enqueue_applies(&departments, &pg, &sb_);
        });
    }
    let mut out = Map::new();
    out.insert("ok".into(), json!(true));
    if let Some(tools) = tools {
        out.insert("tools".into(), Value::Array(tools));
    }
    Ok(Json(Value::Object(out)).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_perm(&state, &headers, "agents.manage").await?;
    let server = match get_mcp_server(&state.pg, &id).await {
        Ok(s) => s,
        Err(e) => return Ok(internal("[mcp] server read failed", e)),
    };
    let Some(server) = server else {
        return Ok(house_error(StatusCode::NOT_FOUND, "not found"));
    };
    // Captured before the row vanishes.
    let carriers = match carriers_for_server(&state.pg, &server.id).await {
        Ok(c) => c,
        Err(e) => return Ok(internal("[mcp] carriers read failed", e)),
    };
    if let Err(e) = delete_mcp_server(&state.pg, &server.id).await {
        return Ok(house_error(StatusCode::BAD_REQUEST, &e));
    }
    let sb = secretbox_or_500(&state, "[mcp] secretbox unavailable").await?;
    // A deleted server is a name gone from its carriers' configs: the
    // render drops it, the gateway already refuses it, and a running Hermes
    // disconnects it on its next reconcile — an apply, not a roll.
    enqueue_applies(&carriers, &state.pg, &sb);
    log_audit(
        &state.pg,
        AuditEntry {
            actor: &actor_of(&user),
            action: "mcp.server_delete",
            target_type: "mcp-server",
            target_id: Some(&server.id),
            target_label: Some(&server.name),
            before: None,
            after: None,
        },
    )
    .await;
    spawn_render(&state.pg, &sb);
    Ok(Json(json!({ "ok": true })).into_response())
}

fn spawn_render(pg: &sqlx::PgPool, sb: &talaria_secretbox::SecretBox) {
    let pg = pg.clone();
    let sb = sb.clone();
    tokio::spawn(async move {
        let _ = talaria_api_facades::fleet::render::render_fleet(&pg, &sb).await;
    });
}

/// Fire-and-forget: the queued apply or roll resolves (or dies) on its own.
fn spawn_roll(fut: impl std::future::Future<Output = ()> + Send + 'static) {
    tokio::spawn(async move {
        let _ = fut.await;
    });
}

// ── The zod patch shape ─────────────────────────────────────────────────────

struct AssignPatch {
    agent_model: String,
    tools: Option<Vec<String>>,
}

struct UserAccessPatch {
    user_id: String,
    allowed: Option<bool>,
    tools: Option<Vec<String>>,
}

struct TeamAccessPatch {
    team_id: String,
    allowed: Option<bool>,
    tools: Option<Vec<String>>,
}

struct OauthClientPatch {
    client_id: String,
    client_secret: Option<String>,
    /// An explicit scope list for the manual app; None/empty = use what the
    /// provider advertised.
    scopes: Option<Vec<String>>,
}

struct Patch {
    label: Option<String>,
    description: Option<Option<String>>,
    url: Option<String>,
    headers: Option<Map<String, Value>>,
    timeout_secs: Option<Option<i64>>,
    enabled: Option<bool>,
    all_agents: Option<bool>,
    auth_mode: Option<String>,
    /// Set these header keys (null removes), keep the rest — the credentials
    /// editor's write.
    merge_headers: Option<Map<String, Value>>,
    refresh_tools: bool,
    /// Re-run OAuth discovery against the live server.
    redetect_auth: bool,
    assign: Option<AssignPatch>,
    unassign: Option<String>,
    user_access: Option<UserAccessPatch>,
    team_access: Option<TeamAccessPatch>,
    oauth_client: Option<OauthClientPatch>,
    /// A package server's env: a string sets the name, null removes it.
    env: Option<Map<String, Value>>,
    /// A package server's run-argument fills by declaration index, the
    /// same way.
    arg_values: Option<Map<String, Value>>,
    auto_update: Option<bool>,
}

/// `z.record(z.string(), z.string().max(2000)).optional()`.
fn optional_headers_member(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<Map<String, Value>>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let Value::Object(m) = v else {
        return Err(talaria_body::record_msg(zod_type_name(v)));
    };
    for v in m.values() {
        let Some(s) = v.as_str() else {
            return Err(string_msg(zod_type_name(v)));
        };
        if talaria_body::utf16_len(s) > 2000 {
            return Err(talaria_body::too_big_msg(2000));
        }
    }
    Ok(Some(m.clone()))
}

/// `z.record(z.string(), z.string().max(2000).nullable())` — the merge shape:
/// a string sets the key, null removes it.
fn merge_headers_member(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<Map<String, Value>>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let Value::Object(m) = v else {
        return Err(talaria_body::record_msg(zod_type_name(v)));
    };
    if m.len() > 32 {
        return Err("Too big: expected record to have <=32 entries".into());
    }
    for (k, v) in m {
        if k.trim().is_empty() || talaria_body::utf16_len(k) > 120 {
            return Err("Invalid input: a header name is 1-120 characters".into());
        }
        match v {
            Value::Null => {}
            Value::String(s) => {
                if talaria_body::utf16_len(s) > 2000 {
                    return Err(talaria_body::too_big_msg(2000));
                }
            }
            other => return Err(string_msg(zod_type_name(other))),
        }
    }
    Ok(Some(m.clone()))
}

/// `z.object({agentModel, tools: z.array(z.string().max(120)).nullable()})`
/// — a null tools list means "every tool".
fn assign_member(obj: &Map<String, Value>, key: &str) -> Result<Option<AssignPatch>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let m = v
        .as_object()
        .ok_or_else(|| talaria_body::object_msg(zod_type_name(v)))?;
    let agent_model = talaria_body::string_member(m, "agentModel", 1, 200)?;
    // `z.array(z.string().max(120)).nullable()` — null means "every tool",
    // an array is the subset.
    let tools = match m.get("tools") {
        None => Err(array_msg("undefined")),
        Some(Value::Null) => Ok(None),
        Some(_) => optional_string_array_member(m, "tools", 0, 120, u32::MAX as usize),
    }?;
    Ok(Some(AssignPatch { agent_model, tools }))
}

/// `z.object({userId: Uuid, allowed: z.boolean().nullable(), tools})`.
fn user_access_member(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<UserAccessPatch>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let m = v
        .as_object()
        .ok_or_else(|| talaria_body::object_msg(zod_type_name(v)))?;
    let user_id = uuid_member(m, "userId")?;
    let allowed = match m.get("allowed") {
        None => Err(talaria_body::boolean_msg("undefined")),
        Some(Value::Null) => Ok(None),
        Some(_) => talaria_body::boolean_member(m, "allowed").map(Some),
    }?;
    let tools = match m.get("tools") {
        None => Err(array_msg("undefined")),
        Some(Value::Null) => Ok(None),
        Some(_) => optional_string_array_member(m, "tools", 0, 120, u32::MAX as usize),
    }?;
    Ok(Some(UserAccessPatch {
        user_id,
        allowed,
        tools,
    }))
}

/// `z.object({teamId: Uuid, allowed: z.boolean().nullable(), tools})`.
fn team_access_member(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<TeamAccessPatch>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let m = v
        .as_object()
        .ok_or_else(|| talaria_body::object_msg(zod_type_name(v)))?;
    let team_id = uuid_member(m, "teamId")?;
    let allowed = match m.get("allowed") {
        None => Err(talaria_body::boolean_msg("undefined")),
        Some(Value::Null) => Ok(None),
        Some(_) => talaria_body::boolean_member(m, "allowed").map(Some),
    }?;
    let tools = match m.get("tools") {
        None => Err(array_msg("undefined")),
        Some(Value::Null) => Ok(None),
        Some(_) => optional_string_array_member(m, "tools", 0, 120, u32::MAX as usize),
    }?;
    Ok(Some(TeamAccessPatch {
        team_id,
        allowed,
        tools,
    }))
}

/// `z.object({clientId: z.string().min(1).max(200), clientSecret:
/// z.string().max(500).nullable()})` — pre-registered OAuth app credentials
/// for providers without dynamic registration.
fn oauth_client_member(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<OauthClientPatch>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let m = v
        .as_object()
        .ok_or_else(|| talaria_body::object_msg(zod_type_name(v)))?;
    let client_id = talaria_body::string_member(m, "clientId", 1, 200)?;
    let client_secret = talaria_body::nullable_optional_string_member(m, "clientSecret", 500)?;
    // `z.array(z.string().min(1).max(200)).max(30).nullish()`
    let scopes = match m.get("scopes") {
        None | Some(Value::Null) => None,
        Some(_) => optional_string_array_member(m, "scopes", 1, 200, 30)?,
    };
    Ok(Some(OauthClientPatch {
        client_id,
        client_secret,
        scopes,
    }))
}

fn parse_patch(obj: &Map<String, Value>) -> Result<Patch, String> {
    let label = optional_max_string_member(obj, "label", 120)?;
    // `z.string().max(500).nullish()` as a PATCH member is tri-state: absent
    // leaves the column, null clears it, a string sets it — so this is
    // Option<Option<_>>, unlike the focus panel's folding nullish helper.
    let description = match obj.get("description") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(_) => optional_max_string_member(obj, "description", 500).map(Some),
    }?;
    let url = optional_url_member(obj, "url", 500)?;
    let headers = optional_headers_member(obj, "headers")?;
    // `z.number().int().positive().max(3600).nullish()` — tri-state.
    let timeout_secs = match obj.get("timeoutSecs") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => {
            let n = talaria_body::nullable_number_member(
                obj,
                "timeoutSecs",
                talaria_body::NumKind::Int,
                f64::MIN,
                f64::INFINITY,
            )?
            .ok_or("unreachable: present non-null read above")?;
            if n <= 0.0 {
                return Err("Too small: expected number to be >0".into());
            }
            if n > 3600.0 {
                return Err(format!("Too big: expected number to be <={}", 3600i64));
            }
            Some(Some(n as i64))
        }
    };
    let enabled = optional_boolean_member(obj, "enabled")?;
    let all_agents = optional_boolean_member(obj, "allAgents")?;
    let auth_mode = optional_enum_member(obj, "authMode", &["org", "per-user"])?;
    let merge_headers = merge_headers_member(obj, "mergeHeaders")?;
    let refresh_tools = optional_boolean_member(obj, "refreshTools")?.unwrap_or(false);
    let redetect_auth = optional_boolean_member(obj, "redetectAuth")?.unwrap_or(false);
    let assign = assign_member(obj, "assign")?;
    let unassign = optional_string_member_max(obj, "unassign", 200)?;
    let user_access = user_access_member(obj, "userAccess")?;
    let team_access = team_access_member(obj, "teamAccess")?;
    let oauth_client = oauth_client_member(obj, "oauthClient")?;
    let env = merge_headers_member(obj, "env")?;
    let arg_values = arg_fills_member(obj, "argValues")?;
    let auto_update = optional_boolean_member(obj, "autoUpdate")?;
    Ok(Patch {
        label,
        description,
        url,
        headers,
        timeout_secs,
        enabled,
        all_agents,
        auth_mode,
        merge_headers,
        refresh_tools,
        redetect_auth,
        assign,
        unassign,
        user_access,
        team_access,
        oauth_client,
        env,
        arg_values,
        auto_update,
    })
}

/// `z.record(z.string().regex(/^\d+$/), z.string().max(2000).nullable())` —
/// run-argument fills by declaration index: a string sets, null removes.
fn arg_fills_member(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<Map<String, Value>>, String> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let Value::Object(m) = v else {
        return Err(talaria_body::record_msg(zod_type_name(v)));
    };
    if m.len() > 32 {
        return Err("Too big: expected record to have <=32 entries".into());
    }
    for (k, v) in m {
        k.parse::<usize>()
            .map_err(|_| "Invalid input: expected a numeric run-arg index".to_string())?;
        match v {
            Value::Null => {}
            Value::String(s) if talaria_body::utf16_len(s) <= 2000 => {}
            Value::String(_) => return Err(talaria_body::too_big_msg(2000)),
            other => return Err(string_msg(zod_type_name(other))),
        }
    }
    Ok(Some(m.clone()))
}

/// `z.string().min(1).max(200).optional()` — the unassign member.
fn optional_string_member_max(
    obj: &Map<String, Value>,
    key: &str,
    max: usize,
) -> Result<Option<String>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(_) => talaria_body::string_member(obj, key, 1, max).map(Some),
    }
}
