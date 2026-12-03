// Package upkeep — keeping an installed package server current.
//
// An admin updates a package server from the MCP page: the server is asked
// where it came from and whether something newer is out (`check`), what an
// update would install (`preview`), and then updated, rebuilt or rolled back
// by a RUN the api owns (`start`). The run's state lives in the row, so it
// survives a reload, a closed tab and an api restart (`resume_runs`).
//
// WHERE A PACKAGE COMES FROM decides what "newer" means, asking the source
// itself rather than a mirror of it:
//   - a repository install (`package.source`, or the recipe of a build from
//     before sources were recorded): what the branch it follows points at
//     now, or the newest tag after the one it runs (talaria-mcp-source
//     `newest`); one installed at a commit follows nothing;
//   - an npm or PyPI package: the registry's latest release;
//   - an oci image: the newest version the library's mirror of the official
//     registry lists for the same image, or — for a tag that is not a
//     version (`latest`) — a digest that moved under the tag.
//
// A RUN, in phases the card shows (`upkeep.run.phase`):
//   preparing — work out what to install and build or pull it, while the
//               installed version keeps serving;
//   switching — swap the package document (the old one kept as `previous`);
//   verifying — start it and list its tools. A version that does not start
//               is rolled back to what ran before, automatically, and the
//               run says so.
// A heartbeat (`heartbeatAt`) says the run is alive; one left quiet for
// `STALE_MS` belonged to an api that stopped, and the package pass resumes
// it: a run that had not switched is closed as interrupted (nothing
// changed), one that had is verified again — and rolled back if it fails.
//
// Every run ends in a bell notice to whoever started it (every admin when
// Talaria did); the 6-hourly check (`register_mcp_upkeep_job`) tells the
// admins once per new release, and applies it itself on a server set to
// update automatically — never twice for a release that failed.
//
// NO MIGRATION: everything lives in the row's `package` document, beside
// what runs — `source`, `previous`, `autoUpdate`, `upkeep.check`,
// `upkeep.run` — written under the row lock (`pkg::mutate_package`), and
// stripped from anything a client posts.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value, json};
use sqlx::PgPool;
use talaria_agent_auth::now_ms;
use talaria_apps::lifecycle::PlatformCredentials;
use talaria_mcp_source::{LiveRegistries, RefKind, Registries, RepoBuild, Source};
use talaria_notify::{
    ActorKind, Coalesce, NotificationInput, NotifyActor, NotifyDeps, NotifyEntity, NotifyMeta,
    add_notification_with, entity, group_key, resolve_entity,
};
use talaria_realtime::RealtimeDeps;
use talaria_secretbox::SecretBox;

use crate::pkg::{
    Beat, HEARTBEAT, STALE_MS, SealedDoc, build_labels, check_run_flag, claim_stale_beat,
    gc_images, mutate_package, oci_ref, pull_digest, runtime_image, stop_pkg,
};
use crate::registry::{
    McpServer, ProbeState, get_mcp_server, list_mcp_servers, record_probe, refresh_mcp_tools,
};

/// A newer release of an installed package server is out (to the admins,
/// once per release).
pub const KIND_UPDATE_AVAILABLE: &str = "mcp_update_available";
/// An update, a rebuild, a roll back or an install's build finished.
pub const KIND_UPDATED: &str = "mcp_server_updated";
/// One of those failed (rolled back when it had switched).
pub const KIND_UPDATE_FAILED: &str = "mcp_update_failed";

const LOG: &str = "[mcp/upkeep]";

/// Where the MCP page lists package servers.
const HREF: &str = "/mcp/external";

// ── notices ──────────────────────────────────────────────────────────────────

/// The realtime fan-out the job registration hands over at boot; a notice
/// filed before then (or in a test) still lands — the row is the record.
static REALTIME: OnceLock<RealtimeDeps> = OnceLock::new();

fn notify_deps(pg: &PgPool) -> NotifyDeps {
    static QUIET: OnceLock<RealtimeDeps> = OnceLock::new();
    let realtime = REALTIME.get().cloned().unwrap_or_else(|| {
        QUIET
            .get_or_init(|| RealtimeDeps::publish_only(None))
            .clone()
    });
    NotifyDeps {
        pg: pg.clone(),
        realtime,
    }
}

/// File one notice about `server` to `to` (a user id), or to every admin.
async fn file_notice(
    pg: &PgPool,
    server: &McpServer,
    to: Option<&str>,
    input: &NotificationInput<'_>,
    group: String,
) {
    let deps = notify_deps(pg);
    let meta = NotifyMeta {
        group_key: Some(group),
        coalesce: Coalesce::Realert,
        entity: Some(NotifyEntity::new(entity::MCP_SERVER, server.id.as_str())),
        actor: Some(NotifyActor {
            kind: ActorKind::System,
            id: "mcp-upkeep".into(),
            label: "MCP updates".into(),
        }),
        ..Default::default()
    };
    let recipients = match to {
        Some(user) => vec![user.to_string()],
        None => crate::health::admin_ids(pg).await,
    };
    for user in recipients {
        if let Err(e) = add_notification_with(&deps, &user, input, &meta).await {
            tracing::warn!("{LOG} notice to {user} about {} failed: {e}", server.name);
        }
    }
}

/// How an install's build ended — `Ok(tools)` listed, or why it is not
/// running — told to whoever installed it (every admin when Talaria resumed
/// the build).
pub async fn notify_built(
    pg: &PgPool,
    server: &McpServer,
    to: Option<&str>,
    result: Result<usize, String>,
) {
    let href = HREF.to_string();
    match result {
        Ok(tools) => {
            let title = format!("{} is built and ready", server.label);
            let body = format!("{tools} tool(s)");
            let input = NotificationInput {
                kind: KIND_UPDATED,
                title: &title,
                body: Some(&body),
                href: Some(&href),
            };
            file_notice(pg, server, to, &input, group_key::mcp_upkeep(&server.id)).await;
        }
        Err(why) => {
            let title = format!("{} is not running", server.label);
            let input = NotificationInput {
                kind: KIND_UPDATE_FAILED,
                title: &title,
                body: Some(&why),
                href: Some(&href),
            };
            file_notice(pg, server, to, &input, group_key::mcp_upkeep(&server.id)).await;
        }
    }
}

// ── where a package comes from, in words ────────────────────────────────────

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Where a package came from in a repository: its recorded `source`, or — a
/// build from before sources were recorded — its recipe, which names the
/// same repository, folder and commit. None for a registry package.
pub fn source_of(package: &Value) -> Option<Source> {
    if let Some(s) = package.get("source").filter(|s| s.is_object())
        && let Ok(src) = Source::from_value(s)
    {
        return Some(src);
    }
    let b = RepoBuild::from_stored(package.get("build").filter(|b| b.is_object())?)?;
    let how = serde_json::to_value(b.recipe)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "dockerfile".into());
    Source::from_value(&json!({
        "url": b.url,
        "ref": b.git_ref,
        "path": b.path,
        "sha": b.sha,
        "how": how,
    }))
    .ok()
}

/// An image reference without its tag or digest. Pure.
fn image_repo(image: &str) -> &str {
    let image = image.split('@').next().unwrap_or(image);
    match image.rsplit_once(':') {
        Some((repo, tag)) if !tag.contains('/') => repo,
        _ => image,
    }
}

/// The name a registry release goes by in a sentence: an image's repository,
/// an npm or PyPI package's name as it is — a scoped npm name starts with
/// `@`, which `image_repo` would take for a digest. Pure.
fn release_name(package: &Value) -> &str {
    match str_at(package, "kind") {
        Some("oci") => image_repo(
            str_at(package, "image")
                .filter(|i| !i.is_empty())
                .or_else(|| str_at(package, "identifier"))
                .unwrap_or_default(),
        ),
        _ => str_at(package, "identifier").unwrap_or_default(),
    }
}

/// The tag an image reference names, if any. Pure.
fn tag_of(image: &str) -> Option<&str> {
    let image = image.split('@').next().unwrap_or(image);
    let last = image.rsplit('/').next()?;
    last.split_once(':').map(|(_, tag)| tag)
}

/// What a package runs, in a few words: `main@abc1234`, `v1.2.0`, `2.2.2`,
/// `ghcr.io/x/y:1.0`. Pure.
pub fn package_label(package: &Value) -> String {
    if let Some(src) = source_of(package) {
        return src.current_label();
    }
    match str_at(package, "kind") {
        Some("npm") | Some("pypi") => str_at(package, "version").unwrap_or("latest").to_string(),
        Some("oci") => oci_ref(
            str_at(package, "image").unwrap_or_default(),
            str_at(package, "version"),
        ),
        _ => String::new(),
    }
}

/// What a roll back would restore, in words. A rebuild (or a re-pull)
/// keeps the same commit or version as its roll back target, so the label
/// says which build it is rather than repeat what runs now. Pure.
pub fn previous_label(package: &Value) -> Option<String> {
    let prev = package.get("previous").filter(|p| p.is_object())?;
    let label = package_label(prev);
    if label != package_label(package) {
        return Some(label);
    }
    Some(if prev.get("build").is_some_and(Value::is_object) {
        format!("{label}, the build before")
    } else {
        format!("{label}, the image before")
    })
}

