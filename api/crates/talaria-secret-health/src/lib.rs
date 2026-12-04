// The one answer to "what secrets does this instance hold, and can it still
// read them?" — a VIEW over the stores that already own each value, never a
// second store of its own.
//
// TWO RULES THIS FILE KEEPS:
//   1. It never returns a plaintext secret. Not masked, not truncated — the
//      shape has no field for one, so there is nowhere for one to leak.
//   2. It never throws on an unhealthy instance. Every read here is a status
//      read, and a status read that fails when the instance is broken is
//      useless exactly when it is needed. The typed config getters are avoided
//      on purpose (several call open() on read); the app_settings rows are
//      read directly instead.

use sqlx::PgPool;
use std::collections::BTreeMap;
use talaria_config::RootSource;
use talaria_secretbox::SecretBox;

/// Per-user rows: an admin sees that a user's connection exists, whose it is,
/// when it was set, and whether it still decrypts — enough to recover the
/// instance. NOT the granted scopes, the account it points at, or when it was
/// last used.
const USER_SCOPED_METADATA: bool = false;

/// Where the reranker key's row sends an admin: Models › Retrieval models,
/// where the reranker and its key are set. ui's retrieval-links test reads
/// this and checks it opens that tab.
pub const RERANK_KEY_HREF: &str = "/models/retrieval";

// ── Wire shape ───────────────────────────────────────────────────────────────
// Hand-built serde_json rather than typed structs: field ORDER is the wire
// order, and `owner`/`href`/`setAt`/… are OMITTED when absent, not null.

fn row(fields: serde_json::Map<String, serde_json::Value>) -> serde_json::Value {
    serde_json::Value::Object(fields)
}

/// A timestamp as an ISO string with millisecond precision, or JSON null.
/// The epoch-ms read + epoch_ms_to_iso pair is the house's route (the ms is
/// trunc'd, so the .SSS fraction always has three digits).
fn opt_iso(ms: Option<i64>) -> serde_json::Value {
    match ms {
        Some(ms) => talaria_agent_auth::epoch_ms_to_iso(ms).into(),
        None => serde_json::Value::Null,
    }
}

/// One row's state from its ciphertext. `env_name` covers the provider-key
/// case where the value is a variable name rather than a sealed value.
fn state_of(sb: &SecretBox, cipher: Option<&str>, env_name: Option<&str>) -> &'static str {
    // An empty-string cipher counts as absent, so the env check runs.
    let cipher = cipher.filter(|c| !c.is_empty());
    match cipher {
        Some(c) => {
            if sb.token_readable(c) {
                "ok"
            } else {
                "unreadable"
            }
        }
        None => {
            if env_name.is_some() && !env_name.unwrap_or("").is_empty() {
                "env"
            } else {
                "missing"
            }
        }
    }
}

/// One row's state where an empty string means missing (the workspace entry
/// case: handle resolution empties the ciphertext once the last use is gone,
/// deliberately — a SPENT ONE-SHOT IS NOT BROKEN).
fn state_of_entry(sb: &SecretBox, cipher: &str) -> &'static str {
    if cipher.is_empty() {
        "missing"
    } else if sb.token_readable(cipher) {
        "ok"
    } else {
        "unreadable"
    }
}

