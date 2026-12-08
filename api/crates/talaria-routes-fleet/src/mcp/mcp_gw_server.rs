// /api/mcp/gw/{server}.
// The MCP gateway — the registry's ENFORCEMENT point. Agents never see an
// upstream URL or credential: their configs point here, the agent's own
// credential identifies the caller (agent-auth), and the gateway
//   · forwards JSON-RPC to the upstream (org headers, or the acting user's
//     connected-account headers on per-user servers)
//   · FILTERS tools/list down to the allowed set
//   · REJECTS tools/call outside it
//   · ANSWERS any body that isn't valid JSON with JSON-RPC -32700 (a leading
//     UTF-8 BOM is stripped first), so nothing unparsed is ever forwarded
//     with credentials attached around the two gates above
//   · REFUSES resources/*, prompts/* and completion/* for an agent holding a
//     tool subset (-32601, recorded): a subset is a statement about what the
//     agent may reach, and those surfaces reach past it
//   · relays through a client that never follows a redirect and re-checks
//     the address it dials; a 3xx from upstream is a 502, not a hop
//   · ANSWERS IN-HOUSE for a granted server nobody connected yet: a real
//     handshake, the cached catalog, and -32001 with the one sentence that
//     says who connects it and where (registry `McpAccess::NotConnected`,
//     shapes in mcp::not_connected) — distinct from the 403 a refusal gets
//   · REFUSES a JSON-RPC batch carrying tools/call or tools/list (-32600 per
//     member): the tool gate, the spend boundary and the list filter read a
//     single-object body, so a batch would ride past all three
//   · RECORDS every tools/call it answers — and every refusal, a batch's
//     members included — as one row in mcp_tool_calls (who, which server and
//     tool, outcome, latency, the error sentence scrubbed of the arguments;
//     never arguments or results), off the hot path (mcp::calls)
//   · BINDS an upstream session to the agent it was minted for: the
//     `mcp-session-id` an `initialize` answer carries is recorded against the
//     caller (Redis, 24 h, refreshed on use), and a later request presenting
//     a session recorded for ANOTHER agent is refused (-32602) rather than
//     relayed — two agents sharing an org credential cannot ride each
//     other's sessions; a session the gateway never saw passes through
//   · TELLS an agent when its tool list may have changed under a server it
//     keeps: the keepalive of an agent behind the tool-list count (a ping,
//     or a tools/list where the upstream did not answer ping) is answered
//     with `notifications/tools/list_changed` ahead of its result, and the
//     agent lists again (the tool-list notice, below)
//   · on a GOOGLE WORKSPACE MCP server (`auth_mode = 'google'`, the pack):
//     relays only initialize, ping, tools/list, tools/call and notifications
//     (anything else is answered here, a batch and a JSON-RPC response
//     included), sends Google exactly the message the gate read, relays
//     only the tools the pack ALLOWS (pinned read list AND Google's
//     `readOnlyHint`, or an admin's override), HOLDS every other listed
//     tool for a person — the exact call queued as an `mcp_call` approval,
//     the agent answered with its id, Google told nothing until a person
//     approves (mcp_gw_google_hold) — refuses a DENIED tool (trash, spam,
//     sensitive labels, an admin's deny) and a tool Google's catalog does
//     not list, refuses a call naming a workspace secret, says
//     which scope a tool needs before asking Google when the grant has none
//     Google accepts for it, and turns Google's 401/403 into Google's own
//     words for the agent — recorded on the grant (`last_mcp_refusal`), a 401
//     retried once on a fresh token and, if it persists, flagged there for a
//     reconnect until Google accepts that grant again (mcp::google,
//     talaria-google-mcp)
//   · REFUSES any other row whose address is one of Google's Workspace MCP
//     servers, under any of Google's names for it (`pack::
//     is_google_workspace_mcp_url`): registered before the custom-URL guard
//     knew that name, it would carry a credential to Google with none of the
//     pack's policy
// so a hand-edited agent config can never exceed what the registry granted.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use redis::AsyncCommands;
use serde_json::{Value, json};
use talaria_agent_auth::{AgentSubject, presented, require_agent, subject_model};
use talaria_api_facades::google::mcp::{Product, catalog, pack, policy, refusal_text};
use talaria_api_facades::mcp::apply::tool_list_count;
use talaria_api_facades::mcp::calls::{
    ACCESS_FAILED, BATCH_REFUSED, CallLog, Outcome, TappedStream, batch_needs_refusal,
    classify_answer, recorded_members, upstream_text,
};
use talaria_api_facades::mcp::google::GoogleCall;
use talaria_api_facades::mcp::jsonrpc::rpc_error;
use talaria_api_facades::mcp::not_connected::{NotConnected, browser_base, house_answer};
use talaria_api_facades::mcp::registry::{
    McpAccess, McpServer, effective_mcp_for, parse_mcp_response,
};
use talaria_error::{house_error, internal, upstream_error_message};
use talaria_session::secretbox_or_500;
use talaria_state::AppState;
use talaria_workspace_secrets::spend_handles_in_tool_call;

/// the called tool's name — the gate's key ("undefined" never matches a
/// tool list) and the rejection sentence's subject ("undefined" when
/// absent, the bare string otherwise).
fn called_tool(rpc: Option<&Value>) -> String {
    match rpc.and_then(|r| r.pointer("/params/name")) {
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(), // a non-string name embeds its serialized form
        None => "undefined".to_string(),
    }
}

fn gate(rpc: Option<&Value>, tools: Option<&Vec<String>>) -> Option<Response> {
    let tools = tools?;
    if rpc?.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let called = called_tool(rpc);
    if tools.contains(&called) {
        return None;
    }
    let id = rpc
        .and_then(|r| r.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    Some(
        (
            StatusCode::OK,
            Json(rpc_error(
                &id,
                -32602,
                &format!("tool \"{called}\" is not available here"),
            )),
        )
            .into_response(),
    )
}

/// The surfaces a tool SUBSET keeps closed: resources, prompts and
/// completion relay with the injected credential and carry no tool name
/// for the gate to read, so an admin who narrowed an agent to one tool would
/// otherwise have opened every resource on the server to it. An agent with
/// no subset keeps today's relay; everything else (initialize, ping,
/// notifications, logging) is protocol and passes.
fn method_gate(rpc: Option<&Value>, tools: Option<&Vec<String>>) -> Option<Response> {
    tools?;
    let method = rpc?.get("method").and_then(Value::as_str)?;
    if !method_closed_by_subset(method) {
        return None;
    }
    let id = rpc
        .and_then(|r| r.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    Some(
        (
            StatusCode::OK,
            Json(rpc_error(&id, -32601, &method_refusal(method))),
        )
            .into_response(),
    )
}

fn method_closed_by_subset(method: &str) -> bool {
    method.starts_with("resources/")
        || method.starts_with("prompts/")
        || method.starts_with("completion/")
}

fn method_refusal(method: &str) -> String {
    format!("method \"{method}\" is not available to this agent here (it holds a tool subset)")
}

/// A registry row that names one of Google's Workspace MCP servers without
/// being the pack's (`pack::UNPACKED_ROW_REFUSAL`): the gateway relays
/// nothing to it. A pack row's address is the pack's own and passes.
fn unpacked_google_row(server: &McpServer) -> bool {
    !talaria_api_facades::mcp::google::is_google(server)
        && pack::is_google_workspace_mcp_url(&server.url)
}

/// The JSON-RPC methods a Google Workspace MCP server's row relays to
/// Google: the handshake, ping, the tool surface and notifications. The
/// pack's gate reads `tools/call` (`google_refusal`) and the list filter reads
/// `tools/list`; nothing else is policed, so nothing else carries the
/// principal's bearer — a method Google adds later included.
fn google_relays(method: &str) -> bool {
    matches!(method, "initialize" | "ping" | "tools/list" | "tools/call")
        || method.starts_with("notifications/")
}

/// The pack's method gate: None relays the body; otherwise the answer, the
/// refused method (for the record, when the body names one) and the
/// sentence. A request naming a method the pack does not relay gets -32601
/// over HTTP 200. Anything that cannot take a reply — a batch, a JSON-RPC
/// response, a notification of such a method, a body that is no message —
/// gets HTTP 400 with a -32600 that has a null id (Streamable HTTP's answer
/// to input a server does not accept). Pure.
fn google_method_gate(
    rpc: Option<&Value>,
    p: &Product,
) -> Option<(Response, Option<String>, String)> {
    let rpc = rpc?;
    let method = rpc.get("method").and_then(Value::as_str);
    if method.is_some_and(google_relays) {
        return None;
    }
    let sentence = match (rpc.is_array(), method) {
        (true, _) => format!(
            "a JSON-RPC batch is not relayed to Google's {} MCP server; send each request on its own. Nothing was sent to Google's Workspace MCP servers.",
            p.name
        ),
        (false, Some(m)) => format!(
            "method \"{m}\" is not relayed to Google's {} MCP server: only initialize, ping, tools/list, tools/call and notifications are. Nothing was sent to Google's Workspace MCP servers.",
            p.name
        ),
        (false, None) => format!(
            "a message with no method is not relayed to Google's {} MCP server. Nothing was sent to Google's Workspace MCP servers.",
            p.name
        ),
    };
    let id = rpc.get("id").filter(|_| method.is_some());
    let resp = match id {
        Some(id) => (StatusCode::OK, Json(rpc_error(id, -32601, &sentence))).into_response(),
        None => (
            StatusCode::BAD_REQUEST,
            Json(rpc_error(&Value::Null, -32600, &sentence)),
        )
            .into_response(),
    };
    Some((resp, method.map(str::to_string), sentence))
}

/// Why the pack will not relay or hold this `tools/call`, or None: a tool
/// Google's catalog (as last listed) does not have, a DENIED tool (the
/// owner's deny list, or an admin's deny), a workspace secret handle in its
/// arguments, or a grant holding none of the scopes Google accepts for the
/// tool. `(code, outcome, sentence)`; every sentence says nothing was sent.
/// None leaves an ALLOWED tool to the relay and a HELD one to the hold
/// branch, after the agent's own subset gate. Pure: reads the cached
/// catalog, the admin's overrides and the grant's stored scope only.
fn google_refusal(
    rpc: Option<&Value>,
    server: &McpServer,
    g: &GoogleCall,
) -> Option<(i64, Outcome, String)> {
    let rpc = rpc?;
    if rpc.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let tool = called_tool(Some(rpc));
    let p = &g.product;
    let Some(entry) = policy::catalog_entry(&server.tools, &tool) else {
        return Some((-32602, Outcome::Denied, pack::absent_sentence(p, &tool)));
    };
    if policy::gateway_policy(p.id, &tool, &server.tools, &g.overrides) == policy::Policy::Deny {
        return Some((
            -32602,
            Outcome::Denied,
            pack::denied_sentence(p, &tool, !policy::denied_by_name(&tool)),
        ));
    }
    // The deny list's floor, by argument: a label tool asked to apply or
    // remove TRASH or SPAM. Refused here, before the hold, an admin's allow
    // or an owner's unlock is read, so none of them can lift it.
    if let Some(label) = rpc
        .pointer("/params/arguments")
        .and_then(policy::forbidden_label)
    {
        return Some((
            -32602,
            Outcome::Denied,
            pack::forbidden_label_sentence(p, &tool, &label),
        ));
    }
    if rpc
        .pointer("/params/arguments")
        .is_some_and(|a| talaria_workspace_secrets::mentions_handle(&a.to_string()))
    {
        return Some((
            -32602,
            Outcome::Denied,
            pack::SECRET_HANDLE_REFUSAL.to_string(),
        ));
    }
    let entry = Some(entry);
    let missing = catalog::missing_scope(g.scope.as_deref(), &tool, entry)?;
    let (requestable, fix): (&[&str], &str) = match g.principal {
        talaria_api_facades::google::agent::PrincipalKind::Owner => (
            talaria_api_facades::google::oauth::WORKSPACE_SCOPES,
            "its owner reconnects Google in Settings → Connections.",
        ),
        talaria_api_facades::google::agent::PrincipalKind::Org => (
            talaria_api_facades::google::oauth::ORG_CONNECT_SCOPES,
            "an admin reconnects the org Google account under Admin → Org.",
        ),
        talaria_api_facades::google::agent::PrincipalKind::Agent => (
            talaria_api_facades::google::oauth::WORKSPACE_SCOPES,
            "an admin reconnects this agent's own Google account on its page (Manage → Agents).",
        ),
    };
    Some((
        talaria_api_facades::mcp::not_connected::NOT_CONNECTED_CODE,
        Outcome::NotConnected,
        catalog::missing_scope_sentence(p, &missing, requestable, fix),
    ))
}

/// What the agent reads when Google refused a relayed call: Google's words,
/// quoted, with the status. A `tools/call` gets a tool result with
/// `isError` (the model reads it, and an HTTP 401 would send the agent's own
/// MCP client looking for an OAuth flow Talaria owns); anything else a
/// JSON-RPC error.
fn google_refused_reply(
    rpc: Option<&Value>,
    p: &Product,
    status: u16,
    words: Option<&str>,
    flagged: bool,
) -> (Value, String) {
    let quoted = words
        .map(|w| format!(": \u{ab}{w}\u{bb}"))
        .unwrap_or_default();
    let tail = if flagged {
        " A fresh token was refused the same way, so the Google connection is flagged for a reconnect."
    } else {
        ""
    };
    let sentence = format!(
        "Google's {} MCP server refused this (HTTP {status}){quoted}.{tail}",
        p.name
    );
    let id = rpc
        .and_then(|r| r.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let is_call = rpc.and_then(|r| r.get("method")).and_then(Value::as_str) == Some("tools/call");
    let reply = if is_call {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "content": [{ "type": "text", "text": sentence }], "isError": true },
        })
    } else {
        rpc_error(&id, -32000, &sentence)
    };
    (reply, sentence)
}

/// Where a spent credential is about to go, as a secret's `allowed_hosts`
/// sees it: the upstream URL's host for a remote server, or a scheme token
/// for a server this process answers itself — `talaria-builtin://`,
/// `talaria-workbench://`, `talaria-pkg://<name>`, `talaria-app://<slug>` —
/// which an allowlist names verbatim to admit. A URL with no readable host
/// yields the URL itself, which no allowlist entry matches: fail closed.
fn spend_destination(server: &McpServer) -> String {
    if server.builtin {
        return "talaria-builtin://".into();
    }
    if let Some(slug) = &server.app_slug {
        return format!("talaria-app://{}", slug.to_lowercase());
    }
    if server.package.is_some() {
        return format!("talaria-pkg://{}", server.name.to_lowercase());
    }
    if server.url.starts_with("talaria-workbench://") {
        return "talaria-workbench://".into();
    }
    reqwest::Url::parse(&server.url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_end_matches('.').to_lowercase()))
        .unwrap_or_else(|| server.url.to_lowercase())
}

/// A leading UTF-8 byte-order mark is not JSON, but a well-formed body
/// behind one is; strip it so the body parses — and so a BOM can never be
/// the thing that makes a body "unparseable" and skip the gates.
fn strip_bom(body: &[u8]) -> &[u8] {
    body.strip_prefix(b"\xEF\xBB\xBF".as_slice())
        .unwrap_or(body)
}

/// The in-house answer for a granted server whose account is not connected,
/// framed the way `gate` frames its refusal — a JSON-RPC body over HTTP 200,
/// which every MCP client hands to the model as the call's error — and a 202
/// with no body for a notification. Pure over its inputs so the framing is
/// pinned by tests without a running stack.
fn not_connected_reply(nc: &NotConnected, rpc: Option<&Value>, base: &str) -> Response {
    match house_answer(nc, rpc, base) {
        (status, None) => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::ACCEPTED),
            Body::empty(),
        )
            .into_response(),
        (status, Some(out)) => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
            Json(out),
        )
            .into_response(),
    }
}

// ── The in-house session ─────────────────────────────────────────────────────
//
// The not-connected answer is a real handshake, so a running Hermes keeps
// the server — and keeps that conversation going after someone connects the
// account, when the gateway starts relaying instead. An upstream that keeps
// sessions would refuse it (no session it minted), and the first call after
// the connect would fail. So the in-house handshake issues a session id of
// its own, and once the server is connected a request that still carries
// one is answered HTTP 404 — streamable HTTP's "that session is over". The
// MCP client reads it as "Session terminated"; Hermes reconnects on it (a
// failed keepalive, or a call's session-expired retry), and the new
// handshake reaches the real server. This is what a connect used to restart
// every carrying agent for.