/// What a package follows for its updates, in words. Pure.
pub fn tracks_label(package: &Value) -> String {
    if let Some(src) = source_of(package) {
        return src.tracks();
    }
    let id = str_at(package, "identifier").unwrap_or_default();
    match str_at(package, "kind") {
        Some("npm") => format!("npm {id}"),
        Some("pypi") => format!("PyPI {id}"),
        Some("oci") => image_repo(str_at(package, "image").unwrap_or(id)).to_string(),
        _ => String::new(),
    }
}

/// The `upkeep` member of a server on the wire (§ the MCP page): what it
/// runs, what it follows, whether it can update, the last check, the run in
/// flight or the last one, what a roll back would restore. Null for a
/// server that is not a package. Pure.
pub fn upkeep_wire(package: Option<&Value>) -> Value {
    let Some(package) = package.filter(|p| p.is_object()) else {
        return Value::Null;
    };
    let src = source_of(package);
    let kind = str_at(package, "kind").unwrap_or_default();
    let (updatable, why) = match &src {
        Some(s) if matches!(s.ref_kind(), RefKind::Commit) => (
            false,
            Some("Pinned to a commit — follow a branch or tag to get updates"),
        ),
        Some(_) => (true, None),
        None if matches!(kind, "npm" | "pypi") && str_at(package, "version").is_none() => {
            (false, Some("Runs the newest release every time it starts"))
        }
        None if matches!(kind, "npm" | "pypi" | "oci") => (true, None),
        None => (false, Some("Nothing here to update")),
    };
    let check = package
        .pointer("/upkeep/check")
        .filter(|c| c.is_object())
        .map(|c| {
            let mut out = Map::new();
            out.insert(
                "checkedAt".into(),
                c.get("checkedAt").cloned().unwrap_or(Value::Null),
            );
            if let Some(a) = c.get("available").filter(|a| a.is_object()) {
                out.insert(
                    "available".into(),
                    json!({ "label": a.get("label"), "compareUrl": a.get("compareUrl") }),
                );
            }
            if let Some(e) = c.get("error").filter(|e| !e.is_null()) {
                out.insert("error".into(), e.clone());
            }
            Value::Object(out)
        });
    let run = package
        .pointer("/upkeep/run")
        .filter(|r| r.is_object())
        .map(|r| {
            let mut out = Map::new();
            for key in [
                "kind",
                "phase",
                "target",
                "startedAt",
                "finishedAt",
                "error",
                "tools",
                "rolledBack",
            ] {
                if let Some(v) = r.get(key).filter(|v| !v.is_null()) {
                    out.insert(key.into(), v.clone());
                }
            }
            Value::Object(out)
        });
    let previous = previous_label(package);
    json!({
        "current": package_label(package),
        "tracks": tracks_label(package),
        "updatable": updatable,
        "why": why,
        "check": check,
        "run": run,
        "previous": previous,
        "autoUpdate": package.get("autoUpdate").and_then(Value::as_bool).unwrap_or(false),
        "canRebuild": package.get("build").is_some_and(Value::is_object) || kind == "oci",
    })
}

/// The NAMES of a package's sealed env, never a value (admins only on the
/// wire). An unreadable seal lists none.
pub fn env_keys(sb: &SecretBox, env_enc: Option<&str>) -> Vec<String> {
    env_enc
        .and_then(|e| SealedDoc::open(sb, e))
        .map(|d| d.env.keys().cloned().collect())
        .unwrap_or_default()
}

/// An environment variable name a container takes: letters, digits and `_`,
/// not starting with a digit, at most 120. Pure.
pub fn env_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn obj_mut<'a>(doc: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let slot = doc.entry(key).or_insert_with(|| Value::Object(Map::new()));
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    match slot {
        Value::Object(m) => m,
        _ => unreachable!("replaced by an object above"),
    }
}

// ── configuration after install ─────────────────────────────────────────────

/// A configuration change to a package server (PUT /api/mcp/servers/{id}).
#[derive(Default)]
pub struct Configure {
    /// `{NAME: "value"}` sets, `{NAME: null}` removes, the rest kept.
    pub env: Option<Map<String, Value>>,
    /// Run-argument fills by declaration index, the same way.
    pub args: Option<Map<String, Value>>,
    pub auto_update: Option<bool>,
}

/// Apply `c`. The sealed env and fills are opened, merged and sealed again
/// under the row lock; the server restarts with them (here at once, and on
/// every other api at its next call — the fingerprint moved). Ok(true) =
/// what runs changed.
pub async fn configure(
    pg: &PgPool,
    sb: &SecretBox,
    server: &McpServer,
    c: &Configure,
) -> Result<bool, String> {
    let package = server
        .package
        .as_ref()
        .ok_or("this is not a package server")?;
    if let Some(env) = &c.env
        && let Some(bad) = env.keys().find(|k| !env_name_ok(k))
    {
        return Err(format!(
            "\"{bad}\" is not an environment variable name (letters, digits and _, not starting with a digit)"
        ));
    }
    if let Some(args) = &c.args {
        let declared = package
            .get("runArgs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (k, v) in args {
            let idx: usize = k
                .parse()
                .map_err(|_| "Invalid input: expected a numeric run-arg index".to_string())?;
            let Some(fill) = v.as_str() else {
                continue; // a removal
            };
            if let Some(arg) = declared.get(idx)
                && arg.get("type").and_then(Value::as_str) == Some("named")
            {
                let flag = arg.get("name").and_then(Value::as_str).unwrap_or_default();
                check_run_flag(flag, Some(fill))?;
            }
        }
    }
    let mut restart = false;
    if c.env.is_some() || c.args.is_some() {
        merge_env(pg, sb, &server.id, c.env.as_ref(), c.args.as_ref()).await?;
        restart = true;
    }
    if let Some(on) = c.auto_update {
        mutate_package(pg, &server.id, |doc| {
            doc.insert("autoUpdate".into(), Value::Bool(on));
            true
        })
        .await?;
    }
    if restart {
        stop_pkg(&server.name).await;
    }
    Ok(restart)
}

/// Merge env (`{NAME: "v"}` sets, null removes) and run-argument fills into
/// the row's sealed document, under its row lock. A seal this instance
/// cannot open holds nothing anyone can use (a spawn reads it as empty), so
/// the merge starts over from nothing, as the org-header merge does. Answers
/// the env names now set.
pub async fn merge_env(
    pg: &PgPool,
    sb: &SecretBox,
    server_id: &str,
    env: Option<&Map<String, Value>>,
    args: Option<&Map<String, Value>>,
) -> Result<Vec<String>, String> {
    let mut tx = pg.begin().await.map_err(|e| e.to_string())?;
    let row: Option<(Option<String>,)> =
        sqlx::query_as("select env_enc from mcp_servers where id::text = $1 for update")
            .bind(server_id)
            .fetch_optional(tx.as_mut())
            .await
            .map_err(|e| e.to_string())?;
    let Some((enc,)) = row else {
        return Err("not found".into());
    };
    let mut doc = match enc.as_deref() {
        None => SealedDoc::default(),
        Some(e) => SealedDoc::open(sb, e).unwrap_or_else(|| {
            tracing::warn!(
                "{LOG} the sealed env of {server_id} does not open with this instance's key; starting it over"
            );
            SealedDoc::default()
        }),
    };
    for (k, v) in env.into_iter().flatten() {
        match v {
            Value::String(s) => {
                doc.env.insert(k.clone(), s.clone());
            }
            Value::Null => {
                doc.env.remove(k);
            }
            _ => {}
        }
    }
    for (k, v) in args.into_iter().flatten() {
        let Ok(idx) = k.parse::<usize>() else {
            continue;
        };
        match v {
            Value::String(s) => {
                doc.args.insert(idx, s.clone());
            }
            Value::Null => {
                doc.args.remove(&idx);
            }
            _ => {}
        }
    }
    let env_map: Map<String, Value> = doc
        .env
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    let sealed = SealedDoc::seal(sb, env_map, doc.args.clone())?;
    sqlx::query("update mcp_servers set env_enc = $2, updated_at = now() where id::text = $1")
        .bind(server_id)
        .bind(&sealed)
        .execute(tx.as_mut())
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(doc.env.keys().cloned().collect())
}

// ── is something newer out? ─────────────────────────────────────────────────

/// A newer release, as a check found it.
#[derive(Clone, Debug, PartialEq)]
pub struct Available {
    /// In words: `main@def5678`, `v1.3.0`, `2.3.0`.
    pub label: String,
    /// What an update installs: a commit, a version, or `digest:<sha256:…>`.
    pub target: String,
    pub compare_url: Option<String>,
}

/// Does a version string read like one (`1.2`, `v1.2`)? A tag that does
/// not (`latest`, `main`) moves under its name instead. Pure.
fn looks_like_version(v: &str) -> bool {
    v.strip_prefix('v')
        .unwrap_or(v)
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
}

/// The newest of `versions` that is newer than `current`, by version order.
/// Pure.
fn newest_after(versions: impl IntoIterator<Item = String>, current: &str) -> Option<String> {
    versions
        .into_iter()
        .filter(|v| talaria_mcp_source::version_newer(v, current))
        .fold(None, |best: Option<String>, v| match best {
            Some(b) if !talaria_mcp_source::version_newer(&v, &b) => Some(b),
            _ => Some(v),
        })
}