pub async fn secret_health(
    pg: &PgPool,
    sb: &SecretBox,
    root: &talaria_config::SecretRoot,
) -> serde_json::Value {
    let mut rows: Vec<serde_json::Value> = Vec::new();

    // ── Models ──────────────────────────────────────────────────────────────
    // Every endpoint, not only the sealed ones: an endpoint with no key at all
    // is a real gap ("why won't this model answer?") and belongs in the list.
    type EndpointRow = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i64>,
    );
    let endpoints: Result<Vec<EndpointRow>, _> = sqlx::query_as(
        "select id::text, name, api_key_cipher, api_key_env, \
             (trunc(extract(epoch from created_at) * 1000))::bigint, \
             (trunc(extract(epoch from updated_at) * 1000))::bigint \
             from llm_endpoints order by name asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(eps) = endpoints {
        for (id, name, cipher, env_name, created, updated) in eps {
            let mut f = serde_json::Map::new();
            f.insert("id".into(), format!("llm:{id}").into());
            f.insert("group".into(), "models".into());
            f.insert("label".into(), name.clone().into());
            f.insert(
                "unlocks".into(),
                format!("Chat, Plan, Research and every agent turn routed to {name}").into(),
            );
            f.insert("surface".into(), "Models".into());
            f.insert("href".into(), "/models".into());
            f.insert(
                "state".into(),
                state_of(sb, cipher.as_deref(), env_name.as_deref()).into(),
            );
            f.insert("scope".into(), "instance".into());
            // setAt prefers updated, falls back to created — null when both are.
            f.insert("setAt".into(), opt_iso(updated.or(created)));
            f.insert(
                "clearable".into(),
                cipher.as_deref().is_some_and(|c| !c.is_empty()).into(),
            );
            rows.push(row(f));
        }
    }

    // ── Workspace credentials (the handle store) ────────────────────────────
    // ONE ROW PER ENTRY, not per doc: a bundle can be half-readable if it was
    // written across a rotation, and a doc-level row would report the whole
    // thing on the state of whichever entry happened to sort first.
    type WorkspaceRow = (
        String,
        String,
        bool,
        Option<String>,
        Option<i64>,
        String,
        String,
        String,
        i32,
    );
    let workspace: Result<Vec<WorkspaceRow>, _> = sqlx::query_as(
        "select s.name, s.title, s.revealable, s.owner_user_id::text, \
             (trunc(extract(epoch from s.updated_at) * 1000))::bigint, \
             e.key, e.label, e.value_cipher, \
             (select count(*)::int from workspace_secret_grants g where g.secret_id = s.id) \
             from workspace_secrets s join workspace_secret_entries e on e.secret_id = s.id \
             order by s.title asc, e.key asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(ws) = workspace {
        for (name, title, revealable, owner, updated, key, label, cipher, grants) in ws {
            let mut f = serde_json::Map::new();
            f.insert("id".into(), format!("workspace-secret:{name}:{key}").into());
            f.insert("group".into(), "agents".into());
            f.insert("label".into(), format!("{title} · {label}").into());
            f.insert(
                "unlocks".into(),
                if revealable {
                    format!(
                        "A working secret. {}the people it is shared with can read it",
                        if grants > 0 {
                            format!(
                                "{grants} agent{} can spend it; ",
                                if grants == 1 { "" } else { "s" }
                            )
                        } else {
                            String::new()
                        }
                    )
                } else {
                    format!(
                        "{} — and nobody can read it",
                        if grants > 0 {
                            format!(
                                "{grants} agent{} can SPEND it",
                                if grants == 1 { "" } else { "s" }
                            )
                        } else {
                            "Granted to no agent, so nobody can spend it".to_string()
                        }
                    )
                }
                .into(),
            );
            f.insert(
                "surface".into(),
                if revealable {
                    "Files → Secrets"
                } else {
                    "Admin → Secrets"
                }
                .into(),
            );
            f.insert(
                "href".into(),
                if revealable {
                    "/artifacts/secrets"
                } else {
                    "/admin/secrets"
                }
                .into(),
            );
            f.insert("state".into(), state_of_entry(sb, &cipher).into());
            f.insert(
                "scope".into(),
                if revealable { "user" } else { "instance" }.into(),
            );
            if revealable && let Some(o) = owner.as_deref() {
                f.insert("owner".into(), o.into());
            }
            f.insert("setAt".into(), opt_iso(updated));
            // NOT CLEARABLE FROM HERE: deleting one entry out of a bundle
            // leaves a credential that half-works.
            f.insert("clearable".into(), false.into());
            rows.push(row(f));
        }
    }

    // ── Agents ──────────────────────────────────────────────────────────────
    type AgentSecretRow = (String, String, String, Option<i64>, String);
    let agent_secrets: Result<Vec<AgentSecretRow>, _> = sqlx::query_as(
        "select s.agent_id::text, s.name, s.value_enc, \
         (trunc(extract(epoch from s.updated_at) * 1000))::bigint, d.display_name \
         from agent_secrets s join agent_defs d on d.id = s.agent_id \
         order by d.display_name asc, s.name asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(ss) = agent_secrets {
        for (agent_id, name, cipher, updated, agent_name) in ss {
            let mut f = serde_json::Map::new();
            f.insert(
                "id".into(),
                format!("agent-secret:{agent_id}:{name}").into(),
            );
            f.insert("group".into(), "agents".into());
            f.insert("label".into(), name.clone().into());
            f.insert(
                "unlocks".into(),
                format!(
                    "Whatever {agent_name} uses {name} for. Materialised into the container as a PLAINTEXT environment variable, so {agent_name} can read it — prefer a credential handle where the value only has to be spent, not seen"
                )
                .into(),
            );
            f.insert("surface".into(), "Agents".into());
            f.insert("href".into(), "/agents".into());
            f.insert("state".into(), state_of(sb, Some(&cipher), None).into());
            f.insert("scope".into(), "agent".into());
            f.insert("owner".into(), agent_name.clone().into());
            f.insert("setAt".into(), opt_iso(updated));
            f.insert("clearable".into(), true.into());
            rows.push(row(f));
        }
    }

    type AgentKeyRow = (String, String, Option<i64>, Option<i64>, String);
    let agent_keys: Result<Vec<AgentKeyRow>, _> = sqlx::query_as(
        "select k.agent_id::text, k.key_enc, \
         (trunc(extract(epoch from k.created_at) * 1000))::bigint, \
         (trunc(extract(epoch from k.last_used_at) * 1000))::bigint, d.display_name \
         from agent_keys k join agent_defs d on d.id = k.agent_id \
         order by d.display_name asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(ks) = agent_keys {
        for (agent_id, cipher, created, last_used, agent_name) in ks {
            let mut f = serde_json::Map::new();
            f.insert("id".into(), format!("agent-key:{agent_id}").into());
            f.insert("group".into(), "agents".into());
            f.insert("label".into(), format!("{agent_name} credential").into());
            f.insert(
                "unlocks".into(),
                format!(
                    "Re-rendering {agent_name}'s container config. The agent authenticates against a hash, so it keeps working; the fleet just cannot reissue its key without a re-render"
                )
                .into(),
            );
            f.insert("surface".into(), "Agents".into());
            f.insert("href".into(), "/agents".into());
            f.insert("state".into(), state_of(sb, Some(&cipher), None).into());
            f.insert("scope".into(), "agent".into());
            f.insert("owner".into(), agent_name.into());
            f.insert("setAt".into(), opt_iso(created));
            f.insert("lastUsedAt".into(), opt_iso(last_used));
            f.insert("clearable".into(), true.into());
            rows.push(row(f));
        }
    }

    // ── Integrations ────────────────────────────────────────────────────────
    type GoogleUserRow = (String, Option<String>, Option<i64>, String);
    let google_users: Result<Vec<GoogleUserRow>, _> = sqlx::query_as(
        "select g.user_id::text, g.refresh_token_enc, \
         (trunc(extract(epoch from g.updated_at) * 1000))::bigint, u.email \
         from google_connections g join users u on u.id = g.user_id \
         order by u.email asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(cs) = google_users {
        for (user_id, cipher, updated, email) in cs {
            let mut f = serde_json::Map::new();
            f.insert("id".into(), format!("google-user:{user_id}").into());
            f.insert("group".into(), "integrations".into());
            f.insert("label".into(), "Google connection".into());
            f.insert(
                "unlocks".into(),
                "Drive and Docs for this person, and their assistant acting as them".into(),
            );
            f.insert("surface".into(), "Settings".into());
            f.insert("state".into(), state_of(sb, cipher.as_deref(), None).into());
            f.insert("scope".into(), "user".into());
            f.insert("owner".into(), email.into());
            f.insert("setAt".into(), opt_iso(updated));
            f.insert("clearable".into(), true.into());
            rows.push(row(f));
        }
    }

    type GoogleOrgRow = (Option<String>, Option<String>, Option<i64>, Option<i64>);
    let google_org: Result<Vec<GoogleOrgRow>, _> = sqlx::query_as(
        "select refresh_token_enc, email, \
             (trunc(extract(epoch from updated_at) * 1000))::bigint, \
             (trunc(extract(epoch from access_expires_at) * 1000))::bigint \
             from google_org_connection where id = 1",
    )
    .fetch_all(pg)
    .await;
    let org_row = google_org.unwrap_or_default().first().cloned();
    {
        let (cipher, email, updated, expires) = org_row.unwrap_or_default();
        let mut f = serde_json::Map::new();
        f.insert("id".into(), "google-org".into());
        f.insert("group".into(), "integrations".into());
        f.insert("label".into(), "Org Google connection".into());
        f.insert(
            "unlocks".into(),
            "Drive and Docs for every fleet agent without a human owner".into(),
        );
        f.insert("surface".into(), "Admin → Organization".into());
        f.insert("href".into(), "/admin".into());
        f.insert("state".into(), state_of(sb, cipher.as_deref(), None).into());
        f.insert("scope".into(), "instance".into());
        if let Some(e) = email.as_deref().filter(|e| !e.is_empty()) {
            f.insert("owner".into(), e.into());
        }
        f.insert("setAt".into(), opt_iso(updated));
        f.insert("expiresAt".into(), opt_iso(expires));
        f.insert(
            "clearable".into(),
            cipher.as_deref().is_some_and(|c| !c.is_empty()).into(),
        );
        rows.push(row(f));
    }

    type McpTokenRow = (String, String, String, Option<i64>, String, Option<String>);
    let mcp_tokens: Result<Vec<McpTokenRow>, _> = sqlx::query_as(
        "select t.server_id::text, t.subject, t.tokens_enc, \
             (trunc(extract(epoch from t.updated_at) * 1000))::bigint, \
             s.label, u.email \
             from mcp_oauth_tokens t \
             join mcp_servers s on s.id = t.server_id \
             left join users u on u.id::text = t.subject \
             order by s.label asc, t.subject asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(ts) = mcp_tokens {
        for (server_id, subject, cipher, updated, label, email) in ts {
            let org = subject == "org";
            let mut f = serde_json::Map::new();
            f.insert(
                "id".into(),
                format!("mcp-oauth:{server_id}:{subject}").into(),
            );
            f.insert("group".into(), "integrations".into());
            f.insert(
                "label".into(),
                format!("{label} — connected account").into(),
            );
            f.insert(
                "unlocks".into(),
                if org {
                    format!("{label} for everyone who uses it")
                } else {
                    format!("{label} for this person")
                }
                .into(),
            );
            f.insert("surface".into(), "MCP".into());
            f.insert("href".into(), "/mcp".into());
            f.insert("state".into(), state_of(sb, Some(&cipher), None).into());
            f.insert("scope".into(), if org { "instance" } else { "user" }.into());
            if !org {
                f.insert("owner".into(), email.unwrap_or(subject).into());
            }
            f.insert("setAt".into(), opt_iso(updated));
            f.insert("clearable".into(), true.into());
            rows.push(row(f));
        }
    }

    type McpHeaderRow = (String, String, String, Option<i64>, String, String);
    let mcp_headers: Result<Vec<McpHeaderRow>, _> = sqlx::query_as(
        "select c.server_id::text, c.user_id::text, c.headers_enc, \
             (trunc(extract(epoch from c.updated_at) * 1000))::bigint, \
             s.label, u.email \
             from mcp_user_credentials c \
             join mcp_servers s on s.id = c.server_id \
             join users u on u.id = c.user_id \
             order by s.label asc, u.email asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(hs) = mcp_headers {
        for (server_id, user_id, cipher, updated, label, email) in hs {
            let mut f = serde_json::Map::new();
            f.insert(
                "id".into(),
                format!("mcp-headers:{server_id}:{user_id}").into(),
            );
            f.insert("group".into(), "integrations".into());
            f.insert("label".into(), format!("{label} — credentials").into());
            f.insert("unlocks".into(), format!("{label} for this person").into());
            f.insert("surface".into(), "MCP".into());
            f.insert("href".into(), "/mcp".into());
            f.insert("state".into(), state_of(sb, Some(&cipher), None).into());
            f.insert("scope".into(), "user".into());
            f.insert("owner".into(), email.into());
            f.insert("setAt".into(), opt_iso(updated));
            f.insert("clearable".into(), true.into());
            rows.push(row(f));
        }
    }

    // A board's ClickUp sync token: one row per live connection. Owned by the
    // board, so the owner shown is the board; clearing it stops the sync until
    // a board owner pastes a new token (the connection waits in
    // needs_credential with its mapping and links intact).
    type BoardSyncRow = (
        String,
        String,
        Option<String>,
        Option<i64>,
        String,
        Option<String>,
    );
    let board_syncs: Result<Vec<BoardSyncRow>, _> = sqlx::query_as(
        "select s.id::text, s.board_id::text, s.credential_sealed, \
             (trunc(extract(epoch from s.updated_at) * 1000))::bigint, b.name, s.list_path \
             from board_syncs s join boards b on b.id = s.board_id \
             where s.state <> 'disconnected' order by b.name asc",
    )
    .fetch_all(pg)
    .await;
    if let Ok(syncs) = board_syncs {
        for (id, board_id, cipher, updated, board, list_path) in syncs {
            let mut f = serde_json::Map::new();
            f.insert("id".into(), format!("board-sync:{id}").into());
            f.insert("group".into(), "integrations".into());
            f.insert("label".into(), format!("ClickUp sync — {board}").into());
            f.insert(
                "unlocks".into(),
                match list_path {
                    Some(p) => format!("The board's sync from the ClickUp list {p}"),
                    None => "The board's sync from its ClickUp list".to_string(),
                }
                .into(),
            );
            f.insert("surface".into(), "Board settings → Sync".into());
            f.insert("href".into(), format!("/boards/{board_id}").into());
            f.insert("state".into(), state_of(sb, cipher.as_deref(), None).into());
            f.insert("scope".into(), "instance".into());
            f.insert("owner".into(), board.into());
            f.insert("setAt".into(), opt_iso(updated));
            f.insert(
                "clearable".into(),
                cipher.as_deref().is_some_and(|c| !c.is_empty()).into(),
            );
            rows.push(row(f));
        }
    }

    // ── Platform (app_settings) ─────────────────────────────────────────────
    // Read raw: the typed getters for these keys call open() on read — one of
    // them swallows the failure into an empty string, which is precisely the
    // silent unreadability this inventory exists to surface.
    let setting_rows: Result<Vec<(String, serde_json::Value, Option<i64>)>, _> = sqlx::query_as(
        "select key, value, (trunc(extract(epoch from updated_at) * 1000))::bigint \
         from app_settings where key = any($1)",
    )
    .bind(vec![
        "email_config".to_string(),
        "storage_config".to_string(),
        "rag_rerank_config".to_string(),
        "decide_config".to_string(),
        "app_db_passwords".to_string(),
        "app_llm_keys".to_string(),
        "agent_web_search".to_string(),
    ])
    .fetch_all(pg)
    .await;
    let settings: BTreeMap<String, (serde_json::Value, Option<i64>)> = setting_rows
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v, at)| (k, (v, at)))
        .collect();
    let dig = |k: Option<&(serde_json::Value, Option<i64>)>, path: &[&str]| -> Option<String> {
        let mut cur = k?.0.get(path[0])?;
        for p in &path[1..] {
            cur = cur.get(p)?;
        }
        cur.as_str().filter(|s| !s.is_empty()).map(String::from)
    };

    let email = settings.get("email_config");
    let email_provider = dig(email, &["provider"]);
    let email_cipher = if email_provider.as_deref() == Some("resend") {
        dig(email, &["resend", "apiKeyEnc"])
    } else {
        dig(email, &["smtp", "passEnc"])
    };
    {
        let mut f = serde_json::Map::new();
        f.insert(
            "id".into(),
            format!(
                "setting:email_config:{}",
                if email_provider.as_deref() == Some("resend") {
                    "resend.apiKeyEnc"
                } else {
                    "smtp.passEnc"
                }
            )
            .into(),
        );
        f.insert("group".into(), "platform".into());
        f.insert(
            "label".into(),
            if email_provider.as_deref() == Some("resend") {
                "Resend API key"
            } else {
                "SMTP password"
            }
            .into(),
        );
        f.insert(
            "unlocks".into(),
            "Invites, password resets, and any notification delivered by email".into(),
        );
        f.insert("surface".into(), "Admin → Organization".into());
        f.insert("href".into(), "/admin".into());
        f.insert(
            "state".into(),
            state_of(sb, email_cipher.as_deref(), None).into(),
        );
        f.insert("scope".into(), "instance".into());
        f.insert("setAt".into(), opt_iso(email.and_then(|(_, at)| *at)));
        f.insert("clearable".into(), email.is_some().into());
        rows.push(row(f));
    }

    let storage = settings.get("storage_config");
    let storage_mode = dig(storage, &["mode"]);
    // Only external buckets hold a secret worth inventorying — 'local' writes
    // to disk and 'internal' uses the bundled MinIO's env-held credentials.
    if let Some(mode) = storage_mode.as_deref()
        && mode != "local"
        && mode != "internal"
    {
        for (path, label) in [
            ("secretAccessKey", "Object storage secret key"),
            (
                "replica.secretAccessKey",
                "Object storage replica secret key",
            ),
        ] {
            let cipher = match path {
                "secretAccessKey" => dig(storage, &["secretAccessKey"]),
                _ => dig(storage, &["replica", "secretAccessKey"]),
            };
            if path.contains("replica") && cipher.is_none() {
                continue; // the replica row exists only when its secret does
            }
            let mut f = serde_json::Map::new();
            f.insert("id".into(), format!("setting:storage_config:{path}").into());
            f.insert("group".into(), "platform".into());
            f.insert("label".into(), label.into());
            f.insert(
                "unlocks".into(),
                if path.contains("replica") {
                    "Mirroring uploads to the replica bucket"
                } else {
                    "Uploads, attachments and artifact files"
                }
                .into(),
            );
            f.insert("surface".into(), "Admin → Storage".into());
            f.insert("href".into(), "/admin/storage".into());
            f.insert("state".into(), state_of(sb, cipher.as_deref(), None).into());
            f.insert("scope".into(), "instance".into());
            f.insert("setAt".into(), opt_iso(storage.and_then(|(_, at)| *at)));
            f.insert("clearable".into(), true.into());
            rows.push(row(f));
        }
    }

    // Each GitHub host's sealed credential (talaria-git-hosts keeps the
    // connection on its `git_hosts` row; other kinds name a workspace
    // secret, which the workspace-secret store above already covers).
    let github_hosts: Vec<(String, String, serde_json::Value, Option<i64>)> = sqlx::query_as(
        "select id, name, auth, (trunc(extract(epoch from updated_at) * 1000))::bigint \
         from git_hosts where kind = 'github' order by created_at, id",
    )
    .fetch_all(pg)
    .await
    .unwrap_or_default();
    for (id, name, auth, at) in github_hosts {
        let dig_auth = |path: &[&str]| -> Option<String> {
            let mut cur = auth.get(path[0])?;
            for p in &path[1..] {
                cur = cur.get(p)?;
            }
            cur.as_str().filter(|s| !s.is_empty()).map(String::from)
        };
        let Some(mode) = dig_auth(&["mode"]) else {
            continue;
        };
        let is_app = mode == "app";
        let cipher = if is_app {
            dig_auth(&["app", "privateKeyEnc"])
        } else {
            dig_auth(&["pat", "tokenEnc"])
        };
        let mut f = serde_json::Map::new();
        f.insert(
            "id".into(),
            format!(
                "git-host:{id}:{}",
                if is_app {
                    "app.privateKeyEnc"
                } else {
                    "pat.tokenEnc"
                }
            )
            .into(),
        );
        f.insert("group".into(), "platform".into());
        f.insert(
            "label".into(),
            format!(
                "{} — {name}",
                if is_app {
                    "GitHub App private key"
                } else {
                    "GitHub access token"
                }
            )
            .into(),
        );
        f.insert(
            "unlocks".into(),
            "Workbench: cloning repos, pushing branches, opening pull requests".into(),
        );
        f.insert("surface".into(), "Admin → Git hosts".into());
        f.insert("href".into(), "/admin/git".into());
        f.insert("state".into(), state_of(sb, cipher.as_deref(), None).into());
        f.insert("scope".into(), "instance".into());
        f.insert("setAt".into(), opt_iso(at));
        f.insert("clearable".into(), true.into());
        rows.push(row(f));
    }

    let rerank = settings.get("rag_rerank_config");
    if let Some(cipher) = dig(rerank, &["keySealed"]) {
        let mut f = serde_json::Map::new();
        f.insert("id".into(), "setting:rag_rerank_config:keySealed".into());
        f.insert("group".into(), "platform".into());
        f.insert("label".into(), "Reranker API key".into());
        f.insert(
            "unlocks".into(),
            "Reranking retrieval results — search still works without it, less well".into(),
        );
        // The key is set with the reranker, on Models › Retrieval models.
        f.insert("surface".into(), "Models → Retrieval models".into());
        f.insert("href".into(), RERANK_KEY_HREF.into());
        f.insert("state".into(), state_of(sb, Some(&cipher), None).into());
        f.insert("scope".into(), "instance".into());
        f.insert("setAt".into(), opt_iso(rerank.and_then(|(_, at)| *at)));
        f.insert("clearable".into(), true.into());
        rows.push(row(f));
    }

    // The decision model's keys: one row per host that holds one of its own
    // (`keySealed.<host>`), and the single key of a row not yet upgraded from
    // v1 (`keySealed`). A borrowed key is its endpoint's, listed above.
    if let Some((val, at)) = settings.get("decide_config") {
        rows.extend(decide_key_rows(sb, val, *at));
    }

    // One row per vendor key the agent web-search setting holds — the
    // setting keeps a key only for a vendor that is picked.
    let web = settings.get("agent_web_search");
    if let Some((val, at)) = web
        && let Some(keys) = val.get("keys").and_then(|k| k.as_object())
    {
        for (vendor, cipher) in keys {
            let Some(c) = cipher.as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let mut f = serde_json::Map::new();
            f.insert(
                "id".into(),
                format!("setting:agent_web_search:keys.{vendor}").into(),
            );
            f.insert("group".into(), "platform".into());
            f.insert(
                "label".into(),
                format!("Agent web search key ({vendor})").into(),
            );
            f.insert(
                "unlocks".into(),
                "Agents' web search through Hermes, on the provider picked for them".into(),
            );
            f.insert("surface".into(), "Admin → Search".into());
            f.insert("href".into(), "/admin/search".into());
            f.insert("state".into(), state_of(sb, Some(c), None).into());
            f.insert("scope".into(), "instance".into());
            f.insert("setAt".into(), opt_iso(*at));
            f.insert("clearable".into(), true.into());
            rows.push(row(f));
        }
    }

    let app_dbs = settings.get("app_db_passwords");
    if let Some((val, at)) = app_dbs
        && let Some(obj) = val.as_object()
    {
        for (slug, cipher) in obj {
            let c = cipher.as_str().filter(|s| !s.is_empty());
            let mut f = serde_json::Map::new();
            f.insert(
                "id".into(),
                format!("setting:app_db_passwords:{slug}").into(),
            );
            f.insert("group".into(), "platform".into());
            f.insert(
                "label".into(),
                format!("App database password ({slug})").into(),
            );
            f.insert(
                "unlocks".into(),
                "The app's own Postgres — clearing this locks the volume".into(),
            );
            f.insert("surface".into(), "Manage → Apps".into());
            f.insert("href".into(), "/apps".into());
            f.insert("state".into(), state_of(sb, c, None).into());
            f.insert("scope".into(), "instance".into());
            f.insert("setAt".into(), opt_iso(*at));
            f.insert("clearable".into(), false.into());
            rows.push(row(f));
        }
    }

    // Each enabled app's gateway key (talaria-apps `llm_key`). Not
    // clearable: one that no longer opens is rotated on the app host's next
    // ask, and disabling the app revokes it.
    let app_keys = settings.get("app_llm_keys");
    if let Some((val, at)) = app_keys
        && let Some(obj) = val.as_object()
    {
        for (slug, entry) in obj {
            let c = entry
                .get("sealed")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty());
            let mut f = serde_json::Map::new();
            f.insert("id".into(), format!("setting:app_llm_keys:{slug}").into());
            f.insert("group".into(), "platform".into());
            f.insert("label".into(), format!("App gateway key ({slug})").into());
            f.insert(
                "unlocks".into(),
                "The app's model calls through the gateway — re-minted on the app host's next ask when it cannot be opened".into(),
            );
            f.insert("surface".into(), "Manage → Apps".into());
            f.insert("href".into(), "/apps".into());
            f.insert("state".into(), state_of(sb, c, None).into());
            f.insert("scope".into(), "instance".into());
            f.insert("setAt".into(), opt_iso(*at));
            f.insert("clearable".into(), false.into());
            rows.push(row(f));
        }
    }

    if !USER_SCOPED_METADATA {
        for r in rows.iter_mut() {
            if r.get("scope") == Some(&serde_json::json!("user"))
                && let serde_json::Value::Object(o) = r
            {
                o.remove("lastUsedAt");
                o.remove("expiresAt");
            }
        }
    }

    // ── Root ────────────────────────────────────────────────────────────────
    let stored_versions: i64 = sqlx::query_scalar("select count(*) from secret_keys")
        .fetch_one(pg)
        .await
        .unwrap_or(0);
    let (via, name) = match root.source() {
        RootSource::SecretKey => ("env", "TALARIA_SECRET_KEY"),
        RootSource::SecretKeyFile => ("file", root.name()),
        RootSource::AuthSecretFallback => ("fallback", "AUTH_SECRET"),
    };
    let failure = sb.failure().map(String::from);
    let loaded = sb.loaded_versions();
    let root_state = if failure.is_some() || (stored_versions > 0 && loaded.is_empty()) {
        "unreadable"
    } else if via == "absent" {
        "absent"
    } else if via == "fallback" {
        "fallback"
    } else {
        "ok"
    };
    let root = serde_json::json!({
        "via": via,
        "name": name,
        "state": root_state,
        "failure": failure,
        "activeVersion": sb.active_key_version(),
        "loadedVersions": loaded,
        "storedVersions": stored_versions,
    });

    let mut counts = serde_json::Map::new();
    for key in ["ok", "unreadable", "missing", "env"] {
        counts.insert(
            key.into(),
            rows.iter()
                .filter(|r| r.get("state") == Some(&serde_json::json!(key)))
                .count()
                .into(),
        );
    }

    serde_json::json!({ "root": root, "rows": rows, "counts": counts })
}