/// What an in-house session id starts with; the rest is random.
const IN_HOUSE_SESSION_PREFIX: &str = "talaria-nc-";

/// The call record's sentence for a call refused on an ended in-house session.
const IN_HOUSE_SESSION_OVER: &str =
    "the agent's session predates the connection; it was ended so the agent reconnects";

fn in_house_session_id() -> String {
    format!("{IN_HOUSE_SESSION_PREFIX}{}", uuid::Uuid::new_v4().simple())
}

fn is_in_house_session(session_id: &str) -> bool {
    session_id.starts_with(IN_HOUSE_SESSION_PREFIX)
}

/// The in-house session id a request presents, if it presents one.
fn presented_in_house_session(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .filter(|sid| is_in_house_session(sid))
}

/// The answer to a request on an in-house session once the server answers
/// for real: 404, with a JSON-RPC body for a reader that wants words.
fn in_house_session_ended(rpc: Option<&Value>) -> Response {
    let id = rpc
        .and_then(|r| r.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    (
        StatusCode::NOT_FOUND,
        Json(rpc_error(
            &id,
            -32001,
            "session terminated: the server is connected now — start a new session",
        )),
    )
        .into_response()
}

/// A body that failed to parse is answered here, never forwarded: only a
/// parsed body (an object or an array) runs the tool gate, the spend
/// boundary and the list filter, so forwarding anything else verbatim would
/// carry a malformed — or merely BOM-prefixed — tools/call past all three
/// with the credentials attached. The answer is a JSON-RPC parse error over
/// HTTP 200, the same shape the tool gate answers with, plus a bounded
/// diagnostic in the log. An empty body is a parse error too. `server_name`
/// only names the log line; tests drive the rest with the raw bytes and
/// serde's own error.
fn parse_error_response(body: &[u8], err: &serde_json::Error, server_name: &str) -> Response {
    let len = body.len();
    let diagnostic = parse_diagnostic(body, err);
    tracing::warn!("[mcp/gw:{server_name}] unparseable body ({len} bytes): {err} | {diagnostic}");
    (
        StatusCode::OK,
        Json(rpc_error(
            &Value::Null,
            -32700,
            &format!(
                "request body is not valid JSON: {err}. The call was refused here, not \
                 forwarded: the hexdump below is what the caller sent, so the fix is on the \
                 sender's serialization (nested tool arguments need one \\ escape per JSON \
                 layer). {diagnostic}"
            ),
        )),
    )
        .into_response()
}

/// The bounded diagnostic for a JSON parse failure: the byte offset of the
/// failure and a hexdump of the 8 bytes before it through the 8 after —
/// hex pairs plus a printable-ASCII rendering, a dot for anything else.
/// Those windowed bytes are the ONLY body content that ever reaches a log
/// line or an error message, because bodies carry tool arguments and
/// credentials; the offset plus at most 16 hex pairs and 16 ASCII chars
/// keeps the diagnostic itself under 200 chars, and the full message under
/// 450 even with serde's wording and the caller-side hint.
fn parse_diagnostic(body: &[u8], err: &serde_json::Error) -> String {
    let offset = error_byte_offset(body, err);
    let window = &body[offset.saturating_sub(8)..offset.saturating_add(8).min(body.len())];
    let hex = window
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let ascii: String = window
        .iter()
        .map(|&b| {
            if (0x20..=0x7e).contains(&b) {
                b as char
            } else {
                '.'
            }
        })
        .collect();
    format!("offset {offset} | {hex} | {ascii}")
}

/// The byte offset a serde error points at. serde_json reports a 1-based
/// line and a 0-based column ("column" is bytes since the line's last
/// newline), so walking to the reported line's start recovers the offset.
/// A body too short for the reported position clamps to its end.
fn error_byte_offset(body: &[u8], err: &serde_json::Error) -> usize {
    let mut line_start = 0;
    for _ in 1..err.line() {
        match body[line_start..].iter().position(|&b| b == b'\n') {
            Some(at) => line_start += at + 1,
            None => return body.len(),
        }
    }
    (line_start + err.column()).min(body.len())
}

/// Write the call's row when this request is a recorded tools/call. Every
/// branch that ANSWERS one writes through this; the streamed relay writes its
/// own when the stream ends.
fn note(call: &Option<CallLog>, outcome: Outcome, status: u16, error: Option<&str>) {
    if let Some(c) = call {
        c.finish(outcome, Some(status), error);
    }
}

/// Did the spend boundary put a credential into this call?
fn spent(call: &Option<CallLog>) -> bool {
    call.as_ref().is_some_and(CallLog::spent)
}

/// The refusal for a batch the gateway will not relay (see
/// `batch_needs_refusal`): a JSON-RPC batch answer over HTTP 200 — one
/// -32600 per member that carries an id, none for a notification — or a
/// single -32600 with a null id when no member could take a reply. None for
/// anything else, which relays as before. Pure, so the shape is pinned
/// without a running stack.
fn batch_refusal(rpc: Option<&Value>) -> Option<Response> {
    if !batch_needs_refusal(rpc) {
        return None;
    }
    let replies: Vec<Value> = rpc
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id"))
        .map(|id| rpc_error(id, -32600, BATCH_REFUSED))
        .collect();
    let body = if replies.is_empty() {
        rpc_error(&Value::Null, -32600, BATCH_REFUSED)
    } else {
        Value::Array(replies)
    };
    Some((StatusCode::OK, Json(body)).into_response())
}

// ── Session binding ─────────────────────────────────────────────────────────

/// How long a recorded session binding lives without being used — longer
/// than any upstream keeps an idle session, so the binding never expires
/// before the session it guards.
const SESSION_TTL_SECONDS: u64 = 24 * 60 * 60;
/// A session id longer than this is never recorded (an upstream mints
/// opaque tokens, not documents) and never looked up, so it cannot be used
/// to grow keys without bound.
const SESSION_ID_MAX: usize = 512;
/// The refusal a foreign session earns — the agent's words, not the other
/// agent's name.
const SESSION_FOREIGN: &str = "this session belongs to another agent";

fn session_key(server_name: &str, session_id: &str) -> String {
    format!("talaria:mcp-session:v1:{server_name}:{session_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionVerdict {
    /// Nothing recorded: an upstream can mint a session out of band, so an
    /// unknown id passes through as it always did.
    Unknown,
    /// Recorded for this very agent.
    Own,
    /// Recorded for another agent: refused.
    Foreign,
}

/// THE BINDING RULE, pure: what the record says against who is asking.
fn session_verdict(recorded: Option<&str>, caller: &str) -> SessionVerdict {
    match recorded {
        None => SessionVerdict::Unknown,
        Some(owner) if owner == caller => SessionVerdict::Own,
        Some(_) => SessionVerdict::Foreign,
    }
}

/// Whether the session id a request presents belongs to the caller. A
/// session of the caller's own has its binding refreshed on the way. Redis
/// out of reach reads as Unknown — failing open like every Redis-backed
/// gate in this house, and said so in the log.
async fn presented_session_verdict(
    state: &AppState,
    server_name: &str,
    session_id: &str,
    caller: &str,
) -> SessionVerdict {
    if session_id.is_empty() || session_id.len() > SESSION_ID_MAX {
        return SessionVerdict::Unknown;
    }
    let mut redis = match state.redis().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("[mcp/gw:{server_name}] session binding unavailable (redis): {e}");
            return SessionVerdict::Unknown;
        }
    };
    let key = session_key(server_name, session_id);
    let recorded: Option<String> = match redis.get(&key).await {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("[mcp/gw:{server_name}] session binding unavailable (redis): {e}");
            return SessionVerdict::Unknown;
        }
    };
    let verdict = session_verdict(recorded.as_deref(), caller);
    if verdict == SessionVerdict::Own {
        let _: Result<bool, _> = redis.expire(&key, SESSION_TTL_SECONDS as i64).await;
    }
    verdict
}

/// Record the session an upstream `initialize` answer minted for this
/// caller. A failure to record leaves the session unknown, which passes.
async fn bind_session(state: &AppState, server_name: &str, session_id: &str, caller: &str) {
    if session_id.is_empty() || session_id.len() > SESSION_ID_MAX {
        return;
    }
    match state.redis().await {
        Ok(mut redis) => {
            if let Err(e) = redis
                .set_ex::<_, _, ()>(
                    session_key(server_name, session_id),
                    caller,
                    SESSION_TTL_SECONDS,
                )
                .await
            {
                tracing::warn!("[mcp/gw:{server_name}] session binding not recorded (redis): {e}");
            }
        }
        Err(e) => {
            tracing::warn!("[mcp/gw:{server_name}] session binding not recorded (redis): {e}");
        }
    }
}

/// The refusal for a session recorded for another agent, framed like the
/// tool gate's: JSON-RPC -32602 over HTTP 200 with the request's own id.
fn foreign_session_response(rpc: Option<&Value>) -> Response {
    let id = rpc
        .and_then(|r| r.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    (
        StatusCode::OK,
        Json(rpc_error(&id, -32602, SESSION_FOREIGN)),
    )
        .into_response()
}

fn is_initialize(rpc: Option<&Value>) -> bool {
    rpc.and_then(|r| r.get("method")).and_then(Value::as_str) == Some("initialize")
}

// ── The tool-list notice ─────────────────────────────────────────────────────
//
// A running Hermes lists a server's tools when it connects and again only
// when that server sends `notifications/tools/list_changed`
// (`tools/mcp_tool_health.py`). Behind this gateway an agent's list can
// change under a server name it keeps — a subset widened, a team or user
// grant, an app's new catalog, an account connected — and the upstream knows
// nothing of it: the change is Talaria's. So the gateway sends the notice
// itself.
//
// It rides the answer to the agent's KEEPALIVE. Hermes pings every remote
// MCP server it holds (`ping`, every `keepalive_interval`, 180 s by default)
// with `Accept: application/json, text/event-stream`, and its client hands a
// notification that arrives on a request's SSE answer to the same handler as
// one on the notification stream. The GET stream is no route here: the
// client opens it only when the server issued a session id, which the
// builtin toolkit (stateless) and the in-house not-connected answer never
// do — so for most servers the stream an agent would hear it on does not
// exist.
//
// The count is talaria-mcp-apply's `tool_list_count`, one per server, bumped
// for each server a change can move a list on — so a change to one server
// re-lists that server alone, for the agents that hold it. Per agent and
// server the gateway remembers the count it last saw (Redis, refreshed on
// every keepalive); a handshake
// starts that count only when none is remembered (a reconnect keeps what it
// finds — Hermes re-publishes a re-listed catalog only when it has nothing
// registered), and a keepalive behind it is answered here — the notice, then
// the ping's own empty result — instead of being relayed. The agent then
// lists the tools again, through the gateway's filter, and its next turn has
// them. A session that replaces an in-house one (see "The in-house session")
// is told on its first `tools/list` instead, without waiting for a keepalive.
//
// A `tools/list` from an agent behind the count carries the notice too, ahead
// of the list. That is the keepalive of a connection whose upstream did not
// answer ping: Hermes latches `_ping_unsupported` on the first -32601 or
// timeout and keeps alive with `list_tools` from then on, discarding the
// result — so a notice that rode only on ping would never reach it. On the
// relay, the notice moves the agent's count only on an upstream answer that
// succeeded, so a failed list does not spend it.

/// How long the remembered count lives. Every keepalive refreshes it, so it
/// only lapses for an agent that stopped asking.
const TOOLS_SEEN_TTL_SECONDS: u64 = 24 * 60 * 60;

/// v2: the count is the server's own (v1 remembered one count for every
/// server, which a per-server count must never be compared with).
fn tools_seen_key(server_name: &str, caller: &str) -> String {
    format!("talaria:mcp-tools-seen:v2:{server_name}:{caller}")
}

/// Which request a tool-list notice can ride, from its body and whether its
/// client reads an event stream (the notice is an SSE event ahead of the
/// answer, so a client that takes JSON only is never sent one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeRide {
    /// `initialize`: starts the agent's count; carries nothing.
    Handshake,
    /// A `ping`: answered here, the notice first.
    Keepalive,
    /// A `tools/list`: relayed, the notice ahead of the upstream's list.
    List,
    /// Anything else.
    Neither,
}

fn notice_ride(rpc: &Value, accepts_sse: bool) -> NoticeRide {
    if is_initialize(Some(rpc)) {
        return NoticeRide::Handshake;
    }
    if !accepts_sse || rpc.get("id").is_none() {
        return NoticeRide::Neither;
    }
    match rpc.get("method").and_then(Value::as_str) {
        Some("ping") => NoticeRide::Keepalive,
        Some("tools/list") => NoticeRide::List,
        _ => NoticeRide::Neither,
    }
}

fn accepts_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.contains("text/event-stream"))
}

/// THE STALENESS RULE, pure: the count this agent last saw on this server
/// against the current one. Nothing remembered (a session from before this
/// gateway counted, or a lapsed key) is adopted as current, not notified —
/// the change it would announce predates the agent's last look or reached
/// it some other way.
fn tool_list_is_stale(seen: Option<i64>, epoch: i64) -> bool {
    seen.is_some_and(|seen| seen < epoch)
}

/// The keepalive answer that carries the notice: an SSE body with the
/// notification first and the ping's result second, the order the client's
/// SSE reader needs (it stops at the response).
fn list_changed_answer(rpc: &Value) -> Response {
    let id = rpc.get("id").cloned().unwrap_or(Value::Null);
    let notice = json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" });
    let result = json!({ "jsonrpc": "2.0", "id": id, "result": {} });
    let body = format!("event: message\ndata: {notice}\n\nevent: message\ndata: {result}\n\n");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(body))
        .unwrap_or_else(|e| internal("[mcp/gw] response build failed", e))
}

/// Record the count an agent now holds on a server, answering the one it
/// held before. `None` when Redis is out of reach — no notice, the relay
/// goes on as it always did.
async fn swap_tools_seen(
    state: &AppState,
    server_name: &str,
    caller: &str,
    epoch: i64,
) -> Option<Option<i64>> {
    let mut redis = match state.redis().await {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!("[mcp/gw:{server_name}] tool-list count unavailable (redis): {e}");
            return None;
        }
    };
    let key = tools_seen_key(server_name, caller);
    let seen: Option<i64> = redis.get(&key).await.ok().flatten();
    let _: Result<(), _> = redis.set_ex(&key, epoch, TOOLS_SEEN_TTL_SECONDS).await;
    Some(seen)
}

/// Start the count for an agent the gateway has none for. Only where none
/// is remembered: Hermes re-lists a server's tools on a reconnect but
/// re-publishes them only when it has none registered, so a reconnect that
/// lands between a change and the next keepalive must still be told — the
/// count it last saw stays until a keepalive answers it.
async fn start_tools_seen(state: &AppState, server_name: &str, caller: &str, epoch: i64) {
    let Ok(mut conn) = state.redis().await else {
        return;
    };
    let _: Result<Option<String>, _> = redis::cmd("SET")
        .arg(tools_seen_key(server_name, caller))
        .arg(epoch)
        .arg("NX")
        .arg("EX")
        .arg(TOOLS_SEEN_TTL_SECONDS)
        .query_async(&mut conn)
        .await;
}

fn relist_key(server_name: &str, caller: &str) -> String {
    format!("talaria:mcp-relist:v1:{server_name}:{caller}")
}

/// Mark an agent whose next session on this server must re-list at once:
/// set when the gateway ends its in-house session (the server got
/// connected), consumed by the new session's first `tools/list`
/// ([`take_relist`]). An hour is far longer than a reconnect takes.
async fn mark_relist(state: &AppState, server_name: &str, caller: &str) {
    if let Ok(mut conn) = state.redis().await {
        let _: Result<(), _> = conn.set_ex(relist_key(server_name, caller), 1, 3600).await;
    }
}

/// Whether this `tools/list` is the first one since the gateway ended the
/// agent's in-house session — and, if so, the mark is spent.
async fn take_relist(state: &AppState, server_name: &str, caller: &str) -> bool {
    let Ok(mut conn) = state.redis().await else {
        return false;
    };
    let taken: Result<Option<i64>, _> = redis::cmd("GETDEL")
        .arg(relist_key(server_name, caller))
        .query_async(&mut conn)
        .await;
    matches!(taken, Ok(Some(_)))
}