/// What the registry says a tag points at now (`docker buildx imagetools`,
/// no pull).
async fn remote_digest(reference: &str) -> Result<String, String> {
    let (out, _) = talaria_fleet_docker::docker(
        &[
            "buildx",
            "imagetools",
            "inspect",
            reference,
            "--format",
            "{{json .Manifest}}",
        ],
        std::time::Duration::from_secs(60),
    )
    .await?;
    serde_json::from_str::<Value>(out.trim())
        .ok()
        .and_then(|v| v.get("digest").and_then(Value::as_str).map(str::to_string))
        .ok_or_else(|| format!("the registry named no digest for {reference}"))
}

async fn oci_newer(pg: &PgPool, package: &Value) -> Result<Option<Available>, String> {
    let image = str_at(package, "image").unwrap_or_default();
    let repo = image_repo(image);
    let current = str_at(package, "version").or_else(|| tag_of(image));
    if let Some(cur) = current.filter(|v| looks_like_version(v)) {
        // The versions the official registry lists for this image.
        let rows: Vec<(Option<String>,)> = sqlx::query_as(
            "select entry->'package'->>'version' from mcp_library_entries \
              where entry->'package'->>'kind' = 'oci' and entry->'package'->>'image' = $1",
        )
        .bind(repo)
        .fetch_all(pg)
        .await
        .map_err(|e| e.to_string())?;
        let newest = newest_after(rows.into_iter().filter_map(|(v,)| v), cur);
        return Ok(newest.map(|v| Available {
            label: v.clone(),
            target: v,
            compare_url: None,
        }));
    }
    // A tag that is not a version moves under its name: compare digests.
    let reference = oci_ref(image, current);
    let remote = remote_digest(&reference).await?;
    let pinned = str_at(package, "imageDigest")
        .and_then(|d| d.split('@').nth(1))
        .unwrap_or_default();
    Ok((remote != pinned).then(|| Available {
        label: format!("a newer {reference}"),
        target: format!("digest:{remote}"),
        compare_url: None,
    }))
}

/// Ask where the package comes from whether something newer is out. Ok(None)
/// = up to date, or nothing to follow (a commit pin, an unpinned registry
/// package). Err = the source did not answer.
pub async fn find_newer(
    pg: &PgPool,
    sb: &SecretBox,
    package: &Value,
) -> Result<Option<Available>, String> {
    if let Some(src) = source_of(package) {
        let creds = PlatformCredentials {
            pg,
            sb,
            actor: "talaria",
        };
        return Ok(talaria_mcp_source::newest(&creds, &src)
            .await?
            .map(|n| Available {
                compare_url: src.compare_url(&n.sha),
                target: n.sha,
                label: n.label,
            }));
    }
    let id = str_at(package, "identifier").unwrap_or_default();
    let current = str_at(package, "version");
    match str_at(package, "kind") {
        Some("npm") => {
            let Some(current) = current else {
                return Ok(None);
            };
            let doc = LiveRegistries
                .npm(id, "latest")
                .await
                .ok_or_else(|| format!("npm did not answer for {id}"))?;
            let latest = doc
                .get("version")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("npm names no latest release of {id}"))?;
            Ok(
                newest_after([latest.to_string()], current).map(|v| Available {
                    label: v.clone(),
                    target: v,
                    compare_url: None,
                }),
            )
        }
        Some("pypi") => {
            let Some(current) = current else {
                return Ok(None);
            };
            let doc = LiveRegistries
                .pypi(id, None)
                .await
                .ok_or_else(|| format!("PyPI did not answer for {id}"))?;
            let latest = doc
                .pointer("/info/version")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("PyPI names no latest release of {id}"))?;
            Ok(
                newest_after([latest.to_string()], current).map(|v| Available {
                    label: v.clone(),
                    target: v,
                    compare_url: None,
                }),
            )
        }
        Some("oci") => oci_newer(pg, package).await,
        _ => Ok(None),
    }
}