/// THE DECISION MODEL'S KEY ROWS, out of its config row as stored. A v2 row
/// keeps every host's key under the top-level `keySealed`, by host id, and
/// labels it by the host; a v1 row (or one an older release saved a key into
/// after a rollback) keeps one key there as a string. An emptied seal — what
/// clearing writes — is no key and gets no row.
fn decide_key_rows(
    sb: &SecretBox,
    val: &serde_json::Value,
    at: Option<i64>,
) -> Vec<serde_json::Value> {
    let row_of = |id: String, label: String, href: String, cipher: &str| {
        let mut f = serde_json::Map::new();
        f.insert("id".into(), id.into());
        f.insert("group".into(), "platform".into());
        f.insert("label".into(), label.into());
        f.insert(
            "unlocks".into(),
            "The decision model: Talaria's own yes-or-no, pick-one and how-much questions. Every site falls back to its own path without it".into(),
        );
        f.insert("surface".into(), "Models → Decision models".into());
        f.insert("href".into(), href.into());
        f.insert("state".into(), state_of(sb, Some(cipher), None).into());
        f.insert("scope".into(), "instance".into());
        f.insert("setAt".into(), opt_iso(at));
        f.insert("clearable".into(), true.into());
        row(f)
    };
    match val.get("keySealed") {
        Some(serde_json::Value::String(c)) if !c.is_empty() => vec![row_of(
            "setting:decide_config:keySealed".into(),
            "Decision model API key".into(),
            "/models/decision".into(),
            c,
        )],
        Some(serde_json::Value::Object(keys)) => keys
            .iter()
            .filter_map(|(host, c)| {
                let c = c.as_str().filter(|c| !c.is_empty())?;
                let label = val
                    .get("hosts")
                    .and_then(|h| h.get(host))
                    .and_then(|h| h.get("label"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(host);
                Some(row_of(
                    format!("setting:decide_config:keySealed.{host}"),
                    format!("Decision host key: {label}"),
                    format!("/models/decision?host={host}"),
                    c,
                ))
            })
            .collect(),
        _ => Vec::new(),
    }
}

// ── Clearing ─────────────────────────────────────────────────────────────────
// The in-app half of `talaria reset secrets`, scoped to one row. Clearing is
// a DELETE of ciphertext and nothing else: the endpoint, the agent, the
// person and the server all survive, missing a credential they can be given
// again.

#[derive(Debug, thiserror::Error)]
pub enum ClearError {
    /// The id parsed to no store, or a setting path with an empty segment.
    /// The route answers 404 `unknown secret` for exactly this.
    #[error("unknown secret id")]
    Unknown,
    /// A database failure — the route logs it and answers the generic 500;
    /// these paths sit next to key material, so nothing raw is echoed.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

async fn run_clear(pg: &PgPool, sql: &'static str, binds: &[&str]) -> Result<bool, sqlx::Error> {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(b);
    }
    Ok(q.execute(pg).await?.rows_affected() > 0)
}

/// Clear exactly one row's ciphertext. Ok(false) when the id was well-formed
/// but matched nothing — the caller reports a no-op, because the desired end
/// state has been reached either way.
pub async fn clear_secret(pg: &PgPool, secret_id: &str) -> Result<bool, ClearError> {
    let mut parts = secret_id.split(':');
    let Some(store) = parts.next() else {
        return Err(ClearError::Unknown);
    };
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return Err(ClearError::Unknown);
    }
    let n = |i: usize| rest.get(i).copied().unwrap_or("");

    match store {
        // `is not null` is what makes the return value mean "something
        // changed" — an UPDATE counts rows it matched, not rows it altered.
        "llm" => {
            let cleared = run_clear(
                pg,
                "update llm_endpoints set api_key_cipher = null, updated_at = now() \
                 where id = $1::uuid and api_key_cipher is not null",
                &[n(0)],
            )
            .await
            .map_err(ClearError::from);
            // The resolved key's 60s serve window must not outlive the
            // cipher it came from.
            talaria_gateway::provider::invalidate_endpoint_key(Some(n(0)));
            cleared
        }
        // The name can itself contain no colon (agent secrets are env-var
        // names), but rejoin anyway so a future looser name cannot truncate.
        "agent-secret" => {
            let name = rest[1..].join(":");
            sqlx::query("delete from agent_secrets where agent_id = $1::uuid and name = $2")
                .bind(n(0))
                .bind(&name)
                .execute(pg)
                .await
                .map(|r| r.rows_affected() > 0)
                .map_err(ClearError::from)
        }
        // Deletes the hash along with the sealed copy, so the agent's current
        // key stops authenticating: an unreadable key_enc means the fleet can
        // never reissue this credential, and leaving the hash behind would
        // keep a key alive that nothing can reproduce.
        "agent-key" => run_clear(
            pg,
            "delete from agent_keys where agent_id = $1::uuid",
            &[n(0)],
        )
        .await
        .map_err(ClearError::from),
        "google-user" => run_clear(
            pg,
            "delete from google_connections where user_id = $1::uuid",
            &[n(0)],
        )
        .await
        .map_err(ClearError::from),
        "google-org" => run_clear(pg, "delete from google_org_connection where id = 1", &[])
            .await
            .map_err(ClearError::from),
        "mcp-oauth" => run_clear(
            pg,
            "delete from mcp_oauth_tokens where server_id = $1::uuid and subject = $2",
            &[n(0), n(1)],
        )
        .await
        .map_err(ClearError::from),
        "mcp-headers" => run_clear(
            pg,
            "delete from mcp_user_credentials where server_id = $1::uuid and user_id = $2::uuid",
            &[n(0), n(1)],
        )
        .await
        .map_err(ClearError::from),
        "setting" if n(0) == "app_db_passwords" || n(0) == "app_llm_keys" => {
            Err(ClearError::Unknown)
        }
        "setting" => clear_setting_leaf(pg, n(0), &rest[1..].join(":")).await,
        // A board's ClickUp sync token: cleared, the connection waits for a
        // board owner's new token — mapping, links and history kept.
        "board-sync" => run_clear(
            pg,
            "update board_syncs set credential_sealed = null, state = 'needs_credential', \
             next_sync_at = null, updated_at = now() \
             where id = $1::uuid and credential_sealed is not null",
            &[n(0)],
        )
        .await
        .map_err(ClearError::from),
        // A GitHub host's sealed leaf (`git-host:<id>:app.privateKeyEnc` or
        // `…:pat.tokenEnc`) — the only two this store inventories.
        "git-host" => {
            let path: Vec<String> = match rest[1..].join(":").as_str() {
                "app.privateKeyEnc" => vec!["app".into(), "privateKeyEnc".into()],
                "pat.tokenEnc" => vec!["pat".into(), "tokenEnc".into()],
                _ => return Err(ClearError::Unknown),
            };
            sqlx::query(
                "update git_hosts set auth = jsonb_set(auth, $2::text[], 'null'::jsonb), \
                 updated_at = now() where id = $1 and (auth #>> $2::text[]) is not null",
            )
            .bind(n(0))
            .bind(&path)
            .execute(pg)
            .await
            .map(|r| r.rows_affected() > 0)
            .map_err(ClearError::from)
        }
        _ => Err(ClearError::Unknown),
    }
}

async fn clear_setting_leaf(pg: &PgPool, key: &str, dotted: &str) -> Result<bool, ClearError> {
    if key.is_empty() {
        return Err(ClearError::Unknown);
    }
    let path: Vec<&str> = dotted.split('.').collect();
    if path.is_empty() || path.iter().any(|p| p.is_empty()) {
        return Err(ClearError::Unknown);
    }
    let mut tx = pg.begin().await.map_err(ClearError::from)?;
    let current: Option<(serde_json::Value,)> =
        sqlx::query_as("select value from app_settings where key = $1 for update")
            .bind(key)
            .fetch_optional(tx.as_mut())
            .await
            .map_err(ClearError::from)?;
    let Some((mut value,)) = current else {
        return Ok(false);
    };
    if !clear_leaf(&mut value, &path) {
        return Ok(false);
    }
    sqlx::query("update app_settings set value = $1, updated_at = now() where key = $2")
        .bind(&value)
        .bind(key)
        .execute(tx.as_mut())
        .await
        .map_err(ClearError::from)?;
    tx.commit().await.map_err(ClearError::from)?;
    // A key read through the settings serve window (the decision model's)
    // must not outlive the seal it came from.
    talaria_gateway::settings::forget_hot(key);
    Ok(true)
}

/// EMPTY ONE CIPHERTEXT LEAF, pure: walk to `path`'s parent and write `''`
/// over a non-empty string there (several of these configs read presence, so
/// the key stays and reads as no secret). Answers whether anything changed.
///
/// ONLY A STRING IS A CIPHERTEXT. Every leaf the inventory lists is one; an
/// id that reaches an object or an array is a stale one — the decision
/// model's v1 `keySealed`, cleared from a page loaded before a save turned it
/// into the map of every host's key — and nulling it would delete every key
/// under it. It changes nothing.
fn clear_leaf(value: &mut serde_json::Value, path: &[&str]) -> bool {
    let Some((leaf, parents)) = path.split_last() else {
        return false;
    };
    let mut node: &mut serde_json::Value = value;
    for p in parents {
        match node.get_mut(*p) {
            Some(next) => node = next,
            None => return false,
        }
    }
    match node.get_mut(*leaf) {
        Some(serde_json::Value::String(s)) if !s.is_empty() => {
            s.clear();
            true
        }
        _ => false,
    }
}

/// Clear every row the probe reports as unreadable. Re-probes first, so what
/// is cleared is what is broken NOW — not what a stale page thought was
/// broken.
pub async fn clear_unreadable(
    pg: &PgPool,
    sb: &SecretBox,
    root: &talaria_config::SecretRoot,
) -> (Vec<String>, Vec<String>) {
    let health = secret_health(pg, sb, root).await;
    let mut cleared = Vec::new();
    let mut failed = Vec::new();
    let Some(list) = health.get("rows").and_then(|r| r.as_array()) else {
        return (cleared, failed);
    };
    for r in list {
        if r.get("state") != Some(&serde_json::json!("unreadable"))
            || r.get("clearable") != Some(&serde_json::json!(true))
        {
            continue;
        }
        let (Some(id), Some(label)) = (
            r.get("id").and_then(|v| v.as_str()),
            r.get("label").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        match clear_secret(pg, id).await {
            // One store refusing must not strand the rest — the operator came
            // here to get unstuck, and a partial clear beats an aborted one.
            Ok(true) => cleared.push(label.to_string()),
            Ok(false) => {}
            Err(_) => {
                tracing::error!("[secrets] clear failed {id}");
                failed.push(label.to_string());
            }
        }
    }
    (cleared, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sb() -> SecretBox {
        SecretBox::from_parts(
            [7u8; 32],
            std::collections::HashMap::from([(1u32, [9u8; 32])]),
            Some(1),
        )
    }

    #[test]
    fn a_leaf_clear_empties_one_ciphertext_and_never_a_map_of_them() {
        let mut v = json!({"v": 2, "keySealed": {"typesafe": "c1", "lab": "c2"}});
        // The stale v1 id, against a row a save turned into the map: nothing.
        assert!(!clear_leaf(&mut v, &["keySealed"]));
        assert_eq!(v["keySealed"], json!({"typesafe": "c1", "lab": "c2"}));
        // One host's key: that one, emptied, and the other untouched.
        assert!(clear_leaf(&mut v, &["keySealed", "typesafe"]));
        assert_eq!(v["keySealed"], json!({"typesafe": "", "lab": "c2"}));
        // Already empty, absent, or under a missing parent: no change.
        assert!(!clear_leaf(&mut v, &["keySealed", "typesafe"]));
        assert!(!clear_leaf(&mut v, &["keySealed", "gone"]));
        assert!(!clear_leaf(&mut v, &["nope", "x"]));
        // A v1 row's one string key clears as before.
        let mut v1 = json!({"provider": "jev", "keySealed": "c"});
        assert!(clear_leaf(&mut v1, &["keySealed"]));
        assert_eq!(v1["keySealed"], json!(""));
        // Arrays and numbers are not ciphertexts either.
        let mut odd = json!({"a": [1], "n": 3});
        assert!(!clear_leaf(&mut odd, &["a"]));
        assert!(!clear_leaf(&mut odd, &["n"]));
        assert_eq!(odd, json!({"a": [1], "n": 3}));
    }

    #[test]
    fn each_decision_host_key_is_its_own_row_and_links_to_its_host() {
        let sb = sb();
        let a = sb.seal("key-a").expect("seals");
        let b = sb.seal("key-b").expect("seals");
        let v2 = json!({"v": 2,
            "hosts": {
                "typesafe": {"preset": "typesafe", "label": "TypeSafe"},
                "lab": {"preset": "custom", "label": "Lab box"},
                "cleared": {"preset": "custom", "label": "Cleared"},
            },
            "keySealed": {"typesafe": a, "lab": b, "cleared": ""},
            "use": null});
        let rows = decide_key_rows(&sb, &v2, Some(1_000));
        let got: Vec<(&str, &str, &str, &str)> = rows
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap(),
                    r["label"].as_str().unwrap(),
                    r["href"].as_str().unwrap(),
                    r["state"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "setting:decide_config:keySealed.typesafe",
                    "Decision host key: TypeSafe",
                    "/models/decision?host=typesafe",
                    "ok"
                ),
                (
                    "setting:decide_config:keySealed.lab",
                    "Decision host key: Lab box",
                    "/models/decision?host=lab",
                    "ok"
                ),
            ],
            "an emptied seal is no key and has no row"
        );
        for r in &rows {
            assert_eq!(r["surface"], json!("Models → Decision models"));
            assert_eq!(r["clearable"], json!(true));
        }
        // A row not upgraded from v1 lists its one key until it is.
        let v1 = json!({"provider": "jev", "model": "jev-latest", "keySealed": a});
        let rows = decide_key_rows(&sb, &v1, None);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], json!("setting:decide_config:keySealed"));
        assert_eq!(rows[0]["label"], json!("Decision model API key"));
        // No key, no row; a seal that does not open reads unreadable.
        assert!(decide_key_rows(&sb, &json!({"provider": "off"}), None).is_empty());
        let broken =
            json!({"v": 2, "hosts": {"t": {"label": "T"}}, "keySealed": {"t": "v1:not:a:seal"}});
        assert_eq!(
            decide_key_rows(&sb, &broken, None)[0]["state"],
            json!("unreadable")
        );
    }
}