/// Where the notice is decided, for a request the gateway already let in
/// (allowed, or answered in-house): a handshake starts the agent's count
/// when it has none; a keepalive behind it gets [`list_changed_answer`].
async fn tool_list_notice(
    state: &AppState,
    server_name: &str,
    caller: &str,
    rpc: Option<&Value>,
    headers: &HeaderMap,
) -> Option<Response> {
    let rpc = rpc?;
    match notice_ride(rpc, accepts_event_stream(headers)) {
        NoticeRide::Handshake => {
            if let Some(epoch) = tool_list_count(&state.pg, server_name).await {
                start_tools_seen(state, server_name, caller, epoch).await;
            }
            None
        }
        NoticeRide::Keepalive => {
            if !list_is_behind(state, server_name, caller).await {
                return None;
            }
            tracing::info!(
                "[mcp/gw:{server_name}] {caller}: its tool list may have changed — the keepalive answer carries tools/list_changed"
            );
            Some(list_changed_answer(rpc))
        }
        // A tools/list is relayed; the relay decides ([`list_notice_due`]).
        NoticeRide::List | NoticeRide::Neither => None,
    }
}

/// Whether the agent's count on this server is behind the current one —
/// and, either way, it now holds the current one. `false` when the count or
/// Redis is out of reach: no notice, and the request goes on as it always did.
async fn list_is_behind(state: &AppState, server_name: &str, caller: &str) -> bool {
    let Some(epoch) = tool_list_count(&state.pg, server_name).await else {
        return false;
    };
    swap_tools_seen(state, server_name, caller, epoch)
        .await
        .is_some_and(|seen| tool_list_is_stale(seen, epoch))
}

/// For a `tools/list` the upstream answered: whether its answer carries the
/// notice ahead of the list — the first list of a session that replaced an
/// in-house one ([`take_relist`]), or the list of an agent behind the count
/// (the keepalive of a connection Hermes stopped pinging). Both are spent
/// here: a notice the agent acts on brings it level.
async fn list_notice_due(
    state: &AppState,
    server_name: &str,
    caller: &str,
    rpc: Option<&Value>,
    headers: &HeaderMap,
    upstream_ok: bool,
) -> bool {
    let Some(rpc) = rpc else {
        return false;
    };
    if rpc.get("method").and_then(Value::as_str) != Some("tools/list") {
        return false;
    }
    let relist = take_relist(state, server_name, caller).await;
    let behind = upstream_ok
        && notice_ride(rpc, accepts_event_stream(headers)) == NoticeRide::List
        && list_is_behind(state, server_name, caller).await;
    if behind {
        tracing::info!(
            "[mcp/gw:{server_name}] {caller}: its tool list may have changed — this tools/list answer carries tools/list_changed"
        );
    }
    relist || behind
}

