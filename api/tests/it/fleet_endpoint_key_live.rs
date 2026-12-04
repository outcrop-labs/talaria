// Live-DB + live-Redis proof that "Remove key" on Models › Language models
// removes the key. The button sent `apiKey: ''`, which PUT
// /api/fleet/endpoints/{id} reads as the masked field round-tripping (keep
// the key), so the click was a silent no-op. `removeKey: true` now clears the
// sealed key; an empty, null or absent apiKey still keeps it, byte for byte.
//
// The first test's endpoint is a `custom` one naming no key env, so it pins
// the route alone. The second names a key env that IS set: every list read
// seals an env key into a keyless row, and that sealed a removed key straight
// back in. A removal is now stamped and the sealing skips it.
// House rule: #[ignore]d; ci.yml's api job runs it in its live-DB steps.
//
//   source ui/.env && cargo test -p talaria-api --test it fleet_endpoint_key_live:: -- --ignored

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use talaria_api::gateway::provider::{
    invalidate_endpoint_key, migrate_env_keys_to_cipher, resolve_endpoint_key,
};
use talaria_api::gateway::registry::{invalidate_endpoints_cache, list_endpoints};
use talaria_api::session::{SessionUser, create_session};
use talaria_api::state::AppState;

use crate::support::{call_json, live_app_state};

// One prefix per test: the two run at once, and each clears its own rows. Neither
// is a prefix of the other, so neither LIKE pattern reaches the other's rows.
const PREFIX: &str = "fleet-endpoint-key";
const ENV_PREFIX: &str = "fleet-removed-key";

async fn cleanup(pg: &PgPool, prefix: &str) {
    sqlx::query(
        "delete from audit_log where target_type = 'endpoint' and target_id in \
         (select id::text from llm_endpoints where name like $1)",
    )
    .bind(format!("{prefix}-%"))
    .execute(pg)
    .await
    .unwrap();
    sqlx::query("delete from llm_endpoints where name like $1")
        .bind(format!("{prefix}-%"))
        .execute(pg)
        .await
        .unwrap();
    invalidate_endpoints_cache();
    sqlx::query("delete from users where sub like $1")
        .bind(format!("{prefix}:%"))
        .execute(pg)
        .await
        .unwrap();
}

/// An admin with a session minted the way the auth routes mint one.
async fn minted_admin(state: &AppState, prefix: &str) -> String {
    let sub = format!("{prefix}:{}", uuid::Uuid::new_v4());
    let (id,): (String,) =
        sqlx::query_as("insert into users (sub, role) values ($1, 'admin') returning id::text")
            .bind(&sub)
            .fetch_one(&state.pg)
            .await
            .unwrap();
    let user = SessionUser {
        id,
        sub,
        email: None,
        name: None,
        picture: None,
        role: "admin".into(),
        provider: "password".into(),
    };
    let sid = create_session(state, &user)
        .await
        .expect("session mints — needs REDIS_URL");
    format!("talaria_session={sid}")
}

/// The sealed key as the row holds it.
async fn cipher(pg: &PgPool, id: &str) -> Option<String> {
    sqlx::query_scalar("select api_key_cipher from llm_endpoints where id = $1::uuid")
        .bind(id)
        .fetch_one(pg)
        .await
        .unwrap()
}

