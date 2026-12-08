// Live-DB + live-Redis proof of the decision hosts: the v1 row upgraded on
// the first save with its ciphertext byte for byte, a legacy built-in pick
// (decided and Tested), an endpoint-form pick and a borrowing host reaching
// a loopback stand-in with the right key and the right bytes, Test answering
// every primitive and quoting a refusal word for word, a host speaking
// OpenAI's Decisions shape sent that shape's bytes and read in question order
// with its usage on every judgment (and never asked without a model), a host
// edit that forgets its kept Test and drops its key at another origin, a provider
// removal that names the decision model and leaves a borrowing host needing a
// key, a cleared host key that reads "Needs a key", a forced host removal
// that records nothing, a Test that outlives its client, and the reads the
// hosts page makes: the pick in words, the endpoints that may lend a host its
// key, and the v1 bodies refused now that the panel that sent them is gone.
//
// THE STAND-IN IS ONE LOOPBACK LISTENER per test, answering every POST with
// whatever the test set and recording what it was sent. A loopback port can
// receive another process's stray `GET /`, so the assertions read only the
// POSTs to the path the code dials.
//
// ONE TEST AT A TIME. Every test here writes the instance's one decision
// config row, so they hold a module lock; each saves that row (and the catalog
// and Test caches) first and puts them back before asserting.
// House rule: #[ignore]d; ci.yml's api job runs it in its live-DB steps.
//
//   source ui/.env && cargo test -p talaria-api --test it decide_hosts_live:: -- --ignored

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use talaria_api::gateway::registry::invalidate_endpoints_cache;
use talaria_api::session::{SessionUser, create_session};
use talaria_api::state::AppState;
use talaria_decide::shadow::{self, Compare, noul_agrees};
use talaria_decide::{Ask, Question};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::support::{call_json, live_app_state};

const PREFIX: &str = "decide-hosts-live";

pub(crate) static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The settings rows these tests write.
const ROWS: [&str; 3] = ["decide_config", "decide_probe", "decide_catalog"];

// ── The stand-in ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub(crate) struct Seen {
    method: String,
    path: String,
    auth: Option<String>,
    body: Value,
}

#[derive(Clone)]
pub(crate) struct StandIn {
    pub(crate) base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    /// What every POST is answered with: status, body, delay.
    reply: Arc<Mutex<(u16, String, u64)>>,
}

impl StandIn {
    pub(crate) fn answer(&self, status: u16, body: &str, delay_ms: u64) {
        *self.reply.lock().unwrap() = (status, body.to_string(), delay_ms);
    }

    /// The POSTs to `path` — the only requests a test reads.
    pub(crate) fn posts(&self, path: &str) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.method == "POST" && s.path == path)
            .cloned()
            .collect()
    }
}