pub async fn post(
    State(state): State<AppState>,
    Path(server_name): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    // The call record's clock: the agent's whole wait at the gateway.
    let started = std::time::Instant::now();
    let caller = require_agent(&state.pg, &headers).await?;
    // Pass the CALLER, never `caller.model`. `subject_model`/`subject_proven`
    // read a bare string as PROVEN, so downgrading to the name here throws
    // away `legacy` — and this route is where that matters most: it resolves
    // the acting owner and can put that human's OAuth bearer token into
    // `upstreamHeaders`. `name` below is only ever used where a header or an
    // unthreaded callee genuinely needs the string.
    let subject = AgentSubject::Caller(caller.clone());
    let name = caller.model.clone();
    // Parsed ONCE: the record, the in-house answer and the gate below all
    // read this. A failure is kept for the parse-error answer further down.
    let body = strip_bom(&body);
    let parsed = serde_json::from_slice::<Value>(body);
    // One log per tools/call the body carries — the body itself, or each
    // tools/call member of a batch.
    let members = recorded_members(parsed.as_ref().ok());
    let logs: Vec<CallLog> = members
        .iter()
        .filter_map(|m| CallLog::begin(&state.pg, &subject, &server_name, Some(m), started))
        .collect();
    // A failure inside the gateway before access is known is still a call
    // the agent made and did not get answered: an outage shows up in the
    // record as a burst of these, not as silence.
    let fail_all = |logs: &[CallLog]| {
        for c in logs {
            c.finish(Outcome::Error, Some(500), Some(ACCESS_FAILED));
        }
    };
    let sb = match secretbox_or_500(&state, "[mcp/gw] secretbox unavailable").await {
        Ok(sb) => sb,
        Err(resp) => {
            fail_all(&logs);
            return Err(resp);
        }
    };
    let access = match effective_mcp_for(&state.pg, &sb, &subject, &server_name).await {
        Ok(a) => a,
        Err(e) => {
            fail_all(&logs);
            return Ok(internal("[mcp/gw] effective resolution failed", e));
        }
    };
    let mut eff = match access {
        McpAccess::Allowed(eff) => eff,
        McpAccess::Denied => {
            const NO_ACCESS: &str = "no access to this MCP server";
            for c in &logs {
                c.finish(Outcome::Denied, Some(403), Some(NO_ACCESS));
            }
            return Ok(house_error(StatusCode::FORBIDDEN, NO_ACCESS));
        }
        // Granted, but nobody connected the account it would speak as.
        // Nothing is forwarded (so nothing is spent): the handshake and the
        // catalog are answered here and every call carries the sentence that
        // names the fix. The link is the instance's own address — the
        // verified domain when there is one, else AUTH_PUBLIC_URL, else the
        // origin this request arrived on (the OAuth callback's base) — as
        // the PERSON's browser opens it: this request came from an agent
        // container, whose origin for a host-run app is host.docker.internal.
        McpAccess::NotConnected(nc) => {
            let rpc = parsed.as_ref().ok();
            if let Some(resp) = tool_list_notice(&state, &server_name, &name, rpc, &headers).await {
                return Ok(resp);
            }
            let base = browser_base(&super::oauth_callback_base(&state, &headers, &uri).await);
            let method = rpc
                .and_then(|r| r.get("method"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if method == "tools/call" {
                tracing::info!(
                    "[mcp/gw:{server_name}] {name} called {} on a server that is not connected ({:?})",
                    called_tool(rpc),
                    nc.scope
                );
            }
            // Each call's row carries the sentence its own answer handed
            // the agent — a batch's members are answered one by one in-house.
            for (member, c) in members.iter().zip(logs) {
                let (status, out) = house_answer(&nc, Some(member), &base);
                let sentence = out
                    .as_ref()
                    .and_then(|o| o.pointer("/error/message"))
                    .and_then(Value::as_str);
                c.with_server(&nc.server.id)
                    .finish(Outcome::NotConnected, Some(status), sentence);
            }
            let mut reply = not_connected_reply(&nc, rpc, &base);
            // The in-house handshake's own session (see "The in-house
            // session"), so a connect can end it.
            if is_initialize(rpc)
                && reply.status().is_success()
                && let Ok(sid) = in_house_session_id().parse()
            {
                reply.headers_mut().insert("mcp-session-id", sid);
            }
            return Ok(reply);
        }
    };
    let logs: Vec<CallLog> = logs
        .into_iter()
        .map(|c| c.with_server(&eff.server.id))
        .collect();

    // A row that is not the pack's but names one of Google's Workspace MCP
    // servers (registered before the custom-URL guard knew that name) is
    // never relayed to: whatever credential it carries would reach Google
    // with none of the pack's policy.
    if unpacked_google_row(&eff.server) {
        tracing::warn!(
            "[mcp/gw:{server_name}] {name}: this row names a Google Workspace MCP server outside the pack; refused"
        );
        for c in &logs {
            c.finish(Outcome::Denied, Some(403), Some(pack::UNPACKED_ROW_REFUSAL));
        }
        return Ok(house_error(
            StatusCode::FORBIDDEN,
            pack::UNPACKED_ROW_REFUSAL,
        ));
    }

    // A session the in-house not-connected answer issued, presented now that
    // the server answers for real: over (see "The in-house session").
    if presented_in_house_session(&headers).is_some() {
        tracing::info!(
            "[mcp/gw:{server_name}] {name} is still on the not-connected session — ending it so it reconnects to the server"
        );
        for c in &logs {
            c.finish(Outcome::Error, Some(404), Some(IN_HOUSE_SESSION_OVER));
        }
        mark_relist(&state, &server_name, &name).await;
        return Ok(in_house_session_ended(parsed.as_ref().ok()));
    }

    // A keepalive from an agent whose tool list may be stale is answered
    // here with the notice; a handshake starts the agent's count.
    if let Some(resp) =
        tool_list_notice(&state, &server_name, &name, parsed.as_ref().ok(), &headers).await
    {
        return Ok(resp);
    }

    // A batch that carries a tools/call or a tools/list would ride past the
    // tool gate, the spend boundary and the catalog filter, which all read a
    // single-object body — so it is refused here, before anything is
    // forwarded, and each tools/call inside it is recorded as refused. (The
    // 2025-06 MCP revision dropped batching; no current client sends one.)
    if let Some(resp) = batch_refusal(parsed.as_ref().ok()) {
        tracing::warn!(
            "[mcp/gw:{server_name}] {name} sent a batch carrying tools/call or tools/list; refused"
        );
        for c in &logs {
            c.finish(Outcome::Denied, Some(200), Some(BATCH_REFUSED));
        }
        return Ok(resp);
    }
    // From here the body is at most one tools/call.
    let mut call: Option<CallLog> = logs.into_iter().next();

    // Only a body that parsed goes any further: it runs the gate and the
    // spend boundary below. One that didn't is answered as a JSON-RPC parse
    // error (above) — forwarding it verbatim is how a malformed tools/call
    // used to skip both.
    let mut rpc: Option<Value> = match parsed {
        Ok(v) => Some(v),
        Err(err) => return Ok(parse_error_response(body, &err, &server_name)),
    };
    let mut body_text = String::from_utf8_lossy(body).into_owned();

    // The session gate: a session id this gateway recorded for another
    // agent is refused before anything is relayed on it. Agents sharing an
    // org credential look alike to the upstream; only the gateway knows
    // which of them the session was minted for.
    let presented_session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let Some(sid) = presented_session.as_deref()
        && presented_session_verdict(&state, &server_name, sid, &name).await
            == SessionVerdict::Foreign
    {
        tracing::warn!(
            "[mcp/gw:{server_name}] {name} presented a session bound to another agent; refused"
        );
        note(&call, Outcome::Denied, 200, Some(SESSION_FOREIGN));
        return Ok(foreign_session_response(rpc.as_ref()));
    }

    // A Google Workspace MCP server relays an allowlist of methods only;
    // anything else is answered here, recorded under its own method like the
    // subset's method gate below, and never carries the bearer.
    if let Some(g) = eff.google.as_ref()
        && let Some((resp, method, sentence)) = google_method_gate(rpc.as_ref(), &g.product)
    {
        tracing::info!(
            "[mcp/gw:{server_name}] {name}: {} not relayed to Google",
            method.as_deref().unwrap_or("a message with no method")
        );
        if let Some(r) = rpc.as_ref()
            && method.is_some()
            && let Some(c) =
                CallLog::begin_refused_method(&state.pg, &subject, &server_name, r, started)
        {
            c.with_server(&eff.server.id).finish(
                Outcome::Denied,
                Some(resp.status().as_u16()),
                Some(&sentence),
            );
        }
        return Ok(resp);
    }

    // A Google Workspace MCP server's own gate, ahead of the agent's subset
    // (whose sentence would hide why) and of the spend boundary: a tool the
    // pack does not run, a secret handle, a scope the grant lacks. Nothing
    // is forwarded for any of them.
    if let Some(g) = eff.google.as_ref()
        && let Some((code, outcome, sentence)) = google_refusal(rpc.as_ref(), &eff.server, g)
    {
        tracing::info!(
            "[mcp/gw:{server_name}] {name}: {} refused ({})",
            called_tool(rpc.as_ref()),
            outcome.as_str()
        );
        note(&call, outcome, 200, Some(&sentence));
        let id = rpc
            .as_ref()
            .and_then(|r| r.get("id"))
            .cloned()
            .unwrap_or(Value::Null);
        return Ok((StatusCode::OK, Json(rpc_error(&id, code, &sentence))).into_response());
    }

    // The call gate: reject disallowed tools before the upstream ever
    // hears about them.
    if let Some(resp) = gate(rpc.as_ref(), eff.tools.as_ref()) {
        note(
            &call,
            Outcome::Denied,
            200,
            Some(&format!(
                "tool \"{}\" is not available here",
                called_tool(rpc.as_ref())
            )),
        );
        return Ok(resp);
    }
    // The method gate: a tool subset closes the resource, prompt and
    // completion surfaces too. Recorded under the request's own method, so
    // the record shows what a narrowed agent reached for.
    if let Some(resp) = method_gate(rpc.as_ref(), eff.tools.as_ref()) {
        if let Some(r) = rpc.as_ref()
            && let Some(method) = r.get("method").and_then(Value::as_str)
            && let Some(c) =
                CallLog::begin_refused_method(&state.pg, &subject, &server_name, r, started)
        {
            c.with_server(&eff.server.id).finish(
                Outcome::Denied,
                Some(200),
                Some(&method_refusal(method)),
            );
        }
        return Ok(resp);
    }

    // A Google Workspace MCP server's HOLD: a tool the pack holds for a
    // person is queued as an `mcp_call` approval and answered with its id —
    // after the pack's gate and the agent's own gates above, before anything
    // is spent or relayed (mcp_gw_google_hold).
    if let Some(g) = eff.google.as_ref()
        && let Some(r) = rpc.as_ref()
        && let Some(tool) = super::mcp_gw_google_hold::held_tool(Some(r), &eff.server, g)
    {
        let held =
            super::mcp_gw_google_hold::hold(&state, &sb, &subject, &eff.server, g, r, &tool).await;
        note(&call, held.outcome, held.status, held.sentence.as_deref());
        return Ok(held.response);
    }

    // THE BOUNDARY THAT SPENDS A CREDENTIAL. An agent holds
    // `«secret:deploy.github_pat»` and passes it wherever the value would go;
    // this is where the value actually appears, on its way OUT. It has to be
    // here, before every dispatch below, because this route is the only thing an
    // agent's tool call goes through — see `spend_handles_in_tool_call` for
    // what forwarding the handle verbatim looked like.
    //
    // The in-process branch takes the mutated `rpc`; the HTTP one
    // re-serializes, and only when something was actually spent. An
    // unresolved handle is reported to the OPERATOR and never back to the
    // model: a caller that learns which names exist has been handed a map of
    // the workspace's credentials. The boundary takes the SUBJECT (a legacy
    // shared-key caller spends nothing) and the DESTINATION (a secret's
    // allowlist must cover the server the value is going to, not just the
    // hosts the arguments mention).
    if let Some(rpc_mut) = rpc.as_mut() {
        let destination = spend_destination(&eff.server);
        let spend =
            match spend_handles_in_tool_call(&state.pg, &sb, rpc_mut, &subject, &destination).await
            {
                Ok(s) => s,
                Err(e) => {
                    note(
                        &call,
                        Outcome::SpendError,
                        500,
                        Some("the credential spend boundary failed; the call was not forwarded"),
                    );
                    return Ok(internal("[mcp/gw] spend boundary failed", e));
                }
            };
        let tool = called_tool(Some(rpc_mut));
        for u in &spend.used {
            tracing::warn!(
                "[secrets] {name} spent {}.{} ({}) on {server_name}.{tool}",
                u.name,
                u.key,
                u.label
            );
        }
        for u in &spend.unresolved {
            tracing::warn!(
                "[secrets] {name} could not resolve {} on {server_name}.{tool}: {}",
                u.handle,
                u.reason
            );
        }
        // A Google Workspace MCP server is sent exactly the message its gate
        // read, never the agent's raw bytes: two parsers that disagree (on a
        // duplicate key, say) can never let Google read another tool.
        if spend.changed || eff.google.is_some() {
            body_text = serde_json::to_string(rpc_mut).unwrap_or_else(|_| body_text.clone());
        }
        if spend.changed {
            // The arguments now hold a real credential, and an upstream that
            // rejects one may quote it back: no reply text is kept for it.
            if let Some(c) = call.as_mut() {
                c.mark_spent();
            }
        }
    }

    // The Workbench surface dispatches IN-PROCESS with the caller's agent
    // identity — grants resolved by the same gateway rules as any server.
    if eff.server.url.starts_with("talaria-workbench://") {
        let deps = talaria_api_facades::workbench::mcp::WorkbenchDeps {
            pg: state.pg.clone(),
            sb: sb.clone(),
            redis: state.redis().await.ok(),
        };
        let rpc_body = rpc.clone().unwrap_or_else(|| json!({}));
        let (status, out) = talaria_api_facades::workbench::mcp::dispatch_workbench_mcp(
            &deps,
            &rpc_body,
            &subject,
            eff.tools.as_deref(),
        )
        .await;
        let (outcome, error) = classify_answer(status.as_u16(), out.as_ref(), spent(&call));
        note(&call, outcome, status.as_u16(), error.as_deref());
        return Ok(match out {
            None => (status, Body::empty()).into_response(),
            Some(out) => (status, Json(out)).into_response(),
        });
    }

    // Package servers (npm/pypi/oci from the marketplace): stdio packages
    // converse through the pump this process owns — the tool gate above
    // already ran on the same rpc body; oci-http packages relay like
    // remotes against the container's resolved URL (a loopback or container
    // DNS address, so the SSRF check below is skipped for them the same way
    // it is for the builtin toolkit).
    if let Some(spec) = eff
        .server
        .package
        .as_ref()
        .and_then(talaria_api_facades::mcp::pkg::PkgSpec::of)
    {
        if spec.transport == "http" {
            let url = match talaria_api_facades::mcp::pkg::ensure_http(
                &state.pg,
                &sb,
                &eff.server,
                &spec,
            )
            .await
            {
                Ok(u) => u,
                Err(e) => {
                    note(&call, Outcome::UpstreamError, 502, Some(&e));
                    return Ok(house_error(StatusCode::BAD_GATEWAY, &e));
                }
            };
            eff.server = talaria_api_facades::mcp::registry::McpServer {
                url,
                ..eff.server.clone()
            };
        } else {
            let rpc_body = rpc.clone().unwrap_or_else(|| json!({}));
            return Ok(
                match talaria_api_facades::mcp::pkg::pkg_call(
                    &state.pg,
                    &sb,
                    &eff.server,
                    &spec,
                    &rpc_body,
                )
                .await
                {
                    Ok((status, out)) if out.is_null() => {
                        let (outcome, error) = classify_answer(status, None, spent(&call));
                        note(&call, outcome, status, error.as_deref());
                        (
                            StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
                            Body::empty(),
                        )
                            .into_response()
                    }
                    Ok((status, out)) => {
                        let (outcome, error) = classify_answer(status, Some(&out), spent(&call));
                        note(&call, outcome, status, error.as_deref());
                        (
                            StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
                            Json(out),
                        )
                            .into_response()
                    }
                    Err(e) => {
                        // The pump's sentence can carry the child's own
                        // words about the arguments it was handed.
                        let kept = upstream_text(&e, spent(&call));
                        note(&call, Outcome::UpstreamError, 502, Some(&kept));
                        house_error(StatusCode::BAD_GATEWAY, &e)
                    }
                },
            );
        }
    }

    // App-published servers dispatch IN-PROCESS in TS through the app module
    // — authors' TS/node code, which rule 10 keeps on the TS side (the
    // never-port surface). `app-*` servers live there, not here; a direct
    // hit answers the boundary sentence instead of pretending to dispatch.
    if let Some(app_slug) = &eff.server.app_slug {
        let sentence = format!(
            "app \"{app_slug}\" dispatches in-process through the app runtime, which stays TS by rule 10 (docs/RUST-MIGRATION.md)"
        );
        note(&call, Outcome::Error, 502, Some(&sentence));
        return Ok(house_error(StatusCode::BAD_GATEWAY, &sentence));
    }

    // The builtin toolkit is a child of THIS process, spawned on demand —
    // and a deploy's first agent session can beat the spawn. A session
    // whose initialize fails drops the server (and with it every talaria
    // tool) for its whole lifetime, so the relay heals the race instead of
    // reporting it: bring the child up and wait, then let the fetch below
    // speak for the outcome either way. A live child answers the probe in
    // milliseconds; only a dead one pays the wait.
    if eff.server.builtin {
        talaria_api_facades::mcp::service::await_mcp_service(8_000).await;
    }

    // Upstream URLs are admin-entered, not first-party: validate the hop
    // through the same door every other registry URL walks (mcp-registry's
    // session path uses safeFetch). The relay itself stays a streaming
    // fetch — a streamable-HTTP response can be an endless SSE stream, which
    // safeFetch's response cap would buffer and kill — but it goes out on
    // the RELAY client: redirects are never followed (a 3xx is a 502 below,
    // so a compromised upstream cannot bounce the api onto the metadata
    // service or a loopback port and have the answer relayed to the model)
    // and the address dialled is re-checked at connect time. The BUILTIN
    // toolkit is this process's own loopback listener and a package server
    // its container: both skip the check and keep the first-party client
    // (loopback and container DNS are exactly what the guard refuses).
    if !eff.server.builtin
        && eff.server.package.is_none()
        && talaria_safe_fetch::assert_fetchable_url(&eff.server.url)
            .await
            .is_err()
    {
        const REFUSED: &str = "upstream URL refused (not a reachable external address)";
        note(&call, Outcome::UpstreamError, 502, Some(REFUSED));
        return Ok(house_error(StatusCode::BAD_GATEWAY, REFUSED));
    }

    let upstream = match relay_request(
        &eff.server,
        &headers,
        &eff.upstream_headers,
        &name,
        body_text.clone(),
    )
    .send()
    .await
    {
        Ok(r) => r,
        Err(e) => {
            // The fetch error can name the upstream host (ECONNREFUSED
            // host:port) — agent configs are hand-editable; endpoint
            // topology isn't theirs.
            talaria_error::log_upstream_error(
                &format!("mcp-gw:{server_name}"),
                "unreachable",
                &e.to_string(),
            );
            note(
                &call,
                Outcome::UpstreamError,
                502,
                Some("upstream unreachable"),
            );
            return Ok(house_error(StatusCode::BAD_GATEWAY, "upstream unreachable"));
        }
    };
    // Google refused a Google Workspace MCP call: Google's words for the
    // agent (a 429's quota sentence too), a 401 or 403 recorded on the grant,
    // a 401 retried once on a fresh token. A redirect is left to the relay,
    // which refuses it.
    let upstream = match eff.google.as_ref() {
        Some(g) if upstream.status().as_u16() >= 400 => {
            let resend = |bearer: String| {
                relay_request(
                    &eff.server,
                    &headers,
                    &[("authorization".to_string(), format!("Bearer {bearer}"))],
                    &name,
                    body_text.clone(),
                )
            };
            match google_refused(
                &state,
                &sb,
                &subject,
                g,
                upstream,
                rpc.as_ref(),
                &call,
                resend,
            )
            .await
            {
                Ok(retried) => retried,
                Err(answer) => return Ok(answer),
            }
        }
        _ => upstream,
    };
    // Google accepted a call made with a flagged grant's token: the flag a
    // persisting 401 left on it no longer stands. Off the hot path, and only
    // for a grant the resolution read as flagged.
    if let Some(g) = eff.google.as_ref()
        && g.flagged
        && upstream.status().is_success()
    {
        let pg = state.pg.clone();
        let grant = g.grant.clone();
        tokio::spawn(async move {
            if let Err(e) =
                talaria_api_facades::google::connections::clear_mcp_flag(&pg, &grant).await
            {
                tracing::warn!("[mcp/google] forgetting the grant's flag failed: {e}");
            }
        });
    }
    // The session an initialize answer minted is this caller's from here on.
    if is_initialize(rpc.as_ref())
        && upstream.status().is_success()
        && let Some(sid) = upstream
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
    {
        bind_session(&state, &server_name, sid, &name).await;
    }
    // A tools/list can carry the list-changed notice too: the new session's
    // first one after the gateway ended an in-house session (Hermes keeps the
    // placeholder it registered from the in-house catalog until it is told
    // to refresh), and any from an agent behind the count — the keepalive of
    // a connection whose upstream did not answer ping.
    let relist = list_notice_due(
        &state,
        &server_name,
        &name,
        rpc.as_ref(),
        &headers,
        upstream.status().is_success(),
    )
    .await;
    // A held tool is listed with the hold said up front and without Google's
    // `outputSchema`: its call answers with an approval id, not that shape.
    let held: Vec<String> = eff
        .google
        .as_ref()
        .map(|g| policy::held_tools(g.product.id, &eff.server.tools, &g.overrides))
        .unwrap_or_default();
    Ok(relay(
        upstream,
        rpc.as_ref(),
        eff.tools.as_deref(),
        &held,
        &server_name,
        call,
        relist,
    )
    .await)
}

/// The relay hop for one POST. Header assembly order: content-type,
/// accept, [mcp-session-id], [mcp-protocol-version], ...upstreamHeaders, and
/// for the builtin toolkit the caller's OWN credential — the toolkit calls
/// back into this API as the same agent, so substituting a server-held key
/// here would make that hop the forgeable one.
fn relay_request(
    server: &McpServer,
    headers: &HeaderMap,
    upstream_headers: &[(String, String)],
    name: &str,
    body: String,
) -> reqwest::RequestBuilder {
    let hdr = |n: &'static str| {
        headers
            .get(n)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let mut req = relay_http(server)
        .post(&server.url)
        .timeout(std::time::Duration::from_millis(
            (server.timeout_secs.unwrap_or(120) as u64) * 1000,
        ));
    req = req.header(
        "content-type",
        hdr("content-type").unwrap_or_else(|| "application/json".into()),
    );
    req = req.header(
        "accept",
        hdr("accept").unwrap_or_else(|| "application/json, text/event-stream".into()),
    );
    if let Some(session) = hdr("mcp-session-id") {
        req = req.header("mcp-session-id", session);
    }
    for (n, value) in transport_headers(headers) {
        req = req.header(n, value);
    }
    for (k, v) in upstream_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if server.builtin {
        req = req.header("X-Agent-Name", name);
        req = req.header("X-Api-Key", presented(headers).unwrap_or_default());
    }
    req.body(body)
}

/// Google answered a relayed Google Workspace MCP call with an HTTP error.
/// The agent reads Google's own words, never the relay's stock sentence. A
/// 401 or 403 is also recorded on the grant the bearer came from
/// (`last_mcp_refusal`). A 403 is answered at once and flags nothing: it may
/// be one file or one quota. A 401 drops the cached token and asks the door
/// again: a fresh token's answer is relayed like any other unless it is a
/// refusal too, and a 401 that persists is recorded as flagging the grant
/// for a reconnect (`last_mcp_refusal.flagged` — never `reconnect_reason`,
/// which is the token endpoint's word about the OAuth client, and that
/// refresh just succeeded). `Ok` is the answer to relay; `Err` the reply,
/// already recorded. The bearer is never logged or quoted.
#[allow(clippy::too_many_arguments)]
async fn google_refused(
    state: &AppState,
    sb: &talaria_secretbox::SecretBox,
    subject: &AgentSubject,
    g: &GoogleCall,
    first: reqwest::Response,
    rpc: Option<&Value>,
    call: &Option<CallLog>,
    resend: impl FnOnce(String) -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, Response> {
    use talaria_api_facades::google::agent::{Purpose, Vend, vend_for_caller};
    use talaria_api_facades::google::connections::{
        McpRefusal, forget_access_token, record_mcp_refusal,
    };
    let tool = (rpc.and_then(|r| r.get("method")).and_then(Value::as_str) == Some("tools/call"))
        .then(|| called_tool(rpc));
    let read = |status: u16, body: &str| McpRefusal {
        status,
        text: refusal_text(status, body),
        tool: tool.clone(),
    };
    let answer = |refusal: &McpRefusal, flagged: bool| -> Response {
        let (reply, sentence) = google_refused_reply(
            rpc,
            &g.product,
            refusal.status,
            refusal.text.as_deref(),
            flagged,
        );
        note(
            call,
            Outcome::UpstreamError,
            refusal.status,
            Some(&sentence),
        );
        (StatusCode::OK, Json(reply)).into_response()
    };
    let record = |refusal: McpRefusal, flag: bool| async move {
        let now = talaria_agent_auth::now_ms();
        if let Err(e) = record_mcp_refusal(&state.pg, &g.grant, &refusal, flag, now).await {
            tracing::warn!("[mcp/google] recording Google's refusal failed: {e}");
        }
        refusal
    };
    let status = first.status().as_u16();
    let body = first.text().await.unwrap_or_default();
    talaria_error::log_upstream_error(&format!("mcp-gw:google-{}", g.product.id), status, &body);
    let refusal = read(status, &body);
    // Google's first refusal of the stored token: answered now, unless it
    // is a 401 — the token's own — which earns one retry on a fresh token.
    if let GoogleErrorStep::Answer { record: keep, flag } = first_google_error(status) {
        let refusal = if keep {
            record(refusal, flag).await
        } else {
            refusal
        };
        return Err(answer(&refusal, flag));
    }
    if let Err(e) = forget_access_token(&state.pg, &g.grant).await {
        tracing::warn!("[mcp/google] dropping the cached token failed: {e}");
    }
    let now = talaria_agent_auth::now_ms();
    let fresh = match vend_for_caller(&state.pg, sb, subject, Purpose::HostedMcp, now).await {
        Ok(Vend::Token(t)) => Some(t.token),
        // The door has nothing for this principal now — the refresh itself
        // was refused (and recorded where it belongs, in Google's words) or
        // the grant went.
        _ => None,
    };
    let second = match fresh {
        Some(token) => match resend(token).send().await {
            Ok(r) => Some(r),
            Err(e) => {
                talaria_error::log_upstream_error(
                    &format!("mcp-gw:google-{}", g.product.id),
                    "unreachable",
                    &e.to_string(),
                );
                None
            }
        },
        None => None,
    };
    let Some(second) = second else {
        let (keep, flag) = NO_FRESH_TOKEN;
        let refusal = if keep {
            record(refusal, flag).await
        } else {
            refusal
        };
        return Err(answer(&refusal, flag));
    };
    let status = second.status().as_u16();
    let Some((keep, flag)) = retried_google_error(status) else {
        return Ok(second);
    };
    let body = second.text().await.unwrap_or_default();
    talaria_error::log_upstream_error(&format!("mcp-gw:google-{}", g.product.id), status, &body);
    let refusal = read(status, &body);
    let refusal = if keep {
        record(refusal, flag).await
    } else {
        refusal
    };
    Err(answer(&refusal, flag))
}

/// What the relay does with Google's first HTTP error on a Google Workspace
/// MCP call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoogleErrorStep {
    /// Drop the cached token, vend a fresh one and send once more.
    Retry,
    /// Answer the agent in Google's words; `record` keeps the refusal on the
    /// grant, `flag` marks it as flagging the grant for a reconnect.
    Answer { record: bool, flag: bool },
}

/// Google's first refusal: a 401 is the token's, and earns one retry on a
/// fresh token; a 403 is recorded and never flags (one file, one quota);
/// anything else (429, 4xx, 5xx) is only quoted.
fn first_google_error(status: u16) -> GoogleErrorStep {
    match status {
        401 => GoogleErrorStep::Retry,
        403 => GoogleErrorStep::Answer {
            record: true,
            flag: false,
        },
        _ => GoogleErrorStep::Answer {
            record: false,
            flag: false,
        },
    }
}

/// A 401 with no fresh token to retry on (the door refused, or the resend
/// never got an answer): the first refusal is recorded, unflagged — the
/// door's own refusal already recorded what it learned.
const NO_FRESH_TOKEN: (bool, bool) = (true, false);

/// The retried call's answer: None relays it (no refusal); otherwise
/// `(record, flag)` — a 401 a fresh token did not cure flags the grant for a
/// reconnect; a 403 is recorded only; anything else is only quoted.
fn retried_google_error(status: u16) -> Option<(bool, bool)> {
    match status {
        s if s < 400 => None,
        401 => Some((true, true)),
        403 => Some((true, false)),
        _ => Some((false, false)),
    }
}

/// GET — the streamable-HTTP notification stream (server → client): plain
/// relay, same gates as POST.
pub async fn get(
    State(state): State<AppState>,
    Path(server_name): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let caller = require_agent(&state.pg, &headers).await?;
    // Same rule as POST: the caller carries the proof, the string does not.
    let subject = AgentSubject::Caller(caller);
    let sb = secretbox_or_500(&state, "[mcp/gw] secretbox unavailable").await?;
    let access = match effective_mcp_for(&state.pg, &sb, &subject, &server_name).await {
        Ok(a) => a,
        Err(e) => return Ok(internal("[mcp/gw] effective resolution failed", e)),
    };
    let mut eff = match access {
        McpAccess::Allowed(eff) => eff,
        McpAccess::Denied => {
            return Ok(house_error(
                StatusCode::FORBIDDEN,
                "no access to this MCP server",
            ));
        }
        // A not-connected server has no upstream session to stream from; 405
        // is the streamable-HTTP "no notification stream", which clients take
        // in stride (the POST side carries the sentence).
        McpAccess::NotConnected(_) => {
            return Ok((StatusCode::METHOD_NOT_ALLOWED, Body::empty()).into_response());
        }
    };
    // The notification stream of an in-house session, once the server is
    // connected: over, like the POST side.
    if presented_in_house_session(&headers).is_some() {
        return Ok((StatusCode::NOT_FOUND, Body::empty()).into_response());
    }
    // Google's Workspace MCP servers are stateless and offer no stream
    // (their GET answers 405): declined here, with no token sent. A row
    // naming one outside the pack is refused, as on POST.
    if eff.google.is_some() {
        return Ok((StatusCode::METHOD_NOT_ALLOWED, Body::empty()).into_response());
    }
    if unpacked_google_row(&eff.server) {
        return Ok(house_error(
            StatusCode::FORBIDDEN,
            pack::UNPACKED_ROW_REFUSAL,
        ));
    }
    // App servers have no notification stream — decline politely.
    if eff.server.app_slug.is_some() {
        return Ok((StatusCode::METHOD_NOT_ALLOWED, Body::empty()).into_response());
    }
    // A stdio package has no notification stream either; an oci-http one
    // relays to its container's resolved URL.
    if let Some(spec) = eff
        .server
        .package
        .as_ref()
        .and_then(talaria_api_facades::mcp::pkg::PkgSpec::of)
    {
        if spec.transport == "http" {
            let url = match talaria_api_facades::mcp::pkg::ensure_http(
                &state.pg,
                &sb,
                &eff.server,
                &spec,
            )
            .await
            {
                Ok(u) => u,
                Err(e) => return Ok(house_error(StatusCode::BAD_GATEWAY, &e)),
            };
            eff.server = talaria_api_facades::mcp::registry::McpServer {
                url,
                ..eff.server.clone()
            };
        } else {
            return Ok((StatusCode::METHOD_NOT_ALLOWED, Body::empty()).into_response());
        }
    }
    // Same heal as POST: the builtin child may not be up when the client
    // opens its notification stream.
    if eff.server.builtin {
        talaria_api_facades::mcp::service::await_mcp_service(8_000).await;
    }

    // Same rule as POST: validate a non-builtin upstream URL before the hop;
    // the response is a live SSE relay, so the fetch itself stays raw.
    if !eff.server.builtin
        && eff.server.package.is_none()
        && talaria_safe_fetch::assert_fetchable_url(&eff.server.url)
            .await
            .is_err()
    {
        return Ok(house_error(
            StatusCode::BAD_GATEWAY,
            "upstream URL refused (not a reachable external address)",
        ));
    }
    let hdr = |name: &'static str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let mut req = relay_http(&eff.server).get(&eff.server.url);
    req = req.header(
        "accept",
        hdr("accept").unwrap_or_else(|| "text/event-stream".into()),
    );
    if let Some(session) = hdr("mcp-session-id") {
        // Same session gate as POST; a stream has no JSON-RPC envelope to
        // answer in, so the refusal is the HTTP one.
        if presented_session_verdict(&state, &server_name, &session, subject_model(&subject)).await
            == SessionVerdict::Foreign
        {
            return Ok(house_error(StatusCode::FORBIDDEN, SESSION_FOREIGN));
        }
        req = req.header("mcp-session-id", session);
    }
    for (name, value) in transport_headers(&headers) {
        req = req.header(name, value);
    }
    for (k, v) in &eff.upstream_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if eff.server.builtin {
        req = req.header("X-Agent-Name", subject_model(&subject));
        req = req.header("X-Api-Key", presented(&headers).unwrap_or_default());
    }
    let upstream = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            talaria_error::log_upstream_error(
                &format!("mcp-gw-get:{server_name}"),
                "unreachable",
                &e.to_string(),
            );
            return Ok(house_error(StatusCode::BAD_GATEWAY, "upstream unreachable"));
        }
    };
    // A failed notification-stream hop relays the same way as POST: fixed
    // sentence, verbatim to the log. Only a live 200 SSE stream passes; a
    // redirect is a hop this gateway does not make.
    let status = upstream.status().as_u16();
    if (300..400).contains(&status) {
        tracing::warn!(
            "[mcp-gw-get:{server_name}] upstream answered {status} with a redirect; refused"
        );
        return Ok(house_error(StatusCode::BAD_GATEWAY, REDIRECT_REFUSED));
    }
    if !(200..300).contains(&status) {
        let text = upstream.text().await.unwrap_or_default();
        if is_answered_probe(&headers, status) {
            // Hermes' preflight, answered the way the transport says it must
            // be: expected on every connect, so it is not an upstream error.
            tracing::debug!(
                "[mcp-gw-get:{server_name}] the agent's preflight probe: upstream answered {status}"
            );
        } else {
            talaria_error::log_upstream_error(&format!("mcp-gw-get:{server_name}"), status, &text);
        }
        return Ok(house_error(
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
            &upstream_error_message(status),
        ));
    }
    let ct = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/event-stream")
        .to_string();
    Ok(Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
        .header(header::CONTENT_TYPE, ct)
        .body(Body::from_stream(upstream.bytes_stream()))
        .unwrap_or_else(|e| internal("[fleet] response build failed", e)))
}

