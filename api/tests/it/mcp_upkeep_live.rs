// Live-DB proof of the package upkeep writes (talaria-mcp `pkg`, `upkeep`).
// Their guarantees live in SQL and the row lock: a pull or build answer lands
// only on the package document it was for, a switch keeps what ran as the
// roll back target and an automatic roll back restores it exactly, an env
// merge sets and removes names under the seal, and the package pass resumes
// only builds and runs whose heartbeat went quiet. Only a real database can
// vouch for them.
// House rule: #[ignore]d; ci.yml's api job runs it in its live-DB steps,
// against the migrated scratch database.
//
//   DATABASE_URL=postgres://… cargo test -p talaria-api --test it mcp_upkeep_live:: -- --ignored

use crate::support::pg;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use talaria_api::secretbox::SecretBox;
use talaria_mcp::pkg::{STALE_MS, identity, mutate_package, set_pull, stale_builds};
use talaria_mcp::upkeep::{
    env_keys, merge_env, release_declared_env, restore_previous, stale_runs, switch_package,
    upkeep_wire,
};

const PREFIX: &str = "mcp-upkeep-live";

/// Each test's rows carry its own prefix: the module's tests run at once,
/// and a sweep must never take a sibling's row.
async fn sweep(pg: &PgPool, test: &str) {
    sqlx::query("delete from mcp_servers where name like $1")
        .bind(format!("{PREFIX}-{test}-%"))
        .execute(pg)
        .await
        .expect("sweep");
}

async fn row(pg: &PgPool, test: &str, name: &str, package: &Value) -> String {
    let name = format!("{PREFIX}-{test}-{name}");
    let (id,): (String,) = sqlx::query_as(
        "insert into mcp_servers (name, label, url, package) values ($1, $1, $2, $3) returning id::text",
    )
    .bind(&name)
    .bind(format!("talaria-pkg://{name}"))
    .bind(package)
    .fetch_one(pg)
    .await
    .expect("insert");
    id
}

async fn package(pg: &PgPool, id: &str) -> Value {
    sqlx::query_scalar("select package from mcp_servers where id::text = $1")
        .bind(id)
        .fetch_one(pg)
        .await
        .expect("read")
}

fn sb() -> SecretBox {
    SecretBox::from_parts([7u8; 32], HashMap::from([(1u32, [9u8; 32])]), Some(1))
}

fn npm(version: &str) -> Value {
    json!({
        "kind": "npm", "identifier": "@live/srv", "version": version, "transport": "stdio",
        "runArgs": [], "declaredEnv": [], "pull": { "state": "pulling" },
    })
}

#[tokio::test]
#[ignore]
async fn a_pull_lands_only_on_the_package_it_was_for() {
    let pg = pg().await;
    let t = "pull";
    sweep(&pg, t).await;
    let id = row(&pg, t, "a", &npm("1.0.0")).await;
    let was = identity(&npm("1.0.0"));
    // The row moved on (an update to 2.0.0) before the 1.0.0 pull answered.
    mutate_package(&pg, &id, |doc| {
        doc.insert("version".into(), json!("2.0.0"));
        true
    })
    .await
    .expect("update");
    let late = set_pull(
        &pg,
        &id,
        &was,
        json!({ "state": "error", "error": "x" }),
        None,
    )
    .await
    .expect("write");
    assert!(!late, "a pull for 1.0.0 must not land on 2.0.0");
    assert_eq!(package(&pg, &id).await["pull"]["state"], json!("pulling"));
    // The answer for what the row is now lands, with its digest.
    let now = identity(&package(&pg, &id).await);
    let landed = set_pull(
        &pg,
        &id,
        &now,
        json!({ "state": "ready" }),
        Some("x@sha256:1"),
    )
    .await
    .expect("write");
    assert!(landed);
    let doc = package(&pg, &id).await;
    assert_eq!(doc["pull"]["state"], json!("ready"));
    assert_eq!(doc["imageDigest"], json!("x@sha256:1"));
    sweep(&pg, t).await;
}