/// Run a check now and keep its answer on the row (`upkeep.check`). Answers
/// the package document as written.
pub async fn check(pg: &PgPool, sb: &SecretBox, server_id: &str) -> Result<Value, String> {
    let server = get_mcp_server(pg, server_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("not found")?;
    let package = server.package.ok_or("this is not a package server")?;
    let found = find_newer(pg, sb, &package).await;
    if let Err(e) = &found {
        tracing::info!("{LOG} checking {} failed: {e}", server.name);
    }
    let now = now_ms();
    let written = mutate_package(pg, &server.id, |doc| {
        let upkeep = obj_mut(doc, "upkeep");
        let prior = upkeep.get("check").cloned().unwrap_or(Value::Null);
        let mut check = Map::new();
        check.insert("checkedAt".into(), json!(now));
        match &found {
            Ok(Some(a)) => {
                check.insert(
                    "available".into(),
                    json!({ "label": a.label, "target": a.target, "compareUrl": a.compare_url }),
                );
            }
            Ok(None) => {}
            Err(e) => {
                check.insert("error".into(), json!(e));
            }
        }
        // What the admins were told, and what failed on its own, outlive
        // the check that found them.
        for keep in ["notified", "failedTarget"] {
            if let Some(v) = prior.get(keep).filter(|v| !v.is_null()) {
                check.insert(keep.into(), v.clone());
            }
        }
        upkeep.insert("check".into(), Value::Object(check));
        true
    })
    .await?;
    written.ok_or_else(|| "the server is gone".to_string())
}

// ── what an update would install ────────────────────────────────────────────

/// What an update would install.
pub struct Plan {
    /// The package document it would run, normalized like an install's.
    pub package: Value,
    /// In words.
    pub label: String,
    /// A commit, a version or `digest:…` — the check's `target`.
    pub target: String,
    pub up_to_date: bool,
    /// A repository install: how the repository runs at that commit.
    pub how: Option<String>,
    pub notes: Vec<String>,
    pub compare_url: Option<String>,
    /// False when the package is a registry package no provenance ties to
    /// the repository (a person must look before it runs; Talaria never
    /// applies one on its own).
    pub verified: bool,
    /// The new package is the same registry package at an OLDER version
    /// (a newer commit can declare an older release): the preview says so,
    /// and Talaria never applies one on its own.
    pub downgrade: bool,
}

/// A package document without what describes its upkeep rather than what
/// runs: the pull state, the roll back, the bookkeeping. Pure.
fn runnable_copy(package: &Value) -> Value {
    let mut doc = package.as_object().cloned().unwrap_or_default();
    for key in ["previous", "upkeep", "pull", "autoUpdate"] {
        doc.remove(key);
    }
    Value::Object(doc)
}

/// A package document a repository answered, made ready to install the way
/// the install POST makes one: kind and transport checked, every declared
/// docker flag through the allowlist, a recipe checked and its image named
/// from it, the upkeep fields dropped, its source attached.
pub fn normalize_candidate(pkg: &Value, source: Option<Value>) -> Result<Value, String> {
    let mut doc = pkg
        .as_object()
        .cloned()
        .ok_or("the repository's package is not a document")?;
    let kind = doc
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if !matches!(kind.as_str(), "npm" | "pypi" | "oci") {
        return Err(format!(
            "a package of kind \"{kind}\" is not one Talaria runs"
        ));
    }
    let transport = doc
        .get("transport")
        .and_then(Value::as_str)
        .unwrap_or("stdio");
    if !matches!(transport, "stdio" | "http") {
        return Err(format!(
            "a package speaking \"{transport}\" is not one Talaria runs"
        ));
    }
    match doc.get("runArgs").and_then(Value::as_array) {
        Some(args) => {
            for arg in args {
                if arg.get("type").and_then(Value::as_str) == Some("named") {
                    let flag = arg.get("name").and_then(Value::as_str).unwrap_or_default();
                    let declared = arg
                        .get("default")
                        .and_then(Value::as_str)
                        .or_else(|| arg.get("value").and_then(Value::as_str));
                    check_run_flag(flag, declared)?;
                }
            }
        }
        None => {
            doc.insert("runArgs".into(), json!([]));
        }
    }
    if !doc.get("declaredEnv").is_some_and(Value::is_array) {
        doc.insert("declaredEnv".into(), json!([]));
    }
    if let Some(b) = doc.get("build").filter(|b| b.is_object()).cloned() {
        if kind != "oci" {
            return Err("a package built from a repository is an oci image".into());
        }
        let build = RepoBuild::from_value(&b)?;
        let image = build.image();
        doc.insert("identifier".into(), Value::String(image.clone()));
        doc.insert("image".into(), Value::String(image));
        doc.insert("version".into(), Value::Null);
        doc.insert(
            "build".into(),
            serde_json::to_value(&build).map_err(|e| e.to_string())?,
        );
    }
    for key in ["pull", "previous", "upkeep", "autoUpdate", "imageDigest"] {
        doc.remove(key);
    }
    if let Some(s) = source {
        doc.insert("source".into(), s);
    }
    Ok(Value::Object(doc))
}

/// When `next` runs the same npm / PyPI package as `now` at an older
/// version, the sentence that says so. Pure.
fn older_release(now: &Value, next: &Value) -> Option<String> {
    let same = str_at(now, "kind") == str_at(next, "kind")
        && str_at(now, "identifier") == str_at(next, "identifier")
        && matches!(str_at(now, "kind"), Some("npm" | "pypi"));
    let (Some(running), Some(would)) = (str_at(now, "version"), str_at(next, "version")) else {
        return None;
    };
    (same && talaria_mcp_source::version_newer(running, would)).then(|| {
        format!(
            "This would install {} {would}, OLDER than the {running} running now: the repository at that commit declares {would}",
            str_at(next, "identifier").unwrap_or_default()
        )
    })
}

/// Work out what an update of `package` would install — following `git_ref`
/// instead of what it follows now, for a repository install.
pub async fn plan_update(
    pg: &PgPool,
    sb: &SecretBox,
    package: &Value,
    git_ref: Option<&str>,
    actor: &str,
) -> Result<Plan, String> {
    if let Some(src) = source_of(package) {
        let creds = PlatformCredentials { pg, sb, actor };
        // A ref the admin names is read as asked. Otherwise the source says
        // what is newest — the same branch's head, or for a tag a NEWER tag:
        // reading the installed tag again would find nothing to move to.
        let wanted = match git_ref {
            Some(r) => Some(r.to_string()),
            None => match talaria_mcp_source::newest(&creds, &src).await? {
                Some(n) => n.git_ref,
                None => {
                    return Ok(Plan {
                        package: runnable_copy(package),
                        label: src.current_label(),
                        target: src.sha.clone(),
                        up_to_date: true,
                        how: Some(src.how.clone()),
                        notes: Vec::new(),
                        compare_url: None,
                        verified: true,
                        downgrade: false,
                    });
                }
            },
        };
        let ref_changed = wanted != src.git_ref;
        // The stored source re-read directly: a folder link would put the
        // ref in the URL, where a ref with a `/` cannot ride.
        let link = src.repo_link(wanted.as_deref())?;
        let found = talaria_mcp_source::resolve_link(&creds, &LiveRegistries, link).await?;
        let mut notes = found.notes.clone();
        if !found.verified {
            notes.push(
                "Nothing proves the package this would install was published from this repository (no provenance names it) — check it before you update."
                    .into(),
            );
        }
        let Some(pkg) = found.entry.package.as_ref() else {
            return Err(format!(
                "at {} the repository answers a hosted server, not something Talaria runs — add it as a remote server instead",
                &found.sha[..found.sha.len().min(7)]
            ));
        };
        let source = serde_json::to_value(&found.source).map_err(|e| e.to_string())?;
        let candidate = normalize_candidate(
            &serde_json::to_value(pkg).map_err(|e| e.to_string())?,
            Some(source),
        )?;
        let downgrade = older_release(package, &candidate);
        if let Some(note) = &downgrade {
            notes.insert(0, note.clone());
        }
        return Ok(Plan {
            package: candidate,
            label: found.source.current_label(),
            up_to_date: !ref_changed && found.sha == src.sha,
            compare_url: src.compare_url(&found.sha),
            target: found.sha.clone(),
            how: Some(found.how.as_str().to_string()),
            notes,
            verified: found.verified,
            downgrade: downgrade.is_some(),
        });
    }
    if git_ref.is_some() {
        return Err("only a server installed from a repository follows a branch or tag".into());
    }
    let base = runnable_copy(package);
    let Some(a) = find_newer(pg, sb, package).await? else {
        return Ok(Plan {
            package: base,
            label: package_label(package),
            target: String::new(),
            up_to_date: true,
            how: None,
            notes: Vec::new(),
            compare_url: None,
            verified: true,
            downgrade: false,
        });
    };
    let mut next = base;
    if let Some(doc) = next.as_object_mut() {
        if a.target.starts_with("digest:") {
            // The same tag, moved: the pull pins the digest it now names.
            doc.remove("imageDigest");
        } else {
            doc.insert("version".into(), json!(a.target));
            if str_at(package, "kind") == Some("oci") {
                let repo = image_repo(str_at(package, "image").unwrap_or_default()).to_string();
                doc.insert("identifier".into(), json!(format!("{repo}:{}", a.target)));
                doc.insert("image".into(), json!(repo));
                doc.remove("imageDigest");
            }
        }
    }
    // What the NEW release declares: the copy above still carries the
    // installed release's credentials. The marketplace mirror lists a
    // release's declarations when it lists the release.
    let mut notes = Vec::new();
    if !a.target.starts_with("digest:") {
        match release_declared_env(pg, package, &a.target).await {
            Some(declared) => {
                if let Some(doc) = next.as_object_mut() {
                    doc.insert("declaredEnv".into(), declared);
                }
            }
            None => notes.push(format!(
                "The marketplace does not list {} {}, so the settings it reads are not known here: if it needs one this server lacks, it will not start and the update rolls back on its own",
                release_name(package),
                a.target
            )),
        }
    }
    Ok(Plan {
        package: next,
        label: a.label,
        target: a.target,
        up_to_date: false,
        how: None,
        notes,
        compare_url: a.compare_url,
        verified: true,
        downgrade: false,
    })
}

/// The environment a registry release declares, from the marketplace
/// mirror's entry for exactly that release of this package: npm and PyPI by
/// name, an image by its repository (an npm or PyPI entry's image is empty,
/// so matching on it would take any package's entry at that version). None
/// when the mirror does not list it.
pub async fn release_declared_env(pg: &PgPool, package: &Value, version: &str) -> Option<Value> {
    let kind = str_at(package, "kind")?;
    let key = match kind {
        "oci" => image_repo(
            str_at(package, "image")
                .filter(|i| !i.is_empty())
                .or_else(|| str_at(package, "identifier"))?,
        ),
        "npm" | "pypi" => str_at(package, "identifier")?,
        _ => return None,
    };
    if key.is_empty() {
        return None;
    }
    let sql = if kind == "oci" {
        "select entry->'package'->'declaredEnv' from mcp_library_entries \
          where entry->'package'->>'kind' = $1 and entry->'package'->>'image' = $2 \
            and entry->'package'->>'version' = $3 limit 1"
    } else {
        "select entry->'package'->'declaredEnv' from mcp_library_entries \
          where entry->'package'->>'kind' = $1 and entry->'package'->>'identifier' = $2 \
            and entry->'package'->>'version' = $3 limit 1"
    };
    let row: Option<(Option<Value>,)> = sqlx::query_as(sql)
        .bind(kind)
        .bind(key)
        .bind(version)
        .fetch_optional(pg)
        .await
        .ok()
        .flatten();
    row.and_then(|(declared,)| declared).filter(Value::is_array)
}

/// What the update dialog shows before anything runs: from and to, what
/// changed in how it runs, the notes, and the credentials the new version
/// declares that this server has not been given.
pub async fn preview(
    pg: &PgPool,
    sb: &SecretBox,
    server: &McpServer,
    git_ref: Option<&str>,
    actor: &str,
) -> Result<Value, String> {
    let package = server
        .package
        .as_ref()
        .ok_or("this is not a package server")?;
    let plan = plan_update(pg, sb, package, git_ref, actor).await?;
    let set: HashSet<String> = env_keys(sb, server.env_enc.as_deref())
        .into_iter()
        .collect();
    let needs_env: Vec<Value> = plan
        .package
        .get("declaredEnv")
        .and_then(Value::as_array)
        .map(|declared| {
            declared
                .iter()
                .filter(|d| {
                    d.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| !set.contains(n))
                })
                .map(|d| {
                    json!({
                        "name": d.get("name"),
                        "description": d.get("description"),
                        "isRequired": d.get("isRequired").and_then(Value::as_bool).unwrap_or(false),
                        "isSecret": d.get("isSecret").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let how_now = source_of(package).map(|s| s.how);
    let how_changed = match (&how_now, &plan.how) {
        (Some(a), Some(b)) if a != b => json!({ "from": a, "to": b }),
        _ => Value::Null,
    };
    Ok(json!({
        "from": package_label(package),
        "to": plan.label,
        "upToDate": plan.up_to_date,
        "compareUrl": plan.compare_url,
        "how": plan.how,
        "howChanged": how_changed,
        "notes": plan.notes,
        "needsEnv": needs_env,
        "tracks": tracks_label(&plan.package),
    }))
}

// ── runs ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    /// To the newest release (or what a new ref points at).
    Update,
    /// The same release again: a build's base image refreshed, an image
    /// re-pulled, a registry package restarted.
    Rebuild,
    /// Back to what ran before the last change.
    Rollback,
}

impl RunKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RunKind::Update => "update",
            RunKind::Rebuild => "rebuild",
            RunKind::Rollback => "rollback",
        }
    }

    fn of(s: &str) -> RunKind {
        match s {
            "rebuild" => RunKind::Rebuild,
            "rollback" => RunKind::Rollback,
            _ => RunKind::Update,
        }
    }
}

/// Who started a run: the name the git login is spent as, and who hears how
/// it ended (None = Talaria, and every admin hears).
#[derive(Clone, Debug)]
pub struct Actor {
    pub label: String,
    pub user_id: Option<String>,
}

impl Actor {
    pub fn talaria() -> Actor {
        Actor {
            label: "talaria".into(),
            user_id: None,
        }
    }
}

/// What a run was asked for.
#[derive(Clone, Debug, Default)]
pub struct RunRequest {
    /// Follow this branch, tag or commit from now on (repository installs).
    pub git_ref: Option<String>,
    /// Credentials the new version asks for, added before it starts.
    pub env: Map<String, Value>,
}

/// Why a run did not start.
#[derive(Debug)]
pub enum StartError {
    NotFound,
    /// A run is already in flight on this server.
    Busy,
    /// The request cannot be met (the sentence says why).
    Refused(String),
    Failed(String),
}

impl StartError {
    pub fn message(&self) -> String {
        match self {
            StartError::NotFound => "not found".into(),
            StartError::Busy => "an update is already running".into(),
            StartError::Refused(m) | StartError::Failed(m) => m.clone(),
        }
    }
}

const LIVE_PHASES: [&str; 3] = ["preparing", "switching", "verifying"];

fn run_of(doc: &Map<String, Value>) -> Option<&Map<String, Value>> {
    doc.get("upkeep")?.get("run")?.as_object()
}

fn run_mut<'a>(
    doc: &'a mut Map<String, Value>,
    run_id: &str,
) -> Option<&'a mut Map<String, Value>> {
    let run = doc.get_mut("upkeep")?.get_mut("run")?.as_object_mut()?;
    (run.get("id").and_then(Value::as_str) == Some(run_id)).then_some(run)
}