/// HTTP/1.1, one request per connection.
pub(crate) async fn stand_in() -> StandIn {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let reply = Arc::new(Mutex::new((404u16, String::from("{}"), 0u64)));
    let (seen_by, reply_by) = (seen.clone(), reply.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (seen, reply) = (seen_by.clone(), reply_by.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                let head_end = loop {
                    let Ok(n) = sock.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.lines();
                let mut first = lines.next().unwrap_or("").split(' ');
                let method = first.next().unwrap_or("").to_string();
                let path = first.next().unwrap_or("").to_string();
                let mut len = 0usize;
                let mut auth = None;
                for l in lines {
                    if let Some((k, v)) = l.split_once(':') {
                        match k.trim().to_ascii_lowercase().as_str() {
                            "content-length" => len = v.trim().parse().unwrap_or(0),
                            "authorization" => auth = Some(v.trim().to_string()),
                            _ => {}
                        }
                    }
                }
                while buf.len() < head_end + len {
                    let Ok(n) = sock.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let end = (head_end + len).min(buf.len());
                let body = serde_json::from_slice(&buf[head_end..end]).unwrap_or(Value::Null);
                let post = method == "POST";
                seen.lock().unwrap().push(Seen {
                    method,
                    path,
                    auth,
                    body,
                });
                let (status, text, delay) = if post {
                    reply.lock().unwrap().clone()
                } else {
                    (404, "{}".to_string(), 0)
                };
                if delay > 0 {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                let head = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    text.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(text.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    StandIn { base, seen, reply }
}

/// A talaria-decide fixture, by its path in that crate.
fn fixture(path: &str) -> String {
    let full = format!(
        "{}/crates/talaria-decide/tests/fixtures/{path}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}"))
}

// ── The instance ─────────────────────────────────────────────────────────────

pub(crate) async fn snapshot(pg: &PgPool) -> Vec<(&'static str, Option<Value>)> {
    let mut out = Vec::new();
    for key in ROWS {
        out.push((
            key,
            talaria_settings::try_get_setting(pg, key)
                .await
                .expect("the settings read runs"),
        ));
    }
    out
}

pub(crate) async fn restore(pg: &PgPool, saved: Vec<(&'static str, Option<Value>)>) {
    for (key, v) in saved {
        match v {
            Some(v) => talaria_settings::set_setting(pg, key, &v)
                .await
                .expect("the saved row goes back"),
            None => {
                sqlx::query("delete from app_settings where key = $1")
                    .bind(key)
                    .execute(pg)
                    .await
                    .expect("the row goes");
                talaria_settings::forget_hot(key);
            }
        }
    }
}

pub(crate) async fn cleanup(pg: &PgPool) {
    // The ledger rows these tests' decision calls booked: under an endpoint
    // of ours (a pick on Your language models) or a `Live …` host's id. Their
    // writes are detached, so each test's own cleanup also takes the last
    // test's stragglers.
    sqlx::query(
        "delete from usage_events where source = 'decision' \
           and (endpoint like $1 or starts_with(endpoint, 'decide:live-'))",
    )
    .bind(format!("{PREFIX}-%"))
    .execute(pg)
    .await
    .unwrap();
    // A price an admin set on one of our endpoints' models (the metering
    // test's "included in a plan").
    sqlx::query("delete from model_price_overrides where endpoint like $1")
        .bind(format!("{PREFIX}-%"))
        .execute(pg)
        .await
        .unwrap();
    sqlx::query(
        "delete from audit_log where target_type = 'endpoint' and target_id in \
         (select id::text from llm_endpoints where name like $1)",
    )
    .bind(format!("{PREFIX}-%"))
    .execute(pg)
    .await
    .unwrap();
    sqlx::query("delete from llm_endpoints where name like $1")
        .bind(format!("{PREFIX}-%"))
        .execute(pg)
        .await
        .unwrap();
    invalidate_endpoints_cache();
    sqlx::query("delete from users where sub like $1")
        .bind(format!("{PREFIX}:%"))
        .execute(pg)
        .await
        .unwrap();
}

/// An admin with a session minted the way the auth routes mint one.
pub(crate) async fn minted_admin(state: &AppState) -> String {
    let sub = format!("{PREFIX}:{}", uuid::Uuid::new_v4());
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

/// One Language-models endpoint, its key sealed the way the registry seals it.
pub(crate) async fn endpoint(
    state: &AppState,
    provider: &str,
    base: &str,
    models: &[&str],
    key: &str,
    defaults: Value,
) -> (String, String) {
    let sb = state.secretbox().await.expect("the secretbox loads");
    let name = format!("{PREFIX}-{}", uuid::Uuid::new_v4().simple());
    let (id,): (String,) = sqlx::query_as(
        "insert into llm_endpoints (name, provider, base_url, class, api_key_cipher, models, request_defaults) \
         values ($1, $2, $3, 'cloud', $4, $5::jsonb, $6::jsonb) returning id::text",
    )
    .bind(&name)
    .bind(provider)
    .bind(base)
    .bind(sb.seal(key).expect("seals"))
    .bind(json!(models))
    .bind(defaults)
    .fetch_one(&state.pg)
    .await
    .unwrap();
    invalidate_endpoints_cache();
    (id, name)
}

pub(crate) async fn admin(
    state: &AppState,
    cookie: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call_json(state, method, path, Some(cookie), body).await
}

/// Add a host through the route, answering its id.
pub(crate) async fn add_host(state: &AppState, cookie: &str, body: Value) -> String {
    let (status, got) = admin(state, cookie, "POST", "/api/admin/decide/hosts", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    got["host"]["id"]
        .as_str()
        .expect("the host's id")
        .to_string()
}

pub(crate) async fn pick(state: &AppState, cookie: &str, pick: Value) {
    let (status, got) = admin(
        state,
        cookie,
        "PUT",
        "/api/admin/decide",
        Some(json!({ "use": pick })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
}

/// The GET's entry for one host.
async fn host_view(state: &AppState, cookie: &str, id: &str) -> Value {
    let (status, got) = admin(state, cookie, "GET", "/api/admin/decide", None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    got["hosts"]
        .as_array()
        .and_then(|hs| hs.iter().find(|h| h["id"] == id))
        .cloned()
        .unwrap_or(Value::Null)
}

pub(crate) fn label() -> String {
    format!("Live {}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// A System One reply answering the Test's three questions.
pub(crate) const PROBE_ANSWERS: &str = r#"{"model":"stand-in-1","answers":{"noul":{"type":"noul","noul":0.96},"choice":{"type":"choice","choice":"billing","probabilities":{"billing":0.9,"technical":0.05,"sales":0.05},"confidence":0.9},"score":{"type":"score","score":1.8,"probabilities":{"0":0.05,"1":0.1,"2":0.85},"confidence":0.85}},"usage":{"input_tokens":40,"output_tokens":6}}"#;

// ── The tests ────────────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn a_v1_row_upgrades_only_on_save_and_its_ciphertext_moves_byte_for_byte() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let sb = state.secretbox().await.expect("the secretbox loads");
    let sealed = sb
        .seal("ts-key-for-the-upgrade-test-0123456789")
        .expect("seals");
    let v1 =
        json!({"provider": "jev", "model": "jev-latest", "keySealed": sealed, "timeoutMs": 4000});
    talaria_settings::set_setting(&pg, "decide_config", &v1)
        .await
        .unwrap();

    let (status, got) = admin(&state, &cookie, "GET", "/api/admin/decide", None).await;
    let row_after_read = talaria_settings::try_get_setting(&pg, "decide_config")
        .await
        .unwrap();
    let (put_status, put_body) = admin(
        &state,
        &cookie,
        "PUT",
        "/api/admin/decide",
        Some(json!({"timeoutMs": 5000})),
    )
    .await;
    let row_after_save = talaria_settings::try_get_setting(&pg, "decide_config")
        .await
        .unwrap()
        .expect("the row is there");
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert_eq!(status, StatusCode::OK, "{got}");
    let typesafe = got["hosts"]
        .as_array()
        .and_then(|hs| hs.iter().find(|h| h["id"] == "typesafe"))
        .expect("the v1 jev row reads as a TypeSafe host");
    assert_eq!(typesafe["hasKey"], json!(true));
    assert_eq!(typesafe["status"]["word"], json!("Key stored"));
    assert_eq!(
        got["use"],
        json!({"host": "typesafe", "model": "jev-latest"})
    );
    // The upgraded row's pick reads as ready, and no v1 view rides along.
    assert_eq!(got["useStatus"], json!({"state": "ready"}));
    for v1 in ["providers", "config", "configured"] {
        assert!(got.get(v1).is_none(), "{v1} is gone from the GET");
    }
    assert!(
        !got.to_string().contains(&sealed),
        "no view carries the seal"
    );
    assert_eq!(row_after_read, Some(v1), "a read writes nothing");

    assert_eq!(put_status, StatusCode::OK, "{put_body}");
    assert_eq!(row_after_save["v"], json!(2));
    assert_eq!(row_after_save["timeoutMs"], json!(5000));
    assert_eq!(
        row_after_save["keySealed"]["typesafe"].as_str(),
        Some(sealed.as_str()),
        "the same ciphertext, byte for byte"
    );
    assert_eq!(
        sb.open(row_after_save["keySealed"]["typesafe"].as_str().unwrap())
            .expect("it still opens"),
        "ts-key-for-the-upgrade-test-0123456789"
    );
    assert_eq!(
        row_after_save["use"],
        json!({"host": "typesafe", "model": "jev-latest"})
    );
    assert!(row_after_save.get("provider").is_none());
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn a_legacy_built_in_pick_and_a_borrowing_host_send_the_right_bytes_with_the_right_key() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;
    let http = talaria_retrieval_http::real_http();

    // A v1 gateway row, endpoint:model, on an endpoint at the stand-in. The
    // reply is OpenAI's documented chat.completion shape with logprobs (built
    // here, not captured): YES at -0.05 against NO at -3.0.
    let (_ep, ep_name) = endpoint(
        &state,
        "custom",
        &format!("{}/v1", si.base),
        &["judge-model"],
        "ep-key-for-the-legacy-row-0123456789",
        json!({}),
    )
    .await;
    talaria_settings::set_setting(
        &pg,
        "decide_config",
        &json!({"provider": "gateway", "model": format!("{ep_name}:judge-model")}),
    )
    .await
    .unwrap();
    si.answer(
        200,
        r#"{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"judge-model-2026","choices":[{"index":0,"message":{"role":"assistant","content":"YES","refusal":null},"logprobs":{"content":[{"token":"YES","logprob":-0.05,"top_logprobs":[{"token":"YES","logprob":-0.05},{"token":"NO","logprob":-3.0}]}],"refusal":null},"finish_reason":"stop"}],"usage":{"prompt_tokens":60,"completion_tokens":1,"total_tokens":61}}"#,
        0,
    );
    let ask = Ask::new(json!({"report": "the deploy is failing"}))
        .q("q", Question::noul("Is this urgent?"));
    let legacy = talaria_decide::try_decide(&state, &http, &ask).await;
    let chat_posts = si.posts("/v1/chat/completions");
    // THE SAME ROW, TESTED as the tab tests it: the upgraded pick names no
    // endpoint, and the Test resolves it as the call above did — the same
    // bytes, the same key — and keeps it under the key the tab reads.
    let legacy_model = format!("{ep_name}:judge-model");
    let (legacy_test_status, legacy_test) = admin(
        &state,
        &cookie,
        "POST",
        "/api/admin/decide/hosts/providers/test",
        Some(json!({"model": legacy_model})),
    )
    .await;
    let legacy_test_posts: Vec<Seen> = si
        .posts("/v1/chat/completions")
        .into_iter()
        .skip(chat_posts.len())
        .collect();
    let legacy_kept = talaria_settings::try_get_setting(&pg, "decide_probe")
        .await
        .unwrap()
        .unwrap_or(Value::Null);

    // A custom host borrowing an OpenRouter endpoint's key, at the same host,
    // on OpenRouter's decision route; the endpoint's no-train toggle is on.
    let (or_ep, _) = endpoint(
        &state,
        "openrouter",
        &format!("{}/api/v1", si.base),
        &[],
        "or-key-lent-to-the-decision-host-0123456789",
        json!({"provider": {"data_collection": "deny"}}),
    )
    .await;
    let id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label(), "url": si.base, "wire": "systemone",
               "path": "/api/alpha/decisions", "keyFrom": or_ep}),
    )
    .await;
    pick(
        &state,
        &cookie,
        json!({"host": id, "model": "typesafe/jev-1.13"}),
    )
    .await;
    si.answer(200, &fixture("answers/openrouter-decisions-200.json"), 0);
    let score = Ask::new(json!({"ticket": "checkout is down"})).q(
        "urgency",
        Question::score(
            "How urgent is this ticket?",
            vec!["wait".into(), "this week".into(), "now".into()],
        ),
    );
    let borrowed = talaria_decide::try_decide(&state, &http, &score).await;
    let decision_posts = si.posts("/api/alpha/decisions");

    // The same borrowed key on a chat host: the endpoint's defaults ride the
    // body as on every relay call to it, and OpenRouter's require_parameters.
    let chat_id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label(), "url": si.base, "wire": "chat",
               "keyFrom": or_ep}),
    )
    .await;
    pick(
        &state,
        &cookie,
        json!({"host": chat_id, "model": "judge-model"}),
    )
    .await;
    si.answer(
        200,
        r#"{"id":"chatcmpl-2","object":"chat.completion","created":1,"model":"judge-model","choices":[{"index":0,"message":{"role":"assistant","content":"NO"},"logprobs":{"content":[{"token":"NO","logprob":-0.1,"top_logprobs":[{"token":"NO","logprob":-0.1},{"token":"YES","logprob":-2.5}]}]},"finish_reason":"stop"}]}"#,
        0,
    );
    let borrowed_chat = talaria_decide::try_decide(&state, &http, &ask).await;
    let borrowed_chat_posts = si.posts("/chat/completions");
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert!(borrowed_chat.expect("the chat host answers")["q"].calibrated);
    assert_eq!(borrowed_chat_posts.len(), 1, "{borrowed_chat_posts:?}");
    let sent = &borrowed_chat_posts[0];
    assert_eq!(
        sent.auth.as_deref(),
        Some("Bearer or-key-lent-to-the-decision-host-0123456789")
    );
    assert_eq!(sent.body["provider"]["data_collection"], json!("deny"));
    assert_eq!(sent.body["provider"]["require_parameters"], json!(true));
    assert_eq!(sent.body["temperature"], json!(0), "decide's own keys win");

    assert_eq!(legacy_test_status, StatusCode::OK, "{legacy_test}");
    assert_eq!(legacy_test["ok"], json!(true), "{legacy_test}");
    assert_eq!(
        legacy_test["outcomes"]["noul"]["calibrated"],
        json!(true),
        "{legacy_test}"
    );
    assert!(
        !legacy_test_posts.is_empty(),
        "the Test reached the endpoint"
    );
    for sent in &legacy_test_posts {
        assert_eq!(
            sent.auth.as_deref(),
            Some("Bearer ep-key-for-the-legacy-row-0123456789")
        );
        assert_eq!(sent.body["model"], json!("judge-model"));
        assert!(sent.body.get("provider").is_none(), "{}", sent.body);
    }
    assert_eq!(
        legacy_kept[format!("providers||{legacy_model}").as_str()]["state"],
        json!("done"),
        "{legacy_kept}"
    );

    let legacy = legacy.expect("the legacy row answers");
    assert!(legacy["q"].calibrated, "a real distribution");
    assert!(legacy["q"].answer.probability().unwrap() > 0.9);
    assert_eq!(chat_posts.len(), 1, "{chat_posts:?}");
    let sent = &chat_posts[0];
    assert_eq!(
        sent.auth.as_deref(),
        Some("Bearer ep-key-for-the-legacy-row-0123456789")
    );
    // The legacy bytes: none of the endpoint form's extras.
    assert_eq!(sent.body["model"], json!("judge-model"));
    assert_eq!(sent.body["top_logprobs"], json!(4));
    assert!(sent.body.get("provider").is_none(), "{}", sent.body);

    let borrowed = borrowed.expect("the borrowing host answers");
    assert!(borrowed["urgency"].calibrated);
    assert!((borrowed["urgency"].answer.position().unwrap() - 1.99).abs() < 1e-6);
    assert_eq!(decision_posts.len(), 1, "{decision_posts:?}");
    let sent = &decision_posts[0];
    assert_eq!(
        sent.auth.as_deref(),
        Some("Bearer or-key-lent-to-the-decision-host-0123456789"),
        "the bearer is the lending endpoint's key"
    );
    assert_eq!(sent.body["model"], json!("typesafe/jev-1.13"));
    // THE NO-TRAIN TOGGLE RIDES ALONG into the request's own provider field.
    assert_eq!(sent.body["provider"]["data_collection"], json!("deny"));
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn test_answers_every_primitive_and_quotes_a_refusal_word_for_word() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;
    let host_key = "host-key-for-the-test-route-0123456789";
    let id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label(), "url": si.base, "wire": "systemone",
               "path": "/v1/decisions", "apiKey": host_key}),
    )
    .await;
    let test = |body: Value| {
        let (state, cookie, id) = (state.clone(), cookie.clone(), id.clone());
        async move {
            admin(
                &state,
                &cookie,
                "POST",
                &format!("/api/admin/decide/hosts/{id}/test"),
                Some(body),
            )
            .await
        }
    };
    si.answer(200, PROBE_ANSWERS, 0);
    let (status, answered) = test(json!({"model": "m"})).await;
    let posts = si.posts("/v1/decisions");
    let (_, after_answer) = admin(&state, &cookie, "GET", "/api/admin/decide", None).await;
    si.answer(403, &fixture("answers/typesafe-models-403.json"), 0);
    let (refused_status, refused) = test(json!({"model": "m"})).await;
    let kept = talaria_settings::try_get_setting(&pg, "decide_probe")
        .await
        .unwrap()
        .unwrap_or(Value::Null);
    // An edit to what the host is forgets what was read from it: a new path
    // on the same origin keeps the key, and the kept Test goes.
    let host_path = format!("/api/admin/decide/hosts/{id}");
    let (_, path_edit) = admin(
        &state,
        &cookie,
        "PUT",
        &host_path,
        Some(json!({"path": "/v2/decisions"})),
    )
    .await;
    let after_edit = talaria_settings::try_get_setting(&pg, "decide_probe")
        .await
        .unwrap()
        .unwrap_or(Value::Null);
    // A URL at another origin (the same port under another host name) drops
    // the host's own key: it was saved for the address the host had.
    let (_, url_edit) = admin(
        &state,
        &cookie,
        "PUT",
        &host_path,
        Some(json!({"url": si.base.replace("127.0.0.1", "localhost")})),
    )
    .await;
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert_eq!(path_edit["host"]["hasKey"], json!(true), "{path_edit}");
    assert_eq!(
        after_edit.get(format!("{id}||m").as_str()),
        None,
        "the Test kept for the old path is gone"
    );
    assert_eq!(url_edit["host"]["hasKey"], json!(false), "{url_edit}");

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["ok"], json!(true), "{answered}");
    for p in ["noul", "choice", "score"] {
        let o = &answered["outcomes"][p];
        assert_eq!(o["answered"], json!(true), "{p}: {answered}");
        assert_eq!(o["calibrated"], json!(true), "{p}: {answered}");
    }
    assert_eq!(answered["outcomes"]["choice"]["answer"], json!("billing"));
    assert_eq!(answered["model"], json!("stand-in-1"));
    assert_eq!(posts.len(), 1, "one request answers all three: {posts:?}");
    assert_eq!(
        posts[0].auth.as_deref(),
        Some(format!("Bearer {host_key}").as_str())
    );
    let key = format!("{id}||m");
    assert_eq!(after_answer["probes"][&key]["state"], json!("done"));

    assert_eq!(refused_status, StatusCode::OK);
    assert_eq!(refused["ok"], json!(false));
    assert_eq!(
        refused["refusal"],
        json!({"kind": "refused", "status": 403,
               "message": "Must supply an API key! Check your request and try again."})
    );
    assert_eq!(
        kept[&key]["refusal"], refused["refusal"],
        "kept as answered"
    );
    assert!(!kept.to_string().contains(host_key));
}

/// An OpenAI Decisions reply answering the Test's three questions in the
/// order they are asked — the ask's ids sorted: choice, noul, score — each
/// named, with the usage block OpenAI and Vercel document. Built here from
/// their documented shape: no host answers this shape without a key.
const DECISIONS_ANSWERS: &str = r#"{"model":"stand-in-decisions-1","answers":[{"type":"choice","name":"choice","choice":"billing","confidence":0.9,"probabilities":[{"value":"billing","probability":0.9},{"value":"technical","probability":0.05},{"value":"sales","probability":0.05}]},{"type":"predicate","name":"noul","probability":0.96},{"type":"score","name":"score","score":1.8,"confidence":0.85,"probabilities":[{"value":0,"label":"calm, a routine request","probability":0.05},{"value":1,"label":"annoyed, but patient","probability":0.1},{"value":2,"label":"upset, and needs it fixed now","probability":0.85}]}],"usage":{"input_tokens":120,"output_tokens":0,"total_tokens":120}}"#;

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn an_openai_decisions_host_is_tested_and_asked_in_the_shape_it_documents() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;
    let http = talaria_retrieval_http::real_http();
    let host_key = "host-key-for-the-decisions-wire-0123456789";
    // A custom endpoint declaring the OpenAI Decisions wire and no path of
    // its own: it posts to that wire's route.
    let id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label(), "url": si.base, "wire": "decisions",
               "apiKey": host_key}),
    )
    .await;
    let view = host_view(&state, &cookie, &id).await;
    let test = |body: Value| {
        let (state, cookie, id) = (state.clone(), cookie.clone(), id.clone());
        async move {
            admin(
                &state,
                &cookie,
                "POST",
                &format!("/api/admin/decide/hosts/{id}/test"),
                Some(body),
            )
            .await
        }
    };
    // NO MODEL NAMED: every request on this wire carries one, so the host
    // alone is neither Tested nor a usable pick — nothing is sent.
    let (_, no_model) = test(json!({})).await;
    let sent_without_model = si.posts("/v1/decisions").len();
    pick(&state, &cookie, json!({"host": id})).await;
    let (_, picked_alone) = admin(&state, &cookie, "GET", "/api/admin/decide", None).await;
    si.answer(200, DECISIONS_ANSWERS, 0);
    let (status, answered) = test(json!({"model": "m"})).await;
    let test_posts = si.posts("/v1/decisions");
    let (_, after_answer) = admin(&state, &cookie, "GET", "/api/admin/decide", None).await;
    // Picked, and asked through the port as a site asks it: the usage the
    // reply reports rides every judgment it answered.
    pick(&state, &cookie, json!({"host": id, "model": "m"})).await;
    let decided = talaria_decide::try_decide(
        &state,
        &http,
        &talaria_decide::probe::probe_ask(&["noul", "choice", "score"]),
    )
    .await;
    // The gateway's own observed refusal of a body without `input`.
    si.answer(400, &fixture("answers/vercel-decisions-400.json"), 0);
    let (_, refused) = test(json!({"model": "m"})).await;
    // A 2xx carrying only an error, in the error format Vercel documents for
    // this route.
    si.answer(
        200,
        r#"{"error":{"message":"Images must be base64-encoded image data URLs. External URLs and file IDs are not supported.","type":"invalid_request_error","param":"input[0].content[1].image_url","code":"invalid_request_error"}}"#,
        0,
    );
    let (_, refused_200) = test(json!({"model": "m"})).await;
    // Every question refused by the model, each in its own position.
    si.answer(
        200,
        r#"{"model":"m","answers":[{"type":"refusal","name":"choice"},{"type":"refusal","name":"noul"},{"type":"refusal","name":"score"}]}"#,
        0,
    );
    let (_, declined) = test(json!({"model": "m"})).await;
    let kept = talaria_settings::try_get_setting(&pg, "decide_probe")
        .await
        .unwrap()
        .unwrap_or(Value::Null);
    restore(&pg, saved).await;
    cleanup(&pg).await;

    // The host speaks the wire it declared, at that wire's route.
    assert_eq!(view["wire"], json!("decisions"), "{view}");
    assert_eq!(view["route"], json!(format!("{}/v1/decisions", si.base)));

    // The host alone: not sent, not ready, and said so.
    assert_eq!(sent_without_model, 0, "a body with no model was sent");
    assert_eq!(no_model["ok"], json!(false), "{no_model}");
    assert_eq!(
        no_model["refusal"]["kind"],
        json!("not-configured"),
        "{no_model}"
    );
    assert_eq!(
        picked_alone["useStatus"],
        json!({"state": "unusable", "reason": "No model is named."})
    );

    // THE BYTES SENT: one request for all three questions, the host's own
    // key, the model, the state as one user message's JSON part, and the
    // questions as one array in the ask's order, each named.
    assert_eq!(
        test_posts.len(),
        1,
        "one request answers all three: {test_posts:?}"
    );
    let sent = &test_posts[0];
    assert_eq!(
        sent.auth.as_deref(),
        Some(format!("Bearer {host_key}").as_str())
    );
    assert_eq!(sent.body["model"], json!("m"));
    assert!(sent.body.get("state").is_none(), "not the System One body");
    let state_sent = talaria_decide::probe::probe_ask(&[]).state;
    assert_eq!(
        sent.body["input"],
        json!([{"role": "user", "content": [{"type": "input_json", "data": state_sent}]}])
    );
    let questions = sent.body["questions"].as_array().expect("an array");
    let kinds: Vec<(&str, &str)> = questions
        .iter()
        .map(|q| {
            (
                q["type"].as_str().unwrap_or(""),
                q["name"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("choice", "choice"),
            ("predicate", "noul"),
            ("score", "score")
        ]
    );
    let values: Vec<&str> = questions[0]["choices"]
        .as_array()
        .expect("choices")
        .iter()
        .filter_map(|c| c["value"].as_str())
        .collect();
    assert_eq!(values, vec!["billing", "technical", "sales"]);
    assert_eq!(
        questions[1]["instructions"],
        json!(
            "Does the message ask for money back?\nTrue: the writer asks for a refund or for a charge to be reversed\nFalse: the writer asks for something else"
        )
    );
    assert_eq!(
        questions[2]["levels"],
        json!([{"label": "calm, a routine request"}, {"label": "annoyed, but patient"},
               {"label": "upset, and needs it fixed now"}])
    );

    // WHAT WAS KEPT: every primitive answered with the model's own
    // probabilities, the model the reply named, the result the server keeps.
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["ok"], json!(true), "{answered}");
    for p in ["noul", "choice", "score"] {
        let o = &answered["outcomes"][p];
        assert_eq!(o["answered"], json!(true), "{p}: {answered}");
        assert_eq!(o["calibrated"], json!(true), "{p}: {answered}");
    }
    assert_eq!(answered["outcomes"]["choice"]["answer"], json!("billing"));
    assert_eq!(answered["outcomes"]["noul"]["answer"], json!(0.96));
    assert_eq!(answered["model"], json!("stand-in-decisions-1"));
    let key = format!("{id}||m");
    assert_eq!(after_answer["probes"][&key]["state"], json!("done"));
    assert_eq!(after_answer["probes"][&key]["ok"], json!(true));

    // Asked by a site: the reply's usage on every judgment, `fanned` the
    // three that shared it.
    let decided = decided.expect("the host answers");
    assert_eq!(decided.len(), 3);
    for (q, j) in &decided {
        assert!(j.calibrated, "{q}");
        assert_eq!(j.tokens_in, Some(120), "{q}");
        assert_eq!(j.tokens_out, Some(0), "{q}");
        assert_eq!(j.fanned, 3, "{q}");
        assert_eq!(j.model.as_deref(), Some("stand-in-decisions-1"), "{q}");
        assert_eq!(j.provider, "custom", "{q}");
    }

    // Refusals in the host's own words: a 400, and a 2xx carrying an error.
    assert_eq!(
        refused["refusal"],
        json!({"kind": "refused", "status": 400,
               "message": "input: Invalid input: expected string, received undefined"})
    );
    assert_eq!(
        refused_200["refusal"],
        json!({"kind": "refused", "status": 200,
               "message": "Images must be base64-encoded image data URLs. External URLs and file IDs are not supported."})
    );
    // A model that declines every question is a decline, not a fault.
    assert_eq!(declined["ok"], json!(false), "{declined}");
    assert_eq!(
        declined["refusal"],
        json!({"kind": "declined", "message": "The model declined to answer."})
    );
    assert_eq!(
        kept[&key]["refusal"], declined["refusal"],
        "the last Test is the one kept"
    );
    assert!(!kept.to_string().contains(host_key));
}

