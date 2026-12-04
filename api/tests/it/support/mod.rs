// Shared support for the live (`#[ignore]`d) integration tests.
//
// WHY THIS FILE EXISTS: every one of these helpers was copied per test binary —
// 19 `pool()`/`pg()` pairs, 6 `fabricate_user`, 3 `person`, 3
// `sweep_user_rows`, 3 `app_state`, and the same DATABASE_URL expect string 25
// times. An integration test is its own crate, so a helper shared between two
// of them HAD to be copied; that is the whole reason the copies exist, and it
// is also why they drifted (four spellings of the expect string, three of the
// fixture prefix). The copy is not the bug — the bug is that the copy is
// invisible. This module makes it one file.
//
// Every helper here is a straight lift: same SQL, same ordering, same panic
// messages. The per-binary variation (the fixture prefix) is a PARAMETER, not
// a second function.
//
// Integration tests compile this module per binary, so each crate sees helpers
// it does not use; that is what the allow is for.
#![allow(dead_code)]

use sqlx::PgPool;

/// The panic message for a missing DATABASE_URL, spelled once. It says where
/// to get one because the alternative is a test that "cannot find" a database
/// nobody told you to start.
pub const DATABASE_URL_EXPECT: &str =
    "set DATABASE_URL (source ui/.env) to run the ignored live tests";

/// A pool against the developer's stack.
pub async fn pg() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect(DATABASE_URL_EXPECT);
    PgPool::connect(&url).await.expect("connect")
}

/// The statement of ui/src/server/db/pg.ts's MIGRATIONS array that holds
/// `needle`, verbatim: the text every database runs at boot. A statement
/// carries no backtick (check-invariants.mjs refuses one), so the backticks
/// either side of the needle are its own.
pub fn migration_holding(needle: &str) -> String {
    const PG_TS: &str = include_str!("../../../../ui/src/server/db/pg.ts");
    let start = PG_TS
        .find("const MIGRATIONS: string[] = [")
        .expect("pg.ts has its MIGRATIONS array");
    let at = start
        + PG_TS[start..]
            .find(needle)
            .unwrap_or_else(|| panic!("no migration holds {needle:?}"));
    let open = PG_TS[..at].rfind('`').expect("its opening backtick") + 1;
    let close = at + PG_TS[at..].find('`').expect("its closing backtick");
    PG_TS[open..close].to_string()
}

/// Set the boot-injected seams a test binary needs. A test binary never runs
/// `register_all` (it is the scheduler's arming path, and wants an AppState),
/// so any OnceLock edge a test exercises has to be set here, exactly the way
/// `register_all` sets it in production — same closure, same target. Today
/// that is the attribution ladder's CONVERSATION_OWNER (the chatter rung is
/// silently skipped when it is unset, which is precisely how it went dead in
/// production for as long as it did) — and uploads' KB_DOC_ALLOWS_READ,
/// which went dead the same way and was only caught by review (the
/// kb-body-embedded upload read answered 404 for every non-owner reader).
pub fn wire_boot_seams() {
    let _ = talaria_api::attribution::CONVERSATION_OWNER.set(std::sync::Arc::new(|pg, id| {
        Box::pin(async move { talaria_api::conversations::conversation_owner(&pg, &id).await })
    }));
    let _ = talaria_workchains::GET_TASK.set(std::sync::Arc::new(|pg, id| {
        Box::pin(async move { talaria_tasks::get_task(&pg, &id).await })
    }));
    let _ = talaria_inbox_focus::GET_TASK.set(std::sync::Arc::new(|pg, id| {
        Box::pin(async move { talaria_tasks::get_task(&pg, &id).await })
    }));
    let _ =
        talaria_uploads::KB_DOC_ALLOWS_READ.set(std::sync::Arc::new(|pg, doc_id, user_id, who| {
            Box::pin(async move {
                let Ok(Some(doc)) = talaria_kb::get_doc(&pg, &doc_id).await else {
                    return false;
                };
                let Ok(effective) = talaria_kb::effective_doc_perms(&pg, &doc).await else {
                    return false;
                };
                let team_ids = talaria_teams::team_ids_for_user(&pg, &user_id)
                    .await
                    .unwrap_or_default();
                talaria_kb_perms::can_read(
                    &effective.perms,
                    Some(&user_id),
                    who.as_deref(),
                    &effective.grants,
                    &team_ids,
                )
            })
        }));
}

/// A member user row, with the sub/email/name the caller names.
pub async fn person(pg: &PgPool, sub: &str, email: &str, name: &str) -> String {
    let (id,): (String,) = sqlx::query_as(
        "insert into users (sub, email, name, role) values ($1, $2, $3, 'member') returning id::text",
    )
    .bind(sub)
    .bind(email)
    .bind(name)
    .fetch_one(pg)
    .await
    .unwrap();
    id
}