#[tokio::test]
#[ignore]
async fn a_switch_keeps_what_ran_and_a_restore_puts_it_back() {
    let pg = pg().await;
    let t = "switch";
    sweep(&pg, t).await;
    let mut installed = npm("1.0.0");
    installed["pull"] = json!({ "state": "ready" });
    installed["source"] = json!({ "url": "https://github.com/o/r", "ref": null, "path": "", "sha": "a".repeat(40), "how": "npm" });
    installed["autoUpdate"] = json!(true);
    installed["previous"] =
        json!({ "kind": "npm", "identifier": "@live/srv", "version": "0.9.0", "replacedAt": 1 });
    installed["upkeep"] = json!({
        "check": { "checkedAt": 1, "available": { "label": "2.0.0", "target": "2.0.0" } },
        "run": { "id": "run-1", "kind": "update", "phase": "switching", "heartbeatAt": 1 },
    });
    let id = row(&pg, t, "a", &installed).await;

    // Another run's id switches nothing.
    let mut next = npm("2.0.0");
    next["source"] = json!({ "url": "https://github.com/o/r", "ref": null, "path": "", "sha": "b".repeat(40), "how": "npm" });
    assert!(
        switch_package(&pg, &id, "run-other", &next)
            .await
            .expect("switch")
            .is_none()
    );

    let doc = switch_package(&pg, &id, "run-1", &next)
        .await
        .expect("switch")
        .expect("switched");
    assert_eq!(doc["version"], json!("2.0.0"));
    assert_eq!(doc["source"]["sha"], json!("b".repeat(40)));
    assert_eq!(doc["pull"]["state"], json!("ready"));
    assert_eq!(
        doc["autoUpdate"],
        json!(true),
        "the admin's switch outlives an update"
    );
    assert_eq!(doc["upkeep"]["check"]["available"]["label"], json!("2.0.0"));
    assert_eq!(doc["upkeep"]["run"]["id"], json!("run-1"));
    // What ran is the roll back target — without its own bookkeeping.
    assert_eq!(doc["previous"]["version"], json!("1.0.0"));
    assert!(doc["previous"].get("upkeep").is_none());
    assert!(doc["previous"].get("previous").is_none());
    assert!(doc["previous"]["replacedAt"].is_i64());
    // A repository install is labelled by the commit it runs.
    let label = upkeep_wire(Some(&doc))["previous"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(label.contains("aaaaaaa"), "{label}");

    // It did not start: back to 1.0.0, with 0.9.0 as the roll back again.
    let back = restore_previous(&pg, &id, "run-1")
        .await
        .expect("restore")
        .expect("restored");
    assert_eq!(back["version"], json!("1.0.0"));
    assert_eq!(back["source"]["sha"], json!("a".repeat(40)));
    assert_eq!(back["previous"]["version"], json!("0.9.0"));
    assert_eq!(back["autoUpdate"], json!(true));
    assert!(back.get("replacedAt").is_none());
    assert!(back["upkeep"]["run"].get("priorPrevious").is_none());
    sweep(&pg, t).await;
}

#[tokio::test]
#[ignore]
async fn env_merges_set_and_remove_names_under_the_seal() {
    let pg = pg().await;
    let t = "env";
    sweep(&pg, t).await;
    let id = row(&pg, t, "a", &npm("1.0.0")).await;
    let sb = sb();
    let set = json!({ "API_KEY": "sk-live-1", "REGION": "eu" });
    let keys = merge_env(&pg, &sb, &id, set.as_object(), None)
        .await
        .expect("merge");
    assert_eq!(keys, vec!["API_KEY".to_string(), "REGION".to_string()]);
    let change = json!({ "REGION": null, "TOKEN": "t-2" });
    let fills = json!({ "0": "--verbose" });
    let keys = merge_env(&pg, &sb, &id, change.as_object(), fills.as_object())
        .await
        .expect("merge");
    assert_eq!(keys, vec!["API_KEY".to_string(), "TOKEN".to_string()]);
    let enc: Option<String> =
        sqlx::query_scalar("select env_enc from mcp_servers where id::text = $1")
            .bind(&id)
            .fetch_one(&pg)
            .await
            .expect("read");
    let enc = enc.expect("sealed");
    assert!(
        !enc.contains("sk-live-1"),
        "a value never sits in the clear"
    );
    assert_eq!(
        env_keys(&sb, Some(&enc)),
        vec!["API_KEY".to_string(), "TOKEN".to_string()]
    );
    let opened = talaria_mcp::pkg::SealedDoc::open(&sb, &enc).expect("opens");
    assert_eq!(
        opened.env.get("API_KEY").map(String::as_str),
        Some("sk-live-1")
    );
    assert_eq!(opened.args.get(&0).map(String::as_str), Some("--verbose"));
    sweep(&pg, t).await;
}

#[tokio::test]
#[ignore]
async fn only_quiet_heartbeats_are_resumed() {
    let pg = pg().await;
    let t = "beats";
    sweep(&pg, t).await;
    let now = 10 * STALE_MS;
    let built = |beat: Option<i64>| {
        json!({
            "kind": "oci", "identifier": "talaria-mcp-src/x:1-a", "image": "talaria-mcp-src/x:1-a",
            "build": { "url": "https://github.com/o/r", "sha": "c".repeat(40), "path": "", "recipe": "node", "context": "", "entry": "i.js" },
            "pull": { "state": "building", "heartbeatAt": beat },
        })
    };
    let fresh = row(&pg, t, "fresh", &built(Some(now - 1_000))).await;
    let quiet = row(&pg, t, "quiet", &built(Some(now - STALE_MS - 1))).await;
    let never = row(&pg, t, "never", &built(None)).await;
    let mut done = built(Some(0));
    done["pull"] = json!({ "state": "ready", "heartbeatAt": 0 });
    let ready = row(&pg, t, "ready", &done).await;
    let stale = stale_builds(&pg, now).await.expect("query");
    assert!(stale.contains(&quiet) && stale.contains(&never));
    assert!(!stale.contains(&fresh) && !stale.contains(&ready));

    let run = |phase: &str, beat: i64| {
        let mut doc = npm("1.0.0");
        doc["upkeep"] = json!({ "run": { "id": "r", "phase": phase, "heartbeatAt": beat } });
        doc
    };
    let live = row(&pg, t, "run-live", &run("verifying", now - 1_000)).await;
    let left = row(&pg, t, "run-left", &run("switching", now - STALE_MS - 1)).await;
    let over = row(&pg, t, "run-over", &run("done", 0)).await;
    let stale = stale_runs(&pg, now).await.expect("query");
    assert!(stale.contains(&left));
    assert!(!stale.contains(&live) && !stale.contains(&over));
    sweep(&pg, t).await;
}

#[tokio::test]
#[ignore]
async fn a_release_s_settings_come_from_its_own_mirror_entry() {
    let pg = pg().await;
    let entries = [
        (
            "settings-a",
            json!({"kind": "npm", "identifier": "@live/settings-a", "image": "", "version": "1.0.0",
            "declaredEnv": [{"name": "A_KEY", "isRequired": true}]}),
        ),
        (
            "settings-b",
            json!({"kind": "npm", "identifier": "@live/settings-b", "image": "", "version": "1.0.0",
            "declaredEnv": [{"name": "B_KEY", "isRequired": true}]}),
        ),
        (
            "settings-img",
            json!({"kind": "oci", "identifier": "ghcr.io/live/srv:2.0", "image": "ghcr.io/live/srv",
            "version": "2.0", "declaredEnv": [{"name": "C_KEY", "isRequired": false}]}),
        ),
    ];
    for (name, pkg) in &entries {
        sqlx::query(
            "insert into mcp_library_entries (registry_name, title, kind, entry) values ($1, $1, 'package', $2) \
             on conflict (registry_name) do update set entry = excluded.entry",
        )
        .bind(format!("{PREFIX}/{name}"))
        .bind(json!({ "package": pkg }))
        .execute(&pg)
        .await
        .expect("mirror row");
    }
    let names = |v: Option<Value>| -> Option<Vec<String>> {
        v.map(|d| {
            d.as_array()
                .unwrap()
                .iter()
                .map(|e| e["name"].as_str().unwrap().to_string())
                .collect()
        })
    };
    let npm_b =
        json!({"kind": "npm", "identifier": "@live/settings-b", "image": "", "version": "0.9.0"});
    assert_eq!(
        names(release_declared_env(&pg, &npm_b, "1.0.0").await),
        Some(vec!["B_KEY".to_string()])
    );
    // A package the mirror does not list matches no other package's entry
    // at the same version, though every npm entry's image is empty.
    let npm_none = json!({"kind": "npm", "identifier": "@live/settings-none", "image": "", "version": "0.9.0"});
    assert_eq!(release_declared_env(&pg, &npm_none, "1.0.0").await, None);
    let img = json!({"kind": "oci", "identifier": "ghcr.io/live/srv:1.0", "image": "ghcr.io/live/srv", "version": "1.0"});
    assert_eq!(
        names(release_declared_env(&pg, &img, "2.0").await),
        Some(vec!["C_KEY".to_string()])
    );
    sqlx::query("delete from mcp_library_entries where registry_name like $1")
        .bind(format!("{PREFIX}/%"))
        .execute(&pg)
        .await
        .expect("sweep mirror rows");
}