/// Is a run in flight on this document — in a live phase, its heartbeat
/// renewed within `STALE_MS`? Pure.
fn run_active(doc: &Map<String, Value>, now: i64) -> bool {
    let Some(run) = run_of(doc) else {
        return false;
    };
    let phase = run.get("phase").and_then(Value::as_str).unwrap_or_default();
    let beat = run.get("heartbeatAt").and_then(Value::as_i64).unwrap_or(0);
    LIVE_PHASES.contains(&phase) && now - beat < STALE_MS
}

/// Start a run on one server: claimed on the row (one at a time per server,
/// across every api), then driven in the background. Answers the server's
/// `upkeep` as the claim left it.
pub async fn start(
    pg: &PgPool,
    sb: &SecretBox,
    server_id: &str,
    kind: RunKind,
    req: RunRequest,
    actor: Actor,
) -> Result<Value, StartError> {
    let server = get_mcp_server(pg, server_id)
        .await
        .map_err(|e| StartError::Failed(e.to_string()))?
        .ok_or(StartError::NotFound)?;
    let Some(package) = server.package.clone() else {
        return Err(StartError::Refused("this is not a package server".into()));
    };
    let previous = package.get("previous").filter(|p| p.is_object());
    if kind == RunKind::Rollback && previous.is_none() {
        return Err(StartError::Refused("nothing to roll back to".into()));
    }
    if req.git_ref.is_some() && source_of(&package).is_none() {
        return Err(StartError::Refused(
            "only a server installed from a repository follows a branch or tag".into(),
        ));
    }
    if let Some(bad) = req.env.keys().find(|k| !env_name_ok(k)) {
        return Err(StartError::Refused(format!(
            "\"{bad}\" is not an environment variable name"
        )));
    }
    let target = match kind {
        RunKind::Rollback => previous_label(&package).unwrap_or_default(),
        RunKind::Rebuild => package_label(&package),
        RunKind::Update => package
            .pointer("/upkeep/check/available/label")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| "the newest release".into()),
    };
    let run_id = uuid::Uuid::new_v4().to_string();
    let now = now_ms();
    let written = mutate_package(pg, &server.id, |doc| {
        if run_active(doc, now) {
            return false;
        }
        obj_mut(doc, "upkeep").insert(
            "run".into(),
            json!({
                "id": run_id,
                "kind": kind.as_str(),
                "phase": "preparing",
                "target": target,
                "actor": actor.label,
                "userId": actor.user_id,
                "startedAt": now,
                "heartbeatAt": now,
            }),
        );
        true
    })
    .await
    .map_err(StartError::Failed)?;
    let Some(doc) = written else {
        return Err(StartError::Busy);
    };
    let (pg, sb, id) = (pg.clone(), sb.clone(), server.id.clone());
    tokio::spawn(async move {
        execute(pg, sb, id, run_id, kind, req, actor).await;
    });
    Ok(upkeep_wire(Some(&doc)))
}

/// How a run ended.
enum Outcome {
    Done {
        target: String,
        tools: usize,
    },
    /// Already the newest: nothing switched.
    Unchanged {
        target: String,
    },
    Failed {
        target: String,
        key: String,
        error: String,
        rolled_back: bool,
    },
}

fn failed(target: &str, key: &str, error: String) -> Outcome {
    Outcome::Failed {
        target: target.to_string(),
        key: key.to_string(),
        error,
        rolled_back: false,
    }
}

/// Renew a run's heartbeat while it is the row's run.
fn run_heartbeat(pg: PgPool, server_id: String, run_id: String) -> Beat {
    Beat::spawn(async move {
        loop {
            tokio::time::sleep(HEARTBEAT).await;
            let beat = mutate_package(&pg, &server_id, |doc| match run_mut(doc, &run_id) {
                Some(run) => {
                    run.insert("heartbeatAt".into(), json!(now_ms()));
                    true
                }
                None => false,
            })
            .await;
            if let Err(e) = beat {
                tracing::warn!("{LOG} run heartbeat of {server_id} failed: {e}");
            }
        }
    })
}

/// Write into the run's record, if it is still this run.
async fn set_run(
    pg: &PgPool,
    server_id: &str,
    run_id: &str,
    change: impl FnOnce(&mut Map<String, Value>),
) {
    let written = mutate_package(pg, server_id, |doc| match run_mut(doc, run_id) {
        Some(run) => {
            change(run);
            run.insert("heartbeatAt".into(), json!(now_ms()));
            true
        }
        None => false,
    })
    .await;
    if let Err(e) = written {
        tracing::warn!("{LOG} run record of {server_id} not written: {e}");
    }
}

async fn execute(
    pg: PgPool,
    sb: SecretBox,
    server_id: String,
    run_id: String,
    kind: RunKind,
    req: RunRequest,
    actor: Actor,
) {
    let _beat = run_heartbeat(pg.clone(), server_id.clone(), run_id.clone());
    let outcome = drive(&pg, &sb, &server_id, &run_id, kind, &req, &actor).await;
    conclude(&pg, &server_id, &run_id, kind, &actor, outcome).await;
}

async fn drive(
    pg: &PgPool,
    sb: &SecretBox,
    server_id: &str,
    run_id: &str,
    kind: RunKind,
    req: &RunRequest,
    actor: &Actor,
) -> Outcome {
    let server = match get_mcp_server(pg, server_id).await {
        Ok(Some(s)) => s,
        _ => return failed("", "", "the server is gone".into()),
    };
    let Some(current) = server.package.clone() else {
        return failed("", "", "this is not a package server".into());
    };
    // 1. What to install.
    let (mut candidate, target, key, fresh_base) = match kind {
        RunKind::Update => {
            match plan_update(pg, sb, &current, req.git_ref.as_deref(), &actor.label).await {
                Ok(plan) if plan.up_to_date => {
                    return Outcome::Unchanged { target: plan.label };
                }
                Ok(plan) if plan.downgrade && actor.user_id.is_none() => {
                    return failed(
                        &plan.label,
                        &plan.target,
                        "not updated automatically: it would install an older release than the one running; an admin can update it from the MCP page".into(),
                    );
                }
                Ok(plan) if !plan.verified && actor.user_id.is_none() => {
                    return failed(
                    &plan.label,
                    &plan.target,
                    "not updated automatically: nothing proves the new package comes from this repository; an admin can update it from the MCP page".into(),
                );
                }
                Ok(plan) => (plan.package, plan.label, plan.target, false),
                Err(e) => return failed("the newest release", "", e),
            }
        }
        RunKind::Rebuild => {
            let mut doc = runnable_copy(&current);
            // A pulled image is pulled again by its tag, not its old digest.
            if doc.get("build").is_none_or(Value::is_null)
                && let Some(o) = doc.as_object_mut()
            {
                o.remove("imageDigest");
            }
            (doc, package_label(&current), String::new(), true)
        }
        RunKind::Rollback => match current.get("previous").filter(|p| p.is_object()) {
            Some(prev) => {
                let mut doc = runnable_copy(prev);
                if let Some(o) = doc.as_object_mut() {
                    o.remove("replacedAt");
                }
                let label = previous_label(&current).unwrap_or_else(|| package_label(prev));
                (doc, label, String::new(), false)
            }
            None => return failed("", "", "nothing to roll back to".into()),
        },
    };
    let (t, k) = (target.clone(), key.clone());
    set_run(pg, server_id, run_id, move |run| {
        run.insert("target".into(), json!(t));
        run.insert("targetKey".into(), json!(k));
    })
    .await;
    // 2. Build or pull it while the installed version keeps serving.
    if let Err(e) = prepare(
        pg,
        sb,
        server_id,
        run_id,
        &mut candidate,
        fresh_base,
        &actor.label,
    )
    .await
    {
        return failed(&target, &key, e);
    }
    // Credentials the new version asks for go in first: the version still
    // running ignores names it does not read.
    if !req.env.is_empty()
        && let Err(e) = merge_env(pg, sb, server_id, Some(&req.env), None).await
    {
        return failed(&target, &key, e);
    }
    // A rebuild that came out the same (a tag that still pulls the digest it
    // pinned) switches nothing: it restarts what runs, and the roll back
    // target stays the one before it.
    if kind == RunKind::Rebuild && runnable_copy(&current) == runnable_copy(&candidate) {
        stop_pkg(&server.name).await;
        set_run(pg, server_id, run_id, |run| {
            run.insert("phase".into(), json!("verifying"));
        })
        .await;
        return match verify(pg, sb, server_id).await {
            Ok(tools) => Outcome::Done { target, tools },
            Err(e) => failed(&target, &key, format!("{target} did not start: {e}")),
        };
    }
    // 3. Switch.
    set_run(pg, server_id, run_id, |run| {
        run.insert("phase".into(), json!("switching"));
    })
    .await;
    match switch_package(pg, server_id, run_id, &candidate).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            return failed(
                &target,
                &key,
                "the server changed while the run prepared; nothing was switched".into(),
            );
        }
        Err(e) => return failed(&target, &key, e),
    }
    stop_pkg(&server.name).await;
    // 4. Start it, or roll back.
    set_run(pg, server_id, run_id, |run| {
        run.insert("phase".into(), json!("verifying"));
    })
    .await;
    verify_or_roll_back(pg, sb, server_id, run_id, &server.name, kind, target, key).await
}