/// What Models › Language models reads: the endpoint's `hasKey`.
async fn listed_has_key(state: &AppState, cookie: &str, id: &str) -> bool {
    let (status, body) = call_json(state, "GET", "/api/fleet/endpoints", Some(cookie), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["endpoints"]
        .as_array()
        .and_then(|eps| eps.iter().find(|e| e["id"] == id))
        .and_then(|e| e["hasKey"].as_bool())
        .expect("the endpoint is listed with hasKey")
}

async fn put(state: &AppState, cookie: &str, id: &str, body: Value) -> (StatusCode, Value) {
    call_json(
        state,
        "PUT",
        &format!("/api/fleet/endpoints/{id}"),
        Some(cookie),
        Some(body),
    )
    .await
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn remove_key_clears_the_sealed_key_and_an_empty_key_still_keeps_it() {
    let state = live_app_state().await;
    cleanup(&state.pg, PREFIX).await;
    let cookie = minted_admin(&state, PREFIX).await;

    let (id,): (String,) = sqlx::query_as(
        "insert into llm_endpoints (name, provider, class) values ($1, 'custom', 'cloud') \
         returning id::text",
    )
    .bind(format!("{PREFIX}-{}", uuid::Uuid::new_v4().simple()))
    .fetch_one(&state.pg)
    .await
    .unwrap();
    invalidate_endpoints_cache();

    // A key is saved, sealed.
    let (status, body) = put(
        &state,
        &cookie,
        &id,
        json!({ "apiKey": "sk-fleet-endpoint-key-live-0123456789" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sealed = cipher(&state.pg, &id).await.expect("the key is sealed");
    assert!(
        !sealed.contains("sk-fleet"),
        "sealed, never stored in the clear"
    );
    assert!(listed_has_key(&state, &cookie, &id).await);

    // Every spelling of "leave the key alone" leaves the same ciphertext.
    for keeps in [
        json!({ "apiKey": "" }),
        json!({ "apiKey": null }),
        json!({}),
        json!({ "removeKey": false }),
        json!({ "class": "cloud" }),
    ] {
        let (status, body) = put(&state, &cookie, &id, keeps.clone()).await;
        assert_eq!(status, StatusCode::OK, "{keeps} → {body}");
        assert_eq!(
            cipher(&state.pg, &id).await.as_deref(),
            Some(sealed.as_str()),
            "{keeps}"
        );
    }

    // A refused remove removes nothing.
    let (status, body) = put(
        &state,
        &cookie,
        &id,
        json!({ "removeKey": true, "apiKey": "sk-other-key-0123456789" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "send apiKey or removeKey, not both");
    let (status, body) = put(&state, &cookie, &id, json!({ "removeKey": "yes" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        cipher(&state.pg, &id).await.as_deref(),
        Some(sealed.as_str())
    );

    // Remove key removes it: the row, the list the page reads, and the key
    // the gateway would send.
    let (status, body) = put(&state, &cookie, &id, json!({ "removeKey": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cipher(&state.pg, &id).await, None);
    assert!(!listed_has_key(&state, &cookie, &id).await);
    let ep = list_endpoints(&state.pg)
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.id == id)
        .expect("the endpoint is still there");
    assert_eq!(resolve_endpoint_key(&state, &ep).await, None);

    // And the trail says so. The audit is written off the request's clock.
    let mut after: Option<Value> = None;
    for _ in 0..30 {
        after = sqlx::query_scalar::<_, Option<Value>>(
            "select after from audit_log where target_type = 'endpoint' and target_id = $1 \
             and action = 'endpoint.update' and after ? 'apiKeyRemoved'",
        )
        .bind(&id)
        .fetch_optional(&state.pg)
        .await
        .unwrap()
        .flatten();
        if after.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(after, Some(json!({ "apiKeyRemoved": true })));

    cleanup(&state.pg, PREFIX).await;
}

/// Whether the row carries an admin's removal stamp.
async fn removal_stamped(pg: &PgPool, id: &str) -> bool {
    sqlx::query_scalar("select key_removed_at is not null from llm_endpoints where id = $1::uuid")
        .bind(id)
        .fetch_one(pg)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn a_removed_key_is_not_sealed_back_in_from_the_env_when_the_list_is_read() {
    let state = live_app_state().await;
    cleanup(&state.pg, ENV_PREFIX).await;
    let cookie = minted_admin(&state, ENV_PREFIX).await;

    // The env key an openai row names. A name of this run's own, not
    // OPENAI_API_KEY: the sealing reads `api_key_env`, else the provider's
    // default, through the same branch, and a real provider name set in this
    // process would be sealed into every keyless openai row the other live
    // tests make. key_env_allowed's shape: *_API_KEY, uppercase.
    let env_name = format!(
        "TALARIA_REMOVEKEY_{}_API_KEY",
        uuid::Uuid::new_v4().simple().to_string().to_uppercase()
    );
    let env_key = "sk-removekey-from-the-env-0123456789";
    // SAFETY: the var name is unique to this test run; no other thread reads it.
    unsafe { std::env::set_var(&env_name, env_key) };

    let (id,): (String,) = sqlx::query_as(
        "insert into llm_endpoints (name, provider, class, api_key_env) \
         values ($1, 'openai', 'cloud', $2) returning id::text",
    )
    .bind(format!("{ENV_PREFIX}-{}", uuid::Uuid::new_v4().simple()))
    .bind(&env_name)
    .fetch_one(&state.pg)
    .await
    .unwrap();
    invalidate_endpoints_cache();

    // The sealing this guards against is real: a keyless row naming a set
    // key env has that key sealed into it.
    migrate_env_keys_to_cipher(&state).await.unwrap();
    assert!(
        cipher(&state.pg, &id).await.is_some(),
        "the env key is sealed in"
    );
    assert!(listed_has_key(&state, &cookie, &id).await);

    // Remove key, then read the list the way the modal's refresh does, twice.
    let (status, body) = put(&state, &cookie, &id, json!({ "removeKey": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cipher(&state.pg, &id).await, None);
    assert!(removal_stamped(&state.pg, &id).await);
    assert!(!listed_has_key(&state, &cookie, &id).await);
    assert!(!listed_has_key(&state, &cookie, &id).await);
    // The list's sealing runs off the request; run it here as well, so it has
    // certainly run after the removal, then give the spawned ones a moment.
    migrate_env_keys_to_cipher(&state).await.unwrap();
    for _ in 0..10 {
        assert_eq!(
            cipher(&state.pg, &id).await,
            None,
            "the removed key stays removed"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!listed_has_key(&state, &cookie, &id).await);
    // Calls still fall back to the key env, as the modal says ("No key
    // stored. Using $…"): the removal is of the stored key.
    invalidate_endpoint_key(Some(&id));
    let ep = list_endpoints(&state.pg)
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.id == id)
        .expect("the endpoint is still there");
    assert_eq!(
        resolve_endpoint_key(&state, &ep).await.as_deref(),
        Some(env_key)
    );

    // Saving a key lifts the stamp. A key that then goes missing any other
    // way (secret_health clears one it cannot open) is filled from the env.
    let (status, body) = put(
        &state,
        &cookie,
        &id,
        json!({ "apiKey": "sk-removekey-saved-0123456789" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(cipher(&state.pg, &id).await.is_some());
    assert!(!removal_stamped(&state.pg, &id).await);
    sqlx::query("update llm_endpoints set api_key_cipher = null where id = $1::uuid")
        .bind(&id)
        .execute(&state.pg)
        .await
        .unwrap();
    migrate_env_keys_to_cipher(&state).await.unwrap();
    assert!(
        cipher(&state.pg, &id).await.is_some(),
        "an unstamped keyless row is filled"
    );

    cleanup(&state.pg, ENV_PREFIX).await;
    // SAFETY: as above.
    unsafe { std::env::remove_var(&env_name) };
}