/// HERMES' PREFLIGHT, ANSWERED AS EXPECTED. Before every connect to an HTTP
/// server, Hermes v0.22.4 probes its URL (`_preflight_content_type` in
/// tools/mcp_tool_transport.py) so a URL that is a web page fails fast
/// instead of hanging the SDK: a HEAD — which reaches this handler as a GET —
/// then a GET if that answered 405 or 501, with the server's configured
/// headers and httpx's default `Accept: */*`, and no session. That is no
/// notification stream: a streamable-HTTP server answers it 406 (the SDK's
/// "Client must accept text/event-stream") or 405 (no stream offered at
/// all), and Hermes takes either and goes on to `initialize`. Only that pair
/// of answers, to a request of exactly that shape — no `mcp-session-id`, an
/// Accept without `text/event-stream` — is the probe. A real stream request
/// names both, so its every failure, like any other status to the probe, is
/// still an upstream error.
/// A request with no Accept at all is not it: the relay asks the upstream for
/// `text/event-stream` on its behalf.
fn is_answered_probe(headers: &HeaderMap, status: u16) -> bool {
    let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    matches!(status, 405 | 406)
        && !headers.contains_key("mcp-session-id")
        && !accept.to_ascii_lowercase().contains("text/event-stream")
}

/// The streamable-HTTP transport's request headers besides the session id
/// (which passes the session gate first), relayed upstream as the agent sent
/// them: the revision its `initialize` negotiated, which a stateful upstream
/// checks on every later request (and refuses when it names one it does not
/// speak), and, on a resumed notification stream, the last event the client
/// saw, so an upstream that numbers its events replays what it missed.
const TRANSPORT_HEADERS: &[&str] = &["mcp-protocol-version", "last-event-id"];

fn transport_headers(headers: &HeaderMap) -> Vec<(&'static str, String)> {
    TRANSPORT_HEADERS
        .iter()
        .filter_map(|name| {
            let value = headers.get(*name)?.to_str().ok()?;
            Some((*name, value.to_string()))
        })
        .collect()
}

/// The sentence a redirecting upstream earns. Neither relay client follows
/// one; the first-party client would, but the builtin toolkit and a package
/// container never answer with one.
const REDIRECT_REFUSED: &str =
    "upstream answered with a redirect, which the gateway does not follow";

/// The client a relay hop goes out on: the first-party client for this
/// process's own builtin toolkit and a package server's container (loopback
/// and container DNS, which the guard refuses), the guarded relay client —
/// no redirects, connect-time address checks — for every registered URL.
fn relay_http(server: &McpServer) -> reqwest::Client {
    if server.builtin || server.package.is_some() {
        talaria_api_facades::gateway::provider::http()
    } else {
        talaria_safe_fetch::relay_client()
    }
}

/// `call` is the tools/call's record, when this is one: a failed hop writes it
/// here, and a 2xx answer carries it inside the streamed body, which writes it
/// when the stream ends — the relay itself still never buffers.
async fn relay(
    upstream: reqwest::Response,
    rpc: Option<&Value>,
    tools: Option<&[String]>,
    held: &[String],
    server_name: &str,
    call: Option<CallLog>,
    relist: bool,
) -> Response {
    let status = upstream.status().as_u16();
    // A redirect is not followed and not relayed: the Location is a hop the
    // guard never validated, and the body of a 3xx is nothing to a model.
    if (300..400).contains(&status) {
        tracing::warn!(
            "[mcp-gw:{server_name}] upstream answered {status} with a redirect; refused"
        );
        if let Some(c) = &call {
            c.finish(Outcome::UpstreamError, Some(502), Some(REDIRECT_REFUSED));
        }
        return house_error(StatusCode::BAD_GATEWAY, REDIRECT_REFUSED);
    }
    // HTTP-level failures never relay verbatim: their bodies are written by
    // whatever proxy or server answered, not by the MCP protocol. One check
    // here covers every relay below (tools/list filter, its fallback, the
    // final stream). JSON-RPC errors ride 200s and pass untouched — tool
    // results, including tool FAILURES, are the protocol the agent speaks.
    if !(200..300).contains(&status) {
        let text = upstream.text().await.unwrap_or_default();
        talaria_error::log_upstream_error(&format!("mcp-gw:{server_name}"), status, &text);
        let sentence = upstream_error_message(status);
        if let Some(c) = &call {
            c.finish(Outcome::UpstreamError, Some(status), Some(&sentence));
        }
        return house_error(
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
            &sentence,
        );
    }
    let content_type = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let session = upstream
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
        .header(header::CONTENT_TYPE, &content_type);
    if let Some(session) = &session {
        builder = builder.header("mcp-session-id", session);
    }

    let is_list = rpc
        .map(|r| r.get("method"))
        .and_then(|m| m.and_then(Value::as_str))
        == Some("tools/list");
    // The relist notice rides ahead of the list itself (the tool-list notice).
    if is_list && relist {
        let text = upstream.text().await.unwrap_or_default();
        let text = match tools {
            Some(allowed) => filter_bodies(&text, allowed, held, &content_type),
            None => text,
        };
        if let Some(out) = with_list_changed_first(&text, &content_type) {
            tracing::info!(
                "[mcp/gw:{server_name}] this tools/list answer carries tools/list_changed ahead of the list"
            );
            let mut builder = Response::builder()
                .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
                .header(header::CONTENT_TYPE, "text/event-stream");
            if let Some(session) = &session {
                builder = builder.header("mcp-session-id", session);
            }
            return builder
                .body(Body::from(out))
                .unwrap_or_else(|e| internal("[fleet] response build failed", e));
        }
        return builder
            .body(Body::from(text))
            .unwrap_or_else(|e| internal("[fleet] response build failed", e));
    }
    // The list filter: rewrite result.tools inside JSON or SSE-framed
    // bodies. Everything else streams back verbatim.
    if is_list && let Some(allowed) = tools {
        let text = upstream.text().await.unwrap_or_default();
        let out = filter_bodies(&text, allowed, held, &content_type);
        return builder
            .body(Body::from(out))
            .unwrap_or_else(|e| internal("[fleet] response build failed", e));
    }
    let body = match call {
        Some(c) => Body::from_stream(TappedStream::new(
            upstream.bytes_stream(),
            c,
            status,
            &content_type,
        )),
        None => Body::from_stream(upstream.bytes_stream()),
    };
    builder
        .body(body)
        .unwrap_or_else(|e| internal("[fleet] response build failed", e))
}

/// An answer re-framed as SSE with `notifications/tools/list_changed` as its
/// first event: an SSE body keeps its own events after it, a JSON body
/// becomes one event (re-serialized onto one line, as a `data:` line must
/// be). `None` for a JSON body that does not parse — it passes as it came.
fn with_list_changed_first(text: &str, content_type: &str) -> Option<String> {
    let notice = json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" });
    let first = format!("event: message\ndata: {notice}\n\n");
    if content_type.contains("text/event-stream") {
        return Some(format!("{first}{text}"));
    }
    let msg: Value = serde_json::from_str(text.trim()).ok()?;
    Some(format!("{first}event: message\ndata: {msg}\n\n"))
}

/// The tools/list filter over JSON or SSE-framed text. An SSE body is read
/// event by event (events end at a blank line): the event's `data:` lines
/// are joined with newlines as the SSE spec reads them — a server may split
/// one JSON message over several — parsed, filtered, and re-serialized as
/// one `data: ${JSON.stringify(...)}` line in place of the originals, the
/// event's other lines kept; an event whose data does not parse passes
/// through untouched. A non-SSE body is parsed whole — or passed verbatim
/// when it isn't parseable either. A tool named in `held` (a Google
/// Workspace MCP tool the pack holds for a person) keeps its place with
/// the hold said ahead of its description and no `outputSchema`.
fn filter_bodies(text: &str, allowed: &[String], held: &[String], content_type: &str) -> String {
    let filter_msg = |msg: &mut Value| {
        if let Some(tools) = msg
            .pointer_mut("/result/tools")
            .and_then(Value::as_array_mut)
        {
            tools.retain(|t| {
                t.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| allowed.iter().any(|a| a == n))
            });
            for t in tools.iter_mut() {
                let is_held = t
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| held.iter().any(|h| h == n));
                if is_held && let Some(obj) = t.as_object_mut() {
                    obj.remove("outputSchema");
                    let theirs = obj
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    obj.insert(
                        "description".into(),
                        Value::String(
                            format!("{} {theirs}", pack::HELD_TOOL_NOTE)
                                .trim()
                                .to_string(),
                        ),
                    );
                }
            }
        }
    };
    if content_type.contains("text/event-stream") {
        return text
            .split("\n\n")
            .map(|event| filter_sse_event(event, &filter_msg))
            .collect::<Vec<_>>()
            .join("\n\n");
    }
    match parse_mcp_response(text) {
        Some(mut msg) => {
            filter_msg(&mut msg);
            serde_json::to_string(&msg).unwrap_or_else(|_| text.to_string())
        }
        None => text.to_string(),
    }
}