/// Build or pull what `candidate` runs, so the switch has nothing left to
/// wait for. A build writes its tag and recipe back into the candidate; a
/// pull pins its digest.
async fn prepare(
    pg: &PgPool,
    sb: &SecretBox,
    server_id: &str,
    run_id: &str,
    candidate: &mut Value,
    fresh_base: bool,
    actor: &str,
) -> Result<(), String> {
    let doc = candidate
        .as_object_mut()
        .ok_or("the new package is not a document")?;
    if let Some(b) = doc.get("build").filter(|b| b.is_object()) {
        let build = RepoBuild::from_stored(b).ok_or("the new recipe does not read")?;
        let image = doc
            .get("image")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        // A roll back on a host that kept the image builds nothing.
        if !fresh_base && !image.is_empty() && talaria_mcp_source::image_present(&image).await {
            return Ok(());
        }
        let creds = PlatformCredentials { pg, sb, actor };
        let opts = talaria_mcp_source::BuildOpts {
            fresh_base,
            labels: build_labels(),
        };
        let built = talaria_mcp_source::build_image(&creds, &build, opts)
            .await
            .map_err(|f| format!("the image build failed: {}", f.message))?;
        let tag = built.image.clone();
        set_run(pg, server_id, run_id, move |run| {
            run.insert("image".into(), json!(tag));
        })
        .await;
        doc.insert(
            "build".into(),
            serde_json::to_value(&built.build).map_err(|e| e.to_string())?,
        );
        doc.insert("image".into(), Value::String(built.image.clone()));
        doc.insert("identifier".into(), Value::String(built.image));
        doc.remove("imageDigest");
        return Ok(());
    }
    match doc.get("kind").and_then(Value::as_str) {
        Some("oci") => {
            let reference = match doc.get("imageDigest").and_then(Value::as_str) {
                Some(d) => d.to_string(),
                None => oci_ref(
                    doc.get("image").and_then(Value::as_str).unwrap_or_default(),
                    doc.get("version").and_then(Value::as_str),
                ),
            };
            let digest = pull_digest(&reference)
                .await
                .map_err(|e| format!("pulling {reference} failed: {e}"))?;
            if let Some(d) = digest {
                doc.insert("imageDigest".into(), Value::String(d));
            }
            Ok(())
        }
        Some(kind @ ("npm" | "pypi")) => {
            // The runner image: present already on any host that ran the
            // package; pulled again only to be sure.
            if let Err(e) = pull_digest(runtime_image(kind)).await {
                tracing::info!("{LOG} pulling {} failed: {e}", runtime_image(kind));
            }
            Ok(())
        }
        _ => Err("the new package names no kind Talaria runs".into()),
    }
}

/// Swap the row's package for `candidate`, keeping what ran as `previous`
/// (and, on the run's record, the `previous` it replaces — an automatic roll
/// back restores both). Only while `run_id` is the row's run. Ok(Some(doc))
/// is the document written.
pub async fn switch_package(
    pg: &PgPool,
    server_id: &str,
    run_id: &str,
    candidate: &Value,
) -> Result<Option<Value>, String> {
    let now = now_ms();
    mutate_package(pg, server_id, |doc| {
        if run_mut(doc, run_id).is_none() {
            return false;
        }
        let Some(cand) = candidate.as_object() else {
            return false;
        };
        let old = std::mem::take(doc);
        let mut next = cand.clone();
        for key in ["previous", "upkeep", "autoUpdate", "pull"] {
            next.remove(key);
        }
        let mut upkeep = old.get("upkeep").cloned().unwrap_or_else(|| json!({}));
        if let Some(run) = upkeep.get_mut("run").and_then(Value::as_object_mut) {
            run.insert(
                "priorPrevious".into(),
                old.get("previous").cloned().unwrap_or(Value::Null),
            );
        }
        let mut prev = old.clone();
        for key in ["previous", "upkeep", "autoUpdate"] {
            prev.remove(key);
        }
        prev.insert("replacedAt".into(), json!(now));
        next.insert(
            "pull".into(),
            json!({ "state": "ready", "error": null, "digest": null }),
        );
        next.insert("previous".into(), Value::Object(prev));
        next.insert("upkeep".into(), upkeep);
        if let Some(auto) = old.get("autoUpdate") {
            next.insert("autoUpdate".into(), auto.clone());
        }
        *doc = next;
        true
    })
    .await
}

/// Undo `switch_package` for `run_id`: what ran before runs again, and the
/// roll back target is what it was before the run. Ok(Some(doc)) = restored.
pub async fn restore_previous(
    pg: &PgPool,
    server_id: &str,
    run_id: &str,
) -> Result<Option<Value>, String> {
    mutate_package(pg, server_id, |doc| {
        let Some(prior) = run_mut(doc, run_id).map(|run| run.remove("priorPrevious")) else {
            return false;
        };
        let Some(Value::Object(mut back)) = doc.get("previous").filter(|p| p.is_object()).cloned()
        else {
            return false;
        };
        back.remove("replacedAt");
        if let Some(upkeep) = doc.get("upkeep") {
            back.insert("upkeep".into(), upkeep.clone());
        }
        if let Some(auto) = doc.get("autoUpdate") {
            back.insert("autoUpdate".into(), auto.clone());
        }
        if let Some(prior @ Value::Object(_)) = prior {
            back.insert("previous".into(), prior);
        }
        back.insert(
            "pull".into(),
            json!({ "state": "ready", "error": null, "digest": null }),
        );
        *doc = back;
        true
    })
    .await
}

/// Start what the row now runs and list its tools.
async fn verify(pg: &PgPool, sb: &SecretBox, server_id: &str) -> Result<usize, String> {
    match refresh_mcp_tools(pg, sb, server_id).await {
        Ok(tools) => {
            let detail = format!("{} tool(s)", tools.len());
            record_probe(pg, server_id, ProbeState::Ok, &detail).await;
            Ok(tools.len())
        }
        Err(e) => {
            record_probe(pg, server_id, ProbeState::Error, &e).await;
            Err(e)
        }
    }
}

/// Verify what the switch installed; a version that does not start goes
/// back to what ran before (a roll back that fails is reported as it is —
/// there is nothing further back to go to).
#[allow(clippy::too_many_arguments)]
async fn verify_or_roll_back(
    pg: &PgPool,
    sb: &SecretBox,
    server_id: &str,
    run_id: &str,
    name: &str,
    kind: RunKind,
    target: String,
    key: String,
) -> Outcome {
    let why = match verify(pg, sb, server_id).await {
        Ok(tools) => return Outcome::Done { target, tools },
        Err(e) => e,
    };
    if kind == RunKind::Rollback {
        return failed(&target, &key, format!("{target} did not start: {why}"));
    }
    let back = restore_previous(pg, server_id, run_id).await;
    stop_pkg(name).await;
    match back {
        Ok(Some(doc)) => {
            let was = package_label(&doc);
            let tail = match verify(pg, sb, server_id).await {
                Ok(_) => format!("{was} is running again"),
                Err(e) => format!("{was} is back in place, but did not start either: {e}"),
            };
            Outcome::Failed {
                error: format!("{target} did not start: {why}; {tail}"),
                target,
                key,
                rolled_back: true,
            }
        }
        _ => failed(
            &target,
            &key,
            format!("{target} did not start: {why}; rolling back did not take either"),
        ),
    }
}