/// A throwaway user whose `sub` carries `<prefix>:<tag>:<uuid>`, so the
/// binary's own sweep pattern (`sub like '<prefix>:<tag>:%'`) can clean up
/// after a failed run. Returns the new row's id.
pub async fn fabricate_user(pg: &PgPool, prefix: &str, tag: &str) -> String {
    let sub = format!("{prefix}:{tag}:{}", uuid::Uuid::new_v4());
    sqlx::query("insert into users (sub) values ($1)")
        .bind(&sub)
        .execute(pg)
        .await
        .unwrap();
    sqlx::query_scalar("select id::text from users where sub = $1")
        .bind(&sub)
        .fetch_one(pg)
        .await
        .unwrap()
}

/// Delete the rows `fabricate_user` made for this prefix+tag. Run it at the
/// START of a test: a failed previous run's leftovers would otherwise shadow
/// the next one's assertions.
pub async fn sweep_user_rows(pg: &PgPool, prefix: &str, tag: &str) {
    sqlx::query("delete from users where sub like $1")
        .bind(format!("{prefix}:{tag}:%"))
        .execute(pg)
        .await
        .unwrap();
}

/// The app's state, built from the ambient env with a DEAD redis
/// (`redis://127.0.0.1:1`) — the shape the tests that exercise a route's
/// Postgres path use, where a live redis would only add a second dependency to
/// the failure they are actually driving.
pub async fn app_state() -> talaria_state::AppState {
    let cfg = talaria_config::Config::from_parts(
        std::env::var("DATABASE_URL").unwrap_or_default(),
        "redis://127.0.0.1:1".into(),
        std::env::var("TALARIA_SECRET_KEY").unwrap_or_default(),
        std::env::var("TALARIA_SECRET_KEY_FILE").unwrap_or_default(),
        String::new(),
        String::new(),
    )
    .expect("test config assembles");
    talaria_state::AppState::new(talaria_api::db::pool(&cfg), std::sync::Arc::new(cfg))
}

/// The app's state against the developer's LIVE Postgres AND Redis — for the
/// tests that drive the real router through a minted session cookie.
pub async fn live_app_state() -> talaria_state::AppState {
    // Route errors answer a bare 500 and say why only through `tracing`; with
    // no subscriber that reason is lost, and a failing assertion on the status
    // is all CI shows. The test writer lands it in the captured stdout the
    // harness prints for a FAILED test. `error` unless RUST_LOG says otherwise.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("error")),
        )
        .with_test_writer()
        .try_init();
    let cfg = talaria_config::Config::from_parts(
        std::env::var("DATABASE_URL").expect(DATABASE_URL_EXPECT),
        std::env::var("REDIS_URL").expect("set REDIS_URL (source ui/.env)"),
        std::env::var("TALARIA_SECRET_KEY").unwrap_or_default(),
        std::env::var("TALARIA_SECRET_KEY_FILE").unwrap_or_default(),
        String::new(),
        String::new(),
    )
    .expect("test config assembles");
    talaria_state::AppState::new(talaria_api::db::pool(&cfg), std::sync::Arc::new(cfg))
}

/// A member row (sub `<prefix>:<uuid>`, the given email) with a session
/// minted the way the auth routes mint one. Returns (user id, cookie header).
pub async fn minted_member_with_email(
    state: &talaria_state::AppState,
    prefix: &str,
    email: &str,
) -> (String, String) {
    let sub = format!("{prefix}:{}", uuid::Uuid::new_v4());
    let (id,): (String,) = sqlx::query_as(
        "insert into users (sub, email, role) values ($1, $2, 'member') returning id::text",
    )
    .bind(&sub)
    .bind(email)
    .fetch_one(&state.pg)
    .await
    .unwrap();
    let user = talaria_api::session::SessionUser {
        id: id.clone(),
        sub,
        email: Some(email.to_string()),
        name: None,
        picture: None,
        role: "member".into(),
        provider: "password".into(),
    };
    let sid = talaria_api::session::create_session(state, &user)
        .await
        .expect("session mints");
    (id, format!("talaria_session={sid}"))
}

/// One request through the REAL router, answered RAW: the status, the
/// response headers, and the body bytes.
///
/// `call_json` is this function with the body parsed and the headers thrown
/// away, which is everything a JSON route's test needs and nothing a
/// file-serving route's test can use: a document download is proven by its
/// bytes (a zip is a zip) and by what the headers say it is (a .docx served
/// as application/json saves as a broken file). Both answers come from the
/// same request, so they live in one function.
pub async fn call_bytes(
    state: &talaria_state::AppState,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<serde_json::Value>,
) -> (axum::http::StatusCode, axum::http::HeaderMap, Vec<u8>) {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder().method(method).uri(path);
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    let req = match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(axum::body::Body::from(b.to_string())),
        None => req.body(axum::body::Body::empty()),
    }
    .unwrap();
    let res = talaria_api::routes::router(state.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let raw = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, headers, raw.to_vec())
}

/// One request through the REAL router. Returns the status and the body as
/// JSON (Null when the body is not JSON).
pub async fn call_json(
    state: &talaria_state::AppState,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<serde_json::Value>,
) -> (axum::http::StatusCode, serde_json::Value) {
    let (status, _headers, raw) = call_bytes(state, method, path, cookie, body).await;
    (
        status,
        serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null),
    )
}