/// One SSE event's lines with its `data:` lines joined, parsed and filtered;
/// the event verbatim when they do not parse as one JSON message.
fn filter_sse_event(event: &str, filter_msg: &dyn Fn(&mut Value)) -> String {
    let lines: Vec<&str> = event.split('\n').collect();
    let data: Vec<&str> = lines
        .iter()
        .filter_map(|l| l.strip_prefix("data:"))
        .map(|d| d.strip_prefix(' ').unwrap_or(d))
        .collect();
    if data.is_empty() {
        return event.to_string();
    }
    let Ok(mut msg) = serde_json::from_str::<Value>(data.join("\n").trim()) else {
        return event.to_string();
    };
    filter_msg(&mut msg);
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut written = false;
    for line in lines {
        if line.starts_with("data:") {
            if !written {
                out.push(format!("data: {msg}"));
                written = true;
            }
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (name, value) in pairs {
            h.insert(*name, value.parse().unwrap());
        }
        h
    }

    /// Hermes' preflight is the one shape whose 405 or 406 is quiet: its
    /// configured headers, httpx's `Accept: */*`, no session. A real stream
    /// request, a request with no Accept, and every other status to the probe
    /// are still upstream errors.
    #[test]
    fn only_the_preflight_answered_405_or_406_is_quiet() {
        let probe = request(&[
            ("accept", "*/*"),
            ("x-agent-name", "ada-ops"),
            ("x-api-key", "tak_x"),
        ]);
        assert!(is_answered_probe(&probe, 406));
        assert!(is_answered_probe(&probe, 405));
        for status in [400, 401, 403, 404, 500, 502, 503] {
            assert!(!is_answered_probe(&probe, status), "{status}");
        }
        // The notification stream the SDK opens after `initialize`.
        let stream = request(&[("accept", "text/event-stream"), ("mcp-session-id", "s-1")]);
        assert!(!is_answered_probe(&stream, 405));
        assert!(!is_answered_probe(&stream, 406));
        // Either half of the stream's shape is enough to make it real.
        assert!(!is_answered_probe(
            &request(&[("accept", "*/*"), ("mcp-session-id", "s-1")]),
            406
        ));
        assert!(!is_answered_probe(
            &request(&[("accept", "Text/Event-Stream")]),
            405
        ));
        assert!(!is_answered_probe(
            &request(&[("accept", "application/json, text/event-stream")]),
            406
        ));
        // No Accept at all: the relay asked the upstream for the stream.
        assert!(!is_answered_probe(&request(&[]), 405));
    }

    /// The diagnostic serde's own error produces for these bytes — the
    /// window, the offset recovery, and the hex/ASCII rendering.
    fn diagnostic(body: &[u8]) -> String {
        let err = serde_json::from_slice::<Value>(body).expect_err("test bodies do not parse");
        parse_diagnostic(body, &err)
    }

    async fn body_of(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("test responses have a body");
        serde_json::from_slice(&bytes).expect("test responses are JSON")
    }

    async fn jsonrpc_of(resp: Response) -> Value {
        let v = body_of(resp).await;
        assert_eq!(
            v.get("jsonrpc"),
            Some(&json!("2.0")),
            "the answer is a JSON-RPC 2.0 envelope"
        );
        v
    }

    /// A Google Workspace MCP pack row whose cached catalog is Google's
    /// Calendar `tools/list`, as captured with no credential on 2026-11-17
    /// (talaria-google-mcp's fixtures), with each tool's scopes from its
    /// protected-resource document.
    fn calendar_pack() -> (McpServer, GoogleCall) {
        google_pack(
            "calendar",
            "calendarmcp.googleapis.com",
            include_str!("../../../talaria-google-mcp/fixtures/tools-list/calendarmcp.json"),
        )
    }

    /// The same for Gmail's captured catalog.
    fn gmail_pack() -> (McpServer, GoogleCall) {
        google_pack(
            "gmail",
            "gmailmcp.googleapis.com",
            include_str!("../../../talaria-google-mcp/fixtures/tools-list/gmailmcp.json"),
        )
    }

    fn google_pack(product: &str, host: &str, tools_list: &str) -> (McpServer, GoogleCall) {
        let listed =
            talaria_api_facades::google::mcp::catalog::read_tools_list(200, tools_list).unwrap();
        let docs: Value = serde_json::from_str(include_str!(
            "../../../talaria-google-mcp/fixtures/protected-resource.json"
        ))
        .unwrap();
        let tools: Vec<Value> = listed
            .into_iter()
            .map(|mut t| {
                let name = t["name"].as_str().unwrap().to_string();
                let doc = &docs["documents"]
                    [format!("{host}/.well-known/oauth-protected-resource/{name}")];
                t["requiredScopesAnyOf"] = doc["scopes_supported"].clone();
                t
            })
            .collect();
        let mut server =
            not_connected(talaria_api_facades::mcp::not_connected::ConnectScope::GoogleOwner)
                .server;
        server.name = format!("google-{product}");
        server.auth_mode = "google".into();
        server.oauth_enabled = false;
        server.tools = Value::Array(tools);
        let g = GoogleCall {
            product: pack::product(product).unwrap(),
            grant: talaria_api_facades::google::connections::GrantRow::User("u1".into()),
            principal: talaria_api_facades::google::agent::PrincipalKind::Owner,
            // The personal connect's grant (WORKSPACE_SCOPES).
            scope: Some(talaria_api_facades::google::oauth::WORKSPACE_SCOPES.join(" ")),
            flagged: false,
            overrides: Vec::new(),
        };
        (server, g)
    }

    fn call(tool: &str, args: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": tool, "arguments": args } })
    }

    /// The pack's gate on Google's live Calendar catalog: reads run, every
    /// write passes the gate to the HOLD branch (never to the relay), a tool
    /// the catalog does not list is refused, a secret handle is refused even
    /// in a held call, a missing scope is named before Google is asked, and
    /// every other method passes to the relay.
    #[test]
    fn the_google_gate_runs_reads_holds_writes_and_refuses_the_rest() {
        use super::super::mcp_gw_google_hold::held_tool;
        let (server, g) = calendar_pack();
        for read in ["list_events", "get_event", "search_events", "suggest_time"] {
            let rpc = call(read, json!({}));
            assert!(google_refusal(Some(&rpc), &server, &g).is_none(), "{read}");
            assert_eq!(held_tool(Some(&rpc), &server, &g), None, "{read} runs");
        }
        for write in [
            "create_event",
            "update_event",
            "delete_event",
            "respond_to_event",
        ] {
            let rpc = call(write, json!({ "summary": "x" }));
            assert!(google_refusal(Some(&rpc), &server, &g).is_none(), "{write}");
            assert_eq!(
                held_tool(Some(&rpc), &server, &g).as_deref(),
                Some(write),
                "{write} is held, never relayed"
            );
        }
        // A tool Google's catalog does not list is refused, never held.
        let (code, outcome, sentence) =
            google_refusal(Some(&call("brand_new_tool", json!({}))), &server, &g).unwrap();
        assert_eq!((code, outcome), (-32602, Outcome::Denied));
        assert!(sentence.contains("did not list"), "{sentence}");
        assert!(
            sentence.contains("Nothing was sent to Google's Workspace MCP servers."),
            "{sentence}"
        );
        // A secret handle in a held call is refused, never queued.
        let (_, outcome, sentence) = google_refusal(
            Some(&call(
                "create_event",
                json!({ "description": "«secret:deploy.token»" }),
            )),
            &server,
            &g,
        )
        .unwrap();
        assert_eq!(outcome, Outcome::Denied);
        assert_eq!(sentence, pack::SECRET_HANDLE_REFUSAL);
        // An admin's DENY refuses with its own sentence; an admin's ALLOW
        // takes a write out of the hold and to the relay.
        let ruled = GoogleCall {
            overrides: vec![
                ("delete_event".into(), policy::Policy::Deny),
                ("create_event".into(), policy::Policy::Allow),
                ("list_events".into(), policy::Policy::Hold),
            ],
            ..g.clone()
        };
        let (_, outcome, sentence) =
            google_refusal(Some(&call("delete_event", json!({}))), &server, &ruled).unwrap();
        assert_eq!(outcome, Outcome::Denied);
        assert!(
            sentence.contains("turned off for agents here by an admin"),
            "{sentence}"
        );
        let create = call("create_event", json!({}));
        assert!(google_refusal(Some(&create), &server, &ruled).is_none());
        assert_eq!(held_tool(Some(&create), &server, &ruled), None);
        let list = call("list_events", json!({}));
        assert_eq!(
            held_tool(Some(&list), &server, &ruled).as_deref(),
            Some("list_events")
        );
        // A secret handle never goes to Google, even in a read.
        let (code, outcome, sentence) = google_refusal(
            Some(&call(
                "search_events",
                json!({ "query": "«secret:deploy.token»" }),
            )),
            &server,
            &g,
        )
        .unwrap();
        assert_eq!((code, outcome), (-32602, Outcome::Denied));
        assert_eq!(sentence, pack::SECRET_HANDLE_REFUSAL);
        // calendar.events does not cover list_calendars (Google's document),
        // and the personal connect does not ask for a scope that does.
        let (code, outcome, sentence) =
            google_refusal(Some(&call("list_calendars", json!({}))), &server, &g).unwrap();
        assert_eq!(
            (code, outcome),
            (
                talaria_api_facades::mcp::not_connected::NOT_CONNECTED_CODE,
                Outcome::NotConnected
            )
        );
        assert!(
            sentence.contains("reconnecting would not help"),
            "{sentence}"
        );
        // The org account's grant (full calendar) runs it.
        let org = GoogleCall {
            grant: talaria_api_facades::google::connections::GrantRow::Org,
            principal: talaria_api_facades::google::agent::PrincipalKind::Org,
            scope: Some(talaria_api_facades::google::oauth::ORG_CONNECT_SCOPES.join(" ")),
            ..g.clone()
        };
        assert!(google_refusal(Some(&call("list_calendars", json!({}))), &server, &org).is_none());
        // Protocol and listing pass to the relay.
        for method in ["initialize", "tools/list", "ping"] {
            let rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": method });
            assert!(
                google_refusal(Some(&rpc), &server, &g).is_none(),
                "{method}"
            );
        }
        assert!(google_refusal(None, &server, &g).is_none());
    }

    /// The deny list's floor by argument, on Google's live Gmail catalog: a
    /// label tool asked to apply or remove TRASH or SPAM is refused at the
    /// gate — held by default, allowed by an admin's override, or not — so
    /// no hold is queued, no unlock is read and nothing reaches the relay.
    /// The same tools with any other label pass to the hold (or the relay,
    /// under an allow).
    #[test]
    fn a_label_call_naming_trash_or_spam_is_refused_whatever_its_policy() {
        use super::super::mcp_gw_google_hold::held_tool;
        let (server, g) = gmail_pack();
        let org = GoogleCall {
            grant: talaria_api_facades::google::connections::GrantRow::Org,
            principal: talaria_api_facades::google::agent::PrincipalKind::Org,
            scope: Some(talaria_api_facades::google::oauth::ORG_CONNECT_SCOPES.join(" ")),
            ..g.clone()
        };
        // An admin's ALLOW on every label tool (the org account's call, where
        // an allow applies) and an owner's call where they are held.
        let allowed = GoogleCall {
            overrides: [
                "label_thread",
                "unlabel_thread",
                "label_message",
                "unlabel_message",
                "update_message_labels",
            ]
            .iter()
            .map(|t| (t.to_string(), policy::Policy::Allow))
            .collect(),
            ..org.clone()
        };
        let forbidden = [
            (
                "unlabel_thread",
                json!({ "threadId": "t1", "labelIds": ["TRASH"] }),
            ),
            (
                "unlabel_message",
                json!({ "messageId": "m1", "labelIds": ["TRASH"] }),
            ),
            (
                "label_thread",
                json!({ "threadId": "t1", "labelIds": ["SPAM"] }),
            ),
            (
                "label_message",
                json!({ "messageId": "m1", "labelIds": ["UNREAD", "TRASH"] }),
            ),
            (
                "update_message_labels",
                json!({ "messageId": "m1", "addLabelIds": ["spam"] }),
            ),
            (
                "update_message_labels",
                json!({ "messageId": "m1", "removeLabelIds": ["TRASH"] }),
            ),
        ];
        for who in [&g, &org, &allowed] {
            for (tool, args) in &forbidden {
                let rpc = call(tool, args.clone());
                let (code, outcome, sentence) = google_refusal(Some(&rpc), &server, who)
                    .unwrap_or_else(|| panic!("{tool} {args} passed the gate"));
                assert_eq!((code, outcome), (-32602, Outcome::Denied), "{tool}");
                assert!(
                    sentence
                        .contains("never lets an agent move mail to or out of the trash or spam"),
                    "{sentence}"
                );
                assert!(
                    sentence.ends_with("Nothing was sent to Google's Workspace MCP servers."),
                    "{sentence}"
                );
            }
        }
        // Any other label: held for a person by default, relayed under the
        // admin's allow.
        for (tool, args) in [
            (
                "unlabel_thread",
                json!({ "threadId": "t1", "labelIds": ["UNREAD"] }),
            ),
            (
                "label_message",
                json!({ "messageId": "m1", "labelIds": ["STARRED", "Label_7"] }),
            ),
            (
                "update_message_labels",
                json!({ "messageId": "m1", "removeLabelIds": ["INBOX"] }),
            ),
        ] {
            let rpc = call(tool, args.clone());
            for who in [&g, &org] {
                assert!(google_refusal(Some(&rpc), &server, who).is_none(), "{tool}");
                assert_eq!(held_tool(Some(&rpc), &server, who).as_deref(), Some(tool));
            }
            assert!(
                google_refusal(Some(&rpc), &server, &allowed).is_none(),
                "{tool}"
            );
            assert_eq!(
                held_tool(Some(&rpc), &server, &allowed),
                None,
                "{tool} relays"
            );
        }
    }

    /// The agent's listing of Google's live Calendar catalog: the reads as
    /// Google wrote them, every held write with the hold said first and no
    /// `outputSchema` (its call answers with an approval id), and a denied
    /// tool gone — JSON and SSE-framed alike.
    #[test]
    fn a_held_tool_is_listed_with_the_hold_said_and_no_output_schema() {
        let (server, g) = calendar_pack();
        let ruled = GoogleCall {
            overrides: vec![("delete_event".into(), policy::Policy::Deny)],
            ..g
        };
        let listed = policy::listed_tools("calendar", &server.tools, &ruled.overrides);
        let held = policy::held_tools("calendar", &server.tools, &ruled.overrides);
        assert!(!listed.contains(&"delete_event".to_string()));
        let google =
            include_str!("../../../talaria-google-mcp/fixtures/tools-list/calendarmcp.json");
        for (body, ctype) in [
            (google.to_string(), "application/json"),
            (
                format!("event: message\ndata: {}\n\n", google.trim()),
                "text/event-stream",
            ),
        ] {
            let out = filter_bodies(&body, &listed, &held, ctype);
            let msg = parse_mcp_response(&out).expect("a JSON-RPC answer");
            let tools = msg["result"]["tools"].as_array().unwrap();
            let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
            assert!(!names.contains(&"delete_event"), "{ctype}");
            for t in tools {
                let name = t["name"].as_str().unwrap();
                let description = t["description"].as_str().unwrap_or("");
                if held.iter().any(|h| h == name) {
                    assert!(description.starts_with(pack::HELD_TOOL_NOTE), "{name}");
                    assert!(t.get("outputSchema").is_none(), "{name}");
                    assert!(t.get("inputSchema").is_some(), "{name}");
                } else {
                    assert!(!description.contains("Talaria holds"), "{name}");
                    assert!(
                        t.get("outputSchema").is_some(),
                        "{name}: a read keeps Google's"
                    );
                }
            }
            assert!(names.contains(&"create_event") && names.contains(&"list_events"));
        }
    }

    /// A pack row relays an allowlist of methods; everything else — a
    /// method Google adds later, resources, prompts, completion, logging, a
    /// batch, a JSON-RPC response — is answered here, saying nothing was
    /// sent, before the bearer is attached.
    #[tokio::test]
    async fn a_pack_row_relays_only_the_methods_the_pack_polices() {
        let gmail = pack::product("gmail").unwrap();
        for method in [
            "initialize",
            "ping",
            "tools/list",
            "tools/call",
            "notifications/initialized",
            "notifications/cancelled",
        ] {
            let rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": method });
            assert!(google_method_gate(Some(&rpc), &gmail).is_none(), "{method}");
        }
        assert!(google_method_gate(None, &gmail).is_none());
        // A request: -32601 over 200, recorded under its method.
        for method in [
            "tasks/list",
            "resources/list",
            "resources/read",
            "prompts/get",
            "completion/complete",
            "logging/setLevel",
            "sampling/createMessage",
            "Tools/list",
            "tools/list ",
            "tools.list",
            "notifications",
        ] {
            let rpc = json!({ "jsonrpc": "2.0", "id": 9, "method": method });
            let (resp, recorded, sentence) = google_method_gate(Some(&rpc), &gmail).expect(method);
            assert_eq!(resp.status(), StatusCode::OK, "{method}");
            assert_eq!(recorded.as_deref(), Some(method));
            assert!(
                sentence.contains("Nothing was sent to Google's Workspace MCP servers."),
                "{sentence}"
            );
            let body = body_of(resp).await;
            assert_eq!(body["id"], 9, "{method}");
            assert_eq!(body["error"]["code"], -32601, "{method}");
        }
        // What cannot take a reply: 400 with a null-id -32600, and no
        // method to record unless the message names one.
        for (rpc, names_method) in [
            (json!({ "jsonrpc": "2.0", "method": "tasks/list" }), true),
            (json!({ "jsonrpc": "2.0", "id": 3, "result": {} }), false),
            (
                json!({ "jsonrpc": "2.0", "id": 3, "error": { "code": -1, "message": "x" } }),
                false,
            ),
            (
                json!([{ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }]),
                false,
            ),
            (json!([]), false),
            (json!("tools/list"), false),
            (json!({ "jsonrpc": "2.0", "id": 4, "method": 7 }), false),
        ] {
            let (resp, recorded, sentence) =
                google_method_gate(Some(&rpc), &gmail).expect("refused");
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{rpc}");
            assert_eq!(recorded.is_some(), names_method, "{rpc}");
            assert!(
                sentence.contains("Nothing was sent to Google's Workspace MCP servers."),
                "{sentence}"
            );
            let body = body_of(resp).await;
            assert_eq!(body["id"], Value::Null, "{rpc}");
            assert_eq!(body["error"]["code"], -32600, "{rpc}");
        }
    }

    /// A row that is not the pack's but names one of Google's Workspace MCP
    /// servers, under any of Google's names, is relayed nothing; the pack's
    /// own rows and every other server pass.
    #[test]
    fn a_row_naming_googles_workspace_servers_outside_the_pack_is_refused() {
        let (pack_row, _) = calendar_pack();
        assert!(!unpacked_google_row(&McpServer {
            url: pack::endpoint(&pack::product("calendar").unwrap()),
            ..pack_row.clone()
        }));
        for url in [
            "https://gmailmcp.googleapis.com/mcp/v1",
            "https://gmailmcp.mtls.googleapis.com/mcp/v1",
            "https://gmailmcp.clients6.google.com/mcp/v1",
            "https://content-people.googleapis.com/mcp/v1",
        ] {
            for mode in ["org", "per-user"] {
                let row = McpServer {
                    name: "my-gmail".into(),
                    auth_mode: mode.into(),
                    url: url.into(),
                    ..pack_row.clone()
                };
                assert!(unpacked_google_row(&row), "{mode} {url}");
            }
        }
        for url in [
            "https://bigquery.googleapis.com/mcp",
            "https://mcp.notion.com/mcp",
        ] {
            let row = McpServer {
                name: "other".into(),
                auth_mode: "org".into(),
                url: url.into(),
                ..pack_row.clone()
            };
            assert!(!unpacked_google_row(&row), "{url}");
        }
    }

    /// Every HTTP error Google can answer a relayed call with, first and
    /// after the retry: only a 401 retries; only a 401 that a fresh token
    /// did not cure flags the grant; 401 and 403 are recorded; the rest are
    /// only quoted; a retried success is relayed.
    #[test]
    fn what_each_google_error_does_to_the_grant() {
        assert_eq!(first_google_error(401), GoogleErrorStep::Retry);
        assert_eq!(
            first_google_error(403),
            GoogleErrorStep::Answer {
                record: true,
                flag: false
            }
        );
        for other in [400, 404, 429, 500, 502, 503] {
            assert_eq!(
                first_google_error(other),
                GoogleErrorStep::Answer {
                    record: false,
                    flag: false
                },
                "{other}"
            );
        }
        assert_eq!(NO_FRESH_TOKEN, (true, false));
        for ok in [200, 202, 204, 302] {
            assert_eq!(retried_google_error(ok), None, "{ok}");
        }
        assert_eq!(retried_google_error(401), Some((true, true)));
        assert_eq!(retried_google_error(403), Some((true, false)));
        for other in [400, 404, 429, 500] {
            assert_eq!(retried_google_error(other), Some((false, false)), "{other}");
        }
    }

    #[test]
    fn googles_refusal_reaches_the_agent_in_googles_words() {
        let p = pack::product("gmail").unwrap();
        let words = "Request had invalid authentication credentials. Expected OAuth 2 access token, login cookie or other valid authentication credential. See https://developers.google.com/identity/sign-in/web/devconsole-project.";
        let (reply, sentence) = google_refused_reply(
            Some(&call("list_labels", json!({}))),
            &p,
            401,
            Some(words),
            true,
        );
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["result"]["isError"], true);
        assert_eq!(reply["result"]["content"][0]["text"], json!(sentence));
        assert!(
            sentence.contains(&format!("\u{ab}{words}\u{bb}")),
            "{sentence}"
        );
        assert!(sentence.contains("flagged for a reconnect"), "{sentence}");
        // Not a call: a JSON-RPC error, no flag sentence.
        let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        let (reply, sentence) = google_refused_reply(Some(&list), &p, 403, None, false);
        assert_eq!(reply["error"]["code"], -32000);
        assert_eq!(
            sentence,
            "Google's Gmail MCP server refused this (HTTP 403)."
        );
    }

    fn not_connected(scope: talaria_api_facades::mcp::not_connected::ConnectScope) -> NotConnected {
        NotConnected {
            scope,
            server: talaria_api_facades::mcp::registry::McpServer {
                id: "00000000-0000-0000-0000-000000000004".into(),
                name: "notion".into(),
                label: "Notion".into(),
                description: None,
                url: "https://mcp.notion.com/mcp".into(),
                headers_plain: serde_json::Map::new(),
                headers_sealed: None,
                timeout_secs: None,
                enabled: true,
                all_agents: false,
                auth_mode: "per-user".into(),
                tools: json!([{ "name": "search", "description": "Search pages" }]),
                tools_refreshed_ms: None,
                required_headers: json!([]),
                oauth_enabled: true,
                builtin: false,
                app_slug: None,
                created_by: None,
                created_ms: 0,
                package: None,
                env_enc: None,
                last_probe: None,
                app_off: None,
            },
            tools: None,
            detail: None,
        }
    }

    /// The binding rule: nothing recorded passes (an upstream can mint a
    /// session out of band), the agent's own session passes, anyone
    /// else's is refused — and the refusal is framed like the tool
    /// gate's, with the request's own id and never the owner's name.
    #[tokio::test]
    async fn a_session_belongs_to_the_agent_it_was_minted_for() {
        assert_eq!(session_verdict(None, "research"), SessionVerdict::Unknown);
        assert_eq!(
            session_verdict(Some("research"), "research"),
            SessionVerdict::Own
        );
        assert_eq!(
            session_verdict(Some("research"), "helpdesk"),
            SessionVerdict::Foreign
        );
        // Exact: a prefix or a case change is another agent.
        assert_eq!(
            session_verdict(Some("research"), "research-2"),
            SessionVerdict::Foreign
        );
        assert_eq!(
            session_verdict(Some("Research"), "research"),
            SessionVerdict::Foreign
        );
        assert_eq!(
            session_key("linear", "abc123"),
            "talaria:mcp-session:v1:linear:abc123"
        );

        let rpc = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": "search", "arguments": {} } });
        let v = jsonrpc_of(foreign_session_response(Some(&rpc))).await;
        assert_eq!(v["id"], 7);
        assert_eq!(v["error"]["code"], -32602);
        assert_eq!(v["error"]["message"], SESSION_FOREIGN);
        assert!(!v.to_string().contains("research"));
        let v = jsonrpc_of(foreign_session_response(None)).await;
        assert_eq!(v["id"], Value::Null);

        assert!(is_initialize(Some(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" })
        )));
        assert!(!is_initialize(Some(&rpc)));
        assert!(!is_initialize(None));
    }

    #[tokio::test]
    async fn a_not_connected_call_is_framed_like_the_gate_with_the_connect_sentence() {
        use talaria_api_facades::mcp::not_connected::{ConnectScope, NOT_CONNECTED_CODE};
        let base = "http://localhost:5273";
        for (scope, expected) in [
            (
                ConnectScope::PerUser,
                "Your Notion account isn't connected to Talaria. Connect it at \
                 http://localhost:5273/settings/connections, then try again.",
            ),
            (
                ConnectScope::Org,
                "The workspace's Notion connection isn't set up yet. An admin connects it on the \
                 MCP page at http://localhost:5273/mcp/external.",
            ),
            (
                ConnectScope::PerUserOnOrgAgent,
                "Notion is a per-user server; only a personal assistant can use it.",
            ),
        ] {
            let nc = not_connected(scope);
            let call = json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": { "name": "search" } });
            let resp = not_connected_reply(&nc, Some(&call), base);
            assert_eq!(
                resp.status(),
                StatusCode::OK,
                "the gate's framing: HTTP 200"
            );
            let v = jsonrpc_of(resp).await;
            assert_eq!(v.pointer("/id"), Some(&json!(11)));
            assert_eq!(v.pointer("/error/code"), Some(&json!(NOT_CONNECTED_CODE)));
            assert_eq!(
                v.pointer("/error/message").and_then(Value::as_str),
                Some(expected)
            );

            // The handshake succeeds, so the harness keeps the server.
            let init = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {} });
            let resp = not_connected_reply(&nc, Some(&init), base);
            assert_eq!(resp.status(), StatusCode::OK);
            let v = jsonrpc_of(resp).await;
            assert!(v.get("error").is_none(), "initialize is a handshake: {v}");
            assert_eq!(v.pointer("/result/serverInfo/name"), Some(&json!("notion")));

            // tools/list answers the cached catalog.
            let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
            let v = jsonrpc_of(not_connected_reply(&nc, Some(&list), base)).await;
            assert_eq!(v.pointer("/result/tools/0/name"), Some(&json!("search")));
        }
        // The initialized notification is a bodiless 202, like the in-process
        // dispatchers answer it.
        let nc = not_connected(ConnectScope::PerUser);
        let resp = not_connected_reply(
            &nc,
            Some(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })),
            base,
        );
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(bytes.is_empty());

        // A batch is answered with an array over HTTP 200 — one reply per
        // request, none for the notification inside it.
        let batch = json!([
            { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            { "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "search" } },
        ]);
        let resp = not_connected_reply(&nc, Some(&batch), base);
        assert_eq!(resp.status(), StatusCode::OK);
        let v = body_of(resp).await;
        let replies = v.as_array().expect("a batch answers a JSON array");
        assert_eq!(replies.len(), 2);
        assert_eq!(
            replies[0].pointer("/result/tools/0/name"),
            Some(&json!("search"))
        );
        assert_eq!(
            replies[1].pointer("/error/code"),
            Some(&json!(NOT_CONNECTED_CODE))
        );
    }

    /// The connect link the agent repeats must open in the person's browser:
    /// the agent-side alias of a host-run app becomes localhost.
    #[tokio::test]
    async fn the_connect_link_never_names_the_agents_docker_alias() {
        use talaria_api_facades::mcp::not_connected::ConnectScope;
        let nc = not_connected(ConnectScope::PerUser);
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "search" } });
        let base = browser_base("http://host.docker.internal:5303");
        let v = jsonrpc_of(not_connected_reply(&nc, Some(&call), &base)).await;
        let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert!(
            msg.contains("http://localhost:5303/settings/connections"),
            "{msg}"
        );
        assert!(!msg.contains("host.docker.internal"), "{msg}");
    }

    #[tokio::test]
    async fn a_raw_control_byte_in_a_string_is_a_32700_with_the_0a_in_the_dump() {
        // A tools/call whose argument string contains a REAL 0x0a — serde
        // rejects raw control characters inside strings, so this is exactly
        // the malformed tools/call the verbatim pass-through used to forward
        // around the gate and the spend boundary.
        let mut body: Vec<u8> = br#"{"method":"tools/call","params":{"name":"x","arg":"a"#.to_vec();
        body.push(0x0a); // lands INSIDE the still-open "a" string
        body.extend_from_slice(b"b\"}}");
        let err = serde_json::from_slice::<Value>(&body).expect_err("the raw 0x0a is rejected");

        let resp = parse_error_response(&body, &err, "srv");
        let v = jsonrpc_of(resp).await;
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32700)));
        assert_eq!(v.pointer("/id"), Some(&Value::Null));
        let message = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert!(
            message.contains("control character"),
            "serde's own wording carries: {message}"
        );
        assert!(
            message.contains(" 0a "),
            "the hexdump window must include the offending byte: {message}"
        );
        assert!(message.len() < 450, "the diagnostic is bounded: {message}");
    }

    #[tokio::test]
    async fn three_braces_report_the_offset_and_a_bounded_dump() {
        let body = b"{{{";
        let err = serde_json::from_slice::<Value>(body).expect_err("{{{ does not parse");
        let resp = parse_error_response(body, &err, "srv");
        let v = jsonrpc_of(resp).await;
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32700)));
        let message = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert!(
            message.contains("offset 2"),
            "the failing byte (the second open brace) is named: {message}"
        );
        assert!(message.len() < 450, "the diagnostic is bounded: {message}");
        assert_eq!(
            diagnostic(body),
            "offset 2 | 7b 7b 7b | {{{",
            "a body shorter than the window dumps whole"
        );
    }

    #[tokio::test]
    async fn an_empty_body_is_a_parse_error_not_a_pass_through() {
        // Nothing unparsed is forwarded any more: an empty body, a bare
        // word, SSE framing — each is a -32700 over HTTP 200, never a hop
        // with credentials attached.
        for body in [&b""[..], b"ping", b"data: {}\n\n", b"  \n"] {
            let err = serde_json::from_slice::<Value>(body).expect_err("does not parse");
            let v = jsonrpc_of(parse_error_response(body, &err, "srv")).await;
            assert_eq!(v.pointer("/error/code"), Some(&json!(-32700)), "{body:?}");
            assert_eq!(v.pointer("/id"), Some(&Value::Null));
        }
    }

    #[test]
    fn a_bom_is_stripped_so_a_well_formed_body_parses_and_a_bad_one_is_refused() {
        // The H3 shape: EF BB BF before the brace. serde refuses a BOM and
        // trim_ascii does not strip it, so without the strip the body was
        // "unparseable" and rode the pass-through around the gate.
        let mut body = b"\xEF\xBB\xBF".to_vec();
        body.extend_from_slice(
            br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"delete_everything"}}"#,
        );
        assert!(
            serde_json::from_slice::<Value>(&body).is_err(),
            "serde does not accept a BOM on its own"
        );
        let rpc = serde_json::from_slice::<Value>(strip_bom(&body)).expect("parses once stripped");
        assert_eq!(
            rpc.pointer("/params/name"),
            Some(&json!("delete_everything"))
        );
        // …and the gate now sees it.
        let tools = Some(vec!["search".to_string()]);
        assert!(gate(Some(&rpc), tools.as_ref()).is_some());
        // A BOM in front of garbage is still garbage; nothing else is touched.
        assert!(serde_json::from_slice::<Value>(strip_bom(b"\xEF\xBB\xBF{{{")).is_err());
        assert_eq!(strip_bom(b"{}"), b"{}");
        assert_eq!(strip_bom(b"\xEF\xBB"), b"\xEF\xBB");
    }

    #[tokio::test]
    async fn a_tool_subset_closes_resources_prompts_and_completion() {
        let subset = Some(vec!["search".to_string()]);
        for method in [
            "resources/read",
            "resources/list",
            "resources/templates/list",
            "prompts/get",
            "prompts/list",
            "completion/complete",
        ] {
            let rpc = json!({ "jsonrpc": "2.0", "id": 3, "method": method, "params": {} });
            let resp = method_gate(Some(&rpc), subset.as_ref())
                .unwrap_or_else(|| panic!("{method} is refused under a subset"));
            assert_eq!(resp.status(), StatusCode::OK);
            let v = jsonrpc_of(resp).await;
            assert_eq!(v.pointer("/error/code"), Some(&json!(-32601)));
            assert_eq!(v.pointer("/id"), Some(&json!(3)));
            assert_eq!(
                v.pointer("/error/message").and_then(Value::as_str),
                Some(method_refusal(method).as_str())
            );
            // No subset: today's relay.
            assert!(
                method_gate(Some(&rpc), None).is_none(),
                "{method} relays without a subset"
            );
        }
        // Protocol chatter passes under a subset; so do the tool methods
        // (which have their own gate and filter).
        for method in [
            "initialize",
            "ping",
            "notifications/initialized",
            "logging/setLevel",
            "tools/list",
            "tools/call",
        ] {
            let rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": method });
            assert!(
                method_gate(Some(&rpc), subset.as_ref()).is_none(),
                "{method}"
            );
        }
        assert!(method_gate(None, subset.as_ref()).is_none());
        assert!(method_gate(Some(&json!([])), subset.as_ref()).is_none());
    }

    #[test]
    fn the_spend_destination_is_the_host_or_a_first_party_token() {
        let nc = not_connected(talaria_api_facades::mcp::not_connected::ConnectScope::PerUser);
        let remote = nc.server.clone();
        assert_eq!(spend_destination(&remote), "mcp.notion.com");
        let mut odd = remote.clone();
        odd.url = "https://API.Example.COM.:8443/mcp".into();
        assert_eq!(spend_destination(&odd), "api.example.com");
        let mut builtin = remote.clone();
        builtin.builtin = true;
        assert_eq!(spend_destination(&builtin), "talaria-builtin://");
        let mut app = remote.clone();
        app.app_slug = Some("CRM".into());
        assert_eq!(spend_destination(&app), "talaria-app://crm");
        let mut pkg = remote.clone();
        pkg.package = Some(json!({ "kind": "npm" }));
        pkg.name = "GitHub-MCP".into();
        assert_eq!(spend_destination(&pkg), "talaria-pkg://github-mcp");
        let mut wb = remote.clone();
        wb.url = "talaria-workbench://".into();
        assert_eq!(spend_destination(&wb), "talaria-workbench://");
        // No readable host: the URL itself, which no allowlist entry matches.
        let mut broken = remote.clone();
        broken.url = "not a url".into();
        assert_eq!(spend_destination(&broken), "not a url");
        // A token admits only when the allowlist names it verbatim.
        use talaria_workspace_secrets::host_allowed;
        let allowed = vec![
            "github.com".to_string(),
            "talaria-pkg://github-mcp".to_string(),
        ];
        assert!(host_allowed("talaria-pkg://github-mcp", &allowed));
        assert!(!host_allowed("talaria-pkg://other", &allowed));
        assert!(!host_allowed("mcp.notion.com", &allowed));
    }

    #[tokio::test]
    async fn an_in_house_session_is_recognised_and_ended_with_a_404() {
        let sid = in_house_session_id();
        assert!(is_in_house_session(&sid), "{sid}");
        assert!(sid.len() > IN_HOUSE_SESSION_PREFIX.len() + 16, "{sid}");
        assert_ne!(sid, in_house_session_id(), "random per handshake");
        // An upstream's own session id is never mistaken for one.
        assert!(!is_in_house_session("3f2a9c1e-upstream"));

        let mut h = HeaderMap::new();
        assert!(presented_in_house_session(&h).is_none());
        h.insert("mcp-session-id", "upstream-abc".parse().unwrap());
        assert!(presented_in_house_session(&h).is_none());
        h.insert("mcp-session-id", sid.parse().unwrap());
        assert_eq!(presented_in_house_session(&h), Some(sid.as_str()));

        // 404 is the status the MCP client reads as "Session terminated"
        // and Hermes reconnects on; the body keeps the request's id.
        let resp = in_house_session_ended(Some(
            &json!({ "jsonrpc": "2.0", "id": 5, "method": "ping" }),
        ));
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_of(resp).await;
        assert_eq!(body["id"], json!(5));
        assert_eq!(body["error"]["code"], json!(-32001));
    }

    #[test]
    fn a_keepalive_is_told_only_when_the_count_moved_past_what_it_saw() {
        assert!(tool_list_is_stale(Some(3), 4));
        assert!(!tool_list_is_stale(Some(4), 4));
        // A newer count than the store (a bump racing the read) is not stale.
        assert!(!tool_list_is_stale(Some(5), 4));
        // Nothing remembered is adopted, never announced.
        assert!(!tool_list_is_stale(None, 4));
        assert!(!tool_list_is_stale(None, 0));
    }

    #[test]
    fn the_transport_s_own_headers_ride_upstream_and_nothing_else_does() {
        let mut h = HeaderMap::new();
        h.insert("MCP-Protocol-Version", "2025-06-18".parse().unwrap());
        h.insert("Last-Event-ID", "stream-1_42".parse().unwrap());
        h.insert("mcp-session-id", "sess-abc".parse().unwrap());
        h.insert(header::COOKIE, "talaria_session=x".parse().unwrap());
        h.insert("x-api-key", "tak_secret".parse().unwrap());
        assert_eq!(
            transport_headers(&h),
            vec![
                ("mcp-protocol-version", "2025-06-18".to_string()),
                ("last-event-id", "stream-1_42".to_string()),
            ],
            "the session id has its own gate; credentials and cookies never ride"
        );
        assert!(transport_headers(&HeaderMap::new()).is_empty());
    }

    #[test]
    fn the_notice_rides_a_ping_or_a_tools_list_that_takes_an_event_stream() {
        let ping = json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" });
        let list = json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list" });
        let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
        assert_eq!(notice_ride(&ping, true), NoticeRide::Keepalive);
        // The keepalive of a connection Hermes stopped pinging (its upstream
        // answered -32601 or dropped the ping) is a tools/list: it carries
        // the notice too, or that agent would never hear it.
        assert_eq!(notice_ride(&list, true), NoticeRide::List);
        // The handshake starts the count whatever the client reads.
        assert_eq!(notice_ride(&init, true), NoticeRide::Handshake);
        assert_eq!(notice_ride(&init, false), NoticeRide::Handshake);
        // A client that reads JSON only is never sent an SSE notice.
        assert_eq!(notice_ride(&ping, false), NoticeRide::Neither);
        assert_eq!(notice_ride(&list, false), NoticeRide::Neither);
        // A notification (no id) and any other method carry nothing.
        assert_eq!(
            notice_ride(&json!({ "jsonrpc": "2.0", "method": "ping" }), true),
            NoticeRide::Neither
        );
        assert_eq!(
            notice_ride(
                &json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {} }),
                true
            ),
            NoticeRide::Neither
        );

        let mut h = HeaderMap::new();
        h.insert(
            header::ACCEPT,
            "application/json, text/event-stream".parse().unwrap(),
        );
        assert!(accepts_event_stream(&h));
        let mut json_only = HeaderMap::new();
        json_only.insert(header::ACCEPT, "application/json".parse().unwrap());
        assert!(!accepts_event_stream(&json_only));
        assert!(!accepts_event_stream(&HeaderMap::new()));
    }

    #[test]
    fn a_relisted_answer_carries_the_notice_first_in_either_framing() {
        let notice = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/tools/list_changed\"}\n\n";
        // JSON: one event after the notice, on one line however it came.
        let json_body = "{\n  \"jsonrpc\": \"2.0\", \"id\": 3,\n  \"result\": {\"tools\": []}\n}";
        let out = with_list_changed_first(json_body, "application/json").expect("parses");
        let rest = out.strip_prefix(notice).expect("the notice comes first");
        let line = rest
            .strip_prefix("event: message\ndata: ")
            .and_then(|r| r.strip_suffix("\n\n"))
            .expect("one event");
        assert!(!line.contains('\n'), "a data line is one line: {line}");
        assert_eq!(
            serde_json::from_str::<Value>(line).unwrap(),
            json!({ "jsonrpc": "2.0", "id": 3, "result": { "tools": [] } })
        );
        // SSE: the upstream's own events follow untouched.
        let sse = "event: message\nid: 9\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"tools\":[]}}\n\n";
        assert_eq!(
            with_list_changed_first(sse, "text/event-stream").unwrap(),
            format!("{notice}{sse}")
        );
        // A JSON body that does not parse is left as it came.
        assert_eq!(
            with_list_changed_first("not json", "application/json"),
            None
        );
    }

    #[tokio::test]
    async fn the_notice_comes_first_and_the_ping_result_closes_the_stream() {
        let resp = list_changed_answer(&json!({ "jsonrpc": "2.0", "id": 42, "method": "ping" }));
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/event-stream"
        );
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let events: Vec<Value> = text
            .split("\n\n")
            .filter(|e| !e.trim().is_empty())
            .map(|e| {
                assert!(e.starts_with("event: message\ndata: "), "{e}");
                serde_json::from_str(e.trim_start_matches("event: message\ndata: ")).unwrap()
            })
            .collect();
        assert_eq!(
            events,
            vec![
                json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" }),
                json!({ "jsonrpc": "2.0", "id": 42, "result": {} }),
            ]
        );
    }

    #[test]
    fn the_list_filter_reads_multi_line_sse_data_frames() {
        let allowed = vec!["search".to_string()];
        let reply = json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [
            { "name": "search" }, { "name": "delete_everything" }
        ] } });
        // One event, its JSON split over two data: lines (legal SSE) — the
        // shape that used to leave the whole catalog unfiltered.
        let pretty = serde_json::to_string_pretty(&reply).unwrap();
        let framed: String = pretty
            .lines()
            .map(|l| format!("data: {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        let body = format!("event: message\nid: 7\n{framed}\n\n");
        let out = filter_bodies(&body, &allowed, &[], "text/event-stream");
        assert!(out.starts_with("event: message\nid: 7\ndata: "), "{out}");
        assert!(!out.contains("delete_everything"), "{out}");
        assert!(out.contains("\"search\""), "{out}");
        assert_eq!(
            out.matches("data:").count(),
            1,
            "one data line replaces the split ones: {out}"
        );
        assert!(
            out.ends_with("\n\n"),
            "the event terminator survives: {out}"
        );
        // A single-line frame and an unparseable event behave as before.
        let single = format!("data: {reply}\n\ndata: not json\n\n");
        let out = filter_bodies(&single, &allowed, &[], "text/event-stream");
        assert!(!out.contains("delete_everything"));
        assert!(out.contains("data: not json"));
        // A plain JSON body is filtered whole.
        let out = filter_bodies(&reply.to_string(), &allowed, &[], "application/json");
        assert!(!out.contains("delete_everything"));
    }

    #[tokio::test]
    async fn a_valid_tools_call_body_still_reaches_the_gate_path() {
        // No AppState needed: `gate` is a pure function over the parsed rpc
        // and the allowed tools, so this pins the parse→gate contract the
        // change must keep intact — the body parses, and a disallowed name
        // is refused with the gate's own sentence.
        let body = br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"rm-rf"}}"#;
        let rpc = serde_json::from_slice::<Value>(&body[..])
            .expect("a well-formed tools/call still parses");
        let tools = Some(vec!["ls".to_string()]);
        let resp =
            gate(Some(&rpc), tools.as_ref()).expect("the disallowed tool is refused by the gate");
        let v = body_of(resp).await;
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32602)));
        assert_eq!(v.pointer("/id"), Some(&json!(7)));
        let message = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert_eq!(message, "tool \"rm-rf\" is not available here");
    }

    #[tokio::test]
    async fn a_markdown_ticket_body_with_raw_newlines_is_32700_with_the_caller_hint() {
        // The Sep 24 create_ticket signature: a markdown-heavy body whose
        // nested JSON was emitted with one escape layer too few, so REAL
        // newlines sit inside the argument string. The answer must refuse
        // here (never forward), carry serde's control-character wording,
        // and name the sender's serialization as the thing to fix — what
        // the bare parse error never said.
        let prefix = "{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"create_ticket\",\"arguments\":{\"description\":\"## What's broken - the gateway rejected a valid filing."
            .as_bytes()
            .to_vec();
        let mut body = prefix.clone();
        body.push(0x0a);
        body.push(0x0a);
        body.extend_from_slice(b"## Evidence and fix\"}}");

        let err = serde_json::from_slice::<Value>(&body)
            .expect_err("raw newlines inside a string are refused");
        assert!(
            err.to_string().contains("control character"),
            "the failure is the control character: {err}"
        );
        let resp = parse_error_response(&body, &err, "srv");
        let v = jsonrpc_of(resp).await;
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32700)));
        let message = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert!(
            message.contains("the fix is on the sender"),
            "the caller-side hint must name which side to fix: {message}"
        );
        assert!(
            message.contains(" 0a "),
            "the hexdump window shows the raw newline bytes: {message}"
        );
        assert!(
            message.len() < 450,
            "the full answer stays bounded: {message}"
        );
    }

    #[tokio::test]
    async fn a_unicode_payload_never_leaks_its_text_into_the_answer() {
        // Tool arguments carry prose in every script. Multibyte characters
        // are legal JSON — the raw control character is the defect — and the
        // diagnostic window renders them as hex pairs and dots, so the
        // answer names the failing BYTE without echoing payload text into a
        // log line or a model-visible error.
        let mut body =
            "{\"method\":\"tools/call\",\"params\":{\"name\":\"translate\",\"text\":\"café"
                .as_bytes()
                .to_vec();
        body.push(0x07); // a raw BEL inside the string: the only defect
        body.extend_from_slice("\u{4e2d}\u{6587} \u{1f980}\"}}".as_bytes());

        let err = serde_json::from_slice::<Value>(&body)
            .expect_err("the BEL is refused; the multibyte text before it is legal");
        assert!(
            err.to_string().contains("control character"),
            "the failure is the control character, not the unicode: {err}"
        );
        let resp = parse_error_response(&body, &err, "srv");
        let v = jsonrpc_of(resp).await;
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32700)));
        let message = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert!(
            !message.contains("café") && !message.contains("中文") && !message.contains("🦀"),
            "payload text must not reach the answer, only its bytes: {message}"
        );
        assert!(
            message.len() < 450,
            "the full answer stays bounded: {message}"
        );
    }

    #[tokio::test]
    async fn a_multi_kb_body_still_gets_a_bounded_answer() {
        // A multi-kilobyte argument payload must not become a
        // multi-kilobyte error: the answer stays bounded no matter the body
        // size, nothing but the windowed bytes reaches it, and the offset
        // for an end-of-input failure clamps to the body's end.
        let filler = "7".repeat(12_000);
        let body = format!("{{\"method\":\"tools/call\",\"params\":{{\"note\":\"{filler}\"");

        let err = serde_json::from_slice::<Value>(body.as_bytes())
            .expect_err("an unterminated object does not parse");
        let resp = parse_error_response(body.as_bytes(), &err, "srv");
        let v = jsonrpc_of(resp).await;
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32700)));
        let message = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert!(
            message.len() < 450,
            "12k of filler must not leak: {message}"
        );
        assert!(
            !message.contains(&"7".repeat(16)),
            "only the bounded window may appear, never bulk payload: {message}"
        );
        assert!(
            message.contains(&format!("offset {} |", body.len())),
            "an EOF failure points at the body's end: {message}"
        );
    }

    #[tokio::test]
    async fn the_offset_walks_to_a_failure_on_a_later_line() {
        // serde reports line/column; the diagnostic reports a whole-body
        // byte offset. A failure on line 2 must land past line 1's bytes,
        // with the newline itself visible in the dump window.
        let body = b"{\"a\":1,\n\"b\":2,,}";
        let err =
            serde_json::from_slice::<Value>(&body[..]).expect_err("a doubled comma is refused");
        let resp = parse_error_response(&body[..], &err, "srv");
        let v = jsonrpc_of(resp).await;
        let message = v.pointer("/error/message").and_then(Value::as_str).unwrap();
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32700)));
        assert!(
            message.contains("offset 15 |"),
            "line 2 column 7 is byte 15 of the whole body: {message}"
        );
        assert!(
            message.contains(" 0a "),
            "the walked window crosses the newline: {message}"
        );
    }

    #[tokio::test]
    async fn a_batch_carrying_a_tools_call_is_refused_per_member_never_relayed() {
        // The finding's shape: an agent granted only ["echo"] hides
        // delete_repo inside a batch, which gate() never inspected.
        let batch = json!([
            { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "delete_repo" } },
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            { "jsonrpc": "2.0", "id": "b", "method": "tools/list" },
        ]);
        let resp = batch_refusal(Some(&batch)).expect("the batch is refused, not relayed");
        assert_eq!(resp.status(), StatusCode::OK);
        let v = body_of(resp).await;
        let replies = v.as_array().expect("a batch answers a JSON array");
        assert_eq!(replies.len(), 2, "one reply per member with an id: {v}");
        assert_eq!(replies[0].pointer("/id"), Some(&json!(1)));
        assert_eq!(replies[1].pointer("/id"), Some(&json!("b")));
        for r in replies {
            assert_eq!(r.pointer("/error/code"), Some(&json!(-32600)));
            assert_eq!(
                r.pointer("/error/message").and_then(Value::as_str),
                Some(BATCH_REFUSED)
            );
        }
        // A batch of id-less calls still gets an answer.
        let silent =
            json!([{ "jsonrpc": "2.0", "method": "tools/call", "params": { "name": "x" } }]);
        let v = body_of(batch_refusal(Some(&silent)).unwrap()).await;
        assert_eq!(v.pointer("/error/code"), Some(&json!(-32600)));
        assert_eq!(v.pointer("/id"), Some(&Value::Null));
        // Chatter and single requests relay as before.
        let chatter = json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" }]);
        assert!(batch_refusal(Some(&chatter)).is_none());
        let single = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "echo" } });
        assert!(
            batch_refusal(Some(&single)).is_none(),
            "a single call goes to the gate"
        );
        assert!(batch_refusal(None).is_none());
    }
}