/// Close the run on the row, tell whoever started it, and sweep the images
/// no row needs any more.
async fn conclude(
    pg: &PgPool,
    server_id: &str,
    run_id: &str,
    kind: RunKind,
    actor: &Actor,
    outcome: Outcome,
) {
    let now = now_ms();
    let automatic = actor.user_id.is_none();
    let written = mutate_package(pg, server_id, |doc| {
        {
            let Some(run) = run_mut(doc, run_id) else {
                return false;
            };
            run.remove("priorPrevious");
            run.insert("finishedAt".into(), json!(now));
            run.insert("heartbeatAt".into(), json!(now));
            match &outcome {
                Outcome::Done { target, tools, .. } => {
                    run.insert("phase".into(), json!("done"));
                    run.insert("target".into(), json!(target));
                    run.insert("tools".into(), json!(tools));
                }
                Outcome::Unchanged { target } => {
                    run.insert("phase".into(), json!("done"));
                    run.insert("target".into(), json!(target));
                    run.insert("unchanged".into(), json!(true));
                }
                Outcome::Failed {
                    error, rolled_back, ..
                } => {
                    run.insert("phase".into(), json!("failed"));
                    run.insert("error".into(), json!(error));
                    run.insert("rolledBack".into(), json!(rolled_back));
                }
            }
        }
        if let Some(check) = doc
            .get_mut("upkeep")
            .and_then(|u| u.get_mut("check"))
            .and_then(Value::as_object_mut)
        {
            match &outcome {
                Outcome::Done { .. } | Outcome::Unchanged { .. } if kind == RunKind::Update => {
                    check.remove("available");
                    check.remove("failedTarget");
                }
                Outcome::Failed { key, .. }
                    if automatic && kind == RunKind::Update && !key.is_empty() =>
                {
                    check.insert("failedTarget".into(), json!(key));
                }
                _ => {}
            }
        }
        true
    })
    .await;
    if let Err(e) = written {
        tracing::warn!("{LOG} closing the run on {server_id} failed: {e}");
    }
    let Ok(Some(server)) = get_mcp_server(pg, server_id).await else {
        return;
    };
    let href = HREF.to_string();
    let to = actor.user_id.as_deref();
    let group = group_key::mcp_upkeep(&server.id);
    match &outcome {
        Outcome::Done { target, tools, .. } => {
            if kind == RunKind::Update {
                // The "update available" notices are about a release it
                // now runs.
                if let Err(e) = resolve_entity(
                    &notify_deps(pg),
                    &NotifyEntity::new(entity::MCP_SERVER, server.id.as_str()),
                )
                .await
                {
                    tracing::warn!(
                        "{LOG} resolving the notices about {} failed: {e}",
                        server.name
                    );
                }
            }
            let title = match kind {
                RunKind::Update => format!("{} updated to {target}", server.label),
                RunKind::Rebuild => format!("{} rebuilt", server.label),
                RunKind::Rollback => format!("{} rolled back to {target}", server.label),
            };
            let body = format!("{tools} tool(s)");
            let input = NotificationInput {
                kind: KIND_UPDATED,
                title: &title,
                body: Some(&body),
                href: Some(&href),
            };
            file_notice(pg, &server, to, &input, group).await;
        }
        Outcome::Unchanged { .. } => {}
        Outcome::Failed { target, error, .. } => {
            let title = match kind {
                RunKind::Update => format!("{}: the update to {target} failed", server.label),
                RunKind::Rebuild => format!("{}: the rebuild failed", server.label),
                RunKind::Rollback => format!("{}: the roll back failed", server.label),
            };
            let input = NotificationInput {
                kind: KIND_UPDATE_FAILED,
                title: &title,
                body: Some(error),
                href: Some(&href),
            };
            file_notice(pg, &server, to, &input, group).await;
        }
    }
    let pg = pg.clone();
    tokio::spawn(async move { gc_images(&pg).await });
}

// ── after an api restart ────────────────────────────────────────────────────

/// The runs whose heartbeat went quiet before `now` - `STALE_MS`, in a live
/// phase: an api stopped mid-run.
pub async fn stale_runs(pg: &PgPool, now: i64) -> Result<Vec<String>, String> {
    sqlx::query_scalar(
        "select id::text from mcp_servers \
          where package->'upkeep'->'run'->>'phase' in ('preparing', 'switching', 'verifying') \
            and (case when jsonb_typeof(package->'upkeep'->'run'->'heartbeatAt') = 'number' \
                      then (package->'upkeep'->'run'->>'heartbeatAt')::numeric else 0 end) < $1::bigint \
          order by id",
    )
    .bind(now - STALE_MS)
    .fetch_all(pg)
    .await
    .map_err(|e| e.to_string())
}

/// Pick up the runs an api left in flight when it stopped (the package
/// pass). Each is claimed on its row first, so one api resumes it.
pub async fn resume_runs(pg: &PgPool, sb: &SecretBox) {
    let now = now_ms();
    let ids = match stale_runs(pg, now).await {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("{LOG} run resume read failed: {e}");
            return;
        }
    };
    for id in ids {
        let mut seen: Option<Map<String, Value>> = None;
        let claimed = mutate_package(pg, &id, |doc| {
            let Some(run) = doc
                .get_mut("upkeep")
                .and_then(|u| u.get_mut("run"))
                .and_then(Value::as_object_mut)
            else {
                return false;
            };
            let live = run
                .get("phase")
                .and_then(Value::as_str)
                .is_some_and(|p| LIVE_PHASES.contains(&p));
            if !live || !claim_stale_beat(Some(&mut *run), now) {
                return false;
            }
            seen = Some(run.clone());
            true
        })
        .await;
        let (Ok(Some(doc)), Some(run)) = (claimed, seen) else {
            continue;
        };
        tracing::info!("{LOG} resuming the run on {id}, left in flight by an api that stopped");
        let (pg, sb) = (pg.clone(), sb.clone());
        tokio::spawn(async move { continue_run(pg, sb, id, doc, run).await });
    }
}

async fn continue_run(
    pg: PgPool,
    sb: SecretBox,
    server_id: String,
    doc: Value,
    run: Map<String, Value>,
) {
    let text = |k: &str| {
        run.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let run_id = text("id");
    let kind = RunKind::of(&text("kind"));
    let (target, key) = (text("target"), text("targetKey"));
    let actor = Actor {
        label: Some(text("actor"))
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "talaria".into()),
        user_id: Some(text("userId")).filter(|u| !u.is_empty()),
    };
    let _beat = run_heartbeat(pg.clone(), server_id.clone(), run_id.clone());
    let started = run
        .get("startedAt")
        .and_then(Value::as_i64)
        .unwrap_or(i64::MAX);
    let switched = doc
        .pointer("/previous/replacedAt")
        .and_then(Value::as_i64)
        .is_some_and(|t| t >= started);
    let outcome = if text("phase") == "preparing" || !switched {
        failed(
            &target,
            &key,
            "an api restart interrupted it before anything changed; the server runs what it ran before".into(),
        )
    } else {
        let name = match get_mcp_server(&pg, &server_id).await {
            Ok(Some(s)) => s.name,
            _ => return,
        };
        set_run(&pg, &server_id, &run_id, |r| {
            r.insert("phase".into(), json!("verifying"));
        })
        .await;
        verify_or_roll_back(&pg, &sb, &server_id, &run_id, &name, kind, target, key).await
    };
    conclude(&pg, &server_id, &run_id, kind, &actor, outcome).await;
}

// ── the scheduled check ─────────────────────────────────────────────────────

/// Check every enabled package server; tell the admins once per new release;
/// update the ones set to update automatically (never twice for a release
/// that failed).
pub async fn run_check_pass(pg: &PgPool, sb: &SecretBox) -> Result<Option<String>, String> {
    let servers = list_mcp_servers(pg).await.map_err(|e| e.to_string())?;
    let (mut checked, mut found, mut started) = (0usize, 0usize, 0usize);
    for server in servers.into_iter().filter(|s| s.is_package() && s.enabled) {
        let doc = match check(pg, sb, &server.id).await {
            Ok(doc) => doc,
            Err(e) => {
                tracing::warn!("{LOG} check of {} failed: {e}", server.name);
                continue;
            }
        };
        checked += 1;
        let Some(available) = doc
            .pointer("/upkeep/check/available")
            .filter(|a| a.is_object())
        else {
            continue;
        };
        found += 1;
        let target = str_at(available, "target").unwrap_or_default().to_string();
        let label = str_at(available, "label").unwrap_or_default().to_string();
        let notified = doc
            .pointer("/upkeep/check/notified")
            .and_then(Value::as_str);
        if notified != Some(target.as_str()) {
            let title = format!("An update for {} is available", server.label);
            let body = format!("{} → {label}", package_label(&doc));
            let href = format!("{HREF}?update={}", server.name);
            let input = NotificationInput {
                kind: KIND_UPDATE_AVAILABLE,
                title: &title,
                body: Some(&body),
                href: Some(&href),
            };
            file_notice(pg, &server, None, &input, group_key::mcp_update(&server.id)).await;
            let t = target.clone();
            let _ = mutate_package(pg, &server.id, move |d| {
                obj_mut(obj_mut(d, "upkeep"), "check").insert("notified".into(), json!(t));
                true
            })
            .await;
        }
        let automatic = doc
            .get("autoUpdate")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let failed_before = doc
            .pointer("/upkeep/check/failedTarget")
            .and_then(Value::as_str);
        if automatic && failed_before != Some(target.as_str()) {
            match start(
                pg,
                sb,
                &server.id,
                RunKind::Update,
                RunRequest::default(),
                Actor::talaria(),
            )
            .await
            {
                Ok(_) => started += 1,
                Err(StartError::Busy) => {}
                Err(e) => tracing::warn!(
                    "{LOG} automatic update of {} did not start: {}",
                    server.name,
                    e.message()
                ),
            }
        }
    }
    Ok((checked > 0).then(|| {
        format!("{checked} checked, {found} with an update, {started} updating on their own")
    }))
}