/// The audit row a forced endpoint removal writes, polled: it is spawned.
async fn removal_audit(pg: &PgPool, ep: &str) -> Option<Value> {
    for _ in 0..30 {
        let audit = sqlx::query_scalar::<_, Option<Value>>(
            "select after from audit_log where target_type = 'endpoint' and target_id = $1 \
             and action = 'endpoint.delete'",
        )
        .bind(ep)
        .fetch_optional(pg)
        .await
        .unwrap()
        .flatten();
        if audit.is_some() {
            return audit;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn removing_a_provider_names_the_decision_model_and_force_lets_it_go() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;
    let http = talaria_retrieval_http::real_http();
    // An endpoint serving a model whose id has a colon, with the no-train
    // toggle on.
    let (ep, _) = endpoint(
        &state,
        "custom",
        &format!("{}/v1", si.base),
        &["llama3:8b"],
        "ep-key-for-the-removal-test-0123456789",
        json!({"provider": {"data_collection": "deny"}}),
    )
    .await;
    let host_label = label();
    let id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": host_label, "url": si.base, "wire": "chat", "keyFrom": ep}),
    )
    .await;
    let borrowing = host_view(&state, &cookie, &id).await;
    pick(
        &state,
        &cookie,
        json!({"host": "providers", "endpoint": ep, "model": "llama3:8b"}),
    )
    .await;
    // THE ENDPOINT FORM ON THE WIRE: the endpoint's route, its key, the
    // model id whole and the endpoint's defaults.
    si.answer(
        200,
        r#"{"id":"chatcmpl-3","object":"chat.completion","created":1,"model":"llama3:8b","choices":[{"index":0,"message":{"role":"assistant","content":"YES"},"logprobs":{"content":[{"token":"YES","logprob":-0.05,"top_logprobs":[{"token":"YES","logprob":-0.05},{"token":"NO","logprob":-3.0}]}]},"finish_reason":"stop"}]}"#,
        0,
    );
    let ask = Ask::new(json!({"report": "the deploy is failing"}))
        .q("q", Question::noul("Is this urgent?"));
    let endpoint_form = talaria_decide::try_decide(&state, &http, &ask).await;
    let endpoint_form_posts = si.posts("/v1/chat/completions");
    let path = format!("/api/fleet/endpoints/{ep}");
    let (blocked, conflict) = admin(&state, &cookie, "DELETE", &path, None).await;
    let (forced, done) = admin(&state, &cookie, "DELETE", &format!("{path}?force=1"), None).await;
    let (_, after) = admin(&state, &cookie, "GET", "/api/admin/decide", None).await;
    let host_after = host_view(&state, &cookie, &id).await;
    let audit = removal_audit(&pg, &ep).await;

    // A SECOND ENDPOINT, lending its key to the host the decision model runs
    // on: removing it leaves the pick on and failing, not Off.
    let (ep2, _) = endpoint(
        &state,
        "custom",
        &format!("{}/v2", si.base),
        &[],
        "ep2-key-for-the-removal-test-0123456789",
        json!({}),
    )
    .await;
    let label2 = label();
    let id2 = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label2, "url": si.base, "wire": "chat", "keyFrom": ep2}),
    )
    .await;
    pick(
        &state,
        &cookie,
        json!({"host": id2, "model": "judge-model"}),
    )
    .await;
    let path2 = format!("/api/fleet/endpoints/{ep2}");
    let (_, conflict2) = admin(&state, &cookie, "DELETE", &path2, None).await;
    let (forced2, done2) =
        admin(&state, &cookie, "DELETE", &format!("{path2}?force=1"), None).await;
    let (_, after2) = admin(&state, &cookie, "GET", "/api/admin/decide", None).await;
    let host2_after = host_view(&state, &cookie, &id2).await;
    let _ = removal_audit(&pg, &ep2).await;
    // The endpoints are gone, so the shared cleanup no longer finds their rows.
    sqlx::query("delete from audit_log where target_type = 'endpoint' and target_id = any($1)")
        .bind(vec![ep.clone(), ep2.clone()])
        .execute(&pg)
        .await
        .unwrap();
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert!(
        endpoint_form.expect("the endpoint-form pick answers")["q"].calibrated,
        "a real distribution"
    );
    assert_eq!(endpoint_form_posts.len(), 1, "{endpoint_form_posts:?}");
    let sent = &endpoint_form_posts[0];
    assert_eq!(
        sent.auth.as_deref(),
        Some("Bearer ep-key-for-the-removal-test-0123456789")
    );
    assert_eq!(
        sent.body["model"],
        json!("llama3:8b"),
        "the id is sent whole"
    );
    assert_eq!(sent.body["provider"]["data_collection"], json!("deny"));
    assert_eq!(sent.body["temperature"], json!(0), "decide's own keys win");

    assert_eq!(
        borrowing["status"]["word"],
        json!("Key from Language models")
    );
    assert_eq!(blocked, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["needsForce"], json!(true));
    assert_eq!(conflict["affected"], json!([]), "no agent uses it");
    assert_eq!(
        conflict["decide"],
        json!({"pick": true, "hosts": [host_label], "pickHost": null}),
        "the confirm has something to name"
    );
    assert_eq!(forced, StatusCode::OK, "{done}");
    assert_eq!(after["use"], json!(null), "decisions turned off");
    // THE BORROWING HOST NEEDS A KEY NOW — and says why — rather than
    // reading "No key required" and calling out with none.
    assert_eq!(
        host_after["status"]["word"],
        json!("Needs a key"),
        "{host_after}"
    );
    assert_eq!(
        host_after["status"]["note"],
        json!(talaria_decide::hosts::BORROW_GONE)
    );
    assert_eq!(host_after["keyFrom"]["exists"], json!(false));
    assert_eq!(host_after["hasKey"], json!(false));
    assert_eq!(
        audit.expect("the removal is audited")["decide"],
        json!({"pick": true, "hosts": [host_label], "pickHost": null})
    );

    assert_eq!(
        conflict2["decide"],
        json!({"pick": false, "hosts": [label2], "pickHost": label2}),
        "the confirm says decisions stop answering"
    );
    assert_eq!(forced2, StatusCode::OK, "{done2}");
    assert_eq!(
        after2["use"],
        json!({"host": id2, "model": "judge-model"}),
        "the pick stays: on and failing"
    );
    assert_eq!(
        after2["useStatus"],
        json!({"state": "unusable", "reason": talaria_decide::hosts::BORROW_GONE})
    );
    assert_eq!(host2_after["status"]["word"], json!("Needs a key"));
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn each_host_key_is_inventoried_and_a_cleared_one_reads_needs_a_key() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let ts = add_host(
        &state,
        &cookie,
        json!({"preset": "typesafe", "label": label(), "apiKey": "ts-key-for-the-secrets-test-0123456789"}),
    )
    .await;
    let lab = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label(), "url": "http://10.255.0.9:8080", "wire": "chat",
               "apiKey": "lab-key-for-the-secrets-test-0123456789"}),
    )
    .await;
    let sb = state.secretbox().await.expect("the secretbox loads");
    let health = talaria_secret_health::secret_health(&pg, &sb, &state.cfg.secret_root).await;
    let ids: Vec<String> = health["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect();
    let row_of = |id: &str| {
        health["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let ts_row = row_of(&format!("setting:decide_config:keySealed.{ts}"));
    let cleared =
        talaria_secret_health::clear_secret(&pg, &format!("setting:decide_config:keySealed.{ts}"))
            .await;
    let ts_after = host_view(&state, &cookie, &ts).await;
    let lab_after = host_view(&state, &cookie, &lab).await;
    let pick_ts = admin(
        &state,
        &cookie,
        "PUT",
        "/api/admin/decide",
        Some(json!({"use": {"host": ts, "model": "jev-latest"}})),
    )
    .await;
    let (_, view) = admin(&state, &cookie, "GET", "/api/admin/decide", None).await;
    // The key field's own rules on the lab host: an empty key is the masked
    // field coming back and keeps the key; removeKey clears it.
    let lab_path = format!("/api/admin/decide/hosts/{lab}");
    let lab_label = lab_after["label"].as_str().unwrap_or_default().to_string();
    let kept = admin(
        &state,
        &cookie,
        "PUT",
        &lab_path,
        Some(json!({"apiKey": ""})),
    )
    .await;
    let removed = admin(
        &state,
        &cookie,
        "PUT",
        &lab_path,
        Some(json!({"removeKey": true})),
    )
    .await;
    let both = admin(
        &state,
        &cookie,
        "PUT",
        &lab_path,
        Some(json!({"removeKey": true, "apiKey": "another-key-0123456789"})),
    )
    .await;
    let twice = admin(
        &state,
        &cookie,
        "POST",
        "/api/admin/decide/hosts",
        Some(json!({"preset": "typesafe", "label": lab_label})),
    )
    .await;
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert_eq!(kept.0, StatusCode::OK, "{}", kept.1);
    assert_eq!(
        kept.1["host"]["hasKey"],
        json!(true),
        "an empty key keeps it"
    );
    assert_eq!(removed.0, StatusCode::OK, "{}", removed.1);
    assert_eq!(removed.1["host"]["hasKey"], json!(false));
    assert_eq!(
        removed.1["host"]["status"]["word"],
        json!("No key required")
    );
    assert_eq!(both.0, StatusCode::BAD_REQUEST, "{}", both.1);
    assert_eq!(
        twice.0,
        StatusCode::BAD_REQUEST,
        "a label is one host's: {}",
        twice.1
    );
    assert!(
        twice.1["error"]
            .as_str()
            .is_some_and(|e| e.contains("already called")),
        "{}",
        twice.1
    );

    for id in [&ts, &lab] {
        assert!(
            ids.contains(&format!("setting:decide_config:keySealed.{id}")),
            "{id}: {ids:?}"
        );
    }
    assert_eq!(ts_row["state"], json!("ok"));
    assert_eq!(ts_row["href"], json!(format!("/models/decision?host={ts}")));
    assert!(cleared.expect("the clear runs"), "it cleared a key");
    assert_eq!(
        ts_after["hasKey"],
        json!(false),
        "an emptied seal is no key"
    );
    assert_eq!(ts_after["status"]["word"], json!("Needs a key"));
    assert_eq!(
        lab_after["status"]["word"],
        json!("Key stored"),
        "only that one"
    );
    // And a pick on it is on, and unusable — not Off.
    assert_eq!(pick_ts.0, StatusCode::OK, "{}", pick_ts.1);
    assert_eq!(view["useStatus"]["state"], json!("unusable"));
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn a_forced_removal_of_the_host_in_use_turns_decisions_off_and_records_nothing() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;
    si.answer(200, PROBE_ANSWERS, 0);
    let id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label(), "url": si.base, "wire": "systemone"}),
    )
    .await;
    pick(&state, &cookie, json!({"host": id, "model": "m"})).await;
    let host_path = format!("/api/admin/decide/hosts/{id}");
    let (blocked, conflict) = admin(&state, &cookie, "DELETE", &host_path, None).await;
    let (forced, _) = admin(
        &state,
        &cookie,
        "DELETE",
        &format!("{host_path}?force=1"),
        None,
    )
    .await;
    let (gone, _) = admin(&state, &cookie, "DELETE", &host_path, None).await;
    let http = talaria_retrieval_http::real_http();
    let ask = Ask::new(json!({"ticket": "the deploy is failing"}))
        .q("noul", Question::noul("is this urgent"));
    let answered = talaria_decide::decide(&state, &http, &ask).await;
    let subject = format!("test-decide-hosts-{}", uuid::Uuid::new_v4());
    shadow::compare(
        &state,
        Compare {
            site: "test:decide-hosts-off",
            subject_ref: Some(subject.clone()),
            baseline: "true".into(),
            agrees: noul_agrees,
        },
        ask,
    );
    // `compare` is detached: give it the time a row would take to land.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let rows: i64 = sqlx::query_scalar(
        "select count(*)::bigint from decide_shadow where site = 'test:decide-hosts-off' and subject_ref = $1",
    )
    .bind(&subject)
    .fetch_one(&pg)
    .await
    .unwrap();
    let posts = si.posts("/v1/systemone");
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert_eq!(blocked, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["needsForce"], json!(true));
    assert_eq!(forced, StatusCode::OK);
    assert_eq!(gone, StatusCode::NOT_FOUND, "a removed host is gone");
    assert!(answered.is_none(), "decisions are off");
    assert_eq!(rows, 0, "an off port records nothing");
    assert!(posts.is_empty(), "and asks nobody: {posts:?}");
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn a_test_whose_client_goes_away_still_keeps_its_result() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;
    // Slow enough that the client is gone before the host answers.
    si.answer(200, PROBE_ANSWERS, 1_500);
    let id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": label(), "url": si.base, "wire": "systemone"}),
    )
    .await;
    let client = {
        let (state, cookie, id) = (state.clone(), cookie.clone(), id.clone());
        tokio::spawn(async move {
            admin(
                &state,
                &cookie,
                "POST",
                &format!("/api/admin/decide/hosts/{id}/test"),
                Some(json!({"model": "m"})),
            )
            .await
        })
    };
    // Wait until the host has the question, then hang up.
    for _ in 0..50 {
        if !si.posts("/v1/systemone").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let asked = !si.posts("/v1/systemone").is_empty();
    client.abort();
    let key = format!("{id}||m");
    let mut kept = Value::Null;
    for _ in 0..60 {
        kept = talaria_settings::try_get_setting(&pg, "decide_probe")
            .await
            .unwrap()
            .unwrap_or(Value::Null)[&key]
            .clone();
        if kept["state"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert!(asked, "the host was asked before the client left");
    assert_eq!(kept["state"], json!("done"), "{kept}");
    assert_eq!(kept["ok"], json!(true), "{kept}");
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn every_router_preset_is_added_through_the_route_borrowing_the_key_at_its_own_origin() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    talaria_settings::set_setting(
        &pg,
        "decide_config",
        &json!({"v": 2, "hosts": {}, "use": null}),
    )
    .await
    .unwrap();
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;

    // Each cloud provider as the Language models page adds it — DeepInfra,
    // Fireworks and Perplexity as custom endpoints with a base URL. NOTHING IS
    // SENT TO THESE ADDRESSES: adding a host and reading the page dial
    // nothing, and no host here is picked or tested.
    let key = "lent-key-for-the-router-presets-0123456789";
    let mut lenders = Vec::new();
    for (preset, provider, base) in [
        ("openrouter", "openrouter", "https://openrouter.ai/api/v1"),
        ("requesty", "custom", "https://router.requesty.ai/v1"),
        ("deepinfra", "custom", "https://api.deepinfra.com/v1/openai"),
        (
            "fireworks",
            "custom",
            "https://api.fireworks.ai/inference/v1",
        ),
        ("baseten", "custom", "https://inference.baseten.co/v1"),
        ("perplexity", "custom", "https://api.perplexity.ai"),
        // The OpenAI Decisions presets: OpenAI by its own provider, Vercel AI
        // Gateway (no provider of its own on Language models) as a custom
        // endpoint at its OpenAI-compatible base.
        ("openai", "openai", "https://api.openai.com/v1"),
        ("vercel", "custom", "https://ai-gateway.vercel.sh/v1"),
    ] {
        let (id, _) = endpoint(&state, provider, base, &[], key, json!({})).await;
        lenders.push((preset, id));
    }
    let mut added = Vec::new();
    for (preset, ep) in &lenders {
        let id = add_host(
            &state,
            &cookie,
            json!({"preset": preset, "label": label(), "keyFrom": ep}),
        )
        .await;
        added.push((preset.to_string(), id));
    }
    // The three that run where they are put, at the stand-in, each borrowing
    // the key of an endpoint at that same origin.
    let (local, _) = endpoint(
        &state,
        "custom",
        &format!("{}/v1", si.base),
        &[],
        key,
        json!({}),
    )
    .await;
    for preset in ["ollama", "lmstudio", "vllm"] {
        let id = add_host(
            &state,
            &cookie,
            json!({"preset": preset, "label": label(), "url": si.base, "keyFrom": local}),
        )
        .await;
        added.push((preset.to_string(), id));
    }
    let mut views = Vec::new();
    for (preset, id) in &added {
        views.push((preset.clone(), host_view(&state, &cookie, id).await));
    }
    // Perplexity's endpoint is at another origin than DeepInfra's host.
    let (refused_status, refused) = admin(
        &state,
        &cookie,
        "POST",
        "/api/admin/decide/hosts",
        Some(json!({"preset": "deepinfra", "label": label(), "keyFrom": lenders[5].1})),
    )
    .await;
    // The vLLM host's catalog at the stand-in, which answers every GET 404:
    // the note quotes the body and keeps the next step.
    let vllm = added
        .iter()
        .find(|(p, _)| p == "vllm")
        .map(|(_, id)| id.clone())
        .expect("the vLLM host");
    let (models_status, models) = admin(
        &state,
        &cookie,
        "GET",
        &format!("/api/admin/decide/hosts/{vllm}/models?refresh=1"),
        None,
    )
    .await;
    // The catalog cache write is spawned: let it land before the row goes back.
    for _ in 0..50 {
        let cached = talaria_settings::try_get_setting(&pg, "decide_catalog")
            .await
            .unwrap()
            .unwrap_or(Value::Null);
        if cached.get(vllm.as_str()).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert_eq!(views.len(), 11, "every router preset");
    for (preset, v) in &views {
        assert_eq!(v["preset"], json!(preset), "{v}");
        assert_eq!(
            v["status"]["word"],
            json!("Key from Language models"),
            "{preset}: {v}"
        );
        assert_eq!(v["keyFrom"]["lends"], json!(true), "{preset}: {v}");
        assert_eq!(v["hasKey"], json!(false), "{preset}: no key of its own");
    }
    let route = |p: &str| {
        views
            .iter()
            .find(|(q, _)| q == p)
            .map(|(_, v)| v["route"].clone())
            .unwrap_or(Value::Null)
    };
    for (preset, want) in [
        (
            "openrouter",
            "https://openrouter.ai/api/v1/systemone".to_string(),
        ),
        (
            "requesty",
            "https://router.requesty.ai/v1/systemone".to_string(),
        ),
        (
            "deepinfra",
            "https://api.deepinfra.com/v1/systemone".to_string(),
        ),
        (
            "fireworks",
            "https://api.fireworks.ai/inference/v1/systemone".to_string(),
        ),
        (
            "baseten",
            "https://inference.baseten.co/v1/systemone".to_string(),
        ),
        (
            "perplexity",
            "https://api.perplexity.ai/v1/decisions".to_string(),
        ),
        ("openai", "https://api.openai.com/v1/decisions".to_string()),
        (
            "vercel",
            "https://ai-gateway.vercel.sh/v1/decisions".to_string(),
        ),
        ("ollama", format!("{}/v1/systemone", si.base)),
        ("lmstudio", format!("{}/v1/systemone", si.base)),
        ("vllm", format!("{}/v1/systemone", si.base)),
    ] {
        assert_eq!(route(preset), json!(want), "{preset}");
    }
    assert_eq!(refused_status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().contains("does not point at this host"),
        "{refused}"
    );
    assert_eq!(models_status, StatusCode::OK, "{models}");
    let note = models["note"].as_str().expect("a note");
    assert!(note.starts_with("The provider refused (404): "), "{note}");
    assert!(
        note.ends_with(
            "this host publishes no model catalog at that path; type model ids from its docs."
        ),
        "{note}"
    );
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn the_pick_view_and_the_lenders_answer_and_a_v1_body_is_refused() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    talaria_settings::set_setting(
        &pg,
        "decide_config",
        &json!({"v": 2, "hosts": {}, "use": null}),
    )
    .await
    .unwrap();
    let cookie = minted_admin(&state).await;
    let key = "lent-key-for-the-pick-view-0123456789";
    let (ep, ep_name) = endpoint(
        &state,
        "openrouter",
        "https://openrouter.ai/api/v1",
        &[],
        key,
        json!({}),
    )
    .await;

    let get = |path: &'static str| {
        let (state, cookie) = (state.clone(), cookie.clone());
        async move { admin(&state, &cookie, "GET", path, None).await }
    };
    let off = get("/api/admin/decide?view=pick").await;
    let lent = get("/api/admin/decide/lenders?preset=openrouter").await;
    let lent_typesafe = get("/api/admin/decide/lenders?preset=typesafe").await;
    let lent_off = get("/api/admin/decide/lenders?preset=off").await;
    let lent_bad_url = get("/api/admin/decide/lenders?preset=ollama&url=ftp%3A%2F%2Fh").await;
    let host_label = label();
    let host = add_host(
        &state,
        &cookie,
        json!({"preset": "openrouter", "label": host_label, "keyFrom": ep}),
    )
    .await;
    pick(
        &state,
        &cookie,
        json!({"host": host, "model": "typesafe/jev-1.14"}),
    )
    .await;
    let on = get("/api/admin/decide?view=pick").await;
    let full = get("/api/admin/decide").await;
    let empty_put = admin(&state, &cookie, "PUT", "/api/admin/decide", Some(json!({}))).await;
    let v1_put = admin(
        &state,
        &cookie,
        "PUT",
        "/api/admin/decide",
        Some(json!({"provider": "jev", "model": "jev-latest"})),
    )
    .await;
    let v1_test = admin(
        &state,
        &cookie,
        "POST",
        "/api/admin/decide",
        Some(json!({"action": "test"})),
    )
    .await;
    let v1_models = admin(
        &state,
        &cookie,
        "POST",
        "/api/admin/decide",
        Some(json!({"action": "models"})),
    )
    .await;
    let row_after = talaria_settings::try_get_setting(&pg, "decide_config")
        .await
        .unwrap();
    restore(&pg, saved).await;
    cleanup(&pg).await;

    // The pick in words: Off, then the host by its label — four members and
    // no census.
    assert_eq!(off.0, StatusCode::OK, "{}", off.1);
    assert_eq!(
        off.1,
        json!({"use": null, "useStatus": {"state": "off"}, "hostLabel": null, "endpointName": null})
    );
    assert_eq!(on.0, StatusCode::OK, "{}", on.1);
    assert_eq!(
        on.1,
        json!({
            "use": {"host": host, "model": "typesafe/jev-1.14"},
            "useStatus": {"state": "ready"},
            "hostLabel": host_label,
            "endpointName": null,
        })
    );
    // The lenders: this OpenRouter endpoint by id and name, and nothing
    // else about it.
    assert_eq!(lent.0, StatusCode::OK, "{}", lent.1);
    let rows = lent.1["lenders"].as_array().expect("a list");
    assert!(
        rows.contains(&json!({"id": ep, "name": ep_name})),
        "{}",
        lent.1
    );
    for row in rows {
        assert_eq!(row.as_object().map(|o| o.len()), Some(2), "{row}");
    }
    assert!(!lent.1.to_string().contains(key));
    assert_eq!(
        lent_typesafe.1,
        json!({"lenders": []}),
        "TypeSafe borrows from nobody"
    );
    assert_eq!(lent_off.0, StatusCode::BAD_REQUEST, "{}", lent_off.1);
    assert_eq!(
        lent_bad_url.0,
        StatusCode::BAD_REQUEST,
        "{}",
        lent_bad_url.1
    );
    // The full read carries no v1 view.
    for v1 in ["providers", "config", "configured"] {
        assert!(full.1.get(v1).is_none(), "{v1}");
    }
    // The v1 bodies are refused with a sentence, and none of them wrote.
    for (what, (status, body)) in [
        ("an empty PUT", &empty_put),
        ("a v1 PUT", &v1_put),
        ("a v1 Test", &v1_test),
        ("a v1 catalog read", &v1_models),
    ] {
        assert_eq!(*status, StatusCode::BAD_REQUEST, "{what}: {body}");
    }
    assert_eq!(
        row_after.as_ref().map(|r| r["use"].clone()),
        Some(json!({"host": host, "model": "typesafe/jev-1.14"})),
        "the pick the v1 PUT named is not written"
    );
}