/// Every six hours, leased (one api asks per interval), the first ten
/// minutes after boot. Hands the realtime fan-out to the notices.
pub fn register_mcp_upkeep_job(pg: PgPool, sb: SecretBox, realtime: RealtimeDeps) {
    let _ = REALTIME.set(realtime);
    talaria_scheduler::register_job(talaria_scheduler::JobSpec {
        name: talaria_scheduler::JobName::McpUpkeepCheck,
        every_ms: 6 * 60 * 60_000,
        first_run_delay_ms: Some(10 * 60_000),
        max_run_ms: Some(30 * 60_000),
        per_instance: false,
        run: Arc::new(move || {
            let (pg, sb) = (pg.clone(), sb.clone());
            Box::pin(async move { run_check_pass(&pg, &sb).await })
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_commit_that_declares_an_older_release_is_called_a_downgrade() {
        let pypi =
            |v: &str| json!({ "kind": "pypi", "identifier": "mcp-server-time", "version": v });
        let note = older_release(&pypi("2026.1.26"), &pypi("0.6.2")).unwrap();
        assert!(note.contains("0.6.2, OLDER than the 2026.1.26"), "{note}");
        assert_eq!(older_release(&pypi("2026.1.26"), &pypi("2026.8.18")), None);
        // A different package, or an image, is not a downgrade of this one.
        let other = json!({ "kind": "pypi", "identifier": "other", "version": "0.1" });
        assert_eq!(older_release(&pypi("2026.1.26"), &other), None);
        let image = json!({ "kind": "oci", "identifier": "x", "version": "0.1" });
        assert_eq!(older_release(&image, &image), None);
    }

    #[test]
    fn a_roll_back_target_of_the_same_version_says_which_build_it_is() {
        let npm = |v: &str| json!({ "kind": "npm", "identifier": "x", "version": v });
        let mut doc = npm("2.0.0");
        doc["previous"] = npm("1.0.0");
        assert_eq!(previous_label(&doc).as_deref(), Some("1.0.0"));
        let mut img = json!({ "kind": "oci", "image": "ghcr.io/x/y", "version": "v1" });
        img["previous"] = json!({ "kind": "oci", "image": "ghcr.io/x/y", "version": "v1" });
        assert_eq!(
            previous_label(&img).as_deref(),
            Some("ghcr.io/x/y:v1, the image before")
        );
        assert_eq!(previous_label(&npm("2.0.0")), None);
    }

    #[test]
    fn a_release_is_named_by_its_package_or_its_image_repository() {
        let npm = json!({ "kind": "npm", "identifier": "@roychri/mcp-server-asana" });
        assert_eq!(release_name(&npm), "@roychri/mcp-server-asana");
        let pypi = json!({ "kind": "pypi", "identifier": "mcp-server-fetch" });
        assert_eq!(release_name(&pypi), "mcp-server-fetch");
        let img = json!({ "kind": "oci", "identifier": "ghcr.io/x/y:1", "image": "ghcr.io/x/y" });
        assert_eq!(release_name(&img), "ghcr.io/x/y");
    }

    #[test]
    fn image_references_split_into_repository_and_tag() {
        assert_eq!(image_repo("ghcr.io/x/y:v1"), "ghcr.io/x/y");
        assert_eq!(image_repo("ghcr.io/x/y"), "ghcr.io/x/y");
        assert_eq!(image_repo("localhost:5000/x/y"), "localhost:5000/x/y");
        assert_eq!(image_repo("localhost:5000/x/y:2"), "localhost:5000/x/y");
        assert_eq!(image_repo("x/y@sha256:ab"), "x/y");
        assert_eq!(tag_of("ghcr.io/x/y:v1"), Some("v1"));
        assert_eq!(tag_of("localhost:5000/x/y"), None);
        assert!(looks_like_version("v1.2"));
        assert!(looks_like_version("0.3"));
        assert!(!looks_like_version("latest"));
        assert!(!looks_like_version("main"));
    }

    #[test]
    fn registry_packages_say_what_they_run_and_follow() {
        let npm = json!({ "kind": "npm", "identifier": "@s/x", "version": "1.2.0" });
        assert_eq!(package_label(&npm), "1.2.0");
        assert_eq!(tracks_label(&npm), "npm @s/x");
        let oci = json!({ "kind": "oci", "identifier": "ghcr.io/x/y:v1", "image": "ghcr.io/x/y", "version": "v1" });
        assert_eq!(package_label(&oci), "ghcr.io/x/y:v1");
        assert_eq!(tracks_label(&oci), "ghcr.io/x/y");
        let wire = upkeep_wire(Some(&npm));
        assert_eq!(wire["updatable"], json!(true));
        assert_eq!(wire["canRebuild"], json!(false));
        assert_eq!(wire["autoUpdate"], json!(false));
        let unpinned = json!({ "kind": "pypi", "identifier": "x" });
        assert_eq!(upkeep_wire(Some(&unpinned))["updatable"], json!(false));
        assert_eq!(upkeep_wire(None), Value::Null);
    }

    #[test]
    fn the_wire_carries_the_check_and_run_but_not_their_bookkeeping() {
        let doc = json!({
            "kind": "npm", "identifier": "x", "version": "1.0.0",
            "previous": { "kind": "npm", "identifier": "x", "version": "0.9.0" },
            "autoUpdate": true,
            "upkeep": {
                "check": { "checkedAt": 5, "available": { "label": "1.1.0", "target": "1.1.0" }, "notified": "1.1.0", "failedTarget": "1.0.5" },
                "run": { "id": "r", "kind": "update", "phase": "failed", "target": "1.1.0", "error": "boom", "rolledBack": true,
                         "actor": "a@b", "userId": "u", "heartbeatAt": 9, "priorPrevious": null },
            },
        });
        let wire = upkeep_wire(Some(&doc));
        assert_eq!(wire["previous"], json!("0.9.0"));
        assert_eq!(wire["autoUpdate"], json!(true));
        assert_eq!(
            wire["check"],
            json!({ "checkedAt": 5, "available": { "label": "1.1.0", "compareUrl": null } })
        );
        assert_eq!(
            wire["run"],
            json!({ "kind": "update", "phase": "failed", "target": "1.1.0", "error": "boom", "rolledBack": true })
        );
    }

    #[test]
    fn the_newest_release_after_the_current_one() {
        let vs = ["v1.2.0", "v1.10.0", "v1.3.0", "v0.9"].map(String::from);
        assert_eq!(newest_after(vs.clone(), "v1.2.0"), Some("v1.10.0".into()));
        assert_eq!(newest_after(vs, "v1.10.0"), None);
    }

    #[test]
    fn a_run_is_live_only_while_its_heartbeat_is_fresh() {
        let doc = |phase: &str, beat: i64| {
            json!({ "upkeep": { "run": { "id": "r", "phase": phase, "heartbeatAt": beat } } })
                .as_object()
                .cloned()
                .unwrap()
        };
        assert!(run_active(&doc("preparing", 1_000), 1_000 + STALE_MS - 1));
        assert!(!run_active(&doc("preparing", 1_000), 1_000 + STALE_MS));
        assert!(!run_active(&doc("done", 1_000), 1_001));
        assert!(!run_active(&Map::new(), 1));
    }

    #[test]
    fn an_answered_package_is_installed_the_way_a_posted_one_is() {
        let pkg = json!({
            "kind": "npm", "identifier": "x", "version": "2",
            "runArgs": [{ "type": "positional", "value": "--stdio" }],
            "pull": { "state": "error" }, "upkeep": {}, "previous": {}, "autoUpdate": true,
            "imageDigest": "x@sha256:1",
        });
        let doc = normalize_candidate(&pkg, Some(json!({ "url": "u" }))).unwrap();
        for gone in ["pull", "upkeep", "previous", "autoUpdate", "imageDigest"] {
            assert!(doc.get(gone).is_none(), "{gone} survived");
        }
        assert_eq!(doc["declaredEnv"], json!([]));
        assert_eq!(doc["source"], json!({ "url": "u" }));
        // A repository's server.json declares docker flags like any other:
        // the allowlist applies.
        let hostile = json!({
            "kind": "oci", "identifier": "x", "image": "x",
            "runArgs": [{ "type": "named", "name": "--privileged" }],
        });
        assert!(normalize_candidate(&hostile, None).is_err());
        assert!(normalize_candidate(&json!({ "kind": "cargo" }), None).is_err());
    }

    #[test]
    fn env_names_are_what_a_container_takes() {
        assert!(env_name_ok("GITHUB_TOKEN"));
        assert!(env_name_ok("_x1"));
        assert!(!env_name_ok("1X"));
        assert!(!env_name_ok("A-B"));
        assert!(!env_name_ok(""));
        assert!(!env_name_ok("A B"));
    }
}
